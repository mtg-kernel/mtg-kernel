//! Every class of section 5.3 but `natural`. `watch` has already compared the
//! streams, counters and last choices of most of them with the ledger rows.

use super::*;
use crate::ids::ObjectId;
use crate::step_bound_v1::IssuanceV1;

/// Plays game 0 as it is dealt. Its first two decisions belong to the opening:
/// one for each seat, with two answers.
fn dealt(
    base: &FrozenPlayPolicyV1,
    meddle: impl FnMut(&str, u32, &mut Draws, &mut FastActorSessionV1),
) -> Seen {
    watch(base, &game(0, json!({})), None, meddle)
}

/// Answers the open decision behind the program's back.
fn answer(session: &mut FastActorSessionV1, choice: u32) {
    let FastActorResponseV1::Decision(open) = session.current_response() else {
        panic!("no open decision");
    };
    session.step(open.episode_id, open.step, choice).unwrap();
}

/// Without a session there is no opening, no ending and no decision.
#[test]
fn issue1342_survey_play_refused_before_a_session() {
    let mut delve = deck();
    delve[0] = card("Gurmag Angler");
    delve.sort_unstable();
    let rules = json!({
        "runtime_rules": "resolution-boundary-v1",
        "registered": lists(&delve),
        "selected": lists(&delve),
    });
    for (base, changes, class, stage, error) in [
        (
            flat_v9_policy(),
            json!({"max_physical_decisions": 0}),
            "refused_configuration",
            "configure",
            "invalid episode limits",
        ),
        (
            FrozenPlayPolicyV1::training_fixture_v4(),
            json!({}),
            "refused_configuration",
            "configure",
            "london-v1 requires the FlatV7, FlatV8 or FlatV9 feature identity on every seat",
        ),
        (
            flat_v9_policy(),
            rules,
            "refused_session",
            "reset",
            "resolution-boundary profile refused: a card in this game reads graveyard order",
        ),
    ] {
        let seen = watch(&base, &game(0, changes), None, |_, _, _, _| unreachable!());
        let stop = seen.stopped(class, stage);
        assert_eq!(stop["error"], error);
        assert!(stop["decision"].is_null());
        assert!(stop["ending"].is_null());
        assert!(seen.game["opening"].is_null());
    }
}

/// A refused score takes no word, so all three choices are null.
#[test]
fn issue1342_survey_play_refused_scores() {
    let base = flat_v9_policy();
    // The encoder refuses a menu whose two rows have changed places.
    let encoder = dealt(&base, |stage, time, _, session| {
        if (stage, time) == ("score", 2) {
            session.alter_current_v9(|_, rows| rows.swap(0, 1));
        }
    });
    let stop = encoder.stopped("refusal_encoding", "score");
    let kind = "Action(InvalidDecisionRelation)";
    assert_eq!(stop["refusal_kind"], kind);
    let error = stop["error"].as_str().unwrap();
    let due = format!("V9 actor-visible encoding: {kind}; decision=FastActorDecisionV1 {{");
    assert!(error.starts_with(&due), "{error}");

    // The policy refuses its own output, because every score is infinite.
    let mut parameters = base.training_parameters_v3();
    for (name, value) in [
        ("scorer.0.weight", 0.0),
        ("scorer.0.bias", 20.0),
        ("scorer.2.weight", f32::MAX),
    ] {
        let mut parameters = parameters.iter_mut();
        let parameter = parameters.find(|parameter| parameter.name == name);
        parameter.expect(name).values.fill(value);
    }
    let mut endless = flat_v9_policy();
    endless.replace_training_parameters_v3(&parameters).unwrap();
    let policy = dealt(&endless, |_, _, _, _| {});
    policy.stopped("refusal_other", "score");

    for (seen, confirmed) in [(encoder, 1), (policy, 0)] {
        assert_eq!(seen.rows.len(), confirmed);
        let stop = seen.stop.unwrap();
        assert_eq!(stop["decision"]["step"], confirmed);
        let none = json!({"drawn": null, "submitted": null, "confirmed": null});
        assert_eq!(stop["choices"], none);
        assert!(stop["menu"].is_array());
        assert!(stop["input_digest"].is_null());
        assert!(stop["ending"].is_null());
    }
}

/// The refused choice has used its words and is not applied. The session keeps
/// the decision if it refused at its border, and halts if it failed inside.
#[test]
fn issue1342_survey_play_step_errors() {
    type Break = fn(&mut FastActorSessionV1);
    let halted = "fail_closed:fast_actor_in_place_apply";
    let cases: [(Break, &str, Value); 2] = [
        (
            |session| session.alter_current_v9(|_, rows| rows.clear()),
            "SelectedIndexOutOfRange",
            Value::Null,
        ),
        (
            |session| {
                *session = session.census_edited_clone_v1(|state| {
                    let history = &mut state.engine.event_history;
                    history.set_issuance_v1(IssuanceV1::Unissued);
                });
            },
            "StaleEnvironmentBinding",
            unfinished("halted", "fail_closed", halted),
        ),
    ];
    for (break_it, error, ending) in cases {
        let seen = dealt(&flat_v9_policy(), |stage, time, _, session| {
            if (stage, time) == ("step", 2) {
                break_it(session);
            }
        });
        let stop = seen.stopped("step_error", "step");
        let text = stop["error"].as_str().unwrap();
        assert!(text.starts_with(error), "{text}");
        assert_eq!(stop["ending"], ending);
        assert_eq!(seen.rows.len(), 1);
        assert!(stop["input_digest"].is_string());
        let choices = &stop["choices"];
        assert!(choices["drawn"].is_u64());
        assert_eq!(choices["submitted"], choices["drawn"]);
    }
}

/// The second decision, with a panic after none, one, two or all three of
/// scoring, drawing and submitting. The second seat answers it.
#[test]
fn issue1342_survey_play_panics() {
    let base = flat_v9_policy();
    for (stage, time, done) in [
        ("menu", 3, 0),
        ("check", 5, 0),
        ("score", 2, 0),
        ("check", 6, 1),
        ("draw", 2, 1),
        ("check", 7, 2),
        ("step", 2, 3),
        ("check", 8, 3),
    ] {
        let seen = dealt(&base, panic_at((stage, time)));
        let stop = seen.stopped("panic", stage);
        assert_eq!(stop["error"], "made up");
        assert_eq!(stop["decision"]["step"], 1);
        assert_eq!(stop["menu"].is_array(), stage != "menu");
        assert_eq!(stop["input_digest"].is_string(), done >= 1);
        let choices = &stop["choices"];
        assert_eq!(choices["drawn"].is_u64(), done >= 2);
        assert_eq!(choices["submitted"].is_u64(), done >= 3);
        assert_eq!(seen.answered, [1, 0]);
        let words = streams(0, 1 + u64::from(done >= 2), [1, u64::from(done >= 1)]);
        assert_eq!(stop["streams"], words);
        assert!(stop["ending"].is_null());
    }

    // No decision was seen yet.
    let seen = dealt(&base, panic_at(("menu", 1)));
    let stop = seen.stopped("panic", "menu");
    assert!(stop["decision"].is_null());
    assert_eq!(stop["streams"], streams(0, 0, [0, 0]));

    // The last decision is over, and the game's ending is known.
    let game = game(0, json!({"max_physical_decisions": 2}));
    let seen = watch(&base, &game, None, panic_at(("terminal", 1)));
    let stop = seen.stopped("panic", "terminal");
    assert!(stop["decision"].is_null());
    let reason = "physical_decision_cap_reached:2";
    let ending = unfinished("truncated", "decision_cap", reason);
    assert_eq!(stop["ending"], ending);
    assert_eq!(stop["streams"], streams(0, 2, [1, 1]));
}

/// No test episode or test policy panics this early, so these two rows are
/// made with the two functions that every other row goes through.
#[test]
fn issue1342_survey_play_panics_without_a_session() {
    let game = game(0, json!({}));
    for stage in ["configure", "reset"] {
        let stop = caught::<()>(stage, || panic!("made up")).err();
        let played = Record::new(&game).finish(None, None, stop);
        check_game(&game, &[], &played.game, played.stop.as_ref());
        assert_eq!(played.game["streams"], streams(0, 0, [0, 0]));
        assert!(played.game["opening"].is_null());
        assert!(played.game["ending"].is_null());
        let stop = played.stop.unwrap();
        assert_eq!(stop["class"], "panic");
        assert_eq!(stop["stage"], stage);
        assert_eq!(stop["error"], "made up");
    }
}

/// The second player's only library card does not exist, so the engine panics
/// when it is drawn. The session then has neither a decision nor an ending,
/// and reading it panics as well.
#[test]
fn issue1342_survey_play_panic_that_breaks_the_session() {
    let cards = position(0, |state, actor| {
        put(state, actor, "Lightning Bolt", Zone::Graveyard);
        put(state, actor.opponent(), "Mountain", Zone::Library);
    });
    let mut whole = None;
    let mut unreadable = false;
    let seen = watch(
        &flat_v9_policy(),
        &game(0, json!({})),
        cards,
        |stage, _, _, session| {
            if stage == "step" {
                whole = Some(session.game_state().players[1].library.clone());
                *session = session.census_edited_clone_v1(|state| {
                    state.players[1].library[0] = ObjectId(u32::MAX);
                });
                let mut copy = session.clone();
                let broken = catch_unwind(AssertUnwindSafe(|| answer(&mut copy, 0))).is_err();
                let read = catch_unwind(AssertUnwindSafe(|| copy.current_response()));
                assert_eq!(read.is_err(), broken);
                unreadable = broken;
            } else if let Some(library) = whole.take() {
                *session = session.census_edited_clone_v1(|state| {
                    state.players[1].library = library;
                });
            }
        },
    );
    assert!(unreadable);
    let stop = seen.stopped("panic", "step");
    assert!(stop["ending"].is_null());
    let submitted = json!({"drawn": 0, "submitted": 0, "confirmed": null});
    assert_eq!(stop["choices"], submitted);
    let mut words = seen.answered;
    words[usize::from(stop["decision"]["actor"] == "p1")] += 1;
    let rows = seen.rows.len() as u64;
    assert_eq!(stop["streams"], streams(0, rows + 1, words));
}

/// Section 5.4 for one decision: each check sees what went wrong in its step.
#[test]
fn issue1342_survey_play_broken_checks() {
    type Meddle = fn(&mut Draws, &mut FastActorSessionV1);
    // When to meddle, the failed check, and the words that are gone then from
    // the uniform stream and from that of the acting seat.
    let cases: [(&str, u32, Meddle, &str, u64, u64); 5] = [
        (
            "menu",
            2,
            |_, session| session.alter_current_v9(|_, rows| rows.truncate(1)),
            "menu length: Some(1), not Some(2)",
            0,
            0,
        ),
        (
            "check",
            2,
            |_, session| answer(session, 0),
            "decision after scoring: ",
            0,
            1,
        ),
        (
            "score",
            1,
            |draws, session| {
                draws.policy.select_fast_session_v1(session).unwrap();
            },
            "streams after scoring: ",
            0,
            2,
        ),
        (
            "draw",
            1,
            |draws, _| {
                draws.uniform.next_u64();
            },
            "streams after the draw: ",
            2,
            1,
        ),
        (
            "check",
            4,
            |_, session| answer(session, 0),
            "counters after the step: [2, 2], not [1, 1]",
            1,
            1,
        ),
    ];
    for (stage, time, meddle, error, uniform, policy) in cases {
        let seen = dealt(&flat_v9_policy(), |at, count, draws, session| {
            if (at, count) == (stage, time) {
                meddle(draws, session);
            }
        });
        let stop = seen.stopped("broken_check", "check");
        let text = stop["error"].as_str().unwrap();
        assert!(text.starts_with(error), "{text}");
        assert_eq!(stop["decision"]["step"], 0);
        assert_eq!(stop["decision"]["actor"], "p0");
        assert_eq!(stop["choices"]["drawn"].is_u64(), uniform > 0);
        assert_eq!(stop["streams"], streams(0, uniform, [policy, 0]));
    }

    // Casting the Bolt and passing leave the same counters, so only the reply
    // tells that the session is not the one that was answered.
    let seed = seed_for(0, &[(3, 0)]);
    let mut passed = None;
    let seen = watch(
        &flat_v9_policy(),
        &game(seed, json!({})),
        bolt(seed),
        |stage, time, _, session| match (stage, time) {
            ("step", 1) => {
                let mut other = session.clone();
                answer(&mut other, 2);
                passed = Some(other);
            }
            ("check", 4) => *session = passed.take().unwrap(),
            _ => {}
        },
    );
    let stop = seen.stopped("broken_check", "check");
    let text = stop["error"].as_str().unwrap();
    assert!(text.starts_with("response after the step: "), "{text}");
}

/// Section 5.4 for the opening. What it showed is kept, right or wrong.
#[test]
fn issue1342_survey_play_broken_openings() {
    let base = flat_v9_policy();
    let modes = json!(["learned", "keep_seven"]);
    let game_with_modes = game(0, json!({"mulligan_modes": modes}));
    let seen = watch(&base, &game_with_modes, None, |_, _, _, _| {});
    let stop = seen.stopped("broken_check", "check");
    assert!(stop["error"].as_str().unwrap().starts_with("opening: "));
    assert_eq!(stop["decision"]["step"], 0);
    assert_eq!(stop["streams"], streams(0, 0, [0, 0]));
    assert_eq!(seen.game["opening"]["mulligan_modes"], modes);

    // Once both hands are kept, it is the wrong player's turn.
    let seen = dealt(&base, |stage, _, _, session| {
        if stage == "check" && session.pauper_opening_record_v1().is_some() {
            *session = session.census_edited_clone_v1(|state| {
                let history = state.flat_v9_history_v1.as_mut().unwrap();
                history.current_active = Some(PlayerId(1));
            });
        }
    });
    let stop = seen.stopped("broken_check", "check");
    assert!(stop["error"].as_str().unwrap().starts_with("opening: "));
    assert_eq!(seen.game["opening"]["first_turn"], "p1");
    let pregame = &seen.game["opening"]["pregame_decisions"];
    assert_eq!(*pregame, json!(seen.answered));
}

/// The endings that are neither natural nor a limit after a choice.
#[test]
fn issue1342_survey_play_other_endings() {
    let base = flat_v9_policy();
    // The first response is already an ending. Its kind does not matter.
    let lost = position(0, |state, actor| {
        state.players[actor.opponent().index()].has_lost = true;
    });
    let seen = watch(&base, &game(0, json!({})), lost, |_, _, _, _| {});
    seen.stopped("terminal_before_menu", "terminal");
    assert_eq!(seen.game["ending"], won("p0"));
    assert!(seen.rows.is_empty());

    // Its first decision has 18 steps, and only 5 are allowed.
    let limited = game(0, json!({"max_policy_steps": 5}));
    let seen = watch(&base, &limited, hidden_triggers(0), |_, _, _, _| {});
    seen.stopped("terminal_before_menu", "terminal");
    let reason = "policy_step_cap_reached:5";
    let ending = unfinished("truncated", "decision_cap", reason);
    assert_eq!(seen.game["ending"], ending);
    assert!(seen.rows.is_empty());

    // The Bolt is cast, and nothing may be on the stack.
    let seed = seed_for(0, &[(3, 0)]);
    let no_stack = game(seed, json!({"max_stack_objects": 0}));
    let seen = watch(&base, &no_stack, bolt(seed), |_, _, _, _| {});
    seen.stopped("terminal_halted", "terminal");
    let reason = seen.game["ending"]["reason"].as_str().unwrap();
    let due = "engine_halted:StackSizeCapExceeded:source:";
    assert!(reason.starts_with(due), "{reason}");
    let ending = unfinished("halted", "fail_closed", reason);
    assert_eq!(seen.game["ending"], ending);
    assert_eq!(seen.rows.len(), 1);
}
