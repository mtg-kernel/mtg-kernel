//! The `dose-m5` read stages (D11.5, D11.8; M5 rulings, 2026-12-08 02:11Z
//! items 1, 4, 5 and 6): `m5-prep|m5-read ROOT dose-m5/v<n>/<set>
//! M5-INPUTS.json --execution E --threads N`.
//!
//! - **Admission** is M5's own (build record role `training_launcher`, D15
//!   pins, P1's pin, config and certified export, the Gate 2 census). The
//!   inputs add `read_declaration` (the countersigned A6 file the set
//!   manifests name) and, when the plans pin them, `read_pool` and
//!   `read_constants`.
//! - **Binding:** each set needs its `m5_read_set` entry, written before its
//!   execution 0, equal to the set manifest (plan_set_sha256, units, reserved,
//!   replaces, retired, panel digest) and binding Full mode on the census.
//!   `dose-m5/v<n>` belongs to lineage `n`; a restart lineage's sets need its
//!   signed restart entry.
//! - **Marks and comparator (rulings 4 and 6):** `prep-dose-<k>` and `dose-<k>`
//!   read the lineage's ordinal `k` of its pinned Q8 map. Its `current` builder
//!   is the lineage's published checkpoint at that mark and its `initial`
//!   builder is the lineage's own B1 checkpoint 0, both loaded from the
//!   lineage store and checked against the plans' pins, so the comparator is
//!   structural.
//! - **Execution:** prep sets draft and build without play. Plan sets run under
//!   the lib's supervisor; each pod worker is this launcher
//!   (`--m5-read-worker`), playing P1 in supervised D9 attempt workers, v3
//!   records with sample denominator 16. A crashed pod is finalized from its
//!   journal with its prefix's sidecar (ruling 5), and the read's Full-mode
//!   A2.5 window is decided after the execution's games end (item 4).
//! - The plan step creates only the set's lock (`ROOT/read-dose-m5-v<n>-<set>.lock`).
//!   Reads never take a training lineage's lock: they run while it trains.

use super::{
    admit, external, gate_export, lineage_plan, p1_export, refuse_host_bytes, refuse_host_text,
    unique, Admitted, M5Inputs, M5Pilots, SharedPins,
};
use crate::{strict_json, Args, Mode, ResultBox};
use mtg_kernel::cube_pod_runner_v1::{
    BuilderKind, BuilderPin, PilotInfo, PilotKind, PodPins, PodRunnerError,
};
use mtg_kernel::cube_read_plan_v1::{
    accept_m5_plan_execution, accept_prep_execution, assemble_dose_panel, execute_read_plan_v1,
    m5_prep_execution_state, m5_read_status, parse_and_validate_manifest_json,
    parse_and_validate_prep_request_json, parse_and_validate_read_plan_json,
    publish_receipt_atomically, run_prep_set_execution_with_ended_claim, sha256_hex,
    supervise_plan_set_execution_with_window, verified_m5_panel, write_pod_worker_failure,
    write_read_pod_outputs, CheckpointSeatFactory, CommandPodWorkerLauncher, DealSources, DeckRow,
    M5BindingContext, M5ExecutionState, M5ReadStatus, ManifestEntry, ManifestKind, MarkKind,
    PanelDealer, PlanMark, PodProgressJournal, PodWorkerFailureKind, ReadPlanRunOptions,
    ReadPlanSetOptions, ReadPlanV1, ReadPodOutputs, RuntimePins, RuntimeVerification, SetManifest,
    M5_READ_OPTIONS, POD_WORKER_TYPED_FAILURE_EXIT,
};
use mtg_kernel::cube_training_driver_v1::{
    m5_panel_digest, m5_run_id, CensusBaselinePin, CensusEvidence, DoseMark, M5Phase, M5Sizing,
    PilotPin, PilotProvider, ReadWindow, TrainingDriverError, TripwireMode,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const NAMESPACE: &str = "dose-m5";
pub(crate) const WORKER_FLAG: &str = "--m5-read-worker";

/// M5 reads (D11.7 item 3): v3 records and sample denominator 16, the lib's
/// one M5 rule.
pub(crate) const OPTIONS: ReadPlanSetOptions = M5_READ_OPTIONS;

/// `dose-m5/v<n>/<set>`: lineage `n`, run `v<n>` and the set.
pub(crate) fn parse_set(set: &str) -> Option<(u64, String, String)> {
    let mut parts = set.split('/');
    let (namespace, run, name) = (parts.next()?, parts.next()?, parts.next()?);
    if parts.next().is_some() || namespace != NAMESPACE || name.is_empty() {
        return None;
    }
    let lineage = super::calibrate::calibration_run_number(run)?;
    Some((lineage, run.to_owned(), name.to_owned()))
}

/// The dose ordinal a set reads: `prep-dose-<k>` or `dose-<k>`, with or
/// without `-restart-<j>`. None for `prep-panel`.
pub(crate) fn set_ordinal(name: &str) -> Option<u64> {
    let base = name.split_once("-restart-").map_or(name, |(base, _)| base);
    let digits = base
        .strip_prefix("prep-dose-")
        .or_else(|| base.strip_prefix("dose-"))?;
    if digits == "0" {
        return Some(0);
    }
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// The lineage's checkpoint-0 file: B1's own initial checkpoint.
pub(crate) fn lineage_initial_checkpoint(root: &Path, lineage: u64) -> PathBuf {
    root.join(m5_run_id(M5Phase::B1, lineage))
        .join("initial/checkpoint.json")
}

/// A mark's published checkpoint: checkpoint `u` of the phase's run directory
/// is `updates/update-{u-1}/checkpoint.json`.
pub(crate) fn mark_checkpoint(root: &Path, lineage: u64, mark: &DoseMark) -> PathBuf {
    root.join(m5_run_id(mark.phase, lineage))
        .join("updates")
        .join(format!("update-{:04}", mark.update - 1))
}

fn store_io(path: &Path) -> impl Fn(std::io::Error) -> TrainingDriverError + '_ {
    move |error| TrainingDriverError::Io(format!("{}: {error}", path.display()))
}

/// PR4 round A2 finding 1: a K2-phase read plays the gate pilot, whose
/// admission (PR5's K2 pause and pilot switch) is not in this launcher, so it
/// is refused, typed; a P1 plan never runs under a K2 label.
#[derive(Debug)]
pub(crate) struct K2ReadRefused(String);

impl std::fmt::Display for K2ReadRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} is a K2-phase read: it plays the gate pilot, which M5-MANIFEST.md has not admitted (Gate 5's signed gate entry), so it is refused until then",
            self.0
        )
    }
}

impl std::error::Error for K2ReadRefused {}

/// The set's lock, directly under ROOT.
fn take_lock(root: &Path, run: &str, set: &str) -> ResultBox<fs::File> {
    let path = root.join(format!("read-{NAMESPACE}-{run}-{set}.lock"));
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(store_io(&path))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err(format!("another launch of {NAMESPACE}/{run}/{set} is running").into())
        }
        Err(fs::TryLockError::Error(error)) => Err(store_io(&path)(error).into()),
    }
}

/// Everything a read stage decides read-only.
pub(crate) struct ReadContext {
    pub set_dir: PathBuf,
    pub manifest: SetManifest,
    /// The digest of the manifest bytes this context checked (round A2
    /// finding 12: a worker plays only the supervisor's snapshot).
    pub manifest_sha256: String,
    pub seats: CheckpointSeatFactory,
    pub verification: RuntimeVerification,
    pub evidence: CensusEvidence,
    pub planned_games: u64,
    /// The certified export the read plays: P1's, or the gate's for K2 marks.
    pub bound: crate::d9::D9Binding,
    pub pin: mtg_kernel::cube_training_driver_v1::PilotPin,
    pub config: mtg_kernel::cube_pilot_adapter_v1::D9PilotConfig,
}

/// A pinned read input: read once, host-scanned, digest-checked.
fn read_input(
    admitted: &Admitted,
    file: Option<&crate::Pinned>,
    what: &str,
) -> ResultBox<Option<(Vec<u8>, String)>> {
    let Some(file) = file else {
        return Ok(None);
    };
    let bytes = file.read().map_err(|error| external(what, error))?;
    refuse_host_bytes(what, &bytes, &admitted.machine_host)
        .map_err(|error| external(what, error))?;
    Ok(Some((bytes, file.sha256.clone())))
}

/// PR4 round A4 item B: the dealer documents a dose-m5 panel is assembled
/// from (the inputs' `read_pool` and `read_constants`, strict JSON, at their
/// pinned digests) and the card ids its dealt cards must be in: the admitted
/// card index's, to which the cube table is bound with a row for each.
pub(super) struct DealerInputs {
    pool: Value,
    pool_sha256: String,
    constants: Value,
    constants_sha256: String,
    index_ids: std::collections::BTreeSet<i128>,
}

impl DealerInputs {
    /// `step` names what needs them, for the input refusal when one is absent.
    pub(super) fn load(inputs: &M5Inputs, admitted: &Admitted, step: &str) -> ResultBox<Self> {
        let document =
            |file: Option<&crate::Pinned>, what: &str, key: &str| -> ResultBox<(Value, String)> {
                let (bytes, sha256) = read_input(admitted, file, what)?.ok_or_else(|| {
                    external(what, format!("{step} needs {key} in the inputs").into())
                })?;
                let value = strict_json::<Value>(&bytes).map_err(|error| external(what, error))?;
                Ok((value, sha256))
            };
        let (pool, pool_sha256) =
            document(inputs.read_pool.as_ref(), "the read pool", "read_pool")?;
        let (constants, constants_sha256) = document(
            inputs.read_constants.as_ref(),
            "the read constants",
            "read_constants",
        )?;
        let index_ids = admitted
            .tables
            .table
            .index()
            .ids()
            .iter()
            .map(|id| i128::from(*id))
            .collect();
        Ok(Self {
            pool,
            pool_sha256,
            constants,
            constants_sha256,
            index_ids,
        })
    }

    pub(super) fn dealer(&self) -> PanelDealer<'_> {
        PanelDealer {
            pool: &self.pool,
            pool_sha256: &self.pool_sha256,
            constants: &self.constants,
            constants_sha256: &self.constants_sha256,
            sources: DealSources {
                card_index: Some(&self.index_ids),
                cube_table: Some(&self.index_ids),
            },
        }
    }
}

/// PR4 round A4 item B: Gate 4's pin, derived once where prep-panel's
/// execution is accepted. The panel that execution assembles, with this
/// stage's runtime pins and the dealer's documents, is published at
/// `dose-m5/v<n>/panel/panel.json` (staged, then linked under its name), and
/// its digest is the pin the lead's m5_panel entry takes. A panel already
/// there must be the same bytes (the same evidence again); it is never
/// replaced.
pub(crate) fn publish_panel(
    root: &Path,
    run: &str,
    runtime: &RuntimePins,
    dealer: &PanelDealer<'_>,
) -> ResultBox<Value> {
    let run_dir = root.join(NAMESPACE).join(run);
    let pins = PodPins {
        binary: Some(runtime.binary.clone()),
        cube_list: Some(runtime.cube_list.clone()),
        fence_record: Some(runtime.fence_record.clone()),
        card_index: Some(runtime.card_index.clone()),
        cube_table: Some(runtime.cube_table.clone()),
    };
    let (_, text) = assemble_dose_panel(&run_dir, &pins, dealer)?;
    let digest = sha256_hex(text.as_bytes());
    let dir = run_dir.join("panel");
    let path = dir.join("panel.json");
    match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_file()
                || crate::read_regular(&path).map_err(store_io(&path))? != text.as_bytes()
            {
                return Err(format!(
                    "{} already holds another panel: Gate 4's pin is derived once",
                    path.display()
                )
                .into());
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            mtg_kernel::cube_training_driver_v1::create_store_directory_durably(root, &dir)?;
            publish_receipt_atomically(&path, text.as_bytes())?;
        }
        Err(error) => return Err(format!("{}: {error}", path.display()).into()),
    }
    Ok(json!({"path": format!("{NAMESPACE}/{run}/panel/panel.json"), "sha256": digest}))
}

/// The published checkpoint at a mark, checked against its update's commit.
fn published_checkpoint(directory: &Path) -> ResultBox<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Commit {
        files: std::collections::BTreeMap<String, String>,
    }
    let commit_path = directory.join("commit.json");
    // Round B2 (Neon advisory 1): store files by their own metadata first.
    let commit: Commit =
        strict_json(&crate::read_regular(&commit_path).map_err(store_io(&commit_path))?)?;
    let path = directory.join("checkpoint.json");
    let digest = sha256_hex(&crate::read_regular(&path).map_err(store_io(&path))?);
    if commit.files.get("checkpoint.json") != Some(&digest) {
        return Err(format!("{} differs from its commit", path.display()).into());
    }
    Ok(path)
}

/// Reads, checks and binds the set (refusals only; nothing is written).
#[allow(clippy::too_many_arguments)]
pub(crate) fn read_context(
    root: &Path,
    inputs: &M5Inputs,
    admitted: &Admitted,
    mode: Mode,
    lineage: u64,
    run: &str,
    set: &str,
    threads: usize,
) -> ResultBox<ReadContext> {
    refuse_host_text(admitted, &[admitted.machine_host.as_str()])?;
    let shared = SharedPins::read(inputs, admitted)?;
    // D11.5 item 4: a restart lineage's sets need its signed restart entry,
    // and its Q8 record gives the ordinal map (rulings 4 and 6).
    let (sizing, initial_state, _) = lineage_plan(admitted, lineage)?;
    let set_dir = root.join(NAMESPACE).join(run).join(set);
    let manifest_path = set_dir.join("manifest.json");
    // Round A4 item A: a regular file by its own metadata before it is opened.
    if !fs::symlink_metadata(&manifest_path)
        .map_err(store_io(&manifest_path))?
        .is_file()
    {
        return Err(format!("{} is not a regular file", manifest_path.display()).into());
    }
    let manifest_bytes = crate::read_regular(&manifest_path).map_err(store_io(&manifest_path))?;
    let manifest_sha256 = sha256_hex(&manifest_bytes);
    refuse_host_bytes("the set manifest", &manifest_bytes, &admitted.machine_host)?;
    let manifest = parse_and_validate_manifest_json(std::str::from_utf8(&manifest_bytes)?)?;
    let want_kind = if mode == Mode::Prep {
        ManifestKind::Prep
    } else {
        ManifestKind::Plans
    };
    if manifest.namespace != NAMESPACE
        || manifest.run != run
        || manifest.set != set
        || manifest.family != "dose"
        || manifest.kind != want_kind
    {
        return Err(
            format!("{NAMESPACE}/{run}/{set}'s manifest disagrees with its path or stage").into(),
        );
    }
    // Round A3 item 3: the binding rules, as the one pure function the
    // conformance suite runs against read_sets.py.
    let (mark, pinned_panel, role) = check_read_set_binding(
        &admitted.entries,
        &sizing,
        lineage,
        run,
        set,
        mode,
        &manifest,
        &shared.baseline,
    )?;
    // PR5: the bound pilot's admitted pin and config (P1's, or the gate's,
    // whose inputs are read only for gate work).
    let (pin, config) = match role {
        ReadPilot::P1 => (shared.pin.clone(), shared.pilot_config.clone()),
        ReadPilot::Gate => {
            let gate = shared.gate()?;
            (gate.pin.clone(), gate.config.clone())
        }
    };
    // Round A3 item 4 with round A4 item B: the pin stands only on the panel
    // its accepted prep-panel execution assembles, rebuilt and compared whole.
    // Round B2 (Neon advisory): its proof travels in the binding, which the
    // library requires for a dose-m5 set with a panel.
    let verified_panel = match &pinned_panel {
        Some(pinned) => {
            let dealer = DealerInputs::load(inputs, admitted, "a read of a pinned panel")?;
            Some(verified_m5_panel(
                &root.join(NAMESPACE).join(run),
                pinned,
                &dealer.dealer(),
            )?)
        }
        None => None,
    };
    let declaration = read_input(
        admitted,
        inputs.read_declaration.as_ref(),
        "the read declaration",
    )?
    .ok_or_else(|| {
        external(
            "the read declaration",
            "a read stage needs read_declaration".into(),
        )
    })?;
    let pool = read_input(admitted, inputs.read_pool.as_ref(), "the read pool")?;
    let constants = read_input(
        admitted,
        inputs.read_constants.as_ref(),
        "the read constants",
    )?;
    let pilot_info = PilotInfo {
        kind: PilotKind::Checkpoint,
        pin: Some(pin.checkpoint_sha256.clone()),
        decoding: pin.decoding.clone(),
    };
    // Rulings 4 and 6, and the same-lineage comparator.
    let mut seats = CheckpointSeatFactory::default();
    let mut planned_games = 0u64;
    let dose = match mark {
        None => None,
        Some(mark) => {
            let current_dir = mark_checkpoint(root, lineage, &mark);
            let current_path = published_checkpoint(&current_dir)?;
            let initial_path = lineage_initial_checkpoint(root, lineage);
            let current = super::super::stored_state_sha256(&current_path)?;
            Some((mark, current, current_path, initial_path))
        }
    };
    let comparator = dose
        .as_ref()
        .map(|(_, current, _, _)| (current.as_str(), initial_state.as_str()));
    let pins_ok = |row: &DeckRow, pin: Option<&BuilderPin>, kind: BuilderKind| {
        builder_pin_ok(row, kind, pin, comparator)
    };
    for entry in &manifest.plans {
        let (file, sha) = match entry {
            ManifestEntry::Pod(pod) => (&pod.file, &pod.sha256),
            ManifestEntry::Unit(unit) => (&unit.file, &unit.sha256),
        };
        let path = set_dir.join(file);
        let bytes = crate::read_regular(&path).map_err(store_io(&path))?;
        if sha256_hex(&bytes) != *sha {
            return Err(format!("{} differs from the set manifest", path.display()).into());
        }
        // Refinement 4: the bytes the set hashes never name this machine.
        refuse_host_bytes(file, &bytes, &admitted.machine_host)?;
        let text = std::str::from_utf8(&bytes)?;
        if mode == Mode::Read {
            let plan = parse_and_validate_read_plan_json(text)?;
            let Some((mark, _, _, _)) = &dose else {
                return Err("a dose plan set reads a mark".into());
            };
            if !plan_identity_ok(&plan.pilot, plan.mark.as_ref(), &pin, Some(mark))
                || plan.pilot != pilot_info
                || !plan
                    .decks
                    .iter()
                    .all(|deck| pins_ok(&deck.row, deck.builder.pin.as_ref(), deck.builder.kind))
            {
                return Err(format!(
                    "{}: its mark, pilot or builders differ from lineage {lineage}'s map, its bound pilot and its own checkpoints",
                    path.display()
                )
                .into());
            }
            planned_games += plan.games.len() as u64;
        } else {
            let request = parse_and_validate_prep_request_json(text)?;
            if !request
                .builds
                .iter()
                .all(|build| pins_ok(&build.row, build.builder.pin.as_ref(), build.builder.kind))
            {
                return Err(format!(
                    "{}: its builders differ from lineage {lineage}'s own checkpoints",
                    path.display()
                )
                .into());
            }
        }
    }
    if let Some((_, current, current_path, initial_path)) = &dose {
        let table = &admitted.tables.table;
        seats.load(current_path, current, table, threads)?;
        if current != &initial_state {
            seats.load(initial_path, &initial_state, table, threads)?;
        }
    }
    let bound = match role {
        ReadPilot::P1 => p1_export(inputs, admitted, config.clone())?.ok_or_else(|| {
            external(
                "P1's certified export",
                "a read plays P1 only through it, and inputs give no pilot_export".into(),
            )
        })?,
        ReadPilot::Gate => gate_export(inputs, admitted, config.clone())?.ok_or_else(|| {
            external(
                "the gate's certified export",
                "a K2-phase read plays the gate only through it, and inputs give no pilots.gate.export"
                    .into(),
            )
        })?,
    };
    let verification = RuntimeVerification {
        pins: RuntimePins {
            binary: admitted.launcher_sha256.clone(),
            cube_list: inputs.cube_list.sha256.clone(),
            fence_record: inputs.fence.sha256.clone(),
            card_index: inputs.card_index_sha256.clone(),
            cube_table: inputs.cube_table.sha256.clone(),
            pool_sha256: pool.map(|(_, sha)| sha),
            constants_sha256: constants.map(|(_, sha)| sha),
        },
        platform: format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS),
        host: admitted.machine_host.clone(),
        declaration_bytes: declaration.0,
        pinned_panel_sha256: pinned_panel,
        shakedown_manifest: None,
        // Round A2 finding 5: the context of exactly this set, after its
        // binding and (lineage_plan above) a restart lineage's signed entry.
        m5_binding: Some(M5BindingContext {
            run: run.to_owned(),
            set: set.to_owned(),
            plan_set_sha256: manifest.plan_set_sha256.clone(),
            restart_authorized: lineage >= 2,
            verified_panel,
        }),
    };
    Ok(ReadContext {
        set_dir,
        manifest,
        manifest_sha256,
        seats,
        verification,
        evidence: shared.evidence.clone(),
        planned_games,
        bound,
        pin,
        config,
    })
}

/// PR5 round 2 (finding 5): a dose plan's identity against its admitted
/// binding, for every plan whatever the others say: it plays the bound role's
/// pilot (its checkpoint and decoding), and its mark is the set's Q8 mark
/// (kind dose, label and ordinal); a set without a mark (prep-panel) has plans
/// of no mark. `read_sets.py`'s `m5_plan_identity_ok` is its twin, and both
/// give `m5_plan_identity_cases.json` the same verdicts.
pub(crate) fn plan_identity_ok(
    plan_pilot: &PilotInfo,
    plan_mark: Option<&PlanMark>,
    pin: &PilotPin,
    mark: Option<&DoseMark>,
) -> bool {
    let pilot = PilotInfo {
        kind: PilotKind::Checkpoint,
        pin: Some(pin.checkpoint_sha256.clone()),
        decoding: pin.decoding.clone(),
    };
    let mark_ok = match (mark, plan_mark) {
        (Some(mark), Some(plan)) => {
            plan.kind == MarkKind::Dose
                && plan.label == mark.label()
                && u64::from(plan.ordinal) == mark.ordinal
        }
        (None, None) => true,
        _ => false,
    };
    mark_ok && *plan_pilot == pilot
}

/// PR5: the pilot a dose-m5 set plays, by its mark (D11:95): K2's marks play
/// the gate (Gate 5), every other set P1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadPilot {
    P1,
    Gate,
}

/// Round A3 item 3: a dose-m5 read set's binding as a pure function of the
/// admitted entries, its lineage's sizing and the admitted census: the rules
/// [`read_context`] applies, which the conformance suite runs against
/// `read_sets.py`'s `verify_m5_read_binding`. The set's mark decides its pilot
/// (round A2 finding 1; PR5: B1 and K1 marks and prep-panel play P1, K2's marks
/// the gate, refused with [`K2ReadRefused`] until Gate 5's signed gate entry
/// exists); its one `m5_read_set` entry, written before its execution 0, equals
/// its manifest and binds Full mode on the census and that pilot's seven-field
/// pin and config digest, as its `m5_pilot` entry records them (item 5); and a
/// set that reads the panel names its run's one `m5_panel` pin (part B with
/// round A2 finding 6). Returns the mark, that pin and the pilot.
#[allow(clippy::too_many_arguments)]
pub(crate) fn check_read_set_binding(
    entries: &[Value],
    sizing: &M5Sizing,
    lineage: u64,
    run: &str,
    set: &str,
    mode: Mode,
    manifest: &SetManifest,
    baseline: &CensusBaselinePin,
) -> ResultBox<(Option<DoseMark>, Option<String>, ReadPilot)> {
    // PR5 round 3 (item 3): Gate 3 holds for every read, a gate read included:
    // exactly one P1 entry, as every M5 launch requires.
    super::p1_entry(entries)?;
    let mark = match set_ordinal(set) {
        None if set == "prep-panel" && mode == Mode::Prep => None,
        None => return Err(format!("{set} is not a dose-m5 set").into()),
        Some(ordinal) => Some(
            sizing
                .dose_ordinals()
                .into_iter()
                .find(|mark| mark.ordinal == ordinal)
                .ok_or_else(|| format!("lineage {lineage} has no dose ordinal {ordinal}"))?,
        ),
    };
    let role = if mark.as_ref().is_some_and(|mark| mark.phase == M5Phase::K2) {
        ReadPilot::Gate
    } else {
        ReadPilot::P1
    };
    let role_name = match role {
        ReadPilot::P1 => "p1",
        ReadPilot::Gate => "gate",
    };
    let pilot_entry = match unique(entries, "m5_pilot", |e| e["role"] == role_name)? {
        Some(entry) => entry,
        None if role == ReadPilot::Gate => {
            return Err(K2ReadRefused(format!("{NAMESPACE}/{run}/{set}")).into());
        }
        None => {
            return Err(external(
                "M5-MANIFEST.md",
                "it has no certified P1 pin (Gate 3)".into(),
            ))
        }
    };
    let pin: PilotPin = serde_json::from_value(pilot_entry["pin"].clone())?;
    let config_sha256 = pilot_entry["config_sha256"]
        .as_str()
        .ok_or("an m5_pilot entry without its config digest")?;
    let entry = unique(entries, "m5_read_set", |e| {
        e["namespace"] == NAMESPACE && e["run"] == run && e["set"] == set
    })?
    .ok_or_else(|| {
        external(
            "M5-MANIFEST.md",
            format!("it has no m5_read_set entry for {NAMESPACE}/{run}/{set}").into(),
        )
    })?;
    let full = TripwireMode::Full {
        baseline: baseline.clone(),
    };
    let bound = entry["plan_set_sha256"] == manifest.plan_set_sha256.as_str()
        && entry["units"] == json!(manifest.units)
        && Some(&entry["reserved"]) == manifest.reserved.map(|r| json!(r)).as_ref()
        && entry["replaces"] == json!(manifest.replaces)
        && entry["retired"] == json!(manifest.retired)
        && entry["panel_sha256"] == json!(manifest.panel_sha256)
        && entry["tripwire"] == serde_json::to_value(&full)?
        && entry["pilot"] == serde_json::to_value(&pin)?
        && entry["config_sha256"] == config_sha256;
    if !bound {
        return Err(external(
            "M5-MANIFEST.md",
            format!(
                "the m5_read_set entry for {NAMESPACE}/{run}/{set} differs from the set manifest, the Gate 2 census or {}'s pin and config",
                match role {
                    ReadPilot::P1 => "P1",
                    ReadPilot::Gate => "the gate",
                }
            )
            .into(),
        ));
    }
    let pinned_panel = match &manifest.panel_sha256 {
        None => None,
        Some(digest) => {
            let pinned = m5_panel_digest(entries, run).ok_or_else(|| {
                external(
                    "M5-MANIFEST.md",
                    format!("it has no m5_panel entry pinning {NAMESPACE}/{run}'s panel").into(),
                )
            })?;
            if &pinned != digest {
                return Err(format!(
                    "{NAMESPACE}/{run}/{set}'s panel digest differs from Gate 4's m5_panel pin"
                )
                .into());
            }
            Some(pinned)
        }
    };
    Ok((mark, pinned_panel, role))
}

/// Ruling 6's same-lineage comparator, structurally: in a dose set the
/// `current` row is built by the mark's own checkpoint and the `initial` row by
/// the lineage's own B1 checkpoint 0, each a learned builder pinned by its state
/// digest (`comparator` is `(current, initial)`). Every other row, and every row
/// of `prep-panel` (no mark, no comparator), uses no learned builder.
pub(crate) fn builder_pin_ok(
    row: &DeckRow,
    kind: BuilderKind,
    pin: Option<&BuilderPin>,
    comparator: Option<(&str, &str)>,
) -> bool {
    let want = match (comparator, row) {
        (Some((current, _)), DeckRow::Current) => current,
        (Some((_, initial)), DeckRow::Initial) => initial,
        _ => return kind != BuilderKind::Learned,
    };
    kind == BuilderKind::Learned && pin == Some(&BuilderPin::Checkpoint(want.to_owned()))
}

/// The stages: admission, the read-only context, then the set's execution.
pub(crate) fn launch(
    args: &Args,
    _pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let execution = args.execution.ok_or("a read stage needs --execution")?;
    let (lineage, run, set) =
        parse_set(&args.run).ok_or("the read set must be dose-m5/v<n>/<set>")?;
    // Round A2 finding 12: the exact bytes admitted here are the snapshot every
    // pod worker must see.
    let inputs_bytes = crate::read_regular(&args.inputs)
        .map_err(|error| external("the M5 inputs file", error.into()))?;
    let inputs_sha256 = sha256_hex(&inputs_bytes);
    let inputs: M5Inputs =
        strict_json(&inputs_bytes).map_err(|error| external("the M5 inputs file", error))?;
    let _lock = take_lock(&args.root, &run, &set)?;
    let admitted = admit(&inputs).map_err(|error| external("the M5 admitted inputs", error))?;
    let context = read_context(
        &args.root,
        &inputs,
        &admitted,
        args.mode,
        lineage,
        &run,
        &set,
        args.threads,
    )?;
    let pool = &admitted.tables.pool;
    if args.mode == Mode::Prep {
        // Round A4 item B: prep-panel publishes the panel its accepted
        // execution assembles, so its dealer documents are inputs it refuses
        // without, before anything runs.
        let dealer = if context.manifest.is_prep_panel() {
            Some(DealerInputs::load(&inputs, &admitted, "prep-panel")?)
        } else {
            None
        };
        // A prep-panel execution accepted before its panel was published (a
        // stop between the two) publishes it now and runs nothing again.
        let accepted_before = dealer.is_some()
            && m5_prep_execution_state(&context.set_dir, execution)? == M5ExecutionState::Published;
        let receipt = if accepted_before {
            accept_prep_execution(&context.set_dir)?.receipt
        } else {
            run_prep_set_execution_with_ended_claim(
                pool,
                &context.set_dir,
                execution,
                &context.seats,
                &context.verification,
                None,
                None,
            )?
        };
        // Round A3 item 4: "prepared" is the accepted execution, never the
        // receipt's emission alone. For prep-panel it is the evidence Gate 4's
        // m5_panel pin is taken from (the panel assembled from exactly these
        // outputs); every use of that pin checks it against this evidence.
        let state = m5_prep_execution_state(&context.set_dir, execution)?;
        if state != M5ExecutionState::Published {
            output(
                json!({"event":"exit","status":"interrupted","state":state,"set":args.run,"receipt":receipt}),
            )?;
            return Ok(false);
        }
        let accepted = accept_prep_execution(&context.set_dir)?;
        if accepted.execution != execution {
            return Err(format!(
                "{}: the accepted prep execution is {}, not {execution}",
                args.run, accepted.execution
            )
            .into());
        }
        let panel = match &dealer {
            Some(dealer) => publish_panel(
                &args.root,
                &run,
                &context.verification.pins,
                &dealer.dealer(),
            )?,
            None => Value::Null,
        };
        output(
            json!({"event":"exit","status":"prepared","set":args.run,"receipt":receipt,"accepted":{"execution":accepted.execution,"outputs":accepted.receipt.outputs},"panel":panel}),
        )?;
        return Ok(true);
    }
    let window = ReadWindow::full(&context.evidence, context.planned_games)?;
    let exe = std::env::current_exe()?;
    let inputs_path = args.inputs.clone();
    let root = args.root.clone();
    let set_path = args.run.clone();
    let threads = args.threads.to_string();
    let manifest_sha256 = context.manifest_sha256.clone();
    let plans: std::collections::BTreeMap<PathBuf, (String, u64)> = context
        .manifest
        .plans
        .iter()
        .filter_map(|entry| match entry {
            ManifestEntry::Pod(pod) => Some((
                context.set_dir.join(&pod.file),
                (pod.sha256.clone(), pod.pod_index),
            )),
            ManifestEntry::Unit(_) => None,
        })
        .collect();
    let launcher = CommandPodWorkerLauncher::new(
        move |plan: &Path, record: &Path, timing: &Path, journal: &Path, execution: u64| {
            // An unlisted plan gets no digest, and its worker refuses it.
            let (plan_sha256, pod_index) = plans.get(plan).cloned().unwrap_or_default();
            let mut command = Command::new(&exe);
            command
                .arg(WORKER_FLAG)
                .arg(&inputs_path)
                .arg(&inputs_sha256)
                .arg(&root)
                .arg(&set_path)
                .arg(&manifest_sha256)
                .arg(plan)
                .arg(plan_sha256)
                .arg(pod_index.to_string())
                .arg(record)
                .arg(timing)
                .arg(journal)
                .arg(execution.to_string())
                .arg(&threads);
            command
        },
    );
    let receipt = supervise_plan_set_execution_with_window(
        pool,
        &context.set_dir,
        execution,
        &context.seats,
        &context.verification,
        &launcher,
        OPTIONS,
        Some(window),
    )?;
    accept_m5_plan_execution(&context.set_dir, execution, OPTIONS)?;
    // Round A2 finding 3: the standing, by the one rule reporting uses.
    let standing = m5_read_status(&context.set_dir)?;
    let status = match &standing {
        M5ReadStatus::Read { .. } => "read",
        M5ReadStatus::Pending { .. } => "pending",
        M5ReadStatus::Void { .. } => "void",
    };
    output(
        json!({"event":"exit","status":status,"standing":standing,"set":args.run,"receipt":receipt}),
    )?;
    Ok(matches!(standing, M5ReadStatus::Read { .. }))
}

/// How a pod worker fails (round A2 finding 4): typed, with its report beside
/// its journal, or as a death (one of its attempt workers died).
enum WorkerFailure {
    Typed(PodWorkerFailureKind, String),
    Death(String),
}

/// The pod worker: `--m5-read-worker INPUTS INPUTS_SHA256 ROOT SET
/// MANIFEST_SHA256 PLAN PLAN_SHA256 POD RECORD TIMING JOURNAL EXECUTION
/// THREADS`. It plays only the supervisor's admitted snapshot (round A2
/// finding 12): the inputs, set manifest and plan bytes must hash to the
/// supervisor's digests before it repeats admission and the set's checks (it
/// takes no lock: its supervisor holds the set's). It plays its one pod with
/// the bound pilot (P1) in supervised D9 attempt workers, journaling each game
/// with its sample, and writes the record and sidecar as a pair. A refusal, a
/// validation failure or an I/O failure is typed: its report is written beside
/// the journal and the worker exits [`POD_WORKER_TYPED_FAILURE_EXIT`].
pub(crate) fn run_worker(argv: &[String]) -> std::process::ExitCode {
    use std::process::ExitCode;
    let [inputs, inputs_sha256, root, set, manifest_sha256, plan_path, plan_sha256, pod_index, record, timing, journal, execution, threads] =
        argv
    else {
        eprintln!(
            "usage: {WORKER_FLAG} INPUTS INPUTS_SHA256 ROOT SET MANIFEST_SHA256 PLAN PLAN_SHA256 POD RECORD TIMING JOURNAL EXECUTION THREADS"
        );
        return ExitCode::FAILURE;
    };
    let journal = PathBuf::from(journal);
    let Ok(pod_index) = pod_index.parse::<u64>() else {
        eprintln!("{WORKER_FLAG}: invalid pod index {pod_index:?}");
        return ExitCode::FAILURE;
    };
    let snapshot = Snapshot {
        inputs,
        inputs_sha256,
        root,
        set,
        manifest_sha256,
        plan_path,
        plan_sha256,
        pod_index,
        record,
        timing,
        journal: &journal,
        execution,
        threads,
    };
    match play_worker_pod(&snapshot) {
        Ok(()) => ExitCode::SUCCESS,
        Err(WorkerFailure::Death(message)) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
        Err(WorkerFailure::Typed(kind, message)) => {
            eprintln!("{message}");
            // Round A3 item 2: the typed exit stands on its own; a report that
            // cannot be written never turns it into a death.
            if let Err(error) = write_pod_worker_failure(&journal, pod_index, kind, &message) {
                eprintln!("{WORKER_FLAG}: the typed failure report was not written: {error}");
            }
            ExitCode::from(POD_WORKER_TYPED_FAILURE_EXIT as u8)
        }
    }
}

/// A pod worker's arguments: the supervisor's snapshot and its pod's paths.
struct Snapshot<'a> {
    inputs: &'a str,
    inputs_sha256: &'a str,
    root: &'a str,
    set: &'a str,
    manifest_sha256: &'a str,
    plan_path: &'a str,
    plan_sha256: &'a str,
    pod_index: u64,
    record: &'a str,
    timing: &'a str,
    journal: &'a Path,
    execution: &'a str,
    threads: &'a str,
}

fn play_worker_pod(snapshot: &Snapshot<'_>) -> Result<(), WorkerFailure> {
    let refused = |error: &dyn std::fmt::Display| {
        WorkerFailure::Typed(PodWorkerFailureKind::Refused, error.to_string())
    };
    let typed = |error: PodRunnerError| match error {
        PodRunnerError::ProcessDeath { .. } => WorkerFailure::Death(error.to_string()),
        PodRunnerError::Io(_) => WorkerFailure::Typed(PodWorkerFailureKind::Io, error.to_string()),
        other => WorkerFailure::Typed(PodWorkerFailureKind::Invalid, other.to_string()),
    };
    let execution: u64 = snapshot.execution.parse().map_err(|e| refused(&e))?;
    let threads: usize = snapshot.threads.parse().map_err(|e| refused(&e))?;
    let (lineage, run, set) = parse_set(snapshot.set)
        .ok_or_else(|| refused(&"the read set must be dose-m5/v<n>/<set>"))?;
    let inputs_bytes = crate::read_regular(Path::new(snapshot.inputs)).map_err(|e| refused(&e))?;
    if sha256_hex(&inputs_bytes) != snapshot.inputs_sha256 {
        return Err(refused(
            &"the inputs file differs from the supervisor's admitted inputs",
        ));
    }
    let inputs: M5Inputs = strict_json(&inputs_bytes).map_err(|e| refused(&e))?;
    let admitted = admit(&inputs).map_err(|e| refused(&e))?;
    let root = PathBuf::from(snapshot.root);
    let context = read_context(
        &root,
        &inputs,
        &admitted,
        Mode::Read,
        lineage,
        &run,
        &set,
        threads,
    )
    .map_err(|e| refused(&e))?;
    if context.manifest_sha256 != snapshot.manifest_sha256 {
        return Err(refused(&"the set manifest differs from the supervisor's"));
    }
    let plan_bytes = crate::read_regular(Path::new(snapshot.plan_path))
        .map_err(|e| refused(&format!("{}: {e}", snapshot.plan_path)))?;
    if sha256_hex(&plan_bytes) != snapshot.plan_sha256 {
        return Err(refused(&"the plan differs from the supervisor's"));
    }
    let plan: ReadPlanV1 = std::str::from_utf8(&plan_bytes)
        .map_err(|e| refused(&e))
        .and_then(|text| parse_and_validate_read_plan_json(text).map_err(|e| refused(&e)))?;
    let listed = context.manifest.plans.iter().any(|entry| {
        matches!(entry, ManifestEntry::Pod(pod)
            if pod.pod_index == plan.pod_index && pod.sha256 == snapshot.plan_sha256)
    });
    let exec_dir = context.set_dir.join(format!("exec-{execution}"));
    let expected_record = exec_dir
        .join("records")
        .join(format!("pod-{}.json", plan.pod_index));
    if !listed
        || plan.pod_index != snapshot.pod_index
        || Path::new(snapshot.record) != expected_record
    {
        return Err(refused(
            &"the worker's plan or record path is not its set's",
        ));
    }
    let _ = snapshot.timing;
    // The bound pilot: the binding names P1's pin and config (read_context).
    let provider = M5Pilots {
        base: &crate::Supervised {
            typed_uniform_pilot: false,
        },
        bound: Some(context.bound.clone()),
    };
    let pilot = provider
        .load_checkpoint(&context.pin, &context.config)
        .map_err(|e| refused(&e))?;
    let journal = PodProgressJournal::create(snapshot.journal.to_path_buf()).map_err(typed)?;
    let options = ReadPlanRunOptions {
        execution,
        workers: threads,
        host: &admitted.machine_host,
        watchdog_override: None,
        journal: Some(&journal),
        record_version: OPTIONS.record_version,
        pilot_sample_denom: OPTIONS.pilot_sample_denom,
    };
    let out = execute_read_plan_v1(
        &admitted.tables.pool,
        &plan,
        &context.seats,
        pilot.as_ref(),
        &options,
    )
    .map_err(typed)?;
    write_read_pod_outputs(
        &exec_dir,
        &plan,
        OPTIONS,
        ReadPodOutputs {
            record: &out.record,
            timings: &out.timings,
            pilot_sample: out.pilot_sample.as_ref(),
            diagnostics: &out.diagnostics,
        },
    )
    .map_err(typed)?;
    Ok(())
}
