//! Supervised starts of whole runs (issue #1342). A thread plays the launcher,
//! in the last test the parent process does. Decks and model are made up.

use super::cube_hand_tests::cube_hand_fixture;
use super::*;
use crate::expanded_deck_training_v1::{
    clear_force_non_natural_seeds_for_test_v1, derived_retry_seed_v1, inject_refusal_for_test_v1,
    set_force_non_natural_seeds_for_test_v1,
};
use crate::flat_policy_v2::FlatDecisionErrorV2::UnsupportedVisibleObservation;
use crate::rl_session::FastActorResponseV1;
use crate::test_temp_dir_v1::TempTestDir;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const RUN_ID: &str = "made-up-run";
const COLLECT: &str = "iterations/000000/attempt-000000/collect";

/// Documents that hold times, or the digest of one that does.
const TIMED: [&str; 5] = [
    "collection.json",
    "update.json",
    "update-input.json",
    "complete.json",
    "completion.json",
];

/// Updates of two short games each, with both kinds of retry allowed. Seeds
/// are process-wide in the tests' injections, so each test has its own.
fn config(
    label: &str,
    updates: u64,
    first_seed: u64,
) -> (TempTestDir, NativeExpandedTrainingRunV1) {
    let (root, mut run) = cube_hand_fixture(label);
    // A light archive refuses runs with void rules.
    run.trajectory_archive = Default::default();
    run.collection_workers = 2;
    run.max_non_natural_episode_fraction = 0.5;
    run.encoder_refusal_voids = Some(EncoderRefusalVoidsV1 {
        eligible_kinds: vec!["UnsupportedVisibleObservation".into()],
        max_voided_slots_per_update: 1,
        max_retry_affected_slots_per_update: 1,
        max_run_void_fraction: 0.5,
        min_run_slots_for_fraction: 4,
    });
    let game = run.iterations[0].episodes[0].clone();
    run.iterations = (0..updates)
        .map(|update| ExpandedRunIterationV1 {
            episodes: (0..2)
                .map(|slot| {
                    let mut game = game.clone();
                    game.episode.id = format!("{label}-{update}-{slot}");
                    game.episode.seed = first_seed + 2 * update + u64::from(slot);
                    game.episode.learner_seat = slot;
                    game
                })
                .collect(),
        })
        .collect();
    run.validate_v1().unwrap();
    (root, run)
}

/// The next config file of `run`: one more update, from its last one on.
fn continued(run: &NativeExpandedTrainingRunV1, output: &Path) -> NativeExpandedTrainingRunV1 {
    let last = run.iterations.len() - 1;
    let last = format!("iterations/{last:06}/complete.json");
    let last = run.output_directory.join(last);
    let receipt = read_json(&last, SMALL_CAP).unwrap();
    let update = read_pin(&parse_pin(&receipt, "update").unwrap()).unwrap();
    let mut next = run.clone();
    next.output_directory = output.to_path_buf();
    next.iterations.truncate(1);
    for (slot, item) in next.iterations[0].episodes.iter_mut().enumerate() {
        item.episode.id = format!("m3-next-{slot}");
        item.episode.seed += 100;
    }
    next.initial_source.checkpoint = Some(parse_pin(&update, "checkpoint").unwrap());
    next.encoder_refusal_previous_iteration = Some(pin(&last).unwrap());
    next
}

/// In one step, as a launcher writes.
fn write(path: &Path, document: &Value) {
    let next = path.with_extension("next");
    fs::write(&next, serde_json::to_vec(document).unwrap()).unwrap();
    fs::rename(&next, path).unwrap();
}

/// One start of the trainer and what its launcher answers.
struct Launch<'a> {
    run: &'a NativeExpandedTrainingRunV1,
    folder: PathBuf,
    start: u64,
    /// Updates in earlier config files.
    earlier_updates: u64,
    /// The iteration that asks first.
    iteration: usize,
    answers: &'a [&'a str],
}

impl<'a> Launch<'a> {
    fn new(root: &Path, run: &'a NativeExpandedTrainingRunV1, start: u64) -> Self {
        Self::of(root, run, start, RUN_ID)
    }

    fn of(root: &Path, run: &'a NativeExpandedTrainingRunV1, start: u64, run_id: &str) -> Self {
        let folder = root.join(format!("start-{start}"));
        fs::create_dir(&folder).unwrap();
        let document = json!({
            "schema": "mtg-kernel-m3-start/v1",
            "run_id": run_id,
            "start": start,
        });
        write(&folder.join("start.json"), &document);
        Self {
            run,
            folder,
            start,
            earlier_updates: 0,
            iteration: 0,
            answers: &["play"],
        }
    }

    /// Answers for one update after the other, each as soon as the file that
    /// the answer names is published.
    fn answer(&self, mut over: impl FnMut() -> bool) {
        let output = &self.run.output_directory;
        for (iteration, decision) in (self.iteration..).zip(self.answers) {
            let earlier = self.run.encoder_refusal_previous_iteration.as_ref();
            let (key, path) = match (iteration.checked_sub(1), earlier) {
                (Some(last), _) => (
                    "complete_sha256",
                    output.join(format!("iterations/{last:06}/complete.json")),
                ),
                (None, Some(earlier)) => ("complete_sha256", earlier.path.clone()),
                (None, None) => ("genesis_sha256", output.join("run.json")),
            };
            let started = Instant::now();
            while !path.exists() {
                if over() {
                    return;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(300),
                    "{} has not come",
                    path.display()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let update = self.earlier_updates + iteration as u64;
            let document = json!({
                "schema": "mtg-kernel-m3-permission/v1",
                "run_id": RUN_ID,
                "start": self.start,
                "update": update,
                "after": {key: digest(&fs::read(&path).unwrap())},
                "decision": decision,
            });
            write(
                &self.folder.join(format!("permit-{update}.json")),
                &document,
            );
        }
    }

    /// Runs the trainer and finishes its start. Returns its result, and the code
    /// if one of the two would have ended the process.
    fn run(&self, prepare: impl FnOnce(&SupervisionV1)) -> (Result<Value, String>, Option<i32>) {
        let supervision = SupervisionV1::open_for_test_v1(&self.folder).unwrap();
        prepare(&supervision);
        let over = AtomicBool::new(false);
        let result = std::thread::scope(|scope| {
            scope.spawn(|| self.answer(|| over.load(Ordering::Acquire)));
            let result = run_native_expanded_training_supervised_v1(self.run, None, &supervision);
            over.store(true, Ordering::Release);
            result
        });
        let code = supervision.exit_watch_for_test_v1();
        supervision.finish_v1(result.as_ref().err().map(String::as_str));
        (result, code())
    }

    fn file(&self, name: &str) -> Value {
        read_json(&self.folder.join(name), SMALL_CAP).unwrap()
    }

    fn has(&self, name: &str) -> bool {
        self.folder.join(name).exists()
    }
}

type Files = BTreeMap<PathBuf, Vec<u8>>;

/// The files of a supervised output, without its marker.
fn files_without_marker(run: &NativeExpandedTrainingRunV1) -> Files {
    let mut files = files_under_v1(&run.output_directory);
    let marker = files.remove(Path::new("supervision.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&marker).unwrap(),
        json!({"schema": "mtg-kernel-m3-marker/v1", "run_id": RUN_ID})
    );
    files
}

/// `document` without times and without the digests of documents with times.
fn without_times(mut document: Value) -> Value {
    fn strip(value: &mut Value) {
        match value {
            Value::Object(members) => {
                members.retain(|name, _| {
                    !["_seconds", "_ns", "_timings"]
                        .iter()
                        .any(|end| name.ends_with(end))
                });
                let timed = members.get("path").and_then(Value::as_str).map(|path| {
                    let name = path.rsplit(['/', '\\']).next();
                    name.is_some_and(|name| TIMED.contains(&name))
                });
                if timed == Some(true) {
                    members.remove("sha256");
                }
                members.values_mut().for_each(strip);
            }
            Value::Array(items) => items.iter_mut().for_each(strip),
            _ => {}
        }
    }
    strip(&mut document);
    document
}

fn assert_same_files(expected: &Files, found: &Files) {
    assert_eq!(
        expected.keys().collect::<Vec<_>>(),
        found.keys().collect::<Vec<_>>()
    );
    for (path, expected) in expected {
        let found = &found[path];
        let name = path.file_name().unwrap().to_str().unwrap();
        if TIMED.contains(&name) {
            let [expected, found] = [expected, found]
                .map(|bytes| without_times(serde_json::from_slice(bytes).unwrap()));
            assert_eq!(expected, found, "{}", path.display());
        } else if name != "run.lock" {
            assert!(expected == found, "{} differs", path.display());
        }
    }
}

/// The first update needs a retry of each kind. The supervised run leaves
/// the files of the plain run, byte for byte apart from times.
#[test]
fn the_flag_changes_no_file_of_a_run() {
    let (root, run) = config("m3-same", 2, 0x1342_2026_1223);
    let first = &run.iterations[0].episodes[0].episode;
    let retry = derived_retry_seed_v1(&first.id, first.seed, 1);
    inject_refusal_for_test_v1(first.seed, 0, UnsupportedVisibleObservation);
    set_force_non_natural_seeds_for_test_v1([retry]);
    let plain = run_native_expanded_training_v1(&run, None);
    let expected = files_under_v1(&run.output_directory);
    fs::rename(&run.output_directory, root.join("plain")).unwrap();
    let mut launch = Launch::new(&root, &run, 1);
    launch.answers = &["play", "play"];
    let (supervised, code) = launch.run(|_| {});
    clear_force_non_natural_seeds_for_test_v1([retry]);
    let (plain, supervised) = (plain.unwrap(), supervised.unwrap());
    assert_eq!(code, None);
    assert_eq!(supervised["complete"], true);
    assert_eq!(without_times(plain), without_times(supervised));
    assert_same_files(&expected, &files_without_marker(&run));

    // The final records name what the run published.
    for update in 0..2 {
        let last = launch.file(&format!("final-{update}.json"));
        assert_eq!(last["iteration"], update);
        let collect = run
            .output_directory
            .join(format!("iterations/{update:06}/attempt-000000/collect"));
        let collection = fs::read(collect.join("collection.json")).unwrap();
        assert_eq!(last["collection_sha256"], digest(&collection));
        let collection: Value = serde_json::from_slice(&collection).unwrap();
        for slot in 0..2 {
            assert_eq!(
                last["slots"][slot]["trajectory_sha256"],
                collection["trajectories"][slot]["sha256"]
            );
        }
    }
    let ends: Vec<_> = launch.file("final-0.json")["slots"][0]["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|attempt| attempt["end"].clone())
        .collect();
    assert_eq!(ends, ["encoder_refusal", "non_natural", "natural"]);
    assert!(!launch.has("fatal-0.json") && !launch.has("fatal-1.json"));
}

/// `end` works like the limit of iterations, and the next start goes on. A
/// second config file asks before its first game too.
#[test]
fn the_answer_end_stops_between_two_updates() {
    let (root, run) = config("m3-end", 2, 0x1342_2026_1233);
    let mut launch = Launch::new(&root, &run, 1);
    launch.answers = &["end"];
    let (stopped, code) = launch.run(|_| {});
    assert_eq!(code, None);
    let stopped = stopped.unwrap();
    assert_eq!(stopped["complete"], false);
    assert_eq!(stopped["completed_iterations"], 0);
    let names: Vec<_> = files_without_marker(&run).into_keys().collect();
    assert_eq!(names, [Path::new("run.json"), Path::new("run.lock")]);
    assert!(!launch.has("final-0.json") && !launch.has("fatal-0.json"));

    let supervised = run.output_directory.with_extension("supervised");
    fs::rename(&run.output_directory, &supervised).unwrap();
    let limited = run_native_expanded_training_v1(&run, Some(1)).unwrap();
    let expected = files_under_v1(&run.output_directory);
    fs::rename(&run.output_directory, root.join("limited")).unwrap();
    fs::rename(&supervised, &run.output_directory).unwrap();
    let mut launch = Launch::new(&root, &run, 2);
    launch.answers = &["play", "end"];
    let (stopped, code) = launch.run(|_| {});
    assert_eq!(code, None);
    assert_eq!(without_times(stopped.unwrap()), without_times(limited));
    assert_same_files(&expected, &files_without_marker(&run));
    assert!(launch.has("final-0.json") && !launch.has("final-1.json"));

    let mut launch = Launch::new(&root, &run, 3);
    launch.iteration = 1;
    let (done, code) = launch.run(|_| {});
    assert_eq!(code, None);
    assert_eq!(done.unwrap()["complete"], true);
    assert!(launch.has("final-1.json") && !launch.has("final-0.json"));

    let next = continued(&run, &root.join("next"));
    let mut launch = Launch::new(&root, &next, 4);
    launch.earlier_updates = 2;
    let (done, code) = launch.run(|_| {});
    assert_eq!(code, None);
    assert_eq!(done.unwrap()["complete"], true);
    let record = launch.file("final-2.json");
    assert_eq!(record["update"], 2);
    assert_eq!(record["iteration"], 0);
    let last = next.encoder_refusal_previous_iteration.as_ref().unwrap();
    assert_eq!(record["after"], json!({"complete_sha256": last.sha256}));
}

/// A permission allows one batch, once. The second run here would take the
/// same one, because it has the same predecessor, start, update and seeds.
#[test]
fn a_supervised_start_belongs_to_one_run() {
    let (root, run) = config("m3-twice", 1, 0x1342_2026_12a3);
    run_native_expanded_training_v1(&run, None).unwrap();
    let [first, second] = ["first", "second"].map(|name| continued(&run, &root.join(name)));
    let mut launch = Launch::new(&root, &first, 1);
    launch.earlier_updates = 1;
    let supervision = SupervisionV1::open_for_test_v1(&launch.folder).unwrap();
    let done = std::thread::scope(|scope| {
        scope.spawn(|| launch.answer(|| false));
        run_native_expanded_training_supervised_v1(&first, None, &supervision)
    });
    assert_eq!(done.unwrap()["complete"], true);
    let error = run_native_expanded_training_supervised_v1(&second, None, &supervision);
    let error = error.unwrap_err();
    assert!(error.contains("already belongs to a run"), "{error}");
    assert!(!second.output_directory.exists());
    assert_eq!(supervision.exit_code_for_test_v1(), None);
}

/// The games of a batch are over, but its evidence is not complete. No later
/// start may learn from what they left.
#[test]
fn a_supervised_output_takes_only_supervised_starts_and_new_batches() {
    let (root, run) = config("m3-marker", 1, 0x1342_2026_1243);
    let launch = Launch::new(&root, &run, 1);
    let (result, code) = launch.run(|_| {
        fs::create_dir(launch.folder.join("final-0.json")).unwrap();
    });
    assert!(result.unwrap_err().contains("final-0.json not written"));
    assert_eq!(code, Some(77));
    let output = &run.output_directory;
    let iteration = output.join("iterations/000000");
    assert!(output.join(COLLECT).join("collection.json").exists());
    assert!(!iteration.join("complete.json").exists());
    let before = files_under_v1(output);
    let error = run_native_expanded_training_v1(&run, None).unwrap_err();
    assert!(error.contains("needs --supervision-v1"), "{error}");
    assert_eq!(files_under_v1(output), before);

    // The old attempt is in the way, also under a name without a number.
    let mut attempt = iteration.join("attempt-000000");
    for (start, next) in (2..).zip(["attempt-000000.old", "attempt-", "void"]) {
        let before = files_under_v1(output);
        let launch = Launch::new(&root, &run, start);
        let (result, code) = launch.run(|_| {});
        let error = result.unwrap_err();
        assert!(error.contains("still has an earlier attempt"), "{error}");
        assert_eq!(code, None);
        assert_eq!(launch.file("fatal-0.json")["error"], error);
        assert!(!launch.has("final-0.json"));
        assert_eq!(files_under_v1(output), before);
        let moved = iteration.join(next);
        fs::rename(&attempt, &moved).unwrap();
        attempt = moved;
    }
    // Now it is moved aside, but the output still belongs to its run ID.
    let before = files_under_v1(output);
    let (result, code) = Launch::of(&root, &run, 5, "another-run").run(|_| {});
    let error = result.unwrap_err();
    assert!(error.contains("another supervised run"), "{error}");
    assert_eq!(code, None);
    assert_eq!(files_under_v1(output), before);
    let (result, code) = Launch::new(&root, &run, 6).run(|_| {});
    assert_eq!(result.unwrap()["complete"], true);
    assert_eq!(code, None);
    let error = run_native_expanded_training_v1(&run, None).unwrap_err();
    assert!(error.contains("needs --supervision-v1"), "{error}");

    // The other way round: an output without the marker.
    let mut plain = run.clone();
    plain.output_directory = root.join("plain-run");
    run_native_expanded_training_v1(&plain, None).unwrap();
    let (result, code) = Launch::new(&root, &plain, 7).run(|_| {});
    let error = result.unwrap_err();
    assert!(error.contains("without --supervision-v1"), "{error}");
    assert_eq!(code, None);

    // A config that supervision can't cover leaves no marker behind.
    let mut unpaired = run.clone();
    unpaired.output_directory = root.join("unpaired");
    unpaired.iterations[0].episodes[1].episode.learner_seat = 0;
    let mut without_voids = run.clone();
    without_voids.output_directory = root.join("without-voids");
    without_voids.encoder_refusal_voids = None;
    for (start, config, reason) in [
        (8, &unpaired, "adjacent pairs"),
        (9, &without_voids, "needs encoder_refusal_voids"),
    ] {
        let launch = Launch::new(&root, config, start);
        let (result, code) = launch.run(|_| {});
        let error = result.unwrap_err();
        assert!(error.contains(reason), "{error}");
        assert_eq!(code, None);
        assert_eq!(launch.file("fatal-start.json")["error"], error);
        assert!(!config.output_directory.join("supervision.json").exists());
        assert!(!config.output_directory.join("run.json").exists());
    }
}

/// One action of a finished game.
struct Submitted {
    source: Option<u16>,
    seat: u64,
    /// Its place in the steps of its decision, and their number.
    substep: [u64; 2],
    /// The physical decisions that are complete with it.
    decisions: u64,
}

impl Submitted {
    fn completes_a_decision(&self) -> bool {
        self.substep[0] + 1 == self.substep[1]
    }

    /// The charge of a game that halts after it.
    fn charge(&self) -> Value {
        let last_action = match self.source {
            Some(id) => json!({"card": {
                "id": id,
                "name": crate::card_def::CARD_DEFS[usize::from(id)].name,
                "seat": self.seat,
            }}),
            None => json!({"no_source": {"seat": self.seat}}),
        };
        json!({
            "schema": "mtg-kernel-m3-halt-charge/v1",
            "last_action": last_action,
            "physical_decisions": self.decisions,
        })
    }
}

/// Every action of the game in slot 0 of a finished run, played again.
fn played(run: &NativeExpandedTrainingRunV1) -> Vec<Submitted> {
    let game = run.output_directory.join(COLLECT).join("episode-0000.json");
    let game: Value = serde_json::from_slice(&fs::read(game).unwrap()).unwrap();
    let episode: ExpandedEpisodeV1 = serde_json::from_value(game["episode"].clone()).unwrap();
    let mut session = episode.validated_priority_session_v1().unwrap();
    let rows = game["decisions"].as_array().unwrap().iter();
    rows.map(|row| {
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("the game outlasted its session");
        };
        let number = |member: &str| row[member].as_u64().unwrap();
        let selected = u32::try_from(number("selected")).unwrap();
        let source = session.current_action_source_card_v1(selected);
        session
            .step(decision.episode_id, decision.step, selected)
            .unwrap();
        Submitted {
            source,
            seat: number("actor"),
            substep: ["substep_index", "substep_count"].map(number),
            decisions: session.physical_decision_count(),
        }
    })
    .collect()
}

/// Every game of `run` gets to a limit. Returns the rows of its halts.
fn halts(run: &NativeExpandedTrainingRunV1) -> Vec<Value> {
    // The other games had their three attempts before the first stop.
    assert!(run_native_expanded_training_v1(run, None).is_err());
    let ledger = run.output_directory.join(COLLECT).join("non-natural.json");
    let ledger = read_json(&ledger, SMALL_CAP).unwrap();
    ledger["entries"].as_array().unwrap().clone()
}

/// The row of a halted game names the last action submitted in it. The same
/// game without the limit shows which one that is.
#[test]
fn a_halt_is_charged_to_the_last_action_submitted() {
    let (root, run) = config("m3-charge", 1, 0x1342_2026_1253);
    run_native_expanded_training_v1(&run, None).unwrap();
    let played = played(&run);
    for with_source in [true, false] {
        let last = played
            .iter()
            .find(|action| action.completes_a_decision() && action.source.is_some() == with_source)
            .unwrap();
        let limit = last.decisions;
        let mut halted = run.clone();
        halted.output_directory = root.join(format!("limit-{limit}"));
        for item in &mut halted.iterations[0].episodes {
            item.episode.max_physical_decisions = limit;
        }
        let charged = halts(&halted);
        assert_eq!(charged.len(), 6);
        assert_eq!(
            (&charged[0]["slot"], &charged[0]["attempt"]),
            (&json!(0), &json!(1))
        );
        assert_eq!(charged[0]["charge"], last.charge());
        for row in &charged {
            assert_eq!(row["charge"]["physical_decisions"], limit);
        }

        // Without the by-name profile a row stays as it was.
        let mut legacy = halted.clone();
        legacy.output_directory = root.join(format!("legacy-{limit}"));
        legacy.schema = SCHEMA.into();
        legacy.cube_hand_profile = None;
        legacy.hand_knowledge_by_name_v2 = false;
        for item in &mut legacy.iterations[0].episodes {
            item.episode.hand_knowledge_by_name_v2 = false;
        }
        let plain = halts(&legacy);
        assert_eq!(plain.len(), 6);
        let members = |row: &Value| row.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        let mut expected = members(&charged[0]);
        expected.retain(|member| member != "charge");
        assert!(plain.iter().all(|row| members(row) == expected));
    }
}

/// A decision of several steps starts only if the limit has room for all of
/// them. So a limit in the middle of one ends the game before it, and the row
/// names the action before. A limit at its end lets it happen.
#[test]
fn a_limit_inside_a_decision_of_several_steps_charges_the_action_before_it() {
    let (root, mut run) = config("m3-staged", 1, 0x1342_2026_12b3);
    let card = |name| crate::card_def::card_id_by_name(name).unwrap();
    let mut list = vec![card("Mountain"); 20];
    // Four of each, the most that a deck may have.
    for name in [
        "Burning-Tree Emissary",
        "Clockwork Percussionist",
        "Goblin Bushwhacker",
        "Goblin Tomb Raider",
        "Voldaren Epicure",
    ] {
        list.extend([card(name); 4]);
    }
    for item in &mut run.iterations[0].episodes {
        let decks = item.episode.selected.iter_mut();
        for deck in decks.chain(&mut item.episode.registered) {
            deck.mainboard.clone_from(&list);
        }
    }
    run_native_expanded_training_v1(&run, None).unwrap();
    let played = played(&run);
    let first = played.iter().position(|action| action.substep[1] > 1);
    let first = first.expect("nobody could attack or block with two creatures");
    let last = first + played[first].substep[1] as usize;
    for (limit, steps) in [(first + 1, first), (last, last)] {
        let mut halted = run.clone();
        halted.output_directory = root.join(format!("limit-{limit}"));
        for item in &mut halted.iterations[0].episodes {
            item.episode.max_policy_steps = limit as u64;
        }
        let row = &halts(&halted)[0];
        assert_eq!((&row["slot"], &row["attempt"]), (&json!(0), &json!(1)));
        let reason = format!("policy_step_cap_reached:{limit}");
        assert_eq!(row["terminal_reason"], reason);
        assert_eq!(row["step"], steps);
        assert_eq!(row["charge"], played[steps - 1].charge());
    }
}

/// The first attempt is refused after one action, and the second one halts.
/// Its row names its own last action.
#[test]
fn a_halt_after_a_refusal_is_charged_to_its_own_game() {
    let (root, run) = config("m3-retried", 1, 0x1342_2026_12c3);
    let first = &run.iterations[0].episodes[0].episode;
    let retry = derived_retry_seed_v1(&first.id, first.seed, 1);
    // The game of the second attempt, without a limit.
    let mut alone = run.clone();
    alone.output_directory = root.join("alone");
    alone.iterations[0].episodes[0].episode.seed = retry;
    run_native_expanded_training_v1(&alone, None).unwrap();
    let played = played(&alone);
    // Seat 0 begins, so the refused game has no action of seat 1.
    let last = played
        .iter()
        .find(|action| action.completes_a_decision() && action.source.is_some() && action.seat == 1)
        .unwrap();
    inject_refusal_for_test_v1(first.seed, 1, UnsupportedVisibleObservation);
    let mut halted = run.clone();
    for item in &mut halted.iterations[0].episodes {
        item.episode.max_physical_decisions = last.decisions;
    }
    let rows = halts(&halted);
    let refusals = halted.output_directory.join(COLLECT);
    let refusals = refusals.join("encoder-refusal-voids.json");
    let refusals = read_json(&refusals, SMALL_CAP).unwrap();
    assert_eq!(refusals["entries"].as_array().unwrap().len(), 1);
    let refusal = &refusals["entries"][0]["refusal"];
    assert_eq!(refusal["submitted_actions"], 1);
    assert_eq!(refusal["last_acting_seat"], 0);
    let own: Vec<_> = rows.iter().filter(|row| row["slot"] == 0).collect();
    let attempts: Vec<_> = own.iter().map(|row| row["attempt"].clone()).collect();
    assert_eq!(attempts, [2, 3]);
    assert_eq!(own[0]["seed"], retry);
    assert_eq!(own[0]["charge"], last.charge());
}

const CHILD: &str = "MTG_TEST_SUPERVISED_CHILD_V1";

/// A process that a test has started. If the test fails, this ends it through
/// its own handle and waits for its end, half a minute at most. It may not panic
/// then, so it leaves a note if it has not seen the end.
struct OwnChild<'a> {
    process: std::process::Child,
    left: &'a AtomicBool,
}

impl OwnChild<'_> {
    /// Waits for the end, six minutes at most. The child's own limit is shorter.
    /// A status counts whenever it is seen, because a late look is no late end.
    fn end(&mut self) -> std::process::ExitStatus {
        let started = Instant::now();
        loop {
            if let Some(status) = self.process.try_wait().unwrap() {
                return status;
            }
            assert!(
                started.elapsed() < Duration::from_secs(360),
                "the child has not ended"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for OwnChild<'_> {
    fn drop(&mut self) {
        let started = Instant::now();
        loop {
            match self.process.try_wait() {
                // It has ended by itself or by this, and its status stays.
                Ok(Some(_)) => return,
                // Success only means that its end has begun, and a failure may
                // pass. The next look tells.
                Ok(None) => {
                    let _ = self.process.kill();
                }
                Err(_) => {}
            }
            if started.elapsed() > Duration::from_secs(30) {
                self.left.store(true, Ordering::SeqCst);
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The real process ends, although one of its games stands still for good.
#[test]
fn the_process_ends_with_the_code_of_the_reason() {
    if let Ok(case) = std::env::var(CHILD) {
        supervised_child(Path::new(&case));
    }
    // This thread looks at the note once every guard is through.
    let left = AtomicBool::new(false);
    let result = catch_unwind(AssertUnwindSafe(|| three_processes(&left)));
    assert!(
        !left.load(Ordering::SeqCst),
        "nobody has seen the end of a child"
    );
    if let Err(panic) = result {
        resume_unwind(panic);
    }
}

fn three_processes(left: &AtomicBool) {
    let cases = [("gap", 75), ("stuck", 76), ("fault", 77)];
    let prepared: Vec<_> = (0u64..)
        .zip(cases)
        .map(|(index, (mode, code))| {
            let (root, run) = config(&format!("m3-{mode}"), 1, 0x1342_2026_1263 + 16 * index);
            (root, run, mode, code)
        })
        .collect();
    // All three at once, because most of the time goes into their start.
    let children: Vec<_> = prepared
        .iter()
        .map(|(root, run, mode, code)| {
            let mut launch = Launch::new(root, run, 1);
            if *mode == "fault" {
                launch.answers = &["neither"];
            }
            let case = root.join("case.json");
            write(&root.join("config.json"), &json!(run));
            let document = json!({"mode": mode, "root": &**root, "folder": launch.folder});
            write(&case, &document);
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .env(CHILD, &case)
                .args([
                    "--exact",
                    "native_expanded_training_run_v1::tests::m3_supervision_tests::the_process_ends_with_the_code_of_the_reason",
                    "--nocapture",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(File::create(root.join("stderr.txt")).unwrap())
                .spawn()
                .map(|process| OwnChild { process, left })
                .unwrap();
            (launch, child, *code)
        })
        .collect();
    std::thread::scope(|scope| {
        for (launch, mut child, code) in children {
            scope.spawn(move || {
                launch.answer(|| child.process.try_wait().unwrap().is_some());
                let status = child.end();
                let stderr = fs::read(launch.folder.with_file_name("stderr.txt"))
                    .unwrap_or_else(|error| panic!("{status}, stderr can't be read: {error}"));
                let stderr = String::from_utf8_lossy(&stderr);
                assert_eq!(status.code(), Some(code), "{status}\n{stderr}");
                // The judge gives its last words one second and no more, so a busy
                // machine can lose them or cut them off. Each whole line of them
                // names this code.
                let marker = "supervision ends this process with code ";
                for line in stderr.split_inclusive('\n') {
                    if let Some((_, said)) = line.split_once(marker) {
                        let right = said.starts_with(&format!("{code}: "));
                        assert!(right || !line.ends_with('\n'), "{stderr}");
                    }
                }
                assert_eq!(launch.file("trainer.json")["pid"], child.process.id());
                let output = &launch.run.output_directory;
                assert!(!output.join("iterations/000000/complete.json").exists());
                assert_eq!(launch.has("gap-0.json"), code == 75);
                assert_eq!(launch.has("fatal-0-0.json"), code == 76);
                let last = launch.file("final-0.json");
                let [outcome, slot_0, slot_1] = match code {
                    75 => ["gap", "completed", "open"],
                    76 => ["stuck", "failed", "open"],
                    _ => ["failed", "not_started", "not_started"],
                };
                assert_eq!(last["outcome"], outcome);
                assert_eq!(last["slots"][0]["outcome"], slot_0);
                assert_eq!(last["slots"][1]["outcome"], slot_1);
                let faults = last["faults"].as_array().unwrap();
                assert_eq!(faults.len(), usize::from(code == 77), "{faults:?}");
                if code == 77 {
                    // The decision in the permission, and nothing else.
                    let fault = faults[0].as_str().unwrap();
                    assert!(fault.starts_with("permit-0.json: "), "{fault}");
                    assert!(fault.contains("neither"), "{fault}");
                }
                let causes = last["causes"].as_array().unwrap();
                assert_eq!(causes.len(), usize::from(code == 76));
                if code == 75 {
                    assert_eq!(launch.file("gap-0.json")["deciding"]["slot"], 1);
                    assert_eq!(last["gap"]["slot"], 1);
                }
                if code == 76 {
                    assert_eq!(causes[0]["file"], "fatal-0-0.json");
                    for cause in [&causes[0], &launch.file("fatal-0-0.json")] {
                        assert_eq!(cause["slot"], 0);
                        assert_eq!(cause["reason"], "retry_exhausted");
                        assert_eq!(cause["failed_attempts"], 3);
                    }
                }
            });
        }
    });
}

/// Ends this process at once with code 78, without handlers and without a word,
/// because both could wait for a thread that stands still. Only the child calls
/// it, which has its process to itself. It is a copy of what the judge does on
/// Unix, because the limit of the child may not depend on the code under test.
fn end_child_at_once() -> ! {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn _exit(status: std::ffi::c_int) -> !;
        }
        // SAFETY: `_exit` takes any status and doesn't return.
        unsafe { _exit(78) }
    }
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
        }
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle that needs no
        // closing, and any code is allowed. If it works, it doesn't return.
        unsafe { TerminateProcess(GetCurrentProcess(), 78) };
    }
    // Only if that has failed. This runs no handler either.
    #[cfg(not(unix))]
    std::process::abort()
}

/// Never returns, unless something is wrong.
fn supervised_child(case: &Path) -> ! {
    // The one limit of this process, in every mode and also without its parent.
    // Once this thread runs, it ends the process after five minutes. It waits for
    // no lock and writes nothing. Only a normal exit that has already begun can
    // stop it: on Windows that ends the other threads first. Then the parent's
    // limit is left.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(300));
        end_child_at_once();
    });
    let case = read_json(case, SMALL_CAP).unwrap();
    let path = |member: &str| PathBuf::from(case[member].as_str().unwrap());
    let input = fs::read_to_string(path("root").join("config.json")).unwrap();
    let run = NativeExpandedTrainingRunV1::from_json_v1(&input).unwrap();
    let folder = path("folder");
    let supervision = SupervisionV1::open_v1(&folder).unwrap();
    let held = std::sync::Arc::new(AtomicBool::new(false));
    let asked = AtomicUsize::new(0);
    supervision.pause_for_test_v1(move |slot| {
        if slot == 0 {
            while !held.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
        } else if asked.fetch_add(1, Ordering::AcqRel) == 3 {
            held.store(true, Ordering::Release);
            loop {
                std::thread::park();
            }
        }
    });
    // Slot 1 stands still. Time goes on once slot 0 is through.
    let steps: &[u64] = match case["mode"].as_str().unwrap() {
        "gap" => &[600, 630],
        "stuck" => {
            // The judge's 30 s pass when this test says so. On a busy machine
            // slot 0 can need longer until it is through.
            supervision.set_clock_for_test_v1(Duration::ZERO);
            let first = &run.iterations[0].episodes[0].episode;
            for seed in [
                first.seed,
                derived_retry_seed_v1(&first.id, first.seed, 1),
                derived_retry_seed_v1(&first.id, first.seed, 2),
            ] {
                inject_refusal_for_test_v1(seed, 0, UnsupportedVisibleObservation);
            }
            &[30]
        }
        _ => &[],
    };
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let wait = |done: &dyn Fn() -> bool| {
                while !done() {
                    std::thread::sleep(Duration::from_millis(5));
                }
            };
            for seconds in steps {
                wait(&|| supervision.is_done_for_test_v1(0));
                supervision.set_clock_for_test_v1(Duration::from_secs(*seconds));
                // The judge writes the gap down and waits for slot 1.
                wait(&|| *seconds != 600 || folder.join("gap-0.json").exists());
            }
        });
        let result = run_native_expanded_training_supervised_v1(&run, None, &supervision);
        eprintln!("the trainer came back: {result:?}");
        std::process::exit(1);
    })
}
