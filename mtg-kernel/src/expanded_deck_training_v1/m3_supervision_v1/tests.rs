//! Games and times are made up first, so that the judge can be asked about any
//! moment. The last tests play real games of a made-up model with checked-in
//! lists.

use super::super::encoder_refusal_voids_v1::{
    inject_panic_for_test_v1,
    tests::{both_kinds_v1, fixture_v1, halt_at_v1, void_at_v1, FixtureV1},
};
use super::super::m3_progress_v1::timed;
use super::super::tests::deck_format_tests;
use super::super::{
    inject_refusal_for_test_v1, CollectionSamplerV1, ExpandedDeckListV1, TrainingMathV1,
};
use super::*;
use crate::card_def::card_id_by_name;
use crate::flat_policy_v2::FlatDecisionErrorV2::UnsupportedVisibleObservation;
use crate::test_temp_dir_v1::TempTestDir;
use std::sync::atomic::AtomicUsize;
use std::sync::Barrier;

const RUN: &str = "made-up-run";
const START: u64 = 3;
/// The identity of a made-up development read.
const READ: &str = "made-up read";

/// In one step, as a launcher writes.
fn write_json(path: &Path, document: &Value) {
    let next = path.with_extension("next");
    fs::write(&next, serde_json::to_vec(document).unwrap()).unwrap();
    fs::rename(&next, path).unwrap();
}

fn read_json(path: &Path) -> Value {
    let bytes = fs::read(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn start_file() -> Value {
    json!({"schema": "mtg-kernel-m3-start/v1", "run_id": RUN, "start": START})
}

/// A folder that a launcher has prepared for one start.
fn new_folder(root: &Path) -> PathBuf {
    let folder = root.join("supervision");
    fs::create_dir(&folder).unwrap();
    write_json(&folder.join("start.json"), &start_file());
    folder
}

/// The process doesn't end in tests. The first exit code is kept.
fn open(folder: &Path) -> SupervisionV1 {
    SupervisionV1::open_for_test_v1(folder).unwrap()
}

fn exit_code(supervision: &SupervisionV1) -> Option<i32> {
    supervision.exit_code_for_test_v1()
}

fn permission(update: u64, after: &AfterV1, decision: &str) -> Value {
    json!({
        "schema": "mtg-kernel-m3-permission/v1",
        "run_id": RUN,
        "start": START,
        "update": update,
        "after": after,
        "decision": decision,
    })
}

/// Waits for something that another thread does soon.
fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(120), "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// One supervised batch whose games and times are made up.
struct Table {
    batch: Arc<Batch>,
    observer: Observer,
    supervision: SupervisionV1,
    episodes: Vec<ExpandedEpisodeV1>,
    after: AfterV1,
    zero: Instant,
    folder: PathBuf,
    root: TempTestDir,
}

impl Table {
    fn new(label: &str, games: usize) -> Self {
        Self::of(label, games, false)
    }

    /// A development read in place of an update.
    fn read(label: &str, games: usize) -> Self {
        Self::of(label, games, true)
    }

    fn of(label: &str, games: usize, read: bool) -> Self {
        let root = TempTestDir::new_v1(label);
        let folder = new_folder(&root);
        let supervision = open(&folder);
        supervision.prepare_v1(2, 37);
        let lists = ["a", "b"].map(|label| ExpandedDeckListV1 {
            label: label.into(),
            mainboard: vec![],
            sideboard: vec![],
        });
        let episodes: Vec<_> = (0..games)
            .map(|slot| {
                let mut episode = deck_format_tests::episode(lists.clone(), false, None);
                episode.id = format!("game-{slot}");
                episode.seed = 1_000 + slot as u64;
                episode.learner_seat = (slot % 2) as u8;
                episode
            })
            .collect();
        let after = AfterV1::Complete("ab".repeat(32));
        let (batch, observer) = if read {
            supervision.new_batch(&episodes, 37, Purpose::Panel(json!(READ)))
        } else {
            supervision.batch(&episodes, after.clone()).unwrap()
        };
        let zero = supervision.start.origin + Duration::from_secs(1);
        let table = Self {
            batch,
            observer,
            supervision,
            episodes,
            after,
            zero,
            folder,
            root,
        };
        table.set_clock(0.0);
        table
    }

    fn at(&self, seconds: f64) -> Instant {
        self.zero + Duration::from_secs_f64(seconds)
    }

    fn ns(&self, seconds: f64) -> Value {
        json!(self.batch.start.nanos(self.at(seconds)))
    }

    fn set_clock(&self, seconds: f64) {
        *lock(&self.batch.start.test.now) = Some(self.at(seconds));
    }

    fn seed(&self, slot: usize, attempt: u32) -> u64 {
        let episode = &self.episodes[slot];
        match attempt {
            1 => episode.seed,
            _ => derived_retry_seed_v1(&episode.id, episode.seed, attempt - 1),
        }
    }

    /// Starts one attempt, or `None` if the batch refuses it.
    fn begin(&self, slot: usize, attempt: u32, seconds: f64) -> Option<ActiveAttempt> {
        let seed = self.seed(slot, attempt);
        self.begin_as(slot, slot, attempt, seed, seconds)
    }

    fn begin_as(
        &self,
        slot: usize,
        game: usize,
        attempt: u32,
        seed: u64,
        seconds: f64,
    ) -> Option<ActiveAttempt> {
        let game = &self.episodes[game];
        timed::begin(&self.observer, slot, game, attempt, seed, self.at(seconds))
    }

    fn step(&self, game: &ActiveAttempt, count: u64, seconds: f64) {
        timed::step(game, count, self.at(seconds));
    }

    fn end(&self, game: ActiveAttempt, end: End, seconds: f64) {
        timed::end(game, end, self.at(seconds));
    }

    /// One accepted decision of a read, after `physical` complete ones.
    fn accept(&self, game: &ActiveAttempt, physical: u64, seconds: f64) {
        timed::accept(game, physical, self.at(seconds));
    }

    /// A game of a read is over after seven decisions, with its result.
    fn finish(
        &self,
        slot: usize,
        game: ActiveAttempt,
        end: End,
        failure: Option<&SlotFailureV1>,
    ) -> Result<(), String> {
        self.accept(&game, 7, 1.0);
        let result = json!({"physical_decisions": 7});
        self.batch.keep_result(slot, game, end, failure, &result)
    }

    fn result(&self, slot: usize, end: End, failure: Option<&SlotFailureV1>) -> Result<(), String> {
        let game = self.begin(slot, 1, 0.0).unwrap();
        self.finish(slot, game, end, failure)
    }

    /// One look of the judge, and the exit code if it ended the process.
    fn look(&self, seconds: f64) -> Option<i32> {
        self.set_clock(seconds);
        // Closed, so that the judge doesn't look twice.
        lock(&self.batch.state).closed = true;
        self.batch.judge();
        lock(&self.batch.state).closed = false;
        exit_code(&self.supervision)
    }

    fn file(&self, name: &str) -> Value {
        read_json(&self.folder.join(name))
    }

    fn has(&self, name: &str) -> bool {
        self.folder.join(name).exists()
    }

    fn faults(&self) -> Vec<String> {
        lock(&self.batch.state).faults.clone()
    }

    /// `slot` fails for good at `seconds`.
    fn fail(&self, slot: usize, seconds: f64) {
        self.set_clock(seconds);
        let failure = SlotFailureV1 {
            reason: CollectionStopReasonV1::RetryExhausted,
            text: "three failed attempts".into(),
        };
        let rows = [halt_at_v1(0), halt_at_v1(1)];
        self.batch.fatal(slot, &failure, &rows, &[void_at_v1(0)]);
    }

    /// Every slot plays one game of `slot + 1` decisions, and the collection
    /// that names them is on disk.
    fn collected(&self) -> (PathBuf, Value) {
        let output = self.root.join("collect");
        fs::create_dir(&output).unwrap();
        let mut pins = Vec::new();
        for slot in 0..self.episodes.len() {
            let game = self.begin(slot, 1, 0.0).unwrap();
            self.step(&game, slot as u64 + 1, 1.0);
            self.end(game, End::Natural, 2.0);
            lock(&self.batch.state).slots[slot].decisions = Some(slot as u64 + 1);
            let sha256 = format!("{slot:064}");
            self.batch.published(slot, &sha256);
            pins.push(json!({"path": format!("episode-{slot:04}.json"), "sha256": sha256}));
        }
        let collection = json!({"trajectories": pins});
        write_json(&output.join("collection.json"), &collection);
        (output, collection)
    }
}

// ---- The watchdog ----------------------------------------------------------------

/// Slot 0 starts 0.2 s after slot 1, and neither game moves again.
#[test]
fn the_earliest_deadline_decides_whenever_the_judge_looks() {
    for (moment, both_expired) in [(600.1, false), (600.3, true)] {
        let table = Table::new("m3-deciding", 2);
        let _later = table.begin(0, 1, 0.2).unwrap();
        let _first = table.begin(1, 1, 0.0).unwrap();
        assert_eq!(table.look(599.999), None);
        assert!(!table.has("gap-37.json"));
        assert_eq!(table.look(moment), Some(75));
        let gap = table.file("gap-37.json");
        for (member, value) in [
            ("schema", json!("mtg-kernel-m3-gap/v1")),
            ("run_id", json!(RUN)),
            ("start", json!(START)),
            ("iteration", json!(2)),
            ("update", json!(37)),
            ("after", json!({"complete_sha256": "ab".repeat(32)})),
            ("seconds", json!(600)),
            ("look_ns", table.ns(moment)),
            ("fatal", json!([])),
            ("faults", json!([])),
        ] {
            assert_eq!(gap[member], value, "{member}");
        }
        let deciding = &gap["deciding"];
        assert_eq!(deciding["slot"], 1);
        assert_eq!(deciding["pair_index"], 0);
        assert_eq!(deciding["learner_seat"], 1);
        assert_eq!(deciding["scheduled_seed"], 1_001);
        assert_eq!(deciding["first_expiry"]["deadline_ns"], table.ns(600.0));
        let others = gap["others"].as_array().unwrap();
        assert_eq!(others.len(), 1);
        assert_eq!(others[0]["slot"], 0);
        assert_eq!(others[0]["end"], Value::Null);
        assert_eq!(others[0]["first_expiry"].is_null(), !both_expired);
    }
}

#[test]
fn equal_deadlines_go_to_the_lowest_slot() {
    let table = Table::new("m3-tie", 4);
    // Slot 1 gets there with its second attempt.
    let halted = table.begin(1, 1, 0.0).unwrap();
    table.end(halted, End::NonNatural, 5.0);
    let _games = [(3, 1), (2, 1), (1, 2)].map(|(slot, n)| table.begin(slot, n, 5.0).unwrap());
    assert_eq!(table.look(604.999), None);
    assert_eq!(table.look(605.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["deciding"]["attempt"], 2);
    let retry_seed = table.seed(1, 2);
    assert_ne!(retry_seed, 1_001);
    assert_eq!(gap["deciding"]["attempt_seed"], retry_seed);
    // The halted attempt had no gap, but only natural ends are left out.
    let others: Vec<_> = gap["others"]
        .as_array()
        .unwrap()
        .iter()
        .map(|game| (game["slot"].clone(), game["attempt"].clone()))
        .collect();
    let expected = [(1, 1), (2, 1), (3, 1)].map(|(slot, n)| (json!(slot), json!(n)));
    assert_eq!(others, expected);
}

/// A refusal ends its game before its own file is written. A gap that is judged
/// in between must not hide it, or the launcher would repeat the batch.
#[test]
fn a_gap_shows_a_failed_game_that_has_no_file_yet() {
    let table = Table::new("m3-gap-failure", 4);
    let [refused, finished] = [0, 2].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    let _still = table.begin(1, 1, 0.0).unwrap();
    table.end(finished, End::Natural, 5.0);
    table.end(refused, End::EncoderRefusal, 599.0);
    assert_eq!(table.look(600.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["fatal"], json!([]));
    let others = gap["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["slot"], 0);
    assert_eq!(others[0]["end"], "encoder_refusal");
}

/// Every game starts at 0 s and completes its first decision at 100 s, so its
/// deadline is 700 s.
#[test]
fn a_late_step_or_end_cannot_hide_a_gap() {
    type Play = fn(&Table, ActiveAttempt) -> Option<ActiveAttempt>;
    let cases: [(&str, Play, f64, bool); 7] = [
        (
            "a step just in time",
            |t, game| {
                t.step(&game, 2, 699.999);
                Some(game)
            },
            1_299.9,
            false,
        ),
        (
            "a late step, and more after it",
            |t, game| {
                t.step(&game, 2, 700.0);
                t.step(&game, 9, 701.0);
                Some(game)
            },
            702.0,
            true,
        ),
        (
            "an end just in time",
            |t, game| {
                t.end(game, End::Natural, 699.999);
                None
            },
            5_000.0,
            false,
        ),
        (
            "a late end",
            |t, game| {
                t.end(game, End::Natural, 700.0);
                None
            },
            701.0,
            true,
        ),
        (
            "a late halt, and the next attempt already plays",
            |t, game| {
                t.end(game, End::NonNatural, 700.0);
                Some(t.begin(1, 2, 700.5).unwrap())
            },
            701.0,
            true,
        ),
        (
            "a game over just in time, and a slow check of it",
            |t, game| {
                timed::game_over(&game, t.at(699.999));
                assert_eq!(t.look(1_500.0), None);
                t.end(game, End::Natural, 2_000.0);
                None
            },
            2_000.0,
            false,
        ),
        (
            "a game over too late",
            |t, game| {
                timed::game_over(&game, t.at(700.0));
                Some(game)
            },
            700.0,
            true,
        ),
    ];
    for (case, play, moment, expired) in cases {
        let table = Table::new("m3-late", 2);
        let game = table.begin(1, 1, 0.0).unwrap();
        table.step(&game, 1, 100.0);
        let _running = play(&table, game);
        let code = table.look(moment);
        assert_eq!(code, expired.then_some(75), "{case}");
        assert_eq!(table.has("gap-37.json"), expired, "{case}");
        if expired {
            let deciding = &table.file("gap-37.json")["deciding"];
            assert_eq!(deciding["attempt"], 1, "{case}");
            let expiry = &deciding["first_expiry"];
            assert_eq!(expiry["deadline_ns"], table.ns(700.0), "{case}");
            assert_eq!(expiry["physical_decisions"], 1, "{case}");
        }
    }
}

#[test]
fn a_gap_names_the_action_that_the_game_stands_in() {
    let forest = card_id_by_name("Forest").unwrap();
    for (action, shown) in [
        (None, json!("no_submission")),
        (Some((None, 1)), json!({"no_source": {"seat": 1}})),
        (
            Some((Some(forest), 0)),
            json!({"card": {"id": forest, "name": "Forest", "seat": 0}}),
        ),
    ] {
        let table = Table::new("m3-action", 2);
        let mut game = table.begin(0, 1, 0.0).unwrap();
        if let Some(action) = action {
            game.submitted(action);
        }
        assert_eq!(table.look(600.0), Some(75));
        let deciding = &table.file("gap-37.json")["deciding"];
        assert_eq!(deciding["last_action"], shown);
        assert_eq!(deciding["first_expiry"]["last_action"], shown);
    }
}

#[test]
fn a_gap_that_cannot_be_written_is_a_fault() {
    let table = Table::new("m3-gap-unwritten", 2);
    let _game = table.begin(0, 1, 0.0).unwrap();
    fs::create_dir(table.folder.join("gap-37.json")).unwrap();
    assert_eq!(table.look(600.0), Some(77));
}

// ---- Starts and stops ------------------------------------------------------------

#[test]
fn a_start_outside_the_schedule_is_a_fault_and_never_plays() {
    type Wrong = fn(&Table) -> Option<ActiveAttempt>;
    let halts = |table: &Table, count: u32| {
        for attempt in 1..=count {
            let at = f64::from(attempt);
            let game = table.begin(0, attempt, at).unwrap();
            table.end(game, End::NonNatural, at + 0.5);
        }
    };
    let cases: [(&str, u32, Wrong); 8] = [
        ("not recorded", 0, |t| t.batch.begin(0, || None)),
        ("a retry of nothing", 0, |t| t.begin(0, 2, 5.0)),
        ("another seed", 0, |t| t.begin_as(0, 0, 1, 1_001, 5.0)),
        ("another game", 0, |t| t.begin_as(0, 2, 1, 1_002, 5.0)),
        ("the first attempt again", 1, |t| t.begin(0, 1, 5.0)),
        ("an attempt left out", 1, |t| t.begin(0, 3, 5.0)),
        ("before its predecessor ended", 1, |t| t.begin(0, 2, 1.2)),
        ("a fourth attempt", 3, |t| t.begin(0, 4, 5.0)),
    ];
    for (case, earlier, wrong) in cases {
        let table = Table::new("m3-start", 4);
        halts(&table, earlier);
        let mut other = table.begin(1, 1, 5.0).unwrap();
        table.set_clock(5.0);
        assert!(wrong(&table).is_none(), "{case}");
        assert_eq!(table.faults().len(), 1, "{case}");
        assert!(table.batch.cancelled(0), "{case}");
        // Nothing starts after it, and the other game ends.
        assert!(table.batch.job(2).is_none(), "{case}");
        assert!(table.begin(2, 1, 6.0).is_none(), "{case}");
        assert_eq!(table.faults().len(), 1, "{case}");
        assert_eq!(table.look(34.9), None, "{case}");
        assert!(other.ends_here(), "{case}");
        // If it doesn't, the process ends as after any other fault.
        assert_eq!(table.look(35.0), Some(77), "{case}");
    }
}

#[test]
fn only_a_halt_or_a_refusal_allows_a_retry() {
    for (end, allowed) in [
        (End::NonNatural, true),
        (End::EncoderRefusal, true),
        (End::Natural, false),
        (End::Error, false),
        (End::Panicked, false),
        (End::Cancelled, false),
    ] {
        let table = Table::new("m3-retry", 2);
        let game = table.begin(0, 1, 0.0).unwrap();
        table.end(game, end, 1.0);
        assert_eq!(table.begin(0, 2, 2.0).is_some(), allowed, "{end:?}");
        assert_eq!(table.faults().is_empty(), allowed, "{end:?}");
    }
    // The attempt before it has to be over.
    let table = Table::new("m3-retry", 2);
    let _running = table.begin(0, 1, 0.0).unwrap();
    assert!(table.begin(0, 2, 2.0).is_none());
}

/// Slot 0 fails three times while slot 1 stands still and slots 2 and 3 wait.
#[test]
fn a_fatal_slot_is_on_file_before_the_workers_join() {
    let table = Table::new("m3-fatal", 4);
    for (attempt, end) in [
        (1, End::NonNatural),
        (2, End::EncoderRefusal),
        (3, End::NonNatural),
    ] {
        let game = table.begin(0, attempt, f64::from(attempt)).unwrap();
        table.step(&game, 7, f64::from(attempt) + 0.2);
        table.end(game, end, f64::from(attempt) + 0.5);
    }
    let stuck = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 30.0);
    let fatal = table.file("fatal-37-0.json");
    for (member, value) in [
        ("schema", json!("mtg-kernel-m3-fatal/v1")),
        ("phase", json!("collecting")),
        ("update", json!(37)),
        ("slot", json!(0)),
        ("pair_index", json!(0)),
        ("episode_id", json!("game-0")),
        ("scheduled_seed", json!(1_000)),
        ("reason", json!("retry_exhausted")),
        ("error", json!("three failed attempts")),
        ("failed_attempts", json!(3)),
        ("non_natural", json!([halt_at_v1(0)])),
        ("encoder_refusals", json!([void_at_v1(0)])),
    ] {
        assert_eq!(fatal[member], value, "{member}");
    }
    let attempts = fatal["attempts"].as_array().unwrap();
    let ends: Vec<_> = attempts.iter().map(|game| game["end"].clone()).collect();
    assert_eq!(ends, ["non_natural", "encoder_refusal", "non_natural"]);
    for (index, attempt) in attempts.iter().enumerate() {
        assert_eq!(attempt["attempt_seed"], table.seed(0, index as u32 + 1));
        assert_eq!(attempt["physical_decisions"], 7);
    }
    // Nothing else starts. A refused start is no fault then.
    assert!(table.batch.job(2).is_none());
    assert!(table.begin(3, 1, 31.0).is_none());
    assert!(table.faults().is_empty());
    // A second slot that fails at the same time keeps a file of its own.
    table.fail(3, 31.0);
    assert_eq!(table.file("fatal-37-3.json")["attempts"], json!([]));

    // The stop was at 30 s. Slot 1 has 30 s to come back.
    assert_eq!(table.look(59.999), None);
    assert_eq!(table.look(60.0), Some(76));
    drop(stuck);

    let table = Table::new("m3-fatal", 2);
    let back = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 30.0);
    table.end(back, End::Cancelled, 59.0);
    assert_eq!(table.look(100.0), None);
}

/// The 30 s count, but the process lives until the reason is on disk.
#[test]
fn a_stuck_game_ends_the_process_only_with_the_reason_on_file() {
    let table = Table::new("m3-stuck", 2);
    let _stuck = table.begin(1, 1, 0.0).unwrap();
    table.set_clock(1.0);
    table.batch.stop();
    assert_eq!(table.look(100.0), None);
    table.fail(0, 100.0);
    assert_eq!(table.look(100.0), Some(76));

    let table = Table::new("m3-stuck", 2);
    let _stuck = table.begin(1, 1, 0.0).unwrap();
    fs::create_dir(table.folder.join("fatal-37-0.json")).unwrap();
    table.fail(0, 1.0);
    assert_eq!(table.faults().len(), 1);
    assert_eq!(table.look(31.0), Some(77));
}

/// Slot 1 reaches its 600 s while the batch stops for slot 0.
#[test]
fn a_gap_after_a_fatal_outcome_names_it() {
    let table = Table::new("m3-both", 2);
    let _stuck = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 590.0);
    assert_eq!(table.look(600.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(
        gap["fatal"],
        json!([{"file": "fatal-37-0.json", "slot": 0, "reason": "retry_exhausted"}])
    );
}

#[test]
fn a_worker_that_does_not_start_is_fatal() {
    let table = Table::new("m3-worker", 2);
    let error = std::io::Error::other("no thread left");
    // Without a supervised batch on this thread nothing happens.
    worker_not_started(&error);
    assert!(table.batch.job(0).is_some());
    let closer = Closer(&table.batch);
    COLLECTING.set(Some(Arc::clone(&table.batch)));
    worker_not_started(&error);
    drop(closer);
    assert!(COLLECTING.take().is_none());
    assert!(table.batch.job(0).is_none());
    let fatal = table.file("fatal-37.json");
    assert_eq!(fatal["slot"], Value::Null);
    assert_eq!(fatal["reason"], "other_fatal");
    let text = fatal["error"].as_str().unwrap();
    assert!(text.contains("no thread left"), "{text}");
}

#[test]
fn a_panic_outside_a_game_is_fatal_at_once() {
    let table = Table::new("m3-panic", 2);
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _job = table.batch.job(1);
        panic!("made up");
    }));
    assert!(unwound.is_err());
    assert_eq!(table.file("fatal-37-1.json")["reason"], "other_fatal");
    assert!(table.batch.job(0).is_none());
}

// ---- The final record --------------------------------------------------------------

#[test]
fn a_complete_batch_leaves_its_final_record() {
    let table = Table::new("m3-final", 4);
    let (output, collection) = table.collected();
    table
        .batch
        .settle(Ok(Some(&collection)), Some(&output))
        .unwrap();
    assert_eq!(exit_code(&table.supervision), None);
    let last = table.file("final-37.json");
    assert_eq!(last["schema"], "mtg-kernel-m3-final/v1");
    assert_eq!(last["outcome"], "collected");
    assert_eq!(last["error"], Value::Null);
    let bytes = fs::read(output.join("collection.json")).unwrap();
    assert_eq!(last["collection_sha256"], hex(&Sha256::digest(&bytes)));
    let slots = last["slots"].as_array().unwrap();
    assert_eq!(slots.len(), 4);
    for (index, slot) in slots.iter().enumerate() {
        assert_eq!(slot["slot"], index);
        assert_eq!(slot["outcome"], "completed");
        assert_eq!(slot["trajectory_sha256"], format!("{index:064}"));
        let attempt = &slot["attempts"][0];
        assert_eq!(attempt["end"], "natural");
        assert_eq!(attempt["physical_decisions"], index + 1);
        assert_eq!(attempt["started_ns"], table.ns(0.0));
        assert_eq!(attempt["ended_ns"], table.ns(2.0));
        assert_eq!(slot["attempts"].as_array().unwrap().len(), 1);
    }
}

/// Each case breaks one thing in a complete record. The process ends with 77
/// before the trainer could learn, and the record names what is wrong.
#[test]
fn an_incomplete_record_is_a_fault() {
    type Break = fn(&Table, &mut Value, &Path);
    let cases: [(&str, Break); 9] = [
        ("a start was not registered", |t, _, _| {
            timed::begin_unseen(&t.observer, 1, &t.episodes[1]);
        }),
        ("a stopped batch was collected", |t, _, _| t.batch.stop()),
        ("slot 0: an attempt has no end", |t, _, _| {
            let state = &mut lock(&t.batch.state).slots[0];
            state.attempts.clear();
            state.attempts.push(open_attempt(t));
        }),
        ("slot 1: its published game", |t, _, _| {
            lock(&t.batch.state).slots[1].attempts.clear();
        }),
        ("slot 1: its published game", |t, _, _| {
            lock(&t.batch.state).slots[1].decisions = Some(3);
        }),
        ("slot 1: its last attempt has no outcome", |t, _, _| {
            lock(&t.batch.state).slots[1].published = None;
        }),
        (
            "slot 1: the collection holds another",
            |_, collection, _| {
                collection["trajectories"][1]["sha256"] = json!("0".repeat(64));
            },
        ),
        ("collection.json:", |_, _, output| {
            fs::remove_file(output.join("collection.json")).unwrap();
        }),
        ("final-37.json not written", |t, _, _| {
            fs::create_dir(t.folder.join("final-37.json")).unwrap();
        }),
    ];
    for (fault, spoil) in cases {
        let table = Table::new("m3-incomplete", 2);
        let (output, mut collection) = table.collected();
        spoil(&table, &mut collection, &output);
        let error = table
            .batch
            .settle(Ok(Some(&collection)), Some(&output))
            .unwrap_err();
        assert!(error.contains(fault), "{fault}: {error}");
        assert_eq!(exit_code(&table.supervision), Some(77), "{fault}");
        if !table.folder.join("final-37.json").is_dir() {
            let faults = table.file("final-37.json")["faults"].to_string();
            assert!(faults.contains(fault), "{fault}: {faults}");
        }
    }
}

/// An attempt of slot 0 that is still open.
fn open_attempt(table: &Table) -> Arc<Attempt> {
    let (observer, starts) = m3_progress_v1::channel(37);
    let episode = &table.episodes[0];
    let game = m3_progress_v1::begin(Some(&observer), 0, episode, 1, episode.seed).unwrap();
    std::mem::forget(game);
    starts.try_recv().unwrap()
}

/// A failed batch gets its record too, and one file that names the reason.
#[test]
fn a_failed_batch_leaves_its_final_record() {
    let table = Table::new("m3-failed", 4);
    let output = table.root.join("collect");
    fs::create_dir(&output).unwrap();
    let game = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 1.0);
    lock(&table.batch.state).slots[1].cancelled = true;
    table.end(game, End::Cancelled, 2.0);
    table
        .batch
        .settle(Err("slot 0 failed"), Some(&output))
        .unwrap();
    assert_eq!(exit_code(&table.supervision), None);
    let last = table.file("final-37.json");
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["error"], "slot 0 failed");
    assert_eq!(last["fatal"][0]["file"], "fatal-37-0.json");
    let slots = last["slots"].as_array().unwrap();
    let outcomes: Vec<_> = slots.iter().map(|slot| slot["outcome"].clone()).collect();
    assert_eq!(
        outcomes,
        ["failed", "cancelled", "not_started", "not_started"]
    );
    assert_eq!(slots[1]["attempts"][0]["end"], "cancelled");
    assert!(!table.has("fatal-37.json"));

    // An error that no slot and no stop record explains gets its own file.
    let table = Table::new("m3-failed", 2);
    let output = table.root.join("collect");
    fs::create_dir(&output).unwrap();
    table.batch.settle(Err("the model"), Some(&output)).unwrap();
    assert_eq!(table.file("fatal-37.json")["error"], "the model");
    assert_eq!(table.file("final-37.json")["fatal"][0]["slot"], Value::Null);

    // The collector's own stop record is such a file.
    let table = Table::new("m3-failed", 2);
    let output = table.root.join("collect");
    fs::create_dir(&output).unwrap();
    write_json(&output.join(COLLECTION_STOP_FILE_V1), &json!({}));
    table.batch.settle(Err("a cap"), Some(&output)).unwrap();
    assert!(!table.has("fatal-37.json"));
    assert_eq!(table.file("final-37.json")["error"], "a cap");
    table.supervision.finish_v1(Some("a cap"));
    assert!(!table.folder.join("fatal-37.json").exists());
}

// ---- The start and its folder --------------------------------------------------------

#[test]
fn a_folder_belongs_to_one_start() {
    let root = TempTestDir::new_v1("m3-folder");
    let refused = |folder: &Path| {
        SupervisionV1::open_for_test_v1(folder)
            .err()
            .expect("a refusal")
    };
    assert!(refused(Path::new("relative")).contains("absolute directory"));
    assert!(refused(&root.join("missing")).contains("absolute directory"));
    let folder = root.join("supervision");
    fs::create_dir(&folder).unwrap();
    assert!(refused(&folder).contains("start.json: missing"));
    for (member, value) in [
        ("schema", json!("mtg-kernel-m3-start/v2")),
        ("run_id", json!("")),
        ("run_id", json!("two words")),
        ("run_id", json!("up/../down")),
        ("run_id", json!("a".repeat(129))),
        ("start", json!(-1)),
        ("more", json!(1)),
    ] {
        let mut wrong = start_file();
        wrong[member] = value;
        write_json(&folder.join("start.json"), &wrong);
        assert!(refused(&folder).contains("start.json"), "{member}");
    }
    write_json(&folder.join("start.json"), &start_file());
    for used in [
        "trainer.json",
        "game-4-0.json",
        "gap-4.json",
        "fatal-4-0.json",
        "final-4.json",
    ] {
        fs::write(folder.join(used), b"{}").unwrap();
        assert!(refused(&folder).contains("earlier start"), "{used}");
        fs::remove_file(folder.join(used)).unwrap();
    }
    // A permission may be there already.
    let after = AfterV1::Genesis("cd".repeat(32));
    write_json(
        &folder.join("permit-0.json"),
        &permission(0, &after, "play"),
    );
    let supervision = open(&folder);
    let claim = read_json(&folder.join("trainer.json"));
    assert_eq!(claim["pid"], std::process::id());
    assert_eq!(claim["run_id"], RUN);
    assert_eq!(claim["start"], START);
    assert!(refused(&folder).contains("earlier start"));
    supervision.finish_v1(None);
    let progress = read_json(&folder.join("progress.json"));
    assert_eq!(progress["phase"], "ended");
    assert!(refused(&folder).contains("earlier start"));
}

#[test]
fn an_end_with_an_error_leaves_one_file_that_says_so() {
    let root = TempTestDir::new_v1("m3-finish");
    let started = |name: &str| {
        let folder = new_folder(&{
            let parent = root.join(name);
            fs::create_dir(&parent).unwrap();
            parent
        });
        (open(&folder), folder)
    };
    let fatal_files = |folder: &Path| -> Vec<String> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("fatal"))
            .collect()
    };
    let (supervision, folder) = started("clean");
    supervision.finish_v1(None);
    assert!(fatal_files(&folder).is_empty());

    let (supervision, folder) = started("early");
    supervision.finish_v1(Some("the config"));
    assert_eq!(fatal_files(&folder), ["fatal-start.json"]);
    let fatal = read_json(&folder.join("fatal-start.json"));
    assert_eq!(fatal["error"], "the config");
    assert_eq!(fatal["update"], Value::Null);
    assert_eq!(fatal["phase"], "starting");

    let (supervision, folder) = started("learning");
    supervision.prepare_v1(4, 254);
    supervision.finish_v1(Some("the update"));
    assert_eq!(fatal_files(&folder), ["fatal-254.json"]);

    // Dropped without a word, for example by a refused option.
    let (supervision, folder) = started("dropped");
    drop(supervision);
    assert_eq!(fatal_files(&folder), ["fatal-start.json"]);

    // A panic is a crash and leaves nothing.
    let (supervision, folder) = started("panic");
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _open = supervision;
        panic!("made up");
    }));
    assert!(unwound.is_err());
    assert!(fatal_files(&folder).is_empty());

    // An error that can't be written is a fault.
    let (supervision, folder) = started("unwritten");
    let start = Arc::clone(&supervision.start);
    fs::create_dir(folder.join("fatal-start.json")).unwrap();
    supervision.finish_v1(Some("the config"));
    assert_eq!(*lock(&start.test.exit), Some(77));
}

#[test]
fn the_schedule_needs_whole_pairs() {
    let table = Table::new("m3-pairs", 4);
    check_schedule_v1(&table.episodes).unwrap();
    check_schedule_v1(&table.episodes[..2]).unwrap();
    assert!(check_schedule_v1([]).is_err());
    assert!(check_schedule_v1(&table.episodes[..3]).is_err());
    assert!(check_schedule_v1(&table.episodes[1..3]).is_err());
}

// ---- The permission --------------------------------------------------------------------

#[test]
fn only_the_permission_for_this_batch_counts() {
    let digest = "ab".repeat(32);
    let wrong: [(&str, Value); 12] = [
        ("schema", json!("mtg-kernel-m3-permission/v2")),
        ("run_id", json!("another-run")),
        ("start", json!(START - 1)),
        ("start", json!(START + 1)),
        ("update", json!(36)),
        ("update", json!(38)),
        ("after", json!({"complete_sha256": "ba".repeat(32)})),
        ("after", json!({"genesis_sha256": digest})),
        ("after", json!(digest)),
        ("decision", json!("PLAY")),
        ("decision", Value::Null),
        ("more", json!(1)),
    ];
    for (member, value) in wrong {
        let table = Table::new("m3-wrong", 2);
        let mut document = permission(37, &table.after, "play");
        document[member] = value.clone();
        write_json(&table.folder.join("permit-37.json"), &document);
        let error = table.batch.wait_to_play().unwrap_err();
        assert!(error.starts_with("permit-37.json: "), "{error}");
        assert_eq!(table.faults(), [error], "{member} {value}");
        assert!(table.batch.job(0).is_none(), "{member} {value}");
        assert!(!lock(&table.batch.state).ended, "{member} {value}");
    }
    for bytes in [b"play".to_vec(), vec![b' '; 64 * 1024 + 1], Vec::new()] {
        let table = Table::new("m3-wrong", 2);
        fs::write(table.folder.join("permit-37.json"), bytes).unwrap();
        assert!(table.batch.wait_to_play().is_err());
        assert_eq!(table.faults().len(), 1);
    }
    let table = Table::new("m3-wrong", 2);
    fs::create_dir(table.folder.join("permit-37.json")).unwrap();
    assert!(table.batch.wait_to_play().is_err());

    let table = Table::new("m3-right", 2);
    let document = permission(37, &table.after, "play");
    write_json(&table.folder.join("permit-37.json"), &document);
    table.batch.wait_to_play().unwrap();
    assert!(table.faults().is_empty());
    assert!(table.batch.job(0).is_some());

    // The answer `end` is no fault, and nothing gets a fatal file.
    let table = Table::new("m3-end", 2);
    let document = permission(37, &table.after, "end");
    write_json(&table.folder.join("permit-37.json"), &document);
    assert!(table.batch.wait_to_play().is_err());
    assert!(lock(&table.batch.state).ended);
    assert!(table.faults().is_empty());
    assert!(!table.has("fatal-37.json"));
}

// ---- A development read ------------------------------------------------------------------

/// Three substeps and the end of a physical decision, 500 s apart. Each one
/// renews the clock, and the files count both kinds.
#[test]
fn every_accepted_decision_renews_the_clock_of_a_read() {
    let table = Table::read("m3-read-clock", 2);
    let game = table.begin(0, 1, 0.0).unwrap();
    for (physical, seconds) in [(0, 500.0), (0, 1_000.0), (0, 1_500.0), (1, 2_000.0)] {
        table.accept(&game, physical, seconds);
    }
    assert_eq!(table.look(2_599.999), None);
    assert_eq!(table.look(2_600.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["read"], READ);
    assert!(gap.get("iteration").is_none() && gap.get("after").is_none());
    let deciding = &gap["deciding"];
    for shown in [deciding, &deciding["first_expiry"]] {
        assert_eq!(shown["physical_decisions"], 1);
        assert_eq!(shown["driver_decisions"], 4);
    }
    assert_eq!(deciding["first_expiry"]["deadline_ns"], table.ns(2_600.0));
}

#[test]
fn a_game_of_a_read_has_one_attempt() {
    for end in [End::NonNatural, End::EncoderRefusal] {
        let table = Table::read("m3-read-once", 2);
        let game = table.begin(0, 1, 0.0).unwrap();
        table.end(game, end, 1.0);
        assert!(table.begin(0, 2, 2.0).is_none());
        let faults = table.faults();
        assert!(faults[0].contains("slot 0: it differs"), "{faults:?}");
    }
}

/// Slot 1 stands still. What is on file by then is in the gap file.
#[test]
fn a_gap_file_lists_the_results_of_a_read() {
    let table = Table::read("m3-read-gap", 4);
    let _still = table.begin(1, 1, 0.0).unwrap();
    for (slot, end) in [(2, End::NonNatural), (0, End::Natural)] {
        table.result(slot, end, None).unwrap();
    }
    assert_eq!(table.look(600.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    let digest = |slot| {
        let bytes = fs::read(table.folder.join(format!("game-37-{slot}.json"))).unwrap();
        json!({"slot": slot, "sha256": hex(&Sha256::digest(&bytes))})
    };
    assert_eq!(gap["results"], json!([digest(0), digest(2)]));
    let others = gap["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["slot"], 2);
    assert_eq!(others[0]["end"], "non_natural");
}

/// Nothing starts after a failure, and its file has the result too.
#[test]
fn a_failure_of_a_read_is_on_file_at_once() {
    let table = Table::read("m3-read-fatal", 2);
    let failure = SlotFailureV1 {
        reason: CollectionStopReasonV1::FatalRefusal,
        text: "no such row".into(),
    };
    let error = table.result(0, End::EncoderRefusal, Some(&failure));
    assert_eq!(error.unwrap_err(), "no such row");
    assert!(table.begin(1, 1, 3.0).is_none());
    assert!(!table.has("game-37-0.json"));
    let fatal = table.file("fatal-37-0.json");
    for (member, value) in [
        ("read", json!(READ)),
        ("phase", json!("playing")),
        ("reason", json!("fatal_refusal")),
        ("error", json!("no such row")),
        ("result", json!({"physical_decisions": 7})),
    ] {
        assert_eq!(fatal[member], value, "{member}");
    }
    assert_eq!(fatal["attempts"][0]["end"], "encoder_refusal");
    table.batch.settle(Err("no such row"), None).unwrap();
    assert!(!table.has("fatal-37.json"));
    let last = table.file("final-37.json");
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["fatal"][0]["file"], "fatal-37-0.json");
    assert_eq!(last["slots"][0]["outcome"], "failed");
    assert_eq!(last["slots"][1]["outcome"], "cancelled");
}

/// A halt is a result. A slot without one is a fault.
#[test]
fn a_read_is_complete_with_a_result_for_every_slot() {
    let table = Table::read("m3-read-final", 2);
    let game = table.begin(1, 1, 0.0).unwrap();
    table.result(0, End::NonNatural, None).unwrap();
    let mut shown = json!({});
    table.batch.show(&mut shown);
    assert_eq!(shown["read"], READ);
    assert_eq!(shown["scheduled_slots"], 2);
    assert_eq!(shown["finished_slots"], 1);
    let running = shown["games"].as_array().unwrap();
    assert_eq!(running.len(), 1);
    assert_eq!(running[0]["slot"], 1);
    table.finish(1, game, End::Natural, None).unwrap();
    table.batch.settle(Ok(None), None).unwrap();
    assert_eq!(exit_code(&table.supervision), None);
    let last = table.file("final-37.json");
    assert_eq!(last["read"], READ);
    assert_eq!(last["outcome"], "played");
    for (slot, outcome) in ["halted", "completed"].into_iter().enumerate() {
        let bytes = fs::read(table.folder.join(format!("game-37-{slot}.json"))).unwrap();
        let shown = &last["slots"][slot];
        assert_eq!(shown["outcome"], outcome);
        assert_eq!(shown["game_sha256"], hex(&Sha256::digest(&bytes)));
        assert!(shown.get("trajectory_sha256").is_none());
    }

    let table = Table::read("m3-read-hole", 2);
    table.result(0, End::Natural, None).unwrap();
    let error = table.batch.settle(Ok(None), None).unwrap_err();
    assert!(error.contains("slot 1: the collection holds"), "{error}");
    assert_eq!(exit_code(&table.supervision), Some(77));
}

// ---- Real games ------------------------------------------------------------------------

/// One start with one batch of real games.
struct Games {
    supervision: SupervisionV1,
    folder: PathBuf,
    output: PathBuf,
    fixture: FixtureV1,
}

impl Games {
    /// Seeds are process-wide, so each test has its own.
    fn new(label: &str, first_seed: u64, games: u64) -> Self {
        let fixture = fixture_v1(label, first_seed, games);
        let folder = new_folder(&fixture.root);
        let supervision = open(&folder);
        supervision.prepare_v1(0, 0);
        let output = fixture.root.join("collect");
        Self {
            supervision,
            folder,
            output,
            fixture,
        }
    }

    fn after() -> AfterV1 {
        AfterV1::Genesis("cd".repeat(32))
    }

    fn answer(&self, decision: &str) {
        let document = permission(0, &Self::after(), decision);
        write_json(&self.folder.join("permit-0.json"), &document);
    }

    fn collect(&self) -> Result<bool, String> {
        let command = ExpandedTrainingCommandV1::CollectParallel {
            source: self.fixture.source.clone(),
            episodes: self.fixture.episodes.clone(),
            workers: 2,
            max_non_natural_episode_fraction: 0.5,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: Some(both_kinds_v1()),
            output_directory: self.output.clone(),
        };
        let episodes = &self.fixture.episodes;
        self.supervision
            .collect_v1(command, None, episodes, Self::after(), &self.output)
    }

    fn batch(&self) -> Option<Arc<Batch>> {
        lock(&self.supervision.current).batch.clone()
    }

    fn outcomes(&self) -> Vec<Value> {
        let last = read_json(&self.folder.join("final-0.json"));
        let slots = last["slots"].as_array().unwrap();
        slots.iter().map(|slot| slot["outcome"].clone()).collect()
    }

    /// Slot 1 stands still before its fourth decision until the result is
    /// dropped. Slot 0 waits for that before its first decision.
    fn hold_slot_1(&self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (reached, held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let together = Barrier::new(2);
        let asked = [AtomicUsize::new(0), AtomicUsize::new(0)];
        self.supervision.pause_for_test_v1(move |slot| {
            let Some(asked) = asked.get(slot) else {
                return;
            };
            match (slot, asked.fetch_add(1, Ordering::SeqCst)) {
                (0, 0) => {
                    together.wait();
                }
                (1, 3) => {
                    together.wait();
                    let _ = reached.send(());
                    let _ = lock(&released).recv();
                }
                _ => {}
            }
        });
        (held, release)
    }

    /// Slot 0's first attempts end in a refusal that allows a retry.
    fn refuse_slot_0(&self, attempts: u32) {
        let first = &self.fixture.episodes[0];
        for attempt in 0..attempts {
            let seed = match attempt {
                0 => first.seed,
                _ => derived_retry_seed_v1(&first.id, first.seed, attempt),
            };
            inject_refusal_for_test_v1(seed, 1, UnsupportedVisibleObservation);
        }
    }
}

/// Every batch waits for its permission, and its final record agrees with the
/// published games.
#[test]
fn a_batch_plays_only_after_its_permission() {
    let games = Games::new("m3-permission", 2_026_122_310, 2);
    std::thread::scope(|scope| {
        let collecting = scope.spawn(|| games.collect());
        wait_until("the trainer asks", || {
            games
                .batch()
                .is_some_and(|batch| lock(&batch.state).asked_at.is_some())
        });
        wait_until("progress.json says so", || {
            let path = games.folder.join("progress.json");
            // On Windows a read can meet the replacement of the file.
            fs::read(path).is_ok_and(|bytes| {
                serde_json::from_slice::<Value>(&bytes).is_ok_and(|p| p["phase"] == "waiting")
            })
        });
        let batch = games.batch().unwrap();
        {
            let state = lock(&batch.state);
            assert!(state.slots.iter().all(|slot| slot.attempts.is_empty()));
            assert!(state.allowed_at.is_none());
        }
        assert_eq!(fs::read_dir(&games.output).unwrap().count(), 0);
        assert!(!collecting.is_finished());
        games.answer("play");
        assert_eq!(collecting.join().unwrap(), Ok(true));
    });
    let last = read_json(&games.folder.join("final-0.json"));
    let collection = read_json(&games.output.join("collection.json"));
    let ns = |value: &Value| value.as_u64().unwrap();
    let allowed = ns(&last["allowed_ns"]);
    assert!(ns(&last["asked_ns"]) <= allowed);
    assert_eq!(last["stopped_ns"], Value::Null);
    assert_eq!(last["after"], json!({"genesis_sha256": "cd".repeat(32)}));
    for (slot, record) in last["slots"].as_array().unwrap().iter().enumerate() {
        assert_eq!(record["outcome"], "completed");
        let pin = &collection["trajectories"][slot];
        assert_eq!(record["trajectory_sha256"], pin["sha256"]);
        let game = read_json(&games.output.join(format!("episode-{slot:04}.json")));
        let attempts = record["attempts"].as_array().unwrap();
        assert_eq!(attempts.len(), 1);
        assert_eq!(
            attempts[0]["physical_decisions"],
            game["terminal"]["physical_decision_count"]
        );
        assert!(ns(&attempts[0]["started_ns"]) >= allowed);
        assert!(ns(&attempts[0]["game_over_ns"]) <= ns(&attempts[0]["ended_ns"]));
    }
    assert_eq!(exit_code(&games.supervision), None);
}

#[test]
fn the_answer_end_plays_nothing() {
    let games = Games::new("m3-answer-end", 2_026_122_320, 2);
    games.answer("end");
    assert_eq!(games.collect(), Ok(false));
    assert_eq!(fs::read_dir(&games.output).unwrap().count(), 0);
    assert!(!games.folder.join("final-0.json").exists());
    assert!(!games.folder.join("fatal-0.json").exists());
    assert_eq!(exit_code(&games.supervision), None);
}

#[test]
fn a_wrong_permission_ends_the_process_before_any_game() {
    let games = Games::new("m3-answer-wrong", 2_026_122_330, 2);
    let other = AfterV1::Complete("cd".repeat(32));
    write_json(
        &games.folder.join("permit-0.json"),
        &permission(0, &other, "play"),
    );
    assert!(games.collect().is_err());
    assert_eq!(exit_code(&games.supervision), Some(77));
    assert_eq!(games.outcomes(), ["not_started", "not_started"]);
    assert_eq!(fs::read_dir(&games.output).unwrap().count(), 0);
}

/// Two workers: slot 0 fails three times while slot 1 stands still. Its file
/// is there before any worker joins, and slots 2 and 3 never start.
#[test]
fn a_fatal_slot_stops_the_batch_while_another_game_stands_still() {
    for comes_back in [true, false] {
        let seed = if comes_back {
            2_026_122_340
        } else {
            2_026_122_350
        };
        let games = Games::new("m3-exhausted", seed, 4);
        games.refuse_slot_0(3);
        let (held, release) = games.hold_slot_1();
        games.answer("play");
        std::thread::scope(|scope| {
            let collecting = scope.spawn(|| games.collect());
            held.recv_timeout(Duration::from_secs(120)).unwrap();
            let path = games.folder.join("fatal-0-0.json");
            wait_until("the fatal file", || path.exists());
            let fatal = read_json(&path);
            assert_eq!(fatal["reason"], "retry_exhausted");
            assert_eq!(fatal["failed_attempts"], 3);
            assert_eq!(fatal["encoder_refusals"].as_array().unwrap().len(), 3);
            assert!(!collecting.is_finished());
            assert_eq!(fs::read_dir(&games.output).unwrap().count(), 0);
            let batch = games.batch().unwrap();
            if !comes_back {
                // Half a minute later slot 1 still stands there.
                games
                    .supervision
                    .set_clock_for_test_v1(Duration::from_secs(30));
                wait_until("the judge", || exit_code(&games.supervision).is_some());
                assert_eq!(exit_code(&games.supervision), Some(76));
            }
            let state = lock(&batch.state);
            assert!(state.slots[1].attempts[0]
                .sample(Instant::now())
                .end
                .is_none());
            assert!(state.slots[2..].iter().all(|slot| slot.attempts.is_empty()));
            drop(state);
            drop(release);
            assert!(collecting.join().unwrap().is_err());
        });
        // Slot 1 was cancelled: no halt, no refusal, no charge.
        let stop = read_json(&games.output.join(COLLECTION_STOP_FILE_V1));
        assert_eq!(stop["reason"], "retry_exhausted");
        assert_eq!(stop["failing_slot"], 0);
        let halts = read_json(&games.output.join("non-natural.json"));
        assert_eq!(halts["entries"], json!([]));
        assert!(!games.output.join("episode-0001.json").exists());
        assert_eq!(games.folder.join("final-0.json").exists(), comes_back);
        if comes_back {
            assert_eq!(exit_code(&games.supervision), None);
            assert_eq!(
                games.outcomes(),
                ["failed", "cancelled", "not_started", "not_started"]
            );
            let last = read_json(&games.folder.join("final-0.json"));
            assert_eq!(last["slots"][1]["attempts"][0]["end"], "cancelled");
        }
    }
}

/// Slot 1 stands still for 600 s. Nothing of the batch reaches the trainer.
#[test]
fn a_game_that_stands_still_ends_the_process() {
    let games = Games::new("m3-stands-still", 2_026_122_360, 4);
    let (held, release) = games.hold_slot_1();
    games.answer("play");
    std::thread::scope(|scope| {
        let collecting = scope.spawn(|| games.collect());
        held.recv_timeout(Duration::from_secs(120)).unwrap();
        let batch = games.batch().unwrap();
        // The others have to move once more, so that slot 1 is the first.
        wait_until("slot 1 is the oldest", || {
            let (_, attempts) = batch.look(&lock(&batch.state));
            let still = attempts.iter().find(|(game, _)| game.game.slot == 1);
            let still = still.unwrap().1.last_progress;
            attempts
                .iter()
                .filter(|(game, sample)| game.game.slot != 1 && sample.end.is_none())
                .all(|(_, sample)| sample.last_progress > still)
        });
        games
            .supervision
            .set_clock_for_test_v1(Duration::from_secs(600));
        wait_until("the judge", || exit_code(&games.supervision).is_some());
        drop(release);
        let error = collecting.join().unwrap().unwrap_err();
        assert!(error.contains("code 75"), "{error}");
    });
    assert_eq!(exit_code(&games.supervision), Some(75));
    let gap = read_json(&games.folder.join("gap-0.json"));
    let deciding = &gap["deciding"];
    assert_eq!(deciding["slot"], 1);
    assert_eq!(deciding["end"], Value::Null);
    assert_eq!(
        deciding["first_expiry"]["physical_decisions"],
        deciding["physical_decisions"]
    );
    assert_ne!(deciding["last_action"], "no_submission");
    assert!(!games.folder.join("final-0.json").exists());
}

/// The third attempt panics after two refusals. The ledger holds only two of
/// the three failures, the fatal file all of them.
#[test]
fn a_panic_on_the_third_attempt_is_on_file_with_both_earlier_ones() {
    let games = Games::new("m3-third-panic", 2_026_122_370, 2);
    games.refuse_slot_0(2);
    let first = &games.fixture.episodes[0];
    inject_panic_for_test_v1(derived_retry_seed_v1(&first.id, first.seed, 2));
    games.answer("play");
    assert!(games.collect().is_err());
    let fatal = read_json(&games.folder.join("fatal-0-0.json"));
    assert_eq!(fatal["reason"], "other_fatal");
    assert_eq!(fatal["failed_attempts"], 3);
    let attempts = fatal["attempts"].as_array().unwrap();
    let ends: Vec<_> = attempts.iter().map(|game| game["end"].clone()).collect();
    assert_eq!(ends, ["encoder_refusal", "encoder_refusal", "panicked"]);
    assert_eq!(fatal["encoder_refusals"].as_array().unwrap().len(), 2);
    let text = fatal["error"].as_str().unwrap();
    assert!(text.contains("worker panicked"), "{text}");
    assert_eq!(games.outcomes()[0], "failed");
    assert_eq!(exit_code(&games.supervision), None);
}

/// A finished game that can't be published is as fatal as a failed one.
#[test]
fn a_failed_publication_is_fatal() {
    let games = Games::new("m3-publication", 2_026_122_380, 2);
    let taken = games.output.join("episode-0000.json");
    let blocked = taken.clone();
    games.supervision.pause_for_test_v1(move |slot| {
        if slot == 0 && !blocked.exists() {
            fs::create_dir(&blocked).unwrap();
        }
    });
    games.answer("play");
    assert!(games.collect().is_err());
    assert!(taken.is_dir());
    let fatal = read_json(&games.folder.join("fatal-0-0.json"));
    assert_eq!(fatal["reason"], "other_fatal");
    assert_eq!(fatal["failed_attempts"], 0);
    assert_eq!(fatal["attempts"][0]["end"], "natural");
    assert_eq!(games.outcomes()[0], "failed");
    assert_eq!(exit_code(&games.supervision), None);
}
