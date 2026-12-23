//! Part 3 of #1342 (eternal fixtures): what is played by the old hand rule
//! keeps its bytes, and what is played by name reaches no file.

use super::m5_a3_tests::dump_tree;
use super::m5_tests::{
    aa_plan, joined, pool, real_journal, supervise, verification, write_set, FixturePilot,
    JournalWorker, Scratch, M5,
};
use super::*;
use crate::cube_draft_v1::GameCaps;
use crate::cube_pod_runner_v1::{
    run_read_plan, run_training_pod_with_options, training_roles_with_older,
    uniform_training_chairs, ReadDeckSpec, ReadGameSpec, ReadPlan, TrainingPodConfig,
    TrainingPodOptions, ATTEMPT_WORKER_IO,
};
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec};
use crate::cube_training_driver_v1::{stop_paths, RunConfig, Segment};
use HandRule::{ByNameV2, Legacy};
use PodRecordVersion::{V2, V3, V4};

/// Plays like [`FixturePilot`], but halts every attempt whose action seed is a
/// multiple of 8, so some games of a training pod need a second attempt.
struct HaltsBySeed;

impl GamePilot for HaltsBySeed {
    fn hand_rule(&self) -> HandRule {
        HandRule::Legacy
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let mut pilot = FixturePilot::natural();
        if spec.action_seed.is_multiple_of(8) {
            pilot.halt_episodes.insert(spec.episode);
        }
        pilot.play(spec, caps)
    }
}

/// The digests of this test and the next were calculated apart from this
/// crate, from the record format, the seeds and the scripted outcomes. They
/// hold for the card ids of this registry.
#[test]
fn issue1342_old_rule_training_records_keep_their_bytes() {
    let pool = pool();
    let config = TrainingPodConfig::uniform_a2(PodUse::Test, "test", "v1", 0, 2);
    for (record_version, digest) in [
        (
            PodRecordVersion::V2,
            "4b2fb315689582c8d74ae6f42c53f2095178facd82c6ef3450d6158cbcba3bb9",
        ),
        (
            PodRecordVersion::V3,
            "98742fc6466639e0589113a6e3a18c675a063af3ee4b9684b0d0abc30808e566",
        ),
    ] {
        let mut chairs = uniform_training_chairs(training_roles_with_older([6, 7]).unwrap());
        let options = TrainingPodOptions {
            record_version,
            ..TrainingPodOptions::default()
        };
        let pod = run_training_pod_with_options(
            &pool,
            &config,
            &mut chairs,
            &HaltsBySeed,
            &options,
            None,
        )
        .unwrap();
        assert_eq!(pod.record.halts.len(), 11);
        let line = pod.record.to_json_line();
        assert_eq!(sha256_hex(line.as_bytes()), digest, "{record_version:?}");
    }
}

#[test]
fn issue1342_old_rule_read_records_keep_their_bytes() {
    let pool = pool();
    for (record_version, digest) in [
        (
            PodRecordVersion::V2,
            "87b6cbed1b23811a765d01dfde66a0a36e027c8125c37866bccf0915ad2c2b2b",
        ),
        (
            PodRecordVersion::V3,
            "61199e5e05ac0d8586742e10039e6298f362f8845df92952af7b23c5408589ae",
        ),
    ] {
        let options = ReadPlanRunOptions {
            execution: 0,
            workers: 2,
            host: "test-host",
            watchdog_override: None,
            journal: None,
            record_version,
            pilot_sample_denom: 0,
        };
        let pod = execute_read_plan_v1(
            &pool,
            &aa_plan(0, 0),
            &UniformSeatFactory,
            &FixturePilot::natural(),
            &options,
        )
        .unwrap();
        let text = to_canonical_pretty_json(&pod.record).unwrap();
        assert_eq!(sha256_hex(text.as_bytes()), digest, "{record_version:?}");
    }
}

/// `text` with every measured time set to 0.
fn timeless(text: &str) -> String {
    let parts: Vec<&str> = text
        .split("\"elapsed_ms\":")
        .map(|part| part.trim_start_matches(|c: char| c.is_ascii_digit()))
        .collect();
    parts.join("\"elapsed_ms\":0")
}

/// A v3 set leaves the files that the conformance cases recorded: played in
/// process, under supervision, and with a worker that dies after three games.
#[test]
fn issue1342_old_rule_sets_keep_their_files() {
    const CASES: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/cube_v1/m5_conformance_cases.json"
    );
    let cases: Value = serde_json::from_str(&fs::read_to_string(CASES).unwrap()).unwrap();
    let recorded = |tree: &str| -> BTreeMap<String, String> {
        let files = cases["trees"][tree]["files"].as_object().unwrap();
        let in_exec = files.iter().filter_map(|(path, text)| {
            let (_, name) = path.split_once("/exec-0/")?;
            let blob = text["blob"].as_str().map(|digest| &cases["blobs"][digest]);
            let text = blob.unwrap_or(text).as_str().unwrap();
            Some((name.to_owned(), text.to_owned()))
        });
        in_exec.collect()
    };
    let (pool, pilot) = (pool(), FixturePilot::natural());
    for (supervised, dies_after, tree) in [
        (false, None, "plan_published"),
        (true, None, "plan_published"),
        (true, Some(3), "plan_died"),
    ] {
        let scratch = Scratch::new("hand-rule-set");
        let set_dir = scratch.0.join("test/v1/fixed");
        write_set(&set_dir, &[aa_plan(0, 0)]);
        if supervised {
            let worker = JournalWorker {
                pool: &pool,
                pilot: &pilot,
                die_after: dies_after.map(|games| (0, games)).into_iter().collect(),
                drop_sidecar: None,
            };
            supervise(&set_dir, &pool, &worker, None).unwrap();
        } else {
            run_plan_set_execution_with_options(
                &pool,
                &set_dir,
                0,
                &UniformSeatFactory,
                &pilot,
                &verification(),
                1,
                None,
                M5,
            )
            .unwrap();
        }
        let written: BTreeMap<String, String> = dump_tree(&set_dir.join("exec-0"))["files"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, text)| (name.clone(), timeless(text.as_str().unwrap())))
            .collect();
        let recorded = recorded(tree);
        assert_eq!(recorded.len(), 4, "{tree}");
        let names: BTreeSet<&String> = recorded.keys().chain(written.keys()).collect();
        for name in names {
            assert!(
                written.get(name) == recorded.get(name),
                "{name} of {tree} differs, supervised: {supervised}"
            );
        }
    }
}

/// An input or a saved run that asks for v4 records is refused like one that
/// asks for any other unknown version.
#[test]
fn issue1342_v4_is_an_unknown_version_to_every_reader() {
    const UNKNOWN: &str = "unknown variant `v4`, expected `v2` or `v3`";
    let error = serde_json::from_value::<PodRecordVersion>(Value::from("v4")).unwrap_err();
    assert_eq!(error.to_string(), UNKNOWN);

    let scratch = Scratch::new("hand-rule-saved-run");
    let config = RunConfig::shakedown(&scratch.0, "b1", Segment::BuilderOnly);
    let mut saved = serde_json::to_value(&config).unwrap();
    saved["pod_record_version"] = Value::from("v4");
    fs::write(scratch.0.join("run.json"), saved.to_string()).unwrap();
    fs::create_dir(scratch.0.join("stops")).unwrap();
    let error = stop_paths(&scratch.0).unwrap_err().to_string();
    assert!(error.contains(UNKNOWN), "{error}");
}

/// The answer of everything that would store a by-name pod.
fn refusal() -> PodRunnerError {
    PodRunnerError::InvalidPlan(
        "by-name pods can't be stored yet, see #1342: use the old hand rule and record version v2 or v3"
            .to_owned(),
    )
}

type Case = (HandRule, PodRecordVersion);

/// The pairs of rule and version that every entry refuses. An entry without a
/// pilot or launcher can only get the first.
static CLOSED: [Case; 4] = [(Legacy, V4), (ByNameV2, V2), (ByNameV2, V3), (ByNameV2, V4)];

/// A pilot and launcher that nothing may ask to play.
struct Unasked(HandRule);

impl GamePilot for Unasked {
    fn hand_rule(&self) -> HandRule {
        self.0
    }

    fn play(&self, _: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        panic!("a refused pilot was asked to play")
    }

    fn prepare_attempt(&self) -> Option<AttemptOutcome> {
        panic!("a refused pilot was asked to get ready")
    }
}

impl PodWorkerLauncher for Unasked {
    fn hand_rule(&self) -> HandRule {
        self.0
    }

    fn run_pod(
        &self,
        _: &ReadPlanV1,
        _: &Path,
        _: &Path,
        _: &Path,
        _: &Path,
        _: u64,
    ) -> Result<SupervisedPodOutcome, PodRunnerError> {
        panic!("a refused launcher was asked to run a pod")
    }
}

/// The games of [`FixturePilot`], played by the given rule.
struct Plays(HandRule);

impl GamePilot for Plays {
    fn hand_rule(&self) -> HandRule {
        self.0
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        FixturePilot::natural().play(spec, caps)
    }
}

/// Plays `count` games with room for retries.
fn play_games(
    pilot: &(dyn GamePilot + Sync),
    record_version: PodRecordVersion,
    count: u32,
) -> Result<Vec<PodGameRecord>, PodRunnerError> {
    let tasks: Vec<GameTask> = (0..count)
        .map(|game| GameTask {
            game,
            group: 0,
            role: GameRole::Reference,
            pairing: None,
            decks: [0, 1],
            chairs: [Some(0), Some(1)],
            seats: [0, 1],
            arms: ["fixture", "stated"].map(str::to_owned),
            seat_rule: SeatRule::Schedule,
            game_seed: 1,
            episode: u64::from(game),
        })
        .collect();
    let options = ExecOptions {
        namespace: "test",
        run: "v1",
        pod_index: 0,
        caps: PodCaps::training_a2(),
        watchdog_override: None,
        workers: 1,
        host: "test-host",
        stop_on_watchdog: true,
        record_version,
        pilot_sample_denom: 0,
        on_game_complete: None,
    };
    let decks = [Deck::default(), Deck::default()];
    execute_game_tasks_with_options(&tasks, &decks, pilot, &options).map(|played| played.games)
}

/// Plays the pod of `aa_plan(0, 0)` in this process.
fn read_pod(
    pool: &CubePool,
    pilot: &(dyn GamePilot + Sync),
    record_version: PodRecordVersion,
    journal: Option<&PodProgressJournal>,
) -> Result<ReadPlanPodOutput, PodRunnerError> {
    let options = ReadPlanRunOptions {
        execution: 0,
        workers: 1,
        host: "test-host",
        watchdog_override: None,
        journal,
        record_version,
        pilot_sample_denom: M5.pilot_sample_denom,
    };
    execute_read_plan_v1(pool, &aa_plan(0, 0), &UniformSeatFactory, pilot, &options)
}

/// Writes the files of a pod that [`read_pod`] played.
fn write_outputs(
    exec_dir: &Path,
    pod: &ReadPlanPodOutput,
    record_version: PodRecordVersion,
) -> Result<(), PodRunnerError> {
    let set_options = ReadPlanSetOptions {
        record_version,
        ..M5
    };
    let outputs = ReadPodOutputs {
        record: &pod.record,
        timings: &pod.timings,
        pilot_sample: pod.pilot_sample.as_ref(),
        diagnostics: &pod.diagnostics,
    };
    write_read_pod_outputs(exec_dir, &aa_plan(0, 0), set_options, outputs).map(drop)
}

/// Everything that plays, writes, continues or accepts a read pod refuses
/// by-name play before it asks a pilot or launcher and before it touches a
/// file. The calibration ring and the training driver have their own tests.
#[test]
fn issue1342_closed_read_entries_refuse_by_name_play() {
    type Call<'a> = &'a dyn Fn(
        &(dyn GamePilot + Sync),
        &dyn PodWorkerLauncher,
        PodRecordVersion,
    ) -> Result<(), PodRunnerError>;

    let (pool, pilot, plan) = (pool(), FixturePilot::natural(), aa_plan(0, 0));
    let worker = JournalWorker {
        pool: &pool,
        pilot: &pilot,
        die_after: BTreeMap::new(),
        drop_sidecar: None,
    };
    let scratch = Scratch::new("hand-rule-closed");
    let root = &scratch.0;
    let [in_process, supervised, finished] = ["in-process", "supervised", "finished"].map(|name| {
        let set_dir = root.join(name).join("test/v1/fixed");
        write_set(&set_dir, std::slice::from_ref(&plan));
        set_dir
    });
    supervise(&finished, &pool, &worker, None).unwrap();
    // The journal of a worker that died after three games, and a new one.
    let died = root.join("died.journal.jsonl");
    let lines = real_journal(root, &pool, &plan, M5);
    fs::write(&died, joined(&lines[..4])).unwrap();
    let journal = PodProgressJournal::create(root.join("new.journal.jsonl")).unwrap();
    let pod = read_pod(&pool, &pilot, V3, None).unwrap();
    let options = |record_version| ReadPlanSetOptions {
        record_version,
        ..M5
    };

    let entries: [(&str, &[Case], Call<'_>); 6] = [
        ("execute_read_plan_v1", &CLOSED, &|pilot, _, version| {
            read_pod(&pool, pilot, version, Some(&journal)).map(drop)
        }),
        (
            "finalize_stopped_pod_from_journal",
            &CLOSED[..1],
            &|_, _, version| {
                finalize_stopped_pod_from_journal(&plan, &died, None, options(version), 0).map(drop)
            },
        ),
        ("write_read_pod_outputs", &CLOSED[..1], &|_, _, version| {
            write_outputs(&root.join("outputs"), &pod, version)
        }),
        (
            "run_plan_set_execution_with_window",
            &CLOSED,
            &|pilot, _, version| {
                run_plan_set_execution_with_window(
                    &pool,
                    &in_process,
                    0,
                    &UniformSeatFactory,
                    pilot,
                    &verification(),
                    1,
                    None,
                    options(version),
                    None,
                )
                .map(drop)
            },
        ),
        (
            "supervise_plan_set_execution_with_window",
            &CLOSED,
            &|_, launcher, version| {
                supervise_plan_set_execution_with_window(
                    &pool,
                    &supervised,
                    0,
                    &UniformSeatFactory,
                    &verification(),
                    launcher,
                    options(version),
                    None,
                )
                .map(drop)
            },
        ),
        (
            "accept_m5_plan_execution",
            &CLOSED[..1],
            &|_, _, version| accept_m5_plan_execution(&finished, 0, options(version)).map(drop),
        ),
    ];
    let before = dump_tree(root);
    for (name, cases, call) in &entries {
        for &(rule, version) in *cases {
            let unasked = Unasked(rule);
            assert_eq!(
                call(&unasked, &unasked, version),
                Err(refusal()),
                "{name}: {rule:?}, {version:?}"
            );
            assert!(
                dump_tree(root) == before,
                "{name} changed a file: {rule:?}, {version:?}"
            );
        }
    }
    // By the old rule, the same calls go through.
    for (name, _, call) in &entries {
        assert_eq!(call(&pilot, &worker, V3), Ok(()), "{name}");
    }
}

/// Neither function that makes a pod record plays by name, whatever the pod
/// is for: a finished record could go straight into a report or a file.
#[test]
fn issue1342_closed_pod_functions_refuse_by_name_play() {
    let pool = pool();
    let training = |config: &TrainingPodConfig, pilot: &(dyn GamePilot + Sync), record_version| {
        let mut chairs = uniform_training_chairs(training_roles_with_older([6, 7]).unwrap());
        let options = TrainingPodOptions {
            record_version,
            ..TrainingPodOptions::default()
        };
        run_training_pod_with_options(&pool, config, &mut chairs, pilot, &options, None).map(drop)
    };
    let deck = ReadDeckSpec {
        source: DeckSource::Build,
        chair: Some(0),
        build: Some(0),
        builder: BuilderRef::uniform(),
        build_seed: Some(0),
        cards: vec![0; 40],
        build_rows: None,
        dealt: None,
    };
    for (training_use, read_use, namespace) in [
        (PodUse::Test, PodUse::Test, "test"),
        (PodUse::Training, PodUse::ReadA, "fixture-pods"),
    ] {
        let config = TrainingPodConfig::uniform_a2(training_use, namespace, "v1", 0, 1);
        for (rule, version) in CLOSED {
            assert_eq!(
                training(&config, &Unasked(rule), version),
                Err(refusal()),
                "{namespace}: {rule:?}, {version:?}"
            );
        }
        assert_eq!(training(&config, &Plays(Legacy), V3), Ok(()), "{namespace}");
        let plan = ReadPlan {
            pod_use: read_use,
            namespace: namespace.to_owned(),
            run: "v1".to_owned(),
            pod_index: 0,
            seeds: PodSeeds::for_read(1, 2, None, namespace, namespace),
            pins: PodPins::default(),
            pilot: PilotInfo::uniform(),
            caps: PodCaps::read_a2(),
            chairs: Vec::new(),
            decks: vec![deck.clone(); 2],
            games: vec![ReadGameSpec {
                group: 0,
                role: GameRole::Cross,
                pairing: None,
                decks: [0, 1],
                chairs: [Some(0), Some(1)],
                seats: [0, 1],
                game_seed: 1,
                episode: 0,
            }],
            paired_builds: Vec::new(),
        };
        assert_eq!(
            run_read_plan(&plan, &Unasked(ByNameV2), 1),
            Err(refusal()),
            "{namespace}"
        );
        let record = run_read_plan(&plan, &Plays(Legacy), 1).unwrap();
        assert_eq!(record.games.len(), 1, "{namespace}");
    }
}

/// A pilot plays only the versions of its own rule. A wrong pair is refused
/// even if there is no game to play.
#[test]
fn issue1342_closed_games_are_played_in_a_version_of_their_rule() {
    for (rule, version, fits) in [
        (Legacy, V2, true),
        (Legacy, V3, true),
        (Legacy, V4, false),
        (ByNameV2, V2, false),
        (ByNameV2, V3, false),
        (ByNameV2, V4, true),
    ] {
        for count in [0, 2] {
            if fits {
                let games = play_games(&Plays(rule), version, count).unwrap();
                assert_eq!(games.len(), count as usize, "{rule:?}, {version:?}");
                for game in &games {
                    assert_eq!(game.hand_rule, rule, "{version:?}");
                    assert_eq!(game.attempts[0].v3, version != V2, "{version:?}");
                }
            } else {
                let refused = format!(
                    "a pilot of hand rule {rule:?} can't play {version:?} games, see #1342"
                );
                assert_eq!(
                    play_games(&Unasked(rule), version, count),
                    Err(PodRunnerError::InvalidPlan(refused))
                );
            }
        }
    }
    // Written down, a by-name game is a v3 one: only its rule in memory tells.
    let old = play_games(&Plays(Legacy), V3, 2).unwrap();
    let by_name = play_games(&Plays(ByNameV2), V4, 2).unwrap();
    assert_ne!(old, by_name);
    assert_eq!(
        serde_json::to_string(&old).unwrap(),
        serde_json::to_string(&by_name).unwrap()
    );
}

/// A worker that can't be trusted ends no game: the pod stops, and the
/// attempt isn't played again.
#[test]
fn issue1342_closed_worker_error_stops_the_pod() {
    struct Fails(AtomicU64);
    impl GamePilot for Fails {
        fn hand_rule(&self) -> HandRule {
            Legacy
        }

        fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
            self.0.fetch_add(1, Ordering::Relaxed);
            AttemptOutcome {
                end: GameEnd::SessionError {
                    code: ATTEMPT_WORKER_IO.to_owned(),
                    message: "no reset evidence".to_owned(),
                },
                ..FixturePilot::natural().play(spec, caps)
            }
        }
    }
    let pilot = Fails(AtomicU64::new(0));
    assert_eq!(
        play_games(&pilot, V3, 1),
        Err(PodRunnerError::Io("no reset evidence".to_owned()))
    );
    assert_eq!(pilot.0.load(Ordering::Relaxed), 1);
}

/// A journal refuses a by-name game before it writes any of it.
#[test]
fn issue1342_closed_journal_refuses_a_by_name_game() {
    let scratch = Scratch::new("hand-rule-journal");
    let path = scratch.0.join("pod.journal.jsonl");
    let journal = PodProgressJournal::create(path.clone()).unwrap();
    let old = play_games(&Plays(Legacy), V3, 1).unwrap();
    let by_name = play_games(&Plays(ByNameV2), V4, 1).unwrap();
    journal.record_game(&old[0], &[], None).unwrap();
    let line = fs::read_to_string(&path).unwrap();
    assert!(line.starts_with("{\"kind\":\"game\","), "{line}");
    assert_eq!(
        journal.record_game(&by_name[0], &[], None),
        Err(refusal().to_string())
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), line);
    // The next old game follows the first.
    journal.record_game(&old[0], &[], None).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), line.repeat(2));
}

/// The writer of a pod's files looks at the record itself, not only at its
/// options, and does so before the first file, the diagnostics.
#[test]
fn issue1342_closed_by_name_record_is_not_written_as_v3() {
    let scratch = Scratch::new("hand-rule-outputs");
    // A panic gives the pod diagnostics.
    let pilot = FixturePilot {
        panic_episode: Some(aa_plan(0, 0).games[0].episode),
        ..FixturePilot::natural()
    };
    let pod = read_pod(&pool(), &pilot, V3, None).unwrap();
    assert!(!pod.diagnostics.is_empty());
    let changes: [fn(&mut PodRecord); 4] = [
        |record| record.schema = V4.schema_str(),
        |record| record.interfaces = V4.interfaces_str(),
        |record| (record.schema, record.interfaces) = (V4.schema_str(), V4.interfaces_str()),
        |record| record.games[31].hand_rule = ByNameV2,
    ];
    for (index, change) in changes.into_iter().enumerate() {
        let mut changed = pod.clone();
        change(&mut changed.record);
        assert_eq!(
            write_outputs(&scratch.0, &changed, V3),
            Err(refusal()),
            "{index}"
        );
        assert_eq!(fs::read_dir(&scratch.0).unwrap().count(), 0, "{index}");
    }
    write_outputs(&scratch.0, &pod, V3).unwrap();
}

/// v4 is the v3 layout played by name, under its two reserved names. No input
/// or file can ask for it.
#[test]
fn issue1342_closed_v4_has_its_reserved_names() {
    assert_eq!(V4.schema_str(), "mtg-kernel-cube-pod-record/v4");
    assert_eq!(V4.interfaces_str(), "m4-interfaces/v4");
    assert_eq!(
        [V2, V3, V4].map(PodRecordVersion::hand_rule),
        [Legacy, Legacy, ByNameV2]
    );
    assert_eq!(
        [V2, V3, V4].map(PodRecordVersion::is_v3),
        [false, true, true]
    );
    assert!(serde_json::to_value(V4).is_err());
}

/// Today's reader refuses the pinned v3 read record under either v4 name. The
/// Python reader has the same test.
#[test]
fn issue1342_closed_v4_names_are_not_read() {
    let pod = read_pod(&pool(), &FixturePilot::natural(), V3, None).unwrap();
    let text = to_canonical_pretty_json(&pod.record).unwrap();
    validate_pod_record_json(&text).unwrap();
    let schema = text.replacen(V3.schema_str(), V4.schema_str(), 1);
    let interfaces = text.replacen(V3.interfaces_str(), V4.interfaces_str(), 1);
    let both = schema.replacen(V3.interfaces_str(), V4.interfaces_str(), 1);
    for renamed in [schema, interfaces, both] {
        assert_ne!(renamed, text);
        let error = validate_pod_record_json(&renamed).unwrap_err();
        assert!(
            error.starts_with("schema/interfaces version mismatch"),
            "{error}"
        );
    }
}
