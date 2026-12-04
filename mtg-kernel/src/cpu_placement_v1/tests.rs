//! The placement controller (L1 partition delta, revision 7, §3.2) and its
//! M1.2 checks at the controller: the install checks, run ownership,
//! registration, transitions, drift, the audit, stale generations,
//! degradation events, parse-ahead reservations and external launches,
//! against a stand-in on every platform, then against the kernel on 64-bit
//! Linux. The run-level checks are in
//! `native_expanded_training_run_v1/tests/cpu_placement_tests.rs`.

use super::stand_in_v1::{self, StandInHandleV1, StandInOsV1};
use super::test_support_v1::{
    controller_address_v1, current_v1, locks_taken_v1, receipts_v1, with_installed_v1,
    with_receipt_hook_v1,
};
use super::*;
use crate::expanded_deck_training_v1::{
    claims_for_test_v1, helper_test_plan_v1, offer_and_start_for_test_v1, offer_for_test_v1,
    store_releases_for_test_v1, RECORDED_CLAIM_PREFIX_V1,
};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

fn set_v1(list: &str) -> CpuSetV1 {
    CpuSetV1::parse_v1(list).unwrap()
}

fn spec_v1(mode: PlacementModeV1, sets: Option<(&str, &str)>) -> PlacementSpecV1 {
    PlacementSpecV1 {
        schema: SPEC_SCHEMA_V1.into(),
        mode,
        collection_cpus: sets.map(|(collection, _)| collection.into()),
        learner_cpus: sets.map(|(_, learner)| learner.into()),
    }
}

/// A controller over a stand-in on CPUs 0-7; a partition puts 0-5 in C and
/// 6-7 in L.
fn stand_in_controller_v1(mode: PlacementModeV1) -> (&'static ControllerV1, &'static StandInOsV1) {
    let os = StandInOsV1::leak_v1(set_v1("0-7"));
    let sets = (mode == PlacementModeV1::Partition).then_some(("0-5", "6-7"));
    let controller = ControllerV1::leak_v1(
        spec_v1(mode, sets),
        Box::new(StandInHandleV1(os)),
        os.topology_v1(),
    )
    .unwrap();
    (controller, os)
}

/// Runs `body` on a fresh thread with `controller` installed there.
fn on_thread_v1(controller: &'static ControllerV1, body: impl FnOnce() + Send + 'static) {
    thread::spawn(move || with_installed_v1(controller, body))
        .join()
        .unwrap();
}

/// A fresh, empty directory for a test's receipts.
fn scratch_v1(name: &str) -> PathBuf {
    let directory =
        std::env::temp_dir().join(format!("mtg-cpu-placement-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    directory
}

fn attach_v1(output: &Path) -> RunV1 {
    attach_run_v1(false, output).unwrap().unwrap()
}

fn degradations_v1(controller: &ControllerV1) -> Vec<EventV1> {
    controller
        .history_v1()
        .into_iter()
        .filter(|event| event.degradation)
        .collect()
}

fn expected_v1(controller: &ControllerV1, tid: i32) -> PlacementV1 {
    controller
        .registered_v1()
        .into_iter()
        .find(|entry| entry.0 == tid)
        .map(|entry| entry.3)
        .unwrap_or_else(|| panic!("thread {tid} is not registered"))
}

/// A thread that registers with `child` and then runs the commands sent to
/// it. Created through the stand-in `os` (inheriting its creator's stand-in
/// placement, as a Linux thread does), or as a plain thread without one.
struct WorkerV1 {
    tid: i32,
    refused: bool,
    commands: mpsc::Sender<Box<dyn FnOnce() + Send>>,
    handle: thread::JoinHandle<()>,
}

impl WorkerV1 {
    fn spawn_v1(
        controller: &'static ControllerV1,
        os: Option<&'static StandInOsV1>,
        name: &str,
        child: Option<ChildV1>,
    ) -> Self {
        let (ready_tx, ready_rx) = mpsc::channel();
        let (commands, inbox) = mpsc::channel::<Box<dyn FnOnce() + Send>>();
        let body = move || {
            let registration = register_v1(child);
            let tid = controller.os_v1().tid_v1();
            ready_tx.send((tid, registration.refused_v1())).unwrap();
            for command in inbox {
                command();
            }
            drop(registration);
        };
        let handle = match os {
            Some(os) => os.spawn_v1(name, body),
            None => thread::Builder::new()
                .name(name.into())
                .spawn(body)
                .unwrap(),
        };
        let (tid, refused) = ready_rx.recv().unwrap();
        Self {
            tid,
            refused,
            commands,
            handle,
        }
    }

    /// Runs `command` on the worker's thread and returns its result.
    fn run_v1<T: Send + 'static>(&self, command: impl FnOnce() -> T + Send + 'static) -> T {
        let (result_tx, result_rx) = mpsc::channel();
        self.commands
            .send(Box::new(move || result_tx.send(command()).unwrap()))
            .unwrap();
        result_rx.recv().unwrap()
    }

    fn finish_v1(self) {
        drop(self.commands);
        self.handle.join().unwrap();
    }
}

#[test]
fn cpu_lists_parse_and_print_in_the_kernel_format_v1() {
    let set = set_v1(" 0-3, 8,10-11 ");
    assert_eq!(set.list_v1(), "0-3,8,10-11");
    assert_eq!(set.count_v1(), 7);
    assert_eq!(CpuSetV1::parse_v1(&set.list_v1()).unwrap(), set);
    assert!(set_v1("").is_empty_v1());
    assert_eq!(set_v1("5").list_v1(), "5");
    assert_eq!(set_v1("1023").list_v1(), "1023");
    for invalid in ["3-1", "x", "0,,1", "1024", "0-1024", "-1", "1-"] {
        assert!(CpuSetV1::parse_v1(invalid).is_err(), "{invalid}");
    }
    assert_eq!(set_v1("0-3").union_v1(&set_v1("2-5")), set_v1("0-5"));
    assert_eq!(set_v1("0-3").intersection_v1(&set_v1("2-5")), set_v1("2-3"));
    assert!(set_v1("1-2").is_subset_v1(&set_v1("0-3")));
    assert!(!set_v1("1-4").is_subset_v1(&set_v1("0-3")));
    assert_eq!(serde_json::to_value(set).unwrap(), json!("0-3,8,10-11"));
}

#[test]
fn cpu_flags_are_read_per_processor_v1() {
    let cpuinfo = "processor\t: 0\nflags\t\t: sse2 fpu avx2 fpu\n\nprocessor\t: 1\nflags\t\t: fpu sse2 avx2\n\n\
        processor : 2\nFeatures : fp asimd\n";
    let flags = cpu_flags_v1(cpuinfo);
    assert_eq!(flags[&0], "avx2 fpu sse2");
    assert_eq!(flags[&0], flags[&1]);
    assert_eq!(flags[&2], "asimd fp");
}

/// Delta §3: the option is refused, before anything is read, when a
/// partition set is empty, the sets intersect, they are not exactly G, a CPU
/// of G is offline, or G's CPUs differ in their feature flags.
#[test]
fn install_checks_refuse_bad_files_and_groups_v1() {
    let granted = set_v1("0-7");
    let topology = TopologyV1 {
        online: set_v1("0-15"),
        flags: (0..16).map(|cpu| (cpu, "fpu sse2".to_owned())).collect(),
        wsl_guest: false,
    };
    let partition = |collection: &str, learner: &str| {
        check_spec_v1(
            &spec_v1(PlacementModeV1::Partition, Some((collection, learner))),
            &granted,
            &topology,
        )
    };
    assert_eq!(
        partition("0-5", "6-7").unwrap(),
        (set_v1("0-5"), set_v1("6-7"))
    );
    assert_eq!(
        partition("0,2,4,6", "1,3,5,7").unwrap().0,
        set_v1("0,2,4,6")
    );
    for (collection, learner, message) in [
        ("", "0-7", "cpu placement: a partition set is empty"),
        ("0-5", "5-7", "cpu placement: the partition sets intersect"),
        (
            "0-4",
            "6-7",
            "cpu placement: the partition sets are not exactly the granted CPUs",
        ),
        (
            "0-5",
            "6-8",
            "cpu placement: the partition sets are not exactly the granted CPUs",
        ),
    ] {
        assert_eq!(
            partition(collection, learner).unwrap_err(),
            message,
            "{collection} {learner}"
        );
    }
    let mut missing = spec_v1(PlacementModeV1::Partition, Some(("0-5", "6-7")));
    missing.learner_cpus = None;
    assert_eq!(
        check_spec_v1(&missing, &granted, &topology).unwrap_err(),
        "cpu placement: partition needs learner_cpus"
    );
    for mode in [PlacementModeV1::Shared, PlacementModeV1::Priority] {
        assert_eq!(
            check_spec_v1(&spec_v1(mode, None), &granted, &topology).unwrap(),
            (granted, granted)
        );
        assert_eq!(
            check_spec_v1(&spec_v1(mode, Some(("0-5", "6-7"))), &granted, &topology).unwrap_err(),
            "cpu placement: only partition names CPU sets"
        );
    }
    let mut unknown = spec_v1(PlacementModeV1::Shared, None);
    unknown.schema = "mtg-kernel-cpu-partition/v0".into();
    assert!(check_spec_v1(&unknown, &granted, &topology).is_err());
    let mut offline = topology.clone();
    offline.online = set_v1("0-6");
    assert_eq!(
        check_spec_v1(&spec_v1(PlacementModeV1::Shared, None), &granted, &offline).unwrap_err(),
        "cpu placement: a granted CPU is offline"
    );
    let mut mixed = topology.clone();
    mixed.flags.insert(5, "fpu".into());
    assert_eq!(
        check_spec_v1(&spec_v1(PlacementModeV1::Shared, None), &granted, &mixed).unwrap_err(),
        "cpu placement: the granted CPUs differ in their feature flags"
    );
    let mut unread = topology.clone();
    unread.flags.remove(&3);
    assert!(check_spec_v1(&spec_v1(PlacementModeV1::Shared, None), &granted, &unread).is_err());
    assert!(check_spec_v1(
        &spec_v1(PlacementModeV1::Shared, None),
        &CpuSetV1::default(),
        &topology
    )
    .is_err());
    // Refusals that return before anything is installed.
    assert_eq!(
        install_v1(Path::new("relative.json")).unwrap_err(),
        "cpu placement file path must be absolute"
    );
    let file = scratch_v1("install").join("placement.json");
    std::fs::write(
        &file,
        br#"{"schema":"mtg-kernel-cpu-partition/v1","mode":"shared","extra":1}"#,
    )
    .unwrap();
    assert!(install_v1(&file)
        .unwrap_err()
        .starts_with("cpu placement file: unknown field"));
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    {
        std::fs::write(
            &file,
            br#"{"schema":"mtg-kernel-cpu-partition/v1","mode":"shared"}"#,
        )
        .unwrap();
        assert_eq!(
            install_v1(&file).unwrap_err(),
            "cpu placement (--cpu-partition-v1) is available on 64-bit Linux only"
        );
    }
}

/// Delta §3.2, "Disabled means inert": without placement no call admits a
/// run, registers a thread or takes a lock.
#[test]
fn disabled_placement_is_inert_and_takes_no_lock_v1() {
    thread::spawn(|| {
        let output = Path::new("/never-written");
        assert!(attach_run_v1(false, output).unwrap().is_none());
        assert!(attach_run_v1(true, output).unwrap().is_none());
        assert!(child_v1(RoleV1::Learner).is_none());
        assert!(child_v1(RoleV1::Collection).is_none());
        let registration = register_v1(None);
        assert!(!registration.refused_v1());
        assert_eq!(registration.claim_if_current_v1(|| Some(())), Some(()));
        drop(registration);
        assert!(open_overlap_v1(1).unwrap().is_none());
        close_overlap_v1(None);
        assert_eq!(spawn_child_v1(|| Ok(7)).unwrap(), 7);
        assert!(timing_member_v1(true).is_none());
        admitted_v1().unwrap();
        assert!(current_v1().is_none());
        assert_eq!(locks_taken_v1(), 0);
    })
    .join()
    .unwrap();
}

/// Run ownership (delta §3.2): one attached run at a time, persistent workers
/// refused, the run thread registered as a learner on G at normal policy,
/// and a detach on every exit path, an unwinding one included, after which
/// the next run attaches with the next generation. Only an admitted run
/// writes its receipt under its output.
#[test]
fn a_run_attaches_alone_and_detaches_with_its_receipt_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    let output = scratch_v1("attach");
    on_thread_v1(controller, move || {
        assert_eq!(
            attach_run_v1(true, &output).err().unwrap(),
            "cpu placement is not available with persistent actors"
        );
        assert!(controller.attached_v1().is_none());
        let run = attach_v1(&output);
        let generation = controller.attached_v1().unwrap();
        assert_eq!(current_v1(), Some((generation, RoleV1::Learner, None)));
        let me = os.enter_v1();
        assert_eq!(
            controller.registered_v1(),
            vec![(
                me,
                RoleV1::Learner,
                None,
                PlacementV1 {
                    mask: set_v1("0-7"),
                    policy: PolicyV1::Normal
                }
            )]
        );
        let other = thread::spawn(move || {
            with_installed_v1(controller, || {
                attach_run_v1(false, Path::new("/never-written")).err()
            })
        })
        .join()
        .unwrap();
        assert_eq!(
            other.as_deref(),
            Some("cpu placement: another run is attached")
        );
        // Not admitted: the receipt goes to stderr only.
        run.finish_v1(Ok(json!({"completed_iterations": 0})))
            .unwrap();
        assert!(receipts_v1(&output).is_empty());
        assert!(controller.attached_v1().is_none());
        assert!(controller.registered_v1().is_empty());
        assert!(current_v1().is_none());
        // Admitted: the receipt is also written under the output.
        let run = attach_v1(&output);
        admitted_v1().unwrap();
        let result = run
            .finish_v1(Ok(json!({"completed_iterations": 3})))
            .unwrap();
        assert_eq!(result["completed_iterations"], 3);
        let receipts = receipts_v1(&output);
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0]["schema"], RECEIPT_SCHEMA_V1);
        assert_eq!(receipts[0]["entry"], "ordinary");
        assert_eq!(receipts[0]["mode"], "shared");
        assert_eq!(receipts[0]["granted_cpus"], "0-7");
        assert_eq!(receipts[0]["completed_iterations"], 3);
        assert_eq!(receipts[0]["degradation_events"], 0);
        assert_eq!(receipts[0]["run_generation"], generation + 1);
        // An unwinding run detaches in its drop.
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            let _run = attach_v1(&output);
            panic!("planned unwind");
        }));
        assert!(unwound.is_err());
        assert!(controller.attached_v1().is_none());
        assert!(current_v1().is_none());
        let run = attach_v1(&output);
        assert_eq!(controller.attached_v1(), Some(generation + 3));
        run.finish_v1(Ok(json!({}))).unwrap();
        assert!(degradations_v1(controller).is_empty());
    });
}

/// Partition transitions (delta §3.2): learner threads on L and the open
/// batch's collection threads on C during an overlap, every other thread on
/// G; a close by the helper puts every registered thread on G; the commit's
/// close is then obsolete, and the join re-applies the solo placement.
#[test]
fn transitions_place_each_role_and_batch_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let (g, c, l) = (set_v1("0-7"), set_v1("0-5"), set_v1("6-7"));
        let mask = move |tid| os.thread_v1(tid).unwrap().mask;
        let run = attach_v1(Path::new("/never-written"));
        let me = os.enter_v1();
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        assert_eq!((mask(me), mask(learner.tid)), (g, g));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        assert_eq!(
            controller.phase_v1(),
            PhaseV1::Overlap {
                batch: 1,
                epoch: guard.token_v1().epoch_v1()
            }
        );
        assert_eq!((mask(me), mask(learner.tid)), (l, l));
        let (helper_child, token) = guard.helper_v1();
        let helper = WorkerV1::spawn_v1(controller, Some(os), "helper", Some(helper_child));
        assert_eq!(mask(helper.tid), c);
        let collector = helper.run_v1(move || {
            WorkerV1::spawn_v1(
                controller,
                Some(os),
                "collector",
                child_v1(RoleV1::Collection),
            )
        });
        assert_eq!(mask(collector.tid), c);
        assert_eq!(expected_v1(controller, collector.tid).mask, c);
        let solo = WorkerV1::spawn_v1(controller, Some(os), "solo", child_v1(RoleV1::Collection));
        assert_eq!(mask(solo.tid), g);
        let late_learner = WorkerV1::spawn_v1(
            controller,
            Some(os),
            "late-learner",
            child_v1(RoleV1::Learner),
        );
        assert_eq!(mask(late_learner.tid), l);
        // The helper's collection returns first: every thread gets G.
        helper.run_v1(move || close_overlap_v1(Some(token)));
        assert_eq!(controller.phase_v1(), PhaseV1::Solo);
        for tid in [
            me,
            learner.tid,
            helper.tid,
            collector.tid,
            solo.tid,
            late_learner.tid,
        ] {
            assert_eq!(mask(tid), g, "{tid}");
            assert_eq!(expected_v1(controller, tid).mask, g, "{tid}");
        }
        guard.close_v1();
        drop(guard);
        assert_eq!(mask(me), g);
        let kinds: Vec<_> = controller
            .history_v1()
            .iter()
            .map(|event| event.kind)
            .collect();
        assert_eq!(
            kinds
                .iter()
                .filter(|kind| **kind == "close_overlap")
                .count(),
            1
        );
        assert_eq!(
            kinds
                .iter()
                .filter(|kind| **kind == "obsolete_close")
                .count(),
            2
        );
        assert_eq!(kinds.last(), Some(&"audit"));
        assert!(kinds.contains(&"rejoin"));
        for worker in [collector, helper, solo, late_learner, learner] {
            worker.finish_v1();
        }
        run.finish_v1(Ok(json!({}))).unwrap();
        assert!(
            degradations_v1(controller).is_empty(),
            "{:?}",
            degradations_v1(controller)
        );
    });
}

/// Priority policy (delta §3.2): a collection thread created during its
/// batch's open overlap is lowered to `SCHED_IDLE`; one that inherited it
/// keeps it, a late child registering after the close included, with no
/// restoration; every other thread stays normal; a learner thread that
/// registers at idle is a recorded mismatch, left as it is.
#[test]
fn priority_lowers_only_the_open_batch_collection_and_never_raises_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Priority);
    on_thread_v1(controller, move || {
        let policy = move |tid| os.thread_v1(tid).unwrap().policy;
        let run = attach_v1(Path::new("/never-written"));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let (helper_child, token) = guard.helper_v1();
        let helper = WorkerV1::spawn_v1(controller, Some(os), "helper", Some(helper_child));
        assert_eq!(policy(helper.tid), PolicyV1::Idle);
        let collector = helper.run_v1(move || {
            WorkerV1::spawn_v1(
                controller,
                Some(os),
                "collector",
                child_v1(RoleV1::Collection),
            )
        });
        assert_eq!(policy(collector.tid), PolicyV1::Idle);
        assert_eq!(
            expected_v1(controller, collector.tid).policy,
            PolicyV1::Idle
        );
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        let solo = WorkerV1::spawn_v1(controller, Some(os), "solo", child_v1(RoleV1::Collection));
        assert_eq!(
            (policy(learner.tid), policy(solo.tid)),
            (PolicyV1::Normal, PolicyV1::Normal)
        );
        for (tid, _, _, expected) in controller.registered_v1() {
            assert_eq!(expected.mask, set_v1("0-7"), "{tid}");
        }
        helper.run_v1(move || close_overlap_v1(Some(token)));
        assert_eq!(
            (policy(helper.tid), policy(collector.tid)),
            (PolicyV1::Idle, PolicyV1::Idle)
        );
        let late = collector.run_v1(move || {
            WorkerV1::spawn_v1(
                controller,
                Some(os),
                "late-parse",
                child_v1(RoleV1::Collection),
            )
        });
        assert_eq!(policy(late.tid), PolicyV1::Idle);
        assert_eq!(expected_v1(controller, late.tid).policy, PolicyV1::Idle);
        assert!(degradations_v1(controller).is_empty());
        let odd = collector.run_v1(move || {
            WorkerV1::spawn_v1(
                controller,
                Some(os),
                "idle-learner",
                child_v1(RoleV1::Learner),
            )
        });
        assert_eq!(policy(odd.tid), PolicyV1::Idle);
        odd.finish_v1();
        let degradations = degradations_v1(controller);
        assert_eq!(degradations.len(), 1, "{degradations:?}");
        assert_eq!(degradations[0].kind, "policy_mismatch");
        assert_eq!(degradations[0].detail["actual_policy"], "idle");
        drop(guard);
        for worker in [late, collector, helper, learner, solo] {
            worker.finish_v1();
        }
        run.finish_v1(Ok(json!({}))).unwrap();
        assert_eq!(degradations_v1(controller).len(), 1);
    });
}

/// Drift before overwrite (delta §3.2): a mask changed behind the
/// controller's back is reported against the old expectation before a
/// transition applies the new one.
#[test]
fn drift_is_reported_against_the_old_expectation_first_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        os.force_v1(learner.tid, Some(set_v1("0")), None);
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let history = controller.history_v1();
        let drift = history
            .iter()
            .position(|event| event.kind == "drift" && event.tid == Some(learner.tid))
            .unwrap();
        let open = history
            .iter()
            .position(|event| event.kind == "open_overlap")
            .unwrap();
        assert!(drift < open);
        assert!(history[drift].degradation);
        assert_eq!(history[drift].detail["expected"]["mask"], "0-7");
        assert_eq!(history[drift].detail["actual"]["mask"], "0");
        assert_eq!(os.thread_v1(learner.tid).unwrap().mask, set_v1("6-7"));
        drop(guard);
        learner.finish_v1();
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// An obsolete change (delta §3.2, "The audit"): the closed overlap's mask,
/// applied late to a learner thread, is reported with the mask the audit
/// saw, then repaired to the current expectation and read back.
#[test]
fn the_audit_reports_an_obsolete_change_as_seen_then_repairs_it_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let (_, token) = guard.helper_v1();
        close_overlap_v1(Some(token));
        os.force_v1(learner.tid, Some(set_v1("6-7")), None);
        controller.audit_for_test_v1();
        let history = controller.history_v1();
        let mismatch = history
            .iter()
            .position(|event| event.kind == "audit_mismatch" && event.tid == Some(learner.tid))
            .unwrap();
        assert_eq!(history[mismatch].detail["expected"]["mask"], "0-7");
        assert_eq!(history[mismatch].detail["actual"]["mask"], "6-7");
        let repair = history
            .iter()
            .position(|event| event.kind == "repair" && event.tid == Some(learner.tid))
            .unwrap();
        assert!(mismatch < repair);
        assert_eq!(history[repair].detail["mask"], "0-7");
        assert_eq!(os.thread_v1(learner.tid).unwrap().mask, set_v1("0-7"));
        drop(guard);
        learner.finish_v1();
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// Registration before work (delta §3.2): a learner thread created during an
/// overlap that registers only after the close gets the solo placement; a
/// newborn audited before it registers is listed with its name and left
/// untouched; a thread that exits during an audit is counted, not failed.
#[test]
fn registration_precedes_work_across_a_transition_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let (_, token) = guard.helper_v1();
        let child = child_v1(RoleV1::Learner);
        let (ready_tx, ready_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (registered_tx, registered_rx) = mpsc::channel::<()>();
        let (exit_tx, exit_rx) = mpsc::channel::<()>();
        let newborn = os.spawn_v1("newborn", move || {
            ready_tx.send(stand_in_v1::tid_v1()).unwrap();
            go_rx.recv().unwrap();
            let registration = register_v1(child);
            registered_tx.send(()).unwrap();
            exit_rx.recv().unwrap();
            drop(registration);
        });
        let tid = ready_rx.recv().unwrap();
        assert_eq!(os.thread_v1(tid).unwrap().mask, set_v1("6-7"));
        controller.audit_for_test_v1();
        let audit = controller
            .history_v1()
            .into_iter()
            .rfind(|event| event.kind == "audit")
            .unwrap();
        assert!(audit.detail["unregistered"]
            .as_array()
            .unwrap()
            .contains(&json!({"tid": tid, "comm": "newborn"})));
        assert_eq!(os.thread_v1(tid).unwrap().mask, set_v1("6-7"));
        close_overlap_v1(Some(token));
        go_tx.send(()).unwrap();
        registered_rx.recv().unwrap();
        assert_eq!(os.thread_v1(tid).unwrap().mask, set_v1("0-7"));
        assert_eq!(expected_v1(controller, tid).mask, set_v1("0-7"));
        os.planned_v1().vanishing.insert(tid);
        controller.audit_for_test_v1();
        let audit = controller
            .history_v1()
            .into_iter()
            .rfind(|event| event.kind == "audit")
            .unwrap();
        assert_eq!(audit.detail["exited"], 1);
        os.planned_v1().vanishing.remove(&tid);
        exit_tx.send(()).unwrap();
        newborn.join().unwrap();
        drop(guard);
        run.finish_v1(Ok(json!({}))).unwrap();
        assert!(
            degradations_v1(controller).is_empty(),
            "{:?}",
            degradations_v1(controller)
        );
    });
}

/// A stale generation (delta §3.2): a thread created for a run that has
/// detached registers nothing in the next run, and the refusal is a
/// degradation event.
#[test]
fn a_stale_generation_registers_nothing_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let first = controller.attached_v1().unwrap();
        let child = child_v1(RoleV1::Collection);
        run.finish_v1(Ok(json!({}))).unwrap();
        let run = attach_v1(Path::new("/never-written"));
        let stale = WorkerV1::spawn_v1(controller, Some(os), "stale", child);
        assert!(stale.refused);
        assert_eq!(controller.registered_v1().len(), 1);
        let degradations = degradations_v1(controller);
        assert_eq!(degradations.len(), 1);
        assert_eq!(degradations[0].kind, "stale_generation");
        assert_eq!(degradations[0].detail["thread_generation"], first);
        stale.finish_v1();
        let receipt = run.finish_v1(Ok(json!({})));
        assert!(receipt.is_ok());
    });
}

/// Degradation events (delta §3.2, "Failure"): a failed call, a readback
/// mismatch, drift and an audit mismatch each count, the run goes on, and
/// the receipt's counter equals the run's degradation events.
#[test]
fn failed_calls_and_mismatches_are_counted_degradations_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    let output = scratch_v1("degradations");
    on_thread_v1(controller, move || {
        let run = attach_v1(&output);
        admitted_v1().unwrap();
        let generation = controller.attached_v1().unwrap();
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        // Opening: the learner's new mask is ignored (a readback mismatch),
        // so the audit finds it on G (an audit mismatch).
        os.planned_v1().ignored_set_mask.insert(learner.tid);
        let guard = open_overlap_v1(1).unwrap().unwrap();
        os.planned_v1().ignored_set_mask.remove(&learner.tid);
        // Closing: it is found on G, not L (drift), and setting G fails.
        os.planned_v1().failing_set_mask.insert(learner.tid);
        let (_, token) = guard.helper_v1();
        close_overlap_v1(Some(token));
        os.planned_v1().failing_set_mask.remove(&learner.tid);
        drop(guard);
        learner.finish_v1();
        run.finish_v1(Ok(json!({"completed_iterations": 0})))
            .unwrap();
        let degradations: Vec<_> = controller
            .run_history_v1(generation)
            .into_iter()
            .filter(|event| event.degradation)
            .collect();
        let kinds: BTreeSet<_> = degradations.iter().map(|event| event.kind).collect();
        for kind in [
            "failed_call",
            "readback_mismatch",
            "drift",
            "audit_mismatch",
        ] {
            assert!(kinds.contains(kind), "{kind}: {kinds:?}");
        }
        let receipts = receipts_v1(&output);
        assert_eq!(receipts[0]["degradation_events"], degradations.len());
        assert_eq!(
            receipts[0]["degradations"].as_array().unwrap().len(),
            degradations.len().min(MAX_KEPT_DEGRADATIONS_V1)
        );
    });
}

/// One parse-ahead plan test at a time.
static HELPER_PLAN_TESTS_V1: Mutex<()> = Mutex::new(());

/// Resets the parse-ahead plan however a test ends.
struct PlanResetV1;

impl Drop for PlanResetV1 {
    fn drop(&mut self) {
        let mut plan = helper_test_plan_v1();
        plan.controller = 0;
        plan.hold = None;
        plan.fail_spawns = 0;
        plan.panics_after_registering = 0;
    }
}

/// Offers fresh bytes and starts a helper from the calling (registered
/// collection) thread until `controller` records a new reservation: another
/// test's helper may have drained the queue first.
fn start_reserved_helper_v1(controller: &'static ControllerV1, label: &str) {
    static OFFERS: AtomicUsize = AtomicUsize::new(0);
    let reserved = |controller: &ControllerV1| {
        controller
            .history_v1()
            .iter()
            .filter(|event| event.kind == "helper_reserved")
            .count()
    };
    let before = reserved(controller);
    let started = Instant::now();
    while reserved(controller) == before {
        let offer = OFFERS.fetch_add(1, Ordering::Relaxed);
        let key = format!("cpu-placement-{label}-{}-{offer}", std::process::id());
        offer_and_start_for_test_v1(&key, format!("{{\"offer\":\"{key}\"}}").into_bytes());
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "no helper started"
        );
    }
}

fn wait_until_v1(condition: impl Fn() -> bool, what: &str) {
    let started = Instant::now();
    while !condition() {
        assert!(
            started.elapsed() < Duration::from_secs(120),
            "timed out: {what}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

/// Reservations (delta §3.2): a parse-ahead helper releases its reservation
/// only after it deregisters, on return and on unwind; after a failed spawn
/// it is released at once and nothing registers.
#[test]
fn parse_ahead_helpers_release_their_reservation_last_v1() {
    let _serial = HELPER_PLAN_TESTS_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _reset = PlanResetV1;
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    helper_test_plan_v1().controller = controller_address_v1(controller);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let (helper_child, _) = guard.helper_v1();
        let collector = WorkerV1::spawn_v1(controller, Some(os), "collector", Some(helper_child));
        for case in ["return", "unwind", "spawn failure"] {
            {
                let mut plan = helper_test_plan_v1();
                plan.panics_after_registering = usize::from(case == "unwind");
                plan.fail_spawns = usize::from(case == "spawn failure");
            }
            let before = controller.history_v1().len();
            collector.run_v1(move || start_reserved_helper_v1(controller, "reserve"));
            wait_until_v1(|| controller.reserved_helpers_v1() == 0, case);
            let events: Vec<EventV1> = controller.history_v1().split_off(before);
            let reserved = events
                .iter()
                .position(|event| event.kind == "helper_reserved")
                .unwrap();
            assert_eq!(events[reserved].tid, Some(collector.tid), "{case}");
            let released = events
                .iter()
                .position(|event| event.kind == "helper_released")
                .unwrap();
            let helper = events[released].tid.unwrap();
            if case == "spawn failure" {
                assert_eq!(helper, collector.tid, "{case}: released by the collector");
                assert!(
                    !events.iter().any(|event| event.kind == "register"),
                    "{case}: nothing registers"
                );
            } else {
                let register = events
                    .iter()
                    .position(|event| event.kind == "register" && event.tid == Some(helper))
                    .unwrap();
                let deregister = events
                    .iter()
                    .position(|event| event.kind == "deregister" && event.tid == Some(helper))
                    .unwrap();
                assert!(
                    reserved < register && register < deregister && deregister < released,
                    "{case}"
                );
                assert_eq!(events[register].detail["role"], "collection", "{case}");
                assert_eq!(events[register].detail["batch"], 1, "{case}");
                assert_eq!(events[register].detail["expected"]["mask"], "0-5", "{case}");
            }
        }
        collector.finish_v1();
        drop(guard);
        run.finish_v1(Ok(json!({}))).unwrap();
        assert!(
            degradations_v1(controller).is_empty(),
            "{:?}",
            degradations_v1(controller)
        );
    });
}

/// A parse-ahead helper held before its first statement across two runs
/// (delta §3.2): run A's detach waits for it; it registers in run A (or the
/// generation check refuses it) and never in run B; run B then attaches.
#[test]
fn a_held_helper_is_drained_before_the_next_run_attaches_v1() {
    let _serial = HELPER_PLAN_TESTS_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _reset = PlanResetV1;
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    {
        let mut plan = helper_test_plan_v1();
        plan.controller = controller_address_v1(controller);
        plan.hold = Some(Arc::clone(&gate));
    }
    on_thread_v1(controller, move || {
        let run_a = attach_v1(Path::new("/never-written"));
        let first = controller.attached_v1().unwrap();
        let collector = WorkerV1::spawn_v1(
            controller,
            Some(os),
            "collector",
            child_v1(RoleV1::Collection),
        );
        collector.run_v1(move || start_reserved_helper_v1(controller, "held"));
        collector.finish_v1();
        assert_eq!(controller.reserved_helpers_v1(), 1);
        let opened = Arc::new(AtomicBool::new(false));
        let opener = thread::spawn({
            let opened = Arc::clone(&opened);
            move || {
                thread::sleep(Duration::from_millis(300));
                // Run A is still attached: its detach waits on the helper.
                let attached = controller.attached_v1();
                opened.store(true, Ordering::SeqCst);
                let (open, wake) = &*gate;
                *open.lock().unwrap_or_else(PoisonError::into_inner) = true;
                wake.notify_all();
                assert_eq!(attached, Some(first));
            }
        });
        run_a.finish_v1(Ok(json!({}))).unwrap();
        assert!(
            opened.load(Ordering::SeqCst),
            "detach returned before the helper ran"
        );
        opener.join().unwrap();
        let run_b = attach_v1(Path::new("/never-written"));
        let second = controller.attached_v1().unwrap();
        assert_eq!(second, first + 1);
        let history = controller.history_v1();
        let helper_registrations: Vec<&EventV1> = history
            .iter()
            .filter(|event| {
                matches!(event.kind, "register" | "stale_generation")
                    && event.detail["comm"] == "trajectory-pars"
            })
            .collect();
        assert!(!helper_registrations.is_empty());
        for event in &helper_registrations {
            assert_eq!(event.generation, Some(first), "{event:?}");
        }
        let released = history
            .iter()
            .rposition(|event| event.kind == "helper_released")
            .unwrap();
        let detached = history
            .iter()
            .position(|event| event.kind == "detach" && event.generation == Some(first))
            .unwrap();
        assert!(released < detached);
        assert!(history
            .iter()
            .any(|event| event.kind == "attach" && event.generation == Some(second)));
        run_b.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// External launches (delta §3.2): each records, under the lock held until
/// the child exists, the launching thread's epoch, phase, mask and policy;
/// the run's timing member reports each once.
#[test]
fn an_external_launch_records_its_launching_placement_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let launch = || {
            controller
                .history_v1()
                .into_iter()
                .rfind(|event| event.kind == "external_launch")
                .unwrap()
                .detail
        };
        let guard = open_overlap_v1(1).unwrap().unwrap();
        assert_eq!(spawn_child_v1(|| Ok(42)).unwrap(), 42);
        let record = launch();
        assert_eq!(record["mask"], "6-7");
        assert_eq!(record["policy"], "normal");
        assert_eq!(record["role"], "learner");
        assert_eq!(record["phase"]["phase"], "overlap");
        assert_eq!(record["backend"], EXTERNAL_BACKEND_V1);
        let (helper_child, token) = guard.helper_v1();
        let helper = WorkerV1::spawn_v1(controller, Some(os), "helper", Some(helper_child));
        helper.run_v1(|| spawn_child_v1(|| Ok(())).unwrap());
        let record = launch();
        assert_eq!(
            (record["mask"].clone(), record["batch"].clone()),
            (json!("0-5"), json!(1))
        );
        close_overlap_v1(Some(token));
        let failed = spawn_child_v1(|| Err::<(), _>(io::Error::other("no such program")));
        assert!(failed.is_err());
        let record = launch();
        assert_eq!(
            (record["mask"].clone(), record["launched"].clone()),
            (json!("0-7"), json!(false))
        );
        let member = timing_member_v1(true).unwrap();
        assert_eq!(member["external_collector"], EXTERNAL_BACKEND_V1);
        assert_eq!(member["external_launches"].as_array().unwrap().len(), 3);
        let again = timing_member_v1(false).unwrap();
        assert!(again["external_launches"].as_array().unwrap().is_empty());
        assert_eq!(again["external_collector"], Value::Null);
        helper.finish_v1();
        drop(guard);
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// Inherited `SCHED_IDLE` is the expected policy only in priority mode, and
/// only from a demoted creator (delta §3.2, "Policy per role"; review round
/// 1, finding 5). In shared and partition mode, and from a creator whose own
/// expectation is normal, an idle collection thread is a policy mismatch:
/// recorded with normal as its expectation, and left as it is.
#[test]
fn inherited_idle_is_expected_only_from_a_demoted_creator_in_priority_v1() {
    for mode in [
        PlacementModeV1::Shared,
        PlacementModeV1::Partition,
        PlacementModeV1::Priority,
    ] {
        let (controller, os) = stand_in_controller_v1(mode);
        on_thread_v1(controller, move || {
            let run = attach_v1(Path::new("/never-written"));
            let me = os.enter_v1();
            // The run thread drifts to idle behind the controller's back,
            // then creates a collection thread (a solo collection), which
            // inherits it.
            os.force_v1(me, None, Some(PolicyV1::Idle));
            let collector = WorkerV1::spawn_v1(
                controller,
                Some(os),
                "collector",
                child_v1(RoleV1::Collection),
            );
            assert_eq!(
                os.thread_v1(collector.tid).unwrap().policy,
                PolicyV1::Idle,
                "{mode:?}"
            );
            let mismatches: Vec<EventV1> = degradations_v1(controller)
                .into_iter()
                .filter(|event| event.kind == "policy_mismatch" && event.tid == Some(collector.tid))
                .collect();
            assert_eq!(mismatches.len(), 1, "{mode:?}: {mismatches:?}");
            assert_eq!(mismatches[0].detail["actual_policy"], "idle", "{mode:?}");
            assert_eq!(
                expected_v1(controller, collector.tid).policy,
                PolicyV1::Normal,
                "{mode:?}"
            );
            // Never raised.
            assert_eq!(
                os.thread_v1(collector.tid).unwrap().policy,
                PolicyV1::Idle,
                "{mode:?}"
            );
            collector.finish_v1();
            os.force_v1(me, None, Some(PolicyV1::Normal));
            run.finish_v1(Ok(json!({}))).unwrap();
        });
    }
}

/// An external launch compares the launching thread's placement, read under
/// the lock held until the child exists, with that thread's expectation
/// (delta §3.2, "External collectors"; review round 1, finding 5): a drift at
/// the fork, which the child inherits for good, is a degradation event that
/// names both.
#[test]
fn an_external_launch_compares_the_launcher_with_its_expectation_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let me = os.enter_v1();
        let guard = open_overlap_v1(1).unwrap().unwrap();
        assert_eq!(os.thread_v1(me).unwrap().mask, set_v1("6-7"));
        // A clean launch first: no degradation.
        spawn_child_v1(|| Ok(())).unwrap();
        assert!(degradations_v1(controller).is_empty());
        // The run thread drifts to G just before the next launch.
        os.force_v1(me, Some(set_v1("0-7")), None);
        spawn_child_v1(|| Ok(())).unwrap();
        let launch = controller
            .history_v1()
            .into_iter()
            .rfind(|event| event.kind == "external_launch")
            .unwrap();
        assert_eq!(launch.detail["mask"], "0-7");
        let mismatches: Vec<EventV1> = degradations_v1(controller)
            .into_iter()
            .filter(|event| event.tid == Some(me))
            .collect();
        assert_eq!(mismatches.len(), 1, "{mismatches:?}");
        assert_eq!(mismatches[0].kind, "launch_mismatch");
        assert_eq!(mismatches[0].detail["expected"]["mask"], "6-7");
        assert_eq!(mismatches[0].detail["actual"]["mask"], "0-7");
        drop(guard);
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// Parse-ahead claims stay within their run (delta §3.2; review round 1,
/// finding 6): an unplaced helper never claims a placed run's queued parse,
/// and a placed run's helper never claims an unplaced one. Each helper takes
/// only parses offered under its own run.
#[test]
fn parse_ahead_claims_stay_within_their_run_v1() {
    let _serial = HELPER_PLAN_TESTS_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _reset = PlanResetV1;
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    let address = controller_address_v1(controller);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let generation = controller.attached_v1().unwrap();
        let collector = WorkerV1::spawn_v1(
            controller,
            Some(os),
            "collector",
            child_v1(RoleV1::Collection),
        );
        let key = |label: &str| {
            format!(
                "{RECORDED_CLAIM_PREFIX_V1}owned-{label}-{}",
                std::process::id()
            )
        };
        let bytes = |key: &str| format!("{{\"offer\":\"{key}\"}}").into_bytes();
        let (placed, unplaced) = (key("placed"), key("unplaced"));
        // Queued in this order: the placed run's parse, then an unplaced one
        // with an unplaced helper started for it. A helper reaches the
        // unplaced parse only past the placed one.
        {
            let placed = placed.clone();
            collector.run_v1(move || offer_for_test_v1(&placed, bytes(&placed)));
        }
        {
            let unplaced = unplaced.clone();
            thread::spawn(move || offer_and_start_for_test_v1(&unplaced, bytes(&unplaced)))
                .join()
                .unwrap();
        }
        wait_until_v1(
            || claims_for_test_v1(&unplaced).len() == 2,
            "an unplaced helper claims the unplaced parse",
        );
        assert!(
            claims_for_test_v1(&placed).is_empty(),
            "an unplaced helper claimed the placed run's parse: {:?}",
            claims_for_test_v1(&placed)
        );
        // The placed run's own helper takes its parse.
        collector.run_v1(move || start_reserved_helper_v1(controller, "owned"));
        wait_until_v1(
            || claims_for_test_v1(&placed).len() == 2,
            "the placed run's helper claims its parse",
        );
        for (_, owner, run_generation) in claims_for_test_v1(&placed) {
            assert_eq!((owner, run_generation), (Some(address), Some(generation)));
        }
        // An unplaced parse queued ahead of the run's own is left alone.
        let (other, own) = (key("other"), key("own"));
        {
            let other = other.clone();
            thread::spawn(move || offer_for_test_v1(&other, bytes(&other)))
                .join()
                .unwrap();
        }
        {
            let own = own.clone();
            collector.run_v1(move || offer_for_test_v1(&own, bytes(&own)));
        }
        collector.run_v1(move || start_reserved_helper_v1(controller, "own"));
        wait_until_v1(
            || claims_for_test_v1(&own).len() == 2,
            "the placed run's helper claims its own parse",
        );
        wait_until_v1(
            || controller.reserved_helpers_v1() == 0,
            "the placed run's helpers exit",
        );
        let taken = claims_for_test_v1(&other);
        assert!(
            taken.iter().all(|(_, owner, _)| *owner != Some(address)),
            "a placed helper claimed an unplaced parse: {taken:?}"
        );
        collector.finish_v1();
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// A parse-ahead helper whose registration unwinds still gives back its
/// place among the store's helpers, and then its reservation (delta §3.2;
/// review round 1, finding 6): its exit guard exists before it registers.
#[test]
fn a_helper_whose_registration_unwinds_releases_both_counts_v1() {
    let _serial = HELPER_PLAN_TESTS_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let _reset = PlanResetV1;
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    let address = controller_address_v1(controller);
    controller.set_test_hook_v1(Some(Arc::new(|call: &HookCallV1| {
        if call.point == HookPointV1::BeforeRegister
            && call.name.as_deref() == Some("trajectory-parse-ahead")
        {
            panic!("planned unwind in a parse-ahead helper's registration");
        }
    })));
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let collector = WorkerV1::spawn_v1(
            controller,
            Some(os),
            "collector",
            child_v1(RoleV1::Collection),
        );
        collector.run_v1(move || start_reserved_helper_v1(controller, "unwind"));
        wait_until_v1(
            || controller.reserved_helpers_v1() == 0,
            "the unwound helper's reservation is released",
        );
        assert_eq!(
            store_releases_for_test_v1(address),
            1,
            "the unwound helper kept its place among the store's helpers"
        );
        controller.set_test_hook_v1(None);
        collector.finish_v1();
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

/// Receipts are numbered under writer ownership (review round 1, finding 7):
/// a run that took the output's writer lock first keeps the first invocation
/// number, even when a later run on the same output, here a second
/// controller standing for a second process, publishes its receipt first.
#[test]
fn invocation_numbers_follow_writer_ownership_v1() {
    let (first, _) = stand_in_controller_v1(PlacementModeV1::Shared);
    let (second, _) = stand_in_controller_v1(PlacementModeV1::Priority);
    let output = scratch_v1("invocation-order");
    let later = output.clone();
    first.set_test_hook_v1(Some(Arc::new(move |call: &HookCallV1| {
        if call.point != HookPointV1::BeforeDetach {
            return;
        }
        // The first run's writer lock is released; the second run takes it,
        // runs and publishes before the first run detaches.
        let output = later.clone();
        thread::spawn(move || {
            with_installed_v1(second, || {
                let run = attach_v1(&output);
                admitted_v1().unwrap();
                run.finish_v1(Ok(json!({"completed_iterations": 7})))
                    .unwrap();
            })
        })
        .join()
        .unwrap();
    })));
    {
        let output = output.clone();
        on_thread_v1(first, move || {
            let run = attach_v1(&output);
            admitted_v1().unwrap();
            run.finish_v1(Ok(json!({"completed_iterations": 3})))
                .unwrap();
        });
    }
    first.set_test_hook_v1(None);
    let receipts = receipts_v1(&output);
    assert_eq!(receipts.len(), 2);
    assert_eq!(
        (receipts[0]["mode"].clone(), receipts[1]["mode"].clone()),
        (json!("shared"), json!("priority")),
        "invocation-000000 must be the first writer's"
    );
}

/// A receipt appears under its final name only once complete (review round
/// 1, finding 7): while it is being written no `invocation-*.json` file is
/// incomplete.
#[test]
fn a_receipt_appears_under_its_final_name_only_complete_v1() {
    let (controller, _) = stand_in_controller_v1(PlacementModeV1::Shared);
    let output = scratch_v1("receipt-publication");
    let directory = output.join(RECEIPT_DIRECTORY_V1);
    let checks = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&checks);
    with_receipt_hook_v1(
        &directory,
        move |directory| {
            for entry in std::fs::read_dir(directory).unwrap() {
                let path = entry.unwrap().path();
                let name = path.file_name().unwrap().to_str().unwrap().to_owned();
                if name.starts_with("invocation-") && name.ends_with(".json") {
                    let bytes = std::fs::read(&path).unwrap();
                    assert!(
                        serde_json::from_slice::<Value>(&bytes).is_ok(),
                        "{name} is visible before it is complete"
                    );
                }
            }
            seen.fetch_add(1, Ordering::SeqCst);
        },
        || {
            let output = output.clone();
            on_thread_v1(controller, move || {
                let run = attach_v1(&output);
                admitted_v1().unwrap();
                run.finish_v1(Ok(json!({}))).unwrap();
            })
        },
    );
    assert_eq!(checks.load(Ordering::SeqCst), 1);
    assert_eq!(receipts_v1(&output).len(), 1);
}

/// The receipt keeps the audit's details in production (delta §3.2, "The
/// audit"; review round 1, NIT): every transition and audit with its
/// checked, exited and unregistered threads, and each mismatch and each
/// repair with its outcome, not only their counts.
#[test]
fn the_receipt_keeps_every_audit_detail_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Partition);
    let output = scratch_v1("audit-details");
    let written = output.clone();
    on_thread_v1(controller, move || {
        let run = attach_v1(&written);
        admitted_v1().unwrap();
        let learner =
            WorkerV1::spawn_v1(controller, Some(os), "learner", child_v1(RoleV1::Learner));
        let guard = open_overlap_v1(1).unwrap().unwrap();
        let (_, token) = guard.helper_v1();
        close_overlap_v1(Some(token));
        // An obsolete change, which the audit reports and repairs.
        os.force_v1(learner.tid, Some(set_v1("6-7")), None);
        controller.audit_for_test_v1();
        drop(guard);
        let learner_tid = learner.tid;
        learner.finish_v1();
        run.finish_v1(Ok(json!({}))).unwrap();
        let receipts = receipts_v1(&written);
        let events = receipts[0]["events"]
            .as_array()
            .unwrap_or_else(|| panic!("the receipt keeps no events: {}", receipts[0]));
        let kinds: BTreeSet<&str> = events
            .iter()
            .filter_map(|event| event["kind"].as_str())
            .collect();
        for kind in [
            "attach",
            "open_overlap",
            "close_overlap",
            "obsolete_close",
            "rejoin",
            "audit",
            "audit_mismatch",
            "repair",
            "detach",
        ] {
            assert!(kinds.contains(kind), "{kind}: {kinds:?}");
        }
        let repair = events
            .iter()
            .find(|event| event["kind"] == "repair" && event["tid"] == json!(learner_tid))
            .map(|event| event["detail"]["mask"].clone());
        assert_eq!(repair, Some(json!("0-7")));
        let audit = events
            .iter()
            .find(|event| event["kind"] == "audit")
            .unwrap();
        for member in ["checked", "exited", "unregistered_count", "unregistered"] {
            assert!(audit["detail"].get(member).is_some(), "{member}: {audit}");
        }
        assert_eq!(receipts[0]["events_dropped"], 0);
    });
}

/// The same controller against the kernel (M1.2: each thread's effective
/// mask and policy at every phase, registered and unregistered alike).
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
mod kernel {
    use super::super::test_support_v1::platform_controller_v1;
    use super::*;

    /// Every registered thread's actual placement equals its expectation,
    /// and the unregistered thread keeps the mask it started with.
    fn check_v1(controller: &ControllerV1, unregistered: (i32, CpuSetV1), phase: &str) {
        let os = controller.os_v1();
        for (tid, role, batch, expected) in controller.registered_v1() {
            let actual = PlacementV1 {
                mask: os.mask_v1(tid).unwrap(),
                policy: os.policy_v1(tid).unwrap(),
            };
            assert_eq!(
                actual, expected,
                "{phase}: thread {tid}, {role:?} batch {batch:?}"
            );
        }
        assert_eq!(
            os.mask_v1(unregistered.0).unwrap(),
            unregistered.1,
            "{phase}: unregistered"
        );
    }

    #[test]
    fn kernel_threads_get_their_masks_and_policies_at_every_phase_v1() {
        for (mode, split) in [
            (PlacementModeV1::Partition, Some(1)),
            (PlacementModeV1::Priority, None),
            (PlacementModeV1::Shared, None),
        ] {
            let controller = platform_controller_v1(mode, split)
                .unwrap_or_else(|| panic!("{mode:?}: a partition needs two granted CPUs"));
            on_thread_v1(controller, move || {
                let os = controller.os_v1();
                let (g, c, l) = controller.sets_v1();
                let partition = mode == PlacementModeV1::Partition;
                let priority = mode == PlacementModeV1::Priority;
                let run = attach_v1(Path::new("/never-written"));
                let me = os.tid_v1();
                let learner =
                    WorkerV1::spawn_v1(controller, None, "learner", child_v1(RoleV1::Learner));
                let bystander = WorkerV1::spawn_v1(controller, None, "bystander", None);
                let unregistered = (bystander.tid, os.mask_v1(bystander.tid).unwrap());
                check_v1(controller, unregistered, "solo");
                let guard = open_overlap_v1(1).unwrap().unwrap();
                check_v1(controller, unregistered, "open");
                if partition {
                    assert_eq!(os.mask_v1(me).unwrap(), l);
                }
                let (helper_child, token) = guard.helper_v1();
                let helper = WorkerV1::spawn_v1(controller, None, "helper", Some(helper_child));
                let collector = helper.run_v1(move || {
                    WorkerV1::spawn_v1(controller, None, "collector", child_v1(RoleV1::Collection))
                });
                check_v1(controller, unregistered, "overlap");
                if partition {
                    assert_eq!(os.mask_v1(helper.tid).unwrap(), c);
                    assert_eq!(os.mask_v1(collector.tid).unwrap(), c);
                    assert_eq!(os.mask_v1(learner.tid).unwrap(), l);
                }
                if priority {
                    assert_eq!(os.policy_v1(helper.tid).unwrap(), PolicyV1::Idle);
                    assert_eq!(os.policy_v1(collector.tid).unwrap(), PolicyV1::Idle);
                    assert_eq!(os.policy_v1(me).unwrap(), PolicyV1::Normal);
                }
                helper.run_v1(move || close_overlap_v1(Some(token)));
                check_v1(controller, unregistered, "closed");
                for tid in [me, learner.tid, helper.tid, collector.tid] {
                    assert_eq!(os.mask_v1(tid).unwrap(), g, "closed: {tid}");
                }
                let late = collector.run_v1(move || {
                    WorkerV1::spawn_v1(controller, None, "late-parse", child_v1(RoleV1::Collection))
                });
                check_v1(controller, unregistered, "late child");
                if priority {
                    assert_eq!(os.policy_v1(late.tid).unwrap(), PolicyV1::Idle);
                    assert_eq!(os.policy_v1(helper.tid).unwrap(), PolicyV1::Idle);
                }
                drop(guard);
                check_v1(controller, unregistered, "rejoined");
                assert_eq!(os.mask_v1(me).unwrap(), g);
                for worker in [late, collector, helper, learner, bystander] {
                    worker.finish_v1();
                }
                run.finish_v1(Ok(json!({}))).unwrap();
                assert!(
                    degradations_v1(controller).is_empty(),
                    "{:?}",
                    degradations_v1(controller)
                );
            });
        }
    }

    /// An external child inherits exactly the placement recorded for it,
    /// with a close racing each launch; a child launched after the close
    /// records, and runs on, G.
    #[test]
    fn kernel_an_external_child_inherits_the_recorded_placement_v1() {
        let controller = platform_controller_v1(PlacementModeV1::Partition, Some(1))
            .expect("a partition needs two granted CPUs");
        on_thread_v1(controller, move || {
            let os = controller.os_v1();
            let run = attach_v1(Path::new("/never-written"));
            let launch = || -> Value {
                controller
                    .history_v1()
                    .into_iter()
                    .rfind(|event| event.kind == "external_launch")
                    .unwrap()
                    .detail
            };
            let inherited = |child: &std::process::Child| {
                let pid = child.id() as i32;
                (
                    json!(os.mask_v1(pid).unwrap()),
                    json!(os.policy_v1(pid).unwrap()),
                )
            };
            for round in 0..20 {
                let guard = open_overlap_v1(round).unwrap().unwrap();
                let (_, token) = guard.helper_v1();
                let racer = thread::spawn(move || {
                    thread::sleep(Duration::from_micros(200 * round as u64));
                    close_overlap_v1(Some(token));
                });
                let mut child =
                    spawn_child_v1(|| std::process::Command::new("sleep").arg("30").spawn())
                        .unwrap();
                racer.join().unwrap();
                let record = launch();
                assert_eq!(
                    (record["mask"].clone(), record["policy"].clone()),
                    inherited(&child),
                    "round {round}"
                );
                child.kill().unwrap();
                child.wait().unwrap();
                drop(guard);
            }
            let (g, _, _) = controller.sets_v1();
            let mut child =
                spawn_child_v1(|| std::process::Command::new("sleep").arg("30").spawn()).unwrap();
            let record = launch();
            assert_eq!(record["mask"], json!(g));
            assert_eq!(
                (record["mask"].clone(), record["policy"].clone()),
                inherited(&child)
            );
            child.kill().unwrap();
            child.wait().unwrap();
            run.finish_v1(Ok(json!({}))).unwrap();
            assert!(
                degradations_v1(controller).is_empty(),
                "{:?}",
                degradations_v1(controller)
            );
        });
    }
}

#[test]
fn receipt_invocations_continue_past_six_digits_v1() {
    let output = scratch_v1("invocation-width");
    let directory = output.join(RECEIPT_DIRECTORY_V1);
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("invocation-999999.json"), b"earlier").unwrap();
    let first = reserve_invocation_v1(&output).unwrap();
    assert_eq!(first.index, 1_000_000);
    publish_receipt_v1(&json!({"invocation": first.index}), Some(&first)).unwrap();
    let next = reserve_invocation_v1(&output).unwrap();
    assert_eq!(
        next.index, 1_000_001,
        "a published seven-digit number was reused"
    );
    std::fs::write(directory.join(invocation_name_v1(usize::MAX)), b"last").unwrap();
    assert!(
        reserve_invocation_v1(&output).is_err(),
        "the sequence overflowed"
    );
}

#[test]
fn receipt_publication_keeps_a_stable_reservation_v1() {
    let output = scratch_v1("invocation-stable");
    let receipt = reserve_invocation_v1(&output).unwrap();
    let directory = output.join(RECEIPT_DIRECTORY_V1);
    let reserved = std::fs::read_dir(&directory)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    publish_receipt_v1(&json!({"invocation": receipt.index}), Some(&receipt)).unwrap();
    assert!(
        reserved.iter().any(|path| path.exists()),
        "no reservation survives publication"
    );
}

#[test]
fn receipt_publication_never_replaces_an_existing_final_v1() {
    let output = scratch_v1("invocation-no-clobber");
    let receipt = reserve_invocation_v1(&output).unwrap();
    let earlier = br#"{"invocation":0,"completed_iterations":5}"#;
    std::fs::write(&receipt.path, earlier).unwrap();
    let result = publish_receipt_v1(&json!({"invocation": 0}), Some(&receipt));
    assert_eq!(
        std::fs::read(&receipt.path).unwrap(),
        earlier,
        "prior receipt was overwritten"
    );
    assert!(
        result.is_err(),
        "publication succeeded over a prior receipt"
    );
}

#[test]
fn placement_audits_retain_all_events_and_live_bystanders_v1() {
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let ready = Arc::new(std::sync::Barrier::new(66));
        let release = Arc::new(std::sync::Barrier::new(66));
        let bystanders: Vec<_> = (0..65)
            .map(|_| {
                let ready = Arc::clone(&ready);
                let release = Arc::clone(&release);
                os.spawn_v1("audit-bystander", move || {
                    ready.wait();
                    release.wait();
                })
            })
            .collect();
        ready.wait();
        controller.audit_for_test_v1();
        release.wait();
        for bystander in bystanders {
            bystander.join().unwrap();
        }
        let (names, count, dropped) = {
            let mut state = controller.lock_v1();
            for _ in 0..4096 {
                controller.record_v1(&mut state, "rejoin", false, None, Value::Null);
            }
            let receipt = controller.receipt_v1(&state, Ok(&Value::Null));
            let events = receipt["events"].as_array().unwrap();
            let audit = events
                .iter()
                .rfind(|entry| entry["kind"] == "audit")
                .unwrap();
            let unregistered = audit["detail"]["unregistered"].as_array().unwrap();
            let bystanders = unregistered
                .iter()
                .filter(|entry| entry["comm"] == "audit-bystander")
                .count();
            let summary = (
                bystanders,
                events
                    .iter()
                    .filter(|entry| entry["kind"] == "rejoin")
                    .count(),
                receipt["events_dropped"].clone(),
            );
            state.run.as_mut().unwrap().events.clear();
            summary
        };
        assert_eq!((names, count, dropped), (65, 4096, json!(0)));
        run.finish_v1(Ok(json!({}))).unwrap();
    });
}

#[test]
fn a_helper_does_not_claim_after_detach_begins_v1() {
    let _serial = HELPER_PLAN_TESTS_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let (controller, os) = stand_in_controller_v1(PlacementModeV1::Shared);
    on_thread_v1(controller, move || {
        let run = attach_v1(Path::new("/never-written"));
        let generation = controller.attached_v1().unwrap();
        let (claim_tx, claim_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        let first = AtomicBool::new(true);
        controller.set_test_hook_v1(Some(Arc::new(move |call: &HookCallV1| {
            if call.point == HookPointV1::BeforeParseClaim
                && call.role == RoleV1::Collection
                && call.generation == generation
                && first.swap(false, Ordering::SeqCst)
            {
                claim_tx.send(()).unwrap();
                release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(30))
                    .unwrap();
            }
        })));
        let collector = WorkerV1::spawn_v1(
            controller,
            Some(os),
            "collector",
            child_v1(RoleV1::Collection),
        );
        let key = format!(
            "{RECORDED_CLAIM_PREFIX_V1}{}-detach-claim",
            controller_address_v1(controller)
        );
        let offered = key.clone();
        collector.run_v1(move || {
            wait_until_v1(
                || {
                    offer_and_start_for_test_v1(&offered, b"{}".to_vec());
                    controller.reserved_helpers_v1() == 1
                },
                "a helper reservation",
            );
        });
        collector.finish_v1();
        claim_rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the helper reached its first claim");
        let release = thread::spawn(move || {
            wait_until_v1(
                || {
                    controller
                        .lock_v1()
                        .run
                        .as_ref()
                        .is_some_and(|run| run.detaching)
                },
                "the run to begin detaching",
            );
            release_tx.send(()).unwrap();
        });
        run.finish_v1(Ok(json!({}))).unwrap();
        release.join().unwrap();
        controller.set_test_hook_v1(None);
        assert!(
            claims_for_test_v1(&key).is_empty(),
            "a parse was claimed after detach began"
        );
    });
}
