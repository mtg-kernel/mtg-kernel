//! Only the test pilot records its reset. Both paths can yield the same opening record.
//! A by-name attempt therefore returns what its own reset selected.

use super::*;
use crate::cube_pod_runner_v1::{
    execute_game_tasks_with_options, AttemptRecord, ExecOptions, GameRole, GameTask, PodCaps,
    PodPilotSample, PodRecordVersion, SeatRule,
};
use crate::cube_seat_v1::{
    attempt_outcome, AttemptOutcome, AttemptSpec, ByNamePilot, ByNameReset, GamePilot, HandRule,
    PilotSampleCounts, TypedUniformPilot, UniformPilot,
};
use std::sync::Mutex;

const SEED: u64 = u64::from_be_bytes(*b"pod-test");
const CAPS: PodCaps = PodCaps {
    max_physical_decisions: 2,
    max_replays: 1,
    ..PodCaps::training_a2()
};

// Keep and mulligan both have a null source.
fn london_counts(decisions: u64) -> PilotSampleCounts {
    PilotSampleCounts {
        decisions,
        offered_decisions_null: decisions,
        offered_actions_null: 2 * decisions,
        chosen_null: decisions,
        ..Default::default()
    }
}

// One task per instance, with receipts in retry order.
struct Explicit<'a> {
    task: &'a GameTask,
    decks: [&'a Deck; 2],
    typed: bool,
    sampled: bool,
    receipts: Mutex<Vec<(u64, u64, CubeDealtResetV2)>>,
}

impl Explicit<'_> {
    fn drive(&self, spec: &AttemptSpec<'_>, caps: &GameCaps, sampled: bool) -> AttemptOutcome {
        assert_eq!(spec.decks, self.decks);
        assert_eq!(spec.seats, self.task.seats);
        assert_eq!(spec.episode, self.task.episode);
        assert_eq!(*caps, CAPS.game_caps());
        assert_eq!(sampled, self.sampled);
        let setup = GameSetup {
            decks: spec.decks,
            seats: spec.seats,
            episode: spec.episode,
            env_seed: spec.env_seed,
            action_seed: spec.action_seed,
        };
        let mut reset = CubeDealtResetV2::Unconfirmed;
        let (decisions, end, tally) =
            drive_uniform_attempt(&setup, caps, self.typed, sampled, Some(&mut reset));
        self.receipts
            .lock()
            .unwrap()
            .push((spec.env_seed, spec.action_seed, reset));
        assert_eq!(game_decision_counter().load(Ordering::Relaxed), decisions);
        let expected = sampled.then(|| london_counts(decisions));
        assert_eq!(tally.pilot_sample, expected);
        AttemptOutcome {
            decisions,
            physical_decisions: tally.physical_decisions,
            policy_steps: tally.policy_steps,
            end,
            last_action_source: tally.last_action_source,
            first_player_seat: tally.first_player_seat,
            last_acting_seat: tally.last_acting_seat,
            pilot_sample: tally.pilot_sample,
        }
    }
}

impl GamePilot for Explicit<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::ByNameV2
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.drive(spec, caps, false)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.drive(spec, caps, true)
    }
}

fn basics() -> [Deck; 2] {
    ["Island", "Forest"].map(|name| {
        let mut deck = Deck::default();
        deck.push(card_id_by_name(name).unwrap(), DECK_CARDS);
        deck
    })
}

fn check_cap(a: &AttemptRecord, task: &GameTask) {
    assert_eq!(a.first_player_seat, task.chairs[0]);
    assert_eq!(a.last_acting_seat, task.chairs[1]);
    assert_eq!(a.last_acting_arm.as_ref(), Some(&task.arms[1]));
    assert_eq!(a.last_action_source, None);
    assert_eq!(a.decisions, 2);
    assert_eq!((a.physical_decisions, a.policy_steps), (Some(2), Some(2)));
    assert!(a.halted);
    assert_eq!(a.stop_kind.as_deref(), Some("terminal:decision_cap"));
    assert_eq!(
        a.end,
        GameEnd::Terminal {
            code: "decision_cap".into(),
            classification: "truncated".into(),
            reason: "physical_decision_cap_reached:2".into(),
        }
    );
}

/// The old rule's records of `version` against the by-name ones, which are v4.
fn compare(typed: bool, order: [u32; 2], version: PodRecordVersion, sampled: bool) {
    let decks = basics();
    let chairs = order.map(|id| [2u8, 6][id as usize]);
    let task = GameTask {
        game: 11,
        group: 3,
        role: GameRole::Reference,
        pairing: None,
        decks: order,
        chairs: chairs.map(Some),
        seats: chairs.map(usize::from),
        arms: order.map(|id| ["fixture", "stated"][id as usize].to_owned()),
        seat_rule: SeatRule::Schedule,
        game_seed: SEED,
        episode: 47,
    };
    let options = |record_version| ExecOptions {
        namespace: "test",
        run: "opening",
        pod_index: 5,
        caps: CAPS,
        watchdog_override: None,
        workers: 1,
        host: "local",
        stop_on_watchdog: true,
        record_version,
        pilot_sample_denom: u64::from(sampled),
        on_game_complete: None,
    };
    let tasks = std::slice::from_ref(&task);
    let run = |pilot: &(dyn GamePilot + Sync), record_version| {
        execute_game_tasks_with_options(tasks, &decks, pilot, &options(record_version)).unwrap()
    };
    let ordinary = if typed {
        run(&TypedUniformPilot, version)
    } else {
        run(&UniformPilot, version)
    };
    let pilot = Explicit {
        task: &task,
        decks: order.map(|id| &decks[id as usize]),
        typed,
        sampled,
        receipts: Mutex::new(Vec::new()),
    };
    let mut explicit = run(&pilot, PodRecordVersion::V4);
    let receipts = pilot.receipts.into_inner().unwrap();
    assert_eq!((ordinary.games.len(), explicit.games.len()), (1, 1));
    let (game, by_name) = (&ordinary.games[0], &mut explicit.games[0]);
    assert_eq!(game.hand_rule, HandRule::Legacy);
    assert_eq!(by_name.hand_rule, HandRule::ByNameV2);
    assert!(by_name.attempts.iter().all(|a| a.v3));
    if version == PodRecordVersion::V2 {
        // Its layout has fewer fields: write the by-name game in it too.
        by_name.attempts.iter_mut().for_each(|a| a.v3 = false);
    }
    assert_eq!(
        serde_json::to_vec(game).unwrap(),
        serde_json::to_vec(by_name).unwrap(),
        "{order:?} {version:?} typed={typed} sampled={sampled}"
    );
    // In memory, only the rule differs.
    by_name.hand_rule = HandRule::Legacy;
    assert_eq!(game, by_name);
    assert_eq!(ordinary.pilot_sample, explicit.pilot_sample);
    let expected = sampled.then(|| PodPilotSample {
        total_games: 1,
        sampled_games: 1,
        sampled_attempts: 2,
        counts: london_counts(4),
    });
    assert_eq!(ordinary.pilot_sample, expected);
    assert_eq!(game.game, task.game);
    assert_eq!(game.group, task.group);
    assert_eq!(game.role, task.role);
    assert_eq!(game.pairing, task.pairing);
    assert_eq!(game.episode, task.episode);
    assert_eq!(game.seat_rule, SeatRule::Schedule);
    assert_eq!(game.game_seed, SEED);
    assert_eq!(game.chairs, chairs.map(Some));
    assert_eq!(game.decks, order);
    assert_eq!(game.scores, None);
    assert_eq!(game.attempts.len(), 2);
    assert_eq!(receipts.len(), 2);
    let deals = [SEED, derive_seed(SEED, SeedStream::GameRetry, 1)];
    for (index, deal) in deals.into_iter().enumerate() {
        let env = derive_seed(deal, SeedStream::GameEnv, 0);
        let actions = derive_seed(deal, SeedStream::GameActions, 0);
        let a = &game.attempts[index];
        assert_eq!(a.attempt, index as u8);
        assert_eq!(a.deal_seed, deal);
        assert_eq!((a.env_seed, a.action_seed), (env, actions));
        assert_eq!(
            receipts[index],
            (env, actions, CubeDealtResetV2::ConfirmedByNameV2)
        );
        assert_eq!(a.v3, version.is_v3());
        check_cap(a, &task);
    }
}

#[test]
fn issue1342_standalone_opening_records_do_not_identify_the_reset() {
    for order in [[0, 1], [1, 0]] {
        for typed in [false, true] {
            compare(typed, order, PodRecordVersion::V2, false);
            compare(typed, order, PodRecordVersion::V3, false);
            compare(typed, order, PodRecordVersion::V3, true);
        }
    }
}

#[test]
fn issue1342_standalone_short_second_deck_never_confirms() {
    let mut decks = basics();
    decks[1].entries[0].count = 39;
    let setup = GameSetup {
        decks: decks.each_ref(),
        seats: [2, 6],
        episode: 47,
        env_seed: derive_seed(SEED, SeedStream::GameEnv, 0),
        action_seed: derive_seed(SEED, SeedStream::GameActions, 0),
    };
    for typed in [false, true] {
        let mut reset = CubeDealtResetV2::Unconfirmed;
        let (decisions, end, tally) =
            drive_uniform_attempt(&setup, &CAPS.game_caps(), typed, false, Some(&mut reset));
        assert_eq!(reset, CubeDealtResetV2::Unconfirmed);
        assert_eq!(decisions, 0);
        assert_eq!(tally, GameTally::default());
        assert_eq!(
            end,
            GameEnd::SessionError {
                code: "unsupported_deck".into(),
                message: "seat 1: Limited mainboard must contain at least 40 cards".into(),
            }
        );
    }
}

const STATUSES: [ByNameReset; 3] = [
    ByNameReset::ConfirmedByNameV2,
    ByNameReset::OpeningWorkBound,
    ByNameReset::Unconfirmed,
];

/// The statuses that an attempt at seats 2 and 6 may claim with `outcome`.
fn fitting(outcome: &AttemptOutcome) -> Vec<ByNameReset> {
    let fits = |status: &ByNameReset| status.check(outcome, [2, 6]).is_ok();
    STATUSES.into_iter().filter(fits).collect()
}

fn opening(decks: &[Deck; 2]) -> GameSetup<'_> {
    GameSetup {
        decks: decks.each_ref(),
        seats: [2, 6],
        episode: 47,
        env_seed: derive_seed(SEED, SeedStream::GameEnv, 0),
        action_seed: derive_seed(SEED, SeedStream::GameActions, 0),
    }
}

/// One attempt by name, whose outcome must be that of legacy play.
fn by_name<P: GamePilot + ByNamePilot>(
    pilot: P,
    decks: &[Deck; 2],
    caps: &GameCaps,
    sampled: bool,
) -> (AttemptOutcome, ByNameReset) {
    let setup = opening(decks);
    let spec = AttemptSpec {
        decks: setup.decks,
        seats: setup.seats,
        episode: setup.episode,
        env_seed: setup.env_seed,
        action_seed: setup.action_seed,
    };
    let legacy = if sampled {
        pilot.play_sampled(&spec, caps)
    } else {
        pilot.play(&spec, caps)
    };
    let (outcome, reset) = pilot.play_by_name(&spec, caps, sampled).unwrap();
    assert_eq!(outcome, legacy, "sampled={sampled}");
    assert_eq!(outcome.pilot_sample.is_some(), sampled);
    (outcome, reset)
}

/// Both transports, ordinary and sampled.
fn by_name_attempts(decks: &[Deck; 2], caps: &GameCaps) -> [(AttemptOutcome, ByNameReset); 4] {
    [
        by_name(UniformPilot, decks, caps, false),
        by_name(UniformPilot, decks, caps, true),
        by_name(TypedUniformPilot, decks, caps, false),
        by_name(TypedUniformPilot, decks, caps, true),
    ]
}

#[test]
fn issue1342_by_name_attempts_confirm_and_match_legacy_play() {
    let capped = CAPS.game_caps();
    let undecided = GameCaps {
        max_decisions: 0,
        ..capped
    };
    for caps in [capped, undecided, GameCaps::default()] {
        for (outcome, reset) in by_name_attempts(&basics(), &caps) {
            assert_eq!(outcome.decisions == 0, caps == undecided, "{outcome:?}");
            assert_eq!(reset, ByNameReset::ConfirmedByNameV2);
            assert_eq!(fitting(&outcome), [reset], "{outcome:?}");
        }
    }
}

#[test]
fn issue1342_only_the_by_name_server_confirms_a_reset() {
    let line = reset_request(&opening(&basics()), &CAPS.game_caps());
    let request: LimitedRequestV1 = serde_json::from_str(&line).unwrap();
    for (by_name, expected) in [
        (false, ByNameReset::Unconfirmed),
        (true, ByNameReset::ConfirmedByNameV2),
    ] {
        let mut jsonl = uniform_server(by_name);
        jsonl.handle_line(&line);
        let mut typed = uniform_server(by_name);
        typed.handle_request(&request);
        for server in [jsonl, typed] {
            assert_eq!(ByNameReset::from(server.cube_dealt_reset_v2()), expected);
        }
    }
}

#[test]
fn issue1342_a_short_deck_by_name_stays_unconfirmed() {
    let mut decks = basics();
    decks[1].entries[0].count = 39;
    for (outcome, reset) in by_name_attempts(&decks, &CAPS.game_caps()) {
        assert!(
            matches!(&outcome.end, GameEnd::SessionError { code, .. } if code == "unsupported_deck"),
            "{outcome:?}"
        );
        assert_eq!(reset, ByNameReset::Unconfirmed);
        assert_eq!(fitting(&outcome), [reset], "{outcome:?}");
    }
}

#[test]
fn issue1342_an_opening_work_bound_by_name_is_not_a_confirmation() {
    let attempts = crate::step_bound_v1::with_bound_v1(0, || {
        by_name_attempts(&basics(), &GameCaps::default())
    });
    for (outcome, reset) in attempts {
        assert_eq!(reset, ByNameReset::OpeningWorkBound);
        // A confirmed game can cross the bound before its first decision too,
        // so the outcome alone does not show which of the two happened.
        assert_eq!(
            fitting(&outcome),
            [ByNameReset::ConfirmedByNameV2, reset],
            "{outcome:?}"
        );
    }
}

#[test]
fn issue1342_a_panic_by_name_keeps_only_a_completed_reset() {
    let decks = basics();
    let caps = GameCaps {
        max_decisions: 0,
        ..CAPS.game_caps()
    };
    for typed in [false, true] {
        for (after_reset, expected) in [
            (false, ByNameReset::Unconfirmed),
            (true, ByNameReset::ConfirmedByNameV2),
        ] {
            let mut reset = CubeDealtResetV2::Unconfirmed;
            let mut tally = GameTally::default();
            let (decisions, end) = catch_game_panic(|decisions| {
                if after_reset {
                    // Stops at the first real decision without taking it.
                    let drive = if typed { drive_game_typed } else { drive_game };
                    let setup = opening(&decks);
                    let end = drive(&setup, &caps, decisions, &mut tally, Some(&mut reset));
                    assert_eq!(end, GameEnd::DecisionCap);
                }
                panic!("fixture panic");
            });
            let outcome = attempt_outcome((decisions, end, tally));
            assert!(
                matches!(&outcome.end, GameEnd::Panic { message } if message == "fixture panic"),
                "{outcome:?}"
            );
            assert_eq!(ByNameReset::from(reset), expected);
            assert_eq!(fitting(&outcome), [expected], "{outcome:?}");
        }
    }
}

#[test]
fn issue1342_a_reset_status_fits_only_its_own_outcomes() {
    use ByNameReset::{ConfirmedByNameV2 as Confirmed, OpeningWorkBound as Bound, Unconfirmed};
    let halt = |code: &str, classification: &str, reason: &str| GameEnd::Terminal {
        code: code.into(),
        classification: classification.into(),
        reason: reason.into(),
    };
    let reason = "engine_halted:StepBoundExceeded:source:fixture";
    let bound = halt("fail_closed", "halted", reason);
    let other_code = halt("decision_cap", "halted", reason);
    let other_class = halt("fail_closed", "truncated", reason);
    let other_reason = halt(
        "fail_closed",
        "halted",
        "engine_halted:StepBoundExceeded:fixture",
    );
    let natural = |winner_seat| GameEnd::Natural {
        winner_seat,
        reason: "fixture".into(),
    };
    let won = natural(Some(6));
    let drawn = natural(None);
    let won_elsewhere = natural(Some(5));
    let error = GameEnd::SessionError {
        code: "fixture".into(),
        message: "fixture".into(),
    };
    let refused = GameEnd::SessionError {
        code: "d9_request_refused".into(),
        message: "fixture".into(),
    };
    let panic = GameEnd::Panic {
        message: "fixture".into(),
    };
    let rows = [
        (0, Some(2), None, &bound, vec![Confirmed, Bound]),
        (1, Some(2), Some(2), &bound, vec![Confirmed]),
        (0, Some(6), None, &bound, vec![]),
        (0, None, None, &bound, vec![]),
        (0, Some(2), None, &other_code, vec![Confirmed]),
        (0, Some(2), None, &other_class, vec![Confirmed]),
        (0, Some(2), None, &other_reason, vec![Confirmed]),
        (0, None, None, &other_reason, vec![]),
        (0, Some(2), None, &error, vec![Confirmed]),
        (0, Some(6), None, &error, vec![]),
        (0, None, None, &error, vec![Unconfirmed]),
        (0, None, None, &panic, vec![Unconfirmed]),
        (1, None, Some(2), &error, vec![]),
        (0, None, None, &GameEnd::DecisionCap, vec![]),
        (0, None, None, &won, vec![]),
        (1, Some(2), Some(6), &won, vec![Confirmed]),
        (1, Some(2), Some(6), &drawn, vec![Confirmed]),
        // Only a panic can lose who acted last.
        (0, Some(2), None, &panic, vec![Confirmed]),
        (1, Some(2), Some(6), &panic, vec![Confirmed]),
        (1, Some(2), None, &panic, vec![Confirmed]),
        // No attempt ends like this, whatever its reset selected.
        (1, None, None, &panic, vec![]),
        (1, Some(6), None, &panic, vec![]),
        (1, Some(2), Some(5), &panic, vec![]),
        (0, Some(2), Some(2), &panic, vec![]),
        (1, Some(2), Some(6), &won_elsewhere, vec![]),
        (1, Some(2), Some(5), &won, vec![]),
        (1, Some(2), None, &won, vec![]),
        (1, Some(2), None, &drawn, vec![]),
        (1, Some(2), None, &bound, vec![]),
        (1, Some(2), None, &error, vec![]),
        (1, Some(2), None, &GameEnd::DecisionCap, vec![]),
        (0, Some(2), Some(2), &bound, vec![]),
        (0, None, Some(6), &error, vec![]),
        // A D9 worker refuses a request before any reset, so only another
        // error can end a game that started.
        (1, Some(2), Some(6), &error, vec![Confirmed]),
        (1, Some(2), Some(6), &refused, vec![]),
        (0, Some(2), None, &refused, vec![]),
        (0, None, None, &refused, vec![Unconfirmed]),
    ];
    for (decisions, first_player_seat, last_acting_seat, end, expected) in rows {
        let outcome = AttemptOutcome {
            decisions,
            physical_decisions: None,
            policy_steps: None,
            end: end.clone(),
            last_action_source: None,
            first_player_seat,
            last_acting_seat,
            pilot_sample: None,
        };
        assert_eq!(fitting(&outcome), expected, "{outcome:?}");
    }
}
