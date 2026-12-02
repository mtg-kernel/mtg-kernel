//! CPU placement of lag runs (L1 partition delta, revision 7, §3.2 and §5;
//! build plan M1.2): the same states and deterministic bytes under every
//! mode and two partition sets; elastic endpoints with a fast and a slow
//! helper; no open overlap on any failure path; run teardown when the run
//! thread survives each run, as in follow mode; concurrent unplaced runs
//! with no placement lock; persistent workers refused. The lag crash sweep
//! under each mode is ignored, like the sweep it reuses. On 64-bit Linux
//! these runs use the kernel's calls, and every lag point also checks each
//! registered thread's actual mask and policy.

use super::collection_policy_lag_tests::{
    after_states_v1, crash_sweep_v1, fresh_directory_v1, lag_config_v1, TIMED,
};
use super::*;
use crate::cpu_placement_v1::test_support_v1::{
    current_v1, is_receipt_path_v1, locks_taken_v1, platform_controller_v1, receipts_v1,
    with_installed_v1,
};
use crate::cpu_placement_v1::{ControllerV1, PhaseV1, PlacementModeV1};
use crate::native_expanded_training_run_v1::lag_points_for_test_v1::with_lag_points_v1;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Every placement M1.2 checks: shared, priority, and partitions with G's
/// first CPU as C and with all but G's last CPU as C. A partition needs two
/// granted CPUs.
fn placements_v1() -> Vec<(&'static str, &'static ControllerV1)> {
    let shared = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let granted = shared.sets_v1().0.count_v1();
    let mut placements = vec![
        ("shared", shared),
        (
            "priority",
            platform_controller_v1(PlacementModeV1::Priority, None).unwrap(),
        ),
    ];
    for (name, split) in [
        ("partition-first", 1),
        ("partition-last", granted.saturating_sub(1)),
    ] {
        match platform_controller_v1(PlacementModeV1::Partition, Some(split)) {
            Some(controller) => placements.push((name, controller)),
            None => eprintln!("{name} skipped: {granted} granted CPU"),
        }
    }
    placements
}

/// A partition (G's first CPU as C), or shared placement on one CPU.
fn partition_or_shared_v1() -> &'static ControllerV1 {
    platform_controller_v1(PlacementModeV1::Partition, Some(1))
        .or_else(|| platform_controller_v1(PlacementModeV1::Shared, None))
        .unwrap()
}

/// A timing document's deterministic contents (L1 pipeline design v4, §5
/// item 2): without its timing members and worker telemetry, and with only
/// the path of each pin that names a timing document or `run.json`.
fn deterministic_v1(value: &Value) -> Value {
    match value {
        Value::Object(members) => {
            let names_timed = members
                .get("path")
                .and_then(Value::as_str)
                .and_then(|path| Path::new(path).file_name()?.to_str().map(str::to_owned))
                .is_some_and(|name| name == "run.json" || TIMED.contains(&name.as_str()));
            Value::Object(
                members
                    .iter()
                    .filter(|(name, _)| {
                        !(name.ends_with("_seconds")
                            || name.ends_with("_ns")
                            || matches!(
                                name.as_str(),
                                "update_preparation"
                                    | "gae_phase_profile"
                                    | "collection_worker_timings"
                                    | "worker_timings"
                                    | "timing_scope"
                                    | "memory_scope"
                            )
                            || (names_timed && name.as_str() != "path"))
                    })
                    .map(|(name, member)| (name.clone(), deterministic_v1(member)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(deterministic_v1).collect()),
        other => other.clone(),
    }
}

/// Compares a run's files with a reference run's at the same paths: every
/// file but the lock and placement receipts byte for byte, and the timing
/// documents in their deterministic contents.
fn assert_same_files_v1(
    case: &str,
    files: &BTreeMap<PathBuf, Vec<u8>>,
    reference: &BTreeMap<PathBuf, Vec<u8>>,
) {
    let published: BTreeSet<&PathBuf> = files
        .keys()
        .filter(|path| !is_receipt_path_v1(path))
        .collect();
    assert_eq!(
        published,
        reference.keys().collect::<BTreeSet<_>>(),
        "{case}"
    );
    for (path, bytes) in files {
        let name = path.file_name().unwrap().to_str().unwrap();
        if is_receipt_path_v1(path) || name == "run.lock" {
            continue;
        }
        if TIMED.contains(&name) {
            let document: Value = serde_json::from_slice(bytes).unwrap();
            let expected: Value = serde_json::from_slice(&reference[path]).unwrap();
            assert_eq!(
                deterministic_v1(&document),
                deterministic_v1(&expected),
                "{case}: {} differs in its deterministic contents",
                path.display()
            );
        } else {
            assert!(
                bytes == &reference[path],
                "{case}: {} differs",
                path.display()
            );
        }
    }
}

/// The run's events and degradation count, by its receipt.
fn single_receipt_v1(case: &str, output: &Path) -> Value {
    let receipts = receipts_v1(output);
    assert_eq!(receipts.len(), 1, "{case}");
    let receipt = receipts.into_iter().next().unwrap();
    assert_eq!(receipt["entry"], "ordinary", "{case}");
    assert_eq!(
        receipt["degradation_events"], 0,
        "{case}: {}",
        receipt["degradations"]
    );
    receipt
}

/// Delta §5: placement changes no result. A lag run trains the same states
/// and publishes the same deterministic bytes at the same paths under every
/// mode and both partition sets as without placement, with one receipt per
/// run, naming the ordinary entry, and no degradation event.
#[test]
fn every_placement_trains_the_same_states_and_bytes_v1() {
    let base = lag_config_v1("placement-invariance", 3);
    let mut config = base.clone();
    config.output_directory = fresh_directory_v1(&base, "placed");
    let reference_directory = fresh_directory_v1(&base, "placed-reference");
    let reference = run_native_expanded_training_v1(&config, None).unwrap();
    assert_eq!(reference["complete"], true);
    fs::rename(&config.output_directory, &reference_directory).unwrap();
    let reference_files = files_under_v1(&reference_directory);
    for (name, controller) in placements_v1() {
        let result = with_installed_v1(controller, || {
            run_native_expanded_training_v1(&config, None)
        })
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(result["complete"], true, "{name}");
        assert_eq!(
            result["actual_identity"], reference["actual_identity"],
            "{name}"
        );
        assert_eq!(
            after_states_v1(&result),
            after_states_v1(&reference),
            "{name}"
        );
        assert_same_files_v1(
            name,
            &files_under_v1(&config.output_directory),
            &reference_files,
        );
        let receipt = single_receipt_v1(name, &config.output_directory);
        assert_eq!(receipt["mode"], json!(controller.mode_v1()), "{name}");
        assert_eq!(receipt["completed_iterations"], 3, "{name}");
        assert!(controller.attached_v1().is_none(), "{name}");
        fs::remove_dir_all(&config.output_directory).unwrap();
    }
    fs::remove_dir_all(&reference_directory).unwrap();
}

/// Lag points seen so far, for a run thread and a helper to wait on each other.
#[derive(Default)]
struct SeenV1 {
    points: Mutex<Vec<LagPointV1>>,
    changed: Condvar,
}

impl SeenV1 {
    fn mark_v1(&self, point: LagPointV1) {
        self.points
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(point);
        self.changed.notify_all();
    }

    fn wait_v1(&self, point: LagPointV1) {
        let started = Instant::now();
        let mut points = self.points.lock().unwrap_or_else(PoisonError::into_inner);
        while !points.contains(&point) {
            assert!(
                started.elapsed() < Duration::from_secs(300),
                "never reached {point:?}"
            );
            points = self
                .changed
                .wait_timeout(points, Duration::from_millis(100))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

fn wait_for_v1(condition: impl Fn() -> bool, what: &str) {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed() < Duration::from_secs(300),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Every registered thread is where its expectation says, and in the solo
/// phase every expectation is G.
fn assert_placed_v1(controller: &ControllerV1, at: &str) {
    let mismatches = controller.mismatches_for_test_v1();
    assert!(mismatches.is_empty(), "{at}: {mismatches:?}");
    if controller.phase_v1() == PhaseV1::Solo {
        let (granted, _, _) = controller.sets_v1();
        for (tid, role, batch, expected) in controller.registered_v1() {
            assert_eq!(
                expected.mask, granted,
                "{at}: {tid} {role:?} {batch:?} is not on G"
            );
        }
    }
}

/// Elastic endpoints (delta §3.2, M1.2): with a fast helper, whose
/// collection ends before the update starts, the helper closes each overlap
/// and the update runs on G; with a slow helper, whose collection ends long
/// after its update, the commit closes it and the collection takes G. No
/// overlap ends with a thread on L, the run thread is on G after every join,
/// and every lag point finds each registered thread where its expectation
/// says.
#[test]
fn elastic_endpoints_hold_with_a_fast_and_a_slow_helper_v1() {
    for case in ["fast", "slow"] {
        let controller = partition_or_shared_v1();
        let mut config = lag_config_v1(&format!("placement-{case}-helper"), 3);
        config.output_directory = fresh_directory_v1(&config, &format!("placed-{case}"));
        let seen = Arc::new(SeenV1::default());
        let hook = {
            let seen = Arc::clone(&seen);
            move |point: LagPointV1| -> Result<(), String> {
                assert_placed_v1(controller, &format!("{case} {point:?}"));
                match (case, point) {
                    ("fast", LagPointV1::HelperCollected(_)) => seen.mark_v1(point),
                    ("fast", LagPointV1::UpdateStarting(index)) if index + 1 < 3 => {
                        seen.wait_v1(LagPointV1::HelperCollected(index + 1));
                        wait_for_v1(
                            || controller.phase_v1() == PhaseV1::Solo,
                            "the helper's close",
                        );
                        assert_placed_v1(controller, &format!("fast update {index}"));
                    }
                    ("slow", LagPointV1::HelperCollected(batch)) => {
                        seen.wait_v1(LagPointV1::Committed(batch - 1));
                    }
                    ("slow", LagPointV1::Committed(index)) => {
                        assert_eq!(controller.phase_v1(), PhaseV1::Solo, "slow commit {index}");
                        seen.mark_v1(point);
                    }
                    _ => {}
                }
                Ok(())
            }
        };
        let result = with_lag_points_v1(&config.output_directory, hook, || {
            with_installed_v1(controller, || {
                run_native_expanded_training_v1(&config, None)
            })
        })
        .unwrap();
        assert_eq!(result["complete"], true, "{case}");
        let generation = single_receipt_v1(case, &config.output_directory)["run_generation"]
            .as_u64()
            .unwrap();
        let history = controller.run_history_v1(generation);
        let closes: Vec<&Value> = history
            .iter()
            .filter(|event| event.kind == "close_overlap")
            .map(|event| &event.detail)
            .collect();
        let expected_cause = if case == "fast" {
            "collected"
        } else {
            "committed"
        };
        assert_eq!(closes.len(), 2, "{case}");
        for close in &closes {
            assert_eq!(close["cause"], expected_cause, "{case}: {close}");
        }
        let opens = history
            .iter()
            .filter(|event| event.kind == "open_overlap")
            .count();
        let rejoins = history
            .iter()
            .filter(|event| event.kind == "rejoin")
            .count();
        assert_eq!((opens, rejoins), (2, 2), "{case}");
        assert!(controller.attached_v1().is_none(), "{case}");
        fs::remove_dir_all(&config.output_directory).unwrap();
    }
}

/// Cleanup on every path (M1.2): a failed helper spawn after the overlap
/// opened, a helper panic and an early update error each fail the run and
/// leave no open epoch, the run detached and the run thread on G.
#[test]
fn every_failure_path_leaves_no_open_overlap_v1() {
    for (case, failing) in [
        ("spawn failure", LagPointV1::HelperSpawn(1)),
        ("helper panic", LagPointV1::HelperCollected(1)),
        ("update error", LagPointV1::UpdateStarting(1)),
    ] {
        let controller = partition_or_shared_v1();
        let mut config = lag_config_v1("placement-cleanup", 3);
        config.output_directory =
            fresh_directory_v1(&config, &format!("placed-{}", case.replace(' ', "-")));
        let hook = move |point: LagPointV1| -> Result<(), String> {
            if point != failing {
                return Ok(());
            }
            if case == "helper panic" {
                panic!("planned helper panic");
            }
            Err(format!("planned {case}"))
        };
        let error = with_lag_points_v1(&config.output_directory, hook, || {
            with_installed_v1(controller, || {
                run_native_expanded_training_v1(&config, None)
            })
        })
        .unwrap_err();
        let expected = if case == "helper panic" {
            "the next batch's collection panicked".to_owned()
        } else {
            format!("planned {case}")
        };
        assert!(error.contains(&expected), "{case}: {error}");
        assert_eq!(controller.phase_v1(), PhaseV1::Solo, "{case}");
        assert!(controller.attached_v1().is_none(), "{case}");
        assert!(controller.registered_v1().is_empty(), "{case}");
        let os = controller.os_v1();
        assert_eq!(
            os.mask_v1(os.tid_v1()).unwrap(),
            controller.sets_v1().0,
            "{case}"
        );
        let receipt = single_receipt_v1(case, &config.output_directory);
        assert!(
            receipt["error"].as_str().unwrap().contains(&expected),
            "{case}"
        );
        let history = controller.run_history_v1(receipt["run_generation"].as_u64().unwrap());
        let count = |kind: &str| history.iter().filter(|event| event.kind == kind).count();
        assert_eq!(count("open_overlap"), count("close_overlap"), "{case}");
        assert_eq!(count("open_overlap"), count("rejoin"), "{case}");
        fs::remove_dir_all(&config.output_directory).unwrap();
    }
}

/// Teardown when the run thread survives each run, as in follow mode
/// (M1.2): each run detaches with its helpers drained and no entry left,
/// and the next run attaches on an empty registry.
#[test]
fn a_surviving_run_thread_detaches_and_attaches_each_run_v1() {
    let controller = partition_or_shared_v1();
    let mut generations = Vec::new();
    for segment in 0..3 {
        let mut config = lag_config_v1(&format!("placement-follow-{segment}"), 2);
        config.output_directory = fresh_directory_v1(&config, &format!("placed-follow-{segment}"));
        let result = with_installed_v1(controller, || {
            run_native_expanded_training_v1(&config, None)
        })
        .unwrap();
        assert_eq!(result["complete"], true);
        assert!(controller.attached_v1().is_none());
        assert!(controller.registered_v1().is_empty());
        assert_eq!(controller.reserved_helpers_v1(), 0);
        assert!(current_v1().is_none());
        let receipt = single_receipt_v1("follow", &config.output_directory);
        generations.push(receipt["run_generation"].as_u64().unwrap());
        fs::remove_dir_all(&config.output_directory).unwrap();
    }
    assert!(
        generations.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{generations:?}"
    );
    for generation in generations {
        let history = controller.run_history_v1(generation);
        assert_eq!(history.first().map(|event| event.kind), Some("attach"));
        assert_eq!(history.last().map(|event| event.kind), Some("detach"));
        assert!(
            !history.iter().any(|event| event.degradation),
            "{generation}"
        );
    }
}

/// Disabled placement (M1.2): two unplaced lag runs at separate roots run
/// concurrently in one process, with no admission, no receipt and no
/// placement lock on their threads.
#[test]
fn concurrent_unplaced_runs_take_no_placement_lock_v1() {
    let runs: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|name| {
            let mut config = lag_config_v1(&format!("placement-off-{name}"), 2);
            config.output_directory = fresh_directory_v1(&config, &format!("unplaced-{name}"));
            std::thread::spawn(move || {
                let result = run_native_expanded_training_v1(&config, None);
                (config, result, locks_taken_v1(), current_v1())
            })
        })
        .collect();
    for run in runs {
        let (config, result, locks, current) = run.join().unwrap();
        assert_eq!(result.unwrap()["complete"], true);
        assert_eq!(locks, 0);
        assert!(current.is_none());
        assert!(receipts_v1(&config.output_directory).is_empty());
        fs::remove_dir_all(&config.output_directory).unwrap();
    }
}

/// Persistent workers' placement is a later milestone (M1.1b, v4 M2): with
/// placement installed, a run with persistent actors is refused before
/// anything is read or written.
#[test]
fn placement_refuses_persistent_workers_before_any_input_v1() {
    let controller = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let mut config = lag_config_v1("placement-persistent", 2);
    config.collection_policy_lag_v1 = 0;
    config.output_directory = fresh_directory_v1(&config, "placed-persistent");
    let mut workers = PersistentWorkersV1::new(2, 2).unwrap();
    let error = with_installed_v1(controller, || {
        run_with_persistent_workers_v1(&config, None, Some(&mut workers))
    })
    .unwrap_err();
    assert_eq!(
        error,
        "cpu placement is not available with persistent actors"
    );
    assert!(!config.output_directory.exists());
    assert!(controller.attached_v1().is_none());
    assert!(controller.history_v1().is_empty());
}

/// The lag crash sweep (`crash_sweep_v1`) under each placement: every crash
/// leaves only the uninterrupted run's files and bytes, and every resume
/// reaches its final state.
#[test]
#[ignore = "slow: the lag crash sweep once per placement; run before shipping a placement change"]
fn a_crashed_placed_lag_run_resumes_to_the_uninterrupted_result_v1() {
    for (name, controller) in placements_v1() {
        with_installed_v1(controller, || {
            crash_sweep_v1(&format!("lag-crash-placed-{name}"))
        });
        assert!(controller.attached_v1().is_none(), "{name}");
    }
}
