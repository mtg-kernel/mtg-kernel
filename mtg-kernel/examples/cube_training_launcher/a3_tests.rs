//! M5 PR4 round A3 launcher tests: Gate 4's panel pin stands on accepted
//! prep-panel evidence and gates every B1 open (item 4), execution 1's first
//! expiry is reconciled with execution 0 (item 5), the calibration reader
//! knows the publisher's debris and sums with checked addition (items 5 and
//! 6), and the one conformance suite shared with `read_sets.py` and
//! `deck_signal_summary.py` (item 3).

use super::d9_tests::m5_certified_fixture;
use super::pr4_tests::{
    calibrate_args, calibration_entry, calibration_plan, certified_prepared_for_run, ring_env_seed,
    with_entry, RingPilot,
};
use super::*;
use m5::calibrate::{self, CalibrationExecution, CalibrationLine};
use mtg_kernel::cube_pod_runner_v1::{
    ChairRole, PodPins, PodSeeds, SeatRef, WATCHDOG_CLASSIFICATION, WATCHDOG_CODE, WATCHDOG_REASON,
};
use mtg_kernel::cube_read_plan_v1::{
    accept_m5_plan_execution, compute_plan_set_sha256, m5_execution_state, m5_prep_execution_state,
    m5_read_status, m5_restart_history, parse_and_validate_manifest_json, run_prep_request,
    to_canonical_compact_json, to_canonical_pretty_json, verify_m5_panel_pin, ExecutionReason,
    ManifestEntry, ManifestExecutionEntry, ManifestKind, ManifestUnitEntry, PanelDocument,
    PanelDraftEntry, PanelPrepOutput, PlanChair, PlanInputs, PrepFamily, PrepRequest,
    UniformSeatFactory, M5_READ_OPTIONS, READ_PLAN_SCHEMA,
};
use mtg_kernel::cube_training_driver_v1::{m5_lineage_run, strict_from_slice, CensusBaselinePin};
use std::collections::BTreeMap;

const PARITY_CASES: &str = include_str!("../../tests/fixtures/cube_v1/dose_m5_restart_cases.json");
const CONFORMANCE: &str = include_str!("../../tests/fixtures/cube_v1/m5_conformance_cases.json");

/// A parity case's manifest text.
fn parity_manifest(name: &str) -> String {
    let doc: Value = serde_json::from_str(PARITY_CASES).unwrap();
    doc["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == name)
        .unwrap()["manifest_json"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn hex(byte: u8) -> String {
    format!("{byte:02x}").repeat(32)
}

fn fixture_pool() -> mtg_kernel::cube_draft_v1::CubePool {
    let list = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../data/cube_v1/mtgo_vintage_cube_20261007.json");
    mtg_kernel::cube_draft_v1::CubePool::from_json_texts(
        &fs::read_to_string(list).unwrap(),
        "{}",
        None,
    )
    .unwrap()
}

/// Item 4: an accepted prep-panel execution of `dose-m5/<run>` (its parity
/// manifest's 32 units, each a real prep draft) and the panel assembled from
/// exactly its outputs. Returns the panel's digest, the pin Gate 4 takes.
pub(super) fn write_panel_evidence(root: &Path, run: &str) -> String {
    let name = if run == "v1" {
        "v1 prep-panel"
    } else {
        "v2 prep-panel on its own units"
    };
    let mut manifest = parse_and_validate_manifest_json(&parity_manifest(name)).unwrap();
    assert_eq!(manifest.run, run);
    let pool = fixture_pool();
    let run_dir = root.join("dose-m5").join(run);
    let prep_dir = run_dir.join("prep-panel");
    let exec_dir = prep_dir.join("exec-0");
    for dir in ["requests", "exec-0/prep", "exec-0/done"] {
        fs::create_dir_all(prep_dir.join(dir)).unwrap();
    }
    let pins = PodPins {
        binary: Some(hex(1)),
        cube_list: Some(hex(2)),
        fence_record: Some(hex(3)),
        card_index: Some(hex(4)),
        cube_table: Some(hex(5)),
    };
    #[derive(serde::Serialize)]
    struct Output {
        unit: u64,
        sha256: String,
        status: &'static str,
    }
    let (mut entries, mut outputs, mut drafts) = (Vec::new(), Vec::new(), Vec::new());
    for unit in manifest.units[0]..manifest.units[1] {
        let part = |role: &'static str| {
            seed(&[
                SeedPart::Str("m5-fixture-panel"),
                SeedPart::Str(role),
                SeedPart::Str(run),
                SeedPart::Int(unit),
            ])
            .unwrap()
        };
        let seeds = PodSeeds::for_read(part("draft"), part("pod"), None, "dose-m5", "dose-m5");
        let request = PrepRequest {
            schema: READ_PLAN_SCHEMA.to_owned(),
            kind: "prep_request".to_owned(),
            family: PrepFamily::Dose,
            namespace: "dose-m5".to_owned(),
            run: run.to_owned(),
            unit,
            seeds: seeds.clone(),
            pins: pins.clone(),
            chairs: (0..8)
                .map(|chair| PlanChair {
                    chair,
                    role: ChairRole::Fixture,
                    picker: SeatRef::uniform(),
                })
                .collect(),
            builds: Vec::new(),
        };
        let request_text = to_canonical_pretty_json(&request).unwrap();
        let request_sha = sha256_hex(request_text.as_bytes());
        let file = format!("requests/unit-{unit}.json");
        fs::write(prep_dir.join(&file), &request_text).unwrap();
        entries.push(ManifestEntry::Unit(ManifestUnitEntry {
            unit,
            file,
            sha256: request_sha.clone(),
        }));
        let result = run_prep_request(&pool, &request, &request_sha, &UniformSeatFactory).unwrap();
        let text = to_canonical_pretty_json(&result).unwrap();
        let sha = sha256_hex(text.as_bytes());
        fs::write(exec_dir.join(format!("prep/unit-{unit}.json")), &text).unwrap();
        fs::write(
            exec_dir.join(format!("done/{unit}.json")),
            format!("{{\"unit\":{unit},\"files\":[{{\"file\":\"prep/unit-{unit}.json\",\"sha256\":\"{sha}\"}}]}}"),
        )
        .unwrap();
        outputs.push(Output {
            unit,
            sha256: sha,
            status: "complete",
        });
        drafts.push(PanelDraftEntry {
            unit,
            seeds,
            pools: result.draft.pools.clone(),
            opponents: Vec::new(),
            games: Vec::new(),
            built: None,
        });
    }
    manifest.plans = entries;
    manifest.plan_set_sha256 = compute_plan_set_sha256(&manifest.plans).unwrap();
    manifest.executions = vec![ManifestExecutionEntry {
        execution: 0,
        reason: ExecutionReason::First,
        expired_games: Vec::new(),
        binary: hex(6),
        platform: "x86_64-windows".to_owned(),
        claim_id: Some("m5-fixture-claim".to_owned()),
    }];
    fs::write(
        prep_dir.join("manifest.json"),
        to_canonical_pretty_json(&manifest).unwrap(),
    )
    .unwrap();
    // The dose-m5 receipt layout: no platform.
    #[derive(serde::Serialize)]
    struct Receipt<'a> {
        execution: u64,
        plan_set_sha256: &'a str,
        binary: String,
        ended: &'static str,
        outputs: &'a [Output],
    }
    let receipt = Receipt {
        execution: 0,
        plan_set_sha256: &manifest.plan_set_sha256,
        binary: hex(6),
        ended: "complete",
        outputs: &outputs,
    };
    fs::write(
        exec_dir.join("execution.json"),
        to_canonical_pretty_json(&receipt).unwrap(),
    )
    .unwrap();
    let panel = PanelDocument {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind: "panel".to_owned(),
        namespace: "dose-m5".to_owned(),
        run: run.to_owned(),
        units: manifest.units,
        inputs: PlanInputs {
            pool_sha256: Some(hex(7)),
            constants_sha256: Some(hex(8)),
        },
        pins,
        prep_set_sha256: manifest.plan_set_sha256.clone(),
        prep_execution: 0,
        prep_outputs: outputs
            .iter()
            .map(|output| PanelPrepOutput {
                unit: output.unit,
                sha256: output.sha256.clone(),
            })
            .collect(),
        drafts,
    };
    let text = to_canonical_pretty_json(&panel).unwrap();
    fs::create_dir_all(run_dir.join("panel")).unwrap();
    fs::write(run_dir.join("panel/panel.json"), &text).unwrap();
    sha256_hex(text.as_bytes())
}

/// Item 4: `spec` with Gate 4's m5_panel pin of dose-m5/<run> on fresh
/// prep-panel evidence under `root`, keeping the spec's prefix.
pub(super) fn pin_panel(root: &Path, spec: &mut Value, run: &str) {
    let digest = write_panel_evidence(root, run);
    let prefix = spec["manifest_prefix_sha256"].clone();
    with_entry(
        root,
        spec,
        "m5_panel",
        json!({"run": run, "panel_sha256": digest}),
    );
    spec["manifest_prefix_sha256"] = prefix;
}

/// Item 4: appends Gate 4's m5_panel pin of dose-m5/<run> on fresh
/// prep-panel evidence under `root` to `manifest`, as its last entry.
pub(super) fn append_panel_pin(root: &Path, manifest: &mut String, run: &str) {
    let digest = write_panel_evidence(root, run);
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(
        manifest,
        seq,
        "m5_panel",
        json!({"run": run, "panel_sha256": digest}),
    );
}

#[test]
fn a3_m5_run_trains_b1_only_on_a_pin_that_stands_on_prep_panel_evidence() {
    // Item 4 (review item 5): an m5_panel entry alone is no pin. Without
    // accepted prep-panel evidence for its digest (here, a pin taken before
    // prep-panel ran) B1 is refused before anything is written; on the
    // evidence it opens.
    let root = Scratch::new();
    let training = certified_prepared_for_run(&root.0);
    let run = m5_args(&root.0, "m5-run", "b1");
    let mut premature = training.clone();
    with_entry(
        &root.0,
        &mut premature,
        "m5_panel",
        json!({"run": "v1", "panel_sha256": "ab".repeat(32)}),
    );
    premature["manifest_prefix_sha256"] = training["manifest_prefix_sha256"].clone();
    let error = m5_launch(&run, &premature).unwrap_err().to_string();
    assert!(
        error.contains("does not stand on accepted prep-panel evidence"),
        "{error}"
    );
    let mut pinned = training.clone();
    pin_panel(&root.0, &mut pinned, "v1");
    let receipts = m5_launch_writes(&run, &pinned).unwrap();
    assert_eq!(receipts.last().unwrap()["event"], "exit");
}

#[test]
fn a3_a_b1_resume_from_checkpoint_zero_needs_gate_4s_pin_too() {
    // Item 4 (review item 5): B1 resumed from checkpoint zero under the lead's
    // signed resume entry trains its first update, so it needs the pin like a
    // fresh run: refused without it (an input refusal, after every other check
    // of the plan), and it opens with it.
    m5::TEST_MACHINE_HOST.with(|machine| *machine.borrow_mut() = Some("host-a".to_owned()));
    let root = Scratch::new();
    let (args, spec) = d9_tests::m5_certified_fixture(&root.0);
    let prepared = m5_launch(&args, &spec).unwrap().pop().unwrap();
    let repo = root.0.join("records");
    fs::create_dir_all(&repo).unwrap();
    fixture_git(&repo, &["init", "-q", "-b", "lead"]);
    let relative = "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";
    let path = repo.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut manifest = fs::read_to_string(spec["manifest"]["path"].as_str().unwrap()).unwrap();
    let commit = |manifest: &str, message: &str| {
        fs::write(&path, manifest).unwrap();
        fixture_git(&repo, &["add", "--", relative]);
        fixture_git(&repo, &["commit", "-qm", message]);
    };
    // The manifest is created with b1's entry; the resume entry comes later.
    append_entry(
        &mut manifest,
        6,
        "training_run",
        json!({"run_id":"m5-train/b1","tripwire":prepared["tripwire"],
            "files":{"run.json":prepared["run_json_sha256"]}}),
    );
    commit(&manifest, "Pin b1");
    append_entry(
        &mut manifest,
        7,
        "resume",
        json!({"run_id":"m5-train/b1","last_published_update":0,"resume_batch":0}),
    );
    commit(&manifest, "Record the claim renewal");
    write_host_sidecar(path.parent().unwrap(), 7, "host-a", true);
    fs::write(root.0.join("b1/runner-active.json"), b"null\n").unwrap();
    let resume_args = Args::parse(&[
        "m5-run".into(),
        root.0.display().to_string(),
        "b1".into(),
        root.0.join("m5-inputs").display().to_string(),
        "--threads".into(),
        "1".into(),
        "--resume-entry".into(),
        "7".into(),
        "--records-repository".into(),
        repo.display().to_string(),
    ])
    .unwrap();
    let mut unpinned = spec.clone();
    unpinned["manifest"] = pinned(&path);
    let error = m5_launch(&resume_args, &unpinned).unwrap_err().to_string();
    assert!(
        error.contains("no m5_panel entry for dose-m5/v1"),
        "{error}"
    );
    append_panel_pin(&root.0, &mut manifest, "v1");
    commit(&manifest, "Pin Gate 4's panel");
    let mut pinned_spec = spec.clone();
    pinned_spec["manifest"] = pinned(&path);
    let receipts = m5_launch_writes(&resume_args, &pinned_spec).unwrap();
    assert_eq!(receipts.last().unwrap()["event"], "exit");
    m5::TEST_MACHINE_HOST.with(|machine| *machine.borrow_mut() = None);
}

#[test]
fn a3_the_panel_pin_is_bound_to_its_accepted_prep_panel_execution() {
    // Item 4: the pin's panel binds exactly the accepted prep-panel execution
    // and each unit's own prep result; anything else is refused.
    let root = Scratch::new();
    let digest = write_panel_evidence(&root.0, "v1");
    let run_dir = root.0.join("dose-m5/v1");
    verify_m5_panel_pin(&run_dir, &digest).unwrap();
    assert!(verify_m5_panel_pin(&run_dir, &"ab".repeat(32)).is_err());
    let panel_path = run_dir.join("panel/panel.json");
    let original: PanelDocument = serde_json::from_slice(&fs::read(&panel_path).unwrap()).unwrap();
    let mut swapped = original.clone();
    swapped.drafts.swap(0, 1);
    swapped.drafts[0].unit = 0;
    swapped.drafts[1].unit = 1;
    let mut later = original.clone();
    later.prep_execution = 1;
    for edited in [swapped, later] {
        let text = to_canonical_pretty_json(&edited).unwrap();
        fs::write(&panel_path, &text).unwrap();
        assert!(verify_m5_panel_pin(&run_dir, &sha256_hex(text.as_bytes())).is_err());
    }
    // Prep-panel without its accepted execution is no evidence.
    fs::write(&panel_path, to_canonical_pretty_json(&original).unwrap()).unwrap();
    fs::remove_file(run_dir.join("prep-panel/exec-0/execution.json")).unwrap();
    assert!(verify_m5_panel_pin(&run_dir, &digest).is_err());
}

fn watchdog_end() -> GameEnd {
    GameEnd::Terminal {
        code: WATCHDOG_CODE.to_owned(),
        classification: WATCHDOG_CLASSIFICATION.to_owned(),
        reason: WATCHDOG_REASON.to_owned(),
    }
}

/// Execution 0 of the ring with a watchdog halt at game 50 (and 51, its
/// other seat order), and the plan's pilot info and binary.
fn halted_ring(root: &Path) -> (PathBuf, mtg_kernel::cube_pod_runner_v1::PilotInfo, String) {
    let (_, mut spec) = m5_certified_fixture(root);
    let entry = calibration_entry(&spec, "v1");
    with_entry(root, &mut spec, "m5_calibration", entry);
    let plan = calibration_plan(&calibrate_args(root, "v1"), &spec).unwrap();
    let pilot = RingPilot {
        ends: BTreeMap::from([(ring_env_seed(&plan, 50), watchdog_end())]),
    };
    calibrate::apply(&plan, root, 1, "host-a", &pilot).unwrap();
    (
        root.join("m5-calibration/v1"),
        calibrate::pilot_info(&plan.pin),
        plan.binary.clone(),
    )
}

#[test]
fn a3_a_complete_rerun_with_an_unresolved_halt_is_refused() {
    // Item 5 (review item 7): execution 1 stops at its first expiry, which its
    // stop record names and execution 0's halts decide. A complete execution 1
    // holding a watchdog halt has no such record: it is refused, never read
    // (so reporting can never publish its spread).
    let root = Scratch::new();
    let (run_dir, pilot, binary) = halted_ring(&root.0);
    let (exec0, exec1) = (run_dir.join("exec-0"), run_dir.join("exec-1"));
    fs::create_dir_all(&exec1).unwrap();
    let mut games = String::new();
    for line in fs::read(exec0.join("games.jsonl"))
        .unwrap()
        .split(|byte| *byte == b'\n')
    {
        if line.is_empty() {
            continue;
        }
        let mut row: CalibrationLine = strict_from_slice(line).unwrap();
        row.execution = 1;
        games.push_str(&to_canonical_compact_json(&row).unwrap());
        games.push('\n');
    }
    fs::write(exec1.join("games.jsonl"), &games).unwrap();
    for name in ["pilot_path.json", "timing.jsonl"] {
        fs::copy(exec0.join(name), exec1.join(name)).unwrap();
    }
    let mut receipt: CalibrationExecution =
        strict_from_slice(&fs::read(exec0.join("execution.json")).unwrap()).unwrap();
    receipt.execution = 1;
    receipt.watchdog = "none".to_owned();
    receipt
        .files
        .insert("games.jsonl".to_owned(), sha256_hex(games.as_bytes()));
    fs::write(
        exec1.join("execution.json"),
        to_canonical_pretty_json(&receipt).unwrap(),
    )
    .unwrap();
    let error = calibrate::read_ring_execution(&run_dir, "v1", 1, &pilot, &binary)
        .unwrap_err()
        .to_string();
    assert!(error.contains("not resolved by its stop record"), "{error}");
}

#[test]
fn a3_the_calibration_reader_knows_the_publishers_debris_and_checks_its_sum() {
    // Items 5 and 6 (review items 7 and 8): the publisher's staging name for
    // the receipt, beside the verified receipt, is its known debris; a sidecar
    // whose counts overflow disagrees with the rows, without a panic.
    let root = Scratch::new();
    let (run_dir, pilot, binary) = halted_ring(&root.0);
    let exec0 = run_dir.join("exec-0");
    fs::copy(
        exec0.join("execution.json"),
        exec0.join(".execution.json.tmp-41-0"),
    )
    .unwrap();
    calibrate::read_ring_execution(&run_dir, "v1", 0, &pilot, &binary).unwrap();
    let side_path = exec0.join("pilot_path.json");
    let mut side: Value = serde_json::from_slice(&fs::read(&side_path).unwrap()).unwrap();
    side["chosen_by_card"] = json!({"7": u64::MAX, "8": 1});
    side["sampled_decisions"] = side["chosen_null"].clone();
    let text = format!("{}\n", serde_json::to_string_pretty(&side).unwrap());
    fs::write(&side_path, &text).unwrap();
    let mut receipt: CalibrationExecution =
        strict_from_slice(&fs::read(exec0.join("execution.json")).unwrap()).unwrap();
    receipt
        .files
        .insert("pilot_path.json".to_owned(), sha256_hex(text.as_bytes()));
    fs::write(
        exec0.join("execution.json"),
        to_canonical_pretty_json(&receipt).unwrap(),
    )
    .unwrap();
    fs::remove_file(exec0.join(".execution.json.tmp-41-0")).unwrap();
    let error = calibrate::read_ring_execution(&run_dir, "v1", 0, &pilot, &binary)
        .unwrap_err()
        .to_string();
    assert!(error.contains("pilot_path.json disagrees"), "{error}");
}

// ---------------------------------------------------------------------------
// Item 3: the one conformance suite, shared with tools/cube_v1/tests/
// test_m5_conformance.py. Each case is a JSON tree (layers of files and empty
// folders, then edits) with an expected verdict; both run every case.

/// Writes `case`'s tree under `root`: its layers in order (a file is its text
/// or a stored blob), then its edits.
fn materialize(root: &Path, doc: &Value, case: &Value) {
    for layer in case["trees"].as_array().unwrap() {
        let tree = &doc["trees"][layer.as_str().unwrap()];
        for dir in tree["dirs"].as_array().unwrap() {
            fs::create_dir_all(root.join(dir.as_str().unwrap())).unwrap();
        }
        for (path, text) in tree["files"].as_object().unwrap() {
            let text = match text.get("blob") {
                Some(blob) => &doc["blobs"][blob.as_str().unwrap()],
                None => text,
            };
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text.as_str().unwrap()).unwrap();
        }
    }
    for edit in case["edits"].as_array().unwrap() {
        let path = root.join(edit["path"].as_str().unwrap());
        match edit["op"].as_str().unwrap() {
            "write" => {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, edit["text"].as_str().unwrap()).unwrap();
            }
            "mkdir" => fs::create_dir_all(&path).unwrap(),
            "remove" if path.is_dir() => fs::remove_dir_all(&path).unwrap(),
            "remove" => fs::remove_file(&path).unwrap(),
            op => panic!("unknown edit {op}"),
        }
    }
}

/// The Rust validators' verdict on a materialized case.
fn rust_verdict(root: &Path, case: &Value) -> Value {
    let args = &case["args"];
    let path = |key: &str| root.join(args[key].as_str().unwrap());
    let refused = |result: Result<Value, String>| result.unwrap_or_else(|_| json!("refused"));
    match case["check"].as_str().unwrap() {
        "plan_standing" => refused((|| {
            let set = path("set");
            let state = |e| {
                serde_json::to_value(m5_execution_state(&set, e).map_err(|x| x.to_string())?)
                    .map_err(|x| x.to_string())
            };
            Ok(json!({
                "states": [state(0)?, state(1)?],
                "standing": serde_json::to_value(m5_read_status(&set).map_err(|x| x.to_string())?)
                    .map_err(|x| x.to_string())?,
                "history": m5_restart_history(&set).map_err(|x| x.to_string())?,
            }))
        })()),
        "acceptance" => {
            let execution = args["execution"].as_u64().unwrap();
            json!(
                match accept_m5_plan_execution(&path("set"), execution, M5_READ_OPTIONS) {
                    Ok(_) => "accepted",
                    Err(_) => "refused",
                }
            )
        }
        "prep_history" => refused((|| {
            let set = path("set");
            let state = |e| {
                serde_json::to_value(m5_prep_execution_state(&set, e).map_err(|x| x.to_string())?)
                    .map_err(|x| x.to_string())
            };
            Ok(json!({
                "states": [state(0)?, state(1)?],
                "history": m5_restart_history(&set).map_err(|x| x.to_string())?,
            }))
        })()),
        "binding" => json!(match binding_verdict(&path("manifest"), &path("set")) {
            Ok(()) => "bound",
            Err(_) => "refused",
        }),
        "calibration" => {
            let admitted = &args["admitted"];
            let pilot: mtg_kernel::cube_pod_runner_v1::PilotInfo =
                serde_json::from_value(admitted["pilot"].clone()).unwrap();
            let result = calibrate::read_ring_execution(
                &path("run"),
                args["run_id"].as_str().unwrap(),
                args["execution"].as_u64().unwrap(),
                &pilot,
                admitted["binary"].as_str().unwrap(),
            );
            json!(if result.is_ok() {
                "accepted"
            } else {
                "refused"
            })
        }
        check => panic!("unknown check {check}"),
    }
}

/// The binding rules the launcher applies to a dose-m5 set, as pure
/// functions of the pinned manifest's bytes, its notes and the set manifest:
/// admission, the lineage's sizing and restart, the census entry, and the
/// set's binding to it and to P1's pin and config.
fn binding_verdict(manifest_path: &Path, set_dir: &Path) -> ResultBox<()> {
    let bytes = fs::read(manifest_path)?;
    let (entries, notes) =
        m5::admit_manifest_bytes(&bytes, manifest_path.parent().unwrap(), &|_, _| Ok(()))?;
    let manifest =
        parse_and_validate_manifest_json(&fs::read_to_string(set_dir.join("manifest.json"))?)?;
    let lineage = m5_lineage_run(&manifest.run).ok_or("not a dose-m5 run")?;
    let (sizing, _, _) = m5::lineage_plan_of(&entries, &notes, lineage)?;
    let census = m5::unique(&entries, "m5_census", |_| true)?.ok_or("no census entry")?;
    m5::census_entry_admits(census)?;
    let baseline: CensusBaselinePin = serde_json::from_value(census["census"].clone())?;
    let p1 = m5::unique(&entries, "m5_pilot", |entry| entry["role"] == "p1")?.ok_or("no P1")?;
    let pin = serde_json::from_value(p1["pin"].clone())?;
    let mode = if manifest.kind == ManifestKind::Prep {
        Mode::Prep
    } else {
        Mode::Read
    };
    m5::reads::check_read_set_binding(
        &entries,
        &sizing,
        lineage,
        &manifest.run,
        &manifest.set,
        mode,
        &manifest,
        &baseline,
        &pin,
        p1["config_sha256"].as_str().ok_or("no config digest")?,
    )?;
    Ok(())
}

#[test]
fn a3_the_conformance_cases_get_their_verdicts_from_the_rust_validators() {
    // Item 3: every case of the one suite, run by the Rust validators; the
    // Python half (test_m5_conformance.py) runs the same cases.
    let doc: Value = serde_json::from_str(CONFORMANCE).unwrap();
    assert_eq!(doc["schema"], "mtg-kernel-m5-conformance/v1");
    let mut checks = std::collections::BTreeSet::new();
    let mut failures = Vec::new();
    for case in doc["cases"].as_array().unwrap() {
        let root = Scratch::new();
        materialize(&root.0, &doc, case);
        let verdict = rust_verdict(&root.0, case);
        if verdict != case["expect"] {
            failures.push(format!(
                "{}: got {verdict}, want {}",
                case["id"], case["expect"]
            ));
        }
        checks.insert(case["check"].as_str().unwrap().to_owned());
    }
    assert!(failures.is_empty(), "{failures:#?}");
    for check in [
        "plan_standing",
        "acceptance",
        "prep_history",
        "binding",
        "calibration",
    ] {
        assert!(checks.contains(check), "no {check} case");
    }
}
