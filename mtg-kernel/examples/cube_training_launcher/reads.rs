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
    admit, external, lineage_plan, p1_export, refuse_host_bytes, refuse_host_text, unique,
    Admitted, M5Inputs, M5Pilots, SharedPins,
};
use crate::{strict_json, Args, Mode, ResultBox};
use mtg_kernel::cube_pod_runner_v1::PodRecordVersion;
use mtg_kernel::cube_pod_runner_v1::{BuilderKind, BuilderPin, PilotInfo, PilotKind};
use mtg_kernel::cube_read_plan_v1::{
    accept_m5_plan_execution, execute_read_plan_v1, parse_and_validate_manifest_json,
    parse_and_validate_prep_request_json, parse_and_validate_read_plan_json,
    run_prep_set_execution_with_ended_claim, sha256_hex, supervise_plan_set_execution_with_window,
    write_read_pod_outputs, CheckpointSeatFactory, CommandPodWorkerLauncher, DeckRow,
    ManifestEntry, ManifestKind, MarkKind, PodProgressJournal, ReadPlanRunOptions,
    ReadPlanSetOptions, ReadPlanV1, ReadPodOutputs, RuntimePins, RuntimeVerification, SetManifest,
};
use mtg_kernel::cube_training_driver_v1::{
    m5_run_id, CensusEvidence, DoseMark, M5Phase, PilotProvider, ReadWindow, TrainingDriverError,
    TripwireMode, M5_PILOT_SAMPLE_DENOM,
};
use serde_json::{json, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub(crate) const NAMESPACE: &str = "dose-m5";
pub(crate) const WORKER_FLAG: &str = "--m5-read-worker";

/// M5 reads (D11.7 item 3): v3 records and sample denominator 16.
pub(crate) const OPTIONS: ReadPlanSetOptions = ReadPlanSetOptions {
    record_version: PodRecordVersion::V3,
    pilot_sample_denom: M5_PILOT_SAMPLE_DENOM,
};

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
    pub seats: CheckpointSeatFactory,
    pub verification: RuntimeVerification,
    pub evidence: CensusEvidence,
    pub planned_games: u64,
    pub p1: crate::d9::D9Binding,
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

/// The published checkpoint at a mark, checked against its update's commit.
fn published_checkpoint(directory: &Path) -> ResultBox<PathBuf> {
    #[derive(serde::Deserialize)]
    struct Commit {
        files: std::collections::BTreeMap<String, String>,
    }
    let commit_path = directory.join("commit.json");
    let commit: Commit = strict_json(&fs::read(&commit_path).map_err(store_io(&commit_path))?)?;
    let path = directory.join("checkpoint.json");
    let digest = sha256_hex(&fs::read(&path).map_err(store_io(&path))?);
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
    let manifest_bytes = fs::read(&manifest_path).map_err(store_io(&manifest_path))?;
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
    // Item 5: the set's binding, before its execution 0.
    let entry = unique(&admitted.entries, "m5_read_set", |e| {
        e["namespace"] == NAMESPACE && e["run"] == run && e["set"] == set
    })?
    .ok_or_else(|| {
        external(
            "M5-MANIFEST.md",
            format!("it has no m5_read_set entry for {NAMESPACE}/{run}/{set}").into(),
        )
    })?;
    let full = TripwireMode::Full {
        baseline: shared.baseline.clone(),
    };
    let bound = entry["plan_set_sha256"] == manifest.plan_set_sha256.as_str()
        && entry["units"] == json!(manifest.units)
        && Some(&entry["reserved"]) == manifest.reserved.map(|r| json!(r)).as_ref()
        && entry["replaces"] == json!(manifest.replaces)
        && entry["retired"] == json!(manifest.retired)
        && entry["panel_sha256"] == json!(manifest.panel_sha256)
        && entry["tripwire"] == serde_json::to_value(&full)?;
    if !bound {
        return Err(external(
            "M5-MANIFEST.md",
            format!(
                "the m5_read_set entry for {NAMESPACE}/{run}/{set} differs from the set manifest or the Gate 2 census"
            )
            .into(),
        ));
    }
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
    let p1_info = PilotInfo {
        kind: PilotKind::Checkpoint,
        pin: Some(shared.pin.checkpoint_sha256.clone()),
        decoding: shared.pin.decoding.clone(),
    };
    // Rulings 4 and 6, and the same-lineage comparator.
    let mut seats = CheckpointSeatFactory::default();
    let mut planned_games = 0u64;
    let dose = match set_ordinal(set) {
        None if set == "prep-panel" && mode == Mode::Prep => None,
        None => return Err(format!("{set} is not a dose-m5 set").into()),
        Some(ordinal) => {
            let mark = sizing
                .dose_ordinals()
                .into_iter()
                .find(|mark| mark.ordinal == ordinal)
                .ok_or_else(|| format!("lineage {lineage} has no dose ordinal {ordinal}"))?;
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
        let bytes = fs::read(&path).map_err(store_io(&path))?;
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
            let mark_ok = plan.mark.as_ref().is_some_and(|plan_mark| {
                plan_mark.kind == MarkKind::Dose
                    && plan_mark.label == mark.label()
                    && u64::from(plan_mark.ordinal) == mark.ordinal
            });
            if !mark_ok
                || plan.pilot != p1_info
                || !plan
                    .decks
                    .iter()
                    .all(|deck| pins_ok(&deck.row, deck.builder.pin.as_ref(), deck.builder.kind))
            {
                return Err(format!(
                    "{}: its mark, pilot or builders differ from lineage {lineage}'s map, P1 and its own checkpoints",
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
    let p1 = p1_export(inputs, admitted, shared.pilot_config.clone())?.ok_or_else(|| {
        external(
            "P1's certified export",
            "a read plays P1 only through it, and inputs give no pilot_export".into(),
        )
    })?;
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
        pinned_panel_sha256: manifest.panel_sha256.clone(),
        shakedown_manifest: None,
        // The restart entry was verified by lineage_plan above.
        m5_restart_authorized: lineage >= 2,
    };
    Ok(ReadContext {
        set_dir,
        manifest,
        seats,
        verification,
        evidence: shared.evidence.clone(),
        planned_games,
        p1,
        pin: shared.pin.clone(),
        config: shared.pilot_config.clone(),
    })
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
    let inputs: M5Inputs = fs::read(&args.inputs)
        .map_err(Into::into)
        .and_then(|bytes| strict_json(&bytes))
        .map_err(|error| external("the M5 inputs file", error))?;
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
        let receipt = run_prep_set_execution_with_ended_claim(
            pool,
            &context.set_dir,
            execution,
            &context.seats,
            &context.verification,
            None,
            None,
        )?;
        output(json!({"event":"exit","status":"prepared","set":args.run,"receipt":receipt}))?;
        return Ok(true);
    }
    let window = ReadWindow::full(&context.evidence, context.planned_games)?;
    let exe = std::env::current_exe()?;
    let inputs_path = args.inputs.clone();
    let root = args.root.clone();
    let set_path = args.run.clone();
    let threads = args.threads.to_string();
    let launcher = CommandPodWorkerLauncher::new(
        move |plan: &Path, record: &Path, timing: &Path, journal: &Path, execution: u64| {
            let mut command = Command::new(&exe);
            command
                .arg(WORKER_FLAG)
                .arg(&inputs_path)
                .arg(&root)
                .arg(&set_path)
                .arg(plan)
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
    let clean = receipt.ended == mtg_kernel::cube_read_plan_v1::PlanExecutionEnded::Complete;
    output(json!({"event":"exit","status":"read","set":args.run,"receipt":receipt}))?;
    Ok(clean)
}

/// The pod worker: `--m5-read-worker INPUTS ROOT SET PLAN RECORD TIMING
/// JOURNAL EXECUTION THREADS`. It repeats admission and the set's checks (it
/// takes no lock: its supervisor holds the set's), plays its one pod with P1
/// in supervised D9 attempt workers, journaling each game with its sample,
/// and writes the record and sidecar as a pair.
pub(crate) fn run_worker(argv: &[String]) -> Result<(), String> {
    let [inputs, root, set, plan_path, record, timing, journal, execution, threads] = argv else {
        return Err(format!(
            "usage: {WORKER_FLAG} INPUTS ROOT SET PLAN RECORD TIMING JOURNAL EXECUTION THREADS"
        ));
    };
    let fail = |error: Box<dyn std::error::Error>| error.to_string();
    let execution: u64 = execution.parse().map_err(|e| format!("{e}"))?;
    let threads: usize = threads.parse().map_err(|e| format!("{e}"))?;
    let (lineage, run, set) = parse_set(set).ok_or("the read set must be dose-m5/v<n>/<set>")?;
    let inputs: M5Inputs = fs::read(inputs)
        .map_err(Into::into)
        .and_then(|bytes| strict_json(&bytes))
        .map_err(fail)?;
    let admitted = admit(&inputs).map_err(fail)?;
    let root = PathBuf::from(root);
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
    .map_err(fail)?;
    let plan_bytes = fs::read(plan_path).map_err(|e| format!("{plan_path}: {e}"))?;
    let plan: ReadPlanV1 = parse_and_validate_read_plan_json(
        std::str::from_utf8(&plan_bytes).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let listed = context.manifest.plans.iter().any(|entry| {
        matches!(entry, ManifestEntry::Pod(pod)
            if pod.pod_index == plan.pod_index && pod.sha256 == sha256_hex(&plan_bytes))
    });
    let exec_dir = context.set_dir.join(format!("exec-{execution}"));
    let expected_record = exec_dir
        .join("records")
        .join(format!("pod-{}.json", plan.pod_index));
    if !listed || Path::new(record) != expected_record {
        return Err("the worker's plan or record path is not its set's".into());
    }
    let _ = timing;
    let provider = M5Pilots {
        base: &crate::Supervised {
            typed_uniform_pilot: false,
        },
        p1: Some(context.p1.clone()),
    };
    let pilot = provider
        .load_checkpoint(&context.pin, &context.config)
        .map_err(|e| e.to_string())?;
    let journal = PodProgressJournal::create(PathBuf::from(journal)).map_err(|e| e.to_string())?;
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
    .map_err(|e| e.to_string())?;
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
    .map_err(|e| e.to_string())?;
    Ok(())
}
