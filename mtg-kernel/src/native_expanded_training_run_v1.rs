//! Resumable training with CPU V3 collection and an explicit update backend.
//! This successor owns its checkpoints; it does not reinterpret legacy Stores.

use crate::cpu_placement_v1::{self, RoleV1};
use crate::durable_publication_v1::{capture_existing_publication_parent_v1, publish_new_bytes_v1};
use crate::expanded_deck_training_v1::e_supported_teacher_v1::{
    continuation_identity as e_supported_continuation_identity_v1, ESupportedSlotV1,
    ESupportedTeacherOptionsV1,
};
use crate::expanded_deck_training_v1::ex1_collect_v1::{
    Ex1CollectOptionsV1, W5CollectOptionsV1, EX1_BUDGET_V1,
};
use crate::expanded_deck_training_v1::ex1_update_v1::{
    continuation_identity as ex1_continuation_identity_v1, Ex1UpdateOptionsV1, W5UpdateOptionsV1,
};
use crate::expanded_deck_training_v1::no_state_digest_v1::{
    is_converted_source_v1, policy_contract_record_v1,
};
pub use crate::expanded_deck_training_v1::persistent_actors_v1::PersistentWorkersV1;
use crate::expanded_deck_training_v1::persistent_actors_v1::StagedCollectionV1;
use crate::expanded_deck_training_v1::search_targets_v1::{
    continuation_identity as search_targets_continuation_identity_v1, SearchTargetsOpponentV1,
    SearchTargetsOptionsV1,
};
use crate::expanded_deck_training_v1::soft_q_teacher_v1::{
    continuation_identity as soft_q_continuation_identity_v1, SoftQArmV1, SoftQTeacherOptionsV1,
};
use crate::expanded_deck_training_v1::verified_bytes_cache_v1;
use crate::expanded_deck_training_v1::{
    checkpoint_collection_policy_lag_v1, execute_v1, execute_with_staging_v1,
    line_b_frozen_sha256_v1, load_expanded_inference_bound_v1, load_expanded_update_inference_v1,
    take_collection_fields_v1, CollectionPolicyLagUpdateV1, CollectionSamplerV1,
    CollectionTrajectoryFieldsV1, ExpandedEpisodeV1, ExpandedInferenceIdentityV1,
    ExpandedLossSelectionV1, ExpandedModelSourceV1, ExpandedTrainingCommandV1,
    ExpandedUpdateBackendV1, LineBUpdateOptionsV1, PinnedFileV1, UpdateBackwardExecutionV1,
    DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES, DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
};
use crate::native_flat_tensorizer_v3::{FEATURE_CONTRACT_DIGEST_V3, FEATURE_ENCODING_DIGEST_V3};
use crate::sideboard::RegisteredDeckV1;
use crate::training_math_v1::TrainingMathV1;
use crate::w5_xact_v1::W5_XACT_VERSION_V1;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

const SCHEMA: &str = "mtg-kernel-native-expanded-training-run/v1";
const SMALL_CAP: u64 = 16 * 1024 * 1024;
const ARTIFACT_CAP: u64 = 512 * 1024 * 1024;

/// How a run's process rereads files it already verified (`verified_reads`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VerifiedReadsV1 {
    /// Every read reads the file in full (the default; never serialized).
    #[default]
    Reread,
    /// Resident reads (`verified_bytes_cache_v1`).
    Resident,
}

impl VerifiedReadsV1 {
    /// The serde skip predicate: absence and an explicit `"reread"` share bytes.
    pub fn is_reread(&self) -> bool {
        matches!(self, Self::Reread)
    }
}

fn default_collection_workers() -> usize {
    1
}

fn is_serial_collection(workers: &usize) -> bool {
    *workers == 1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedExpandedOpponentV1 {
    pub id: String,
    pub source: ExpandedModelSourceV1,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExpandedOpponentAssignmentV1 {
    Current,
    Initial,
    Fixed { id: String },
    CompletedIteration { index: usize },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledExpandedEpisodeV1 {
    pub episode: ExpandedEpisodeV1,
    pub opponent: ExpandedOpponentAssignmentV1,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpandedRunIterationV1 {
    pub episodes: Vec<ScheduledExpandedEpisodeV1>,
}

/// Frozen E supported-choice teacher for every update of a run
/// (`e_supported_update`). `slots[i]` is update i's schedule; an empty entry is
/// a declared ordinary update that still preserves the E continuation identity.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ESupportedRunOptionsV1 {
    pub teacher: ExpandedModelSourceV1,
    pub treatment: bool,
    pub prior_deck_indices: Vec<usize>,
    pub selection_transition_cap: u64,
    pub slots: Vec<Vec<ESupportedSlotV1>>,
}

impl ESupportedRunOptionsV1 {
    fn teacher_options_v1(&self, index: usize) -> ESupportedTeacherOptionsV1 {
        ESupportedTeacherOptionsV1 {
            teacher: self.teacher.clone(),
            treatment: self.treatment,
            slots: self.slots[index].clone(),
            prior_deck_indices: self.prior_deck_indices.clone(),
            selection_transition_cap: self.selection_transition_cap,
        }
    }
}

/// SQ1 soft rollout-Q teaching for every update of a run (collab
/// LANES/soft-q-teaching-20261018): every episode of update i is a slot, its
/// case `{case_namespace}/u{i:06}/slot{j}`, keyed without the arm so paired
/// arms share worlds and streams.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftQRunOptionsV1 {
    pub arm: SoftQArmV1,
    pub case_namespace: String,
    pub prior_deck_indices: Vec<usize>,
    pub teacher_workers: usize,
    /// Engineering check only: the teacher runs, no target is applied.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub engineering_zero_treatment: bool,
}

impl SoftQRunOptionsV1 {
    fn teacher_options_v1(&self, index: usize) -> SoftQTeacherOptionsV1 {
        SoftQTeacherOptionsV1 {
            arm: self.arm,
            case_prefix: format!("{}/u{index:06}", self.case_namespace),
            prior_deck_indices: self.prior_deck_indices.clone(),
            teacher_workers: self.teacher_workers,
            engineering_zero_treatment: self.engineering_zero_treatment,
        }
    }
}

/// EX1 (collab LANES/spy-primary-direction-20261028/EX1-DESIGN-DRAFT.md v3.3):
/// RT1 with the collection hook at every learner decision and the EX1 update
/// (forward-KL rows of this update's own episodes in the same Adam step).
/// Every constant of the target, placement, burst and row cap is frozen in
/// the engine; the run chooses only its id, the dose and the cap.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ex1RunOptionsV1 {
    pub run: String,
    /// The global update index of this config's first iteration.
    pub update_offset: u64,
    pub coefficient: f64,
    #[serde(default)]
    pub cap: crate::expanded_deck_training_v1::search_targets_v1::SearchTargetCapV1,
    /// W5's `w5-xact-v1` recipe (collab LANES/lead/W5-DESIGN.md v1.3 section
    /// 3) at the run's frozen budget B; omitted for EX1, so every EX1 config
    /// and run identity is unchanged. `run` is the chain id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w5: Option<W5RunOptionsV1>,
}

/// W5's run options: the frozen search budget B (Stage 0b) and the search's
/// exact key memo limit in MiB (default 512; 0 turns it off).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct W5RunOptionsV1 {
    pub budget: u64,
    #[serde(default = "default_w5_key_memo_mib")]
    pub key_memo_mib: u64,
}

fn default_w5_key_memo_mib() -> u64 {
    crate::w5_xact_v1::W5_KEY_MEMO_MIB_DEFAULT_V1
}

impl Ex1RunOptionsV1 {
    fn collect_options_v1(&self, index: usize) -> Ex1CollectOptionsV1 {
        Ex1CollectOptionsV1 {
            run: self.run.clone(),
            update: self.update_offset + index as u64,
            budget: self.w5.as_ref().map_or(EX1_BUDGET_V1, |w5| w5.budget),
            w5: self.w5.as_ref().map(|w5| W5CollectOptionsV1 {
                recipe: W5_XACT_VERSION_V1.into(),
                key_memo_mib: w5.key_memo_mib,
                capture_0b: None,
            }),
        }
    }

    fn update_options_v1(&self, index: usize, collection: PinnedFileV1) -> Ex1UpdateOptionsV1 {
        Ex1UpdateOptionsV1 {
            run: self.run.clone(),
            update: self.update_offset + index as u64,
            coefficient: self.coefficient,
            cap: self.cap,
            collection,
            w5: self.w5.as_ref().map(|w5| W5UpdateOptionsV1 {
                recipe: W5_XACT_VERSION_V1.into(),
                budget: w5.budget,
                key_memo_mib: w5.key_memo_mib,
            }),
        }
    }
}

/// W5's chain-only CPU ledger (collab LANES/lead/W5-DESIGN.md v1.3 section
/// 2.1). The guarded launcher (E10) owns the chain's cgroups and writes the
/// source file `source` (schema `w5-chain-ledger-source/v1`):
///
/// - `closed_usec`: the closed total of every earlier cgroup instance of the
///   chain (pauses, resumes, restarts, the stage transition);
/// - `cpu_stat`: the live instance's `cpu.stat`, whose `usage_usec` line the
///   driver reads (it sums every process of the chain, never the filler);
/// - `instance`: the live instance's ordinal;
/// - `stop_at_usec` (optional): the driver stops cleanly after the first
///   update whose ledger value reaches it (resume to R_i).
///
/// At every update boundary the driver re-reads the source and records
/// `closed_usec + usage_usec` in the iteration receipt as `chain_ledger`,
/// beside the wall clock. The ledger is telemetry: it never enters a train
/// state, a command or a checkpoint.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChainLedgerOptionsV1 {
    pub source: PathBuf,
}

pub const CHAIN_LEDGER_SOURCE_SCHEMA_V1: &str = "w5-chain-ledger-source/v1";

/// One update boundary's ledger reading and the source's stop value.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainLedgerReadingV1 {
    pub record: Value,
    pub usec: u64,
    pub stop_at_usec: Option<u64>,
}

impl ChainLedgerOptionsV1 {
    fn source_v1(&self) -> Result<Value, String> {
        let source = read_json(&self.source, SMALL_CAP)?;
        check(
            source["schema"] == CHAIN_LEDGER_SOURCE_SCHEMA_V1,
            "chain ledger source has another schema",
        )?;
        Ok(source)
    }

    /// The source's stop value, read without the live counter.
    pub fn stop_at_usec_v1(&self) -> Result<Option<u64>, String> {
        let source = self.source_v1()?;
        match source.get("stop_at_usec") {
            None | Some(Value::Null) => Ok(None),
            Some(value) => value
                .as_u64()
                .map(Some)
                .ok_or_else(|| "chain ledger stop_at_usec is not an integer".into()),
        }
    }

    pub fn read_v1(&self) -> Result<ChainLedgerReadingV1, String> {
        let source = self.source_v1()?;
        let closed = source["closed_usec"]
            .as_u64()
            .ok_or("chain ledger source lacks closed_usec")?;
        let instance = source["instance"]
            .as_u64()
            .ok_or("chain ledger source lacks instance")?;
        let stop_at_usec = match source.get("stop_at_usec") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .ok_or("chain ledger stop_at_usec is not an integer")?,
            ),
        };
        let stat_path = PathBuf::from(
            source["cpu_stat"]
                .as_str()
                .ok_or("chain ledger source lacks cpu_stat")?,
        );
        let stat = fs::read_to_string(&stat_path)
            .map_err(|e| format!("chain ledger cpu.stat {}: {e}", stat_path.display()))?;
        let live = stat
            .lines()
            .find_map(|line| line.strip_prefix("usage_usec "))
            .and_then(|value| value.trim().parse::<u64>().ok())
            .ok_or("chain ledger cpu.stat lacks usage_usec")?;
        let usec = closed.checked_add(live).ok_or("chain ledger overflows")?;
        let unix_seconds = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(err)?
            .as_secs_f64();
        Ok(ChainLedgerReadingV1 {
            record: json!({"schema":"w5-chain-ledger/v1","usec":usec,"closed_usec":closed,
                "live_usec":live,"instance":instance,"unix_seconds":unix_seconds,
                "chain":source.get("chain").cloned().unwrap_or(Value::Null)}),
            usec,
            stop_at_usec,
        })
    }
}

/// TP1 Stage B searched-game targets (collab LANES/teacher-price-20261019,
/// STAGE-B.md). Before update `index`, the run waits for the lane
/// orchestrator's packet `{packets_directory}/u{update_offset + index:06}.json`
/// (built from this update's start checkpoint), pins it and trains on it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchTargetsRunOptionsV1 {
    pub packets_directory: PathBuf,
    pub bank_spec: PinnedFileV1,
    pub opponents: Vec<SearchTargetsOpponentV1>,
    pub coefficient: f64,
    pub denominator: usize,
    pub run: String,
    pub arm: String,
    pub seed: u64,
    pub update_offset: usize,
    pub wait_seconds: u64,
    /// The search allocation every searched game must record (E4).
    pub allocation: Value,
    /// STAGE-B2.md: the target family and the per-update cap (defaults:
    /// Stage B's kept set, no cap).
    #[serde(default)]
    pub target: crate::expanded_deck_training_v1::search_targets_v1::SearchTargetKindV1,
    #[serde(default)]
    pub cap: crate::expanded_deck_training_v1::search_targets_v1::SearchTargetCapV1,
}

impl SearchTargetsRunOptionsV1 {
    fn packet_path_v1(&self, index: usize) -> PathBuf {
        self.packets_directory
            .join(format!("u{:06}.json", self.update_offset + index))
    }

    fn options_v1(&self, index: usize, packet: PinnedFileV1) -> SearchTargetsOptionsV1 {
        SearchTargetsOptionsV1 {
            packet,
            bank_spec: self.bank_spec.clone(),
            opponents: self.opponents.clone(),
            coefficient: self.coefficient,
            denominator: self.denominator,
            allocation: self.allocation.clone(),
            expected: json!({"run":self.run,"arm":self.arm,"seed":self.seed,
                "update":self.update_offset + index,"allocation":self.allocation}),
            target: self.target,
            cap: self.cap,
        }
    }

    /// Waits for the packet (one-second polls, `STOP` in the packets
    /// directory or the timeout ends the wait with an error) and pins it.
    fn wait_for_packet_v1(&self, index: usize) -> Result<PinnedFileV1, String> {
        let path = self.packet_path_v1(index);
        let started = Instant::now();
        loop {
            check(
                !self.packets_directory.join("STOP").exists(),
                "search-target packet wait stopped",
            )?;
            if path.exists() {
                return pin(&path);
            }
            check(
                started.elapsed().as_secs() < self.wait_seconds,
                "search-target packet did not arrive in time",
            )?;
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeExpandedTrainingRunV1 {
    pub schema: String,
    pub initial_source: ExpandedModelSourceV1,
    pub opponents: Vec<NamedExpandedOpponentV1>,
    pub iterations: Vec<ExpandedRunIterationV1>,
    pub learning_rate: f32,
    pub value_coefficient: f32,
    #[serde(default, skip_serializing_if = "ExpandedUpdateBackendV1::is_cpu")]
    pub update_backend: ExpandedUpdateBackendV1,
    /// Config-driven; absent means `auto` (checkpoint containers where the
    /// writer's scope gate admits the checkpoint, v1 JSON otherwise), and
    /// `auto` is never serialized, so every existing config keeps its wire
    /// bytes and its run identity. An explicit `"v1"` (always JSON) or `"v2"`
    /// (always the container; refused outside the gate) is serialized. See
    /// `checkpoint_container_v1` and design 4.2.
    #[serde(
        default,
        skip_serializing_if = "crate::expanded_deck_training_v1::CheckpointRecordFormatV1::is_auto"
    )]
    pub record_format: crate::expanded_deck_training_v1::CheckpointRecordFormatV1,
    /// Config-driven; absent means none (plain records), and none is never
    /// serialized, so every existing config keeps its wire bytes and its run
    /// identity. `"zstd1"` publishes every trajectory and checkpoint as one
    /// zstd frame of its exact bytes (`record_envelope_v1`): the same states
    /// and parses, about five times fewer bytes written per update. Parallel
    /// collection and prepared CPU updates of ordinary runs only.
    #[serde(
        default,
        skip_serializing_if = "crate::expanded_deck_training_v1::RecordEnvelopeV1::is_none"
    )]
    pub record_envelope: crate::expanded_deck_training_v1::RecordEnvelopeV1,
    /// Config-driven; absent means `reread`, which is never serialized, so
    /// every existing config keeps its wire bytes and its run identity.
    /// `"resident"` turns on resident reads for this process
    /// (`verified_bytes_cache_v1`): bytes it already verified against a pin
    /// are reused instead of reread, and publications keep only their
    /// bracketing readbacks. Every state and every published byte is the
    /// same; it moves less memory traffic per update.
    #[serde(default, skip_serializing_if = "VerifiedReadsV1::is_reread")]
    pub verified_reads: VerifiedReadsV1,
    /// Config-driven; default `TerminalReinforceValueV3` keeps every
    /// existing config, its wire bytes, and its run identity byte-identical.
    /// See `ExpandedLossSelectionV1`.
    #[serde(
        default,
        skip_serializing_if = "ExpandedLossSelectionV1::is_terminal_reinforce_value_v3"
    )]
    pub loss_selection: ExpandedLossSelectionV1,
    /// Config-driven; default `Sequential` keeps every existing config and
    /// the V3 lineage byte-identical. See `UpdateBackwardExecutionV1`.
    #[serde(
        default,
        skip_serializing_if = "UpdateBackwardExecutionV1::is_sequential"
    )]
    pub update_backward_execution: UpdateBackwardExecutionV1,
    #[serde(
        default = "default_collection_workers",
        skip_serializing_if = "is_serial_collection"
    )]
    pub collection_workers: usize,
    #[serde(
        default = "default_collection_workers",
        skip_serializing_if = "is_serial_collection"
    )]
    pub preparation_workers: usize,
    /// Config-driven; default `0.0` (fatal on the first non-Natural
    /// terminal) keeps every existing config byte-identical on the wire and
    /// its collection behavior unchanged. See
    /// `expanded_deck_training_v1::collect_episode_tolerant_v1`.
    #[serde(default, skip_serializing_if = "is_zero_non_natural_fraction")]
    pub max_non_natural_episode_fraction: f32,
    /// Config-driven bound (MiB) on the decoded tensor payload of one
    /// prepared update; default 256 keeps every existing config byte-identical
    /// on the wire and every prepared update's bound unchanged. Raising it
    /// admits updates of more than about fifty games. Recorded in run.json
    /// when non-default and re-verified against each update's preparation
    /// telemetry. See `ordered_update_preparation`.
    #[serde(
        default = "default_max_prepared_tensor_mebibytes",
        skip_serializing_if = "is_default_max_prepared_tensor_mebibytes"
    )]
    pub max_prepared_tensor_mebibytes: usize,
    /// Config-driven bound (MiB) on the record bytes of one prepared update's
    /// trajectory batch (decompressed for sealed files), checked at
    /// collection validation and in the update; default 512 keeps every
    /// existing config byte-identical on the wire and every bound unchanged.
    /// Raising it admits updates of more than about 190 games of 2.7 MiB.
    /// It changes no state: an update either fits or is refused. Recorded in
    /// run.json when non-default. Prepared updates only. See
    /// `ordered_update_preparation`.
    #[serde(
        default = "default_max_trajectory_batch_mebibytes",
        skip_serializing_if = "is_default_max_trajectory_batch_mebibytes"
    )]
    pub max_trajectory_batch_mebibytes: usize,
    /// Learner collection sampler (g115 line (b)); the legacy default is
    /// omitted, so every existing config and run identity is unchanged.
    #[serde(default, skip_serializing_if = "CollectionSamplerV1::is_legacy")]
    pub collection_sampler: CollectionSamplerV1,
    /// The math of every forward, loss and gradient of the run
    /// (`training_math_v1`): the platform's libm by default, omitted so
    /// every existing config and run identity is unchanged, or
    /// `portable-math-v1`, which trains the same bits on every x86-64 system.
    #[serde(default, skip_serializing_if = "TrainingMathV1::is_platform_libm")]
    pub training_math: TrainingMathV1,
    /// G115 line (b) update options (head-only optimizer mask); omitted
    /// when absent, so every existing config and run identity is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_b: Option<LineBUpdateOptionsV1>,
    /// E supported-choice policy supervision; omitted when absent, so every
    /// existing config and run identity is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e_supported: Option<ESupportedRunOptionsV1>,
    /// SQ1 soft rollout-Q teaching; omitted when absent, so every existing
    /// config and run identity is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_q: Option<SoftQRunOptionsV1>,
    /// TP1 Stage B searched-game targets; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search_targets: Option<SearchTargetsRunOptionsV1>,
    /// EX1's search in the training loop; omitted when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ex1: Option<Ex1RunOptionsV1>,
    /// TP1 Stage B's CPU ledger: each iteration receipt records this driver
    /// process's CPU seconds at the iteration boundary. Off by default, so
    /// every existing config and receipt is unchanged.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub record_process_cpu: bool,
    /// W5's chain-only CPU ledger; omitted when absent, so every existing
    /// config and receipt is unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain_ledger: Option<ChainLedgerOptionsV1>,
    /// The lag-1 collection recipe (docs/design/collection_policy_lag_v1.md):
    /// 1 plays every batch after a run's first on the parameters the previous
    /// update started from, and collects it while that update runs. A recipe
    /// option: it changes what is learned. Absent or 0 is today's recipe and
    /// is never serialized, so every existing config keeps its wire bytes and
    /// its run identity.
    #[serde(default, skip_serializing_if = "is_today_collection_policy")]
    pub collection_policy_lag_v1: u8,
    /// A lag-1 continuation's carry: the source the previous run's last
    /// update started from, on which this run's first batch is played (the
    /// previous result's `collection_policy_lag_next_behaviour_v1`). It must
    /// be the update input the initial checkpoint records. Absent for a start
    /// or a fork, whose first batch is played on the initial source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_policy_lag_carry_v1: Option<ExpandedModelSourceV1>,
    pub output_directory: PathBuf,
}

fn is_today_collection_policy(lag: &u8) -> bool {
    *lag == 0
}

fn is_zero_non_natural_fraction(value: &f32) -> bool {
    *value == 0.0
}

fn default_max_prepared_tensor_mebibytes() -> usize {
    DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES
}

fn is_default_max_prepared_tensor_mebibytes(value: &usize) -> bool {
    *value == DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES
}

fn default_max_trajectory_batch_mebibytes() -> usize {
    DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES
}

fn is_default_max_trajectory_batch_mebibytes(value: &usize) -> bool {
    *value == DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES
}

fn check(ok: bool, message: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(message.into())
    }
}
fn err(value: impl std::fmt::Display) -> String {
    value.to_string()
}
fn value(value: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(err)
}
/// `value` as `publish` writes it and `read_json` reads it back: through the
/// JSON bytes, so f32 fields keep their shortest form.
fn published_value(value: &impl Serialize) -> Result<Value, String> {
    serde_json::from_slice(&serde_json::to_vec(value).map_err(err)?).map_err(err)
}
/// An interrupted attempt's saved collection command must be the one this
/// resume rebuilds. Compared as published, through the JSON bytes: an f32
/// field (max_non_natural_episode_fraction 0.2) is written as "0.2" but
/// becomes 0.20000000298023224 in a direct `to_value`, so a direct comparison
/// refused every interrupted attempt of such a config.
fn check_saved_collect_command(
    saved: &Path,
    command: &ExpandedTrainingCommandV1,
) -> Result<(), String> {
    check(
        read_json(saved, SMALL_CAP)? == published_value(command)?,
        "interrupted attempt collection command differs",
    )
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn identity(value: &impl Serialize) -> Result<String, String> {
    Ok(digest(&serde_json::to_vec(value).map_err(err)?))
}

impl NativeExpandedTrainingRunV1 {
    /// The trajectory batch bound in bytes (`max_trajectory_batch_mebibytes`).
    fn trajectory_batch_bytes_v1(&self) -> u64 {
        crate::expanded_deck_training_v1::trajectory_batch_bytes_v1(
            self.max_trajectory_batch_mebibytes,
        )
    }

    /// Read-only strict decoding for explicit schedule preparation. This does
    /// not load any model, open a device or create a run directory.
    pub fn from_json_v1(input: &str) -> Result<Self, String> {
        check(input.len() as u64 <= SMALL_CAP, "run config exceeds 16 MiB")?;
        let value = crate::rl::parse_strict_json_value(input).map_err(err)?;
        serde_json::from_value(value).map_err(err)
    }

    pub fn validate_v1(&self) -> Result<(), String> {
        check(self.schema == SCHEMA, "unknown successor run schema")?;
        // Line (b) teacher seeds are explicit per update and come from the
        // launcher's manifest (CODEX #572); this driver invents no schedule.
        check(
            self.line_b
                .as_ref()
                .is_none_or(|options| options.teacher.is_none()),
            "the training-run driver takes no line (b) teacher; the launcher passes per-update seeds to Update",
        )?;
        self.update_backend.validate_v1()?;
        self.loss_selection.validate_v1()?;
        // The pregame announcement step scale runs only where the second
        // gradient buffer is routed: the plain CPU GAE update with the
        // sequential backward (the update refuses the rest again).
        check(
            self.loss_selection
                .pregame_announcement_step_scale_v1()
                .is_none()
                || (self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.ex1.is_none()
                    && self.initial_source.s_learner.is_none()),
            "pregame_announcement_step_scale requires the plain CPU GAE update with the sequential \
             backward, without line (b), E, SQ1, search targets, EX1 or an S learner",
        )?;
        // The E-supported, SQ1, TP1 Stage B and EX1 updates always write v1
        // checkpoints (outside the v2 writer's scope gate), so a run that
        // demands v2 must not select them (the default keeps v1 there).
        check(
            !self.record_format.is_v2()
                || (self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.ex1.is_none()),
            "record_format v2 is not available with e_supported, soft_q, search_targets or ex1 updates",
        )?;
        // The envelope is carried by the parallel collection and prepared
        // update commands of ordinary CPU runs; every other path keeps plain
        // records.
        check(
            self.record_envelope.is_none()
                || (self.collection_workers > 1
                    && self.preparation_workers > 1
                    && self.update_backend.is_cpu()
                    && self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.ex1.is_none()
                    && self.initial_source.s_learner.is_none()),
            "record_envelope requires parallel collection and a prepared CPU update, without              line (b), E, SQ1, search targets, EX1 or an S learner",
        )?;
        if !self.training_math.is_platform_libm() {
            check(
                self.update_backend.is_cpu()
                    && self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.ex1.is_none()
                    && !matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 { .. }
                    ),
                "portable training math requires the CPU update without the recovery loss, line (b) or E",
            )?;
        }
        crate::expanded_deck_training_v1::validate_collection_workers_v1(self.collection_workers)?;
        crate::expanded_deck_training_v1::validate_preparation_workers_v1(
            self.preparation_workers,
        )?;
        crate::expanded_deck_training_v1::validate_max_non_natural_episode_fraction_v1(
            self.max_non_natural_episode_fraction,
        )?;
        crate::expanded_deck_training_v1::validate_max_prepared_tensor_mebibytes_v1(
            self.max_prepared_tensor_mebibytes,
        )?;
        check(
            self.preparation_workers > 1
                || self.max_prepared_tensor_mebibytes == DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            "max_prepared_tensor_mebibytes applies to prepared updates only (preparation_workers > 1)",
        )?;
        crate::expanded_deck_training_v1::validate_max_trajectory_batch_mebibytes_v1(
            self.max_trajectory_batch_mebibytes,
        )?;
        check(
            self.preparation_workers > 1
                || self.max_trajectory_batch_mebibytes == DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
            "max_trajectory_batch_mebibytes applies to prepared updates only (preparation_workers > 1)",
        )?;
        check(
            self.output_directory.is_absolute(),
            "absolute run directory required",
        )?;
        check(
            !self.iterations.is_empty() && self.iterations.len() <= 4096,
            "run requires 1..4096 iterations",
        )?;
        check(
            self.learning_rate.is_finite()
                && self.learning_rate > 0.0
                && self.value_coefficient.is_finite()
                && self.value_coefficient > 0.0,
            "invalid optimizer configuration",
        )?;
        check(
            self.opponents.len() <= 128,
            "opponent roster exceeds 128 entries",
        )?;
        validate_source_paths(&self.initial_source)?;
        // W5's native S learner (`s_learner_v1`) runs the ordinary CPU GAE
        // update and collection, with or without EX1/W5; its own update and
        // loader refuse the rest too, this check refuses them before any work.
        if self.initial_source.s_learner.is_some() {
            check(
                self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && !self.record_format.is_v2()
                    && self.collection_sampler.is_legacy()
                    && self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    ),
                "an S learner run requires the ordinary sequential CPU GAE update, record \
                 format v1 and the legacy sampler, without line (b), E, SQ1 or search targets",
            )?;
        }
        if let Some(options) = &self.e_supported {
            // The E command is the sequential CPU GAE update with full Adam and
            // the unchanged deployment sampler; nothing else may be combined.
            check(
                self.line_b.is_none()
                    && self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && self.preparation_workers == 1
                    && self.collection_sampler.is_legacy()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    ),
                "E requires ordinary sequential CPU GAE, serial preparation and the legacy sampler",
            )?;
            validate_source_paths(&options.teacher)?;
            check(
                options.slots.len() == self.iterations.len(),
                "E schedule needs one slot list per iteration",
            )?;
            let mut cases = BTreeSet::new();
            for (slots, iteration) in options.slots.iter().zip(&self.iterations) {
                for slot in slots {
                    check(
                        slot.trajectory_index < iteration.episodes.len()
                            && !slot.case_id.is_empty()
                            && slot.case_id.len() <= 256
                            && cases.insert(slot.case_id.as_str()),
                        "E slot outside its batch, or empty or repeated case id",
                    )?;
                }
            }
        }
        if let Some(options) = &self.ex1 {
            check(
                self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && self.preparation_workers == 1
                    && self.collection_sampler.is_legacy()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    ),
                "ex1 requires ordinary sequential CPU GAE, serial preparation and the legacy sampler",
            )?;
            options.collect_options_v1(0).validate_v1()?;
            options
                .update_options_v1(
                    0,
                    PinnedFileV1 {
                        path: PathBuf::new(),
                        sha256: String::new(),
                    },
                )
                .validate_v1()?;
        }
        if let Some(options) = &self.search_targets {
            check(
                self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && self.preparation_workers == 1
                    && self.collection_sampler.is_legacy()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    ),
                "search targets require ordinary sequential CPU GAE, serial preparation and the legacy sampler",
            )?;
            check(
                (1..=172_800).contains(&options.wait_seconds)
                    && !options.run.is_empty()
                    && !options.arm.is_empty(),
                "search-target wait, run or arm invalid",
            )?;
            options
                .options_v1(0, options.bank_spec.clone())
                .validate_v1()?;
        }
        if let Some(options) = &self.soft_q {
            // The SQ1 command is the sequential CPU GAE update with full Adam,
            // serial preparation and the unchanged deployment sampler.
            check(
                self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.update_backend.is_cpu()
                    && self.update_backward_execution.is_sequential()
                    && self.preparation_workers == 1
                    && self.collection_sampler.is_legacy()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    ),
                "SQ1 requires ordinary sequential CPU GAE, serial preparation and the legacy sampler",
            )?;
            check(
                !options.case_namespace.is_empty() && options.case_namespace.len() <= 128,
                "SQ1 case namespace must be 1 to 128 bytes",
            )?;
            options.teacher_options_v1(0).validate_v1()?;
        }
        let mut roster = BTreeSet::new();
        for opponent in &self.opponents {
            check(
                !opponent.id.is_empty()
                    && opponent.id.len() <= 128
                    && roster.insert(opponent.id.as_str()),
                "empty or duplicate opponent id",
            )?;
            validate_source_paths(&opponent.source)?;
        }
        let mut episode_ids = BTreeSet::new();
        for (index, iteration) in self.iterations.iter().enumerate() {
            check(
                !iteration.episodes.is_empty() && iteration.episodes.len() <= 1024,
                "iteration requires 1..1024 episodes",
            )?;
            for scheduled in &iteration.episodes {
                let episode = &scheduled.episode;
                check(
                    episode.opponent.is_none(),
                    "schedule owns opponent source; embedded opponent is not allowed",
                )?;
                check(
                    !episode.id.is_empty()
                        && episode.id.len() <= 128
                        && episode_ids.insert(episode.id.as_str()),
                    "empty or repeated run episode id",
                )?;
                check(
                    episode.learner_seat < 2
                        && episode.starting_player < 2
                        && (1..=100_000).contains(&episode.max_physical_decisions)
                        && (1..=1_000_000).contains(&episode.max_policy_steps),
                    "invalid episode bounds or seat",
                )?;
                for seat in 0..2 {
                    let list = &episode.registered[seat];
                    let registered = RegisteredDeckV1::new_executable_v1(
                        &list.label,
                        list.mainboard.clone(),
                        list.sideboard.clone(),
                    )
                    .map_err(err)?;
                    let list = &episode.selected[seat];
                    let selected = RegisteredDeckV1::new_executable_v1(
                        &list.label,
                        list.mainboard.clone(),
                        list.sideboard.clone(),
                    )
                    .map_err(err)?;
                    check(
                        registered
                            .registered_configuration()
                            .combined_card_counts_v1()
                            == selected
                                .registered_configuration()
                                .combined_card_counts_v1(),
                        "selected configuration changes registered 75",
                    )?;
                    check(
                        episode.postboard
                            || registered.registered_configuration()
                                == selected.registered_configuration(),
                        "game-one selection differs from registration",
                    )?;
                }
                match &scheduled.opponent {
                    ExpandedOpponentAssignmentV1::Fixed { id } => check(
                        roster.contains(id.as_str()),
                        "scheduled opponent absent from roster",
                    )?,
                    ExpandedOpponentAssignmentV1::CompletedIteration { index: previous } => check(
                        *previous < index,
                        "opponent references an unfinished or future iteration",
                    )?,
                    _ => {}
                }
            }
        }
        self.validate_collection_policy_lag_v1()
    }

    /// `collection_policy_lag_v1` (docs/design/collection_policy_lag_v1.md):
    /// 0 or 1; the lag covers the plain CPU GAE update only; a batch is
    /// collected while the previous update runs, so a completed-iteration
    /// opponent must be at least two iterations old; a carry needs the lag and
    /// an initial checkpoint.
    fn validate_collection_policy_lag_v1(&self) -> Result<(), String> {
        check(
            self.collection_policy_lag_v1 <= 1,
            "collection_policy_lag_v1 must be 0 or 1",
        )?;
        if self.collection_policy_lag_v1 == 1 {
            check(
                self.update_backend.is_cpu()
                    && matches!(
                        self.loss_selection,
                        ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. }
                    )
                    && self.line_b.is_none()
                    && self.e_supported.is_none()
                    && self.soft_q.is_none()
                    && self.search_targets.is_none()
                    && self.ex1.is_none()
                    && self.initial_source.s_learner.is_none(),
                "collection_policy_lag_v1 requires the plain CPU GAE update, without line (b), \
                 E, SQ1, search targets, EX1 or an S learner",
            )?;
            // Its Adam step takes two gradient buffers (the rest and the scaled
            // announcement rows), not the single delayed gradient of the design.
            check(
                self.loss_selection
                    .pregame_announcement_step_scale_v1()
                    .is_none(),
                "collection_policy_lag_v1 is not available with pregame_announcement_step_scale",
            )?;
            for (index, iteration) in self.iterations.iter().enumerate() {
                for scheduled in &iteration.episodes {
                    if let ExpandedOpponentAssignmentV1::CompletedIteration { index: completed } =
                        scheduled.opponent
                    {
                        check(
                            completed + 2 <= index,
                            "under collection_policy_lag_v1 a completed_iteration opponent must \
                             be at least two iterations old",
                        )?;
                    }
                }
            }
        }
        if let Some(carry) = &self.collection_policy_lag_carry_v1 {
            check(
                self.collection_policy_lag_v1 == 1,
                "collection_policy_lag_carry_v1 requires collection_policy_lag_v1",
            )?;
            check(
                self.initial_source.checkpoint.is_some(),
                "collection_policy_lag_carry_v1 requires an initial checkpoint",
            )?;
            validate_source_paths(carry)?;
        }
        Ok(())
    }
}

fn validate_source_paths(source: &ExpandedModelSourceV1) -> Result<(), String> {
    for pin in std::iter::once(&source.play_import)
        .chain(source.checkpoint.iter())
        .chain(source.s_learner.iter().map(|member| &member.initial))
    {
        check(
            pin.path.is_absolute()
                && pin.sha256.len() == 64
                && pin.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
            "model source requires absolute SHA-pinned inputs",
        )?;
    }
    Ok(())
}

fn read_json(path: &Path, cap: u64) -> Result<Value, String> {
    let meta = fs::metadata(path).map_err(err)?;
    check(
        meta.is_file() && meta.len() <= cap,
        "artifact is not a bounded regular file",
    )?;
    let bytes = fs::read(path).map_err(err)?;
    check(bytes.len() as u64 <= cap, "artifact grew beyond bound")?;
    serde_json::from_slice(&bytes).map_err(err)
}
fn verify_pin(pin: &PinnedFileV1) -> Result<(), String> {
    verify_pin_in_v1(verified_bytes_cache_v1::global_v1(), pin)
}
/// `verify_pin` against the verified-bytes cache `cache`.
fn verify_pin_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    pin: &PinnedFileV1,
) -> Result<(), String> {
    let mut file = File::open(&pin.path).map_err(err)?;
    let metadata = file.metadata().map_err(err)?;
    check(metadata.is_file(), "pinned artifact is not a file")?;
    // Resident reads: held verified bytes of the file's exact length stand
    // for the read (`verified_bytes_cache_v1`).
    if cache
        .resident_bytes_v1(&pin.path, &pin.sha256, metadata.len())
        .is_some_and(|held| held.len() as u64 <= ARTIFACT_CAP)
    {
        return Ok(());
    }
    let held = cache.held_v1(&pin.path, &pin.sha256);
    verify_pin_stream_v1(&mut file, held.as_deref().map(Vec::as_slice), &pin.sha256)?;
    Ok(())
}
/// `verify_pin`'s read loop over `file`, returning whether it hashed.
///
/// `held` are bytes this process already verified against `sha256`
/// (`verified_bytes_cache_v1`): while the file's chunks equal them, they are
/// compared instead of hashed, and a file that ends equal to all of them has
/// the pinned digest. At the first difference the bytes read so far, which
/// equal the held prefix, enter the hasher, so from there on and at the end
/// it holds exactly what the plain loop would. Every read and the size bound
/// run per chunk as before.
fn verify_pin_stream_v1(
    file: &mut impl Read,
    mut held: Option<&[u8]>,
    sha256: &str,
) -> Result<bool, String> {
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let count = file.read(&mut buffer).map_err(err)?;
        if count == 0 {
            break;
        }
        let start = size as usize;
        size += count as u64;
        check(size <= ARTIFACT_CAP, "pinned artifact exceeds 512 MiB")?;
        if let Some(bytes) = held.take() {
            if bytes.get(start..start + count) == Some(&buffer[..count]) {
                held = Some(bytes);
                continue;
            }
            hasher.update(&bytes[..start]);
        }
        hasher.update(&buffer[..count]);
    }
    if let Some(bytes) = held {
        if bytes.len() as u64 == size {
            return Ok(false);
        }
        hasher.update(&bytes[..size as usize]);
    }
    check(
        format!("{:x}", hasher.finalize()) == sha256,
        "pinned artifact hash differs",
    )?;
    Ok(true)
}
fn pin(path: &Path) -> Result<PinnedFileV1, String> {
    check(
        fs::metadata(path).map_err(err)?.len() <= SMALL_CAP,
        "receipt exceeds 16 MiB",
    )?;
    Ok(PinnedFileV1 {
        path: path.to_path_buf(),
        sha256: digest(&fs::read(path).map_err(err)?),
    })
}
fn read_pin(pin: &PinnedFileV1) -> Result<Value, String> {
    read_pin_bounded(pin, SMALL_CAP)
}
/// A sealed record (`record_envelope_v1`) is parsed from its opened bytes.
fn read_pin_bounded(pin: &PinnedFileV1, cap: u64) -> Result<Value, String> {
    let bytes = read_pin_bounded_shared_v1(pin, cap)?;
    let record = crate::expanded_deck_training_v1::record_envelope_v1::open_v1(&bytes, cap)?;
    serde_json::from_slice(&record).map_err(err)
}
/// `read_pin_bounded`'s checks, returning the verified bytes as shared bytes:
/// with resident reads on and the pin's bytes held, the held allocation
/// itself (no copy); otherwise a full read (`read_pin_bounded_bytes_in_v1`).
fn read_pin_bounded_shared_v1(pin: &PinnedFileV1, cap: u64) -> Result<Arc<Vec<u8>>, String> {
    let cache = verified_bytes_cache_v1::global_v1();
    if cache.resident_v1() {
        let file = File::open(&pin.path).map_err(err)?;
        let meta = file.metadata().map_err(err)?;
        check(
            meta.is_file() && meta.len() <= cap,
            "artifact is not a bounded regular file",
        )?;
        if let Some(held) = cache.resident_bytes_v1(&pin.path, &pin.sha256, meta.len()) {
            return Ok(held);
        }
    }
    read_pin_bounded_bytes_in_v1(cache, pin, cap).map(Arc::new)
}
/// `read_pin_bounded`'s full read against the verified-bytes cache `cache`.
fn read_pin_bounded_bytes_in_v1(
    cache: &verified_bytes_cache_v1::VerifiedBytesCacheV1,
    pin: &PinnedFileV1,
    cap: u64,
) -> Result<Vec<u8>, String> {
    let file = File::open(&pin.path).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    check(
        meta.is_file() && meta.len() <= cap,
        "artifact is not a bounded regular file",
    )?;
    // Resident reads (`verified_bytes_cache_v1`).
    if let Some(held) = cache.resident_bytes_v1(&pin.path, &pin.sha256, meta.len()) {
        return Ok(held.as_ref().clone());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(cap + 1).read_to_end(&mut bytes).map_err(err)?;
    check(bytes.len() as u64 <= cap, "artifact grew beyond bound")?;
    // Bytes equal to bytes this process already verified against this pin
    // have its digest (`verified_bytes_cache_v1`); anything else is hashed as
    // before.
    check(
        cache.digest_matches_v1(&pin.path, &pin.sha256, &bytes, digest),
        "pinned artifact hash differs",
    )?;
    Ok(bytes)
}
fn publish(
    directory: &Path,
    name: &str,
    document: &impl Serialize,
) -> Result<PinnedFileV1, String> {
    let bytes = serde_json::to_vec(document).map_err(err)?;
    check(
        bytes.len() as u64 <= SMALL_CAP,
        "run receipt exceeds 16 MiB",
    )?;
    let parent = capture_existing_publication_parent_v1(directory).map_err(err)?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(err)?
        .as_nanos();
    // A crashed writer may leave any previous stage. A new stage preserves
    // those bytes and allows the absent final receipt to publish on resume.
    let receipt = publish_new_bytes_v1(
        &parent,
        format!(".{name}.stage-{}-{nonce}", std::process::id()),
        name,
        &bytes,
    )
    .map_err(err)?;
    Ok(PinnedFileV1 {
        path: directory.join(name),
        sha256: receipt
            .sha256()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    })
}
fn parse_pin(document: &Value, field: &str) -> Result<PinnedFileV1, String> {
    serde_json::from_value(
        document
            .get(field)
            .ok_or_else(|| format!("missing {field}"))?
            .clone(),
    )
    .map_err(err)
}

fn resolve_episodes(
    config: &NativeExpandedTrainingRunV1,
    index: usize,
    current: &ExpandedModelSourceV1,
    history: &[ExpandedModelSourceV1],
) -> Result<Vec<ExpandedEpisodeV1>, String> {
    config.iterations[index]
        .episodes
        .iter()
        .map(|scheduled| {
            let source =
                match &scheduled.opponent {
                    ExpandedOpponentAssignmentV1::Current => current,
                    ExpandedOpponentAssignmentV1::Initial => &config.initial_source,
                    ExpandedOpponentAssignmentV1::Fixed { id } => {
                        &config
                            .opponents
                            .iter()
                            .find(|entry| entry.id == *id)
                            .ok_or("unknown opponent")?
                            .source
                    }
                    ExpandedOpponentAssignmentV1::CompletedIteration { index } => history
                        .get(*index)
                        .ok_or("opponent checkpoint has not completed")?,
                };
            let mut episode = scheduled.episode.clone();
            episode.opponent = Some(source.clone());
            Ok(episode)
        })
        .collect()
}

/// Auditability for the config-driven tolerant-collection ledger (see
/// `expanded_deck_training_v1::collect_episode_tolerant_v1`): `collect`/
/// `collect_parallel` stamp `non_natural_ledger` on their own
/// `collection.json` receipt only when `max_non_natural_episode_fraction >
/// 0.0`, so an iteration's ledger (if any) is surfaced here, from the same
/// pinned collection receipt `validate_collection` already re-verified, for
/// the caller to record directly on the iteration's own `complete.json`
/// receipt rather than leaving it reachable only by chasing the collection
/// pin by hand.
fn collection_non_natural_ledger_pin(
    collection: &PinnedFileV1,
) -> Result<Option<PinnedFileV1>, String> {
    let document = read_pin(collection)?;
    match document.get("non_natural_ledger") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(serde_json::from_value(value.clone()).map_err(err)?)),
    }
}

/// Reuse semantic checks only while all their pinned bytes still match.
/// This is invocation-local evidence, never a persisted or metadata cache.
fn reverify_validated_collection(
    collection: &PinnedFileV1,
    trajectories: &[PinnedFileV1],
) -> Result<(), String> {
    if let Some(ledger) = collection_non_natural_ledger_pin(collection)? {
        verify_pin(&ledger)?;
    }
    // Learner threads under CPU placement (L1 partition delta §3.2): each
    // registers before any work.
    let placement = cpu_placement_v1::child_v1(RoleV1::Learner);
    let checked: Vec<Result<(), String>> = std::thread::scope(|scope| {
        let handles: Vec<_> = trajectories
            .iter()
            .map(|trajectory| {
                scope.spawn(move || {
                    let registration = cpu_placement_v1::register_v1(placement);
                    registration.work_allowed_v1()?;
                    verify_pin(trajectory)
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("collection verification worker panicked".to_string()))
            })
            .collect()
    });
    for result in checked {
        result?;
    }
    Ok(())
}

/// `input_contract` is the run's no-state-digest contract member
/// (`no_state_digest_v1`), None for an unconverted run; the receipt and
/// every trajectory must carry exactly it.
#[allow(clippy::too_many_arguments)]
fn validate_collection(
    collection: &PinnedFileV1,
    source: &ExpandedModelSourceV1,
    episodes: &[ExpandedEpisodeV1],
    before: &ExpandedInferenceIdentityV1,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
    batch_bytes: u64,
) -> Result<Vec<PinnedFileV1>, String> {
    let document = read_pin(collection)?;
    check(
        document["complete"] == true
            && document["source"] == value(source)?
            && document["behavior_state_sha256"] == before.state_sha256,
        "collection source/state does not match iteration",
    )?;
    check(
        document.get("collection_sampler").and_then(Value::as_str)
            == collection_sampler.identity_v1(),
        "collection sampler differs from the run config",
    )?;
    check(
        document.get("training_math").and_then(Value::as_str) == training_math.identity_v1(),
        "collection training math differs from the run config",
    )?;
    check(
        document.get("input_contract") == input_contract,
        "collection no-state-digest contract differs from the run's",
    )?;
    validate_collection_episodes_bounded_v1(
        &document,
        episodes,
        collection_sampler.identity_v1(),
        training_math,
        input_contract,
        batch_bytes,
    )
}

/// The schedule half of `validate_collection`: every published trajectory
/// must carry exactly its scheduled episode. Under tolerant collection
/// (`max_non_natural_episode_fraction > 0.0`) a slot whose ledgered attempts
/// all failed legitimately published its trajectory from the derived retry
/// seed, so for that slot alone the scheduled seed is replaced by the seed
/// the ledger re-derives (`ledgered_retry_seed_overrides_v1`, which first
/// re-verifies the whole ledger against the schedule); every other episode
/// field, and every unledgered slot, must still match the schedule exactly.
#[cfg(test)]
fn validate_collection_episodes(
    document: &Value,
    episodes: &[ExpandedEpisodeV1],
) -> Result<Vec<PinnedFileV1>, String> {
    validate_collection_episodes_with_sampler_v1(
        document,
        episodes,
        None,
        TrainingMathV1::PlatformLibm,
        None,
    )
}

/// Also binds every trajectory's `learner_sampler` to the configured
/// collection sampler (absent for the legacy samplers), its
/// `training_math` to the run's, and its `input_contract` to the run's.
#[cfg(test)]
fn validate_collection_episodes_with_sampler_v1(
    document: &Value,
    episodes: &[ExpandedEpisodeV1],
    learner_sampler: Option<&str>,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
) -> Result<Vec<PinnedFileV1>, String> {
    validate_collection_episodes_bounded_v1(
        document,
        episodes,
        learner_sampler,
        training_math,
        input_contract,
        ARTIFACT_CAP,
    )
}

/// [`validate_collection_episodes_with_sampler_v1`] with the run's trajectory
/// batch bound (`max_trajectory_batch_mebibytes`, 512 MiB by default, which
/// is `ARTIFACT_CAP`).
fn validate_collection_episodes_bounded_v1(
    document: &Value,
    episodes: &[ExpandedEpisodeV1],
    learner_sampler: Option<&str>,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
    batch_bytes: u64,
) -> Result<Vec<PinnedFileV1>, String> {
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
    check(
        trajectories.len() == episodes.len(),
        "collection episode count differs",
    )?;
    let seed_overrides = match document.get("non_natural_ledger") {
        None | Some(Value::Null) => vec![None; episodes.len()],
        Some(pin) => {
            let pin: PinnedFileV1 = serde_json::from_value(pin.clone()).map_err(err)?;
            crate::expanded_deck_training_v1::ledgered_retry_seed_overrides_v1(&pin, episodes)?
        }
    };
    // Hash and parse the trajectory files concurrently (one short-lived thread
    // per file, ten to sixty per update); the checks below still run in order
    // and report the first failing trajectory exactly as the serial loop did.
    // A file parsed ahead by an idle collection worker yields that parse of
    // exactly these bytes instead of a second one.
    // Sealed files (`record_envelope_v1`) open only within the update's batch
    // bound, decided in pin order before any is opened.
    let admitted = crate::expanded_deck_training_v1::record_envelope_v1::admit_batch_v1(
        trajectories.iter().map(|pin| pin.path.as_path()),
        batch_bytes,
    )?;
    let parsed_ahead = std::sync::atomic::AtomicUsize::new(0);
    // Learner threads under CPU placement (L1 partition delta §3.2): each
    // registers before any work.
    let placement = cpu_placement_v1::child_v1(RoleV1::Learner);
    let saved: Vec<Result<CollectionTrajectoryFieldsV1, String>> = std::thread::scope(|scope| {
        let parsed_ahead = &parsed_ahead;
        let handles: Vec<_> = trajectories
            .iter()
            .zip(&admitted)
            .map(|(trajectory, admitted)| {
                scope.spawn(move || -> Result<CollectionTrajectoryFieldsV1, String> {
                    let registration = cpu_placement_v1::register_v1(placement);
                    registration.work_allowed_v1()?;
                    let bytes = read_pin_bounded_shared_v1(trajectory, ARTIFACT_CAP)?;
                    admitted.check_v1(&bytes)?;
                    match take_collection_fields_v1(&trajectory.sha256, &bytes) {
                        Some(fields) => {
                            parsed_ahead.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            Ok(fields)
                        }
                        None => {
                            let record =
                                crate::expanded_deck_training_v1::record_envelope_v1::open_v1(
                                    &bytes,
                                    ARTIFACT_CAP,
                                )?;
                            let document: Value = serde_json::from_slice(&record).map_err(err)?;
                            Ok(CollectionTrajectoryFieldsV1::of_document_v1(&document))
                        }
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|handle| {
                handle
                    .join()
                    .unwrap_or_else(|_| Err("collection validation worker panicked".to_string()))
            })
            .collect()
    });
    for ((episode, seed_override), saved) in episodes.iter().zip(&seed_overrides).zip(saved) {
        let saved = saved?;
        let mut expected = episode.clone();
        if let Some(seed) = seed_override {
            expected.seed = *seed;
        }
        check(
            saved.episode == value(&expected)?,
            "collection episode assignment differs",
        )?;
        check(
            saved.learner_sampler.as_deref() == learner_sampler,
            "collection learner sampler differs from the run config",
        )?;
        check(
            saved.training_math.as_deref() == training_math.identity_v1(),
            "collection trajectory training math differs from the run config",
        )?;
        check(
            saved.input_contract.as_ref() == input_contract,
            "collection trajectory no-state-digest contract differs from the run's",
        )?;
    }
    eprintln!(
        "collection validation: {} of {} trajectories parsed ahead",
        parsed_ahead.into_inner(),
        trajectories.len()
    );
    Ok(trajectories)
}

/// A recovered update's preparation telemetry against the run's
/// configuration. A `lagged` update (`collection_policy_lag_v1`) is
/// prepared in order only: a lagged update refuses a staged batch at entry,
/// so its record may not claim staged preparation, exactly as the signed
/// lag line's validator required (769c212cc7 `:1504`).
fn validate_preparation_execution(
    document: &Value,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_preparation_groups: usize,
    lagged: bool,
) -> Result<(), String> {
    let telemetry = document.get("update_preparation");
    if workers == 1 {
        return check(
            telemetry.is_none(),
            "serial run recovered a prepared update",
        );
    }
    let telemetry =
        telemetry.ok_or("prepared run recovered an update without preparation telemetry")?;
    let jobs = telemetry["physical_group_jobs"]
        .as_u64()
        .ok_or("missing preparation job count")?;
    let workers_match = match telemetry["schema"].as_str() {
        Some("mtg-kernel-ordered-update-preparation/v1") => {
            telemetry["started_workers"] == (workers as u64).min(jobs)
        }
        Some("mtg-kernel-staged-update-preparation/v1") if !lagged => telemetry["started_workers"]
            .as_u64()
            .is_some_and(|actual| (1..=workers as u64).contains(&actual)),
        _ => false,
    };
    check(
        workers_match
            && telemetry["requested_workers"] == workers
            && (1..=max_preparation_groups as u64).contains(&jobs),
        "recovered update preparation differs from run configuration",
    )?;
    // Receipts written before the bound became config-driven carry no
    // `max_decoded_tensor_bytes`; they are valid only at the historical
    // default. A receipt that records the bound must record this run's.
    let expected_bytes = (max_prepared_tensor_mebibytes as u64) * 1024 * 1024;
    check(
        match telemetry.get("max_decoded_tensor_bytes") {
            None | Some(Value::Null) => {
                max_prepared_tensor_mebibytes == DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES
            }
            Some(recorded) => recorded == &json!(expected_bytes),
        },
        "recovered update preparation bound differs from run configuration",
    )
}

#[allow(clippy::too_many_arguments)]
fn validate_update(
    update: &PinnedFileV1,
    source: &ExpandedModelSourceV1,
    trajectories: &[PinnedFileV1],
    before: &ExpandedInferenceIdentityV1,
    learning_rate: f32,
    value_coefficient: f32,
    update_backend: ExpandedUpdateBackendV1,
    preparation_workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_preparation_groups: usize,
    line_b_frozen_sha256: Option<&str>,
    e_supported: Option<&ESupportedTeacherOptionsV1>,
    soft_q: Option<&SoftQTeacherOptionsV1>,
    search_targets: Option<(&SearchTargetsRunOptionsV1, usize)>,
    ex1: Option<(&Ex1RunOptionsV1, usize, &PinnedFileV1)>,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
    loss_selection: &ExpandedLossSelectionV1,
    collection_policy_lag: Option<&Value>,
) -> Result<(ExpandedModelSourceV1, ExpandedInferenceIdentityV1), String> {
    let document = read_pin(update)?;
    check(
        document.get("input_contract") == input_contract,
        "update no-state-digest contract differs from the run's",
    )?;
    // Under `collection_policy_lag_v1` the update records the behaviour its
    // batch was played on; without it, nothing.
    check(
        document.get("collection_policy_lag_v1") == collection_policy_lag,
        "update collection_policy_lag_v1 behaviour differs from the iteration's",
    )?;
    validate_e_supported_update(&document, e_supported)?;
    validate_soft_q_update(&document, soft_q)?;
    validate_search_targets_update(&document, search_targets)?;
    validate_ex1_update(&document, ex1)?;
    check(
        document.get("training_math").and_then(Value::as_str) == training_math.identity_v1(),
        "update training math differs from the run config",
    )?;
    // A masked run's every update repeats the initial source's frozen digest.
    check(
        document
            .get("line_b")
            .and_then(|line_b| line_b.get("frozen_tensor_sha256"))
            .and_then(Value::as_str)
            == line_b_frozen_sha256,
        "line (b) frozen tensors differ from the run's initial source",
    )?;
    update_backend.validate_update_execution_v1(&document)?;
    validate_preparation_execution(
        &document,
        preparation_workers,
        max_prepared_tensor_mebibytes,
        max_preparation_groups,
        collection_policy_lag.is_some(),
    )?;
    check(
        document["complete"] == true
            && document["source"] == value(source)?
            && document["trajectories"] == value(&trajectories)?
            && document["before_state_sha256"] == before.state_sha256,
        "completed update does not belong to this iteration",
    )?;
    let checkpoint = parse_pin(&document, "checkpoint")?;
    let next = ExpandedModelSourceV1 {
        checkpoint: Some(checkpoint.clone()),
        ..source.clone()
    };
    let after =
        load_expanded_update_inference_v1(&next, trajectories, learning_rate, value_coefficient)?;
    // An S checkpoint also binds the run's GAE settings (`s_learner_v1`).
    crate::expanded_deck_training_v1::s_learner_v1::validate_update_loss_v1(&next, loss_selection)?;
    check(
        after.adam_step
            == before
                .adam_step
                .checked_add(1)
                .ok_or("Adam step overflow")?
            && document["adam_step"] == after.adam_step
            && document["after_state_sha256"] == after.state_sha256,
        "update does not advance exactly one optimizer step",
    )?;
    Ok((next, after))
}

/// An E run's update must carry its packet, bound into the new checkpoint with
/// this run's exact continuation identity; an ordinary run's must carry neither.
fn validate_e_supported_update(
    document: &Value,
    e_supported: Option<&ESupportedTeacherOptionsV1>,
) -> Result<(), String> {
    let Some(options) = e_supported else {
        return check(
            document.get("e_supported").is_none(),
            "ordinary run recovered an E update",
        );
    };
    let checkpoint = read_pin_bounded(&parse_pin(document, "checkpoint")?, ARTIFACT_CAP)?;
    let receipt = document
        .get("e_supported")
        .ok_or("E run update lacks its teacher receipt")?;
    let packet_pin = parse_pin(receipt, "packet")?;
    let packet = read_pin_bounded(&packet_pin, ARTIFACT_CAP)?;
    check(
        checkpoint["e_supported"]["continuation"] == e_supported_continuation_identity_v1(options)
            && checkpoint["e_supported"]["packet"] == value(&packet_pin)?
            && packet["options"] == value(options)?
            && packet["scheduled"] == options.slots.len()
            && receipt["scheduled"] == options.slots.len(),
        "E update does not bind this run's teacher, schedule and packet",
    )
}

/// An SQ1 run's update must carry its packet, bound into the new checkpoint
/// with this run's exact continuation identity; any other run's must not.
fn validate_soft_q_update(
    document: &Value,
    soft_q: Option<&SoftQTeacherOptionsV1>,
) -> Result<(), String> {
    let Some(options) = soft_q else {
        return check(
            document.get("soft_q").is_none(),
            "a run without SQ1 recovered an SQ1 update",
        );
    };
    let checkpoint = read_pin_bounded(&parse_pin(document, "checkpoint")?, ARTIFACT_CAP)?;
    let receipt = document
        .get("soft_q")
        .ok_or("SQ1 run update lacks its teacher receipt")?;
    let packet_pin = parse_pin(receipt, "packet")?;
    let packet = read_pin_bounded(&packet_pin, ARTIFACT_CAP)?;
    check(
        checkpoint["soft_q"]["continuation"] == soft_q_continuation_identity_v1(options)
            && checkpoint["soft_q"]["packet"] == value(&packet_pin)?
            && packet["options"] == value(options)?
            && receipt["scheduled"] == packet["scheduled"],
        "SQ1 update does not bind this run's teacher options and packet",
    )
}

/// A search-target run's update must carry the packet at this update's
/// expected path, unchanged since, bound into the checkpoint with this run's
/// continuation identity; any other run's update must not.
fn validate_search_targets_update(
    document: &Value,
    search_targets: Option<(&SearchTargetsRunOptionsV1, usize)>,
) -> Result<(), String> {
    let Some((options, index)) = search_targets else {
        return check(
            document.get("search_targets").is_none(),
            "a run without search targets recovered a search-target update",
        );
    };
    let receipt = document
        .get("search_targets")
        .ok_or("search-target run update lacks its receipt")?;
    let packet_pin = parse_pin(receipt, "packet")?;
    check(
        Path::new(&packet_pin.path) == options.packet_path_v1(index),
        "search-target update read another packet path",
    )?;
    read_pin_bounded(&packet_pin, ARTIFACT_CAP)?;
    crate::expanded_deck_training_v1::search_targets_v1::revalidate_packet_v1(&packet_pin)?;
    let checkpoint = read_pin_bounded(&parse_pin(document, "checkpoint")?, ARTIFACT_CAP)?;
    let expected = options.options_v1(index, packet_pin.clone());
    check(
        checkpoint["search_targets"]["continuation"]
            == search_targets_continuation_identity_v1(&expected)
            && checkpoint["search_targets"]["packet"] == value(&packet_pin)?
            && receipt["packet"] == value(&packet_pin)?,
        "search-target update does not bind this run's packet and options",
    )
}

/// An EX1 run's update binds this iteration's collection with the run's
/// continuation identity; any other run's update carries no EX1 receipt.
fn validate_ex1_update(
    document: &Value,
    ex1: Option<(&Ex1RunOptionsV1, usize, &PinnedFileV1)>,
) -> Result<(), String> {
    let Some((options, index, collection)) = ex1 else {
        return check(
            document.get("ex1").is_none(),
            "a run without ex1 recovered an ex1 update",
        );
    };
    let receipt = document
        .get("ex1")
        .ok_or("ex1 run update lacks its receipt")?;
    let checkpoint = read_pin_bounded(&parse_pin(document, "checkpoint")?, ARTIFACT_CAP)?;
    let expected = options.update_options_v1(index, collection.clone());
    check(
        checkpoint["ex1"]["continuation"] == ex1_continuation_identity_v1(&expected)
            && checkpoint["ex1"]["collection"] == value(collection)?
            && receipt["collection"] == value(collection)?,
        "ex1 update does not bind this run's collection and options",
    )?;
    read_pin_bounded(&parse_pin(receipt, "receipt")?, ARTIFACT_CAP).map(|_| ())
}

fn collection_command(
    config: &NativeExpandedTrainingRunV1,
    index: usize,
    source: &ExpandedModelSourceV1,
    episodes: &[ExpandedEpisodeV1],
    output_directory: PathBuf,
) -> ExpandedTrainingCommandV1 {
    let ex1 = config
        .ex1
        .as_ref()
        .map(|options| options.collect_options_v1(index));
    if config.collection_workers == 1 {
        ExpandedTrainingCommandV1::Collect {
            source: source.clone(),
            episodes: episodes.to_vec(),
            max_non_natural_episode_fraction: config.max_non_natural_episode_fraction,
            collection_sampler: config.collection_sampler,
            training_math: config.training_math,
            ex1,
            output_directory,
        }
    } else {
        ExpandedTrainingCommandV1::CollectParallel {
            source: source.clone(),
            episodes: episodes.to_vec(),
            workers: config.collection_workers,
            max_non_natural_episode_fraction: config.max_non_natural_episode_fraction,
            collection_sampler: config.collection_sampler,
            training_math: config.training_math,
            ex1,
            record_envelope: config.record_envelope,
            shard: None,
            output_directory,
        }
    }
}

/// Writes `loss_selection` into `document` next to `update_backend`,
/// exactly when it is not the default v3 identity, so a manifest or result
/// for a legacy config gains no new key, and a gae_advantage_value/v1 run's
/// receipt proves which loss ran without needing to parse the nested
/// `config` object.
fn record_loss_selection_execution(config: &NativeExpandedTrainingRunV1, document: &mut Value) {
    if !config.loss_selection.is_terminal_reinforce_value_v3() {
        document["loss_selection"] = json!(config.loss_selection);
    }
}

fn record_collection_execution(config: &NativeExpandedTrainingRunV1, document: &mut Value) {
    config.collection_sampler.record_v1(document);
    config.training_math.record_v1(document);
    if let Some(line_b) = &config.line_b {
        document["line_b"] = json!(line_b);
    }
    if config.collection_workers > 1 {
        document["collection_backend"] = json!("native-cpu-parallel-episodes-v1");
        document["collection_workers_requested"] = json!(config.collection_workers);
    }
    if config.preparation_workers > 1 {
        document["preparation_backend"] = json!("native-cpu-ordered-physical-groups-v1");
        document["preparation_workers_requested"] = json!(config.preparation_workers);
    }
    if config.max_prepared_tensor_mebibytes != DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES {
        document["max_prepared_tensor_mebibytes"] = json!(config.max_prepared_tensor_mebibytes);
    }
    if config.max_trajectory_batch_mebibytes != DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES {
        document["max_trajectory_batch_mebibytes"] = json!(config.max_trajectory_batch_mebibytes);
    }
    if config.collection_policy_lag_v1 != 0 {
        document["collection_policy_lag_v1"] = json!(config.collection_policy_lag_v1);
    }
}

/// An iteration's update command under today's recipe (the run loop builds
/// every command through [`behaviour_update_command_v1`]).
#[cfg(test)]
fn update_command(
    config: &NativeExpandedTrainingRunV1,
    index: usize,
    source: &ExpandedModelSourceV1,
    trajectories: Vec<PinnedFileV1>,
    output_directory: PathBuf,
) -> ExpandedTrainingCommandV1 {
    behaviour_update_command_v1(config, index, source, trajectories, output_directory, None)
}

/// An iteration's update command; `behaviour` is the source its batch was
/// played on under `collection_policy_lag_v1` (None without it).
fn behaviour_update_command_v1(
    config: &NativeExpandedTrainingRunV1,
    index: usize,
    source: &ExpandedModelSourceV1,
    trajectories: Vec<PinnedFileV1>,
    output_directory: PathBuf,
    behaviour: Option<&ExpandedModelSourceV1>,
) -> ExpandedTrainingCommandV1 {
    let collection_policy_lag_v1 = behaviour.map(|behaviour| CollectionPolicyLagUpdateV1 {
        behaviour: behaviour.clone(),
    });
    if let Some(options) = &config.soft_q {
        ExpandedTrainingCommandV1::SoftQUpdate {
            source: source.clone(),
            trajectories,
            learning_rate: config.learning_rate,
            value_coefficient: config.value_coefficient,
            loss_selection: config.loss_selection,
            teacher: options.teacher_options_v1(index),
            output_directory,
        }
    } else if let Some(options) = &config.e_supported {
        ExpandedTrainingCommandV1::ESupportedUpdate {
            source: source.clone(),
            trajectories,
            learning_rate: config.learning_rate,
            value_coefficient: config.value_coefficient,
            loss_selection: config.loss_selection,
            teacher: options.teacher_options_v1(index),
            output_directory,
        }
    } else if config.preparation_workers == 1 {
        ExpandedTrainingCommandV1::Update {
            line_b: config.line_b.clone(),
            source: source.clone(),
            trajectories,
            learning_rate: config.learning_rate,
            value_coefficient: config.value_coefficient,
            update_backend: config.update_backend,
            update_backward_execution: config.update_backward_execution,
            loss_selection: config.loss_selection,
            training_math: config.training_math,
            record_format: config.record_format,
            collection_policy_lag_v1,
            output_directory,
        }
    } else {
        ExpandedTrainingCommandV1::UpdatePrepared {
            line_b: config.line_b.clone(),
            source: source.clone(),
            trajectories,
            learning_rate: config.learning_rate,
            value_coefficient: config.value_coefficient,
            update_backend: config.update_backend,
            update_backward_execution: config.update_backward_execution,
            loss_selection: config.loss_selection,
            preparation_workers: config.preparation_workers,
            max_prepared_tensor_mebibytes: config.max_prepared_tensor_mebibytes,
            max_trajectory_batch_mebibytes: config.max_trajectory_batch_mebibytes,
            training_math: config.training_math,
            record_format: config.record_format,
            record_envelope: config.record_envelope,
            collection_policy_lag_v1,
            output_directory,
        }
    }
}

/// A converted (no-state-digest) run's initial source, validated: its
/// inference identity, its `input_contract` member and its converted digest.
struct ConvertedInitialV1 {
    identity: ExpandedInferenceIdentityV1,
    record: Value,
}

/// Never inlined: the loaded policy stays out of the driver's frame.
#[inline(never)]
fn load_converted_initial_v1(
    config: &NativeExpandedTrainingRunV1,
) -> Result<ConvertedInitialV1, String> {
    let (policy, identity) =
        load_expanded_inference_bound_v1(&config.initial_source, config.training_math)?;
    let record = policy_contract_record_v1(&policy)?
        .ok_or("a converted initial source loaded without its contract")?;
    Ok(ConvertedInitialV1 {
        identity,
        record: value(&record)?,
    })
}

/// A fixed opponent's full load and its converted digest, if any. Never
/// inlined: the loaded policy stays out of the driver's frame.
#[inline(never)]
fn load_opponent_contract_v1(
    source: &ExpandedModelSourceV1,
    training_math: TrainingMathV1,
) -> Result<Option<(String, String)>, String> {
    let (policy, identity) = load_expanded_inference_bound_v1(source, training_math)?;
    Ok(policy.input_contract_v1().map(|_| {
        (
            identity.model.feature_contract_digest,
            identity.model.feature_encoding_digest,
        )
    }))
}

/// The FlatV7 or FlatV8 identity a source declares in its feature transfer,
/// if any.
fn flat_identity_declared_v1(
    source: &ExpandedModelSourceV1,
) -> Option<(&'static str, &'static str)> {
    let transfer = &source.feature_transfer;
    [
        (
            crate::native_flat_tensorizer_v7::FEATURE_CONTRACT_DIGEST_V7,
            crate::native_flat_tensorizer_v7::FEATURE_ENCODING_DIGEST_V7,
        ),
        (
            crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8,
            crate::native_flat_tensorizer_v8::FEATURE_ENCODING_DIGEST_V8,
        ),
    ]
    .into_iter()
    .find(|(contract, encoding)| {
        transfer.expected_feature_contract_digest == *contract
            && transfer.expected_feature_encoding_digest == *encoding
    })
}

/// Pooled collection (pooled-lineage stage 1): a program that executes an
/// iteration's published `collect-command.json` across collector processes or
/// hosts and publishes the merged `collect/collection.json` beside it
/// (`expanded_deck_training_v1::pooled_collection_v1`). Execution only, like
/// the exact GPU backends: it sits outside the run identity, and the run
/// checks its output exactly as it checks a local collection (receipt,
/// schedule, every trajectory, then the update's replay of every decision).
static EXTERNAL_COLLECTOR_V1: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Installs the external collector for this process. Once only.
pub fn install_external_collector_v1(program: PathBuf) -> Result<(), String> {
    check(
        program.is_absolute(),
        "external collector path must be absolute",
    )?;
    EXTERNAL_COLLECTOR_V1
        .set(program)
        .map_err(|_| "external collector already installed".to_string())
}

/// Runs an iteration's collection: in this process, or through the installed
/// external collector, which gets the attempt's published command path.
fn execute_collection_v1(command: ExpandedTrainingCommandV1, attempt: &Path) -> Result<(), String> {
    let Some(program) = EXTERNAL_COLLECTOR_V1.get() else {
        return execute_v1(command).map(|_| ());
    };
    check(
        matches!(command, ExpandedTrainingCommandV1::CollectParallel { .. }),
        "an external collector needs collection_workers above 1",
    )?;
    // Under CPU placement the child is created while the placement lock is
    // held, after the launching thread's placement is recorded, and is then
    // waited for outside the lock (L1 partition delta §3.2: static collection
    // endpoints).
    let mut collector = std::process::Command::new(program);
    collector.arg(attempt.join("collect-command.json"));
    let status = cpu_placement_v1::spawn_child_v1(|| collector.spawn())
        .and_then(|mut child| child.wait())
        .map_err(|error| format!("external collector: {error}"))?;
    check(status.success(), "external collector failed")?;
    check(
        attempt.join("collect/collection.json").is_file(),
        "external collector published no collection",
    )
}

/// A batch's behaviour under `collection_policy_lag_v1`: the source it is
/// played on and that source's validated identity.
type BehaviourV1 = (ExpandedModelSourceV1, ExpandedInferenceIdentityV1);

/// The behaviour of a run's next batch under `collection_policy_lag_v1`
/// (docs/design/collection_policy_lag_v1.md), from committed state only: the
/// source the previous completed update started from (`previous`); for the
/// run's first batch, a continuation's carry, or the initial source itself
/// after a start or a fork.
fn lagged_behaviour_v1(
    previous: Option<&BehaviourV1>,
    carry: Option<&BehaviourV1>,
    current: &ExpandedModelSourceV1,
    current_identity: &ExpandedInferenceIdentityV1,
) -> BehaviourV1 {
    previous
        .or(carry)
        .cloned()
        .unwrap_or_else(|| (current.clone(), current_identity.clone()))
}

/// What an iteration's update and receipt record under
/// `collection_policy_lag_v1`: the behaviour its batch was played on.
fn lag_member_v1((source, identity): &BehaviourV1) -> Value {
    json!({"lag": 1, "behaviour": source, "behaviour_state_sha256": identity.state_sha256})
}

/// A continuation's carry (`collection_policy_lag_carry_v1`), validated: it
/// is exactly the update input the initial checkpoint records, one Adam step
/// before the initial state.
fn load_lag_carry_v1(
    config: &NativeExpandedTrainingRunV1,
    carry: &ExpandedModelSourceV1,
    initial_identity: &ExpandedInferenceIdentityV1,
) -> Result<BehaviourV1, String> {
    let pin = config
        .initial_source
        .checkpoint
        .as_ref()
        .ok_or("collection_policy_lag_carry_v1 requires an initial checkpoint")?;
    let record = checkpoint_collection_policy_lag_v1(pin)?;
    let (_, identity) = load_expanded_inference_bound_v1(carry, config.training_math)?;
    check(
        record.is_some_and(|record| {
            record.lag == 1
                && record.input == *carry
                && record.input_state_sha256 == identity.state_sha256
        }) && identity.adam_step.checked_add(1) == Some(initial_identity.adam_step),
        "collection_policy_lag_carry_v1 is not the update input the initial checkpoint records",
    )?;
    Ok((carry.clone(), identity))
}

/// The stack of the thread that collects the next batch beside an update
/// (`collection_policy_lag_v1`); a serial collection plays its games on it.
const LAGGED_COLLECTION_STACK_BYTES: usize = 64 * 1024 * 1024;

/// The next batch's collection, running beside the current update under
/// `collection_policy_lag_v1`. Dropping it waits for the collection, so no
/// collector outlives its run or the run's lock.
struct InFlightCollectionV1 {
    handle: Option<std::thread::JoinHandle<(Result<(), String>, f64)>>,
    /// The batch's overlap under CPU placement (L1 partition delta §3.2).
    /// Rust drops a value's fields after running its `Drop`, which joins, so
    /// the overlap closes, and the solo placement returns, after the join.
    placement: Option<cpu_placement_v1::OverlapGuardV1>,
}

impl InFlightCollectionV1 {
    /// Closes the overlap once the update is committed: a collection that
    /// still runs takes every granted CPU.
    fn close_overlap_v1(&self) {
        if let Some(placement) = &self.placement {
            placement.close_v1();
        }
    }

    /// Waits for the collection: its outcome and its wall seconds.
    fn join_v1(mut self) -> (Result<(), String>, f64) {
        match self.handle.take() {
            Some(handle) => handle
                .join()
                .unwrap_or_else(|_| (Err("the next batch's collection panicked".into()), 0.0)),
            None => (Ok(()), 0.0),
        }
    }
}

impl Drop for InFlightCollectionV1 {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

/// An iteration directory's attempts, by number, as the run loop reads them.
fn attempt_directories_v1(directory: &Path) -> Result<Vec<(usize, PathBuf)>, String> {
    let mut attempts = Vec::new();
    for entry in fs::read_dir(directory).map_err(err)? {
        let entry = entry.map_err(err)?;
        if let Some(number) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("attempt-"))
            .and_then(|number| number.parse::<usize>().ok())
        {
            check(
                entry.file_type().map_err(err)?.is_dir(),
                "attempt path is not a directory",
            )?;
            attempts.push((number, entry.path()));
        }
    }
    attempts.sort_by_key(|entry| entry.0);
    Ok(attempts)
}

/// Starts iteration `index`'s collection beside the update before it
/// (`collection_policy_lag_v1`): its batch is played on that update's input,
/// `behaviour`, which the update does not change. The collection is an
/// ordinary attempt of iteration `index`, published as the run loop publishes
/// one, which the loop's pass over the iteration validates and reuses.
/// Nothing starts when an attempt of the iteration already holds a published
/// collection.
fn start_next_collection_v1(
    config: &NativeExpandedTrainingRunV1,
    root: &Path,
    iterations_root: &Path,
    index: usize,
    behaviour: &ExpandedModelSourceV1,
    history: &[ExpandedModelSourceV1],
) -> Result<Option<InFlightCollectionV1>, String> {
    let directory = iterations_root.join(format!("{index:06}"));
    fs::create_dir_all(&directory).map_err(err)?;
    let attempts = attempt_directories_v1(&directory)?;
    if attempts
        .iter()
        .any(|(_, attempt)| attempt.join("collect/collection.json").exists())
    {
        return Ok(None);
    }
    let episodes = resolve_episodes(config, index, behaviour, history)?;
    let number = attempts.last().map_or(Ok(0usize), |entry| {
        entry.0.checked_add(1).ok_or("attempt overflow")
    })?;
    let attempt = directory.join(format!("attempt-{number:06}"));
    fs::create_dir(&attempt).map_err(err)?;
    if !attempts.is_empty() {
        let mut log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join("restarts.log"))
            .map_err(err)?;
        writeln!(log, "iteration {index}: restart incomplete phase in attempt {number} from the same input state").map_err(err)?;
        log.sync_all().map_err(err)?;
    }
    let command = collection_command(config, index, behaviour, &episodes, attempt.join("collect"));
    publish(&attempt, "collect-command.json", &command)?;
    // CPU placement (L1 partition delta §3.2): the batch's overlap opens just
    // before its helper is spawned, and a failed spawn drops the guard here,
    // which closes the overlap again. The helper registers as its first
    // statement and closes the overlap when its collection returns.
    let placement = cpu_placement_v1::open_overlap_v1(index)?;
    let (helper, token) = placement
        .as_ref()
        .map(cpu_placement_v1::OverlapGuardV1::helper_v1)
        .unzip();
    #[cfg(test)]
    let points = lag_points_for_test_v1::armed_v1(root);
    #[cfg(test)]
    let planned_failure =
        lag_points_for_test_v1::hit_v1(&points, LagPointV1::HelperSpawn(index)).err();
    #[cfg(not(test))]
    let planned_failure: Option<String> = None;
    let spawned = match planned_failure {
        Some(failure) => Err(std::io::Error::other(failure)),
        None => std::thread::Builder::new()
            .name("lagged-collection".into())
            .stack_size(LAGGED_COLLECTION_STACK_BYTES)
            .spawn(move || {
                let registration = cpu_placement_v1::register_v1(helper);
                // A helper the generation check refuses collects nothing.
                if let Err(refused) = registration.work_allowed_v1() {
                    return (Err(refused), 0.0);
                }
                let started = Instant::now();
                let result = execute_collection_v1(command, &attempt);
                // Sampled where the collection returns, before any test
                // point or placement work.
                let seconds = started.elapsed().as_secs_f64();
                #[cfg(test)]
                let result = result.and_then(|()| {
                    lag_points_for_test_v1::hit_v1(&points, LagPointV1::HelperCollected(index))
                });
                cpu_placement_v1::close_overlap_v1(token);
                (result, seconds)
            }),
    };
    let handle = spawned.map_err(err)?;
    Ok(Some(InFlightCollectionV1 {
        handle: Some(handle),
        placement,
    }))
}

/// Under `collection_policy_lag_v1`, the attempt whose published collection
/// the iteration reuses holds that collection's update too: the last attempt,
/// when the reused collection is its own and it has begun no update.
fn lagged_update_attempt_v1(
    attempts: &[(usize, PathBuf)],
    collection: Option<&PinnedFileV1>,
) -> Option<PathBuf> {
    let (_, last) = attempts.last()?;
    let collection = collection?;
    (collection.path == last.join("collect/collection.json")
        && !last.join("update-input.json").exists()
        && !last.join("update-command.json").exists()
        && !last.join("update").exists())
    .then(|| last.clone())
}

/// Runs or resumes a declared schedule. The optional invocation limit pauses
/// only at completed iteration boundaries; it never changes the saved plan.
pub fn run_native_expanded_training_v1(
    config: &NativeExpandedTrainingRunV1,
    max_new_iterations: Option<usize>,
) -> Result<Value, String> {
    run_with_persistent_workers_v1(config, max_new_iterations, None)
}

/// The same resume and publication path with an optional single-host actor pool.
pub fn run_with_persistent_workers_v1(
    config: &NativeExpandedTrainingRunV1,
    max_new_iterations: Option<usize>,
    workers: Option<&mut PersistentWorkersV1>,
) -> Result<Value, String> {
    // CPU placement (L1 partition delta §3.2, run ownership): attaching is
    // the run's first act and detaching its last, on every exit path. Without
    // `--cpu-partition-v1` both do nothing.
    let placement = cpu_placement_v1::attach_run_v1(workers.is_some(), &config.output_directory)?;
    let result = run_attached_v1(config, max_new_iterations, workers);
    match placement {
        Some(run) => run.finish_v1(result),
        None => result,
    }
}

fn run_attached_v1(
    config: &NativeExpandedTrainingRunV1,
    max_new_iterations: Option<usize>,
    mut workers: Option<&mut PersistentWorkersV1>,
) -> Result<Value, String> {
    config.validate_v1()?;
    if let Some(pool) = &workers {
        check(
            config.collection_workers > 1 && config.preparation_workers > 1
                && pool.actor_count() <= config.collection_workers
                && pool.preparer_count() <= config.preparation_workers
                && config.update_backend.is_cpu()
                && matches!(config.loss_selection, ExpandedLossSelectionV1::GaeAdvantageValueV1 { .. })
                && config.line_b.is_none() && config.ex1.is_none()
                && config.e_supported.is_none() && config.soft_q.is_none()
                && config.search_targets.is_none() && config.initial_source.s_learner.is_none()
                && EXTERNAL_COLLECTOR_V1.get().is_none(),
            "persistent actors need an ordinary prepared CPU GAE run and worker counts within the config",
        )?;
        // The lagged slot table (two open batches) is a later milestone (L1
        // pipeline design v4, M2); the lag recipe runs in-process meanwhile.
        check(
            config.collection_policy_lag_v1 == 0,
            "collection_policy_lag_v1 is not available with persistent actors",
        )?;
    }
    config.update_backend.require_compiled_v1()?;
    // `collection_policy_lag_v1` trains on the CPU learner: an installed exact
    // GPU learner is refused before anything is read or written.
    check(
        config.collection_policy_lag_v1 == 0
            || !crate::expanded_deck_training_v1::exact_gpu_learner_installed_v1(),
        "collection_policy_lag_v1 is not available with the exact GPU learner",
    )?;
    // The read mode belongs to the process (`verified_bytes_cache_v1`), so the
    // run is admitted before its first pinned read: a run without resident
    // reads is refused in a process that has them on instead of silently
    // reading resident. Resident reads turn on only once the arguments below
    // are accepted; until then this invocation reads in the mode the process
    // is in (rereads, for the first resident run of a process, unless another
    // resident run is accepted meanwhile).
    let mut reads = verified_bytes_cache_v1::global_v1()
        .enter_run_v1(config.verified_reads == VerifiedReadsV1::Resident)?;
    // Only a play import's contents say a source is a registry transfer, which
    // `collection_policy_lag_v1` refuses: the initial source's and the carry's
    // play imports are read first, and the run refuses before any other input
    // is loaded, anything is written or any batch is collected.
    if config.collection_policy_lag_v1 == 1 {
        for source in
            std::iter::once(&config.initial_source).chain(&config.collection_policy_lag_carry_v1)
        {
            check(
                !crate::expanded_deck_training_v1::is_registry_transfer_source_v1(source)?,
                "collection_policy_lag_v1 is not available to registry-transfer sources",
            )?;
        }
    }
    // Masked runs compare every update's frozen digest with the initial source's.
    let line_b_frozen_sha256 = config
        .line_b
        .as_ref()
        .map(|_| line_b_frozen_sha256_v1(&config.initial_source))
        .transpose()?;
    check(
        max_new_iterations != Some(0),
        "iteration limit must be positive",
    )?;
    reads.accept_v1();
    let root = &config.output_directory;
    fs::create_dir_all(root).map_err(err)?;
    // OS lock lifetime, not a persisted PID/marker, determines writer ownership.
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("run.lock"))
        .map_err(err)?;
    lock.try_lock()
        .map_err(|e| format!("run already has an active writer or cannot lock: {e}"))?;
    // Under CPU placement, the run's receipt number is reserved now, while
    // the run holds the writer lock.
    cpu_placement_v1::admitted_v1()?;
    #[cfg(test)]
    let points = lag_points_for_test_v1::armed_v1(root);
    // A converted (no-state-digest) run loads its initial source before the
    // plan, which records its validated effective identity and contract. An
    // unconverted run keeps its plan bytes and loads afterwards, as before.
    let converted_initial = is_converted_source_v1(&config.initial_source)
        .then(|| load_converted_initial_v1(config))
        .transpose()?;
    let input_contract = converted_initial
        .as_ref()
        .map(|initial| initial.record.clone());
    let mut manifest = json!({"schema":SCHEMA, "config":config,
        "git_commit":env!("MTG_KERNEL_BUILD_GIT_HEAD"),
        "tracked_tree_sha256":env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256"),
        "feature_contract_digest":FEATURE_CONTRACT_DIGEST_V3,
        "feature_encoding_digest":FEATURE_ENCODING_DIGEST_V3,
        "device":"cpu", "gpu_ordinal":null,
        "implementation_sha256":digest(include_bytes!("native_expanded_training_run_v1.rs"))});
    if let Some(initial) = &converted_initial {
        manifest["feature_contract_digest"] = json!(initial.identity.model.feature_contract_digest);
        manifest["feature_encoding_digest"] = json!(initial.identity.model.feature_encoding_digest);
        manifest["input_contract"] = initial.record.clone();
    } else if let Some((contract, encoding)) = flat_identity_declared_v1(&config.initial_source) {
        // The source loader enforces these declared FlatV7 or FlatV8 identities.
        manifest["feature_contract_digest"] = json!(contract);
        manifest["feature_encoding_digest"] = json!(encoding);
    }
    config.update_backend.record_run_execution_v1(&mut manifest);
    record_loss_selection_execution(config, &mut manifest);
    record_collection_execution(config, &mut manifest);
    let manifest_path = root.join("run.json");
    if manifest_path.exists() {
        check(
            read_json(&manifest_path, SMALL_CAP)? == manifest,
            "resume plan or implementation differs",
        )?;
    } else {
        check(
            !root.join("iterations").exists() && !root.join("completion.json").exists(),
            "run artifacts exist without their original plan",
        )?;
        publish(root, "run.json", &manifest)?;
    }
    let iterations_root = root.join("iterations");
    fs::create_dir_all(&iterations_root).map_err(err)?;
    let (mut current_identity, initial_contract) = match converted_initial {
        Some(initial) => {
            let contract = (
                initial.identity.model.feature_contract_digest.clone(),
                initial.identity.model.feature_encoding_digest.clone(),
            );
            (initial.identity, Some(contract))
        }
        None => {
            let (_, identity) =
                load_expanded_inference_bound_v1(&config.initial_source, config.training_math)?;
            (identity, None)
        }
    };
    // Validate the complete fixed roster before spending episode compute.
    for opponent in &config.opponents {
        check(
            load_opponent_contract_v1(&opponent.source, config.training_math)? == initial_contract,
            "fixed opponent and learner use different no-state-digest contracts",
        )?;
    }
    let mut current = config.initial_source.clone();
    let mut history = Vec::new();
    let mut receipts = Vec::new();
    let mut newly_completed = 0usize;
    let mut stopped_at_ledger = false;
    let recovered_stop_at_usec = config
        .chain_ledger
        .as_ref()
        .map(ChainLedgerOptionsV1::stop_at_usec_v1)
        .transpose()?
        .flatten();
    // `collection_policy_lag_v1` (docs/design/collection_policy_lag_v1.md):
    // a continuation's carry, checked against the initial checkpoint; the
    // source the last completed update started from; the next batch's
    // collection while it runs beside an update (declared after the run lock,
    // so any return waits for it before the lock is released); and that
    // collection's outcome, reported only if the run goes on to its batch.
    let lag = config.collection_policy_lag_v1 == 1;
    let carry = config
        .collection_policy_lag_carry_v1
        .as_ref()
        .map(|carry| load_lag_carry_v1(config, carry, &current_identity))
        .transpose()?;
    let mut previous: Option<BehaviourV1> = None;
    let mut in_flight: Option<InFlightCollectionV1> = None;
    let mut next_collection_failure: Option<String> = None;
    let mut missing_seen = false;
    for index in 0..config.iterations.len() {
        let directory = iterations_root.join(format!("{index:06}"));
        if !directory.join("complete.json").exists() {
            missing_seen = true;
        } else {
            check(
                !missing_seen,
                "completed iterations are not a contiguous prefix",
            )?;
        }
    }
    check(
        !root.join("completion.json").exists() || !missing_seen,
        "run completion exists with a missing iteration prefix",
    )?;
    for index in 0..config.iterations.len() {
        let directory = iterations_root.join(format!("{index:06}"));
        let complete_path = directory.join("complete.json");
        if let Some(options) = &config.search_targets {
            check(
                complete_path.exists() || !options.packets_directory.join("STOP").exists(),
                "search-target run stopped before its next iteration",
            )?;
        }
        // The source this iteration's batch is played on: the iteration's own
        // source, or under `collection_policy_lag_v1` the source the previous
        // update started from (its `current` opponents play it too).
        let behaviour = lag.then(|| {
            lagged_behaviour_v1(
                previous.as_ref(),
                carry.as_ref(),
                &current,
                &current_identity,
            )
        });
        let (played, played_identity) = behaviour
            .as_ref()
            .map_or((&current, &current_identity), |(source, identity)| {
                (source, identity)
            });
        let lag_member = behaviour.as_ref().map(lag_member_v1);
        let episodes = resolve_episodes(config, index, played, &history)?;
        let episode_digest = identity(&episodes)?;
        let e_options = config
            .e_supported
            .as_ref()
            .map(|options| options.teacher_options_v1(index));
        let sq_options = config
            .soft_q
            .as_ref()
            .map(|options| options.teacher_options_v1(index));
        if complete_path.exists() {
            let receipt = read_json(&complete_path, SMALL_CAP)?;
            check(
                receipt["iteration"] == index
                    && receipt["source"] == value(&current)?
                    && receipt["episodes_sha256"] == episode_digest
                    && receipt.get("collection_policy_lag_v1") == lag_member.as_ref(),
                "completed iteration schedule differs",
            )?;
            let collection = parse_pin(&receipt, "collection")?;
            let trajectories = validate_collection(
                &collection,
                played,
                &episodes,
                played_identity,
                config.collection_sampler,
                config.training_math,
                input_contract.as_ref(),
                config.trajectory_batch_bytes_v1(),
            )?;
            let update = parse_pin(&receipt, "update")?;
            let (next, after) = validate_update(
                &update,
                &current,
                &trajectories,
                &current_identity,
                config.learning_rate,
                config.value_coefficient,
                config.update_backend,
                config.preparation_workers,
                config.max_prepared_tensor_mebibytes,
                crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                    config.trajectory_batch_bytes_v1(),
                ),
                line_b_frozen_sha256.as_deref(),
                e_options.as_ref(),
                sq_options.as_ref(),
                config.search_targets.as_ref().map(|o| (o, index)),
                config.ex1.as_ref().map(|o| (o, index, &collection)),
                config.training_math,
                input_contract.as_ref(),
                &config.loss_selection,
                lag_member.as_ref(),
            )?;
            check(
                receipt["output_identity"] == value(&after)?,
                "iteration checkpoint identity differs",
            )?;
            // A recovered boundary at or past the source's stop value stops
            // the run before any new work (a relaunch never passes R_i).
            if let (Some(stop), Some(usec)) = (
                recovered_stop_at_usec,
                receipt["chain_ledger"]["usec"].as_u64(),
            ) {
                stopped_at_ledger = usec >= stop;
            }
            if lag {
                previous = Some((current.clone(), current_identity.clone()));
            }
            current = next;
            current_identity = after;
            history.push(current.clone());
            receipts.push(pin(&complete_path)?);
            continue;
        }
        if stopped_at_ledger || max_new_iterations.is_some_and(|limit| newly_completed >= limit) {
            break;
        }
        // A next-batch collection that failed beside the previous update fails
        // the run here, where its batch is needed, as a failed collection does.
        if let Some(failure) = next_collection_failure.take() {
            return Err(failure);
        }
        // Invocation telemetry stays outside immutable iteration receipts. It
        // measures wall time, including verification, and never claims CPU use.
        let iteration_started = Instant::now();
        let mut last_episode_finished = None;
        let mut collection_validation_seconds = 0.0;
        let mut update_validation_seconds = 0.0;
        let mut collection_execution_seconds = 0.0;
        let mut update_execution_seconds = 0.0;
        fs::create_dir_all(&directory).map_err(err)?;
        // Reuse a fully published phase. A checkpoint without update.json is
        // an incomplete attempt and never becomes the next learner source.
        let mut attempts = Vec::new();
        for entry in fs::read_dir(&directory).map_err(err)? {
            let entry = entry.map_err(err)?;
            if let Some(number) = entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix("attempt-"))
                .and_then(|number| number.parse::<usize>().ok())
            {
                check(
                    entry.file_type().map_err(err)?.is_dir(),
                    "attempt path is not a directory",
                )?;
                attempts.push((number, entry.path()));
            }
        }
        attempts.sort_by_key(|entry| entry.0);
        let mut collection_pin = None;
        let mut update_pin = None;
        // Only a collection fully validated in this invocation may reuse its
        // parsed schedule checks. Its bytes are still reverified after update.
        let mut validated_trajectories = None;
        // Under `collection_policy_lag_v1` the batch was usually collected
        // beside the previous update: the collection validated here is the
        // one the update reuses, without a second validation.
        let mut scanned_trajectories: Option<(PinnedFileV1, Vec<PinnedFileV1>)> = None;
        for (_, attempt) in &attempts {
            let saved_command = attempt.join("collect-command.json");
            if !saved_command.exists() {
                continue;
            }
            let collect_command =
                collection_command(config, index, played, &episodes, attempt.join("collect"));
            check_saved_collect_command(&saved_command, &collect_command)?;
            let path = attempt.join("collect/collection.json");
            if path.exists() {
                let candidate = pin(&path)?;
                let started = Instant::now();
                let scanned = validate_collection(
                    &candidate,
                    played,
                    &episodes,
                    played_identity,
                    config.collection_sampler,
                    config.training_math,
                    input_contract.as_ref(),
                    config.trajectory_batch_bytes_v1(),
                )?;
                collection_validation_seconds += started.elapsed().as_secs_f64();
                if lag {
                    scanned_trajectories = Some((candidate.clone(), scanned));
                }
                collection_pin = Some(candidate);
            }
            let path = attempt.join("update/update.json");
            if path.exists() {
                let candidate = pin(&path)?;
                let document = read_pin(&candidate)?;
                let referenced_collection = parse_pin(
                    &read_json(&attempt.join("update-input.json"), SMALL_CAP)?,
                    "collection",
                )?;
                let started = Instant::now();
                let trajectories = validate_collection(
                    &referenced_collection,
                    played,
                    &episodes,
                    played_identity,
                    config.collection_sampler,
                    config.training_math,
                    input_contract.as_ref(),
                    config.trajectory_batch_bytes_v1(),
                )?;
                collection_validation_seconds += started.elapsed().as_secs_f64();
                let started = Instant::now();
                validate_update(
                    &candidate,
                    &current,
                    &trajectories,
                    &current_identity,
                    config.learning_rate,
                    config.value_coefficient,
                    config.update_backend,
                    config.preparation_workers,
                    config.max_prepared_tensor_mebibytes,
                    crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                        config.trajectory_batch_bytes_v1(),
                    ),
                    line_b_frozen_sha256.as_deref(),
                    e_options.as_ref(),
                    sq_options.as_ref(),
                    config.search_targets.as_ref().map(|o| (o, index)),
                    config
                        .ex1
                        .as_ref()
                        .map(|o| (o, index, &referenced_collection)),
                    config.training_math,
                    input_contract.as_ref(),
                    &config.loss_selection,
                    lag_member.as_ref(),
                )?;
                update_validation_seconds += started.elapsed().as_secs_f64();
                check(document["complete"] == true, "incomplete update receipt")?;
                collection_pin = Some(referenced_collection);
                update_pin = Some(candidate);
                break;
            }
        }
        if update_pin.is_none() {
            // Under `collection_policy_lag_v1` a collection published beside
            // the previous update is its attempt's collect phase, and this
            // update follows it in that attempt.
            let reused = if lag {
                lagged_update_attempt_v1(&attempts, collection_pin.as_ref())
            } else {
                None
            };
            // A batch the persistent preparers staged (a lagged run has none).
            let mut staged_update = None;
            let attempt = match reused {
                Some(attempt) => attempt,
                None => {
                    let number = attempts.last().map_or(Ok(0usize), |entry| {
                        entry.0.checked_add(1).ok_or("attempt overflow")
                    })?;
                    let attempt = directory.join(format!("attempt-{number:06}"));
                    fs::create_dir(&attempt).map_err(err)?;
                    if !attempts.is_empty() {
                        let mut log = OpenOptions::new()
                            .create(true)
                            .append(true)
                            .open(root.join("restarts.log"))
                            .map_err(err)?;
                        writeln!(log, "iteration {index}: restart incomplete phase in attempt {number} from the same input state").map_err(err)?;
                        log.sync_all().map_err(err)?;
                    }
                    let collect_command = collection_command(
                        config,
                        index,
                        played,
                        &episodes,
                        attempt.join("collect"),
                    );
                    publish(&attempt, "collect-command.json", &collect_command)?;
                    if collection_pin.is_none() {
                        let started = Instant::now();
                        let collection_offset = iteration_started.elapsed().as_secs_f64();
                        if let Some(workers) = workers.as_deref_mut() {
                            let mut staging = StagedCollectionV1 {
                                workers,
                                update: None,
                                requested_preparers: config.preparation_workers,
                                max_tensor_bytes: config.max_prepared_tensor_mebibytes
                                    * 1024
                                    * 1024,
                                max_groups:
                                    crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                                        config.trajectory_batch_bytes_v1(),
                                    ),
                                max_batch_bytes: config.trajectory_batch_bytes_v1(),
                            };
                            let receipt =
                                execute_with_staging_v1(collect_command, Some(&mut staging), None)?;
                            last_episode_finished = receipt["last_episode_finished_seconds"]
                                .as_f64()
                                .map(|seconds| collection_offset + seconds);
                            staged_update = staging.update;
                        } else if EXTERNAL_COLLECTOR_V1.get().is_none() {
                            let receipt = execute_v1(collect_command)?;
                            last_episode_finished = receipt["last_episode_finished_seconds"]
                                .as_f64()
                                .map(|seconds| collection_offset + seconds);
                        } else {
                            execute_collection_v1(collect_command, &attempt)?;
                        }
                        collection_execution_seconds += started.elapsed().as_secs_f64();
                        collection_pin = Some(pin(&attempt.join("collect/collection.json"))?);
                    }
                    attempt
                }
            };
            let collection = collection_pin.as_ref().unwrap();
            let started = Instant::now();
            let trajectories = match scanned_trajectories.take() {
                Some((scanned, trajectories)) if &scanned == collection => trajectories,
                _ => validate_collection(
                    collection,
                    played,
                    &episodes,
                    played_identity,
                    config.collection_sampler,
                    config.training_math,
                    input_contract.as_ref(),
                    config.trajectory_batch_bytes_v1(),
                )?,
            };
            collection_validation_seconds += started.elapsed().as_secs_f64();
            validated_trajectories = Some(trajectories.clone());
            publish(
                &attempt,
                "update-input.json",
                &json!({"collection":collection}),
            )?;
            let update_command = match (&config.search_targets, &config.ex1) {
                (_, Some(options)) => ExpandedTrainingCommandV1::Ex1Update {
                    source: current.clone(),
                    trajectories,
                    learning_rate: config.learning_rate,
                    value_coefficient: config.value_coefficient,
                    loss_selection: config.loss_selection,
                    ex1: options.update_options_v1(index, collection.clone()),
                    output_directory: attempt.join("update"),
                },
                (Some(options), None) => ExpandedTrainingCommandV1::SearchTargetsUpdate {
                    source: current.clone(),
                    trajectories,
                    learning_rate: config.learning_rate,
                    value_coefficient: config.value_coefficient,
                    loss_selection: config.loss_selection,
                    targets: options.options_v1(index, options.wait_for_packet_v1(index)?),
                    output_directory: attempt.join("update"),
                },
                (None, None) => behaviour_update_command_v1(
                    config,
                    index,
                    &current,
                    trajectories,
                    attempt.join("update"),
                    behaviour.as_ref().map(|(source, _)| source),
                ),
            };
            publish(&attempt, "update-command.json", &update_command)?;
            // `collection_policy_lag_v1`: the next batch is played on this
            // update's input, which the update does not change, so it is
            // collected while the update runs. A known stop (the invocation's
            // iteration limit) starts none.
            if lag
                && index + 1 < config.iterations.len()
                && max_new_iterations.is_none_or(|limit| newly_completed + 1 < limit)
            {
                in_flight = start_next_collection_v1(
                    config,
                    root,
                    &iterations_root,
                    index + 1,
                    &current,
                    &history,
                )?;
            }
            #[cfg(test)]
            lag_points_for_test_v1::hit_v1(&points, LagPointV1::UpdateStarting(index))?;
            let started = Instant::now();
            execute_with_staging_v1(update_command, None, staged_update)?;
            update_execution_seconds += started.elapsed().as_secs_f64();
            update_pin = Some(pin(&attempt.join("update/update.json"))?);
        }
        let collection = collection_pin.unwrap();
        let update = update_pin.unwrap();
        let started = Instant::now();
        let trajectories = if let Some(trajectories) = validated_trajectories {
            // Hash every referenced file again to reject post-update changes,
            // including any tolerant-collection ledger. Never trust mtime.
            reverify_validated_collection(&collection, &trajectories)?;
            trajectories
        } else {
            validate_collection(
                &collection,
                played,
                &episodes,
                played_identity,
                config.collection_sampler,
                config.training_math,
                input_contract.as_ref(),
                config.trajectory_batch_bytes_v1(),
            )?
        };
        collection_validation_seconds += started.elapsed().as_secs_f64();
        let started = Instant::now();
        let (next, after) = validate_update(
            &update,
            &current,
            &trajectories,
            &current_identity,
            config.learning_rate,
            config.value_coefficient,
            config.update_backend,
            config.preparation_workers,
            config.max_prepared_tensor_mebibytes,
            crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                config.trajectory_batch_bytes_v1(),
            ),
            line_b_frozen_sha256.as_deref(),
            e_options.as_ref(),
            sq_options.as_ref(),
            config.search_targets.as_ref().map(|o| (o, index)),
            config.ex1.as_ref().map(|o| (o, index, &collection)),
            config.training_math,
            input_contract.as_ref(),
            &config.loss_selection,
            lag_member.as_ref(),
        )?;
        update_validation_seconds += started.elapsed().as_secs_f64();
        let mut receipt = json!({"schema":"mtg-kernel-native-expanded-iteration/v1", "iteration":index,
            "source":current,"episodes_sha256":episode_digest,"collection":collection,"update":update,
            "output_identity":after});
        if let Some(member) = &lag_member {
            receipt["collection_policy_lag_v1"] = member.clone();
        }
        if config.record_process_cpu {
            receipt["driver_process_cpu_seconds"] =
                json!(crate::regret_census_v1::stage4a::process_cpu::seconds()?);
        }
        let ledger = config
            .chain_ledger
            .as_ref()
            .map(ChainLedgerOptionsV1::read_v1)
            .transpose()?;
        if let Some(reading) = &ledger {
            receipt["chain_ledger"] = reading.record.clone();
        }
        if let Some(ledger_pin) = collection_non_natural_ledger_pin(&collection)? {
            receipt["non_natural_ledger"] = value(&ledger_pin)?;
        }
        if e_options.is_some() {
            let document = read_pin(&update)?;
            let e = &document["e_supported"];
            receipt["e_supported"] =
                json!({"packet":e["packet"],"scheduled":e["scheduled"],"valid":e["valid"]});
        }
        if sq_options.is_some() {
            let document = read_pin(&update)?;
            let sq = &document["soft_q"];
            receipt["soft_q"] = json!({"packet":sq["packet"],"scheduled":sq["scheduled"],
                "available":sq["available"]});
        }
        receipts.push(publish(&directory, "complete.json", &receipt)?);
        // Sampled at the commit, before any placement work or test point.
        let final_slot_to_commit_seconds = last_episode_finished
            .map(|finished| iteration_started.elapsed().as_secs_f64() - finished);
        // CPU placement: the update is committed, so the next batch's
        // collection, if it still runs, takes every granted CPU.
        if let Some(flight) = &in_flight {
            flight.close_overlap_v1();
        }
        #[cfg(test)]
        lag_points_for_test_v1::hit_v1(&points, LagPointV1::Committed(index))?;
        if lag {
            previous = Some((current.clone(), current_identity.clone()));
        }
        current = next;
        current_identity = after;
        history.push(current.clone());
        newly_completed += 1;
        // W5 resume to R_i: stop after the first boundary at or past it.
        if ledger
            .as_ref()
            .is_some_and(|r| r.stop_at_usec.is_some_and(|stop| r.usec >= stop))
        {
            stopped_at_ledger = true;
        }
        // The next batch's collection, if one ran beside this update: its
        // failure is reported only if the run goes on to that batch.
        let next_collection_seconds = in_flight.take().map(|flight| {
            let (outcome, seconds) = flight.join_v1();
            next_collection_failure = outcome.err();
            seconds
        });
        let mut line = json!({"completed_iteration":index,"adam_step":current_identity.adam_step,
            "checkpoint":current.checkpoint,
            "scheduler_timing":{"schema":"phase1-scheduler-wall/v1",
                "scope":"newly_completed_iteration_excludes_initialization_and_completed_prefix_validation",
                "iteration_wall_seconds":iteration_started.elapsed().as_secs_f64(),
                "collection_execution_seconds":collection_execution_seconds,
                "final_slot_to_commit_seconds":final_slot_to_commit_seconds,
                "update_execution_seconds":update_execution_seconds,
                "collection_validation_seconds":collection_validation_seconds,
                "update_validation_seconds":update_validation_seconds,
                "cpu_utilization_claim":false}});
        if let Some(seconds) = next_collection_seconds {
            // Wall time of the next batch's collection beside this update.
            line["scheduler_timing"]["next_collection_execution_seconds"] = json!(seconds);
        }
        if let Some(member) =
            cpu_placement_v1::timing_member_v1(EXTERNAL_COLLECTOR_V1.get().is_some())
        {
            line["cpu_placement"] = member;
        }
        println!("{line}");
    }
    let complete = receipts.len() == config.iterations.len();
    let mut result = json!({"schema":SCHEMA,"complete":complete,"completed_iterations":receipts.len(),
        "planned_iterations":config.iterations.len(),"iterations":receipts,"source":current,
        "actual_identity":current_identity,"device":"cpu","gpu_ordinal":null,
        "loss_identity":config.loss_selection.loss_identity_v1(),"strength_claim":false});
    config.update_backend.record_run_execution_v1(&mut result);
    record_loss_selection_execution(config, &mut result);
    record_collection_execution(config, &mut result);
    if lag {
        // The source the next batch is played on: a continuation's carry.
        let (next_behaviour, _) = lagged_behaviour_v1(
            previous.as_ref(),
            carry.as_ref(),
            &current,
            &current_identity,
        );
        result["collection_policy_lag_next_behaviour_v1"] = value(&next_behaviour)?;
    }
    let final_path = root.join("completion.json");
    if complete {
        if final_path.exists() {
            check(
                read_json(&final_path, SMALL_CAP)? == result,
                "saved run completion differs",
            )?;
        } else {
            publish(root, "completion.json", &result)?;
        }
    } else {
        check(
            !final_path.exists(),
            "completion exists for an incomplete prefix",
        )?;
    }
    // Every next-batch collection was waited for at its iteration's end.
    drop(in_flight);
    drop(lock);
    Ok(result)
}

pub mod follow_v1;

/// Planned points in a lagged iteration, for the tests of CPU placement's
/// endpoints and cleanup (L1 partition delta §3.2): the helper's spawn, the
/// return of its collection, the update's start and the commit. A hook armed
/// for a run's output directory runs at each point. An error it returns is a
/// planned failure there; at `HelperSpawn` it stands for a failed spawn.
#[cfg(test)]
pub(crate) mod lag_points_for_test_v1 {
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, PoisonError};

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum LagPointV1 {
        /// Just before the helper that collects batch `index` is spawned.
        HelperSpawn(usize),
        /// On the helper, once batch `index`'s collection has returned.
        HelperCollected(usize),
        /// On the run thread, just before update `index` executes.
        UpdateStarting(usize),
        /// On the run thread, once iteration `index` is committed.
        Committed(usize),
    }

    pub(crate) type HookV1 = Arc<dyn Fn(LagPointV1) -> Result<(), String> + Send + Sync>;

    static HOOK: Mutex<Option<(PathBuf, HookV1)>> = Mutex::new(None);
    /// One armed hook at a time, across test threads.
    static ARMED: Mutex<()> = Mutex::new(());

    /// Runs `body` with `hook` armed for runs whose output is `root`.
    pub(crate) fn with_lag_points_v1<R>(
        root: &Path,
        hook: impl Fn(LagPointV1) -> Result<(), String> + Send + Sync + 'static,
        body: impl FnOnce() -> R,
    ) -> R {
        struct DisarmV1;
        impl Drop for DisarmV1 {
            fn drop(&mut self) {
                *HOOK.lock().unwrap_or_else(PoisonError::into_inner) = None;
            }
        }
        let _armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
        *HOOK.lock().unwrap_or_else(PoisonError::into_inner) =
            Some((root.to_path_buf(), Arc::new(hook)));
        let _disarm = DisarmV1;
        body()
    }

    /// The hook armed for `root`, if any.
    pub(crate) fn armed_v1(root: &Path) -> Option<HookV1> {
        HOOK.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .filter(|(armed, _)| armed == root)
            .map(|(_, hook)| Arc::clone(hook))
    }

    pub(crate) fn hit_v1(hook: &Option<HookV1>, point: LagPointV1) -> Result<(), String> {
        hook.as_ref().map_or(Ok(()), |hook| hook(point))
    }
}

#[cfg(test)]
use lag_points_for_test_v1::LagPointV1;

#[cfg(test)]
mod verified_pin_tests;

#[cfg(test)]
mod tests {
    use super::*;

    mod collection_policy_lag_tests;
    mod cpu_placement_tests;
    mod follow_tests;
    /// The final state of `portable_math_run_trains_one_state_on_every_system_and_worker_count`,
    /// the same on every system. Native236 and CI39598628050 observe this CPU
    /// regression state after the CR 117.3c/117.5 caster-priority correction.
    /// Paired inputs first differ at an off-turn Mystic trigger in iteration1;
    /// iteration0 and initialization match. Frozen experiment artifacts remain separate.
    const PORTABLE_PARALLEL_RUN_STATE_SHA256_V1: &str =
        "af94495eac0f2c8bd390173327afda86fd007cb81c69ac03cb2a945e80d29439";

    fn temporary_directory(label: &str) -> PathBuf {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory = std::env::temp_dir().join(format!(
            "native-expanded-{label}-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir(&directory).unwrap();
        directory
    }

    #[test]
    fn bounded_pinned_parse_and_reverification_reject_changed_bytes() {
        let root = temporary_directory("reverify");
        let trajectory = publish(&root, "trajectory.json", &json!({"episode":1})).unwrap();
        let ledger = publish(&root, "ledger.json", &json!({"entries":[]})).unwrap();
        let collection = publish(
            &root,
            "collection.json",
            &json!({"trajectories":[trajectory], "non_natural_ledger":ledger}),
        )
        .unwrap();
        assert!(read_pin_bounded(&trajectory, 1).is_err());
        assert_eq!(
            read_pin_bounded(&trajectory, ARTIFACT_CAP).unwrap(),
            json!({"episode":1})
        );
        reverify_validated_collection(&collection, std::slice::from_ref(&trajectory)).unwrap();
        fs::write(&trajectory.path, b"{\"episode\":2}").unwrap();
        assert!(read_pin_bounded(&trajectory, ARTIFACT_CAP).is_err());
        assert!(
            reverify_validated_collection(&collection, std::slice::from_ref(&trajectory)).is_err()
        );
        fs::write(&trajectory.path, b"{\"episode\":1}").unwrap();
        fs::write(&ledger.path, b"{\"entries\":[1]}").unwrap();
        assert!(
            reverify_validated_collection(&collection, std::slice::from_ref(&trajectory)).is_err()
        );
        fs::write(&ledger.path, b"{\"entries\":[]}").unwrap();
        fs::write(&collection.path, b"{\"trajectories\":[]}").unwrap();
        assert!(reverify_validated_collection(&collection, &[trajectory]).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_stage_is_preserved_and_final_receipt_can_publish() {
        let directory = temporary_directory("stage");
        for name in ["run.json", "complete.json", "completion.json"] {
            let orphan = directory.join(format!(".{name}.stage"));
            fs::write(&orphan, b"interrupted partial bytes").unwrap();
            let expected = json!({"complete":true,"name":name});
            let receipt = publish(&directory, name, &expected).unwrap();
            assert_eq!(read_pin(&receipt).unwrap(), expected);
            assert_eq!(fs::read(&orphan).unwrap(), b"interrupted partial bytes");
            assert!(publish(&directory, name, &json!({"replacement":true})).is_err());
            assert_eq!(read_pin(&receipt).unwrap(), expected);
        }
    }

    #[test]
    fn run_lock_is_exclusive_and_released_by_handle_lifetime() {
        let directory = temporary_directory("lock");
        let first = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(directory.join("run.lock"))
            .unwrap();
        first.try_lock().unwrap();
        let second = OpenOptions::new()
            .read(true)
            .write(true)
            .open(directory.join("run.lock"))
            .unwrap();
        assert!(second.try_lock().is_err());
        drop(first);
        second.try_lock().unwrap();
    }

    fn schedule() -> NativeExpandedTrainingRunV1 {
        let source: ExpandedModelSourceV1 = serde_json::from_value(json!({
            "play_import":{"path":std::env::temp_dir().join("input.json"),"sha256":"a".repeat(64)},
            "feature_transfer":{"expected_feature_contract_digest":FEATURE_CONTRACT_DIGEST_V3,
                "expected_feature_encoding_digest":FEATURE_ENCODING_DIGEST_V3},"checkpoint":null
        }))
        .unwrap();
        let list = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            crate::expanded_deck_training_v1::ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let registered = [list("Affinity"), list("Elves")];
        NativeExpandedTrainingRunV1 {
            schema: SCHEMA.into(),
            initial_source: source.clone(),
            opponents: vec![NamedExpandedOpponentV1 {
                id: "archive".into(),
                source,
            }],
            iterations: vec![ExpandedRunIterationV1 {
                episodes: vec![ScheduledExpandedEpisodeV1 {
                    episode: ExpandedEpisodeV1 {
                        id: "first".into(),
                        seed: 1,
                        starting_player: 0,
                        learner_seat: 0,
                        registered: registered.clone(),
                        selected: registered,
                        postboard: false,
                        max_physical_decisions: 4000,
                        max_policy_steps: 40000,
                        opponent: None,
                        opponent_kind: None,
                        opponent_search: None,
                        runtime_rules: None,
                        reset: None,
                        opening: None,
                        mulligan_modes: None,
                        london_keep_offset: None,
                        priority_windows: None,
                        priority_pass_offset: None,
                    },
                    opponent: ExpandedOpponentAssignmentV1::Fixed {
                        id: "archive".into(),
                    },
                }],
            }],
            record_format: Default::default(),
            record_envelope: Default::default(),
            verified_reads: Default::default(),
            learning_rate: 0.00001,
            value_coefficient: 0.5,
            update_backend: ExpandedUpdateBackendV1::Cpu,
            loss_selection: ExpandedLossSelectionV1::default(),
            update_backward_execution: UpdateBackwardExecutionV1::Sequential,
            collection_workers: 1,
            preparation_workers: 1,
            max_non_natural_episode_fraction: 0.0,
            max_prepared_tensor_mebibytes: DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            max_trajectory_batch_mebibytes:
                crate::expanded_deck_training_v1::DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            line_b: None,
            e_supported: None,
            soft_q: None,
            search_targets: None,
            ex1: None,
            record_process_cpu: false,
            chain_ledger: None,
            collection_policy_lag_v1: 0,
            collection_policy_lag_carry_v1: None,
            output_directory: std::env::temp_dir().join("native-expanded-validation-only"),
        }
    }

    #[test]
    fn collection_workers_preserve_serial_defaults_and_bind_parallel_resume() {
        let serial = schedule();
        let serial_value = value(&serial).unwrap();
        assert!(serial_value.get("collection_workers").is_none());
        let restored: NativeExpandedTrainingRunV1 =
            serde_json::from_value(serial_value.clone()).unwrap();
        assert_eq!(restored.collection_workers, 1);
        assert_eq!(value(&restored).unwrap(), serial_value);
        let mut execution = json!({"device":"cpu"});
        record_collection_execution(&serial, &mut execution);
        assert_eq!(execution, json!({"device":"cpu"}));

        let episodes = resolve_episodes(&serial, 0, &serial.initial_source, &[]).unwrap();
        let output = serial.output_directory.join("collect");
        let serial_command = value(&collection_command(
            &serial,
            0,
            &serial.initial_source,
            &episodes,
            output.clone(),
        ))
        .unwrap();
        assert_eq!(serial_command["mode"], "collect");

        let mut parallel = serial.clone();
        parallel.collection_workers = 4;
        parallel.validate_v1().unwrap();
        assert_ne!(identity(&serial).unwrap(), identity(&parallel).unwrap());
        let parallel_command = value(&collection_command(
            &parallel,
            0,
            &parallel.initial_source,
            &episodes,
            output,
        ))
        .unwrap();
        assert_eq!(parallel_command["mode"], "collect_parallel");
        assert_eq!(parallel_command["workers"], 4);
        assert_eq!(parallel_command["source"], serial_command["source"]);
        assert_eq!(parallel_command["episodes"], serial_command["episodes"]);
        record_collection_execution(&parallel, &mut execution);
        assert_eq!(
            execution["collection_backend"],
            "native-cpu-parallel-episodes-v1"
        );
        assert_eq!(execution["collection_workers_requested"], 4);
        parallel.collection_workers = 0;
        assert!(parallel.validate_v1().is_err());
        parallel.collection_workers = 1025;
        assert!(parallel.validate_v1().is_err());
    }

    /// An interrupted attempt's saved collection command matches the one a
    /// resume rebuilds, also for an f32 field without an exact decimal form
    /// (max_non_natural_episode_fraction 0.2, as D1 runs use). A direct
    /// `to_value` widens it to 0.20000000298023224 and once refused every
    /// such resume.
    #[test]
    fn saved_collection_command_matches_on_resume_with_f32_fields() {
        let mut config = schedule();
        config.max_non_natural_episode_fraction = 0.2;
        config.collection_workers = 4;
        let episodes = resolve_episodes(&config, 0, &config.initial_source, &[]).unwrap();
        let attempt =
            std::env::temp_dir().join(format!("rt1-saved-command-{}", std::process::id()));
        let _ = fs::remove_dir_all(&attempt);
        fs::create_dir_all(&attempt).unwrap();
        let command = collection_command(
            &config,
            0,
            &config.initial_source,
            &episodes,
            attempt.join("collect"),
        );
        publish(&attempt, "collect-command.json", &command).unwrap();
        let saved = attempt.join("collect-command.json");
        assert_ne!(
            read_json(&saved, SMALL_CAP).unwrap(),
            value(&command).unwrap(),
            "the direct form widens the f32"
        );
        // The resume's own check accepts it, and still refuses a changed command.
        check_saved_collect_command(&saved, &command).unwrap();
        let mut other = config.clone();
        other.max_non_natural_episode_fraction = 0.25;
        let changed = collection_command(
            &other,
            0,
            &config.initial_source,
            &episodes,
            attempt.join("collect"),
        );
        assert!(check_saved_collect_command(&saved, &changed).is_err());
        let _ = fs::remove_dir_all(&attempt);
    }

    #[test]
    fn preparation_workers_preserve_serial_wire_and_bind_parallel_resume() {
        let serial = schedule();
        let serial_value = value(&serial).unwrap();
        assert!(serial_value.get("preparation_workers").is_none());
        let restored: NativeExpandedTrainingRunV1 =
            serde_json::from_value(serial_value.clone()).unwrap();
        assert_eq!(restored.preparation_workers, 1);
        assert_eq!(value(&restored).unwrap(), serial_value);
        let trajectories = vec![PinnedFileV1 {
            path: serial.output_directory.join("trajectory.json"),
            sha256: "b".repeat(64),
        }];
        let output = serial.output_directory.join("update");
        let serial_command = value(&update_command(
            &serial,
            0,
            &serial.initial_source,
            trajectories.clone(),
            output.clone(),
        ))
        .unwrap();
        assert_eq!(serial_command["mode"], "update");
        let mut parallel = serial.clone();
        parallel.preparation_workers = 4;
        parallel.validate_v1().unwrap();
        assert_ne!(identity(&serial).unwrap(), identity(&parallel).unwrap());
        let mut parallel_command = value(&update_command(
            &parallel,
            0,
            &parallel.initial_source,
            trajectories,
            output,
        ))
        .unwrap();
        assert_eq!(parallel_command["mode"], "update_prepared");
        assert_eq!(
            parallel_command
                .as_object_mut()
                .unwrap()
                .remove("preparation_workers"),
            Some(json!(4))
        );
        parallel_command["mode"] = json!("update");
        assert_eq!(parallel_command, serial_command);
        for invalid in [0, 33, usize::MAX] {
            parallel.preparation_workers = invalid;
            assert!(parallel.validate_v1().is_err());
        }
    }

    #[test]
    fn max_prepared_tensor_mebibytes_preserves_wire_and_validates() {
        let plan = schedule();
        let wire = value(&plan).unwrap();
        assert!(wire.get("max_prepared_tensor_mebibytes").is_none());
        let decoded: NativeExpandedTrainingRunV1 = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded.max_prepared_tensor_mebibytes, 256);
        let mut raised = schedule();
        raised.preparation_workers = 4;
        raised.max_prepared_tensor_mebibytes = 1024;
        let wire = value(&raised).unwrap();
        assert_eq!(wire["max_prepared_tensor_mebibytes"], json!(1024));
        raised.validate_v1().unwrap();
        let mut serial = schedule();
        serial.max_prepared_tensor_mebibytes = 1024;
        assert!(serial
            .validate_v1()
            .unwrap_err()
            .contains("prepared updates only"));
        let mut out_of_range = schedule();
        out_of_range.preparation_workers = 4;
        out_of_range.max_prepared_tensor_mebibytes = 8192;
        assert!(out_of_range
            .validate_v1()
            .unwrap_err()
            .contains("64..=4096"));
        let mut manifest = json!({});
        record_collection_execution(&raised, &mut manifest);
        assert_eq!(manifest["max_prepared_tensor_mebibytes"], json!(1024));
        let mut default_manifest = json!({});
        record_collection_execution(&schedule(), &mut default_manifest);
        assert!(default_manifest
            .get("max_prepared_tensor_mebibytes")
            .is_none());
        match update_command(
            &raised,
            0,
            &raised.initial_source,
            Vec::new(),
            PathBuf::new(),
        ) {
            ExpandedTrainingCommandV1::UpdatePrepared {
                max_prepared_tensor_mebibytes,
                ..
            } => assert_eq!(max_prepared_tensor_mebibytes, 1024),
            _ => panic!("prepared run must issue a prepared update"),
        }
        let legacy = json!({"update_preparation": {"schema": "mtg-kernel-ordered-update-preparation/v1",
            "requested_workers": 4, "physical_group_jobs": 10, "started_workers": 4}});
        validate_preparation_execution(&legacy, 4, 256, 65_536, false).unwrap();
        assert!(
            validate_preparation_execution(&legacy, 4, 1024, 65_536, false)
                .unwrap_err()
                .contains("preparation bound differs")
        );
        let recorded = json!({"update_preparation": {"schema": "mtg-kernel-ordered-update-preparation/v1",
            "requested_workers": 4, "physical_group_jobs": 10, "started_workers": 4,
            "max_decoded_tensor_bytes": 1024u64 * 1024 * 1024}});
        validate_preparation_execution(&recorded, 4, 1024, 65_536, false).unwrap();
        assert!(validate_preparation_execution(&recorded, 4, 256, 65_536, false).is_err());
        // The recovered job count is bounded by the run's group bound, which
        // follows `max_trajectory_batch_mebibytes` (65,536 by default).
        let large = json!({"update_preparation": {"schema": "mtg-kernel-ordered-update-preparation/v1",
            "requested_workers": 4, "physical_group_jobs": 70_000, "started_workers": 4}});
        assert!(validate_preparation_execution(&large, 4, 256, 65_536, false).is_err());
        validate_preparation_execution(&large, 4, 256, 262_144, false).unwrap();
        let mut raised = schedule();
        raised.preparation_workers = 4;
        raised.max_trajectory_batch_mebibytes = 2048;
        assert_eq!(
            crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                raised.trajectory_batch_bytes_v1()
            ),
            262_144
        );
        assert_eq!(
            crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                schedule().trajectory_batch_bytes_v1()
            ),
            65_536
        );
    }

    /// `max_trajectory_batch_mebibytes`: absent is 512 and never serialized,
    /// so an existing config keeps its wire bytes and identity; an explicit
    /// 512 shares those bytes; 1..=4096 is admitted on prepared runs; zero,
    /// anything above 4096 and a serial run are refused; a raised bound is
    /// recorded in run.json and reaches the prepared update command.
    #[test]
    fn max_trajectory_batch_mebibytes_preserves_wire_and_validates() {
        let plan = schedule();
        let wire = value(&plan).unwrap();
        assert!(wire.get("max_trajectory_batch_mebibytes").is_none());
        let decoded: NativeExpandedTrainingRunV1 = serde_json::from_value(wire).unwrap();
        assert_eq!(decoded.max_trajectory_batch_mebibytes, 512);
        assert_eq!(decoded.trajectory_batch_bytes_v1(), ARTIFACT_CAP);
        let mut explicit = schedule();
        explicit.max_trajectory_batch_mebibytes = 512;
        assert_eq!(identity(&explicit).unwrap(), identity(&plan).unwrap());
        assert_eq!(
            serde_json::to_vec(&explicit).unwrap(),
            serde_json::to_vec(&plan).unwrap()
        );
        let prepared = |mebibytes| {
            let mut config = schedule();
            config.preparation_workers = 4;
            config.max_trajectory_batch_mebibytes = mebibytes;
            config
        };
        for admitted in [1, 511, 513, 2048, 4096] {
            prepared(admitted).validate_v1().unwrap();
        }
        for refused in [0, 4097, usize::MAX] {
            assert_eq!(
                prepared(refused).validate_v1().unwrap_err(),
                "max_trajectory_batch_mebibytes must be in 1..=4096"
            );
        }
        let raised = prepared(2048);
        assert_eq!(raised.trajectory_batch_bytes_v1(), 2048 << 20);
        let wire = value(&raised).unwrap();
        assert_eq!(wire["max_trajectory_batch_mebibytes"], json!(2048));
        assert_ne!(
            identity(&raised).unwrap(),
            identity(&prepared(512)).unwrap()
        );
        let mut serial = schedule();
        serial.max_trajectory_batch_mebibytes = 2048;
        assert!(serial
            .validate_v1()
            .unwrap_err()
            .contains("max_trajectory_batch_mebibytes applies to prepared updates only"));
        let mut manifest = json!({});
        record_collection_execution(&raised, &mut manifest);
        assert_eq!(manifest["max_trajectory_batch_mebibytes"], json!(2048));
        let mut default_manifest = json!({});
        record_collection_execution(&schedule(), &mut default_manifest);
        assert!(default_manifest
            .get("max_trajectory_batch_mebibytes")
            .is_none());
        let default_prepared = prepared(512);
        for (config, expected) in [(&raised, 2048), (&default_prepared, 512)] {
            let command = update_command(
                config,
                0,
                &config.initial_source,
                Vec::new(),
                PathBuf::new(),
            );
            let wire = value(&command).unwrap();
            assert_eq!(
                wire.get("max_trajectory_batch_mebibytes").is_some(),
                expected != 512
            );
            match command {
                ExpandedTrainingCommandV1::UpdatePrepared {
                    max_trajectory_batch_mebibytes,
                    ..
                } => assert_eq!(max_trajectory_batch_mebibytes, expected),
                _ => panic!("prepared run must issue a prepared update"),
            }
        }
    }

    /// The default record format (`auto`, an absent field) keeps the config's
    /// wire bytes and identity: it is never serialized. An explicit `"v1"` or
    /// `"v2"` is serialized and is a different config.
    #[test]
    fn record_format_default_preserves_the_config_wire_and_identity() {
        use crate::expanded_deck_training_v1::CheckpointRecordFormatV1 as Format;
        let default = schedule();
        assert!(default.record_format.is_auto());
        let default_value = value(&default).unwrap();
        assert!(default_value.get("record_format").is_none());
        let restored: NativeExpandedTrainingRunV1 =
            serde_json::from_value(default_value.clone()).unwrap();
        assert!(restored.record_format.is_auto());
        assert_eq!(value(&restored).unwrap(), default_value);
        assert_eq!(identity(&restored).unwrap(), identity(&default).unwrap());
        for (format, name) in [(Format::V1, "v1"), (Format::V2, "v2")] {
            let mut explicit = default.clone();
            explicit.record_format = format;
            let explicit_value = value(&explicit).unwrap();
            assert_eq!(explicit_value["record_format"], name);
            assert_ne!(identity(&explicit).unwrap(), identity(&default).unwrap());
            // Without the member it is the default's bytes again.
            let mut stripped = explicit_value.clone();
            stripped.as_object_mut().unwrap().remove("record_format");
            assert_eq!(stripped, default_value);
            let back: NativeExpandedTrainingRunV1 = serde_json::from_value(explicit_value).unwrap();
            assert_eq!(back.record_format, format);
        }
    }

    #[test]
    fn record_envelope_default_preserves_the_config_wire_and_validates() {
        use crate::expanded_deck_training_v1::RecordEnvelopeV1 as Envelope;
        let default = schedule();
        assert!(default.record_envelope.is_none());
        let default_value = value(&default).unwrap();
        assert!(default_value.get("record_envelope").is_none());
        let mut explicit = default.clone();
        explicit.record_envelope = Envelope::Zstd1;
        let explicit_value = value(&explicit).unwrap();
        assert_eq!(explicit_value["record_envelope"], "zstd1");
        assert_ne!(identity(&explicit).unwrap(), identity(&default).unwrap());
        let mut stripped = explicit_value.clone();
        stripped.as_object_mut().unwrap().remove("record_envelope");
        assert_eq!(stripped, default_value);
        // Serial collection or a serial update keeps plain records.
        let mut parallel = parallel_two_iteration_config_v1("envelope-validation");
        parallel.record_envelope = Envelope::Zstd1;
        parallel.validate_v1().unwrap();
        for (collection, preparation) in [(1, 2), (2, 1)] {
            let mut serial = parallel.clone();
            serial.collection_workers = collection;
            serial.preparation_workers = preparation;
            assert!(serial
                .validate_v1()
                .unwrap_err()
                .contains("record_envelope requires parallel collection"));
        }
    }

    #[test]
    fn verified_reads_default_preserves_the_config_wire() {
        let default = schedule();
        assert!(default.verified_reads.is_reread());
        let default_value = value(&default).unwrap();
        assert!(default_value.get("verified_reads").is_none());
        let mut explicit = default.clone();
        explicit.verified_reads = VerifiedReadsV1::Resident;
        let explicit_value = value(&explicit).unwrap();
        assert_eq!(explicit_value["verified_reads"], "resident");
        assert_ne!(identity(&explicit).unwrap(), identity(&default).unwrap());
        let mut stripped = explicit_value.clone();
        stripped.as_object_mut().unwrap().remove("verified_reads");
        assert_eq!(stripped, default_value);
        let mut reread = explicit_value.clone();
        reread["verified_reads"] = json!("reread");
        let parsed: NativeExpandedTrainingRunV1 = serde_json::from_value(reread).unwrap();
        assert_eq!(value(&parsed).unwrap(), default_value);
        let mut unknown = explicit_value;
        unknown["verified_reads"] = json!("trusted");
        assert!(serde_json::from_value::<NativeExpandedTrainingRunV1>(unknown).is_err());
    }

    const RESIDENT_READS_CHILD_ENV_V1: &str = "MTG_KERNEL_RESIDENT_READS_CHILD_V1";

    /// Resident reads change memory traffic and nothing else. The mode is a
    /// process switch that only turns on, so the comparison runs in a child
    /// process (`resident_reads_child_v1`), never beside other tests.
    #[test]
    fn resident_reads_run_keeps_every_state_and_byte() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "native_expanded_training_run_v1::tests::resident_reads_child_v1",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(RESIDENT_READS_CHILD_ENV_V1, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "child failed:\n{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The child of `resident_reads_run_keeps_every_state_and_byte`: a plain
    /// parallel run, then the same run with resident reads (partial, resumed,
    /// then revalidated as complete) in the same process. Every iteration
    /// reaches the same states and update records, every trajectory holds the
    /// same decisions (iteration 0's the same bytes), every checkpoint the same
    /// tensors. Skipped unless the parent set its environment variable.
    #[test]
    #[ignore = "run by resident_reads_run_keeps_every_state_and_byte in a child process"]
    fn resident_reads_child_v1() {
        use crate::expanded_deck_training_v1::checkpoint_container_v1::parse_checkpoint_v1;
        if std::env::var(RESIDENT_READS_CHILD_ENV_V1).as_deref() != Ok("1") {
            return;
        }
        let plain = parallel_two_iteration_config_v1("resident");
        let mut resident = plain.clone();
        resident.verified_reads = VerifiedReadsV1::Resident;
        resident.output_directory = plain.output_directory.with_file_name("run-resident");
        let _ = fs::remove_dir_all(&plain.output_directory);
        let _ = fs::remove_dir_all(&resident.output_directory);
        let plain_result = run_native_expanded_training_v1(&plain, None).unwrap();
        assert!(!verified_bytes_cache_v1::global_v1().resident_v1());
        // A refused invocation leaves the process's read mode alone.
        assert!(run_native_expanded_training_v1(&resident, Some(0)).is_err());
        assert!(!verified_bytes_cache_v1::global_v1().resident_v1());
        // A masked run whose frozen-digest read cannot succeed (its checkpoint
        // does not exist). Admitted in a process without resident reads, it
        // reaches that read, whose error comes before the iteration limit's.
        let mut masked = plain.clone();
        masked.line_b = Some(crate::expanded_deck_training_v1::LineBUpdateOptionsV1 {
            optimizer_mask: crate::expanded_deck_training_v1::OptimizerMaskV1::LineBHeadOnlyV1,
            teacher: None,
        });
        masked.record_envelope = Default::default();
        masked.training_math = Default::default();
        masked.initial_source.checkpoint = Some(PinnedFileV1 {
            path: plain
                .output_directory
                .with_file_name("no-such-checkpoint.json"),
            sha256: "0".repeat(64),
        });
        masked.output_directory = plain.output_directory.with_file_name("run-masked");
        let unread = run_native_expanded_training_v1(&masked, Some(0)).unwrap_err();
        assert!(
            !unread.contains("iteration limit") && !unread.contains("needs its own process"),
            "{unread}"
        );
        assert!(!verified_bytes_cache_v1::global_v1().resident_v1());
        let partial = run_native_expanded_training_v1(&resident, Some(1)).unwrap();
        assert!(verified_bytes_cache_v1::global_v1().resident_v1());
        assert_eq!(partial["complete"], false);
        let resident_result = run_native_expanded_training_v1(&resident, None).unwrap();
        // The process now reads resident: a run without it is refused, not
        // run resident under a config that says otherwise.
        let refused = run_native_expanded_training_v1(&plain, None).unwrap_err();
        assert!(refused.contains("needs its own process"), "{refused}");
        // The masked run is refused before its frozen-digest read, which
        // would fail with another error if it were attempted first.
        let refused = run_native_expanded_training_v1(&masked, None).unwrap_err();
        assert!(refused.contains("needs its own process"), "{refused}");
        assert_eq!(resident_result["complete"], true);
        for field in ["state_sha256", "adam_step"] {
            assert_eq!(
                resident_result["actual_identity"][field], plain_result["actual_identity"][field],
                "{field}"
            );
        }
        for index in 0..2 {
            let plain_receipt = iteration_receipt_v1(&plain_result, index);
            let resident_receipt = iteration_receipt_v1(&resident_result, index);
            // Every identity field but the checkpoint file's digest: the
            // checkpoint names its run's own trajectory paths.
            let identity = |receipt: &Value| {
                let mut identity = receipt["output_identity"].clone();
                identity
                    .as_object_mut()
                    .unwrap()
                    .remove("checkpoint_sha256");
                identity
            };
            assert_eq!(identity(&resident_receipt), identity(&plain_receipt));
            let plain_update = read_pin(&parse_pin(&plain_receipt, "update").unwrap()).unwrap();
            let resident_update =
                read_pin(&parse_pin(&resident_receipt, "update").unwrap()).unwrap();
            for field in [
                "after_state_sha256",
                "before_state_sha256",
                "adam_step",
                "loss",
            ] {
                assert_eq!(resident_update[field], plain_update[field], "{field}");
            }
            let trajectories = |receipt: &Value| -> Vec<PinnedFileV1> {
                let collection = read_pin(&parse_pin(receipt, "collection").unwrap()).unwrap();
                serde_json::from_value(collection["trajectories"].clone()).unwrap()
            };
            let (plain_pins, resident_pins) = (
                trajectories(&plain_receipt),
                trajectories(&resident_receipt),
            );
            assert_eq!(plain_pins.len(), resident_pins.len());
            for (plain_pin, resident_pin) in plain_pins.iter().zip(&resident_pins) {
                let plain_file = fs::read(&plain_pin.path).unwrap();
                let resident_file = fs::read(&resident_pin.path).unwrap();
                assert_eq!(digest(&resident_file), resident_pin.sha256);
                if index == 0 {
                    assert!(resident_file == plain_file, "iteration 0 trajectory bytes");
                } else {
                    // Later trajectories name the run's own checkpoint path.
                    let plain_document: Value = serde_json::from_slice(&plain_file).unwrap();
                    let resident_document: Value = serde_json::from_slice(&resident_file).unwrap();
                    assert_eq!(
                        resident_document["decisions"], plain_document["decisions"],
                        "iteration {index} trajectory decisions"
                    );
                }
            }
            let checkpoint = |update: &Value| {
                let pin = parse_pin(update, "checkpoint").unwrap();
                let file = fs::read(&pin.path).unwrap();
                assert_eq!(digest(&file), pin.sha256);
                serde_json::to_value(parse_checkpoint_v1(&file).unwrap()).unwrap()
            };
            let (plain_checkpoint, resident_checkpoint) =
                (checkpoint(&plain_update), checkpoint(&resident_update));
            for field in [
                "state_sha256",
                "adam_step",
                "parameters",
                "first_moments",
                "second_moments",
            ] {
                assert!(
                    resident_checkpoint[field] == plain_checkpoint[field],
                    "iteration {index} checkpoint {field}"
                );
            }
        }
        // A completed resident run revalidates as complete.
        let again = run_native_expanded_training_v1(&resident, None).unwrap();
        assert_eq!(again, resident_result);
        fs::remove_dir_all(&plain.output_directory).unwrap();
        fs::remove_dir_all(&resident.output_directory).unwrap();
    }

    /// The envelope changes the bytes on disk and nothing else: every
    /// iteration reaches the plain run's state, the sealed run resumes and
    /// validates its sealed files, iteration 0's trajectories open to the
    /// plain run's bytes exactly, and every checkpoint opens to the same
    /// train state.
    #[test]
    fn record_envelope_run_keeps_every_state_and_seals_every_record() {
        use crate::expanded_deck_training_v1::checkpoint_container_v1::parse_checkpoint_v1;
        use crate::expanded_deck_training_v1::record_envelope_v1::{is_sealed_v1, open_v1};
        use crate::expanded_deck_training_v1::RecordEnvelopeV1 as Envelope;
        let plain = parallel_two_iteration_config_v1("envelope");
        let mut sealed = plain.clone();
        sealed.record_envelope = Envelope::Zstd1;
        sealed.output_directory = plain.output_directory.with_file_name("run-sealed");
        let _ = fs::remove_dir_all(&plain.output_directory);
        let _ = fs::remove_dir_all(&sealed.output_directory);
        let plain_result = run_native_expanded_training_v1(&plain, None).unwrap();
        let partial = run_native_expanded_training_v1(&sealed, Some(1)).unwrap();
        assert_eq!(partial["complete"], false);
        let sealed_result = run_native_expanded_training_v1(&sealed, None).unwrap();
        assert_eq!(sealed_result["complete"], true);
        for field in ["state_sha256", "adam_step"] {
            assert_eq!(
                sealed_result["actual_identity"][field], plain_result["actual_identity"][field],
                "{field}"
            );
        }
        let mut plain_bytes = 0usize;
        let mut sealed_bytes = 0usize;
        for index in 0..2 {
            let plain_receipt = iteration_receipt_v1(&plain_result, index);
            let sealed_receipt = iteration_receipt_v1(&sealed_result, index);
            for field in ["state_sha256", "adam_step"] {
                assert_eq!(
                    sealed_receipt["output_identity"][field],
                    plain_receipt["output_identity"][field],
                    "{field}"
                );
            }
            let plain_update = read_pin(&parse_pin(&plain_receipt, "update").unwrap()).unwrap();
            let sealed_update = read_pin(&parse_pin(&sealed_receipt, "update").unwrap()).unwrap();
            for field in [
                "after_state_sha256",
                "before_state_sha256",
                "adam_step",
                "loss",
            ] {
                assert_eq!(sealed_update[field], plain_update[field], "{field}");
            }
            let trajectories = |receipt: &Value| -> Vec<PinnedFileV1> {
                let collection = read_pin(&parse_pin(receipt, "collection").unwrap()).unwrap();
                serde_json::from_value(collection["trajectories"].clone()).unwrap()
            };
            for (plain_pin, sealed_pin) in trajectories(&plain_receipt)
                .iter()
                .zip(&trajectories(&sealed_receipt))
            {
                let plain_file = fs::read(&plain_pin.path).unwrap();
                let sealed_file = fs::read(&sealed_pin.path).unwrap();
                assert!(!is_sealed_v1(&plain_file) && is_sealed_v1(&sealed_file));
                let opened = open_v1(&sealed_file, ARTIFACT_CAP).unwrap();
                if index == 0 {
                    assert!(opened.as_ref() == plain_file.as_slice());
                } else {
                    // Later trajectories name the run's own checkpoint path.
                    let plain_document: Value = serde_json::from_slice(&plain_file).unwrap();
                    let sealed_document: Value = serde_json::from_slice(&opened).unwrap();
                    assert_eq!(
                        sealed_document["decisions"], plain_document["decisions"],
                        "iteration {index} trajectory decisions"
                    );
                }
                plain_bytes += plain_file.len();
                sealed_bytes += sealed_file.len();
            }
            let checkpoint = |update: &Value| {
                let pin = parse_pin(update, "checkpoint").unwrap();
                let file = fs::read(&pin.path).unwrap();
                let saved = serde_json::to_value(parse_checkpoint_v1(&file).unwrap()).unwrap();
                (file, saved)
            };
            let (plain_file, plain_checkpoint) = checkpoint(&plain_update);
            let (sealed_file, sealed_checkpoint) = checkpoint(&sealed_update);
            assert!(!is_sealed_v1(&plain_file) && is_sealed_v1(&sealed_file));
            for field in [
                "state_sha256",
                "adam_step",
                "parameters",
                "first_moments",
                "second_moments",
            ] {
                assert!(
                    sealed_checkpoint[field] == plain_checkpoint[field],
                    "iteration {index} checkpoint {field}"
                );
            }
            plain_bytes += plain_file.len();
            sealed_bytes += sealed_file.len();
        }
        assert!(
            sealed_bytes * 2 < plain_bytes,
            "sealed {sealed_bytes} bytes against plain {plain_bytes}"
        );
        // A completed sealed run revalidates every sealed file on resume.
        let again = run_native_expanded_training_v1(&sealed, None).unwrap();
        assert_eq!(again, sealed_result);
        fs::remove_dir_all(&plain.output_directory).unwrap();
        fs::remove_dir_all(&sealed.output_directory).unwrap();
    }

    #[test]
    fn max_non_natural_episode_fraction_preserves_serial_wire_and_validates_range() {
        let serial = schedule();
        let serial_value = value(&serial).unwrap();
        assert!(serial_value
            .get("max_non_natural_episode_fraction")
            .is_none());
        let restored: NativeExpandedTrainingRunV1 =
            serde_json::from_value(serial_value.clone()).unwrap();
        assert_eq!(restored.max_non_natural_episode_fraction, 0.0);
        assert_eq!(value(&restored).unwrap(), serial_value);

        let mut tolerant = serial.clone();
        tolerant.max_non_natural_episode_fraction = 0.2;
        tolerant.validate_v1().unwrap();
        assert_ne!(identity(&serial).unwrap(), identity(&tolerant).unwrap());
        let tolerant_value = value(&tolerant).unwrap();
        assert_eq!(
            tolerant_value["max_non_natural_episode_fraction"],
            json!(0.2f32)
        );

        for invalid in [
            -0.1f32,
            1.0,
            1.5,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
        ] {
            tolerant.max_non_natural_episode_fraction = invalid;
            assert!(tolerant.validate_v1().is_err(), "must reject {invalid}");
        }

        let episodes = resolve_episodes(&serial, 0, &serial.initial_source, &[]).unwrap();
        tolerant.max_non_natural_episode_fraction = 0.2;
        let command = value(&collection_command(
            &tolerant,
            0,
            &tolerant.initial_source,
            &episodes,
            tolerant.output_directory.join("collect"),
        ))
        .unwrap();
        assert_eq!(command["max_non_natural_episode_fraction"], json!(0.2f32));
    }

    #[test]
    fn collection_non_natural_ledger_pin_extracts_or_omits_the_ledger_reference() {
        let directory = temporary_directory("ledger-pin");
        let write = |name: &str, document: &Value| -> PinnedFileV1 {
            let bytes = serde_json::to_vec(document).unwrap();
            let path = directory.join(name);
            fs::write(&path, &bytes).unwrap();
            PinnedFileV1 {
                path,
                sha256: digest(&bytes),
            }
        };
        let without = write(
            "collection-without.json",
            &json!({"complete": true, "trajectories": []}),
        );
        assert_eq!(collection_non_natural_ledger_pin(&without).unwrap(), None);

        let with_null = write(
            "collection-null.json",
            &json!({"complete": true, "non_natural_ledger": null}),
        );
        assert_eq!(collection_non_natural_ledger_pin(&with_null).unwrap(), None);

        let ledger_pin = PinnedFileV1 {
            path: directory.join("non-natural.json"),
            sha256: "c".repeat(64),
        };
        let with_ledger = write(
            "collection-with.json",
            &json!({"complete": true, "non_natural_ledger": value(&ledger_pin).unwrap()}),
        );
        assert_eq!(
            collection_non_natural_ledger_pin(&with_ledger).unwrap(),
            Some(ledger_pin)
        );
    }

    #[test]
    fn collection_schedule_check_admits_a_ledgered_retry_seed_and_nothing_else() {
        let directory = temporary_directory("ledgered-schedule");
        let write = |name: &str, document: &Value| -> PinnedFileV1 {
            let bytes = serde_json::to_vec(document).unwrap();
            let path = directory.join(name);
            fs::write(&path, &bytes).unwrap();
            PinnedFileV1 {
                path,
                sha256: digest(&bytes),
            }
        };
        let plan = schedule();
        let episode = plan.iterations[0].episodes[0].episode.clone();
        let retry_seed =
            crate::expanded_deck_training_v1::derived_retry_seed_v1(&episode.id, episode.seed, 1);
        let mut retried = episode.clone();
        retried.seed = retry_seed;
        let scheduled_trajectory = write(
            "scheduled.json",
            &json!({"episode": value(&episode).unwrap()}),
        );
        let retried_trajectory = write(
            "retried.json",
            &json!({"episode": value(&retried).unwrap()}),
        );
        let ledger = write(
            "non-natural.json",
            &json!({"schema": "mtg-kernel-non-natural-collection-ledger/v1", "entries": [{
                "slot": 0, "attempt": 1, "episode_id": episode.id.clone(), "seed": episode.seed,
                "decks": [episode.selected[0].label.clone(), episode.selected[1].label.clone()],
                "starting_player": episode.starting_player,
                "terminal_classification": "halted",
                "terminal_reason": "engine_halted:test", "error_text": "test", "step": 7}]}),
        );
        let empty_ledger = write(
            "empty-ledger.json",
            &json!({"schema": "mtg-kernel-non-natural-collection-ledger/v1", "entries": []}),
        );
        let collection = |trajectory: &PinnedFileV1, ledger: Option<&PinnedFileV1>| {
            let mut document = json!({"trajectories": [value(trajectory).unwrap()]});
            if let Some(ledger) = ledger {
                document["non_natural_ledger"] = value(ledger).unwrap();
            }
            document
        };
        let episodes = vec![episode.clone()];

        // Today's behavior, byte for byte: no ledger, the scheduled seed passes
        // and any other seed is rejected.
        validate_collection_episodes(&collection(&scheduled_trajectory, None), &episodes).unwrap();
        assert_eq!(
            validate_collection_episodes(&collection(&retried_trajectory, None), &episodes)
                .unwrap_err(),
            "collection episode assignment differs"
        );
        // An empty ledger (every tolerant iteration writes one) changes nothing.
        validate_collection_episodes(
            &collection(&scheduled_trajectory, Some(&empty_ledger)),
            &episodes,
        )
        .unwrap();
        assert_eq!(
            validate_collection_episodes(
                &collection(&retried_trajectory, Some(&empty_ledger)),
                &episodes
            )
            .unwrap_err(),
            "collection episode assignment differs"
        );
        // One ledgered failure: only the re-derived retry seed is admitted for
        // that slot; the scheduled seed is now the wrong one.
        validate_collection_episodes(&collection(&retried_trajectory, Some(&ledger)), &episodes)
            .unwrap();
        assert_eq!(
            validate_collection_episodes(
                &collection(&scheduled_trajectory, Some(&ledger)),
                &episodes
            )
            .unwrap_err(),
            "collection episode assignment differs"
        );
    }

    #[test]
    fn collection_learner_sampler_must_match_the_run_config() {
        let directory = temporary_directory("learner-sampler-binding");
        let write = |name: &str, document: &Value| -> PinnedFileV1 {
            let bytes = serde_json::to_vec(document).unwrap();
            let path = directory.join(name);
            fs::write(&path, &bytes).unwrap();
            PinnedFileV1 {
                path,
                sha256: digest(&bytes),
            }
        };
        let episode = schedule().iterations[0].episodes[0].episode.clone();
        let identity = CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1
            .identity_v1()
            .unwrap();
        let legacy = write("legacy.json", &json!({"episode": value(&episode).unwrap()}));
        let unclamped = write(
            "unclamped.json",
            &json!({"episode": value(&episode).unwrap(), "learner_sampler": identity}),
        );
        let collection =
            |trajectory: &PinnedFileV1| json!({"trajectories": [value(trajectory).unwrap()]});
        let episodes = vec![episode];
        validate_collection_episodes_with_sampler_v1(
            &collection(&legacy),
            &episodes,
            None,
            TrainingMathV1::PlatformLibm,
            None,
        )
        .unwrap();
        validate_collection_episodes_with_sampler_v1(
            &collection(&unclamped),
            &episodes,
            Some(identity),
            TrainingMathV1::PlatformLibm,
            None,
        )
        .unwrap();
        for (trajectory, expected) in [(&legacy, Some(identity)), (&unclamped, None)] {
            assert_eq!(
                validate_collection_episodes_with_sampler_v1(
                    &collection(trajectory),
                    &episodes,
                    expected,
                    TrainingMathV1::PlatformLibm,
                    None,
                )
                .unwrap_err(),
                "collection learner sampler differs from the run config"
            );
        }
    }

    /// The run's no-state-digest contract member binds every trajectory: an
    /// unconverted run admits only its absence, and an explicit `null`, which
    /// the typed trajectory reader refuses, is not absence here either.
    #[test]
    fn collection_trajectory_contract_member_must_match_the_run() {
        let directory = temporary_directory("input-contract-binding");
        let write = |name: &str, document: &Value| -> PinnedFileV1 {
            let bytes = serde_json::to_vec(document).unwrap();
            let path = directory.join(name);
            fs::write(&path, &bytes).unwrap();
            PinnedFileV1 {
                path,
                sha256: digest(&bytes),
            }
        };
        let episode = schedule().iterations[0].episodes[0].episode.clone();
        let record = json!({"contract": "no-state-digest-v1", "state_digest_columns": [123, 219],
            "conversion": {"path": "conversion.json", "sha256": "c".repeat(64)}});
        let absent = write("absent.json", &json!({"episode": value(&episode).unwrap()}));
        let null = write(
            "null.json",
            &json!({"episode": value(&episode).unwrap(), "input_contract": null}),
        );
        let converted = write(
            "converted.json",
            &json!({"episode": value(&episode).unwrap(), "input_contract": record}),
        );
        let collection =
            |trajectory: &PinnedFileV1| json!({"trajectories": [value(trajectory).unwrap()]});
        let episodes = vec![episode];
        let validate = |trajectory: &PinnedFileV1, expected: Option<&Value>| {
            validate_collection_episodes_with_sampler_v1(
                &collection(trajectory),
                &episodes,
                None,
                TrainingMathV1::PlatformLibm,
                expected,
            )
        };
        validate(&absent, None).unwrap();
        validate(&converted, Some(&record)).unwrap();
        for (trajectory, expected) in [
            (&null, None),
            (&null, Some(&record)),
            (&converted, None),
            (&absent, Some(&record)),
        ] {
            assert_eq!(
                validate(trajectory, expected).unwrap_err(),
                "collection trajectory no-state-digest contract differs from the run's"
            );
        }
    }

    #[test]
    fn recovered_update_must_match_actual_preparation_mode() {
        let serial = json!({});
        validate_preparation_execution(&serial, 1, 256, 65_536, false).unwrap();
        assert!(validate_preparation_execution(&serial, 4, 256, 65_536, false).is_err());
        let prepared = json!({"update_preparation":{
            "schema":"mtg-kernel-ordered-update-preparation/v1",
            "requested_workers":4,"started_workers":3,"physical_group_jobs":3}});
        validate_preparation_execution(&prepared, 4, 256, 65_536, false).unwrap();
        assert!(validate_preparation_execution(&prepared, 1, 256, 65_536, false).is_err());
        assert!(validate_preparation_execution(&prepared, 2, 256, 65_536, false).is_err());
        for (field, bad) in [
            ("schema", json!("unknown")),
            ("started_workers", json!(4)),
            ("physical_group_jobs", json!(0)),
            ("physical_group_jobs", json!(65_537)),
        ] {
            let mut changed = prepared.clone();
            changed["update_preparation"][field] = bad;
            assert!(validate_preparation_execution(&changed, 4, 256, 65_536, false).is_err());
        }
        // Staged preparation (persistent workers) is today's recipe only: a
        // lagged update is prepared in order, as the signed lag line's
        // validator required (769c212cc7 `:1504`; review round 1, finding 2).
        validate_preparation_execution(&prepared, 4, 256, 65_536, true).unwrap();
        let mut staged = prepared.clone();
        staged["update_preparation"]["schema"] = json!("mtg-kernel-staged-update-preparation/v1");
        validate_preparation_execution(&staged, 4, 256, 65_536, false).unwrap();
        assert_eq!(
            validate_preparation_execution(&staged, 4, 256, 65_536, true).unwrap_err(),
            "recovered update preparation differs from run configuration"
        );
    }

    #[test]
    fn update_backend_is_explicit_in_run_identity_and_legacy_cpu_is_unchanged() {
        let cpu = schedule();
        let cpu_value = value(&cpu).unwrap();
        assert!(cpu_value.get("update_backend").is_none());
        let restored: NativeExpandedTrainingRunV1 = serde_json::from_value(cpu_value).unwrap();
        assert_eq!(restored.update_backend, ExpandedUpdateBackendV1::Cpu);
        let mut cuda = cpu.clone();
        cuda.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 };
        cuda.validate_v1().unwrap();
        assert_ne!(identity(&cpu).unwrap(), identity(&cuda).unwrap());
        let mut another_device = cuda.clone();
        another_device.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 2 };
        assert_ne!(identity(&cuda).unwrap(), identity(&another_device).unwrap());
        let mut execution = json!({"device":"cpu", "gpu_ordinal":null});
        cpu.update_backend.record_run_execution_v1(&mut execution);
        assert_eq!(execution, json!({"device":"cpu", "gpu_ordinal":null}));
        cuda.update_backend.record_run_execution_v1(&mut execution);
        assert_eq!(execution["device"], "cpu-collection-cuda-update");
        assert_eq!(execution["collection_backend"], "native-cpu-sequential");
        assert_eq!(execution["update_backend"]["device_ordinal"], 1);
        assert_eq!(execution["gpu_ordinal"], 1);
    }

    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
    #[test]
    fn unavailable_cuda_run_rejects_before_artifacts_or_collection() {
        let mut config = schedule();
        config.output_directory =
            std::env::temp_dir().join(format!("native-expanded-no-cuda-{}", std::process::id()));
        assert!(!config.output_directory.exists());
        config.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 1 };
        let error = run_native_expanded_training_v1(&config, None).unwrap_err();
        assert!(
            error.contains("CUDA update backend was not compiled"),
            "{error}"
        );
        assert!(!config.output_directory.exists());
    }

    #[test]
    fn schedule_rejects_missing_future_and_competing_opponent_sources() {
        let config = schedule();
        config.validate_v1().unwrap();
        let mut missing = config.clone();
        missing.iterations[0].episodes[0].opponent = ExpandedOpponentAssignmentV1::Fixed {
            id: "missing".into(),
        };
        assert!(missing
            .validate_v1()
            .unwrap_err()
            .contains("absent from roster"));
        let mut future = config.clone();
        future.iterations[0].episodes[0].opponent =
            ExpandedOpponentAssignmentV1::CompletedIteration { index: 0 };
        assert!(future
            .validate_v1()
            .unwrap_err()
            .contains("future iteration"));
        let mut conflicting = config.clone();
        conflicting.iterations[0].episodes[0].episode.opponent =
            Some(config.initial_source.clone());
        assert!(conflicting
            .validate_v1()
            .unwrap_err()
            .contains("schedule owns opponent"));
    }

    #[test]
    fn historical_assignment_resolves_the_declared_completed_checkpoint() {
        let mut config = schedule();
        let mut iteration = config.iterations[0].clone();
        iteration.episodes[0].episode.id = "second".into();
        iteration.episodes[0].opponent =
            ExpandedOpponentAssignmentV1::CompletedIteration { index: 0 };
        config.iterations.push(iteration);
        config.validate_v1().unwrap();
        let mut previous = config.initial_source.clone();
        previous.checkpoint = Some(PinnedFileV1 {
            path: std::env::temp_dir().join("previous.json"),
            sha256: "b".repeat(64),
        });
        let mut current = previous.clone();
        current.checkpoint.as_mut().unwrap().sha256 = "c".repeat(64);
        let episodes = resolve_episodes(&config, 1, &current, &[previous.clone()]).unwrap();
        assert_eq!(
            value(episodes[0].opponent.as_ref().unwrap()).unwrap(),
            value(&previous).unwrap()
        );
        assert_ne!(
            value(episodes[0].opponent.as_ref().unwrap()).unwrap(),
            value(&current).unwrap()
        );
    }

    #[test]
    fn a_named_opponent_holding_the_initial_source_keeps_playing_it_from_another_start() {
        // Spy archive distillation phase 2 (collab DESIGN.md section 2): O's
        // `Initial` units become a fixed "parent" entry holding O's initial
        // source, and the run starts from a phase-1 checkpoint. Those units
        // must still play the parent, which `Initial` would no longer do.
        let mut config = schedule();
        config.iterations[0].episodes[0].opponent = ExpandedOpponentAssignmentV1::Initial;
        config.validate_v1().unwrap();
        let parent = config.initial_source.clone();
        let as_o = resolve_episodes(&config, 0, &parent, &[]).unwrap();
        let mut distilled = parent.clone();
        distilled.checkpoint = Some(PinnedFileV1 {
            path: std::env::temp_dir().join("phase1-step-1024.json"),
            sha256: "d".repeat(64),
        });
        config.initial_source = distilled.clone();
        let unnamed = resolve_episodes(&config, 0, &distilled, &[]).unwrap();
        assert_eq!(
            value(unnamed[0].opponent.as_ref().unwrap()).unwrap(),
            value(&distilled).unwrap()
        );
        config.opponents.push(NamedExpandedOpponentV1 {
            id: "parent".into(),
            source: parent.clone(),
        });
        config.iterations[0].episodes[0].opponent = ExpandedOpponentAssignmentV1::Fixed {
            id: "parent".into(),
        };
        config.validate_v1().unwrap();
        let named = resolve_episodes(&config, 0, &distilled, &[]).unwrap();
        let opponent = value(named[0].opponent.as_ref().unwrap()).unwrap();
        assert_eq!(opponent, value(as_o[0].opponent.as_ref().unwrap()).unwrap());
        assert_eq!(opponent, value(&parent).unwrap());
    }

    // --- Follow-up: the run harness must carry `loss_selection`, or arm g
    // cannot launch. Mirrors `update_backend_is_explicit_in_run_identity_and_legacy_cpu_is_unchanged`'s
    // structural style, plus a real end-to-end run for the forwarding proof.

    #[test]
    fn loss_selection_preserves_legacy_wire_and_is_explicit_in_run_identity() {
        let legacy = schedule();
        let legacy_value = value(&legacy).unwrap();
        assert!(legacy_value.get("loss_selection").is_none());
        let restored: NativeExpandedTrainingRunV1 =
            serde_json::from_value(legacy_value.clone()).unwrap();
        assert_eq!(restored.loss_selection, ExpandedLossSelectionV1::default());
        assert_eq!(value(&restored).unwrap(), legacy_value);
        let mut manifest = json!({});
        record_loss_selection_execution(&legacy, &mut manifest);
        assert_eq!(manifest, json!({}));
        let mut result = json!({});
        record_loss_selection_execution(&legacy, &mut result);
        assert_eq!(result, json!({}));

        let mut gae = legacy.clone();
        gae.loss_selection = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
            pregame_announcement_step_scale: None,
        };
        gae.validate_v1().unwrap();
        assert_ne!(identity(&legacy).unwrap(), identity(&gae).unwrap());
        let mut gae_manifest = json!({});
        record_loss_selection_execution(&gae, &mut gae_manifest);
        assert_eq!(
            gae_manifest["loss_selection"]["kind"],
            "gae_advantage_value_v1"
        );
        assert_eq!(gae_manifest["loss_selection"]["gamma"], 1.0);
        assert_eq!(gae_manifest["loss_selection"]["lambda"], 0.9_f32 as f64);
        assert_eq!(gae_manifest["loss_selection"]["entropy_coefficient"], 0.0);

        // The forwarded selection reaches the actual Update command.
        let legacy_command = update_command(
            &legacy,
            0,
            &legacy.initial_source,
            vec![],
            legacy.output_directory.clone(),
        );
        match legacy_command {
            ExpandedTrainingCommandV1::Update { loss_selection, .. } => {
                assert_eq!(loss_selection, ExpandedLossSelectionV1::default());
            }
            _ => panic!("expected an Update command"),
        }
        let gae_command = update_command(
            &gae,
            0,
            &gae.initial_source,
            vec![],
            gae.output_directory.clone(),
        );
        match gae_command {
            ExpandedTrainingCommandV1::Update { loss_selection, .. } => {
                assert_eq!(loss_selection, gae.loss_selection);
            }
            _ => panic!("expected an Update command"),
        }
    }

    #[test]
    fn unknown_loss_selection_kind_is_rejected_with_a_readable_error() {
        let mut legacy_value = value(&schedule()).unwrap();
        legacy_value["loss_selection"] = json!({"kind": "not_a_real_loss"});
        let error = serde_json::from_value::<NativeExpandedTrainingRunV1>(legacy_value)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("unknown variant") && error.contains("not_a_real_loss"),
            "{error}"
        );
    }

    /// A real fresh V4 source plus a real two-iteration, self-play (`Current`
    /// opponent) schedule over real constructed decks, run end to end
    /// through the actual `run_native_expanded_training_v1` production path
    /// (not the lower-level `execute_v1` calls
    /// `expanded_deck_training_v1::tests::run_ordinary_two_iteration_fixture_v1`
    /// makes directly): this is what proves `update_command`'s forwarding,
    /// not just the structural match above.
    fn real_two_iteration_config_v1(
        label: &str,
        loss_selection: ExpandedLossSelectionV1,
        update_backend: ExpandedUpdateBackendV1,
    ) -> NativeExpandedTrainingRunV1 {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root = std::env::temp_dir().join(format!(
            "native-expanded-loss-selection-{label}-{}",
            std::process::id()
        ));
        let source_struct =
            crate::expanded_deck_training_v1::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let play_import = PinnedFileV1 {
            path: descriptor_path.canonicalize().unwrap(),
            sha256: digest(&descriptor_bytes),
        };
        let feature_transfer = crate::sideboard_play_policy_v1::FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
        };
        let initial_source = ExpandedModelSourceV1 {
            play_import,
            feature_transfer,
            checkpoint: None,
            s_learner: None,
        };
        let list = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            crate::expanded_deck_training_v1::ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let decks = [list("Affinity"), list("Terror")];
        let iterations = (0..2u64)
            .map(|iteration| ExpandedRunIterationV1 {
                episodes: vec![ScheduledExpandedEpisodeV1 {
                    episode: ExpandedEpisodeV1 {
                        id: format!("{label}-iter-{iteration}"),
                        seed: 2_026_091_601 + iteration,
                        starting_player: 0,
                        learner_seat: 0,
                        opponent: None,
                        opponent_kind: None,
                        opponent_search: None,
                        registered: decks.clone(),
                        selected: decks.clone(),
                        postboard: false,
                        max_physical_decisions: 100_000,
                        max_policy_steps: 1_000_000,
                        runtime_rules: None,
                        reset: None,
                        opening: None,
                        mulligan_modes: None,
                        london_keep_offset: None,
                        priority_windows: None,
                        priority_pass_offset: None,
                    },
                    opponent: ExpandedOpponentAssignmentV1::Current,
                }],
            })
            .collect();
        NativeExpandedTrainingRunV1 {
            schema: SCHEMA.into(),
            initial_source,
            opponents: vec![],
            iterations,
            record_format: Default::default(),
            record_envelope: Default::default(),
            verified_reads: Default::default(),
            learning_rate: 0.0003,
            value_coefficient: 0.5,
            update_backend,
            loss_selection,
            update_backward_execution: UpdateBackwardExecutionV1::Sequential,
            collection_workers: 1,
            preparation_workers: 1,
            max_non_natural_episode_fraction: 0.0,
            max_prepared_tensor_mebibytes: DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            max_trajectory_batch_mebibytes:
                crate::expanded_deck_training_v1::DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            line_b: None,
            e_supported: None,
            soft_q: None,
            search_targets: None,
            ex1: None,
            record_process_cpu: false,
            chain_ledger: None,
            collection_policy_lag_v1: 0,
            collection_policy_lag_carry_v1: None,
            output_directory: root.join("run"),
        }
    }

    /// `result["iterations"]` is a `Vec<PinnedFileV1>`, one pin per
    /// iteration's own `complete.json` (see `receipts.push` at both the
    /// resume-path and the newly-completed-path call sites); each
    /// `complete.json` in turn carries its own `update` field as a second
    /// `PinnedFileV1` pin to that iteration's `update.json`. Two levels of
    /// indirection to read back, not one.
    fn last_update_loss_identity_v1(result: &Value) -> String {
        let complete_pin: PinnedFileV1 =
            serde_json::from_value(result["iterations"][1].clone()).unwrap();
        let complete_document: Value =
            serde_json::from_str(&fs::read_to_string(&complete_pin.path).unwrap()).unwrap();
        let update_pin: PinnedFileV1 =
            serde_json::from_value(complete_document["update"].clone()).unwrap();
        let document: Value =
            serde_json::from_str(&fs::read_to_string(&update_pin.path).unwrap()).unwrap();
        document["loss_identity"].as_str().unwrap().to_owned()
    }

    /// The checkpoint pin of completed iteration `index` of a run result:
    /// `complete.json`, then its `update.json`, then its `checkpoint`.
    fn iteration_checkpoint_v1(result: &Value, index: usize) -> PinnedFileV1 {
        let complete_pin: PinnedFileV1 =
            serde_json::from_value(result["iterations"][index].clone()).unwrap();
        let complete: Value =
            serde_json::from_str(&fs::read_to_string(&complete_pin.path).unwrap()).unwrap();
        let update_pin: PinnedFileV1 = serde_json::from_value(complete["update"].clone()).unwrap();
        let update: Value =
            serde_json::from_str(&fs::read_to_string(&update_pin.path).unwrap()).unwrap();
        serde_json::from_value(update["checkpoint"].clone()).unwrap()
    }

    fn checkpoint_identity_v1(pin: &PinnedFileV1) -> (String, String, u64) {
        // The default writes containers for these kinds; read either format.
        let bytes = fs::read(&pin.path).unwrap();
        let bytes =
            if crate::expanded_deck_training_v1::checkpoint_container_v1::is_container_v1(&bytes) {
                crate::expanded_deck_training_v1::checkpoint_container_v1::export_v1(&bytes)
                    .unwrap()
            } else {
                bytes
            };
        let checkpoint: Value = serde_json::from_slice(&bytes).unwrap();
        (
            checkpoint["feature_contract_digest"]
                .as_str()
                .unwrap()
                .to_owned(),
            checkpoint["feature_encoding_digest"]
                .as_str()
                .unwrap()
                .to_owned(),
            checkpoint["adam_step"].as_u64().unwrap(),
        )
    }

    /// FlatV7 and FlatV8 sources through the production run (the RT1 path):
    /// a FlatV7 run from the V4 descriptor collects, updates, saves, pauses
    /// after one iteration and resumes from its FlatV7 checkpoint, its
    /// second iteration with London openings; then the FlatV7 run's first
    /// checkpoint is converted to the V8 inclusion net and a FlatV8 run does
    /// the same. Every checkpoint records its run's identity, and each
    /// update advances Adam by one.
    #[test]
    fn flat_v7_and_v8_runs_collect_update_save_and_resume() {
        use crate::native_flat_tensorizer_v7::{
            FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
        };
        use crate::native_flat_tensorizer_v8::{
            FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8,
        };
        use crate::rl_session::pauper_london_v1::{PauperMulliganModeV1, PauperOpeningV1};
        let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
            pregame_announcement_step_scale: None,
        };
        let transfer = |contract: &str, encoding: &str| {
            crate::sideboard_play_policy_v1::FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: contract.into(),
                expected_feature_encoding_digest: encoding.into(),
            }
        };
        let london = |config: &mut NativeExpandedTrainingRunV1| {
            let episode = &mut config.iterations[1].episodes[0].episode;
            episode.opening = Some(PauperOpeningV1::LondonV1);
            episode.mulligan_modes =
                Some([PauperMulliganModeV1::Learned, PauperMulliganModeV1::Learned]);
        };
        let mut v7 = real_two_iteration_config_v1("flat-v7", gae, ExpandedUpdateBackendV1::Cpu);
        v7.initial_source.feature_transfer =
            transfer(FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7);
        london(&mut v7);
        v7.validate_v1().unwrap();
        run_native_expanded_training_v1(&v7, Some(1)).unwrap();
        let result = run_native_expanded_training_v1(&v7, None).unwrap();
        let manifest: Value = read_json(&v7.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(
            manifest["feature_contract_digest"],
            FEATURE_CONTRACT_DIGEST_V7
        );
        let first = iteration_checkpoint_v1(&result, 0);
        let (contract, encoding, first_step) = checkpoint_identity_v1(&first);
        assert_eq!(
            (contract.as_str(), encoding.as_str()),
            (FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7)
        );
        let (contract, _, last_step) = checkpoint_identity_v1(&iteration_checkpoint_v1(&result, 1));
        assert_eq!(contract, FEATURE_CONTRACT_DIGEST_V7);
        assert_eq!(last_step, first_step + 1);

        let converted =
            crate::expanded_deck_training_v1::v8_inclusion_conversion_v1::write_v8_checkpoint_v1(
                &first,
                &v7.output_directory.join("v8-start.json"),
                0x0008_0000_0000_0007,
            )
            .unwrap();
        let mut v8 = real_two_iteration_config_v1("flat-v8", gae, ExpandedUpdateBackendV1::Cpu);
        v8.initial_source = ExpandedModelSourceV1 {
            play_import: v7.initial_source.play_import.clone(),
            feature_transfer: transfer(FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8),
            checkpoint: Some(converted.pin.clone()),
            s_learner: None,
        };
        london(&mut v8);
        // The RT1 chains' parallel collection and ordered update preparation.
        v8.collection_workers = 2;
        v8.preparation_workers = 2;
        v8.update_backward_execution = UpdateBackwardExecutionV1::FixedPartition4;
        v8.validate_v1().unwrap();
        run_native_expanded_training_v1(&v8, Some(1)).unwrap();
        let result = run_native_expanded_training_v1(&v8, None).unwrap();
        let manifest: Value = read_json(&v8.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(
            manifest["feature_contract_digest"],
            FEATURE_CONTRACT_DIGEST_V8
        );
        for (index, step) in [(0, first_step + 1), (1, first_step + 2)] {
            let (contract, encoding, adam_step) =
                checkpoint_identity_v1(&iteration_checkpoint_v1(&result, index));
            assert_eq!(
                (contract.as_str(), encoding.as_str()),
                (FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8)
            );
            assert_eq!(adam_step, step);
        }

        let mut v4 = v7.clone();
        v4.output_directory = v7.output_directory.with_file_name("flat-v4-opponent");
        v4.initial_source.feature_transfer = transfer(
            crate::native_flat_tensorizer_v4::FEATURE_CONTRACT_DIGEST_V4,
            crate::native_flat_tensorizer_v4::FEATURE_ENCODING_DIGEST_V4,
        );
        v4.iterations.truncate(1);
        let result = run_native_expanded_training_v1(&v4, None).unwrap();
        let v4_checkpoint = iteration_checkpoint_v1(&result, 0);

        // Start from both verified trained checkpoints. Each converted run
        // publishes a versioned trajectory and resumable checkpoint, with a
        // fixed opponent admitted under its own conversion pin.
        std::thread::Builder::new()
            .stack_size(64 << 20)
            .spawn(move || {
                use crate::expanded_deck_training_v1::no_state_digest_v1::{
                    convert_no_state_digest_v1, converted_contract_digest_v1,
                };
                v7.initial_source.checkpoint = Some(first);
                let mut runs = Vec::new();
                for (mut config, base, encoding) in [
                    (v7, FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7),
                    (v8, FEATURE_CONTRACT_DIGEST_V8, FEATURE_ENCODING_DIGEST_V8),
                ] {
                    let parent = config.output_directory.clone();
                    let opponent = if base == FEATURE_CONTRACT_DIGEST_V7 {
                        let mut source = config.initial_source.clone();
                        source.checkpoint = Some(v4_checkpoint.clone());
                        let path = parent.join("nsd-opponent-v4.json");
                        fs::write(&path, serde_json::to_vec(&source).unwrap()).unwrap();
                        let converted =
                            convert_no_state_digest_v1(&path, &parent.join("nsd-opponent"))
                                .unwrap();
                        assert_eq!(converted.record.base_checkpoint, source.checkpoint);
                        Some(serde_json::from_value(read_pin(&converted.source).unwrap()).unwrap())
                    } else {
                        None
                    };
                    let source_path = parent.join("nsd-original.json");
                    fs::write(
                        &source_path,
                        serde_json::to_vec(&config.initial_source).unwrap(),
                    )
                    .unwrap();
                    let converted =
                        convert_no_state_digest_v1(&source_path, &parent.join("nsd")).unwrap();
                    assert_eq!(converted.record.base.feature_contract_digest, base);
                    config.initial_source =
                        serde_json::from_value(read_pin(&converted.source).unwrap()).unwrap();
                    config.output_directory = parent.join("nsd-run");
                    config.opponents = vec![NamedExpandedOpponentV1 {
                        id: "converted-parent".into(),
                        source: opponent.unwrap_or_else(|| config.initial_source.clone()),
                    }];
                    for iteration in &mut config.iterations {
                        iteration.episodes[0].opponent = ExpandedOpponentAssignmentV1::Fixed {
                            id: "converted-parent".into(),
                        };
                    }
                    let expected = converted_contract_digest_v1(base);
                    let first = run_native_expanded_training_v1(&config, Some(1)).unwrap();
                    assert_eq!(first["completed_iterations"], 1);
                    let result = run_native_expanded_training_v1(&config, None).unwrap();
                    assert_eq!(
                        run_native_expanded_training_v1(&config, None).unwrap(),
                        result
                    );
                    let manifest: Value =
                        read_json(&config.output_directory.join("run.json"), SMALL_CAP).unwrap();
                    assert_eq!(manifest["feature_contract_digest"], expected);
                    assert_eq!(manifest["feature_encoding_digest"], encoding);
                    for index in 0..2 {
                        let checkpoint = iteration_checkpoint_v1(&result, index);
                        let (contract, stored_encoding, _) = checkpoint_identity_v1(&checkpoint);
                        assert_eq!(
                            (contract.as_str(), stored_encoding.as_str()),
                            (expected.as_str(), encoding)
                        );
                        let receipt: PinnedFileV1 =
                            serde_json::from_value(result["iterations"][index].clone()).unwrap();
                        let receipt = read_pin(&receipt).unwrap();
                        let collection: PinnedFileV1 =
                            serde_json::from_value(receipt["collection"].clone()).unwrap();
                        let collection = read_pin(&collection).unwrap();
                        let trajectory: PinnedFileV1 =
                            serde_json::from_value(collection["trajectories"][0].clone()).unwrap();
                        let trajectory = read_pin(&trajectory).unwrap();
                        assert_eq!(trajectory["feature_contract_digest"], expected);
                        assert_eq!(trajectory["feature_encoding_digest"], encoding);
                        assert_eq!(trajectory["input_contract"], manifest["input_contract"]);
                        let seat = trajectory["episode"]["learner_seat"].as_u64().unwrap() as usize;
                        let opponent = &trajectory["seat_behaviors"][1 - seat];
                        assert_eq!(
                            opponent["source"],
                            value(&config.opponents[0].source).unwrap()
                        );
                        assert_eq!(
                            opponent["identity"]["model"]["feature_encoding_digest"],
                            encoding
                        );
                    }
                    runs.push(config);
                }
                let mut mixed = runs.remove(0);
                mixed.output_directory = mixed.output_directory.with_file_name("nsd-mixed");
                mixed.opponents[0].source = runs.remove(0).initial_source;
                assert_eq!(
                    run_native_expanded_training_v1(&mixed, None).unwrap_err(),
                    "fixed opponent and learner use different no-state-digest contracts"
                );
                assert!(!mixed.output_directory.join("iterations/000000").exists());
            })
            .unwrap()
            .join()
            .unwrap();
    }

    /// A two-iteration FlatV7 run whose every episode has a London opening
    /// and carries `offset`, under `loss`.
    fn london_v7_config_v1(
        label: &str,
        loss: ExpandedLossSelectionV1,
        offset: Option<crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1>,
    ) -> NativeExpandedTrainingRunV1 {
        use crate::native_flat_tensorizer_v7::{
            FEATURE_CONTRACT_DIGEST_V7, FEATURE_ENCODING_DIGEST_V7,
        };
        use crate::rl_session::pauper_london_v1::{PauperMulliganModeV1, PauperOpeningV1};
        let mut config = real_two_iteration_config_v1(label, loss, ExpandedUpdateBackendV1::Cpu);
        config.initial_source.feature_transfer =
            crate::sideboard_play_policy_v1::FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V7.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V7.into(),
            };
        for iteration in &mut config.iterations {
            for scheduled in &mut iteration.episodes {
                scheduled.episode.opening = Some(PauperOpeningV1::LondonV1);
                scheduled.episode.mulligan_modes =
                    Some([PauperMulliganModeV1::Learned, PauperMulliganModeV1::Learned]);
                scheduled.episode.london_keep_offset = offset;
            }
        }
        config
    }

    /// The `update.json` of completed iteration `index` of a run result.
    fn iteration_update_v1(result: &Value, index: usize) -> Value {
        let complete_pin: PinnedFileV1 =
            serde_json::from_value(result["iterations"][index].clone()).unwrap();
        let complete: Value =
            serde_json::from_str(&fs::read_to_string(&complete_pin.path).unwrap()).unwrap();
        let update_pin: PinnedFileV1 = serde_json::from_value(complete["update"].clone()).unwrap();
        serde_json::from_str(&fs::read_to_string(&update_pin.path).unwrap()).unwrap()
    }

    fn gae_loss_v1(
        pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1,
    ) -> ExpandedLossSelectionV1 {
        gae_loss_step_scale_v1(pregame_advantage, None)
    }

    fn gae_loss_step_scale_v1(
        pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1,
        pregame_announcement_step_scale: Option<f32>,
    ) -> ExpandedLossSelectionV1 {
        ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage,
            pregame_announcement_step_scale,
        }
    }

    /// The pregame announcement step scale through the production run: the
    /// key is in the run manifest and the update receipts only when set, and
    /// an absent key leaves both without a byte of it; the scaled run trains
    /// to other states than the unscaled one and replays itself; a run cannot
    /// resume under another value, or with the key added or removed.
    #[test]
    fn pregame_announcement_step_scale_reaches_a_real_run_and_is_part_of_its_identity() {
        use crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1;
        use crate::expanded_deck_training_v1::PregameAdvantageV1;
        let vector = LondonKeepOffsetV1::PerCount([6.5, 5.5, 4.5, 0.0, 2.5, 1.5, 0.5]);
        let after_states = |result: &Value| -> Vec<Value> {
            (0..2)
                .map(|index| iteration_update_v1(result, index)["after_state_sha256"].clone())
                .collect()
        };
        let absent = london_v7_config_v1(
            "step-scale-absent",
            gae_loss_v1(PregameAdvantageV1::TerminalV1),
            Some(vector),
        );
        let absent_result = run_native_expanded_training_v1(&absent, None).unwrap();
        let manifest_text = fs::read_to_string(absent.output_directory.join("run.json")).unwrap();
        assert!(!manifest_text.contains("pregame_announcement_step"));
        for index in 0..2 {
            let update = iteration_update_v1(&absent_result, index);
            assert!(update.get("pregame_announcement_step").is_none());
            assert!(!update.to_string().contains("pregame_announcement_step"));
        }
        let scaled = london_v7_config_v1(
            "step-scale-quarter",
            gae_loss_step_scale_v1(PregameAdvantageV1::TerminalV1, Some(0.25)),
            Some(vector),
        );
        scaled.validate_v1().unwrap();
        // One iteration, then a resume of the same directory for the second.
        run_native_expanded_training_v1(&scaled, Some(1)).unwrap();
        let scaled_result = run_native_expanded_training_v1(&scaled, None).unwrap();
        let manifest: Value =
            read_json(&scaled.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(
            manifest["loss_selection"]["pregame_announcement_step_scale"],
            0.25
        );
        let mut routed = 0;
        for index in 0..2 {
            let update = iteration_update_v1(&scaled_result, index);
            let record = &update["pregame_announcement_step"];
            assert_eq!(record["scale"], 0.25, "{update}");
            let groups = record["routed_groups"].as_u64().unwrap();
            assert!(
                groups
                    <= update["pregame_advantage"]["pregame_groups"]
                        .as_u64()
                        .unwrap()
            );
            routed += groups;
            assert!(record["rest_gradient_l2"].as_f64().unwrap() > 0.0);
            assert_eq!(
                record["announcement_gradient_l2"].as_f64().unwrap() > 0.0,
                groups > 0
            );
        }
        // The fixture's London games open with announcements, so the scale
        // had rows to act on and the states differ from the unscaled run's.
        assert!(routed >= 1);
        assert_ne!(after_states(&scaled_result), after_states(&absent_result));
        // The same config in another directory replays the scaled run.
        let mut again = scaled.clone();
        again.output_directory = scaled
            .output_directory
            .parent()
            .unwrap()
            .join("step-scale-quarter-again");
        let again_result = run_native_expanded_training_v1(&again, None).unwrap();
        assert_eq!(after_states(&again_result), after_states(&scaled_result));
        // One run, one scale: another value, or none, cannot resume the
        // directory; nor can the key be added to the unscaled run's.
        for other in [Some(0.5f32), None] {
            let mut changed = scaled.clone();
            changed.loss_selection = gae_loss_step_scale_v1(PregameAdvantageV1::TerminalV1, other);
            let error = run_native_expanded_training_v1(&changed, None).unwrap_err();
            assert!(
                error.contains("resume plan or implementation differs"),
                "{error}"
            );
        }
        let mut added = absent.clone();
        added.loss_selection = gae_loss_step_scale_v1(PregameAdvantageV1::TerminalV1, Some(0.25));
        let error = run_native_expanded_training_v1(&added, None).unwrap_err();
        assert!(
            error.contains("resume plan or implementation differs"),
            "{error}"
        );
    }

    /// The scale runs only where the second gradient buffer is routed: a
    /// config that pairs it with the fixed-partition backward, a CUDA update
    /// backend or an S learner source is refused before anything runs.
    #[test]
    fn pregame_announcement_step_scale_is_refused_off_the_plain_cpu_sequential_update() {
        use crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1;
        use crate::expanded_deck_training_v1::PregameAdvantageV1;
        let vector = LondonKeepOffsetV1::PerCount([6.5, 5.5, 4.5, 0.0, 2.5, 1.5, 0.5]);
        let config = london_v7_config_v1(
            "step-scale-refusals",
            gae_loss_step_scale_v1(PregameAdvantageV1::TerminalV1, Some(0.25)),
            Some(vector),
        );
        config.validate_v1().unwrap();
        let refused = |config: &NativeExpandedTrainingRunV1| {
            let error = config.validate_v1().unwrap_err();
            assert!(
                error.contains("pregame_announcement_step_scale requires"),
                "{error}"
            );
        };
        let mut fixed_partition = config.clone();
        fixed_partition.update_backward_execution = UpdateBackwardExecutionV1::FixedPartition4;
        refused(&fixed_partition);
        let mut cuda = config.clone();
        cuda.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 0 };
        refused(&cuda);
        // Without the terminal mode the selection itself is refused.
        let mut gae = config.clone();
        gae.loss_selection = gae_loss_step_scale_v1(PregameAdvantageV1::Gae, Some(0.25));
        let error = gae.validate_v1().unwrap_err();
        assert!(
            error.contains("requires pregame_advantage terminal_v1"),
            "{error}"
        );
        // The same configs without the scale keep their own rules.
        let mut plain = config.clone();
        plain.loss_selection = gae_loss_v1(PregameAdvantageV1::TerminalV1);
        plain.validate_v1().unwrap();
    }

    /// The per-count lean vector and the terminal pregame advantage through
    /// the production run: both are accepted on a real London FlatV7 run, the
    /// mode is in the run manifest and the update receipts (and a default run
    /// has neither key), and a run cannot resume under the other mode.
    #[test]
    fn london_vector_offset_and_terminal_pregame_advantage_reach_a_real_run() {
        use crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1;
        use crate::expanded_deck_training_v1::PregameAdvantageV1;
        let vector = LondonKeepOffsetV1::PerCount([6.5, 5.5, 4.5, 0.0, 2.5, 1.5, 0.5]);
        let terminal = london_v7_config_v1(
            "lv-terminal",
            gae_loss_v1(PregameAdvantageV1::TerminalV1),
            Some(vector),
        );
        terminal.validate_v1().unwrap();
        run_native_expanded_training_v1(&terminal, Some(1)).unwrap();
        let result = run_native_expanded_training_v1(&terminal, None).unwrap();
        let manifest: Value =
            read_json(&terminal.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(
            manifest["loss_selection"]["pregame_advantage"],
            "terminal_v1"
        );
        assert_eq!(
            manifest["config"]["iterations"][0]["episodes"][0]["episode"]["london_keep_offset"],
            serde_json::json!([6.5, 5.5, 4.5, 0.0, 2.5, 1.5, 0.5])
        );
        for index in 0..2 {
            let update = iteration_update_v1(&result, index);
            assert_eq!(update["pregame_advantage"]["mode"], "terminal_v1");
            assert!(
                update["pregame_advantage"]["pregame_groups"]
                    .as_u64()
                    .unwrap()
                    >= 1,
                "{}",
                update["pregame_advantage"]
            );
            assert!(update.get("advantage_statistics").is_some());
        }
        // The same run under the default mode: no key anywhere, and it cannot
        // resume the terminal run's directory (one run, one mode).
        let mut mixed = terminal.clone();
        mixed.loss_selection = gae_loss_v1(PregameAdvantageV1::Gae);
        let error = run_native_expanded_training_v1(&mixed, None).unwrap_err();
        assert!(
            error.contains("resume plan or implementation differs"),
            "{error}"
        );
        let default = london_v7_config_v1(
            "lv-default",
            gae_loss_v1(PregameAdvantageV1::Gae),
            Some(vector),
        );
        let result = run_native_expanded_training_v1(&default, None).unwrap();
        let manifest: Value =
            read_json(&default.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert!(manifest["loss_selection"]
            .get("pregame_advantage")
            .is_none());
        for index in 0..2 {
            assert!(iteration_update_v1(&result, index)
                .get("pregame_advantage")
                .is_none());
        }
    }

    /// A scalar offset and seven equal entries are one run: the same
    /// after-state hash and the same collected actions at every update (the
    /// episodes differ only in the field's own text).
    #[test]
    fn a_scalar_offset_and_seven_equal_entries_run_identically() {
        use crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1;
        use crate::expanded_deck_training_v1::PregameAdvantageV1;
        let after_states_and_actions = |label: &str, offset: LondonKeepOffsetV1| {
            let config =
                london_v7_config_v1(label, gae_loss_v1(PregameAdvantageV1::Gae), Some(offset));
            let result = run_native_expanded_training_v1(&config, None).unwrap();
            (0..2)
                .map(|index| {
                    let update = iteration_update_v1(&result, index);
                    let pins: Vec<PinnedFileV1> =
                        serde_json::from_value(update["trajectories"].clone()).unwrap();
                    let selected: Vec<Value> = pins
                        .iter()
                        .map(|pin| {
                            let trajectory: Value =
                                serde_json::from_str(&fs::read_to_string(&pin.path).unwrap())
                                    .unwrap();
                            let decisions = trajectory["decisions"].as_array().unwrap();
                            assert!(!decisions.is_empty());
                            Value::Array(decisions.iter().map(|d| d["selected"].clone()).collect())
                        })
                        .collect();
                    (update["after_state_sha256"].clone(), Value::Array(selected))
                })
                .collect::<Vec<_>>()
        };
        for value in [6.5f64, 1.0e4] {
            let scalar = after_states_and_actions(
                &format!("scalar-{value}"),
                LondonKeepOffsetV1::Scalar(value),
            );
            let spread = after_states_and_actions(
                &format!("spread-{value}"),
                LondonKeepOffsetV1::PerCount([value; 7]),
            );
            assert_eq!(scalar, spread, "offset {value}");
        }
    }

    #[test]
    fn loss_selection_reaches_a_real_two_iteration_cpu_run_receipt() {
        let config = real_two_iteration_config_v1(
            "cpu",
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cpu,
        );
        config.validate_v1().unwrap();
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(result["loss_identity"], "gae_advantage_value/v1");
        assert_eq!(
            last_update_loss_identity_v1(&result),
            "gae_advantage_value/v1"
        );
        let manifest: Value =
            read_json(&config.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(manifest["loss_selection"]["kind"], "gae_advantage_value_v1");
        // An unconverted run keeps its plan's historical digests and carries
        // no no-state-digest contract member.
        assert_eq!(
            manifest["feature_contract_digest"],
            FEATURE_CONTRACT_DIGEST_V3
        );
        assert_eq!(
            manifest["feature_encoding_digest"],
            FEATURE_ENCODING_DIGEST_V3
        );
        assert!(manifest.get("input_contract").is_none());
    }

    fn e_supported_run_config_v1(label: &str) -> NativeExpandedTrainingRunV1 {
        let mut config = real_two_iteration_config_v1(
            label,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cpu,
        );
        config.learning_rate = 0.0001;
        config.e_supported = Some(ESupportedRunOptionsV1 {
            teacher: config.initial_source.clone(),
            treatment: true,
            prior_deck_indices: (0..9).collect(),
            selection_transition_cap: 128,
            // Update 0 is supervised; update 1 is a declared ordinary update.
            slots: vec![
                vec![ESupportedSlotV1 {
                    trajectory_index: 0,
                    case_id: format!("{label}/main/update/0/episode/0"),
                }],
                vec![],
            ],
        });
        config
    }

    fn iteration_receipt_v1(result: &Value, index: usize) -> Value {
        let pin: PinnedFileV1 =
            serde_json::from_value(result["iterations"][index].clone()).unwrap();
        read_pin(&pin).unwrap()
    }

    #[test]
    fn e_supported_run_binds_packets_resumes_and_replays() {
        let config = e_supported_run_config_v1("e-run-a");
        config.validate_v1().unwrap();
        let first = run_native_expanded_training_v1(&config, Some(1)).unwrap();
        assert_eq!(first["completed_iterations"], 1);
        // The second invocation re-validates the E prefix before its new update.
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(result["complete"], true);
        let supervised = iteration_receipt_v1(&result, 0);
        let ordinary = iteration_receipt_v1(&result, 1);
        assert_eq!(supervised["e_supported"]["scheduled"], 1);
        assert_eq!(ordinary["e_supported"]["scheduled"], 0);
        assert_eq!(ordinary["e_supported"]["valid"], 0);
        let update: PinnedFileV1 = serde_json::from_value(ordinary["update"].clone()).unwrap();
        let checkpoint = parse_pin(&read_pin(&update).unwrap(), "checkpoint").unwrap();
        let checkpoint = read_pin_bounded(&checkpoint, ARTIFACT_CAP).unwrap();
        assert_eq!(checkpoint["e_supported"]["continuation"]["treatment"], true);
        assert_eq!(result["actual_identity"]["adam_step"], 2);
        // A complete rerun only verifies; a fresh directory replays identically.
        assert_eq!(
            run_native_expanded_training_v1(&config, None).unwrap(),
            result
        );
        let mut replay = config.clone();
        replay.output_directory = config.output_directory.with_file_name("run-replay");
        let again = run_native_expanded_training_v1(&replay, None).unwrap();
        assert_eq!(
            again["actual_identity"]["state_sha256"],
            result["actual_identity"]["state_sha256"]
        );
        assert_eq!(
            iteration_receipt_v1(&again, 0)["e_supported"]["packet"]["sha256"],
            supervised["e_supported"]["packet"]["sha256"]
        );
        // The plan, including the treatment bit, is bound for resume.
        let mut changed = config.clone();
        changed.e_supported.as_mut().unwrap().treatment = false;
        let error = run_native_expanded_training_v1(&changed, None).unwrap_err();
        assert!(error.contains("resume plan"), "{error}");
    }

    fn soft_q_run_config_v1(
        label: &str,
        arm: SoftQArmV1,
        workers: usize,
    ) -> NativeExpandedTrainingRunV1 {
        let mut config = real_two_iteration_config_v1(
            label,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cpu,
        );
        config.learning_rate = 0.0001;
        config.soft_q = Some(SoftQRunOptionsV1 {
            arm,
            case_namespace: "sq1-test/r0/s0".into(),
            prior_deck_indices: (0..9).collect(),
            teacher_workers: workers,
            engineering_zero_treatment: false,
        });
        config
    }

    /// TP1 Stage B: a stand-in orchestrator writes each update's packet, bound
    /// to that update's start checkpoint, once the previous iteration ends.
    fn spawn_packet_writer_v1(
        config: &NativeExpandedTrainingRunV1,
        updates: usize,
        tamper_update: Option<usize>,
    ) -> std::thread::JoinHandle<()> {
        let options = config.search_targets.clone().unwrap();
        let run = config.output_directory.clone();
        let initial = config.initial_source.checkpoint.clone();
        std::thread::spawn(move || {
            std::fs::create_dir_all(&options.packets_directory).unwrap();
            for u in 0..updates {
                let start = if u == 0 {
                    json!(initial)
                } else {
                    let complete = run
                        .join("iterations")
                        .join(format!("{:06}", u - 1))
                        .join("complete.json");
                    while !complete.exists() {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                    }
                    let receipt = read_json(&complete, SMALL_CAP).unwrap();
                    let update = read_pin(&parse_pin(&receipt, "update").unwrap()).unwrap();
                    update["checkpoint"].clone()
                };
                let bound = if tamper_update == Some(u) { u + 7 } else { u };
                let game = options.packets_directory.join(format!("game-{u}.jsonl"));
                std::fs::write(
                    &game,
                    format!(
                        "{{\"game\":{u}}}
"
                    ),
                )
                .unwrap();
                let packet = json!({"schema":"tp1b-search-targets/v1","binding":{
                    "run":options.run,"arm":options.arm,"seed":options.seed,"update":bound,
                    "start_checkpoint":start,"case":null,"game":pin(&game).unwrap(),
                    "allocation":{"initial":32000,"refresh":16000,"total":512000}},"rows":[]});
                std::fs::write(
                    options.packet_path_v1(u),
                    serde_json::to_vec(&packet).unwrap(),
                )
                .unwrap();
            }
        })
    }

    fn search_targets_run_config_v1(label: &str) -> NativeExpandedTrainingRunV1 {
        let mut config = soft_q_run_config_v1(label, SoftQArmV1::Treatment, 2);
        config.soft_q = None;
        let packets = config.output_directory.with_extension("packets");
        let _ = std::fs::remove_dir_all(&packets);
        std::fs::create_dir_all(&packets).unwrap();
        let spec = packets.with_extension("spec.json");
        std::fs::write(&spec, b"{}").unwrap();
        config.search_targets = Some(SearchTargetsRunOptionsV1 {
            packets_directory: packets,
            bank_spec: pin(&spec).unwrap(),
            opponents: vec![SearchTargetsOpponentV1 {
                label: "T1".into(),
                source: config.initial_source.clone(),
            }],
            coefficient: 1.0,
            denominator: 32,
            run: label.into(),
            arm: "T".into(),
            seed: 1,
            update_offset: 0,
            wait_seconds: 600,
            allocation: json!({"initial":32000,"refresh":16000,"total":512000}),
            target: Default::default(),
            cap: Default::default(),
        });
        config
    }

    /// TP1 Stage B: a packet is refused before its update when its searched
    /// game is not an authenticated record of its case (even with no rows),
    /// when it is bound to another update, or when STOP exists, even if the
    /// packet is already there.
    #[test]
    fn search_target_runs_refuse_unbound_packets_and_honor_stop() {
        let config = search_targets_run_config_v1("st-run-fake-game");
        config.validate_v1().unwrap();
        let writer = spawn_packet_writer_v1(&config, 1, None);
        let error = run_native_expanded_training_v1(&config, None).unwrap_err();
        writer.join().unwrap();
        assert!(!error.is_empty());
        assert!(!config
            .output_directory
            .join("iterations/000000/complete.json")
            .exists());
        let tampered = search_targets_run_config_v1("st-run-tampered");
        let writer = spawn_packet_writer_v1(&tampered, 1, Some(0));
        let error = run_native_expanded_training_v1(&tampered, None).unwrap_err();
        writer.join().unwrap();
        assert!(
            error.contains("another run, arm, seed or update"),
            "{error}"
        );
        let stopped = search_targets_run_config_v1("st-run-stopped");
        let writer = spawn_packet_writer_v1(&stopped, 1, None);
        writer.join().unwrap();
        let options = stopped.search_targets.as_ref().unwrap();
        std::fs::write(options.packets_directory.join("STOP"), b"").unwrap();
        let error = run_native_expanded_training_v1(&stopped, None).unwrap_err();
        assert!(error.contains("stopped"), "{error}");
    }

    /// W5 (`w5-xact-v1`) through the production run path: every receipt
    /// records the chain-only ledger from the launcher's source, the ledger
    /// never changes a state (two runs with different ledgers reach the same
    /// hashes), `stop_at_usec` stops after the first boundary that reaches
    /// it, and the resumed run reaches the same hashes.
    #[test]
    fn w5_run_records_the_chain_ledger_stops_at_it_and_replays() {
        let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
            pregame_announcement_step_scale: None,
        };
        let w5_config = |label: &str, closed: u64, stop: Option<u64>| {
            let mut config = real_two_iteration_config_v1(label, gae, ExpandedUpdateBackendV1::Cpu);
            let root = config.output_directory.parent().unwrap().to_path_buf();
            let stat = root.join("cpu.stat");
            fs::write(&stat, "usage_usec 1000\nuser_usec 600\nsystem_usec 400\n").unwrap();
            let source = root.join("ledger-source.json");
            let mut document = json!({"schema":CHAIN_LEDGER_SOURCE_SCHEMA_V1,"chain":"w5/chain1",
                "closed_usec":closed,"cpu_stat":stat,"instance":2});
            if let Some(stop) = stop {
                document["stop_at_usec"] = json!(stop);
            }
            fs::write(&source, serde_json::to_vec(&document).unwrap()).unwrap();
            config.ex1 = Some(Ex1RunOptionsV1 {
                run: "w5/chain1".into(),
                update_offset: 0,
                coefficient: 1.0,
                cap:
                    crate::expanded_deck_training_v1::search_targets_v1::SearchTargetCapV1::Ratio {
                        kappa: 2.0,
                    },
                w5: Some(W5RunOptionsV1 {
                    budget: 1_500,
                    key_memo_mib: 512,
                }),
            });
            config.chain_ledger = Some(ChainLedgerOptionsV1 { source });
            config.validate_v1().unwrap();
            (config, document)
        };
        let states = |result: &Value| {
            (0..2)
                .map(|i| {
                    let update: PinnedFileV1 =
                        serde_json::from_value(iteration_receipt_v1(result, i)["update"].clone())
                            .unwrap();
                    read_pin(&update).unwrap()["after_state_sha256"].clone()
                })
                .collect::<Vec<_>>()
        };
        let (a, _) = w5_config("w5-ledger-a", 5_000, None);
        let result = run_native_expanded_training_v1(&a, None).unwrap();
        assert_eq!(result["complete"], true);
        for i in 0..2 {
            let receipt = iteration_receipt_v1(&result, i);
            assert_eq!(receipt["chain_ledger"]["usec"], 6_000);
            assert_eq!(receipt["chain_ledger"]["instance"], 2);
            let update: PinnedFileV1 = serde_json::from_value(receipt["update"].clone()).unwrap();
            let document = read_pin(&update).unwrap();
            let ex1 = read_pin(&parse_pin(&document["ex1"], "receipt").unwrap()).unwrap();
            assert_eq!(ex1["method"], "w5-xact-v1");
            assert_eq!(ex1["w5"]["budget"], 1_500);
            let telemetry = ex1["w5"]["step_telemetry"].as_bool().unwrap();
            assert_eq!(telemetry, i == 0, "update {i}");
        }
        let (b, _) = w5_config("w5-ledger-b", 9_000_000, None);
        let other = run_native_expanded_training_v1(&b, None).unwrap();
        assert_eq!(
            states(&result),
            states(&other),
            "the ledger changed a state"
        );
        let (c, mut document) = w5_config("w5-ledger-c", 5_000, Some(6_000));
        let stopped = run_native_expanded_training_v1(&c, None).unwrap();
        assert_eq!(stopped["completed_iterations"], 1);
        assert_eq!(stopped["complete"], false);
        // A relaunch with the same stop value does no new work.
        let again = run_native_expanded_training_v1(&c, None).unwrap();
        assert_eq!(again["completed_iterations"], 1);
        document["stop_at_usec"] = Value::Null;
        fs::write(
            &c.chain_ledger.as_ref().unwrap().source,
            serde_json::to_vec(&document).unwrap(),
        )
        .unwrap();
        let resumed = run_native_expanded_training_v1(&c, None).unwrap();
        assert_eq!(resumed["complete"], true);
        assert_eq!(states(&result), states(&resumed), "resume changed a state");
        // An ordinary config without the ledger keeps its receipts.
        assert!(iteration_receipt_v1(&result, 0)
            .get("chain_ledger")
            .is_some());
        let plain =
            real_two_iteration_config_v1("w5-ledger-plain", gae, ExpandedUpdateBackendV1::Cpu);
        plain.validate_v1().unwrap();
        assert!(serde_json::to_value(&plain)
            .unwrap()
            .get("chain_ledger")
            .is_none());
    }

    /// Bookkeeping design 2.3, the crash point, in both record formats: an
    /// update interrupted after its checkpoint's publication and before
    /// `update.json` resumes in a new attempt that reuses the original
    /// collection and reaches the uninterrupted run's states. The inventory
    /// of both attempts is exactly the frozen one: the interrupted attempt
    /// holds its collection, both commands, its update input and an update
    /// directory with the published checkpoint and no `update.json`, whose
    /// bytes equal the resumed attempt's checkpoint; the resumed attempt's
    /// collection directory stays unused, its update input pins the original
    /// collection and its update command differs only in the output
    /// directory.
    #[test]
    fn a_crash_after_the_checkpoint_resumes_in_a_new_attempt_with_the_same_states() {
        let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
            pregame_announcement_step_scale: None,
        };
        for format in [
            crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1,
            crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V2,
        ] {
            let label = format!("crash-point-{format:?}");
            let mut plain = real_two_iteration_config_v1(
                &format!("{label}-plain"),
                gae,
                ExpandedUpdateBackendV1::Cpu,
            );
            plain.record_format = format;
            let mut crashed =
                real_two_iteration_config_v1(&label, gae, ExpandedUpdateBackendV1::Cpu);
            crashed.record_format = format;
            let reference = run_native_expanded_training_v1(&plain, None).unwrap();
            crate::expanded_deck_training_v1::arm_crash_point_for_test_v1();
            let error = run_native_expanded_training_v1(&crashed, None).unwrap_err();
            assert!(error.contains("crash point"), "{error}");
            // Every file of the interrupted attempt, recursively, with its bytes.
            let inventory = |dir: &Path| -> std::collections::BTreeMap<String, Vec<u8>> {
                let mut out = std::collections::BTreeMap::new();
                let mut stack = vec![dir.to_path_buf()];
                while let Some(next) = stack.pop() {
                    for entry in fs::read_dir(&next).unwrap() {
                        let path = entry.unwrap().path();
                        if path.is_dir() {
                            stack.push(path);
                        } else {
                            let rel = path
                                .strip_prefix(dir)
                                .unwrap()
                                .to_string_lossy()
                                .replace(std::path::MAIN_SEPARATOR, "/");
                            out.insert(rel, fs::read(&path).unwrap());
                        }
                    }
                }
                out
            };
            let interrupted = crashed
                .output_directory
                .join("iterations")
                .join("000000")
                .join("attempt-000000");
            let before = inventory(&interrupted);
            let resumed = run_native_expanded_training_v1(&crashed, None).unwrap();
            assert_eq!(
                before,
                inventory(&interrupted),
                "{label}: the resume changed the interrupted attempt"
            );
            let names: Vec<&str> = before.keys().map(String::as_str).collect();
            assert!(
                names.iter().all(|name| [
                    "collect-command.json",
                    "update-input.json",
                    "update-command.json",
                    "update/checkpoint.json",
                    "collect/collection.json"
                ]
                .contains(name)
                    || (name.starts_with("collect/episode-") && name.ends_with(".json"))),
                "{label}: {names:?}"
            );
            for required in [
                "collect-command.json",
                "update-input.json",
                "update-command.json",
                "update/checkpoint.json",
                "collect/collection.json",
            ] {
                assert!(before.contains_key(required), "{label}: {required} missing");
            }
            let after = inventory(
                &crashed
                    .output_directory
                    .join("iterations")
                    .join("000000")
                    .join("attempt-000001"),
            );
            assert_eq!(
                after.keys().map(String::as_str).collect::<Vec<_>>(),
                vec![
                    "collect-command.json",
                    "update-command.json",
                    "update-input.json",
                    "update/checkpoint.json",
                    "update/update.json"
                ],
                "{label}"
            );
            assert_eq!(resumed["complete"], true);
            let states = |result: &Value| {
                (0..2)
                    .map(|i| {
                        let update: PinnedFileV1 = serde_json::from_value(
                            iteration_receipt_v1(result, i)["update"].clone(),
                        )
                        .unwrap();
                        read_pin(&update).unwrap()["after_state_sha256"].clone()
                    })
                    .collect::<Vec<_>>()
            };
            assert_eq!(states(&reference), states(&resumed), "{label}");
            let iteration = crashed.output_directory.join("iterations").join("000000");
            let names = |dir: &Path| {
                let mut out: Vec<String> = fs::read_dir(dir)
                    .unwrap()
                    .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                    .collect();
                out.sort();
                out
            };
            assert_eq!(
                names(&iteration),
                vec!["attempt-000000", "attempt-000001", "complete.json"]
            );
            let first = iteration.join("attempt-000000");
            let second = iteration.join("attempt-000001");
            assert_eq!(
                names(&first),
                vec![
                    "collect",
                    "collect-command.json",
                    "update",
                    "update-command.json",
                    "update-input.json"
                ]
            );
            assert!(!first.join("update/update.json").exists());
            assert!(first.join("update/checkpoint.json").exists());
            assert_eq!(
                fs::read(first.join("update/checkpoint.json")).unwrap(),
                fs::read(second.join("update/checkpoint.json")).unwrap(),
                "{label}: the update is deterministic"
            );
            assert!(first.join("collect/collection.json").exists());
            assert!(!second.join("collect").exists() || names(&second.join("collect")).is_empty());
            let read = |path: PathBuf| -> Value {
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
            };
            let original = read(second.join("update-input.json"))["collection"]["path"]
                .as_str()
                .map(PathBuf::from)
                .unwrap();
            assert_eq!(
                original.canonicalize().unwrap(),
                first
                    .join("collect")
                    .join("collection.json")
                    .canonicalize()
                    .unwrap()
            );
            let mut a = read(first.join("update-command.json"));
            let mut b = read(second.join("update-command.json"));
            a["output_directory"] = Value::Null;
            b["output_directory"] = Value::Null;
            assert_eq!(a, b, "{label}: commands differ beyond the output directory");
            assert_ne!(
                read(first.join("collect-command.json"))["output_directory"],
                read(second.join("collect-command.json"))["output_directory"]
            );
            let log = fs::read_to_string(crashed.output_directory.join("restarts.log")).unwrap();
            assert!(log.contains("iteration 0: restart incomplete phase in attempt 1"));
        }
    }

    /// TP1 Stage B's ledger: with `record_process_cpu`, every iteration
    /// receipt records the driver's own process CPU at its boundary,
    /// nondecreasing; without it receipts are unchanged.
    #[test]
    fn record_process_cpu_marks_every_iteration_boundary() {
        let mut config = soft_q_run_config_v1("cpu-marks", SoftQArmV1::Treatment, 1);
        config.soft_q = None;
        config.record_process_cpu = true;
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        let marks: Vec<f64> = (0..2)
            .map(|i| {
                iteration_receipt_v1(&result, i)["driver_process_cpu_seconds"]
                    .as_f64()
                    .unwrap()
            })
            .collect();
        assert!(marks[0] > 0.0 && marks[1] >= marks[0], "{marks:?}");
        let mut plain = soft_q_run_config_v1("cpu-marks-off", SoftQArmV1::Treatment, 1);
        plain.soft_q = None;
        let result = run_native_expanded_training_v1(&plain, None).unwrap();
        assert!(iteration_receipt_v1(&result, 0)
            .get("driver_process_cpu_seconds")
            .is_none());
    }

    /// Design section 6.2: with the whole teacher run but no target applied,
    /// an SQ1 update equals the ordinary update bit for bit.
    #[test]
    fn soft_q_zero_treatment_equals_the_ordinary_update() {
        let mut zero = soft_q_run_config_v1("sq-run-zero", SoftQArmV1::Treatment, 2);
        zero.soft_q.as_mut().unwrap().engineering_zero_treatment = true;
        let mut ordinary = soft_q_run_config_v1("sq-run-ordinary", SoftQArmV1::Treatment, 2);
        ordinary.soft_q = None;
        let z = run_native_expanded_training_v1(&zero, Some(1)).unwrap();
        let o = run_native_expanded_training_v1(&ordinary, Some(1)).unwrap();
        let state = |r: &Value| {
            let d = read_pin(
                &serde_json::from_value(iteration_receipt_v1(r, 0)["update"].clone()).unwrap(),
            )
            .unwrap();
            (d["after_state_sha256"].clone(), d["adam_step"].clone())
        };
        assert_eq!(state(&z), state(&o));
        let d = read_pin(
            &serde_json::from_value(iteration_receipt_v1(&z, 0)["update"].clone()).unwrap(),
        )
        .unwrap();
        assert_eq!(d["soft_q"]["available"], 1, "the teacher ran");
        assert!(
            d["soft_q"]["gradient_exposure"].is_null(),
            "no target applied"
        );
    }

    #[test]
    fn soft_q_run_binds_packets_resumes_replays_and_diagnoses() {
        let config = soft_q_run_config_v1("sq-run-a", SoftQArmV1::Treatment, 3);
        config.validate_v1().unwrap();
        let first = run_native_expanded_training_v1(&config, Some(1)).unwrap();
        assert_eq!(first["completed_iterations"], 1);
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(result["complete"], true);
        let receipt = iteration_receipt_v1(&result, 0);
        assert_eq!(receipt["soft_q"]["scheduled"], 1);
        assert_eq!(receipt["soft_q"]["available"], 1);
        let update: PinnedFileV1 = serde_json::from_value(receipt["update"].clone()).unwrap();
        let document = read_pin(&update).unwrap();
        let checkpoint = parse_pin(&document, "checkpoint").unwrap();
        let checkpoint = read_pin_bounded(&checkpoint, ARTIFACT_CAP).unwrap();
        assert_eq!(checkpoint["soft_q"]["continuation"]["arm"], "treatment");
        let packet = read_pin_bounded(
            &parse_pin(&document["soft_q"], "packet").unwrap(),
            ARTIFACT_CAP,
        )
        .unwrap();
        let slot = &packet["slots"][0];
        assert_eq!(slot["status"], "available");
        assert_eq!(slot["ordinals"].as_array().unwrap().len(), 16);
        assert!(
            document["soft_q"]["gradient_exposure"]["auxiliary_loss"]
                .as_f64()
                .unwrap()
                >= 0.0
        );
        let movement = document["soft_q"]["movement"].as_array().unwrap();
        assert_eq!(movement.len(), 1);
        assert!(movement[0]["deployed_tv"].as_f64().unwrap() >= 0.0);
        // A complete rerun only verifies; a fresh directory replays identically,
        // and the teacher's worker count changes no record.
        assert_eq!(
            run_native_expanded_training_v1(&config, None).unwrap(),
            result
        );
        let serial = soft_q_run_config_v1("sq-run-serial", SoftQArmV1::Treatment, 1);
        let again = run_native_expanded_training_v1(&serial, None).unwrap();
        assert_eq!(
            again["actual_identity"]["state_sha256"],
            result["actual_identity"]["state_sha256"]
        );
        let again_document = read_pin(
            &serde_json::from_value(iteration_receipt_v1(&again, 0)["update"].clone()).unwrap(),
        )
        .unwrap();
        let again_packet = read_pin_bounded(
            &parse_pin(&again_document["soft_q"], "packet").unwrap(),
            ARTIFACT_CAP,
        )
        .unwrap();
        // Every slot of every update is the same apart from execution metadata
        // (teacher_workers sits in the options) and the label-dependent
        // opponent identity of these synthetic sources.
        for iteration in 0..2 {
            let packet_of = |r: &Value| {
                let d = read_pin(
                    &serde_json::from_value(iteration_receipt_v1(r, iteration)["update"].clone())
                        .unwrap(),
                )
                .unwrap();
                let mut p =
                    read_pin_bounded(&parse_pin(&d["soft_q"], "packet").unwrap(), ARTIFACT_CAP)
                        .unwrap();
                for slot in p["slots"].as_array_mut().unwrap() {
                    slot.as_object_mut().unwrap().remove("opponent_identity");
                }
                p["slots"].clone()
            };
            assert_eq!(
                packet_of(&again),
                packet_of(&result),
                "iteration {iteration}"
            );
        }
        assert!(again_packet["slots"].is_array());
        // The arm is bound for resume.
        let mut changed = config.clone();
        changed.soft_q.as_mut().unwrap().arm = SoftQArmV1::ShuffledQ;
        let error = run_native_expanded_training_v1(&changed, None).unwrap_err();
        assert!(error.contains("resume plan"), "{error}");
        // The shuffled arm shares the treatment's worlds: same census, and its
        // target is built from the permuted means.
        let shuffled = soft_q_run_config_v1("sq-run-shuffled", SoftQArmV1::ShuffledQ, 3);
        let s = run_native_expanded_training_v1(&shuffled, Some(1)).unwrap();
        let s_document = read_pin(
            &serde_json::from_value(iteration_receipt_v1(&s, 0)["update"].clone()).unwrap(),
        )
        .unwrap();
        let s_packet = read_pin_bounded(
            &parse_pin(&s_document["soft_q"], "packet").unwrap(),
            ARTIFACT_CAP,
        )
        .unwrap();
        assert_eq!(s_packet["slots"][0]["ordinals"], slot["ordinals"]);
        assert_eq!(s_packet["slots"][0]["mean_returns"], slot["mean_returns"]);
        assert!(s_packet["slots"][0]["permutation"].is_array());
        // Diagnostic: construction equals the run's teaching census at the
        // same case; assessment uses independent worlds.
        let collection = read_pin(&parse_pin(&receipt, "collection").unwrap()).unwrap();
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        let output = config.output_directory.with_file_name("diagnostic");
        let diagnostic = crate::expanded_deck_training_v1::execute_v1(
            ExpandedTrainingCommandV1::SoftQDiagnostic {
                parent: config.initial_source.clone(),
                prior_deck_indices: (0..9).collect(),
                teacher_workers: 2,
                cases: vec![
                    crate::expanded_deck_training_v1::soft_q_teacher_v1::SoftQDiagnosticCaseV1 {
                        case: "sq1-test/r0/s0/u000000/slot0".into(),
                        trajectory: trajectories[0].clone(),
                    },
                ],
                output_directory: output,
            },
        )
        .unwrap();
        let case = &diagnostic["cases"][0];
        assert_eq!(case["construction"], slot["ordinals"]);
        assert_eq!(case["assessment"].as_array().unwrap().len(), 16);
        assert_ne!(case["assessment"], case["construction"]);
        assert_eq!(case["target"], slot["target"]);
    }

    #[test]
    fn e_supported_run_rejects_incompatible_execution_and_schedules() {
        let base = e_supported_run_config_v1("e-run-validation");
        base.validate_v1().unwrap();
        let mut prepared = base.clone();
        prepared.preparation_workers = 2;
        assert!(prepared.validate_v1().is_err());
        let mut short = base.clone();
        short.e_supported.as_mut().unwrap().slots.pop();
        assert!(short.validate_v1().is_err());
        let mut outside = base.clone();
        outside.e_supported.as_mut().unwrap().slots[1] = vec![ESupportedSlotV1 {
            trajectory_index: 1,
            case_id: "outside".into(),
        }];
        assert!(outside.validate_v1().is_err());
        let mut repeated = base.clone();
        let slot = repeated.e_supported.as_ref().unwrap().slots[0][0].clone();
        repeated.e_supported.as_mut().unwrap().slots[1] = vec![slot];
        assert!(repeated.validate_v1().is_err());
        let mut legacy_loss = base.clone();
        legacy_loss.loss_selection = ExpandedLossSelectionV1::TerminalReinforceValueV3;
        assert!(legacy_loss.validate_v1().is_err());
        // Absent E keeps the existing wire bytes.
        let mut ordinary = base;
        ordinary.e_supported = None;
        assert!(value(&ordinary).unwrap().get("e_supported").is_none());
    }

    /// `real_two_iteration_config_v1` with two games per iteration, collected
    /// and prepared on two workers, so the parallel collection, its idle-worker
    /// parse-ahead and the parallel update preparation all run.
    fn parallel_two_iteration_config_v1(label: &str) -> NativeExpandedTrainingRunV1 {
        let mut config = real_two_iteration_config_v1(
            label,
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cpu,
        );
        for (iteration, scheduled) in config.iterations.iter_mut().enumerate() {
            let mut second = scheduled.episodes[0].clone();
            second.episode.id = format!("{label}-iter-{iteration}-second");
            second.episode.seed += 1_000;
            second.episode.starting_player = 1;
            scheduled.episodes.push(second);
        }
        config.collection_workers = 2;
        config.preparation_workers = 2;
        config
    }

    /// B5 through the run driver: a run under `portable-math-v1` with
    /// parallel collection and preparation trains the same bits on two
    /// workers as on one, and the same bits on every system (one pin, which
    /// CI checks on Windows and Linux). Its plan and each iteration's
    /// collection, trajectories, update and checkpoint name the math; the
    /// same run under the default math names none and trains other bits.
    #[test]
    fn portable_math_run_trains_one_state_on_every_system_and_worker_count() {
        let mut config = parallel_two_iteration_config_v1("portable-math");
        config.training_math = TrainingMathV1::PortableV1;
        config.validate_v1().unwrap();
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(result["complete"], true);
        assert_eq!(result["actual_identity"]["adam_step"], 2);
        let manifest: Value =
            read_json(&config.output_directory.join("run.json"), SMALL_CAP).unwrap();
        assert_eq!(manifest["training_math"], "portable-math-v1");
        assert_eq!(manifest["config"]["training_math"], "portable-math-v1");
        for index in 0..2 {
            let receipt = iteration_receipt_v1(&result, index);
            let collection = read_pin(&parse_pin(&receipt, "collection").unwrap()).unwrap();
            assert_eq!(collection["training_math"], "portable-math-v1");
            let trajectories: Vec<PinnedFileV1> =
                serde_json::from_value(collection["trajectories"].clone()).unwrap();
            assert_eq!(trajectories.len(), 2);
            for trajectory in &trajectories {
                let document = read_pin_bounded(trajectory, ARTIFACT_CAP).unwrap();
                assert_eq!(document["training_math"], "portable-math-v1");
            }
            let update = read_pin(&parse_pin(&receipt, "update").unwrap()).unwrap();
            assert_eq!(update["training_math"], "portable-math-v1");
            let checkpoint = parse_pin(&update, "checkpoint").unwrap();
            let checkpoint = read_pin_bounded(&checkpoint, ARTIFACT_CAP).unwrap();
            assert_eq!(checkpoint["training_math"], "portable-math-v1");
        }
        let mut serial = config.clone();
        serial.collection_workers = 1;
        serial.preparation_workers = 1;
        serial.output_directory = config.output_directory.with_file_name("run-serial");
        let serial = run_native_expanded_training_v1(&serial, None).unwrap();
        assert_eq!(
            serial["actual_identity"]["state_sha256"],
            result["actual_identity"]["state_sha256"]
        );
        let mut platform = config.clone();
        platform.training_math = TrainingMathV1::PlatformLibm;
        platform.output_directory = config.output_directory.with_file_name("run-platform");
        let platform_result = run_native_expanded_training_v1(&platform, None).unwrap();
        assert_ne!(
            platform_result["actual_identity"]["state_sha256"],
            result["actual_identity"]["state_sha256"]
        );
        let manifest = fs::read_to_string(platform.output_directory.join("run.json")).unwrap();
        assert!(!manifest.contains("training_math"), "{manifest}");
        assert_eq!(
            result["actual_identity"]["state_sha256"],
            PORTABLE_PARALLEL_RUN_STATE_SHA256_V1
        );
    }

    /// The portable math covers the CPU update without the recovery loss,
    /// line (b) or E; a config that asks for more is refused before any work.
    #[test]
    fn portable_math_run_refuses_paths_it_does_not_cover() {
        let mut base = real_two_iteration_config_v1(
            "portable-math-refusals",
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cpu,
        );
        base.training_math = TrainingMathV1::PortableV1;
        base.validate_v1().unwrap();
        let refused = |config: NativeExpandedTrainingRunV1| {
            let error = config.validate_v1().unwrap_err();
            assert!(error.contains("portable training math"), "{error}");
        };
        let mut cuda = base.clone();
        cuda.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 0 };
        refused(cuda);
        let mut recovery = base.clone();
        recovery.loss_selection = ExpandedLossSelectionV1::GaeUniformKlRecoveryV1 {
            gamma: 1.0,
            lambda: 0.9,
            initial_adam_step: 32400,
            recovery: true,
            diagnostics: false,
        };
        refused(recovery);
        let mut e_supported = e_supported_run_config_v1("portable-math-refusals-e");
        e_supported.training_math = TrainingMathV1::PortableV1;
        refused(e_supported);
    }

    /// Every regular file under `directory`, by its path relative to it.
    fn files_under_v1(directory: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut files = std::collections::BTreeMap::new();
        let mut pending = vec![directory.to_path_buf()];
        while let Some(next) = pending.pop() {
            for entry in fs::read_dir(&next).unwrap() {
                let entry = entry.unwrap();
                if entry.file_type().unwrap().is_dir() {
                    pending.push(entry.path());
                } else {
                    let relative = entry.path().strip_prefix(directory).unwrap().to_path_buf();
                    files.insert(relative, fs::read(entry.path()).unwrap());
                }
            }
        }
        files
    }

    /// Stage 1's crash-state check (collab actor-learner design v1, section
    /// 2.6): a crash just before or just after any publication of a
    /// two-iteration run with parallel collection and preparation leaves only
    /// files the uninterrupted run publishes, with the same bytes apart from
    /// timing telemetry, plus staging debris; and resuming the crashed run
    /// reaches the uninterrupted run's final train state. Every case runs in
    /// the same output directory, so documents that name it compare equal.
    #[test]
    #[ignore = "slow: one crashed run and its resume per crash point; run before shipping a stage 1 change"]
    fn a_crash_at_any_publication_resumes_to_the_uninterrupted_result() {
        use crate::durable_publication_v1::crash_points_for_test_v1::{
            with_crash_point_v1, CrashPointV1,
        };
        let config = parallel_two_iteration_config_v1("crash-points");
        config.validate_v1().unwrap();
        let directory = config.output_directory.clone();
        let reference_directory = directory.with_file_name("uninterrupted");
        let _ = fs::remove_dir_all(&directory);
        let _ = fs::remove_dir_all(&reference_directory);
        let (reference, publications, crashed) = with_crash_point_v1(&directory, None, || {
            run_native_expanded_training_v1(&config, None)
        });
        let reference = reference.unwrap();
        assert!(!crashed);
        assert_eq!(reference["complete"], true);
        assert_eq!(reference["actual_identity"]["adam_step"], 2);
        fs::rename(&directory, &reference_directory).unwrap();
        let reference_files = files_under_v1(&reference_directory);
        // Each iteration publishes its two commands, two trajectories, the
        // collection, the update input, the checkpoint, the update and its
        // receipt; the run adds its plan and completion.
        assert!(publications >= 20, "{publications} publications");
        // Documents that carry timing telemetry, or the digest of one.
        let timed = [
            "collection.json",
            "update.json",
            "update-input.json",
            "complete.json",
            "completion.json",
        ];
        for index in 0..publications {
            for point in [CrashPointV1::BeforeFinal, CrashPointV1::AfterFinal] {
                let case = format!("publication {index} {point:?}");
                let (crashed_run, _, crashed) =
                    with_crash_point_v1(&directory, Some((index, point)), || {
                        run_native_expanded_training_v1(&config, None)
                    });
                assert!(crashed, "{case}: never reached");
                let error = crashed_run.unwrap_err();
                assert!(error.contains("injected crash"), "{case}: {error}");
                for (path, bytes) in files_under_v1(&directory) {
                    let name = path.file_name().unwrap().to_str().unwrap();
                    if name.starts_with('.') && name.contains(".stage") {
                        continue;
                    }
                    let expected = reference_files
                        .get(&path)
                        .unwrap_or_else(|| panic!("{case}: unexpected file {}", path.display()));
                    if name != "run.lock" && !timed.contains(&name) {
                        assert!(
                            bytes == *expected,
                            "{case}: {} differs from the uninterrupted run",
                            path.display()
                        );
                    }
                }
                let resumed = run_native_expanded_training_v1(&config, None)
                    .unwrap_or_else(|error| panic!("{case}: resume failed: {error}"));
                assert_eq!(resumed["complete"], true, "{case}");
                for field in ["state_sha256", "adam_step"] {
                    assert_eq!(
                        resumed["actual_identity"][field], reference["actual_identity"][field],
                        "{case}: {field}"
                    );
                }
                fs::remove_dir_all(&directory).unwrap();
            }
        }
        fs::remove_dir_all(&reference_directory).unwrap();
    }

    #[test]
    #[ignore = "requires a real GPU; explicit GPU execution only"]
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    fn loss_selection_reaches_a_real_two_iteration_cuda_run_receipt() {
        let config = real_two_iteration_config_v1(
            "cuda",
            ExpandedLossSelectionV1::GaeAdvantageValueV1 {
                gamma: 1.0,
                lambda: 0.9,
                entropy_coefficient: 0.0,
                pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
                pregame_announcement_step_scale: None,
            },
            ExpandedUpdateBackendV1::Cuda { device_ordinal: 0 },
        );
        config.validate_v1().unwrap();
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        assert_eq!(result["loss_identity"], "gae_advantage_value/v1");
        assert_eq!(
            last_update_loss_identity_v1(&result),
            "gae_advantage_value/v1"
        );
    }
}
