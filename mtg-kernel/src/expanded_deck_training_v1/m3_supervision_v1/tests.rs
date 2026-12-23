//! Games and times are made up first, so that the judge can be asked about any
//! moment. The last tests play real games of a made-up model with checked-in
//! lists.

use super::super::encoder_refusal_voids_v1::{
    inject_failure_after_ledgers_for_test_v1, inject_panic_for_test_v1,
    tests::{both_kinds_v1, fixture_v1, halt_at_v1, void_at_v1, FixtureV1},
    CollectionStopReasonV1::{FatalRefusal, NonNaturalCap, OtherFatal, RetryExhausted},
    EncoderRefusalVoidsCommandV1,
};
use super::super::m3_progress_v1::{
    tests::{halt, refusal},
    timed,
};
use super::super::tests::deck_format_tests;
use super::super::{
    inject_refusal_for_test_v1, set_force_non_natural_seeds_for_test_v1, CollectionSamplerV1,
    ExpandedDeckListV1, TrainingMathV1,
};
use super::*;
use crate::card_def::card_id_by_name;
use crate::durable_publication_v1::crash_points_for_test_v1::{with_crash_point_v1, CrashPointV1};
use crate::flat_policy_v2::FlatDecisionErrorV2::{
    ObservationContract, UnsupportedVisibleObservation,
};
use crate::rl_session::pauper_london_v1::counted_step_v1::BEFORE_ADVANCE;
use crate::test_temp_dir_v1::TempTestDir;
use std::sync::atomic::AtomicUsize;
use std::sync::Barrier;

const RUN: &str = "made-up-run";
const START: u64 = 3;
/// The identity of a made-up development read.
const READ: &str = "made-up read";
/// More than any thread of these tests needs.
const PATIENCE: Duration = Duration::from_secs(120);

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
        assert!(started.elapsed() < PATIENCE, "{what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Holds every thread that gets to `wanted` until the sender is dropped.
fn hold_at(
    supervision: &SupervisionV1,
    wanted: Moment<'static>,
) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (reached, held) = mpsc::channel();
    let (release, released) = mpsc::channel::<()>();
    let released = Mutex::new(released);
    supervision.hold_for_test_v1(move |moment| {
        if moment == wanted {
            let _ = reached.send(());
            let _ = lock(&released).recv();
        }
    });
    (held, release)
}

fn failure(reason: CollectionStopReasonV1, text: &str) -> SlotFailureV1 {
    SlotFailureV1 {
        reason,
        text: text.into(),
    }
}

/// `cause` shows everything that `own`, the file of this cause alone, shows.
fn assert_in_full(cause: &Value, own: &Value) {
    let cause = cause.as_object().unwrap();
    assert!(cause.contains_key("attempts"));
    for (member, value) in cause.iter().filter(|(member, _)| *member != "file") {
        assert_eq!(value, &own[member], "{member}");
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

    /// How the judge's files name the result of `slot`.
    fn digest(&self, slot: usize) -> Value {
        let bytes = fs::read(self.folder.join(format!("game-37-{slot}.json"))).unwrap();
        json!({"slot": slot, "sha256": hex(&Sha256::digest(&bytes))})
    }

    /// Ends an attempt as the collector does, with the cause if it is fatal.
    fn over(&self, game: ActiveAttempt, end: End, cause: Option<SlotFailureV1>, seconds: f64) {
        self.set_clock(seconds);
        timed::over(game, end, cause, self.at(seconds));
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
        let cause = failure(RetryExhausted, "three failed attempts");
        let rows = [halt_at_v1(0), halt_at_v1(1)];
        self.batch.fatal(slot, &cause, &rows, &[void_at_v1(0)]);
    }

    /// The collector gives back `error`.
    fn not_collected(&self, error: &str) {
        let result = self.batch.judged(|| Err::<(), _>(error.to_owned()));
        assert_eq!(result.unwrap_err(), error);
    }

    fn output(&self) -> PathBuf {
        let output = self.root.join("collect");
        fs::create_dir(&output).unwrap();
        output
    }

    /// Every slot plays one game of `slot + 1` decisions, and the collection
    /// that names them is on disk.
    fn collected(&self) -> (PathBuf, Value) {
        let output = self.output();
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
            ("stopped_ns", table.ns(moment)),
            ("open_slots", json!([0, 1])),
            ("causes", json!([])),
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

/// A refusal that allows another attempt is no cause, so a gap stays a gap. It
/// is shown all the same, because its retry never came.
#[test]
fn a_gap_shows_a_refusal_that_allowed_a_retry() {
    let table = Table::new("m3-gap-refusal", 4);
    let [refused, finished] = [0, 2].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    let _still = table.begin(1, 1, 0.0).unwrap();
    table.over(finished, End::Natural, None, 5.0);
    table.over(refused, End::EncoderRefusal, None, 599.0);
    assert_eq!(table.look(600.0), Some(75));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["causes"], json!([]));
    assert_eq!(gap["open_slots"], json!([1]));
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

/// The first decision counts at 1 s, and the game needs until 4 s to find the
/// next one, which counts at 602 s. That is a gap of 601 s, not one of 598 s.
#[test]
fn the_way_to_the_next_decision_belongs_to_its_interval() {
    let table = Table::new("m3-way", 2);
    let mut game = table.begin(0, 1, 0.0).unwrap();
    table.step(&game, 1, 1.0);
    assert_eq!(table.look(4.0), None);
    game.submitted((None, 0));
    table.step(&game, 2, 602.0);
    assert_eq!(table.look(603.0), Some(75));
    let deciding = &table.file("gap-37.json")["deciding"];
    assert_eq!(deciding["physical_decisions"], 2);
    let expiry = &deciding["first_expiry"];
    assert_eq!(expiry["deadline_ns"], table.ns(601.0));
    assert_eq!(expiry["physical_decisions"], 1);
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
        let stuck = table.file("stuck-37.json");
        assert_eq!(stuck["faults"].as_array().unwrap().len(), 1, "{case}");
        assert_eq!(stuck["causes"], json!([]), "{case}");
        assert_eq!(stuck["open_slots"], json!([1]), "{case}");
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

/// The collector says the same (`a_fatal_end_is_what_the_collector_says`), but
/// only later.
#[test]
fn only_an_end_without_a_retry_is_a_cause() {
    let voids = both_kinds_v1().config;
    let refused = |eligible, kind: &str| {
        let CollectEpisodeErrorV1::EncoderRefusal(mut refused) = refusal() else {
            panic!("no refusal");
        };
        refused.eligible = eligible;
        refused.kind = kind.into();
        CollectEpisodeErrorV1::EncoderRefusal(refused)
    };
    let listed = "UnsupportedVisibleObservation";
    let other = |text: &str| CollectEpisodeErrorV1::Other(text.into());
    // With an attempt left, and without one.
    for (error, retries_halts, reasons) in [
        (halt(), true, [None, Some(RetryExhausted)]),
        (halt(), false, [Some(OtherFatal); 2]),
        (refused(true, listed), false, [None, Some(RetryExhausted)]),
        (refused(false, listed), true, [Some(FatalRefusal); 2]),
        (refused(true, "another"), true, [Some(FatalRefusal); 2]),
        (other("an error"), true, [Some(OtherFatal); 2]),
        (other(CANCELLED), true, [None; 2]),
    ] {
        let text = error.to_string();
        let ended = Err::<(), _>(error);
        for (last, reason) in [false, true].into_iter().zip(reasons) {
            let found = failure_of(&ended, last, retries_halts, &voids);
            let expected = reason.map(|reason| failure(reason, &text));
            assert_eq!(found, expected, "last: {last}");
        }
    }
    assert_eq!(failure_of(&Ok(()), true, true, &voids), None);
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
    let record = table.file("stuck-37.json");
    for (member, value) in [
        ("schema", json!("mtg-kernel-m3-stuck/v1")),
        ("update", json!(37)),
        ("look_ns", table.ns(60.0)),
        ("stopped_ns", table.ns(30.0)),
        ("deciding", Value::Null),
        ("open_slots", json!([1])),
        ("faults", json!([])),
    ] {
        assert_eq!(record[member], value, "{member}");
    }
    let causes = record["causes"].as_array().unwrap();
    assert_eq!(causes.len(), 2);
    for (cause, own) in causes.iter().zip(["fatal-37-0.json", "fatal-37-3.json"]) {
        assert_eq!(cause["file"], own);
        assert_in_full(cause, &table.file(own));
    }
    assert!(!table.has("gap-37.json"));

    let table = Table::new("m3-fatal", 2);
    let back = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 30.0);
    table.end(back, End::Cancelled, 59.0);
    assert_eq!(table.look(100.0), None);
}

/// The judge waits for no other file, because its own has every cause in full.
/// Only what can't be written down is a fault.
#[test]
fn a_stuck_game_ends_the_process_with_the_cause_on_file() {
    let table = Table::new("m3-stuck", 2);
    let [failed, _stuck] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    let cause = failure(FatalRefusal, "refused");
    table.over(failed, End::EncoderRefusal, Some(cause), 1.0);
    assert_eq!(table.look(30.999), None);
    assert_eq!(table.look(31.0), Some(76));
    assert!(!table.has("fatal-37-0.json"));
    let stuck = table.file("stuck-37.json");
    assert_eq!(stuck["open_slots"], json!([1]));
    let cause = &stuck["causes"][0];
    for (member, value) in [
        ("slot", json!(0)),
        ("pair_index", json!(0)),
        ("episode_id", json!("game-0")),
        ("scheduled_seed", json!(1_000)),
        ("learner_seat", json!(0)),
        ("reason", json!("fatal_refusal")),
        ("error", json!("refused")),
        ("failed_attempts", json!(1)),
        ("file", Value::Null),
    ] {
        assert_eq!(cause[member], value, "{member}");
    }
    assert_eq!(cause["attempts"][0]["end"], "encoder_refusal");
    assert_eq!(cause["attempts"][0]["ended_ns"], table.ns(1.0));

    for (blocked, faults) in [("fatal-37-0.json", 1), ("stuck-37.json", 0)] {
        let table = Table::new("m3-stuck", 2);
        let _stuck = table.begin(1, 1, 0.0).unwrap();
        fs::create_dir(table.folder.join(blocked)).unwrap();
        table.fail(0, 1.0);
        assert_eq!(table.faults().len(), faults, "{blocked}");
        assert_eq!(table.look(31.0), Some(77), "{blocked}");
    }
}

/// Slot 1 reaches its 600 s while the batch stops for slot 0.
#[test]
fn a_gap_after_a_fatal_outcome_names_it() {
    let table = Table::new("m3-both", 2);
    let _still = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 590.0);
    assert_eq!(table.look(600.0), Some(76));
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["stopped_ns"], table.ns(590.0));
    assert_eq!(gap["causes"].as_array().unwrap().len(), 1);
    assert_eq!(gap["causes"][0]["file"], "fatal-37-0.json");
    assert_in_full(&gap["causes"][0], &table.file("fatal-37-0.json"));
    assert!(!table.has("stuck-37.json"));
}

/// Slot 0 came back too late. Before the judge's last look the collector has
/// stopped for a cap, or it has failed itself.
#[test]
fn a_late_gap_does_not_hide_a_cause_outside_the_slots() {
    for (cap, reason, file) in [
        (true, "non_natural_cap", json!(COLLECTION_STOP_FILE_V1)),
        (false, "other_fatal", Value::Null),
    ] {
        let table = Table::new("m3-outside", 2);
        let game = table.begin(0, 1, 0.0).unwrap();
        table.over(game, End::Natural, None, 650.0);
        if cap {
            table.batch.stopped(NonNaturalCap, "made up");
        }
        table.batch.not_collected("made up");
        assert_eq!(table.look(651.0), Some(76), "{reason}");
        let gap = table.file("gap-37.json");
        assert_eq!(gap["deciding"]["slot"], 0);
        assert_eq!(gap["open_slots"], json!([]));
        assert_eq!(gap["causes"].as_array().unwrap().len(), 1);
        let cause = &gap["causes"][0];
        assert_eq!(cause["slot"], Value::Null);
        assert_eq!(cause["reason"], reason);
        assert_eq!(cause["error"], "made up");
        assert_eq!(cause["attempts"], json!([]));
        assert_eq!(cause["file"], file);
    }
}

/// More than one error in a slot is still one cause. Every text stays, and the
/// last reason counts, as in the collector's stop record.
#[test]
fn a_slot_has_one_cause() {
    let table = Table::new("m3-one-cause", 2);
    let game = table.begin(0, 1, 0.0).unwrap();
    let refused = failure(FatalRefusal, "refused");
    table.over(game, End::EncoderRefusal, Some(refused), 1.0);
    table.set_clock(2.0);
    let more = failure(OtherFatal, "refused; no new policy");
    table.batch.played(0, &Err(more.clone()));
    table.batch.fatal(0, &more, &[], &[]);
    let fatal = table.file("fatal-37-0.json");
    assert_eq!(fatal["reason"], "other_fatal");
    assert_eq!(fatal["error"], "refused; no new policy");
    table.batch.played(0, &Err(failure(OtherFatal, "another")));
    let state = lock(&table.batch.state);
    assert_eq!(state.causes.len(), 1);
    assert_eq!(state.causes[0].text, "refused; no new policy; another");
    assert_eq!(state.stopped_at, Some(table.at(1.0)));
}

/// Slot 1's game is over, and only the collector's check of it takes long.
/// That is no open game, with another one beside it or without.
#[test]
fn a_slow_check_of_a_finished_game_is_no_open_game() {
    for open in [false, true] {
        let table = Table::new("m3-slow-check", 4);
        let [checked, other] = [1, 2].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        timed::game_over(&checked, table.at(20.0));
        table.fail(0, 30.0);
        let _other = if open {
            Some(other)
        } else {
            table.over(other, End::Cancelled, None, 40.0);
            None
        };
        assert_eq!(table.look(59.999), None);
        assert_eq!(table.look(60.0), open.then_some(76));
        if open {
            assert_eq!(table.file("stuck-37.json")["open_slots"], json!([2]));
        } else {
            assert_eq!(table.look(5_000.0), None);
            assert!(!table.has("stuck-37.json"));
        }
    }
}

#[test]
fn a_worker_that_does_not_start_is_fatal() {
    let table = Table::new("m3-worker", 2);
    let error = std::io::Error::other("no thread left");
    // Without a supervised batch on this thread nothing happens.
    worker_not_started(1, &error);
    assert!(table.batch.job(0).is_some());
    let closer = Closer(&table.batch);
    COLLECTING.set(Some(Arc::clone(&table.batch)));
    worker_not_started(1, &error);
    drop(closer);
    assert!(COLLECTING.take().is_none());
    assert!(table.batch.job(0).is_none());
    let fatal = table.file("fatal-37.json");
    assert_eq!(fatal["slot"], Value::Null);
    assert_eq!(fatal["reason"], "other_fatal");
    let text = "could not start collector 1: no thread left";
    assert_eq!(fatal["error"], text);
    // The scheduler says it again at its end. That is no second cause.
    table.batch.stopped(OtherFatal, text);
    table.not_collected(text);
    let state = lock(&table.batch.state);
    assert_eq!(state.causes.len(), 1);
    assert_eq!(state.causes[0].file.as_deref(), Some("fatal-37.json"));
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

// ---- Two threads at the same time --------------------------------------------------

/// Slot 0's game is over, and its publication failed. Its worker is about to
/// write that down when slot 1 reaches its 600 s.
#[test]
fn a_gap_names_a_cause_that_is_not_on_file_yet() {
    let table = Table::new("m3-race-gap", 4);
    let [finished, _still] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    table.over(finished, End::Natural, None, 5.0);
    table.set_clock(590.0);
    let (held, release) = hold_at(&table.supervision, Moment::Write("fatal-37-0.json"));
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let cause = failure(OtherFatal, "the disk is full");
            table.batch.fatal(0, &cause, &[], &[]);
        });
        held.recv_timeout(PATIENCE).unwrap();
        assert!(!table.has("fatal-37-0.json"));
        assert_eq!(table.look(600.0), Some(76));
        drop(release);
    });
    let gap = table.file("gap-37.json");
    for (member, value) in [
        ("stopped_ns", table.ns(590.0)),
        ("open_slots", json!([1])),
        ("faults", json!([])),
    ] {
        assert_eq!(gap[member], value, "{member}");
    }
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["causes"].as_array().unwrap().len(), 1);
    let cause = &gap["causes"][0];
    for (member, value) in [
        ("slot", json!(0)),
        ("reason", json!("other_fatal")),
        ("error", json!("the disk is full")),
        ("failed_attempts", json!(0)),
        ("file", Value::Null),
    ] {
        assert_eq!(cause[member], value, "{member}");
    }
    assert_eq!(cause["attempts"][0]["end"], "natural");
    assert_in_full(cause, &table.file("fatal-37-0.json"));
}

/// Slot 2 failed first, and its worker still writes when slot 1 has had its
/// 30 s. The file of slot 0 is there.
#[test]
fn a_stuck_file_names_causes_with_a_file_and_without_one() {
    let table = Table::new("m3-race-stuck", 4);
    let [refused, _open] = [2, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    let cause = failure(FatalRefusal, "refused");
    table.over(refused, End::EncoderRefusal, Some(cause.clone()), 1.0);
    table.fail(0, 2.0);
    let (held, release) = hold_at(&table.supervision, Moment::Write("fatal-37-2.json"));
    std::thread::scope(|scope| {
        scope.spawn(|| table.batch.fatal(2, &cause, &[], &[]));
        held.recv_timeout(PATIENCE).unwrap();
        assert_eq!(table.look(30.999), None);
        assert_eq!(table.look(31.0), Some(76));
        drop(release);
    });
    let stuck = table.file("stuck-37.json");
    assert_eq!(stuck["stopped_ns"], table.ns(1.0));
    assert_eq!(stuck["open_slots"], json!([1]));
    let causes = stuck["causes"].as_array().unwrap();
    assert_eq!(causes.len(), 2);
    for (cause, (slot, file)) in causes
        .iter()
        .zip([(2, Value::Null), (0, json!("fatal-37-0.json"))])
    {
        assert_eq!(cause["slot"], slot);
        assert_eq!(cause["file"], file);
        assert_in_full(cause, &table.file(&format!("fatal-37-{slot}.json")));
    }
}

/// The worker of slot 0 stands still right after the end of its game. It has
/// told nobody and prepared nothing, but the batch has stopped.
#[test]
fn a_fatal_end_and_the_stop_are_one_step() {
    let table = &Table::new("m3-race-end", 4);
    let [failed, mut other, halted] = [0, 1, 2].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    table.over(halted, End::NonNatural, None, 0.5);
    let (held, release) = hold_at(&table.supervision, Moment::Over(0));
    std::thread::scope(|scope| {
        let cause = failure(RetryExhausted, "three failed attempts");
        scope.spawn(move || table.over(failed, End::NonNatural, Some(cause), 1.0));
        held.recv_timeout(PATIENCE).unwrap();
        // The other workers want a slot, another attempt and a decision.
        assert!(table.batch.job(3).is_none());
        assert!(table.begin(3, 1, 1.0).is_none());
        assert!(table.begin(2, 2, 1.0).is_none());
        assert!(other.ends_here());
        drop(release);
    });
    let state = lock(&table.batch.state);
    assert_eq!(state.stopped_at, Some(table.at(1.0)));
    assert!(state.faults.is_empty());
    assert_eq!(state.causes.len(), 1);
    let attempts = [0, 1, 2, 3].map(|slot| state.slots[slot].attempts.len());
    assert_eq!(attempts, [1, 1, 1, 0]);
}

/// The judge has found a gap and is about to write it down. No worker gets a
/// game any more, and the process ends while they wait for one.
#[test]
fn nothing_starts_once_the_judge_has_found_a_gap() {
    let table = &Table::new("m3-race-start", 4);
    let [halted, _still] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
    table.over(halted, End::NonNatural, None, 5.0);
    let (held, release) = hold_at(&table.supervision, Moment::Write("gap-37.json"));
    std::thread::scope(|scope| {
        let judge = scope.spawn(|| table.look(600.0));
        held.recv_timeout(PATIENCE).unwrap();
        assert!(!table.has("gap-37.json"));
        assert!(table.batch.job(2).is_none());
        let starts = [(0, 2), (3, 1)].map(|(slot, attempt)| {
            scope.spawn(move || table.begin(slot, attempt, 600.0).is_none())
        });
        std::thread::sleep(Duration::from_millis(50));
        assert!(starts.iter().all(|start| !start.is_finished()));
        drop(release);
        assert_eq!(judge.join().unwrap(), Some(75));
        assert!(starts.into_iter().all(|start| start.join().unwrap()));
    });
    assert_eq!(table.file("gap-37.json")["open_slots"], json!([1]));
    let state = lock(&table.batch.state);
    let attempts = [0, 1, 2, 3].map(|slot| state.slots[slot].attempts.len());
    assert_eq!(attempts, [1, 1, 0, 0]);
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
    assert_eq!(last["causes"], json!([]));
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
    let cases: [(&str, Break); 10] = [
        ("a start was not registered", |t, _, _| {
            timed::begin_unseen(&t.observer, 1, &t.episodes[1]);
        }),
        ("a stopped batch was collected", |t, _, _| {
            t.batch.stop_locked(&mut lock(&t.batch.state));
        }),
        ("a cause has no file of its own", |t, _, _| {
            let cause = failure(OtherFatal, "made up");
            t.batch.register(&mut lock(&t.batch.state), Some(1), &cause);
        }),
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

/// A failed batch gets its record too, and every cause has a file of its own.
#[test]
fn a_failed_batch_leaves_its_final_record() {
    let table = Table::new("m3-failed", 4);
    let output = table.output();
    let game = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 1.0);
    lock(&table.batch.state).slots[1].cancelled = true;
    table.over(game, End::Cancelled, None, 2.0);
    // What the collector gives back is slot 0's own text.
    let error = "three failed attempts";
    table.not_collected(error);
    table.batch.settle(Err(error), Some(&output)).unwrap();
    assert_eq!(exit_code(&table.supervision), None);
    let last = table.file("final-37.json");
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["error"], error);
    assert_eq!(last["causes"].as_array().unwrap().len(), 1);
    assert_eq!(last["causes"][0]["file"], "fatal-37-0.json");
    assert_in_full(&last["causes"][0], &table.file("fatal-37-0.json"));
    let slots = last["slots"].as_array().unwrap();
    let outcomes: Vec<_> = slots.iter().map(|slot| slot["outcome"].clone()).collect();
    assert_eq!(
        outcomes,
        ["failed", "cancelled", "not_started", "not_started"]
    );
    assert_eq!(slots[1]["attempts"][0]["end"], "cancelled");
    assert!(!table.has("fatal-37.json"));

    // Outside the slots the collector's stop record is that file, if there is
    // one. A later error than the cap means that there isn't.
    let unwritten = "a cap; collection stop record not written: made up";
    for (cap, error, reason, own) in [
        (true, "a cap", "non_natural_cap", COLLECTION_STOP_FILE_V1),
        (true, unwritten, "other_fatal", "fatal-37.json"),
        (false, "the model", "other_fatal", "fatal-37.json"),
    ] {
        let table = Table::new("m3-failed", 2);
        let output = table.output();
        if cap {
            table.batch.stopped(NonNaturalCap, "a cap");
        }
        table.not_collected(error);
        table.batch.settle(Err(error), Some(&output)).unwrap();
        assert_eq!(exit_code(&table.supervision), None, "{error}");
        let last = table.file("final-37.json");
        assert_eq!(last["causes"].as_array().unwrap().len(), 1, "{error}");
        let cause = &last["causes"][0];
        assert_eq!(cause["slot"], Value::Null, "{error}");
        assert_eq!(cause["error"], error);
        assert_eq!(cause["reason"], reason, "{error}");
        assert_eq!(cause["file"], own, "{error}");
        // The end of the trainer adds no other file.
        table.supervision.finish_v1(Some(error));
        let fatal = table.folder.join("fatal-37.json");
        assert_eq!(fatal.exists(), own == "fatal-37.json", "{error}");
        if fatal.exists() {
            assert_in_full(cause, &read_json(&fatal));
        }
    }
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
        "stuck-4.json",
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
    supervision.claim_v1().unwrap();
    let again = supervision.claim_v1().unwrap_err();
    assert!(again.contains("already belongs to a run"), "{again}");
    supervision.finish_v1(None);
    let progress = read_json(&folder.join("progress.json"));
    assert_eq!(progress["phase"], "ended");
    assert!(refused(&folder).contains("earlier start"));
}

/// A sync can fail after the file has got its name. The folder is used up then,
/// and only the exit code can say so. Without the file nothing has happened.
#[test]
fn a_claim_that_is_there_but_not_synced_is_a_fault() {
    for (point, codes) in [
        (CrashPointV1::AfterFinal, vec![FAULT_EXIT]),
        (CrashPointV1::BeforeFinal, vec![]),
    ] {
        let root = TempTestDir::new_v1("m3-claim");
        let folder = fs::canonicalize(new_folder(&root)).unwrap();
        let ended = Arc::new(Mutex::new(Vec::new()));
        let ends = Arc::clone(&ended);
        let (opened, _, crashed) = with_crash_point_v1(&folder, Some((0, point)), || {
            SupervisionV1::open(&folder, Box::new(move |code| lock(&ends).push(code)))
        });
        assert!(crashed);
        let error = opened.err().unwrap();
        assert!(error.contains("trainer.json not written"), "{error}");
        assert_eq!(folder.join("trainer.json").exists(), !codes.is_empty());
        assert_eq!(*lock(&ended), codes);
    }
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
    assert_eq!(gap["causes"], json!([]));
    assert_eq!(gap["results"], json!([table.digest(0), table.digest(2)]));
    let others = gap["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["slot"], 2);
    assert_eq!(others[0]["end"], "non_natural");
}

/// Slot 3 has failed, and its worker still writes that down when the judge
/// ends the process: slot 1 has reached its 600 s, or it has had its 30 s.
#[test]
fn a_failure_of_a_read_and_its_results_are_in_the_judges_file() {
    for (kind, failed_at, moment) in [("gap", 590.0, 600.0), ("stuck", 1.0, 31.0)] {
        let table = &Table::read("m3-read-both", 4);
        let [_still, failed] = [1, 3].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        table.result(0, End::Natural, None).unwrap();
        table.set_clock(failed_at);
        let (held, release) = hold_at(&table.supervision, Moment::Write("fatal-37-3.json"));
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let cause = failure(OtherFatal, "a failed check");
                table.finish(3, failed, End::Error, Some(&cause))
            });
            held.recv_timeout(PATIENCE).unwrap();
            assert!(table.batch.job(2).is_none(), "{kind}");
            assert_eq!(table.look(moment), Some(76), "{kind}");
            drop(release);
        });
        let file = table.file(&format!("{kind}-37.json"));
        assert_eq!(file["read"], READ, "{kind}");
        assert_eq!(file["open_slots"], json!([1]), "{kind}");
        assert_eq!(file["results"], json!([table.digest(0)]), "{kind}");
        let causes = file["causes"].as_array().unwrap();
        assert_eq!(causes.len(), 1, "{kind}");
        assert_eq!(causes[0]["file"], Value::Null, "{kind}");
        assert_in_full(&causes[0], &table.file("fatal-37-3.json"));
    }
}

/// Nothing starts after a failure, and its file has the result too.
#[test]
fn a_failure_of_a_read_is_on_file_at_once() {
    let table = Table::read("m3-read-fatal", 2);
    let cause = failure(FatalRefusal, "no such row");
    let error = table.result(0, End::EncoderRefusal, Some(&cause));
    assert_eq!(error.unwrap_err(), "no such row");
    assert!(table.begin(1, 1, 3.0).is_none());
    assert!(!table.has("game-37-0.json"));
    let fatal = table.file("fatal-37-0.json");
    for (member, value) in [
        ("read", json!(READ)),
        ("phase", json!("playing")),
        ("reason", json!("fatal_refusal")),
        ("error", json!("no such row")),
        ("failed_attempts", json!(1)),
        ("result", json!({"physical_decisions": 7})),
    ] {
        assert_eq!(fatal[member], value, "{member}");
    }
    assert_eq!(fatal["attempts"][0]["end"], "encoder_refusal");
    // The scheduler puts more before the text. That is no second cause.
    let error = "collector 0, episode 0: no such row";
    table.not_collected(error);
    table.batch.settle(Err(error), None).unwrap();
    assert!(!table.has("fatal-37.json"));
    let last = table.file("final-37.json");
    assert_eq!(last["outcome"], "failed");
    assert_eq!(last["error"], error);
    assert_eq!(last["causes"].as_array().unwrap().len(), 1);
    assert_eq!(last["causes"][0]["file"], "fatal-37-0.json");
    assert_in_full(&last["causes"][0], &fatal);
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
    voids: EncoderRefusalVoidsCommandV1,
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
            voids: both_kinds_v1(),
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
            encoder_refusal_voids: Some(self.voids.clone()),
            output_directory: self.output.clone(),
        };
        let episodes = &self.fixture.episodes;
        self.supervision
            .collect_v1(command, None, episodes, Self::after(), &self.output)
    }

    fn batch(&self) -> Option<Arc<Batch>> {
        lock(&self.supervision.current).batch.clone()
    }

    /// On Windows a read can meet the replacement of the file.
    fn progress(&self) -> Option<Value> {
        let bytes = fs::read(self.folder.join("progress.json")).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn outcomes(&self) -> Vec<Value> {
        let last = read_json(&self.folder.join("final-0.json"));
        let slots = last["slots"].as_array().unwrap();
        slots.iter().map(|slot| slot["outcome"].clone()).collect()
    }

    /// Slot 1 stands still when it gets to `stop` for the fourth time, until
    /// the sender is dropped. Slot 0 waits for that before its first decision.
    /// The receiver hears whether slot 1 has counted an action and not gone
    /// on, and when it was last asked for one.
    fn hold_slot_1(
        &self,
        stop: Moment<'static>,
    ) -> (mpsc::Receiver<(bool, Instant)>, mpsc::Sender<()>) {
        let (reached, held) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let released = Mutex::new(released);
        let together = Barrier::new(2);
        let asked = Mutex::new(Instant::now());
        let [first, times] = [AtomicUsize::new(0), AtomicUsize::new(0)];
        self.supervision.hold_for_test_v1(move |moment| {
            if moment == Moment::Decision(0) && first.fetch_add(1, Ordering::SeqCst) == 0 {
                together.wait();
            }
            if moment == Moment::Decision(1) {
                *lock(&asked) = Instant::now();
            }
            if moment == stop && times.fetch_add(1, Ordering::SeqCst) == 3 {
                together.wait();
                let _ = reached.send((BEFORE_ADVANCE.get(), *lock(&asked)));
                let _ = lock(&released).recv();
            }
        });
        (held, release)
    }

    /// The seeds of slot 0's first attempts.
    fn seeds_of_slot_0(&self, attempts: u32) -> Vec<u64> {
        let first = &self.fixture.episodes[0];
        (0..attempts)
            .map(|earlier| match earlier {
                0 => first.seed,
                _ => derived_retry_seed_v1(&first.id, first.seed, earlier),
            })
            .collect()
    }

    /// Slot 0's first attempts end in a refusal that allows a retry.
    fn refuse_slot_0(&self, attempts: u32) {
        for seed in self.seeds_of_slot_0(attempts) {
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
            games.progress().is_some_and(|p| p["phase"] == "waiting")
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
        let (held, release) = games.hold_slot_1(Moment::Decision(1));
        games.answer("play");
        std::thread::scope(|scope| {
            let collecting = scope.spawn(|| games.collect());
            held.recv_timeout(PATIENCE).unwrap();
            let path = games.folder.join("fatal-0-0.json");
            wait_until("the fatal file", || path.exists());
            let fatal = read_json(&path);
            assert_eq!(fatal["reason"], "retry_exhausted");
            assert_eq!(fatal["failed_attempts"], 3);
            assert_eq!(fatal["encoder_refusals"].as_array().unwrap().len(), 3);
            assert!(!collecting.is_finished());
            assert_eq!(fs::read_dir(&games.output).unwrap().count(), 0);
            wait_until("progress.json shows the cause", || {
                games.progress().is_some_and(|p| {
                    p["stopping"] == true && p["causes"][0]["file"] == "fatal-0-0.json"
                })
            });
            let batch = games.batch().unwrap();
            if !comes_back {
                // Half a minute later slot 1 still stands there.
                games
                    .supervision
                    .set_clock_for_test_v1(Duration::from_secs(30));
                wait_until("the judge", || exit_code(&games.supervision).is_some());
                assert_eq!(exit_code(&games.supervision), Some(76));
                let stuck = read_json(&games.folder.join("stuck-0.json"));
                assert_eq!(stuck["open_slots"], json!([1]));
                assert_eq!(stuck["causes"].as_array().unwrap().len(), 1);
                assert_eq!(stuck["causes"][0]["file"], "fatal-0-0.json");
                assert_in_full(&stuck["causes"][0], &fatal);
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
            assert_eq!(last["causes"].as_array().unwrap().len(), 1);
        }
    }
}

/// What the batch knows when the worker comes back from slot 0's last game is
/// what the collector writes down much later.
#[test]
fn a_fatal_end_is_what_the_collector_says() {
    type Prepare = fn(&Games);
    let cases: [(u64, Prepare, &str); 4] = [
        (
            2_026_122_400,
            |games| games.refuse_slot_0(3),
            "retry_exhausted",
        ),
        (
            2_026_122_410,
            |games| set_force_non_natural_seeds_for_test_v1(games.seeds_of_slot_0(3)),
            "retry_exhausted",
        ),
        (
            2_026_122_420,
            |games| {
                let seed = games.seeds_of_slot_0(1)[0];
                inject_refusal_for_test_v1(seed, 1, ObservationContract);
            },
            "fatal_refusal",
        ),
        (
            2_026_122_430,
            |games| inject_panic_for_test_v1(games.seeds_of_slot_0(1)[0]),
            "other_fatal",
        ),
    ];
    for (seed, prepare, reason) in cases {
        let games = Games::new("m3-fatal-end", seed, 2);
        prepare(&games);
        let known = Arc::new(Mutex::new(Vec::new()));
        let (tell, current) = (Arc::clone(&known), Arc::clone(&games.supervision.current));
        games.supervision.hold_for_test_v1(move |moment| {
            if moment == Moment::Over(0) {
                let batch = lock(&current).batch.clone().unwrap();
                let state = lock(&batch.state);
                *lock(&tell) = state
                    .causes
                    .iter()
                    .map(|cause| {
                        assert!(cause.file.is_none() && state.stopped_at.is_some());
                        json!([cause.slot, cause.reason, cause.text])
                    })
                    .collect();
            }
        });
        games.answer("play");
        let error = games.collect().unwrap_err();
        assert_eq!(exit_code(&games.supervision), None, "{error}");
        let stop = read_json(&games.output.join(COLLECTION_STOP_FILE_V1));
        assert_eq!(stop["reason"], reason, "{error}");
        assert_eq!(stop["error"], error);
        assert_eq!(*lock(&known), [json!([0, reason, error])]);
        let last = read_json(&games.folder.join("final-0.json"));
        assert_eq!(last["causes"].as_array().unwrap().len(), 1, "{error}");
        let own = read_json(&games.folder.join("fatal-0-0.json"));
        assert_in_full(&last["causes"][0], &own);
    }
}

/// No slot failed, but the batch did: for a cap, and for an error before the
/// collector could write its stop record.
#[test]
fn a_cause_outside_the_slots_has_one_file_too() {
    for (cap, seed) in [(true, 2_026_122_440), (false, 2_026_122_450)] {
        let mut games = Games::new("m3-outside-slots", seed, 2);
        let (reason, own) = if cap {
            // One refusal is one too many.
            games.voids.config.max_voided_slots_per_update = 0;
            games.refuse_slot_0(1);
            ("per_update_cap", COLLECTION_STOP_FILE_V1)
        } else {
            inject_failure_after_ledgers_for_test_v1(&games.output);
            ("other_fatal", "fatal-0.json")
        };
        games.answer("play");
        let error = games.collect().unwrap_err();
        assert_eq!(exit_code(&games.supervision), None, "{error}");
        assert_eq!(games.outcomes(), ["completed", "completed"]);
        let last = read_json(&games.folder.join("final-0.json"));
        assert_eq!(last["causes"].as_array().unwrap().len(), 1, "{error}");
        let cause = &last["causes"][0];
        assert_eq!(cause["slot"], Value::Null);
        assert_eq!(cause["reason"], reason);
        assert_eq!(cause["error"], error);
        assert_eq!(cause["file"], own);
        assert_eq!(games.output.join(COLLECTION_STOP_FILE_V1).exists(), cap);
        assert_eq!(games.folder.join("fatal-0.json").exists(), !cap);
        assert!(!games.folder.join("fatal-0-0.json").exists());
    }
}

/// Slot 1 stands still for 600 s: before its fourth decision, or right after
/// that one is counted. Nothing of the batch reaches the trainer.
#[test]
fn a_game_that_stands_still_ends_the_process() {
    for (seed, stop, decisions) in [
        (2_026_122_360, Moment::Decision(1), 3),
        (2_026_122_460, Moment::Counted(1), 4),
    ] {
        let games = Games::new("m3-stands-still", seed, 4);
        let (held, release) = games.hold_slot_1(stop);
        games.answer("play");
        let asked_ns = std::thread::scope(|scope| {
            let collecting = scope.spawn(|| games.collect());
            let (counted, asked) = held.recv_timeout(PATIENCE).unwrap();
            // The count comes before the way to the next decision.
            assert_eq!(counted, stop == Moment::Counted(1));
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
            batch.start.nanos(asked)
        });
        assert_eq!(exit_code(&games.supervision), Some(75));
        let gap = read_json(&games.folder.join("gap-0.json"));
        assert_eq!(gap["causes"], json!([]));
        let deciding = &gap["deciding"];
        assert_eq!(deciding["slot"], 1);
        assert_eq!(deciding["end"], Value::Null);
        assert_ne!(deciding["last_action"], "no_submission");
        // A decision that is counted has renewed the clock.
        let ns = |value: &Value| value.as_u64().unwrap();
        let last_progress = ns(&deciding["last_progress_ns"]);
        assert_eq!(last_progress >= asked_ns, stop == Moment::Counted(1));
        assert_eq!(deciding["physical_decisions"], decisions);
        let expiry = &deciding["first_expiry"];
        assert_eq!(expiry["physical_decisions"], decisions);
        let limit = Duration::from_secs(600).as_nanos() as u64;
        assert_eq!(ns(&expiry["deadline_ns"]), last_progress + limit);
        assert!(!games.folder.join("final-0.json").exists());
    }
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

/// The trainer learns only if somebody could see it just before. A write that
/// failed earlier is no reason to stop.
#[test]
fn the_last_write_of_progress_json_decides() {
    for (case, seed) in [
        ("healed", 2_026_122_470),
        ("broken", 2_026_122_480),
        ("gone", 2_026_122_490),
    ] {
        let mut games = Games::new("m3-heartbeat", seed, 2);
        if case == "gone" {
            // Its thread has ended, and nobody hears the question.
            games.supervision.heartbeat = Some(Heartbeat {
                asks: Some(mpsc::channel().0),
                thread: None,
            });
        } else {
            // The file has another name while it is written. Between two
            // writes that name is free.
            let next = games.folder.join(".progress.json.next");
            wait_until("the free name", || fs::create_dir(&next).is_ok());
            let heartbeat = games.supervision.heartbeat.as_ref().unwrap();
            assert!(heartbeat.beat().is_err());
            if case == "healed" {
                fs::remove_dir(&next).unwrap();
            }
        }
        games.answer("play");
        let result = games.collect();
        // The batch itself is complete each time.
        assert_eq!(games.outcomes(), ["completed", "completed"]);
        assert!(games.output.join("collection.json").exists());
        let last = read_json(&games.folder.join("final-0.json"));
        let faults = last["faults"].as_array().unwrap();
        if case == "healed" {
            assert_eq!(result, Ok(true));
            assert!(faults.is_empty(), "{faults:?}");
            assert_eq!(exit_code(&games.supervision), None);
            let folder = games.folder.clone();
            games.supervision.finish_v1(None);
            let progress = read_json(&folder.join("progress.json"));
            assert!(progress["earlier_write_failures"].as_u64().unwrap() > 0);
        } else {
            assert_eq!(faults.len(), 1, "{case}: {faults:?}");
            let fault = faults[0].as_str().unwrap();
            assert!(fault.starts_with("progress.json: "), "{case}: {fault}");
            let error = result.unwrap_err();
            assert!(error.contains(fault), "{case}: {error}");
            assert_eq!(exit_code(&games.supervision), Some(77), "{case}");
        }
    }
}
