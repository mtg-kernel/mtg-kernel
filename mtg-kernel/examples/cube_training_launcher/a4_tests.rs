//! M5 PR4 round A4 launcher tests: the differential mutation harness over the
//! one conformance suite (item A), shared with
//! `tools/cube_v1/tests/test_m5_mutations.py`.

use super::a3_tests::{conformance_text, materialize, rust_verdict};
use super::*;
use mtg_kernel::cube_read_plan_v1::sha256_hex;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The generated set, read when the tests run.
fn mutations_text() -> String {
    fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cube_v1/m5_mutation_cases.json"),
    )
    .unwrap()
}

/// A content mutation's bytes: a splice (`at`, `cut`, `put`), a swap of two
/// byte ranges (`first`, `second`: round B3's order class) or a whole-file
/// transcoding, exactly as `m5_mutation_build.py` makes them.
fn mutated_bytes(data: &[u8], mutation: &Value) -> Vec<u8> {
    match mutation["op"].as_str().unwrap() {
        "swap" => {
            let range = |key: &str| {
                let pair = mutation[key].as_array().unwrap();
                let at = |index: usize| pair[index].as_u64().unwrap() as usize;
                (at(0), at(1))
            };
            let ((a0, a1), (b0, b1)) = (range("first"), range("second"));
            [
                &data[..a0],
                &data[b0..b1],
                &data[a1..b0],
                &data[a0..a1],
                &data[b1..],
            ]
            .concat()
        }
        "splice" => {
            let at = mutation["at"].as_u64().unwrap() as usize;
            let cut = mutation["cut"].as_u64().unwrap() as usize;
            let put = mutation["put"].as_str().unwrap().as_bytes();
            [&data[..at], put, &data[at + cut..]].concat()
        }
        "crlf" => {
            let mut out = Vec::with_capacity(data.len() * 2);
            for &byte in data {
                if byte == b'\n' {
                    out.push(b'\r');
                }
                out.push(byte);
            }
            out
        }
        "utf16" => {
            let mut out = vec![0xFF, 0xFE];
            for unit in std::str::from_utf8(data).unwrap().encode_utf16() {
                out.extend(unit.to_le_bytes());
            }
            out
        }
        op => panic!("no content operator {op}"),
    }
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_file(target, link)
}

#[cfg(unix)]
fn make_fifo(path: &Path) -> bool {
    std::process::Command::new("mkfifo")
        .arg(path)
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(not(unix))]
fn make_fifo(_: &Path) -> bool {
    false
}

/// Applies `mutation` to the materialized `tree`; false when the platform
/// cannot make it (a symlink without the permission, a FIFO off Unix).
fn apply(tree: &Path, targets: &Path, mutation: &Value, original: &[u8]) -> bool {
    let path = tree.join(mutation["path"].as_str().unwrap());
    match mutation["op"].as_str().unwrap() {
        "splice" | "swap" | "crlf" | "utf16" => {
            let data = mutated_bytes(original, mutation);
            assert_eq!(
                sha256_hex(&data),
                mutation["sha256"].as_str().unwrap(),
                "{}: the replayed bytes differ from the builder's",
                mutation["id"]
            );
            fs::write(&path, data).unwrap();
            true
        }
        "dir" => {
            fs::remove_file(&path).unwrap();
            fs::create_dir(&path).unwrap();
            true
        }
        "symlink" => {
            let target = targets.join(mutation["id"].as_str().unwrap());
            fs::write(&target, original).unwrap();
            fs::remove_file(&path).unwrap();
            if make_symlink(&target, &path).is_err() {
                fs::write(&path, original).unwrap();
                return false;
            }
            true
        }
        "fifo" => {
            if !cfg!(unix) {
                return false;
            }
            fs::remove_file(&path).unwrap();
            assert!(make_fifo(&path), "mkfifo {}", path.display());
            true
        }
        op => panic!("no operator {op}"),
    }
}

fn revert(tree: &Path, mutation: &Value, original: &[u8]) {
    let path = tree.join(mutation["path"].as_str().unwrap());
    let kind = fs::symlink_metadata(&path).unwrap().file_type();
    if kind.is_dir() {
        fs::remove_dir(&path).unwrap();
    } else {
        fs::remove_file(&path).unwrap();
    }
    fs::write(&path, original).unwrap();
}

/// A writer blocked on a FIFO until a reader opens it: the validator (a
/// failure: it opened a file before checking its type) or, after the verdict,
/// this guard itself, so nothing ever blocks.
struct FifoGuard {
    path: PathBuf,
    opened: std::sync::mpsc::Receiver<()>,
    writer: std::thread::JoinHandle<()>,
}

impl FifoGuard {
    fn new(path: PathBuf) -> Self {
        let (sender, opened) = std::sync::mpsc::channel();
        let target = path.clone();
        let writer = std::thread::spawn(move || {
            let _ = fs::OpenOptions::new().write(true).open(&target);
            let _ = sender.send(());
        });
        Self {
            path,
            opened,
            writer,
        }
    }

    fn opened_by_validator(self) -> bool {
        let opened = self
            .opened
            .recv_timeout(std::time::Duration::from_millis(200))
            .is_ok();
        if !opened {
            let _ = fs::File::open(&self.path);
            let _ = self.opened.recv();
        }
        self.writer.join().unwrap();
        opened
    }
}

#[test]
fn a4_every_mutation_gets_its_verdict_from_the_rust_validators() {
    // Item A: the generated set of m5_mutation_build.py, replayed byte for
    // byte on each case's tree; the Python half (test_m5_mutations.py) gives
    // the same verdicts. M5_MUTATION_VERDICTS=<file> also writes every Rust
    // verdict there, one JSON line per mutation.
    let fixture: Value = serde_json::from_str(&mutations_text()).unwrap();
    let conformance = conformance_text();
    assert_eq!(fixture["schema"], "mtg-kernel-m5-mutations/v1");
    assert_eq!(
        fixture["base_sha256"].as_str().unwrap(),
        sha256_hex(conformance.as_bytes()),
        "the mutations were generated from another conformance suite"
    );
    let doc: Value = serde_json::from_str(&conformance).unwrap();
    let cases: BTreeMap<&str, &Value> = doc["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|case| (case["id"].as_str().unwrap(), case))
        .collect();
    let scratch = Scratch::new();
    let tree = scratch.0.join("tree");
    let targets = scratch.0.join("targets");
    fs::create_dir_all(&targets).unwrap();
    let mut current = "";
    let mut failures = Vec::new();
    let mut skipped = BTreeMap::<String, usize>::new();
    let mut verdicts = String::new();
    for mutation in fixture["mutations"].as_array().unwrap() {
        let id = mutation["case"].as_str().unwrap();
        let case = cases[id];
        if current != id {
            if tree.exists() {
                fs::remove_dir_all(&tree).unwrap();
            }
            fs::create_dir_all(&tree).unwrap();
            // A mutated case has no link edit (m5_mutation_build.py leaves those out).
            assert!(materialize(&tree, &doc, case), "{id} needs a link");
            current = id;
        }
        let path = tree.join(mutation["path"].as_str().unwrap());
        let original = fs::read(&path).unwrap();
        if !apply(&tree, &targets, mutation, &original) {
            *skipped
                .entry(mutation["op"].as_str().unwrap().to_owned())
                .or_default() += 1;
            continue;
        }
        let guard = (mutation["op"] == "fifo").then(|| FifoGuard::new(path.clone()));
        let verdict = rust_verdict(&tree, case);
        let describe = || {
            format!(
                "{} ({} {}: {})",
                mutation["id"].as_str().unwrap(),
                id,
                mutation["path"].as_str().unwrap(),
                mutation["label"].as_str().unwrap()
            )
        };
        if guard.is_some_and(FifoGuard::opened_by_validator) {
            failures.push(format!("{}: a validator opened the FIFO", describe()));
        }
        revert(&tree, mutation, &original);
        verdicts.push_str(&json!({"id": mutation["id"], "verdict": verdict}).to_string());
        verdicts.push('\n');
        if verdict != mutation["expect"] {
            failures.push(format!(
                "{}: got {verdict}, want {}",
                describe(),
                mutation["expect"]
            ));
        }
    }
    if let Some(out) = env::var_os("M5_MUTATION_VERDICTS") {
        fs::write(out, &verdicts).unwrap();
    }
    assert!(
        skipped.keys().all(|op| op == "symlink" || op == "fifo"),
        "{skipped:?}"
    );
    assert!(
        failures.is_empty(),
        "{} disagreements: {failures:#?}",
        failures.len()
    );
}

// ---------------------------------------------------------------------------
// Item B: the panel's provenance.

#[test]
fn a4_a_panel_without_its_opponents_or_games_is_no_pin() {
    // Item B (review item 1): round A3's fixture panel, each draft's opponents
    // or games emptied on the same accepted prep-panel evidence, is refused by
    // the pin check, which rebuilds the whole panel; B1 on it never opens.
    use super::a3_tests::{write_panel_evidence, FixtureDealer};
    use super::pr4_tests::{certified_prepared_for_run, with_entry};
    use mtg_kernel::cube_read_plan_v1::{
        to_canonical_pretty_json, verify_m5_panel_pin, PanelDocument,
    };
    let root = Scratch::new();
    let training = certified_prepared_for_run(&root.0);
    let digest = write_panel_evidence(&root.0, "v1");
    let run_dir = root.0.join("dose-m5/v1");
    let dealer = FixtureDealer::new(&root.0);
    verify_m5_panel_pin(&run_dir, &digest, &dealer.dealer()).unwrap();
    let panel_path = run_dir.join("panel/panel.json");
    let original: PanelDocument = serde_json::from_slice(&fs::read(&panel_path).unwrap()).unwrap();
    assert!(original
        .drafts
        .iter()
        .all(|draft| draft.opponents.len() == 8 && draft.games.len() == 64));
    let run = m5_args(&root.0, "m5-run", "b1");
    for emptied in ["opponents", "games"] {
        let mut edited = original.clone();
        for draft in &mut edited.drafts {
            if emptied == "opponents" {
                draft.opponents.clear();
            } else {
                draft.games.clear();
            }
        }
        let text = to_canonical_pretty_json(&edited).unwrap();
        fs::write(&panel_path, &text).unwrap();
        let pin = sha256_hex(text.as_bytes());
        let error = verify_m5_panel_pin(&run_dir, &pin, &dealer.dealer())
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("differs from its rebuild"),
            "{emptied}: {error}"
        );
        let mut pinned = training.clone();
        with_entry(
            &root.0,
            &mut pinned,
            "m5_panel",
            json!({"run": "v1", "panel_sha256": pin}),
        );
        pinned["manifest_prefix_sha256"] = training["manifest_prefix_sha256"].clone();
        let error = m5_launch(&run, &pinned).unwrap_err().to_string();
        assert!(
            error.contains("does not stand on accepted prep-panel evidence"),
            "{emptied}: {error}"
        );
    }
}

#[test]
fn a4_prep_panel_publishes_the_panel_its_accepted_execution_assembles() {
    // Item B: the pin is derived once, where prep-panel's execution is
    // accepted. The published panel is the one that execution assembles with
    // the stage's pins and the dealer's documents, and the pin is its digest;
    // publishing again writes nothing new, and a panel of other bytes is
    // never replaced.
    use super::a3_tests::{write_panel_evidence, FixtureDealer};
    use mtg_kernel::cube_read_plan_v1::{verify_m5_panel_pin, RuntimePins};
    let root = Scratch::new();
    write_panel_evidence(&root.0, "v1");
    let run_dir = root.0.join("dose-m5/v1");
    fs::remove_dir_all(run_dir.join("panel")).unwrap();
    let dealer = FixtureDealer::new(&root.0);
    let runtime = RuntimePins {
        binary: "a1".repeat(32),
        cube_list: "a2".repeat(32),
        fence_record: "a3".repeat(32),
        card_index: "a4".repeat(32),
        cube_table: "a5".repeat(32),
        pool_sha256: None,
        constants_sha256: None,
    };
    let published = m5::reads::publish_panel(&root.0, "v1", &runtime, &dealer.dealer()).unwrap();
    assert_eq!(published["path"], "dose-m5/v1/panel/panel.json");
    let pin = published["sha256"].as_str().unwrap().to_owned();
    let bytes = fs::read(run_dir.join("panel/panel.json")).unwrap();
    assert_eq!(sha256_hex(&bytes), pin);
    let panel = verify_m5_panel_pin(&run_dir, &pin, &dealer.dealer()).unwrap();
    assert_eq!(panel.pins.binary.as_deref(), Some(runtime.binary.as_str()));
    assert!(panel.drafts.iter().all(|draft| draft.opponents.len() == 8));
    // Again on the same evidence: the same bytes, nothing replaced.
    let again = m5::reads::publish_panel(&root.0, "v1", &runtime, &dealer.dealer()).unwrap();
    assert_eq!(again, published);
    // Other pins would make another panel: refused, the first one kept.
    let other = RuntimePins {
        binary: "b1".repeat(32),
        ..runtime
    };
    let error = m5::reads::publish_panel(&root.0, "v1", &other, &dealer.dealer())
        .unwrap_err()
        .to_string();
    assert!(error.contains("already holds another panel"), "{error}");
    assert_eq!(fs::read(run_dir.join("panel/panel.json")).unwrap(), bytes);
}

#[test]
#[ignore = "writes the conformance suite's prep tree: M5_CONFORMANCE_PREP_TREES=<file>"]
fn a4_write_conformance_prep_trees() {
    // Items A and B: a one-unit prep set of the `test` namespace whose one
    // execution is accepted (its request, the real prep result, its marker and
    // the receipt in the platform layout), and the fixture's dealer documents,
    // for the suite's prep_accept and panel_draft cases
    // (tools/cube_v1/tests/m5_conformance_build.py).
    use super::a3_tests::{dealer_documents, parity_manifest};
    use mtg_kernel::cube_pod_runner_v1::{ChairRole, PodPins, PodSeeds, SeatRef, SeedPart};
    use mtg_kernel::cube_read_plan_v1::{
        compute_plan_set_sha256, parse_and_validate_manifest_json, run_prep_request,
        to_canonical_pretty_json, ExecutionReason, ManifestEntry, ManifestExecutionEntry,
        ManifestUnitEntry, PlanChair, PrepExecutionEnded, PrepExecutionReceipt, PrepFamily,
        PrepOutputEntry, PrepRequest, UniformSeatFactory, READ_PLAN_SCHEMA,
    };
    let out = env::var_os("M5_CONFORMANCE_PREP_TREES").expect("M5_CONFORMANCE_PREP_TREES");
    let root = Scratch::new();
    let mut files = serde_json::Map::new();
    let mut add = |path: &str, text: &str| {
        files.insert(path.to_owned(), Value::from(text));
    };
    dealer_documents(&root.0);
    for (name, path) in [
        ("dealer-pool.json", "dealer/pool.json"),
        ("dealer-constants.json", "dealer/constants.json"),
    ] {
        add(path, &fs::read_to_string(root.0.join(name)).unwrap());
    }
    let hex = |byte: u8| format!("{byte:02x}").repeat(32);
    let set = "test/v1/fx-dose-provisional-d0-prep-panel";
    let seed = |role: &str| {
        mtg_kernel::cube_pod_runner_v1::seed(&[
            SeedPart::Str("test"),
            SeedPart::Str(role),
            SeedPart::Str("v1"),
            SeedPart::Int(0),
        ])
        .unwrap()
    };
    let request = PrepRequest {
        schema: READ_PLAN_SCHEMA.to_owned(),
        kind: "prep_request".to_owned(),
        family: PrepFamily::Dose,
        namespace: "test".to_owned(),
        run: "v1".to_owned(),
        unit: 0,
        seeds: PodSeeds::for_read(seed("draft"), seed("pod"), None, "test", "test"),
        pins: PodPins {
            binary: Some(hex(1)),
            cube_list: Some(hex(2)),
            fence_record: Some(hex(3)),
            card_index: Some(hex(4)),
            cube_table: Some(hex(5)),
        },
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
    add(&format!("{set}/requests/unit-0.json"), &request_text);
    let mut manifest = parse_and_validate_manifest_json(&parity_manifest("v1 prep-panel")).unwrap();
    manifest.namespace = "test".to_owned();
    manifest.set = "fx-dose-provisional-d0-prep-panel".to_owned();
    manifest.units = [0, 1];
    manifest.reserved = None;
    manifest.plans = vec![ManifestEntry::Unit(ManifestUnitEntry {
        unit: 0,
        file: "requests/unit-0.json".to_owned(),
        sha256: request_sha.clone(),
    })];
    manifest.plan_set_sha256 = compute_plan_set_sha256(&manifest.plans).unwrap();
    manifest.executions = vec![ManifestExecutionEntry {
        execution: 0,
        reason: ExecutionReason::First,
        expired_games: Vec::new(),
        binary: hex(6),
        platform: "test-platform-v1".to_owned(),
        claim_id: None,
    }];
    add(
        &format!("{set}/manifest.json"),
        &to_canonical_pretty_json(&manifest).unwrap(),
    );
    let pool = super::a3_tests::fixture_pool();
    let result = run_prep_request(&pool, &request, &request_sha, &UniformSeatFactory).unwrap();
    let result_text = to_canonical_pretty_json(&result).unwrap();
    let result_sha = sha256_hex(result_text.as_bytes());
    add(&format!("{set}/exec-0/prep/unit-0.json"), &result_text);
    add(
        &format!("{set}/exec-0/done/0.json"),
        &format!("{{\"unit\":0,\"files\":[{{\"file\":\"prep/unit-0.json\",\"sha256\":\"{result_sha}\"}}]}}"),
    );
    let receipt = PrepExecutionReceipt {
        execution: 0,
        plan_set_sha256: manifest.plan_set_sha256.clone(),
        binary: hex(6),
        platform: "test-platform-v1".to_owned(),
        ended: PrepExecutionEnded::Complete,
        outputs: vec![PrepOutputEntry {
            unit: 0,
            sha256: result_sha,
            status: "complete".to_owned(),
        }],
    };
    add(
        &format!("{set}/exec-0/execution.json"),
        &to_canonical_pretty_json(&receipt).unwrap(),
    );
    let doc = json!({"prep_test": {"files": files, "dirs": []}});
    fs::write(out, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
}

// ---------------------------------------------------------------------------
// Item D: one rule for a concurrent process death and watchdog expiry.

/// The rows of a ring execution 0 with watchdog halts at games 50 and 51.
fn halted_rows(root: &Path) -> Vec<m5::calibrate::CalibrationLine> {
    let (run_dir, _, _) = super::a3_tests::halted_ring(root);
    fs::read(run_dir.join("exec-0/games.jsonl"))
        .unwrap()
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| mtg_kernel::cube_training_driver_v1::strict_from_slice(line).unwrap())
        .collect()
}

#[test]
fn a4_a_ring_ends_at_its_first_event_in_game_order() {
    // Item D (review item 7, table (a)): the writer's one rule. Execution 0
    // plays through its expiries. In the rerun, the first event in logical
    // game order decides: an expiry before a death ends it at the expiry, a
    // death first ends it at the death, and a same-game tie is resolved to the
    // death (its game is cut from the rows).
    use m5::calibrate::{ring_end, Ended};
    let root = Scratch::new();
    let rows = halted_rows(&root.0);
    let halts: Vec<u64> = rows
        .iter()
        .filter(|row| row.stop_kind.as_deref() == Some("watchdog_seconds"))
        .map(|row| row.index)
        .collect();
    assert_eq!(halts, [50, 51]);
    let e0 = [50, 51];
    let hang = Some(("hang", 50));
    assert_eq!(
        ring_end(1, &rows[..61], Some(61), &e0),
        (51, Ended::WatchdogStop, hang)
    );
    assert_eq!(
        ring_end(1, &rows[..61], Some(61), &[7]),
        (51, Ended::WatchdogStop, Some(("watchdog_stop", 50)))
    );
    assert_eq!(
        ring_end(1, &rows[..40], Some(40), &e0),
        (40, Ended::Interrupted, Some(("process_death", 40)))
    );
    assert_eq!(
        ring_end(1, &rows[..51], Some(50), &e0),
        (50, Ended::Interrupted, Some(("process_death", 50)))
    );
    assert_eq!(
        ring_end(1, &rows[..51], None, &e0),
        (51, Ended::WatchdogStop, hang)
    );
    assert_eq!(
        ring_end(0, &rows[..61], Some(61), &[]),
        (61, Ended::Interrupted, Some(("process_death", 61)))
    );
    assert_eq!(
        ring_end(0, &rows, None, &[]),
        (rows.len(), Ended::Complete, None)
    );
}

#[test]
fn a4_a_rerun_that_met_an_expiry_never_ends_at_a_later_death() {
    // Item D (review item 7): the readers apply the writer's rule. The rerun's
    // rows hold its expiry at game 50, so it ended there; a stop record naming
    // a process death at game 51 instead (round A3 accepted one) is refused,
    // here as in deck_signal_summary.py's _reconcile_rerun.
    use super::pr4_tests::{
        calibrate_args, calibration_entry, calibration_plan, ring_env_seed, with_entry, RingPilot,
    };
    use m5::calibrate::{self, CalibrationExecution, CalibrationPlan, CalibrationStop, Ended};
    use mtg_kernel::cube_read_plan_v1::to_canonical_pretty_json;
    use mtg_kernel::cube_training_driver_v1::strict_from_slice;
    let root = Scratch::new();
    let (_, mut spec) = super::d9_tests::m5_certified_fixture(&root.0);
    let entry = calibration_entry(&spec, "v1");
    with_entry(&root.0, &mut spec, "m5_calibration", entry);
    let args = calibrate_args(&root.0, "v1");
    let expiring = |plan: &CalibrationPlan| RingPilot {
        ends: BTreeMap::from([(ring_env_seed(plan, 50), super::a3_tests::watchdog_end())]),
    };
    let plan = calibration_plan(&args, &spec).unwrap();
    calibrate::apply(&plan, &root.0, 1, "host-a", &expiring(&plan)).unwrap();
    drop(plan);
    let plan = calibration_plan(&args, &spec).unwrap();
    assert_eq!(plan.execution, 1);
    let receipt = calibrate::apply(&plan, &root.0, 1, "host-a", &expiring(&plan)).unwrap();
    assert_eq!(
        (
            receipt.ended,
            receipt.stop.as_deref(),
            receipt.observed_games
        ),
        (Ended::WatchdogStop, Some("hang"), 51)
    );
    let (pilot, binary) = (calibrate::pilot_info(&plan.pin), plan.binary.clone());
    drop(plan);
    let run_dir = root.0.join("m5-calibration/v1");
    calibrate::read_ring_execution(&run_dir, "v1", 1, &pilot, &binary).unwrap();
    let exec1 = run_dir.join("exec-1");
    let mut stop: CalibrationStop =
        strict_from_slice(&fs::read(exec1.join("stop.json")).unwrap()).unwrap();
    stop.kind = "process_death".to_owned();
    stop.game = 51;
    let stop_text = to_canonical_pretty_json(&stop).unwrap();
    fs::write(exec1.join("stop.json"), &stop_text).unwrap();
    let mut receipt: CalibrationExecution =
        strict_from_slice(&fs::read(exec1.join("execution.json")).unwrap()).unwrap();
    receipt.ended = Ended::Interrupted;
    receipt.stop = Some("process_death".to_owned());
    receipt.watchdog = "none".to_owned();
    receipt
        .files
        .insert("stop.json".to_owned(), sha256_hex(stop_text.as_bytes()));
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
fn a4_the_fixed_dose_panel_has_the_committed_digest() {
    // Part B (the lead's cross-language panel check, 2026-12-08 15:36Z): the
    // whole 32-unit dose-m5 panel of a fixed input hashes to the committed
    // digest, which tools/cube_v1/tests/test_m5_pr4.py's FixedPanelDigestTest
    // builds too. The input is committed files and fixed rules only: tools/w5's
    // cube dealer pool and constants; for unit u and seat s, the 45 card ids
    // from position (8u + s) * 45 (mod the number of nonbasic cards) of the
    // pool's sorted nonbasic ids, wrapping; each unit's output digest the
    // sha256 of "unit-<u>"; and fixed pins and prep set digest.
    use mtg_kernel::cube_pod_runner_v1::PodPins;
    use mtg_kernel::cube_read_plan_v1::{
        assemble_dose_panel_from, DealSources, PanelDealer, PanelPrepEvidence, PanelUnitOutput,
    };
    use mtg_kernel::cube_training_driver_v1::strict_from_slice;
    const FIXED_PANEL_SHA256: &str =
        "82cf0abc1a8be8918954691b70f99157772dff145d564d44542dd3459977d67d";
    let cube = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tools/w5/tests/fixtures/cube");
    let pool_raw = fs::read(cube.join("pool-v3.json")).unwrap();
    let constants_raw = fs::read(cube.join("constants.json")).unwrap();
    let pool: Value = strict_from_slice(&pool_raw).unwrap();
    let constants: Value = strict_from_slice(&constants_raw).unwrap();
    let mut ids: Vec<u16> = ["spells", "nonbasic_lands"]
        .iter()
        .flat_map(|key| pool[*key].as_array().unwrap())
        .map(|card| u16::try_from(card["card_id"].as_u64().unwrap()).unwrap())
        .collect();
    ids.sort_unstable();
    let pools = |unit: usize| -> Vec<Vec<u16>> {
        (0..8)
            .map(|seat| {
                let start = (unit * 8 + seat) * 45 % ids.len();
                (0..45).map(|k| ids[(start + k) % ids.len()]).collect()
            })
            .collect()
    };
    let outputs: Vec<(u64, String, Vec<Vec<u16>>)> = (0..32u64)
        .map(|unit| {
            (
                unit,
                sha256_hex(format!("unit-{unit}").as_bytes()),
                pools(unit as usize),
            )
        })
        .collect();
    let prep_set = "11".repeat(32);
    let evidence = PanelPrepEvidence {
        namespace: "dose-m5",
        run: "v1",
        units: [0, 32],
        prep_set_sha256: &prep_set,
        prep_execution: 0,
        outputs: outputs
            .iter()
            .map(|(unit, sha256, pools)| PanelUnitOutput {
                unit: *unit,
                sha256,
                pools,
            })
            .collect(),
    };
    let pins = PodPins {
        binary: Some("01".repeat(32)),
        cube_list: Some("02".repeat(32)),
        fence_record: Some("03".repeat(32)),
        card_index: Some("04".repeat(32)),
        cube_table: Some("05".repeat(32)),
    };
    let (pool_sha256, constants_sha256) = (sha256_hex(&pool_raw), sha256_hex(&constants_raw));
    let dealer = PanelDealer {
        pool: &pool,
        pool_sha256: &pool_sha256,
        constants: &constants,
        constants_sha256: &constants_sha256,
        sources: DealSources::default(),
    };
    let (panel, text) = assemble_dose_panel_from(&evidence, &pins, &dealer).unwrap();
    assert!(panel
        .drafts
        .iter()
        .all(|draft| draft.opponents.len() == 8 && draft.games.len() == 64));
    assert_eq!(sha256_hex(text.as_bytes()), FIXED_PANEL_SHA256);
}
