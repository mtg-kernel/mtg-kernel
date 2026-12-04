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
    after_states_v1, assert_receipts_v1, crash_sweep_v1, fresh_directory_v1, lag_config_v1, TIMED,
};
use super::*;
use crate::cpu_placement_v1::test_support_v1::{
    current_v1, is_receipt_path_v1, locks_taken_v1, on_stale_thread_v1, platform_controller_v1,
    platform_granted_v1, platform_partition_controller_v1, receipts_v1, with_installed_v1,
};
use crate::cpu_placement_v1::{
    ControllerV1, CpuSetV1, HookCallV1, HookPointV1, PhaseV1, PlacementModeV1, REFUSED_WORKER_V1,
};
use crate::native_expanded_training_run_v1::lag_points_for_test_v1::with_lag_points_v1;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// Every placement M1.2 checks: shared, priority, and two partitions with C
/// and L swapped ([`partitions_for_v1`]). A qualifying result needs both
/// partitions, so fewer than two granted CPUs are refused.
fn placements_v1() -> Vec<(&'static str, &'static ControllerV1)> {
    let mut placements = vec![
        (
            "shared",
            platform_controller_v1(PlacementModeV1::Shared, None).unwrap(),
        ),
        (
            "priority",
            platform_controller_v1(PlacementModeV1::Priority, None).unwrap(),
        ),
    ];
    let partitions = partitions_for_v1(&platform_granted_v1());
    for (name, (collection, learner)) in ["partition-c-first", "partition-l-first"]
        .into_iter()
        .zip(partitions)
    {
        placements.push((name, platform_partition_controller_v1(collection, learner)));
    }
    placements
}

/// A partition with G's first CPU as C, refused on one granted CPU.
fn partition_v1() -> &'static ControllerV1 {
    platform_controller_v1(PlacementModeV1::Partition, Some(1))
        .expect("a partition needs two granted CPUs")
}

/// Compare timing documents' deterministic contents (v4 ?5 item 2). The
/// duration fields, worker telemetry and opponent cache accounting can vary
/// with scheduling. A validated pin of a timing document or run.json can
/// also differ in its hash across stores, but its path still has to match.
fn deterministic_v1(value: &Value) -> Value {
    match value {
        Value::Object(members) => {
            let names_timed = members
                .get("path")
                .and_then(Value::as_str)
                .and_then(|path| Path::new(path).file_name()?.to_str())
                .is_some_and(|name| name == "run.json" || TIMED.contains(&name));
            Value::Object(
                members
                    .iter()
                    .filter(|(name, _)| {
                        !(name.ends_with("_seconds")
                            || name.ends_with("_ns")
                            || matches!(
                                name.as_str(),
                                "collection_worker_timings"
                                    | "worker_timings"
                                    | "opponent_cache_hits"
                            )
                            || (names_timed && name.as_str() == "sha256"))
                    })
                    .map(|(name, member)| (name.clone(), deterministic_v1(member)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(deterministic_v1).collect()),
        other => other.clone(),
    }
}

/// A file's JSON record: the file itself, or a sealed record's contents
/// (`record_envelope_v1`). None for any other file (a binary checkpoint).
fn json_record_v1(bytes: &[u8]) -> Option<Value> {
    serde_json::from_slice(bytes).ok().or_else(|| {
        let record =
            crate::expanded_deck_training_v1::record_envelope_v1::open_v1(bytes, ARTIFACT_CAP)
                .ok()?;
        serde_json::from_slice(&record).ok()
    })
}

/// The fixture's documents use PinnedFileV1 for objects with either pin
/// member. A missing or malformed member must fail before normalization.
/// PinnedFileV1 denies unknown fields, including nested pin objects.
fn pins_in_v1(case: &str, value: &Value, pins: &mut Vec<PinnedFileV1>) {
    match value {
        Value::Object(members)
            if members.contains_key("path") || members.contains_key("sha256") =>
        {
            pins.push(
                serde_json::from_value(value.clone())
                    .unwrap_or_else(|error| panic!("{case}: malformed file pin {value}: {error}")),
            );
        }
        Value::Object(members) => {
            for member in members.values() {
                pins_in_v1(case, member, pins);
            }
        }
        Value::Array(items) => {
            for item in items {
                pins_in_v1(case, item, pins);
            }
        }
        _ => {}
    }
}

/// Resolve produced pins from the snapshot taken at the known logical root,
/// even if the reference has since been moved. The config supplies the only
/// pins that can be read from outside the store.
fn assert_pins_resolve_v1(
    case: &str,
    root: &Path,
    inputs: &[PinnedFileV1],
    files: &BTreeMap<PathBuf, Vec<u8>>,
) {
    for (document, bytes) in files {
        if is_receipt_path_v1(document) {
            continue;
        }
        let Some(value) = json_record_v1(bytes) else {
            continue;
        };
        let mut pins = Vec::new();
        pins_in_v1(
            &format!("{case}, {}", document.display()),
            &value,
            &mut pins,
        );
        for pin in pins {
            let path = &pin.path;
            let actual = if let Ok(relative) = path.strip_prefix(root) {
                let bytes = files.get(relative).unwrap_or_else(|| {
                    panic!("{case}: pin {} names no file of its store", path.display())
                });
                digest(bytes)
            } else {
                assert!(
                    inputs.contains(&pin),
                    "{case}: pin {} is outside its store and is not a declared input",
                    path.display()
                );
                digest(&fs::read(path).unwrap_or_else(|error| {
                    panic!("{case}: declared input {}: {error}", path.display())
                }))
            };
            assert_eq!(
                actual,
                pin.sha256,
                "{case}: pin {} does not resolve",
                path.display()
            );
        }
    }
}

/// Compares a run's files with a reference run's at the same paths (v4 §5
/// items 2 and 4): first every pin of each store resolves within that store;
/// then every file but the lock and placement receipts matches byte for
/// byte, and the timing documents in their deterministic contents.
fn assert_same_files_v1(
    case: &str,
    root: &Path,
    inputs: &[PinnedFileV1],
    files: &BTreeMap<PathBuf, Vec<u8>>,
    reference: &BTreeMap<PathBuf, Vec<u8>>,
) {
    assert_pins_resolve_v1(&format!("{case}, candidate"), root, inputs, files);
    assert_pins_resolve_v1(&format!("{case}, reference"), root, inputs, reference);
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
    // The reference's states are read from its own store, before the rename
    // that frees its paths for the candidates (review round 1, finding 3).
    let reference_states = after_states_v1(&reference);
    fs::rename(&config.output_directory, &reference_directory).unwrap();
    let reference_files = files_under_v1(&reference_directory);
    let mut inputs = Vec::new();
    pins_in_v1("configured inputs", &value(&config).unwrap(), &mut inputs);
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
        assert_eq!(after_states_v1(&result), reference_states, "{name}");
        assert_same_files_v1(
            name,
            &config.output_directory,
            &inputs,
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
        let controller = partition_v1();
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
        let controller = partition_v1();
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
    let controller = partition_v1();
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

/// The two partitions M1.2 checks on the granted CPUs, as (C, L): G's first
/// CPU as C and the rest as L, then the same two sets swapped, so that the
/// two assignments differ on any G of two or more CPUs (review round 1,
/// finding 4). One granted CPU is refused, not dropped.
fn partitions_for_v1(granted: &CpuSetV1) -> Vec<(CpuSetV1, CpuSetV1)> {
    let cpus: Vec<usize> = granted.cpus_v1().collect();
    assert!(
        cpus.len() >= 2,
        "a qualifying result needs two partitions, on two or more granted CPUs; {} granted",
        cpus.len()
    );
    let first = CpuSetV1::of_v1([cpus[0]]).unwrap();
    let rest = CpuSetV1::of_v1(cpus[1..].iter().copied()).unwrap();
    vec![(first, rest), (rest, first)]
}

/// A qualifying result needs two distinct partitions (review round 1,
/// finding 4): C and L swapped, so that on two granted CPUs the two
/// partitions still differ; one granted CPU is refused rather than silently
/// dropped.
#[test]
fn the_partitions_are_two_distinct_swapped_assignments_v1() {
    for list in ["0-1", "0-7", "2,5,9"] {
        let granted = CpuSetV1::parse_v1(list).unwrap();
        let partitions = partitions_for_v1(&granted);
        assert_eq!(partitions.len(), 2, "{list}");
        assert_ne!(partitions[0], partitions[1], "{list}");
        assert_eq!(
            (partitions[1].0, partitions[1].1),
            (partitions[0].1, partitions[0].0),
            "{list}: C and L swapped"
        );
        for (collection, learner) in &partitions {
            assert!(
                !collection.is_empty_v1() && !learner.is_empty_v1(),
                "{list}"
            );
            assert!(collection.intersection_v1(learner).is_empty_v1(), "{list}");
            assert_eq!(collection.union_v1(learner), granted, "{list}");
        }
    }
    let one = CpuSetV1::parse_v1("3").unwrap();
    assert!(
        std::panic::catch_unwind(|| partitions_for_v1(&one)).is_err(),
        "one granted CPU is refused"
    );
}

/// The identity gate compares every deterministic member of a timing
/// document (v4 §5 item 2; review round 1, finding 3): only timings and
/// worker telemetry are dropped, so `update_preparation`'s schema, worker
/// counts and bounds are compared.
#[test]
fn the_identity_gate_keeps_the_deterministic_preparation_members_v1() {
    let document = |schema: &str, workers: u64, seconds: f64| {
        json!({"complete": true,
            "update_preparation": {"schema": schema, "requested_workers": workers,
                "started_workers": workers, "physical_group_jobs": 4,
                "max_decoded_tensor_bytes": 1024, "parallel_replay_seconds": seconds,
                "worker_timings": [{"worker": 0, "busy_wall_seconds": seconds}]},
            "update_elapsed_seconds": seconds})
    };
    let ordered = "mtg-kernel-ordered-update-preparation/v1";
    let reference = deterministic_v1(&document(ordered, 2, 0.5));
    // Timings and worker telemetry are not compared.
    assert_eq!(deterministic_v1(&document(ordered, 2, 9.25)), reference);
    // Every other member is.
    for (case, other) in [
        (
            "schema",
            document("mtg-kernel-staged-update-preparation/v1", 2, 0.5),
        ),
        ("workers", document(ordered, 3, 0.5)),
    ] {
        assert_ne!(deterministic_v1(&other), reference, "{case}");
    }
}

/// The identity gate resolves within each store the pins it leaves out of
/// the comparison across stores (v4 §5 item 4; review round 1, finding 3): a
/// timing document's pin whose hash does not match its own store's file is
/// refused, though its path matches the reference's.
#[test]
fn the_identity_gate_resolves_timing_document_pins_within_each_store_v1() {
    let root = Path::new("/placement-identity-gate/run");
    let update = PathBuf::from("iterations/000000/attempt-000000/update/update.json");
    let update_bytes = br#"{"complete":true}"#.to_vec();
    let store = |update_sha256: &str| {
        let complete = json!({"update": {"path": root.join(&update), "sha256": update_sha256}});
        BTreeMap::from([
            (update.clone(), update_bytes.clone()),
            (
                PathBuf::from("iterations/000000/attempt-000000/complete.json"),
                serde_json::to_vec(&complete).unwrap(),
            ),
        ])
    };
    let resolving = digest(&update_bytes);
    let reference = store(&resolving);
    assert_same_files_v1("resolving", root, &[], &store(&resolving), &reference);
    let unresolved = store(&"0".repeat(64));
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_same_files_v1("unresolved", root, &[], &unresolved, &reference)
    }));
    assert!(
        refused.is_err(),
        "a timing document's pin that does not resolve within its store passed"
    );
}

/// Delta §3.2, "Generation check": a thread refused by its generation does
/// no work (review round 1, finding 5). Each real role site whose workers a
/// stale thread creates fails instead of running its share unplaced:
/// re-verification, collection validation, the collectors and the update's
/// preparation.
#[test]
fn refused_role_site_workers_do_no_work_v1() {
    let mut config = parallel_two_iteration_config_v1("placement-refused-sites");
    config.output_directory = fresh_directory_v1(&config, "placed-refused-sites");
    let result = run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let collection = parse_pin(&iteration_receipt_v1(&result, 0), "collection").unwrap();
    let document = read_pin(&collection).unwrap();
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).unwrap();
    let episodes = resolve_episodes(&config, 0, &config.initial_source, &[]).unwrap();
    let controller = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let refused = |site: &str, outcome: Result<(), String>| {
        let error = outcome.expect_err(site);
        assert!(error.contains(REFUSED_WORKER_V1), "{site}: {error}");
    };
    refused(
        "re-verification",
        on_stale_thread_v1(controller, RoleV1::Learner, || {
            reverify_validated_collection(&collection, &trajectories)
        }),
    );
    refused(
        "collection validation",
        on_stale_thread_v1(controller, RoleV1::Learner, || {
            validate_collection_episodes_with_sampler_v1(
                &document,
                &episodes,
                config.collection_sampler.identity_v1(),
                config.training_math,
                None,
            )
            .map(|_| ())
        }),
    );
    let collect = config.output_directory.join("refused-collect");
    refused(
        "collectors",
        on_stale_thread_v1(controller, RoleV1::Learner, || {
            execute_v1(collection_command(
                &config,
                0,
                &config.initial_source,
                &episodes,
                collect.clone(),
            ))
            .map(|_| ())
        }),
    );
    let update = config.output_directory.join("refused-update");
    refused(
        "preparation",
        on_stale_thread_v1(controller, RoleV1::Learner, || {
            execute_v1(update_command(
                &config,
                0,
                &config.initial_source,
                trajectories.clone(),
                update.clone(),
            ))
            .map(|_| ())
        }),
    );
    fs::remove_dir_all(&config.output_directory).unwrap();
}

/// Registration before work at the real validation sites (delta §3.2;
/// review round 1, finding 4): a collection validation or re-verification
/// worker held as it starts, while an overlap is open, is listed by an audit
/// with its name and left untouched; once the overlap has closed it
/// registers with the solo placement, G.
#[test]
fn real_validation_workers_register_before_work_across_a_transition_v1() {
    let mut config = parallel_two_iteration_config_v1("placement-newborn-sites");
    config.output_directory = fresh_directory_v1(&config, "placed-newborn-sites");
    let result = run_native_expanded_training_v1(&config, Some(1)).unwrap();
    let collection = parse_pin(&iteration_receipt_v1(&result, 0), "collection").unwrap();
    let document = read_pin(&collection).unwrap();
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).unwrap();
    let episodes = resolve_episodes(&config, 0, &config.initial_source, &[]).unwrap();
    let controller = platform_controller_v1(PlacementModeV1::Partition, Some(1))
        .expect("a partition needs two granted CPUs");
    let (granted, _, _) = controller.sets_v1();
    for site in ["collection validation", "re-verification"] {
        let (held_tx, held_rx) = std::sync::mpsc::channel::<i32>();
        let held_tx = Mutex::new(held_tx);
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let first = std::sync::atomic::AtomicBool::new(true);
        controller.set_test_hook_v1(Some(Arc::new({
            let release = Arc::clone(&release);
            move |call: &HookCallV1| {
                if call.point != HookPointV1::BeforeRegister
                    || call.role != RoleV1::Learner
                    || !first.swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    return;
                }
                let tid = controller.os_v1().tid_v1();
                held_tx
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .send(tid)
                    .unwrap();
                let (open, opened) = &*release;
                let mut open = open.lock().unwrap_or_else(PoisonError::into_inner);
                while !*open {
                    open = opened.wait(open).unwrap_or_else(PoisonError::into_inner);
                }
            }
        })));
        std::thread::scope(|scope| {
            with_installed_v1(controller, || {
                let run = cpu_placement_v1::attach_run_v1(false, Path::new("/never-written"))
                    .unwrap()
                    .unwrap();
                let generation = controller.attached_v1().unwrap();
                let guard = cpu_placement_v1::open_overlap_v1(1).unwrap().unwrap();
                let (_, token) = guard.helper_v1();
                let checker = scope.spawn({
                    let release = Arc::clone(&release);
                    move || {
                        // The held worker is released however this ends.
                        struct ReleaseV1(Arc<(Mutex<bool>, Condvar)>);
                        impl Drop for ReleaseV1 {
                            fn drop(&mut self) {
                                let (open, opened) = &*self.0;
                                *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
                                opened.notify_all();
                            }
                        }
                        let release = ReleaseV1(release);
                        let tid = held_rx
                            .recv_timeout(Duration::from_secs(30))
                            .unwrap_or_else(|error| {
                                panic!("{site}: no registration reached the hook: {error}")
                            });
                        let os = controller.os_v1();
                        let mask = os.mask_v1(tid).unwrap();
                        controller.audit_for_test_v1();
                        let audit = controller
                            .history_v1()
                            .into_iter()
                            .rfind(|event| event.kind == "audit")
                            .unwrap();
                        assert!(
                            audit.detail["unregistered"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|entry| entry["tid"] == tid),
                            "{site}: the held worker is not listed: {}",
                            audit.detail
                        );
                        assert_eq!(os.mask_v1(tid).unwrap(), mask, "{site}: left untouched");
                        cpu_placement_v1::close_overlap_v1(Some(token));
                        drop(release);
                        tid
                    }
                });
                let outcome = match site {
                    "collection validation" => validate_collection_episodes_with_sampler_v1(
                        &document,
                        &episodes,
                        config.collection_sampler.identity_v1(),
                        config.training_math,
                        None,
                    )
                    .map(|_| ()),
                    _ => reverify_validated_collection(&collection, &trajectories),
                };
                // If no worker registered, drop the hook's sender before
                // joining the receiver so the missing registration fails.
                controller.set_test_hook_v1(None);
                outcome.unwrap_or_else(|error| panic!("{site}: {error}"));
                let tid = checker.join().unwrap();
                let register = controller
                    .run_history_v1(generation)
                    .into_iter()
                    .rfind(|event| event.kind == "register" && event.tid == Some(tid))
                    .unwrap_or_else(|| panic!("{site}: the held worker never registered"));
                assert_eq!(
                    register.detail["expected"]["mask"],
                    json!(granted),
                    "{site}"
                );
                drop(guard);
                run.finish_v1(Ok(json!({}))).unwrap();
            })
        });
    }
    fs::remove_dir_all(&config.output_directory).unwrap();
}

/// The lag crash sweep (`crash_sweep_v1`) under each placement: every crash
/// leaves only the uninterrupted run's files and bytes, and every resume
/// reaches its final state.
#[test]
#[ignore = "slow: the lag crash sweep once per placement; run before shipping a placement change"]
fn a_crashed_placed_lag_run_resumes_to_the_uninterrupted_result_v1() {
    for (name, controller) in placements_v1() {
        with_installed_v1(controller, || {
            crash_sweep_v1(&format!("lag-crash-placed-{name}"), Some(controller))
        });
        assert!(controller.attached_v1().is_none(), "{name}");
    }
}

/// The placed crash sweep's receipt check (review round 1, finding 3): one
/// receipt per invocation, numbered in order, with the invocation's outcome
/// and no degradation event. A degradation during a crash or a resume fails
/// it, as does a missing receipt.
#[test]
fn the_placed_crash_receipt_check_refuses_an_unexpected_degradation_v1() {
    let directory = std::env::temp_dir().join(format!(
        "mtg-placement-receipt-check-{}",
        std::process::id()
    ));
    let receipts = directory.join(crate::cpu_placement_v1::RECEIPT_DIRECTORY_V1);
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&receipts).unwrap();
    let controller = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let (granted, _, _) = controller.sets_v1();
    let placement = Some(controller);
    let receipt = |invocation: usize, degradations: u64, error: Option<&str>| {
        json!({"schema": crate::cpu_placement_v1::RECEIPT_SCHEMA_V1,
            "entry": "ordinary", "mode": controller.mode_v1(), "granted_cpus": granted,
            "collection_cpus": null, "learner_cpus": null,
            "invocation": invocation, "degradation_events": degradations,
            "degradations": [], "unattached_degradation_events": 0,
            "event_counts": {"attach": 1, "detach": 1}, "error": error,
            "completed_iterations": error.is_none().then_some(3)})
    };
    let write = |invocation: usize, value: Value| {
        fs::write(
            receipts.join(format!("invocation-{invocation:06}.json")),
            serde_json::to_vec(&value).unwrap(),
        )
        .unwrap()
    };
    let outcomes = [Err("injected crash at a publication"), Ok(3)];
    write(0, receipt(0, 0, Some("injected crash at a publication")));
    write(1, receipt(1, 0, None));
    assert_receipts_v1("clean", &directory, placement, &outcomes);
    for (case, invocation, value) in [
        ("a degradation during the resume", 1, receipt(1, 1, None)),
        (
            "a degradation during the crash",
            0,
            receipt(0, 2, Some("injected crash at a publication")),
        ),
    ] {
        write(invocation, value);
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_receipts_v1(case, &directory, placement, &outcomes)
        }));
        assert!(refused.is_err(), "{case} passed");
        write(0, receipt(0, 0, Some("injected crash at a publication")));
        write(1, receipt(1, 0, None));
    }
    // A missing receipt, and an unplaced run's receipt, fail it too.
    fs::remove_file(receipts.join("invocation-000001.json")).unwrap();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_receipts_v1("missing", &directory, placement, &outcomes)
    }))
    .is_err());
    assert!(
        std::panic::catch_unwind(|| assert_receipts_v1("unplaced", &directory, None, &[])).is_err()
    );
    fs::remove_dir_all(&directory).unwrap();
}

#[test]
fn the_identity_gate_refuses_a_completion_pin_with_no_hash_v1() {
    let path = PathBuf::from("iterations/000000/complete.json");
    let bytes = br#"{"iteration":0}"#.to_vec();
    let root = Path::new("/placement-pin-gate");
    let pin_path = root.join(&path);
    let store = |pin: Value| {
        BTreeMap::from([
            (path.clone(), bytes.clone()),
            (
                PathBuf::from("completion.json"),
                serde_json::to_vec(&json!({"iterations": [pin]})).unwrap(),
            ),
        ])
    };
    let reference = store(json!({"path": pin_path, "sha256": digest(&bytes)}));
    let candidate = store(json!({"path": pin_path}));
    assert!(
        std::panic::catch_unwind(|| assert_same_files_v1(
            "missing hash",
            root,
            &[],
            &candidate,
            &reference
        ))
        .is_err(),
        "an iteration pin without a hash passed"
    );
}

#[test]
fn the_identity_gate_refuses_a_pin_with_a_nested_pin_v1() {
    let root = Path::new("/placement-nested-pin-gate");
    let update = PathBuf::from("update.json");
    let bytes = b"{}".to_vec();
    let document = json!({"update": {
        "path": root.join(&update),
        "sha256": digest(&bytes),
        "nested": {"path": root.join("missing.json"), "sha256": "0".repeat(64)},
    }});
    let snapshot = BTreeMap::from([
        (update, bytes),
        (
            PathBuf::from("completion.json"),
            serde_json::to_vec(&document).unwrap(),
        ),
    ]);
    let error = std::panic::catch_unwind(|| {
        assert_same_files_v1("nested pin", root, &[], &snapshot, &snapshot)
    })
    .expect_err("the identity gate accepted a pin with an unknown nested field");
    let error = error.downcast_ref::<String>().expect("file pin error");
    assert!(
        error.contains("unknown field") && error.contains("nested"),
        "{error}"
    );
}

#[test]
fn the_identity_gate_rejects_pins_to_another_store_v1() {
    let config = lag_config_v1("placement-cross-store-pin", 1);
    let root = config.output_directory;
    let other = root.with_file_name("other-store");
    fs::create_dir_all(&other).unwrap();
    let path = PathBuf::from("update.json");
    let bytes = br#"{"state":"same bytes on disk"}"#.to_vec();
    fs::write(other.join(&path), &bytes).unwrap();
    let local = json!({"path": root.join("run.json"), "sha256": digest(b"{}")});
    let store = |target: &Path| {
        BTreeMap::from([
            (PathBuf::from("run.json"), b"{}".to_vec()),
            (path.clone(), bytes.clone()),
            (
                PathBuf::from("completion.json"),
                serde_json::to_vec(&json!({
                    "run": local, "again": local,
                    "update": {"path": target, "sha256": digest(&bytes)},
                }))
                .unwrap(),
            ),
        ])
    };
    let external = store(&other.join(&path));
    assert_same_files_v1(
        "own store",
        &root,
        &[],
        &store(&root.join(&path)),
        &store(&root.join(&path)),
    );
    let declared = PinnedFileV1 {
        path: other.join(&path),
        sha256: digest(&bytes),
    };
    assert_same_files_v1("declared input", &root, &[declared], &external, &external);
    let accepted = std::panic::catch_unwind(|| {
        assert_same_files_v1("undeclared external pin", &root, &[], &external, &external)
    })
    .is_ok();
    fs::remove_dir_all(other).unwrap();
    assert!(
        !accepted,
        "a produced pin resolved through another store on disk"
    );
}

#[test]
fn the_identity_gate_compares_deterministic_profile_members_v1() {
    let profile = json!({
        "collection_phase_profile": {
            "schema": "profile-v1", "elapsed_seconds": 1.0,
            "episodes": [{"slot": 0, "decisions": 4, "trajectory_bytes": 128, "engine_seconds": 0.5}],
        },
        "gae_phase_profile": {"update_elapsed_ns": 5, "records": [{"phase": "forward", "elapsed_ns": 4}]},
    });
    let mut timed = profile.clone();
    timed["collection_phase_profile"]["episodes"][0]["engine_seconds"] = json!(0.7);
    timed["gae_phase_profile"]["records"][0]["elapsed_ns"] = json!(8);
    let expected = deterministic_v1(&profile);
    assert_eq!(deterministic_v1(&timed), expected);
    let ignored: Vec<&str> = [
        ("/collection_phase_profile/schema", json!("profile-v2")),
        ("/collection_phase_profile/episodes/0/slot", json!(1)),
        ("/collection_phase_profile/episodes/0/decisions", json!(5)),
        (
            "/collection_phase_profile/episodes/0/trajectory_bytes",
            json!(129),
        ),
        ("/gae_phase_profile/records/0/phase", json!("backward")),
    ]
    .into_iter()
    .filter_map(|(pointer, replacement)| {
        let mut changed = profile.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        (deterministic_v1(&changed) == expected).then_some(pointer)
    })
    .collect();
    assert!(
        ignored.is_empty(),
        "deterministic members ignored: {ignored:?}"
    );
}

#[test]
fn the_identity_gate_excludes_opponent_cache_accounting_v1() {
    let document = |hits| {
        json!({"update_preparation": {
            "distinct_opponent_sources": 2,
            "opponent_load_calls": 2,
            "opponent_cache_hits": hits,
        }})
    };
    assert_eq!(
        deterministic_v1(&document(0)),
        deterministic_v1(&document(2))
    );
}

#[test]
fn the_placed_crash_receipt_check_refuses_misbound_receipts_v1() {
    let config = lag_config_v1("placement-misbound-receipts", 1);
    let directory = config.output_directory;
    let receipts = directory.join(crate::cpu_placement_v1::RECEIPT_DIRECTORY_V1);
    fs::create_dir_all(&receipts).unwrap();
    let controller = partition_v1();
    let (granted, collection, learner) = controller.sets_v1();
    let error = "injected crash at the requested publication";
    let clean = json!({
        "schema": crate::cpu_placement_v1::RECEIPT_SCHEMA_V1,
        "entry": "ordinary", "mode": controller.mode_v1(),
        "granted_cpus": granted, "collection_cpus": collection, "learner_cpus": learner,
        "invocation": 0, "degradation_events": 0, "unattached_degradation_events": 0,
        "event_counts": {"attach": 1, "detach": 1}, "error": error,
        "completed_iterations": null,
    });
    let outcomes = [Err(error)];
    let placement = Some(controller);
    let path = receipts.join("invocation-000000.json");
    let write =
        |path: &Path, value: &Value| fs::write(path, serde_json::to_vec(value).unwrap()).unwrap();
    write(&path, &clean);
    assert_receipts_v1("clean", &directory, placement, &outcomes);
    let accepted = |case: &str| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_receipts_v1(case, &directory, placement, &outcomes)
        }))
        .is_ok()
    };
    let mut ignored = Vec::new();
    for (field, replacement) in [
        ("schema", json!("another-schema")),
        ("entry", json!("persistent")),
        ("mode", json!("priority")),
        ("granted_cpus", json!(collection)),
        ("collection_cpus", json!(learner)),
        ("learner_cpus", json!(collection)),
        ("error", json!(format!("{error} with extra text"))),
        ("completed_iterations", json!(3)),
    ] {
        let mut changed = clean.clone();
        changed[field] = replacement;
        write(&path, &changed);
        if accepted(field) {
            ignored.push(field);
        }
    }
    fs::remove_file(&path).unwrap();
    write(&receipts.join("unrelated.json"), &clean);
    if accepted("wrong filename") {
        ignored.push("filename");
    }
    fs::remove_dir_all(directory).unwrap();
    assert!(
        ignored.is_empty(),
        "misbound receipts accepted: {ignored:?}"
    );
}

#[test]
fn a_stale_opener_cannot_start_a_lagged_collection_v1() {
    let config = lag_config_v1("placement-stale-opener", 2);
    let controller = platform_controller_v1(PlacementModeV1::Shared, None).unwrap();
    let root = &config.output_directory;
    let iterations = root.join("iterations");
    let outcome = on_stale_thread_v1(controller, RoleV1::Learner, || {
        start_next_collection_v1(&config, root, &iterations, 1, &config.initial_source, &[])
            .map(|_| ())
    });
    let error = outcome.expect_err("the stale opener started a collection");
    assert!(error.contains(REFUSED_WORKER_V1), "{error}");
    assert!(!iterations
        .join("000001/attempt-000000/collect/collection.json")
        .exists());
}
