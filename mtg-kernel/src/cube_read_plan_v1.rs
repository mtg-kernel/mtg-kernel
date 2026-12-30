//! Full `mtg-kernel-cube-read-plan/v3` support for D5:
//! - Strict order-preserving validation of manifests, read plans, prep
//!   requests, prep results, frozen two-stage `panel.json` documents, and
//!   execution receipts (`READ-PLAN-v1` sections 1-6).
//! - Prep mode (`run_prep_request`, `run_prep_set_execution`,
//!   `accept_prep_execution`): drafts and builds without playing or writing a
//!   pod record, writes unit-keyed receipts in `exec-<e>/prep/` and
//!   `exec-<e>/execution.json`, supports retries (`prep_retry`) after an
//!   interrupted execution with byte-identical output verification, and
//!   handles the two-stage panel (`prep-panel` exemption + `panel.json`
//!   verification).
//! - Plan-set execution directories (`exec-<e>/records/pod-<pod_index>.json`,
//!   `exec-<e>/timing/pod-<pod_index>.jsonl`, `exec-<e>/execution.json`) with
//!   play-time redraft/rebuild verification before game 0, e=0 continuation on
//!   `terminal:watchdog`, and e=1 immediate `watchdog_stop`.
//! - Process-death supervisor (`PodProgressJournal`,
//!   `finalize_stopped_record_from_journal`, `supervise_plan_set_execution`,
//!   `CommandPodWorkerLauncher`) writing the stopped pod record and stop
//!   report from the last durable game prefix and closing `execution.json`
//!   with `ended = "interrupted"`.

mod attestation;
mod panel;
mod shakedown;
pub use panel::{
    assemble_dose_panel, assemble_dose_panel_from, dose_panel_draft_entry, extract_card_ids,
    validate_deal_constants, validate_dealer_pool, verify_dose_panel, DealSources, PanelDealer,
    PanelPrepEvidence, PanelUnitOutput, COMMON_DEAL_KEY, MAX_DECK_SIZE,
};
pub use shakedown::shakedown_entry_values;
use shakedown::RestartKind;

use crate::card_def::CARD_DEFS;
use crate::cube_draft_v1::{
    game_seed, pod_game_seats, pod_pairings, CubePool, Deck, DraftRecord, GameEnd, PickRecord,
    DECK_CARDS, DRAFT_RECORD_SCHEMA, POOL_CARDS, ROUNDS, SEATS,
};
use crate::cube_owner_view_v1::{
    load_real_checkpoint_v1, LearnedCheckpointSeats, OwnerViewSeatFactory,
};
use crate::cube_pod_runner_v1::{
    build_seed_for_chair, collect_halts_and_stop, execute_game_tasks_with_options, expect_array,
    expect_bool, expect_object_keys, expect_opt_str, expect_opt_u64, expect_str, expect_u64,
    is_pilot_sample_game, is_sha256_hex, is_valid_token, refuse_by_name_storage, seed, seed_keyed,
    validate_pod_record_json, AttemptRecord, AttemptTiming, BuilderKind, BuilderPin, BuilderRef,
    ChairRecord, ChairRole, DealtOrigin, DeckRecord, DeckSource, ExecOptions, GameCompleteHook,
    GameRole, GameSampleContribution, GameTask, JsonParser, OrderedJson, PairedBuildKind,
    PairedBuildRecord, PilotInfo, PilotKind, PodCaps, PodGameRecord, PodPilotSample, PodPins,
    PodRecord, PodRecordVersion, PodRunnerError, PodSeeds, PodStatus, PodUse, SeatKind, SeatRef,
    SeatRule, SeedPart, StopAttemptReport, StopReport, A2_GAME_CAPS, A2_MAX_STACK_OBJECTS,
    DEFAULT_WATCHDOG_SECONDS, POD_RECORD_SCHEMA_V4, READ_MAX_REPLAYS, WATCHDOG_STOP_KIND,
};
use crate::cube_seat_v1::{
    canonical_deck, run_seat_draft, BuildRows, DecisionKind, DecisionRow, GamePilot, HandRule,
    SeatBuilder, SeatPicker, StatedSeatBuilder, UniformFourStepBuilder, UniformSeatPicker,
    M4_INTERFACES_VERSION, M4_INTERFACES_VERSION_V4, UNIFORM_SAMPLER_ID,
};
use crate::cube_training_driver_v1::{CubeTableV1, ReadWindow, TripwireFiring};
use crate::state::SplitMix64;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;

/// Frozen schema tag of `mtg-kernel-cube-read-plan/v3` files.
pub const READ_PLAN_SCHEMA: &str = "mtg-kernel-cube-read-plan/v3";
/// Number of units in a production frozen panel (`[0, 32)`).
pub const PANEL_UNITS_END: u64 = 32;

// ---------------------------------------------------------------------------
// Canonical JSON serialization (`READ-PLAN-v1` section 1)
// ---------------------------------------------------------------------------

/// Lowercase 64-hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn escape_non_ascii_json(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        let code = ch as u32;
        if code < 0x80 {
            out.push(ch);
        } else if code <= 0xFFFF {
            let _ = write!(out, "\\u{code:04x}");
        } else {
            let mut buf = [0u16; 2];
            for unit in ch.encode_utf16(&mut buf) {
                let _ = write!(out, "\\u{unit:04x}");
            }
        }
    }
    out
}

/// Serializes `value` as canonical UTF-8 JSON matching Python's
/// `json.dumps(doc, indent=2, ensure_ascii=True) + "\n"` with LF line endings.
pub fn to_canonical_pretty_json<T: Serialize>(value: &T) -> Result<String, PodRunnerError> {
    let raw = serde_json::to_string_pretty(value).map_err(|error| {
        PodRunnerError::InvalidPlan(format!("JSON serialization error: {error}"))
    })?;
    let mut escaped = escape_non_ascii_json(&raw);
    escaped.push('\n');
    Ok(escaped)
}

/// Serializes `value` as compact UTF-8 JSON matching Python's
/// `json.dumps(doc, separators=(",", ":"), ensure_ascii=True)` (no trailing LF).
pub fn to_canonical_compact_json<T: Serialize + ?Sized>(
    value: &T,
) -> Result<String, PodRunnerError> {
    let raw = serde_json::to_string(value).map_err(|error| {
        PodRunnerError::InvalidPlan(format!("JSON serialization error: {error}"))
    })?;
    Ok(escape_non_ascii_json(&raw))
}

/// Computes `plan_set_sha256` from a manifest's `plans` array
/// (`sha256(json.dumps(plans, separators=(",", ":"), ensure_ascii=True))`).
pub fn compute_plan_set_sha256(entries: &[ManifestEntry]) -> Result<String, PodRunnerError> {
    let compact = to_canonical_compact_json(entries)?;
    Ok(sha256_hex(compact.as_bytes()))
}

fn write_new_bytes(path: &Path, bytes: &[u8]) -> Result<(), PodRunnerError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", parent.display())))?;
    }
    let mut file = File::create_new(path)
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display())))?;
    file.write_all(bytes)
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display())))?;
    file.sync_all()
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display())))?;
    Ok(())
}

fn write_timing_jsonl(path: &Path, timings: &[AttemptTiming]) -> Result<(), PodRunnerError> {
    let mut buf = String::new();
    for entry in timings {
        let line = to_canonical_compact_json(entry)?;
        buf.push_str(&line);
        buf.push('\n');
    }
    write_new_bytes(path, buf.as_bytes())
}

// ---------------------------------------------------------------------------
// Seat factory (pluggable pickers and builders; uniform/stated built in)
// ---------------------------------------------------------------------------

/// Resolves declared plan/prep picker and builder references into executable
/// [`SeatPicker`] and [`SeatBuilder`] instances.
pub trait SeatFactory: Sync {
    fn make_picker(&self, seat: &SeatRef) -> Result<Box<dyn SeatPicker>, PodRunnerError>;
    fn make_builder(&self, builder: &BuilderRef) -> Result<Box<dyn SeatBuilder>, PodRunnerError>;
}

/// Built-in factory supporting `uniform` pickers and `uniform`/`stated`
/// builders. Learned checkpoints are wired by D6 via a custom [`SeatFactory`].
#[derive(Debug, Clone, Copy, Default)]
pub struct UniformSeatFactory;

impl SeatFactory for UniformSeatFactory {
    fn make_picker(&self, seat: &SeatRef) -> Result<Box<dyn SeatPicker>, PodRunnerError> {
        match seat.kind {
            SeatKind::Uniform => {
                if seat.pin.is_some() {
                    return Err(PodRunnerError::InvalidPlan(
                        "uniform picker must have pin == null".to_owned(),
                    ));
                }
                Ok(Box::new(UniformSeatPicker))
            }
            SeatKind::Learned => Err(PodRunnerError::InvalidPlan(format!(
                "learned picker {:?} requires a checkpoint-capable SeatFactory",
                seat.pin
            ))),
            SeatKind::Stated => Err(PodRunnerError::InvalidPlan(
                "stated picker is not supported by UniformSeatFactory".to_owned(),
            )),
        }
    }

    fn make_builder(&self, builder: &BuilderRef) -> Result<Box<dyn SeatBuilder>, PodRunnerError> {
        match builder.kind {
            BuilderKind::Uniform => {
                if builder.pin.is_some() {
                    return Err(PodRunnerError::InvalidPlan(
                        "uniform builder must have pin == null".to_owned(),
                    ));
                }
                Ok(Box::new(UniformFourStepBuilder))
            }
            BuilderKind::Stated => {
                if builder.pin.is_some() {
                    return Err(PodRunnerError::InvalidPlan(
                        "stated builder must have pin == null".to_owned(),
                    ));
                }
                Ok(Box::new(StatedSeatBuilder))
            }
            BuilderKind::Learned => Err(PodRunnerError::InvalidPlan(format!(
                "learned builder {:?} requires a checkpoint-capable SeatFactory",
                builder.pin
            ))),
            BuilderKind::Dealt => Err(PodRunnerError::InvalidPlan(
                "dealt decks are not rebuilt via SeatBuilder".to_owned(),
            )),
        }
    }
}

/// Resolves mixed learned, uniform and stated seats by their declared state pins.
#[derive(Default)]
pub struct CheckpointSeatFactory {
    checkpoints: BTreeMap<String, LearnedCheckpointSeats>,
}

impl CheckpointSeatFactory {
    pub fn load(
        &mut self,
        path: &Path,
        pin: &str,
        table: &CubeTableV1,
        threads: usize,
    ) -> Result<(), String> {
        if !is_sha256_hex(pin) || self.checkpoints.contains_key(pin) {
            return Err(format!("invalid or repeated checkpoint state pin {pin:?}"));
        }
        let (header, seats) = load_real_checkpoint_v1(path, table, threads)?;
        if header.state_sha256 != pin {
            return Err(format!(
                "checkpoint {}: expected state {pin}, got {}",
                path.display(),
                header.state_sha256
            ));
        }
        self.checkpoints.insert(pin.to_owned(), seats);
        Ok(())
    }

    fn resolve(&self, pin: Option<&str>) -> Result<&LearnedCheckpointSeats, PodRunnerError> {
        pin.and_then(|p| self.checkpoints.get(p))
            .ok_or_else(|| plan_err(format!("no loaded checkpoint for state pin {pin:?}")))
    }
}

impl SeatFactory for CheckpointSeatFactory {
    fn make_picker(&self, seat: &SeatRef) -> Result<Box<dyn SeatPicker>, PodRunnerError> {
        if seat.kind == SeatKind::Learned {
            return Ok(self.resolve(seat.pin.as_deref())?.make_learned_picker());
        }
        UniformSeatFactory.make_picker(seat)
    }

    fn make_builder(&self, builder: &BuilderRef) -> Result<Box<dyn SeatBuilder>, PodRunnerError> {
        if builder.kind == BuilderKind::Learned {
            let Some(BuilderPin::Checkpoint(pin)) = &builder.pin else {
                return Err(plan_err("learned builder requires a checkpoint state pin"));
            };
            return Ok(self.resolve(Some(pin))?.make_learned_builder());
        }
        UniformSeatFactory.make_builder(builder)
    }
}

// ---------------------------------------------------------------------------
// Read-plan, prep, manifest, panel and receipt types (`READ-PLAN-v1`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanFamily {
    Aa,
    A,
    AEarly,
    SizeA,
    SizeAEarly,
    AOne,
    AEarlyOne,
    AAll,
    AEarlyAll,
    B,
    C,
    SizeB,
    SizeC,
    Dose,
    D13,
}

impl PlanFamily {
    pub fn from_str_name(text: &str) -> Option<Self> {
        match text {
            "aa" => Some(PlanFamily::Aa),
            "a" => Some(PlanFamily::A),
            "a_early" => Some(PlanFamily::AEarly),
            "size_a" => Some(PlanFamily::SizeA),
            "size_a_early" => Some(PlanFamily::SizeAEarly),
            "a_one" => Some(PlanFamily::AOne),
            "a_early_one" => Some(PlanFamily::AEarlyOne),
            "a_all" => Some(PlanFamily::AAll),
            "a_early_all" => Some(PlanFamily::AEarlyAll),
            "b" => Some(PlanFamily::B),
            "c" => Some(PlanFamily::C),
            "size_b" => Some(PlanFamily::SizeB),
            "size_c" => Some(PlanFamily::SizeC),
            "dose" => Some(PlanFamily::Dose),
            "d13" => Some(PlanFamily::D13),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            PlanFamily::Aa => "aa",
            PlanFamily::A => "a",
            PlanFamily::AEarly => "a_early",
            PlanFamily::SizeA => "size_a",
            PlanFamily::SizeAEarly => "size_a_early",
            PlanFamily::AOne => "a_one",
            PlanFamily::AEarlyOne => "a_early_one",
            PlanFamily::AAll => "a_all",
            PlanFamily::AEarlyAll => "a_early_all",
            PlanFamily::B => "b",
            PlanFamily::C => "c",
            PlanFamily::SizeB => "size_b",
            PlanFamily::SizeC => "size_c",
            PlanFamily::Dose => "dose",
            PlanFamily::D13 => "d13",
        }
    }

    pub const fn has_prep(self) -> bool {
        matches!(
            self,
            PlanFamily::B
                | PlanFamily::C
                | PlanFamily::SizeB
                | PlanFamily::SizeC
                | PlanFamily::Dose
                | PlanFamily::D13
        )
    }

    pub const fn has_dealt(self) -> bool {
        self.has_prep()
    }

    pub const fn is_a_mirror(self) -> bool {
        matches!(
            self,
            PlanFamily::Aa
                | PlanFamily::A
                | PlanFamily::AEarly
                | PlanFamily::SizeA
                | PlanFamily::SizeAEarly
        )
    }

    pub const fn is_one_seat(self) -> bool {
        matches!(self, PlanFamily::AOne | PlanFamily::AEarlyOne)
    }

    pub const fn is_all_learned(self) -> bool {
        matches!(self, PlanFamily::AAll | PlanFamily::AEarlyAll)
    }

    pub const fn is_panel_family(self) -> bool {
        matches!(self, PlanFamily::Dose | PlanFamily::D13)
    }

    pub fn expected_use(self, namespace: &str) -> PodUse {
        if namespace == "test" {
            return PodUse::Test;
        }
        match self {
            PlanFamily::Aa
            | PlanFamily::A
            | PlanFamily::AEarly
            | PlanFamily::AOne
            | PlanFamily::AEarlyOne
            | PlanFamily::AAll
            | PlanFamily::AEarlyAll => PodUse::ReadA,
            PlanFamily::SizeA | PlanFamily::SizeAEarly | PlanFamily::SizeB | PlanFamily::SizeC => {
                PodUse::Sizing
            }
            PlanFamily::B => PodUse::ReadB,
            PlanFamily::C | PlanFamily::D13 => PodUse::PairedBuild,
            PlanFamily::Dose => PodUse::Dose,
        }
    }

    pub fn is_valid_namespace(self, namespace: &str) -> bool {
        if namespace == "test" {
            return true;
        }
        match self {
            PlanFamily::Aa => namespace == "read-d8-aa",
            PlanFamily::A => namespace == "read-gate-a",
            PlanFamily::AEarly => namespace == "read-early-a",
            PlanFamily::SizeA => namespace == "size-gate-a",
            PlanFamily::SizeAEarly => namespace == "size-early-a",
            PlanFamily::AOne => namespace == "read-gate-a-one",
            PlanFamily::AEarlyOne => namespace == "read-early-a-one",
            PlanFamily::AAll => namespace == "read-gate-a-all",
            PlanFamily::AEarlyAll => namespace == "read-early-a-all",
            PlanFamily::B => namespace == "read-gate-b",
            PlanFamily::C => namespace == "read-gate-c",
            PlanFamily::SizeB => namespace == "size-gate-b",
            PlanFamily::SizeC => namespace == "size-gate-c",
            PlanFamily::Dose => matches!(namespace, "dose-d8" | "dose-m5"),
            PlanFamily::D13 => namespace == "panel-k1",
        }
    }

    pub fn expected_seed_namespaces(self, namespace: &str) -> (&str, &str) {
        if namespace == "test" {
            return ("test", "test");
        }
        match self {
            PlanFamily::AOne | PlanFamily::AAll => ("read-gate-a", namespace),
            PlanFamily::AEarlyOne | PlanFamily::AEarlyAll => ("read-early-a", namespace),
            PlanFamily::B | PlanFamily::C => ("read-gate-pools", "read-gate-pools"),
            _ => (namespace, namespace),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepFamily {
    #[serde(rename = "b_c")]
    BC,
    B,
    C,
    SizeB,
    SizeC,
    Dose,
    D13,
}

impl PrepFamily {
    pub fn from_str_name(text: &str) -> Option<Self> {
        match text {
            "b_c" => Some(PrepFamily::BC),
            "b" => Some(PrepFamily::B),
            "c" => Some(PrepFamily::C),
            "size_b" => Some(PrepFamily::SizeB),
            "size_c" => Some(PrepFamily::SizeC),
            "dose" => Some(PrepFamily::Dose),
            "d13" => Some(PrepFamily::D13),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            PrepFamily::BC => "b_c",
            PrepFamily::B => "b",
            PrepFamily::C => "c",
            PrepFamily::SizeB => "size_b",
            PrepFamily::SizeC => "size_c",
            PrepFamily::Dose => "dose",
            PrepFamily::D13 => "d13",
        }
    }

    pub const fn is_panel_family(self) -> bool {
        matches!(self, PrepFamily::Dose | PrepFamily::D13)
    }

    pub fn is_valid_namespace(self, namespace: &str) -> bool {
        if namespace == "test" {
            return true;
        }
        match self {
            PrepFamily::BC => namespace == "read-gate-pools",
            PrepFamily::B | PrepFamily::C => false,
            PrepFamily::SizeB => namespace == "size-gate-b",
            PrepFamily::SizeC => namespace == "size-gate-c",
            PrepFamily::Dose => matches!(namespace, "dose-d8" | "dose-m5"),
            PrepFamily::D13 => namespace == "panel-k1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkKind {
    Dose,
    Pilot,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanMark {
    pub kind: MarkKind,
    pub label: String,
    pub ordinal: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanInputs {
    pub pool_sha256: Option<String>,
    pub constants_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanChair {
    pub chair: u8,
    pub role: ChairRole,
    pub picker: SeatRef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeckRow {
    Candidate,
    Stated,
    Current,
    Initial,
    #[serde(rename = "b1_last")]
    B1Last,
    #[serde(rename = "k1_last")]
    K1Last,
    Opponent,
}

impl DeckRow {
    pub fn from_str_name(text: &str) -> Option<Self> {
        match text {
            "candidate" => Some(DeckRow::Candidate),
            "stated" => Some(DeckRow::Stated),
            "current" => Some(DeckRow::Current),
            "initial" => Some(DeckRow::Initial),
            "b1_last" => Some(DeckRow::B1Last),
            "k1_last" => Some(DeckRow::K1Last),
            "opponent" => Some(DeckRow::Opponent),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            DeckRow::Candidate => "candidate",
            DeckRow::Stated => "stated",
            DeckRow::Current => "current",
            DeckRow::Initial => "initial",
            DeckRow::B1Last => "b1_last",
            DeckRow::K1Last => "k1_last",
            DeckRow::Opponent => "opponent",
        }
    }

    pub const fn expected_build_index(self) -> Option<u8> {
        match self {
            DeckRow::Candidate
            | DeckRow::Current
            | DeckRow::Initial
            | DeckRow::B1Last
            | DeckRow::K1Last => Some(0),
            DeckRow::Stated => Some(1),
            DeckRow::Opponent => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanDeck {
    pub deck: u32,
    pub source: DeckSource,
    pub chair: Option<u8>,
    pub build: Option<u8>,
    pub builder: BuilderRef,
    pub cards: Option<Vec<u16>>,
    pub dealt: Option<DealtOrigin>,
    pub row: DeckRow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanGame {
    pub game: u32,
    pub group: u32,
    pub role: GameRole,
    pub pairing: Option<u8>,
    pub decks: [u32; 2],
    pub chairs: [Option<u8>; 2],
    pub seat_rule: SeatRule,
    pub game_seed: u64,
    pub episode: u64,
}

/// Complete frozen `mtg-kernel-cube-read-plan/v3` plan document (24 keys in
/// section 2 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPlanV1 {
    pub schema: String,
    pub interfaces: String,
    pub family: PlanFamily,
    #[serde(rename = "use")]
    pub pod_use: PodUse,
    pub namespace: String,
    pub run: String,
    pub unit: u64,
    pub pod_index: u64,
    pub mirror: Option<u8>,
    pub mirror_pods: Option<[u64; 2]>,
    pub rotation: Option<u8>,
    pub mark: Option<PlanMark>,
    pub seeds: PodSeeds,
    pub pins: PodPins,
    pub pilot: PilotInfo,
    pub caps: PodCaps,
    pub seat_rule: SeatRule,
    pub inputs: PlanInputs,
    pub prep_sha256: Option<String>,
    pub chairs: Vec<PlanChair>,
    pub pools: Option<Vec<Vec<u16>>>,
    pub decks: Vec<PlanDeck>,
    pub games: Vec<PlanGame>,
    pub paired_builds: Vec<PairedBuildRecord>,
}

fn preflight_learned_seats<'a>(
    seats: &dyn SeatFactory,
    chairs: &[PlanChair],
    builders: impl Iterator<Item = &'a BuilderRef>,
) -> Result<(), PodRunnerError> {
    for chair in chairs {
        if chair.picker.kind == SeatKind::Learned {
            seats.make_picker(&chair.picker)?;
        }
    }
    for builder in builders {
        if builder.kind == BuilderKind::Learned {
            seats.make_builder(builder)?;
        }
    }
    Ok(())
}

impl ReadPlanV1 {
    /// Resolve every required checkpoint before publishing execution artifacts.
    pub fn preflight_seats(&self, seats: &dyn SeatFactory) -> Result<(), PodRunnerError> {
        preflight_learned_seats(seats, &self.chairs, self.decks.iter().map(|d| &d.builder))
    }
}

/// One declared build inside a [`PrepRequest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepBuildSpec {
    pub chair: u8,
    pub build: u8,
    pub builder: BuilderRef,
    pub row: DeckRow,
}

/// Prep request written by the planner (`requests/unit-<unit>.json`, 10 keys
/// in `READ-PLAN-v1` section 4 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepRequest {
    pub schema: String,
    pub kind: String,
    pub family: PrepFamily,
    pub namespace: String,
    pub run: String,
    pub unit: u64,
    pub seeds: PodSeeds,
    pub pins: PodPins,
    pub chairs: Vec<PlanChair>,
    pub builds: Vec<PrepBuildSpec>,
}

/// One built deck inside a [`PrepResult`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepBuildResult {
    pub chair: u8,
    pub build: u8,
    pub builder: BuilderRef,
    pub row: DeckRow,
    pub build_seed: u64,
    pub cards: Vec<u16>,
}

/// Prep result written by D5 (`exec-<e>/prep/unit-<unit>.json`, 5 keys in
/// `READ-PLAN-v1` section 4 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PrepResult {
    pub schema: &'static str,
    pub kind: &'static str,
    pub request_sha256: String,
    pub draft: DraftRecord,
    pub builds: Vec<PrepBuildResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManifestKind {
    Plans,
    Prep,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPodEntry {
    pub pod_index: u64,
    pub file: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestUnitEntry {
    pub unit: u64,
    pub file: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ManifestEntry {
    Pod(ManifestPodEntry),
    Unit(ManifestUnitEntry),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionReason {
    First,
    WatchdogRerun,
    PrepRetry,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestExecutionEntry {
    pub execution: u64,
    pub reason: ExecutionReason,
    pub expired_games: Vec<[u64; 2]>,
    pub binary: String,
    pub platform: String,
    /// Read plan v2 adds claim_id as key 6 of live prep execution entries, after platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claim_id: Option<String>,
}

/// Set manifest (`manifest.json`, 19 keys in `READ-PLAN-v1` section 5 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetManifest {
    pub schema: String,
    pub kind: ManifestKind,
    pub family: String,
    pub namespace: String,
    pub run: String,
    pub set: String,
    pub interfaces: String,
    pub declaration_sha256: String,
    pub look: Option<u8>,
    pub units: [u64; 2],
    pub reserved: Option<[u64; 2]>,
    pub pools_with: Option<String>,
    pub panel_sha256: Option<String>,
    pub prep_set: Option<String>,
    pub replaces: Option<String>,
    pub retired: Vec<[u64; 2]>,
    pub plans: Vec<ManifestEntry>,
    pub plan_set_sha256: String,
    pub executions: Vec<ManifestExecutionEntry>,
}

// D7 namespaces each reader fixture's auxiliary sets under fx-...-d0 or
// fx-...-d15 within test/v1. Production sets live directly under their run.
fn fixture_set_parts<'a>(namespace: &str, set: &'a str) -> Option<(&'a str, &'a str)> {
    if namespace != "test" || !set.starts_with("fx-") {
        return None;
    }
    if set.ends_with("-d0") || set.ends_with("-d15") {
        return Some((set, ""));
    }
    ["-d0-", "-d15-"].iter().find_map(|binding| {
        let boundary = set.find(binding)? + binding.len() - 1;
        Some((&set[..boundary], &set[boundary + 1..]))
    })
}

fn is_prep_panel_set(kind: ManifestKind, namespace: &str, set: &str) -> bool {
    let name = fixture_set_parts(namespace, set).map_or(set, |(_, suffix)| suffix);
    kind == ManifestKind::Prep && (name == "prep-panel" || name.starts_with("prep-panel-restart-"))
}

impl SetManifest {
    /// Returns `true` iff this set is the stage-1 `prep-panel` set (or a
    /// restart of it), which is exempt from pinned-panel checks.
    pub fn is_prep_panel(&self) -> bool {
        is_prep_panel_set(self.kind, &self.namespace, &self.set)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanExecutionEnded {
    Complete,
    WatchdogStop,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionRecordEntry {
    pub pod_index: u64,
    pub sha256: String,
    pub status: PodStatus,
}

/// Plan-set execution receipt (`exec-<e>/execution.json`, 6 keys in
/// `READ-PLAN-v1` section 5 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanExecutionReceipt {
    pub execution: u64,
    pub plan_set_sha256: String,
    pub binary: String,
    pub platform: String,
    pub ended: PlanExecutionEnded,
    pub records: Vec<ExecutionRecordEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepExecutionEnded {
    Complete,
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepOutputEntry {
    pub unit: u64,
    pub sha256: String,
    pub status: String,
}

/// Prep-set execution receipt (`exec-<e>/execution.json`, 6 keys in
/// `READ-PLAN-v1` section 5 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepExecutionReceipt {
    pub execution: u64,
    pub plan_set_sha256: String,
    pub binary: String,
    pub platform: String,
    pub ended: PrepExecutionEnded,
    pub outputs: Vec<PrepOutputEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelPrepOutput {
    pub unit: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelDraftEntry {
    pub unit: u64,
    pub seeds: PodSeeds,
    pub pools: Vec<Vec<u16>>,
    pub opponents: Vec<PlanDeck>,
    pub games: Vec<PlanGame>,
    pub built: Option<Vec<PlanDeck>>,
}

/// Stage-2 frozen panel document (`<root>/<namespace>/<run>/panel/panel.json`,
/// 11 keys in `READ-PLAN-v1` section 5 order).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelDocument {
    pub schema: String,
    pub kind: String,
    pub namespace: String,
    pub run: String,
    pub units: [u64; 2],
    pub inputs: PlanInputs,
    pub pins: PodPins,
    pub prep_set_sha256: String,
    pub prep_execution: u64,
    pub prep_outputs: Vec<PanelPrepOutput>,
    pub drafts: Vec<PanelDraftEntry>,
}

/// Runtime pin expectations checked by D5 before drafting or playing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimePins {
    pub binary: String,
    pub cube_list: String,
    pub fence_record: String,
    pub card_index: String,
    pub cube_table: String,
    pub pool_sha256: Option<String>,
    pub constants_sha256: Option<String>,
}

/// Records repository and exact D0.3b shakedown manifest pin for a D8 restart.
#[derive(Debug, Clone)]
pub struct ShakedownManifestPin {
    pub path: PathBuf,
    pub sha256: String,
    pub records_repo: PathBuf,
}

/// Runtime verification context supplied by the launcher/caller.
#[derive(Debug, Clone)]
pub struct RuntimeVerification {
    pub pins: RuntimePins,
    pub platform: String,
    pub host: String,
    /// Exact bytes of the A6 declaration file (or test binding file in `test`).
    pub declaration_bytes: Vec<u8>,
    /// Pinned panel digest for `dose` and `d13` sets other than `prep-panel`.
    pub pinned_panel_sha256: Option<String>,
    /// Required for dose-d8 and read-d8-aa runs after v1.
    pub shakedown_manifest: Option<ShakedownManifestPin>,
    /// Required for every dose-m5 execution, v1 included (PR4 round A2 finding
    /// 5): set only by the M5 launcher, after admission has verified the set's
    /// `m5_read_set` entry and, for a restart lineage, its signed restart entry.
    pub m5_binding: Option<M5BindingContext>,
}

/// The M5 context of one dose-m5 set, verified by the M5 launcher before its
/// execution: the set it binds and whether its lineage is a signed restart.
/// The generic launch guard checks it names exactly the set being executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct M5BindingContext {
    pub run: String,
    pub set: String,
    pub plan_set_sha256: String,
    /// `v<n>` with n >= 2: the lineage's signed restart entry was verified.
    pub restart_authorized: bool,
    /// PR4 round B2 (Neon advisory): the deep provenance check of the set's
    /// pinned panel, which only [`verified_m5_panel`] makes; a dose-m5 set with
    /// a panel executes only with it (None for a set without a panel).
    pub verified_panel: Option<VerifiedM5Panel>,
}

/// PR4 round B2 (Neon advisory): proof that a dose-m5 panel passed the deep
/// provenance check ([`verify_m5_panel_pin`]: its seeds, pools, opponents and
/// games rebuilt from its accepted prep-panel evidence and the dealer's
/// documents, and compared whole). Only [`verified_m5_panel`] makes one, so
/// every library caller that executes a dose-m5 set with a panel has made
/// that check, never the digest check alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedM5Panel {
    panel_sha256: String,
}

impl VerifiedM5Panel {
    /// The panel digest the check verified.
    pub fn panel_sha256(&self) -> &str {
        &self.panel_sha256
    }
}

/// The M5 dose namespace: v3 records, sample denominator 16, and the M5
/// launcher's own bindings, acceptance and history rules (PR4).
pub fn m5_namespace(namespace: &str) -> bool {
    namespace == "dose-m5"
}

// ---------------------------------------------------------------------------
// OrderedJson decoding helpers (strict order, integer bounds, no floats)
// ---------------------------------------------------------------------------

fn plan_err(msg: impl Into<String>) -> PodRunnerError {
    PodRunnerError::InvalidPlan(msg.into())
}

fn d8_namespace(namespace: &str) -> bool {
    matches!(namespace, "dose-d8" | "read-d8-aa")
}

/// RP v3's run, reservation and restart rules (changes 1 and 2): D8's two
/// namespaces, and `dose-m5`, to which D11.5 and D11.8 extend them (M5
/// rulings, 2026-12-08 02:11Z item 5). The D0.3b shakedown-manifest binding
/// stays D8's own ([`d8_namespace`]); a dose-m5 set is bound by its
/// M5-MANIFEST.md entry, which the M5 launcher checks.
fn restart_namespace(namespace: &str) -> bool {
    d8_namespace(namespace) || namespace == "dose-m5"
}

/// The dose namespaces, whose run `v<n>` owns the panel units
/// `[32(n - 1), 32n)`.
fn dose_namespace(namespace: &str) -> bool {
    matches!(namespace, "dose-d8" | "dose-m5")
}

/// The highest dose ordinal of a namespace: D8 reads four marks in `b1`; M5
/// reads four in each of B1, K1 and K2 (ruling 4: zero-based ordinals in B1,
/// K1, K2 order, four per phase for every f in [0.5, 4]).
fn last_dose_ordinal(namespace: &str) -> u64 {
    if namespace == "dose-m5" {
        11
    } else {
        3
    }
}

fn positive_decimal(text: &str) -> Option<u64> {
    if text.starts_with('0') || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn d8_run_number(run: &str) -> Option<u64> {
    positive_decimal(run.strip_prefix('v')?)
}

fn valid_read_run(namespace: &str, run: &str) -> bool {
    match namespace {
        "test" => is_valid_token(run),
        ns if restart_namespace(ns) => d8_run_number(run).is_some(),
        _ => run == "v1",
    }
}

fn dose_panel_range(run: &str) -> Option<[u64; 2]> {
    let end = d8_run_number(run)?.checked_mul(PANEL_UNITS_END)?;
    Some([end - PANEL_UNITS_END, end])
}

fn validate_dose_unit(namespace: &str, run: &str, unit: u64) -> Result<(), PodRunnerError> {
    if dose_namespace(namespace)
        && !dose_panel_range(run).is_some_and(|[first, end]| (first..end).contains(&unit))
    {
        return Err(plan_err(format!(
            "unit {unit} is outside the {run} dose panel"
        )));
    }
    Ok(())
}

fn common_opponent_key(namespace: &str, unit: u64, chair: usize, slot: u64) -> DealtOrigin {
    const FUNCTION: &str = "cube_deal_common_v1";
    DealtOrigin {
        function: FUNCTION.to_owned(),
        key: serde_json::json!([FUNCTION, namespace, unit, chair, slot]),
    }
}

fn expect_u8(value: &OrderedJson, path: &str) -> Result<u8, String> {
    let n = expect_u64(value, path)?;
    u8::try_from(n).map_err(|_| format!("{path}: integer {n} exceeds u8"))
}

fn expect_opt_u8(value: &OrderedJson, path: &str) -> Result<Option<u8>, String> {
    expect_opt_u64(value, path)?
        .map(|n| u8::try_from(n).map_err(|_| format!("{path}: integer {n} exceeds u8")))
        .transpose()
}

fn expect_u16(value: &OrderedJson, path: &str) -> Result<u16, String> {
    let n = expect_u64(value, path)?;
    u16::try_from(n).map_err(|_| format!("{path}: integer {n} exceeds u16"))
}

fn expect_u32(value: &OrderedJson, path: &str) -> Result<u32, String> {
    let n = expect_u64(value, path)?;
    u32::try_from(n).map_err(|_| format!("{path}: integer {n} exceeds u32"))
}

fn expect_sha256<'a>(value: &'a OrderedJson, path: &str) -> Result<&'a str, String> {
    let text = expect_str(value, path)?;
    if !is_sha256_hex(text) {
        return Err(format!(
            "{path}: expected 64-hex sha256 string, got {text:?}"
        ));
    }
    Ok(text)
}

fn expect_opt_sha256<'a>(value: &'a OrderedJson, path: &str) -> Result<Option<&'a str>, String> {
    match expect_opt_str(value, path)? {
        None => Ok(None),
        Some(text) => {
            if !is_sha256_hex(text) {
                return Err(format!(
                    "{path}: expected 64-hex sha256 string, got {text:?}"
                ));
            }
            Ok(Some(text))
        }
    }
}

fn ordered_to_value(value: &OrderedJson) -> Result<Value, String> {
    match value {
        OrderedJson::Null => Ok(Value::Null),
        OrderedJson::Bool(b) => Ok(Value::Bool(*b)),
        OrderedJson::U64(n) => Ok(Value::from(*n)),
        OrderedJson::I64(n) => Ok(Value::from(*n)),
        OrderedJson::F64 => {
            Err("floating-point numbers are forbidden in read-plan JSON".to_owned())
        }
        OrderedJson::Str(s) => Ok(Value::String(s.clone())),
        OrderedJson::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(ordered_to_value(item)?);
            }
            Ok(Value::Array(out))
        }
        OrderedJson::Object(entries) => {
            let mut map = serde_json::Map::new();
            for (k, v) in entries {
                map.insert(k.clone(), ordered_to_value(v)?);
            }
            Ok(Value::Object(map))
        }
    }
}

fn parse_seeds_v1(value: &OrderedJson, path: &str) -> Result<PodSeeds, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "draft_seed",
            "pod_seed",
            "league_seed",
            "draft_seed_namespace",
            "pod_seed_namespace",
        ],
    )?;
    let draft_seed = expect_u64(&entries[0].1, &format!("{path}.draft_seed"))?;
    let pod_seed = expect_u64(&entries[1].1, &format!("{path}.pod_seed"))?;
    let league_seed = expect_opt_u64(&entries[2].1, &format!("{path}.league_seed"))?;
    if league_seed.is_some() {
        return Err(format!(
            "{path}.league_seed: must be null in every mtg-kernel-cube-read-plan/v3 family"
        ));
    }
    let d_ns = expect_str(&entries[3].1, &format!("{path}.draft_seed_namespace"))?;
    let p_ns = expect_str(&entries[4].1, &format!("{path}.pod_seed_namespace"))?;
    if !is_valid_token(d_ns) || !is_valid_token(p_ns) {
        return Err(format!("{path}: seed namespaces must match [a-z0-9-]+"));
    }
    Ok(PodSeeds::for_read(
        draft_seed,
        pod_seed,
        league_seed,
        d_ns,
        p_ns,
    ))
}

fn parse_pins_non_null(value: &OrderedJson, path: &str) -> Result<PodPins, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "binary",
            "cube_list",
            "fence_record",
            "card_index",
            "cube_table",
        ],
    )?;
    Ok(PodPins {
        binary: Some(expect_sha256(&entries[0].1, &format!("{path}.binary"))?.to_owned()),
        cube_list: Some(expect_sha256(&entries[1].1, &format!("{path}.cube_list"))?.to_owned()),
        fence_record: Some(
            expect_sha256(&entries[2].1, &format!("{path}.fence_record"))?.to_owned(),
        ),
        card_index: Some(expect_sha256(&entries[3].1, &format!("{path}.card_index"))?.to_owned()),
        cube_table: Some(expect_sha256(&entries[4].1, &format!("{path}.cube_table"))?.to_owned()),
    })
}

fn parse_pilot_v1(value: &OrderedJson, path: &str) -> Result<PilotInfo, String> {
    let entries = expect_object_keys(value, path, &["kind", "pin", "decoding"])?;
    let kind_str = expect_str(&entries[0].1, &format!("{path}.kind"))?;
    let pin = expect_opt_sha256(&entries[1].1, &format!("{path}.pin"))?.map(str::to_owned);
    let decoding = expect_str(&entries[2].1, &format!("{path}.decoding"))?.to_owned();
    let kind = match kind_str {
        "uniform" => {
            if pin.is_some() {
                return Err(format!("{path}.pin: must be null for uniform pilot"));
            }
            if decoding != UNIFORM_SAMPLER_ID {
                return Err(format!(
                    "{path}.decoding: uniform pilot requires {UNIFORM_SAMPLER_ID:?}, got {decoding:?}"
                ));
            }
            PilotKind::Uniform
        }
        "checkpoint" => {
            if pin.is_none() {
                return Err(format!(
                    "{path}.pin: checkpoint pilot requires non-null sha256 pin"
                ));
            }
            if decoding.is_empty() {
                return Err(format!("{path}.decoding: must be non-empty"));
            }
            PilotKind::Checkpoint
        }
        other => return Err(format!("{path}.kind: unknown pilot kind {other:?}")),
    };
    Ok(PilotInfo {
        kind,
        pin,
        decoding,
    })
}

fn parse_caps_a67(value: &OrderedJson, path: &str) -> Result<PodCaps, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "max_decisions",
            "max_physical_decisions",
            "max_policy_steps",
            "max_stack_objects",
            "watchdog_seconds",
            "max_replays",
        ],
    )?;
    let max_decisions = expect_u64(&entries[0].1, &format!("{path}.max_decisions"))?;
    let max_physical_decisions =
        expect_u64(&entries[1].1, &format!("{path}.max_physical_decisions"))?;
    let max_policy_steps = expect_u64(&entries[2].1, &format!("{path}.max_policy_steps"))?;
    let max_stack_objects = expect_u32(&entries[3].1, &format!("{path}.max_stack_objects"))?;
    let watchdog_seconds = expect_u64(&entries[4].1, &format!("{path}.watchdog_seconds"))?;
    let max_replays = expect_u8(&entries[5].1, &format!("{path}.max_replays"))?;
    if max_decisions != A2_GAME_CAPS.max_decisions
        || max_physical_decisions != A2_GAME_CAPS.max_physical_decisions
        || max_policy_steps != A2_GAME_CAPS.max_policy_steps
        || max_stack_objects != A2_MAX_STACK_OBJECTS
        || watchdog_seconds != DEFAULT_WATCHDOG_SECONDS
        || max_replays != READ_MAX_REPLAYS
    {
        return Err(format!(
            "{path}: read plan requires A6.7 caps (16384/16384/32768/{A2_MAX_STACK_OBJECTS}/600/0), got ({max_decisions}/{max_physical_decisions}/{max_policy_steps}/{max_stack_objects}/{watchdog_seconds}/{max_replays})"
        ));
    }
    Ok(PodCaps {
        max_decisions,
        max_physical_decisions,
        max_policy_steps,
        max_stack_objects,
        watchdog_seconds,
        max_replays,
    })
}

fn parse_plan_inputs(
    value: &OrderedJson,
    expect_non_null: bool,
    path: &str,
) -> Result<PlanInputs, String> {
    let entries = expect_object_keys(value, path, &["pool_sha256", "constants_sha256"])?;
    let pool_sha256 =
        expect_opt_sha256(&entries[0].1, &format!("{path}.pool_sha256"))?.map(str::to_owned);
    let constants_sha256 =
        expect_opt_sha256(&entries[1].1, &format!("{path}.constants_sha256"))?.map(str::to_owned);
    if expect_non_null {
        if pool_sha256.is_none() || constants_sha256.is_none() {
            return Err(format!(
                "{path}: dealt-deck family requires non-null pool_sha256 and constants_sha256"
            ));
        }
    } else if pool_sha256.is_some() || constants_sha256.is_some() {
        return Err(format!(
            "{path}: non-dealt family requires null pool_sha256 and constants_sha256"
        ));
    }
    Ok(PlanInputs {
        pool_sha256,
        constants_sha256,
    })
}

fn parse_seat_ref_v1(value: &OrderedJson, path: &str) -> Result<SeatRef, String> {
    let entries = expect_object_keys(value, path, &["kind", "pin"])?;
    let kind_str = expect_str(&entries[0].1, &format!("{path}.kind"))?;
    let pin = expect_opt_sha256(&entries[1].1, &format!("{path}.pin"))?.map(str::to_owned);
    let kind = match kind_str {
        "uniform" => {
            if pin.is_some() {
                return Err(format!("{path}.pin: must be null for uniform"));
            }
            SeatKind::Uniform
        }
        "stated" => {
            if pin.is_some() {
                return Err(format!("{path}.pin: must be null for stated"));
            }
            SeatKind::Stated
        }
        "learned" => {
            if pin.is_none() {
                return Err(format!("{path}.pin: learned requires non-null sha256 pin"));
            }
            SeatKind::Learned
        }
        other => return Err(format!("{path}.kind: invalid picker kind {other:?}")),
    };
    Ok(SeatRef { kind, pin })
}

fn parse_dealt_origin(value: &OrderedJson, path: &str) -> Result<DealtOrigin, String> {
    let entries = expect_object_keys(value, path, &["function", "key"])?;
    let function = expect_str(&entries[0].1, &format!("{path}.function"))?.to_owned();
    let key = ordered_to_value(&entries[1].1)?;
    Ok(DealtOrigin { function, key })
}

fn parse_builder_ref_v1(
    value: &OrderedJson,
    source: DeckSource,
    dealt_raw: &OrderedJson,
    path: &str,
) -> Result<BuilderRef, String> {
    let entries = expect_object_keys(value, path, &["kind", "pin"])?;
    let kind_str = expect_str(&entries[0].1, &format!("{path}.kind"))?;
    match source {
        DeckSource::Build => {
            let pin = expect_opt_sha256(&entries[1].1, &format!("{path}.pin"))?.map(str::to_owned);
            match kind_str {
                "uniform" => {
                    if pin.is_some() {
                        return Err(format!("{path}.pin: must be null for uniform"));
                    }
                    Ok(BuilderRef::uniform())
                }
                "stated" => {
                    if pin.is_some() {
                        return Err(format!("{path}.pin: must be null for stated"));
                    }
                    Ok(BuilderRef::stated())
                }
                "learned" => {
                    let Some(digest) = pin else {
                        return Err(format!("{path}.pin: learned builder requires sha256 pin"));
                    };
                    Ok(BuilderRef::learned(digest))
                }
                other => Err(format!("{path}.kind: invalid build builder kind {other:?}")),
            }
        }
        DeckSource::Dealt => {
            if kind_str != "dealt" {
                return Err(format!(
                    "{path}.kind: dealt deck requires builder.kind \"dealt\", got {kind_str:?}"
                ));
            }
            let pin_origin = parse_dealt_origin(&entries[1].1, &format!("{path}.pin"))?;
            if &entries[1].1 != dealt_raw {
                return Err(format!(
                    "{path}.pin: dealt builder pin must equal deck.dealt {{function, key}}"
                ));
            }
            Ok(BuilderRef::dealt(pin_origin))
        }
    }
}

fn parse_plan_chairs(value: &OrderedJson, path: &str) -> Result<Vec<PlanChair>, String> {
    let items = expect_array(value, path)?;
    if items.len() != SEATS {
        return Err(format!(
            "{path}: expected {SEATS} chairs, got {}",
            items.len()
        ));
    }
    let mut chairs = Vec::with_capacity(SEATS);
    for (idx, item) in items.iter().enumerate() {
        let cp = format!("{path}[{idx}]");
        let entries = expect_object_keys(item, &cp, &["chair", "role", "picker"])?;
        let chair = expect_u8(&entries[0].1, &format!("{cp}.chair"))?;
        if usize::from(chair) != idx {
            return Err(format!("{cp}.chair: expected {idx}, got {chair}"));
        }
        let role = match expect_str(&entries[1].1, &format!("{cp}.role"))? {
            "learning" => ChairRole::Learning,
            "fixture" => ChairRole::Fixture,
            other => {
                return Err(format!(
                    "{cp}.role: read plan allows only learning or fixture, got {other:?}"
                ));
            }
        };
        let picker = parse_seat_ref_v1(&entries[2].1, &format!("{cp}.picker"))?;
        if role == ChairRole::Fixture && picker.kind != SeatKind::Uniform {
            return Err(format!(
                "{cp}.picker: fixture chair must use uniform picker"
            ));
        }
        chairs.push(PlanChair {
            chair,
            role,
            picker,
        });
    }
    Ok(chairs)
}

fn parse_pools_8x45(value: &OrderedJson, path: &str) -> Result<Vec<Vec<u16>>, String> {
    let items = expect_array(value, path)?;
    if items.len() != SEATS {
        return Err(format!(
            "{path}: expected {SEATS} pools, got {}",
            items.len()
        ));
    }
    let mut pools = Vec::with_capacity(SEATS);
    for (s, seat_val) in items.iter().enumerate() {
        let cards_arr = expect_array(seat_val, &format!("{path}[{s}]"))?;
        if cards_arr.len() != POOL_CARDS {
            return Err(format!(
                "{path}[{s}]: expected {POOL_CARDS} cards, got {}",
                cards_arr.len()
            ));
        }
        let mut seat_pool = Vec::with_capacity(POOL_CARDS);
        for (c_idx, card_val) in cards_arr.iter().enumerate() {
            let card_id = expect_u16(card_val, &format!("{path}[{s}][{c_idx}]"))?;
            if usize::from(card_id) >= CARD_DEFS.len() {
                return Err(format!("{path}[{s}][{c_idx}]: unknown card id {card_id}"));
            }
            seat_pool.push(card_id);
        }
        pools.push(seat_pool);
    }
    Ok(pools)
}

fn parse_cards_40_ascending(value: &OrderedJson, path: &str) -> Result<Vec<u16>, String> {
    let arr = expect_array(value, path)?;
    if arr.len() != DECK_CARDS as usize {
        return Err(format!(
            "{path}: expected {DECK_CARDS} cards, got {}",
            arr.len()
        ));
    }
    let mut cards = Vec::with_capacity(DECK_CARDS as usize);
    for (idx, item) in arr.iter().enumerate() {
        let id = expect_u16(item, &format!("{path}[{idx}]"))?;
        if usize::from(id) >= CARD_DEFS.len() {
            return Err(format!("{path}[{idx}]: unknown card id {id}"));
        }
        if let Some(&prev) = cards.last() {
            if id < prev {
                return Err(format!(
                    "{path}[{idx}]: cards must be in ascending order ({id} < {prev})"
                ));
            }
        }
        cards.push(id);
    }
    Ok(cards)
}

fn parse_plan_deck(
    value: &OrderedJson,
    expected_deck_id: Option<u32>,
    expect_cards: bool,
    path: &str,
) -> Result<PlanDeck, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "deck", "source", "chair", "build", "builder", "cards", "dealt", "row",
        ],
    )?;
    let deck = expect_u32(&entries[0].1, &format!("{path}.deck"))?;
    if let Some(expected) = expected_deck_id {
        if deck != expected {
            return Err(format!("{path}.deck: expected {expected}, got {deck}"));
        }
    }
    let source = match expect_str(&entries[1].1, &format!("{path}.source"))? {
        "build" => DeckSource::Build,
        "dealt" => DeckSource::Dealt,
        other => return Err(format!("{path}.source: invalid value {other:?}")),
    };
    let chair = expect_opt_u8(&entries[2].1, &format!("{path}.chair"))?;
    let build = expect_opt_u8(&entries[3].1, &format!("{path}.build"))?;
    let dealt = match &entries[6].1 {
        OrderedJson::Null => None,
        other => Some(parse_dealt_origin(other, &format!("{path}.dealt"))?),
    };
    let builder = parse_builder_ref_v1(
        &entries[4].1,
        source,
        &entries[6].1,
        &format!("{path}.builder"),
    )?;
    let cards = match &entries[5].1 {
        OrderedJson::Null => None,
        other => Some(parse_cards_40_ascending(other, &format!("{path}.cards"))?),
    };
    let row_str = expect_str(&entries[7].1, &format!("{path}.row"))?;
    let row = DeckRow::from_str_name(row_str)
        .ok_or_else(|| format!("{path}.row: unknown row {row_str:?}"))?;

    match source {
        DeckSource::Build => {
            if chair.is_none() || chair.unwrap() >= SEATS as u8 {
                return Err(format!(
                    "{path}.chair: built deck requires chair in 0..{SEATS}"
                ));
            }
            if dealt.is_some() {
                return Err(format!("{path}.dealt: built deck must have dealt == null"));
            }
            let Some(expected_build) = row.expected_build_index() else {
                return Err(format!(
                    "{path}.row: built deck cannot have row \"opponent\""
                ));
            };
            if build != Some(expected_build) {
                return Err(format!(
                    "{path}.build: row {row_str:?} requires build == {expected_build}, got {build:?}"
                ));
            }
            if row == DeckRow::Stated && builder.kind != BuilderKind::Stated {
                return Err(format!(
                    "{path}.builder: stated row requires builder.kind == \"stated\""
                ));
            }
            if expect_cards && cards.is_none() {
                return Err(format!("{path}.cards: expected 40 cards in prep family"));
            }
            if !expect_cards && cards.is_some() {
                return Err(format!("{path}.cards: expected null in non-prep family"));
            }
        }
        DeckSource::Dealt => {
            if chair.is_some() || build.is_some() || dealt.is_none() || cards.is_none() {
                return Err(format!(
                    "{path}: dealt deck requires chair=null, build=null, dealt!=null, cards!=null"
                ));
            }
            if row != DeckRow::Opponent {
                return Err(format!(
                    "{path}.row: dealt deck requires row \"opponent\", got {row_str:?}"
                ));
            }
        }
    }

    Ok(PlanDeck {
        deck,
        source,
        chair,
        build,
        builder,
        cards,
        dealt,
        row,
    })
}

fn parse_plan_game(value: &OrderedJson, expected_idx: u32, path: &str) -> Result<PlanGame, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "game",
            "group",
            "role",
            "pairing",
            "decks",
            "chairs",
            "seat_rule",
            "game_seed",
            "episode",
        ],
    )?;
    let game = expect_u32(&entries[0].1, &format!("{path}.game"))?;
    if game != expected_idx {
        return Err(format!("{path}.game: expected {expected_idx}, got {game}"));
    }
    let group = expect_u32(&entries[1].1, &format!("{path}.group"))?;
    let role = match expect_str(&entries[2].1, &format!("{path}.role"))? {
        "reference" => GameRole::Reference,
        "sibling" => GameRole::Sibling,
        "cross" => GameRole::Cross,
        "read_b" => GameRole::ReadB,
        "common" => GameRole::Common,
        other => return Err(format!("{path}.role: invalid value {other:?}")),
    };
    let pairing = expect_opt_u8(&entries[3].1, &format!("{path}.pairing"))?;
    let decks_arr = expect_array(&entries[4].1, &format!("{path}.decks"))?;
    if decks_arr.len() != 2 {
        return Err(format!("{path}.decks: expected 2 deck ids"));
    }
    let decks = [
        expect_u32(&decks_arr[0], &format!("{path}.decks[0]"))?,
        expect_u32(&decks_arr[1], &format!("{path}.decks[1]"))?,
    ];
    let chairs_arr = expect_array(&entries[5].1, &format!("{path}.chairs"))?;
    if chairs_arr.len() != 2 {
        return Err(format!("{path}.chairs: expected 2 chair slots"));
    }
    let chairs = [
        expect_opt_u8(&chairs_arr[0], &format!("{path}.chairs[0]"))?,
        expect_opt_u8(&chairs_arr[1], &format!("{path}.chairs[1]"))?,
    ];
    if expect_str(&entries[6].1, &format!("{path}.seat_rule"))? != "schedule" {
        return Err(format!("{path}.seat_rule: must be \"schedule\""));
    }
    let game_seed_val = expect_u64(&entries[7].1, &format!("{path}.game_seed"))?;
    let episode = expect_u64(&entries[8].1, &format!("{path}.episode"))?;

    Ok(PlanGame {
        game,
        group,
        role,
        pairing,
        decks,
        chairs,
        seat_rule: SeatRule::Schedule,
        game_seed: game_seed_val,
        episode,
    })
}

fn parse_paired_builds_v1(
    value: &OrderedJson,
    path: &str,
) -> Result<Vec<PairedBuildRecord>, String> {
    let items = expect_array(value, path)?;
    let mut out = Vec::with_capacity(items.len());
    let mut prev_first: Option<u32> = None;
    for (idx, item) in items.iter().enumerate() {
        let p = format!("{path}[{idx}]");
        let entries = expect_object_keys(
            item,
            &p,
            &[
                "kind",
                "chair",
                "deck_x",
                "deck_y",
                "opponents",
                "games_x",
                "games_y",
                "q",
            ],
        )?;
        let kind = match expect_str(&entries[0].1, &format!("{p}.kind"))? {
            "sibling" => PairedBuildKind::Sibling,
            "candidate_stated" => PairedBuildKind::CandidateStated,
            "current_initial" => PairedBuildKind::CurrentInitial,
            "k1_last_b1_last" => PairedBuildKind::K1LastB1Last,
            other => return Err(format!("{p}.kind: invalid value {other:?}")),
        };
        let chair = expect_u8(&entries[1].1, &format!("{p}.chair"))?;
        let deck_x = expect_u32(&entries[2].1, &format!("{p}.deck_x"))?;
        let deck_y = expect_u32(&entries[3].1, &format!("{p}.deck_y"))?;
        let opponents: Vec<u32> = expect_array(&entries[4].1, &format!("{p}.opponents"))?
            .iter()
            .enumerate()
            .map(|(i, v)| expect_u32(v, &format!("{p}.opponents[{i}]")))
            .collect::<Result<_, _>>()?;
        let games_x: Vec<u32> = expect_array(&entries[5].1, &format!("{p}.games_x"))?
            .iter()
            .enumerate()
            .map(|(i, v)| expect_u32(v, &format!("{p}.games_x[{i}]")))
            .collect::<Result<_, _>>()?;
        let games_y: Vec<u32> = expect_array(&entries[6].1, &format!("{p}.games_y"))?
            .iter()
            .enumerate()
            .map(|(i, v)| expect_u32(v, &format!("{p}.games_y[{i}]")))
            .collect::<Result<_, _>>()?;
        let q = expect_opt_u8(&entries[7].1, &format!("{p}.q"))?;
        if games_x.len() != games_y.len() || opponents.is_empty() {
            return Err(format!("{p}: invalid opponents/games lengths"));
        }
        if let Some(&first_g) = games_x.first() {
            if let Some(prev) = prev_first {
                if first_g < prev {
                    return Err(format!(
                        "{p}.games_x[0]: out of logical order ({first_g} < {prev})"
                    ));
                }
            }
            prev_first = Some(first_g);
        }
        out.push(PairedBuildRecord {
            kind,
            chair,
            deck_x,
            deck_y,
            opponents,
            games_x,
            games_y,
            q,
        });
    }
    Ok(out)
}

fn parse_draft_record(value: &OrderedJson, path: &str) -> Result<DraftRecord, String> {
    let entries = expect_object_keys(
        value,
        path,
        &["schema", "draft_seed", "packs", "picks", "pools"],
    )?;
    if expect_str(&entries[0].1, &format!("{path}.schema"))? != DRAFT_RECORD_SCHEMA {
        return Err(format!("{path}.schema: expected {DRAFT_RECORD_SCHEMA:?}"));
    }
    let draft_seed = expect_u64(&entries[1].1, &format!("{path}.draft_seed"))?;
    let packs_arr = expect_array(&entries[2].1, &format!("{path}.packs"))?;
    if packs_arr.len() != ROUNDS {
        return Err(format!("{path}.packs: expected {ROUNDS} rounds"));
    }
    let mut packs = Vec::with_capacity(ROUNDS);
    for (r, round_val) in packs_arr.iter().enumerate() {
        let round_arr = expect_array(round_val, &format!("{path}.packs[{r}]"))?;
        if round_arr.len() != SEATS {
            return Err(format!("{path}.packs[{r}]: expected {SEATS} seats"));
        }
        let mut round_packs = Vec::with_capacity(SEATS);
        for (s, pack_val) in round_arr.iter().enumerate() {
            let cards = expect_array(pack_val, &format!("{path}.packs[{r}][{s}]"))?
                .iter()
                .enumerate()
                .map(|(c, v)| expect_u16(v, &format!("{path}.packs[{r}][{s}][{c}]")))
                .collect::<Result<Vec<u16>, _>>()?;
            round_packs.push(cards);
        }
        packs.push(round_packs);
    }
    let picks_arr = expect_array(&entries[3].1, &format!("{path}.picks"))?;
    let mut picks = Vec::with_capacity(picks_arr.len());
    for (idx, pick_val) in picks_arr.iter().enumerate() {
        let pp = format!("{path}.picks[{idx}]");
        let p = expect_object_keys(pick_val, &pp, &["seat", "round", "pick", "pack", "chosen"])?;
        let seat = usize::try_from(expect_u64(&p[0].1, &format!("{pp}.seat"))?)
            .map_err(|_| format!("{pp}.seat overflow"))?;
        let round = usize::try_from(expect_u64(&p[1].1, &format!("{pp}.round"))?)
            .map_err(|_| format!("{pp}.round overflow"))?;
        let pick = usize::try_from(expect_u64(&p[2].1, &format!("{pp}.pick"))?)
            .map_err(|_| format!("{pp}.pick overflow"))?;
        let pack = expect_array(&p[3].1, &format!("{pp}.pack"))?
            .iter()
            .enumerate()
            .map(|(c, v)| expect_u16(v, &format!("{pp}.pack[{c}]")))
            .collect::<Result<Vec<u16>, _>>()?;
        let chosen = expect_u16(&p[4].1, &format!("{pp}.chosen"))?;
        picks.push(PickRecord {
            seat,
            round,
            pick,
            pack,
            chosen,
        });
    }
    let pools = parse_pools_8x45(&entries[4].1, &format!("{path}.pools"))?;
    Ok(DraftRecord {
        schema: DRAFT_RECORD_SCHEMA,
        draft_seed,
        packs,
        picks,
        pools,
    })
}

fn parse_decision_row_v1(value: &OrderedJson, path: &str) -> Result<DecisionRow, String> {
    let entries = expect_object_keys(
        value,
        path,
        &[
            "kind",
            "sampler",
            "options",
            "chosen",
            "stream_values",
            "logits_bits",
            "p_chosen_bits",
            "value_bits",
        ],
    )?;
    let kind = match expect_str(&entries[0].1, &format!("{path}.kind"))? {
        "pick" => DecisionKind::Pick,
        "count" => DecisionKind::Count,
        "pointer" => DecisionKind::Pointer,
        "type_set" => DecisionKind::TypeSet,
        "split" => DecisionKind::Split,
        other => return Err(format!("{path}.kind: invalid {other:?}")),
    };
    let sampler = expect_str(&entries[1].1, &format!("{path}.sampler"))?.to_owned();
    let options = expect_array(&entries[2].1, &format!("{path}.options"))?
        .iter()
        .enumerate()
        .map(|(i, v)| expect_u16(v, &format!("{path}.options[{i}]")))
        .collect::<Result<Vec<u16>, _>>()?;
    let chosen = expect_u16(&entries[3].1, &format!("{path}.chosen"))?;
    let stream_values = expect_array(&entries[4].1, &format!("{path}.stream_values"))?
        .iter()
        .enumerate()
        .map(|(i, v)| expect_u64(v, &format!("{path}.stream_values[{i}]")))
        .collect::<Result<Vec<u64>, _>>()?;
    let logits_bits = match &entries[5].1 {
        OrderedJson::Null => None,
        OrderedJson::Array(items) => Some(
            items
                .iter()
                .enumerate()
                .map(|(i, v)| expect_u32(v, &format!("{path}.logits_bits[{i}]")))
                .collect::<Result<Vec<u32>, _>>()?,
        ),
        _ => return Err(format!("{path}.logits_bits: expected array or null")),
    };
    let p_chosen_bits = expect_opt_u64(&entries[6].1, &format!("{path}.p_chosen_bits"))?;
    let value_bits = expect_opt_u64(&entries[7].1, &format!("{path}.value_bits"))?
        .map(|n| u32::try_from(n).map_err(|_| format!("{path}.value_bits exceeds u32")))
        .transpose()?;
    Ok(DecisionRow {
        kind,
        sampler,
        options,
        chosen,
        stream_values,
        logits_bits,
        p_chosen_bits,
        value_bits,
    })
}

fn parse_build_rows_v1(value: &OrderedJson, path: &str) -> Result<BuildRows, String> {
    let entries = expect_object_keys(value, path, &["count", "pointer", "type_set", "split"])?;
    let count = parse_decision_row_v1(&entries[0].1, &format!("{path}.count"))?;
    let pointer = expect_array(&entries[1].1, &format!("{path}.pointer"))?
        .iter()
        .enumerate()
        .map(|(i, v)| parse_decision_row_v1(v, &format!("{path}.pointer[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    let type_set = match &entries[2].1 {
        OrderedJson::Null => None,
        other => Some(parse_decision_row_v1(other, &format!("{path}.type_set"))?),
    };
    let split = expect_array(&entries[3].1, &format!("{path}.split"))?
        .iter()
        .enumerate()
        .map(|(i, v)| parse_decision_row_v1(v, &format!("{path}.split[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BuildRows {
        count,
        pointer,
        type_set,
        split,
    })
}

fn parse_game_end_v1(value: &OrderedJson, path: &str) -> Result<GameEnd, String> {
    let OrderedJson::Object(entries) = value else {
        return Err(format!("{path}: expected object"));
    };
    let Some((first_key, first_val)) = entries.first() else {
        return Err(format!("{path}: empty GameEnd"));
    };
    if first_key != "kind" {
        return Err(format!("{path}: first key must be \"kind\""));
    }
    match expect_str(first_val, &format!("{path}.kind"))? {
        "natural" => {
            let e = expect_object_keys(value, path, &["kind", "winner_seat", "reason"])?;
            let winner_seat = expect_opt_u64(&e[1].1, &format!("{path}.winner_seat"))?
                .map(|n| usize::try_from(n).map_err(|_| format!("{path}.winner_seat overflow")))
                .transpose()?;
            let reason = expect_str(&e[2].1, &format!("{path}.reason"))?.to_owned();
            Ok(GameEnd::Natural {
                winner_seat,
                reason,
            })
        }
        "terminal" => {
            let e = expect_object_keys(value, path, &["kind", "code", "classification", "reason"])?;
            Ok(GameEnd::Terminal {
                code: expect_str(&e[1].1, &format!("{path}.code"))?.to_owned(),
                classification: expect_str(&e[2].1, &format!("{path}.classification"))?.to_owned(),
                reason: expect_str(&e[3].1, &format!("{path}.reason"))?.to_owned(),
            })
        }
        "session_error" => {
            let e = expect_object_keys(value, path, &["kind", "code", "message"])?;
            Ok(GameEnd::SessionError {
                code: expect_str(&e[1].1, &format!("{path}.code"))?.to_owned(),
                message: expect_str(&e[2].1, &format!("{path}.message"))?.to_owned(),
            })
        }
        "decision_cap" => {
            let _ = expect_object_keys(value, path, &["kind"])?;
            Ok(GameEnd::DecisionCap)
        }
        "panic" => {
            let e = expect_object_keys(value, path, &["kind", "message"])?;
            Ok(GameEnd::Panic {
                message: expect_str(&e[1].1, &format!("{path}.message"))?.to_owned(),
            })
        }
        other => Err(format!("{path}.kind: unknown GameEnd {other:?}")),
    }
}

fn parse_pod_game_record(
    value: &OrderedJson,
    path: &str,
    expected_v3: bool,
) -> Result<PodGameRecord, String> {
    let g = expect_object_keys(
        value,
        path,
        &[
            "game",
            "group",
            "role",
            "pairing",
            "decks",
            "chairs",
            "seat_rule",
            "game_seed",
            "episode",
            "attempts",
            "scores",
        ],
    )?;
    let game = expect_u32(&g[0].1, &format!("{path}.game"))?;
    let group = expect_u32(&g[1].1, &format!("{path}.group"))?;
    let role = match expect_str(&g[2].1, &format!("{path}.role"))? {
        "reference" => GameRole::Reference,
        "sibling" => GameRole::Sibling,
        "cross" => GameRole::Cross,
        "read_b" => GameRole::ReadB,
        "common" => GameRole::Common,
        other => return Err(format!("{path}.role: invalid {other:?}")),
    };
    let pairing = expect_opt_u8(&g[3].1, &format!("{path}.pairing"))?;
    let decks_arr = expect_array(&g[4].1, &format!("{path}.decks"))?;
    if decks_arr.len() != 2 {
        return Err(format!("{path}.decks: expected 2"));
    }
    let decks = [
        expect_u32(&decks_arr[0], &format!("{path}.decks[0]"))?,
        expect_u32(&decks_arr[1], &format!("{path}.decks[1]"))?,
    ];
    let chairs_arr = expect_array(&g[5].1, &format!("{path}.chairs"))?;
    if chairs_arr.len() != 2 {
        return Err(format!("{path}.chairs: expected 2"));
    }
    let chairs = [
        expect_opt_u8(&chairs_arr[0], &format!("{path}.chairs[0]"))?,
        expect_opt_u8(&chairs_arr[1], &format!("{path}.chairs[1]"))?,
    ];
    let seat_rule = match expect_str(&g[6].1, &format!("{path}.seat_rule"))? {
        "coin" => SeatRule::Coin,
        "schedule" => SeatRule::Schedule,
        other => return Err(format!("{path}.seat_rule: invalid {other:?}")),
    };
    let game_seed_val = expect_u64(&g[7].1, &format!("{path}.game_seed"))?;
    let episode = expect_u64(&g[8].1, &format!("{path}.episode"))?;
    let attempts_arr = expect_array(&g[9].1, &format!("{path}.attempts"))?;
    let mut attempts = Vec::with_capacity(attempts_arr.len());
    for (idx, a_val) in attempts_arr.iter().enumerate() {
        let ap = format!("{path}.attempts[{idx}]");
        let a_is_v3 = expected_v3;
        let a = if a_is_v3 {
            expect_object_keys(
                a_val,
                &ap,
                &[
                    "attempt",
                    "deal_seed",
                    "env_seed",
                    "action_seed",
                    "decisions",
                    "physical_decisions",
                    "policy_steps",
                    "end",
                    "halted",
                    "stop_kind",
                    "last_action_source",
                    "first_player_seat",
                    "last_acting_seat",
                    "last_acting_arm",
                ],
            )?
        } else {
            expect_object_keys(
                a_val,
                &ap,
                &[
                    "attempt",
                    "deal_seed",
                    "env_seed",
                    "action_seed",
                    "decisions",
                    "physical_decisions",
                    "policy_steps",
                    "end",
                    "halted",
                    "stop_kind",
                    "last_action_source",
                ],
            )?
        };
        let last_action_source = expect_opt_u64(&a[10].1, &format!("{ap}.last_action_source"))?
            .map(|n| u16::try_from(n).map_err(|_| format!("{ap}.last_action_source exceeds u16")))
            .transpose()?;
        let (first_player_seat, last_acting_seat, last_acting_arm) = if a_is_v3 {
            let first = expect_opt_u64(&a[11].1, &format!("{ap}.first_player_seat"))?
                .map(|n| u8::try_from(n).map_err(|_| format!("{ap}.first_player_seat exceeds u8")))
                .transpose()?;
            let last = expect_opt_u64(&a[12].1, &format!("{ap}.last_acting_seat"))?
                .map(|n| u8::try_from(n).map_err(|_| format!("{ap}.last_acting_seat exceeds u8")))
                .transpose()?;
            let arm =
                expect_opt_str(&a[13].1, &format!("{ap}.last_acting_arm"))?.map(str::to_owned);
            (first, last, arm)
        } else {
            (None, None, None)
        };
        attempts.push(AttemptRecord {
            attempt: expect_u8(&a[0].1, &format!("{ap}.attempt"))?,
            deal_seed: expect_u64(&a[1].1, &format!("{ap}.deal_seed"))?,
            env_seed: expect_u64(&a[2].1, &format!("{ap}.env_seed"))?,
            action_seed: expect_u64(&a[3].1, &format!("{ap}.action_seed"))?,
            decisions: expect_u64(&a[4].1, &format!("{ap}.decisions"))?,
            physical_decisions: expect_opt_u64(&a[5].1, &format!("{ap}.physical_decisions"))?,
            policy_steps: expect_opt_u64(&a[6].1, &format!("{ap}.policy_steps"))?,
            end: parse_game_end_v1(&a[7].1, &format!("{ap}.end"))?,
            halted: expect_bool(&a[8].1, &format!("{ap}.halted"))?,
            stop_kind: expect_opt_str(&a[9].1, &format!("{ap}.stop_kind"))?.map(str::to_owned),
            last_action_source,
            first_player_seat,
            last_acting_seat,
            last_acting_arm,
            v3: a_is_v3,
        });
    }
    let scores = match &g[10].1 {
        OrderedJson::Null => None,
        OrderedJson::Array(arr) if arr.len() == 2 => {
            let parse_score = |v: &OrderedJson| -> Result<i8, String> {
                match v {
                    OrderedJson::U64(0) | OrderedJson::I64(0) => Ok(0),
                    OrderedJson::U64(1) | OrderedJson::I64(1) => Ok(1),
                    OrderedJson::I64(-1) => Ok(-1),
                    _ => Err(format!("{path}.scores: expected -1, 0, or 1")),
                }
            };
            Some([parse_score(&arr[0])?, parse_score(&arr[1])?])
        }
        _ => return Err(format!("{path}.scores: expected [i8; 2] or null")),
    };
    Ok(PodGameRecord {
        game,
        group,
        role,
        pairing,
        decks,
        chairs,
        seat_rule,
        game_seed: game_seed_val,
        episode,
        attempts,
        scores,
        hand_rule: HandRule::Legacy,
    })
}

// ---------------------------------------------------------------------------
// Strict validators for plans, manifests, prep requests/results, panels, receipts
// ---------------------------------------------------------------------------

/// Strictly parses and validates a `mtg-kernel-cube-read-plan/v3` plan JSON
/// against sections 1, 2, 3 and 6 (exact key order, integer ranges, family
/// layout, seed derivations, seats, pairings, dealt builder pins, `q`).
pub fn parse_and_validate_read_plan_json(json_text: &str) -> Result<ReadPlanV1, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    let top = expect_object_keys(
        &root,
        "plan",
        &[
            "schema",
            "interfaces",
            "family",
            "use",
            "namespace",
            "run",
            "unit",
            "pod_index",
            "mirror",
            "mirror_pods",
            "rotation",
            "mark",
            "seeds",
            "pins",
            "pilot",
            "caps",
            "seat_rule",
            "inputs",
            "prep_sha256",
            "chairs",
            "pools",
            "decks",
            "games",
            "paired_builds",
        ],
    )
    .map_err(plan_err)?;

    let schema = expect_str(&top[0].1, "plan.schema").map_err(plan_err)?;
    if schema != READ_PLAN_SCHEMA {
        return Err(plan_err(format!(
            "plan.schema: expected {READ_PLAN_SCHEMA:?}, got {schema:?}"
        )));
    }
    let interfaces = expect_str(&top[1].1, "plan.interfaces").map_err(plan_err)?;
    if interfaces != M4_INTERFACES_VERSION {
        return Err(plan_err(format!(
            "plan.interfaces: expected {M4_INTERFACES_VERSION:?}, got {interfaces:?}"
        )));
    }
    let family_str = expect_str(&top[2].1, "plan.family").map_err(plan_err)?;
    let family = PlanFamily::from_str_name(family_str)
        .ok_or_else(|| plan_err(format!("plan.family: unknown family {family_str:?}")))?;
    let use_str = expect_str(&top[3].1, "plan.use").map_err(plan_err)?;
    let namespace = expect_str(&top[4].1, "plan.namespace").map_err(plan_err)?;
    if !is_valid_token(namespace) || !family.is_valid_namespace(namespace) {
        return Err(plan_err(format!(
            "plan.namespace: invalid namespace {namespace:?} for family {family_str:?}"
        )));
    }
    let expected_use = family.expected_use(namespace);
    if use_str != expected_use.as_str() {
        return Err(plan_err(format!(
            "plan.use: expected {:?} for family {family_str:?} in {namespace:?}, got {use_str:?}",
            expected_use.as_str()
        )));
    }
    let run = expect_str(&top[5].1, "plan.run").map_err(plan_err)?;
    if !valid_read_run(namespace, run) {
        return Err(plan_err(format!("plan.run: invalid run {run:?}")));
    }
    let unit = expect_u64(&top[6].1, "plan.unit").map_err(plan_err)?;
    validate_dose_unit(namespace, run, unit)?;
    let pod_index = expect_u64(&top[7].1, "plan.pod_index").map_err(plan_err)?;
    let mirror = expect_opt_u8(&top[8].1, "plan.mirror").map_err(plan_err)?;
    let mirror_pods = match &top[9].1 {
        OrderedJson::Null => None,
        OrderedJson::Array(arr) if arr.len() == 2 => Some([
            expect_u64(&arr[0], "plan.mirror_pods[0]").map_err(plan_err)?,
            expect_u64(&arr[1], "plan.mirror_pods[1]").map_err(plan_err)?,
        ]),
        _ => return Err(plan_err("plan.mirror_pods: expected [u64; 2] or null")),
    };
    let rotation = expect_opt_u8(&top[10].1, "plan.rotation").map_err(plan_err)?;
    let mark = match &top[11].1 {
        OrderedJson::Null => None,
        other => {
            let m = expect_object_keys(other, "plan.mark", &["kind", "label", "ordinal"])
                .map_err(plan_err)?;
            let kind = match expect_str(&m[0].1, "plan.mark.kind").map_err(plan_err)? {
                "dose" => MarkKind::Dose,
                "pilot" => MarkKind::Pilot,
                other => return Err(plan_err(format!("plan.mark.kind: invalid {other:?}"))),
            };
            let label = expect_str(&m[1].1, "plan.mark.label")
                .map_err(plan_err)?
                .to_owned();
            if label.is_empty() {
                return Err(plan_err("plan.mark.label: must be non-empty"));
            }
            let ordinal = expect_u32(&m[2].1, "plan.mark.ordinal").map_err(plan_err)?;
            Some(PlanMark {
                kind,
                label,
                ordinal,
            })
        }
    };

    // Validate mirror, mirror_pods, rotation, mark, and pod_index per family.
    if family.is_a_mirror() {
        let Some(r) = mirror else {
            return Err(plan_err("plan.mirror: required for (a) layout"));
        };
        if r > 1 {
            return Err(plan_err(format!("plan.mirror: must be 0 or 1, got {r}")));
        }
        let expected_pair = [
            unit.checked_mul(2)
                .ok_or_else(|| plan_err("unit * 2 overflow"))?,
            unit.checked_mul(2)
                .and_then(|v| v.checked_add(1))
                .ok_or_else(|| plan_err("2*unit + 1 overflow"))?,
        ];
        if mirror_pods != Some(expected_pair) {
            return Err(plan_err(format!(
                "plan.mirror_pods: expected {expected_pair:?}, got {mirror_pods:?}"
            )));
        }
        let expected_pod_index = expected_pair[usize::from(r)];
        if pod_index != expected_pod_index {
            return Err(plan_err(format!(
                "plan.pod_index: expected {expected_pod_index} (2*unit + mirror), got {pod_index}"
            )));
        }
        if rotation.is_some() || mark.is_some() {
            return Err(plan_err(
                "plan.rotation and plan.mark must be null for (a) layout",
            ));
        }
    } else if family.is_one_seat() {
        let Some(r) = rotation else {
            return Err(plan_err("plan.rotation: required for one-seat companion"));
        };
        if usize::from(r) >= SEATS {
            return Err(plan_err(format!(
                "plan.rotation: must be in 0..{SEATS}, got {r}"
            )));
        }
        let expected_pod_index = unit
            .checked_mul(8)
            .and_then(|v| v.checked_add(u64::from(r)))
            .ok_or_else(|| plan_err("8*unit + rotation overflow"))?;
        if pod_index != expected_pod_index {
            return Err(plan_err(format!(
                "plan.pod_index: expected {expected_pod_index} (8*unit + rotation), got {pod_index}"
            )));
        }
        if mirror.is_some() || mirror_pods.is_some() || mark.is_some() {
            return Err(plan_err(
                "plan.mirror, mirror_pods and mark must be null for one-seat companion",
            ));
        }
    } else {
        if pod_index != unit {
            return Err(plan_err(format!(
                "plan.pod_index: expected {unit}, got {pod_index}"
            )));
        }
        if mirror.is_some() || mirror_pods.is_some() || rotation.is_some() {
            return Err(plan_err(
                "plan.mirror, mirror_pods and rotation must be null for this family",
            ));
        }
        match family {
            PlanFamily::Dose => {
                let Some(ref m) = mark else {
                    return Err(plan_err("plan.mark: required for dose"));
                };
                if m.kind != MarkKind::Dose {
                    return Err(plan_err(
                        "plan.mark.kind: expected \"dose\" for dose family",
                    ));
                }
            }
            PlanFamily::D13 => {
                let Some(ref m) = mark else {
                    return Err(plan_err("plan.mark: required for d13"));
                };
                if m.kind != MarkKind::Pilot {
                    return Err(plan_err(
                        "plan.mark.kind: expected \"pilot\" for d13 family",
                    ));
                }
            }
            _ => {
                if mark.is_some() {
                    return Err(plan_err("plan.mark: must be null for this family"));
                }
            }
        }
    }

    let seeds = parse_seeds_v1(&top[12].1, "plan.seeds").map_err(plan_err)?;
    let (exp_d_ns, exp_p_ns) = family.expected_seed_namespaces(namespace);
    if seeds.draft_seed_namespace.as_deref() != Some(exp_d_ns)
        || seeds.pod_seed_namespace.as_deref() != Some(exp_p_ns)
    {
        return Err(plan_err(format!(
            "plan.seeds: expected seed namespaces ({exp_d_ns:?}, {exp_p_ns:?}), got ({:?}, {:?})",
            seeds.draft_seed_namespace, seeds.pod_seed_namespace
        )));
    }
    let expected_draft_seed = seed(&[
        SeedPart::Str(exp_d_ns),
        SeedPart::Str("draft"),
        SeedPart::Str(run),
        SeedPart::Int(unit),
    ])?;
    let expected_pod_seed = if let Some(r) = rotation {
        seed(&[
            SeedPart::Str(exp_p_ns),
            SeedPart::Str("pod"),
            SeedPart::Str(run),
            SeedPart::Int(unit),
            SeedPart::Int(u64::from(r)),
        ])?
    } else {
        seed(&[
            SeedPart::Str(exp_p_ns),
            SeedPart::Str("pod"),
            SeedPart::Str(run),
            SeedPart::Int(unit),
        ])?
    };
    if seeds.draft_seed != Some(expected_draft_seed) || seeds.pod_seed != Some(expected_pod_seed) {
        return Err(plan_err(format!(
            "plan.seeds: draft_seed/pod_seed disagree with section 3 derivation (expected {expected_draft_seed}/{expected_pod_seed}, got {:?}/{:?})",
            seeds.draft_seed, seeds.pod_seed
        )));
    }

    let pins = parse_pins_non_null(&top[13].1, "plan.pins").map_err(plan_err)?;
    let pilot = parse_pilot_v1(&top[14].1, "plan.pilot").map_err(plan_err)?;
    let caps = parse_caps_a67(&top[15].1, "plan.caps").map_err(plan_err)?;
    if expect_str(&top[16].1, "plan.seat_rule").map_err(plan_err)? != "schedule" {
        return Err(plan_err("plan.seat_rule: must be \"schedule\""));
    }
    let inputs =
        parse_plan_inputs(&top[17].1, family.has_dealt(), "plan.inputs").map_err(plan_err)?;
    let prep_sha256 = expect_opt_sha256(&top[18].1, "plan.prep_sha256")
        .map_err(plan_err)?
        .map(str::to_owned);
    if family.has_prep() != prep_sha256.is_some() {
        return Err(plan_err(
            "plan.prep_sha256: null pattern does not match family",
        ));
    }

    let chairs = parse_plan_chairs(&top[19].1, "plan.chairs").map_err(plan_err)?;
    let pools = match &top[20].1 {
        OrderedJson::Null => None,
        other => Some(parse_pools_8x45(other, "plan.pools").map_err(plan_err)?),
    };
    if family.has_prep() != pools.is_some() {
        return Err(plan_err("plan.pools: null pattern does not match family"));
    }

    let decks_arr = expect_array(&top[21].1, "plan.decks").map_err(plan_err)?;
    let mut decks = Vec::with_capacity(decks_arr.len());
    for (idx, d_val) in decks_arr.iter().enumerate() {
        decks.push(
            parse_plan_deck(
                d_val,
                Some(idx as u32),
                family.has_prep(),
                &format!("plan.decks[{idx}]"),
            )
            .map_err(plan_err)?,
        );
    }

    let games_arr = expect_array(&top[22].1, "plan.games").map_err(plan_err)?;
    let mut games = Vec::with_capacity(games_arr.len());
    for (idx, g_val) in games_arr.iter().enumerate() {
        games.push(
            parse_plan_game(g_val, idx as u32, &format!("plan.games[{idx}]")).map_err(plan_err)?,
        );
    }

    let paired_builds =
        parse_paired_builds_v1(&top[23].1, "plan.paired_builds").map_err(plan_err)?;

    let plan = ReadPlanV1 {
        schema: schema.to_owned(),
        interfaces: interfaces.to_owned(),
        family,
        pod_use: expected_use,
        namespace: namespace.to_owned(),
        run: run.to_owned(),
        unit,
        pod_index,
        mirror,
        mirror_pods,
        rotation,
        mark,
        seeds,
        pins,
        pilot,
        caps,
        seat_rule: SeatRule::Schedule,
        inputs,
        prep_sha256,
        chairs,
        pools,
        decks,
        games,
        paired_builds,
    };
    validate_plan_family_layout(&plan)?;
    Ok(plan)
}

fn validate_plan_family_layout(plan: &ReadPlanV1) -> Result<(), PodRunnerError> {
    let pod_seed = plan.seeds.pod_seed.expect("validated non-null pod_seed");
    let pairings = pod_pairings();

    // 1. Validate chair roles and family picker constraints.
    for c in 0..SEATS {
        let expected_role = if let Some(m) = plan.mirror {
            if c % 2 == usize::from(m) {
                ChairRole::Learning
            } else {
                ChairRole::Fixture
            }
        } else if let Some(r) = plan.rotation {
            if c == usize::from(r) {
                ChairRole::Learning
            } else {
                ChairRole::Fixture
            }
        } else if plan.family == PlanFamily::Dose {
            ChairRole::Fixture
        } else {
            ChairRole::Learning
        };
        if plan.chairs[c].role != expected_role {
            return Err(plan_err(format!(
                "plan.chairs[{c}].role: expected {expected_role:?}, got {:?}",
                plan.chairs[c].role
            )));
        }
        if matches!(plan.family, PlanFamily::Aa | PlanFamily::Dose)
            && plan.chairs[c].picker.kind != SeatKind::Uniform
        {
            return Err(plan_err(format!(
                "plan.chairs[{c}].picker: family {:?} requires uniform pickers",
                plan.family.as_str()
            )));
        }
    }

    // 2. Validate decks, games and paired_builds per section 3.
    match plan.family {
        PlanFamily::Aa
        | PlanFamily::A
        | PlanFamily::AEarly
        | PlanFamily::SizeA
        | PlanFamily::SizeAEarly => {
            if plan.decks.len() != 16 {
                return Err(plan_err(format!(
                    "plan.decks: (a) layout requires 16 decks, got {}",
                    plan.decks.len()
                )));
            }
            for c in 0..SEATS {
                let cand = &plan.decks[2 * c];
                let stated = &plan.decks[2 * c + 1];
                if cand.source != DeckSource::Build
                    || cand.chair != Some(c as u8)
                    || cand.build != Some(0)
                    || cand.row != DeckRow::Candidate
                {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid candidate deck",
                        2 * c
                    )));
                }
                if plan.family == PlanFamily::Aa && cand.builder.kind != BuilderKind::Uniform {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: aa requires uniform candidate builder",
                        2 * c
                    )));
                }
                if stated.source != DeckSource::Build
                    || stated.chair != Some(c as u8)
                    || stated.build != Some(1)
                    || stated.row != DeckRow::Stated
                    || stated.builder.kind != BuilderKind::Stated
                {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid stated deck",
                        2 * c + 1
                    )));
                }
            }
            let cross_pairings: Vec<usize> = pairings
                .iter()
                .enumerate()
                .filter_map(|(g, &(low, high))| ((low % 2) != (high % 2)).then_some(g))
                .collect();
            if plan.games.len() != 32 {
                return Err(plan_err(format!(
                    "plan.games: (a) layout requires 32 games, got {}",
                    plan.games.len()
                )));
            }
            for (k, &g) in cross_pairings.iter().enumerate() {
                let g_seed = game_seed(pod_seed, g);
                let seats = pod_game_seats(pod_seed, g)?;
                for row in 0..2u32 {
                    let idx = 2 * k + row as usize;
                    let game = &plan.games[idx];
                    let expected_decks = [2 * seats[0] as u32 + row, 2 * seats[1] as u32 + row];
                    let expected_chairs = [Some(seats[0] as u8), Some(seats[1] as u8)];
                    if game.group != k as u32
                        || game.role != GameRole::Cross
                        || game.pairing != Some(g as u8)
                        || game.decks != expected_decks
                        || game.chairs != expected_chairs
                        || game.game_seed != g_seed
                        || game.episode != g as u64
                    {
                        return Err(plan_err(format!(
                            "plan.games[{idx}]: does not match (a) schedule for pairing {g} row {row}"
                        )));
                    }
                }
            }
            if !plan.paired_builds.is_empty() {
                return Err(plan_err("plan.paired_builds: must be empty for (a) layout"));
            }
        }
        PlanFamily::AOne | PlanFamily::AEarlyOne => {
            let rot = usize::from(plan.rotation.expect("validated rotation"));
            if plan.decks.len() != SEATS {
                return Err(plan_err(format!(
                    "plan.decks: one-seat companion requires {SEATS} decks, got {}",
                    plan.decks.len()
                )));
            }
            for c in 0..SEATS {
                let d = &plan.decks[c];
                if d.source != DeckSource::Build
                    || d.chair != Some(c as u8)
                    || d.build != Some(0)
                    || d.row != DeckRow::Candidate
                {
                    return Err(plan_err(format!("plan.decks[{c}]: invalid companion deck")));
                }
            }
            let rot_pairings: Vec<usize> = pairings
                .iter()
                .enumerate()
                .filter_map(|(g, &(low, high))| (low == rot || high == rot).then_some(g))
                .collect();
            if plan.games.len() != rot_pairings.len() {
                return Err(plan_err(format!(
                    "plan.games: one-seat companion requires {} games, got {}",
                    rot_pairings.len(),
                    plan.games.len()
                )));
            }
            for (k, &g) in rot_pairings.iter().enumerate() {
                let g_seed = game_seed(pod_seed, g);
                let seats = pod_game_seats(pod_seed, g)?;
                let game = &plan.games[k];
                if game.group != k as u32
                    || game.role != GameRole::Cross
                    || game.pairing != Some(g as u8)
                    || game.decks != [seats[0] as u32, seats[1] as u32]
                    || game.chairs != [Some(seats[0] as u8), Some(seats[1] as u8)]
                    || game.game_seed != g_seed
                    || game.episode != g as u64
                {
                    return Err(plan_err(format!(
                        "plan.games[{k}]: does not match one-seat schedule for pairing {g}"
                    )));
                }
            }
            if !plan.paired_builds.is_empty() {
                return Err(plan_err(
                    "plan.paired_builds: must be empty for one-seat companion",
                ));
            }
        }
        PlanFamily::AAll | PlanFamily::AEarlyAll => {
            if plan.decks.len() != SEATS {
                return Err(plan_err(format!(
                    "plan.decks: all-learned companion requires {SEATS} decks, got {}",
                    plan.decks.len()
                )));
            }
            for c in 0..SEATS {
                let d = &plan.decks[c];
                if d.source != DeckSource::Build
                    || d.chair != Some(c as u8)
                    || d.build != Some(0)
                    || d.row != DeckRow::Candidate
                {
                    return Err(plan_err(format!("plan.decks[{c}]: invalid companion deck")));
                }
            }
            if plan.games.len() != pairings.len() {
                return Err(plan_err(format!(
                    "plan.games: all-learned companion requires {} games, got {}",
                    pairings.len(),
                    plan.games.len()
                )));
            }
            for g in 0..pairings.len() {
                let g_seed = game_seed(pod_seed, g);
                let seats = pod_game_seats(pod_seed, g)?;
                let game = &plan.games[g];
                if game.group != g as u32
                    || game.role != GameRole::Cross
                    || game.pairing != Some(g as u8)
                    || game.decks != [seats[0] as u32, seats[1] as u32]
                    || game.chairs != [Some(seats[0] as u8), Some(seats[1] as u8)]
                    || game.game_seed != g_seed
                    || game.episode != g as u64
                {
                    return Err(plan_err(format!(
                        "plan.games[{g}]: does not match all-learned schedule"
                    )));
                }
            }
            if !plan.paired_builds.is_empty() {
                return Err(plan_err(
                    "plan.paired_builds: must be empty for all-learned companion",
                ));
            }
        }
        PlanFamily::B | PlanFamily::SizeB => {
            if plan.decks.len() != 16 || plan.games.len() != 32 || !plan.paired_builds.is_empty() {
                return Err(plan_err(
                    "(b) layout requires 16 decks, 32 games, and 0 paired_builds",
                ));
            }
            for s in 0..SEATS {
                let x = plan
                    .unit
                    .checked_mul(8)
                    .and_then(|v| v.checked_add(s as u64))
                    .ok_or_else(|| plan_err("8*unit + s overflow"))?;
                let cand = &plan.decks[2 * s];
                let opp = &plan.decks[2 * s + 1];
                if cand.source != DeckSource::Build
                    || cand.chair != Some(s as u8)
                    || cand.build != Some(0)
                    || cand.row != DeckRow::Candidate
                {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid (b) candidate",
                        2 * s
                    )));
                }
                let expected_dealt = DealtOrigin {
                    function: "cube_deal_b_v1".to_owned(),
                    key: Value::Array(vec![
                        Value::String(plan.namespace.clone()),
                        Value::String(plan.run.clone()),
                        Value::from(x),
                    ]),
                };
                if opp.source != DeckSource::Dealt || opp.dealt.as_ref() != Some(&expected_dealt) {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid (b) dealt opponent",
                        2 * s + 1
                    )));
                }
                for j in 0..4u64 {
                    let idx = 4 * s + j as usize;
                    let game = &plan.games[idx];
                    let expected_seed = seed_keyed(&[
                        SeedPart::Str("cube_deal_b_v1"),
                        SeedPart::Str(&plan.namespace),
                        SeedPart::Str(&plan.run),
                        SeedPart::Int(x),
                        SeedPart::Int(j),
                    ])?;
                    let (expected_decks, expected_chairs) = if j % 2 == 0 {
                        ([(2 * s) as u32, (2 * s + 1) as u32], [Some(s as u8), None])
                    } else {
                        ([(2 * s + 1) as u32, (2 * s) as u32], [None, Some(s as u8)])
                    };
                    if game.group != idx as u32
                        || game.role != GameRole::ReadB
                        || game.pairing.is_some()
                        || game.decks != expected_decks
                        || game.chairs != expected_chairs
                        || game.game_seed != expected_seed
                        || game.episode != j
                    {
                        return Err(plan_err(format!(
                            "plan.games[{idx}]: does not match (b) schedule"
                        )));
                    }
                }
            }
        }
        PlanFamily::C | PlanFamily::SizeC | PlanFamily::Dose => {
            if plan.decks.len() != 24 || plan.games.len() != 64 || plan.paired_builds.len() != SEATS
            {
                return Err(plan_err(
                    "(c)/dose layout requires 24 decks, 64 games, and 8 paired_builds",
                ));
            }
            let (row_x, row_y, build_y, pb_kind) = if plan.family == PlanFamily::Dose {
                (
                    DeckRow::Current,
                    DeckRow::Initial,
                    0u8,
                    PairedBuildKind::CurrentInitial,
                )
            } else {
                (
                    DeckRow::Candidate,
                    DeckRow::Stated,
                    1u8,
                    PairedBuildKind::CandidateStated,
                )
            };
            for s in 0..SEATS {
                let dx = &plan.decks[3 * s];
                let dy = &plan.decks[3 * s + 1];
                let opp = &plan.decks[3 * s + 2];
                if dx.source != DeckSource::Build
                    || dx.chair != Some(s as u8)
                    || dx.build != Some(0)
                    || dx.row != row_x
                {
                    return Err(plan_err(format!("plan.decks[{}]: invalid x deck", 3 * s)));
                }
                if dy.source != DeckSource::Build
                    || dy.chair != Some(s as u8)
                    || dy.build != Some(build_y)
                    || dy.row != row_y
                {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid y deck",
                        3 * s + 1
                    )));
                }
                let expected_dealt = common_opponent_key(&plan.namespace, plan.unit, s, 0u64);
                if opp.source != DeckSource::Dealt || opp.dealt.as_ref() != Some(&expected_dealt) {
                    return Err(plan_err(format!(
                        "plan.decks[{}]: invalid C(P) dealt opponent",
                        3 * s + 2
                    )));
                }
                let mut expected_gx = Vec::with_capacity(4);
                let mut expected_gy = Vec::with_capacity(4);
                for j in 0..4u64 {
                    let g_seed = seed(&[
                        SeedPart::Str(&plan.namespace),
                        SeedPart::Str("game"),
                        SeedPart::Str(&plan.run),
                        SeedPart::Int(plan.unit),
                        SeedPart::Int(s as u64),
                        SeedPart::Int(0),
                        SeedPart::Int(j),
                    ])?;
                    for arm in 0..2u32 {
                        let idx = 8 * s + 2 * (j as usize) + arm as usize;
                        if arm == 0 {
                            expected_gx.push(idx as u32);
                        } else {
                            expected_gy.push(idx as u32);
                        }
                        let focal = (3 * s) as u32 + arm;
                        let opp_id = (3 * s + 2) as u32;
                        let (expected_decks, expected_chairs) = if j % 2 == 0 {
                            ([focal, opp_id], [Some(s as u8), None])
                        } else {
                            ([opp_id, focal], [None, Some(s as u8)])
                        };
                        let game = &plan.games[idx];
                        if game.group != (4 * s + j as usize) as u32
                            || game.role != GameRole::Common
                            || game.pairing.is_some()
                            || game.decks != expected_decks
                            || game.chairs != expected_chairs
                            || game.game_seed != g_seed
                            || game.episode != j
                        {
                            return Err(plan_err(format!(
                                "plan.games[{idx}]: does not match (c)/dose schedule"
                            )));
                        }
                    }
                }
                let pb = &plan.paired_builds[s];
                if pb.kind != pb_kind
                    || pb.chair != s as u8
                    || pb.deck_x != (3 * s) as u32
                    || pb.deck_y != (3 * s + 1) as u32
                    || pb.opponents != vec![(3 * s + 2) as u32]
                    || pb.games_x != expected_gx
                    || pb.games_y != expected_gy
                    || pb.q.is_some()
                {
                    return Err(plan_err(format!(
                        "plan.paired_builds[{s}]: does not match (c)/dose layout"
                    )));
                }
            }
        }
        PlanFamily::D13 => {
            if plan.decks.len() != 48 || plan.games.len() != 192 || plan.paired_builds.len() != 24 {
                return Err(plan_err(
                    "d13 layout requires 48 decks, 192 games, and 24 paired_builds",
                ));
            }
            for s in 0..SEATS {
                let base = 6 * s;
                let specs = [
                    (0usize, DeckRow::B1Last, 0u8),
                    (1, DeckRow::Initial, 0),
                    (2, DeckRow::K1Last, 0),
                    (3, DeckRow::Stated, 1),
                ];
                for (off, row, build_idx) in specs {
                    let d = &plan.decks[base + off];
                    if d.source != DeckSource::Build
                        || d.chair != Some(s as u8)
                        || d.build != Some(build_idx)
                        || d.row != row
                    {
                        return Err(plan_err(format!(
                            "plan.decks[{}]: invalid d13 built deck",
                            base + off
                        )));
                    }
                }
                for o in 0..2u64 {
                    let opp = &plan.decks[base + 4 + o as usize];
                    let expected_dealt = common_opponent_key(&plan.namespace, plan.unit, s, o);
                    if opp.source != DeckSource::Dealt
                        || opp.dealt.as_ref() != Some(&expected_dealt)
                    {
                        return Err(plan_err(format!(
                            "plan.decks[{}]: invalid d13 opponent o={o}",
                            base + 4 + o as usize
                        )));
                    }
                }
                let contrasts = [
                    (
                        0u8,
                        PairedBuildKind::CurrentInitial,
                        (base) as u32,
                        (base + 1) as u32,
                    ),
                    (
                        1u8,
                        PairedBuildKind::K1LastB1Last,
                        (base + 2) as u32,
                        (base) as u32,
                    ),
                    (
                        2u8,
                        PairedBuildKind::CandidateStated,
                        (base + 2) as u32,
                        (base + 3) as u32,
                    ),
                ];
                for (q, kind, deck_x, deck_y) in contrasts {
                    let mut gx = Vec::with_capacity(4);
                    let mut gy = Vec::with_capacity(4);
                    for o in 0..2u64 {
                        for j in 0..2u64 {
                            let group =
                                (12 * s + 4 * usize::from(q) + 2 * (o as usize) + j as usize)
                                    as u32;
                            let g_seed = seed(&[
                                SeedPart::Str(&plan.namespace),
                                SeedPart::Str("game"),
                                SeedPart::Str(&plan.run),
                                SeedPart::Int(plan.unit),
                                SeedPart::Int(s as u64),
                                SeedPart::Int(o),
                                SeedPart::Int(j),
                                SeedPart::Int(u64::from(q)),
                            ])?;
                            let opp_id = (base + 4 + o as usize) as u32;
                            for arm in 0..2u32 {
                                let idx = (2 * group + arm) as usize;
                                if arm == 0 {
                                    gx.push(idx as u32);
                                } else {
                                    gy.push(idx as u32);
                                }
                                let focal = if arm == 0 { deck_x } else { deck_y };
                                let (expected_decks, expected_chairs) = if j % 2 == 0 {
                                    ([focal, opp_id], [Some(s as u8), None])
                                } else {
                                    ([opp_id, focal], [None, Some(s as u8)])
                                };
                                let game = &plan.games[idx];
                                if game.group != group
                                    || game.role != GameRole::Common
                                    || game.pairing.is_some()
                                    || game.decks != expected_decks
                                    || game.chairs != expected_chairs
                                    || game.game_seed != g_seed
                                    || game.episode != j
                                {
                                    return Err(plan_err(format!(
                                        "plan.games[{idx}]: does not match d13 schedule"
                                    )));
                                }
                            }
                        }
                    }
                    let pb = &plan.paired_builds[3 * s + usize::from(q)];
                    if pb.kind != kind
                        || pb.chair != s as u8
                        || pb.deck_x != deck_x
                        || pb.deck_y != deck_y
                        || pb.opponents != vec![(base + 4) as u32, (base + 5) as u32]
                        || pb.games_x != gx
                        || pb.games_y != gy
                        || pb.q != Some(q)
                    {
                        return Err(plan_err(format!(
                            "plan.paired_builds[{}]: does not match d13 contrast q={q}",
                            3 * s + usize::from(q)
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// Strictly parses and validates a `PrepRequest` JSON (`requests/unit-<unit>.json`).
pub fn parse_and_validate_prep_request_json(
    json_text: &str,
) -> Result<PrepRequest, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    let top = expect_object_keys(
        &root,
        "prep_request",
        &[
            "schema",
            "kind",
            "family",
            "namespace",
            "run",
            "unit",
            "seeds",
            "pins",
            "chairs",
            "builds",
        ],
    )
    .map_err(plan_err)?;

    let schema = expect_str(&top[0].1, "prep_request.schema").map_err(plan_err)?;
    if schema != READ_PLAN_SCHEMA {
        return Err(plan_err(format!(
            "prep_request.schema: expected {READ_PLAN_SCHEMA:?}, got {schema:?}"
        )));
    }
    let kind = expect_str(&top[1].1, "prep_request.kind").map_err(plan_err)?;
    if kind != "prep_request" {
        return Err(plan_err(format!(
            "prep_request.kind: expected \"prep_request\", got {kind:?}"
        )));
    }
    let family_str = expect_str(&top[2].1, "prep_request.family").map_err(plan_err)?;
    let family = PrepFamily::from_str_name(family_str)
        .ok_or_else(|| plan_err(format!("prep_request.family: unknown {family_str:?}")))?;
    let namespace = expect_str(&top[3].1, "prep_request.namespace").map_err(plan_err)?;
    if !is_valid_token(namespace) || !family.is_valid_namespace(namespace) {
        return Err(plan_err(format!(
            "prep_request.namespace: invalid {namespace:?} for family {family_str:?}"
        )));
    }
    let run = expect_str(&top[4].1, "prep_request.run").map_err(plan_err)?;
    if !valid_read_run(namespace, run) {
        return Err(plan_err(format!("prep_request.run: invalid {run:?}")));
    }
    let unit = expect_u64(&top[5].1, "prep_request.unit").map_err(plan_err)?;
    validate_dose_unit(namespace, run, unit)?;
    let seeds = parse_seeds_v1(&top[6].1, "prep_request.seeds").map_err(plan_err)?;
    if seeds.draft_seed_namespace.as_deref() != Some(namespace)
        || seeds.pod_seed_namespace.as_deref() != Some(namespace)
    {
        return Err(plan_err(
            "prep_request.seeds: seed source namespaces must equal prep request namespace",
        ));
    }
    let expected_draft = seed(&[
        SeedPart::Str(namespace),
        SeedPart::Str("draft"),
        SeedPart::Str(run),
        SeedPart::Int(unit),
    ])?;
    let expected_pod = seed(&[
        SeedPart::Str(namespace),
        SeedPart::Str("pod"),
        SeedPart::Str(run),
        SeedPart::Int(unit),
    ])?;
    if seeds.draft_seed != Some(expected_draft) || seeds.pod_seed != Some(expected_pod) {
        return Err(plan_err(
            "prep_request.seeds: draft_seed/pod_seed disagree with section 3",
        ));
    }
    let pins = parse_pins_non_null(&top[7].1, "prep_request.pins").map_err(plan_err)?;
    let chairs = parse_plan_chairs(&top[8].1, "prep_request.chairs").map_err(plan_err)?;
    for (c, chair) in chairs.iter().enumerate() {
        let expected_role = if family == PrepFamily::Dose {
            ChairRole::Fixture
        } else {
            ChairRole::Learning
        };
        if chair.role != expected_role {
            return Err(plan_err(format!(
                "prep_request.chairs[{c}].role: expected {expected_role:?}"
            )));
        }
    }

    let builds_arr = expect_array(&top[9].1, "prep_request.builds").map_err(plan_err)?;
    let mut builds = Vec::with_capacity(builds_arr.len());
    for (idx, item) in builds_arr.iter().enumerate() {
        let bp = format!("prep_request.builds[{idx}]");
        let b = expect_object_keys(item, &bp, &["chair", "build", "builder", "row"])
            .map_err(plan_err)?;
        let chair = expect_u8(&b[0].1, &format!("{bp}.chair")).map_err(plan_err)?;
        if usize::from(chair) >= SEATS {
            return Err(plan_err(format!("{bp}.chair: out of range {chair}")));
        }
        let build = expect_u8(&b[1].1, &format!("{bp}.build")).map_err(plan_err)?;
        let builder = parse_builder_ref_v1(
            &b[2].1,
            DeckSource::Build,
            &OrderedJson::Null,
            &format!("{bp}.builder"),
        )
        .map_err(plan_err)?;
        let row_str = expect_str(&b[3].1, &format!("{bp}.row")).map_err(plan_err)?;
        let row = DeckRow::from_str_name(row_str)
            .ok_or_else(|| plan_err(format!("{bp}.row: unknown row {row_str:?}")))?;
        let Some(expected_build) = row.expected_build_index() else {
            return Err(plan_err(format!(
                "{bp}.row: prep build cannot have row \"opponent\""
            )));
        };
        if build != expected_build {
            return Err(plan_err(format!(
                "{bp}.build: row {row_str:?} requires build {expected_build}, got {build}"
            )));
        }
        if row == DeckRow::Stated && builder.kind != BuilderKind::Stated {
            return Err(plan_err(format!(
                "{bp}.builder: stated row requires builder.kind \"stated\""
            )));
        }
        builds.push(PrepBuildSpec {
            chair,
            build,
            builder,
            row,
        });
    }

    // Validate chair-then-row order per section 4.
    let expected_rows_per_chair: &[DeckRow] = match family {
        PrepFamily::BC | PrepFamily::C | PrepFamily::SizeC => {
            &[DeckRow::Candidate, DeckRow::Stated]
        }
        PrepFamily::B | PrepFamily::SizeB => &[DeckRow::Candidate],
        PrepFamily::Dose => {
            if builds.is_empty() {
                // Stage-1 `prep-panel` for dose has empty builds.
                &[]
            } else {
                &[DeckRow::Current, DeckRow::Initial]
            }
        }
        PrepFamily::D13 => &[
            DeckRow::B1Last,
            DeckRow::Initial,
            DeckRow::K1Last,
            DeckRow::Stated,
        ],
    };
    if !expected_rows_per_chair.is_empty() {
        let expected_len = SEATS * expected_rows_per_chair.len();
        if builds.len() != expected_len {
            return Err(plan_err(format!(
                "prep_request.builds: expected {expected_len} entries for family {family_str:?}, got {}",
                builds.len()
            )));
        }
        for chair in 0..SEATS {
            for (r_idx, &exp_row) in expected_rows_per_chair.iter().enumerate() {
                let b = &builds[chair * expected_rows_per_chair.len() + r_idx];
                if usize::from(b.chair) != chair || b.row != exp_row {
                    return Err(plan_err(format!(
                        "prep_request.builds: expected chair {chair} row {exp_row:?}"
                    )));
                }
            }
        }
    }

    Ok(PrepRequest {
        schema: schema.to_owned(),
        kind: kind.to_owned(),
        family,
        namespace: namespace.to_owned(),
        run: run.to_owned(),
        unit,
        seeds,
        pins,
        chairs,
        builds,
    })
}

/// Strictly parses and validates a `PrepResult` JSON (`exec-<e>/prep/unit-<unit>.json`).
pub fn parse_and_validate_prep_result_json(json_text: &str) -> Result<PrepResult, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    let top = expect_object_keys(
        &root,
        "prep_result",
        &["schema", "kind", "request_sha256", "draft", "builds"],
    )
    .map_err(plan_err)?;
    if expect_str(&top[0].1, "prep_result.schema").map_err(plan_err)? != READ_PLAN_SCHEMA {
        return Err(plan_err("prep_result.schema mismatch"));
    }
    if expect_str(&top[1].1, "prep_result.kind").map_err(plan_err)? != "prep_result" {
        return Err(plan_err("prep_result.kind mismatch"));
    }
    let request_sha256 = expect_sha256(&top[2].1, "prep_result.request_sha256")
        .map_err(plan_err)?
        .to_owned();
    let draft = parse_draft_record(&top[3].1, "prep_result.draft").map_err(plan_err)?;
    let builds_arr = expect_array(&top[4].1, "prep_result.builds").map_err(plan_err)?;
    let mut builds = Vec::with_capacity(builds_arr.len());
    for (idx, item) in builds_arr.iter().enumerate() {
        let bp = format!("prep_result.builds[{idx}]");
        let b = expect_object_keys(
            item,
            &bp,
            &["chair", "build", "builder", "row", "build_seed", "cards"],
        )
        .map_err(plan_err)?;
        let chair = expect_u8(&b[0].1, &format!("{bp}.chair")).map_err(plan_err)?;
        let build = expect_u8(&b[1].1, &format!("{bp}.build")).map_err(plan_err)?;
        let builder = parse_builder_ref_v1(
            &b[2].1,
            DeckSource::Build,
            &OrderedJson::Null,
            &format!("{bp}.builder"),
        )
        .map_err(plan_err)?;
        let row_str = expect_str(&b[3].1, &format!("{bp}.row")).map_err(plan_err)?;
        let row = DeckRow::from_str_name(row_str)
            .ok_or_else(|| plan_err(format!("{bp}.row: unknown {row_str:?}")))?;
        let build_seed = expect_u64(&b[4].1, &format!("{bp}.build_seed")).map_err(plan_err)?;
        let cards = parse_cards_40_ascending(&b[5].1, &format!("{bp}.cards")).map_err(plan_err)?;
        builds.push(PrepBuildResult {
            chair,
            build,
            builder,
            row,
            build_seed,
            cards,
        });
    }
    Ok(PrepResult {
        schema: READ_PLAN_SCHEMA,
        kind: "prep_result",
        request_sha256,
        draft,
        builds,
    })
}

fn d8_set_name(set: &str) -> (&str, u64) {
    set.rsplit_once("-restart-")
        .and_then(|(base, suffix)| positive_decimal(suffix).map(|index| (base, index)))
        .unwrap_or((set, 0))
}

#[allow(clippy::too_many_arguments)]
fn validate_d8_set(
    namespace: &str,
    run: &str,
    set: &str,
    kind: ManifestKind,
    units: [u64; 2],
    reserved: Option<[u64; 2]>,
    replaces: Option<&str>,
    retired: &[[u64; 2]],
) -> Result<(), PodRunnerError> {
    if reserved != Some(units) {
        return Err(plan_err("D8 set must reserve its full units range"));
    }
    let run_number = d8_run_number(run).expect("validated D8 run");
    let (base, restart) = match set.rsplit_once("-restart-") {
        Some((base, suffix)) => (
            base,
            Some(positive_decimal(suffix).ok_or_else(|| plan_err("invalid D8 restart suffix"))?),
        ),
        None => (set, None),
    };
    if dose_namespace(namespace) {
        if Some(units) != dose_panel_range(run) {
            return Err(plan_err(format!(
                "{namespace} set must use its run's entire panel range"
            )));
        }
        let prefix = if kind == ManifestKind::Prep {
            "prep-dose-"
        } else {
            "dose-"
        };
        let stage_one = kind == ManifestKind::Prep && set == "prep-panel";
        let is_dose = base
            .strip_prefix(prefix)
            .and_then(|ordinal| {
                (ordinal == "0")
                    .then_some(0)
                    .or_else(|| positive_decimal(ordinal))
            })
            .is_some_and(|ordinal| ordinal <= last_dose_ordinal(namespace));
        if !stage_one && !is_dose {
            return Err(plan_err(format!("invalid {namespace} set name")));
        }
    } else if kind != ManifestKind::Plans
        || base != "fixed"
        || restart != run_number.checked_sub(1).filter(|&n| n != 0)
        || units[1] - units[0] != 4
        || (run_number == 1 && units[0] != 0)
    {
        return Err(plan_err("invalid read-d8-aa set name or range"));
    }

    match (restart, replaces) {
        (None, None) if retired.is_empty() => Ok(()),
        (Some(restart), Some(previous)) if restart < run_number => {
            let (prior_run, prior_set) = previous
                .split_once('/')
                .ok_or_else(|| plan_err("D8 predecessor must be <run>/<set>"))?;
            let (prior_base, prior_index) = d8_set_name(prior_set);
            let valid_suffix = if namespace == "read-d8-aa" {
                prior_index.checked_add(1) == Some(restart)
            } else {
                prior_index < restart
            };
            if d8_run_number(prior_run).is_none_or(|previous| previous >= run_number)
                || prior_base != base
                || !valid_suffix
                || retired.iter().any(|range| range[1] > units[0])
                || retired
                    .windows(2)
                    .any(|ranges| ranges[0][1] >= ranges[1][0])
            {
                return Err(plan_err("invalid D8 predecessor or retired ranges"));
            }
            Ok(())
        }
        _ => Err(plan_err(
            "D8 replacement metadata disagrees with the set name",
        )),
    }
}

/// Strictly parses and validates a `manifest.json` (`READ-PLAN-v1` section 5).
pub fn parse_and_validate_manifest_json(json_text: &str) -> Result<SetManifest, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    let top = expect_object_keys(
        &root,
        "manifest",
        &[
            "schema",
            "kind",
            "family",
            "namespace",
            "run",
            "set",
            "interfaces",
            "declaration_sha256",
            "look",
            "units",
            "reserved",
            "pools_with",
            "panel_sha256",
            "prep_set",
            "replaces",
            "retired",
            "plans",
            "plan_set_sha256",
            "executions",
        ],
    )
    .map_err(plan_err)?;

    let schema = expect_str(&top[0].1, "manifest.schema").map_err(plan_err)?;
    if schema != READ_PLAN_SCHEMA {
        return Err(plan_err(format!(
            "manifest.schema: expected {READ_PLAN_SCHEMA:?}"
        )));
    }
    let kind = match expect_str(&top[1].1, "manifest.kind").map_err(plan_err)? {
        "plans" => ManifestKind::Plans,
        "prep" => ManifestKind::Prep,
        other => return Err(plan_err(format!("manifest.kind: invalid {other:?}"))),
    };
    let family = expect_str(&top[2].1, "manifest.family")
        .map_err(plan_err)?
        .to_owned();
    let namespace = expect_str(&top[3].1, "manifest.namespace")
        .map_err(plan_err)?
        .to_owned();
    if !is_valid_token(&namespace) {
        return Err(plan_err(format!(
            "manifest.namespace: invalid {namespace:?}"
        )));
    }
    let run = expect_str(&top[4].1, "manifest.run")
        .map_err(plan_err)?
        .to_owned();
    if !valid_read_run(&namespace, &run) {
        return Err(plan_err(format!("manifest.run: invalid {run:?}")));
    }
    let set = expect_str(&top[5].1, "manifest.set")
        .map_err(plan_err)?
        .to_owned();
    if set.is_empty() {
        return Err(plan_err("manifest.set: must be non-empty"));
    }
    let interfaces = expect_str(&top[6].1, "manifest.interfaces").map_err(plan_err)?;
    if interfaces != M4_INTERFACES_VERSION {
        return Err(plan_err(format!(
            "manifest.interfaces: expected {M4_INTERFACES_VERSION:?}, got {interfaces:?}"
        )));
    }
    let declaration_sha256 = expect_sha256(&top[7].1, "manifest.declaration_sha256")
        .map_err(plan_err)?
        .to_owned();
    let look = expect_opt_u8(&top[8].1, "manifest.look").map_err(plan_err)?;
    if !matches!(look, None | Some(1) | Some(2)) {
        return Err(plan_err(format!("manifest.look: invalid {look:?}")));
    }
    let parse_range = |val: &OrderedJson, p: &str| -> Result<[u64; 2], PodRunnerError> {
        let arr = expect_array(val, p).map_err(plan_err)?;
        if arr.len() != 2 {
            return Err(plan_err(format!("{p}: expected [first, end]")));
        }
        let first = expect_u64(&arr[0], &format!("{p}[0]")).map_err(plan_err)?;
        let end = expect_u64(&arr[1], &format!("{p}[1]")).map_err(plan_err)?;
        if first >= end {
            return Err(plan_err(format!(
                "{p}: expected first < end, got [{first}, {end})"
            )));
        }
        Ok([first, end])
    };
    let units = parse_range(&top[9].1, "manifest.units")?;
    let reserved = match &top[10].1 {
        OrderedJson::Null => None,
        other => Some(parse_range(other, "manifest.reserved")?),
    };
    let pools_with = expect_opt_sha256(&top[11].1, "manifest.pools_with")
        .map_err(plan_err)?
        .map(str::to_owned);
    if (look == Some(2)) != pools_with.is_some() {
        return Err(plan_err(
            "manifest.pools_with: must be non-null iff look == 2",
        ));
    }
    let panel_sha256 = expect_opt_sha256(&top[12].1, "manifest.panel_sha256")
        .map_err(plan_err)?
        .map(str::to_owned);
    let prep_set = expect_opt_str(&top[13].1, "manifest.prep_set")
        .map_err(plan_err)?
        .map(str::to_owned);
    let replaces = expect_opt_str(&top[14].1, "manifest.replaces")
        .map_err(plan_err)?
        .map(str::to_owned);
    let retired_arr = expect_array(&top[15].1, "manifest.retired").map_err(plan_err)?;
    let mut retired = Vec::with_capacity(retired_arr.len());
    for (idx, r_val) in retired_arr.iter().enumerate() {
        retired.push(parse_range(r_val, &format!("manifest.retired[{idx}]"))?);
    }

    if restart_namespace(&namespace) {
        validate_d8_set(
            &namespace,
            &run,
            &set,
            kind,
            units,
            reserved,
            replaces.as_deref(),
            &retired,
        )?;
    }

    // Validate family, namespace, panel_sha256, and prep_set consistency.
    let is_prep_panel = is_prep_panel_set(kind, &namespace, &set);
    match kind {
        ManifestKind::Plans => {
            let fam = PlanFamily::from_str_name(&family).ok_or_else(|| {
                plan_err(format!("manifest.family: unknown plan family {family:?}"))
            })?;
            if !fam.is_valid_namespace(&namespace) {
                return Err(plan_err(format!(
                    "manifest.namespace: {namespace:?} invalid for family {family:?}"
                )));
            }
            if fam.has_prep() != prep_set.is_some() {
                return Err(plan_err(
                    "manifest.prep_set: null pattern disagrees with family",
                ));
            }
            if fam.is_panel_family() != panel_sha256.is_some() {
                return Err(plan_err(
                    "manifest.panel_sha256: required for dose and d13 plan sets and null otherwise",
                ));
            }
        }
        ManifestKind::Prep => {
            let fam = PrepFamily::from_str_name(&family).ok_or_else(|| {
                plan_err(format!("manifest.family: unknown prep family {family:?}"))
            })?;
            if !fam.is_valid_namespace(&namespace) {
                return Err(plan_err(format!(
                    "manifest.namespace: {namespace:?} invalid for prep family {family:?}"
                )));
            }
            if prep_set.is_some() {
                return Err(plan_err(
                    "manifest.prep_set: must be null on prep manifests",
                ));
            }
            if is_prep_panel {
                if !fam.is_panel_family() {
                    return Err(plan_err(
                        "prep-panel manifest must have family \"dose\" or \"d13\"",
                    ));
                }
                if panel_sha256.is_some() {
                    return Err(plan_err(
                        "manifest.panel_sha256: prep-panel must have panel_sha256 == null",
                    ));
                }
            } else if fam.is_panel_family() != panel_sha256.is_some() {
                return Err(plan_err(
                    "manifest.panel_sha256: required for dose/d13 prep sets other than prep-panel and null otherwise",
                ));
            }
        }
    }

    let plans_arr = expect_array(&top[16].1, "manifest.plans").map_err(plan_err)?;
    let mut plans = Vec::with_capacity(plans_arr.len());
    let mut prev_id: Option<u64> = None;
    for (idx, p_val) in plans_arr.iter().enumerate() {
        let pp = format!("manifest.plans[{idx}]");
        match kind {
            ManifestKind::Plans => {
                let e = expect_object_keys(p_val, &pp, &["pod_index", "file", "sha256"])
                    .map_err(plan_err)?;
                let pod_index =
                    expect_u64(&e[0].1, &format!("{pp}.pod_index")).map_err(plan_err)?;
                if let Some(prev) = prev_id {
                    if pod_index <= prev {
                        return Err(plan_err(format!(
                            "{pp}: pod_index {pod_index} must be strictly greater than {prev}"
                        )));
                    }
                }
                prev_id = Some(pod_index);
                let file = expect_str(&e[1].1, &format!("{pp}.file")).map_err(plan_err)?;
                let expected_file = format!("plans/pod-{pod_index}.json");
                if file != expected_file {
                    return Err(plan_err(format!(
                        "{pp}.file: expected {expected_file:?}, got {file:?}"
                    )));
                }
                let digest = expect_sha256(&e[2].1, &format!("{pp}.sha256"))
                    .map_err(plan_err)?
                    .to_owned();
                plans.push(ManifestEntry::Pod(ManifestPodEntry {
                    pod_index,
                    file: file.to_owned(),
                    sha256: digest,
                }));
            }
            ManifestKind::Prep => {
                let e = expect_object_keys(p_val, &pp, &["unit", "file", "sha256"])
                    .map_err(plan_err)?;
                let unit = expect_u64(&e[0].1, &format!("{pp}.unit")).map_err(plan_err)?;
                if let Some(prev) = prev_id {
                    if unit <= prev {
                        return Err(plan_err(format!(
                            "{pp}: unit {unit} must be strictly greater than {prev}"
                        )));
                    }
                }
                prev_id = Some(unit);
                let file = expect_str(&e[1].1, &format!("{pp}.file")).map_err(plan_err)?;
                let expected_file = format!("requests/unit-{unit}.json");
                if file != expected_file {
                    return Err(plan_err(format!(
                        "{pp}.file: expected {expected_file:?}, got {file:?}"
                    )));
                }
                let digest = expect_sha256(&e[2].1, &format!("{pp}.sha256"))
                    .map_err(plan_err)?
                    .to_owned();
                plans.push(ManifestEntry::Unit(ManifestUnitEntry {
                    unit,
                    file: file.to_owned(),
                    sha256: digest,
                }));
            }
        }
    }

    let plan_set_sha256 = expect_sha256(&top[17].1, "manifest.plan_set_sha256")
        .map_err(plan_err)?
        .to_owned();
    let computed_set_sha = compute_plan_set_sha256(&plans)?;
    if plan_set_sha256 != computed_set_sha {
        return Err(plan_err(format!(
            "manifest.plan_set_sha256: expected {computed_set_sha}, got {plan_set_sha256}"
        )));
    }

    let exec_arr = expect_array(&top[18].1, "manifest.executions").map_err(plan_err)?;
    let mut executions = Vec::with_capacity(exec_arr.len());
    const EXEC_KEYS: &[&str] = &["execution", "reason", "expired_games", "binary", "platform"];
    // D7 reads the same ordered prep extension to the five played execution keys.
    const PREP_KEYS: &[&str] = &[
        "execution",
        "reason",
        "expired_games",
        "binary",
        "platform",
        "claim_id",
    ];
    for (idx, ex_val) in exec_arr.iter().enumerate() {
        let ep = format!("manifest.executions[{idx}]");
        let keys = if kind == ManifestKind::Prep
            && (namespace != "test"
                || matches!(ex_val, OrderedJson::Object(entries) if entries.len() == PREP_KEYS.len()))
        {
            PREP_KEYS
        } else {
            EXEC_KEYS
        };
        let e = expect_object_keys(ex_val, &ep, keys).map_err(plan_err)?;
        let claim_id = e
            .get(5)
            .map(|(_, value)| {
                let claim = expect_str(value, &format!("{ep}.claim_id")).map_err(plan_err)?;
                if claim.trim().is_empty() {
                    return Err(plan_err(format!("{ep}.claim_id must be nonempty")));
                }
                Ok(claim.to_owned())
            })
            .transpose()?;
        let execution = expect_u64(&e[0].1, &format!("{ep}.execution")).map_err(plan_err)?;
        if execution != idx as u64 {
            return Err(plan_err(format!(
                "{ep}.execution: expected sequential index {idx}, got {execution}"
            )));
        }
        let reason = match expect_str(&e[1].1, &format!("{ep}.reason")).map_err(plan_err)? {
            "first" => ExecutionReason::First,
            "watchdog_rerun" => ExecutionReason::WatchdogRerun,
            "prep_retry" => ExecutionReason::PrepRetry,
            other => return Err(plan_err(format!("{ep}.reason: unknown {other:?}"))),
        };
        let exp_arr = expect_array(&e[2].1, &format!("{ep}.expired_games")).map_err(plan_err)?;
        let mut expired_games = Vec::with_capacity(exp_arr.len());
        for (i, pair_val) in exp_arr.iter().enumerate() {
            let pair =
                expect_array(pair_val, &format!("{ep}.expired_games[{i}]")).map_err(plan_err)?;
            if pair.len() != 2 {
                return Err(plan_err(format!(
                    "{ep}.expired_games[{i}]: expected [pod_index, game]"
                )));
            }
            expired_games.push([
                expect_u64(&pair[0], &format!("{ep}.expired_games[{i}][0]")).map_err(plan_err)?,
                expect_u64(&pair[1], &format!("{ep}.expired_games[{i}][1]")).map_err(plan_err)?,
            ]);
        }
        let binary = expect_sha256(&e[3].1, &format!("{ep}.binary"))
            .map_err(plan_err)?
            .to_owned();
        let platform = expect_str(&e[4].1, &format!("{ep}.platform"))
            .map_err(plan_err)?
            .to_owned();
        if platform.is_empty() {
            return Err(plan_err(format!("{ep}.platform: must be non-empty")));
        }

        match kind {
            ManifestKind::Plans => {
                if execution == 0 {
                    if reason != ExecutionReason::First || !expired_games.is_empty() {
                        return Err(plan_err(format!(
                            "{ep}: execution 0 requires reason=\"first\" and empty expired_games"
                        )));
                    }
                } else if execution == 1 {
                    if reason != ExecutionReason::WatchdogRerun || expired_games.is_empty() {
                        return Err(plan_err(format!(
                            "{ep}: execution 1 requires reason=\"watchdog_rerun\" and non-empty expired_games"
                        )));
                    }
                } else {
                    return Err(plan_err(
                        "manifest.executions: plan sets never allow execution >= 2",
                    ));
                }
            }
            ManifestKind::Prep => {
                if !expired_games.is_empty() {
                    return Err(plan_err(format!(
                        "{ep}.expired_games: prep sets must have empty expired_games"
                    )));
                }
                if execution == 0 && reason != ExecutionReason::First {
                    return Err(plan_err(format!(
                        "{ep}.reason: prep execution 0 requires \"first\""
                    )));
                }
                if execution >= 1 && reason != ExecutionReason::PrepRetry {
                    return Err(plan_err(format!(
                        "{ep}.reason: prep execution {execution} requires \"prep_retry\""
                    )));
                }
            }
        }

        executions.push(ManifestExecutionEntry {
            execution,
            reason,
            expired_games,
            binary,
            platform,
            claim_id,
        });
    }

    Ok(SetManifest {
        schema: schema.to_owned(),
        kind,
        family,
        namespace,
        run,
        set,
        interfaces: interfaces.to_owned(),
        declaration_sha256,
        look,
        units,
        reserved,
        pools_with,
        panel_sha256,
        prep_set,
        replaces,
        retired,
        plans,
        plan_set_sha256,
        executions,
    })
}

/// Strictly parses and validates a stage-2 `panel.json` document.
pub fn parse_and_validate_panel_json(json_text: &str) -> Result<PanelDocument, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    let top = expect_object_keys(
        &root,
        "panel",
        &[
            "schema",
            "kind",
            "namespace",
            "run",
            "units",
            "inputs",
            "pins",
            "prep_set_sha256",
            "prep_execution",
            "prep_outputs",
            "drafts",
        ],
    )
    .map_err(plan_err)?;

    let schema = expect_str(&top[0].1, "panel.schema").map_err(plan_err)?;
    if schema != READ_PLAN_SCHEMA {
        return Err(plan_err("panel.schema mismatch"));
    }
    let kind = expect_str(&top[1].1, "panel.kind").map_err(plan_err)?;
    if kind != "panel" {
        return Err(plan_err("panel.kind must be \"panel\""));
    }
    let namespace = expect_str(&top[2].1, "panel.namespace")
        .map_err(plan_err)?
        .to_owned();
    if !is_valid_token(&namespace) {
        return Err(plan_err("panel.namespace invalid"));
    }
    let run = expect_str(&top[3].1, "panel.run")
        .map_err(plan_err)?
        .to_owned();
    if !valid_read_run(&namespace, &run) {
        return Err(plan_err("panel.run invalid"));
    }
    let units_arr = expect_array(&top[4].1, "panel.units").map_err(plan_err)?;
    if units_arr.len() != 2 {
        return Err(plan_err("panel.units: expected [first, end]"));
    }
    let units = [
        expect_u64(&units_arr[0], "panel.units[0]").map_err(plan_err)?,
        expect_u64(&units_arr[1], "panel.units[1]").map_err(plan_err)?,
    ];
    if units[0] >= units[1] {
        return Err(plan_err("panel.units: expected first < end"));
    }
    let expected = if dose_namespace(&namespace) {
        dose_panel_range(&run)
    } else {
        Some([0, PANEL_UNITS_END])
    };
    if namespace != "test" && Some(units) != expected {
        return Err(plan_err(format!(
            "panel.units: range {units:?} disagrees with {namespace}/{run}"
        )));
    }
    let inputs = parse_plan_inputs(&top[5].1, true, "panel.inputs").map_err(plan_err)?;
    let pins = parse_pins_non_null(&top[6].1, "panel.pins").map_err(plan_err)?;
    let prep_set_sha256 = expect_sha256(&top[7].1, "panel.prep_set_sha256")
        .map_err(plan_err)?
        .to_owned();
    let prep_execution = expect_u64(&top[8].1, "panel.prep_execution").map_err(plan_err)?;

    let out_arr = expect_array(&top[9].1, "panel.prep_outputs").map_err(plan_err)?;
    let mut prep_outputs = Vec::with_capacity(out_arr.len());
    for (idx, item) in out_arr.iter().enumerate() {
        let p = format!("panel.prep_outputs[{idx}]");
        let e = expect_object_keys(item, &p, &["unit", "sha256"]).map_err(plan_err)?;
        prep_outputs.push(PanelPrepOutput {
            unit: expect_u64(&e[0].1, &format!("{p}.unit")).map_err(plan_err)?,
            sha256: expect_sha256(&e[1].1, &format!("{p}.sha256"))
                .map_err(plan_err)?
                .to_owned(),
        });
    }

    let drafts_arr = expect_array(&top[10].1, "panel.drafts").map_err(plan_err)?;
    let expected_count =
        usize::try_from(units[1] - units[0]).map_err(|_| plan_err("panel.units range overflow"))?;
    if prep_outputs.len() != expected_count || drafts_arr.len() != expected_count {
        return Err(plan_err(format!(
            "panel: expected {expected_count} prep_outputs and drafts"
        )));
    }
    let mut drafts = Vec::with_capacity(drafts_arr.len());
    for (idx, item) in drafts_arr.iter().enumerate() {
        let dp = format!("panel.drafts[{idx}]");
        let d = expect_object_keys(
            item,
            &dp,
            &["unit", "seeds", "pools", "opponents", "games", "built"],
        )
        .map_err(plan_err)?;
        let unit = expect_u64(&d[0].1, &format!("{dp}.unit")).map_err(plan_err)?;
        let expected_unit = units[0] + idx as u64;
        if unit != expected_unit {
            return Err(plan_err(format!(
                "{dp}.unit: expected {expected_unit}, got {unit}"
            )));
        }
        let seeds = parse_seeds_v1(&d[1].1, &format!("{dp}.seeds")).map_err(plan_err)?;
        let pools = parse_pools_8x45(&d[2].1, &format!("{dp}.pools")).map_err(plan_err)?;
        let opp_arr = expect_array(&d[3].1, &format!("{dp}.opponents")).map_err(plan_err)?;
        let mut opponents = Vec::with_capacity(opp_arr.len());
        for (o_idx, o_val) in opp_arr.iter().enumerate() {
            opponents.push(
                parse_plan_deck(o_val, None, true, &format!("{dp}.opponents[{o_idx}]"))
                    .map_err(plan_err)?,
            );
        }
        let games_arr = expect_array(&d[4].1, &format!("{dp}.games")).map_err(plan_err)?;
        let mut games = Vec::with_capacity(games_arr.len());
        for (g_idx, g_val) in games_arr.iter().enumerate() {
            games.push(
                parse_plan_game(g_val, g_idx as u32, &format!("{dp}.games[{g_idx}]"))
                    .map_err(plan_err)?,
            );
        }
        let built = match &d[5].1 {
            OrderedJson::Null => None,
            OrderedJson::Array(b_arr) => {
                let mut list = Vec::with_capacity(b_arr.len());
                for (b_idx, b_val) in b_arr.iter().enumerate() {
                    list.push(
                        parse_plan_deck(b_val, None, true, &format!("{dp}.built[{b_idx}]"))
                            .map_err(plan_err)?,
                    );
                }
                Some(list)
            }
            _ => return Err(plan_err(format!("{dp}.built: expected array or null"))),
        };
        drafts.push(PanelDraftEntry {
            unit,
            seeds,
            pools,
            opponents,
            games,
            built,
        });
    }

    Ok(PanelDocument {
        schema: schema.to_owned(),
        kind: kind.to_owned(),
        namespace,
        run,
        units,
        inputs,
        pins,
        prep_set_sha256,
        prep_execution,
        prep_outputs,
        drafts,
    })
}

/// Strictly parses and validates a plan-set `execution.json` receipt.
/// Whether a receipt object names a platform (every layout but v3's).
fn receipt_has_platform(root: &OrderedJson) -> bool {
    matches!(root, OrderedJson::Object(entries) if entries.iter().any(|(key, _)| key == "platform"))
}

/// A dose-m5 plan receipt as written: no platform (v3).
#[derive(Serialize)]
struct PlanExecutionReceiptV3<'a> {
    execution: u64,
    plan_set_sha256: &'a str,
    binary: &'a str,
    ended: PlanExecutionEnded,
    records: &'a [ExecutionRecordEntry],
}

/// A dose-m5 prep receipt as written: no platform (v3).
#[derive(Serialize)]
struct PrepExecutionReceiptV3<'a> {
    execution: u64,
    plan_set_sha256: &'a str,
    binary: &'a str,
    ended: PrepExecutionEnded,
    outputs: &'a [PrepOutputEntry],
}

/// A plan receipt's canonical text. PR4 round A2 (advisory): a dose-m5
/// receipt carries no PID, host or platform; its platform is its manifest
/// execution entry's, outside the receipt.
pub fn plan_execution_receipt_text(
    receipt: &PlanExecutionReceipt,
    m5: bool,
) -> Result<String, PodRunnerError> {
    if m5 {
        to_canonical_pretty_json(&PlanExecutionReceiptV3 {
            execution: receipt.execution,
            plan_set_sha256: &receipt.plan_set_sha256,
            binary: &receipt.binary,
            ended: receipt.ended,
            records: &receipt.records,
        })
    } else {
        to_canonical_pretty_json(receipt)
    }
}

/// [`plan_execution_receipt_text`] for a prep receipt.
fn prep_execution_receipt_text(
    receipt: &PrepExecutionReceipt,
    m5: bool,
) -> Result<String, PodRunnerError> {
    if m5 {
        to_canonical_pretty_json(&PrepExecutionReceiptV3 {
            execution: receipt.execution,
            plan_set_sha256: &receipt.plan_set_sha256,
            binary: &receipt.binary,
            ended: receipt.ended,
            outputs: &receipt.outputs,
        })
    } else {
        to_canonical_pretty_json(receipt)
    }
}

/// PR4 round A4 item A (review item 3): a receipt's layout by its keys, never by
/// a value: a dose-m5 receipt has no `platform` key at all (an empty value is
/// not its layout), and every other receipt names its platform.
fn receipt_layout_ok(text: &str, m5: bool) -> Result<bool, PodRunnerError> {
    let root = JsonParser::new(text).parse_root().map_err(plan_err)?;
    Ok(receipt_has_platform(&root) != m5)
}

/// Whether `path` is a regular file by its own metadata (a link, a folder or a
/// FIFO is not), checked before it is opened (PR4 round A4 item A, review item
/// 5). A failed lookup is an error.
fn regular_file(path: &Path) -> Result<bool, PodRunnerError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => Ok(metadata.file_type().is_file()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PodRunnerError::Io(format!("{}: {error}", path.display()))),
    }
}

/// [`regular_file`], refused when not.
fn require_regular_file(path: &Path) -> Result<(), PodRunnerError> {
    if regular_file(path)? {
        Ok(())
    } else {
        Err(plan_err(format!(
            "{} is not a regular file",
            path.display()
        )))
    }
}

/// PR4 round B2 (Neon finding 5, advisory 1): the bytes of `path`, opened only
/// once its own metadata shows a regular file, so a link, a folder or a FIFO
/// is refused before any open, alike on every platform. A failed lookup,
/// absence included, is an I/O error, as a failed read was.
fn read_regular(path: &Path) -> Result<Vec<u8>, PodRunnerError> {
    let io = |error: std::io::Error| PodRunnerError::Io(format!("{}: {error}", path.display()));
    if !fs::symlink_metadata(path)
        .map_err(io)?
        .file_type()
        .is_file()
    {
        return Err(plan_err(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    fs::read(path).map_err(io)
}

/// [`read_regular`] of a UTF-8 text: an invalid one is an I/O error, as a
/// failed `read_to_string` was (PR4 round B3: one read path).
fn read_regular_text(path: &Path) -> Result<String, PodRunnerError> {
    String::from_utf8(read_regular(path)?)
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display())))
}

/// [`read_regular`] of a file that may be absent: None when its own metadata
/// shows nothing at `path`.
fn read_regular_if_present(path: &Path) -> Result<Option<Vec<u8>>, PodRunnerError> {
    if !entry_present(path)? {
        return Ok(None);
    }
    read_regular(path).map(Some)
}

/// PR4 round B2 (Neon finding 5): whether execution directory `exec_dir` holds
/// a receipt, probed only once `exec_dir` is a directory by its own metadata.
/// Anything else standing at `exec-<e>` (a regular file, a link, a FIFO) is
/// refused on every platform: probing `exec-<e>/execution.json` through a file
/// failed with ENOTDIR on Linux but read as absent on Windows. An absent
/// `exec_dir` holds none.
fn exec_receipt_present(exec_dir: &Path) -> Result<bool, PodRunnerError> {
    Ok(exec_slot_present(exec_dir)? && entry_present(&exec_dir.join("execution.json"))?)
}

/// PR4 round B4 (Neon advisory): whether execution slot `exec_dir` is
/// present, by its own metadata: absent is false, a directory true, and
/// anything else (a regular file, a link, dangling or not, a FIFO) refused,
/// before any probe through the slot (read_sets.py's `_exec_slot_present`).
fn exec_slot_present(exec_dir: &Path) -> Result<bool, PodRunnerError> {
    match fs::symlink_metadata(exec_dir) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PodRunnerError::Io(format!(
            "{}: {error}",
            exec_dir.display()
        ))),
        Ok(metadata) if !metadata.file_type().is_dir() => Err(plan_err(format!(
            "{} is not a directory",
            exec_dir.display()
        ))),
        Ok(_) => Ok(true),
    }
}

/// A receipt's platform against its manifest entry: a dose-m5 receipt names
/// none (v3), every other receipt names its entry's.
fn receipt_platform_ok(receipt: &str, entry: &str, m5: bool) -> bool {
    if m5 {
        receipt.is_empty()
    } else {
        receipt == entry
    }
}

pub fn parse_and_validate_plan_execution_receipt_json(
    json_text: &str,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    // PR4 round A2 (advisory): a v3 (dose-m5) receipt names no platform; the
    // platform is its manifest execution entry's. Older receipts keep it.
    let v3 = !receipt_has_platform(&root);
    let keys: &[&str] = if v3 {
        &["execution", "plan_set_sha256", "binary", "ended", "records"]
    } else {
        &[
            "execution",
            "plan_set_sha256",
            "binary",
            "platform",
            "ended",
            "records",
        ]
    };
    let top = expect_object_keys(&root, "execution", keys).map_err(plan_err)?;
    let shift = usize::from(!v3);
    let execution = expect_u64(&top[0].1, "execution.execution").map_err(plan_err)?;
    let plan_set_sha256 = expect_sha256(&top[1].1, "execution.plan_set_sha256")
        .map_err(plan_err)?
        .to_owned();
    let binary = expect_sha256(&top[2].1, "execution.binary")
        .map_err(plan_err)?
        .to_owned();
    let platform = if v3 {
        String::new()
    } else {
        expect_str(&top[3].1, "execution.platform")
            .map_err(plan_err)?
            .to_owned()
    };
    let ended = match expect_str(&top[3 + shift].1, "execution.ended").map_err(plan_err)? {
        "complete" => PlanExecutionEnded::Complete,
        "watchdog_stop" => PlanExecutionEnded::WatchdogStop,
        "interrupted" => PlanExecutionEnded::Interrupted,
        other => return Err(plan_err(format!("execution.ended: invalid {other:?}"))),
    };
    let rec_arr = expect_array(&top[4 + shift].1, "execution.records").map_err(plan_err)?;
    let mut records = Vec::with_capacity(rec_arr.len());
    for (idx, item) in rec_arr.iter().enumerate() {
        let rp = format!("execution.records[{idx}]");
        let e =
            expect_object_keys(item, &rp, &["pod_index", "sha256", "status"]).map_err(plan_err)?;
        let pod_index = expect_u64(&e[0].1, &format!("{rp}.pod_index")).map_err(plan_err)?;
        let sha256 = expect_sha256(&e[1].1, &format!("{rp}.sha256"))
            .map_err(plan_err)?
            .to_owned();
        let status = match expect_str(&e[2].1, &format!("{rp}.status")).map_err(plan_err)? {
            "complete" => PodStatus::Complete,
            "stopped" => PodStatus::Stopped,
            other => return Err(plan_err(format!("{rp}.status: invalid {other:?}"))),
        };
        records.push(ExecutionRecordEntry {
            pod_index,
            sha256,
            status,
        });
    }
    Ok(PlanExecutionReceipt {
        execution,
        plan_set_sha256,
        binary,
        platform,
        ended,
        records,
    })
}

/// Strictly parses and validates a prep-set `execution.json` receipt.
pub fn parse_and_validate_prep_execution_receipt_json(
    json_text: &str,
) -> Result<PrepExecutionReceipt, PodRunnerError> {
    let root = JsonParser::new(json_text).parse_root().map_err(plan_err)?;
    // PR4 round A2 (advisory): a v3 (dose-m5) prep receipt names no platform.
    let v3 = !receipt_has_platform(&root);
    let keys: &[&str] = if v3 {
        &["execution", "plan_set_sha256", "binary", "ended", "outputs"]
    } else {
        &[
            "execution",
            "plan_set_sha256",
            "binary",
            "platform",
            "ended",
            "outputs",
        ]
    };
    let top = expect_object_keys(&root, "execution", keys).map_err(plan_err)?;
    let shift = usize::from(!v3);
    let execution = expect_u64(&top[0].1, "execution.execution").map_err(plan_err)?;
    let plan_set_sha256 = expect_sha256(&top[1].1, "execution.plan_set_sha256")
        .map_err(plan_err)?
        .to_owned();
    let binary = expect_sha256(&top[2].1, "execution.binary")
        .map_err(plan_err)?
        .to_owned();
    let platform = if v3 {
        String::new()
    } else {
        expect_str(&top[3].1, "execution.platform")
            .map_err(plan_err)?
            .to_owned()
    };
    let ended = match expect_str(&top[3 + shift].1, "execution.ended").map_err(plan_err)? {
        "complete" => PrepExecutionEnded::Complete,
        "interrupted" => PrepExecutionEnded::Interrupted,
        other => return Err(plan_err(format!("execution.ended: invalid {other:?}"))),
    };
    let out_arr = expect_array(&top[4 + shift].1, "execution.outputs").map_err(plan_err)?;
    let mut outputs = Vec::with_capacity(out_arr.len());
    for (idx, item) in out_arr.iter().enumerate() {
        let op = format!("execution.outputs[{idx}]");
        let e = expect_object_keys(item, &op, &["unit", "sha256", "status"]).map_err(plan_err)?;
        let unit = expect_u64(&e[0].1, &format!("{op}.unit")).map_err(plan_err)?;
        let sha256 = expect_sha256(&e[1].1, &format!("{op}.sha256"))
            .map_err(plan_err)?
            .to_owned();
        let status = expect_str(&e[2].1, &format!("{op}.status"))
            .map_err(plan_err)?
            .to_owned();
        if status != "complete" {
            return Err(plan_err(format!(
                "{op}.status: expected \"complete\", got {status:?}"
            )));
        }
        outputs.push(PrepOutputEntry {
            unit,
            sha256,
            status,
        });
    }
    Ok(PrepExecutionReceipt {
        execution,
        plan_set_sha256,
        binary,
        platform,
        ended,
        outputs,
    })
}

// ---------------------------------------------------------------------------
// Runtime pin, declaration, and two-stage panel verification (`READ-PLAN-v1` s6)
// ---------------------------------------------------------------------------

fn verify_d8_launch(
    set_dir: &Path,
    manifest: &SetManifest,
    verification: &RuntimeVerification,
) -> Result<(), PodRunnerError> {
    let restart = if d8_namespace(&manifest.namespace) && manifest.run != "v1" {
        let pin = verification.shakedown_manifest.as_ref().ok_or_else(|| {
            plan_err("D8 restart requires the pinned shakedown manifest and records repository")
        })?;
        Some(shakedown::authorize_restart(manifest, pin)?)
    } else if m5_namespace(&manifest.namespace) {
        // PR4 round A2 finding 5: every dose-m5 execution, v1 included, runs
        // only under the M5 launcher's verified context for exactly this set.
        let bound = verification.m5_binding.as_ref().is_some_and(|context| {
            context.run == manifest.run
                && context.set == manifest.set
                && context.plan_set_sha256 == manifest.plan_set_sha256
        });
        if !bound {
            return Err(plan_err(
                "a dose-m5 set runs only under the M5 launcher's verified m5_read_set binding for it",
            ));
        }
        if manifest.run == "v1" {
            None
        } else {
            // D11.5 item 4: a restart lineage trains B1 again from update 0,
            // so every ordinal is read again on its fresh panel.
            if !verification
                .m5_binding
                .as_ref()
                .is_some_and(|context| context.restart_authorized)
            {
                return Err(plan_err(
                    "a dose-m5 restart run needs its lineage's signed restart entry and its m5_read_set entry",
                ));
            }
            Some(RestartKind::Amendment)
        }
    } else {
        None
    };
    verify_d8_history(set_dir, manifest, restart)
}

fn verify_d8_history(
    set_dir: &Path,
    manifest: &SetManifest,
    restart_kind: Option<RestartKind>,
) -> Result<(), PodRunnerError> {
    if !restart_namespace(&manifest.namespace) {
        return Ok(());
    }
    let set_dir = fs::canonicalize(set_dir)
        .map_err(|error| PodRunnerError::Io(format!("{}: {error}", set_dir.display())))?;
    let run_dir = set_dir
        .parent()
        .ok_or_else(|| plan_err("D8 set has no run directory"))?;
    let namespace_dir = run_dir
        .parent()
        .ok_or_else(|| plan_err("D8 set has no namespace directory"))?;
    for (dir, name) in [
        (set_dir.as_path(), manifest.set.as_str()),
        (run_dir, manifest.run.as_str()),
        (namespace_dir, manifest.namespace.as_str()),
    ] {
        if dir.file_name().and_then(|name| name.to_str()) != Some(name) {
            return Err(plan_err(
                "D8 set path disagrees with <namespace>/<run>/<set>",
            ));
        }
    }

    let run_number = d8_run_number(&manifest.run).expect("validated D8 run");
    if run_number == 1 {
        return Ok(());
    }
    let restart_kind = restart_kind.ok_or_else(|| plan_err("D8 restart is not authorized"))?;
    let earlier = read_d8_history(namespace_dir, manifest, run_number)?;
    let end_of_reservations = earlier
        .iter()
        .map(|(_, _, prior)| prior.units[1])
        .max()
        .unwrap_or(0);
    if manifest.units[0] < end_of_reservations
        || (manifest.namespace == "read-d8-aa"
            && (end_of_reservations == 0 || manifest.units[0] != end_of_reservations))
    {
        return Err(plan_err(
            "D8 restart must start after the earlier namespace reservations",
        ));
    }

    let (base, restart_index) = d8_set_name(&manifest.set);
    let matching = |(n, _, prior): &&(u64, PathBuf, SetManifest)| {
        (*n < run_number) && prior.kind == manifest.kind && d8_set_name(&prior.set).0 == base
    };
    let latest = earlier
        .iter()
        .filter(matching)
        .max_by_key(|(n, _, prior)| (*n, d8_set_name(&prior.set).1));

    if let Some(predecessor) = &manifest.replaces {
        let (number, path, prior) =
            latest.ok_or_else(|| plan_err("D8 predecessor manifest is missing"))?;
        if format!("v{number}/{}", prior.set) != *predecessor || prior.family != manifest.family {
            return Err(plan_err(
                "D8 replacement must name the latest set of its family and kind",
            ));
        }
        if dose_namespace(&manifest.namespace) {
            let expected = 1 + earlier
                .iter()
                .filter(matching)
                .filter(|(_, _, prior)| d8_set_name(&prior.set).1 != 0)
                .count() as u64;
            if restart_index != expected {
                return Err(plan_err(format!(
                    "dose restart index must be {expected} by namespace history"
                )));
            }
        }
        if d8_set_status(path, prior)? != D8SetStatus::Interrupted {
            return Err(plan_err("D8 predecessor is not a restartable interruption"));
        }
        let unused = d8_unused_reserved_ranges(path, prior)?;
        if manifest.retired != unused {
            return Err(plan_err(format!(
                "D8 retired ranges must equal the predecessor's unused units {unused:?}"
            )));
        }
    } else if dose_namespace(&manifest.namespace) && base != "prep-panel" {
        if let Some((_, path, prior)) = latest {
            if d8_set_status(path, prior)? == D8SetStatus::Interrupted {
                return Err(plan_err("the latest interrupted dose set must be replaced"));
            }
        }
        if restart_kind == RestartKind::Note {
            let dose_name = base.strip_prefix("prep-").unwrap_or(base);
            let latest_plan = earlier
                .iter()
                .filter(|(_, _, prior)| {
                    prior.kind == ManifestKind::Plans && d8_set_name(&prior.set).0 == dose_name
                })
                .max_by_key(|(n, _, prior)| (*n, d8_set_name(&prior.set).1));
            let status = latest_plan
                .map(|(_, path, prior)| d8_set_status(path, prior))
                .transpose()?;
            if status == Some(D8SetStatus::Complete) {
                return Err(plan_err(
                    "a same-build restart cannot replay a completed dose ordinal",
                ));
            }
        }
    }
    Ok(())
}

fn read_d8_history(
    namespace_dir: &Path,
    current: &SetManifest,
    run_number: u64,
) -> Result<Vec<(u64, PathBuf, SetManifest)>, PodRunnerError> {
    let mut earlier = Vec::new();
    let dose_restart = dose_namespace(&current.namespace) && current.replaces.is_some();
    let current_name = d8_set_name(&current.set);
    for entry in read_dir_if_present(namespace_dir)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Some(n) = d8_run_number(&name).filter(|_| entry.path().is_dir()) else {
            continue;
        };
        for entry in read_dir_if_present(&entry.path())? {
            let path = entry.path();
            // PR4 round B4 (Neon advisory): a set is a folder (a link
            // followed, as read_sets.py's is_dir() follows one), so a stray
            // file in v<n>/ is passed over on every platform: probing
            // `<file>/manifest.json` failed with ENOTDIR on Linux but read as
            // absent on Windows.
            if !path.is_dir() {
                continue;
            }
            // PR4 round B3: present by its own metadata, then the one read path.
            if !entry_present(&path.join("manifest.json"))? {
                continue;
            }
            let text = read_regular_text(&path.join("manifest.json"))?;
            let manifest = parse_and_validate_manifest_json(&text)?;
            if manifest.namespace != current.namespace
                || manifest.run != name
                || path.file_name().and_then(|name| name.to_str()) != Some(&manifest.set)
            {
                return Err(plan_err("D8 manifest disagrees with its directory"));
            }
            if manifest.run == current.run && manifest.set == current.set {
                continue;
            }
            if current.replaces.is_some() && manifest.replaces == current.replaces {
                return Err(plan_err(
                    "D8 predecessor is already replaced (forked history)",
                ));
            }
            if dose_restart
                && manifest.kind == current.kind
                && d8_set_name(&manifest.set) == current_name
            {
                return Err(plan_err(format!(
                    "duplicate dose restart index {} for {} already used by {}/{}",
                    current_name.1, current_name.0, manifest.run, manifest.set
                )));
            }
            if n < run_number {
                earlier.push((n, path, manifest));
            }
        }
    }
    Ok(earlier)
}

#[derive(Debug, PartialEq, Eq)]
enum D8SetStatus {
    Pending,
    Interrupted,
    Complete,
    InfrastructureFailure,
}

fn read_dir_if_present(path: &Path) -> Result<Vec<fs::DirEntry>, PodRunnerError> {
    match fs::read_dir(path) {
        Ok(entries) => entries
            .collect::<std::io::Result<Vec<_>>>()
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display()))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(PodRunnerError::Io(format!("{}: {error}", path.display()))),
    }
}

fn d8_exec_indices(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<BTreeSet<u64>, PodRunnerError> {
    let mut indices: BTreeSet<_> = manifest
        .executions
        .iter()
        .map(|entry| entry.execution)
        .collect();
    for entry in read_dir_if_present(set_dir)? {
        if entry.path().is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let name = name.strip_prefix(".supervisor-").unwrap_or(&name);
            if let Some(execution) = name.strip_prefix("exec-").and_then(decimal_index) {
                indices.insert(execution);
            }
        }
    }
    Ok(indices)
}

fn decimal_index(text: &str) -> Option<u64> {
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

fn d8_started_units(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<BTreeSet<u64>, PodRunnerError> {
    let mut started = BTreeSet::new();
    let unit_for_pod = |pod| {
        if manifest.family == "aa" {
            pod / 2
        } else {
            pod
        }
    };
    for execution in d8_exec_indices(set_dir, manifest)? {
        let directory = set_dir.join(format!("exec-{execution}"));
        if manifest.kind == ManifestKind::Prep {
            // PR4 round B4 (Neon advisory): the slot by its own metadata
            // before any marker probe through it.
            if !exec_slot_present(&directory)? {
                continue;
            }
            for unit in manifest.units[0]..manifest.units[1] {
                if valid_prep_marker(&directory, unit).is_some() {
                    started.insert(unit);
                }
            }
            continue;
        }
        // PR4 round B3: the slot by its own metadata before its receipt.
        let receipt = if exec_receipt_present(&directory)? {
            Some(read_regular(&directory.join("execution.json"))?)
        } else {
            None
        };
        if let Some(bytes) = receipt {
            // PR4 round A2 finding 9: an M5 receipt is published atomically,
            // so it is read strictly; it is whole or absent.
            if m5_namespace(&manifest.namespace) {
                let text = std::str::from_utf8(&bytes).map_err(|error| {
                    plan_err(format!("exec-{execution}/execution.json: {error}"))
                })?;
                let receipt = parse_and_validate_plan_execution_receipt_json(text)?;
                started.extend(
                    receipt
                        .records
                        .iter()
                        .map(|entry| unit_for_pod(entry.pod_index)),
                );
            }
            // A D8 receipt may be partial after host loss. Only its visible integer pod ids count.
            else if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
                if let Some(records) = value["records"].as_array() {
                    started.extend(
                        records
                            .iter()
                            .filter_map(|entry| entry["pod_index"].as_u64())
                            .map(unit_for_pod),
                    );
                }
            }
        }
        // PR4 round B5: records/ and timing/ under a slot now absent or a
        // directory by its own metadata; the supervisor journal folder by its
        // own metadata first, as a slot (read_sets.py's d8_started_units).
        for (folder, suffix, own_slot) in [
            (directory.join("records"), ".json", false),
            (directory.join("timing"), ".jsonl", false),
            (
                set_dir.join(format!(".supervisor-exec-{execution}")),
                ".journal.jsonl",
                true,
            ),
        ] {
            if own_slot && !exec_slot_present(&folder)? {
                continue;
            }
            for entry in read_dir_if_present(&folder)? {
                let name = entry.file_name();
                if let Some(pod) = name
                    .to_string_lossy()
                    .strip_prefix("pod-")
                    .and_then(|tail| tail.strip_suffix(suffix))
                    .and_then(decimal_index)
                {
                    started.insert(unit_for_pod(pod));
                }
            }
        }
    }
    Ok(started)
}

/// PR4 round B4: the units started in any execution of the set at
/// `set_dir`, its manifest read through the one read path, as the D8 restart
/// rules count them (read_sets.py's d8_started_units, for the shared
/// conformance suite).
pub fn d8_started_units_of(set_dir: &Path) -> Result<BTreeSet<u64>, PodRunnerError> {
    let manifest =
        parse_and_validate_manifest_json(&read_regular_text(&set_dir.join("manifest.json"))?)?;
    d8_started_units(set_dir, &manifest)
}

fn d8_unused_reserved_ranges(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<Vec<[u64; 2]>, PodRunnerError> {
    let used = d8_started_units(set_dir, manifest)?;
    let [mut first, end] = manifest
        .reserved
        .ok_or_else(|| plan_err("missing D8 reservation"))?;
    let mut unused = Vec::new();
    for unit in used.range(first..end).copied() {
        if unit > first {
            unused.push([first, unit]);
        }
        first = unit + 1;
    }
    if first < end {
        unused.push([first, end]);
    }
    Ok(unused)
}

fn receipt_watchdogs(
    set_dir: &Path,
    receipt: &PlanExecutionReceipt,
) -> Result<Vec<[u64; 2]>, PodRunnerError> {
    let mut expired = Vec::new();
    let mut stopped = 0;
    for entry in &receipt.records {
        let path = set_dir.join(format!(
            "exec-{}/records/pod-{}.json",
            receipt.execution, entry.pod_index
        ));
        let bytes = read_regular(&path)?;
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(plan_err(format!(
                "{} differs from its receipt",
                path.display()
            )));
        }
        // PR4 round A2 finding 9: the one strict reader.
        let record: Value = crate::cube_training_driver_v1::strict_from_slice(&bytes)
            .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
        let games = record["games"]
            .as_array()
            .ok_or_else(|| plan_err("pod record lacks games"))?;
        if receipt.ended == PlanExecutionEnded::WatchdogStop && entry.status == PodStatus::Stopped {
            stopped += 1;
            let last = games
                .last()
                .and_then(|game| game["attempts"].as_array())
                .and_then(|attempts| attempts.last());
            if last.is_none_or(|attempt| attempt["stop_kind"] != WATCHDOG_STOP_KIND) {
                return Err(plan_err(
                    "watchdog-stop receipt's stopped pod did not expire",
                ));
            }
        }
        for game in games {
            let game_id = game["game"]
                .as_u64()
                .ok_or_else(|| plan_err("pod game lacks an id"))?;
            let attempts = game["attempts"]
                .as_array()
                .ok_or_else(|| plan_err("pod game lacks attempts"))?;
            for attempt in attempts {
                if attempt["stop_kind"] == WATCHDOG_STOP_KIND {
                    expired.push([entry.pod_index, game_id]);
                }
            }
        }
    }
    if receipt.ended == PlanExecutionEnded::WatchdogStop && stopped != 1 {
        return Err(plan_err(
            "watchdog-stop receipt must have exactly one stopped pod",
        ));
    }
    expired.sort_unstable();
    Ok(expired)
}

/// M5 reads (D11.7 item 3): v3 records and sample denominator 16.
pub const M5_READ_OPTIONS: ReadPlanSetOptions = ReadPlanSetOptions {
    record_version: PodRecordVersion::V3,
    pilot_sample_denom: crate::cube_training_driver_v1::M5_PILOT_SAMPLE_DENOM,
};

fn d8_set_status(set_dir: &Path, manifest: &SetManifest) -> Result<D8SetStatus, PodRunnerError> {
    use D8SetStatus::{Complete, InfrastructureFailure, Interrupted, Pending};

    // PR4 round A3 item 1: a dose-m5 set's history is its one classification.
    if m5_namespace(&manifest.namespace) {
        return m5_history_status(set_dir, manifest);
    }
    let executions = d8_exec_indices(set_dir, manifest)?;
    let receipt_path = |e| set_dir.join(format!("exec-{e}/execution.json"));
    // PR4 round B3: each slot by its own metadata before its receipt.
    let receipt_present = |e| exec_receipt_present(&set_dir.join(format!("exec-{e}")));
    if manifest.kind == ManifestKind::Prep {
        if accept_prep_execution(set_dir).is_ok() {
            return Ok(Complete);
        }
        if manifest.is_prep_panel() || executions.is_empty() {
            return Ok(Pending);
        }
        for e in executions {
            let path = receipt_path(e);
            if receipt_present(e)? {
                let bytes = read_regular(&path)?;
                let text = std::str::from_utf8(&bytes)
                    .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
                parse_and_validate_prep_execution_receipt_json(text)
                    .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
            }
        }
        return Ok(Interrupted);
    }

    if !executions.contains(&0) {
        return Ok(Pending);
    }
    if !receipt_present(0)? {
        return Ok(Interrupted);
    }
    // A dose-m5 set returned above, through its one classification (PR4
    // round A2 finding 7's M5 acceptance rule inside it).
    let e0 = accept_plan_execution(set_dir, 0)?;
    match e0.ended {
        PlanExecutionEnded::Interrupted => return Ok(Interrupted),
        PlanExecutionEnded::WatchdogStop => return Ok(Pending),
        PlanExecutionEnded::Complete => {}
    }
    let expired0 = receipt_watchdogs(set_dir, &e0)?;
    if expired0.is_empty() {
        return Ok(Complete);
    }
    if !executions.contains(&1) {
        return Ok(Pending);
    }
    if !receipt_present(1)? {
        return Ok(Interrupted);
    }
    let e1 = accept_plan_execution(set_dir, 1)?;
    match e1.ended {
        PlanExecutionEnded::Interrupted => Ok(Interrupted),
        PlanExecutionEnded::Complete if receipt_watchdogs(set_dir, &e1)?.is_empty() => Ok(Complete),
        PlanExecutionEnded::WatchdogStop => {
            let expired1 = receipt_watchdogs(set_dir, &e1)?;
            Ok(if expired1.iter().any(|game| expired0.contains(game)) {
                Interrupted
            } else {
                InfrastructureFailure
            })
        }
        PlanExecutionEnded::Complete => Ok(Pending),
    }
}

fn verify_declaration(
    manifest: &SetManifest,
    verification: &RuntimeVerification,
) -> Result<(), PodRunnerError> {
    let actual_sha = sha256_hex(&verification.declaration_bytes);
    if actual_sha != manifest.declaration_sha256 {
        return Err(plan_err(format!(
            "declaration_sha256 mismatch: manifest has {}, file hashes to {actual_sha}",
            manifest.declaration_sha256
        )));
    }
    if manifest.namespace != "test" {
        let (pins, inputs) = attestation::verify_countersigned_a6(&verification.declaration_bytes)?;
        verify_runtime_pins(&pins, inputs.as_ref(), &verification.pins)?;
    }
    Ok(())
}

fn verify_runtime_pins(
    pins: &PodPins,
    inputs: Option<&PlanInputs>,
    runtime: &RuntimePins,
) -> Result<(), PodRunnerError> {
    if pins.binary.as_deref() != Some(runtime.binary.as_str())
        || pins.cube_list.as_deref() != Some(runtime.cube_list.as_str())
        || pins.fence_record.as_deref() != Some(runtime.fence_record.as_str())
        || pins.card_index.as_deref() != Some(runtime.card_index.as_str())
        || pins.cube_table.as_deref() != Some(runtime.cube_table.as_str())
    {
        return Err(plan_err(
            "pins differ from the running binary or input pins",
        ));
    }
    if let Some(inp) = inputs {
        if let Some(ref p_sha) = inp.pool_sha256 {
            if runtime.pool_sha256.as_deref() != Some(p_sha.as_str()) {
                return Err(plan_err("inputs.pool_sha256 differs from runtime input"));
            }
        }
        if let Some(ref c_sha) = inp.constants_sha256 {
            if runtime.constants_sha256.as_deref() != Some(c_sha.as_str()) {
                return Err(plan_err(
                    "inputs.constants_sha256 differs from runtime input",
                ));
            }
        }
    }
    Ok(())
}

fn load_and_verify_panel(
    set_dir: &Path,
    manifest: &SetManifest,
    verification: &RuntimeVerification,
) -> Result<Option<PanelDocument>, PodRunnerError> {
    if manifest.is_prep_panel() {
        // Stage-1 `prep-panel` is explicitly exempt from pinned-panel checks.
        return Ok(None);
    }
    let Some(ref expected_digest) = manifest.panel_sha256 else {
        return Ok(None);
    };
    let Some(ref pinned_digest) = verification.pinned_panel_sha256 else {
        return Err(plan_err(
            "panel_sha256 is set on manifest but no pinned panel digest was supplied",
        ));
    };
    if expected_digest != pinned_digest {
        return Err(plan_err(format!(
            "manifest.panel_sha256 ({expected_digest}) differs from pinned digest ({pinned_digest})"
        )));
    }
    let run_dir = set_dir
        .parent()
        .ok_or_else(|| plan_err("panel set lacks run directory"))?;
    let panel_path = fixture_set_parts(&manifest.namespace, &manifest.set)
        .map(|(base, _)| run_dir.join(format!("{base}-panel/panel.json")))
        .filter(|path| path.exists())
        .unwrap_or_else(|| run_dir.join("panel/panel.json"));
    let raw = read_regular(&panel_path)?;
    let actual_digest = sha256_hex(&raw);
    if actual_digest != *expected_digest {
        return Err(plan_err(format!(
            "panel.json sha256 ({actual_digest}) differs from panel_sha256 ({expected_digest})"
        )));
    }
    let text = std::str::from_utf8(&raw)
        .map_err(|error| plan_err(format!("panel.json is not valid UTF-8: {error}")))?;
    let panel = parse_and_validate_panel_json(text)?;
    if panel.namespace != manifest.namespace || panel.run != manifest.run {
        return Err(plan_err(
            "panel.json namespace/run disagrees with set manifest",
        ));
    }
    // PR4 round A3 item 4: a dose-m5 panel stands on accepted prep-panel
    // evidence, never on its digest alone. Round B2 (Neon advisory): and on
    // the deep provenance check, whose proof the execution's binding carries,
    // whoever calls (the launcher makes it; a caller without it is refused).
    if m5_namespace(&manifest.namespace) {
        let verified = verification
            .m5_binding
            .as_ref()
            .and_then(|binding| binding.verified_panel.as_ref());
        if verified.map(VerifiedM5Panel::panel_sha256) != Some(expected_digest.as_str()) {
            return Err(plan_err(
                "a dose-m5 panel is used only after its deep provenance check (verified_m5_panel)",
            ));
        }
        check_panel_prep_evidence(run_dir, &panel)?;
    }
    verify_runtime_pins(&panel.pins, Some(&panel.inputs), &verification.pins)?;
    Ok(Some(panel))
}

fn verify_plan_against_panel(
    plan: &ReadPlanV1,
    panel: &PanelDocument,
) -> Result<(), PodRunnerError> {
    let draft = panel
        .drafts
        .iter()
        .find(|d| d.unit == plan.unit)
        .ok_or_else(|| plan_err(format!("panel.json has no entry for unit {}", plan.unit)))?;
    if plan.seeds != draft.seeds {
        return Err(plan_err(format!(
            "unit {}: plan.seeds differs from panel.json",
            plan.unit
        )));
    }
    if plan.pools.as_ref() != Some(&draft.pools) {
        return Err(plan_err(format!(
            "unit {}: plan.pools differs from panel.json",
            plan.unit
        )));
    }
    let dealt_decks: Vec<PlanDeck> = plan
        .decks
        .iter()
        .filter(|d| d.source == DeckSource::Dealt)
        .cloned()
        .collect();
    if dealt_decks != draft.opponents {
        return Err(plan_err(format!(
            "unit {}: plan dealt opponents differ from panel.json",
            plan.unit
        )));
    }
    if plan.games != draft.games {
        return Err(plan_err(format!(
            "unit {}: plan.games differs from panel.json",
            plan.unit
        )));
    }
    if plan.family == PlanFamily::D13 {
        let built_decks: Vec<PlanDeck> = plan
            .decks
            .iter()
            .filter(|d| d.source == DeckSource::Build)
            .cloned()
            .collect();
        if draft.built.as_ref() != Some(&built_decks) {
            return Err(plan_err(format!(
                "unit {}: d13 built decks differ from panel.json",
                plan.unit
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Prep mode (`READ-PLAN-v1` sections 4 and 5)
// ---------------------------------------------------------------------------

/// Runs one [`PrepRequest`] in prep mode: drafts with `run_seat_draft` on
/// `seeds.draft_seed` and builds each declared build on `m4-interfaces/v2`'s
/// build streams. Plays NO game and writes NO pod record.
pub fn run_prep_request(
    pool: &CubePool,
    request: &PrepRequest,
    request_sha256: &str,
    seats: &dyn SeatFactory,
) -> Result<PrepResult, PodRunnerError> {
    if !is_sha256_hex(request_sha256) {
        return Err(plan_err(format!(
            "request_sha256 is not a valid 64-hex digest: {request_sha256:?}"
        )));
    }
    let draft_seed = request
        .seeds
        .draft_seed
        .ok_or_else(|| plan_err("prep request missing draft_seed"))?;

    let mut pickers_vec = Vec::with_capacity(SEATS);
    for chair in &request.chairs {
        pickers_vec.push(seats.make_picker(&chair.picker)?);
    }
    let mut pickers: [Box<dyn SeatPicker>; SEATS] = pickers_vec
        .try_into()
        .map_err(|_| plan_err("prep request requires 8 chairs"))?;

    let seat_draft = run_seat_draft(pool, draft_seed, &mut pickers)?;

    let mut builds = Vec::with_capacity(request.builds.len());
    for spec in &request.builds {
        let chair_idx = usize::from(spec.chair);
        let seat_pool = &seat_draft.record.pools[chair_idx];
        let b_seed = build_seed_for_chair(draft_seed, chair_idx, spec.build);
        let mut builder = seats.make_builder(&spec.builder)?;
        let mut stream = SplitMix64::seed(b_seed);
        let outcome = builder.build(seat_pool, &mut stream)?;
        let deck = canonical_deck(&outcome.deck.card_ids());
        deck.validate(seat_pool)?;
        builds.push(PrepBuildResult {
            chair: spec.chair,
            build: spec.build,
            builder: spec.builder.clone(),
            row: spec.row,
            build_seed: b_seed,
            cards: deck.card_ids(),
        });
    }

    Ok(PrepResult {
        schema: READ_PLAN_SCHEMA,
        kind: "prep_result",
        request_sha256: request_sha256.to_owned(),
        draft: seat_draft.record,
        builds,
    })
}

#[derive(Serialize)]
struct PrepMarker<'a> {
    unit: u64,
    files: [PrepMarkerFile<'a>; 1],
}

#[derive(Serialize)]
struct PrepMarkerFile<'a> {
    file: String,
    sha256: &'a str,
}

const PREP_STALL: Duration = Duration::from_secs(3_600);

fn prep_output_name(unit: u64) -> String {
    format!("prep/unit-{unit}.json")
}

fn prep_marker_path(exec_dir: &Path, unit: u64) -> PathBuf {
    exec_dir.join("done").join(format!("{unit}.json"))
}

fn valid_prep_marker(exec_dir: &Path, unit: u64) -> Option<String> {
    // PR4 round A4 item A: by its own metadata before any open.
    let path = prep_marker_path(exec_dir, unit);
    if !regular_file(&path).ok()? {
        return None;
    }
    let text = read_regular_text(&path).ok()?;
    let json = JsonParser::new(&text).parse_root().ok()?;
    let marker = expect_object_keys(&json, "marker", &["unit", "files"]).ok()?;
    if expect_u64(&marker[0].1, "marker.unit").ok()? != unit {
        return None;
    }
    let [file] = expect_array(&marker[1].1, "marker.files").ok()? else {
        return None;
    };
    let file = expect_object_keys(file, "marker.file", &["file", "sha256"]).ok()?;
    let expected = prep_output_name(unit);
    let digest = expect_sha256(&file[1].1, "marker.file.sha256").ok()?;
    if expect_str(&file[0].1, "marker.file.file").ok()? != expected {
        return None;
    }
    if !regular_file(&exec_dir.join(&expected)).ok()? {
        return None;
    }
    let bytes = read_regular(&exec_dir.join(expected)).ok()?;
    (sha256_hex(&bytes) == digest).then(|| digest.to_owned())
}

fn check_prep_identity(
    set_dir: &Path,
    execution: u64,
    unit: u64,
    digest: &str,
) -> Result<(), PodRunnerError> {
    for entry in read_dir_if_present(set_dir)? {
        let name = entry.file_name();
        let Some(other) = name.to_str().and_then(|name| {
            let suffix = name.strip_prefix("exec-")?;
            if suffix == "0" {
                Some(0)
            } else {
                positive_decimal(suffix)
            }
        }) else {
            continue;
        };
        // PR4 round B4 (Neon class B): each other attempt is a directory by
        // its own metadata (exec_slot_present: anything else refused) before
        // valid_prep_marker probes its marker and output through it.
        if other != execution
            && exec_slot_present(&entry.path())?
            && valid_prep_marker(&entry.path(), unit).is_some_and(|previous| previous != digest)
        {
            return Err(plan_err(format!(
                "prep determinism failure: unit {unit} differs from exec-{other}"
            )));
        }
    }
    Ok(())
}

fn check_prep_retry(previous: &Path, claim_ended: bool) -> Result<(), PodRunnerError> {
    let receipt = previous.join("execution.json");
    // PR4 round B3 (Neon finding 3): the previous execution's slot is a
    // directory by its own metadata before its receipt is probed, alike on
    // every platform, and a link there is never followed.
    if exec_receipt_present(previous)? {
        let bytes = read_regular(&receipt)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| plan_err(format!("{}: {error}", receipt.display())))?;
        if parse_and_validate_prep_execution_receipt_json(text)?.ended
            != PrepExecutionEnded::Interrupted
        {
            return Err(plan_err(
                "prep_retry requires an absent or interrupted prior receipt",
            ));
        }
    }
    if claim_ended {
        return Ok(());
    }
    // PR4 round B5 (Neon class B): every age by its own metadata, no link
    // followed.
    let elapsed = |path: &Path| -> Option<Duration> {
        fs::symlink_metadata(path)
            .ok()?
            .modified()
            .ok()?
            .elapsed()
            .ok()
    };
    let done = previous.join("done");
    let mut idle = elapsed(&previous.join("started.json")).or_else(|| elapsed(previous));
    // PR4 round B5: done/ by its own metadata first (exec_slot_present: an
    // absent done/ holds no marker, anything but a directory is refused),
    // then its names; each marker's age is read from its metadata only.
    if exec_slot_present(&done)? {
        for item in read_dir_if_present(&done)? {
            let path = item.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                let age = elapsed(&path).unwrap_or_default();
                idle = Some(idle.map_or(age, |prior| prior.min(age)));
            }
        }
    }
    if idle.is_none_or(|age| age < PREP_STALL) {
        return Err(plan_err(
            "prep_retry requires 3,600 seconds without a prior unit marker change",
        ));
    }
    Ok(())
}

/// Executes a prep set execution (`exec-<e>/prep/unit-<unit>.json` and
/// `exec-<e>/execution.json`). Watchdog limits do not apply to prep sets.
///
/// If `interrupt_after_units` is `Some(k)` (for testing interrupted prep
/// retries), writes `k` completed units and closes `execution.json` with
/// `ended = "interrupted"`. Production callers pass `None`.
pub fn run_prep_set_execution(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    verification: &RuntimeVerification,
    interrupt_after_units: Option<usize>,
) -> Result<PrepExecutionReceipt, PodRunnerError> {
    run_prep_set_execution_with_ended_claim(
        pool,
        set_dir,
        execution,
        seats,
        verification,
        interrupt_after_units,
        None,
    )
}

/// The launcher can supply a claim id that its claim system reports as ended.
pub fn run_prep_set_execution_with_ended_claim(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    verification: &RuntimeVerification,
    interrupt_after_units: Option<usize>,
    ended_claim: Option<&str>,
) -> Result<PrepExecutionReceipt, PodRunnerError> {
    let manifest_path = set_dir.join("manifest.json");
    let manifest_text = read_regular_text(&manifest_path)?;
    let manifest = parse_and_validate_manifest_json(&manifest_text)?;
    if manifest.kind != ManifestKind::Prep {
        return Err(plan_err(
            "run_prep_set_execution requires manifest kind=\"prep\"",
        ));
    }
    // PR4 round A2 finding 6: a dose-m5 prep set covers every planned unit,
    // as a dose-d8 one does (a manifest check, before the declaration's).
    let m5 = m5_namespace(&manifest.namespace);
    if dose_namespace(&manifest.namespace)
        && (manifest.plans.len() as u64 != manifest.units[1] - manifest.units[0]
            || !(manifest.units[0]..manifest.units[1]).zip(&manifest.plans).all(|(expected, entry)| {
                matches!(entry, ManifestEntry::Unit(entry) if entry.unit == expected)
            }))
    {
        return Err(plan_err(format!(
            "{} prep requests must cover every reserved unit",
            manifest.namespace
        )));
    }
    verify_declaration(&manifest, verification)?;
    verify_d8_launch(set_dir, &manifest, verification)?;

    // Execution must be the next appended execution entry.
    let expected_exec = manifest
        .executions
        .len()
        .checked_sub(1)
        .ok_or_else(|| plan_err("manifest.executions has no entry to execute"))?
        as u64;
    if execution != expected_exec {
        return Err(plan_err(format!(
            "execution {execution} is not the next execution ({expected_exec})"
        )));
    }
    let exec_entry = &manifest.executions[execution as usize];
    if exec_entry.binary != verification.pins.binary || exec_entry.platform != verification.platform
    {
        return Err(plan_err(
            "manifest execution entry binary/platform disagrees with runtime verification",
        ));
    }
    if execution >= 1 {
        let previous = execution - 1;
        let claim_id = manifest.executions[previous as usize].claim_id.as_deref();
        if ended_claim.is_some() && ended_claim != claim_id {
            return Err(plan_err(
                "ended claim id does not match the preceding prep execution",
            ));
        }
        check_prep_retry(
            &set_dir.join(format!("exec-{previous}")),
            ended_claim.is_some(),
        )?;
    }

    let panel = load_and_verify_panel(set_dir, &manifest, verification)?;

    let exec_dir = set_dir.join(format!("exec-{execution}"));
    let prep_dir = exec_dir.join("prep");
    let receipt_path = exec_dir.join("execution.json");
    let done_dir = exec_dir.join("done");
    if receipt_path.exists() {
        return Err(plan_err(format!(
            "{} already exists; refusing to overwrite",
            receipt_path.display()
        )));
    }

    if m5 {
        // PR4 round A2 finding 2: classified before any write.
        check_fresh_execution(set_dir, execution)?;
    }

    // Validate all unit requests up front before writing any output.
    let mut validated_units = Vec::with_capacity(manifest.plans.len());
    for entry in &manifest.plans {
        let ManifestEntry::Unit(unit_entry) = entry else {
            return Err(plan_err("prep manifest contains non-unit entry"));
        };
        let req_path = set_dir.join(&unit_entry.file);
        let req_bytes = read_regular(&req_path)?;
        let req_sha = sha256_hex(&req_bytes);
        if req_sha != unit_entry.sha256 {
            return Err(plan_err(format!(
                "{}: sha256 {req_sha} does not match manifest {}",
                unit_entry.file, unit_entry.sha256
            )));
        }
        let req_text = std::str::from_utf8(&req_bytes)
            .map_err(|error| plan_err(format!("{}: invalid UTF-8: {error}", unit_entry.file)))?;
        let req = parse_and_validate_prep_request_json(req_text)?;
        if req.unit != unit_entry.unit
            || req.namespace != manifest.namespace
            || req.run != manifest.run
            || req.family.as_str() != manifest.family
        {
            return Err(plan_err(format!(
                "{}: request header disagrees with manifest",
                unit_entry.file
            )));
        }
        verify_runtime_pins(&req.pins, None, &verification.pins)?;
        if req.family == PrepFamily::Dose {
            if manifest.is_prep_panel() && !req.builds.is_empty() {
                return Err(plan_err(format!(
                    "{}: dose prep-panel requests must have empty builds",
                    unit_entry.file
                )));
            }
            if !manifest.is_prep_panel() && req.builds.is_empty() {
                return Err(plan_err(format!(
                    "{}: prep-dose requests must declare current and initial builds",
                    unit_entry.file
                )));
            }
        }
        let out_path = prep_dir.join(format!("unit-{}.json", unit_entry.unit));
        if out_path.exists() {
            return Err(plan_err(format!(
                "{} already exists; refusing to overwrite",
                out_path.display()
            )));
        }
        preflight_learned_seats(seats, &req.chairs, req.builds.iter().map(|b| &b.builder))?;
        validated_units.push((unit_entry.clone(), req, out_path));
    }

    for dir in [&prep_dir, &done_dir] {
        if m5 {
            // PR4 round A2 finding 9: each new entry is durable in its parent.
            crate::cube_training_driver_v1::create_directory_durably(set_dir, dir)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
        } else {
            fs::create_dir_all(dir)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
        }
    }

    #[derive(Serialize)]
    struct PrepStarted<'a> {
        pid: u32,
        claim_id: Option<&'a str>,
    }
    #[derive(Serialize)]
    struct PrepStartedV3<'a> {
        claim_id: Option<&'a str>,
    }
    // PR4 round A2 (advisory): no PID in a dose-m5 execution's files.
    let started = if m5 {
        to_canonical_pretty_json(&PrepStartedV3 {
            claim_id: exec_entry.claim_id.as_deref(),
        })?
    } else {
        to_canonical_pretty_json(&PrepStarted {
            pid: std::process::id(),
            claim_id: exec_entry.claim_id.as_deref(),
        })?
    };
    write_new_bytes(&exec_dir.join("started.json"), started.as_bytes())?;

    let mut outputs = Vec::with_capacity(validated_units.len());
    let mut interrupted = false;
    for (idx, (unit_entry, req, out_path)) in validated_units.iter().enumerate() {
        if interrupt_after_units == Some(idx) {
            interrupted = true;
            break;
        }
        let result = run_prep_request(pool, req, &unit_entry.sha256, seats)?;
        if let Some(ref panel_doc) = panel {
            let panel_draft = panel_doc
                .drafts
                .iter()
                .find(|d| d.unit == req.unit)
                .ok_or_else(|| {
                    plan_err(format!("panel.json missing draft for unit {}", req.unit))
                })?;
            if req.seeds != panel_draft.seeds || result.draft.pools != panel_draft.pools {
                return Err(plan_err(format!(
                    "unit {}: prep draft differs from panel.json",
                    req.unit
                )));
            }
        }
        let json_text = to_canonical_pretty_json(&result)?;
        let digest = sha256_hex(json_text.as_bytes());
        check_prep_identity(set_dir, execution, unit_entry.unit, &digest)?;
        write_new_bytes(out_path, json_text.as_bytes())?;
        let marker_text = to_canonical_pretty_json(&PrepMarker {
            unit: unit_entry.unit,
            files: [PrepMarkerFile {
                file: prep_output_name(unit_entry.unit),
                sha256: &digest,
            }],
        })?;
        write_new_bytes(
            &prep_marker_path(&exec_dir, unit_entry.unit),
            marker_text.as_bytes(),
        )?;
        check_prep_identity(set_dir, execution, unit_entry.unit, &digest)?;
        outputs.push(PrepOutputEntry {
            unit: unit_entry.unit,
            sha256: digest,
            status: "complete".to_owned(),
        });
    }

    let receipt = PrepExecutionReceipt {
        execution,
        plan_set_sha256: manifest.plan_set_sha256.clone(),
        binary: exec_entry.binary.clone(),
        // PR4 round A2 (advisory): a dose-m5 receipt names no platform.
        platform: if m5 {
            String::new()
        } else {
            exec_entry.platform.clone()
        },
        ended: if interrupted {
            PrepExecutionEnded::Interrupted
        } else {
            PrepExecutionEnded::Complete
        },
        outputs,
    };
    let receipt_text = prep_execution_receipt_text(&receipt, m5)?;
    if m5 {
        // PR4 round A2 finding 9: the outputs, markers and folders are synced,
        // then the receipt is published atomically.
        for dir in [&prep_dir, &done_dir, &exec_dir] {
            crate::cube_training_driver_v1::sync_directory(dir)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
        }
        publish_receipt_atomically(&receipt_path, receipt_text.as_bytes())?;
    } else {
        write_new_bytes(&receipt_path, receipt_text.as_bytes())?;
    }
    Ok(receipt)
}

/// Outcome of accepting a prep set under `READ-PLAN-v1` section 5.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedPrepExecution {
    pub execution: u64,
    pub receipt: PrepExecutionReceipt,
    pub output_bytes_by_unit: BTreeMap<u64, Vec<u8>>,
}

/// PR4 round A4 item A: a prep set's requests as `read_sets.py`'s
/// `load_entries` reads them: `requests/` holds exactly the files the manifest
/// lists, each a regular file hashing to its entry and a valid request.
fn read_prep_requests(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<BTreeMap<u64, (PrepRequest, String)>, PodRunnerError> {
    let mut listed = BTreeSet::new();
    for entry in &manifest.plans {
        let ManifestEntry::Unit(unit) = entry else {
            return Err(plan_err("prep manifest contains non-unit entry"));
        };
        listed.insert(unit.file.clone());
    }
    let present: BTreeSet<String> = read_dir_if_present(&set_dir.join("requests"))?
        .iter()
        .map(|entry| format!("requests/{}", entry.file_name().to_string_lossy()))
        .collect();
    if present != listed {
        return Err(plan_err(
            "requests/ holds other files than the manifest lists",
        ));
    }
    let mut requests = BTreeMap::new();
    for entry in &manifest.plans {
        let ManifestEntry::Unit(unit) = entry else {
            continue;
        };
        let path = set_dir.join(&unit.file);
        let bytes = read_regular(&path)?;
        if sha256_hex(&bytes) != unit.sha256 {
            return Err(plan_err(format!(
                "{} does not hash to its manifest entry",
                unit.file
            )));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| plan_err(format!("{}: {error}", unit.file)))?;
        let request = parse_and_validate_prep_request_json(text)?;
        requests.insert(unit.unit, (request, unit.sha256.clone()));
    }
    Ok(requests)
}

/// PR4 round A4 item A: `read_plans.check_prep_result`'s answer rule: the
/// result's draft is on its request's draft seed, and its builds are the
/// request's, in order, each on its derived build stream and holding 40
/// cards in canonical order.
fn check_prep_result_answers(
    result: &PrepResult,
    request: &PrepRequest,
) -> Result<(), PodRunnerError> {
    let draft_seed = request
        .seeds
        .draft_seed
        .ok_or_else(|| plan_err("a prep request names its draft seed"))?;
    if result.draft.draft_seed != draft_seed {
        return Err(plan_err(
            "the prep result's draft is not on its request's draft seed",
        ));
    }
    if result.builds.len() != request.builds.len() {
        return Err(plan_err("prep result has one build per requested build"));
    }
    for (index, (got, want)) in result.builds.iter().zip(&request.builds).enumerate() {
        if got.chair != want.chair
            || got.build != want.build
            || got.builder != want.builder
            || got.row != want.row
        {
            return Err(plan_err(format!(
                "prep result build {index} differs from its request"
            )));
        }
        let derived = build_seed_for_chair(draft_seed, usize::from(want.chair), want.build);
        if got.build_seed != derived {
            return Err(plan_err(format!(
                "prep result build {index} is not on its derived build stream"
            )));
        }
        if got.cards.len() != DECK_CARDS as usize || !got.cards.is_sorted() {
            return Err(plan_err(format!(
                "prep result build {index} holds {DECK_CARDS} cards in canonical order"
            )));
        }
    }
    Ok(())
}

fn validate_one_prep_execution(
    set_dir: &Path,
    manifest: &SetManifest,
    exec_entry: &ManifestExecutionEntry,
) -> Result<Option<AcceptedPrepExecution>, PodRunnerError> {
    let requests = read_prep_requests(set_dir, manifest)?;
    let exec_dir = set_dir.join(format!("exec-{}", exec_entry.execution));
    let receipt_path = exec_dir.join("execution.json");
    if !exec_receipt_present(&exec_dir)? {
        return Ok(None);
    }
    let receipt_text = read_regular_text(&receipt_path)?;
    let receipt = parse_and_validate_prep_execution_receipt_json(&receipt_text)?;
    let m5 = m5_namespace(&manifest.namespace);
    if receipt.execution != exec_entry.execution
        || receipt.binary != exec_entry.binary
        || !receipt_platform_ok(&receipt.platform, &exec_entry.platform, m5)
        || !receipt_layout_ok(&receipt_text, m5)?
        || receipt.plan_set_sha256 != manifest.plan_set_sha256
    {
        return Err(plan_err(format!(
            "exec-{}: receipt metadata disagrees with manifest",
            exec_entry.execution
        )));
    }
    if receipt.ended != PrepExecutionEnded::Complete {
        return Ok(None);
    }

    // Build expected unit -> request_sha256 map from manifest.
    let mut expected_req_sha: BTreeMap<u64, String> = BTreeMap::new();
    for entry in &manifest.plans {
        let ManifestEntry::Unit(u) = entry else {
            return Err(plan_err("prep manifest contains non-unit entry"));
        };
        expected_req_sha.insert(u.unit, u.sha256.clone());
    }

    // Check exact coverage of manifest units and statuses.
    if receipt.outputs.len() != expected_req_sha.len() {
        return Err(plan_err(format!(
            "exec-{}: outputs count {} does not cover manifest units {}",
            exec_entry.execution,
            receipt.outputs.len(),
            expected_req_sha.len()
        )));
    }
    let mut seen_units = BTreeSet::new();
    let mut expected_files = BTreeSet::new();
    let mut output_bytes = BTreeMap::new();
    let prep_dir = exec_dir.join("prep");

    for out in &receipt.outputs {
        if out.status != "complete" {
            return Err(plan_err(format!(
                "exec-{}: unit {} status is {:?}, expected \"complete\"",
                exec_entry.execution, out.unit, out.status
            )));
        }
        let Some(req_sha) = expected_req_sha.get(&out.unit) else {
            return Err(plan_err(format!(
                "exec-{}: output unit {} not in manifest",
                exec_entry.execution, out.unit
            )));
        };
        if !seen_units.insert(out.unit) {
            return Err(plan_err(format!(
                "exec-{}: duplicate output unit {}",
                exec_entry.execution, out.unit
            )));
        }
        let file_name = format!("unit-{}.json", out.unit);
        expected_files.insert(file_name.clone());
        let file_path = prep_dir.join(&file_name);
        require_regular_file(&prep_marker_path(&exec_dir, out.unit))?;
        let bytes = read_regular(&file_path)?;
        let digest = sha256_hex(&bytes);
        if digest != out.sha256 {
            return Err(plan_err(format!(
                "exec-{}: {file_name} sha256 {digest} differs from receipt {}",
                exec_entry.execution, out.sha256
            )));
        }
        if valid_prep_marker(&exec_dir, out.unit).as_deref() != Some(out.sha256.as_str()) {
            return Err(plan_err(format!(
                "exec-{}: unit {} lacks a valid marker equal to the receipt",
                exec_entry.execution, out.unit
            )));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| plan_err(format!("{file_name}: invalid UTF-8: {error}")))?;
        let parsed = parse_and_validate_prep_result_json(text)?;
        if parsed.request_sha256 != *req_sha {
            return Err(plan_err(format!(
                "exec-{}: {file_name} request_sha256 {} differs from manifest {req_sha}",
                exec_entry.execution, parsed.request_sha256
            )));
        }
        // PR4 round A4 item A (review item 3): the whole result against its
        // request, as read_sets.py checks it.
        let (request, _) = requests
            .get(&out.unit)
            .ok_or_else(|| plan_err(format!("unit {} has no request", out.unit)))?;
        check_prep_result_answers(&parsed, request).map_err(|error| {
            plan_err(format!(
                "exec-{}: {file_name}: {error}",
                exec_entry.execution
            ))
        })?;
        output_bytes.insert(out.unit, bytes);
    }

    // Check `prep/` holds exact listed files (no extra files).
    // PR4 round B4: through read_dir_if_present, as read_sets.py lists prep/.
    let mut actual_files = BTreeSet::new();
    for dir_entry in read_dir_if_present(&prep_dir)? {
        let name = dir_entry
            .file_name()
            .into_string()
            .map_err(|_| plan_err("non-UTF-8 file name in prep/"))?;
        actual_files.insert(name);
    }
    if actual_files != expected_files {
        return Err(plan_err(format!(
            "exec-{}: prep/ files {actual_files:?} differ from receipt files {expected_files:?}",
            exec_entry.execution
        )));
    }

    Ok(Some(AcceptedPrepExecution {
        execution: exec_entry.execution,
        receipt,
        output_bytes_by_unit: output_bytes,
    }))
}

/// Selects the lowest-numbered accepted prep execution of `set_dir` under all
/// six criteria of `READ-PLAN-v1` section 5, and verifies that any later
/// complete execution has byte-identical outputs (reporting a determinism
/// failure otherwise).
pub fn accept_prep_execution(set_dir: &Path) -> Result<AcceptedPrepExecution, PodRunnerError> {
    let manifest_path = set_dir.join("manifest.json");
    let manifest_text = read_regular_text(&manifest_path)?;
    let manifest = parse_and_validate_manifest_json(&manifest_text)?;
    if manifest.kind != ManifestKind::Prep {
        return Err(plan_err(
            "accept_prep_execution requires manifest kind=\"prep\"",
        ));
    }
    // PR4 round A4 item A: the requests first, exactly as listed and hashed.
    read_prep_requests(set_dir, &manifest)?;

    // PR4 round B2 (Neon finding 3): every attempt, found by name whatever its
    // type, is reconciled: the attempts are exec-0, exec-1, ... without gaps,
    // and each has a manifest entry, so an unmanifested attempt, with a
    // receipt or without, is refused (`read_sets.accept_prep_set`).
    let attempts = attempted_by_name(set_dir)?;
    if attempts.iter().copied().ne(0..attempts.len() as u64) {
        return Err(plan_err(
            "prep execution directories are exec-0, exec-1, ... without gaps",
        ));
    }
    if attempts.len() > manifest.executions.len() {
        return Err(plan_err("a prep execution directory has no manifest entry"));
    }
    // PR4 round B3 (Neon finding 4): each attempt's slot is a directory by its
    // own metadata, or the set is refused at once, never passed over for a
    // later execution (read_sets.accept_prep_set).
    for execution in &attempts {
        exec_receipt_present(&set_dir.join(format!("exec-{execution}")))?;
    }

    // Check marked units across every attempt, even one without a receipt.
    for unit in manifest.plans.iter().filter_map(|entry| match entry {
        ManifestEntry::Unit(entry) => Some(entry.unit),
        ManifestEntry::Pod(_) => None,
    }) {
        let mut prior = None;
        for entry in &manifest.executions {
            let exec_dir = set_dir.join(format!("exec-{}", entry.execution));
            if let Some(digest) = valid_prep_marker(&exec_dir, unit) {
                if prior.as_ref().is_some_and(|previous| *previous != digest) {
                    return Err(plan_err(format!(
                        "prep determinism failure: unit {unit} differs in exec-{}",
                        entry.execution
                    )));
                }
                prior = Some(digest);
            }
        }
    }

    let mut failure = None;
    for entry in &manifest.executions {
        match validate_one_prep_execution(set_dir, &manifest, entry) {
            Ok(Some(accepted)) => return Ok(accepted),
            Ok(None) => {}
            Err(error) => failure = Some(error),
        }
    }
    Err(failure.unwrap_or_else(|| plan_err("no accepted complete prep execution found in set")))
}

// ---------------------------------------------------------------------------
// Play-time redraft/rebuild + execution + supervisor progress journal
// ---------------------------------------------------------------------------

/// Header written durably to a pod's supervisor progress journal before game 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PodJournalHeader {
    pub draft: DraftRecord,
    pub chairs: Vec<ChairRecord>,
    pub decks: Vec<DeckRecord>,
}

#[derive(Serialize)]
struct JournalHeaderLine<'a> {
    kind: &'static str,
    draft: &'a DraftRecord,
    chairs: &'a [ChairRecord],
    decks: &'a [DeckRecord],
}

#[derive(Serialize)]
struct JournalGameLine<'a> {
    kind: &'static str,
    game: &'a PodGameRecord,
    timings: &'a [AttemptTiming],
    /// M5 ruling 5: a preselected game's pilot-path contribution, in the same
    /// append as the game; `null` for every other game.
    sample: Option<&'a GameSampleContribution>,
}

/// Durable append-only per-pod progress journal written outside `records/` so
/// D5's supervisor can synthesize a valid stopped [`PodRecord`] and stop report
/// from the last durable game if the worker process dies.
pub struct PodProgressJournal {
    path: PathBuf,
    writer: Mutex<BufWriter<File>>,
}

impl PodProgressJournal {
    /// Creates a new progress journal file at `path` (must not exist yet).
    pub fn create(path: PathBuf) -> Result<Self, PodRunnerError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", parent.display())))?;
        }
        let file = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&path)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", path.display())))?;
        Ok(PodProgressJournal {
            path,
            writer: Mutex::new(BufWriter::new(file)),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn record_header(&self, header: &PodJournalHeader) -> Result<(), String> {
        let line = to_canonical_compact_json(&JournalHeaderLine {
            kind: "header",
            draft: &header.draft,
            chairs: &header.chairs,
            decks: &header.decks,
        })
        .map_err(|e| e.to_string())?;
        self.append_line(&line)
    }

    /// Appends one finalized game with its timings and, for a preselected
    /// pilot-path game, its sample contribution, in one durable line (M5
    /// ruling 5).
    pub fn record_game(
        &self,
        game: &PodGameRecord,
        timings: &[AttemptTiming],
        sample: Option<&GameSampleContribution>,
    ) -> Result<(), String> {
        refuse_by_name_storage([game.hand_rule]).map_err(|e| e.to_string())?;
        let line = to_canonical_compact_json(&JournalGameLine {
            kind: "game",
            game,
            timings,
            sample,
        })
        .map_err(|e| e.to_string())?;
        self.append_line(&line)
    }

    fn append_line(&self, line: &str) -> Result<(), String> {
        let mut guard = self.writer.lock().expect("journal lock");
        writeln!(guard, "{line}").map_err(|e| format!("{}: {e}", self.path.display()))?;
        guard
            .flush()
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        guard
            .get_ref()
            .sync_data()
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(())
    }
}

fn parse_chair_record(value: &OrderedJson, path: &str) -> Result<ChairRecord, String> {
    let c = expect_object_keys(value, path, &["chair", "role", "picker", "pick_rows"])?;
    let chair = expect_u8(&c[0].1, &format!("{path}.chair"))?;
    let role = match expect_str(&c[1].1, &format!("{path}.role"))? {
        "learning" => ChairRole::Learning,
        "older" => ChairRole::Older,
        "fixture" => ChairRole::Fixture,
        other => return Err(format!("{path}.role: invalid {other:?}")),
    };
    let picker = parse_seat_ref_v1(&c[2].1, &format!("{path}.picker"))?;
    let pick_rows = expect_array(&c[3].1, &format!("{path}.pick_rows"))?
        .iter()
        .enumerate()
        .map(|(i, v)| parse_decision_row_v1(v, &format!("{path}.pick_rows[{i}]")))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(ChairRecord {
        chair,
        role,
        picker,
        pick_rows,
    })
}

fn parse_deck_record(value: &OrderedJson, path: &str) -> Result<DeckRecord, String> {
    let d = expect_object_keys(
        value,
        path,
        &[
            "deck",
            "source",
            "chair",
            "build",
            "builder",
            "build_seed",
            "cards",
            "build_rows",
            "dealt",
        ],
    )?;
    let deck = expect_u32(&d[0].1, &format!("{path}.deck"))?;
    let source = match expect_str(&d[1].1, &format!("{path}.source"))? {
        "build" => DeckSource::Build,
        "dealt" => DeckSource::Dealt,
        other => return Err(format!("{path}.source: invalid {other:?}")),
    };
    let chair = expect_opt_u8(&d[2].1, &format!("{path}.chair"))?;
    let build = expect_opt_u8(&d[3].1, &format!("{path}.build"))?;
    let dealt = match &d[8].1 {
        OrderedJson::Null => None,
        other => Some(parse_dealt_origin(other, &format!("{path}.dealt"))?),
    };
    let builder = parse_builder_ref_v1(&d[4].1, source, &d[8].1, &format!("{path}.builder"))?;
    let build_seed = expect_opt_u64(&d[5].1, &format!("{path}.build_seed"))?;
    let cards = parse_cards_40_ascending(&d[6].1, &format!("{path}.cards"))?;
    let build_rows = match &d[7].1 {
        OrderedJson::Null => None,
        other => Some(parse_build_rows_v1(other, &format!("{path}.build_rows"))?),
    };
    Ok(DeckRecord {
        deck,
        source,
        chair,
        build,
        builder,
        build_seed,
        cards,
        build_rows,
        dealt,
    })
}

fn parse_attempt_timing(value: &OrderedJson, path: &str) -> Result<AttemptTiming, String> {
    let e = expect_object_keys(value, path, &["game", "attempt", "elapsed_ms", "host"])?;
    Ok(AttemptTiming {
        game: expect_u32(&e[0].1, &format!("{path}.game"))?,
        attempt: expect_u8(&e[1].1, &format!("{path}.attempt"))?,
        elapsed_ms: expect_u64(&e[2].1, &format!("{path}.elapsed_ms"))?,
        host: expect_str(&e[3].1, &format!("{path}.host"))?.to_owned(),
    })
}

/// Redrafts and rebuilds a [`ReadPlanV1`], checking every pool and pre-built
/// deck card list against the plan before game 0 (`READ-PLAN-v1` section 4/6).
pub fn prepare_read_plan_decks(
    pool: &CubePool,
    plan: &ReadPlanV1,
    seats: &dyn SeatFactory,
) -> Result<(PodJournalHeader, Vec<Deck>), PodRunnerError> {
    let draft_seed = plan
        .seeds
        .draft_seed
        .ok_or_else(|| plan_err("plan missing draft_seed"))?;

    let mut pickers_vec = Vec::with_capacity(SEATS);
    for chair in &plan.chairs {
        pickers_vec.push(seats.make_picker(&chair.picker)?);
    }
    let mut pickers: [Box<dyn SeatPicker>; SEATS] = pickers_vec
        .try_into()
        .map_err(|_| plan_err("plan requires 8 chairs"))?;

    let seat_draft = run_seat_draft(pool, draft_seed, &mut pickers)?;
    if let Some(ref expected_pools) = plan.pools {
        if &seat_draft.record.pools != expected_pools {
            return Err(plan_err(
                "play-time redraft pools differ from plan.pools; refusing before game 0",
            ));
        }
    }

    let chair_records: Vec<ChairRecord> = (0..SEATS)
        .map(|c| ChairRecord {
            chair: c as u8,
            role: plan.chairs[c].role,
            picker: plan.chairs[c].picker.clone(),
            pick_rows: seat_draft.pick_rows[c].clone(),
        })
        .collect();

    let mut deck_records = Vec::with_capacity(plan.decks.len());
    let mut built_decks = Vec::with_capacity(plan.decks.len());
    for spec in &plan.decks {
        match spec.source {
            DeckSource::Build => {
                let chair_idx = usize::from(
                    spec.chair
                        .ok_or_else(|| plan_err("built deck missing chair"))?,
                );
                let build_k = spec
                    .build
                    .ok_or_else(|| plan_err("built deck missing build index"))?;
                let seat_pool = &seat_draft.record.pools[chair_idx];
                let b_seed = build_seed_for_chair(draft_seed, chair_idx, build_k);
                let mut builder = seats.make_builder(&spec.builder)?;
                let mut stream = SplitMix64::seed(b_seed);
                let outcome = builder.build(seat_pool, &mut stream)?;
                let deck = canonical_deck(&outcome.deck.card_ids());
                deck.validate(seat_pool)?;
                let card_ids = deck.card_ids();
                if let Some(ref expected_cards) = spec.cards {
                    if &card_ids != expected_cards {
                        return Err(plan_err(format!(
                            "play-time rebuild of deck {} differs from plan.decks[{}].cards; refusing before game 0",
                            spec.deck, spec.deck
                        )));
                    }
                }
                deck_records.push(DeckRecord {
                    deck: spec.deck,
                    source: DeckSource::Build,
                    chair: spec.chair,
                    build: spec.build,
                    builder: spec.builder.clone(),
                    build_seed: Some(b_seed),
                    cards: card_ids,
                    build_rows: outcome.rows,
                    dealt: None,
                });
                built_decks.push(deck);
            }
            DeckSource::Dealt => {
                let cards = spec
                    .cards
                    .as_ref()
                    .ok_or_else(|| plan_err("dealt deck missing cards"))?;
                let deck = canonical_deck(cards);
                deck_records.push(DeckRecord {
                    deck: spec.deck,
                    source: DeckSource::Dealt,
                    chair: None,
                    build: None,
                    builder: spec.builder.clone(),
                    build_seed: None,
                    cards: deck.card_ids(),
                    build_rows: None,
                    dealt: spec.dealt.clone(),
                });
                built_decks.push(deck);
            }
        }
    }

    Ok((
        PodJournalHeader {
            draft: seat_draft.record,
            chairs: chair_records,
            decks: deck_records,
        },
        built_decks,
    ))
}

/// Options for executing a single [`ReadPlanV1`] pod.
pub struct ReadPlanRunOptions<'a> {
    pub execution: u64,
    pub workers: usize,
    pub host: &'a str,
    pub watchdog_override: Option<Duration>,
    pub journal: Option<&'a PodProgressJournal>,
    pub record_version: PodRecordVersion,
    pub pilot_sample_denom: u64,
}

/// Result of executing a single [`ReadPlanV1`] pod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadPlanPodOutput {
    /// The record as hashed: for v3, every end reduced ([`hashed_read_record`]).
    pub record: PodRecord,
    pub timings: Vec<AttemptTiming>,
    pub watchdog_stopped: bool,
    pub pilot_sample: Option<PodPilotSample>,
    /// The full ends of the reduced v3 attempts, for the unhashed sidecar.
    pub diagnostics: Vec<ReadAttemptDiagnostic>,
}

/// Executes one validated [`ReadPlanV1`] pod: redrafts and rebuilds (refusing
/// before game 0 on any difference from `plan.pools` or `plan.decks[].cards`),
/// plays all scheduled games with `max_replays = 0`, and handles `e = 0` vs
/// `e = 1` watchdog semantics.
pub fn execute_read_plan_v1(
    pool: &CubePool,
    plan: &ReadPlanV1,
    seats: &dyn SeatFactory,
    pilot: &(dyn GamePilot + Sync),
    options: &ReadPlanRunOptions<'_>,
) -> Result<ReadPlanPodOutput, PodRunnerError> {
    refuse_by_name_storage([options.record_version.hand_rule(), pilot.hand_rule()])?;
    if options.execution > 1 {
        return Err(plan_err(format!(
            "plan execution {} is forbidden (only 0 or 1 allowed)",
            options.execution
        )));
    }
    let (header, built_decks) = prepare_read_plan_decks(pool, plan, seats)?;
    if let Some(journal) = options.journal {
        journal.record_header(&header).map_err(PodRunnerError::Io)?;
    }

    let is_a_family =
        plan.family.is_a_mirror() || plan.family.is_one_seat() || plan.family.is_all_learned();
    let deck_arm = |deck_id: u32, chair: Option<u8>| -> String {
        let row = plan.decks[deck_id as usize].row.as_str();
        if is_a_family {
            let role = chair
                .and_then(|c| plan.chairs.get(usize::from(c)))
                .map_or("fixture", |ch| ch.role.as_str());
            format!("{role}:{row}")
        } else {
            row.to_owned()
        }
    };
    let tasks: Vec<GameTask> = plan
        .games
        .iter()
        .map(|g| {
            let seats = match g.chairs {
                [Some(c0), Some(c1)] if c0 != c1 => [usize::from(c0), usize::from(c1)],
                _ => [0, 1],
            };
            GameTask {
                game: g.game,
                group: g.group,
                role: g.role,
                pairing: g.pairing,
                decks: g.decks,
                chairs: g.chairs,
                seats,
                arms: [
                    deck_arm(g.decks[0], g.chairs[0]),
                    deck_arm(g.decks[1], g.chairs[1]),
                ],
                seat_rule: SeatRule::Schedule,
                game_seed: g.game_seed,
                episode: g.episode,
            }
        })
        .collect();

    let journal_opt = options.journal;
    let hook_closure = move |game: &PodGameRecord,
                             timings: &[AttemptTiming],
                             sample: Option<&GameSampleContribution>|
          -> Result<(), String> {
        if let Some(journal) = journal_opt {
            journal.record_game(game, timings, sample)?;
        }
        Ok(())
    };
    let on_game_complete: Option<&GameCompleteHook<'_>> = if journal_opt.is_some() {
        Some(&hook_closure)
    } else {
        None
    };

    let stop_on_watchdog = options.execution == 1;
    let exec_opts = ExecOptions {
        namespace: &plan.namespace,
        run: &plan.run,
        pod_index: plan.pod_index,
        caps: plan.caps,
        watchdog_override: options.watchdog_override,
        workers: options.workers,
        host: options.host,
        stop_on_watchdog,
        record_version: options.record_version,
        pilot_sample_denom: options.pilot_sample_denom,
        on_game_complete,
    };
    let exec_out = execute_game_tasks_with_options(&tasks, &built_decks, pilot, &exec_opts)?;

    let (record, diagnostics, watchdog_stopped) = finished_read_pod_record(
        plan,
        header,
        exec_out.games,
        exec_out.first_watchdog_stop,
        options.record_version,
        options.execution,
    );

    Ok(ReadPlanPodOutput {
        record,
        timings: exec_out.timings,
        watchdog_stopped,
        pilot_sample: exec_out.pilot_sample,
        diagnostics,
    })
}

/// A finished read pod's record as hashed, from its header and games: the
/// worker's own construction, which the supervisor repeats when a worker dies
/// after its last game is journaled (PR4 round A2 finding 4), so both give the
/// same bytes. `first_watchdog_stop` is the rerun's first expired game.
fn finished_read_pod_record(
    plan: &ReadPlanV1,
    header: PodJournalHeader,
    games: Vec<PodGameRecord>,
    first_watchdog_stop: Option<usize>,
    record_version: PodRecordVersion,
    execution: u64,
) -> (PodRecord, Vec<ReadAttemptDiagnostic>, bool) {
    let (halts, status, stop, watchdog_stopped) = if let Some(stop_idx) = first_watchdog_stop {
        let (halts, _, _) = collect_halts_and_stop(&games, false);
        let expired = &games[stop_idx];
        let a0 = &expired.attempts[0];
        let stop_report = StopReport {
            game: expired.game,
            pairing: expired.pairing,
            decks: expired.decks,
            attempts: vec![StopAttemptReport {
                deal_seed: a0.deal_seed,
                stop_kind: WATCHDOG_STOP_KIND.to_owned(),
                last_action_source: None,
            }],
        };
        (halts, PodStatus::Stopped, Some(stop_report), true)
    } else {
        let (halts, status, stop) = collect_halts_and_stop(&games, false);
        (halts, status, stop, false)
    };

    let record = PodRecord {
        schema: record_version.schema_str(),
        interfaces: record_version.interfaces_str(),
        pod_use: plan.pod_use,
        namespace: plan.namespace.clone(),
        run: plan.run.clone(),
        pod_index: plan.pod_index,
        seeds: plan.seeds.clone(),
        pins: plan.pins.clone(),
        pilot: plan.pilot.clone(),
        caps: plan.caps,
        draft: Some(header.draft),
        chairs: header.chairs,
        decks: header.decks,
        games,
        paired_builds: plan.paired_builds.clone(),
        halts,
        status,
        stop,
    };
    let (record, diagnostics) = hashed_read_record(record, execution);
    (record, diagnostics, watchdog_stopped)
}

/// Schema of a read pod's unhashed diagnostics sidecar line (#1161 v3 rules,
/// M5 PR4): the full end of one attempt whose hashed end was reduced.
pub const READ_ATTEMPT_DIAGNOSTICS_SCHEMA_V1: &str = "mtg-kernel-cube-read-attempt-diagnostics/v1";

/// One reduced attempt's full end, for `exec-<e>/diagnostics/pod-<pod_index:06>.jsonl`.
/// The sidecar is outside every receipt and digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReadAttemptDiagnostic {
    pub schema: &'static str,
    pub execution: u64,
    pub pod_index: u64,
    pub game: u32,
    pub attempt: u8,
    pub end: GameEnd,
}

/// #1161 v3 rules for reads: a v3 read record is hashed by its execution
/// receipt, so every attempt end passes through the one reduction,
/// [`crate::cube_training_driver_v1::host_free_end_v1`], and the full end of
/// each reduced attempt is returned for the unhashed diagnostics sidecar. A
/// v2 (D8) record is returned unchanged, with no diagnostics.
pub fn hashed_read_record(
    mut record: PodRecord,
    execution: u64,
) -> (PodRecord, Vec<ReadAttemptDiagnostic>) {
    let mut diagnostics = Vec::new();
    if record.schema != crate::cube_pod_runner_v1::POD_RECORD_SCHEMA_V3 {
        return (record, diagnostics);
    }
    for game in &mut record.games {
        for attempt in &mut game.attempts {
            let reduced = crate::cube_training_driver_v1::host_free_end_v1(&attempt.end);
            if reduced != attempt.end {
                let end = std::mem::replace(&mut attempt.end, reduced);
                diagnostics.push(ReadAttemptDiagnostic {
                    schema: READ_ATTEMPT_DIAGNOSTICS_SCHEMA_V1,
                    execution,
                    pod_index: record.pod_index,
                    game: game.game,
                    attempt: attempt.attempt,
                    end,
                });
            }
        }
    }
    (record, diagnostics)
}

/// The unhashed diagnostics sidecar of a read pod.
pub fn read_diagnostics_path(exec_dir: &Path, pod_index: u64) -> PathBuf {
    exec_dir
        .join("diagnostics")
        .join(format!("pod-{pod_index:06}.jsonl"))
}

/// Writes a read pod's diagnostics sidecar, if it has any line. The sidecar
/// is optional by #1161 ruling 6: a failure here is reported to the caller,
/// which keeps the pod's outcome.
pub fn write_read_diagnostics(
    exec_dir: &Path,
    pod_index: u64,
    diagnostics: &[ReadAttemptDiagnostic],
) -> Result<(), PodRunnerError> {
    if diagnostics.is_empty() {
        return Ok(());
    }
    let mut text = String::new();
    for line in diagnostics {
        text.push_str(&to_canonical_compact_json(line)?);
        text.push('\n');
    }
    write_new_bytes(&read_diagnostics_path(exec_dir, pod_index), text.as_bytes())
}

/// Synthesizes a valid stopped [`PodRecord`] (and matching timing entries) from
/// a worker's durable progress journal after process death (`m4-interfaces/v2`
/// change 5, `READ-PLAN-v1` section 5).
///
/// Keeps only the longest contiguous prefix `0..k` of durably completed games;
/// later plan games remain unplayed slots with no halt row and no imputation.
pub fn finalize_stopped_record_from_journal(
    plan: &ReadPlanV1,
    journal_path: &Path,
    fallback_header: Option<PodJournalHeader>,
) -> Result<(PodRecord, Vec<AttemptTiming>), PodRunnerError> {
    finalize_stopped_record_from_journal_with_version(
        plan,
        journal_path,
        fallback_header,
        PodRecordVersion::V2,
    )
}

/// Version-aware variant of [`finalize_stopped_record_from_journal`] that
/// preserves the execution's declared [`PodRecordVersion`] even when process
/// death occurred before game 0 finished (empty journal prefix) and rejects
/// mixed-version journal entries.
pub fn finalize_stopped_record_from_journal_with_version(
    plan: &ReadPlanV1,
    journal_path: &Path,
    fallback_header: Option<PodJournalHeader>,
    record_version: PodRecordVersion,
) -> Result<(PodRecord, Vec<AttemptTiming>), PodRunnerError> {
    let stopped = finalize_stopped_pod_from_journal(
        plan,
        journal_path,
        fallback_header,
        ReadPlanSetOptions {
            record_version,
            pilot_sample_denom: 0,
        },
        0,
    )?;
    Ok((stopped.record, stopped.timings))
}

/// A read pod finalized from its durable journal after its worker died (M5
/// ruling 5): its record over the longest contiguous finalized prefix, its
/// timings, the prefix's pilot-path aggregate (`total_games` is the prefix
/// length, zero for a death before game 0), and the full ends of the record's
/// reduced v3 attempts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinalizedStoppedPod {
    /// The record as hashed: for v3, every end reduced.
    pub record: PodRecord,
    pub timings: Vec<AttemptTiming>,
    /// `Some` exactly when `pilot_sample_denom > 0`.
    pub pilot_sample: Option<PodPilotSample>,
    pub diagnostics: Vec<ReadAttemptDiagnostic>,
    /// PR4 round A2 finding 4: the journal shows the pod finished (every
    /// planned game, or the rerun's first expiry), so its worker died while
    /// publishing. The record is then the worker's own finished record, never
    /// a stop that invents an attempt on a finished game, and the supervisor
    /// records the publication failure as exactly that.
    pub finished: bool,
}

/// One journaled game: its record, timings and pilot-path contribution.
type JournaledGame = (
    PodGameRecord,
    Vec<AttemptTiming>,
    Option<GameSampleContribution>,
);

/// A pod journal read back: its header, if one was written, and its
/// finalized games by id.
struct PodJournal {
    header: Option<PodJournalHeader>,
    games: BTreeMap<u32, JournaledGame>,
}

/// Reads a pod journal (PR4 round A2 finding 11). Records are the bytes up
/// to each newline, and each is parsed strictly; only a final fragment without
/// its newline (a torn tail, from a death mid-append) is ignored. A damaged
/// complete record is an error, so it never silently drops the rows after it,
/// and a torn multibyte character in the tail never hides the rows before
/// it. A game row takes the current layout, or, in a v2 (D8) journal, the
/// pre-PR4 layout without `sample`.
fn read_pod_journal(journal_path: &Path, expected_v3: bool) -> Result<PodJournal, PodRunnerError> {
    let mut journal = PodJournal {
        header: None,
        games: BTreeMap::new(),
    };
    let Some(bytes) = read_regular_if_present(journal_path)? else {
        return Ok(journal);
    };
    let complete = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |end| end + 1);
    let damaged = |row: usize, detail: &dyn std::fmt::Display| {
        plan_err(format!(
            "{} row {row} is damaged: {detail}",
            journal_path.display()
        ))
    };
    for (row, record) in bytes[..complete]
        .split_inclusive(|byte| *byte == b'\n')
        .enumerate()
    {
        let line = &record[..record.len() - 1];
        let text = std::str::from_utf8(line).map_err(|error| damaged(row, &error))?;
        let parsed = JsonParser::new(text)
            .parse_root()
            .map_err(|error| damaged(row, &error))?;
        let kind = match &parsed {
            OrderedJson::Object(entries) => match entries.first() {
                Some((key, OrderedJson::Str(kind))) if key == "kind" => kind.clone(),
                _ => return Err(damaged(row, &"it does not start with its kind")),
            },
            _ => return Err(damaged(row, &"it is not an object")),
        };
        match kind.as_str() {
            "header" => {
                if row != 0 {
                    return Err(damaged(row, &"a header after the first row"));
                }
                let h = expect_object_keys(
                    &parsed,
                    "journal.header",
                    &["kind", "draft", "chairs", "decks"],
                )
                .map_err(|error| damaged(row, &error))?;
                let draft = parse_draft_record(&h[1].1, "journal.header.draft")
                    .map_err(|error| damaged(row, &error))?;
                let chairs = expect_array(&h[2].1, "journal.header.chairs")
                    .map_err(|error| damaged(row, &error))?
                    .iter()
                    .enumerate()
                    .map(|(i, v)| parse_chair_record(v, &format!("journal.header.chairs[{i}]")))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| damaged(row, &error))?;
                let decks = expect_array(&h[3].1, "journal.header.decks")
                    .map_err(|error| damaged(row, &error))?
                    .iter()
                    .enumerate()
                    .map(|(i, v)| parse_deck_record(v, &format!("journal.header.decks[{i}]")))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| damaged(row, &error))?;
                journal.header = Some(PodJournalHeader {
                    draft,
                    chairs,
                    decks,
                });
            }
            "game" => {
                if journal.header.is_none() {
                    return Err(damaged(row, &"a game row before the header"));
                }
                let sampled_layout =
                    matches!(&parsed, OrderedJson::Object(entries) if entries.len() == 4);
                if expected_v3 && !sampled_layout {
                    return Err(damaged(row, &"a v3 game row carries its sample"));
                }
                let keys: &[&str] = if sampled_layout {
                    &["kind", "game", "timings", "sample"]
                } else {
                    &["kind", "game", "timings"]
                };
                let g = expect_object_keys(&parsed, "journal.game", keys)
                    .map_err(|error| damaged(row, &error))?;
                let game = parse_pod_game_record(&g[1].1, "journal.game.game", expected_v3)
                    .map_err(|error| damaged(row, &error))?;
                let timings = expect_array(&g[2].1, "journal.game.timings")
                    .map_err(|error| damaged(row, &error))?
                    .iter()
                    .enumerate()
                    .map(|(i, v)| parse_attempt_timing(v, &format!("journal.game.timings[{i}]")))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|error| damaged(row, &error))?;
                let sample = match g.get(3).map(|(_, value)| value) {
                    None | Some(OrderedJson::Null) => None,
                    Some(value) => {
                        let value =
                            ordered_to_value(value).map_err(|error| damaged(row, &error))?;
                        Some(
                            serde_json::from_value::<GameSampleContribution>(value)
                                .map_err(|error| damaged(row, &error))?,
                        )
                    }
                };
                let id = game.game;
                if journal.games.insert(id, (game, timings, sample)).is_some() {
                    return Err(damaged(row, &format!("game {id} is journaled twice")));
                }
            }
            other => return Err(damaged(row, &format!("unknown row kind {other:?}"))),
        }
    }
    Ok(journal)
}

/// [`finalize_stopped_record_from_journal_with_version`] with the pilot-path
/// sidecar of ruling 5: each prefix game's journaled contribution must match
/// its logical preselection under `set_options.pilot_sample_denom`, and the
/// prefix is summed in logical `(game, attempt)` order. A death before the pod
/// finished interrupts its next planned game: that attempt stays only in
/// `stop.attempts`, with a null source. A journal that shows the pod finished
/// gives the worker's own finished record ([`FinalizedStoppedPod::finished`]).
pub fn finalize_stopped_pod_from_journal(
    plan: &ReadPlanV1,
    journal_path: &Path,
    fallback_header: Option<PodJournalHeader>,
    set_options: ReadPlanSetOptions,
    execution: u64,
) -> Result<FinalizedStoppedPod, PodRunnerError> {
    let record_version = set_options.record_version;
    refuse_by_name_storage([record_version.hand_rule()])?;
    let journal = read_pod_journal(journal_path, record_version.is_v3())?;
    let mut completed_by_game = journal.games;
    let resolved_header = journal
        .header
        .or(fallback_header)
        .ok_or_else(|| plan_err("cannot finalize stopped record: journal has no header"))?;

    // The longest contiguous prefix `0..k` of `plan.games`.
    let denom = set_options.pilot_sample_denom;
    let mut prefix: Vec<JournaledGame> = Vec::new();
    for planned in &plan.games {
        let Some(journaled) = completed_by_game.remove(&planned.game) else {
            break;
        };
        // Ruling 5: a journaled contribution exists exactly for a preselected
        // game, so the sidecar is the prefix's own sum, never a guess.
        let preselected = is_pilot_sample_game(
            &plan.namespace,
            &plan.run,
            plan.pod_index,
            journaled.0.game,
            denom,
        )?;
        if preselected != journaled.2.is_some() {
            return Err(plan_err(format!(
                "journal game {} has a pilot-path sample that disagrees with its preselection at 1/{denom}",
                journaled.0.game
            )));
        }
        prefix.push(journaled);
    }
    // The rerun (execution 1) stops at its first expiry, so a journal that
    // holds one shows a finished pod, like one that holds every planned game.
    let first_watchdog_stop = (execution == 1)
        .then(|| {
            prefix.iter().position(|(game, _, _)| {
                game.attempts
                    .iter()
                    .any(|attempt| crate::cube_pod_runner_v1::is_watchdog_end(&attempt.end))
            })
        })
        .flatten();
    if let Some(stop) = first_watchdog_stop {
        prefix.truncate(stop + 1);
    }
    let finished = first_watchdog_stop.is_some() || prefix.len() == plan.games.len();
    let mut pilot_sample = (denom > 0).then(PodPilotSample::default);
    let mut prefix_games = Vec::with_capacity(prefix.len());
    let mut prefix_timings = Vec::new();
    for (game, timings, sample) in prefix {
        if let Some(aggregate) = pilot_sample.as_mut() {
            aggregate.add_game(sample.as_ref());
        }
        prefix_games.push(game);
        prefix_timings.extend(timings);
    }
    if finished {
        let (record, diagnostics, _) = finished_read_pod_record(
            plan,
            resolved_header,
            prefix_games,
            first_watchdog_stop,
            record_version,
            execution,
        );
        return Ok(FinalizedStoppedPod {
            record,
            timings: prefix_timings,
            pilot_sample,
            diagnostics,
            finished: true,
        });
    }

    // The death interrupted the next planned game.
    let (halts, _, _) = collect_halts_and_stop(&prefix_games, false);
    let target = &plan.games[prefix_games.len()];
    let stop_report = StopReport {
        game: target.game,
        pairing: target.pairing,
        decks: target.decks,
        attempts: vec![StopAttemptReport {
            deal_seed: target.game_seed,
            stop_kind: "process_death".to_owned(),
            last_action_source: None,
        }],
    };
    let record = PodRecord {
        schema: record_version.schema_str(),
        interfaces: record_version.interfaces_str(),
        pod_use: plan.pod_use,
        namespace: plan.namespace.clone(),
        run: plan.run.clone(),
        pod_index: plan.pod_index,
        seeds: plan.seeds.clone(),
        pins: plan.pins.clone(),
        pilot: plan.pilot.clone(),
        caps: plan.caps,
        draft: Some(resolved_header.draft),
        chairs: resolved_header.chairs,
        decks: resolved_header.decks,
        games: prefix_games,
        paired_builds: plan.paired_builds.clone(),
        halts,
        status: PodStatus::Stopped,
        stop: Some(stop_report),
    };
    let (record, diagnostics) = hashed_read_record(record, execution);

    Ok(FinalizedStoppedPod {
        record,
        timings: prefix_timings,
        pilot_sample,
        diagnostics,
        finished: false,
    })
}

// ---------------------------------------------------------------------------
// Plan-set execution and supervision (`exec-<e>/`, receipts, timing, acceptance)
// ---------------------------------------------------------------------------

struct ValidatedPlanSet {
    manifest: SetManifest,
    exec_entry: ManifestExecutionEntry,
    plans: Vec<(ManifestPodEntry, PathBuf, ReadPlanV1)>,
}

fn preflight_plan_set_execution(
    set_dir: &Path,
    execution: u64,
    verification: &RuntimeVerification,
    seats: &dyn SeatFactory,
    set_options: ReadPlanSetOptions,
) -> Result<ValidatedPlanSet, PodRunnerError> {
    if execution > 1 {
        return Err(plan_err(format!(
            "plan set execution {execution} is forbidden (never e >= 2)"
        )));
    }
    let manifest_path = set_dir.join("manifest.json");
    let manifest_text = read_regular_text(&manifest_path)?;
    let manifest = parse_and_validate_manifest_json(&manifest_text)?;
    if manifest.kind != ManifestKind::Plans {
        return Err(plan_err(
            "plan set execution requires manifest kind=\"plans\"",
        ));
    }
    // PR4 round A3 item 1: a dose-m5 execution launches only when the one
    // classification names it the set's next execution (under the set's lock;
    // an attempt folder, even empty, is evidence that it already ran).
    if m5_namespace(&manifest.namespace) {
        match m5_read_status(set_dir)? {
            M5ReadStatus::Pending { execution: next, .. } if next == execution => {}
            standing => {
                return Err(plan_err(format!(
                    "dose-m5 execution {execution} cannot launch: the set stands {}; an execution never replays as itself",
                    serde_json::to_string(&standing).map_err(|error| plan_err(error.to_string()))?
                )))
            }
        }
    }
    // PR4 round A2 finding 6: an M5 (v3) plan set with prep plays only the
    // outputs of its named, accepted prep execution, as `read_sets.py`
    // requires (resolved first: a read-only check of other sets).
    let prep_outputs = if m5_namespace(&manifest.namespace)
        || (set_options.record_version.is_v3() && manifest.prep_set.is_some())
    {
        Some(accepted_prep_outputs(set_dir, &manifest)?)
    } else {
        None
    };
    verify_declaration(&manifest, verification)?;
    verify_d8_launch(set_dir, &manifest, verification)?;

    let expected_exec = manifest
        .executions
        .len()
        .checked_sub(1)
        .ok_or_else(|| plan_err("manifest.executions has no entry to execute"))?
        as u64;
    if execution != expected_exec {
        return Err(plan_err(format!(
            "execution {execution} is not the next execution ({expected_exec})"
        )));
    }
    let exec_entry = manifest.executions[execution as usize].clone();
    if exec_entry.binary != verification.pins.binary || exec_entry.platform != verification.platform
    {
        return Err(plan_err(
            "manifest execution entry binary/platform disagrees with runtime verification",
        ));
    }

    if execution == 1 {
        // M5 reads (v3) accept execution 0 under their own rules: exact
        // listings and the record and sidecar pairs.
        let e0 = if set_options.record_version.is_v3() {
            accept_m5_plan_execution(set_dir, 0, set_options)?
        } else {
            accept_plan_execution(set_dir, 0)?
        };
        // Execution 0's platform is its manifest entry's (a v3 receipt names
        // none, and acceptance checked a v2 receipt's against it).
        if e0.plan_set_sha256 != manifest.plan_set_sha256
            || e0.binary != exec_entry.binary
            || manifest.executions[0].platform != exec_entry.platform
        {
            return Err(plan_err(
                "execution 1 must match execution 0's plan_set_sha256, binary, and platform",
            ));
        }
        // PR4 round A2 finding 3: an M5 rerun follows only a complete
        // execution 0 that a watchdog halt voided; an interruption is final.
        if set_options.record_version.is_v3() && e0.ended != PlanExecutionEnded::Complete {
            return Err(plan_err(format!(
                "execution 1 (watchdog_rerun) follows only a complete execution 0 voided by a watchdog halt; execution 0 ended {:?}, which is final",
                e0.ended
            )));
        }
        let e0_watchdogs = receipt_watchdogs(set_dir, &e0)?;
        if e0_watchdogs.is_empty() {
            return Err(plan_err(
                "execution 1 (watchdog_rerun) is allowed only when execution 0 holds a terminal:watchdog halt",
            ));
        }
        if exec_entry.expired_games != e0_watchdogs {
            return Err(plan_err(format!(
                "execution 1 expired_games {:?} disagrees with execution 0 watchdog halts {:?}",
                exec_entry.expired_games, e0_watchdogs
            )));
        }
    }

    let panel = load_and_verify_panel(set_dir, &manifest, verification)?;

    let exec_dir = set_dir.join(format!("exec-{execution}"));
    if exec_dir.join("execution.json").exists() {
        return Err(plan_err(format!(
            "{} already exists; refusing to overwrite",
            exec_dir.join("execution.json").display()
        )));
    }
    if set_options.record_version.is_v3() {
        // PR4 round A2 finding 2: classified under the set's lock, before
        // any write.
        check_fresh_execution(set_dir, execution)?;
    }

    let unit_range = manifest.units[0]..manifest.units[1];
    if restart_namespace(&manifest.namespace) {
        let pods_per_unit = if manifest.namespace == "read-d8-aa" {
            2
        } else {
            1
        };
        let range = manifest.units.map(|bound| bound.checked_mul(pods_per_unit));
        let [Some(first), Some(end)] = range else {
            return Err(plan_err("D8 manifest pod range overflows"));
        };
        if manifest.plans.len() as u64 != end - first
            || !(first..end).zip(&manifest.plans).all(|(expected, entry)| {
                matches!(entry, ManifestEntry::Pod(entry) if entry.pod_index == expected)
            })
        {
            return Err(plan_err("D8 manifest plans must cover every reserved unit"));
        }
    }
    let mut validated_plans = Vec::with_capacity(manifest.plans.len());
    for entry in &manifest.plans {
        let ManifestEntry::Pod(pod_entry) = entry else {
            return Err(plan_err("plan manifest contains non-pod entry"));
        };
        let plan_path = set_dir.join(&pod_entry.file);
        let plan_bytes = read_regular(&plan_path)?;
        let plan_sha = sha256_hex(&plan_bytes);
        if plan_sha != pod_entry.sha256 {
            return Err(plan_err(format!(
                "{}: sha256 {plan_sha} does not match manifest {}",
                pod_entry.file, pod_entry.sha256
            )));
        }
        let plan_text = std::str::from_utf8(&plan_bytes)
            .map_err(|error| plan_err(format!("{}: invalid UTF-8: {error}", pod_entry.file)))?;
        let plan = parse_and_validate_read_plan_json(plan_text)?;
        if plan.pod_index != pod_entry.pod_index
            || (restart_namespace(&manifest.namespace) && !unit_range.contains(&plan.unit))
            || plan.namespace != manifest.namespace
            || plan.run != manifest.run
            || plan.family.as_str() != manifest.family
        {
            return Err(plan_err(format!(
                "{}: plan header disagrees with manifest",
                pod_entry.file
            )));
        }
        verify_runtime_pins(&plan.pins, Some(&plan.inputs), &verification.pins)?;
        if let Some(outputs) = &prep_outputs {
            check_plan_against_its_prep_unit(&plan, outputs)
                .map_err(|error| plan_err(format!("{}: {error}", pod_entry.file)))?;
        }
        if let Some(ref panel_doc) = panel {
            verify_plan_against_panel(&plan, panel_doc)?;
        }
        let rec_path = exec_dir
            .join("records")
            .join(format!("pod-{}.json", pod_entry.pod_index));
        let timing_path = exec_dir
            .join("timing")
            .join(format!("pod-{}.jsonl", pod_entry.pod_index));
        let outputs = [
            rec_path,
            timing_path,
            read_pilot_path_path(&exec_dir, pod_entry.pod_index),
            read_diagnostics_path(&exec_dir, pod_entry.pod_index),
        ];
        for output in &outputs {
            // Refinement 6: a failed lookup is an error, never "absent".
            if output
                .try_exists()
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", output.display())))?
            {
                return Err(plan_err(format!(
                    "output already exists for pod {}; refusing to overwrite",
                    pod_entry.pod_index
                )));
            }
        }
        plan.preflight_seats(seats)?;
        validated_plans.push((pod_entry.clone(), plan_path, plan));
    }

    Ok(ValidatedPlanSet {
        manifest,
        exec_entry,
        plans: validated_plans,
    })
}

/// PR4 round A2 finding 2, with round A3 item 1: execution `e` starts only
/// from nothing. An attempt folder, `exec-<e>/` or its journal folder
/// `.supervisor-exec-<e>/`, even an empty one, is evidence under the set's
/// lock that the execution already started: it never replays as itself, and a
/// leftover journal is never read as a new process death. Its files stay as
/// the evidence for the set's restart.
fn check_fresh_execution(set_dir: &Path, execution: u64) -> Result<(), PodRunnerError> {
    if execution_attempted(set_dir, execution)? {
        return Err(plan_err(format!(
            "exec-{execution} already started and was interrupted before its receipt (its attempt folder, even an empty one, stays for the set's restart); an execution never replays as itself"
        )));
    }
    Ok(())
}

/// PR4 round A4 item C (review item 4): the executions declared or attempted,
/// an attempt being any entry named `exec-<e>` or `.supervisor-exec-<e>`
/// whatever its type (enumerated by name before any type filter).
fn attempt_indices(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<BTreeSet<u64>, PodRunnerError> {
    let mut indices = attempted_by_name(set_dir)?;
    indices.extend(manifest.executions.iter().map(|entry| entry.execution));
    Ok(indices)
}

/// PR4 round B2 (Neon finding 3): the executions attempted, by name alone:
/// every entry of `set_dir` named `exec-<e>` or `.supervisor-exec-<e>`,
/// dotfiles included, whatever its type and with no link followed, `<e>` a
/// decimal u64; no other name is an attempt (`read_sets._attempted_by_name`).
fn attempted_by_name(set_dir: &Path) -> Result<BTreeSet<u64>, PodRunnerError> {
    let mut indices = BTreeSet::new();
    for entry in read_dir_if_present(set_dir)? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let name = name.strip_prefix(".supervisor-").unwrap_or(&name);
        if let Some(execution) = name.strip_prefix("exec-").and_then(decimal_index) {
            indices.insert(execution);
        }
    }
    Ok(indices)
}

/// PR4 round A3 item 1: whether execution `e` of the set was attempted: an
/// entry named `exec-<e>` or `.supervisor-exec-<e>` exists, even an empty
/// folder. A failed lookup is an error, never "absent".
pub fn execution_attempted(set_dir: &Path, execution: u64) -> Result<bool, PodRunnerError> {
    for name in [
        format!("exec-{execution}"),
        format!(".supervisor-exec-{execution}"),
    ] {
        if entry_present(&set_dir.join(name))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `path` names an entry, by its own metadata (a symlink counts); a
/// failed lookup is an error.
fn entry_present(path: &Path) -> Result<bool, PodRunnerError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(PodRunnerError::Io(format!("{}: {error}", path.display()))),
    }
}

/// An accepted prep execution's output of one unit: its digest and result.
type AcceptedPrepOutputs = BTreeMap<u64, (String, PrepResult)>;

/// PR4 round A3 item 4: a plan reads its own unit's accepted prep output, by
/// digest and by content: `prep_sha256` is the output digest of `plan.unit`,
/// and the plan's draft seed, pools and every built deck (by chair and row:
/// its build index, builder and cards) are that result's. Digest membership in
/// the whole set is never enough.
fn check_plan_against_its_prep_unit(
    plan: &ReadPlanV1,
    outputs: &AcceptedPrepOutputs,
) -> Result<(), PodRunnerError> {
    let (sha256, result) = outputs.get(&plan.unit).ok_or_else(|| {
        plan_err(format!(
            "unit {} has no output in the set's accepted prep execution",
            plan.unit
        ))
    })?;
    let differs = |what: &str| {
        plan_err(format!(
            "its {what} differs from unit {}'s accepted prep output",
            plan.unit
        ))
    };
    if plan.prep_sha256.as_deref() != Some(sha256.as_str()) {
        return Err(differs("prep_sha256"));
    }
    if plan.seeds.draft_seed != Some(result.draft.draft_seed) {
        return Err(differs("draft seed"));
    }
    if plan.pools.as_ref() != Some(&result.draft.pools) {
        return Err(differs("pools"));
    }
    for deck in plan
        .decks
        .iter()
        .filter(|deck| deck.source == DeckSource::Build)
    {
        let built = result
            .builds
            .iter()
            .find(|build| Some(build.chair) == deck.chair && build.row == deck.row);
        let same = built.is_some_and(|build| {
            deck.build == Some(build.build)
                && deck.builder == build.builder
                && deck.cards.as_ref() == Some(&build.cards)
        });
        if !same {
            return Err(differs(&format!("built deck {}", deck.deck)));
        }
    }
    Ok(())
}

/// PR4 round A2 finding 6, with round A3 item 4: the outputs, by unit, of a
/// plan set's named prep execution, which must be the accepted execution of a
/// prep set of the same namespace and run at the named path (as `read_sets.py`
/// requires).
fn accepted_prep_outputs(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<AcceptedPrepOutputs, PodRunnerError> {
    let named = manifest
        .prep_set
        .as_deref()
        .ok_or_else(|| plan_err("a plan set with prep names its accepted prep execution"))?;
    let (prep_path, exec_name) = named
        .rsplit_once("/exec-")
        .ok_or_else(|| plan_err(format!("prep_set {named:?} names no execution")))?;
    let root = set_dir
        .parent()
        .and_then(Path::parent)
        .and_then(Path::parent)
        .ok_or_else(|| plan_err("the plan set has no read root"))?;
    let prep_dir = root.join(prep_path);
    let manifest_path = prep_dir.join("manifest.json");
    let prep_manifest = parse_and_validate_manifest_json(&read_regular_text(&manifest_path)?)?;
    let at_path = format!(
        "{}/{}/{}",
        prep_manifest.namespace, prep_manifest.run, prep_manifest.set
    );
    if prep_manifest.kind != ManifestKind::Prep
        || prep_manifest.namespace != manifest.namespace
        || prep_manifest.run != manifest.run
        || at_path != prep_path
    {
        return Err(plan_err(format!(
            "prep_set {named:?} is not a prep set of {}/{}",
            manifest.namespace, manifest.run
        )));
    }
    let accepted = accept_prep_execution(&prep_dir)?;
    if decimal_index(exec_name) != Some(accepted.execution) {
        return Err(plan_err(format!(
            "prep_set names exec-{exec_name}, but the accepted prep execution is {}",
            accepted.execution
        )));
    }
    let mut outputs = AcceptedPrepOutputs::new();
    for output in &accepted.receipt.outputs {
        let bytes = accepted
            .output_bytes_by_unit
            .get(&output.unit)
            .ok_or_else(|| plan_err(format!("prep unit {} has no accepted bytes", output.unit)))?;
        let text = std::str::from_utf8(bytes)
            .map_err(|error| plan_err(format!("prep unit {}: {error}", output.unit)))?;
        let result = parse_and_validate_prep_result_json(text)?;
        outputs.insert(output.unit, (output.sha256.clone(), result));
    }
    Ok(outputs)
}

/// PR4 round A3 item 4, with round A4 item B: Gate 4's panel pin of a dose-m5
/// run stands only on the panel its accepted prep-panel execution assembles.
/// `<run_dir>/panel/panel.json` is a regular file hashing to the pin whose
/// bytes are exactly those [`assemble_dose_panel`] rebuilds from the accepted
/// execution of `<run_dir>/prep-panel` with the panel's own pins and the
/// dealer's documents: every draft's seeds and pools, every dealt opponent and
/// every game ([`verify_dose_panel`], `read_sets.py`'s `verify_panel`). A pin
/// taken before prep-panel completed, or on anything else, is refused.
/// [`verify_m5_panel_pin`], as the proof a dose-m5 execution's binding
/// carries (PR4 round B2).
pub fn verified_m5_panel(
    run_dir: &Path,
    digest: &str,
    dealer: &PanelDealer<'_>,
) -> Result<VerifiedM5Panel, PodRunnerError> {
    verify_m5_panel_pin(run_dir, digest, dealer)?;
    Ok(VerifiedM5Panel {
        panel_sha256: digest.to_owned(),
    })
}

pub fn verify_m5_panel_pin(
    run_dir: &Path,
    digest: &str,
    dealer: &PanelDealer<'_>,
) -> Result<PanelDocument, PodRunnerError> {
    let panel = verify_dose_panel(run_dir, digest, dealer)?;
    if !m5_namespace(&panel.namespace) {
        return Err(plan_err(format!(
            "{}'s panel is not a dose-m5 panel",
            run_dir.display()
        )));
    }
    Ok(panel)
}

/// The prep-panel evidence binding of a dose-m5 panel that a plan set's
/// execution reads (its plan set, execution, units, outputs, seeds and
/// pools); the launcher has verified the whole panel by [`verify_m5_panel_pin`]
/// before any read stage runs.
fn check_panel_prep_evidence(run_dir: &Path, panel: &PanelDocument) -> Result<(), PodRunnerError> {
    let prep_dir = run_dir.join("prep-panel");
    let prep_manifest = read_set_manifest(&prep_dir)?;
    if prep_manifest.kind != ManifestKind::Prep
        || prep_manifest.namespace != panel.namespace
        || prep_manifest.run != panel.run
        || prep_manifest.set != "prep-panel"
        || prep_manifest.panel_sha256.is_some()
    {
        return Err(plan_err(format!(
            "{}/{}'s panel names no stage-1 prep-panel set of its run",
            panel.namespace, panel.run
        )));
    }
    let accepted = accept_prep_execution(&prep_dir)?;
    let mut outputs: Vec<PanelPrepOutput> = accepted
        .receipt
        .outputs
        .iter()
        .map(|output| PanelPrepOutput {
            unit: output.unit,
            sha256: output.sha256.clone(),
        })
        .collect();
    outputs.sort_by_key(|output| output.unit);
    let units: Vec<u64> = panel.drafts.iter().map(|draft| draft.unit).collect();
    if panel.prep_set_sha256 != prep_manifest.plan_set_sha256
        || panel.prep_execution != accepted.execution
        || panel.units != prep_manifest.units
        || panel.prep_outputs != outputs
        || units != (prep_manifest.units[0]..prep_manifest.units[1]).collect::<Vec<u64>>()
    {
        return Err(plan_err(format!(
            "{}/{}'s panel.json does not bind the accepted prep-panel execution (its plan set, execution, units and outputs)",
            panel.namespace, panel.run
        )));
    }
    for draft in &panel.drafts {
        let bytes = accepted
            .output_bytes_by_unit
            .get(&draft.unit)
            .ok_or_else(|| plan_err(format!("prep-panel unit {} has no output", draft.unit)))?;
        let text = std::str::from_utf8(bytes)
            .map_err(|error| plan_err(format!("prep-panel unit {}: {error}", draft.unit)))?;
        let result = parse_and_validate_prep_result_json(text)?;
        if draft.seeds.draft_seed != Some(result.draft.draft_seed)
            || draft.pools != result.draft.pools
        {
            return Err(plan_err(format!(
                "{}/{}'s panel draft of unit {} differs from its accepted prep-panel result",
                panel.namespace, panel.run, draft.unit
            )));
        }
    }
    Ok(())
}

/// A set's `manifest.json`, read and validated.
fn read_set_manifest(set_dir: &Path) -> Result<SetManifest, PodRunnerError> {
    let path = set_dir.join("manifest.json");
    let text = read_regular_text(&path)?;
    parse_and_validate_manifest_json(&text)
}

/// Options controlling record schema version and pilot-path sampling for
/// plan-set executions (`m4-interfaces/v3` r2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadPlanSetOptions {
    pub record_version: PodRecordVersion,
    pub pilot_sample_denom: u64,
}

impl Default for ReadPlanSetOptions {
    fn default() -> Self {
        Self {
            record_version: PodRecordVersion::V2,
            pilot_sample_denom: 0,
        }
    }
}

/// Deterministic per-pod pilot-path sidecar for read sets (`m4-interfaces/v3` r2
/// section 4, mandatory whenever `sample_denom > 0`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadPilotPathSidecar {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub segment: Option<String>,
    pub update: Option<u64>,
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

/// Writes `<exec_dir>/pilot_path/pod-<pod_index:06>.json` atomically.
pub fn write_read_pilot_path_sidecar(
    path: &Path,
    plan: &ReadPlanV1,
    sample_denom: u64,
    sample: &PodPilotSample,
) -> Result<(), PodRunnerError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", parent.display())))?;
    }
    let text = read_pilot_path_sidecar_text(plan, sample_denom, sample)?;
    write_new_bytes(path, text.as_bytes())
}

/// The canonical bytes of a read pod's pilot-path sidecar.
pub fn read_pilot_path_sidecar_text(
    plan: &ReadPlanV1,
    sample_denom: u64,
    sample: &PodPilotSample,
) -> Result<String, PodRunnerError> {
    let sidecar = ReadPilotPathSidecar {
        schema: crate::cube_pod_runner_v1::PILOT_PATH_SCHEMA_V1.to_owned(),
        namespace: plan.namespace.clone(),
        run: plan.run.clone(),
        segment: None,
        update: None,
        pilot: plan.pilot.clone(),
        sample_denom,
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
    to_canonical_pretty_json(&sidecar)
}

/// Runs a complete plan-set execution in `set_dir/exec-<execution>/`, writing
/// `records/pod-<pod_index>.json`, `timing/pod-<pod_index>.jsonl`, and
/// `execution.json` last.
#[allow(clippy::too_many_arguments)]
pub fn run_plan_set_execution(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    pilot: &(dyn GamePilot + Sync),
    verification: &RuntimeVerification,
    workers: usize,
    watchdog_override: Option<Duration>,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    run_plan_set_execution_with_options(
        pool,
        set_dir,
        execution,
        seats,
        pilot,
        verification,
        workers,
        watchdog_override,
        ReadPlanSetOptions::default(),
    )
}

/// Runs a complete plan-set execution with explicit [`ReadPlanSetOptions`]
/// (`m4-interfaces/v3` r2 record version and mandatory `pilot_path/` sidecar
/// when `pilot_sample_denom > 0`).
#[allow(clippy::too_many_arguments)]
pub fn run_plan_set_execution_with_options(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    pilot: &(dyn GamePilot + Sync),
    verification: &RuntimeVerification,
    workers: usize,
    watchdog_override: Option<Duration>,
    set_options: ReadPlanSetOptions,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    run_plan_set_execution_with_window(
        pool,
        set_dir,
        execution,
        seats,
        pilot,
        verification,
        workers,
        watchdog_override,
        set_options,
        None,
    )
}

/// [`run_plan_set_execution_with_options`] with an M5 read's Full-mode A2.5
/// window, decided after the execution's games end ([`decide_read_window`]).
#[allow(clippy::too_many_arguments)]
pub fn run_plan_set_execution_with_window(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    pilot: &(dyn GamePilot + Sync),
    verification: &RuntimeVerification,
    workers: usize,
    watchdog_override: Option<Duration>,
    set_options: ReadPlanSetOptions,
    window: Option<ReadWindow>,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    refuse_by_name_storage([set_options.record_version.hand_rule(), pilot.hand_rule()])?;
    let preflight =
        preflight_plan_set_execution(set_dir, execution, verification, seats, set_options)?;
    check_window_plan(&preflight, window.as_ref())?;
    let exec_dir = set_dir.join(format!("exec-{execution}"));
    create_exec_dirs(set_dir, &exec_dir, set_options)?;

    let mut records = Vec::with_capacity(preflight.plans.len());
    let mut ended = PlanExecutionEnded::Complete;

    for (_, _, plan) in &preflight.plans {
        let run_opts = ReadPlanRunOptions {
            execution,
            workers,
            host: &verification.host,
            watchdog_override,
            journal: None,
            record_version: set_options.record_version,
            pilot_sample_denom: set_options.pilot_sample_denom,
        };
        let out = execute_read_plan_v1(pool, plan, seats, pilot, &run_opts)?;
        let entry = write_read_pod_outputs(
            &exec_dir,
            plan,
            set_options,
            ReadPodOutputs {
                record: &out.record,
                timings: &out.timings,
                pilot_sample: out.pilot_sample.as_ref(),
                diagnostics: &out.diagnostics,
            },
        )?;
        records.push(entry);
        if out.watchdog_stopped {
            ended = PlanExecutionEnded::WatchdogStop;
            break;
        }
    }

    finish_plan_set_execution(
        &exec_dir,
        &preflight,
        execution,
        records,
        ended,
        set_options,
        window,
    )
}

/// A read pod's outputs for [`write_read_pod_outputs`].
pub struct ReadPodOutputs<'a> {
    /// The record as hashed (v3 ends reduced).
    pub record: &'a PodRecord,
    pub timings: &'a [AttemptTiming],
    pub pilot_sample: Option<&'a PodPilotSample>,
    pub diagnostics: &'a [ReadAttemptDiagnostic],
}

/// The sidecar path of a read pod (`m4-interfaces/v3` section 4).
pub fn read_pilot_path_path(exec_dir: &Path, pod_index: u64) -> PathBuf {
    exec_dir
        .join("pilot_path")
        .join(format!("pod-{pod_index:06}.json"))
}

/// Writes one read pod's outputs (M5 ruling 5 and #1161's v3 rules): the
/// optional diagnostics sidecar first, whose failure keeps the pod's outcome;
/// then, when sampling is on, the pilot-path sidecar; then the record and its
/// timing. Each file is created new and synced, and the sidecar and record are
/// checked against each other, so the receipt written later publishes them as
/// a pair.
pub fn write_read_pod_outputs(
    exec_dir: &Path,
    plan: &ReadPlanV1,
    set_options: ReadPlanSetOptions,
    outputs: ReadPodOutputs<'_>,
) -> Result<ExecutionRecordEntry, PodRunnerError> {
    // The options can differ from the record: its own names and games count too.
    let record = outputs.record;
    let mut rules = vec![set_options.record_version.hand_rule()];
    if record.schema == POD_RECORD_SCHEMA_V4 || record.interfaces == M4_INTERFACES_VERSION_V4 {
        rules.push(HandRule::ByNameV2);
    }
    rules.extend(record.games.iter().map(|game| game.hand_rule));
    refuse_by_name_storage(rules)?;
    let pod_index = plan.pod_index;
    let _ = write_read_diagnostics(exec_dir, pod_index, outputs.diagnostics);
    let record_text = to_canonical_pretty_json(outputs.record)?;
    let denom = set_options.pilot_sample_denom;
    if denom > 0 {
        let sample = outputs.pilot_sample.ok_or_else(|| {
            plan_err(format!(
                "read pod {pod_index} missing required pilot_path sample for denom {denom}"
            ))
        })?;
        write_read_pilot_path_sidecar(
            &read_pilot_path_path(exec_dir, pod_index),
            plan,
            denom,
            sample,
        )?;
    }
    write_new_bytes(
        &exec_dir
            .join("records")
            .join(format!("pod-{pod_index}.json")),
        record_text.as_bytes(),
    )?;
    write_timing_jsonl(
        &exec_dir
            .join("timing")
            .join(format!("pod-{pod_index}.jsonl")),
        outputs.timings,
    )?;
    if denom > 0 {
        validate_read_pod_pair(exec_dir, pod_index, record_text.as_bytes(), denom)?;
    }
    Ok(ExecutionRecordEntry {
        pod_index,
        sha256: sha256_hex(record_text.as_bytes()),
        status: outputs.record.status,
    })
}

/// Creates `exec-<e>/records`, `timing` and, when sampling is on,
/// `pilot_path`. A v3 (M5) set creates them durably under the set directory
/// (#1161 finding 4); a v2 (D8) set is unchanged.
fn create_exec_dirs(
    set_dir: &Path,
    exec_dir: &Path,
    set_options: ReadPlanSetOptions,
) -> Result<(), PodRunnerError> {
    let mut dirs = vec![exec_dir.join("records"), exec_dir.join("timing")];
    if set_options.pilot_sample_denom > 0 {
        dirs.push(exec_dir.join("pilot_path"));
    }
    for dir in &dirs {
        if set_options.record_version.is_v3() {
            crate::cube_training_driver_v1::create_directory_durably(set_dir, dir)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
        } else {
            fs::create_dir_all(dir)
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
        }
    }
    Ok(())
}

/// A window, when given, plans exactly the set's games and has none yet.
fn check_window_plan(
    preflight: &ValidatedPlanSet,
    window: Option<&ReadWindow>,
) -> Result<(), PodRunnerError> {
    let Some(window) = window else {
        return Ok(());
    };
    let planned: u64 = preflight
        .plans
        .iter()
        .map(|(_, _, plan)| plan.games.len() as u64)
        .sum();
    if window.planned() != planned || window.games() != 0 {
        return Err(plan_err(format!(
            "the read window plans {} games, the set {planned}",
            window.planned()
        )));
    }
    Ok(())
}

/// Schema of `exec-<e>/tripwire.json`, an M5 read's Full-mode firing.
pub const READ_TRIPWIRE_SCHEMA_V1: &str = "mtg-kernel-cube-read-tripwire/v1";

/// A read's Full-mode A2.5 firing (M5 rulings, 2026-12-08 02:11Z item 4): the
/// training rule record and the game it fired at, as the zero-based logical
/// game of the read and as its pod and game. The execution ends
/// `"interrupted"` and the read is void.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadTripwireRecord {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub set: String,
    pub execution: u64,
    pub planned_games: u64,
    pub observed_games: u64,
    pub game: u64,
    pub pod_index: u64,
    pub pod_game: u32,
    pub firing: TripwireFiring,
}

/// The path of an execution's read firing.
pub fn read_tripwire_path(exec_dir: &Path) -> PathBuf {
    exec_dir.join("tripwire.json")
}

/// Decides an M5 read's window after its games end: only for a complete
/// execution that holds no watchdog halt (one that does is void until its
/// rerun, and never enters a window). Every record is read back against its
/// receipt digest and added in logical order. A firing is written as
/// `exec-<e>/tripwire.json` and the execution ends `"interrupted"`.
fn decide_read_window(
    exec_dir: &Path,
    manifest: &SetManifest,
    execution: u64,
    records: &[ExecutionRecordEntry],
    ended: PlanExecutionEnded,
    window: Option<ReadWindow>,
) -> Result<PlanExecutionEnded, PodRunnerError> {
    let Some(mut window) = window else {
        return Ok(ended);
    };
    if ended != PlanExecutionEnded::Complete {
        return Ok(ended);
    }
    let mut pods = Vec::with_capacity(records.len());
    for entry in records {
        let path = exec_dir
            .join("records")
            .join(format!("pod-{}.json", entry.pod_index));
        let bytes = read_regular(&path)?;
        if sha256_hex(&bytes) != entry.sha256 {
            return Err(plan_err(format!(
                "{} differs from its receipt",
                path.display()
            )));
        }
        let pod: Value = crate::cube_training_driver_v1::strict_from_slice(&bytes)
            .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
        pods.push((entry.pod_index, pod));
    }
    let watchdog = pods.iter().any(|(_, pod)| {
        pod["games"].as_array().is_some_and(|games| {
            games.iter().any(|game| {
                game["attempts"].as_array().is_some_and(|attempts| {
                    attempts
                        .iter()
                        .any(|attempt| attempt["stop_kind"] == WATCHDOG_STOP_KIND)
                })
            })
        })
    });
    if watchdog {
        return Ok(ended);
    }
    let mut order = Vec::new();
    for (pod_index, pod) in &pods {
        for game in pod["games"].as_array().into_iter().flatten() {
            let id = game["game"]
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .ok_or_else(|| plan_err("a read game has no id"))?;
            order.push((*pod_index, id));
        }
        window
            .add_pod_json(pod)
            .map_err(|error| plan_err(format!("pod {pod_index}: {error}")))?;
    }
    let Some(firing) = window.firing() else {
        return Ok(ended);
    };
    let (pod_index, pod_game) = usize::try_from(firing.game)
        .ok()
        .and_then(|game| order.get(game).copied())
        .ok_or_else(|| plan_err("the read window fired outside the read"))?;
    let record = ReadTripwireRecord {
        schema: READ_TRIPWIRE_SCHEMA_V1.to_owned(),
        namespace: manifest.namespace.clone(),
        run: manifest.run.clone(),
        set: manifest.set.clone(),
        execution,
        planned_games: window.planned(),
        observed_games: window.games(),
        game: firing.game,
        pod_index,
        pod_game,
        firing: firing.firing,
    };
    let text = to_canonical_pretty_json(&record)?;
    write_new_bytes(&read_tripwire_path(exec_dir), text.as_bytes())?;
    Ok(PlanExecutionEnded::Interrupted)
}

/// Ends an execution: decides an M5 read's window, makes a v3 set's new
/// entries durable, then writes `execution.json` last.
fn finish_plan_set_execution(
    exec_dir: &Path,
    preflight: &ValidatedPlanSet,
    execution: u64,
    records: Vec<ExecutionRecordEntry>,
    ended: PlanExecutionEnded,
    set_options: ReadPlanSetOptions,
    window: Option<ReadWindow>,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    let ended = decide_read_window(
        exec_dir,
        &preflight.manifest,
        execution,
        &records,
        ended,
        window,
    )?;
    let v3 = set_options.record_version.is_v3();
    let sync = |dir: &Path| {
        crate::cube_training_driver_v1::sync_directory(dir)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))
    };
    if v3 {
        for dir in ["records", "timing", "pilot_path", "diagnostics"] {
            let dir = exec_dir.join(dir);
            if dir
                .try_exists()
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?
            {
                sync(&dir)?;
            }
        }
        sync(exec_dir)?;
    }
    let m5 = m5_namespace(&preflight.manifest.namespace);
    let receipt = PlanExecutionReceipt {
        execution,
        plan_set_sha256: preflight.manifest.plan_set_sha256.clone(),
        binary: preflight.exec_entry.binary.clone(),
        // PR4 round A2 (advisory): a dose-m5 receipt names no platform.
        platform: if m5 {
            String::new()
        } else {
            preflight.exec_entry.platform.clone()
        },
        ended,
        records,
    };
    let receipt_text = plan_execution_receipt_text(&receipt, m5)?;
    if v3 {
        // PR4 round A2 finding 9: staged, then linked under its final name.
        publish_receipt_atomically(&exec_dir.join("execution.json"), receipt_text.as_bytes())?;
    } else {
        write_new_bytes(&exec_dir.join("execution.json"), receipt_text.as_bytes())?;
    }
    Ok(receipt)
}

/// PR4 round A2 finding 9: a receipt appears whole or not at all. It is
/// written to a staging file, synced, and linked under its final name (never
/// replacing one), and the folder is synced, by the store's durable
/// publication.
pub fn publish_receipt_atomically(path: &Path, bytes: &[u8]) -> Result<(), PodRunnerError> {
    static STAGE_SEQ: AtomicU64 = AtomicU64::new(0);
    let io =
        |error: &dyn std::fmt::Display| PodRunnerError::Io(format!("{}: {error}", path.display()));
    let parent = path
        .parent()
        .ok_or_else(|| plan_err(format!("{} has no folder", path.display())))?;
    let name = path
        .file_name()
        .ok_or_else(|| plan_err(format!("{} has no name", path.display())))?;
    let captured = crate::durable_publication_v1::capture_existing_publication_parent_v1(parent)
        .map_err(|error| io(&error))?;
    let stage = format!(
        ".{}.tmp-{}-{}",
        name.to_string_lossy(),
        std::process::id(),
        STAGE_SEQ.fetch_add(1, Ordering::Relaxed)
    );
    crate::durable_publication_v1::publish_new_bytes_v1(&captured, stage, name, bytes)
        .map_err(|error| io(&error))?;
    Ok(())
}

#[derive(Deserialize)]
struct PairRecordView {
    namespace: String,
    run: String,
    pod_index: u64,
    pilot: PilotInfo,
    games: Vec<PairGameView>,
}

#[derive(Deserialize)]
struct PairGameView {
    game: u32,
    attempts: Vec<serde::de::IgnoredAny>,
}

/// M5 ruling 5 and `m4-interfaces/v3` section 4: a read pod's pilot-path
/// sidecar is present, in its exact canonical bytes, and agrees with the
/// record it is published with: the same namespace, run and pilot, the
/// execution's denominator, `total_games` equal to the record's games,
/// exactly the record's preselected games and their attempts, and the
/// conservation identity. A missing or disagreeing sidecar is refused.
pub fn validate_read_pod_pair(
    exec_dir: &Path,
    pod_index: u64,
    record_bytes: &[u8],
    sample_denom: u64,
) -> Result<(), PodRunnerError> {
    let path = read_pilot_path_path(exec_dir, pod_index);
    let Some(bytes) = read_regular_if_present(&path)? else {
        return Err(plan_err(format!(
            "read pod {pod_index} has no pilot-path sidecar; an M5 read publishes the record and its sidecar as a pair"
        )));
    };
    validate_read_pod_pair_bytes(pod_index, record_bytes, &bytes, sample_denom)
}

/// [`validate_read_pod_pair`] on the sidecar's bytes, in memory (PR4 round A3
/// item 2: a recovered pair is checked before any evidence is removed).
pub fn validate_read_pod_pair_bytes(
    pod_index: u64,
    record_bytes: &[u8],
    bytes: &[u8],
    sample_denom: u64,
) -> Result<(), PodRunnerError> {
    let strict = |what: &str, error: crate::cube_training_driver_v1::TrainingDriverError| {
        plan_err(format!("read pod {pod_index}'s {what}: {error}"))
    };
    let sidecar: ReadPilotPathSidecar = crate::cube_training_driver_v1::strict_from_slice(bytes)
        .map_err(|error| strict("pilot-path sidecar", error))?;
    if to_canonical_pretty_json(&sidecar)?.as_bytes() != bytes {
        return Err(plan_err(format!(
            "read pod {pod_index}'s pilot-path sidecar is not in canonical form"
        )));
    }
    let record: PairRecordView = crate::cube_training_driver_v1::strict_from_slice(record_bytes)
        .map_err(|error| strict("record", error))?;
    let mut sampled_games = 0u64;
    let mut sampled_attempts = 0u64;
    for game in &record.games {
        if is_pilot_sample_game(
            &record.namespace,
            &record.run,
            record.pod_index,
            game.game,
            sample_denom,
        )? {
            sampled_games += 1;
            sampled_attempts += game.attempts.len() as u64;
        }
    }
    // PR4 round A3 item 5: checked accumulation; an overflow disagrees.
    let chosen = sidecar
        .chosen_by_card
        .values()
        .try_fold(0u64, |sum, &count| sum.checked_add(count));
    let agrees = sidecar.schema == crate::cube_pod_runner_v1::PILOT_PATH_SCHEMA_V1
        && record.pod_index == pod_index
        && sidecar.namespace == record.namespace
        && sidecar.run == record.run
        && sidecar.segment.is_none()
        && sidecar.update.is_none()
        && sidecar.pilot == record.pilot
        && sidecar.sample_denom == sample_denom
        && sidecar.total_games == record.games.len() as u64
        && sidecar.sampled_games == sampled_games
        && sidecar.sampled_attempts == sampled_attempts
        && chosen.and_then(|chosen| chosen.checked_add(sidecar.chosen_null))
            == Some(sidecar.sampled_decisions);
    if !agrees {
        return Err(plan_err(format!(
            "read pod {pod_index}'s pilot-path sidecar disagrees with its record"
        )));
    }
    Ok(())
}

/// Outcome of one supervised worker invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisedPodOutcome {
    Complete(ExecutionRecordEntry),
    WatchdogStopped(ExecutionRecordEntry),
    ProcessDied { reason: String },
}

/// Launches one pod worker for D5's supervisor.
pub trait PodWorkerLauncher {
    /// The rule that its workers play by. It has no default, so that no
    /// launcher leaves it out.
    fn hand_rule(&self) -> HandRule;

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        plan_path: &Path,
        record_path: &Path,
        timing_path: &Path,
        journal_path: &Path,
        execution: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError>;
}

/// PR4 round A2 finding 4: the exit status of a pod worker that refused its
/// pod, or failed a validation or an I/O step, after writing its typed
/// [`PodWorkerFailure`] beside its journal. None of these is a process death.
pub const POD_WORKER_TYPED_FAILURE_EXIT: i32 = 3;

/// Schema of a pod worker's typed failure report.
pub const POD_WORKER_FAILURE_SCHEMA_V1: &str = "mtg-kernel-cube-pod-worker-failure/v1";

/// How a pod worker failed without dying.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PodWorkerFailureKind {
    /// It refused its pod before play (admission, snapshot or plan checks).
    Refused,
    /// A validation step failed.
    Invalid,
    /// An I/O step failed.
    Io,
}

/// A pod worker's typed failure, written beside its journal (outside every
/// receipt and digest) before it exits [`POD_WORKER_TYPED_FAILURE_EXIT`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PodWorkerFailure {
    pub schema: String,
    pub pod_index: u64,
    pub kind: PodWorkerFailureKind,
    pub message: String,
}

/// Where a pod worker writes its typed failure: `<journal>.failure.json`.
pub fn pod_worker_failure_path(journal_path: &Path) -> PathBuf {
    let mut name = journal_path
        .file_name()
        .map(std::ffi::OsStr::to_os_string)
        .unwrap_or_default();
    name.push(".failure.json");
    journal_path.with_file_name(name)
}

/// Writes a pod worker's typed failure (created new and synced).
pub fn write_pod_worker_failure(
    journal_path: &Path,
    pod_index: u64,
    kind: PodWorkerFailureKind,
    message: &str,
) -> Result<(), PodRunnerError> {
    let failure = PodWorkerFailure {
        schema: POD_WORKER_FAILURE_SCHEMA_V1.to_owned(),
        pod_index,
        kind,
        message: message.to_owned(),
    };
    write_new_bytes(
        &pod_worker_failure_path(journal_path),
        to_canonical_pretty_json(&failure)?.as_bytes(),
    )
}

/// A worker's typed failure report, if it is whole and names its pod (PR4
/// round A3 item 2: the exit status alone makes the failure typed).
fn read_pod_worker_failure(journal_path: &Path, pod_index: u64) -> Option<PodWorkerFailure> {
    let bytes = read_regular_if_present(&pod_worker_failure_path(journal_path))
        .ok()
        .flatten()?;
    let failure: PodWorkerFailure =
        crate::cube_training_driver_v1::strict_from_slice(&bytes).ok()?;
    (failure.schema == POD_WORKER_FAILURE_SCHEMA_V1 && failure.pod_index == pod_index)
        .then_some(failure)
}

/// OS subprocess launcher for D5's supervisor: spawns a child command per pod
/// and monitors its exit status. A child that exits
/// [`POD_WORKER_TYPED_FAILURE_EXIT`] is a typed error, with or without its
/// report (PR4 round A2 finding 4, round A3 item 2); any other non-zero exit is
/// [`SupervisedPodOutcome::ProcessDied`]; a successful exit without the final
/// record is a typed protocol error, not a death.
pub struct CommandPodWorkerLauncher<F>
where
    F: Fn(&Path, &Path, &Path, &Path, u64) -> Command,
{
    build_command: F,
}

impl<F> CommandPodWorkerLauncher<F>
where
    F: Fn(&Path, &Path, &Path, &Path, u64) -> Command,
{
    pub fn new(build_command: F) -> Self {
        CommandPodWorkerLauncher { build_command }
    }
}

impl<F> PodWorkerLauncher for CommandPodWorkerLauncher<F>
where
    F: Fn(&Path, &Path, &Path, &Path, u64) -> Command,
{
    /// No command line selects by-name play.
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        plan_path: &Path,
        record_path: &Path,
        timing_path: &Path,
        journal_path: &Path,
        execution: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let mut cmd =
            (self.build_command)(plan_path, record_path, timing_path, journal_path, execution);
        let status = cmd
            .status()
            .map_err(|error| PodRunnerError::Io(format!("spawn worker failed: {error}")))?;
        // PR4 round A3 item 2: the typed exit is authoritative on its own; its
        // report only adds the kind and message, and a missing or torn report
        // never turns it into a death.
        if status.code() == Some(POD_WORKER_TYPED_FAILURE_EXIT) {
            return Err(match read_pod_worker_failure(journal_path, plan.pod_index) {
                Some(failure) => {
                    let message = format!(
                        "pod {} worker failed ({:?}): {}",
                        plan.pod_index, failure.kind, failure.message
                    );
                    match failure.kind {
                        PodWorkerFailureKind::Io => PodRunnerError::Io(message),
                        PodWorkerFailureKind::Refused | PodWorkerFailureKind::Invalid => {
                            plan_err(message)
                        }
                    }
                }
                None => plan_err(format!(
                    "pod {} worker exited with its typed failure status; its report is unreadable, every file is kept",
                    plan.pod_index
                )),
            });
        }
        if !status.success() {
            return Ok(SupervisedPodOutcome::ProcessDied {
                reason: format!("worker exited with {status}"),
            });
        }
        if !record_path
            .try_exists()
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", record_path.display())))?
        {
            return Err(plan_err(format!(
                "pod {} worker exited successfully without its record",
                plan.pod_index
            )));
        }
        let bytes = read_regular(record_path)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| plan_err(format!("worker record invalid UTF-8: {error}")))?;
        validate_pod_record_json(text).map_err(plan_err)?;
        let parsed = JsonParser::new(text).parse_root().map_err(plan_err)?;
        let OrderedJson::Object(entries) = parsed else {
            return Err(plan_err("worker record is not a JSON object"));
        };
        let pod_status =
            match entries
                .iter()
                .find(|(k, _)| k == "status")
                .and_then(|(_, v)| match v {
                    OrderedJson::Str(s) => Some(s.as_str()),
                    _ => None,
                }) {
                Some("complete") => PodStatus::Complete,
                Some("stopped") => PodStatus::Stopped,
                other => {
                    return Err(plan_err(format!(
                        "unexpected worker record status {other:?}"
                    )))
                }
            };
        let entry = ExecutionRecordEntry {
            pod_index: plan.pod_index,
            sha256: sha256_hex(&bytes),
            status: pod_status,
        };
        if pod_status == PodStatus::Stopped {
            Ok(SupervisedPodOutcome::WatchdogStopped(entry))
        } else {
            Ok(SupervisedPodOutcome::Complete(entry))
        }
    }
}

/// Supervises a plan-set execution pod by pod. If a worker process dies, the
/// supervisor reads its durable progress journal (stored outside `records/`),
/// writes `records/pod-<pod_index>.json` with `status = "stopped"`, its stop
/// report, and the contiguous prefix of durably completed games, writes its
/// timing file, cleans up the journal directory, and closes `execution.json`
/// with `ended = "interrupted"`.
pub fn supervise_plan_set_execution(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    verification: &RuntimeVerification,
    launcher: &dyn PodWorkerLauncher,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    supervise_plan_set_execution_with_options(
        pool,
        set_dir,
        execution,
        seats,
        verification,
        launcher,
        ReadPlanSetOptions::default(),
    )
}

/// Version-aware variant of [`supervise_plan_set_execution`] that preserves
/// `set_options.record_version` on stopped records even when a worker dies
/// before game 0 finishes, and creates `exec-<e>/pilot_path/` when
/// `pilot_sample_denom > 0`.
pub fn supervise_plan_set_execution_with_options(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    verification: &RuntimeVerification,
    launcher: &dyn PodWorkerLauncher,
    set_options: ReadPlanSetOptions,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    supervise_plan_set_execution_with_window(
        pool,
        set_dir,
        execution,
        seats,
        verification,
        launcher,
        set_options,
        None,
    )
}

/// Removes a dying worker's partial output, if present; any other failure is
/// an error, never "absent".
fn remove_partial(path: &Path) -> Result<(), PodRunnerError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(PodRunnerError::Io(format!("{}: {error}", path.display()))),
    }
}

/// Schema of `exec-<e>/interruption.json`: an execution interrupted by a
/// pod whose worker died after its last journaled game, while publishing.
pub const READ_INTERRUPTION_SCHEMA_V1: &str = "mtg-kernel-cube-read-interruption/v1";

/// PR4 round A2 finding 4: why an execution was interrupted after a pod had
/// finished. The pod's record is the worker's own finished record, from its
/// journal; no attempt is invented on a finished game. No free text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadInterruptionRecord {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub set: String,
    pub execution: u64,
    /// `publication_failure`.
    pub kind: String,
    pub pod_index: u64,
    /// The finished pod's games, all journaled.
    pub pod_games: u64,
}

/// The path of an execution's interruption record.
pub fn read_interruption_path(exec_dir: &Path) -> PathBuf {
    exec_dir.join("interruption.json")
}

/// PR4 round A2 findings 4 and 12: a worker's published record is checked
/// against the supervisor's own validated plan (identity, seeds, pins, pilot,
/// caps, paired builds, and its games as a prefix of the plan's, all of them
/// when complete), never only against the worker's report of it.
fn check_read_record_against_plan(
    record_bytes: &[u8],
    plan: &ReadPlanV1,
) -> Result<(), PodRunnerError> {
    let record: Value = crate::cube_training_driver_v1::strict_from_slice(record_bytes)
        .map_err(|error| plan_err(format!("pod {} record: {error}", plan.pod_index)))?;
    let fail = |what: &str| {
        plan_err(format!(
            "pod {} record differs from the supervisor's plan in {what}",
            plan.pod_index
        ))
    };
    fn value<T: Serialize>(field: &T, pod: u64) -> Result<Value, PodRunnerError> {
        serde_json::to_value(field).map_err(|error| plan_err(format!("pod {pod}: {error}")))
    }
    let pod = plan.pod_index;
    let expected = [
        ("use", value(&plan.pod_use, pod)?),
        ("namespace", Value::from(plan.namespace.clone())),
        ("run", Value::from(plan.run.clone())),
        ("pod_index", Value::from(plan.pod_index)),
        ("seeds", value(&plan.seeds, pod)?),
        ("pins", value(&plan.pins, pod)?),
        ("pilot", value(&plan.pilot, pod)?),
        ("caps", value(&plan.caps, pod)?),
        ("paired_builds", value(&plan.paired_builds, pod)?),
    ];
    for (key, want) in &expected {
        if record.get(*key) != Some(want) {
            return Err(fail(key));
        }
    }
    let games = record["games"]
        .as_array()
        .ok_or_else(|| fail("its games"))?;
    if games.len() > plan.games.len()
        || (record["status"] == "complete" && games.len() != plan.games.len())
    {
        return Err(fail("its game count"));
    }
    for (game, planned) in games.iter().zip(&plan.games) {
        let planned = value(planned, pod)?;
        for key in [
            "game",
            "group",
            "role",
            "pairing",
            "decks",
            "chairs",
            "game_seed",
            "episode",
        ] {
            if game.get(key) != planned.get(key) {
                return Err(fail(&format!("game {}'s {key}", planned["game"])));
            }
        }
    }
    Ok(())
}

/// PR4 round A3 item 2: a pod recovered from its journal, checked in memory as
/// it will be published: its record against the supervisor's plan (the normal
/// plan comparison every published record gets) and, when sampling is on, its
/// pilot-path sidecar against that record.
fn check_recovered_read_pod(
    plan: &ReadPlanV1,
    set_options: ReadPlanSetOptions,
    recovered: &FinalizedStoppedPod,
) -> Result<(), PodRunnerError> {
    let record_text = to_canonical_pretty_json(&recovered.record)?;
    check_read_record_against_plan(record_text.as_bytes(), plan)?;
    let denom = set_options.pilot_sample_denom;
    if denom > 0 {
        let sample = recovered.pilot_sample.as_ref().ok_or_else(|| {
            plan_err(format!(
                "recovered pod {} has no pilot-path sample",
                plan.pod_index
            ))
        })?;
        let sidecar = read_pilot_path_sidecar_text(plan, denom, sample)?;
        validate_read_pod_pair_bytes(
            plan.pod_index,
            record_text.as_bytes(),
            sidecar.as_bytes(),
            denom,
        )?;
    }
    Ok(())
}

/// [`supervise_plan_set_execution_with_options`] with an M5 read's Full-mode
/// A2.5 window ([`decide_read_window`]). A pod whose worker completed must
/// have published its record (checked against the supervisor's plan) and,
/// when sampling is on, its sidecar as a pair. A worker's typed failure is
/// returned as that error, with every file kept (PR4 round A2 finding 4). A
/// pod whose worker died is finalized from its journal (M5 ruling 5), and the
/// recovery is planned before any partial output is removed: the stopped
/// record and the sidecar of its finalized prefix are written as a pair, or,
/// when the journal shows the pod finished, its own finished record and an
/// `interruption.json` naming the publication failure. Either way the
/// execution ends `"interrupted"`. The journal folder is removed only after
/// the receipt is published.
#[allow(clippy::too_many_arguments)]
pub fn supervise_plan_set_execution_with_window(
    pool: &CubePool,
    set_dir: &Path,
    execution: u64,
    seats: &dyn SeatFactory,
    verification: &RuntimeVerification,
    launcher: &dyn PodWorkerLauncher,
    set_options: ReadPlanSetOptions,
    window: Option<ReadWindow>,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    refuse_by_name_storage([set_options.record_version.hand_rule(), launcher.hand_rule()])?;
    let preflight =
        preflight_plan_set_execution(set_dir, execution, verification, seats, set_options)?;
    check_window_plan(&preflight, window.as_ref())?;
    let v3 = set_options.record_version.is_v3();
    let exec_dir = set_dir.join(format!("exec-{execution}"));
    let journal_dir = set_dir.join(format!(".supervisor-exec-{execution}"));
    create_exec_dirs(set_dir, &exec_dir, set_options)?;
    if v3 {
        // PR4 round A2 finding 9: the journal folder's entry is durable too.
        crate::cube_training_driver_v1::create_directory_durably(set_dir, &journal_dir)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", journal_dir.display())))?;
    } else {
        fs::create_dir_all(&journal_dir)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", journal_dir.display())))?;
    }

    let mut records = Vec::with_capacity(preflight.plans.len());
    let mut ended = PlanExecutionEnded::Complete;
    let denom = set_options.pilot_sample_denom;

    for (pod_entry, plan_path, plan) in &preflight.plans {
        let record_path = exec_dir
            .join("records")
            .join(format!("pod-{}.json", pod_entry.pod_index));
        let timing_path = exec_dir
            .join("timing")
            .join(format!("pod-{}.jsonl", pod_entry.pod_index));
        let journal_path = journal_dir.join(format!("pod-{}.journal.jsonl", pod_entry.pod_index));

        // A typed worker failure returns here, every file kept.
        let outcome = launcher.run_pod(
            plan,
            plan_path,
            &record_path,
            &timing_path,
            &journal_path,
            execution,
        )?;
        match outcome {
            SupervisedPodOutcome::Complete(entry)
            | SupervisedPodOutcome::WatchdogStopped(entry)
                if denom > 0 =>
            {
                let bytes = read_regular(&record_path)?;
                if sha256_hex(&bytes) != entry.sha256 || entry.pod_index != pod_entry.pod_index {
                    return Err(plan_err(format!(
                        "pod {} record differs from its worker's report",
                        pod_entry.pod_index
                    )));
                }
                check_read_record_against_plan(&bytes, plan)?;
                validate_read_pod_pair(&exec_dir, entry.pod_index, &bytes, denom)?;
                let stopped = entry.status == PodStatus::Stopped;
                if !v3 {
                    let _ = fs::remove_file(&journal_path);
                }
                records.push(entry);
                if stopped {
                    ended = PlanExecutionEnded::WatchdogStop;
                    break;
                }
            }
            SupervisedPodOutcome::Complete(entry) => {
                if !v3 {
                    let _ = fs::remove_file(&journal_path);
                }
                records.push(entry);
            }
            SupervisedPodOutcome::WatchdogStopped(entry) => {
                if !v3 {
                    let _ = fs::remove_file(&journal_path);
                }
                records.push(entry);
                ended = PlanExecutionEnded::WatchdogStop;
                break;
            }
            SupervisedPodOutcome::ProcessDied { .. } => {
                // Validate before removing anything: the recovery is planned
                // from the journal first, so a damaged journal keeps every file.
                let fallback_header = prepare_read_plan_decks(pool, plan, seats)
                    .ok()
                    .map(|(header, _)| header);
                let recovered = finalize_stopped_pod_from_journal(
                    plan,
                    &journal_path,
                    fallback_header,
                    set_options,
                    execution,
                )?;
                // PR4 round A3 item 2: the reconstructed record against the
                // supervisor's own plan, and its pair, in memory, before any
                // evidence is removed; a journal of other games keeps every file.
                check_recovered_read_pod(plan, set_options, &recovered)?;
                // Then the dying worker's partial unfinalized files go.
                remove_partial(&record_path)?;
                remove_partial(&timing_path)?;
                remove_partial(&read_pilot_path_path(&exec_dir, pod_entry.pod_index))?;
                remove_partial(&read_diagnostics_path(&exec_dir, pod_entry.pod_index))?;
                let entry = write_read_pod_outputs(
                    &exec_dir,
                    plan,
                    set_options,
                    ReadPodOutputs {
                        record: &recovered.record,
                        timings: &recovered.timings,
                        pilot_sample: recovered.pilot_sample.as_ref(),
                        diagnostics: &recovered.diagnostics,
                    },
                )?;
                if recovered.finished {
                    let record = ReadInterruptionRecord {
                        schema: READ_INTERRUPTION_SCHEMA_V1.to_owned(),
                        namespace: preflight.manifest.namespace.clone(),
                        run: preflight.manifest.run.clone(),
                        set: preflight.manifest.set.clone(),
                        execution,
                        kind: "publication_failure".to_owned(),
                        pod_index: pod_entry.pod_index,
                        pod_games: recovered.record.games.len() as u64,
                    };
                    write_new_bytes(
                        &read_interruption_path(&exec_dir),
                        to_canonical_pretty_json(&record)?.as_bytes(),
                    )?;
                }
                records.push(entry);
                ended = PlanExecutionEnded::Interrupted;
                break;
            }
        }
    }

    if !v3 {
        let _ = fs::remove_dir_all(&journal_dir);
    }
    let receipt = finish_plan_set_execution(
        &exec_dir,
        &preflight,
        execution,
        records,
        ended,
        set_options,
        window,
    )?;
    if v3 {
        // PR4 round A2 finding 9: the journals stay until the receipt is
        // published; they are then fully reflected in it.
        fs::remove_dir_all(&journal_dir)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", journal_dir.display())))?;
        crate::cube_training_driver_v1::sync_directory(set_dir)
            .map_err(|error| PodRunnerError::Io(format!("{}: {error}", set_dir.display())))?;
    }
    Ok(receipt)
}

/// The M5 acceptance of a plan-set execution (#1161's exact listings and M5
/// ruling 5), on top of [`accept_plan_execution`]: `exec-<e>/` holds exactly
/// its receipt, `records/`, `timing/`, `pilot_path/` when sampling is on, and
/// optionally `diagnostics/` and `tripwire.json`. Every record has its timing
/// and, when sampling is on, its validated sidecar; an orphan or misnamed file
/// in any of these folders is refused, and a missing diagnostics sidecar is
/// not. `tripwire.json` is typed, belongs to this execution, and appears
/// exactly when the execution ended `"interrupted"` with every pod complete.
pub fn accept_m5_plan_execution(
    set_dir: &Path,
    execution: u64,
    set_options: ReadPlanSetOptions,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    refuse_by_name_storage([set_options.record_version.hand_rule()])?;
    let receipt = accept_plan_execution(set_dir, execution)?;
    let exec_dir = set_dir.join(format!("exec-{execution}"));
    let names = |dir: &Path| -> Result<BTreeMap<String, fs::FileType>, PodRunnerError> {
        let mut names = BTreeMap::new();
        for entry in read_dir_if_present(dir)? {
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| plan_err(format!("non-UTF-8 name in {}", dir.display())))?;
            let kind = entry
                .file_type()
                .map_err(|error| PodRunnerError::Io(format!("{}: {error}", dir.display())))?;
            names.insert(name, kind);
        }
        Ok(names)
    };
    let pods: Vec<u64> = receipt
        .records
        .iter()
        .map(|entry| entry.pod_index)
        .collect();
    let denom = set_options.pilot_sample_denom;
    for (name, kind) in names(&exec_dir)? {
        let directory = match name.as_str() {
            "records" | "timing" | "diagnostics" => true,
            "pilot_path" if denom > 0 => true,
            "execution.json" | "tripwire.json" | "interruption.json" => false,
            // PR4 round A3 item 6: the shared publisher's known debris, its
            // staging name for the receipt, beside the complete receipt that
            // `accept_plan_execution` verified above (#1162's rule).
            _ if crate::cube_training_driver_v1::published_stage_target(&name)
                == Some("execution.json") =>
            {
                false
            }
            _ => {
                return Err(plan_err(format!(
                    "exec-{execution}: unexpected entry {name:?}"
                )))
            }
        };
        // PR4 round A4 item A (review item 5): by the entry's own type, a
        // folder is a folder and every other entry a regular file (never a
        // link or a FIFO).
        if (directory && !kind.is_dir()) || (!directory && !kind.is_file()) {
            return Err(plan_err(format!(
                "exec-{execution}: {name:?} has the wrong file type"
            )));
        }
    }
    let exact = |dir: &str, want: BTreeSet<String>, optional: bool| -> Result<(), PodRunnerError> {
        let have = names(&exec_dir.join(dir))?;
        for (name, kind) in &have {
            if !want.contains(name) || !kind.is_file() {
                return Err(plan_err(format!(
                    "exec-{execution}/{dir}: unexpected entry {name:?}"
                )));
            }
        }
        if !optional && have.len() != want.len() {
            return Err(plan_err(format!(
                "exec-{execution}/{dir}: missing entries for the receipt's pods"
            )));
        }
        Ok(())
    };
    exact(
        "timing",
        pods.iter().map(|pod| format!("pod-{pod}.jsonl")).collect(),
        false,
    )?;
    exact(
        "diagnostics",
        pods.iter()
            .map(|pod| format!("pod-{pod:06}.jsonl"))
            .collect(),
        true,
    )?;
    if denom > 0 {
        exact(
            "pilot_path",
            pods.iter()
                .map(|pod| format!("pod-{pod:06}.json"))
                .collect(),
            false,
        )?;
        for entry in &receipt.records {
            let path = exec_dir
                .join("records")
                .join(format!("pod-{}.json", entry.pod_index));
            let bytes = read_regular(&path)?;
            validate_read_pod_pair(&exec_dir, entry.pod_index, &bytes, denom)?;
        }
    }
    // PR4 round A2 finding 7: an interrupted execution names exactly one
    // cause, reconciled with its plans: a process death in its last pod (from
    // that pod's stopped record), a tripwire firing, or a publication failure.
    let manifest_text = read_regular_text(&set_dir.join("manifest.json"))?;
    let manifest = parse_and_validate_manifest_json(&manifest_text)?;
    let read_optional = |path: PathBuf| -> Result<Option<Vec<u8>>, PodRunnerError> {
        read_regular_if_present(&path)
    };
    let tripwire = read_optional(read_tripwire_path(&exec_dir))?;
    let interruption = read_optional(read_interruption_path(&exec_dir))?;
    let last = match receipt.records.last() {
        Some(entry) => {
            let path = exec_dir
                .join("records")
                .join(format!("pod-{}.json", entry.pod_index));
            let bytes = read_regular(&path)?;
            let record: Value = crate::cube_training_driver_v1::strict_from_slice(&bytes)
                .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
            Some((entry.pod_index, record))
        }
        None => None,
    };
    let last_stop_kind = |record: &Value| {
        (record["status"] == "stopped")
            .then(|| {
                record["stop"]["attempts"][0]["stop_kind"]
                    .as_str()
                    .map(str::to_owned)
            })
            .flatten()
    };
    let died = last
        .as_ref()
        .is_some_and(|(_, record)| last_stop_kind(record).as_deref() == Some("process_death"));
    let refuse = |what: &str| plan_err(format!("exec-{execution}: {what}"));
    match receipt.ended {
        PlanExecutionEnded::Interrupted => match (died, tripwire, interruption) {
            (true, None, None) => {}
            (false, Some(bytes), None) => {
                let record: ReadTripwireRecord =
                    crate::cube_training_driver_v1::strict_from_slice(&bytes)
                        .map_err(|error| plan_err(format!("tripwire.json: {error}")))?;
                // The window is decided only after every planned game, so the
                // receipt covers every planned pod, complete, and the firing
                // names its place in the complete planned game sequence.
                let sequence = planned_game_sequence(set_dir, &manifest)?;
                let planned = sequence.len() as u64;
                let pods_in_order: Vec<u64> = manifest
                    .plans
                    .iter()
                    .filter_map(|entry| match entry {
                        ManifestEntry::Pod(pod) => Some(pod.pod_index),
                        ManifestEntry::Unit(_) => None,
                    })
                    .collect();
                let all_complete = receipt
                    .records
                    .iter()
                    .all(|entry| entry.status == PodStatus::Complete);
                let placed = usize::try_from(record.game)
                    .ok()
                    .and_then(|game| sequence.get(game))
                    == Some(&(record.pod_index, record.pod_game));
                if !all_complete
                    || pods != pods_in_order
                    || record.schema != READ_TRIPWIRE_SCHEMA_V1
                    || record.namespace != manifest.namespace
                    || record.run != manifest.run
                    || record.set != manifest.set
                    || record.execution != execution
                    || record.planned_games != planned
                    || record.observed_games != planned
                    || !placed
                    || to_canonical_pretty_json(&record)?.as_bytes() != bytes.as_slice()
                {
                    return Err(refuse(
                        "tripwire.json does not belong to this execution's complete planned games",
                    ));
                }
            }
            (false, None, Some(bytes)) => {
                let record: ReadInterruptionRecord =
                    crate::cube_training_driver_v1::strict_from_slice(&bytes)
                        .map_err(|error| plan_err(format!("interruption.json: {error}")))?;
                let (last_pod, last_record) = last
                    .as_ref()
                    .ok_or_else(|| refuse("interruption.json names no published pod"))?;
                let games = last_record["games"].as_array().map_or(0, Vec::len) as u64;
                let planned_games = planned_pod_games(set_dir, &manifest, *last_pod)?;
                let finished = (last_record["status"] == "complete" && games == planned_games)
                    || (execution == 1
                        && last_stop_kind(last_record).as_deref() == Some(WATCHDOG_STOP_KIND));
                if !finished
                    || record.schema != READ_INTERRUPTION_SCHEMA_V1
                    || record.namespace != manifest.namespace
                    || record.run != manifest.run
                    || record.set != manifest.set
                    || record.execution != execution
                    || record.kind != "publication_failure"
                    || record.pod_index != *last_pod
                    || record.pod_games != games
                    || to_canonical_pretty_json(&record)?.as_bytes() != bytes.as_slice()
                {
                    return Err(refuse(
                        "interruption.json does not name this execution's finished last pod",
                    ));
                }
            }
            _ => {
                return Err(refuse(
                    "an interrupted execution names exactly one cause: a process death in its last pod, its tripwire firing, or a publication failure",
                ))
            }
        },
        PlanExecutionEnded::Complete | PlanExecutionEnded::WatchdogStop => {
            if tripwire.is_some() || interruption.is_some() {
                return Err(refuse(&format!(
                    "it names an interruption although it ended {:?}",
                    receipt.ended
                )));
            }
        }
    }
    Ok(receipt)
}

/// PR4 round A3 item 1: the one classification of an execution of a dose-m5
/// set. Launch (preflight), restart history and reporting all read executions
/// through it, and `read_sets.py`'s `m5_execution_state` is its twin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum M5ExecutionState {
    /// No `executions[e]` in the manifest and no attempt folder.
    Absent,
    /// `executions[e]` in the manifest and no attempt folder.
    Declared,
    /// An attempt folder, `exec-<e>/` or `.supervisor-exec-<e>/`, exists, even
    /// an empty one, and no receipt is published (a publisher staging name
    /// alone is no receipt).
    Started,
    /// A published, accepted receipt that ended `interrupted` by a process
    /// death in its last pod or by a publication failure (`interruption.json`).
    /// For a prep set: a published receipt that ended `interrupted`.
    Interrupted,
    /// A published, accepted receipt that ended `complete` with no watchdog
    /// halt (for a prep set: its complete, accepted receipt).
    Published,
    /// A published, accepted receipt voided by watchdog halts: execution 0
    /// ended `complete` with halts, or the rerun ended `watchdog_stop`.
    VoidByWatchdog { expired_games: Vec<[u64; 2]> },
    /// A published, accepted receipt that ended `interrupted` with its typed
    /// `tripwire.json`.
    VoidByTripwire,
}

/// The state of execution `execution` of the dose-m5 plan set in `set_dir`
/// ([`M5ExecutionState`]). A published receipt is read under the one M5
/// acceptance rule; one it refuses is an error, never a state.
pub fn m5_execution_state(
    set_dir: &Path,
    execution: u64,
) -> Result<M5ExecutionState, PodRunnerError> {
    let manifest = read_set_manifest(set_dir)?;
    m5_execution_state_of(set_dir, &manifest, execution)
}

fn m5_execution_state_of(
    set_dir: &Path,
    manifest: &SetManifest,
    execution: u64,
) -> Result<M5ExecutionState, PodRunnerError> {
    use M5ExecutionState::{
        Absent, Declared, Interrupted, Published, Started, VoidByTripwire, VoidByWatchdog,
    };
    if !execution_attempted(set_dir, execution)? {
        let declared =
            usize::try_from(execution).is_ok_and(|index| index < manifest.executions.len());
        return Ok(if declared { Declared } else { Absent });
    }
    let exec_dir = set_dir.join(format!("exec-{execution}"));
    if !exec_receipt_present(&exec_dir)? {
        return Ok(Started);
    }
    let receipt = accept_m5_plan_execution(set_dir, execution, M5_READ_OPTIONS)?;
    let expired_games = receipt_watchdogs(set_dir, &receipt)?;
    Ok(match receipt.ended {
        PlanExecutionEnded::Interrupted if entry_present(&read_tripwire_path(&exec_dir))? => {
            VoidByTripwire
        }
        PlanExecutionEnded::Interrupted => Interrupted,
        PlanExecutionEnded::WatchdogStop if execution == 0 => {
            return Err(plan_err(
                "only the rerun (execution 1) may end watchdog_stop",
            ))
        }
        // PR4 round A4 item C: the rerun ends at its first expiry, so it holds
        // exactly that one.
        PlanExecutionEnded::WatchdogStop if expired_games.len() != 1 => {
            return Err(plan_err(
                "a watchdog rerun ends at its first expiry: it holds exactly one",
            ))
        }
        PlanExecutionEnded::WatchdogStop => VoidByWatchdog { expired_games },
        PlanExecutionEnded::Complete if expired_games.is_empty() => Published,
        PlanExecutionEnded::Complete if execution == 0 => VoidByWatchdog { expired_games },
        PlanExecutionEnded::Complete => {
            return Err(plan_err(
                "a rerun that meets a watchdog expiry stops at once",
            ))
        }
    })
}

/// Why a dose-m5 read is void (PR4 round A3 item 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum M5VoidCause {
    /// The execution started and never published its receipt.
    Unpublished,
    /// A process death or a publication failure interrupted it.
    Interrupted,
    /// Its Full-mode window fired (A6.7).
    Tripwire,
    /// The rerun expired on a game execution 0 expired on (A6.7 restart).
    Hang,
    /// The rerun expired on another game: a void infrastructure failure.
    InfrastructureFailure,
}

/// A dose-m5 plan set's standing (PR4 round A2 finding 3, round A3 item 1),
/// from [`M5ExecutionState`]: the rule launch, restart history and reporting
/// apply, and `read_sets.py`'s `m5_read_status` is its twin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "standing", rename_all = "snake_case")]
pub enum M5ReadStatus {
    /// `execution` launches next: execution 0 before any attempt, or the rerun
    /// after execution 0's watchdog halts `expired_games` voided it.
    Pending {
        execution: u64,
        expired_games: Vec<[u64; 2]>,
    },
    /// The read stands on this execution.
    Read { execution: u64 },
    /// The read is void.
    Void { execution: u64, cause: M5VoidCause },
}

/// The standing of the dose-m5 plan set in `set_dir`. Execution 0 never ends
/// `watchdog_stop`; a started execution with no receipt, an interrupted one and
/// a firing are void; a complete execution 0 with watchdog halts awaits its
/// rerun while the rerun is absent or only declared, and the rerun stands only
/// if it completes without one. Any attempt of an execution beyond what this
/// allows (execution 1 beside a final execution 0, or any execution 2) is an
/// error, as is a rerun entry that is not execution 0's.
pub fn m5_read_status(set_dir: &Path) -> Result<M5ReadStatus, PodRunnerError> {
    use M5ExecutionState as S;
    let manifest = read_set_manifest(set_dir)?;
    if manifest.kind != ManifestKind::Plans {
        return Err(plan_err("a read standing needs a plan set"));
    }
    if let Some(beyond) = attempt_indices(set_dir, &manifest)?
        .into_iter()
        .find(|&execution| execution > 1)
    {
        return Err(plan_err(format!(
            "dose-m5 execution {beyond} is forbidden (never e >= 2)"
        )));
    }
    let first = m5_execution_state_of(set_dir, &manifest, 0)?;
    let rerun = m5_execution_state_of(set_dir, &manifest, 1)?;
    let alone = |status: M5ReadStatus| {
        if rerun == S::Absent {
            Ok(status)
        } else {
            Err(plan_err(
                "execution 1 exists although no watchdog halt voided a complete execution 0",
            ))
        }
    };
    let void = |execution, cause| M5ReadStatus::Void { execution, cause };
    match first {
        S::Absent | S::Declared => alone(M5ReadStatus::Pending {
            execution: 0,
            expired_games: Vec::new(),
        }),
        S::Started => alone(void(0, M5VoidCause::Unpublished)),
        S::Interrupted => alone(void(0, M5VoidCause::Interrupted)),
        S::VoidByTripwire => alone(void(0, M5VoidCause::Tripwire)),
        S::Published => alone(M5ReadStatus::Read { execution: 0 }),
        S::VoidByWatchdog {
            expired_games: expired0,
        } => {
            if rerun != S::Absent {
                check_rerun_entry(&manifest, &expired0)?;
            }
            Ok(match rerun {
                S::Absent | S::Declared => M5ReadStatus::Pending {
                    execution: 1,
                    expired_games: expired0,
                },
                S::Started => void(1, M5VoidCause::Unpublished),
                S::Interrupted => void(1, M5VoidCause::Interrupted),
                S::VoidByTripwire => void(1, M5VoidCause::Tripwire),
                S::Published => M5ReadStatus::Read { execution: 1 },
                S::VoidByWatchdog {
                    expired_games: expired1,
                } => void(
                    1,
                    if expired1.iter().any(|game| expired0.contains(game)) {
                        M5VoidCause::Hang
                    } else {
                        M5VoidCause::InfrastructureFailure
                    },
                ),
            })
        }
    }
}

/// The rerun's manifest entry: execution 0's binary and platform, listing
/// execution 0's expired games.
fn check_rerun_entry(manifest: &SetManifest, expired0: &[[u64; 2]]) -> Result<(), PodRunnerError> {
    let [first, rerun] = manifest.executions.as_slice() else {
        return Err(plan_err(
            "execution 1 was attempted without its manifest entry",
        ));
    };
    if rerun.binary != first.binary || rerun.platform != first.platform {
        return Err(plan_err(
            "the watchdog rerun uses another binary or platform",
        ));
    }
    if rerun.expired_games != expired0 {
        return Err(plan_err(
            "the rerun's manifest entry does not list execution 0's expired games",
        ));
    }
    Ok(())
}

/// The state of execution `execution` of the dose-m5 prep set in `set_dir`
/// (PR4 round A3 item 1): absent, declared, started (an attempt folder, no
/// receipt), interrupted (its receipt, in the platform-free M5 layout, ended
/// `interrupted`) or published (its complete receipt, accepted whole).
pub fn m5_prep_execution_state(
    set_dir: &Path,
    execution: u64,
) -> Result<M5ExecutionState, PodRunnerError> {
    let manifest = read_set_manifest(set_dir)?;
    m5_prep_execution_state_of(set_dir, &manifest, execution)
}

fn m5_prep_execution_state_of(
    set_dir: &Path,
    manifest: &SetManifest,
    execution: u64,
) -> Result<M5ExecutionState, PodRunnerError> {
    if manifest.kind != ManifestKind::Prep {
        return Err(plan_err("a prep execution state needs a prep set"));
    }
    let entry = usize::try_from(execution)
        .ok()
        .and_then(|index| manifest.executions.get(index));
    if !execution_attempted(set_dir, execution)? {
        return Ok(if entry.is_some() {
            M5ExecutionState::Declared
        } else {
            M5ExecutionState::Absent
        });
    }
    let path = set_dir.join(format!("exec-{execution}/execution.json"));
    if !exec_receipt_present(&set_dir.join(format!("exec-{execution}")))? {
        return Ok(M5ExecutionState::Started);
    }
    let entry = entry.ok_or_else(|| {
        plan_err(format!(
            "prep exec-{execution} has a receipt but no manifest entry"
        ))
    })?;
    let bytes = read_regular(&path)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
    let receipt = parse_and_validate_prep_execution_receipt_json(text)
        .map_err(|error| plan_err(format!("{}: {error}", path.display())))?;
    if receipt.execution != execution
        || receipt.binary != entry.binary
        || !receipt_platform_ok(&receipt.platform, &entry.platform, true)
        || !receipt_layout_ok(text, true)?
        || receipt.plan_set_sha256 != manifest.plan_set_sha256
    {
        return Err(plan_err(format!(
            "prep exec-{execution}: its receipt disagrees with the manifest"
        )));
    }
    match receipt.ended {
        PrepExecutionEnded::Interrupted => Ok(M5ExecutionState::Interrupted),
        PrepExecutionEnded::Complete => {
            validate_one_prep_execution(set_dir, manifest, entry)?.ok_or_else(|| {
                plan_err(format!(
                    "prep exec-{execution}'s complete receipt is not accepted"
                ))
            })?;
            Ok(M5ExecutionState::Published)
        }
    }
}

/// PR4 round A3 item 1: the restart history of the dose-m5 set in `set_dir`
/// by the one classification, by name: `pending`, `complete`, `interrupted`
/// or `infrastructure_failure` (`read_sets.py`'s `m5_history_status` gives the
/// same names; the conformance suite compares them).
pub fn m5_restart_history(set_dir: &Path) -> Result<&'static str, PodRunnerError> {
    let manifest = read_set_manifest(set_dir)?;
    Ok(match m5_history_status(set_dir, &manifest)? {
        D8SetStatus::Pending => "pending",
        D8SetStatus::Complete => "complete",
        D8SetStatus::Interrupted => "interrupted",
        D8SetStatus::InfrastructureFailure => "infrastructure_failure",
    })
}

/// PR4 round A3 item 1: restart history of a dose-m5 set by the one
/// classification. A plan set maps its standing: pending is pending, a read is
/// complete, a rerun that expired on another game is an infrastructure failure,
/// and every other void (unpublished, interrupted, a firing, a hang) is an
/// interruption that a restart set replaces. A prep set is complete when an
/// execution is published, pending while nothing started (and prep-panel,
/// which is never replaced, stays pending), and interrupted otherwise.
fn m5_history_status(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<D8SetStatus, PodRunnerError> {
    if manifest.kind == ManifestKind::Prep {
        // PR4 round A4 item C (review item 4): every attempt is classified, and
        // a published one counts only once all of them reconcile
        // (`accept_prep_execution`: one accepted execution, byte-identical
        // marked outputs across every attempt).
        let (mut started, mut published) = (false, false);
        for execution in attempt_indices(set_dir, manifest)? {
            match m5_prep_execution_state_of(set_dir, manifest, execution)? {
                M5ExecutionState::Published => published = true,
                M5ExecutionState::Absent | M5ExecutionState::Declared => {}
                _ => started = true,
            }
        }
        if published {
            accept_prep_execution(set_dir)?;
            return Ok(D8SetStatus::Complete);
        }
        return Ok(if started && !manifest.is_prep_panel() {
            D8SetStatus::Interrupted
        } else {
            D8SetStatus::Pending
        });
    }
    Ok(match m5_read_status(set_dir)? {
        M5ReadStatus::Pending { .. } => D8SetStatus::Pending,
        M5ReadStatus::Read { .. } => D8SetStatus::Complete,
        M5ReadStatus::Void {
            cause: M5VoidCause::InfrastructureFailure,
            ..
        } => D8SetStatus::InfrastructureFailure,
        M5ReadStatus::Void { .. } => D8SetStatus::Interrupted,
    })
}

/// The complete planned game sequence of a plan set: `(pod_index, game)` for
/// every game of every planned pod, pods in manifest order, games in plan
/// order. Every plan is read back against its manifest digest.
fn planned_game_sequence(
    set_dir: &Path,
    manifest: &SetManifest,
) -> Result<Vec<(u64, u32)>, PodRunnerError> {
    let mut sequence = Vec::new();
    for entry in &manifest.plans {
        let ManifestEntry::Pod(pod) = entry else {
            return Err(plan_err("plan manifest contains non-pod entry"));
        };
        let plan = read_listed_plan(set_dir, pod)?;
        sequence.extend(plan.games.iter().map(|game| (pod.pod_index, game.game)));
    }
    Ok(sequence)
}

/// The planned game count of pod `pod_index` of a plan set.
fn planned_pod_games(
    set_dir: &Path,
    manifest: &SetManifest,
    pod_index: u64,
) -> Result<u64, PodRunnerError> {
    let pod = manifest
        .plans
        .iter()
        .find_map(|entry| match entry {
            ManifestEntry::Pod(pod) if pod.pod_index == pod_index => Some(pod),
            _ => None,
        })
        .ok_or_else(|| plan_err(format!("pod {pod_index} is not in the manifest")))?;
    Ok(read_listed_plan(set_dir, pod)?.games.len() as u64)
}

/// A manifest-listed plan, read and checked against its digest.
fn read_listed_plan(set_dir: &Path, pod: &ManifestPodEntry) -> Result<ReadPlanV1, PodRunnerError> {
    let path = set_dir.join(&pod.file);
    let bytes = read_regular(&path)?;
    if sha256_hex(&bytes) != pod.sha256 {
        return Err(plan_err(format!("{} differs from its manifest", pod.file)));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|error| plan_err(format!("{}: invalid UTF-8: {error}", pod.file)))?;
    parse_and_validate_read_plan_json(text)
}

/// Validates a plan-set execution directory `exec-<execution>/` under all six
/// acceptance checks of `READ-PLAN-v1` section 7.
pub fn accept_plan_execution(
    set_dir: &Path,
    execution: u64,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    if execution > 1 {
        return Err(plan_err("plan execution must be 0 or 1"));
    }
    let manifest_text = read_regular_text(&set_dir.join("manifest.json"))?;
    let manifest = parse_and_validate_manifest_json(&manifest_text)?;
    if manifest.kind != ManifestKind::Plans {
        return Err(plan_err(
            "accept_plan_execution requires manifest kind=\"plans\"",
        ));
    }
    let exec_entry = manifest
        .executions
        .get(execution as usize)
        .ok_or_else(|| plan_err(format!("manifest lacks execution {execution}")))?;

    let exec_dir = set_dir.join(format!("exec-{execution}"));
    let receipt_path = exec_dir.join("execution.json");
    // PR4 round B4 (Neon advisory): the slot by its own metadata before any
    // probe through it, also when called directly (read_sets.py's
    // _plan_receipt).
    if !exec_receipt_present(&exec_dir)? {
        return Err(plan_err(format!("exec-{execution} has no execution.json")));
    }
    let receipt_text = read_regular_text(&receipt_path)?;
    let receipt = parse_and_validate_plan_execution_receipt_json(&receipt_text)?;
    let m5 = m5_namespace(&manifest.namespace);

    if receipt.execution != exec_entry.execution
        || receipt.binary != exec_entry.binary
        || !receipt_platform_ok(&receipt.platform, &exec_entry.platform, m5)
        || !receipt_layout_ok(&receipt_text, m5)?
        || receipt.plan_set_sha256 != manifest.plan_set_sha256
    {
        return Err(plan_err(format!(
            "exec-{execution}: execution.json metadata disagrees with manifest"
        )));
    }

    let manifest_pods: BTreeSet<u64> = manifest
        .plans
        .iter()
        .filter_map(|e| match e {
            ManifestEntry::Pod(p) => Some(p.pod_index),
            ManifestEntry::Unit(_) => None,
        })
        .collect();

    let records_dir = exec_dir.join("records");
    let mut seen_pods = BTreeSet::new();
    let mut expected_files = BTreeSet::new();

    for rec in &receipt.records {
        if !manifest_pods.contains(&rec.pod_index) {
            return Err(plan_err(format!(
                "exec-{execution}: pod {} not in manifest",
                rec.pod_index
            )));
        }
        if !seen_pods.insert(rec.pod_index) {
            return Err(plan_err(format!(
                "exec-{execution}: duplicate pod {} in receipt",
                rec.pod_index
            )));
        }
        if receipt.ended == PlanExecutionEnded::Complete && rec.status != PodStatus::Complete {
            return Err(plan_err(format!(
                "exec-{execution}: ended=\"complete\" but pod {} has status {:?}",
                rec.pod_index, rec.status
            )));
        }
        let file_name = format!("pod-{}.json", rec.pod_index);
        expected_files.insert(file_name.clone());
        let file_path = records_dir.join(&file_name);
        let bytes = read_regular(&file_path)?;
        let digest = sha256_hex(&bytes);
        if digest != rec.sha256 {
            return Err(plan_err(format!(
                "exec-{execution}: {file_name} sha256 {digest} differs from receipt {}",
                rec.sha256
            )));
        }
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| plan_err(format!("{file_name}: invalid UTF-8: {error}")))?;
        validate_pod_record_json(text).map_err(plan_err)?;
        let parsed = JsonParser::new(text).parse_root().map_err(plan_err)?;
        let OrderedJson::Object(top) = parsed else {
            return Err(plan_err(format!("{file_name}: not an object")));
        };
        let actual_status = match top
            .iter()
            .find(|(k, _)| k == "status")
            .and_then(|(_, v)| match v {
                OrderedJson::Str(s) => Some(s.as_str()),
                _ => None,
            }) {
            Some("complete") => PodStatus::Complete,
            Some("stopped") => PodStatus::Stopped,
            other => return Err(plan_err(format!("{file_name}: invalid status {other:?}"))),
        };
        if actual_status != rec.status {
            return Err(plan_err(format!(
                "exec-{execution}: {file_name} status {actual_status:?} differs from receipt {:?}",
                rec.status
            )));
        }
    }

    if receipt.ended == PlanExecutionEnded::Complete && seen_pods != manifest_pods {
        return Err(plan_err(format!(
            "exec-{execution}: ended=\"complete\" does not cover every manifest pod"
        )));
    }

    let mut actual_files = BTreeSet::new();
    for entry in read_dir_if_present(&records_dir)? {
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| plan_err("non-UTF-8 file name in records/"))?;
        actual_files.insert(name);
    }
    if actual_files != expected_files {
        return Err(plan_err(format!(
            "exec-{execution}: records/ files {actual_files:?} differ from receipt files {expected_files:?}"
        )));
    }

    Ok(receipt)
}

#[cfg(all(test, feature = "eternal-fixtures"))]
mod hand_rule_tests;
#[cfg(test)]
mod m5_a2_api_tests;
#[cfg(test)]
mod m5_a3_api_tests;
#[cfg(test)]
mod m5_a3_tests;
#[cfg(test)]
mod m5_tests;
#[cfg(test)]
mod tests;
