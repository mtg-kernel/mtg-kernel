//! M5 PR4 round A3 lib tests, through interfaces that already existed at
//! 1d76a310d (so each also runs there, where it fails): the one execution-state
//! classification (item 1), a typed exit without its report and a recovered pod
//! checked against its plan before any evidence is removed (item 2), checked
//! accumulation (item 5) and the publisher's two-name debris (item 6). The
//! generator of the conformance suite's execution trees (item 3) is here too,
//! ignored: it writes trees for `m5_conformance_cases.json`.

use super::m5_tests::{
    aa_plan, joined, pin_hex, pool, real_journal, supervise, verification, write_set, FixturePilot,
    JournalWorker, Scratch, M5,
};
use super::*;
use serde_json::json;

/// The set's standing as JSON (the same at both heads' interfaces).
fn standing(set_dir: &Path) -> Value {
    serde_json::to_value(m5_read_status(set_dir).unwrap()).unwrap()
}

/// The set's restart history under the dose-m5 rule.
fn m5_history(set_dir: &Path) -> D8SetStatus {
    let mut manifest = parse_and_validate_manifest_json(
        &fs::read_to_string(set_dir.join("manifest.json")).unwrap(),
    )
    .unwrap();
    manifest.namespace = "dose-m5".to_owned();
    d8_set_status(set_dir, &manifest).unwrap()
}

fn natural_worker<'a>(pool: &'a CubePool, pilot: &'a FixturePilot) -> JournalWorker<'a> {
    JournalWorker {
        pool,
        pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    }
}

/// Appends the watchdog rerun's manifest entry (execution 0's expired games).
fn declare_rerun(set_dir: &Path, expired: Vec<[u64; 2]>) {
    let path = set_dir.join("manifest.json");
    let mut manifest =
        parse_and_validate_manifest_json(&fs::read_to_string(&path).unwrap()).unwrap();
    manifest.executions.push(ManifestExecutionEntry {
        execution: 1,
        reason: ExecutionReason::WatchdogRerun,
        expired_games: expired,
        binary: pin_hex(0x11),
        platform: "test-platform-v1".to_owned(),
        claim_id: None,
    });
    fs::write(&path, to_canonical_pretty_json(&manifest).unwrap()).unwrap();
}

fn supervise_rerun(
    set_dir: &Path,
    pool: &CubePool,
    worker: &dyn PodWorkerLauncher,
) -> Result<PlanExecutionReceipt, PodRunnerError> {
    supervise_plan_set_execution_with_window(
        pool,
        set_dir,
        1,
        &UniformSeatFactory,
        &verification(),
        worker,
        M5,
        None,
    )
}

#[test]
fn a3_an_empty_attempt_folder_is_evidence_that_its_execution_started() {
    // Item 1 (review item 1): a crash after creating an attempt folder and
    // before its first file leaves it empty. It is evidence: the execution
    // never replays as itself, it stands void (unpublished), and history
    // reads it as an interruption.
    for folder in ["exec-0", ".supervisor-exec-0"] {
        let scratch = Scratch::new("a3-empty-attempt");
        let set_dir = scratch.0.join("test/v1/fixed");
        write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
        fs::create_dir_all(set_dir.join(folder)).unwrap();
        let pool = pool();
        let pilot = FixturePilot::natural();
        let error = supervise(&set_dir, &pool, &natural_worker(&pool, &pilot), None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("already started"), "{folder}: {error}");
        assert!(!set_dir.join("exec-0/execution.json").exists(), "{folder}");
        assert_eq!(
            standing(&set_dir),
            json!({"standing": "void", "execution": 0, "cause": "unpublished"}),
            "{folder}"
        );
        assert_eq!(m5_history(&set_dir), D8SetStatus::Interrupted, "{folder}");
    }
}

#[test]
fn a3_a_declared_rerun_is_pending_everywhere_and_a_started_one_is_void() {
    // Item 1 (review item 3): execution 0 completed with a watchdog halt. A
    // rerun declared in the manifest but not started is pending in reporting
    // and in history alike; once its attempt folder exists it is void
    // (unpublished) in both, and it never replays.
    let scratch = Scratch::new("a3-declared-rerun");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let expiring = FixturePilot {
        watchdog_episode: Some(plans[0].games[1].episode),
        ..FixturePilot::natural()
    };
    let e0 = supervise(&set_dir, &pool, &natural_worker(&pool, &expiring), None).unwrap();
    let expired = receipt_watchdogs(&set_dir, &e0).unwrap();
    assert!(!expired.is_empty());
    declare_rerun(&set_dir, expired.clone());
    // History first: 1d76a310d called a declared, unstarted rerun interrupted.
    assert_eq!(m5_history(&set_dir), D8SetStatus::Pending);
    assert_eq!(
        standing(&set_dir),
        json!({"standing": "pending", "execution": 1, "expired_games": expired})
    );
    fs::create_dir_all(set_dir.join("exec-1")).unwrap();
    assert_eq!(m5_history(&set_dir), D8SetStatus::Interrupted);
    assert_eq!(
        standing(&set_dir),
        json!({"standing": "void", "execution": 1, "cause": "unpublished"})
    );
    let natural = FixturePilot::natural();
    assert!(supervise_rerun(&set_dir, &pool, &natural_worker(&pool, &natural)).is_err());
    assert!(!set_dir.join("exec-1/execution.json").exists());
}

#[test]
fn a3_a_typed_exit_stays_typed_without_its_report() {
    // Item 2 (review item 2): a worker that exits with the typed status but
    // could not write its report is a typed failure, never a process death:
    // nothing is finalized or published, and every file is kept.
    let scratch = Scratch::new("a3-typed-no-report");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let launcher = CommandPodWorkerLauncher::new(|_, _, _, _, _| {
        let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args(["-c", "import sys; sys.exit(3)"]);
        command
    });
    let error = supervise_plan_set_execution_with_window(
        &pool,
        &set_dir,
        0,
        &UniformSeatFactory,
        &verification(),
        &launcher,
        M5,
        None,
    )
    .unwrap_err()
    .to_string();
    assert!(error.contains("typed failure status"), "{error}");
    assert!(!set_dir.join("exec-0/records/pod-0.json").exists());
    assert!(!set_dir.join("exec-0/execution.json").exists());
}

/// A worker that dies after journaling the games of a plan with other game
/// seeds (the same pod and games, so its journal parses and finalizes), and
/// leaves a partial record.
struct ForeignJournalWorker<'a> {
    pool: &'a CubePool,
}

impl PodWorkerLauncher for ForeignJournalWorker<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn run_pod(
        &self,
        plan: &ReadPlanV1,
        _: &Path,
        record_path: &Path,
        _: &Path,
        journal_path: &Path,
        _: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        let mut foreign = plan.clone();
        for game in &mut foreign.games {
            game.game_seed ^= 0x5a5a;
        }
        let lines = real_journal(journal_path.parent().unwrap(), self.pool, &foreign, M5);
        fs::write(journal_path, joined(&lines[..4])).unwrap();
        fs::write(record_path, b"{\"partial\":").unwrap();
        Ok(SupervisedPodOutcome::ProcessDied {
            reason: "simulated death".to_owned(),
        })
    }
}

#[test]
fn a3_a_recovered_pod_meets_its_plan_before_any_evidence_is_removed() {
    // Item 2 (review item 2): a parseable journal of other game seeds is
    // checked against the supervisor's plan, in memory, before the partial
    // record is removed; it is refused and every file stays.
    let scratch = Scratch::new("a3-foreign-journal");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let error = supervise(&set_dir, &pool, &ForeignJournalWorker { pool: &pool }, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("game_seed"), "{error}");
    assert_eq!(
        fs::read(set_dir.join("exec-0/records/pod-0.json")).unwrap(),
        b"{\"partial\":"
    );
    assert!(set_dir
        .join(".supervisor-exec-0/pod-0.journal.jsonl")
        .exists());
    assert!(!set_dir.join("exec-0/execution.json").exists());
}

#[test]
fn a3_the_publishers_two_name_state_is_its_known_debris() {
    // Item 6 (review item 8): a crash between the publisher's link and its
    // staging removal leaves the complete receipt and its staging name. That
    // is known debris: acceptance, the standing and the rerun's preflight read
    // the receipt; any other extra name is still refused.
    let scratch = Scratch::new("a3-debris");
    let set_dir = scratch.0.join("test/v1/fixed");
    let plans = [aa_plan(0, 0), aa_plan(0, 1)];
    write_set(&set_dir, &plans);
    let pool = pool();
    let expiring = FixturePilot {
        watchdog_episode: Some(plans[0].games[1].episode),
        ..FixturePilot::natural()
    };
    let e0 = supervise(&set_dir, &pool, &natural_worker(&pool, &expiring), None).unwrap();
    let exec0 = set_dir.join("exec-0");
    fs::copy(
        exec0.join("execution.json"),
        exec0.join(".execution.json.tmp-77-0"),
    )
    .unwrap();
    accept_m5_plan_execution(&set_dir, 0, M5).unwrap();
    let expired = receipt_watchdogs(&set_dir, &e0).unwrap();
    declare_rerun(&set_dir, expired);
    let natural = FixturePilot::natural();
    let e1 = supervise_rerun(&set_dir, &pool, &natural_worker(&pool, &natural)).unwrap();
    assert_eq!(e1.ended, PlanExecutionEnded::Complete);
    assert_eq!(
        standing(&set_dir),
        json!({"standing": "read", "execution": 1})
    );
    // A name the publisher never stages is still a forbidden extra file.
    fs::write(exec0.join(".execution.json.tmp-x"), b"{}").unwrap();
    assert!(accept_m5_plan_execution(&set_dir, 0, M5).is_err());
}

#[test]
fn a3_the_sidecar_sum_is_checked() {
    // Item 5 (review item 7): counts whose sum overflows u64 disagree with
    // the record; they never panic or wrap into agreement.
    let scratch = Scratch::new("a3-checked-sum");
    let set_dir = scratch.0.join("test/v1/fixed");
    write_set(&set_dir, &[aa_plan(0, 0), aa_plan(0, 1)]);
    let pool = pool();
    let pilot = FixturePilot::natural();
    supervise(&set_dir, &pool, &natural_worker(&pool, &pilot), None).unwrap();
    let exec_dir = set_dir.join("exec-0");
    let path = read_pilot_path_path(&exec_dir, 0);
    let mut sidecar: ReadPilotPathSidecar =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    sidecar.chosen_by_card = BTreeMap::from([("7".to_owned(), u64::MAX), ("8".to_owned(), 1)]);
    // The wrapped sum plus chosen_null, so a wrapping reader would agree.
    sidecar.sampled_decisions = sidecar.chosen_null;
    fs::write(&path, to_canonical_pretty_json(&sidecar).unwrap()).unwrap();
    let record = fs::read(exec_dir.join("records/pod-0.json")).unwrap();
    assert!(validate_read_pod_pair(&exec_dir, 0, &record, 16).is_err());
}

/// Item 3: writes the conformance suite's execution trees (run with
/// `M5_CONFORMANCE_TREES=<file>` and `--ignored`): real fixture executions of
/// a one-pod test set, in every execution state the classification names.
#[test]
#[ignore = "generator for tests/fixtures/cube_v1/m5_conformance_cases.json"]
fn a3_write_conformance_plan_trees() {
    let Ok(out) = std::env::var("M5_CONFORMANCE_TREES") else {
        return;
    };
    let pool = pool();
    let plans = [aa_plan(0, 0)];
    let natural = FixturePilot::natural();
    let expiring = |game: usize| FixturePilot {
        watchdog_episode: Some(plans[0].games[game].episode),
        ..FixturePilot::natural()
    };
    let mut trees = serde_json::Map::new();
    let mut record = |name: &str, root: &Path| {
        trees.insert(name.to_owned(), dump_tree(root));
    };
    // Execution 0: declared only, published, voided by a halt, interrupted by
    // a death, and voided by its window's firing.
    let declared = Scratch::new("a3-gen-declared");
    write_set(&declared.0.join("test/v1/fixed"), &plans);
    record("declared", &declared.0);
    let clean = Scratch::new("a3-gen-clean");
    let set = clean.0.join("test/v1/fixed");
    write_set(&set, &plans);
    supervise(&set, &pool, &natural_worker(&pool, &natural), None).unwrap();
    record("published", &clean.0);
    let halted = Scratch::new("a3-gen-halted");
    let set = halted.0.join("test/v1/fixed");
    write_set(&set, &plans);
    let e0 = supervise(&set, &pool, &natural_worker(&pool, &expiring(1)), None).unwrap();
    let expired = receipt_watchdogs(&set, &e0).unwrap();
    record("halted", &halted.0);
    let died = Scratch::new("a3-gen-died");
    let set = died.0.join("test/v1/fixed");
    write_set(&set, &plans);
    supervise(
        &set,
        &pool,
        &JournalWorker {
            pool: &pool,
            pilot: &natural,
            die_after: BTreeMap::from([(0, 3)]),
            drop_sidecar: None,
        },
        None,
    )
    .unwrap();
    record("died", &died.0);
    let fired = Scratch::new("a3-gen-fired");
    let set = fired.0.join("test/v1/fixed");
    write_set(&set, &plans);
    let halting = FixturePilot {
        halt_episodes: plans[0].games[..6]
            .iter()
            .map(|game| game.episode)
            .collect(),
        ..FixturePilot::natural()
    };
    supervise(
        &set,
        &pool,
        &natural_worker(&pool, &halting),
        Some(ReadWindow::for_test(32, &[("known", 5, 2000)])),
    )
    .unwrap();
    record("fired", &fired.0);
    // The rerun after the halt: published, a hang on the same game, and an
    // expiry on another game.
    for (name, pilot) in [
        ("rerun_published", FixturePilot::natural()),
        ("rerun_hang", expiring(1)),
        ("rerun_other_game", expiring(3)),
    ] {
        let rerun = Scratch::new("a3-gen-rerun");
        let set = rerun.0.join("test/v1/fixed");
        write_set(&set, &plans);
        supervise(&set, &pool, &natural_worker(&pool, &expiring(1)), None).unwrap();
        declare_rerun(&set, expired.clone());
        supervise_rerun(&set, &pool, &natural_worker(&pool, &pilot)).unwrap();
        record(name, &rerun.0);
    }
    fs::write(out, serde_json::to_string(&trees).unwrap()).unwrap();
}

/// A store tree as `{"files": {path: text}, "dirs": [empty folders]}`.
pub(super) fn dump_tree(root: &Path) -> Value {
    fn walk(
        root: &Path,
        dir: &Path,
        files: &mut serde_json::Map<String, Value>,
        dirs: &mut Vec<Value>,
    ) {
        let mut entries: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        if entries.is_empty() && dir != root {
            dirs.push(Value::from(relative(root, dir)));
        }
        for path in entries {
            if path.is_dir() {
                walk(root, &path, files, dirs);
            } else {
                files.insert(
                    relative(root, &path),
                    Value::from(fs::read_to_string(&path).unwrap()),
                );
            }
        }
    }
    fn relative(root: &Path, path: &Path) -> String {
        path.strip_prefix(root)
            .unwrap()
            .components()
            .map(|part| part.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/")
    }
    let mut files = serde_json::Map::new();
    let mut dirs = Vec::new();
    walk(root, root, &mut files, &mut dirs);
    json!({"files": files, "dirs": dirs})
}
