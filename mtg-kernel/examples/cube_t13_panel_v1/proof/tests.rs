//! Synthetic request headers, journal bytes and worker proof. No game,
//! subprocess, sleep, real request or model is involved in these controls.

use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "cube-t13-supervisor-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn pin(&self, name: &str, request: &Value) -> PinnedPart {
        let path = self.0.join(name);
        let bytes = serde_json::to_vec_pretty(request).unwrap();
        fs::write(&path, &bytes).unwrap();
        PinnedPart {
            path,
            sha256: digest(&bytes),
        }
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Only the fields consumed by the supervisor. These objects deliberately
// cannot be admitted by a worker as actual games.
fn request(first: u64, count: u64, arm: &str) -> Value {
    let episodes: Vec<_> = (first..first + count)
        .map(|key| {
            json!({
                "id": format!("case-{key}"), "seed": key + 100,
                "learner_seat": key % 2, "starting_player": 0,
                "cube_hand_profile": PROFILE, "hand_knowledge_by_name_v2": true,
            })
        })
        .collect();
    json!({
        "schema": PART, "first_key": first, "arm": arm,
        "cube_hand_profile": PROFILE, "hand_knowledge_by_name_v2": true,
        "expected_model": {
            "kind": "id-only", "checkpoint_sha256": "ab".repeat(32),
            "tensor_state_sha256": "cd".repeat(32),
        },
        "source": {
            "checkpoint": {"sha256": "ab".repeat(32)},
            "play_import": {"sha256": "ef".repeat(32)},
            "feature_transfer": {
                "expected_feature_contract_digest": "contract-v9",
                "expected_feature_encoding_digest": "encoding-v9",
            },
        },
        "episodes": episodes,
    })
}

fn expected(value: &Value) -> Expected {
    let bytes = serde_json::to_vec(value).unwrap();
    Expected::read(&bytes, &digest(&bytes)).unwrap()
}

fn exit(code: i32) -> Exit {
    Exit {
        success: code == 0,
        code: Some(code),
        description: format!("synthetic exit {code}"),
        termination_requested: false,
    }
}

fn retained(path: &Path) -> Value {
    let bytes = fs::read(path).unwrap();
    assert!(bytes.ends_with(b"\n"));
    serde_json::from_slice(&bytes).unwrap()
}

struct Fixture {
    root: Temp,
    slot: Slot,
    journal: PathBuf,
    at: Instant,
}

impl Fixture {
    fn new(count: u64, arm: &str) -> Self {
        let root = Temp::new();
        let mut slot = Slot::new(0, expected(&request(10, count, arm)));
        let at = slot.audit.available;
        slot.pid = Some(123);
        let files = FilesV1::new(&progress_path(&root.0, 0), 123, &slot.expected.sha256).unwrap();
        fs::create_dir(files.directory()).unwrap();
        slot.files = Some(files);
        let journal = root.0.join("worker-000.jsonl");
        File::create_new(&journal).unwrap();
        Self {
            root,
            slot,
            journal,
            at,
        }
    }

    fn directory(&self) -> &Path {
        self.slot.files.as_ref().unwrap().directory()
    }

    fn start(&self, key: u64) -> Value {
        let mut row = self.slot.expected.episodes[(key - 10) as usize].clone();
        let mut model = self.slot.expected.model.clone();
        model["weights_sha256"] = json!("12".repeat(32));
        model["import_feature_contract_digest"] = json!("contract-v4");
        model["import_feature_encoding_digest"] = json!("encoding-v4");
        row["model"] = model;
        row["sampler"] = json!("synthetic");
        row
    }

    fn result(&self, key: u64, count: u64, status: &str) -> Value {
        let mut row = self.start(key);
        row["event"] = json!("result");
        row["status"] = json!(status);
        row["decisions"] = json!(count);
        row["outcome"] = match status {
            "encoder_refusal" => json!({"kind": "fixture", "submitted_actions": count}),
            "technical_stop" => json!("synthetic worker failure"),
            _ => json!({"policy_step_count": count}),
        };
        row["uniform"] = match self.slot.expected.arm {
            Arm::InitialWeights => Value::Null,
            Arm::Uniform => json!({"checked": [0, count], "selected": [0, count]}),
        };
        row
    }

    fn append(&self, row: &Value) {
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(&self.journal)
            .unwrap();
        serde_json::to_writer(&mut file, row).unwrap();
        file.write_all(b"\n").unwrap();
    }

    fn record(
        &self,
        key: u64,
        accepted: u64,
        start_ms: u64,
        last_ms: Option<u64>,
        observed_ms: u64,
        max_ms: u64,
    ) -> RecordV1 {
        RecordV1 {
            schema: "cube-t13-worker-proof/v1".into(),
            pid: 123,
            part_sha256: self.slot.expected.sha256.clone(),
            key,
            event: EventV1::Seal,
            accepted,
            started_ns: start_ms * 1_000_000,
            last_accepted_ns: last_ms.map(|t| t * 1_000_000),
            observed_ns: observed_ms * 1_000_000,
            max_gap_ns: max_ms * 1_000_000,
        }
    }

    fn put(&self, record: &RecordV1) {
        let name = match record.event {
            EventV1::Live => "live.json".into(),
            EventV1::Seal => format!("seal-{:05}.json", record.key),
            _ => "gap.json".into(),
        };
        let mut bytes = serde_json::to_vec(record).unwrap();
        bytes.push(b'\n');
        fs::write(self.directory().join(name), bytes).unwrap();
    }

    fn pair(&self, seal: &RecordV1, status: &str) {
        self.append(&self.start(seal.key));
        self.put(seal);
        self.append(&self.result(seal.key, seal.accepted, status));
    }

    fn poll_with(
        &mut self,
        elapsed_ms: u64,
        observe_exit: impl FnMut() -> std::io::Result<Option<Exit>>,
    ) {
        let slot = &mut self.slot;
        let result = slot.audit.poll(
            &slot.expected,
            slot.files.as_ref().unwrap(),
            &self.journal,
            self.at + Duration::from_millis(elapsed_ms),
            observe_exit,
        );
        if let Some(status) = result {
            slot.record_exit(status, &self.root.0);
        }
    }

    fn poll(&mut self, elapsed_ms: u64, code: Option<i32>) {
        self.poll_with(elapsed_ms, || Ok(code.map(exit)));
    }

    fn report(&self) -> Value {
        retained(&self.root.0.join("worker-000.exit.json"))
    }
}

#[test]
fn issue1342_t13_supervisor_preflight_uses_each_pin_and_preserves_legacy_forms() {
    let root = Temp::new();
    let legacy = json!({
        "schema": "cube-t13-part/v1", "first_key": 8, "arm": "uniform",
        "source": {}, "episodes": [{}],
    });
    let positional = json!(["cube-t13-part/v1", 9, {"uniform": null}, [], [[]]]);
    let old = || root.pin("legacy", &legacy);
    let second = || root.pin("positional", &positional);
    assert!(preflight(&[old(), second()]).unwrap().is_none());
    assert!(preflight(&[old(), old()]).is_err());

    let v2 = request(10, 2, "uniform");
    let a = || root.pin("a", &v2);
    assert!(preflight(&[second(), a()]).is_err());
    assert!(preflight(&[a(), old()]).is_err());
    let mut wrong_pin = a();
    wrong_pin.sha256 = "00".repeat(32);
    assert!(preflight(&[wrong_pin]).is_err());
    let adjacent = request(12, 1, "uniform");
    let parts = preflight(&[a(), root.pin("b", &adjacent)])
        .unwrap()
        .unwrap();
    assert_eq!(parts.len(), 2);
    assert_eq!((parts[0].first, parts[0].end, parts[1].end), (10, 12, 13));
    assert_eq!(parts[0].sha256, a().sha256);
    assert_eq!(parts[1].arm, Arm::Uniform);
    for bad in [
        request(11, 2, "uniform"),
        request(12, 1, "initial-weights"),
        request(12, 0, "uniform"),
        request(9999, 2, "uniform"),
        json!([PART, 12, "uniform", {}, [{}]]),
    ] {
        assert!(preflight(&[a(), root.pin("bad", &bad)]).is_err());
    }
    for field in ["schema", "episode", "model", "by_name", "arm"] {
        let mut bad = adjacent.clone();
        match field {
            "schema" => bad["schema"] = json!("cube-t13-part/v1"),
            "episode" => bad["episodes"][0]["id"] = v2["episodes"][1]["id"].clone(),
            "model" => bad["expected_model"]["tensor_state_sha256"] = json!("22".repeat(32)),
            "by_name" => bad["episodes"][0]["hand_knowledge_by_name_v2"] = json!(1),
            _ => bad["arm"] = json!({"uniform": null}),
        }
        assert!(preflight(&[a(), root.pin("bad", &bad)]).is_err(), "{field}");
    }
}

#[test]
fn issue1342_t13_supervisor_named_e_start_is_derived_from_the_exact_request() {
    let mut part = request(10, 1, "initial-weights");
    part["expected_model"]["kind"] = json!("arm-e");
    part["expected_model"]["card_semantics"] = json!({"table_sha256": "56".repeat(32)});
    part["expected_model"]["binding"] = json!("78".repeat(32));
    let root = Temp::new();
    let e = || root.pin("e", &part);
    let id = root.pin("id", &request(11, 1, "initial-weights"));
    assert!(preflight(&[e(), id]).is_err());
    let pin = e();
    let raw = fs::read(&pin.path).unwrap();
    let schedule = Expected::read(&raw, &pin.sha256).unwrap();
    let mut episode = part["episodes"][0].clone();
    episode.sort_all_objects();
    let mut start = json!({
        "schema": "cube-t13-row/v2", "event": "start", "key": 10,
        "arm": "initial-weights", "sampler": "synthetic",
        "part_sha256": digest(&raw),
        "episode_sha256": digest(&serde_json::to_vec(&episode).unwrap()),
        "id": "case-10", "seed": 110, "learner_seat": 0, "starting_player": 0,
        "cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": true,
        "model": {
            "kind": "arm-e", "table_sha256": "56".repeat(32), "binding": "78".repeat(32),
            "checkpoint_sha256": "ab".repeat(32), "tensor_state_sha256": "cd".repeat(32),
            "play_import_sha256": "ef".repeat(32), "weights_sha256": "12".repeat(32),
            "import_feature_contract_digest": "contract-v4",
            "import_feature_encoding_digest": "encoding-v4",
            "feature_contract_digest": "contract-v9", "feature_encoding_digest": "encoding-v9",
        },
    });
    schedule.start(10, &start).unwrap();
    start["model"]["binding"] = json!("99".repeat(32));
    assert!(schedule.start(10, &start).is_err());
}

#[test]
fn issue1342_t13_supervisor_exit_zero_between_polls_checks_terminal_and_zero_step_seals() {
    for (arm, count, status) in [
        ("initial-weights", 0, "ordinary_halt"),
        ("uniform", 1, "natural"),
    ] {
        for ms in [0, 599_900, 600_000, 600_100] {
            let mut f = Fixture::new(1, arm);
            let last = (count != 0).then_some(ms);
            let seal = f.record(10, count, 0, last, ms, ms);
            if ms >= 600_000 {
                let mut gap = f.record(10, 0, 0, None, ms, ms);
                gap.event = if count == 0 {
                    EventV1::GapAtFinish
                } else {
                    EventV1::GapBeforeStep
                };
                f.put(&gap);
            }
            f.pair(&seal, status);
            // Even a very late first parent poll cannot extend a finished key.
            f.poll(1_800_000, Some(0));
            let report = f.report();
            assert_eq!(report["schema"], "cube-t13-worker-exit/v1");
            assert_eq!(report["binding"], f.slot.binding());
            assert_eq!(report["binding"]["pid"], 123);
            assert_eq!(report["exit"], json!(exit(0)));
            assert_eq!(report["results"], 1);
            assert_eq!(report["seals"], 1);
            assert_eq!(report["no_start_observed"], json!([11, 11]));
            assert_eq!(
                report["journal_prefix_sha256"],
                digest(&fs::read(&f.journal).unwrap())
            );
            if ms >= 600_000 {
                assert_eq!(f.slot.audit.status(), Some("watchdog_stop"));
                assert_eq!(report["expired_seal"], json!(seal));
                assert_eq!(report["first_gap"]["accepted"], 0);
                assert_eq!(f.slot.audit.issues.len(), 1);
            } else {
                assert_eq!(report["conditions"], json!({}));
                assert!(stop_row(&[f.slot]).is_none());
            }
        }
    }
}

#[test]
fn issue1342_t13_supervisor_final_tail_after_a_real_count_beats_the_next_poll() {
    for tail in [599_900, 600_000, 600_100] {
        let mut f = Fixture::new(2, "uniform");
        f.pair(&f.record(10, 0, 0, None, 10, 10), "natural");
        f.append(&f.start(11));
        let mut live = f.record(11, 1, 20, Some(100), 599_900, 599_800);
        live.event = EventV1::Live;
        f.put(&live);
        f.poll(599_900, None);
        assert_eq!(f.slot.audit.status(), None);
        let seal = f.record(11, 1, 20, Some(100), 100 + tail, tail);
        if seal.expired() {
            let mut gap = seal.clone();
            gap.event = EventV1::GapAtFinish;
            f.put(&gap);
        }
        f.put(&seal);
        f.append(&f.result(11, 1, "ordinary_halt"));
        f.poll(600_250, Some(0));
        assert_eq!(f.report()["seals"], 2);
        if tail >= 600_000 {
            assert_eq!(f.slot.audit.status(), Some("watchdog_stop"));
            assert_eq!(f.slot.audit.issues.len(), 1);
            assert_eq!(f.report()["first_gap"]["key"], 11);
        } else {
            assert_eq!(f.slot.audit.status(), None);
        }
    }
}

#[test]
fn issue1342_t13_supervisor_slow_progress_and_old_live_at_rollover_never_extend_a_game() {
    let mut f = Fixture::new(2, "uniform");
    f.append(&f.start(10));
    f.poll(0, None);
    let mut live = f.record(10, 1, 0, Some(599_900), 600_250, 599_900);
    live.event = EventV1::Live;
    f.put(&live);
    f.poll(600_250, None);
    assert_eq!(f.slot.audit.status(), None);
    assert_eq!(f.slot.audit.live.as_ref(), Some(&live));
    let seal = f.record(10, 2, 0, Some(1_199_800), 1_200_000, 599_900);
    f.put(&seal);
    f.append(&f.result(10, 2, "natural"));
    f.append(&f.start(11));
    f.poll(2_400_000, None);
    assert!(f.slot.audit.live.is_none());
    assert_eq!(f.slot.audit.available, f.at + Duration::from_secs(2400));
    f.poll(2_999_900, None);
    assert_eq!(f.slot.audit.available, f.at + Duration::from_secs(2400));
    assert_eq!(f.slot.audit.status(), None);
    // Long inter-key idle is excluded. No live sample at all for key 11.
    f.put(&f.record(11, 0, 2_400_000, None, 2_400_000, 0));
    f.append(&f.result(11, 0, "ordinary_halt"));
    f.poll(3_600_000, Some(0));
    assert_eq!(f.report()["conditions"], json!({}));
    assert_eq!(f.slot.audit.seals.len(), 2);
}

#[test]
fn issue1342_t13_supervisor_exit_during_deadline_read_drains_new_bytes_before_stopping() {
    let mut f = Fixture::new(1, "initial-weights");
    f.append(&f.start(10));
    f.poll(0, None);
    let journal = f.journal.clone();
    let tail = f.result(10, 1, "natural");
    let seal = f.record(10, 1, 0, Some(599_900), 599_900, 599_900);
    let path = f.directory().join("seal-00010.json");
    let mut reads = 0;
    f.poll_with(600_000, || {
        reads += 1;
        if reads == 1 {
            return Ok(None);
        }
        fs::write(
            &path,
            format!("{}\n", serde_json::to_string(&seal).unwrap()),
        )?;
        let mut file = fs::OpenOptions::new().append(true).open(&journal)?;
        writeln!(file, "{tail}")?;
        Ok(Some(exit(0)))
    });
    assert_eq!(reads, 2);
    assert_eq!(f.report()["conditions"], json!({}));
}

#[test]
fn issue1342_t13_supervisor_blocked_game_and_shutdown_latch_retain_the_first_gap() {
    for event in [EventV1::GapWhileLive, EventV1::GapBeforeStep] {
        let mut f = Fixture::new(2, "initial-weights");
        f.append(&f.start(10));
        let mut gap = f.record(10, 1, 0, Some(1), 600_001, 600_000);
        gap.event = event;
        f.put(&gap);
        if event == EventV1::GapWhileLive {
            f.poll(600_250, None);
            assert_eq!(f.slot.audit.status(), Some("watchdog_stop"));
            assert!(f.slot.exit.is_none());
            // The original observation remains available even after loss.
            fs::remove_file(f.directory().join("gap.json")).unwrap();
        }
        // The before-step case has no intervening supervisor or inspector tick.
        f.poll(601_000, Some(1));
        let report = f.report();
        assert_eq!(report["first_gap"], json!(gap));
        assert_eq!(report["open_key"], 10);
        assert_eq!(report["no_start_observed"], json!([11, 12]));
        assert!(report["conditions"]["watchdog_stop"].is_string());
        assert!(report["conditions"]["process_died"].is_string());
        assert!(report["conditions"]["proof_lost"].is_string());
        assert!(report["conditions"]["availability_stop"].is_null());
    }
}

#[test]
fn issue1342_t13_supervisor_bad_live_cannot_erase_a_gap_or_promote_a_stale_one() {
    let mut f = Fixture::new(1, "uniform");
    f.append(&f.start(10));
    let mut live = f.record(10, 1, 0, Some(100), 200, 100);
    live.event = EventV1::Live;
    f.put(&live);
    f.poll(200, None);
    let mut gap = f.record(10, 0, 0, None, 600_000, 600_000);
    gap.event = EventV1::GapWhileLive;
    f.put(&gap);
    f.poll(600_000, None);
    assert_eq!(f.slot.audit.status(), Some("watchdog_stop"));
    assert!(f.slot.audit.issues.contains_key("proof_lost"));
    assert_eq!(f.slot.audit.gap, Some(gap));

    let mut f = Fixture::new(2, "uniform");
    f.pair(&f.record(10, 0, 0, None, 1, 1), "natural");
    f.append(&f.start(11));
    let mut stale = f.record(10, 0, 0, None, 600_000, 600_000);
    stale.event = EventV1::GapWhileLive;
    f.put(&stale);
    f.poll(600_000, None);
    assert_eq!(f.slot.audit.status(), Some("proof_lost"));
    assert!(!f.slot.audit.issues.contains_key("watchdog_stop"));
}

#[test]
fn issue1342_t13_supervisor_stale_partial_and_paused_workers_lose_availability_only() {
    for phase in ["startup", "unchanged", "stale", "partial", "waiting_exit"] {
        let mut f = Fixture::new(1, "uniform");
        let mut live = f.record(10, 0, 0, None, 500, 500);
        live.event = EventV1::Live;
        match phase {
            "startup" => {}
            "waiting_exit" => f.pair(&f.record(10, 0, 0, None, 1, 1), "natural"),
            _ => {
                f.append(&f.start(10));
                f.put(&live);
            }
        }
        f.poll(500, None);
        if phase == "stale" {
            live.key = 9;
            f.put(&live);
        } else if phase == "partial" {
            fs::write(f.directory().join("live.json"), b"{").unwrap();
            let mut file = fs::OpenOptions::new()
                .append(true)
                .open(&f.journal)
                .unwrap();
            file.write_all(b"{").unwrap();
        }
        f.poll(600_400, None);
        assert_eq!(f.slot.audit.status(), None, "{phase}");
        f.poll(600_500, None);
        assert_eq!(f.slot.audit.status(), Some("availability_stop"), "{phase}");
        assert_eq!(f.slot.audit.issues.len(), 1);
        assert!(f.slot.audit.expired.is_none() && f.slot.audit.gap.is_none());
    }
}

#[test]
fn issue1342_t13_supervisor_live_cannot_replace_lost_partial_or_misbound_seals() {
    for fault in ["missing", "partial", "pid", "pin", "key", "count", "event"] {
        let mut f = Fixture::new(1, "uniform");
        let mut live = f.record(10, 0, 0, None, 5, 5);
        live.event = EventV1::Live;
        f.put(&live);
        f.append(&f.start(10));
        f.poll(5, None);
        let mut seal = f.record(10, 1, 0, Some(6), 6, 6);
        match fault {
            "pid" => seal.pid = 124,
            "pin" => seal.part_sha256 = "23".repeat(32),
            "key" => seal.key = 11,
            "count" => seal.accepted = 2,
            "event" => seal.event = EventV1::Live,
            _ => {}
        }
        let path = f.directory().join("seal-00010.json");
        if fault != "missing" {
            let mut bytes = serde_json::to_vec(&seal).unwrap();
            if fault != "partial" {
                bytes.push(b'\n');
            }
            fs::write(path, bytes).unwrap();
        }
        f.append(&f.result(10, 1, "natural"));
        f.poll(1_000_000, Some(0));
        assert_eq!(f.slot.audit.status(), Some("proof_lost"), "{fault}");
        assert_eq!(f.report()["seals"], 0);
    }
}

#[test]
fn issue1342_t13_supervisor_exit_reopens_the_whole_sealed_prefix() {
    for fault in [
        "delete", "replace", "rewrite", "partial", "extra", "staging",
    ] {
        let mut f = Fixture::new(2, "initial-weights");
        f.pair(&f.record(10, 1, 0, Some(1), 1, 1), "natural");
        f.poll(2, None);
        assert_eq!(f.slot.audit.status(), None);
        f.pair(&f.record(11, 0, 3, None, 4, 1), "ordinary_halt");
        match fault {
            "delete" => fs::remove_file(f.directory().join("seal-00010.json")).unwrap(),
            "replace" => f.put(&f.record(10, 1, 0, Some(600_000), 600_000, 600_000)),
            "rewrite" => {
                let text = fs::read_to_string(&f.journal).unwrap();
                fs::write(&f.journal, text.replacen("case-10", "case-99", 1)).unwrap();
            }
            "partial" => {
                let mut file = fs::OpenOptions::new()
                    .append(true)
                    .open(&f.journal)
                    .unwrap();
                file.write_all(b"{").unwrap();
            }
            "extra" => f.put(&f.record(12, 0, 5, None, 6, 1)),
            _ => fs::write(f.directory().join("seal-00011.json.tmp"), b"x").unwrap(),
        }
        f.poll(10, Some(0));
        assert_eq!(f.slot.audit.status(), Some("proof_lost"), "{fault}");
        assert!(f.slot.audit.expired.is_none());
    }
}

#[test]
fn issue1342_t13_supervisor_journal_pair_order_identity_and_independent_counts_are_required() {
    for fault in [
        "wrong_part",
        "legacy",
        "model",
        "order",
        "arm",
        "repeated_start",
        "sampler",
        "terminal",
        "uniform",
        "incomplete",
        "extra_result",
        "empty",
    ] {
        let mut f = Fixture::new(1, "uniform");
        let mut start = f.start(10);
        let mut result = f.result(10, 1, "natural");
        match fault {
            "wrong_part" => start["part_sha256"] = json!("01".repeat(32)),
            "legacy" => start = json!({"event": "start", "id": "case-10", "key": 10}),
            "model" => start["model"]["kind"] = json!("arm-e"),
            "order" => start["key"] = json!(11),
            "arm" => start["arm"] = json!("initial-weights"),
            "sampler" => result["sampler"] = json!("other"),
            "terminal" => result["outcome"]["policy_step_count"] = json!(0),
            "uniform" => result["uniform"]["checked"][1] = json!(0),
            _ => {}
        }
        if fault != "empty" {
            f.append(&start);
            if fault == "repeated_start" {
                f.append(&start);
            }
            f.put(&f.record(10, 1, 0, Some(1), 2, 1));
            if fault != "incomplete" {
                f.append(&result);
            }
            if fault == "extra_result" {
                f.append(&result);
            }
        }
        f.poll(10, Some(0));
        assert_eq!(f.slot.audit.status(), Some("proof_lost"), "{fault}");
    }
}

#[test]
fn issue1342_t13_supervisor_monotonic_origin_and_triggering_step_must_agree() {
    let mut f = Fixture::new(2, "initial-weights");
    f.pair(&f.record(10, 0, 10, None, 20, 10), "natural");
    f.pair(&f.record(11, 0, 19, None, 25, 6), "natural");
    f.poll(25, Some(0));
    assert_eq!(f.slot.audit.status(), Some("proof_lost"));

    let mut f = Fixture::new(1, "initial-weights");
    let mut live = f.record(10, 1, 0, Some(10), 20, 10);
    live.event = EventV1::Live;
    f.put(&live);
    f.append(&f.start(10));
    f.poll(20, None);
    // Both records pass the individual decoder. A second step already
    // completed at 19 ms could not be absent from the 20 ms sample.
    f.put(&f.record(10, 2, 0, Some(19), 21, 10));
    f.append(&f.result(10, 2, "natural"));
    f.poll(21, Some(0));
    assert_eq!(f.slot.audit.status(), Some("proof_lost"));

    let mut f = Fixture::new(1, "uniform");
    let mut gap = f.record(10, 0, 0, None, 600_000, 600_000);
    gap.event = EventV1::GapBeforeStep;
    f.put(&gap);
    f.pair(&f.record(10, 0, 0, None, 600_000, 600_000), "ordinary_halt");
    f.poll(600_250, Some(0));
    assert_eq!(f.slot.audit.status(), Some("watchdog_stop"));
    assert!(f.slot.audit.issues.contains_key("proof_lost"));
}

#[test]
fn issue1342_t13_supervisor_immutable_expiry_survives_missing_companion_or_typed_stop() {
    for fault in ["no_seal", "no_gap", "typed", "changed_gap"] {
        let mut f = Fixture::new(1, "initial-weights");
        let mut gap = f.record(10, 0, 0, None, 600_000, 600_000);
        gap.event = EventV1::GapAtFinish;
        if fault != "no_gap" {
            f.put(&gap);
        }
        f.append(&f.start(10));
        if fault == "changed_gap" {
            f.poll(600_000, None);
            let mut replaced = gap.clone();
            replaced.event = EventV1::GapWhileLive;
            f.put(&replaced);
        }
        if fault != "no_seal" {
            f.put(&f.record(10, 0, 0, None, 600_000, 600_000));
        }
        let status = if fault == "typed" {
            "encoder_refusal"
        } else {
            "ordinary_halt"
        };
        f.append(&f.result(10, 0, status));
        f.poll(600_250, Some(0));
        let report = f.report();
        assert!(report["conditions"]["watchdog_stop"].is_string(), "{fault}");
        if fault == "typed" {
            assert_eq!(f.slot.audit.status(), Some("encoder_refusal"));
            assert!(report["conditions"]["proof_lost"].is_null());
        } else {
            assert!(report["conditions"]["proof_lost"].is_string(), "{fault}");
        }
        if fault != "no_gap" {
            assert_eq!(report["first_gap"], json!(gap));
        }
    }
}

#[test]
fn issue1342_t13_supervisor_typed_causes_death_and_unseen_peers_survive_stop() {
    let mut a = Fixture::new(3, "uniform");
    a.pair(&a.record(10, 0, 0, None, 0, 0), "encoder_refusal");
    a.poll(5, Some(1));
    assert_eq!(a.slot.audit.status(), Some("encoder_refusal"));
    assert_eq!(a.slot.audit.issues.len(), 1);
    let mut b = Fixture::new(1, "uniform");
    b.slot.index = 1;
    b.pair(&b.record(10, 0, 0, None, 0, 0), "technical_stop");
    b.poll_with(5, || {
        Ok(Some(Exit {
            success: false,
            code: None,
            description: "synthetic signal".into(),
            termination_requested: false,
        }))
    });
    let observed = retained(&b.root.0.join("worker-001.exit.json"));
    assert!(observed["exit"]["code"].is_null());
    assert_eq!(observed["exit"]["termination_requested"], false);
    assert_eq!(observed["exit"]["description"], "synthetic signal");
    let idle = Slot::new(2, expected(&request(25, 2, "uniform")));
    let row = stop_row(&[a.slot, b.slot, idle]).unwrap();
    assert_eq!(row["status"], "encoder_refusal");
    assert_eq!(row["worker"], 0);
    assert_eq!(row["last_event"]["outcome"]["kind"], "fixture");
    assert_eq!(row["workers"][0]["no_start_observed"], json!([11, 13]));
    assert!(row["workers"][1]["conditions"]["technical_stop"].is_string());
    assert!(row["workers"][1]["conditions"]["process_died"].is_string());
    assert!(row["workers"][2]["binding"]["pid"].is_null());
    assert!(row["workers"][2]["exit"].is_null());
    assert_eq!(row["workers"][2]["no_start_observed"], json!([25, 27]));
}

#[test]
fn issue1342_t13_supervisor_forbidden_rollover_preserves_the_typed_result() {
    for status in ["encoder_refusal", "technical_stop"] {
        let mut f = Fixture::new(2, "uniform");
        f.pair(&f.record(10, 1, 0, Some(1), 2, 1), status);
        f.pair(&f.record(11, 0, 3, None, 4, 1), "natural");
        f.poll(5, Some(0));
        assert_eq!(f.slot.audit.status(), Some(status));
        assert!(f.slot.audit.issues.contains_key("proof_lost"));
        assert_eq!(f.slot.audit.results, 1);
        assert_eq!(f.slot.audit.last_event.as_ref().unwrap()["status"], status);
    }
}

#[test]
fn issue1342_t13_supervisor_loaded_model_and_sampler_must_be_consistent_across_parts() {
    for field in ["weights_sha256", "sampler"] {
        let mut a = Fixture::new(1, "initial-weights");
        let mut b = Fixture::new(1, "initial-weights");
        a.append(&a.start(10));
        let mut row = b.start(10);
        if field == "sampler" {
            row[field] = json!("other");
        } else {
            row["model"][field] = json!("34".repeat(32));
        }
        b.append(&row);
        let mut common = None;
        a.poll(5, None);
        a.slot.compare_loaded(&mut common);
        b.poll(5, None);
        b.slot.compare_loaded(&mut common);
        assert_eq!(a.slot.audit.status(), None);
        assert_eq!(b.slot.audit.status(), Some("proof_lost"));
    }
}

#[test]
fn issue1342_t13_supervisor_death_and_observation_failure_cannot_earn_success() {
    let mut f = Fixture::new(2, "initial-weights");
    fs::remove_dir(f.directory()).unwrap();
    f.poll(900_000, Some(7));
    assert_eq!(f.slot.audit.status(), Some("process_died"));
    assert_eq!(f.report()["no_start_observed"], json!([10, 12]));
    assert_eq!(f.slot.audit.issues.len(), 1);

    // Worker finish can publish a zero-step seal even if writing the first
    // journal line failed. No row count exists to validate that seal.
    let mut f = Fixture::new(1, "initial-weights");
    f.put(&f.record(10, 0, 0, None, 10, 10));
    f.poll(15, Some(1));
    let report = f.report();
    assert!(report["conditions"]["process_died"].is_string());
    assert!(report["conditions"]["proof_lost"].is_string());
    assert_eq!(report["seals"], 0);
    assert_eq!(report["results"], 0);

    let mut f = Fixture::new(1, "initial-weights");
    f.pair(&f.record(10, 0, 0, None, 0, 0), "natural");
    f.poll_with(0, || Err(std::io::Error::other("synthetic wait error")));
    assert_eq!(f.slot.audit.status(), Some("status_error"));
    assert!(f.slot.exit.is_none());
    f.poll_with(1, || {
        Ok(Some(Exit {
            termination_requested: true,
            ..exit(7)
        }))
    });
    assert_eq!(f.report()["exit"]["termination_requested"], true);
    assert_eq!(f.slot.audit.issues.len(), 1);

    let mut f = Fixture::new(1, "initial-weights");
    f.append(&f.start(10));
    f.put(&f.record(10, 0, 0, None, 0, 0));
    let mut result = f.result(10, 0, "ordinary_halt");
    result["b21_record"] = json!({"error": "synthetic recorder failure"});
    f.append(&result);
    f.poll(10, Some(0));
    assert_eq!(f.slot.audit.status(), Some("technical_stop"));
    assert_eq!(f.slot.audit.last_event, Some(result));
}

#[test]
fn issue1342_t13_supervisor_dispatch_consumes_once_and_publishes_before_cleanup() {
    for failure in [None, Some(1)] {
        let root = Temp::new();
        let parts: Vec<_> = (0..3)
            .map(|key| root.pin(&format!("pin-{key}"), &request(key, 1, "uniform")))
            .collect();
        let mut slots: Vec<_> = preflight(&parts)
            .unwrap()
            .unwrap()
            .into_iter()
            .enumerate()
            .map(|(i, part)| Slot::new(i, part))
            .collect();
        let mut launched = Vec::new();
        dispatch(&mut slots, parts, |slot, pin| {
            assert_eq!(pin.sha256, slot.expected.sha256);
            launched.push(slot.index);
            if failure == Some(slot.index) {
                Err("synthetic spawn failure".into())
            } else {
                slot.pid = Some(500 + slot.index as u32);
                Ok(())
            }
        });
        if failure.is_some() {
            assert_eq!(launched, [0, 1]);
            assert_eq!(slots[1].audit.status(), Some("launch_failed"));
            assert!(slots[2].pid.is_none());
        } else {
            assert_eq!(launched, [0, 1, 2]);
            assert!(slots.iter().all(|slot| slot.exit.is_none()));
            slots[0].audit.issue("process_died", "synthetic");
        }
        let row = stop_row(&slots).unwrap();
        let path = root.0.join("STOP.json");
        let mut visited = Vec::new();
        assert!(stop(&root.0, row.clone(), &mut slots, |slot| {
            assert_eq!(retained(&path), row);
            visited.push(slot.index);
        })
        .is_err());
        assert_eq!(visited, [0, 1, 2]);
        assert!(publish(&path, &json!({})).is_err());
        assert_eq!(retained(&path), row);
    }
}
