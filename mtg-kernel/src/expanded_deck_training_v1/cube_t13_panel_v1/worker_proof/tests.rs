use super::*;
use crate::test_temp_dir_v1::TempTestDir;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

fn reader(root: &TempTestDir) -> FilesV1 {
    FilesV1::new(
        &root.path().join("worker.progress"),
        std::process::id(),
        &"ab".repeat(32),
    )
    .unwrap()
}

fn setup(ms: &AtomicU64) -> (TempTestDir, Run<impl Fn() -> Instant + Sync + '_>) {
    let root = TempTestDir::new_v1("t13-proof");
    fs::create_dir_all(root.path()).unwrap();
    let origin = Instant::now();
    let output = Output::create(reader(&root), 10, origin).unwrap();
    let clock = Worker::with_clock(10..12, move || {
        origin + Duration::from_millis(ms.load(Ordering::Relaxed))
    });
    let run = Run {
        clock,
        output: Mutex::new(output),
    };
    (root, run)
}

fn accept(active: &mut ActiveKey<'_, impl Fn() -> Instant>, progress: &WorkerProgress, n: u64) {
    active.accepted(n);
    assert_eq!(
        progress.decision_counter().fetch_add(1, Ordering::Relaxed),
        n - 1
    );
}

#[test]
fn issue1342_t13_proof_terminal_and_finish_cover_the_unsampled_tail() {
    for delay in [599_900, 600_000, 600_100] {
        for steps in 0..=2 {
            let ms = AtomicU64::new(0);
            let (root, run) = setup(&ms);
            let files = reader(&root);
            let progress = WorkerProgress::new(10);
            let mut active = run.begin(10).unwrap();
            if steps != 0 {
                accept(&mut active, &progress, 1);
            }
            ms.store(delay, Ordering::Relaxed);
            if steps == 2 {
                accept(&mut active, &progress, 2);
            }
            // No inspector tick between start and return, including when
            // the final successful step and the seal have the same time.
            let expired = delay >= 600_000;
            let result = run.finish(active, progress.sample());
            assert_eq!(result.is_err(), expired);
            let end = files.read_seal(10, steps).unwrap();
            assert_eq!(end.expired(), expired);
            assert_eq!(end.max_gap_ns, delay * 1_000_000);
            assert_eq!(end.observed_ns, delay * 1_000_000);
            assert_eq!(end.last_accepted_ns.is_none(), steps == 0);
            assert!(files.read_seal(10, steps + 1).is_err());
            assert!(files.read_seal(11, steps).is_err());
            let gap = files.read_gap(10).unwrap();
            assert_eq!(gap.is_some(), expired);
            if let Some(gap) = gap {
                assert_eq!(gap.accepted, steps.min(1));
                assert_eq!(gap.max_gap_ns, end.max_gap_ns);
                assert_eq!(
                    gap.event,
                    if steps == 2 {
                        EventV1::GapBeforeStep
                    } else {
                        EventV1::GapAtFinish
                    }
                );
                assert!(files.read_gap(11).is_err());
                assert!(run.begin(11).is_err());
            }
        }
    }
}

#[test]
fn issue1342_t13_proof_unwind_preserves_only_an_observed_gap() {
    for delay in [599_999, 600_000] {
        let ms = AtomicU64::new(0);
        let (root, run) = setup(&ms);
        let files = reader(&root);
        let progress = WorkerProgress::new(10);
        let disconnected = AtomicBool::new(false);
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run.watch::<()>(
                &progress,
                // Only disconnection wakes this reader. No live ticks. If
                // nothing does, it ends at the limit, and the test says so.
                |stop| {
                    let woken = stop.recv_timeout(Duration::from_secs(120));
                    let gone = woken == Err(mpsc::RecvTimeoutError::Disconnected);
                    disconnected.store(gone, Ordering::Relaxed);
                    woken.is_ok()
                },
                || {
                    let mut active = run.begin(10).unwrap();
                    ms.store(delay, Ordering::Relaxed);
                    accept(&mut active, &progress, 1);
                    // Reaping much later is not evidence of another gap.
                    ms.store(1_800_000, Ordering::Relaxed);
                    panic!("synthetic failure after a step")
                },
            )
        }))
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"synthetic failure after a step")
        );
        assert!(
            disconnected.load(Ordering::Relaxed),
            "nobody let the reader go"
        );
        assert!(files.read(&seal_name(10), 10).unwrap().is_none());
        assert!(files.read_live(10).unwrap().is_none());
        let gap = files.read_gap(10).unwrap();
        assert_eq!(gap.is_some(), delay == 600_000);
        if let Some(gap) = gap {
            assert_eq!(gap.event, EventV1::GapBeforeStep);
            assert_eq!(gap.accepted, 0);
            assert_eq!(gap.observed_ns, 600_000_000_000);
        }
    }
}

#[test]
fn issue1342_t13_proof_inspector_reports_while_play_is_blocked() {
    let ms = AtomicU64::new(0);
    let (root, run) = setup(&ms);
    let files = reader(&root);
    let progress = WorkerProgress::new(10);
    let mut active = run.begin(10).unwrap();
    accept(&mut active, &progress, 1);
    ms.store(599_999, Ordering::Relaxed);
    run.inspect(&progress).unwrap();
    assert!(files.read_gap(10).unwrap().is_none());
    let (wake, wait) = mpsc::channel();
    let (alive, done) = mpsc::channel::<()>();
    let gave_up = AtomicBool::new(false);
    let note = &gave_up;
    let result = run.watch(
        &progress,
        move |_| {
            // Disconnect done when the real inspector thread returns.
            let _keep_open = &alive;
            let woken = wait.recv_timeout(Duration::from_secs(120));
            // Sending can still succeed after the limit, so it leaves a note.
            if woken == Err(mpsc::RecvTimeoutError::Timeout) {
                note.store(true, Ordering::Relaxed);
            }
            woken.is_ok()
        },
        || {
            ms.store(600_000, Ordering::Relaxed);
            wake.send(()).unwrap();
            drop(wake);
            let ended = done.recv_timeout(Duration::from_secs(120));
            assert_eq!(ended, Err(mpsc::RecvTimeoutError::Disconnected));
            let first = files.read_gap(10).unwrap().unwrap();
            assert_eq!(first.event, EventV1::GapWhileLive);
            assert_eq!(first.accepted, 1);
            assert_eq!(first.max_gap_ns, 600_000_000_000);
            assert!(files.read_seal(10, 1).is_err());
            ms.store(600_100, Ordering::Relaxed);
            accept(&mut active, &progress, 2);
            assert!(run.finish(active, progress.sample()).is_err());
            assert_eq!(files.read_gap(10).unwrap(), Some(first));
            assert!(files.read_seal(10, 2).unwrap().expired());
            assert!(run.begin(11).is_err());
            Err::<(), _>("T13 key 10: encoder_refusal".into())
        },
    );
    assert!(
        !gave_up.load(Ordering::Relaxed),
        "nobody woke the inspector"
    );
    assert_eq!(result.unwrap_err(), "T13 key 10: encoder_refusal");
}

#[test]
fn issue1342_t13_proof_delayed_live_reader_and_long_idle_rollover() {
    let ms = AtomicU64::new(0);
    let (root, run) = setup(&ms);
    let files = reader(&root);
    let progress = WorkerProgress::new(10);
    let mut active = run.begin(10).unwrap();
    for n in 1..=3 {
        ms.store(n * 599_900, Ordering::Relaxed);
        accept(&mut active, &progress, n);
        ms.store(n * 599_900 + 350, Ordering::Relaxed);
        run.inspect(&progress).unwrap();
        let live = files.read_live(10).unwrap().unwrap();
        assert_eq!(live.accepted, n);
        assert_eq!(live.max_gap_ns, 599_900_000_000);
        assert_eq!(live.last_accepted_ns, Some(n * 599_900_000_000));
        assert!(!live.expired());
    }
    run.finish(active, progress.sample()).unwrap();
    let first = files.read_seal(10, 3).unwrap();
    assert_eq!(first.max_gap_ns, 599_900_000_000);
    ms.store(3_600_000, Ordering::Relaxed);
    progress.begin(11);
    let next = run.begin(11).unwrap();
    assert!(files.read_live(11).is_err());
    run.inspect(&progress).unwrap();
    assert_eq!(files.read_live(11).unwrap().unwrap().accepted, 0);
    run.finish(next, progress.sample()).unwrap();
    let end = files.read_seal(11, 0).unwrap();
    assert!(end.started_ns > first.observed_ns + 600_000_000_000);
    assert_eq!(end.max_gap_ns, 0);
    assert_eq!(end.last_accepted_ns, None);
    assert_eq!(files.read_seal(10, 3).unwrap(), first);
    assert!(files.read_gap(11).unwrap().is_none());
}

#[test]
fn issue1342_t13_proof_counter_loss_is_not_expiry_and_preserves_prior_gap() {
    for known in [false, true] {
        let ms = AtomicU64::new(0);
        let (root, run) = setup(&ms);
        let files = reader(&root);
        let progress = WorkerProgress::new(10);
        let mut active = run.begin(10).unwrap();
        if known {
            ms.store(600_000, Ordering::Relaxed);
            accept(&mut active, &progress, 1);
        }
        // The unobserved success could have occurred inside the deadline.
        progress.decision_counter().fetch_add(1, Ordering::Relaxed);
        ms.store(1_200_100, Ordering::Relaxed);
        assert_eq!(run.inspect(&progress).is_err(), known);
        let error = run.finish(active, progress.sample()).unwrap_err();
        assert!(error.contains("proof lost"));
        assert_eq!(error.contains("decision gap"), known);
        assert!(files.read_seal(10, progress.sample().1).is_err());
        assert!(files.read_live(10).unwrap().is_none());
        let gap = files.read_gap(10).unwrap();
        assert_eq!(gap.is_some(), known);
        if let Some(gap) = gap {
            assert_eq!(gap.event, EventV1::GapBeforeStep);
            assert_eq!(gap.observed_ns, 600_000_000_000);
        }
        assert!(run.begin(11).is_err());
    }
}

#[test]
fn issue1342_t13_proof_publication_failures_are_sticky_and_never_overwrite() {
    for blocked in ["live.tmp", "seal-00010.json", "gap.json.tmp"] {
        let ms = AtomicU64::new(0);
        let (root, run) = setup(&ms);
        let files = reader(&root);
        let progress = WorkerProgress::new(10);
        let active = run.begin(10).unwrap();
        let collision = files.directory().join(blocked);
        fs::write(&collision, b"existing").unwrap();
        if blocked == "gap.json.tmp" {
            ms.store(600_000, Ordering::Relaxed);
        }
        if blocked != "seal-00010.json" {
            assert!(run.inspect(&progress).unwrap_err().contains("proof lost"));
        }
        let failure = run.finish(active, progress.sample()).unwrap_err();
        assert!(failure.contains("proof lost"));
        assert_eq!(failure.contains("decision gap"), blocked == "gap.json.tmp");
        assert_eq!(fs::read(collision).unwrap(), b"existing");
        assert!(run.begin(11).is_err());
        assert!(files.read_gap(10).unwrap().is_none());
        if blocked == "seal-00010.json" {
            assert!(files.read_seal(10, 0).is_err());
        } else {
            // The independent seal can still attest to an interval, even
            // though the failed transport forbids dispatching another key.
            let seal = files.read_seal(10, 0).unwrap();
            assert_eq!(seal.expired(), blocked == "gap.json.tmp");
        }
    }
}

#[test]
fn issue1342_t13_proof_lost_live_transport_still_reports_a_later_stall() {
    let ms = AtomicU64::new(0);
    let (root, run) = setup(&ms);
    let files = reader(&root);
    let progress = WorkerProgress::new(10);
    let active = run.begin(10).unwrap();
    fs::write(files.directory().join("live.tmp"), b"occupied").unwrap();
    let mut ticks = [1, 600_000].into_iter();
    let result = run.watch(
        &progress,
        |_| {
            let Some(at) = ticks.next() else {
                return false;
            };
            ms.store(at, Ordering::Relaxed);
            true
        },
        || Ok(()),
    );
    let error = result.unwrap_err();
    assert!(error.contains("proof lost") && error.contains("decision gap"));
    assert_eq!(files.read_gap(10).unwrap().unwrap().accepted, 0);
    assert!(files.read_live(10).unwrap().is_none());
    assert!(run.finish(active, progress.sample()).is_err());
    assert!(files.read_seal(10, 0).unwrap().expired());
    assert!(run.begin(11).is_err());
}

#[test]
fn issue1342_t13_proof_same_process_and_key_do_not_authorize_a_different_request() {
    let root = TempTestDir::new_v1("t13-proof-binding");
    fs::create_dir_all(root.path()).unwrap();
    let path = root.path().join("worker.progress");
    let first = Run::create(&path, &"ab".repeat(32), 10..12).unwrap();
    let other = Run::create(&path, &"cd".repeat(32), 10..12).unwrap();
    let active = first.begin(10).unwrap();
    let error = other.finish(active, (10, 0)).unwrap_err();
    assert!(error.contains("proof lost"));
    assert!(other.begin(11).is_err());
    for pin in ["ab", "cd"] {
        let files = FilesV1::new(&path, std::process::id(), &pin.repeat(32)).unwrap();
        assert!(files.read_seal(10, 0).is_err());
        assert!(files.read_gap(10).unwrap().is_none());
    }
}

#[test]
fn issue1342_t13_proof_rejects_reuse_stale_identity_and_partial_or_invalid_records() {
    let ms = AtomicU64::new(0);
    let (root, run) = setup(&ms);
    let files = reader(&root);
    let path = root.path().join("worker.progress");
    assert!(Run::create(&path, &files.part_sha256, 10..12).is_err());
    assert!(FilesV1::new(&path, files.pid, "../bad").is_err());
    assert!(FilesV1::new(&path, 0, &files.part_sha256).is_err());
    let progress = WorkerProgress::new(10);
    let mut active = run.begin(10).unwrap();
    ms.store(1, Ordering::Relaxed);
    accept(&mut active, &progress, 1);
    ms.store(2, Ordering::Relaxed);
    run.finish(active, progress.sample()).unwrap();
    let record = files.read_seal(10, 1).unwrap();
    let bytes = record.bytes().unwrap();
    let seal = files.directory().join(seal_name(10));
    assert_eq!(fs::read(&seal).unwrap(), bytes);
    fs::write(files.directory().join(seal_name(11)), &bytes).unwrap();
    assert!(files.read_seal(11, 1).is_err());
    fs::write(files.directory().join("gap.json"), &bytes).unwrap();
    assert!(files.read_gap(10).is_err());
    let mut bad = record.clone();
    bad.pid = if files.pid == 1 { 2 } else { 1 };
    let mut wrong_pin = record.clone();
    wrong_pin.part_sha256 = "cd".repeat(32);
    let mut wrong_time = record.clone();
    wrong_time.last_accepted_ns = Some(record.observed_ns + 1);
    let mut wrong_max = record.clone();
    wrong_max.max_gap_ns = 0;
    let mut wrong_kind = record.clone();
    wrong_kind.event = EventV1::Live;
    for changed in [bad, wrong_pin, wrong_time, wrong_max, wrong_kind] {
        fs::write(&seal, changed.bytes().unwrap()).unwrap();
        assert!(files.read_seal(10, 1).is_err());
    }
    let duplicate = String::from_utf8(bytes.clone())
        .unwrap()
        .replacen('{', r#"{"key":10,"#, 1);
    for invalid in [
        bytes[..bytes.len() - 1].to_vec(),
        bytes[..bytes.len() / 2].to_vec(),
        [bytes.as_slice(), bytes.as_slice()].concat(),
        duplicate.into_bytes(),
        vec![b' '; MAX_BYTES as usize + 1],
    ] {
        fs::write(&seal, invalid).unwrap();
        assert!(files.read_seal(10, 1).is_err());
    }
}

#[test]
fn issue1342_t13_proof_real_worker_binds_raw_request_and_only_seals_v2() {
    let handle = std::thread::Builder::new()
        .stack_size(16 << 20)
        .spawn(exercise_worker)
        .unwrap();
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

struct BrokenJournal;

impl Write for BrokenJournal {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::Error::other("synthetic journal failure"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn exercise_worker() {
    use super::super::{play_part_v1, sha, PART_V2, PROFILE_V2};
    use crate::expanded_deck_training_v1 as trainer;
    use crate::expanded_deck_training_v1::cube_d9_collector_v1::write_fixture_export_v1;
    use crate::expanded_deck_training_v1::tests::deck_format_tests::episode;
    use crate::flat_policy_v2::FlatDecisionErrorV2;
    use crate::priority_action_windows_v1::SeatPriorityWindowsV1;
    use crate::sideboard::DeckFormatV1;
    use serde_json::{json, Value};

    let root = TempTestDir::new_v1("t13-proof-worker");
    let source = write_fixture_export_v1(root.path(), &"55".repeat(32))
        .unwrap()
        .source;
    let checkpoint = source.checkpoint.as_ref().unwrap();
    let saved = trainer::read_checkpoint_v1(checkpoint).unwrap();
    let lists = ["Island", "Plains"].map(|name| trainer::ExpandedDeckListV1 {
        label: name.to_owned(),
        mainboard: vec![crate::card_def::card_id_by_name(name).unwrap(); 40],
        sideboard: vec![],
    });
    let mut spec = episode(lists, true, Some(DeckFormatV1::Limited40V1));
    spec.starting_player = 0;
    spec.priority_windows = Some([SeatPriorityWindowsV1::EngineWindowsV1; 2]);
    spec.max_stack_objects = Some(128);
    spec.max_physical_decisions = 16_384;
    spec.max_policy_steps = 32_768;
    spec.flat_v9 = true;
    spec.cube_flat_action_contract = true;
    let path = root.path().join("progress");
    for (v2, arm, step) in [
        (false, "initial-weights", 0),
        (true, "initial-weights", 0),
        (true, "uniform", 2),
    ] {
        spec.seed = 0x1342_0013_3000 + u64::from(v2) + step;
        spec.hand_knowledge_by_name_v2 = v2;
        let mut request = json!({
            "schema": "cube-t13-part/v1", "first_key": 10, "arm": arm,
            "source": source, "episodes": [spec],
        });
        if v2 {
            request["schema"] = json!(PART_V2);
            request["cube_hand_profile"] = json!(PROFILE_V2);
            request["hand_knowledge_by_name_v2"] = json!(true);
            request["episodes"][0]["cube_hand_profile"] = json!(PROFILE_V2);
            request["expected_model"] = json!({
                "kind": "id-only", "checkpoint_sha256": checkpoint.sha256,
                "tensor_state_sha256": saved.state_sha256,
            });
        }
        let raw = serde_json::to_vec_pretty(&request).unwrap();
        let digest = sha(&raw);
        let files = FilesV1::new(&path, std::process::id(), &digest).unwrap();
        if v2 && step == 0 {
            let broken = root.path().join("failed-start");
            let failure = play_part_v1(&raw, &broken, BrokenJournal).unwrap_err();
            assert!(failure.contains("synthetic journal failure"));
            let records = FilesV1::new(&broken, std::process::id(), &digest).unwrap();
            assert_eq!(records.read_seal(10, 0).unwrap().last_accepted_ns, None);
        }
        let mut journal = Vec::new();
        trainer::inject_refusal_for_test_v1(
            spec.seed,
            step,
            FlatDecisionErrorV2::UnsupportedVisibleObservation,
        );
        let failure = play_part_v1(&raw, &path, &mut journal).unwrap_err();
        assert_eq!(failure, "T13 key 10: encoder_refusal");
        let rows: Vec<Value> = std::str::from_utf8(&journal)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1]["status"], "encoder_refusal");
        let count = rows[1]["decisions"].as_u64().unwrap();
        assert_eq!(count, step);
        assert_eq!(rows[1]["outcome"]["submitted_actions"], count);
        if v2 {
            let seal = files.read_seal(10, count).unwrap();
            assert_eq!(seal.pid, std::process::id());
            assert_eq!(rows[1]["part_sha256"], seal.part_sha256);
            assert_eq!(seal.last_accepted_ns.is_none(), step == 0);
            assert!(!seal.expired());
            assert!(files.read_seal(10, count + 1).is_err());
            assert!(files.read_gap(10).unwrap().is_none());
        } else {
            assert!(!files.directory().exists());
            assert!(rows[1].get("part_sha256").is_none());
        }
    }
}
