//! M5 PR4 launcher tests: D12's `m5-calibrate` stage (admission, the read-only
//! plan, the ring under read rules and its Full-mode window), the dose ordinal
//! map, and the read stages' set parsing.

use super::d9_tests::m5_certified_fixture;
use super::*;
use m5::calibrate::{self, CalibrationLine, CalibrationStop, Ended};
use mtg_kernel::cube_pod_runner_v1::{
    ATTEMPT_PROCESS_DEATH, WATCHDOG_CLASSIFICATION, WATCHDOG_CODE, WATCHDOG_REASON,
};
use mtg_kernel::cube_seat_v1::PilotSampleCounts;
use std::collections::BTreeMap;

/// The spec's manifest with one more entry, re-pinned.
fn with_entry(root: &Path, spec: &mut Value, kind: &str, body: Value) {
    let path = spec["manifest"]["path"].as_str().unwrap().to_owned();
    let mut manifest = fs::read_to_string(path).unwrap();
    let seq = manifest.matches("## Entry ").count() + 1;
    append_entry(&mut manifest, seq, kind, body);
    m5_use_manifest(root, spec, &manifest);
}

/// D12's binding of `run`: Full mode on the spec's census.
fn calibration_entry(spec: &Value, run: &str) -> Value {
    json!({"run":run,"tripwire":{"mode":"full","baseline":spec["baseline"]["pin"]}})
}

fn calibrate_args(root: &Path, run: &str) -> Args {
    m5_args(root, "m5-calibrate", run)
}

/// Writes the inputs file and takes the run's lock file, outside any refusal
/// snapshot (the stage creates its lock before its plan).
fn calibration_lock(args: &Args, spec: &Value) -> fs::File {
    fs::write(&args.inputs, spec.to_string()).unwrap();
    fs::File::create(calibrate::lock_path(&args.root, &args.run)).unwrap()
}

/// The calibration plan of `run` on `spec`, through the stage's own admission.
fn plan_with(args: &Args, spec: &Value, lock: fs::File) -> ResultBox<calibrate::CalibrationPlan> {
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone())?;
    let admitted = m5::admit(&inputs)?;
    calibrate::plan(args, &inputs, &admitted, lock)
}

fn calibration_plan(args: &Args, spec: &Value) -> ResultBox<calibrate::CalibrationPlan> {
    let lock = calibration_lock(args, spec);
    plan_with(args, spec, lock)
}

/// A census baseline whose summary has one seen stop kind, `known`, in 5 of
/// 200,004 games, re-pinned in the spec and its manifest.
fn with_known_baseline(root: &Path, spec: &mut Value) {
    let games = 200_004u64;
    let summary = json!({"games":games,"completed":games - 5,"halted":5,
        "stop_kinds":[{"stop_kind":"known","games":5}],"cards":[],"order_errors":[],"stop_kind_mismatches":[],
        "tripwire":{"schema":"mtg-kernel-census-b-eligible/v2","games":games,"cards":[]}});
    let summary = write_pin(root, "m5-summary-known", summary.to_string().as_bytes());
    let auth = write_pin(
        root,
        "m5-authorization-known",
        b"Research lead, fixture authorization",
    );
    let mut pin = spec["baseline"]["pin"].clone();
    pin["summary_sha256"] = summary["sha256"].clone();
    pin["authorization_sha256"] = auth["sha256"].clone();
    pin.as_object_mut().unwrap().remove("manifest_sha256");
    let manifest = write_pin(root, "m5-census-manifest-known", pin.to_string().as_bytes());
    pin["manifest_sha256"] = manifest["sha256"].clone();
    spec["baseline"] = json!({"pin":pin,"summary":summary["path"],"manifest":manifest["path"],
        "authorization":auth["path"]});
    let state = spec["initial_state_sha256"].as_str().unwrap().to_owned();
    m5_write_manifest(root, spec, json!({}), &state);
}

/// A deterministic ring pilot: every game ends naturally after 4 decisions,
/// won by p0 on even episodes, except the scripted game ends (by the deck pair
/// and env seed of the game, so each logical game is addressed exactly).
struct RingPilot {
    ends: BTreeMap<u64, GameEnd>,
}

impl RingPilot {
    fn natural() -> Self {
        Self {
            ends: BTreeMap::new(),
        }
    }
}

impl GamePilot for RingPilot {
    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.play_sampled(spec, caps)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
        let end = self
            .ends
            .get(&spec.env_seed)
            .cloned()
            .unwrap_or(GameEnd::Natural {
                winner_seat: Some(spec.seats[(spec.episode % 2) as usize]),
                reason: "life".to_owned(),
            });
        AttemptOutcome {
            decisions: 4,
            physical_decisions: Some(4),
            policy_steps: Some(4),
            end,
            last_action_source: None,
            first_player_seat: Some(spec.seats[0]),
            last_acting_seat: Some(spec.seats[1]),
            pilot_sample: Some(PilotSampleCounts {
                decisions: 4,
                chosen_null: 4,
                offered_decisions_null: 4,
                offered_actions_null: 4,
                ..PilotSampleCounts::default()
            }),
        }
    }
}

/// The env seed of ring game `index`: attempt 0 of its deal's game seed.
fn ring_env_seed(plan: &calibrate::CalibrationPlan, index: usize) -> u64 {
    mtg_kernel::cube_draft_v1::derive_seed(
        plan.ring.games[index].game_seed,
        mtg_kernel::cube_draft_v1::SeedStream::GameEnv,
        0,
    )
}

fn halt(reason: &str) -> GameEnd {
    GameEnd::Terminal {
        code: "halt".to_owned(),
        classification: "engine_halted".to_owned(),
        reason: reason.to_owned(),
    }
}

fn read_lines(exec_dir: &Path) -> Vec<CalibrationLine> {
    fs::read_to_string(exec_dir.join("games.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn stop_record(exec_dir: &Path) -> CalibrationStop {
    serde_json::from_slice(&fs::read(exec_dir.join("stop.json")).unwrap()).unwrap()
}

#[test]
fn m5_calibration_runs_are_v_n_and_need_their_entry_before_any_write() {
    let root = Scratch::new();
    for bad in ["v0", "v01", "b1", "v", "1"] {
        let argv = [
            "m5-calibrate".to_owned(),
            root.0.display().to_string(),
            bad.to_owned(),
            "inputs".to_owned(),
            "--threads".to_owned(),
            "1".to_owned(),
        ];
        assert!(Args::parse(&argv).is_err(), "{bad}");
    }
    let (_, mut spec) = m5_certified_fixture(&root.0);
    let args = calibrate_args(&root.0, "v1");
    let lock = calibration_lock(&args, &spec);
    let error = m5_unchanged(&root.0, || {
        plan_with(&args, &spec, lock).err().unwrap().to_string()
    });
    assert!(error.contains("no m5_calibration entry for v1"), "{error}");
    // Another census in the entry is refused too, before any write.
    let mut wrong = calibration_entry(&spec, "v1");
    wrong["tripwire"]["baseline"]["run"] = json!("census-b-r9");
    with_entry(&root.0, &mut spec, "m5_calibration", wrong);
    let lock = calibration_lock(&args, &spec);
    let error = m5_unchanged(&root.0, || {
        plan_with(&args, &spec, lock).err().unwrap().to_string()
    });
    assert!(error.contains("Full mode on the Gate 2 census"), "{error}");
    assert!(!root.0.join("m5-calibration").exists());
}

#[test]
fn m5_calibration_plays_the_ring_under_read_rules_and_publishes_last() {
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    let entry = calibration_entry(&spec, "v1");
    with_entry(&root.0, &mut spec, "m5_calibration", entry);
    let args = calibrate_args(&root.0, "v1");
    let plan = calibration_plan(&args, &spec).unwrap();
    assert_eq!(plan.execution, 0);
    assert_eq!(plan.ring.games.len(), 1024);
    assert_eq!(plan.ring.decks.len(), 32);
    // Seeds are keyed by namespace and run, never by execution or ordinal.
    let inputs: m5::M5Inputs = serde_json::from_value(spec.clone()).unwrap();
    let admitted = m5::admit(&inputs).unwrap();
    let v2 = calibrate::Ring::deal(admitted.pool(), "v2").unwrap();
    assert_ne!(plan.ring.games[0].game_seed, v2.games[0].game_seed);
    let receipt = calibrate::apply(&plan, &root.0, 2, "host-a", &RingPilot::natural()).unwrap();
    assert_eq!(receipt.ended, Ended::Complete);
    assert_eq!(
        (receipt.observed_games, receipt.planned_games),
        (1024, 1024)
    );
    assert!(receipt.stop.is_none() && receipt.watchdog_halts.is_empty());
    let exec_dir = root.0.join("m5-calibration/v1/exec-0");
    let lines = read_lines(&exec_dir);
    assert_eq!(lines.len(), 1024);
    assert!(lines
        .iter()
        .enumerate()
        .all(|(i, line)| line.index == i as u64));
    assert_eq!(lines[9].matchup, 1);
    assert_eq!(
        lines[9].seat_decks,
        [1, 0].map(|d| lines[9].matchup_decks[d])
    );
    // The receipt is the record of the execution: it pins its hashed files.
    let read = calibrate::read_execution(&exec_dir).unwrap();
    assert_eq!(read, receipt);
    assert!(
        !String::from_utf8(fs::read(exec_dir.join("execution.json")).unwrap())
            .unwrap()
            .contains("host-a")
    );
    // A finished execution 0 without a watchdog halt allows no rerun.
    let error = calibration_plan(&args, &spec).err().unwrap().to_string();
    assert!(
        error.contains("only a watchdog halt allows a rerun"),
        "{error}"
    );
}

#[test]
fn m5_calibration_a_rate_firing_on_the_last_game_keeps_every_game_and_voids_the_ring() {
    // A3: the census baseline sees `known` in 5 of 200,004 games. Eleven of
    // the ring's 1,024 games halt with it: the rate rule can only decide when
    // the window closes on the last game, so the ring is observed in full and
    // still void, from its own stop record.
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    with_known_baseline(&root.0, &mut spec);
    let entry = calibration_entry(&spec, "v1");
    with_entry(&root.0, &mut spec, "m5_calibration", entry);
    let args = calibrate_args(&root.0, "v1");
    let plan = calibration_plan(&args, &spec).unwrap();
    let halted: Vec<usize> = (0..11).map(|k| 7 + 93 * k).collect();
    let pilot = RingPilot {
        ends: halted
            .iter()
            .map(|&i| (ring_env_seed(&plan, i), halt("known")))
            .collect(),
    };
    // Two seat orders of a deal share the env seed, so both halt.
    let receipt = calibrate::apply(&plan, &root.0, 3, "host-a", &pilot).unwrap();
    let exec_dir = root.0.join("m5-calibration/v1/exec-0");
    assert_eq!(receipt.observed_games, 1024);
    assert_eq!(receipt.ended, Ended::Interrupted);
    assert_eq!(receipt.stop.as_deref(), Some("tripwire"));
    let stop = stop_record(&exec_dir);
    assert_eq!(
        (stop.kind.as_str(), stop.game, stop.observed_games),
        ("tripwire", 1023, 1024)
    );
    let firing = stop.firing.unwrap();
    assert!(matches!(
        firing.rule,
        mtg_kernel::cube_training_driver_v1::TripwireRule::StopKind { ref stop_kind, rate_threshold_bits: Some(_), .. }
            if stop_kind == "known"
    ));
    let lines = read_lines(&exec_dir);
    assert_eq!(lines.len(), 1024);
    assert!(lines.iter().filter(|line| !line.completed).count() >= 11);
}

#[test]
fn m5_calibration_a_count_firing_is_decided_at_its_game_and_cancels_nothing() {
    // An unseen stop kind fires at its fifth game; every game is still played.
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    let entry = calibration_entry(&spec, "v1");
    with_entry(&root.0, &mut spec, "m5_calibration", entry);
    let plan = calibration_plan(&calibrate_args(&root.0, "v1"), &spec).unwrap();
    // Deals 100, 200, 300 (two seat orders each) halt with an unseen kind.
    let pilot = RingPilot {
        ends: [200usize, 400, 600]
            .iter()
            .map(|&i| (ring_env_seed(&plan, i), halt("unseen")))
            .collect(),
    };
    let receipt = calibrate::apply(&plan, &root.0, 2, "host-a", &pilot).unwrap();
    let stop = stop_record(&root.0.join("m5-calibration/v1/exec-0"));
    assert_eq!(receipt.observed_games, 1024);
    assert_eq!(stop.kind, "tripwire");
    // Halted games: 200, 201, 400, 401, 600, ...: the fifth is game 600.
    assert_eq!(stop.game, 600);
}

#[test]
fn m5_calibration_a_worker_death_stops_the_ring_with_its_finalized_prefix() {
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    let entry = calibration_entry(&spec, "v1");
    with_entry(&root.0, &mut spec, "m5_calibration", entry);
    let plan = calibration_plan(&calibrate_args(&root.0, "v1"), &spec).unwrap();
    let death = GameEnd::SessionError {
        code: ATTEMPT_PROCESS_DEATH.to_owned(),
        message: "exit code 101 at C:\\Users\\runner".to_owned(),
    };
    let pilot = RingPilot {
        ends: BTreeMap::from([(ring_env_seed(&plan, 40), death)]),
    };
    let receipt = calibrate::apply(&plan, &root.0, 1, "host-a", &pilot).unwrap();
    let exec_dir = root.0.join("m5-calibration/v1/exec-0");
    assert_eq!(receipt.ended, Ended::Interrupted);
    assert_eq!(receipt.observed_games, 40);
    let stop = stop_record(&exec_dir);
    assert_eq!((stop.kind.as_str(), stop.game), ("process_death", 40));
    // The exit text is only in the unhashed sidecar.
    assert!(!fs::read_to_string(exec_dir.join("stop.json"))
        .unwrap()
        .contains("Users"));
    assert!(fs::read_to_string(exec_dir.join("stop.error.txt"))
        .unwrap()
        .contains("exit code 101"));
    assert_eq!(read_lines(&exec_dir).len(), 40);
    // The sidecar is the prefix's own.
    let sidecar: calibrate::CalibrationPilotPath =
        serde_json::from_slice(&fs::read(exec_dir.join("pilot_path.json")).unwrap()).unwrap();
    assert_eq!(sidecar.total_games, 40);
    assert_eq!(sidecar.sample_denom, 16);
    assert_eq!(sidecar.sampled_decisions, 4 * sidecar.sampled_games);
}

#[test]
fn m5_calibration_watchdog_rerun_classifies_a_hang_and_a_watchdog_stop() {
    let watchdog = GameEnd::Terminal {
        code: WATCHDOG_CODE.to_owned(),
        classification: WATCHDOG_CLASSIFICATION.to_owned(),
        reason: WATCHDOG_REASON.to_owned(),
    };
    for (rerun_game, kind) in [(50usize, "hang"), (70usize, "watchdog_stop")] {
        let root = Scratch::new();
        let (_, mut spec) = m5_certified_fixture(&root.0);
        let entry = calibration_entry(&spec, "v1");
        with_entry(&root.0, &mut spec, "m5_calibration", entry);
        let args = calibrate_args(&root.0, "v1");
        let plan = calibration_plan(&args, &spec).unwrap();
        let first = RingPilot {
            ends: BTreeMap::from([(ring_env_seed(&plan, 50), watchdog.clone())]),
        };
        let e0 = calibrate::apply(&plan, &root.0, 1, "host-a", &first).unwrap();
        // Execution 0 plays on past its expiry, is void, and names the game.
        assert_eq!(e0.ended, Ended::Complete);
        assert_eq!(e0.observed_games, 1024);
        assert_eq!(e0.watchdog_halts, vec![50, 51]);
        assert!(e0.stop.is_none());
        drop(plan);
        let plan = calibration_plan(&args, &spec).unwrap();
        assert_eq!(plan.execution, 1);
        let second = RingPilot {
            ends: BTreeMap::from([(ring_env_seed(&plan, rerun_game), watchdog.clone())]),
        };
        let e1 = calibrate::apply(&plan, &root.0, 1, "host-a", &second).unwrap();
        assert_eq!(e1.ended, Ended::WatchdogStop, "{kind}");
        assert_eq!(e1.stop.as_deref(), Some(kind));
        let stop = stop_record(&root.0.join("m5-calibration/v1/exec-1"));
        assert_eq!(stop.game, rerun_game as u64);
        drop(plan);
        let error = calibration_plan(&args, &spec).err().unwrap().to_string();
        assert!(error.contains("one watchdog rerun"), "{error}");
    }
}

#[test]
fn m5_dose_ordinals_are_a_pure_function_of_the_q8_record() {
    // Rulings 4 and 6, with the same vector as tools/cube_v1/tests/test_m5_pr4.py.
    let (sizing, _) = mtg_kernel::cube_training_driver_v1::M5Sizing::from_q8_record(
        &serde_json::from_str(M5_Q8_S_0_09).unwrap(),
    )
    .unwrap();
    let marks = sizing.dose_ordinals();
    let labels: Vec<String> = marks.iter().map(|mark| mark.label()).collect();
    assert_eq!(
        labels,
        [
            "b1-40", "b1-80", "b1-120", "b1-159", "k1-80", "k1-160", "k1-240", "k1-317", "k2-64",
            "k2-128", "k2-192", "k2-256"
        ]
    );
    assert!(marks
        .iter()
        .enumerate()
        .all(|(i, mark)| mark.ordinal == i as u64));
    assert_eq!(sizing.b1_referral_ordinal(), 3);
}

#[test]
fn m5_read_sets_parse_their_lineage_and_ordinal() {
    use m5::reads::{parse_set, set_ordinal};
    assert_eq!(
        parse_set("dose-m5/v2/dose-3-restart-1"),
        Some((2, "v2".to_owned(), "dose-3-restart-1".to_owned()))
    );
    for bad in [
        "dose-d8/v1/dose-0",
        "dose-m5/v0/dose-0",
        "dose-m5/v1",
        "dose-m5/v1/a/b",
    ] {
        assert_eq!(parse_set(bad), None, "{bad}");
    }
    assert_eq!(set_ordinal("prep-dose-11"), Some(11));
    assert_eq!(set_ordinal("dose-0-restart-2"), Some(0));
    assert_eq!(set_ordinal("prep-panel"), None);
    assert_eq!(set_ordinal("dose-01"), None);
}

#[test]
fn m5_read_refuses_a_set_without_its_binding_before_any_write() {
    // Item 5: m5-read and m5-prep refuse a dose-m5 set without an m5_read_set
    // entry equal to its manifest and bound to the Gate 2 census, before any
    // execution starts.
    #[derive(serde::Deserialize)]
    struct Case {
        name: String,
        manifest_json: String,
    }
    #[derive(serde::Deserialize)]
    struct Cases {
        cases: Vec<Case>,
    }
    let cases: Cases = serde_json::from_str(include_str!(
        "../../tests/fixtures/cube_v1/dose_m5_restart_cases.json"
    ))
    .unwrap();
    let manifest_json = cases
        .cases
        .into_iter()
        .find(|case| case.name == "v1 dose-0 fresh")
        .unwrap()
        .manifest_json;
    let manifest: Value = serde_json::from_str(&manifest_json).unwrap();
    let root = Scratch::new();
    let (_, mut spec) = m5_certified_fixture(&root.0);
    let set_dir = root.0.join("dose-m5/v1/dose-0");
    fs::create_dir_all(&set_dir).unwrap();
    fs::write(set_dir.join("manifest.json"), &manifest_json).unwrap();
    spec["read_declaration"] = write_pin(&root.0, "a6.md", b"fixture declaration\n");
    let argv = |stage: &str| {
        [
            stage.to_owned(),
            root.0.display().to_string(),
            "dose-m5/v1/dose-0".to_owned(),
            root.0.join("m5-inputs").display().to_string(),
            "--execution".to_owned(),
            "0".to_owned(),
            "--threads".to_owned(),
            "1".to_owned(),
        ]
    };
    let args = Args::parse(&argv("m5-read")).unwrap();
    assert_eq!(args.execution, Some(0));
    for bad in ["dose-d8/v1/dose-0", "dose-m5/v0/dose-0"] {
        let mut argv = argv("m5-read");
        argv[2] = bad.to_owned();
        let args = Args::parse(&argv).unwrap();
        fs::write(&args.inputs, spec.to_string()).unwrap();
        let error = m5_launch_unchecked(&args).unwrap_err().to_string();
        assert!(error.contains("dose-m5/v<n>/<set>"), "{bad}: {error}");
    }
    let launch = |spec: &Value| {
        fs::write(&args.inputs, spec.to_string()).unwrap();
        let before = m5_tree(&set_dir, Path::new("/none"));
        let error = m5_launch_unchecked(&args).unwrap_err().to_string();
        assert_eq!(m5_tree(&set_dir, Path::new("/none")), before, "{error}");
        error
    };
    let error = launch(&spec);
    assert!(
        error.contains("no m5_read_set entry for dose-m5/v1/dose-0"),
        "{error}"
    );
    let entry = |plan_set: &Value| {
        json!({"namespace":"dose-m5","run":"v1","set":"dose-0","plan_set_sha256":plan_set,
            "units":manifest["units"],"reserved":manifest["reserved"],"replaces":manifest["replaces"],
            "retired":manifest["retired"],"panel_sha256":manifest["panel_sha256"],
            "tripwire":{"mode":"full","baseline":spec["baseline"]["pin"]}})
    };
    let mut wrong = spec.clone();
    with_entry(
        &root.0,
        &mut wrong,
        "m5_read_set",
        entry(&json!("00".repeat(32))),
    );
    let error = launch(&wrong);
    assert!(error.contains("differs from the set manifest"), "{error}");
    // A bound set gets past its binding, to its mark's published checkpoint,
    // which this fixture's B1 never trained.
    let mut bound = spec.clone();
    with_entry(
        &root.0,
        &mut bound,
        "m5_read_set",
        entry(&manifest["plan_set_sha256"]),
    );
    let error = launch(&bound);
    assert!(error.contains("commit.json"), "{error}");
    assert!(!set_dir.join("exec-0").exists());
    // m5-prep refuses a plan set as its stage.
    let prep = Args::parse(&argv("m5-prep")).unwrap();
    fs::write(&prep.inputs, bound.to_string()).unwrap();
    let error = m5_launch_unchecked(&prep).unwrap_err().to_string();
    assert!(
        error.contains("disagrees with its path or stage"),
        "{error}"
    );
}

#[test]
fn m5_dose_builders_are_the_marks_checkpoint_and_the_lineages_own_checkpoint_0() {
    // Ruling 6 and D11.8 item 1: every mark compares against its own lineage's
    // B1 checkpoint 0, loaded from that lineage's store.
    use m5::reads::{builder_pin_ok, lineage_initial_checkpoint, mark_checkpoint};
    use mtg_kernel::cube_pod_runner_v1::{BuilderKind, BuilderPin};
    use mtg_kernel::cube_read_plan_v1::DeckRow;
    use mtg_kernel::cube_training_driver_v1::{DoseMark, M5Phase};
    let (current, initial, other) = ("aa".repeat(32), "bb".repeat(32), "cc".repeat(32));
    let learned = |pin: &str| Some(BuilderPin::Checkpoint(pin.to_owned()));
    let pair = Some((current.as_str(), initial.as_str()));
    let ok =
        |row, kind, pin: Option<BuilderPin>, pair| builder_pin_ok(&row, kind, pin.as_ref(), pair);
    assert!(ok(
        DeckRow::Current,
        BuilderKind::Learned,
        learned(&current),
        pair
    ));
    assert!(ok(
        DeckRow::Initial,
        BuilderKind::Learned,
        learned(&initial),
        pair
    ));
    // Another lineage's checkpoint 0, the rows swapped, or an unpinned build is refused.
    assert!(!ok(
        DeckRow::Initial,
        BuilderKind::Learned,
        learned(&other),
        pair
    ));
    assert!(!ok(
        DeckRow::Current,
        BuilderKind::Learned,
        learned(&initial),
        pair
    ));
    assert!(!ok(DeckRow::Initial, BuilderKind::Uniform, None, pair));
    // The common opponent and prep-panel's drafts use no learned builder.
    assert!(ok(DeckRow::Opponent, BuilderKind::Dealt, None, pair));
    assert!(!ok(
        DeckRow::Opponent,
        BuilderKind::Learned,
        learned(&current),
        pair
    ));
    assert!(ok(DeckRow::Candidate, BuilderKind::Uniform, None, None));
    assert!(!ok(
        DeckRow::Current,
        BuilderKind::Learned,
        learned(&current),
        None
    ));
    // A mark's checkpoint u is update u - 1 of its phase's run in its lineage.
    let root = Path::new("R");
    let mark = |phase, update| DoseMark {
        ordinal: 0,
        phase,
        update,
    };
    assert_eq!(
        mark_checkpoint(root, 1, &mark(M5Phase::B1, 40)),
        root.join("b1").join("updates").join("update-0039")
    );
    assert_eq!(
        mark_checkpoint(root, 2, &mark(M5Phase::K1, 80)),
        root.join("k1r2").join("updates").join("update-0079")
    );
    assert_eq!(
        lineage_initial_checkpoint(root, 3),
        root.join("b3").join("initial/checkpoint.json")
    );
}
