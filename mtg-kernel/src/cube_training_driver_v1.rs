//! Training segments, checkpoints, league snapshots and durable resume for M4.

pub use crate::cube_draft_build_v1::card_index::CubeTableV1;
use crate::cube_draft_build_v1::model::training::{HeadUpdates, TrainingStatistics};
use crate::cube_draft_build_v1::model::{training::Optimizer, ModelCardRowsV1, ModelV1};
#[path = "cube_training_driver_model_v1.rs"]
mod model;
use model::update_model;
#[path = "cube_training_tripwire_v1.rs"]
mod tripwire;
use tripwire::{tripwire_window_sizes, CensusRates, TripwireTracker};
pub use tripwire::{
    CensusBaselineFiles, CensusBaselinePin, CensusEvidence, CensusInspect, ReadFiring, ReadWindow,
    CENSUS_ELIGIBLE_SCHEMA_V2, M5_CENSUS_DRAFTED_BLOCKS, M5_CENSUS_DRAFTED_GAMES,
};
#[path = "cube_training_m5_v1.rs"]
mod m5;
#[cfg(feature = "m5-driver-fixtures")]
#[doc(hidden)]
pub use m5::set_fixture_m5_phases;
pub use m5::{
    m5_lineage_run, m5_panel_digest, m5_pilot_config_sha256, m5_run_id, m5_run_phase,
    m5_strict_json, strict_from_slice, verify_m5_manifest_bytes, DoseMark, M5Phase, M5RunBinding,
    M5Sizing, M4_SMOKE_LABEL, M4_SMOKE_NAMESPACE, M4_SMOKE_UPDATES, M5_K2_UPDATES, M5_LABEL,
    M5_NAMESPACE, M5_PILOT_SAMPLE_DENOM,
};
#[path = "cube_training_resume_v1.rs"]
mod resume;
pub use resume::ResumeAuthorization;
use resume::{check_resume, durable_receipts, refuse_stops, RunLock, RunnerMarker};

use crate::cube_draft_v1::{uniform_index, CubePool, GameEnd, SEATS};
use crate::cube_learned_seat_v1::{
    LearnedSeatBuilder, LearnedSeatPicker, ModelSeatForward, SeatForward,
};
use crate::cube_pilot_adapter_v1::D9PilotConfig;
use crate::cube_pod_runner_v1::{
    is_watchdog_end, pod_league_seed, refuse_by_name_storage, run_training_pod_with_options,
    training_roles_with_older, AttemptTiming, PilotInfo, PilotKind, PodPilotSample, PodPins,
    PodRecord, PodRecordVersion, PodRunnerError, PodStatus, PodUse, SeatKind, SeatRef,
    StopAttemptReport, TrainingChair, TrainingPairSlots, TrainingPodConfig, TrainingPodOptions,
    TrainingPodOutput, TrainingPodSlot, CLIENT_NAMESPACE, PILOT_PATH_SCHEMA_V1,
    TRAINING_TIMING_SCHEMA_V1,
};
use crate::cube_read_plan_v1::{sha256_hex, to_canonical_compact_json};
use crate::cube_seat_v1::{
    GamePilot, UniformPilot, UniformSeatPicker, LEARNED_SAMPLER_ID, M4_INTERFACES_VERSION,
    M4_INTERFACES_VERSION_V3,
};
use crate::cube_worker_liveness_v1::LIVENESS;
use crate::durable_publication_v1::{
    capture_existing_publication_parent_v1, publish_new_bytes_v1, DurablePublicationErrorKindV1,
};
use crate::state::SplitMix64;
use flate2::write::GzEncoder;
use flate2::Compression;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const RUN_SCHEMA: &str = "mtg-kernel-cube-draft-build-run/v1";
pub const CHECKPOINT_SCHEMA: &str = "mtg-kernel-cube-draft-build-checkpoint/v1";
pub const STOP_SCHEMA: &str = "mtg-kernel-cube-training-stop/v1";
pub const PODS_PER_UPDATE: u64 = 16;
pub const TRIPWIRE_WINDOW_GAMES: u64 = 2_000;
pub const TRIPWIRE_TAIL_MERGE_GAMES: u64 = 500;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, PartialEq, Eq)]
pub enum TrainingDriverError {
    Io(String),
    Pod(PodRunnerError),
    Invalid(String),
    /// Refinement 8 (classify by type): store damage, a truncated or
    /// unparseable store file, or bytes that differ from their pin, digest,
    /// commit or canonical form. It displays as `Invalid` does.
    Damaged(String),
    /// A resume proof that does not match the run (an entry for another batch,
    /// a used or stale one). It displays as `Invalid` does.
    ProofMismatch(String),
    /// A resume proof given to a run that needs none. It displays as `Invalid`
    /// does.
    ProofUnneeded(String),
    /// Refinement 8 (origin): an I/O failure outside the lineage store (an
    /// external tool such as git, or an admitted input such as the resume
    /// manifest). It displays and maps as `Io` does, so D8 is unchanged.
    External(String),
    /// Refinement 8 (origin): any other failure outside the lineage store (a
    /// failed git command, a records path that does not resolve, a malformed
    /// resume manifest). It displays and maps as `Invalid` does, so D8 is
    /// unchanged.
    ExternalInvalid(String),
    Update(String),
    StoppedWithoutResolution,
    StoppedRequiresRestart,
    RunAlreadyActive,
    ResumeAuthorizationRequired,
    PinnedCheckpoint,
}

impl fmt::Display for TrainingDriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) | Self::External(message) => {
                write!(f, "training store I/O error: {message}")
            }
            Self::Pod(error) => write!(f, "{error}"),
            Self::Invalid(message)
            | Self::ExternalInvalid(message)
            | Self::Damaged(message)
            | Self::ProofMismatch(message)
            | Self::ProofUnneeded(message) => {
                write!(f, "invalid training configuration: {message}")
            }
            Self::Update(message) => write!(f, "update failed closed: {message}"),
            Self::StoppedWithoutResolution => {
                write!(f, "the stop ledger has no resolution record")
            }
            Self::RunAlreadyActive => write!(f, "another driver holds the training run lock"),
            Self::ResumeAuthorizationRequired => {
                write!(
                    f,
                    "an unrecorded exit requires a pinned shakedown manifest resume entry"
                )
            }
            Self::PinnedCheckpoint => write!(f, "cannot prune a pinned checkpoint"),
            Self::StoppedRequiresRestart => {
                write!(
                    f,
                    "a stopped run id requires a resolved restart under a new run id"
                )
            }
        }
    }
}

impl std::error::Error for TrainingDriverError {}

/// PR5 round 4 (finding 1): a continuation's failure, attributed to the run it
/// concerns. Every read or check of a predecessor (the completed K1, and each
/// run its roster's origins name, B1 among them: their stop records, final
/// endpoints, run.json files and snapshots) and every derivation from it is
/// that predecessor's; the continuation's own store and open are its own. It
/// displays as the failure it carries.
#[derive(Debug)]
pub enum ContinuationError {
    /// A failure of the predecessor `run`.
    Predecessor {
        run: String,
        error: TrainingDriverError,
    },
    /// A failure of the continuation itself.
    Own(TrainingDriverError),
}

impl ContinuationError {
    /// The failure carried, whichever run it concerns.
    pub fn error(&self) -> &TrainingDriverError {
        match self {
            Self::Predecessor { error, .. } | Self::Own(error) => error,
        }
    }
}

impl fmt::Display for ContinuationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error().fmt(f)
    }
}

impl std::error::Error for ContinuationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error())
    }
}

impl From<ContinuationError> for TrainingDriverError {
    fn from(error: ContinuationError) -> Self {
        match error {
            ContinuationError::Predecessor { error, .. } | ContinuationError::Own(error) => error,
        }
    }
}

/// A failure of the predecessor `run`, as a continuation reports it.
fn predecessor_of(run: &str) -> impl Fn(TrainingDriverError) -> ContinuationError + '_ {
    move |error| ContinuationError::Predecessor {
        run: run.to_owned(),
        error,
    }
}

impl From<PodRunnerError> for TrainingDriverError {
    fn from(error: PodRunnerError) -> Self {
        Self::Pod(error)
    }
}

impl From<std::io::Error> for TrainingDriverError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

impl From<serde_json::Error> for TrainingDriverError {
    fn from(error: serde_json::Error) -> Self {
        Self::Invalid(error.to_string())
    }
}

fn io_error(error: impl fmt::Display) -> TrainingDriverError {
    TrainingDriverError::Io(error.to_string())
}

fn invalid(error: impl Into<String>) -> TrainingDriverError {
    TrainingDriverError::Invalid(error.into())
}

/// An I/O failure outside the lineage store (refinement 8, origin).
fn external_io(error: std::io::Error) -> TrainingDriverError {
    TrainingDriverError::External(error.to_string())
}

/// Round 26 finding 1: every failure of proof verification and of the resume
/// manifest and records reads has the external origin, whatever step raised it
/// (git, a records path, the manifest's parse): I/O becomes `External`, the
/// rest `ExternalInvalid`; typed proof mismatches are unchanged.
fn as_external(error: TrainingDriverError) -> TrainingDriverError {
    match error {
        TrainingDriverError::Io(message) => TrainingDriverError::External(message),
        TrainingDriverError::Invalid(message) => TrainingDriverError::ExternalInvalid(message),
        other => other,
    }
}

fn damaged(error: impl Into<String>) -> TrainingDriverError {
    TrainingDriverError::Damaged(error.into())
}

fn proof_mismatch(error: impl Into<String>) -> TrainingDriverError {
    TrainingDriverError::ProofMismatch(error.into())
}

fn proof_unneeded(error: impl Into<String>) -> TrainingDriverError {
    TrainingDriverError::ProofUnneeded(error.into())
}

/// A parse failure of a store file is damage (refinement 8, by type); any
/// other error is unchanged.
fn as_damage(error: TrainingDriverError) -> TrainingDriverError {
    match error {
        TrainingDriverError::Invalid(message) => TrainingDriverError::Damaged(message),
        other => other,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TrainSets {
    pub build: bool,
    pub pick: bool,
    pub value: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Segment {
    BuilderOnly,
    PickPhase,
}

impl Segment {
    pub const fn train_sets(self) -> TrainSets {
        match self {
            Self::BuilderOnly => TrainSets {
                build: true,
                pick: false,
                value: false,
            },
            Self::PickPhase => TrainSets {
                build: true,
                pick: true,
                value: true,
            },
        }
    }

    pub const fn run_name(self) -> &'static str {
        match self {
            Self::BuilderOnly => "b1",
            Self::PickPhase => "k1",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LineageSegment {
    pub segment: Segment,
    pub run: String,
    pub pilots: Vec<PilotKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotPin {
    pub checkpoint_sha256: String,
    pub after_state_sha256: String,
    pub card_database_sha256: String,
    pub table_sha256: String,
    pub training_math: String,
    pub source_binary_sha256: String,
    pub decoding: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PilotSelection {
    Uniform,
    Checkpoint { pin: PilotPin },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotSwitch {
    pub update: u64,
    pub gate: Option<PilotPin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotSchedule {
    pub initial: PilotSelection,
    pub switch: Option<PilotSwitch>,
}

impl PilotSchedule {
    pub fn uniform() -> Self {
        Self {
            initial: PilotSelection::Uniform,
            switch: None,
        }
    }

    fn at(&self, update: u64) -> Option<PilotSelection> {
        if let Some(switch) = &self.switch {
            if update >= switch.update {
                return switch
                    .gate
                    .as_ref()
                    .map(|pin| PilotSelection::Checkpoint { pin: pin.clone() });
            }
        }
        Some(self.initial.clone())
    }

    fn compatible_resume(&self, resumed: &Self) -> bool {
        if self.initial != resumed.initial
            || self.switch.as_ref().map(|s| s.update) != resumed.switch.as_ref().map(|s| s.update)
        {
            return false;
        }
        true
    }

    /// The role of the pilot this schedule selects at `update`.
    pub fn role_at(&self, update: u64) -> PilotRole {
        if self
            .switch
            .as_ref()
            .is_some_and(|switch| update >= switch.update)
        {
            PilotRole::Gate
        } else {
            PilotRole::Initial
        }
    }
}

/// The scheduled role a checkpoint load serves. `run.json` binds each role's
/// `D9PilotConfig` digest separately (lead ruling 2), so a load is checked
/// against its own role's digest even when two roles share a pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotRole {
    Initial,
    Gate,
}

pub trait PilotProvider {
    /// A launcher can supervise the same uniform policy in a worker process.
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        Arc::new(UniformPilot)
    }

    /// D11.3 item 1 and lead ruling 2: loads the checkpoint pilot `pin` under its
    /// `D9PilotConfig`, so the load fails closed on any pin field or on the
    /// London keep offset. The driver passes the config whose canonical digest
    /// the run binds ([`RunConfig::pilot_configs`]).
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError>;
}

pub struct UniformOnlyPilotProvider;

impl PilotProvider for UniformOnlyPilotProvider {
    fn load_checkpoint(
        &self,
        _pin: &PilotPin,
        _config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        Err(invalid("a checkpoint pilot requires the D9 adapter"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case", deny_unknown_fields)]
pub enum TripwireRule {
    StopKind {
        stop_kind: String,
        min_games: u64,
        rate_threshold_bits: Option<u64>,
    },
    Card {
        card: u16,
        min_games: u64,
        rate_threshold_bits: Option<u64>,
    },
    ProcessDeath,
    Hang,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TripwireMode {
    Q9,
    Full { baseline: CensusBaselinePin },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointMetadata {
    pub model_identity: String,
    pub parameter_layout_sha256: String,
    pub card_database_sha256: String,
    pub column_scales: Vec<u32>,
    pub dense_fields: Vec<String>,
    pub training_math: String,
    pub sampler: String,
    pub constants: BTreeMap<String, u64>,
}

impl Default for CheckpointMetadata {
    fn default() -> Self {
        Self {
            model_identity: "m4-cube-draft-build/v1".to_owned(),
            parameter_layout_sha256: String::new(),
            card_database_sha256: String::new(),
            column_scales: Vec::new(),
            dense_fields: Vec::new(),
            training_math: "portable-math-v1+m4-ln-atanh23-f64-v1".to_owned(),
            sampler: LEARNED_SAMPLER_ID.to_owned(),
            constants: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckpointMarks {
    pub dose_reads: Vec<u64>,
    pub owner_views: Vec<u64>,
    pub read_candidates: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickBoundary {
    pub builder_run: String,
    pub builder_final_state_sha256: String,
}

/// PR5 (D11.5 item 3; PR5 rulings Q4): the boundary of a run that continues a
/// completed pick phase with nothing copied or reset, only its pilot changed:
/// K2 (`k2`, `k2r<n>`) after K1 (`k1`, `k1r<n>`) of the same lineage. `run.json`
/// carries it as `continues`, omitted on every other run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Continuation {
    pub run: String,
    pub final_state_sha256: String,
}

/// The boundary a pick-phase run starts from: B1 to K1 (`boundary`, with the
/// transfer's resets) or K1 to K2 (`continues`, unchanged state).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Inherited {
    Pick(PickBoundary),
    Continue(Continuation),
}

impl Inherited {
    fn of(config: &RunConfig) -> Option<Self> {
        match (&config.boundary, &config.continues) {
            (Some(boundary), None) => Some(Self::Pick(boundary.clone())),
            (None, Some(continues)) => Some(Self::Continue(continues.clone())),
            _ => None,
        }
    }

    /// Both fields at once, so a config never carries one boundary kind beside
    /// the other.
    fn set(config: &mut RunConfig, inherited: Option<Self>) {
        (config.boundary, config.continues) = match inherited {
            Some(Self::Pick(boundary)) => (Some(boundary), None),
            Some(Self::Continue(continues)) => (None, Some(continues)),
            None => (None, None),
        };
    }

    /// Whether `config` carries a boundary of either kind (or, invalidly, both).
    fn present(config: &RunConfig) -> bool {
        config.boundary.is_some() || config.continues.is_some()
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoundaryRecord {
    config: RunConfig,
    checkpoint: Checkpoint,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OpenIntent {
    #[default]
    Run,
    PrepareFresh,
    ReadCompletedBuilder,
}

/// Policy governing how an authorized host-loss resume handles an interrupted
/// uncommitted batch (`pending/update-NNNN` without `commit.json`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HostLossPolicy {
    /// D0/D8 shakedown rule: refuse to replay any batch that was already touched.
    #[default]
    AbandonTouchedBatch,
    /// M5 L3 rule: promote committed updates once and cleanly replay an
    /// interrupted uncommitted batch on its original seeds, while keeping
    /// execution-0 watchdog retries strictly distinct.
    ReplayInterruptedBatch,
}

fn is_abandon_touched_batch(policy: &HostLossPolicy) -> bool {
    *policy == HostLossPolicy::AbandonTouchedBatch
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn is_v2_record_version(version: &PodRecordVersion) -> bool {
    *version == PodRecordVersion::V2
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TrainingTimingLine<'a> {
    schema: &'static str,
    update: u64,
    execution: u8,
    pod_index: u64,
    game: u32,
    attempt: u8,
    elapsed_ms: u64,
    host: &'a str,
}

/// Deterministic per-update sampled pilot-path offered/chosen sidecar
/// (`m4-interfaces/v3` section 4), written outside `commit.json` and optimizer
/// inputs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PilotPathUpdateSidecar {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub segment: Segment,
    pub update: u64,
    pub pilot: PilotInfo,
    pub sample_denom: u64,
    pub total_games: u64,
    pub sampled_games: u64,
    pub sampled_attempts: u64,
    pub sampled_decisions: u64,
    pub sampled_refused_decisions: u64,
    pub offered_decisions_null: u64,
    pub offered_actions_null: u64,
    pub chosen_null: u64,
    pub offered_decisions_by_card: BTreeMap<String, u64>,
    pub offered_actions_by_card: BTreeMap<String, u64>,
    pub chosen_by_card: BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConfig {
    #[serde(skip)]
    pub open_intent: OpenIntent,
    #[serde(skip)]
    pub root: PathBuf,
    pub schema: String,
    pub interfaces: String,
    pub label: String,
    pub namespace: String,
    pub run: String,
    pub segment: Segment,
    pub update_range: [u64; 2],
    pub pods_per_update: u64,
    pub train_sets: TrainSets,
    pub pilot: PilotSchedule,
    pub tripwire: TripwireMode,
    /// Local evidence for the census pins recorded in run.json.
    #[serde(skip)]
    pub tripwire_files: Option<CensusBaselineFiles>,
    /// Round 23 (audit #8): census rates a plan already verified; when set, the
    /// open uses them and does not reopen the census files.
    #[serde(skip)]
    pub census_evidence: Option<CensusEvidence>,
    /// Launcher-provided D0.3b proof for this open, outside the immutable run plan.
    #[serde(skip)]
    pub resume: Option<ResumeAuthorization>,
    #[serde(default)]
    pub tripwire_window_games: Vec<u64>,
    pub pins: PodPins,
    /// Immutable launcher input identities which have no field in the pod wire format.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub launch_pins: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest_prefix_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_profile: Option<String>,
    pub metadata: CheckpointMetadata,
    pub caps: crate::cube_pod_runner_v1::PodCaps,
    pub workers: usize,
    /// Runtime-only scheduling preference for overlapping two pods' tails.
    /// Defaults to `false` until qualified on the frozen learned-pilot path.
    #[serde(skip)]
    pub fill_pod_tails: bool,
    pub liveness: String,
    pub marks: CheckpointMarks,
    pub boundary: Option<PickBoundary>,
    /// PR5: K2's boundary after K1 (omitted on every other run, so D8, B1 and
    /// K1 `run.json` bytes are unchanged).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continues: Option<Continuation>,
    /// Host-loss recovery policy (omitted on D0/D8 `run.json` for byte compatibility).
    #[serde(default, skip_serializing_if = "is_abandon_touched_batch")]
    pub host_loss_policy: HostLossPolicy,
    /// Logical-ID denominator for the sampled pilot-path sidecar (`0` disables;
    /// `16` for M5). Omitted when `0`.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub pilot_sample_denom: u64,
    /// Pod record contract version (`v2` default for D0/D8; `v3` for M5). Omitted
    /// when `v2`.
    #[serde(default, skip_serializing_if = "is_v2_record_version")]
    pub pod_record_version: PodRecordVersion,
    /// M5 build, pilot-config, sizing and lineage pins (omitted outside M5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub m5: Option<M5RunBinding>,
    /// Lead ruling 3: the host running this process, written only to the timing
    /// sidecar. An M5 resume entry must name it; it never enters `run.json`.
    #[serde(skip)]
    pub runtime_host: Option<String>,
    /// Lead ruling 2: the `D9PilotConfig` of each checkpoint pilot this process
    /// may load, matched by pin. Runtime only: `run.json` binds their canonical
    /// digests (`m5.pilot_config_sha256` and `m5.gate_config_sha256`).
    #[serde(skip)]
    pub pilot_configs: Vec<D9PilotConfig>,
    /// Set only by [`RunConfig::m5_unbound_fixture`], which exists only with the
    /// test-only `m5-driver-fixtures` feature: driver fixtures may open an
    /// `m5-train` plan without its binding.
    #[cfg(feature = "m5-driver-fixtures")]
    #[doc(hidden)]
    #[serde(skip)]
    pub unbound_m5_fixture: bool,
    /// PR5 round 3 (Q4 for every K2 open): set only by `start_continuation`
    /// and `open_continuation`, which check the completed predecessor first. A
    /// continuation (K2) opens only with it; a plain `open_existing_pick_phase`
    /// is refused before any write. Runtime only, never in `run.json`.
    #[serde(skip)]
    continuation_checked: bool,
}

impl RunConfig {
    /// Read-only launcher preflight. The open intent is rechecked under runner.lock.
    pub fn preflight_open(&self) -> Result<(), TrainingDriverError> {
        self.check_open_intent(false)
    }
    /// A prepare never recovers, consumes a resume entry or records a death.
    ///
    /// #1161 round 5 item 2: the gate runs before the inventory, so every name
    /// it reads is read by link metadata, the run root's first; a link is
    /// damage, never followed.
    fn check_open_intent(&self, locked: bool) -> Result<(), TrainingDriverError> {
        let root = &store_root(&self.root)?;
        let entry = |path: &Path| unlinked_entry(root, path);
        let file = |name: &str| -> Result<bool, TrainingDriverError> {
            Ok(entry(&root.join(name))?.is_some_and(|metadata| metadata.is_file()))
        };
        match self.open_intent {
            OpenIntent::PrepareFresh if entry(root)?.is_some() => {
                for entry in read_directory_v1(root)? {
                    if !locked || entry?.file_name() != "runner.lock" {
                        return Err(invalid("prepare requires a fresh segment directory"));
                    }
                }
            }
            OpenIntent::ReadCompletedBuilder => {
                if !file("run.json")?
                    || !file("runner.lock")?
                    || entry(&root.join("runner-active.json"))?.is_some()
                    || (entry(&root.join("pending"))?.is_some()
                        && !update_directories(&root.join("pending"))?.is_empty())
                {
                    return Err(invalid("builder is missing, active or interrupted"));
                }
                entry(&root.join("stops"))?;
                check_stop_ledger(root)?;
                // D6 validates every commit once the clean predecessor is open.
                let end = self
                    .total_updates()
                    .checked_sub(1)
                    .ok_or_else(|| invalid("empty builder segment"))?;
                let last = root.join("updates").join(update_name(end));
                if !entry(&last.join("commit.json"))?.is_some_and(|metadata| metadata.is_file()) {
                    return Err(invalid(
                        "the pick phase requires a completed builder segment",
                    ));
                }
            }
            _ => {}
        }
        Ok(())
    }
    pub fn shakedown(root: impl Into<PathBuf>, run: impl Into<String>, segment: Segment) -> Self {
        let train_sets = segment.train_sets();
        Self {
            open_intent: OpenIntent::Run,
            root: root.into(),
            schema: RUN_SCHEMA.to_owned(),
            interfaces: M4_INTERFACES_VERSION.to_owned(),
            label: "shakedown".to_owned(),
            namespace: "shakedown-pods".to_owned(),
            run: run.into(),
            segment,
            update_range: [0, 128],
            pods_per_update: PODS_PER_UPDATE,
            train_sets,
            pilot: PilotSchedule::uniform(),
            tripwire: TripwireMode::Q9,
            tripwire_files: None,
            census_evidence: None,
            resume: None,
            tripwire_window_games: Vec::new(),
            pins: PodPins::default(),
            launch_pins: BTreeMap::new(),
            manifest_prefix_sha256: None,
            platform: None,
            host: None,
            build_profile: None,
            metadata: CheckpointMetadata::default(),
            caps: crate::cube_pod_runner_v1::PodCaps::training_a2(),
            workers: 1,
            fill_pod_tails: false,
            liveness: LIVENESS.to_owned(),
            // A6.17's four b1 dose marks and D0.21's six owner views.
            marks: match segment {
                Segment::BuilderOnly => CheckpointMarks {
                    dose_reads: vec![32, 64, 96, 128],
                    owner_views: vec![32, 64, 96, 128],
                    read_candidates: Vec::new(),
                },
                Segment::PickPhase => CheckpointMarks {
                    owner_views: vec![64, 128],
                    ..CheckpointMarks::default()
                },
            },
            boundary: None,
            continues: None,
            host_loss_policy: HostLossPolicy::AbandonTouchedBatch,
            pilot_sample_denom: 0,
            pod_record_version: PodRecordVersion::V2,
            m5: None,
            runtime_host: None,
            pilot_configs: Vec::new(),
            #[cfg(feature = "m5-driver-fixtures")]
            unbound_m5_fixture: false,
            continuation_checked: false,
        }
    }

    /// M5 training configuration (`m4-interfaces/v3`, L3 host-loss recovery,
    /// 1/16 logical-ID pilot-path sampling, `--fill-pod-tails=false` default).
    pub fn m5(
        root: impl Into<PathBuf>,
        run: impl Into<String>,
        segment: Segment,
        updates: u64,
        pilot: PilotSchedule,
    ) -> Self {
        let mut cfg = Self::shakedown(root, run, segment);
        cfg.interfaces = M4_INTERFACES_VERSION_V3.to_owned();
        cfg.label = "m5".to_owned();
        cfg.namespace = "m5-train".to_owned();
        cfg.update_range = [0, updates];
        cfg.pilot = pilot;
        cfg.host_loss_policy = HostLossPolicy::ReplayInterruptedBatch;
        cfg.pilot_sample_denom = 16;
        cfg.pod_record_version = PodRecordVersion::V3;
        cfg.marks = CheckpointMarks::default();
        cfg
    }

    /// Driver fixtures only (`m5-driver-fixtures`): [`RunConfig::m5`] with
    /// permission to open without an M5 binding. Every launcher plan carries one.
    /// A checkpoint initial pilot gets the M3 release `D9PilotConfig` of its pin,
    /// since every checkpoint load passes one (lead ruling 2).
    #[cfg(feature = "m5-driver-fixtures")]
    #[doc(hidden)]
    pub fn m5_unbound_fixture(
        root: impl Into<PathBuf>,
        run: impl Into<String>,
        segment: Segment,
        updates: u64,
        pilot: PilotSchedule,
    ) -> Self {
        let mut cfg = Self::m5(root, run, segment, updates, pilot);
        cfg.unbound_m5_fixture = true;
        if let PilotSelection::Checkpoint { pin } = &cfg.pilot.initial {
            cfg.pilot_configs = vec![D9PilotConfig::for_compiled_kernel(
                pin.clone(),
                crate::cube_pilot_adapter_v1::D9DecodingMode::SampleTemp1Wide,
                0.0,
            )];
        }
        cfg
    }

    /// The admitted M5 plan of `run` (D11.4, D11.5, D11.8): the phase length and
    /// marks from the Q8 record, the binding, and Full mode on `baseline`.
    pub fn m5_admitted(
        root: impl Into<PathBuf>,
        run: &str,
        initial_pilot: PilotPin,
        binding: M5RunBinding,
        baseline: CensusBaselinePin,
    ) -> Result<Self, TrainingDriverError> {
        let (phase, lineage) = m5_run_phase(run).ok_or_else(|| invalid("invalid M5 run id"))?;
        if lineage != binding.lineage {
            return Err(invalid("M5 run id differs from its restart lineage"));
        }
        binding.sizing.verify()?;
        let mut cfg = Self::m5(
            root,
            run,
            phase.segment(),
            binding.sizing.updates(phase),
            PilotSchedule {
                initial: PilotSelection::Checkpoint { pin: initial_pilot },
                switch: None,
            },
        );
        cfg.marks = binding.sizing.marks(phase);
        cfg.tripwire = TripwireMode::Full { baseline };
        cfg.m5 = Some(binding);
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), TrainingDriverError> {
        refuse_by_name_storage([self.pod_record_version.hand_rule()])?;
        if self.schema != RUN_SCHEMA || self.interfaces != self.pod_record_version.interfaces_str()
        {
            return Err(invalid("run schema or interface version differs"));
        }
        if self.namespace == CLIENT_NAMESPACE
            || !crate::cube_pod_runner_v1::is_valid_token(&self.namespace)
            || !crate::cube_pod_runner_v1::is_valid_token(&self.run)
        {
            return Err(invalid("invalid training namespace or run id"));
        }
        if self.update_range != [0, self.update_range[1]]
            || self.update_range[1] == 0
            || self.pods_per_update != PODS_PER_UPDATE
            || self.train_sets != self.segment.train_sets()
            || Some(self.caps.max_stack_objects)
                != crate::cube_b_census_v1::A2_CAPS.max_stack_objects
            || self.workers == 0
        {
            return Err(invalid("invalid update plan or trained sets"));
        }
        if (self.label == "shakedown") != (self.namespace == "shakedown-pods") {
            return Err(invalid("the shakedown label and namespace must agree"));
        }
        if self.liveness != LIVENESS
            || self
                .pilot
                .switch
                .as_ref()
                .is_some_and(|switch| switch.update != 0)
        {
            return Err(invalid(
                "invalid watchdog liveness or nonboundary pilot switch",
            ));
        }
        m5::validate_smoke(self)?;
        if self.label != "shakedown"
            && self.label != M4_SMOKE_LABEL
            && matches!(self.pilot.initial, PilotSelection::Uniform)
        {
            return Err(invalid(
                "a non-shakedown run cannot start from a uniform-pilot lineage",
            ));
        }
        if self.namespace == M5_NAMESPACE {
            m5::validate_m5(self)?;
        } else if self.m5.is_some() {
            return Err(invalid("an M5 binding outside the m5-train namespace"));
        }
        Ok(())
    }

    fn total_updates(&self) -> u64 {
        self.update_range[1] - self.update_range[0]
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParameterSetState {
    pub parameters: Vec<u32>,
    pub first_moment: Vec<u32>,
    pub second_moment: Vec<u32>,
    pub adam_step: u64,
}

impl ParameterSetState {
    fn reset_optimizer(&mut self) {
        self.first_moment.fill(0);
        self.second_moment.fill(0);
        self.adam_step = 0;
    }

    fn validate(&self) -> Result<(), TrainingDriverError> {
        if self.parameters.len() != self.first_moment.len()
            || self.parameters.len() != self.second_moment.len()
        {
            return Err(invalid("parameter and Adam tensor lengths differ"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CubeModelState {
    pub build: ParameterSetState,
    pub pick: ParameterSetState,
    pub value: ParameterSetState,
}

impl CubeModelState {
    fn validate(&self) -> Result<(), TrainingDriverError> {
        self.build.validate()?;
        self.pick.validate()?;
        self.value.validate()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptimizerOutput {
    pub losses: BTreeMap<String, f64>,
    pub gradient_norms: BTreeMap<String, f64>,
    pub statistics: TrainingStatistics,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckpointPinReason {
    League,
    SegmentStart,
    SegmentEnd,
    DoseRead,
    OwnerView,
    ReadCandidate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeagueEntry {
    pub pin: String,
    pub path: String,
    pub segment: Segment,
    pub update: u64,
    pub head_updates: HeadUpdates,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub schema: String,
    pub model_identity: String,
    pub parameter_layout_sha256: String,
    pub card_index_sha256: Option<String>,
    pub cube_table_sha256: Option<String>,
    pub card_database_sha256: String,
    pub column_scales: Vec<u32>,
    pub dense_fields: Vec<String>,
    pub training_math: String,
    pub sampler: String,
    pub model: CubeModelState,
    pub league: Vec<LeagueEntry>,
    pub segment: Segment,
    pub run: String,
    /// The training namespace of an M5 checkpoint, which binds its provenance.
    /// Omitted outside M5, so D8 checkpoint bytes are unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub update: u64,
    pub constants: BTreeMap<String, u64>,
    pub lineage: Vec<LineageSegment>,
    pub pin_reasons: Vec<CheckpointPinReason>,
    pub boundary: Option<PickBoundary>,
    pub state_sha256: String,
    pub head_updates: HeadUpdates,
}

impl Checkpoint {
    fn new(
        config: &RunConfig,
        model: CubeModelState,
        league: Vec<LeagueEntry>,
        update: u64,
        lineage: Vec<LineageSegment>,
        pin_reasons: Vec<CheckpointPinReason>,
        head_updates: HeadUpdates,
    ) -> Result<Self, TrainingDriverError> {
        model.validate()?;
        let mut checkpoint = Self {
            schema: CHECKPOINT_SCHEMA.to_owned(),
            model_identity: config.metadata.model_identity.clone(),
            parameter_layout_sha256: config.metadata.parameter_layout_sha256.clone(),
            card_index_sha256: config.pins.card_index.clone(),
            cube_table_sha256: config.pins.cube_table.clone(),
            card_database_sha256: config.metadata.card_database_sha256.clone(),
            column_scales: config.metadata.column_scales.clone(),
            dense_fields: config.metadata.dense_fields.clone(),
            training_math: config.metadata.training_math.clone(),
            sampler: config.metadata.sampler.clone(),
            model,
            league,
            segment: config.segment,
            run: config.run.clone(),
            namespace: (config.namespace == M5_NAMESPACE).then(|| config.namespace.clone()),
            update,
            constants: config.metadata.constants.clone(),
            lineage,
            pin_reasons,
            boundary: config.boundary.clone(),
            state_sha256: String::new(),
            head_updates,
        };
        checkpoint.refresh_pin()?;
        Ok(checkpoint)
    }

    // The canonical compact JSON has the Rust field order, sorted map keys,
    // and an empty state_sha256 field. All model floats are encoded as integer bits.
    fn calculate_pin(&self) -> Result<String, TrainingDriverError> {
        let mut checkpoint = self.clone();
        checkpoint.state_sha256.clear();
        let mut bytes = b"mtg-kernel-cube-checkpoint-state/v1\0".to_vec();
        serde_json::to_writer(&mut bytes, &checkpoint)?;
        Ok(sha256_hex(&bytes))
    }

    fn refresh_pin(&mut self) -> Result<(), TrainingDriverError> {
        self.state_sha256 = self.calculate_pin()?;
        Ok(())
    }

    fn validate(&self) -> Result<(), TrainingDriverError> {
        if self.schema != CHECKPOINT_SCHEMA || self.state_sha256 != self.calculate_pin()? {
            return Err(invalid("checkpoint schema or state digest differs"));
        }
        self.model.validate()
    }
}

pub type LoadedCheckpointV1 = (Checkpoint, Arc<ModelV1>, Arc<ModelCardRowsV1>);

/// Loads an owner-view checkpoint from raw JSON bytes against external rows from a verified D1 table.
pub fn load_checkpoint_read_only_bytes_v1(
    bytes: &[u8],
    table: &CubeTableV1,
) -> Result<LoadedCheckpointV1, TrainingDriverError> {
    let checkpoint: Checkpoint = m5::strict_from_slice(bytes).map_err(as_damage)?;
    checkpoint.validate().map_err(as_damage)?;
    if checkpoint.card_index_sha256.as_deref() != Some(table.index_pin()) {
        return Err(invalid(
            "checkpoint card index pin differs from the supplied table",
        ));
    }
    if checkpoint.cube_table_sha256.as_deref() != Some(table.file_sha256()) {
        return Err(invalid(
            "checkpoint cube table pin differs from the supplied table",
        ));
    }
    // D1 checks the table's database identity against this same compiled registry.
    if checkpoint.card_database_sha256 != format!("{:016x}", crate::card_def::KERNEL_CARDDB_HASH) {
        return Err(invalid(
            "checkpoint card database pin differs from the compiled registry",
        ));
    }
    let rows = ModelCardRowsV1::with_registry_basics_v1(
        table.index().ids().to_vec(),
        table.vector_width(),
        table.scaled_rows().to_vec(),
        table.dense_columns().len(),
        table.dense_rows().to_vec(),
    )
    .map_err(|error| TrainingDriverError::Update(error.to_string()))?;
    let model = ModelV1::initialise_v1(rows.rows(), rows.table_width(), rows.dense_width(), 0)
        .map_err(|error| TrainingDriverError::Update(error.to_string()))?;
    if checkpoint.parameter_layout_sha256 != model_layout_pin(&model) {
        return Err(invalid(
            "checkpoint parameter layout differs from the supplied rows",
        ));
    }
    let (model, _) = checkpoint
        .model
        .restore(model, checkpoint.head_updates)
        .map_err(TrainingDriverError::Update)?;
    Ok((checkpoint, Arc::new(model), Arc::new(rows)))
}

/// PR4 round B3 (Neon findings 1 and 2): an input's bytes, read only once its
/// own metadata (lstat: no link followed) shows a regular file, so a link, a
/// folder or a FIFO is refused before any open, alike on every platform; an
/// absent path keeps its own NotFound error. The census files (`tripwire`) and
/// every checkpoint loaded by path (`load_real_checkpoint_v1` and below) go
/// through it, and since round B4 every store file the driver reads.
pub fn read_regular_file_v1(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    open_regular_file_v1(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// PR4 round B4: the read path's one open. `path` is opened for reading only
/// once its own metadata shows a regular file (as [`read_regular_file_v1`],
/// which reads through it); an absent path keeps its NotFound error.
pub fn open_regular_file_v1(path: impl AsRef<Path>) -> std::io::Result<File> {
    let path = path.as_ref();
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is not a regular file", path.display()),
        ));
    }
    File::open(path)
}

/// PR4 round B4: the read path's one listing. `path` is listed only once its
/// own metadata shows a directory, so a link (dangling or not), a file or a
/// FIFO standing there is refused before any listing, alike on every
/// platform; an absent path keeps its NotFound error.
pub fn read_directory_v1(path: impl AsRef<Path>) -> std::io::Result<fs::ReadDir> {
    let path = path.as_ref();
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("{} is not a directory", path.display()),
        ));
    }
    fs::read_dir(path)
}

/// Loads an owner-view checkpoint against external rows from a verified D1 table.
pub fn load_checkpoint_read_only_v1(
    path: &Path,
    table: &CubeTableV1,
) -> Result<LoadedCheckpointV1, TrainingDriverError> {
    let bytes = read_regular_file_v1(path)?;
    load_checkpoint_read_only_bytes_v1(&bytes, table)
}

#[cfg(feature = "eternal-fixtures")]
/// Writes a copy of `checkpoint` with updated `segment`, `run`, `update`, and
/// `head_updates`, re-sealed with D6's own state digest, for test fixtures.
pub fn write_marked_test_checkpoint_v1(
    path: &Path,
    checkpoint: &Checkpoint,
    segment: Segment,
    run: &str,
    update: u64,
    head_updates: HeadUpdates,
) -> Result<Checkpoint, TrainingDriverError> {
    let mut marked = checkpoint.clone();
    marked.segment = segment;
    marked.run = run.to_owned();
    marked.update = update;
    marked.head_updates = head_updates;
    marked.refresh_pin()?;
    fs::write(path, json_bytes(&marked)?)?;
    Ok(marked)
}

#[cfg(test)]
pub(crate) fn seat_package_fixture_checkpoint(
    directory: &Path,
    table: &CubeTableV1,
    lineage: Vec<LineageSegment>,
    heads: HeadUpdates,
) -> Checkpoint {
    let mut config = RunConfig::shakedown(directory, "k2", Segment::PickPhase);
    let model = ModelV1::initialise_v1(
        table.index().len(),
        table.vector_width(),
        table.dense_columns().len(),
        42,
    )
    .unwrap();
    let optimizer = Optimizer::new(&model);
    config.pins.card_index = Some(table.index_pin().to_owned());
    config.pins.cube_table = Some(table.file_sha256().to_owned());
    config.metadata.parameter_layout_sha256 = model_layout_pin(&model);
    config.metadata.card_database_sha256 = format!("{:016x}", crate::card_def::KERNEL_CARDDB_HASH);
    config.metadata.dense_fields = table
        .dense_columns()
        .iter()
        .map(|c| c.token.clone())
        .collect();
    config.metadata.column_scales = table.divisors().iter().map(|&d| d as u32).collect();
    Checkpoint::new(
        &config,
        CubeModelState::from_model(&model, &optimizer),
        Vec::new(),
        1,
        lineage,
        Vec::new(),
        heads,
    )
    .unwrap()
}

fn model_layout_pin(model: &ModelV1) -> String {
    model
        .parameter_layout_sha256()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateReceipt {
    pub before_state_sha256: String,
    pub after_state_sha256: String,
    pub segment: Segment,
    pub checkpoint_number: u64,
    pub sets_trained: TrainSets,
    pub pilot: PilotInfo,
    pub pods: Vec<u64>,
    pub execution: u8,
    pub void_execution_sha256: Option<String>,
    pub game_statistics: GameStatistics,
    pub first_watchdog_pod: Option<u64>,
    pub first_watchdog_game: Option<u32>,
    pub league_entries: Vec<String>,
    pub league_trained_pick_entries: usize,
    pub optimizer: OptimizerOutput,
    pub head_updates: HeadUpdates,
    pub workers: usize,
}

/// The state pins of an `update.json`, read without its other fields, so an
/// earlier receipt is held to nothing else (#1890).
#[derive(Deserialize)]
struct ReceiptStatePins {
    before_state_sha256: String,
    after_state_sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GameStatistics {
    pub halts_by_stop_kind_and_attempt: BTreeMap<String, BTreeMap<u8, u64>>,
    pub cap_hits_by_stop_kind_and_basics_band: BTreeMap<String, BTreeMap<String, u64>>,
    pub replays: u64,
}

impl GameStatistics {
    fn from_pods(pods: &[PodRecord]) -> Self {
        let mut statistics = Self::default();
        for pod in pods {
            for game in &pod.games {
                for attempt in &game.attempts {
                    statistics.replays += u64::from(attempt.attempt > 0);
                    let Some(kind) = crate::cube_b_census_v1::stop_kind(&attempt.end) else {
                        continue;
                    };
                    *statistics
                        .halts_by_stop_kind_and_attempt
                        .entry(kind.clone())
                        .or_default()
                        .entry(attempt.attempt)
                        .or_default() += 1;
                    if kind == "driver_decision_cap"
                        || kind.starts_with("physical_decision_cap_reached:")
                        || kind.starts_with("policy_step_cap_reached:")
                        || kind.starts_with("engine_halted:StackSizeCapExceeded:")
                    {
                        for &deck in &game.decks {
                            let basics = pod.decks[deck as usize]
                                .build_rows
                                .as_ref()
                                .expect("training decks have learned count rows")
                                .count
                                .chosen;
                            let band = match basics {
                                0 => "0",
                                1..=9 => "1-9",
                                10..=14 => "10-14",
                                15..=18 => "15-18",
                                19..=25 => "19-25",
                                26..=35 => "26-35",
                                _ => "36-40",
                            };
                            *statistics
                                .cap_hits_by_stop_kind_and_basics_band
                                .entry(kind.clone())
                                .or_default()
                                .entry(band.to_owned())
                                .or_default() += 1;
                        }
                    }
                }
            }
        }
        statistics
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommitManifest {
    pub batch_index: u64,
    pub files: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TripwireFiring {
    pub window: Option<u64>,
    pub rule: TripwireRule,
    pub games: u64,
    pub denominator: u64,
    pub observed_rate_bits: Option<u64>,
}

impl TripwireFiring {
    fn immediate(rule: TripwireRule) -> Self {
        Self {
            window: None,
            rule,
            games: 1,
            denominator: 0,
            observed_rate_bits: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessDeathEvidence {
    /// None when the runner exited before the first batch committed.
    pub last_committed_batch: Option<u64>,
    pub found_unix_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRecord {
    pub schema: String,
    pub kind: String,
    pub run: String,
    pub batch_index: u64,
    pub pod: Option<u64>,
    pub pairing: Option<u8>,
    pub game: Option<u32>,
    pub decks: Option<[u32; 2]>,
    pub attempts: Vec<StopAttemptReport>,
    pub hang: Option<bool>,
    pub first_watchdog_pod: Option<u64>,
    pub first_watchdog_game: Option<u32>,
    pub second_watchdog_pod: Option<u64>,
    pub second_watchdog_game: Option<u32>,
    pub firing: Option<TripwireFiring>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_death: Option<ProcessDeathEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub batch: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Published { update: u64 },
    Stopped { update: u64, kind: String },
    Paused { update: u64 },
    Completed,
}

fn update_name(update: u64) -> String {
    format!("update-{update:04}")
}

/// Directory sync is a no-op on Windows, which has no portable handle for it, so
/// power-loss durability of a rename there rests on the filesystem.
pub(crate) fn sync_directory(path: &Path) -> Result<(), TrainingDriverError> {
    #[cfg(test)]
    sync_log::record(path);
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Unit tests only: the directories this thread synced, in order (#1161
/// finding 4). Never compiled into a production build.
#[cfg(test)]
mod sync_log {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    thread_local! {
        static SYNCED: RefCell<Vec<PathBuf>> = const { RefCell::new(Vec::new()) };
    }

    pub(super) fn record(path: &Path) {
        SYNCED.with(|synced| synced.borrow_mut().push(path.to_path_buf()));
    }

    pub(super) fn take() -> Vec<PathBuf> {
        SYNCED.with(|synced| std::mem::take(&mut *synced.borrow_mut()))
    }
}

/// #1161 finding 4: creates `directory`, under the run `root`, if it is
/// missing, then syncs the parent of every component between `directory` and
/// `root` (`root` itself, then each directory down to `directory`'s parent),
/// outermost first, whether the component is new or not (round 2: an existing
/// directory is no proof that its entry is durable, after a crash or a failed
/// sync). The run root's own parent chain is synced when open takes the lock
/// ([`sync_parent_chain`]).
pub(crate) fn create_directory_durably(
    root: &Path,
    directory: &Path,
) -> Result<(), TrainingDriverError> {
    let relative = directory
        .strip_prefix(root)
        .map_err(|_| invalid("a store directory lies outside its run root"))?;
    fs::create_dir_all(directory)?;
    let mut parent = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(component) = components.next() {
        sync_directory(&parent)?;
        if components.peek().is_some() {
            parent.push(component);
        }
    }
    Ok(())
}

/// M5 PR4: [`create_directory_durably`] for the launcher's calibration and
/// read stages, which follow #1161's v3 rules in their own folders.
pub fn create_store_directory_durably(
    root: &Path,
    directory: &Path,
) -> Result<(), TrainingDriverError> {
    create_directory_durably(root, directory)
}

/// M5 PR4: the store's own directory sync (fsync on Unix, a documented no-op
/// on Windows; #1161 ruling 2), for the launcher's calibration and read stages.
pub fn sync_store_directory(path: &Path) -> Result<(), TrainingDriverError> {
    sync_directory(path)
}

/// #1161 finding 4 (round 2): syncs every ancestor of the run root, outermost
/// first, so the root's entry and each entry above it are durable whether or
/// not this process created them.
fn sync_parent_chain(root: &Path) -> Result<(), TrainingDriverError> {
    let ancestors: Vec<&Path> = root
        .ancestors()
        .skip(1)
        .map(|ancestor| {
            if ancestor.as_os_str().is_empty() {
                Path::new(".")
            } else {
                ancestor
            }
        })
        .collect();
    for ancestor in ancestors.into_iter().rev() {
        sync_directory(ancestor)?;
    }
    Ok(())
}

/// The final name a publisher staging file stands for: `publish_fresh_bytes`
/// stages `<final>` as `.<final>.tmp-<pid>-<seq>` in the same directory. None
/// for any other name. PR4 round A3 item 6: also the M5 readers' one rule
/// for the publisher's debris beside a verified receipt.
pub fn published_stage_target(name: &str) -> Option<&str> {
    let (target, suffix) = name.strip_prefix('.')?.rsplit_once(".tmp-")?;
    let (pid, seq) = suffix.split_once('-')?;
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    (!target.is_empty() && digits(pid) && digits(seq)).then_some(target)
}

/// Whether `name` is a `replace_bytes` staging file, `.replace-<pid>-<seq>`.
fn is_replace_stage(name: &str) -> bool {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    name.strip_prefix(".replace-")
        .and_then(|rest| rest.split_once('-'))
        .is_some_and(|(pid, seq)| digits(pid) && digits(seq))
}

fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), TrainingDriverError> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}

fn publish_bytes(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), TrainingDriverError> {
    if path.try_exists()? {
        if read_regular_file_v1(path)? == bytes {
            return Ok(());
        }
        return Err(invalid(format!(
            "immutable file differs: {}",
            path.display()
        )));
    }
    publish_fresh_bytes(root, path, bytes)
}

/// #1161 round 5 item 4: a fresh staging name in `parent`, `name(seq)` for
/// the next sequence number whose name no directory entry holds (by link
/// metadata). Staging debris left by an earlier process under a reused
/// process id is skipped, never fatal.
fn fresh_stage_name(
    parent: &Path,
    name: impl Fn(u64) -> String,
) -> Result<String, TrainingDriverError> {
    loop {
        let stage = name(TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed));
        match fs::symlink_metadata(parent.join(&stage)) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(stage),
            Err(error) => return Err(error.into()),
        }
    }
}

/// Publishes `bytes` at the free name `path`. It stages them in the same
/// directory under a fresh `.<name>.tmp-<pid>-<seq>`, created new; a name
/// taken in between is skipped for the next one (#1161 round 5 item 4).
fn publish_fresh_bytes(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), TrainingDriverError> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("published file has no parent"))?;
    create_directory_durably(root, parent)?;
    let captured = capture_existing_publication_parent_v1(parent).map_err(io_error)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| invalid("invalid published file name"))?;
    let pid = std::process::id();
    loop {
        let stage = fresh_stage_name(parent, |seq| format!(".{name}.tmp-{pid}-{seq}"))?;
        match publish_new_bytes_v1(&captured, stage, name, bytes) {
            Ok(_) => return Ok(()),
            Err(error) if error.kind() == DurablePublicationErrorKindV1::StageCollision => {}
            Err(error) => return Err(io_error(error)),
        }
    }
}

/// Replaces `path` with `bytes`: staged in the same directory under a fresh
/// `.replace-<pid>-<seq>`, created new (a name taken in between is skipped,
/// #1161 round 5 item 4), synced, then renamed over `path`.
fn replace_bytes(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), TrainingDriverError> {
    let parent = path
        .parent()
        .ok_or_else(|| invalid("replacement has no parent"))?;
    create_directory_durably(root, parent)?;
    let pid = std::process::id();
    let (stage, mut file) = loop {
        let stage = parent.join(fresh_stage_name(parent, |seq| {
            format!(".replace-{pid}-{seq}")
        })?);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage)
        {
            Ok(file) => break (stage, file),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    };
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&stage, path)?;
    sync_directory(parent)
}

fn persist_gate(
    config: &mut RunConfig,
    root: &Path,
    pin: &PilotPin,
) -> Result<(), TrainingDriverError> {
    let switch = config
        .pilot
        .switch
        .as_mut()
        .ok_or_else(|| invalid("the run has no pilot switch"))?;
    if switch.gate.as_ref().is_some_and(|saved| saved != pin) {
        return Err(invalid("the gate pin is already fixed"));
    }
    publish_bytes(root, &root.join("gate-pin.json"), &json_bytes(pin)?)?;
    if switch.gate.is_none() {
        switch.gate = Some(pin.clone());
        if let Err(error) = replace_bytes(root, &root.join("run.json"), &json_bytes(config)?) {
            config.pilot.switch.as_mut().unwrap().gate = None;
            return Err(error);
        }
    }
    Ok(())
}

fn check_published_pilot(
    schedule: &PilotSchedule,
    update: u64,
    recorded: &PilotInfo,
) -> Result<(), TrainingDriverError> {
    let expected = match schedule.at(update) {
        Some(PilotSelection::Uniform) => PilotInfo::uniform(),
        Some(PilotSelection::Checkpoint { pin }) => PilotInfo {
            kind: PilotKind::Checkpoint,
            pin: Some(pin.checkpoint_sha256),
            decoding: pin.decoding,
        },
        None => return Err(invalid("published update has no pinned pilot")),
    };
    if expected != *recorded {
        return Err(invalid("published update pilot differs from the run plan"));
    }
    Ok(())
}

fn check_run_plan(saved: &RunConfig, proposed: &RunConfig) -> Result<(), TrainingDriverError> {
    if saved.namespace != proposed.namespace
        || saved.run != proposed.run
        || saved.segment != proposed.segment
        || saved.update_range != proposed.update_range
        || saved.label != proposed.label
        || saved.train_sets != proposed.train_sets
        || saved.pods_per_update != proposed.pods_per_update
        || saved.caps != proposed.caps
        || saved.pins != proposed.pins
        || saved.launch_pins != proposed.launch_pins
        || saved.manifest_prefix_sha256 != proposed.manifest_prefix_sha256
        || saved.platform != proposed.platform
        || saved.host != proposed.host
        || saved.build_profile != proposed.build_profile
        || ((proposed.host.is_some() || proposed.namespace == M5_NAMESPACE)
            && saved.workers != proposed.workers)
        || saved.metadata != proposed.metadata
        || saved.tripwire_window_games != proposed.tripwire_window_games
        || saved.tripwire != proposed.tripwire
        || saved.marks != proposed.marks
        || saved.liveness != proposed.liveness
        || saved.boundary != proposed.boundary
        || saved.continues != proposed.continues
        || saved.host_loss_policy != proposed.host_loss_policy
        || saved.pilot_sample_denom != proposed.pilot_sample_denom
        || saved.pod_record_version != proposed.pod_record_version
        || !m5::compatible_binding(&saved.m5, &proposed.m5)
        || !saved.pilot.compatible_resume(&proposed.pilot)
    {
        return Err(invalid("resume changed a run pin, plan or tripwire mode"));
    }
    Ok(())
}

/// The run.json fields an open derives before publishing: the layout pin, the
/// tripwire mode (M5 keeps Full only with a matching baseline and refuses
/// otherwise; other runs keep Full only with matching pins, else Q9) and the
/// window sizes. `open_from_state` and `TrainingDriver::planned_run_json`
/// share it, so a plan scans the bytes an open will publish (refinement 7).
fn derive_published_fields(
    config: &mut RunConfig,
    layout: &str,
) -> Result<(), TrainingDriverError> {
    let layout = layout.to_owned();
    if config.metadata.parameter_layout_sha256.is_empty() {
        config.metadata.parameter_layout_sha256 = layout;
    } else if config.metadata.parameter_layout_sha256 != layout {
        return Err(invalid(
            "configured parameter layout differs from the model",
        ));
    }
    config.validate()?;
    let m5_namespace = config.namespace == M5_NAMESPACE;
    let keep_full = match &config.tripwire {
        // D11.2 item 5 and D11.6 item 5: M5 runs in Full mode from game 0; a
        // mismatched baseline is refused, never downgraded to Q9.
        TripwireMode::Full { baseline } if m5_namespace => {
            if !m5::m5_baseline_matches(config, baseline) {
                return Err(invalid(
                    "the M5 census baseline differs from the run's build record or fence",
                ));
            }
            true
        }
        TripwireMode::Full { baseline } => baseline.matches(&config.pins),
        _ => false,
    };
    if !keep_full {
        config.tripwire = TripwireMode::Q9;
    }
    let scheduled_games = config.update_range[1]
        .checked_mul(PODS_PER_UPDATE * crate::cube_pod_runner_v1::TRAINING_POD_GAMES as u64)
        .ok_or_else(|| invalid("scheduled game count overflow"))?;
    let window_sizes = tripwire_window_sizes(scheduled_games);
    if !config.tripwire_window_games.is_empty() && config.tripwire_window_games != window_sizes {
        return Err(invalid(
            "tripwire window layout differs from the update range",
        ));
    }
    config.tripwire_window_games = window_sizes;
    Ok(())
}

/// Refinement 7: refuses bytes that name `host` (case-insensitive), in the raw
/// text and in every decoded string and key of strict JSON.
fn refuse_host_text(
    what: &str,
    bytes: &[u8],
    host: Option<&str>,
) -> Result<(), TrainingDriverError> {
    fn names(value: &Value, host: &str) -> bool {
        match value {
            Value::String(text) => text.to_ascii_lowercase().contains(host),
            Value::Array(items) => items.iter().any(|item| names(item, host)),
            Value::Object(fields) => fields
                .iter()
                .any(|(key, item)| key.to_ascii_lowercase().contains(host) || names(item, host)),
            _ => false,
        }
    }
    let decoded: Value = m5::strict_from_slice(bytes)?;
    let Some(host) = host.map(|host| host.trim().to_ascii_lowercase()) else {
        return Ok(());
    };
    if !host.is_empty()
        && (String::from_utf8_lossy(bytes)
            .to_ascii_lowercase()
            .contains(&host)
            || names(&decoded, &host))
    {
        return Err(invalid(format!(
            "{what} names this run's host; host identity never enters hashed bytes"
        )));
    }
    Ok(())
}

/// What a pick phase inherits from its completed builder: the boundary, the
/// builder's run directory, and the league snapshots `verified_league` checked
/// (relative path and exact bytes), which are the ones copied.
type PickInheritance<'a> = (Inherited, &'a Path, Vec<(String, Vec<u8>)>);

/// League snapshots by relative path, with their verified bytes.
type SnapshotBytes = Vec<(String, Vec<u8>)>;

/// Round 21 finding 1: every league snapshot `league` names, read once from
/// `builder_root` and checked before anything is written for a pick phase:
/// strict JSON, a valid checkpoint whose state is the entry's pin, and, for a
/// snapshot an update published, the very bytes that update's commit pins.
/// Returns those bytes, which are the ones copied.
fn verified_league(
    builder_root: &Path,
    league: &[LeagueEntry],
    host: Option<&str>,
) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
    let mut verified = Vec::new();
    for entry in league {
        let bytes = read_regular_file_v1(builder_root.join(&entry.path))?;
        let snapshot: Checkpoint = m5::strict_from_slice(&bytes).map_err(as_damage)?;
        snapshot.validate().map_err(as_damage)?;
        // Round 23 (audit #11): exactly the canonical writer's bytes, so a valid
        // prefix (say, without its final LF) is refused rather than copied.
        if bytes != json_bytes(&snapshot)? {
            return Err(damaged(format!(
                "league snapshot {} differs from its canonical bytes",
                entry.path
            )));
        }
        if snapshot.state_sha256 != entry.pin {
            return Err(damaged(format!(
                "league snapshot {} differs from its pin",
                entry.path
            )));
        }
        if let Some(batch) = entry.update.checked_sub(1) {
            let update = builder_root.join("updates").join(update_name(batch));
            let commit = read_commit(&update, batch, true, host)?
                .ok_or_else(|| damaged("a league snapshot's update has no valid commit"))?;
            if commit.files.get("league.json") != Some(&sha256_hex(&bytes)) {
                return Err(damaged(format!(
                    "league snapshot {} differs from its committed bytes",
                    entry.path
                )));
            }
        }
        verified.push((entry.path.clone(), bytes));
    }
    Ok(verified)
}

/// PR5 round 2 (finding 1; rulings round 2 item 1): the roster `league` that
/// `config`'s run carries, each snapshot checked against the run that produced
/// it, and its verified bytes in roster order, as [`verified_league`] returns
/// them. A roster carries across segments unchanged (D11.5): a pick phase or a
/// continuation starts with the roster of its checkpoint 0, inherited from its
/// predecessor in the same lineage root (the builder its `boundary` names, the
/// run its `continues` names), and appends its own snapshots. Update numbers
/// repeat across runs, so a snapshot is matched to its producing run by its
/// place in the roster and by the run, segment, update and head counts it
/// records, and is checked against that run's commit, never by its number
/// alone. An inherited snapshot's copy here must be, byte for byte, the bytes
/// its producing run committed (checked recursively). A builder's checkpoint-0
/// snapshot has no commit: it must be that builder's own snapshot of the model
/// its checkpoint 0 publishes.
///
/// PR5 round 4 (finding 4): the recursion is bounded. A builder starts its
/// roster and names no predecessor; an M5 run's predecessor is the phase before
/// its own (K2 continues K1, K1 picks after B1, B1 inherits nothing); and no
/// run's predecessors may return to a run already on the chain.
fn verified_league_by_origin(
    config: &RunConfig,
    league: &[LeagueEntry],
    host: Option<&str>,
) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
    verified_league_on_chain(config, league, host).map_err(Into::into)
}

/// [`verified_league_by_origin`], each failure attributed (round 4, finding 1)
/// to the run whose files it read: a run's own store, or the predecessor whose
/// run.json is read or whose snapshots are verified one level down.
///
/// PR5 round 5 (finding 3): the chain is walked iteratively, with no recursion
/// and no depth limit. The descent checks each run (a builder names no
/// predecessor; checkpoint 0's roster prefix; the predecessor's identity,
/// segment, namespace and M5 phase and lineage; no run twice, by the visited
/// run ids) and keeps one frame per inheriting run. The chain's start verifies
/// its own snapshots; then, unwinding the frames from the start, each run's
/// copies must be the producing runs' committed bytes and its own snapshots
/// its own. The checks and their order are the recursive walk's.
fn verified_league_on_chain(
    config: &RunConfig,
    league: &[LeagueEntry],
    host: Option<&str>,
) -> Result<Vec<(String, Vec<u8>)>, ContinuationError> {
    /// A run that inherits part of its roster: its plan and its own entries.
    struct Frame {
        config: RunConfig,
        own: Vec<LeagueEntry>,
    }
    let mut frames: Vec<Frame> = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    let mut current = config.clone();
    let mut roster = league.to_vec();
    let mut verified = loop {
        let this = predecessor_of(&current.run);
        let root = &current.root;
        visited.insert(current.run.clone());
        if current.segment == Segment::BuilderOnly && Inherited::present(&current) {
            return Err(this(damaged(format!(
                "builder {} names a predecessor; a builder inherits nothing",
                current.run
            ))));
        }
        let Some(inherited) = Inherited::of(&current) else {
            if Inherited::present(&current) {
                return Err(this(invalid("a run carries one boundary kind")));
            }
            let verified = verified_league(root, &roster, host).map_err(&this)?;
            check_produced_by(&current, &roster, &verified).map_err(&this)?;
            break verified;
        };
        let initial: Checkpoint =
            read_json(&root.join("initial/checkpoint.json")).map_err(&this)?;
        initial.validate().map_err(as_damage).map_err(&this)?;
        let carried = initial.league.as_slice();
        if roster.len() < carried.len() || roster[..carried.len()] != *carried {
            return Err(this(damaged(
                "the league does not extend the roster its checkpoint 0 inherited",
            )));
        }
        let predecessor_run = match &inherited {
            Inherited::Pick(boundary) => boundary.builder_run.clone(),
            Inherited::Continue(continues) => continues.run.clone(),
        };
        let lineage_root = root
            .parent()
            .ok_or_else(|| this(invalid("a run root lies in its lineage root")))?;
        if visited.contains(&predecessor_run) {
            return Err(this(damaged(format!(
                "{}'s predecessor {predecessor_run} is already on its roster's chain",
                current.run
            ))));
        }
        let that = predecessor_of(&predecessor_run);
        let mut predecessor: RunConfig =
            read_json(&lineage_root.join(&predecessor_run).join("run.json")).map_err(&that)?;
        predecessor.root = lineage_root.join(&predecessor_run);
        let want_segment = match &inherited {
            Inherited::Pick(_) => Segment::BuilderOnly,
            Inherited::Continue(_) => Segment::PickPhase,
        };
        // The same lineage: an M5 predecessor is the lineage's own B1 (before
        // K1) or K1 (before K2), under the same binding lineage, and (round 4,
        // finding 4) only K1 picks after a builder and only K2 continues, so
        // each step goes to the phase before.
        let same_lineage = match (&current.m5, &predecessor.m5) {
            (Some(mine), Some(theirs)) => {
                let (own, phase) = match &inherited {
                    Inherited::Pick(_) => (m5::M5Phase::K1, m5::M5Phase::B1),
                    Inherited::Continue(_) => (m5::M5Phase::K2, m5::M5Phase::K1),
                };
                mine.lineage == theirs.lineage
                    && current.run == m5::m5_run_id(own, mine.lineage)
                    && predecessor_run == m5::m5_run_id(phase, mine.lineage)
            }
            (None, None) => true,
            _ => false,
        };
        if predecessor.run != predecessor_run
            || predecessor.segment != want_segment
            || predecessor.namespace != current.namespace
            || !same_lineage
        {
            return Err(that(damaged(format!(
                "{}'s predecessor {predecessor_run} is not the run its boundary names in this lineage",
                current.run
            ))));
        }
        let own = roster.split_off(carried.len());
        // The attribution of this level borrows `current`, which steps down.
        drop(this);
        frames.push(Frame {
            config: std::mem::replace(&mut current, predecessor),
            own,
        });
    };
    while let Some(Frame { config, own }) = frames.pop() {
        let this = predecessor_of(&config.run);
        // The copies this run holds are the producing runs' committed bytes.
        for (path, bytes) in &verified {
            let copy = read_regular_file_v1(config.root.join(path))
                .map_err(TrainingDriverError::from)
                .map_err(&this)?;
            if copy != *bytes {
                return Err(this(damaged(format!(
                    "inherited league snapshot {path} differs from its producing run's bytes"
                ))));
            }
        }
        let own_verified = verified_league(&config.root, &own, host).map_err(&this)?;
        check_produced_by(&config, &own, &own_verified).map_err(&this)?;
        verified.extend(own_verified);
    }
    Ok(verified)
}

/// Each of `entries`, verified as `verified`, is a snapshot `config`'s run
/// produced: the run, segment, update and head counts its bytes record are the
/// entry's and this run's. A builder's checkpoint-0 snapshot is its own
/// snapshot of the model its published checkpoint 0 carries.
fn check_produced_by(
    config: &RunConfig,
    entries: &[LeagueEntry],
    verified: &[(String, Vec<u8>)],
) -> Result<(), TrainingDriverError> {
    for (entry, (path, bytes)) in entries.iter().zip(verified) {
        let snapshot: Checkpoint = m5::strict_from_slice(bytes).map_err(as_damage)?;
        if snapshot.run != config.run
            || snapshot.segment != config.segment
            || entry.segment != config.segment
            || snapshot.update != entry.update
            || snapshot.head_updates != entry.head_updates
        {
            return Err(damaged(format!(
                "league snapshot {path} was not produced by {} at update {}",
                config.run, entry.update
            )));
        }
        if entry.update == 0 {
            let initial: Checkpoint = read_json(&config.root.join("initial/checkpoint.json"))?;
            initial.validate().map_err(as_damage)?;
            if config.segment != Segment::BuilderOnly
                || json_bytes(&initial.model)? != json_bytes(&snapshot.model)?
            {
                return Err(damaged(format!(
                    "league snapshot {path} is not {}'s own checkpoint-0 snapshot",
                    config.run
                )));
            }
        }
    }
    Ok(())
}

/// The league snapshot and checkpoint 0 a fresh builder open writes, as
/// `open_from_state` builds them (its league is empty, so the snapshot of the
/// new checkpoint is written and pinned before checkpoint 0 is published).
fn planned_initial_files_from(
    mut config: RunConfig,
    model: &ModelV1,
    optimizer: &Optimizer,
) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
    derive_published_fields(&mut config, &model_layout_pin(model))?;
    let mut checkpoint = Checkpoint::new(
        &config,
        CubeModelState::from_model(model, optimizer),
        Vec::new(),
        0,
        Vec::new(),
        pin_reasons(&config, 0),
        optimizer.head_updates,
    )?;
    let entry = league_entry(&config.root, &checkpoint)?;
    let snapshot = json_bytes(&checkpoint)?;
    checkpoint.league.push(entry.clone());
    checkpoint.refresh_pin()?;
    Ok(vec![
        (entry.path, snapshot),
        (
            "initial/checkpoint.json".to_owned(),
            json_bytes(&checkpoint)?,
        ),
    ])
}

/// Whether the store directory `path` exists, by its own metadata: NotFound is
/// false; a link (dangling or not) or a non-directory is an I/O error, never
/// "absent" (refinement 7).
fn store_directory(path: &Path) -> Result<bool, TrainingDriverError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(true),
        Ok(_) => Err(TrainingDriverError::Io(format!(
            "{} is a link or not a directory",
            path.display()
        ))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// #1161 round 4 item 1: a store holds no links. Under the lock, before open
/// reads anything else, the run root and every entry under it are inspected
/// by their own metadata, never followed, in sorted name order. A symlink, a
/// junction or any other reparse point, at any level, is damage, named by its
/// path under the run root.
fn refuse_store_links(root: &Path) -> Result<(), TrainingDriverError> {
    let root = &store_root(root)?;
    if is_link(&fs::symlink_metadata(root)?) {
        return Err(damaged("the run root is a link"));
    }
    refuse_links_under(root, root)
}

/// #1161 round 6 item 2, round 7: the one spelling of a run root, used for
/// every link check and, from the top of open on, for everything else. Its
/// trailing separators and terminal `.` components are trimmed from the
/// supplied spelling itself, textually, and its filesystem root (a prefix and
/// root separator) is never cut. Nothing is rebuilt from components: pushing
/// an interior component that looks like a drive (`D:other`) would replace
/// the whole path. (Untrimmed, a lookup of `root/` or `root/.` resolves a
/// root that is a link before the check.)
///
/// Round 8: on Unix a spelling that starts with exactly two slashes keeps
/// both, since POSIX gives `//` an implementation-defined meaning.
#[cfg(unix)]
fn store_root(root: &Path) -> Result<PathBuf, TrainingDriverError> {
    use std::os::unix::ffi::OsStrExt;
    let bytes = root.as_os_str().as_bytes();
    let keep = if bytes.starts_with(b"//") && bytes.get(2) != Some(&b'/') {
        2
    } else {
        root_part_len(root, |text| text.as_bytes().len())
    };
    let end = trimmed_root_len(bytes, keep, |byte| byte == b'/', b'.');
    Ok(PathBuf::from(std::ffi::OsStr::from_bytes(&bytes[..end])))
}

/// `store_root` on Windows, over the spelling's UTF-16 units, where `\` and
/// `/` both separate.
///
/// #1161 rounds 8 and 9: a root that starts with a verbatim (`\\?\`) or
/// device (`\\.\`) marker is checked as text by `marked_root_len`, never
/// through `Path` parsing.
#[cfg(windows)]
fn store_root(root: &Path) -> Result<PathBuf, TrainingDriverError> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let units: Vec<u16> = root.as_os_str().encode_wide().collect();
    let separator = |unit: u16| unit == u16::from(b'\\') || unit == u16::from(b'/');
    let marked = units.len() >= 4
        && separator(units[0])
        && separator(units[1])
        && (units[2] == u16::from(b'?') || units[2] == u16::from(b'.'))
        && separator(units[3]);
    let end = if marked {
        4 + marked_root_len(&units[4..])?
    } else {
        let keep = root_part_len(root, |text| text.encode_wide().count()).min(units.len());
        trimmed_root_len(&units, keep, separator, u16::from(b'.'))
    };
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&units[..end])))
}

/// #1161 rounds 8 and 9: the spelling after a verbatim or device marker
/// (either separator counts in the marker, failing closed), as UTF-16 text,
/// with no `Path` or component parsing. Windows does not normalise such a
/// spelling the way it does other paths, so `\\?\C:\runs\b1/.` is not
/// `\\?\C:\runs\b1`, and Rust would read the `/` of `\\.\C:/runs\b1` as a
/// root separator. Any `/`, and any `.` or `..` element (splitting on `\` by
/// hand), is refused as invalid before any I/O. Otherwise only trailing `\`
/// is trimmed, never into the volume (`C:\`) or share (`UNC\server\share\`)
/// at its start. Returns the trimmed length of `rest`.
#[cfg(windows)]
fn marked_root_len(rest: &[u16]) -> Result<usize, TrainingDriverError> {
    let backslash = u16::from(b'\\');
    let dot = u16::from(b'.');
    let elements: Vec<&[u16]> = rest.split(|unit| *unit == backslash).collect();
    let dotted = elements.iter().any(|element| {
        matches!(element, [one] if *one == dot)
            || matches!(element, [one, two] if *one == dot && *two == dot)
    });
    if rest.contains(&u16::from(b'/')) || dotted {
        return Err(invalid(
            "a verbatim or device run root holds a `/`, `.` or `..`, which Windows takes literally",
        ));
    }
    let unc = elements.first().is_some_and(|first| {
        first.len() == 3
            && first.iter().zip(b"UNC").all(|(unit, letter)| {
                u8::try_from(*unit).is_ok_and(|byte| byte.to_ascii_uppercase() == *letter)
            })
    });
    let keep = if unc {
        if elements.len() < 3 {
            rest.len()
        } else {
            elements[..3].iter().map(|element| element.len() + 1).sum()
        }
    } else {
        elements.first().map_or(0, |volume| volume.len() + 1)
    };
    let mut end = rest.len();
    while end > keep && rest[end - 1] == backslash {
        end -= 1;
    }
    Ok(end)
}

/// Elsewhere the spelling is kept as supplied.
#[cfg(not(any(unix, windows)))]
fn store_root(root: &Path) -> Result<PathBuf, TrainingDriverError> {
    Ok(root.to_path_buf())
}

/// The length, in `len`'s units, of the filesystem root at the start of
/// `root`'s spelling: its prefix (a drive, a UNC share, a verbatim prefix)
/// and the root separator after it, if any. Trimming never cuts into it.
#[cfg(any(unix, windows))]
fn root_part_len(root: &Path, len: impl Fn(&std::ffi::OsStr) -> usize) -> usize {
    let mut components = root.components().peekable();
    let mut keep = 0;
    if let Some(std::path::Component::Prefix(prefix)) = components.peek() {
        keep = len(prefix.as_os_str());
        components.next();
    }
    if let Some(std::path::Component::RootDir) = components.next() {
        keep += 1;
    }
    keep
}

/// How many of `units` remain once trailing separators and terminal `.`
/// components (a `.` right after a separator) are trimmed, repeatedly,
/// without cutting into the first `keep` units.
#[cfg(any(unix, windows))]
fn trimmed_root_len<T: Copy + PartialEq>(
    units: &[T],
    keep: usize,
    separator: impl Fn(T) -> bool,
    dot: T,
) -> usize {
    let mut end = units.len();
    loop {
        let start = end;
        while end > keep && separator(units[end - 1]) {
            end -= 1;
        }
        if end > keep && end >= 2 && units[end - 1] == dot && separator(units[end - 2]) {
            end -= 1;
        }
        if end == start {
            return end;
        }
    }
}

fn refuse_links_under(root: &Path, directory: &Path) -> Result<(), TrainingDriverError> {
    let mut names = read_directory_v1(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    for name in names {
        let path = directory.join(name);
        let metadata = fs::symlink_metadata(&path)?;
        if is_link(&metadata) {
            return Err(damaged(format!(
                "the store holds a link: {}",
                path.strip_prefix(root).unwrap_or(&path).display()
            )));
        }
        if metadata.is_dir() {
            refuse_links_under(root, &path)?;
        }
    }
    Ok(())
}

/// #1161 round 5 item 2: `path`, under the run `root`, by link metadata and
/// never followed: the root itself, then each component down to `path`. A
/// link at any of them is damage, named; None when one of them is missing.
fn unlinked_entry(root: &Path, path: &Path) -> Result<Option<fs::Metadata>, TrainingDriverError> {
    let root = &store_root(root)?;
    let relative = path
        .strip_prefix(root)
        .map_err(|_| invalid("a store path lies outside its run root"))?;
    let mut current = root.to_path_buf();
    let mut metadata = match fs::symlink_metadata(&current) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if is_link(&metadata) {
        return Err(damaged("the run root is a link"));
    }
    for component in relative.components() {
        current.push(component);
        metadata = match fs::symlink_metadata(&current) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        if is_link(&metadata) {
            return Err(damaged(format!(
                "the store holds a link: {}",
                current.strip_prefix(root).unwrap_or(&current).display()
            )));
        }
    }
    Ok(Some(metadata))
}

/// #1161 round 6 item 1: the verified `O_NOFOLLOW` value of a Unix target, by
/// its `target_os` and `target_arch` (as `std::env::consts` names them), from
/// the Linux uapi and BSD headers. Any other target has none.
#[cfg(any(unix, test))]
fn unix_no_follow_flag(os: &str, arch: &str) -> Option<i32> {
    match (os, arch) {
        ("linux", "x86_64" | "x86" | "riscv64" | "s390x" | "loongarch64") => Some(0o400000),
        ("linux", "aarch64" | "arm" | "powerpc" | "powerpc64") => Some(0o100000),
        ("macos" | "ios" | "freebsd" | "netbsd" | "openbsd" | "dragonfly", _) => Some(0x100),
        _ => None,
    }
}

/// #1161 round 6 item 1: a target with no verified way to open the run lock
/// without following a link fails closed, before any open.
#[cfg(any(not(windows), test))]
fn unsupported_no_follow(os: &str, arch: &str) -> TrainingDriverError {
    invalid(format!(
        "unsupported target {os}/{arch}: no verified way to open the run lock without following a link"
    ))
}

/// The verified `O_NOFOLLOW` of a Unix target, or the unsupported-target error.
#[cfg(any(unix, test))]
fn verified_no_follow_flag(os: &str, arch: &str) -> Result<i32, TrainingDriverError> {
    unix_no_follow_flag(os, arch).ok_or_else(|| unsupported_no_follow(os, arch))
}

/// #1161 round 5 item 2, round 6 item 1: sets up an open that never follows a
/// link at the final name, or refuses before any open. On Unix the target's
/// verified `O_NOFOLLOW` refuses a link, and a target without one is refused.
#[cfg(unix)]
fn open_no_follow(options: &mut fs::OpenOptions) -> Result<(), TrainingDriverError> {
    use std::os::unix::fs::OpenOptionsExt;
    options.custom_flags(verified_no_follow_flag(
        std::env::consts::OS,
        std::env::consts::ARCH,
    )?);
    Ok(())
}

/// #1161 round 5 item 2: on Windows the reparse point itself is opened
/// (`FILE_FLAG_OPEN_REPARSE_POINT`), never its target, and the caller refuses
/// it by the handle's metadata.
#[cfg(windows)]
fn open_no_follow(options: &mut fs::OpenOptions) -> Result<(), TrainingDriverError> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    Ok(())
}

/// #1161 round 6 item 1: any other target has no verified way, and refuses.
#[cfg(not(any(unix, windows)))]
fn open_no_follow(_options: &mut fs::OpenOptions) -> Result<(), TrainingDriverError> {
    Err(unsupported_no_follow(
        std::env::consts::OS,
        std::env::consts::ARCH,
    ))
}

/// Whether `metadata` (not followed) is a link: a symlink, or on Windows any
/// reparse point (a junction included), as the publisher's parent capture
/// refuses them.
fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn json_bytes<T: Serialize>(value: &T) -> Result<Vec<u8>, TrainingDriverError> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Refinement 6: every driver JSON read refuses duplicate member names.
fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Result<T, TrainingDriverError> {
    m5::strict_from_slice(&read_regular_file_v1(path)?).map_err(as_damage)
}

/// The first ledger record that does not parse (a torn write, repaired by
/// replacement); a failed read is an error, never "torn" (refinement 6).
fn torn_stop(paths: &[PathBuf]) -> Result<Option<PathBuf>, TrainingDriverError> {
    for path in paths {
        match read_json::<StopRecord>(path) {
            Ok(_) => {}
            Err(TrainingDriverError::Io(message)) => return Err(TrainingDriverError::Io(message)),
            Err(_) => return Ok(Some(path.clone())),
        }
    }
    Ok(None)
}

/// Whether `path` is a regular file by its own metadata (PR4 round B4: no
/// link followed): NotFound is false, and anything else standing there (a
/// link, a folder, a FIFO) or a failed lookup is an error, never "absent"
/// (refinement 6).
fn regular_file(path: &Path) -> Result<bool, TrainingDriverError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_file() => Ok(true),
        Ok(_) => Err(damaged(format!("{} is not a regular file", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The digest a pruned checkpoint left in `checkpoint.pruned`, if any.
fn pruned_digest(update: &Path) -> Result<Option<String>, TrainingDriverError> {
    match read_regular_file_v1(update.join("checkpoint.pruned")) {
        Ok(saved) => String::from_utf8(saved)
            .map(Some)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error).into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn stop_directory(root: &Path) -> PathBuf {
    root.join("stops")
}

/// A ledger record name exactly as the writer formats it (#1161 round 3
/// finding 6): the index it parses as must format back to the same name, so
/// `stop-00000.json` is not a record name.
fn is_stop_record_name(name: &str) -> bool {
    name.strip_prefix("stop-")
        .and_then(|rest| rest.strip_suffix(".json"))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse::<usize>().ok())
        .is_some_and(|index| stop_record_name(index) == name)
}

/// The record a `stop-NNNN.<suffix>` name belongs to, if it is well formed.
fn stop_record_of(name: &str, suffix: &str) -> Option<String> {
    let record = format!("{}.json", name.strip_suffix(suffix)?);
    is_stop_record_name(&record).then_some(record)
}

/// Whether the run's own saved run.json records v3 pod records (M5 and the
/// smoke). No run.json yet means no stop either; an unreadable one is an error.
fn saved_records_are_v3(root: &Path) -> Result<bool, TrainingDriverError> {
    let path = root.join("run.json");
    if !path.try_exists()? {
        return Ok(false);
    }
    Ok(read_json::<RunConfig>(&path)?.pod_record_version.is_v3())
}

/// #1161 finding 6 (round 2): the one `stops/` listing, shared by the driver
/// and the launcher. It returns the ledger's stop records, sorted.
///
/// A v3 run's ledger (by the record version its own run.json saves) may hold
/// only `stop-NNNN.json` exactly as the writer formats it,
/// `stop-NNNN.resolution.json`, `stop-NNNN.error.txt` beside its existing
/// record, and the publisher's staging debris for a record or a sidecar
/// (`.<name>.tmp-<pid>-<seq>`, `.replace-<pid>-<seq>`). Anything else, an
/// orphan or misnamed sidecar or a name that is not UTF-8 included, is damage.
/// A missing sidecar is fine. A D8 (v2) ledger keeps its earlier listing
/// exactly: every UTF-8 `stop-*.json` that is not a resolution, by its own
/// directory-entry path, and nothing else is looked at.
pub fn stop_paths(root: &Path) -> Result<Vec<PathBuf>, TrainingDriverError> {
    let directory = stop_directory(root);
    if !store_directory(&directory)? {
        return Ok(Vec::new());
    }
    let strict = saved_records_are_v3(root)?;
    let mut entries = Vec::new();
    for entry in read_directory_v1(&directory)? {
        entries.push(entry?.path());
    }
    if !strict {
        // D8 (residual 3): exactly the earlier listing. Each entry keeps its
        // own path; a name that is not UTF-8 is skipped, never rebuilt.
        let mut paths: Vec<PathBuf> = entries
            .into_iter()
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("stop-")
                            && name.ends_with(".json")
                            && !name.ends_with(".resolution.json")
                    })
            })
            .collect();
        paths.sort();
        return Ok(paths);
    }
    let mut names = Vec::new();
    for path in &entries {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| damaged("stops/ holds a name that is not UTF-8"))?;
        names.push(name.to_owned());
    }
    names.sort();
    let records: Vec<&str> = names
        .iter()
        .map(String::as_str)
        .filter(|name| is_stop_record_name(name))
        .collect();
    for name in &names {
        let staged = published_stage_target(name);
        let accepted = is_stop_record_name(name)
            || stop_record_of(name, ".resolution.json").is_some()
            || stop_record_of(name, ".error.txt")
                .is_some_and(|record| records.contains(&record.as_str()))
            || staged.is_some_and(|target| {
                is_stop_record_name(target) || stop_record_of(target, ".error.txt").is_some()
            })
            || is_replace_stage(name);
        if !accepted {
            return Err(damaged(format!("stops/ holds an unexpected entry: {name}")));
        }
    }
    Ok(records
        .into_iter()
        .map(|name| directory.join(name))
        .collect())
}

pub fn check_stop_ledger(root: &Path) -> Result<(), TrainingDriverError> {
    let stops = stop_paths(root)?;
    if stops.is_empty() {
        return Ok(());
    }
    for stop in stops {
        let resolution = stop.with_file_name(format!(
            "{}.resolution.json",
            stop.file_stem()
                .and_then(|name| name.to_str())
                .unwrap_or("")
        ));
        // #1161 round 5 item 2: by link metadata, never followed.
        match fs::symlink_metadata(&resolution) {
            Ok(metadata) if is_link(&metadata) => {
                return Err(damaged(format!(
                    "the stop ledger holds a link: {}",
                    resolution.display()
                )));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(TrainingDriverError::StoppedWithoutResolution);
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(TrainingDriverError::StoppedRequiresRestart)
}

fn ledger_path_for_update(
    root: &Path,
    update: u64,
) -> Result<Option<PathBuf>, TrainingDriverError> {
    for path in stop_paths(root)? {
        let stop: StopRecord = read_json(&path)?;
        if stop.batch_index == update {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

fn batch_has_stop(
    root: &Path,
    update: u64,
    pending: &Path,
    host: Option<&str>,
) -> Result<bool, TrainingDriverError> {
    if ledger_path_for_update(root, update)?.is_some() {
        return Ok(true);
    }
    // A committed stop is authoritative even if publishing the batch or its
    // ledger copy failed. Recovery will finish publishing the original stop.
    let published = root.join("updates").join(update_name(update));
    for directory in [pending, published.as_path()] {
        if regular_file(&directory.join("stop.json"))?
            && read_commit(directory, update, false, host)?
                .is_some_and(|commit| commit.files.contains_key("stop.json"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// #1161 round 4 item 2: the batches the stop ledger holds a readable record
/// for. A torn record names none; a failed read is an error.
fn ledgered_batches(root: &Path) -> Result<std::collections::BTreeSet<u64>, TrainingDriverError> {
    let mut batches = std::collections::BTreeSet::new();
    for path in stop_paths(root)? {
        match read_json::<StopRecord>(&path) {
            Ok(stop) => {
                batches.insert(stop.batch_index);
            }
            Err(TrainingDriverError::Io(message)) => return Err(TrainingDriverError::Io(message)),
            Err(_) => {}
        }
    }
    Ok(batches)
}

fn ledger_path_for_kind(
    root: &Path,
    stop: &StopRecord,
) -> Result<Option<PathBuf>, TrainingDriverError> {
    for path in stop_paths(root)? {
        // A torn record (parse error) is repaired below; a failed read is an error.
        let saved = match read_json::<StopRecord>(&path) {
            Ok(saved) => Some(saved),
            Err(TrainingDriverError::Io(message)) => return Err(TrainingDriverError::Io(message)),
            Err(_) => None,
        };
        if saved
            .is_some_and(|saved| saved.batch_index == stop.batch_index && saved.kind == stop.kind)
        {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The writer's name for ledger record `index`.
fn stop_record_name(index: usize) -> String {
    format!("stop-{index:04}.json")
}

/// #1161 round 3 finding 2: the name a new ledger record gets. It is the
/// first index, from the record count plus the records already planned, whose
/// name no directory entry holds (by link metadata) and no planned record
/// takes. A ledger without gaps gets the count, as before; a gap such as only
/// `stop-0001.json`, held by another stop, never makes a new stop target an
/// occupied name.
fn new_ledger_path(root: &Path, planned: &[PathBuf]) -> Result<PathBuf, TrainingDriverError> {
    let mut index = stop_paths(root)?.len() + planned.len();
    loop {
        let path = stop_directory(root).join(stop_record_name(index));
        let occupied = match fs::symlink_metadata(&path) {
            Ok(_) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(error.into()),
        };
        if !occupied && !planned.contains(&path) {
            return Ok(path);
        }
        index += 1;
    }
}

fn ledger_stop(root: &Path, stop: &StopRecord) -> Result<PathBuf, TrainingDriverError> {
    // Publication makes stops/ (new or not) durable in the run root.
    let path = if let Some(path) = ledger_path_for_kind(root, stop)? {
        path
    } else {
        new_ledger_path(root, &[])?
    };
    let bytes = json_bytes(stop)?;
    publish_bytes(root, &path, &bytes)?;
    if read_regular_file_v1(&path)? != bytes {
        return Err(invalid("stop ledger readback differs"));
    }
    Ok(path)
}

/// #1161 finding 5: the error text a hashed v3 stop record may carry. Store,
/// external and configuration errors can quote local paths or platform text,
/// and pod runner errors can quote worker I/O, so only their fixed class is
/// kept. A failed update's message stays: `update_model` and `Snapshot::new`
/// build it from computed values only (no I/O error or path is displayed).
/// Anything else is a fixed text.
fn host_free_error(error: &TrainingDriverError) -> String {
    match error {
        TrainingDriverError::Update(_) => error.to_string(),
        TrainingDriverError::Io(_) | TrainingDriverError::External(_) => {
            "training store I/O error".to_owned()
        }
        TrainingDriverError::Invalid(_)
        | TrainingDriverError::ExternalInvalid(_)
        | TrainingDriverError::Damaged(_)
        | TrainingDriverError::ProofMismatch(_)
        | TrainingDriverError::ProofUnneeded(_) => "invalid training configuration".to_owned(),
        TrainingDriverError::Pod(_) => "pod runner error".to_owned(),
        TrainingDriverError::StoppedWithoutResolution
        | TrainingDriverError::StoppedRequiresRestart
        | TrainingDriverError::RunAlreadyActive
        | TrainingDriverError::ResumeAuthorizationRequired
        | TrainingDriverError::PinnedCheckpoint => error.to_string(),
    }
}

/// The unhashed diagnostic sidecar of the ledgered stop `stops/stop-NNNN.json`:
/// `stops/stop-NNNN.error.txt`. The ledger scan reads only `stop-*.json`, so it
/// never sees the sidecar, and nothing requires it.
fn stop_diagnostic_path(ledgered: &Path) -> Option<PathBuf> {
    let name = ledgered.file_name()?.to_str()?.strip_suffix(".json")?;
    Some(ledgered.with_file_name(format!("{name}.error.txt")))
}

/// #1161 finding 5: writes the full diagnostic beside a v3 stop record, only
/// after the record is durable, so a sidecar never exists without its record.
/// An existing sidecar is kept.
fn write_stop_diagnostic(
    root: &Path,
    ledgered: &Path,
    diagnostic: &str,
) -> Result<(), TrainingDriverError> {
    let path = stop_diagnostic_path(ledgered)
        .ok_or_else(|| invalid("a ledgered stop record has no .json name"))?;
    if path.try_exists()? {
        return Ok(());
    }
    publish_fresh_bytes(root, &path, format!("{diagnostic}\n").as_bytes())
}

/// A batch directory's committed stop record, checked against its commit:
/// the record, its bytes and their digest. Nothing is written.
fn staged_stop_copy(
    directory: &Path,
    update: u64,
) -> Result<Option<(StopRecord, Vec<u8>, String)>, TrainingDriverError> {
    let path = directory.join("stop.json");
    if !path.try_exists()? {
        return Ok(None);
    }
    // #1161 round 6 item 3: a missing commit.json or stored content that
    // does not parse is damage; a failed read stays an I/O error.
    let commit: CommitManifest =
        m5::strict_from_slice(&read_required(&directory.join("commit.json"))?)
            .map_err(as_damage)?;
    let bytes = read_regular_file_v1(path)?;
    let digest = sha256_hex(&bytes);
    let record: StopRecord = m5::strict_from_slice(&bytes).map_err(as_damage)?;
    if commit.batch_index != update
        || record.batch_index != update
        || commit.files.get("stop.json") != Some(&digest)
    {
        return Err(damaged("published stop differs from commit.json"));
    }
    Ok(Some((record, bytes, digest)))
}

/// #1161 round 6 item 3: a store file that must exist, by its bytes. A
/// missing one is damage (the message names the file, not its path); any
/// other failed read is a genuine I/O error.
fn read_required(path: &Path) -> Result<Vec<u8>, TrainingDriverError> {
    match read_regular_file_v1(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(damaged(format!(
            "a required store file is missing: {}",
            path.file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
        ))),
        Err(error) => Err(error.into()),
    }
}

fn published_stop(root: &Path, directory: &Path, update: u64) -> Result<(), TrainingDriverError> {
    let Some((record, bytes, digest)) = staged_stop_copy(directory, update)? else {
        return Ok(());
    };
    let paths = stop_paths(root)?;
    let target = match ledger_path_for_kind(root, &record)? {
        Some(path) => Some(path),
        None => torn_stop(&paths)?,
    };
    let target = if let Some(path) = target {
        if read_regular_file_v1(&path)? != bytes {
            replace_bytes(root, &path, &bytes)?;
        }
        path
    } else {
        let path = new_ledger_path(root, &[])?;
        publish_bytes(root, &path, &bytes)?;
        path
    };
    if sha256_hex(&read_regular_file_v1(target)?) != digest {
        return Err(damaged("stop ledger copy differs from commit.json"));
    }
    Ok(())
}

fn watchdog_path(root: &Path, update: u64) -> PathBuf {
    root.join("watchdog")
        .join(format!("{}.json", update_name(update)))
}

fn first_watchdog(root: &Path, update: u64) -> Result<Option<(u64, u32)>, TrainingDriverError> {
    let path = watchdog_path(root, update);
    if !path.try_exists()? {
        return Ok(None);
    }
    let record: StopRecord = read_json(&path)?;
    void_key(&record, update).map(Some)
}

/// The expired game a void watchdog record of `update` names.
fn void_key(record: &StopRecord, update: u64) -> Result<(u64, u32), TrainingDriverError> {
    if record.kind != "watchdog_void" || record.batch_index != update {
        return Err(invalid("invalid void watchdog execution"));
    }
    record
        .first_watchdog_pod
        .zip(record.first_watchdog_game)
        .ok_or_else(|| invalid("void execution missing expired game"))
}

/// The expired game a void record names, and the record's checked bytes.
type VoidExecution = ((u64, u32), Vec<u8>);

/// #1161 finding 6: the execution-0 void record of `update` that an L3 replay
/// reuses, read once. The bytes must be exactly the canonical writer's output
/// for the record they parse as (a record that lost only its final newline
/// still parses, but would change `void_execution_sha256` and the replay
/// copy), and this one checked buffer is what the replay hashes and copies.
fn void_execution(root: &Path, update: u64) -> Result<Option<VoidExecution>, TrainingDriverError> {
    let bytes = match read_regular_file_v1(watchdog_path(root, update)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let record: StopRecord = m5::strict_from_slice(&bytes).map_err(as_damage)?;
    if json_bytes(&record)? != bytes {
        return Err(damaged(
            "the void watchdog record differs from its canonical bytes",
        ));
    }
    Ok(Some((void_key(&record, update)?, bytes)))
}

fn apply_first_watchdog(stop: &mut StopRecord, first: Option<(u64, u32)>) {
    stop.first_watchdog_pod = first.map(|key| key.0);
    stop.first_watchdog_game = first.map(|key| key.1);
}

fn read_commit(
    path: &Path,
    update: u64,
    allow_pruned: bool,
    host: Option<&str>,
) -> Result<Option<CommitManifest>, TrainingDriverError> {
    let bytes = match read_regular_file_v1(path.join("commit.json")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    // A torn commit (parse error) is no commit, by design.
    let Ok(commit) = m5::strict_from_slice::<CommitManifest>(&bytes) else {
        return Ok(None);
    };
    let required = ["pods.json", "checkpoint.json", "update.json"];
    let optional = [
        "stop.json",
        "league.json",
        "execution-0.json",
        "pilot_path.json",
    ];
    // Refinement 6: a failed lookup is an error, never "absent".
    let mut optional_differs = false;
    for name in optional {
        if path.join(name).try_exists()? != commit.files.contains_key(name) {
            optional_differs = true;
        }
    }
    if commit.batch_index != update
        || required
            .iter()
            .any(|name| !commit.files.contains_key(*name))
        || optional_differs
    {
        return Ok(None);
    }
    for (name, digest) in &commit.files {
        if !required.contains(&name.as_str()) && !optional.contains(&name.as_str()) {
            return Ok(None);
        }
        let bytes = match read_regular_file_v1(path.join(name)) {
            Ok(bytes) => bytes,
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    && allow_pruned
                    && name == "checkpoint.json"
                    && pruned_digest(path)?.is_some_and(|saved| saved == *digest) =>
            {
                continue;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        // Refinement 8: the sidecar passes the strict reader and the host scan,
        // on this same buffer, before it is hashed.
        if name == "pilot_path.json" {
            refuse_host_text("pilot_path.json", &bytes, host)?;
        }
        if sha256_hex(&bytes) != *digest {
            return Ok(None);
        }
    }
    Ok(Some(commit))
}

fn read_partial_pods(directory: &Path) -> Result<Vec<Value>, TrainingDriverError> {
    let mut batch = Vec::new();
    let partial = directory.join("partial");
    if store_directory(&partial)? {
        let mut files: Vec<PathBuf> = read_directory_v1(&partial)?
            .map(|entry| entry.map(|entry| entry.path()))
            .collect::<Result<_, _>>()?;
        files.sort();
        let last = files.len().saturating_sub(1);
        for (index, path) in files.into_iter().enumerate() {
            let bytes = read_regular_file_v1(path)?;
            // The runner can die while writing the last pod, so only the last
            // row may be torn (not JSON at all). Refinement 7: any other row
            // that fails the strict reader, duplicate members included, is
            // refused, never skipped.
            let torn = serde_json::from_slice::<serde::de::IgnoredAny>(&bytes).is_err();
            if torn && index == last {
                continue;
            }
            batch.push(m5::strict_from_slice(&bytes)?);
        }
    }
    Ok(batch)
}

fn update_directories(directory: &Path) -> Result<Vec<PathBuf>, TrainingDriverError> {
    if !store_directory(directory)? {
        return Ok(Vec::new());
    }
    let mut directories = Vec::new();
    for entry in read_directory_v1(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            directories.push(entry.path());
        }
    }
    directories.sort();
    Ok(directories)
}

fn death_evidence(
    last_committed_batch: Option<u64>,
) -> Result<ProcessDeathEvidence, TrainingDriverError> {
    let found_unix_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io_error)?
        .as_millis()
        .try_into()
        .map_err(io_error)?;
    Ok(ProcessDeathEvidence {
        last_committed_batch,
        found_unix_ms,
    })
}

fn record_process_death(
    config: &RunConfig,
    last_committed_batch: Option<u64>,
    abandoned: Option<(u64, PathBuf)>,
) -> Result<(), TrainingDriverError> {
    let root = &config.root;
    let (batch_index, batch) = if let Some((update, directory)) = abandoned {
        let mut batch = read_partial_pods(&directory)?;
        if batch.is_empty() && directory.join("pods.json").try_exists()? {
            batch = read_pods(&directory.join("pods.json"))?;
        }
        (update, batch)
    } else {
        (
            last_committed_batch.map_or(0, |update| update + 1),
            Vec::new(),
        )
    };
    let mut stop = StopRecord {
        schema: STOP_SCHEMA.to_owned(),
        kind: "process_death".to_owned(),
        run: config.run.clone(),
        batch_index,
        pod: None,
        pairing: None,
        game: None,
        decks: None,
        attempts: Vec::new(),
        hang: None,
        first_watchdog_pod: None,
        first_watchdog_game: None,
        second_watchdog_pod: None,
        second_watchdog_game: None,
        firing: Some(TripwireFiring::immediate(TripwireRule::ProcessDeath)),
        process_death: Some(death_evidence(last_committed_batch)?),
        batch,
        error: None,
    };
    apply_first_watchdog(&mut stop, first_watchdog(root, batch_index)?);
    ledger_stop(root, &stop)?;
    Ok(())
}

fn restore_update_pilot_path(
    root: &Path,
    update_dir: &Path,
    update: u64,
    host: Option<&str>,
) -> Result<(), TrainingDriverError> {
    let Some((dest, bytes)) = staged_pilot_mirror(root, update_dir, update, host)? else {
        return Ok(());
    };
    create_directory_durably(root, &root.join("pilot_path"))?;
    if dest.try_exists()? && read_regular_file_v1(&dest)? == bytes {
        return Ok(());
    }
    replace_bytes(root, &dest, &bytes)
}

/// The pilot-path mirror a batch directory's committed sidecar restores, with
/// its bytes, checked (strict, host-free, pinned by the commit) as the restore
/// checks them; nothing is written.
fn staged_pilot_mirror(
    root: &Path,
    update_dir: &Path,
    update: u64,
    host: Option<&str>,
) -> Result<Option<(PathBuf, Vec<u8>)>, TrainingDriverError> {
    let source = update_dir.join("pilot_path.json");
    if !source.try_exists()? {
        return Ok(None);
    }
    let bytes = read_regular_file_v1(&source)?;
    refuse_host_text("pilot_path.json", &bytes, host)?;
    let commit: CommitManifest = read_json(&update_dir.join("commit.json"))?;
    if commit.files.get("pilot_path.json") != Some(&sha256_hex(&bytes)) {
        return Err(damaged(
            "published pilot_path.json differs from commit.json",
        ));
    }
    let dest = root
        .join("pilot_path")
        .join(format!("{}.json", update_name(update)));
    Ok(Some((dest, bytes)))
}

/// D11.7 item 3: a sampled run pins `pilot_path.json` in every commit.
fn run_samples_pilot_path(root: &Path) -> Result<bool, TrainingDriverError> {
    let path = root.join("run.json");
    if !path.try_exists()? {
        return Ok(false);
    }
    Ok(read_json::<RunConfig>(&path)?.pilot_sample_denom > 0)
}

fn check_sampled_commit(sampled: bool, commit: &CommitManifest) -> Result<(), TrainingDriverError> {
    if sampled && !commit.files.contains_key("pilot_path.json") {
        return Err(invalid("a sampled run's commit lacks pilot_path.json"));
    }
    Ok(())
}

/// One step of recovery, planned read-only and applied only after open's
/// whole plan has passed (#1161 round 2, findings 1 and 2).
enum RecoveryStep {
    /// A committed pending batch is published: renamed into `updates/`, or
    /// dropped when `updates/` already holds the same commit.
    Publish {
        pending: PathBuf,
        destination: PathBuf,
        rename: bool,
    },
    /// An unfinished pending batch is discarded (replayed, or already ledgered).
    Discard(PathBuf),
    /// A mirror or ledger copy is written: published once, or replaced.
    Write {
        path: PathBuf,
        bytes: Vec<u8>,
        replace: bool,
    },
    /// A ledger copy written by the previous step is read back against its
    /// commit digest.
    Verify { path: PathBuf, digest: String },
}

/// What an immutable destination holds, as the plan sees it.
enum Destination {
    /// The name is free: the publisher will create it.
    Free,
    /// The name already holds exactly these bytes: nothing to write.
    Equal,
    /// The name holds other bytes: publication would refuse.
    Differs,
}

/// #1161 round 3 finding 1: the publisher's parent requirements, checked
/// before anything is written. The publisher creates the missing directories
/// as plain directories and then captures the parent, which refuses a link or
/// reparse point anywhere in its chain; so the nearest existing ancestor of
/// `path` must pass that same capture.
fn check_publication_parent(path: &Path) -> Result<(), TrainingDriverError> {
    let mut ancestor = path
        .parent()
        .ok_or_else(|| invalid("published file has no parent"))?;
    loop {
        match fs::symlink_metadata(ancestor) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| invalid("published file has no existing ancestor"))?;
            }
            Err(error) => return Err(error.into()),
        }
    }
    capture_existing_publication_parent_v1(ancestor).map_err(io_error)?;
    Ok(())
}

/// A ledger record the plan writes, new or repaired (#1161 round 4 item 3).
struct PlannedLedgerWrite {
    path: PathBuf,
    batch_index: u64,
    kind: String,
    /// A new name, not an existing record repaired or kept.
    new: bool,
}

/// #1161 round 2, findings 1 and 2: the store as open will leave it, planned
/// read-only before open's first write, on every entry point.
///
/// Every read open makes goes through it: it sees recovery's renames (a
/// committed pending batch is read from `pending/` under its `updates/` name)
/// and every file recovery or open plans to write. Every check open performs
/// therefore runs, and can refuse, before anything is written. Only then are
/// recovery's steps and open's own writes applied, in the order planned.
struct PlannedStore {
    root: PathBuf,
    host: Option<String>,
    /// `updates/<name>` -> the pending directory it is read from until
    /// recovery renames it.
    renamed: BTreeMap<PathBuf, PathBuf>,
    /// The bytes of every file recovery or open plans to write.
    planned: BTreeMap<PathBuf, Vec<u8>>,
    recovery: Vec<RecoveryStep>,
    /// Every ledger record the plan resolved a committed stop to, in order.
    ledger_writes: Vec<PlannedLedgerWrite>,
    /// Open's own writes, in order: path, bytes, and whether it replaces.
    writes: Vec<(PathBuf, Vec<u8>, bool)>,
    /// The published batches after recovery: index, `updates/<name>`.
    published: Vec<(u64, PathBuf)>,
}

impl PlannedStore {
    fn new(root: &Path, host: Option<&str>) -> Self {
        Self {
            root: root.to_path_buf(),
            host: host.map(str::to_owned),
            renamed: BTreeMap::new(),
            planned: BTreeMap::new(),
            recovery: Vec::new(),
            ledger_writes: Vec::new(),
            writes: Vec::new(),
            published: Vec::new(),
        }
    }

    /// Where `path` is read from now.
    fn resolve(&self, path: &Path) -> PathBuf {
        for (destination, pending) in &self.renamed {
            if let Ok(rest) = path.strip_prefix(destination) {
                return pending.join(rest);
            }
        }
        path.to_path_buf()
    }

    fn exists(&self, path: &Path) -> Result<bool, TrainingDriverError> {
        if self.planned.contains_key(path) {
            return Ok(true);
        }
        Ok(self.resolve(path).try_exists()?)
    }

    /// The bytes `path` will hold; None if it will not exist. A failed read is
    /// an error, never "absent" (refinement 6).
    fn read(&self, path: &Path) -> Result<Option<Vec<u8>>, TrainingDriverError> {
        if let Some(bytes) = self.planned.get(path) {
            return Ok(Some(bytes.clone()));
        }
        match read_regular_file_v1(self.resolve(path)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    /// `read_json` through the plan.
    fn read_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &Path,
    ) -> Result<T, TrainingDriverError> {
        match self.read(path)? {
            Some(bytes) => m5::strict_from_slice(&bytes).map_err(as_damage),
            None => Err(std::io::Error::from(std::io::ErrorKind::NotFound).into()),
        }
    }

    /// #1161 round 3 finding 1: an immutable destination as the publisher will
    /// meet it. The name is occupied when the plan has planned it or any
    /// directory entry holds it, by link metadata, so a dangling link is
    /// occupied, never absent; an occupied name is compared by its bytes, read
    /// through any link, and a dangling link refuses here. A free name's
    /// parent must pass the publisher's own parent checks.
    fn immutable(&self, path: &Path, bytes: &[u8]) -> Result<Destination, TrainingDriverError> {
        if let Some(planned) = self.planned.get(path) {
            return Ok(if planned.as_slice() == bytes {
                Destination::Equal
            } else {
                Destination::Differs
            });
        }
        let real = self.resolve(path);
        match fs::symlink_metadata(&real) {
            Ok(_) => match read_regular_file_v1(&real) {
                Ok(existing) if existing == bytes => Ok(Destination::Equal),
                Ok(_) => Ok(Destination::Differs),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Err(invalid(
                    format!("a link that does not resolve occupies {}", path.display()),
                )),
                Err(error) => Err(error.into()),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                check_publication_parent(&real)?;
                Ok(Destination::Free)
            }
            Err(error) => Err(error.into()),
        }
    }

    /// `publish_bytes`, planned: a free name is planned; an equal one needs
    /// nothing; a different one is refused exactly as `publish_bytes` refuses.
    fn publish(&mut self, path: PathBuf, bytes: Vec<u8>) -> Result<(), TrainingDriverError> {
        match self.immutable(&path, &bytes)? {
            Destination::Equal => Ok(()),
            Destination::Differs => Err(invalid(format!(
                "immutable file differs: {}",
                path.display()
            ))),
            Destination::Free => {
                self.planned.insert(path.clone(), bytes.clone());
                self.writes.push((path, bytes, false));
                Ok(())
            }
        }
    }

    /// `replace_bytes`, planned.
    fn replace(&mut self, path: PathBuf, bytes: Vec<u8>) {
        self.planned.insert(path.clone(), bytes.clone());
        self.writes.push((path, bytes, true));
    }

    /// `persist_gate`, planned.
    fn plan_gate(
        &mut self,
        saved: &mut RunConfig,
        pin: &PilotPin,
    ) -> Result<(), TrainingDriverError> {
        let switch = saved
            .pilot
            .switch
            .as_mut()
            .ok_or_else(|| invalid("the run has no pilot switch"))?;
        if switch.gate.as_ref().is_some_and(|fixed| fixed != pin) {
            return Err(invalid("the gate pin is already fixed"));
        }
        let fix = switch.gate.is_none();
        self.publish(self.root.join("gate-pin.json"), json_bytes(pin)?)?;
        if fix {
            if let Some(switch) = saved.pilot.switch.as_mut() {
                switch.gate = Some(pin.clone());
            }
            self.replace(self.root.join("run.json"), json_bytes(saved)?);
        }
        Ok(())
    }

    /// Recovery, planned: every check it makes, in its order, against the
    /// mirrors and ledger copies it would write (the plan sees each one it
    /// has already planned).
    fn plan_recovery(
        &mut self,
        replay_uncommitted_batch: Option<u64>,
    ) -> Result<(), TrainingDriverError> {
        let root = self.root.clone();
        let pending = root.join("pending");
        let updates = root.join("updates");
        let sampled = run_samples_pilot_path(&root)?;
        let mut handled = std::collections::BTreeSet::new();
        for directory in update_directories(&pending)? {
            let name = directory
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| invalid("invalid pending update name"))?
                .to_owned();
            let update = name
                .strip_prefix("update-")
                .and_then(|value| value.parse::<u64>().ok())
                .ok_or_else(|| invalid("invalid pending update name"))?;
            if let Some(commit) = read_commit(&directory, update, false, self.host.as_deref())? {
                check_sampled_commit(sampled, &commit)?;
                let destination = self.plan_publish(directory, &name, update)?;
                self.plan_mirrors(&destination, update)?;
                handled.insert(destination);
                continue;
            }
            if ledger_path_for_update(&root, update)?.is_none() {
                if replay_uncommitted_batch != Some(update) {
                    return Err(invalid("unfinished batch has no stop ledger record"));
                }
                // D11.6 item 4: replay only a batch that has no commit file.
                if directory.join("commit.json").try_exists()? {
                    return Err(invalid(
                        "an unfinished batch holds a damaged commit.json; replay refused",
                    ));
                }
            }
            self.recovery.push(RecoveryStep::Discard(directory));
        }
        // Sorted, so repair writes happen in the same order on every platform.
        for directory in update_directories(&updates)? {
            if handled.contains(&directory) {
                continue;
            }
            let update = index_from_update_path(&directory)?;
            self.plan_mirrors(&directory, update)?;
        }
        Ok(())
    }

    /// A committed pending batch's publication, planned: renamed into
    /// `updates/` under its own name, or dropped when `updates/` already holds
    /// the same commit. Returns its `updates/` path.
    ///
    /// #1161 round 5 item 1: the pending copy is dropped only when the
    /// published copy is intact: the same commit, every file it pins present
    /// and matching, and its pinned stop record readable. On any damage or
    /// difference both copies are kept and the open is refused as damage.
    fn plan_publish(
        &mut self,
        directory: PathBuf,
        name: &str,
        update: u64,
    ) -> Result<PathBuf, TrainingDriverError> {
        let destination = self.root.join("updates").join(name);
        let rename = if destination.try_exists()? {
            // #1161 round 6 item 3: a published copy without its commit.json
            // is damage, never an I/O error.
            if read_required(&destination.join("commit.json"))?
                != read_regular_file_v1(directory.join("commit.json"))?
            {
                return Err(damaged(format!(
                    "pending and published copies of batch {update} hold different commits; both are kept"
                )));
            }
            let stop = match staged_stop_copy(&destination, update) {
                Err(TrainingDriverError::Io(message)) => {
                    return Err(TrainingDriverError::Io(message))
                }
                stop => stop,
            };
            if read_commit(&destination, update, false, self.host.as_deref())?.is_none()
                || stop.is_err()
            {
                return Err(damaged(format!(
                    "the published copy of batch {update} is damaged; it and its pending copy are kept"
                )));
            }
            false
        } else {
            self.renamed.insert(destination.clone(), directory.clone());
            true
        };
        self.recovery.push(RecoveryStep::Publish {
            pending: directory,
            destination: destination.clone(),
            rename,
        });
        Ok(destination)
    }

    /// #1161 round 4 item 2: D8's outstanding stops, planned read-only and
    /// checked as recovery checks them. A stop is outstanding when a
    /// committed stop's ledger copy is missing or differs, or when a committed
    /// pending batch holds a stop, committed or in the ledger, for its own
    /// batch. Each such batch's publication is finished as the runner
    /// finishes it, in its order: the rename, the batch's own league and
    /// pilot-path mirrors, then its stop's ledger copy and readback. Nothing
    /// is planned for any other batch. Returns whether a stop is outstanding.
    ///
    /// #1161 round 5 item 3: first, every committed copy of a stop (pending
    /// or published, under any spelling) is read. Two copies of one batch
    /// that pin different bytes for the same stop kind are damage: the open
    /// is refused before anything is planned, and both copies are kept.
    fn plan_stops(&mut self) -> Result<bool, TrainingDriverError> {
        let root = self.root.clone();
        let sampled = run_samples_pilot_path(&root)?;
        let ledgered = ledgered_batches(&root)?;
        let mut pending = Vec::new();
        for directory in update_directories(&root.join("pending"))? {
            // A name that is not update-<index> holds no committed batch
            // (recovery refuses it later, when nothing is stopped).
            let Some(name) = directory
                .file_name()
                .and_then(|name| name.to_str())
                .map(str::to_owned)
            else {
                continue;
            };
            let Some(update) = name
                .strip_prefix("update-")
                .and_then(|value| value.parse::<u64>().ok())
            else {
                continue;
            };
            let Some(commit) = read_commit(&directory, update, false, self.host.as_deref())? else {
                continue;
            };
            pending.push((directory, name, update, commit));
        }
        let mut published = Vec::new();
        for directory in update_directories(&root.join("updates"))? {
            if let Ok(update) = index_from_update_path(&directory) {
                published.push((directory, update));
            }
        }
        let mut committed: BTreeMap<(u64, String), Vec<u8>> = BTreeMap::new();
        let copies = pending
            .iter()
            .filter(|(_, _, _, commit)| commit.files.contains_key("stop.json"))
            .map(|(directory, _, update, _)| (directory, *update))
            .chain(
                published
                    .iter()
                    .map(|(directory, update)| (directory, *update)),
            );
        for (directory, update) in copies {
            let Some((record, bytes, _)) = staged_stop_copy(directory, update)? else {
                continue;
            };
            let key = (record.batch_index, record.kind);
            match committed.get(&key) {
                Some(prior) if *prior != bytes => {
                    return Err(damaged(format!(
                        "two committed copies of batch {} pin different {} stops; both are kept",
                        key.0, key.1
                    )));
                }
                Some(_) => {}
                None => {
                    committed.insert(key, bytes);
                }
            }
        }
        let mut handled = std::collections::BTreeSet::new();
        for (directory, name, update, commit) in pending {
            if !commit.files.contains_key("stop.json") && !ledgered.contains(&update) {
                continue;
            }
            check_sampled_commit(sampled, &commit)?;
            let destination = self.plan_publish(directory, &name, update)?;
            self.plan_index_mirrors(&destination, update)?;
            self.plan_ledger_copy(&destination, update)?;
            handled.insert(destination);
        }
        for (directory, update) in published {
            if handled.contains(&directory) {
                continue;
            }
            let Some((record, bytes, _)) = staged_stop_copy(&directory, update)? else {
                continue;
            };
            if self.ledger_copy_current(&record, &bytes)? {
                continue;
            }
            self.plan_index_mirrors(&directory, update)?;
            self.plan_ledger_copy(&directory, update)?;
        }
        Ok(!self.recovery.is_empty())
    }

    /// The mirrors and ledger copy of the published batch `directory`
    /// (its `updates/` path), planned as recovery restores them.
    fn plan_mirrors(&mut self, directory: &Path, update: u64) -> Result<(), TrainingDriverError> {
        self.plan_index_mirrors(directory, update)?;
        self.plan_ledger_copy(directory, update)
    }

    /// The league and pilot-path mirrors of the published batch `directory`.
    fn plan_index_mirrors(
        &mut self,
        directory: &Path,
        update: u64,
    ) -> Result<(), TrainingDriverError> {
        let root = self.root.clone();
        let source = self.resolve(directory);
        // The league mirror is immutable: absent, or exactly the staged snapshot.
        if let Some((destination, bytes)) = staged_league_snapshot(&root, &source)? {
            match self.immutable(&destination, &bytes)? {
                Destination::Equal => {}
                Destination::Differs => {
                    return Err(damaged(
                        "a league mirror differs from its committed snapshot",
                    ));
                }
                Destination::Free => {
                    self.planned.insert(destination.clone(), bytes.clone());
                    self.recovery.push(RecoveryStep::Write {
                        path: destination,
                        bytes,
                        replace: false,
                    });
                }
            }
        }
        // The pilot-path mirror is an index copy: a readable stale one is
        // replaced; an unreadable one refuses here.
        if let Some((destination, bytes)) =
            staged_pilot_mirror(&root, &source, update, self.host.as_deref())?
        {
            if self.read(&destination)?.as_ref() != Some(&bytes) {
                // #1161 round 4 (finding 4): the replacement's parent must
                // pass the publisher's own parent checks, here in the plan.
                check_publication_parent(&destination)?;
                self.planned.insert(destination.clone(), bytes.clone());
                self.recovery.push(RecoveryStep::Write {
                    path: destination,
                    bytes,
                    replace: true,
                });
            }
        }
        Ok(())
    }

    /// The ledger copy of the published batch `directory`'s committed stop,
    /// as `published_stop` writes it, resolved against the copies already
    /// planned and the ledger on disk, then read back against its commit.
    fn plan_ledger_copy(
        &mut self,
        directory: &Path,
        update: u64,
    ) -> Result<(), TrainingDriverError> {
        let root = self.root.clone();
        let source = self.resolve(directory);
        if let Some((record, bytes, digest)) = staged_stop_copy(&source, update)? {
            let (path, replace) = match self.ledger_target(&record)? {
                Some(path) => (path, true),
                None => {
                    let planned: Vec<PathBuf> = self
                        .ledger_writes
                        .iter()
                        .filter(|write| write.new)
                        .map(|write| write.path.clone())
                        .collect();
                    let path = new_ledger_path(&root, &planned)?;
                    // A new copy is immutable: its name must be free.
                    if !matches!(self.immutable(&path, &bytes)?, Destination::Free) {
                        return Err(damaged("a new stop ledger name is already taken"));
                    }
                    (path, false)
                }
            };
            if !self.ledger_writes.iter().any(|write| write.path == path) {
                self.ledger_writes.push(PlannedLedgerWrite {
                    path: path.clone(),
                    batch_index: record.batch_index,
                    kind: record.kind.clone(),
                    new: !replace,
                });
            }
            if self.read(&path)?.as_ref() != Some(&bytes) {
                self.planned.insert(path.clone(), bytes.clone());
                self.recovery.push(RecoveryStep::Write {
                    path: path.clone(),
                    bytes,
                    replace,
                });
                self.recovery.push(RecoveryStep::Verify { path, digest });
            }
        }
        Ok(())
    }

    /// Whether a committed stop's ledger copy holds exactly its bytes.
    fn ledger_copy_current(
        &self,
        record: &StopRecord,
        bytes: &[u8],
    ) -> Result<bool, TrainingDriverError> {
        Ok(match self.ledger_target(record)? {
            Some(path) => self.read(&path)?.as_deref() == Some(bytes),
            None => false,
        })
    }

    /// #1161 round 4 item 3: the ledger record a committed stop's copy goes
    /// to, by batch and stop kind: first every record the plan already
    /// resolved a stop to (new or repaired), then each record on disk that no
    /// planned write supersedes, then the first torn record on disk that no
    /// planned write takes. None: a new record.
    fn ledger_target(&self, record: &StopRecord) -> Result<Option<PathBuf>, TrainingDriverError> {
        if let Some(write) = self
            .ledger_writes
            .iter()
            .find(|write| write.batch_index == record.batch_index && write.kind == record.kind)
        {
            return Ok(Some(write.path.clone()));
        }
        let mut torn = None;
        for path in stop_paths(&self.root)? {
            if self.ledger_writes.iter().any(|write| write.path == path) {
                continue;
            }
            // A torn record (parse error) can be repaired; a failed read is an error.
            match read_json::<StopRecord>(&path) {
                Ok(saved)
                    if saved.batch_index == record.batch_index && saved.kind == record.kind =>
                {
                    return Ok(Some(path));
                }
                Ok(_) => {}
                Err(TrainingDriverError::Io(message)) => {
                    return Err(TrainingDriverError::Io(message))
                }
                Err(_) => {
                    torn.get_or_insert(path);
                }
            }
        }
        Ok(torn)
    }

    /// The published batches after recovery, validated as
    /// `published_update_indices` validates them.
    fn plan_published(&mut self) -> Result<Vec<u64>, TrainingDriverError> {
        let mut entries = Vec::new();
        for path in update_directories(&self.root.join("updates"))? {
            entries.push((index_from_update_path(&path)?, path));
        }
        for destination in self.renamed.keys() {
            entries.push((index_from_update_path(destination)?, destination.clone()));
        }
        entries.sort_by_key(|(index, _)| *index);
        let sampled = run_samples_pilot_path(&self.root)?;
        for (position, (index, path)) in entries.iter().enumerate() {
            if *index != position as u64 {
                return Err(damaged("published updates are not contiguous from zero"));
            }
            let commit = read_commit(
                &self.resolve(path),
                *index,
                position + 1 < entries.len(),
                self.host.as_deref(),
            )?
            .ok_or_else(|| damaged("published update has an invalid commit"))?;
            check_sampled_commit(sampled, &commit)?;
        }
        let indices = entries.iter().map(|(index, _)| *index).collect();
        self.published = entries;
        Ok(indices)
    }

    /// #1890: the published batches after recovery describe one history: each
    /// update after the first starts from the state the update before it ended
    /// in. Batches of two histories of one plan are each valid by themselves.
    ///
    /// Receipts stay when checkpoints are pruned. The first receipt is not
    /// compared, because no update of this run precedes it.
    fn check_one_history(&self) -> Result<(), TrainingDriverError> {
        let mut previous: Option<(u64, String)> = None;
        for (update, directory) in &self.published {
            let pins: ReceiptStatePins = self.read_json(&directory.join("update.json"))?;
            if let Some((earlier, after)) = previous {
                if pins.before_state_sha256 != after {
                    return Err(damaged(format!(
                        "published updates {earlier} and {update} belong to different histories"
                    )));
                }
            }
            previous = Some((*update, pins.after_state_sha256));
        }
        Ok(())
    }

    /// `name` in the published batch `update`, by its `updates/` path.
    fn batch_file(&self, update: u64, name: &str) -> Result<PathBuf, TrainingDriverError> {
        self.published
            .iter()
            .find(|(index, _)| *index == update)
            .map(|(_, directory)| directory.join(name))
            .ok_or_else(|| invalid("published update is missing"))
    }

    /// The published batches and the directories their files are read from now.
    fn published_sources(&self) -> Vec<(u64, PathBuf)> {
        self.published
            .iter()
            .map(|(index, directory)| (*index, self.resolve(directory)))
            .collect()
    }

    /// Recovery's steps, in order: the first writes of an open.
    fn apply_recovery(&self) -> Result<(), TrainingDriverError> {
        let root = &self.root;
        let pending = root.join("pending");
        let updates = root.join("updates");
        create_directory_durably(root, &pending)?;
        create_directory_durably(root, &updates)?;
        for step in &self.recovery {
            match step {
                RecoveryStep::Publish {
                    pending: directory,
                    destination,
                    rename,
                } => {
                    if *rename {
                        fs::rename(directory, destination)?;
                    } else {
                        fs::remove_dir_all(directory)?;
                    }
                    sync_directory(&pending)?;
                    sync_directory(&updates)?;
                }
                RecoveryStep::Discard(directory) => {
                    fs::remove_dir_all(directory)?;
                    sync_directory(&pending)?;
                }
                RecoveryStep::Write {
                    path,
                    bytes,
                    replace,
                } => {
                    if *replace {
                        replace_bytes(root, path, bytes)?;
                    } else {
                        publish_bytes(root, path, bytes)?;
                    }
                }
                RecoveryStep::Verify { path, digest } => {
                    if sha256_hex(&read_regular_file_v1(path)?) != *digest {
                        return Err(damaged("stop ledger copy differs from commit.json"));
                    }
                }
            }
        }
        Ok(())
    }

    /// Open's own writes, in the order planned.
    fn apply_writes(&self) -> Result<(), TrainingDriverError> {
        for (path, bytes, replace) in &self.writes {
            if *replace {
                replace_bytes(&self.root, path, bytes)?;
            } else {
                publish_bytes(&self.root, path, bytes)?;
            }
        }
        Ok(())
    }
}

/// Recovery alone, planned and then applied (unit tests).
#[cfg(test)]
fn recover(
    root: &Path,
    replay_uncommitted_batch: Option<u64>,
    host: Option<&str>,
) -> Result<(), TrainingDriverError> {
    let mut store = PlannedStore::new(root, host);
    store.plan_recovery(replay_uncommitted_batch)?;
    store.apply_recovery()
}

fn index_from_update_path(path: &Path) -> Result<u64, TrainingDriverError> {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("update-"))
        .and_then(|index| index.parse().ok())
        .ok_or_else(|| invalid("invalid update name"))
}

fn published_update_indices(
    root: &Path,
    host: Option<&str>,
) -> Result<Vec<u64>, TrainingDriverError> {
    let updates = root.join("updates");
    if !store_directory(&updates)? {
        return Ok(Vec::new());
    }
    let mut entries = update_directories(&updates)?
        .into_iter()
        .map(|path| Ok((index_from_update_path(&path)?, path)))
        .collect::<Result<Vec<_>, TrainingDriverError>>()?;
    entries.sort_by_key(|(index, _)| *index);
    let sampled = run_samples_pilot_path(root)?;
    for (position, (index, path)) in entries.iter().enumerate() {
        if *index != position as u64 {
            return Err(damaged("published updates are not contiguous from zero"));
        }
        let commit = read_commit(path, *index, position + 1 < entries.len(), host)?
            .ok_or_else(|| damaged("published update has an invalid commit"))?;
        check_sampled_commit(sampled, &commit)?;
    }
    Ok(entries.into_iter().map(|(index, _)| index).collect())
}

fn read_pods(path: &Path) -> Result<Vec<Value>, TrainingDriverError> {
    let file = open_regular_file_v1(path)?;
    let mut decoder = flate2::read::GzDecoder::new(file);
    let mut bytes = Vec::new();
    decoder.read_to_end(&mut bytes)?;
    m5::strict_from_slice(&bytes)
}

fn rebuild_tripwire(
    root: &Path,
    baseline: Option<&CensusRates>,
    window_sizes: Vec<u64>,
    host: Option<&str>,
) -> Result<TripwireTracker, TrainingDriverError> {
    let batches: Vec<(u64, PathBuf)> = published_update_indices(root, host)?
        .into_iter()
        .map(|update| (update, root.join("updates").join(update_name(update))))
        .collect();
    tripwire_from(&batches, baseline, window_sizes)
}

/// The tripwire state of the published batches `batches` (index, the
/// directory its pods are read from), in order.
fn tripwire_from(
    batches: &[(u64, PathBuf)],
    baseline: Option<&CensusRates>,
    window_sizes: Vec<u64>,
) -> Result<TripwireTracker, TrainingDriverError> {
    let mut tracker = TripwireTracker::new(window_sizes);
    for (update, directory) in batches {
        let update = *update;
        let pods = read_pods(&directory.join("pods.json"))?;
        if pods.len() != PODS_PER_UPDATE as usize {
            return Err(invalid("published update does not contain exactly 16 pods"));
        }
        for (offset, pod) in pods.into_iter().enumerate() {
            if pod["pod_index"].as_u64() != Some(update * PODS_PER_UPDATE + offset as u64) {
                return Err(invalid(
                    "published pod index differs from the batch schedule",
                ));
            }
            tracker.add_pod_json(pod, baseline)?;
        }
    }
    Ok(tracker)
}

/// Why checkpoint `checkpoint` of `config`'s segment is pinned against pruning.
pub fn pin_reasons(config: &RunConfig, checkpoint: u64) -> Vec<CheckpointPinReason> {
    let mut reasons = Vec::new();
    if checkpoint == 0 {
        reasons.push(CheckpointPinReason::SegmentStart);
    }
    if (checkpoint == 0 && config.segment == Segment::BuilderOnly)
        || (checkpoint != 0 && checkpoint.is_multiple_of(16))
    {
        reasons.push(CheckpointPinReason::League);
    }
    if checkpoint == config.total_updates() {
        reasons.push(CheckpointPinReason::SegmentEnd);
    }
    if config.marks.dose_reads.contains(&checkpoint) {
        reasons.push(CheckpointPinReason::DoseRead);
    }
    if config.marks.owner_views.contains(&checkpoint) {
        reasons.push(CheckpointPinReason::OwnerView);
    }
    if config.marks.read_candidates.contains(&checkpoint) {
        reasons.push(CheckpointPinReason::ReadCandidate);
    }
    reasons
}

fn league_entry(root: &Path, checkpoint: &Checkpoint) -> Result<LeagueEntry, TrainingDriverError> {
    let path = root
        .join("league")
        .join(format!("{}.json", checkpoint.state_sha256));
    Ok(LeagueEntry {
        pin: checkpoint.state_sha256.clone(),
        path: path
            .strip_prefix(root)
            .map_err(|error| invalid(error.to_string()))?
            .to_string_lossy()
            .replace('\\', "/"),
        segment: checkpoint.segment,
        update: checkpoint.update,
        head_updates: checkpoint.head_updates,
    })
}

fn restore_update_league_snapshot(root: &Path, update: &Path) -> Result<(), TrainingDriverError> {
    match staged_league_snapshot(root, update)? {
        Some((destination, bytes)) => publish_bytes(root, &destination, &bytes),
        None => Ok(()),
    }
}

/// The league mirror a batch directory's staged `league.json` restores, with
/// its bytes, checked as the restore checks them; nothing is written.
fn staged_league_snapshot(
    root: &Path,
    update: &Path,
) -> Result<Option<(PathBuf, Vec<u8>)>, TrainingDriverError> {
    let snapshot = update.join("league.json");
    if !snapshot.try_exists()? {
        return Ok(None);
    }
    let bytes = read_regular_file_v1(snapshot)?;
    let commit: CommitManifest = read_json(&update.join("commit.json"))?;
    if commit.files.get("league.json") != Some(&sha256_hex(&bytes)) {
        return Err(damaged("staged league snapshot differs from commit.json"));
    }
    let checkpoint: Checkpoint = m5::strict_from_slice(&bytes)?;
    checkpoint.validate()?;
    if !checkpoint
        .pin_reasons
        .contains(&CheckpointPinReason::League)
        || checkpoint.update != commit.batch_index + 1
    {
        return Err(invalid(
            "staged league snapshot has incorrect checkpoint pins",
        ));
    }
    let entry = league_entry(root, &checkpoint)?;
    Ok(Some((root.join(entry.path), bytes)))
}

/// The league snapshot `bytes` of `entry`, checked as a run loads it before a
/// batch: strict, valid, and matching the entry's pin and head counts and the
/// run's parameter layout.
fn league_snapshot_for(
    entry: &LeagueEntry,
    layout: &str,
    bytes: &[u8],
) -> Result<Checkpoint, TrainingDriverError> {
    let checkpoint: Checkpoint = m5::strict_from_slice(bytes).map_err(as_damage)?;
    checkpoint.validate()?;
    if checkpoint.state_sha256 != entry.pin
        || checkpoint.parameter_layout_sha256 != layout
        || checkpoint.head_updates != entry.head_updates
    {
        return Err(invalid("league snapshot differs from its pin"));
    }
    Ok(checkpoint)
}

/// Prunes an earlier published checkpoint of a run whose host is `host`.
///
/// M5 PR4 (PR2 round 14 advisory): the update is checked here with the run's
/// host, explicitly, as its open checks it: its commit, every committed file and
/// the host scan of its `pilot_path.json`. Nothing relies on an earlier open,
/// and an empty host is refused rather than skipping the scan.
pub fn prune_checkpoint(path: &Path, host: &str) -> Result<(), TrainingDriverError> {
    if host.trim().is_empty() {
        return Err(invalid(
            "pruning checks the update with the run's host, which is empty",
        ));
    }
    let bytes = read_regular_file_v1(path)?;
    let checkpoint: Checkpoint = m5::strict_from_slice(&bytes)?;
    checkpoint.validate()?;
    if !checkpoint.pin_reasons.is_empty() {
        return Err(TrainingDriverError::PinnedCheckpoint);
    }
    let directory = path
        .parent()
        .ok_or_else(|| invalid("checkpoint has no update directory"))?;
    let update = index_from_update_path(directory)?;
    let updates = directory
        .parent()
        .ok_or_else(|| invalid("missing updates directory"))?;
    if path.file_name().and_then(|name| name.to_str()) != Some("checkpoint.json")
        || updates.file_name().and_then(|name| name.to_str()) != Some("updates")
        || !regular_file(&updates.join(update_name(update + 1)).join("commit.json"))?
    {
        return Err(invalid("can only prune an earlier published checkpoint"));
    }
    // The update's commit and committed files, the sidecar's host scan included.
    let commit = read_commit(directory, update, false, Some(host))?
        .ok_or_else(|| invalid("checkpoint has no valid commit"))?;
    let digest = sha256_hex(&bytes);
    if commit.files.get("checkpoint.json") != Some(&digest) {
        return Err(invalid("checkpoint digest changed during pruning"));
    }
    let root = updates
        .parent()
        .ok_or_else(|| invalid("missing run root"))?;
    publish_bytes(
        root,
        &directory.join("checkpoint.pruned"),
        digest.as_bytes(),
    )?;
    fs::remove_file(path)?;
    sync_directory(directory)
}

struct BatchFailure {
    pod: Box<PodRecord>,
    completed: Vec<PodRecord>,
}

enum CollectFailure {
    Stop(BatchFailure),
    Error(TrainingDriverError),
}

fn pod_thread_spawn_error(error: std::io::Error) -> CollectFailure {
    CollectFailure::Error(PodRunnerError::Thread(error.to_string()).into())
}

fn join_collected_pod(
    handle: std::thread::ScopedJoinHandle<'_, Result<TrainingPodOutput, PodRunnerError>>,
) -> Result<TrainingPodOutput, PodRunnerError> {
    handle.join().unwrap_or_else(|_| {
        Err(PodRunnerError::Thread(
            "training pod thread panicked".to_owned(),
        ))
    })
}

/// #1161 finding 5 (round 2): the one reduction of a v3 pod end, applied by
/// every path that takes in v3 pod ends (the driver's intake and the
/// tripwire's rebuild from disk; any census or baseline reader of v3 pods
/// must use it too). Free diagnostic text that can quote host-dependent
/// content becomes its fixed class: a panic payload, a session error's
/// message, and an encoder refusal's text (its stop kind is its code). Every
/// other terminal reason (caps, the watchdog) is engine protocol text that
/// the census stop kinds key on, and a natural end's game-over reason stays
/// too. Stop kinds derived from a reduced end name its class ("panic:
/// panic", "session error <code>: session_error"): every v3 panic shares one
/// kind and session errors are keyed by code. D8 (v2) ends are never reduced.
pub fn host_free_end_v1(end: &GameEnd) -> GameEnd {
    match end {
        GameEnd::Panic { .. } => GameEnd::Panic {
            message: "panic".to_owned(),
        },
        GameEnd::SessionError { code, .. } => GameEnd::SessionError {
            code: code.clone(),
            message: "session_error".to_owned(),
        },
        GameEnd::Terminal {
            code,
            classification,
            ..
        } if classification == crate::cube_pilot_adapter_v1::ENCODER_REFUSAL_CLASSIFICATION => {
            GameEnd::Terminal {
                code: code.clone(),
                classification: classification.clone(),
                reason: classification.clone(),
            }
        }
        _ => end.clone(),
    }
}

/// The pod record a run hashes: for v3, every attempt's end is
/// [`host_free_end_v1`]; v2 (D8) records are unchanged.
fn hashed_pod(pod: &PodRecord, v3: bool) -> std::borrow::Cow<'_, PodRecord> {
    if !v3 {
        return std::borrow::Cow::Borrowed(pod);
    }
    let mut pod = pod.clone();
    for attempt in pod
        .games
        .iter_mut()
        .flat_map(|game| game.attempts.iter_mut())
    {
        attempt.end = host_free_end_v1(&attempt.end);
    }
    std::borrow::Cow::Owned(pod)
}

/// `pod` as the JSON value a stop or void record embeds.
fn hashed_pod_value(pod: &PodRecord, v3: bool) -> Result<Value, TrainingDriverError> {
    Ok(serde_json::to_value(hashed_pod(pod, v3).as_ref())?)
}

#[derive(Serialize)]
struct AttemptDiagnosticLine<'a> {
    schema: &'static str,
    update: u64,
    execution: u8,
    pod_index: u64,
    game: u32,
    attempt: u8,
    end: &'a GameEnd,
}

/// Schema of the unhashed per-pod diagnostics sidecar (#1161 finding 5).
pub const ATTEMPT_DIAGNOSTICS_SCHEMA_V1: &str = "mtg-kernel-cube-training-attempt-diagnostics/v1";

/// #1161 finding 5 (round 2): the unhashed sidecar of `pod`'s full attempt
/// ends whose hashed form differs (v3 only), one canonical JSON line each:
/// `diagnostics/update-NNNN/pod-NNNNNN.execution-E.jsonl`. Nothing is written
/// when no end was reduced. It is optional: every caller ignores a failure, so
/// it never decides a batch's outcome (round 3 finding 5).
fn write_pod_diagnostics(
    root: &Path,
    update: u64,
    execution: u8,
    pod: &PodRecord,
) -> Result<(), TrainingDriverError> {
    let mut lines = String::new();
    for game in &pod.games {
        for attempt in &game.attempts {
            if host_free_end_v1(&attempt.end) == attempt.end {
                continue;
            }
            let line = AttemptDiagnosticLine {
                schema: ATTEMPT_DIAGNOSTICS_SCHEMA_V1,
                update,
                execution,
                pod_index: pod.pod_index,
                game: game.game,
                attempt: attempt.attempt,
                end: &attempt.end,
            };
            lines.push_str(&to_canonical_compact_json(&line).map_err(TrainingDriverError::Pod)?);
            lines.push('\n');
        }
    }
    if lines.is_empty() {
        return Ok(());
    }
    let path = root
        .join("diagnostics")
        .join(update_name(update))
        .join(format!(
            "pod-{:06}.execution-{execution}.jsonl",
            pod.pod_index
        ));
    replace_bytes(root, &path, lines.as_bytes())
}

fn stop_from_failure(run: &str, update: u64, failure: BatchFailure, v3: bool) -> StopRecord {
    let pod = *failure.pod;
    let stop = pod.stop.clone();
    let attempts = stop
        .as_ref()
        .map_or_else(Vec::new, |stop| stop.attempts.clone());
    let mut batch = failure.completed;
    batch.push(pod.clone());
    StopRecord {
        schema: STOP_SCHEMA.to_owned(),
        kind: if batch.iter().any(|pod| {
            pod.games.iter().any(|game| {
                game.attempts
                    .iter()
                    .any(|attempt| is_watchdog_end(&attempt.end))
            })
        }) {
            "watchdog_stop".to_owned()
        } else {
            "retry_exhausted".to_owned()
        },
        run: run.to_owned(),
        batch_index: update,
        pod: Some(pod.pod_index),
        pairing: stop.as_ref().and_then(|stop| stop.pairing),
        game: stop.as_ref().map(|stop| stop.game),
        decks: stop.as_ref().map(|stop| stop.decks),
        attempts,
        hang: None,
        first_watchdog_pod: None,
        first_watchdog_game: None,
        second_watchdog_pod: None,
        second_watchdog_game: None,
        firing: None,
        process_death: None,
        error: None,
        batch: batch
            .iter()
            .map(|pod| hashed_pod_value(pod, v3).expect("pod json"))
            .collect(),
    }
}

struct Snapshot {
    model: Arc<ModelV1>,
    seat: Arc<ModelSeatForward>,
}

impl Snapshot {
    fn new(model: ModelV1, rows: Arc<ModelCardRowsV1>) -> Result<Self, String> {
        let model = Arc::new(model);
        let seat =
            ModelSeatForward::new(model.clone(), rows, 1).map_err(|error| error.to_string())?;
        Ok(Self {
            model,
            seat: Arc::new(seat),
        })
    }
}

/// Owns the exclusive run lock and active runner marker. The launcher must
/// drop the driver before a clean exit, including before `std::process::exit`.
/// Without a host-loss resume entry, the next open records a process-death
/// stop for an exit that skips cleanup.
pub struct TrainingDriver {
    config: RunConfig,
    model: Snapshot,
    optimizer: Optimizer,
    rows: Arc<ModelCardRowsV1>,
    next_update: u64,
    lineage: Vec<LineageSegment>,
    league: Vec<LeagueEntry>,
    current_pin: String,
    tripwire: TripwireTracker,
    census_rates: Option<CensusRates>,
    snapshots: BTreeMap<String, Snapshot>,
    runner: RunnerMarker,
    // The marker must be dropped before releasing the run lock.
    _run_lock: RunLock,
}

impl TrainingDriver {
    /// Derive the builder's checkpoint zero including its initial league entry, without IO.
    pub fn initial_state_sha256(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        init_seed: u64,
    ) -> Result<String, TrainingDriverError> {
        if config.segment != Segment::BuilderOnly {
            return Err(invalid("initial state requires a builder configuration"));
        }
        let mut config = config.clone();
        let model = Self::initial_model(rows, init_seed)?;
        let layout = model_layout_pin(&model);
        if !config.metadata.parameter_layout_sha256.is_empty()
            && config.metadata.parameter_layout_sha256 != layout
        {
            return Err(invalid(
                "configured parameter layout differs from the model",
            ));
        }
        config.metadata.parameter_layout_sha256 = layout;
        let optimizer = Optimizer::new(&model);
        let mut checkpoint = Checkpoint::new(
            &config,
            CubeModelState::from_model(&model, &optimizer),
            Vec::new(),
            0,
            Vec::new(),
            pin_reasons(&config, 0),
            optimizer.head_updates,
        )?;
        checkpoint
            .league
            .push(league_entry(&config.root, &checkpoint)?);
        checkpoint.refresh_pin()?;
        Ok(checkpoint.state_sha256)
    }

    fn initial_model(
        rows: &ModelCardRowsV1,
        init_seed: u64,
    ) -> Result<ModelV1, TrainingDriverError> {
        ModelV1::initialise_v1(
            rows.rows(),
            rows.table_width(),
            rows.dense_width(),
            init_seed,
        )
        .map_err(|error| TrainingDriverError::Update(error.to_string()))
    }
    pub fn open(
        config: RunConfig,
        rows: Arc<ModelCardRowsV1>,
        init_seed: u64,
    ) -> Result<Self, TrainingDriverError> {
        Self::open_with_lineage(config, rows, init_seed, Vec::new())
    }

    pub fn open_with_lineage(
        config: RunConfig,
        rows: Arc<ModelCardRowsV1>,
        init_seed: u64,
        lineage: Vec<LineageSegment>,
    ) -> Result<Self, TrainingDriverError> {
        let model = Self::initial_model(&rows, init_seed)?;
        let optimizer = Optimizer::new(&model);
        Self::open_from_state(
            config,
            rows,
            model,
            optimizer,
            lineage,
            Vec::new(),
            None,
            false,
        )
    }

    fn restore_archived_initial_checkpoint(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        source_checkpoint: &Checkpoint,
        expected_source_state_sha256: &str,
    ) -> Result<(ModelV1, Optimizer), TrainingDriverError> {
        if config.segment != Segment::BuilderOnly {
            return Err(invalid(
                "initial checkpoint restart requires a builder configuration",
            ));
        }
        source_checkpoint.validate()?;
        if source_checkpoint.state_sha256 != expected_source_state_sha256 {
            return Err(invalid(
                "archived initial checkpoint state sha256 differs from pin",
            ));
        }
        if source_checkpoint.segment != Segment::BuilderOnly
            || source_checkpoint.update != 0
            || source_checkpoint.head_updates != HeadUpdates::default()
            || source_checkpoint.boundary.is_some()
            || !source_checkpoint.lineage.is_empty()
        {
            return Err(invalid(
                "archived initial checkpoint is not an untrained builder checkpoint 0",
            ));
        }
        // D11.5 item 4: an M5 restart starts from an earlier M5 lineage's B1
        // checkpoint 0, bound to the m5-train namespace it records. A smoke, D8 or
        // namespace-less checkpoint is refused.
        if config.namespace == M5_NAMESPACE {
            let earlier = source_checkpoint.namespace.as_deref() == Some(M5_NAMESPACE)
                && match (m5_run_phase(&source_checkpoint.run), &config.m5) {
                    (Some((M5Phase::B1, source)), Some(binding)) => source < binding.lineage,
                    _ => false,
                };
            if !earlier {
                return Err(invalid(
                    "an M5 restart's checkpoint 0 must come from an earlier m5-train b<n> lineage",
                ));
            }
        }
        if source_checkpoint.card_index_sha256 != config.pins.card_index
            || source_checkpoint.cube_table_sha256 != config.pins.cube_table
            || source_checkpoint.card_database_sha256 != config.metadata.card_database_sha256
            || source_checkpoint.column_scales != config.metadata.column_scales
            || source_checkpoint.dense_fields != config.metadata.dense_fields
            || source_checkpoint.training_math != config.metadata.training_math
            || source_checkpoint.sampler != config.metadata.sampler
            || source_checkpoint.constants != config.metadata.constants
            || source_checkpoint.model_identity != config.metadata.model_identity
        {
            return Err(invalid(
                "archived initial checkpoint metadata differs from run configuration",
            ));
        }
        let template =
            ModelV1::initialise_v1(rows.rows(), rows.table_width(), rows.dense_width(), 0)
                .map_err(|error| TrainingDriverError::Update(error.to_string()))?;
        if source_checkpoint.parameter_layout_sha256 != model_layout_pin(&template) {
            return Err(invalid(
                "archived initial checkpoint parameter layout differs from model",
            ));
        }
        source_checkpoint
            .model
            .restore(template, source_checkpoint.head_updates)
            .map_err(TrainingDriverError::Update)
    }

    /// Derive the restarted builder's full canonical checkpoint-0 state digest
    /// (including its initial league entry) from an archived pinned initial
    /// checkpoint, without drawing any initialiser seed or performing IO.
    pub fn initial_state_sha256_from_checkpoint(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        source_checkpoint: &Checkpoint,
        expected_source_state_sha256: &str,
    ) -> Result<String, TrainingDriverError> {
        let mut config = config.clone();
        let (model, optimizer) = Self::restore_archived_initial_checkpoint(
            &config,
            rows,
            source_checkpoint,
            expected_source_state_sha256,
        )?;
        let layout = model_layout_pin(&model);
        if !config.metadata.parameter_layout_sha256.is_empty()
            && config.metadata.parameter_layout_sha256 != layout
        {
            return Err(invalid(
                "configured parameter layout differs from the model",
            ));
        }
        config.metadata.parameter_layout_sha256 = layout;
        let mut checkpoint = Checkpoint::new(
            &config,
            CubeModelState::from_model(&model, &optimizer),
            Vec::new(),
            0,
            Vec::new(),
            pin_reasons(&config, 0),
            optimizer.head_updates,
        )?;
        checkpoint
            .league
            .push(league_entry(&config.root, &checkpoint)?);
        checkpoint.refresh_pin()?;
        Ok(checkpoint.state_sha256)
    }

    /// Open a restarted builder-only run by loading an archived pinned initial
    /// checkpoint (D0.12 / D0.18) without drawing the initialiser seed again.
    /// Refinement 7: the exact run.json bytes a fresh builder open publishes,
    /// derived in memory without touching the store.
    pub fn planned_run_json(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        init_seed: u64,
    ) -> Result<Vec<u8>, TrainingDriverError> {
        let mut config = config.clone();
        let model = Self::initial_model(rows, init_seed)?;
        derive_published_fields(&mut config, &model_layout_pin(&model))?;
        json_bytes(&config)
    }

    /// Refinement 8: the exact run.json bytes `start_pick_phase` publishes for a
    /// fresh pick phase after the completed builder `builder` (its verified
    /// plan, with `root` set), derived read-only: the same layout copy, the
    /// shared derivation, and the boundary from the builder's last published
    /// update receipt.
    pub fn planned_pick_run_json(
        builder: &RunConfig,
        config: &RunConfig,
    ) -> Result<Vec<u8>, TrainingDriverError> {
        let mut config = config.clone();
        if config.metadata.parameter_layout_sha256.is_empty() {
            config.metadata.parameter_layout_sha256 =
                builder.metadata.parameter_layout_sha256.clone();
        }
        let layout = config.metadata.parameter_layout_sha256.clone();
        derive_published_fields(&mut config, &layout)?;
        let last = published_update_indices(&builder.root, builder.runtime_host.as_deref())?
            .last()
            .copied()
            .ok_or_else(|| invalid("empty builder segment"))?;
        let receipt: UpdateReceipt = read_json(
            &builder
                .root
                .join("updates")
                .join(update_name(last))
                .join("update.json"),
        )?;
        config.boundary = Some(PickBoundary {
            builder_run: builder.run.clone(),
            builder_final_state_sha256: receipt.after_state_sha256,
        });
        json_bytes(&config)
    }

    /// Round 21 finding 1, read-only: the league snapshots a pick phase would
    /// inherit from the completed builder `builder` (its verified plan, with
    /// `root`), checked as `start_pick_phase` checks them, so a plan refuses
    /// before anything is written.
    /// The roster a completed predecessor (B1 before K1, K1 before K2) hands
    /// on, from its last published checkpoint, each snapshot checked against
    /// the run that produced it (PR5 round 2, finding 1), before anything is
    /// written.
    pub fn check_predecessor_league(previous: &RunConfig) -> Result<(), TrainingDriverError> {
        Self::check_predecessor_league_by_run(previous).map_err(Into::into)
    }

    /// PR5 round 4 (finding 1): [`Self::check_predecessor_league`], each
    /// failure naming the run it concerns (`previous`, or a run its roster's
    /// origins name).
    pub fn check_predecessor_league_by_run(previous: &RunConfig) -> Result<(), ContinuationError> {
        let this = predecessor_of(&previous.run);
        let host = previous.runtime_host.as_deref();
        let last = published_update_indices(&previous.root, host)
            .map_err(&this)?
            .last()
            .copied()
            .ok_or_else(|| this(invalid("empty predecessor segment")))?;
        let checkpoint: Checkpoint = read_json(
            &previous
                .root
                .join("updates")
                .join(update_name(last))
                .join("checkpoint.json"),
        )
        .map_err(&this)?;
        checkpoint.validate().map_err(&this)?;
        let mut previous = previous.clone();
        previous.root = store_root(&previous.root).map_err(&this)?;
        verified_league_on_chain(&previous, &checkpoint.league, host).map(|_| ())
    }

    /// Round 22 finding 1: the generated files beyond run.json that a fresh
    /// builder open publishes and hashes (its league snapshot and checkpoint
    /// 0), derived in memory as `open_from_state` derives them. Nothing is
    /// written.
    pub fn planned_initial_files(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        init_seed: u64,
    ) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
        let model = Self::initial_model(rows, init_seed)?;
        let optimizer = Optimizer::new(&model);
        planned_initial_files_from(config.clone(), &model, &optimizer)
    }

    /// `planned_initial_files` for a builder that restarts from an archived checkpoint.
    pub fn planned_initial_files_from_checkpoint(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        source_checkpoint: &Checkpoint,
        expected_source_state_sha256: &str,
    ) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
        let (model, optimizer) = Self::restore_archived_initial_checkpoint(
            config,
            rows,
            source_checkpoint,
            expected_source_state_sha256,
        )?;
        planned_initial_files_from(config.clone(), &model, &optimizer)
    }

    /// `planned_run_json` for a builder that restarts from an archived checkpoint.
    pub fn planned_run_json_from_checkpoint(
        config: &RunConfig,
        rows: &ModelCardRowsV1,
        source_checkpoint: &Checkpoint,
        expected_source_state_sha256: &str,
    ) -> Result<Vec<u8>, TrainingDriverError> {
        let mut config = config.clone();
        let (model, _) = Self::restore_archived_initial_checkpoint(
            &config,
            rows,
            source_checkpoint,
            expected_source_state_sha256,
        )?;
        derive_published_fields(&mut config, &model_layout_pin(&model))?;
        json_bytes(&config)
    }

    pub fn open_from_initial_checkpoint(
        config: RunConfig,
        rows: Arc<ModelCardRowsV1>,
        source_checkpoint: &Checkpoint,
        expected_source_state_sha256: &str,
    ) -> Result<Self, TrainingDriverError> {
        let (model, optimizer) = Self::restore_archived_initial_checkpoint(
            &config,
            &rows,
            source_checkpoint,
            expected_source_state_sha256,
        )?;
        Self::open_from_state(
            config,
            rows,
            model,
            optimizer,
            Vec::new(),
            Vec::new(),
            None,
            true,
        )
    }

    /// Open an already-prepared pick-phase run from its staged boundary journal
    /// without drawing any initialiser seed.
    pub fn open_existing_pick_phase(
        config: RunConfig,
        rows: Arc<ModelCardRowsV1>,
    ) -> Result<Self, TrainingDriverError> {
        // PR5 round 3 (Q4 for every M5 K2 open): an M5 K2 opens only through
        // `open_continuation` on its checked predecessor; the staged journal of
        // any other continuation is refused in `open_from_state`, also before
        // any write. K1 and D8 pick phases are unchanged.
        if config.namespace == M5_NAMESPACE
            && m5_run_phase(&config.run).is_some_and(|(phase, _)| phase == M5Phase::K2)
            && !config.continuation_checked
        {
            return Err(invalid(
                "an M5 K2 opens only through open_continuation on its checked predecessor",
            ));
        }
        // PR5: a completed K1 is opened read-only (`ReadCompletedBuilder`, the
        // completed-predecessor intent) as K2's predecessor; nothing is written.
        if config.segment != Segment::PickPhase
            || !matches!(
                config.open_intent,
                OpenIntent::Run | OpenIntent::ReadCompletedBuilder
            )
        {
            return Err(invalid(
                "open_existing_pick_phase requires a prepared pick-phase run",
            ));
        }
        // The staged journal must exist before the lock is taken, so a
        // missing one refuses before anything is created. #1161 round 5 item
        // 2: it is checked here by link metadata only (a link is damage) and
        // read under the lock, in `open_from_state`; round 4 item 2: its
        // checks (validation, the layout comparison, the model it restores)
        // run there after the stop classification, restoring the model into
        // this template.
        let journal = config.root.join("pick-boundary.json");
        if unlinked_entry(&config.root, &journal)?.is_none() {
            // The missing-journal refusal, as before: the I/O error of a read.
            fs::symlink_metadata(&journal)?;
        }
        let template =
            ModelV1::initialise_v1(rows.rows(), rows.table_width(), rows.dense_width(), 0)
                .map_err(|error| TrainingDriverError::Update(error.to_string()))?;
        let optimizer = Optimizer::new(&template);
        Self::open_from_state(
            config,
            rows,
            template,
            optimizer,
            Vec::new(),
            Vec::new(),
            None,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn open_from_state(
        mut config: RunConfig,
        rows: Arc<ModelCardRowsV1>,
        mut initial_model: ModelV1,
        mut initial_optimizer: Optimizer,
        initial_lineage: Vec<LineageSegment>,
        initial_league: Vec<LeagueEntry>,
        builder_boundary: Option<PickInheritance<'_>>,
        verify_initial_checkpoint: bool,
    ) -> Result<Self, TrainingDriverError> {
        // #1161 round 6 item 2: one spelling of the run root throughout.
        config.root = store_root(&config.root)?;
        derive_published_fields(&mut config, &model_layout_pin(&initial_model))?;
        let layout = config.metadata.parameter_layout_sha256.clone();
        let census_rates = match (&config.tripwire, &config.census_evidence) {
            // Round 24 finding 3: verified evidence serves only the census it
            // was verified for; any other pin is refused, never substituted.
            (TripwireMode::Full { baseline }, Some(evidence)) => {
                if evidence.pin != *baseline {
                    return Err(invalid(
                        "the verified census evidence belongs to another census than the run's pin",
                    ));
                }
                Some(evidence.rates.clone())
            }
            (TripwireMode::Full { baseline }, None) => {
                let files = config.tripwire_files.as_ref().ok_or_else(|| {
                    invalid("matching census-b baseline needs its pinned evidence")
                })?;
                Some(baseline.load(files)?)
            }
            _ => None,
        };
        if config.label != "shakedown"
            && config.label != M4_SMOKE_LABEL
            && initial_lineage
                .iter()
                .any(|entry| entry.pilots.contains(&PilotKind::Uniform))
        {
            return Err(invalid(
                "a non-shakedown run cannot start from a uniform-pilot lineage",
            ));
        }
        config.check_open_intent(false)?;
        let run_lock = RunLock::acquire(&config)?;
        config.check_open_intent(true)?;
        // #1161 round 4 item 1: no links anywhere in the store, checked
        // before open reads anything else in it.
        refuse_store_links(&config.root)?;
        // #1161 round 4 item 2: the durable receipts are validated, and then
        // the stop state is classified once, before any comparison of plan,
        // pin, range or tripwire and before any recovery step, on every entry
        // point. Only a run that holds no stop continues; D8 first finishes
        // the publication of a batch whose stop is outstanding, and nothing
        // else (residual 1).
        let receipts = durable_receipts(&config.root)?;
        let read_only = config.open_intent == OpenIntent::ReadCompletedBuilder;
        refuse_stops(&config, read_only)?;
        let initial_path = config.root.join("initial/checkpoint.json");
        if verify_initial_checkpoint {
            if config.segment == Segment::BuilderOnly && initial_path.try_exists()? {
                let mut expected_initial = Checkpoint::new(
                    &config,
                    CubeModelState::from_model(&initial_model, &initial_optimizer),
                    initial_league.clone(),
                    0,
                    initial_lineage.clone(),
                    pin_reasons(&config, 0),
                    initial_optimizer.head_updates,
                )?;
                if expected_initial.league.is_empty() {
                    expected_initial
                        .league
                        .push(league_entry(&config.root, &expected_initial)?);
                    expected_initial.refresh_pin()?;
                }
                let stored_initial: Checkpoint = read_json(&initial_path)?;
                // #1161 round 4 item 4: a stored checkpoint that fails
                // validation is store damage, as on every other path.
                stored_initial.validate().map_err(as_damage)?;
                if stored_initial.state_sha256 != expected_initial.state_sha256 {
                    return Err(damaged(
                        "stored initial checkpoint differs from expected canonical checkpoint 0",
                    ));
                }
            } else if config.segment == Segment::PickPhase {
                // A prepared pick phase (`open_existing_pick_phase`, the only
                // caller here): its journal's checkpoint is validated, its
                // layout compared and its model restored into the template.
                let journal = config.root.join("pick-boundary.json");
                let record: BoundaryRecord = read_json(&journal)?;
                record.checkpoint.validate()?;
                if record.checkpoint.parameter_layout_sha256 != model_layout_pin(&initial_model) {
                    return Err(invalid(
                        "pick-phase initial checkpoint parameter layout differs from model",
                    ));
                }
                (initial_model, initial_optimizer) = record
                    .checkpoint
                    .model
                    .restore(initial_model, record.checkpoint.head_updates)
                    .map_err(TrainingDriverError::Update)?;
                // PR5: a K1 journal names its builder boundary, a K2 journal
                // its continuation of K1; exactly one, the requested one.
                let staged = Inherited::of(&record.config);
                if staged.is_none()
                    || record.checkpoint.boundary != record.config.boundary
                    || record.checkpoint.segment != Segment::PickPhase
                    || record.checkpoint.run != config.run
                    || record.checkpoint.update != 0
                    || (Inherited::present(&config) && Inherited::of(&config) != staged)
                {
                    return Err(invalid(
                        "pick phase boundary differs from its staged checkpoint",
                    ));
                }
                let mut expected_cfg = config.clone();
                Inherited::set(&mut expected_cfg, staged.clone());
                check_run_plan(&record.config, &expected_cfg)?;
                let run_path = config.root.join("run.json");
                if run_path.try_exists()? {
                    let saved: RunConfig = read_json(&run_path)?;
                    if Inherited::of(&saved) != staged {
                        return Err(invalid(
                            "pick phase boundary differs from its staged checkpoint",
                        ));
                    }
                    check_run_plan(&saved, &expected_cfg)?;
                }
                if initial_path.try_exists()?
                    && read_regular_file_v1(&initial_path)? != json_bytes(&record.checkpoint)?
                {
                    return Err(invalid(format!(
                        "immutable file differs: {}",
                        initial_path.display()
                    )));
                }
            }
        }
        let resume_receipt = check_resume(&config, &run_lock, receipts)?;
        let replay_uncommitted_batch =
            if config.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch {
                resume_receipt.as_ref().map(|receipt| receipt.batch_index)
            } else {
                None
            };
        // #1161 round 2, findings 1 and 2: open's reads come first. Every check
        // open performs runs here against the planned store (recovery's
        // renames, and every mirror, ledger copy and file recovery or open
        // would write), on every entry point, the clean reopen included, and
        // any of them can refuse before the first write: no receipt is
        // published and no pending state is removed until the plan passes.
        //
        // Round 20 finding 1: a completed builder opened as a pick phase's
        // predecessor is read-only (`read_only` above). Its preflight requires
        // no marker and no pending batch, so there is nothing to recover, and
        // recovery's repair writes are skipped; nothing in the builder's
        // directory is written.
        let mut store = PlannedStore::new(&config.root, config.runtime_host.as_deref());
        let run_path = config.root.join("run.json");
        // Main's refusal order (#1161 round 3, PR CI): a resumed run's plan is
        // compared before recovery, as before the receipt was published.
        if resume_receipt.is_some() {
            let saved: RunConfig = store.read_json(&run_path)?;
            if config.segment == Segment::PickPhase && !Inherited::present(&config) {
                Inherited::set(&mut config, Inherited::of(&saved));
            }
            check_run_plan(&saved, &config)?;
        }
        if !read_only {
            store.plan_recovery(replay_uncommitted_batch)?;
        }
        let indices = store.plan_published()?;
        if config.segment == Segment::PickPhase {
            let boundary_source = if let Some((boundary, builder_root, league)) = builder_boundary {
                // Round 21 finding 1: exactly the bytes `verified_league`
                // checked before anything was written for the pick phase.
                for (path, bytes) in &league {
                    let destination = config.root.join(path);
                    if builder_root.join(path) != destination {
                        store.publish(destination, bytes.clone())?;
                    }
                }
                Some(boundary)
            } else {
                None
            };
            let journal = config.root.join("pick-boundary.json");
            let record = if store.exists(&journal)? {
                store.read_json::<BoundaryRecord>(&journal)?
            } else {
                let source = boundary_source
                    .clone()
                    .ok_or_else(|| invalid("pick phase requires a staged builder boundary"))?;
                Inherited::set(&mut config, Some(source));
                let checkpoint = Checkpoint::new(
                    &config,
                    CubeModelState::from_model(&initial_model, &initial_optimizer),
                    initial_league.clone(),
                    0,
                    initial_lineage.clone(),
                    pin_reasons(&config, 0),
                    initial_optimizer.head_updates,
                )?;
                let record = BoundaryRecord {
                    config: config.clone(),
                    checkpoint,
                };
                store.publish(journal.clone(), json_bytes(&record)?)?;
                record
            };
            record.checkpoint.validate()?;
            let staged = Inherited::of(&record.config);
            let requested = Inherited::of(&config).or(boundary_source.clone());
            if staged.is_none()
                || record.checkpoint.boundary != record.config.boundary
                || record.checkpoint.segment != Segment::PickPhase
                || record.checkpoint.run != config.run
                || record.checkpoint.update != 0
                || (Inherited::present(&config) && Inherited::of(&config).is_none())
                || requested.is_some_and(|requested| Some(requested) != staged)
            {
                return Err(invalid(
                    "pick phase boundary differs from its staged checkpoint",
                ));
            }
            // PR5 round 3: a continuation's journal opens only on its checked
            // predecessor (`start_continuation`, `open_continuation`), never
            // from the journal alone, a resumed open's included.
            if matches!(staged, Some(Inherited::Continue(_))) && !config.continuation_checked {
                return Err(invalid(
                    "a continuation opens only through start_continuation or open_continuation on its checked predecessor",
                ));
            }
            Inherited::set(&mut config, staged);
            // PR5 round 2 (finding 3): the M5 policy holds on the persisted
            // inheritance (only K2 continues, its own lineage's K1), checked
            // once it is adopted and before any write.
            config.validate()?;
            check_run_plan(&record.config, &config)?;
            store.publish(initial_path.clone(), json_bytes(&record.checkpoint)?)?;
            if !store.exists(&run_path)? {
                store.publish(run_path.clone(), json_bytes(&record.config)?)?;
            }
        } else if Inherited::present(&config) {
            return Err(invalid("builder-only run has a pick phase boundary"));
        }
        if store.exists(&run_path)? {
            let mut saved: RunConfig = store.read_json(&run_path)?;
            check_run_plan(&saved, &config)?;
            let gate_path = config.root.join("gate-pin.json");
            let durable_gate = if store.exists(&gate_path)? {
                Some(store.read_json::<PilotPin>(&gate_path)?)
            } else {
                None
            };
            let saved_gate = saved
                .pilot
                .switch
                .as_ref()
                .and_then(|switch| switch.gate.as_ref());
            let proposed = config
                .pilot
                .switch
                .as_ref()
                .and_then(|switch| switch.gate.as_ref());
            let gate = durable_gate
                .clone()
                .or_else(|| saved_gate.cloned())
                .or_else(|| proposed.cloned());
            if let Some(gate) = gate {
                if config.pilot.switch.is_none()
                    || [saved_gate, proposed]
                        .into_iter()
                        .flatten()
                        .any(|pin| pin != &gate)
                {
                    return Err(invalid("resume changed the fixed gate pin"));
                }
                config.pilot.switch.as_mut().unwrap().gate = Some(gate.clone());
                if let Some(&last) = indices.last() {
                    let receipt: UpdateReceipt =
                        store.read_json(&store.batch_file(last, "update.json")?)?;
                    check_published_pilot(&config.pilot, last, &receipt.pilot)?;
                }
                store.plan_gate(&mut saved, &gate)?;
            }
        } else {
            store.publish(run_path.clone(), json_bytes(&config)?)?;
            if let Some(gate) = config
                .pilot
                .switch
                .as_ref()
                .and_then(|switch| switch.gate.as_ref())
            {
                store.publish(config.root.join("gate-pin.json"), json_bytes(gate)?)?;
            }
        }

        let (mut checkpoint, new_initial) = if let Some(&update) = indices.last() {
            (
                store.read_json::<Checkpoint>(&store.batch_file(update, "checkpoint.json")?)?,
                false,
            )
        } else if store.exists(&initial_path)? {
            (store.read_json::<Checkpoint>(&initial_path)?, false)
        } else {
            (
                Checkpoint::new(
                    &config,
                    CubeModelState::from_model(&initial_model, &initial_optimizer),
                    initial_league.clone(),
                    0,
                    initial_lineage,
                    pin_reasons(&config, 0),
                    initial_optimizer.head_updates,
                )?,
                true,
            )
        };
        // #1161 round 3 finding 7: a stored checkpoint (the head's, or the
        // initial one) that fails validation is store damage, as round 1's
        // plan reported it; a newly derived checkpoint 0 keeps its own error.
        if new_initial {
            checkpoint.validate()?;
        } else {
            checkpoint.validate().map_err(as_damage)?;
        }
        if checkpoint.run != config.run
            || checkpoint.segment != config.segment
            || checkpoint.parameter_layout_sha256 != layout
            || checkpoint.boundary != config.boundary
        {
            return Err(invalid("checkpoint belongs to another segment"));
        }
        if config.label != "shakedown"
            && checkpoint
                .lineage
                .iter()
                .any(|entry| entry.pilots.contains(&PilotKind::Uniform))
        {
            return Err(invalid(
                "a non-shakedown run cannot start from a uniform-pilot lineage",
            ));
        }
        if new_initial {
            if checkpoint.league.is_empty() {
                let entry = league_entry(&config.root, &checkpoint)?;
                store.publish(config.root.join(&entry.path), json_bytes(&checkpoint)?)?;
                checkpoint.league.push(entry);
                checkpoint.refresh_pin()?;
            }
            store.publish(initial_path.clone(), json_bytes(&checkpoint)?)?;
        }
        if let Some(&last) = indices.last() {
            let receipt: UpdateReceipt =
                store.read_json(&store.batch_file(last, "update.json")?)?;
            if receipt.after_state_sha256 != checkpoint.state_sha256
                || receipt.checkpoint_number != checkpoint.update
                || checkpoint.update != last + 1
                || receipt.segment != checkpoint.segment
                || receipt.head_updates != checkpoint.head_updates
            {
                return Err(damaged(
                    "checkpoint differs from its published update receipt",
                ));
            }
            check_published_pilot(&config.pilot, last, &receipt.pilot)?;
        }
        let next_update = indices.last().map_or(0, |update| update + 1);
        let tripwire = tripwire_from(
            &store.published_sources(),
            census_rates.as_ref(),
            config.tripwire_window_games.clone(),
        )?;
        if tripwire.firing.is_some() && !indices.is_empty() {
            let last = *indices.last().unwrap();
            if !store.exists(&store.batch_file(last, "stop.json")?)? {
                return Err(invalid("a published tripwire firing has no stop record"));
            }
        }
        // #1161 finding 2: what the next batch reads first is part of the plan:
        // every league snapshot the head names (restored or written above, or
        // already present), and under L3 the void record of the batch to replay.
        for entry in &checkpoint.league {
            let bytes = store
                .read(&config.root.join(&entry.path))?
                .ok_or_else(|| damaged("an active league snapshot is missing"))?;
            league_snapshot_for(entry, &layout, &bytes).map_err(as_damage)?;
        }
        if config.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch {
            void_execution(&config.root, next_update)?;
        }
        let (model, optimizer) = checkpoint
            .model
            .restore(initial_model, checkpoint.head_updates)
            .map_err(TrainingDriverError::Update)?;
        let model = Snapshot::new(model, rows.clone()).map_err(TrainingDriverError::Update)?;

        // #1161 round 3 finding 4: a read-only open (a completed builder
        // inspected as a pick phase's predecessor) never writes. A file its
        // plan would create or replace, such as a missing gate pin, is refused
        // here, never published.
        if read_only {
            if let Some((path, _, _)) = store.writes.first() {
                return Err(damaged(format!(
                    "a read-only open would write {}",
                    path.strip_prefix(&config.root).unwrap_or(path).display()
                )));
            }
        }
        // #1890: the plan's last check, so every other refusal still comes first.
        store.check_one_history()?;
        // The plan has passed: the first write. The receipt and marker, then
        // recovery, then open's own writes, all as planned. (A stopped run
        // was refused before the comparisons, by `refuse_stops`; the ledger
        // check after recovery stays as a guard.)
        let runner = match resume_receipt {
            Some(receipt) => Some(RunnerMarker::open(&config.root, Some(receipt))?),
            None => None,
        };
        if !read_only {
            store.apply_recovery()?;
        }
        check_stop_ledger(&config.root)?;
        if !read_only {
            store.apply_writes()?;
        }
        let runner = match runner {
            Some(mut runner) => {
                runner.finish_batch();
                runner
            }
            // A read-only predecessor open publishes no runner marker, so a
            // crash during a pick phase's preparation leaves the builder as it was.
            None if read_only => RunnerMarker::read_only(&config.root),
            None => RunnerMarker::open(&config.root, None)?,
        };
        Ok(Self {
            current_pin: checkpoint.state_sha256,
            model,
            optimizer,
            rows,
            next_update,
            lineage: checkpoint.lineage.clone(),
            league: checkpoint.league.clone(),
            tripwire,
            census_rates,
            snapshots: BTreeMap::new(),
            runner,
            _run_lock: run_lock,
            config,
        })
    }

    pub fn start_pick_phase(
        previous: &Self,
        mut config: RunConfig,
    ) -> Result<Self, TrainingDriverError> {
        check_stop_ledger(&previous.config.root)?;
        if previous.config.segment != Segment::BuilderOnly
            || config.segment != Segment::PickPhase
            || previous.next_update != previous.config.total_updates()
        {
            return Err(invalid(
                "the pick phase requires a completed builder segment",
            ));
        }
        if config.namespace != previous.config.namespace
            || config.label != previous.config.label
            || config.run == previous.config.run
        {
            return Err(invalid(
                "the pick phase needs a new run id in the same namespace and run mode",
            ));
        }
        if config.metadata.parameter_layout_sha256.is_empty() {
            config.metadata.parameter_layout_sha256 =
                previous.config.metadata.parameter_layout_sha256.clone();
        }
        if config.pins != previous.config.pins
            || config.platform != previous.config.platform
            || config.metadata != previous.config.metadata
            || config.launch_pins != previous.config.launch_pins
            || config.m5 != previous.config.m5
        {
            return Err(invalid("the segment boundary changed model or input pins"));
        }
        let (model, optimizer) = Self::pick_initial_state(previous)?;
        // Round 21 finding 1: every inherited league snapshot is read and
        // checked before the pick phase's directory or lock is created; PR5
        // round 2: each against the run that produced it.
        let league = verified_league_by_origin(
            &previous.config,
            &previous.league,
            previous.config.runtime_host.as_deref(),
        )?;
        Self::open_from_state(
            config,
            previous.rows.clone(),
            model,
            optimizer,
            previous.lineage.clone(),
            previous.league.clone(),
            Some((
                Inherited::Pick(PickBoundary {
                    builder_run: previous.config.run.clone(),
                    builder_final_state_sha256: previous.current_pin.clone(),
                }),
                &previous.config.root,
                league,
            )),
            false,
        )
    }

    /// PR5 (D11.5 item 3; PR5 rulings Q4): K2 after the completed K1 `previous`
    /// of the same lineage (opened read-only). Nothing is copied or reset: the
    /// model, every Adam moment and step counter, `head_updates`, the league and
    /// the lineage carry over unchanged, each checked against K1's final
    /// published checkpoint; only the pilot changes, so K2's `run.json` names
    /// the gate as its initial pilot and records `continues`.
    ///
    /// PR5 round 4 (finding 2): only a fresh, proof-free preparation starts a
    /// continuation (`OpenIntent::PrepareFresh`, whose open refuses any existing
    /// store, and no resume proof); an existing store, a journal-only one
    /// included, reopens through [`Self::open_continuation`]'s full comparison.
    pub fn start_continuation(
        previous: &Self,
        mut config: RunConfig,
    ) -> Result<Self, ContinuationError> {
        if config.open_intent != OpenIntent::PrepareFresh || config.resume.is_some() {
            return Err(ContinuationError::Own(invalid(
                "a continuation starts only as a fresh, proof-free preparation; an existing store reopens through open_continuation",
            )));
        }
        // PR5 round 2 (finding 1): the roster's snapshots are checked against
        // the runs that produced them, and these are the bytes copied.
        let league = Self::check_continuation(previous, &mut config)?;
        config.continuation_checked = true;
        let (model, optimizer) =
            Self::continued_state(previous).map_err(predecessor_of(&previous.config.run))?;
        Self::open_from_state(
            config,
            previous.rows.clone(),
            model,
            optimizer,
            previous.lineage.clone(),
            previous.league.clone(),
            Some((
                Inherited::Continue(Continuation {
                    run: previous.config.run.clone(),
                    final_state_sha256: previous.current_pin.clone(),
                }),
                &previous.config.root,
                league,
            )),
            false,
        )
        .map_err(ContinuationError::Own)
    }

    /// The checks `start_continuation` makes before anything is written, shared
    /// with `planned_continuation_files`: a completed pick phase and a new
    /// pick-phase run in the same namespace and mode, equal pins, an M5 binding
    /// that only adds the gate's config digest (or none on either side), and the
    /// predecessor's final published checkpoint equal to the state it carries,
    /// and (PR5 round 2, finding 1) every snapshot of the roster it carries
    /// checked against the run that produced it. Returns those snapshots'
    /// verified bytes, the ones a continuation copies. The M5 policy (only K2
    /// continues, and only its own lineage's K1) is `validate_m5`'s, on the
    /// `continues` this records.
    ///
    /// Round 4 (finding 1): every failure here is the predecessor's (its stop
    /// records, final endpoint and roster origins, each naming the run read).
    fn check_continuation(
        previous: &Self,
        config: &mut RunConfig,
    ) -> Result<Vec<(String, Vec<u8>)>, ContinuationError> {
        let this = predecessor_of(&previous.config.run);
        check_stop_ledger(&previous.config.root).map_err(&this)?;
        if previous.config.segment != Segment::PickPhase
            || config.segment != Segment::PickPhase
            || previous.next_update != previous.config.total_updates()
        {
            return Err(this(invalid(
                "a continuation needs a completed pick phase and a pick-phase run",
            )));
        }
        if config.namespace != previous.config.namespace
            || config.label != previous.config.label
            || config.run == previous.config.run
        {
            return Err(this(invalid(
                "a continuation needs a new run id in the same namespace and run mode",
            )));
        }
        if config.metadata.parameter_layout_sha256.is_empty() {
            config.metadata.parameter_layout_sha256 =
                previous.config.metadata.parameter_layout_sha256.clone();
        }
        let binding_carries = match (&previous.config.m5, &config.m5) {
            (Some(before), Some(after)) => {
                before.gate_config_sha256.is_none()
                    && after.gate_config_sha256.is_some()
                    && before.build_record_sha256 == after.build_record_sha256
                    && before.pilot_config_sha256 == after.pilot_config_sha256
                    && before.sizing == after.sizing
                    && before.lineage == after.lineage
            }
            (None, None) => true,
            _ => false,
        };
        if config.pins != previous.config.pins
            || config.platform != previous.config.platform
            || config.metadata != previous.config.metadata
            || config.launch_pins != previous.config.launch_pins
            || !binding_carries
            || Inherited::present(config)
        {
            return Err(this(invalid(
                "the segment boundary changed model or input pins",
            )));
        }
        // Rulings Q4: what K2 carries equals K1's final published checkpoint.
        let host = previous.config.runtime_host.as_deref();
        let last = published_update_indices(&previous.config.root, host)
            .map_err(&this)?
            .last()
            .copied()
            .ok_or_else(|| this(invalid("empty predecessor segment")))?;
        let path = previous
            .config
            .root
            .join("updates")
            .join(update_name(last))
            .join("checkpoint.json");
        let published: Checkpoint = read_json(&path).map_err(&this)?;
        published.validate().map_err(as_damage).map_err(&this)?;
        let carried = previous.checkpoint().map_err(&this)?;
        if published.state_sha256 != previous.current_pin
            || carried.state_sha256 != previous.current_pin
            || json_bytes(&published.model).map_err(&this)?
                != json_bytes(&carried.model).map_err(&this)?
            || published.head_updates != carried.head_updates
            || published.league != carried.league
            || published.lineage != carried.lineage
        {
            return Err(this(damaged(
                "the predecessor's final published checkpoint differs from the state it carries",
            )));
        }
        verified_league_on_chain(&previous.config, &previous.league, host)
    }

    /// K2's initial model and optimizer: K1's final state, unchanged.
    fn continued_state(previous: &Self) -> Result<(ModelV1, Optimizer), TrainingDriverError> {
        let model = previous.model.model.as_ref().clone();
        CubeModelState::from_model(&model, &previous.optimizer)
            .restore(model, previous.head_updates())
            .map_err(TrainingDriverError::Update)
    }

    /// Refinement 8, read-only: every generated file a fresh K2 publishes and
    /// hashes (run.json, checkpoint 0 and the boundary journal), derived from
    /// the completed K1 `previous` as `start_continuation` and `open_from_state`
    /// derive them. Nothing is written.
    pub fn planned_continuation_files(
        previous: &Self,
        config: &RunConfig,
    ) -> Result<Vec<(String, Vec<u8>)>, ContinuationError> {
        let (record, _) = Self::planned_continuation(previous, config)?;
        let derived = || -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
            Ok(vec![
                ("run.json".to_owned(), json_bytes(&record.config)?),
                (
                    "initial/checkpoint.json".to_owned(),
                    json_bytes(&record.checkpoint)?,
                ),
                ("pick-boundary.json".to_owned(), json_bytes(&record)?),
            ])
        };
        derived().map_err(predecessor_of(&previous.config.run))
    }

    /// The boundary record a fresh continuation of `previous` stages (its
    /// derived `run.json` plan and checkpoint 0), with the roster snapshots
    /// `check_continuation` verified. Read-only.
    fn planned_continuation(
        previous: &Self,
        config: &RunConfig,
    ) -> Result<(BoundaryRecord, SnapshotBytes), ContinuationError> {
        let mut config = config.clone();
        let league = Self::check_continuation(previous, &mut config)?;
        // The derivation from the checked predecessor is the predecessor's.
        let mut derived = || -> Result<BoundaryRecord, TrainingDriverError> {
            let (model, optimizer) = Self::continued_state(previous)?;
            derive_published_fields(&mut config, &model_layout_pin(&model))?;
            Inherited::set(
                &mut config,
                Some(Inherited::Continue(Continuation {
                    run: previous.config.run.clone(),
                    final_state_sha256: previous.current_pin.clone(),
                })),
            );
            let checkpoint = Checkpoint::new(
                &config,
                CubeModelState::from_model(&model, &optimizer),
                previous.league.clone(),
                0,
                previous.lineage.clone(),
                pin_reasons(&config, 0),
                optimizer.head_updates,
            )?;
            Ok(BoundaryRecord {
                config: config.clone(),
                checkpoint,
            })
        };
        let record = derived().map_err(predecessor_of(&previous.config.run))?;
        Ok((record, league))
    }

    /// PR5 round 2 (finding 3; rulings round 2 item 3): a prepared
    /// continuation's (K2's) persisted state checked, read-only, against the
    /// completed predecessor `previous` (K1) that preparation and every reopen
    /// use. `previous` must still permit the continuation (`check_continuation`,
    /// the roster's origins included), and what the run persisted must stand on
    /// `previous`'s committed endpoint: its boundary journal and, once published,
    /// its `run.json`, each the plan a fresh preparation from `previous` derives,
    /// with that `continues`; its checkpoint 0, staged and published, byte for
    /// byte that preparation's (model, Adam moments and step counters, head
    /// counts, league and lineage); and each inherited league snapshot's copy
    /// its producing run's bytes. Any difference is refused before a reopen,
    /// a proof-backed recovery included, writes anything.
    ///
    /// Round 4 (finding 1): the predecessor's checks and the derivation fail as
    /// the predecessor's ([`ContinuationError::Predecessor`]); every read and
    /// comparison of what the continuation persisted fails as its own.
    pub fn check_continuation_store(
        previous: &Self,
        config: &RunConfig,
    ) -> Result<(), ContinuationError> {
        let (planned, league) = Self::planned_continuation(previous, config)?;
        let checkpoint =
            json_bytes(&planned.checkpoint).map_err(predecessor_of(&previous.config.run))?;
        Self::check_continuation_own(config, &planned, &checkpoint, &league)
            .map_err(ContinuationError::Own)
    }

    /// What a continuation persisted, against the plan and checkpoint 0 its
    /// checked predecessor derives, and the roster snapshots it copied.
    fn check_continuation_own(
        config: &RunConfig,
        planned: &BoundaryRecord,
        checkpoint: &[u8],
        league: &SnapshotBytes,
    ) -> Result<(), TrainingDriverError> {
        let root = store_root(&config.root)?;
        let same_plan = |saved: &RunConfig| -> Result<(), TrainingDriverError> {
            if saved.continues != planned.config.continues || saved.boundary.is_some() {
                return Err(damaged(
                    "the continuation's boundary differs from its predecessor's committed endpoint",
                ));
            }
            // Round 4 (finding 3): an M5 continuation's (K2's) persisted
            // binding and pilot schedule are exactly the ones its preparation
            // derives, the gate's config digest present and equal, never
            // merely resume-compatible. Other runs keep the resume comparison.
            if planned.config.m5.is_some()
                && (saved.m5 != planned.config.m5 || saved.pilot != planned.config.pilot)
            {
                return Err(damaged(
                    "the continuation's persisted M5 binding or pilot differs from its preparation's",
                ));
            }
            check_run_plan(saved, &planned.config)
        };
        let journal: BoundaryRecord = read_json(&root.join("pick-boundary.json"))?;
        same_plan(&journal.config)?;
        if json_bytes(&journal.checkpoint)? != checkpoint {
            return Err(damaged(
                "the continuation's staged checkpoint 0 differs from its predecessor's committed endpoint",
            ));
        }
        let run_path = root.join("run.json");
        if unlinked_entry(&root, &run_path)?.is_some() {
            same_plan(&read_json(&run_path)?)?;
        }
        let initial = root.join("initial/checkpoint.json");
        if unlinked_entry(&root, &initial)?.is_some()
            && read_regular_file_v1(&initial)? != checkpoint
        {
            return Err(damaged(
                "the continuation's checkpoint 0 differs from its predecessor's committed endpoint",
            ));
        }
        // The copies were published before the journal was staged.
        for (path, bytes) in league {
            if read_regular_file_v1(root.join(path))? != *bytes {
                return Err(damaged(format!(
                    "inherited league snapshot {path} differs from its producing run's bytes"
                )));
            }
        }
        Ok(())
    }

    /// PR5 round 2 (finding 3): reopen a prepared continuation (K2) on its
    /// checked predecessor `previous` (K1, opened read-only), only after
    /// [`Self::check_continuation_store`] holds.
    pub fn open_continuation(
        previous: &Self,
        config: RunConfig,
    ) -> Result<Self, ContinuationError> {
        Self::check_continuation_store(previous, &config)?;
        let mut config = config;
        config.continuation_checked = true;
        Self::open_existing_pick_phase(config, previous.rows.clone())
            .map_err(ContinuationError::Own)
    }

    /// The pick phase's initial model and optimizer, from the completed builder.
    fn pick_initial_state(previous: &Self) -> Result<(ModelV1, Optimizer), TrainingDriverError> {
        let mut model = previous.model.model.as_ref().clone();
        model.copy_build_trunk_to_pick_trunk();
        let mut state = CubeModelState::from_model(&model, &previous.optimizer);
        state.pick.reset_optimizer();
        state.value.reset_optimizer();
        state
            .restore(model, previous.head_updates())
            .map_err(TrainingDriverError::Update)
    }

    /// Round 22 finding 1: every generated file a fresh pick phase hashes or
    /// publishes, derived in memory from the completed builder `previous`
    /// (opened read-only) exactly as `start_pick_phase` and `open_from_state`
    /// derive them: run.json, checkpoint 0 and the boundary journal. Nothing is
    /// written.
    pub fn planned_pick_files(
        previous: &Self,
        config: &RunConfig,
    ) -> Result<Vec<(String, Vec<u8>)>, TrainingDriverError> {
        let mut config = config.clone();
        if config.metadata.parameter_layout_sha256.is_empty() {
            config.metadata.parameter_layout_sha256 =
                previous.config.metadata.parameter_layout_sha256.clone();
        }
        let (model, optimizer) = Self::pick_initial_state(previous)?;
        derive_published_fields(&mut config, &model_layout_pin(&model))?;
        config.boundary = Some(PickBoundary {
            builder_run: previous.config.run.clone(),
            builder_final_state_sha256: previous.current_pin.clone(),
        });
        let checkpoint = Checkpoint::new(
            &config,
            CubeModelState::from_model(&model, &optimizer),
            previous.league.clone(),
            0,
            previous.lineage.clone(),
            pin_reasons(&config, 0),
            optimizer.head_updates,
        )?;
        let record = BoundaryRecord { config, checkpoint };
        Ok(vec![
            ("run.json".to_owned(), json_bytes(&record.config)?),
            (
                "initial/checkpoint.json".to_owned(),
                json_bytes(&record.checkpoint)?,
            ),
            ("pick-boundary.json".to_owned(), json_bytes(&record)?),
        ])
    }

    /// Round 23 (audit #4): closes the driver explicitly. Under the run lock the
    /// runner marker is removed and its directory synced; a failure is returned
    /// instead of being dropped.
    pub fn close(mut self) -> Result<(), TrainingDriverError> {
        self.runner.close()
    }

    /// Round 23 (audit #5): makes the namespace of the existing directory
    /// `path` durable, with the crate's directory-flush support (fsync on Unix;
    /// FlushFileBuffers on qualified NTFS or ReFS local fixed volumes on
    /// Windows, anything else refused). A failure is a store I/O error.
    pub fn sync_directory_durably(path: &Path) -> Result<(), TrainingDriverError> {
        crate::durable_publication_v1::sync_directory_namespace_v1(path)
            .map_err(|error| TrainingDriverError::Io(format!("{}: {error}", path.display())))
    }

    pub fn checkpoint(&self) -> Result<Checkpoint, TrainingDriverError> {
        Checkpoint::new(
            &self.config,
            CubeModelState::from_model(&self.model.model, &self.optimizer),
            self.league.clone(),
            self.next_update,
            self.lineage.clone(),
            pin_reasons(&self.config, self.next_update),
            self.head_updates(),
        )
    }

    pub fn head_updates(&self) -> HeadUpdates {
        self.optimizer.head_updates
    }

    pub fn league(&self) -> &[LeagueEntry] {
        &self.league
    }

    pub fn next_update(&self) -> u64 {
        self.next_update
    }

    /// Pin of the currently published state, also available after an abandoned batch.
    pub fn checkpoint_state_sha256(&self) -> &str {
        &self.current_pin
    }

    pub fn set_gate_pin(&mut self, pin: PilotPin) -> Result<(), TrainingDriverError> {
        let root = self.config.root.clone();
        persist_gate(&mut self.config, &root, &pin)
    }

    fn current_lineage(&self, selection: &PilotSelection) -> Vec<LineageSegment> {
        let pilot = match selection {
            PilotSelection::Uniform => PilotKind::Uniform,
            PilotSelection::Checkpoint { .. } => PilotKind::Checkpoint,
        };
        let mut lineage = self.lineage.clone();
        if let Some(current) = lineage
            .last_mut()
            .filter(|entry| entry.segment == self.config.segment && entry.run == self.config.run)
        {
            if !current.pilots.contains(&pilot) {
                current.pilots.push(pilot);
            }
        } else {
            lineage.push(LineageSegment {
                segment: self.config.segment,
                run: self.config.run.clone(),
                pilots: vec![pilot],
            });
        }
        lineage
    }

    fn pod_config(&self, pod_index: u64, pilot_info: PilotInfo) -> TrainingPodConfig {
        TrainingPodConfig {
            pod_use: if self.config.label == "shakedown" {
                PodUse::Shakedown
            } else {
                PodUse::Training
            },
            namespace: self.config.namespace.clone(),
            run: self.config.run.clone(),
            pod_index,
            pins: self.config.pins.clone(),
            pilot_info,
            caps: self.config.caps,
            workers: self.config.workers,
        }
    }

    fn collect_batch(
        &self,
        pool: &CubePool,
        update: u64,
        execution: u8,
        selection: &PilotSelection,
        pilot: &(dyn GamePilot + Sync),
        snapshots: &BTreeMap<String, Snapshot>,
    ) -> Result<(Vec<PodRecord>, Option<PodPilotSample>), CollectFailure> {
        let mut completed = Vec::new();
        let mut pilot_sample = (self.config.pilot_sample_denom > 0).then(PodPilotSample::default);
        let first_index = update * PODS_PER_UPDATE;
        let indices = first_index..first_index + PODS_PER_UPDATE;
        if self.config.fill_pod_tails && self.config.workers > 1 {
            let mut indices = indices;
            while let Some(first_index) = indices.next() {
                let Some(second_index) = indices.next() else {
                    let result =
                        self.collect_pod(pool, first_index, selection, pilot, snapshots, None);
                    self.persist_pod(update, execution, result, &mut completed, &mut pilot_sample)?;
                    break;
                };
                let slots = TrainingPairSlots::new(self.config.workers);
                std::thread::scope(|scope| {
                    let first = std::thread::Builder::new()
                        .spawn_scoped(scope, || {
                            self.collect_pod(
                                pool,
                                first_index,
                                selection,
                                pilot,
                                snapshots,
                                Some((&slots, TrainingPodSlot::First)),
                            )
                        })
                        .map_err(pod_thread_spawn_error)?;
                    let second = std::thread::Builder::new()
                        .spawn_scoped(scope, || {
                            self.collect_pod(
                                pool,
                                second_index,
                                selection,
                                pilot,
                                snapshots,
                                Some((&slots, TrainingPodSlot::Second)),
                            )
                        })
                        .map_err(pod_thread_spawn_error)?;
                    // Durable partial records must keep the same prefix even
                    // if a later pod finishes or sees a stop first.
                    let first = self.persist_pod(
                        update,
                        execution,
                        join_collected_pod(first),
                        &mut completed,
                        &mut pilot_sample,
                    );
                    if first.is_err() {
                        slots.cancel_second();
                    }
                    let second = join_collected_pod(second);
                    first?;
                    self.persist_pod(update, execution, second, &mut completed, &mut pilot_sample)
                })?;
            }
        } else {
            for pod_index in indices {
                let result = self.collect_pod(pool, pod_index, selection, pilot, snapshots, None);
                self.persist_pod(update, execution, result, &mut completed, &mut pilot_sample)?;
            }
        }
        Ok((completed, pilot_sample))
    }

    fn collect_pod(
        &self,
        pool: &CubePool,
        pod_index: u64,
        selection: &PilotSelection,
        pilot: &(dyn GamePilot + Sync),
        snapshots: &BTreeMap<String, Snapshot>,
        pair: Option<(&TrainingPairSlots, TrainingPodSlot)>,
    ) -> Result<TrainingPodOutput, PodRunnerError> {
        let current: Arc<dyn SeatForward> = self.model.seat.clone();
        let league_seed = pod_league_seed(&self.config.namespace, &self.config.run, pod_index)?;
        let mut stream = SplitMix64::seed(league_seed);
        let first = uniform_index(&mut stream, SEATS);
        let draw = uniform_index(&mut stream, SEATS - 1);
        let second = if draw < first { draw } else { draw + 1 };
        let older = [first.min(second), first.max(second)];
        let roles = training_roles_with_older(older)?;
        let mut assignments = BTreeMap::new();
        for chair in older {
            let index = uniform_index(&mut stream, self.league.len());
            assignments.insert(chair, self.league[index].pin.clone());
        }
        let pilot_info = match selection {
            PilotSelection::Uniform => PilotInfo::uniform(),
            PilotSelection::Checkpoint { pin } => PilotInfo {
                kind: PilotKind::Checkpoint,
                pin: Some(pin.checkpoint_sha256.clone()),
                decoding: pin.decoding.clone(),
            },
        };
        let config = self.pod_config(pod_index, pilot_info);
        let mut chairs: [TrainingChair; SEATS] = std::array::from_fn(|chair| {
            let older_pin = assignments.get(&chair);
            let forward = older_pin.map_or_else(
                || current.clone(),
                |pin| snapshots[pin].seat.clone() as Arc<dyn SeatForward>,
            );
            let picker: Box<dyn crate::cube_seat_v1::SeatPicker> =
                if self.config.segment == Segment::BuilderOnly {
                    Box::new(UniformSeatPicker)
                } else {
                    Box::new(LearnedSeatPicker::new(forward.clone()))
                };
            let picker_ref = if self.config.segment == Segment::BuilderOnly {
                SeatRef::uniform()
            } else {
                SeatRef {
                    kind: SeatKind::Learned,
                    pin: Some(older_pin.unwrap_or(&self.current_pin).clone()),
                }
            };
            TrainingChair {
                role: roles[chair],
                picker_ref,
                picker,
                builder_ref: SeatRef {
                    kind: SeatKind::Learned,
                    pin: Some(older_pin.unwrap_or(&self.current_pin).clone()),
                },
                builder: Box::new(LearnedSeatBuilder::new(forward)),
            }
        });
        let options = TrainingPodOptions {
            record_version: self.config.pod_record_version,
            pilot_sample_denom: self.config.pilot_sample_denom,
            host: self
                .config
                .runtime_host
                .as_deref()
                .or(self.config.host.as_deref())
                .unwrap_or("local"),
        };
        run_training_pod_with_options(pool, &config, &mut chairs, pilot, &options, pair)
    }

    fn write_timing_sidecar(
        &self,
        update: u64,
        execution: u8,
        pod_index: u64,
        timings: &[AttemptTiming],
    ) -> Result<(), TrainingDriverError> {
        let dir = self.config.root.join("timing").join(update_name(update));
        create_directory_durably(&self.config.root, &dir)?;
        let mut buf = String::new();
        for entry in timings {
            let line = TrainingTimingLine {
                schema: TRAINING_TIMING_SCHEMA_V1,
                update,
                execution,
                pod_index,
                game: entry.game,
                attempt: entry.attempt,
                elapsed_ms: entry.elapsed_ms,
                host: &entry.host,
            };
            let text = to_canonical_compact_json(&line).map_err(TrainingDriverError::Pod)?;
            buf.push_str(&text);
            buf.push('\n');
        }
        let path = dir.join(format!("pod-{pod_index:06}.jsonl"));
        replace_bytes(&self.config.root, &path, buf.as_bytes())
    }

    fn pilot_path_sidecar_bytes(
        &self,
        update: u64,
        pilot: &PilotInfo,
        sample: &PodPilotSample,
    ) -> Result<Vec<u8>, TrainingDriverError> {
        let sidecar = PilotPathUpdateSidecar {
            schema: PILOT_PATH_SCHEMA_V1.to_owned(),
            namespace: self.config.namespace.clone(),
            run: self.config.run.clone(),
            segment: self.config.segment,
            update,
            pilot: pilot.clone(),
            sample_denom: self.config.pilot_sample_denom,
            total_games: sample.total_games,
            sampled_games: sample.sampled_games,
            sampled_attempts: sample.sampled_attempts,
            sampled_decisions: sample.counts.decisions,
            sampled_refused_decisions: sample.counts.refused_decisions,
            offered_decisions_null: sample.counts.offered_decisions_null,
            offered_actions_null: sample.counts.offered_actions_null,
            chosen_null: sample.counts.chosen_null,
            offered_decisions_by_card: sample
                .counts
                .offered_decisions_by_card
                .iter()
                .map(|(k, &v)| (k.to_string(), v))
                .collect(),
            offered_actions_by_card: sample
                .counts
                .offered_actions_by_card
                .iter()
                .map(|(k, &v)| (k.to_string(), v))
                .collect(),
            chosen_by_card: sample
                .counts
                .chosen_by_card
                .iter()
                .map(|(k, &v)| (k.to_string(), v))
                .collect(),
        };
        json_bytes(&sidecar)
    }

    fn persist_pod(
        &self,
        update: u64,
        execution: u8,
        result: Result<TrainingPodOutput, PodRunnerError>,
        completed: &mut Vec<PodRecord>,
        pilot_sample: &mut Option<PodPilotSample>,
    ) -> Result<(), CollectFailure> {
        match result {
            Ok(out) => {
                let pending = self
                    .config
                    .root
                    .join("pending")
                    .join(update_name(update))
                    .join("partial");
                let v3 = self.config.pod_record_version.is_v3();
                if v3 {
                    // #1161 round 3 finding 5: the full ends the hashed row
                    // reduces, first. Diagnostics only: a failed write never
                    // changes the batch's outcome (as for a stopped pod).
                    let _ =
                        write_pod_diagnostics(&self.config.root, update, execution, &out.record);
                }
                create_directory_durably(&self.config.root, &pending)
                    .map_err(CollectFailure::Error)?;
                let bytes = json_bytes(hashed_pod(&out.record, v3).as_ref())
                    .map_err(CollectFailure::Error)?;
                write_synced(
                    &pending.join(format!("pod-{:06}.json", out.record.pod_index)),
                    &bytes,
                )
                .map_err(CollectFailure::Error)?;
                // Fail closed on timing-sidecar I/O failure on v3 (M5) runs so
                // incomplete timing records are never silently dropped on a
                // live host; v2 (D0/D8) runs omit timing sidecars to preserve
                // bit-identical directory trees.
                if self.config.pod_record_version.is_v3() {
                    self.write_timing_sidecar(
                        update,
                        execution,
                        out.record.pod_index,
                        &out.timings,
                    )
                    .map_err(CollectFailure::Error)?;
                }
                if let (Some(agg), Some(pod_sample)) = (pilot_sample.as_mut(), &out.pilot_sample) {
                    agg.merge_from(pod_sample);
                }
                // #1161 finding 5: from here on a v3 run keeps the reduced
                // ends, so its statistics and tripwire, live or rebuilt from
                // disk, read the same stop kinds as the hashed records.
                completed.push(if v3 {
                    hashed_pod(&out.record, true).into_owned()
                } else {
                    out.record
                });
                Ok(())
            }
            Err(PodRunnerError::Stopped(pod)) => Err(CollectFailure::Stop(BatchFailure {
                pod,
                completed: std::mem::take(completed),
            })),
            Err(error) => Err(CollectFailure::Error(TrainingDriverError::from(error))),
        }
    }

    fn abandon_error(
        &self,
        update: u64,
        pending: &Path,
        first: Option<(u64, u32)>,
        error: &TrainingDriverError,
        pods: Option<&[PodRecord]>,
    ) -> Result<(), TrainingDriverError> {
        let kind = match error {
            TrainingDriverError::Pod(PodRunnerError::ProcessDeath { .. }) => "process_death",
            TrainingDriverError::Update(_) => "update_failed",
            TrainingDriverError::Pod(PodRunnerError::Seat(_)) => "seat_error",
            TrainingDriverError::Io(_) | TrainingDriverError::External(_) => "io_error",
            TrainingDriverError::Invalid(_)
            | TrainingDriverError::ExternalInvalid(_)
            | TrainingDriverError::Damaged(_)
            | TrainingDriverError::ProofMismatch(_)
            | TrainingDriverError::ProofUnneeded(_) => "invalid",
            _ => "collection_failed",
        };
        let batch = pods.map_or_else(
            || -> Result<Vec<Value>, TrainingDriverError> {
                let published = self.config.root.join("updates").join(update_name(update));
                let evidence = if pending.try_exists()? {
                    pending.to_owned()
                } else {
                    published
                };
                // Refinement 6: no pods.json means the partial rows; any other
                // failure is an error, never an empty batch.
                if evidence.join("pods.json").try_exists()? {
                    read_pods(&evidence.join("pods.json"))
                } else {
                    read_partial_pods(&evidence)
                }
            },
            |pods| {
                pods.iter()
                    .map(|pod| hashed_pod_value(pod, self.config.pod_record_version.is_v3()))
                    .collect()
            },
        )?;
        // #1161 finding 5: a v3 (M5 or smoke) stop record is hashed evidence,
        // so it carries only host-free error text; the full diagnostic, which
        // can quote local paths or platform text, goes to an unhashed sidecar
        // once the record is durable. D8 (v2) records are unchanged.
        let v3 = self.config.pod_record_version.is_v3();
        let mut stop = StopRecord {
            schema: STOP_SCHEMA.to_owned(),
            kind: kind.to_owned(),
            run: self.config.run.clone(),
            batch_index: update,
            pod: None,
            pairing: None,
            game: None,
            decks: None,
            attempts: Vec::new(),
            hang: None,
            first_watchdog_pod: None,
            first_watchdog_game: None,
            second_watchdog_pod: None,
            second_watchdog_game: None,
            firing: None,
            process_death: None,
            error: Some(if v3 {
                host_free_error(error)
            } else {
                error.to_string()
            }),
            batch,
        };
        if let TrainingDriverError::Pod(PodRunnerError::ProcessDeath { pod, game, .. }) = error {
            stop.pod = Some(*pod);
            stop.game = Some(*game);
            stop.firing = Some(TripwireFiring::immediate(TripwireRule::ProcessDeath));
            stop.process_death = Some(death_evidence(update.checked_sub(1))?);
        }
        apply_first_watchdog(&mut stop, first);
        let ledgered = ledger_stop(&self.config.root, &stop)?;
        if v3 {
            // Diagnostics only: a missing sidecar is acceptable, so a failed
            // write never replaces the batch's own error or skips the cleanup.
            let _ = write_stop_diagnostic(&self.config.root, &ledgered, &error.to_string());
        }
        // A fully staged commit can still be published by recovery if the
        // rename failed. Preserve it alongside the error ledger.
        if pending.try_exists()? {
            // Round 23 (audit #12): every outcome explicitly. Only a batch with
            // no valid commit is removed; a lookup failure keeps the directory
            // and returns both diagnostics.
            match read_commit(pending, update, false, self.config.runtime_host.as_deref()) {
                Ok(None) => {
                    fs::remove_dir_all(pending)?;
                    sync_directory(&self.config.root.join("pending"))?;
                }
                Ok(Some(_)) => {}
                Err(lookup) => {
                    return Err(TrainingDriverError::Io(format!(
                        "batch {update} failed ({error}), and its pending commit could not be classified ({lookup})"
                    )));
                }
            }
        }
        Ok(())
    }

    pub fn run_next_update(
        &mut self,
        pool: &CubePool,
        pilots: &dyn PilotProvider,
    ) -> Result<RunOutcome, TrainingDriverError> {
        check_stop_ledger(&self.config.root)?;
        if self.next_update >= self.config.total_updates() {
            return Ok(RunOutcome::Completed);
        }
        let update = self.next_update;
        let Some(selection) = self.config.pilot.at(update) else {
            let pause = self.config.root.join("pause.json");
            publish_bytes(
                &self.config.root,
                &pause,
                &json_bytes(&serde_json::json!({"update": update, "reason": "missing_gate_pin"}))?,
            )?;
            return Ok(RunOutcome::Paused { update });
        };
        let pause = self.config.root.join("pause.json");
        if pause.try_exists()? {
            fs::remove_file(pause)?;
        }
        let pilot: Arc<dyn GamePilot + Sync> = match &selection {
            PilotSelection::Uniform => pilots.uniform_pilot(),
            PilotSelection::Checkpoint { pin } => {
                let role = self.config.pilot.role_at(update);
                pilots.load_checkpoint(pin, self.config.checkpoint_pilot_config(pin, role)?)?
            }
        };
        refuse_by_name_storage([pilot.hand_rule()])?;
        for entry in &self.league {
            if self.snapshots.contains_key(&entry.pin) {
                continue;
            }
            let checkpoint = league_snapshot_for(
                entry,
                &self.config.metadata.parameter_layout_sha256,
                &read_regular_file_v1(self.config.root.join(&entry.path))?,
            )?;
            let (model, _) = checkpoint
                .model
                .restore(self.model.model.as_ref().clone(), checkpoint.head_updates)
                .map_err(TrainingDriverError::Update)?;
            let snapshot =
                Snapshot::new(model, self.rows.clone()).map_err(TrainingDriverError::Update)?;
            self.snapshots.insert(entry.pin.clone(), snapshot);
        }
        let pending = self.config.root.join("pending").join(update_name(update));
        if pending.try_exists()? {
            return Err(invalid("an unrecovered pending update remains"));
        }
        self.runner.start_batch();
        let result = self.run_started_batch(pool, update, &selection, pilot.as_ref(), &pending);
        if let Err(error) = &result {
            if !batch_has_stop(
                &self.config.root,
                update,
                &pending,
                self.config.runtime_host.as_deref(),
            )? {
                // The batch's own error is the one reported and recorded. A torn
                // or conflicting watchdog record (a parse error) leaves the first
                // watchdog unknown, as before round 11; a failed read is still an
                // error (refinement 6).
                let first = match first_watchdog(&self.config.root, update) {
                    Ok(first) => first,
                    Err(TrainingDriverError::Io(message)) => {
                        return Err(TrainingDriverError::Io(message))
                    }
                    Err(_) => None,
                };
                self.abandon_error(update, &pending, first, error, None)?;
            }
        }
        result
    }

    fn run_started_batch(
        &mut self,
        pool: &CubePool,
        update: u64,
        selection: &PilotSelection,
        pilot: &(dyn GamePilot + Sync),
        pending: &Path,
    ) -> Result<RunOutcome, TrainingDriverError> {
        create_directory_durably(&self.config.root, pending)?;
        sync_directory(pending)?;
        sync_directory(&self.config.root.join("pending"))?;

        // Under L3 host-loss replay, restore any persisted execution-0
        // watchdog void so a host loss during execution 1 never resets the
        // 1-rerun watchdog budget. Under D0/D8 AbandonTouchedBatch, start
        // clean so conflicting pre-existing watchdog files fail at publish.
        // #1161 finding 6: one canonical, checked buffer serves the key, the
        // digest and the execution-0 copy.
        let (mut first_watchdog, mut void_execution) =
            if self.config.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch {
                match void_execution(&self.config.root, update)? {
                    Some((first, bytes)) => (Some(first), Some(bytes)),
                    None => (None, None),
                }
            } else {
                (None, None)
            };
        let partial = pending.join("partial");
        let (pods, pilot_sample) = loop {
            let execution = u8::from(void_execution.is_some());
            match self.collect_batch(pool, update, execution, selection, pilot, &self.snapshots) {
                Ok(result) => break result,
                Err(CollectFailure::Error(error)) => {
                    self.abandon_error(update, pending, first_watchdog, &error, None)?;
                    if matches!(
                        error,
                        TrainingDriverError::Pod(PodRunnerError::ProcessDeath { .. })
                    ) {
                        return Ok(RunOutcome::Stopped {
                            update,
                            kind: "process_death".into(),
                        });
                    }
                    return Err(error);
                }
                Err(CollectFailure::Stop(mut failure)) => {
                    let watchdog_game = failure.pod.games.iter().find_map(|game| {
                        game.attempts
                            .iter()
                            .any(|attempt| is_watchdog_end(&attempt.end))
                            .then_some((failure.pod.pod_index, game.game))
                    });
                    let v3 = self.config.pod_record_version.is_v3();
                    if v3 {
                        // #1161 finding 5: the stopped pod's full ends, before
                        // the hashed record reduces them. Diagnostics only: a
                        // failed write never replaces the stop.
                        let _ = write_pod_diagnostics(
                            &self.config.root,
                            update,
                            execution,
                            &failure.pod,
                        );
                        *failure.pod = hashed_pod(&failure.pod, true).into_owned();
                    }
                    if first_watchdog.is_none() && watchdog_game.is_some() {
                        first_watchdog = watchdog_game;
                        let mut record = stop_from_failure(&self.config.run, update, failure, v3);
                        record.kind = "watchdog_void".to_owned();
                        apply_first_watchdog(&mut record, first_watchdog);
                        let bytes = json_bytes(&record)?;
                        publish_bytes(
                            &self.config.root,
                            &watchdog_path(&self.config.root, update),
                            &bytes,
                        )?;
                        if partial.try_exists()? {
                            fs::remove_dir_all(&partial)?;
                            sync_directory(pending)?;
                        }
                        void_execution = Some(bytes);
                        continue;
                    }
                    let mut stop = stop_from_failure(&self.config.run, update, failure, v3);
                    apply_first_watchdog(&mut stop, first_watchdog);
                    if let Some((second_pod, second_game)) = watchdog_game {
                        let hang = first_watchdog == Some((second_pod, second_game));
                        stop.hang = Some(hang);
                        if hang {
                            stop.firing = Some(TripwireFiring::immediate(TripwireRule::Hang));
                        }
                        stop.second_watchdog_pod = Some(second_pod);
                        stop.second_watchdog_game = Some(second_game);
                    }
                    ledger_stop(&self.config.root, &stop)?;
                    fs::remove_dir_all(pending)?;
                    return Ok(RunOutcome::Stopped {
                        update,
                        kind: stop.kind,
                    });
                }
            }
        };

        let mut tripwire = self.tripwire.clone();
        for pod in &pods {
            tripwire.add_pod(pod, self.census_rates.as_ref());
        }
        let firing = tripwire.firing.clone();
        let before_state = self.current_pin.clone();
        let updated = update_model(
            &self.model.model,
            &self.rows,
            self.optimizer.clone(),
            self.config.segment,
            &pods,
            &self.snapshots,
        )
        .and_then(|(model, optimizer, output)| {
            Ok((Snapshot::new(model, self.rows.clone())?, optimizer, output))
        });
        let (model, optimizer, optimizer_output) = match updated {
            Ok(result) => result,
            Err(message) => {
                let error = TrainingDriverError::Update(message);
                self.abandon_error(update, pending, first_watchdog, &error, Some(&pods))?;
                return Err(error);
            }
        };
        let head_updates = optimizer.head_updates;
        let checkpoint_number = update + 1;
        let model_state = CubeModelState::from_model(&model.model, &optimizer);
        let mut league = self.league.clone();
        let reasons = pin_reasons(&self.config, checkpoint_number);
        let mut league_snapshot_bytes = None;
        if reasons.contains(&CheckpointPinReason::League) {
            let provisional = Checkpoint::new(
                &self.config,
                model_state.clone(),
                league.clone(),
                checkpoint_number,
                self.current_lineage(selection),
                reasons.clone(),
                head_updates,
            )?;
            league_snapshot_bytes = Some(json_bytes(&provisional)?);
            league.push(league_entry(&self.config.root, &provisional)?);
        }
        let checkpoint = Checkpoint::new(
            &self.config,
            model_state,
            league.clone(),
            checkpoint_number,
            self.current_lineage(selection),
            reasons,
            head_updates,
        )?;
        let state_pin = checkpoint.state_sha256.clone();
        let pilot_info = match selection {
            PilotSelection::Uniform => PilotInfo::uniform(),
            PilotSelection::Checkpoint { pin } => PilotInfo {
                kind: PilotKind::Checkpoint,
                pin: Some(pin.checkpoint_sha256.clone()),
                decoding: pin.decoding.clone(),
            },
        };
        let pilot_path_bytes = pilot_sample
            .as_ref()
            .map(|sample| self.pilot_path_sidecar_bytes(update, &pilot_info, sample))
            .transpose()?;
        let receipt = UpdateReceipt {
            before_state_sha256: before_state,
            after_state_sha256: state_pin.clone(),
            segment: self.config.segment,
            checkpoint_number,
            sets_trained: self.config.train_sets,
            pilot: pilot_info,
            pods: pods.iter().map(|pod| pod.pod_index).collect(),
            execution: u8::from(void_execution.is_some()),
            void_execution_sha256: void_execution.as_deref().map(sha256_hex),
            game_statistics: GameStatistics::from_pods(&pods),
            first_watchdog_pod: first_watchdog.map(|key| key.0),
            first_watchdog_game: first_watchdog.map(|key| key.1),
            league_entries: self.league.iter().map(|entry| entry.pin.clone()).collect(),
            league_trained_pick_entries: self
                .league
                .iter()
                .filter(|entry| entry.head_updates.pick > 0)
                .count(),
            optimizer: optimizer_output,
            head_updates,
            workers: self.config.workers,
        };
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        let v3 = self.config.pod_record_version.is_v3();
        if v3 {
            let hashed: Vec<_> = pods.iter().map(|pod| hashed_pod(pod, v3)).collect();
            serde_json::to_writer(&mut encoder, &hashed)?;
        } else {
            serde_json::to_writer(&mut encoder, &pods)?;
        }
        let pod_bytes = encoder.finish()?;
        write_synced(&pending.join("pods.json"), &pod_bytes)?;
        write_synced(&pending.join("checkpoint.json"), &json_bytes(&checkpoint)?)?;
        write_synced(&pending.join("update.json"), &json_bytes(&receipt)?)?;
        if let Some(bytes) = &pilot_path_bytes {
            write_synced(&pending.join("pilot_path.json"), bytes)?;
        }
        if let Some(bytes) = &void_execution {
            write_synced(&pending.join("execution-0.json"), bytes)?;
        }
        if partial.try_exists()? {
            fs::remove_dir_all(&partial)?;
        }
        if let Some(bytes) = &league_snapshot_bytes {
            write_synced(&pending.join("league.json"), bytes)?;
        }
        if let Some(firing) = &firing {
            let stop = StopRecord {
                schema: STOP_SCHEMA.to_owned(),
                kind: "tripwire".to_owned(),
                run: self.config.run.clone(),
                batch_index: update,
                pod: None,
                pairing: None,
                game: None,
                decks: None,
                attempts: Vec::new(),
                hang: None,
                first_watchdog_pod: first_watchdog.map(|key| key.0),
                first_watchdog_game: first_watchdog.map(|key| key.1),
                second_watchdog_pod: None,
                second_watchdog_game: None,
                firing: Some(firing.clone()),
                process_death: None,
                error: None,
                batch: pods
                    .iter()
                    .map(|pod| hashed_pod_value(pod, v3).expect("pod json"))
                    .collect(),
            };
            write_synced(&pending.join("stop.json"), &json_bytes(&stop)?)?;
        }
        let names = ["pods.json", "checkpoint.json", "update.json"]
            .into_iter()
            .chain(pilot_path_bytes.is_some().then_some("pilot_path.json"))
            .chain(firing.is_some().then_some("stop.json"))
            .chain(league_snapshot_bytes.is_some().then_some("league.json"))
            .chain(void_execution.is_some().then_some("execution-0.json"));
        let files = names
            .map(|name| {
                let bytes = read_regular_file_v1(pending.join(name))?;
                // Refinement 8: the exact sidecar bytes pass the strict reader
                // and the host scan before commit.json hashes them.
                if name == "pilot_path.json" {
                    refuse_host_text(
                        "pilot_path.json",
                        &bytes,
                        self.config.runtime_host.as_deref(),
                    )?;
                }
                Ok((name.to_owned(), sha256_hex(&bytes)))
            })
            .collect::<Result<BTreeMap<_, _>, TrainingDriverError>>()?;
        let commit_bytes = json_bytes(&CommitManifest {
            batch_index: update,
            files,
        })?;
        if self.config.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch {
            // L3 publishes commit.json atomically, so a present one is complete and
            // a damaged one is never mistaken for an interrupted batch.
            replace_bytes(
                &self.config.root,
                &pending.join("commit.json"),
                &commit_bytes,
            )?;
        } else {
            write_synced(&pending.join("commit.json"), &commit_bytes)?;
        }
        sync_directory(pending)?;
        sync_directory(&self.config.root.join("pending"))?;
        let published = self.config.root.join("updates").join(update_name(update));
        fs::rename(pending, &published)?;
        sync_directory(&self.config.root.join("pending"))?;
        sync_directory(&self.config.root.join("updates"))?;
        restore_update_league_snapshot(&self.config.root, &published)?;
        restore_update_pilot_path(
            &self.config.root,
            &published,
            update,
            self.config.runtime_host.as_deref(),
        )?;
        published_stop(&self.config.root, &published, update)?;
        self.next_update += 1;
        self.model = model;
        self.optimizer = optimizer;
        self.league = league;
        self.current_pin = state_pin;
        self.tripwire = tripwire;
        self.lineage = checkpoint.lineage;
        self.runner.finish_batch();
        if firing.is_some() {
            Ok(RunOutcome::Stopped {
                update,
                kind: "tripwire".to_owned(),
            })
        } else {
            Ok(RunOutcome::Published { update })
        }
    }
}

#[path = "cube_training_driver_fixtures_v1.rs"]
pub mod fixtures;

pub fn tripwire_games_for_test(root: &Path) -> Result<u64, TrainingDriverError> {
    let config: RunConfig = read_json(&root.join("run.json"))?;
    Ok(rebuild_tripwire(root, None, config.tripwire_window_games, None)?.games())
}

#[cfg(test)]
#[path = "cube_training_driver_issue1161_tests_v1.rs"]
mod issue1161_tests;
#[cfg(test)]
#[path = "cube_training_driver_pr4_tests_v1.rs"]
mod pr4_tests;
#[cfg(test)]
#[path = "cube_training_driver_pr5_tests_v1.rs"]
mod pr5_tests;

#[cfg(test)]
mod refinement7_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn scratch(tag: &str) -> PathBuf {
        static ID: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "refinement7-{tag}-{}-{}",
            std::process::id(),
            ID.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Every entry under `dir` (links by their own metadata), with file bytes.
    fn tree(dir: &Path) -> BTreeMap<String, Option<Vec<u8>>> {
        let mut found = BTreeMap::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(next) = stack.pop() {
            for entry in fs::read_dir(&next).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                let name = path
                    .strip_prefix(dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let kind = entry.file_type().unwrap();
                if kind.is_symlink() {
                    found.insert(name, Some(b"<link>".to_vec()));
                } else if kind.is_dir() {
                    found.insert(name, None);
                    stack.push(path);
                } else {
                    found.insert(name, Some(fs::read(&path).unwrap()));
                }
            }
        }
        found
    }

    /// Runs a refusal and asserts the whole tree under `root` is unchanged.
    fn unchanged<T>(root: &Path, refuse: impl FnOnce() -> T) -> T {
        let before = tree(root);
        let result = refuse();
        assert_eq!(tree(root), before, "a refusal changed the tree");
        result
    }

    fn link_directory(link: &Path, target: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(native(link))
                .arg(native(target))
                .output()
                .unwrap();
            assert!(status.status.success(), "{status:?}");
        }
    }

    fn unlink_directory(link: &Path) {
        #[cfg(unix)]
        fs::remove_file(link).unwrap();
        #[cfg(windows)]
        fs::remove_dir(link).unwrap();
    }

    #[test]
    fn partial_rows_refuse_duplicates_and_inner_torn_rows() {
        let dir = scratch("partial");
        let partial = dir.join("partial");
        fs::create_dir(&partial).unwrap();
        fs::write(partial.join("pod-0001.json"), br#"{"pod":1}"#).unwrap();
        // Only the last row may be torn: it is the one a dying runner writes.
        fs::write(partial.join("pod-0002.json"), br#"{"pod":2"#).unwrap();
        assert_eq!(read_partial_pods(&dir).unwrap().len(), 1);
        fs::write(partial.join("pod-0003.json"), br#"{"pod":3}"#).unwrap();
        assert!(unchanged(&dir, || read_partial_pods(&dir)).is_err());
        // A duplicate member is refused, inner or last, never skipped.
        fs::write(partial.join("pod-0002.json"), br#"{"pod":2,"pod":4}"#).unwrap();
        let error = unchanged(&dir, || read_partial_pods(&dir)).unwrap_err();
        assert!(error.to_string().contains("duplicate"), "{error}");
        fs::remove_file(partial.join("pod-0003.json")).unwrap();
        assert!(unchanged(&dir, || read_partial_pods(&dir)).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pilot_path_bytes_are_strict_and_host_free_before_hashing() {
        let root = scratch("pilot");
        let update = root.join("updates").join(update_name(0));
        fs::create_dir_all(&update).unwrap();
        fs::write(update.join("pilot_path.json"), br#"{"a":"x","a":"y"}"#).unwrap();
        let error = unchanged(&root, || {
            restore_update_pilot_path(&root, &update, 0, Some("node-q7"))
        })
        .unwrap_err();
        assert!(error.to_string().contains("duplicate"), "{error}");
        fs::write(update.join("pilot_path.json"), br#"{"a":"NODE-Q7"}"#).unwrap();
        let error = unchanged(&root, || {
            restore_update_pilot_path(&root, &update, 0, Some("node-q7"))
        })
        .unwrap_err();
        assert!(
            error.to_string().contains("names this run's host"),
            "{error}"
        );
        assert!(!root.join("pilot_path").exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn recovery_checks_pilot_path_before_renaming_a_batch() {
        // The commit's digests match these exact sidecar bytes, so only a scan
        // of the hashed buffer itself refuses them (round 13 finding 1).
        for (sidecar, expect) in [
            (&br#"{"a":"x","a":"y"}"#[..], "duplicate"),
            (&br#"{"a":"NODE-Q7"}"#[..], "names this run's host"),
        ] {
            let root = scratch("recover");
            let pending = root.join("pending").join(update_name(0));
            fs::create_dir_all(&pending).unwrap();
            fs::create_dir_all(root.join("updates")).unwrap();
            write_commit_fixture(&pending, sidecar);
            let error =
                unchanged(&root, || read_commit(&pending, 0, false, Some("node-q7"))).unwrap_err();
            assert!(error.to_string().contains(expect), "{expect}: {error}");
            let error = unchanged(&root, || recover(&root, None, Some("node-q7"))).unwrap_err();
            assert!(error.to_string().contains(expect), "{expect}: {error}");
            assert!(!root.join("updates").join(update_name(0)).exists());
            fs::remove_dir_all(&root).unwrap();
        }
    }

    /// A batch directory whose commit pins these files by their true digests.
    fn write_commit_fixture(batch: &Path, sidecar: &[u8]) {
        let mut files = BTreeMap::new();
        for (name, bytes) in [
            ("pods.json", &b"pods"[..]),
            ("checkpoint.json", &b"checkpoint"[..]),
            ("update.json", &b"update"[..]),
            ("pilot_path.json", sidecar),
        ] {
            fs::write(batch.join(name), bytes).unwrap();
            files.insert(name.to_owned(), sha256_hex(bytes));
        }
        let commit = CommitManifest {
            batch_index: 0,
            files,
        };
        fs::write(batch.join("commit.json"), json_bytes(&commit).unwrap()).unwrap();
    }

    #[test]
    fn published_update_validation_scans_pilot_path_before_hashing() {
        // A published update whose sidecar names the host, with matching
        // digests, is refused by published-update validation itself.
        let root = scratch("published");
        let update = root.join("updates").join(update_name(0));
        fs::create_dir_all(&update).unwrap();
        write_commit_fixture(&update, br#"{"a":"NODE-Q7"}"#);
        let error =
            unchanged(&root, || published_update_indices(&root, Some("node-q7"))).unwrap_err();
        assert!(
            error.to_string().contains("names this run's host"),
            "{error}"
        );
        assert_eq!(published_update_indices(&root, None).unwrap(), vec![0]);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_torn_published_commit_is_damage_by_type() {
        // Round 24 finding 1: "published update has an invalid commit" (a torn
        // commit.json, as K1's predecessor check meets it) is the Damaged type,
        // which the M5 launcher turns into the phase's damage advice.
        let root = scratch("torn-commit");
        let update = root.join("updates").join(update_name(0));
        fs::create_dir_all(&update).unwrap();
        write_commit_fixture(&update, br#"{"a":"x"}"#);
        let bytes = fs::read(update.join("commit.json")).unwrap();
        fs::write(update.join("commit.json"), &bytes[..bytes.len() / 2]).unwrap();
        let error = unchanged(&root, || published_update_indices(&root, None)).unwrap_err();
        assert!(
            matches!(error, TrainingDriverError::Damaged(_)),
            "{error:?}"
        );
        assert!(error.to_string().contains("invalid commit"), "{error}");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn store_directories_refuse_links_and_files() {
        let root = scratch("stops");
        assert!(stop_paths(&root).unwrap().is_empty());
        fs::write(root.join("stops"), b"file").unwrap();
        assert!(matches!(
            unchanged(&root, || stop_paths(&root)),
            Err(TrainingDriverError::Io(_))
        ));
        fs::remove_file(root.join("stops")).unwrap();
        let target = root.join("target");
        fs::create_dir(&target).unwrap();
        link_directory(&root.join("stops"), &target);
        fs::remove_dir(&target).unwrap();
        // A dangling link is an error, never an empty ledger.
        assert!(matches!(
            unchanged(&root, || stop_paths(&root)),
            Err(TrainingDriverError::Io(_))
        ));
        assert!(matches!(
            unchanged(&root, || update_directories(&root.join("stops"))),
            Err(TrainingDriverError::Io(_))
        ));
        unlink_directory(&root.join("stops"));
        fs::remove_dir_all(&root).unwrap();
    }
}

/// #1161 round 6: unit tests of what the round adds. They live here, not in
/// the issue's test file, so that file still builds against the previous head
/// for its witness run.
#[cfg(test)]
mod issue1161_round6_tests {
    use super::*;

    /// Round 6 item 2, round 7: a run root has one spelling, compared as
    /// spelled (`as_os_str`, not path equality, which already ignores these
    /// suffixes). Trailing separators and terminal `.` components are
    /// trimmed from the supplied spelling, the rest of it (an interior `.`,
    /// a component that looks like a drive) is kept, and a filesystem root
    /// stays itself.
    #[test]
    fn a_run_root_has_one_spelling() {
        let spelling = |root: &str| store_root(Path::new(root)).unwrap().into_os_string();
        let mut cases = vec![
            ("runs/b1", "runs/b1"),
            ("runs/b1/", "runs/b1"),
            ("runs/b1//", "runs/b1"),
            ("runs/b1/.", "runs/b1"),
            ("runs/b1/./", "runs/b1"),
            ("runs/b1/./.", "runs/b1"),
            ("runs/./b1/.", "runs/./b1"),
            ("runs/b1/..", "runs/b1/.."),
            ("runs/b1.", "runs/b1."),
            (".", "."),
            ("./", "."),
        ];
        #[cfg(unix)]
        cases.extend([
            ("/", "/"),
            ("//", "//"),
            ("//runs/b1/.", "//runs/b1"),
            ("///", "/"),
            ("/.", "/"),
            ("/runs/b1/.", "/runs/b1"),
        ]);
        #[cfg(windows)]
        cases.extend([
            (r"C:\", r"C:\"),
            (r"C:\.", r"C:\"),
            (r"C:", r"C:"),
            (r"C:runs\b1\", r"C:runs\b1"),
            (r"C:\runs\b1\.\", r"C:\runs\b1"),
            (r"C:\runs\D:other", r"C:\runs\D:other"),
            (r"C:\runs\D:other\.", r"C:\runs\D:other"),
            (r"C:\runs\D:\", r"C:\runs\D:"),
            (r"\\server\share\", r"\\server\share\"),
            (r"\\server\share\runs\b1\", r"\\server\share\runs\b1"),
            (r"\\?\C:\runs\b1\", r"\\?\C:\runs\b1"),
        ]);
        for (spelled, trimmed) in cases {
            assert_eq!(
                spelling(spelled),
                std::ffi::OsString::from(trimmed),
                "{spelled}"
            );
        }
    }

    /// Round 8: a verbatim or device root whose suffix holds a `/`, or a `.`
    /// or `..` component, is refused as invalid, never trimmed: Windows takes
    /// it literally. Other such roots lose only trailing `\`.
    #[cfg(windows)]
    #[test]
    fn ambiguous_verbatim_roots_are_refused() {
        for spelled in [
            r"\\?\C:\runs\b1/.",
            r"\\?\C:\runs\b1/",
            r"\\?\C:\runs/b1",
            r"\\?\C:/runs\b1",
            r"\\?\C:\runs\.\b1",
            r"\\?\C:\runs\b1\.",
            r"\\?\C:\runs\b1\..",
            r"\\?\UNC\server\share\b1/.",
            r"\\?\UNC\server\share/x",
            r"\\.\C:/runs\b1",
            r"\\.\C:\runs\b1/.",
            r"\\.\C:\runs\b1\.",
            r"//./C:/runs/b1",
            r"//?/C:/runs/b1",
            r"\\?\.\runs",
        ] {
            assert!(
                matches!(
                    store_root(Path::new(spelled)),
                    Err(TrainingDriverError::Invalid(message)) if message.contains("verbatim")
                ),
                "{spelled}"
            );
        }
        for (spelled, trimmed) in [
            (r"\\?\C:\runs\b1", r"\\?\C:\runs\b1"),
            (r"\\?\C:\runs\b1\\", r"\\?\C:\runs\b1"),
            (r"\\?\C:\runs\b1.", r"\\?\C:\runs\b1."),
            (r"\\?\C:\", r"\\?\C:\"),
            (r"\\?\C:\\", r"\\?\C:\"),
            (r"\\?\C:", r"\\?\C:"),
            (r"\\?\UNC\server\share\", r"\\?\UNC\server\share\"),
            (r"\\?\unc\server\share\\", r"\\?\unc\server\share\"),
            (r"\\?\UNC\server\share\x\", r"\\?\UNC\server\share\x"),
            (r"\\.\C:\runs\b1\", r"\\.\C:\runs\b1"),
        ] {
            assert_eq!(
                store_root(Path::new(spelled)).unwrap().into_os_string(),
                std::ffi::OsString::from(trimmed),
                "{spelled}"
            );
        }
    }

    /// Round 6 item 1: only the verified Unix targets get an `O_NOFOLLOW`;
    /// any other target is refused with the unsupported-target error, never
    /// opened without the flag.
    #[test]
    fn unsupported_unix_targets_fail_closed() {
        for arch in ["x86_64", "x86", "riscv64", "s390x", "loongarch64"] {
            assert_eq!(
                verified_no_follow_flag("linux", arch),
                Ok(0o400000),
                "{arch}"
            );
        }
        for arch in ["aarch64", "arm", "powerpc", "powerpc64"] {
            assert_eq!(
                verified_no_follow_flag("linux", arch),
                Ok(0o100000),
                "{arch}"
            );
        }
        for os in ["macos", "ios", "freebsd", "netbsd", "openbsd", "dragonfly"] {
            assert_eq!(verified_no_follow_flag(os, "aarch64"), Ok(0x100), "{os}");
        }
        for (os, arch) in [
            ("linux", "mips64"),
            ("linux", "sparc64"),
            ("linux", "m68k"),
            ("android", "aarch64"),
            ("solaris", "x86_64"),
            ("illumos", "x86_64"),
            ("aix", "powerpc64"),
        ] {
            assert!(
                matches!(
                    verified_no_follow_flag(os, arch),
                    Err(TrainingDriverError::Invalid(message)) if message.contains("unsupported target")
                ),
                "{os}/{arch}"
            );
        }
    }
}
