//! Games and times are made up first, so that the judge can be asked about any
//! moment. The last tests play real games of a made-up model with checked-in
//! lists or nothing but lands.

use super::super::cube_m3_dev_panel_v1::checkpoint;
use super::super::encoder_refusal_voids_v1::{
    inject_failure_after_ledgers_for_test_v1, inject_panic_for_test_v1,
    tests::{both_kinds_v1, fixture_v1, halt_at_v1, void_at_v1, FixtureV1},
    CollectionStopReasonV1::{
        FatalRefusal, NonNaturalCap, OtherFatal, PerUpdateCap, RetryAffectedUnionCap,
        RetryExhausted, RunCap,
    },
    EncoderRefusalVoidsCommandV1, RECORDED_FOR_TEST_V1,
};
use super::super::m3_progress_v1::{
    tests::{halt, refusal},
    timed,
};
use super::super::phase1_parallel_collection::ordered_parallel_jobs_v1;
use super::super::tests::deck_format_tests;
use super::super::{
    inject_refusal_for_test_v1, set_force_non_natural_seeds_for_test_v1, CollectionSamplerV1,
    ExpandedDeckListV1, TrainingMathV1,
};
use super::test_waits::{lock_within, wait_until, Gate, Meeting, Release, HOLD, PATIENCE};
use super::*;
use crate::card_def::card_id_by_name;
use crate::durable_publication_v1::crash_points_for_test_v1::{with_crash_point_v1, CrashPointV1};
use crate::flat_policy_v2::FlatDecisionErrorV2::{
    ObservationContract, UnsupportedVisibleObservation,
};
use crate::rl_session::pauper_london_v1::counted_step_v1::BEFORE_ADVANCE;
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::test_temp_dir_v1::TempTestDir;
use std::sync::atomic::AtomicUsize;
use std::sync::TryLockError;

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

/// Holds every thread that gets to `wanted` until `Release` is dropped. No
/// start has a reason to wait meanwhile.
fn hold_at(supervision: &SupervisionV1, wanted: Moment<'static>) -> (mpsc::Receiver<()>, Release) {
    let (gate, held, release) = Gate::new(HOLD);
    supervision.hold_for_test_v1(move |moment| {
        assert!(!matches!(moment, Moment::Waits(_)), "{moment:?}");
        if moment == wanted {
            gate.wait(());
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

/// `cause` shows everything that `own`, the file of this cause alone, shows
/// apart from the head of a file and the rows of the two ledgers.
fn assert_in_full(cause: &Value, own: &Value) {
    let mut shown = cause.as_object().unwrap().clone();
    assert!(shown.remove("file").is_some());
    let mut own = own.as_object().unwrap().clone();
    own.retain(|member, _| {
        let head = [
            "schema",
            "run_id",
            "start",
            "origin_unix_ms",
            "watchdog",
            "seconds",
            "iteration",
            "update",
            "after",
            "read",
            "phase",
        ];
        let rows = ["non_natural", "encoder_refusals"];
        !head.contains(&&**member) && !rows.contains(&&**member)
    });
    assert_eq!(shown, own);
}

/// What a final record says about each slot.
fn outcomes(last: &Value) -> Vec<Value> {
    let slots = last["slots"].as_array().unwrap();
    slots.iter().map(|slot| slot["outcome"].clone()).collect()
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
        self.batch.start.test.set_clock(self.at(seconds));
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
        mut game: ActiveAttempt,
        end: End,
        failure: Option<SlotFailureV1>,
    ) -> Result<(), String> {
        self.accept(&game, 7, 1.0);
        game.classify(end, None, failure);
        self.batch.keep_result(game, &Self::seven())
    }

    fn result(&self, slot: usize, end: End, failure: Option<SlotFailureV1>) -> Result<(), String> {
        let game = self.begin(slot, 1, 0.0).unwrap();
        self.finish(game, end, failure)
    }

    /// The result of every game that `finish` ends.
    fn seven() -> Value {
        json!({"physical_decisions": 7})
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

    /// A running game comes to its next decision after the stop.
    fn cancel(&self, mut game: ActiveAttempt, seconds: f64) {
        assert!(game.ends_here());
        self.over(game, End::Cancelled, None, seconds);
    }

    /// The game that `slot` finished with `decisions` decisions is on disk.
    fn publish(&self, slot: usize, decisions: u64) -> String {
        let sha256 = format!("{slot:064}");
        lock(&self.batch.state).slots[slot].decisions = Some(decisions);
        self.batch.published(slot, &sha256);
        sha256
    }

    /// One look of the judge, and the exit code if it ended the process.
    fn look(&self, seconds: f64) -> Option<i32> {
        self.set_clock(seconds);
        let ended = self.batch.look_and_decide(&mut lock(&self.batch.state));
        let code = exit_code(&self.supervision);
        assert_eq!(code.is_some(), ended);
        assert_eq!(self.has("final-37.json"), ended);
        code
    }

    /// The judge finds a gap at `seconds` and stops the batch. It ends the
    /// process 30 s later, because a game is still open.
    fn look_from_the_gap_on(&self, seconds: f64) -> Option<i32> {
        assert_eq!(self.look(seconds), None);
        assert!(self.has("gap-37.json"));
        assert_eq!(self.look(seconds + 29.999), None);
        self.look(seconds + 30.0)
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
        let (halts, refusals) = ([halt_at_v1(slot)], [void_at_v1(slot)]);
        assert!(self.batch.fatal(slot, &cause, &halts, &refusals));
    }

    /// The same, but the name of one file is taken.
    fn fail_with(&self, blocked: &str, seconds: f64) {
        fs::create_dir(self.folder.join(blocked)).unwrap();
        self.fail(0, seconds);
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
            let sha256 = self.publish(slot, slot as u64 + 1);
            pins.push(json!({"path": format!("episode-{slot:04}.json"), "sha256": sha256}));
        }
        let collection = json!({"trajectories": pins});
        write_json(&output.join("collection.json"), &collection);
        (output, collection)
    }
}

// ---- The watchdog ----------------------------------------------------------------

/// Slot 0 starts 0.2 s after slot 1, and neither game moves again. Both hang,
/// but only one decides, also if the other one expires while the judge waits.
#[test]
fn the_earliest_deadline_decides_whenever_the_judge_looks() {
    for (moment, both_expired) in [(600.1, false), (600.3, true)] {
        let table = Table::new("m3-deciding", 2);
        let _later = table.begin(0, 1, 0.2).unwrap();
        let _first = table.begin(1, 1, 0.0).unwrap();
        assert_eq!(table.look(599.999), None);
        assert!(!table.has("gap-37.json"));
        assert_eq!(table.look_from_the_gap_on(moment), Some(75));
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

        let last = table.file("final-37.json");
        let bytes = fs::read(table.folder.join("gap-37.json")).unwrap();
        let sha256 = hex(&Sha256::digest(&bytes));
        for (member, value) in [
            ("schema", json!("mtg-kernel-m3-final/v1")),
            ("outcome", json!("gap")),
            ("error", Value::Null),
            ("look_ns", table.ns(moment + 30.0)),
            ("stopped_ns", table.ns(moment)),
            ("gap", json!({"slot": 1, "attempt": 1, "sha256": sha256})),
            ("causes", json!([])),
            ("faults", json!([])),
        ] {
            assert_eq!(last[member], value, "{member}");
        }
        assert_eq!(outcomes(&last), ["open", "open"]);
        let game = &last["slots"][1]["attempts"][0];
        assert_eq!(game["idle_ms"], ((moment + 30.0) * 1e3).round() as u64);
        assert!(!last["slots"][0]["attempts"][0]["first_expiry"].is_null());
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
    assert_eq!(table.look_from_the_gap_on(605.0), Some(75));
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
    table.publish(2, 0);
    table.over(refused, End::EncoderRefusal, None, 599.0);
    assert_eq!(table.look(600.0), None);
    assert!(table.begin(0, 2, 600.0).is_none());
    assert_eq!(table.look(630.0), Some(75));
    let last = table.file("final-37.json");
    let expected = ["cancelled", "open", "completed", "not_started"];
    assert_eq!(outcomes(&last), expected);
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
                timed::game_over(&game, true, t.at(699.999));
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
                timed::game_over(&game, true, t.at(700.0));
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
        table.look(moment);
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
    assert_eq!(table.look_from_the_gap_on(603.0), Some(75));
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
        assert_eq!(table.look_from_the_gap_on(600.0), Some(75));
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
    assert_eq!(table.look_from_the_gap_on(600.0), Some(77));
    let last = table.file("final-37.json");
    let gap = json!({"slot": 0, "attempt": 1, "sha256": null});
    assert_eq!(last["gap"], gap);
    let faults = last["faults"].as_array().unwrap();
    assert_eq!(faults.len(), 1);
    let fault = faults[0].as_str().unwrap();
    assert!(fault.starts_with("gap-37.json not written"), "{fault}");
}

/// Slot 1 had its 600 s and comes back while the judge waits. Whatever it
/// brings counts, as soon as it is on file.
#[test]
fn the_expired_game_can_still_bring_an_outcome() {
    type Bring = fn(&Table, ActiveAttempt);
    type Keep = fn(&Table);
    let cases: [(&str, Bring, Keep, &str, i32); 4] = [
        (
            "a game",
            |t, game| t.over(game, End::Natural, None, 610.0),
            |t| drop(t.publish(1, 0)),
            "completed",
            75,
        ),
        (
            "nothing",
            |t, game| t.cancel(game, 610.0),
            |_| {},
            "cancelled",
            75,
        ),
        (
            "a refusal that allowed a retry",
            |t, game| t.over(game, End::EncoderRefusal, None, 610.0),
            |t| assert!(t.begin(1, 2, 611.0).is_none()),
            "cancelled",
            75,
        ),
        (
            "a fatal refusal",
            |t, game| {
                let cause = failure(FatalRefusal, "refused");
                t.over(game, End::EncoderRefusal, Some(cause), 610.0);
            },
            |t| {
                let cause = failure(FatalRefusal, "refused");
                assert!(t.batch.fatal(1, &cause, &[], &[]));
            },
            "failed",
            76,
        ),
    ];
    for (case, bring, keep, outcome, code) in cases {
        for in_time in [true, false] {
            let table = Table::new("m3-comes-back", 2);
            let job = table.batch.job(1).unwrap();
            let still = table.begin(1, 1, 0.0).unwrap();
            assert_eq!(table.look(600.0), None, "{case}");
            assert_eq!(table.file("gap-37.json")["open_slots"], json!([1]));
            bring(&table, still);
            assert_eq!(table.look(620.0), None, "{case}");
            keep(&table);
            // The worker hasn't said yet that this is all.
            assert_eq!(table.look(629.999), None, "{case}");
            let (code, outcome) = if in_time {
                drop(job);
                (code, outcome)
            } else {
                (77, "pending")
            };
            assert_eq!(table.look(629.9995), in_time.then_some(code), "{case}");
            if !in_time {
                assert_eq!(table.look(630.0), Some(code), "{case}");
            }
            let last = table.file("final-37.json");
            assert_eq!(outcomes(&last), ["not_started", outcome], "{case}");
            let causes = last["causes"].as_array().unwrap();
            assert_eq!(causes.len(), usize::from(case == "a fatal refusal"));
            let faults = last["faults"].as_array().unwrap();
            assert_eq!(faults.is_empty(), in_time, "{case}: {faults:?}");
        }
    }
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
        ("not recorded", 0, |t| t.batch.begin(0, |_| None)),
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
        let last = table.file("final-37.json");
        assert_eq!(last["outcome"], "stuck", "{case}");
        assert_eq!(last["faults"].as_array().unwrap().len(), 1, "{case}");
        assert_eq!(last["causes"], json!([]), "{case}");
        let expected = ["cancelled", "open", "cancelled", "not_started"];
        assert_eq!(outcomes(&last), expected, "{case}");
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
    // A second slot that fails at the same time keeps a file of its own. One
    // that the stop has only cancelled gets none.
    table.fail(2, 31.0);
    assert_eq!(table.file("fatal-37-2.json")["attempts"], json!([]));
    let another = failure(OtherFatal, CANCELLED);
    assert!(!table.batch.fatal(3, &another, &[], &[]));
    assert!(!table.has("fatal-37-3.json"));

    // The stop was at 30 s. Slot 1 has 30 s to come back.
    assert_eq!(table.look(59.999), None);
    assert_eq!(table.look(60.0), Some(76));
    drop(stuck);
    let last = table.file("final-37.json");
    for (member, value) in [
        ("schema", json!("mtg-kernel-m3-final/v1")),
        ("update", json!(37)),
        ("outcome", json!("stuck")),
        ("error", Value::Null),
        ("look_ns", table.ns(60.0)),
        ("stopped_ns", table.ns(30.0)),
        ("gap", Value::Null),
        ("faults", json!([])),
    ] {
        assert_eq!(last[member], value, "{member}");
    }
    assert_eq!(outcomes(&last), ["failed", "open", "failed", "cancelled"]);
    let causes = last["causes"].as_array().unwrap();
    assert_eq!(causes.len(), 2);
    for (cause, own) in causes.iter().zip(["fatal-37-0.json", "fatal-37-2.json"]) {
        assert_eq!(cause["file"], own);
        assert_in_full(cause, &table.file(own));
    }
    assert!(!table.has("gap-37.json"));

    let table = Table::new("m3-fatal", 2);
    let back = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 30.0);
    table.cancel(back, 59.0);
    assert_eq!(table.look(100.0), None);
}

/// Slot 1 doesn't come back within 30 s. A cause that has no file by then is
/// in the final record all the same, but the evidence isn't complete.
#[test]
fn a_stuck_game_ends_the_process() {
    for (on_file, code) in [(true, 76), (false, 77)] {
        let table = Table::new("m3-stuck", 2);
        let [failed, _stuck] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        let cause = failure(FatalRefusal, "refused");
        table.over(failed, End::EncoderRefusal, Some(cause.clone()), 1.0);
        let file = on_file.then(|| {
            assert!(table.batch.fatal(0, &cause, &[], &[]));
            "fatal-37-0.json"
        });
        assert_eq!(table.look(30.999), None);
        assert_eq!(table.look(31.0), Some(code));
        let last = table.file("final-37.json");
        assert_eq!(last["outcome"], "stuck");
        assert_eq!(outcomes(&last), ["failed", "open"]);
        let faults: &[&str] = if on_file {
            &[]
        } else {
            &["a cause has no file of its own"]
        };
        assert_eq!(last["faults"], json!(faults));
        let cause = &last["causes"][0];
        for (member, value) in [
            ("slot", json!(0)),
            ("pair_index", json!(0)),
            ("episode_id", json!("game-0")),
            ("scheduled_seed", json!(1_000)),
            ("learner_seat", json!(0)),
            ("reason", json!("fatal_refusal")),
            ("error", json!("refused")),
            ("failed_attempts", json!(1)),
            ("file", json!(file)),
        ] {
            assert_eq!(cause[member], value, "{member}");
        }
        assert_eq!(cause["attempts"][0]["end"], "encoder_refusal");
        assert_eq!(cause["attempts"][0]["ended_ns"], table.ns(1.0));
    }

    for (blocked, faults) in [("fatal-37-0.json", 1), ("final-37.json", 0)] {
        let table = Table::new("m3-stuck", 2);
        let _stuck = table.begin(1, 1, 0.0).unwrap();
        table.fail_with(blocked, 1.0);
        assert_eq!(table.faults().len(), faults, "{blocked}");
        table.set_clock(31.0);
        assert!(table.batch.look_and_decide(&mut lock(&table.batch.state)));
        assert_eq!(exit_code(&table.supervision), Some(77), "{blocked}");
    }
}

/// Slot 1 reaches its 600 s while the batch stops for slot 0. The judge waits
/// 30 s from the stop, not from the gap.
#[test]
fn a_gap_after_a_fatal_outcome_names_it() {
    let table = Table::new("m3-both", 2);
    let _still = table.begin(1, 1, 0.0).unwrap();
    table.fail(0, 590.0);
    assert_eq!(table.look(600.0), None);
    let gap = table.file("gap-37.json");
    assert_eq!(table.look(619.999), None);
    assert_eq!(table.look(620.0), Some(76));
    assert_eq!(gap["deciding"]["slot"], 1);
    let last = table.file("final-37.json");
    assert_eq!(last["outcome"], "gap");
    assert_eq!(outcomes(&last), ["failed", "open"]);
    for record in [gap, last] {
        assert_eq!(record["stopped_ns"], table.ns(590.0));
        assert_eq!(record["causes"].as_array().unwrap().len(), 1);
        assert_eq!(record["causes"][0]["file"], "fatal-37-0.json");
        assert_in_full(&record["causes"][0], &table.file("fatal-37-0.json"));
    }
}

/// Slot 0 came back too late. Before the judge's last look the collector has
/// stopped for a cap, or it has failed itself.
#[test]
fn a_late_gap_does_not_hide_a_cause_outside_the_slots() {
    for (cap, reason, file) in [
        (true, "non_natural_cap", COLLECTION_STOP_FILE_V1),
        (false, "other_fatal", "fatal-37.json"),
    ] {
        let table = Table::new("m3-outside", 2);
        let game = table.begin(0, 1, 0.0).unwrap();
        table.over(game, End::Natural, None, 650.0);
        table.publish(0, 0);
        if cap {
            table.batch.stopped(NonNaturalCap, "made up");
        }
        table.batch.not_collected("made up");
        assert_eq!(table.look(651.0), Some(76), "{reason}");
        let gap = table.file("gap-37.json");
        assert_eq!(gap["deciding"]["slot"], 0);
        assert_eq!(gap["open_slots"], json!([]));
        let last = table.file("final-37.json");
        for record in [gap, last] {
            assert_eq!(record["causes"].as_array().unwrap().len(), 1);
            let cause = &record["causes"][0];
            assert_eq!(cause["slot"], Value::Null);
            assert_eq!(cause["reason"], reason);
            assert_eq!(cause["error"], "made up");
            assert_eq!(cause["attempts"], json!([]));
            assert_eq!(cause["file"], file);
        }
    }
}

/// After a gap a cap is no cause, because the launcher counts it itself. What
/// only follows from the stop is none either: a cancelled game and the missing
/// one. Any other error outside the slots is a cause.
#[test]
fn after_a_gap_an_error_outside_the_slots_is_a_cause() {
    let own = "fatal-37.json";
    let caps = [PerUpdateCap, RetryAffectedUnionCap, RunCap, NonNaturalCap];
    let mut cases: Vec<_> = caps.map(|cap| (Some(cap), "made up", None)).into();
    cases.extend([
        (None, "missing episode 1", None),
        // Slot 0 has its game.
        (None, "missing episode 0", Some(own)),
        (None, "the ledger", Some(own)),
        (Some(OtherFatal), "made up", Some(COLLECTION_STOP_FILE_V1)),
        (Some(RunCap), "made up; not written", Some(own)),
    ]);
    for (stopped, error, file) in cases {
        let case = format!("{stopped:?}, {error}");
        let table = Table::new("m3-void", 2);
        let [late, other] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        table.step(&other, 1, 100.0);
        table.over(late, End::Natural, None, 650.0);
        table.publish(0, 0);
        assert_eq!(table.look(651.0), None);
        table.cancel(other, 652.0);
        let cancelled = failure(OtherFatal, CANCELLED);
        table.batch.played(1, &Err(cancelled.clone()));
        assert!(!table.batch.fatal(1, &cancelled, &[], &[]));
        if let Some(reason) = stopped {
            table.batch.stopped(reason, "made up");
        }
        table.batch.not_collected(error);
        let code = if file.is_some() { 76 } else { 75 };
        assert_eq!(table.look(653.0), Some(code), "{case}");
        let last = table.file("final-37.json");
        assert_eq!(outcomes(&last), ["completed", "cancelled"], "{case}");
        let causes = last["causes"].as_array().unwrap();
        assert_eq!(causes.len(), usize::from(file.is_some()), "{case}");
        for cause in causes {
            assert_eq!(cause["slot"], Value::Null, "{case}");
            assert_eq!(cause["reason"], "other_fatal", "{case}");
            assert_eq!(cause["error"], error, "{case}");
            assert_eq!(cause["file"], json!(file), "{case}");
        }
        assert_eq!(table.has(own), file == Some(own), "{case}");
    }
}

/// One worker has played slot 0 and panics outside the slots, while slot 1
/// stands still in the other one. The scheduler joins neither meanwhile, so the
/// worker has to say it itself, before the gap or after it. A read is the same.
#[test]
fn a_worker_that_panics_outside_the_slots_is_a_cause_at_once() {
    let [own, gap] = ["fatal-37.json", "gap-37.json"];
    let text = "collector thread panicked";
    for (read, before) in [(false, true), (false, false), (true, true), (true, false)] {
        let case = &format!("read: {read}, before the gap: {before}");
        let table = &Table::of("m3-outside-worker", 2, read);
        let batch = &table.batch;
        let (idle, is_idle, panics) = Gate::new(HOLD);
        let (still, stands_still, goes_on) = Gate::new(HOLD);
        let play = |_: &mut (), slot: usize| {
            let _job = batch.job(slot).unwrap();
            let game = table.begin(slot, 1, 0.0).unwrap();
            if slot == 0 {
                timed::over(game, End::Natural, None, table.at(1.0));
                table.publish(0, 0);
            } else {
                still.wait(());
                timed::over(game, End::Cancelled, None, table.at(640.0));
            }
            Ok(())
        };
        let on_idle = || {
            idle.wait(());
            panic!("made up");
        };
        let played = std::thread::scope(|scope| {
            let playing = scope.spawn(|| {
                batch.judged(|| ordered_parallel_jobs_v1(vec![(); 2], 2, play, on_idle).map(drop))
            });
            // Both gates open at the end, also after a failed check.
            let mut panics = Some(panics);
            is_idle.recv_timeout(PATIENCE).expect(case);
            stands_still.recv_timeout(PATIENCE).expect(case);
            let steps = if before {
                [(590.0, own), (600.0, gap)]
            } else {
                [(600.0, gap), (610.0, own)]
            };
            for (seconds, file) in steps {
                assert!(!table.has(file), "{case}");
                table.set_clock(seconds);
                if file == own {
                    drop(panics.take());
                }
                wait_until(case, || table.has(file));
            }
            table.set_clock(630.0);
            wait_until(case, || exit_code(&table.supervision).is_some());
            drop(goes_on);
            playing.join().unwrap()
        });
        assert_eq!(played.unwrap_err(), text, "{case}");
        assert_eq!(exit_code(&table.supervision), Some(76), "{case}");
        assert_eq!(fatal_files(&table.folder), [own], "{case}");
        let last = table.file("final-37.json");
        assert_eq!(last["outcome"], "gap", "{case}");
        assert_eq!(outcomes(&last), ["completed", "open"], "{case}");
        assert_eq!(last["faults"], json!([]), "{case}");
        let causes = &last["causes"];
        assert_eq!(causes.as_array().unwrap().len(), 1, "{case}");
        assert_eq!(causes[0]["slot"], Value::Null, "{case}");
        assert_eq!(causes[0]["reason"], "other_fatal", "{case}");
        assert_eq!(causes[0]["error"], text, "{case}");
        assert_eq!(causes[0]["file"], own, "{case}");
        assert_in_full(&causes[0], &table.file(own));
        let known = if before { causes.clone() } else { json!([]) };
        assert_eq!(table.file(gap)["causes"], known, "{case}");
    }
}

/// Every game is over after a gap, and the collector still works. It can find
/// an error yet, so the judge waits for it, but not longer than 30 s. The error
/// here comes after that and is in no record. So this end is a fault: 75 would
/// say that nothing had failed.
#[test]
fn after_a_gap_the_judge_waits_for_the_collector() {
    let table = Table::new("m3-late-collector", 1);
    let result = table.batch.judged(|| {
        let game = table.begin(0, 1, 0.0).unwrap();
        table.set_clock(600.0);
        wait_until("the gap", || table.has("gap-37.json"));
        table.cancel(game, 601.0);
        assert_eq!(table.look(629.9), None);
        table.set_clock(630.0);
        wait_until("the judge", || exit_code(&table.supervision).is_some());
        Err::<(), _>("missing episode 0".to_owned())
    });
    assert!(result.is_err());
    assert_eq!(exit_code(&table.supervision), Some(77));
    let last = table.file("final-37.json");
    assert_eq!(outcomes(&last), ["cancelled"]);
    assert_eq!(last["causes"], json!([]));
    let fault = "the collector had not finished 30 s after the stop";
    assert_eq!(last["faults"], json!([fault]));
}

/// The collector panics after its games. That is a crash of the trainer without
/// a file, but after a gap the judge ends the process and has to name it.
#[test]
fn a_panic_of_the_collector_after_a_gap_is_a_cause() {
    for gap in [false, true] {
        let table = Table::new("m3-collector-panics", 1);
        let collect = || -> Result<(), String> {
            let game = table.begin(0, 1, 0.0).unwrap();
            if gap {
                table.set_clock(600.0);
                wait_until("the gap", || table.has("gap-37.json"));
                table.cancel(game, 601.0);
            } else {
                table.over(game, End::Natural, None, 5.0);
            }
            panic!("made up");
        };
        let judged = std::panic::AssertUnwindSafe(|| table.batch.judged(collect));
        assert!(std::panic::catch_unwind(judged).is_err());
        assert_eq!(exit_code(&table.supervision), gap.then_some(76));
        let files = fatal_files(&table.folder);
        if gap {
            let causes = &table.file("final-37.json")["causes"];
            assert_eq!(causes.as_array().unwrap().len(), 1);
            assert_eq!(causes[0]["slot"], Value::Null);
            assert_eq!(causes[0]["reason"], "other_fatal");
            assert_eq!(causes[0]["file"], "fatal-37.json");
            assert_eq!(files, ["fatal-37.json"]);
        } else {
            assert!(files.is_empty());
        }
    }
}

/// Only a report that says exactly the same again is no other cause. Each one
/// has a file of its own, and the first one dates the stop.
#[test]
fn a_slot_can_have_more_than_one_cause() {
    let table = Table::new("m3-causes", 2);
    let game = table.begin(0, 1, 0.0).unwrap();
    let refused = failure(FatalRefusal, "refused");
    table.over(game, End::EncoderRefusal, Some(refused.clone()), 1.0);
    table.set_clock(2.0);
    table.batch.played(0, &Err(refused.clone()));
    let more = failure(OtherFatal, "refused; no new policy");
    assert!(table.batch.fatal(0, &more, &[], &[]));
    assert!(table.batch.fatal(0, &refused, &[], &[]));
    for (name, cause) in [("fatal-37-0.json", &refused), ("fatal-37-0.2.json", &more)] {
        let fatal = table.file(name);
        assert_eq!(fatal["reason"], json!(cause.reason));
        assert_eq!(fatal["error"], cause.text);
    }
    assert!(!table.has("fatal-37-0.3.json"));
    let state = lock(&table.batch.state);
    assert_eq!(state.causes.len(), 2);
    assert!(!state.has_cause_without_file());
    assert_eq!(state.stopped_at, Some(table.at(1.0)));
}

/// Slot 1's game is over, and only the collector's check of it takes long. That
/// is no open game. With another one beside it the process ends, and then the
/// outcome of the check is missing.
#[test]
fn a_slow_check_of_a_finished_game_is_no_open_game() {
    for open in [false, true] {
        let table = Table::new("m3-slow-check", 4);
        let [checked, other] = [1, 2].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        timed::game_over(&checked, true, table.at(20.0));
        table.fail(0, 30.0);
        let _other = if open {
            Some(other)
        } else {
            table.cancel(other, 40.0);
            None
        };
        assert_eq!(table.look(59.999), None);
        assert_eq!(table.look(60.0), open.then_some(77));
        if open {
            let last = table.file("final-37.json");
            let expected = ["failed", "pending", "open", "not_started"];
            assert_eq!(outcomes(&last), expected);
            let fault = "slot 1: its worker had not finished with it 30 s after the stop";
            assert_eq!(last["faults"], json!([fault]));
        } else {
            assert_eq!(table.look(5_000.0), None);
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
    assert!(!lock(&table.batch.state).slots[1].busy);
    assert!(table.batch.job(0).is_none());
}

// ---- Two threads at the same time --------------------------------------------------

/// A thread of the scheduler has panicked outside the slots or could not start.
/// It is about to write its file when another one fails as well. The same panic
/// is the same cause, and only the first thread writes it down. A different one
/// gets the next file. Neither is a fault, so the process ends with 76.
#[test]
fn every_cause_outside_the_slots_has_one_writer() {
    type Fails = fn(&Arc<Batch>);
    let panics: Fails = |batch| {
        let _worker = Worker(Some(Arc::clone(batch)));
        panic!("made up");
    };
    let does_not_start: Fails = |batch| {
        COLLECTING.set(Some(Arc::clone(batch)));
        worker_not_started(1, &std::io::Error::other("no thread left"));
        drop(COLLECTING.take());
    };
    let [own, next] = ["fatal-37.json", "fatal-37.2.json"];
    let panicked = "collector thread panicked";
    let not_started = "could not start collector 1: no thread left";
    for (first, second, files) in [
        (panics, panics, vec![(own, panicked)]),
        (
            panics,
            does_not_start,
            vec![(own, panicked), (next, not_started)],
        ),
        (
            does_not_start,
            panics,
            vec![(own, not_started), (next, panicked)],
        ),
    ] {
        let table = &Table::new("m3-one-writer", 2);
        let _still = table.begin(0, 1, 0.0).unwrap();
        table.set_clock(590.0);
        let (held, release) = hold_at(&table.supervision, Moment::Write(own));
        std::thread::scope(|scope| {
            let writes = scope.spawn(move || first(&table.batch));
            held.recv_timeout(PATIENCE).unwrap();
            let comes = scope.spawn(move || second(&table.batch));
            // It ends, or it wants to write the same file.
            let mut writers = 1;
            wait_until("the second thread", || {
                writers += held.try_iter().count();
                writers > 1 || comes.is_finished()
            });
            assert_eq!(writers, 1, "{files:?}");
            assert!(!table.has(own), "{files:?}");
            drop(release);
            // A panic of a thread is the case itself.
            let _ = (writes.join(), comes.join());
        });
        assert_eq!(table.look(600.0), None, "{files:?}");
        assert_eq!(table.look(620.0), Some(76), "{files:?}");
        let last = table.file("final-37.json");
        assert_eq!(last["faults"], json!([]), "{files:?}");
        let causes = last["causes"].as_array().unwrap();
        assert_eq!(causes.len(), files.len(), "{files:?}");
        for (cause, (file, text)) in causes.iter().zip(&files) {
            assert_eq!(cause["slot"], Value::Null, "{files:?}");
            assert_eq!(cause["error"], *text, "{files:?}");
            assert_eq!(cause["file"], *file, "{files:?}");
            assert_in_full(cause, &table.file(file));
        }
        assert_eq!(fatal_files(&table.folder).len(), files.len(), "{files:?}");
    }
}

/// Slot 0's game is over, and its publication failed. Its worker is about to
/// write that down when slot 1 reaches its 600 s. The judge names the cause at
/// once and waits for the file.
#[test]
fn a_gap_names_a_cause_that_is_not_on_file_yet() {
    for (in_time, code) in [(true, 76), (false, 77)] {
        let table = Table::new("m3-race-gap", 4);
        let [finished, _still] = [0, 1].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        table.over(finished, End::Natural, None, 5.0);
        table.set_clock(590.0);
        let (held, release) = hold_at(&table.supervision, Moment::Write("fatal-37-0.json"));
        std::thread::scope(|scope| {
            let writing = scope.spawn(|| {
                let cause = failure(OtherFatal, "the disk is full");
                assert!(table.batch.fatal(0, &cause, &[], &[]));
            });
            held.recv_timeout(PATIENCE).unwrap();
            assert!(!table.has("fatal-37-0.json"));
            assert_eq!(table.look(600.0), None);
            assert_eq!(table.look(619.999), None);
            if in_time {
                drop(release);
                writing.join().unwrap();
                assert_eq!(table.look(620.0), Some(code));
            } else {
                assert_eq!(table.look(620.0), Some(code));
                drop(release);
            }
        });
        let own = table.file("fatal-37-0.json");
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
        assert_in_full(cause, &own);
        let last = table.file("final-37.json");
        assert_eq!(last["faults"].as_array().unwrap().is_empty(), in_time);
        let file = in_time.then_some("fatal-37-0.json");
        assert_eq!(last["causes"][0]["file"], json!(file));
        assert_in_full(&last["causes"][0], &own);
    }
}

/// Slot 2 failed first, and its worker still writes when slot 1 has had its
/// 30 s. The file of slot 0 is there. Both are in the final record in full.
#[test]
fn a_cause_without_a_file_is_in_the_final_record() {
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
        assert_eq!(table.look(31.0), Some(77));
        drop(release);
    });
    let last = table.file("final-37.json");
    assert_eq!(last["stopped_ns"], table.ns(1.0));
    assert_eq!(outcomes(&last), ["failed", "open", "failed", "not_started"]);
    assert_eq!(last["faults"], json!(["a cause has no file of its own"]));
    let causes = last["causes"].as_array().unwrap();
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
/// game any more.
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
        // A slot and a start need this lock, and the judge has it.
        let taken = matches!(table.batch.state.try_lock(), Err(TryLockError::WouldBlock));
        assert!(taken);
        let job = scope.spawn(|| table.batch.job(2).is_none());
        let starts = [(0, 2), (3, 1)].map(|(slot, attempt)| {
            scope.spawn(move || table.begin(slot, attempt, 600.0).is_none())
        });
        drop(release);
        assert_eq!(judge.join().unwrap(), None);
        assert!(job.join().unwrap());
        assert!(starts.into_iter().all(|start| start.join().unwrap()));
    });
    assert_eq!(table.look(630.0), Some(75));
    assert_eq!(table.file("gap-37.json")["open_slots"], json!([1]));
    let state = lock(&table.batch.state);
    let attempts = [0, 1, 2, 3].map(|slot| state.slots[slot].attempts.len());
    assert_eq!(attempts, [1, 1, 0, 0]);
}

/// Slot 0's halt is over, and its worker hasn't told the batch yet. It can be
/// fatal, so no other game starts until then. A stop ends that wait at once.
#[test]
fn a_start_waits_until_a_failed_game_is_classified() {
    for case in ["a retry follows", "it is fatal", "the batch stops"] {
        let table = &Table::new("m3-race-halt", 4);
        let mut halted = table.begin(0, 1, 0.0).unwrap();
        let fatal = case == "it is fatal";
        halted.failure = fatal.then(|| failure(RetryExhausted, "three failed attempts"));
        let (gate, held, release) = Gate::new(HOLD);
        let (tell, waits) = mpsc::channel();
        table
            .supervision
            .hold_for_test_v1(move |moment| match moment {
                Moment::Returned(0) => gate.wait(()),
                Moment::Waits(3) => {
                    let _ = tell.send(());
                }
                _ => {}
            });
        let (answer, started) = mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(move || m3_progress_v1::finish::<()>(Some(halted), &Err(halt())));
            held.recv_timeout(PATIENCE).unwrap();
            scope.spawn(move || answer.send(table.begin(3, 1, 1.0).is_some()));
            waits.recv_timeout(PATIENCE).expect(case);
            // It has only waited so far.
            assert_eq!(started.try_recv(), Err(mpsc::TryRecvError::Empty), "{case}");
            // A failure below lets slot 0's worker go too, so that the scope can
            // end.
            let _release = if case == "the batch stops" {
                table.fail(1, 2.0);
                Some(release)
            } else {
                drop(release);
                None
            };
            let starts = case == "a retry follows";
            assert_eq!(started.recv_timeout(PATIENCE), Ok(starts), "{case}");
        });
        assert!(table.faults().is_empty(), "{case}");
    }
    // A natural end that is only checked holds up nobody.
    let table = Table::new("m3-race-halt", 4);
    let natural = table.begin(0, 1, 0.0).unwrap();
    timed::game_over(&natural, true, table.at(1.0));
    table
        .supervision
        .hold_for_test_v1(|moment| assert_ne!(moment, Moment::Waits(3)));
    assert!(table.begin(3, 1, 2.0).is_some());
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
    assert_eq!(last["gap"], Value::Null);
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
        ("slot 1: its game has no result on file", |t, _, _| {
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
    table.cancel(game, 2.0);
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
    let expected = ["failed", "cancelled", "not_started", "not_started"];
    assert_eq!(outcomes(&last), expected);
    assert_eq!(last["slots"][1]["attempts"][0]["end"], "cancelled");
    assert!(!table.has("fatal-37.json"));

    // Outside the slots the collector's stop record is that file, if there is
    // one. A later error than the cap means that there isn't. Both are causes
    // then, and the cap keeps its reason.
    type Causes<'a> = &'a [(&'a str, &'a str, &'a str)];
    let cap = "non_natural_cap";
    let unwritten = "a cap; collection stop record not written: made up";
    let cases: [(&str, Causes); 3] = [
        ("a cap", &[(cap, "a cap", COLLECTION_STOP_FILE_V1)]),
        (
            unwritten,
            &[
                (cap, "a cap", "fatal-37.json"),
                ("other_fatal", unwritten, "fatal-37.2.json"),
            ],
        ),
        (
            "the model",
            &[("other_fatal", "the model", "fatal-37.json")],
        ),
    ];
    for (error, expected) in cases {
        let table = Table::new("m3-failed", 2);
        let output = table.output();
        if error != "the model" {
            table.batch.stopped(NonNaturalCap, "a cap");
        }
        table.not_collected(error);
        table.batch.settle(Err(error), Some(&output)).unwrap();
        assert_eq!(exit_code(&table.supervision), None, "{error}");
        let last = table.file("final-37.json");
        let causes = last["causes"].as_array().unwrap();
        assert_eq!(causes.len(), expected.len(), "{error}");
        // The end of the trainer adds no other file.
        let code = table.supervision.exit_watch_for_test_v1();
        table.supervision.finish_v1(Some(error));
        assert_eq!(code(), None, "{error}");
        let mut files = 0;
        for (cause, (reason, text, own)) in causes.iter().zip(expected) {
            assert_eq!(cause["slot"], Value::Null, "{error}");
            assert_eq!(cause["reason"], *reason, "{error}");
            assert_eq!(cause["error"], *text, "{error}");
            assert_eq!(cause["file"], *own, "{error}");
            if own.starts_with("fatal") {
                assert_in_full(cause, &read_json(&table.folder.join(own)));
                files += 1;
            }
        }
        assert_eq!(fatal_files(&table.folder).len(), files, "{error}");
    }
}

fn fatal_files(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("fatal"))
        .collect()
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
        "gap-4.json",
        "fatal-4-0.json",
        "final-4.json",
    ] {
        fs::write(folder.join(used), b"{}").unwrap();
        assert!(refused(&folder).contains("earlier start"), "{used}");
        fs::remove_file(folder.join(used)).unwrap();
    }
    // Only a read has a file of this name (`cube_m3_panel_v1`).
    fs::write(folder.join("game-4-0.json"), b"{}").unwrap();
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
    let (supervision, folder) = started("clean");
    supervision.finish_v1(None);
    assert!(fatal_files(&folder).is_empty());

    let (supervision, folder) = started("early");
    let code = supervision.exit_watch_for_test_v1();
    supervision.finish_v1(Some("the config"));
    assert_eq!(code(), None);
    assert_eq!(fatal_files(&folder), ["fatal-start.json"]);
    let fatal = read_json(&folder.join("fatal-start.json"));
    assert_eq!(fatal["error"], "the config");
    assert_eq!(fatal["update"], Value::Null);
    assert_eq!(fatal["phase"], "starting");

    let (supervision, folder) = started("learning");
    supervision.prepare_v1(4, 254);
    let code = supervision.exit_watch_for_test_v1();
    supervision.finish_v1(Some("the update"));
    assert_eq!(code(), None);
    assert_eq!(fatal_files(&folder), ["fatal-254.json"]);

    // Dropped without a word, for example by a refused option.
    let (supervision, folder) = started("dropped");
    let code = supervision.exit_watch_for_test_v1();
    drop(supervision);
    assert_eq!(code(), None);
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
    let code = supervision.exit_watch_for_test_v1();
    fs::create_dir(folder.join("fatal-start.json")).unwrap();
    supervision.finish_v1(Some("the config"));
    assert_eq!(code(), Some(77));

    // A plain file already has the name. Where a test refuses a file, a
    // directory has it, so in tests this has a code of its own.
    let (supervision, folder) = started("taken");
    let code = supervision.exit_watch_for_test_v1();
    fs::write(folder.join("fatal-start.json"), "").unwrap();
    supervision.finish_v1(Some("the config"));
    assert_eq!(code(), Some(UNREFUSED_EXIT));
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
    assert_eq!(table.look_from_the_gap_on(2_600.0), Some(75));
    let [gap, last] = ["gap", "final"].map(|kind| table.file(&format!("{kind}-37.json")));
    for file in [&gap, &last] {
        assert_eq!(file["read"], READ);
        assert!(file.get("iteration").is_none() && file.get("after").is_none());
    }
    for game in [&gap["deciding"], &last["slots"][0]["attempts"][0]] {
        for shown in [game, &game["first_expiry"]] {
            assert_eq!(shown["physical_decisions"], 1);
            assert_eq!(shown["driver_decisions"], 4);
        }
        assert_eq!(game["first_expiry"]["deadline_ns"], table.ns(2_600.0));
    }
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

/// Slot 1 stands still. What is on file by then is in the gap file already.
#[test]
fn a_gap_file_lists_the_results_of_a_read() {
    let table = Table::read("m3-read-gap", 4);
    let _still = table.begin(1, 1, 0.0).unwrap();
    for (slot, end) in [(2, End::NonNatural), (0, End::Natural)] {
        table.result(slot, end, None).unwrap();
    }
    assert_eq!(table.look_from_the_gap_on(600.0), Some(75));
    let last = table.file("final-37.json");
    let expected = ["completed", "open", "halted", "not_started"];
    assert_eq!(outcomes(&last), expected);
    let gap = table.file("gap-37.json");
    assert_eq!(gap["deciding"]["slot"], 1);
    assert_eq!(gap["causes"], json!([]));
    assert_eq!(gap["results"], json!([table.digest(0), table.digest(2)]));
    let others = gap["others"].as_array().unwrap();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0]["slot"], 2);
    assert_eq!(others[0]["end"], "non_natural");
}

/// Slot 3 has failed, and its worker still writes that down when slot 1 has its
/// 600 s, or 30 s after the stop. Every file of the judge has the cause with
/// the whole result, also if the file of the worker comes too late.
#[test]
fn a_failure_of_a_read_is_named_with_its_result() {
    for (failed_at, gap_at, in_time) in [
        (590.0, Some(600.0), true),
        (590.0, Some(600.0), false),
        (1.0, None, false),
    ] {
        let table = &Table::read("m3-read-both", 4);
        let [_still, failed] = [1, 3].map(|slot| table.begin(slot, 1, 0.0).unwrap());
        table.result(0, End::Natural, None).unwrap();
        table.set_clock(failed_at);
        let (held, release) = hold_at(&table.supervision, Moment::Write("fatal-37-3.json"));
        std::thread::scope(|scope| {
            let writing = scope.spawn(move || {
                let cause = failure(OtherFatal, "a failed check");
                table.finish(failed, End::Error, Some(cause))
            });
            held.recv_timeout(PATIENCE).unwrap();
            assert!(table.batch.job(2).is_none());
            if let Some(seconds) = gap_at {
                assert_eq!(table.look(seconds), None);
            }
            assert_eq!(table.look(failed_at + 29.999), None);
            if in_time {
                drop(release);
                assert_eq!(writing.join().unwrap().unwrap_err(), "a failed check");
                assert_eq!(table.look(failed_at + 30.0), Some(76));
            } else {
                assert_eq!(table.look(failed_at + 30.0), Some(77));
                drop(release);
            }
        });
        let own = table.file("fatal-37-3.json");
        assert_eq!(own["result"], Table::seven());
        let last = table.file("final-37.json");
        let expected = ["completed", "open", "not_started", "failed"];
        assert_eq!(outcomes(&last), expected);
        assert_eq!(last["slots"][0]["game_sha256"], table.digest(0)["sha256"]);
        let gap = gap_at.map(|_| table.file("gap-37.json"));
        if let Some(gap) = &gap {
            assert_eq!(gap["open_slots"], json!([1]));
            assert_eq!(gap["results"], json!([table.digest(0)]));
        }
        for (record, file) in [
            (Some(last), in_time.then_some("fatal-37-3.json")),
            (gap, None),
        ] {
            let Some(record) = record else { continue };
            assert_eq!(record["read"], READ);
            let causes = record["causes"].as_array().unwrap();
            assert_eq!(causes.len(), 1);
            assert_eq!(causes[0]["file"], json!(file));
            assert_eq!(causes[0]["result"], Table::seven());
            assert_in_full(&causes[0], &own);
        }
    }
}

/// Nothing starts after a failure, and its file has the result too.
#[test]
fn a_failure_of_a_read_is_on_file_at_once() {
    let table = Table::read("m3-read-fatal", 2);
    let cause = failure(FatalRefusal, "no such row");
    let error = table.result(0, End::EncoderRefusal, Some(cause));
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
        ("result", Table::seven()),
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
    table.finish(game, End::Natural, None).unwrap();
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
    math: TrainingMathV1,
    fixture: FixtureV1,
}

impl Games {
    /// Seeds are process-wide, so each test has its own.
    fn new(label: &str, first_seed: u64, games: u64) -> Self {
        Self::with(fixture_v1(label, first_seed, games), "start")
    }

    /// Games of a FlatV9 learner. The decks are nothing but lands, so they are
    /// short.
    fn flat_v9(label: &str, first_seed: u64, games: u64) -> Self {
        let mut fixture = fixture_v1(label, first_seed, games);
        fixture.source = checkpoint(&fixture.root.join("flat-v9"), false).0;
        let lands = ["Forest", "Island"].map(|name| ExpandedDeckListV1 {
            label: name.into(),
            mainboard: vec![card_id_by_name(name).unwrap(); 40],
            sideboard: vec![],
        });
        for episode in &mut fixture.episodes {
            episode.registered = lands.clone();
            episode.selected = lands.clone();
            episode.deck_format = Some(Limited40V1);
            episode.cube_flat_action_contract = true;
            episode.flat_v9 = true;
        }
        let mut games = Self::with(fixture, "start");
        games.math = TrainingMathV1::PortableV1;
        games
    }

    /// A start of its own in the folder `name`.
    fn with(fixture: FixtureV1, name: &str) -> Self {
        let root = fixture.root.join(name);
        fs::create_dir(&root).unwrap();
        let folder = new_folder(&root);
        let supervision = open(&folder);
        supervision.prepare_v1(0, 0);
        let output = root.join("collect");
        Self {
            supervision,
            folder,
            output,
            voids: both_kinds_v1(),
            math: TrainingMathV1::PlatformLibm,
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
            training_math: self.math,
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

    fn last(&self) -> Value {
        read_json(&self.folder.join("final-0.json"))
    }

    fn outcomes(&self) -> Vec<Value> {
        outcomes(&self.last())
    }

    fn look(&self, now: Instant) -> Option<i32> {
        self.supervision.look_for_test_v1(now)
    }

    /// Slot 1 stands still when it gets to `stop` for the fourth time, until
    /// `Release` is dropped. Slot 0 waits for that before its first decision.
    /// The receiver hears whether slot 1 has counted an action and not gone
    /// on, and when it was last asked for one.
    fn hold_slot_1(&self, stop: Moment<'static>) -> (mpsc::Receiver<(bool, Instant)>, Release) {
        let (gate, held, release) = Gate::new(HOLD);
        let together = Meeting::new(HOLD);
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
                let seen = (BEFORE_ADVANCE.get(), *lock(&asked));
                gate.wait(seen);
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
    // This test compares the judge's times with real ones. Nothing stops this
    // batch, so the judge's 30 s never begin.
    *lock(&games.supervision.start.test.now) = None;
    std::thread::scope(|scope| {
        let collecting = scope.spawn(|| games.collect());
        wait_until("the trainer asks", || {
            games
                .batch()
                .is_some_and(|batch| lock(&batch.state).asked_at.is_some())
        });
        wait_until("progress.json says so", || {
            let progress = games.progress().unwrap_or_default();
            assert!(progress.get("finished_slots").is_none());
            progress["phase"] == "waiting"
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
    assert_eq!(outcomes(&last), ["completed", "completed"]);
    for (slot, record) in last["slots"].as_array().unwrap().iter().enumerate() {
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
            wait_until("slot 0 is done", || {
                games.supervision.is_done_for_test_v1(0)
            });
            let batch = games.batch().unwrap();
            if !comes_back {
                // Half a minute later slot 1 still stands there.
                games
                    .supervision
                    .set_clock_for_test_v1(Duration::from_secs(30));
                wait_until("the judge", || exit_code(&games.supervision).is_some());
                assert_eq!(exit_code(&games.supervision), Some(76));
                let last = games.last();
                assert_eq!(last["outcome"], "stuck");
                assert_eq!(last["causes"].as_array().unwrap().len(), 1);
                assert_eq!(last["causes"][0]["file"], "fatal-0-0.json");
                assert_in_full(&last["causes"][0], &fatal);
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
        let slot_1 = if comes_back { "cancelled" } else { "open" };
        let expected = ["failed", slot_1, "not_started", "not_started"];
        assert_eq!(games.outcomes(), expected);
        if comes_back {
            assert_eq!(exit_code(&games.supervision), None);
            let last = games.last();
            assert_eq!(last["outcome"], "failed");
            assert_eq!(last["slots"][1]["attempts"][0]["end"], "cancelled");
            assert_eq!(last["causes"].as_array().unwrap().len(), 1);
        }
    }
}

/// Slot `failed` ends badly, and its worker is held as soon as `held_at` says
/// so. The other worker asks for slot `next` only after that, and it has to wait
/// for what follows. Returns what the slot failed with.
fn no_game_starts_after(
    games: &Games,
    [failed, next]: [usize; 2],
    held_at: impl Fn(Moment<'_>) -> bool + Send + Sync + 'static,
) -> String {
    let (gate, held, release) = Gate::new(HOLD);
    let first = [(); 2].map(|()| AtomicBool::new(false));
    let over = AtomicBool::new(false);
    let (tell, waits) = mpsc::channel();
    games.supervision.hold_for_test_v1(move |moment| {
        if held_at(moment) {
            over.store(true, Ordering::SeqCst);
            gate.wait(());
        }
        match moment {
            // Both first games have started before one can fail.
            Moment::Decision(slot @ (0 | 1)) => {
                first[slot].store(true, Ordering::SeqCst);
                let other = &first[1 - slot];
                wait_until("both first games", || other.load(Ordering::SeqCst));
            }
            // Before that, this slot could start rightly.
            Moment::Start(slot) if slot == next => {
                wait_until("the failed game is over", || over.load(Ordering::SeqCst));
            }
            Moment::Waits(slot) if slot == next => {
                let _ = tell.send(true);
            }
            Moment::Decision(slot) if slot == next => {
                let _ = tell.send(false);
            }
            _ => {}
        }
    });
    games.answer("play");
    std::thread::scope(|scope| {
        let collecting = scope.spawn(|| games.collect());
        held.recv_timeout(PATIENCE).unwrap();
        assert!(waits.recv_timeout(PATIENCE).unwrap(), "slot {next} plays");
        let batch = games.batch().unwrap();
        let state = lock(&batch.state);
        let game = state.slots[failed].attempts.last().unwrap();
        assert!(game.sample(Instant::now()).unclassified());
        assert!(state.stopped_at.is_none() && state.causes.is_empty());
        assert!(state.slots[next].attempts.is_empty());
        drop(state);
        drop(release);
        assert!(collecting.join().unwrap().is_err());
    });
    assert_eq!(exit_code(&games.supervision), None);
    let last = games.last();
    assert_eq!(last["slots"][next]["attempts"], json!([]));
    let causes = last["causes"].as_array().unwrap();
    assert_eq!(causes.len(), 1);
    assert_eq!(causes[0]["slot"], failed);
    causes[0]["error"].as_str().unwrap().into()
}

/// Slot 0's third refusal is there, so that game is over. Its worker is held as
/// soon as it has made `recorded` records.
fn no_game_starts_after_a_refusal(label: &str, first_seed: u64, recorded: usize) {
    let games = Games::new(label, first_seed, 4);
    games.refuse_slot_0(3);
    let current = Arc::clone(&games.supervision.current);
    no_game_starts_after(&games, [0, 2], move |moment| {
        if moment != Moment::GameOver(0) || RECORDED_FOR_TEST_V1.get() != recorded {
            return false;
        }
        let batch = lock(&current).batch.clone().unwrap();
        let state = lock_within(&batch.state, HOLD);
        state.is_some_and(|state| state.slots[0].attempts.len() == 3)
    });
    let expected = ["failed", "completed", "cancelled", "not_started"];
    assert_eq!(games.outcomes(), expected);
}

/// The third refusal has no record yet. That takes time, because the collector
/// reads the whole menu for it.
#[test]
fn no_game_starts_while_a_refusal_is_recorded() {
    no_game_starts_after_a_refusal("m3-record", 2_026_122_510, 2);
}

/// The collector still has the rows of the refused game.
#[test]
fn no_game_starts_while_the_rows_of_a_failed_one_are_dropped() {
    no_game_starts_after_a_refusal("m3-cleanup", 2_026_122_500, 3);
}

/// Slot 2 alone isn't scheduled for a FlatV9 learner, and nobody sees that
/// before its game is set up. Its worker is held right after that error, with
/// nothing told to the batch.
#[test]
fn no_game_starts_after_one_that_cannot_be_set_up() {
    let mut games = Games::flat_v9("m3-setup", 2_026_122_520, 4);
    games.fixture.episodes[2].flat_v9 = false;
    let error = no_game_starts_after(&games, [2, 3], |moment| moment == Moment::Back(2));
    assert!(error.starts_with("flat_v9 episodes require"), "{error}");
    let expected = ["completed", "completed", "failed", "cancelled"];
    assert_eq!(games.outcomes(), expected);
}

/// The check of slot 0's finished game panics. Its worker is held when the rows
/// are dropped next, so the game has to be marked before that.
#[test]
fn no_game_starts_after_a_panic_in_the_check() {
    let games = Games::flat_v9("m3-check", 2_026_122_530, 4);
    let error = no_game_starts_after(&games, [0, 2], |moment| {
        assert!(moment != Moment::Check(0), "a made-up panic");
        moment == Moment::Rows(0)
    });
    assert!(error.contains("a made-up panic"), "{error}");
    let expected = ["failed", "completed", "cancelled", "not_started"];
    assert_eq!(games.outcomes(), expected);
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
        let gave_up = Arc::new(AtomicBool::new(false));
        let (tell, current) = (Arc::clone(&known), Arc::clone(&games.supervision.current));
        let note = Arc::clone(&gave_up);
        games.supervision.hold_for_test_v1(move |moment| {
            if moment == Moment::Over(0) {
                let batch = lock(&current).batch.clone().unwrap();
                let Some(state) = lock_within(&batch.state, HOLD) else {
                    note.store(true, Ordering::SeqCst);
                    return;
                };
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
        // Every look counts, also if a later one has seen what is expected.
        assert!(!gave_up.load(Ordering::SeqCst), "a look has given up");
        assert_eq!(exit_code(&games.supervision), None, "{error}");
        let stop = read_json(&games.output.join(COLLECTION_STOP_FILE_V1));
        assert_eq!(stop["reason"], reason, "{error}");
        assert_eq!(stop["error"], error);
        assert_eq!(*lock(&known), [json!([0, reason, error])]);
        let last = read_json(&games.folder.join("final-0.json"));
        assert_eq!(last["causes"].as_array().unwrap().len(), 1, "{error}");
        let own = read_json(&games.folder.join("fatal-0-0.json"));
        assert_in_full(&last["causes"][0], &own);
        // Every failed attempt says why, as typed as the two ledgers.
        let attempts = last["slots"][0]["attempts"].as_array().unwrap();
        let failed = if reason == "retry_exhausted" { 3 } else { 1 };
        assert_eq!(attempts.len(), failed, "{error}");
        attempts.iter().for_each(assert_typed);
        let typed = |member: &str| -> Vec<Value> {
            let failures = attempts.iter().map(|attempt| &attempt["failure"][member]);
            failures.filter(|f| !f.is_null()).cloned().collect()
        };
        let rows = |member: &str| own[member].as_array().unwrap().clone();
        let refusals: Vec<_> = rows("encoder_refusals")
            .iter()
            .map(|row| row["refusal"].clone())
            .collect();
        assert_eq!(typed("refusal"), refusals);
        let [halts, terminals] = [rows("non_natural"), typed("terminal")];
        assert_eq!(halts.len(), terminals.len());
        for (halt, terminal) in halts.iter().zip(terminals) {
            for member in ["terminal_classification", "terminal_reason"] {
                assert_eq!(halt[member], terminal[member], "{member}");
            }
            assert_eq!(halt["step"], terminal["policy_step_count"]);
        }
    }
}

/// An attempt that failed says why, and any other one says nothing.
fn assert_typed(attempt: &Value) {
    let member = match attempt["end"].as_str() {
        Some("non_natural") => "terminal",
        Some("encoder_refusal") => "refusal",
        Some("error" | "panicked") => "error",
        _ => return assert_eq!(attempt["failure"], Value::Null, "{attempt}"),
    };
    let failure = attempt["failure"].as_object().unwrap();
    assert_eq!(failure.len(), 1, "{attempt}");
    assert!(!failure[member].is_null(), "{attempt}");
}

/// No slot failed, but the batch did: for a cap, with a stop record or without,
/// and for an error before the collector could write one.
#[test]
fn a_cause_outside_the_slots_has_one_file_too() {
    for (case, seed, expected) in [
        (
            "a cap",
            2_026_122_440,
            &[("per_update_cap", COLLECTION_STOP_FILE_V1)][..],
        ),
        (
            "a cap without its stop record",
            2_026_122_445,
            &[
                ("per_update_cap", "fatal-0.json"),
                ("other_fatal", "fatal-0.2.json"),
            ],
        ),
        (
            "an error",
            2_026_122_450,
            &[("other_fatal", "fatal-0.json")],
        ),
    ] {
        let mut games = Games::new("m3-outside-slots", seed, 2);
        let stop_record = games.output.join(COLLECTION_STOP_FILE_V1);
        if case == "an error" {
            inject_failure_after_ledgers_for_test_v1(&games.output);
        } else {
            // One refusal is one too many.
            games.voids.config.max_voided_slots_per_update = 0;
            games.refuse_slot_0(1);
        }
        if case == "a cap without its stop record" {
            let taken = stop_record.clone();
            games.supervision.pause_for_test_v1(move |_| {
                let _ = fs::create_dir(&taken);
            });
        }
        games.answer("play");
        let error = games.collect().unwrap_err();
        assert_eq!(exit_code(&games.supervision), None, "{error}");
        assert_eq!(games.outcomes(), ["completed", "completed"]);
        let last = games.last();
        let causes = last["causes"].as_array().unwrap();
        assert_eq!(causes.len(), expected.len(), "{error}");
        for (cause, (reason, own)) in causes.iter().zip(expected) {
            assert_eq!(cause["slot"], Value::Null, "{case}");
            assert_eq!(cause["reason"], *reason, "{case}");
            assert_eq!(cause["file"], *own, "{case}");
            assert!(error.starts_with(cause["error"].as_str().unwrap()));
        }
        assert_eq!(causes.last().unwrap()["error"], error);
        assert_eq!(stop_record.is_file(), case == "a cap");
        let files = fatal_files(&games.folder).len();
        assert_eq!(files, expected.len() - usize::from(case == "a cap"));
    }
}

/// Slot 1 stands still for 600 s: before its fourth decision, or right after
/// that one is counted. The process ends 30 s later, or as soon as slot 1 comes
/// back and the collector is through. In the last case that one finds an error
/// after its ledgers. Nothing of the batch reaches the trainer.
#[test]
fn a_game_that_stands_still_ends_the_process() {
    for (seed, stop, decisions, comes_back, code) in [
        (2_026_122_360, Moment::Decision(1), 3, false, 75),
        (2_026_122_460, Moment::Counted(1), 4, false, 75),
        (2_026_122_465, Moment::Decision(1), 3, true, 75),
        (2_026_122_900, Moment::Decision(1), 3, true, 76),
    ] {
        let games = Games::new("m3-stands-still", seed, 4);
        if code == 76 {
            inject_failure_after_ledgers_for_test_v1(&games.output);
        }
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
            let judge = &games.supervision;
            judge.set_clock_for_test_v1(Duration::from_secs(600));
            wait_until("the gap", || games.folder.join("gap-0.json").exists());
            // The others end at their next decision. The judge waits for slot 1.
            wait_until("the others are done", || {
                let state = lock(&batch.state);
                let mut others = [0, 2, 3].map(|slot| &state.slots[slot]).into_iter();
                others.all(|slot| !slot.busy)
            });
            assert_eq!(exit_code(judge), None);
            let release = if comes_back {
                drop(release);
                None
            } else {
                judge.set_clock_for_test_v1(Duration::from_secs(630));
                Some(release)
            };
            wait_until("the judge", || exit_code(judge).is_some());
            drop(release);
            let error = collecting.join().unwrap().unwrap_err();
            assert!(error.contains(&format!("code {code}")), "{error}");
            batch.start.nanos(asked)
        });
        assert_eq!(exit_code(&games.supervision), Some(code));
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
        let last = games.last();
        assert_eq!(last["outcome"], "gap");
        let causes = last["causes"].as_array().unwrap();
        assert_eq!(causes.len(), usize::from(code == 76));
        for cause in causes {
            assert_eq!(cause["slot"], Value::Null);
            assert_eq!(cause["reason"], "other_fatal");
            assert_eq!(cause["file"], "fatal-0.json");
        }
        assert_eq!(last["faults"], json!([]));
        let slot_1 = if comes_back { "cancelled" } else { "open" };
        assert_eq!(games.outcomes()[1], slot_1);
    }
}

// ---- Every moment of a worker --------------------------------------------------------------

/// What slot 0 comes to while slot 1 stands still.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Comes {
    Game,
    /// A finished game whose name is taken on disk.
    BlockedGame,
    /// The first of three possible attempts.
    Refusal,
    Halt,
    /// The third one.
    LastRefusal,
    LastHalt,
    /// A refusal without a retry.
    FatalRefusal,
    /// Before its first decision.
    Panic,
}

impl Comes {
    const FILE: Moment<'static> = Moment::Write("fatal-0-0.json");

    fn prepare(self, games: &mut Games) {
        // An injection stays for the whole process, so each one has its seed.
        let first = &mut games.fixture.episodes[0];
        first.seed += 10 * self as u64;
        first.max_physical_decisions = 100_000;
        let seed = first.seed;
        match self {
            Self::Game | Self::BlockedGame => {}
            Self::Refusal => games.refuse_slot_0(1),
            Self::LastRefusal => games.refuse_slot_0(3),
            // Three decisions are too few for any game.
            Self::Halt | Self::LastHalt => first.max_physical_decisions = 3,
            Self::FatalRefusal => inject_refusal_for_test_v1(seed, 1, ObservationContract),
            Self::Panic => inject_panic_for_test_v1(seed),
        }
    }

    /// Whether the slot has failed for good then.
    fn is_fatal(self) -> bool {
        !matches!(self, Self::Game | Self::Refusal | Self::Halt)
    }

    /// Where its worker gets to with it, in this order.
    fn moments(self) -> Vec<Moment<'static>> {
        use Moment::*;
        let all = [
            Start(0),
            Decision(0),
            Counted(0),
            GameOver(0),
            Returned(0),
            Over(0),
            Played(0),
            Ledgers(0),
            Publication(0),
            Self::FILE,
        ];
        match self {
            Self::Game => all[..9].to_vec(),
            // The worker wants to start the next attempt.
            Self::Refusal | Self::Halt => [&all[3..6], &all[..1]].concat(),
            Self::Panic => all[4..].to_vec(),
            _ => all[3..].to_vec(),
        }
    }

    /// How many attempts have started when the worker gets to `moment`.
    fn started(self, moment: Moment<'_>) -> usize {
        match (self, moment) {
            (Self::Game, Moment::Start(_)) => 0,
            (Self::LastRefusal | Self::LastHalt, _) => 3,
            _ => 1,
        }
    }

    /// Whether the batch has the cause at that moment.
    fn is_known(self, moment: Moment<'_>) -> bool {
        let told = !matches!(moment, Moment::GameOver(_) | Moment::Returned(_));
        self.is_fatal() && told && (self != Self::BlockedGame || moment == Self::FILE)
    }
}

/// Slot 1 stands still for good. Its 600 s are over while slot 0's worker stands
/// at `moment` with whatever slot 0 `comes` to. The judge writes the gap down at
/// once and waits, but not longer than 30 s from the stop. `goes_on`: the worker
/// does so in time.
fn stands_at(games: &Games, comes: Comes, moment: Moment<'static>, goes_on: bool) {
    let case = format!("{comes:?} at {moment:?}, goes on: {goes_on}");
    let (first_start, at_first_start, go) = Gate::new(HOLD);
    let (slot_1, stands_still, release_1) = Gate::new(HOLD);
    let (slot_0, stands, release_0) = Gate::new(HOLD);
    let current = Arc::clone(&games.supervision.current);
    let decisions = AtomicUsize::new(0);
    let [asked, stood] = [AtomicBool::new(false), AtomicBool::new(false)];
    let is_there = move || {
        let batch = lock(&current).batch.clone().unwrap();
        // A worker that has the lock itself never gets it here. The test
        // misses this moment then.
        let Some(state) = lock_within(&batch.state, HOLD) else {
            return false;
        };
        let attempts = &state.slots[0].attempts;
        attempts.len() == comes.started(moment)
            && match moment {
                // In the middle of the game.
                Moment::Decision(_) | Moment::Counted(_) => {
                    attempts[0].sample(Instant::now()).physical_decisions == 2
                }
                _ => true,
            }
    };
    games.supervision.hold_for_test_v1(move |now| {
        if now == Moment::Decision(1) && decisions.fetch_add(1, Ordering::SeqCst) == 3 {
            slot_1.wait(());
        }
        if now == Moment::Start(0) && !asked.swap(true, Ordering::SeqCst) {
            first_start.wait(());
        }
        if now == moment && !stood.load(Ordering::SeqCst) && is_there() {
            stood.store(true, Ordering::SeqCst);
            slot_0.wait(());
        }
    });
    games.answer("play");
    let gap = games.folder.join("gap-0.json");
    let (known, open) = (
        comes.is_known(moment),
        matches!(moment, Moment::Decision(_) | Moment::Counted(_)),
    );
    let code = std::thread::scope(|scope| {
        let collecting = scope.spawn(|| games.collect());
        at_first_start.recv_timeout(PATIENCE).expect(&case);
        stands_still.recv_timeout(PATIENCE).expect(&case);
        if comes == Comes::BlockedGame {
            fs::create_dir(games.output.join("episode-0000.json")).unwrap();
        }
        // Slot 1 has moved before, and slot 0 only moves from here on.
        let zero = Instant::now();
        let at = |seconds| zero + Duration::from_secs_f64(seconds);
        assert_eq!(games.look(at(590.0)), None, "{case}");
        drop(go);
        stands.recv_timeout(PATIENCE).expect(&case);
        assert!(!gap.exists(), "{case}");
        assert_eq!(games.look(at(600.0)), None, "{case}");
        assert!(gap.exists(), "{case}");
        assert_eq!(games.look(at(619.9)), None, "{case}");
        let release_0 = if goes_on {
            drop(release_0);
            wait_until(&case, || games.supervision.is_done_for_test_v1(0));
            None
        } else {
            Some(release_0)
        };
        let code = games.look(at(630.0));
        drop((release_0, release_1));
        assert!(collecting.join().unwrap().is_err(), "{case}");
        code
    });

    let outcome = match comes {
        _ if !goes_on => ["pending", "open"][usize::from(open)],
        _ if open || moment == Moment::Start(0) => "cancelled",
        Comes::Game => "completed",
        Comes::Refusal | Comes::Halt => "cancelled",
        _ => "failed",
    };
    let expected = match outcome {
        "pending" => 77,
        "failed" => 76,
        _ => 75,
    };
    assert_eq!(code, Some(expected), "{case}");
    let gap = read_json(&gap);
    assert_eq!(gap["deciding"]["slot"], 1, "{case}");
    assert_eq!(gap["faults"], json!([]), "{case}");
    let causes = gap["causes"].as_array().unwrap();
    assert_eq!(causes.len(), usize::from(known), "{case}");
    let last = games.last();
    assert_eq!(last["outcome"], "gap", "{case}");
    let slots = [outcome, "open", "not_started", "not_started"];
    assert_eq!(outcomes(&last), slots, "{case}");
    let faults = last["faults"].as_array().unwrap();
    assert_eq!(faults.is_empty(), expected != 77, "{case}: {faults:?}");
    let causes = last["causes"].as_array().unwrap();
    let is_cause = known || outcome == "failed";
    assert_eq!(causes.len(), usize::from(is_cause), "{case}");
    if outcome == "failed" {
        assert_eq!(causes[0]["file"], "fatal-0-0.json", "{case}");
        let own = read_json(&games.folder.join("fatal-0-0.json"));
        assert_in_full(&causes[0], &own);
    }
    let attempts = last["slots"][0]["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), comes.started(moment), "{case}");
    attempts.iter().for_each(assert_typed);
}

fn at_every_moment(label: &str, first_seed: u64, all: &[Comes]) {
    let mut fixture = fixture_v1(label, first_seed, 4);
    let mut number = 0;
    for &comes in all {
        for moment in comes.moments() {
            for goes_on in [true, false] {
                number += 1;
                fixture.episodes[0].seed = first_seed;
                let mut games = Games::with(fixture, &number.to_string());
                comes.prepare(&mut games);
                stands_at(&games, comes, moment, goes_on);
                games.supervision.finish_v1(None);
                fixture = games.fixture;
            }
        }
    }
}

/// These four go through every moment of a worker that has something in hand
/// while another game has its 600 s. The process ends with 75 exactly when no
/// cause follows, with 76 when one does, and with 77 when nobody can tell.
#[test]
fn a_gap_at_every_moment_of_a_game() {
    at_every_moment("m3-game", 2_026_123_000, &[Comes::Game, Comes::BlockedGame]);
}

#[test]
fn a_gap_at_every_moment_of_a_refusal() {
    let all = [Comes::Refusal, Comes::LastRefusal, Comes::FatalRefusal];
    at_every_moment("m3-refusal", 2_026_124_000, &all);
}

#[test]
fn a_gap_at_every_moment_of_a_halt() {
    at_every_moment("m3-halt", 2_026_125_000, &[Comes::Halt, Comes::LastHalt]);
}

#[test]
fn a_gap_at_every_moment_of_a_panic() {
    at_every_moment("m3-panics", 2_026_126_000, &[Comes::Panic]);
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
            let error = heartbeat.beat(PATIENCE).unwrap_err();
            assert!(!error.contains("not written within"), "{error}");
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
            assert!(!fault.contains("not written within"), "{case}: {fault}");
            let ended = "progress.json: the thread that writes it has ended";
            assert_eq!(fault == ended, case == "gone", "{case}: {fault}");
            let error = result.unwrap_err();
            assert!(error.contains(fault), "{case}: {error}");
            assert_eq!(exit_code(&games.supervision), Some(77), "{case}");
        }
    }
}

/// The thread that writes `progress.json` can hang. The trainer asks it once and
/// doesn't wait for good.
#[test]
fn a_question_without_an_answer_fails_within_its_limit() {
    let (asks, asked) = mpsc::channel();
    let heartbeat = Heartbeat {
        asks: Some(asks),
        thread: None,
    };
    let (tell, told) = mpsc::channel();
    let result = std::thread::scope(|scope| {
        scope.spawn(|| tell.send(heartbeat.beat(Duration::from_millis(50))));
        let result = told.recv_timeout(PATIENCE);
        // The question goes with it. Whoever still waits hears that.
        drop(asked);
        result
    });
    let error = "progress.json: not written within 0.05 s";
    assert_eq!(result, Ok(Err(error.into())));
}
