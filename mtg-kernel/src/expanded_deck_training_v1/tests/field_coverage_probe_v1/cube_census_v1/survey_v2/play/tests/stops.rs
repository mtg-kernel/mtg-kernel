//! Every class of section 5.3 but `natural` and `broken_check`. `watch` has
//! already compared the streams, counters and last choices of most of them with
//! the ledger rows.

use super::*;
use crate::ids::ObjectId;
use crate::step_bound_v1::IssuanceV1;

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
        let seen = watch(&base, &game(0, changes), None, |_, _, _| unreachable!());
        let stop = seen.stopped(class, stage);
        assert_eq!(stop["error"], error);
        assert!(stop["decision"].is_null());
        assert!(stop["ending"].is_null());
        assert!(seen.game["opening"].is_null());
    }
}

/// A refused score takes no uniform word, so all three choices are null.
#[test]
fn issue1342_survey_play_refused_scores() {
    let base = flat_v9_policy();
    // The encoder refuses a menu whose two rows have changed places.
    let encoder = dealt(&base, |stage, time, live| {
        if (stage, time) == ("score", 2) {
            live.session.alter_current_v9(|_, rows| rows.swap(0, 1));
        }
    });
    let stop = encoder.stopped("refusal_encoding", "score");
    let kind = "Action(InvalidDecisionRelation)";
    assert_eq!(stop["refusal_kind"], kind);
    let error = stop["error"].as_str().unwrap();
    let due = format!("V9 actor-visible encoding: {kind}; decision=FastActorDecisionV1 {{");
    assert!(error.starts_with(&due), "{error}");

    let policy = dealt(&endless_policy(), |_, _, _| {});
    policy.stopped("refusal_other", "score");
    assert_eq!(policy.game["streams"], streams(0, 0, [0, 0]));

    // The program refuses a result that is not finite. The policy has scored
    // the position by then and has used its word.
    let spoil: [fn(&mut Scored); 2] = [
        |scored| scored.logit_bits[1] = f32::INFINITY.to_bits(),
        |scored| scored.value_bits = f32::NAN.to_bits(),
    ];
    let [score, value] = spoil.map(|spoil| {
        let seen = dealt(&base, |stage, time, live| {
            if (stage, time) == ("check", 7) {
                spoil(live.record.scored.as_mut().unwrap());
            }
        });
        let stop = seen.stopped("refusal_other", "score");
        assert_eq!(stop["error"], "a score is not finite");
        assert_eq!(stop["streams"], streams(0, 1, [1, 1]));
        seen
    });

    for (seen, confirmed, scored) in [
        (encoder, 1, false),
        (policy, 0, false),
        (score, 1, true),
        (value, 1, true),
    ] {
        assert_eq!(seen.rows.len(), confirmed);
        let stop = seen.stop.unwrap();
        assert_eq!(stop["decision"]["step"], confirmed);
        let none = json!({"drawn": null, "submitted": null, "confirmed": null});
        assert_eq!(stop["choices"], none);
        assert!(stop["menu"].is_array());
        assert_eq!(stop["input_digest"].is_string(), scored);
        assert!(stop["ending"].is_null());
    }
}

/// The refused choice has used its words and is not applied. The session keeps
/// the decision if it refused at its border, and halts if it failed inside.
/// Not even a panic after that hides the error.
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
        let watched = |point: (&'static str, u32)| {
            dealt(&flat_v9_policy(), move |stage, time, live| {
                assert!((stage, time) != point, "made up");
                if (stage, time) == ("step", 2) {
                    break_it(live.session);
                }
            })
        };
        let seen = watched(("check", 9));
        let text = seen.stopped("panic", "check")["error"].as_str().unwrap();
        let due = format!("made up; after step_error: {error}");
        assert!(text.starts_with(&due), "{text}");

        // No tenth check comes here.
        let seen = watched(("check", 10));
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
        ("check", 6, 0),
        ("score", 2, 0),
        ("check", 7, 1),
        ("draw", 2, 1),
        ("check", 8, 2),
        ("step", 2, 3),
        ("check", 9, 3),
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
    for stage in ["menu", "check"] {
        let seen = dealt(&base, panic_at((stage, 1)));
        let stop = seen.stopped("panic", stage);
        assert!(stop["decision"].is_null());
        assert_eq!(stop["streams"], streams(0, 0, [0, 0]));
    }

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

/// A panic before the program has read the opening.
#[test]
fn issue1342_survey_play_panics_without_an_opening() {
    let base = flat_v9_policy();
    let game = game(0, json!({}));
    // No game can get its own copy of this policy.
    let bare = flat_v9_policy().without_successor_features_for_test_v1();
    let first = watch(&bare, &game, None, |_, _, _| unreachable!());
    let no_copy = r#"a FlatV9 policy: "parallel collection requires explicit successor features""#;
    // No test episode panics in the kernel's own reset, so this row is made with
    // the two functions that every other row goes through.
    let stop = caught::<()>("reset", || panic!("made up")).err();
    let reset = Record::new(&game).finish(Some(&Draws::new(&base, 0)), None, stop);
    check_game(&game, true, &[], &reset.game, reset.stop.as_ref());
    let late = dealt(&base, panic_at(("reset", 1)));
    for (stage, error, game, stop) in [
        ("configure", no_copy, first.game, first.stop),
        ("reset", "made up", reset.game, reset.stop),
        ("reset", "made up", late.game, late.stop),
    ] {
        assert_eq!(game["streams"], streams(0, 0, [0, 0]));
        assert!(game["opening"].is_null());
        assert!(game["ending"].is_null());
        let stop = stop.unwrap();
        assert_eq!(stop["class"], "panic");
        assert_eq!(stop["stage"], stage);
        assert_eq!(stop["error"], error);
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
        |stage, _, live| {
            if stage == "step" {
                whole = Some(live.session.game_state().players[1].library.clone());
                *live.session = live.session.census_edited_clone_v1(|state| {
                    state.players[1].library[0] = ObjectId(u32::MAX);
                });
                let mut copy = live.session.clone();
                let broken = catch_unwind(AssertUnwindSafe(|| answer(&mut copy, 0))).is_err();
                let read = catch_unwind(AssertUnwindSafe(|| copy.current_response()));
                assert_eq!(read.is_err(), broken);
                unreadable = broken;
            } else if let Some(library) = whole.take() {
                *live.session = live.session.census_edited_clone_v1(|state| {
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

/// The endings that are neither natural nor a limit after a choice.
#[test]
fn issue1342_survey_play_other_endings() {
    let base = flat_v9_policy();
    // The first response is already an ending. Its kind does not matter.
    let lost = position(0, |state, actor| {
        state.players[actor.opponent().index()].has_lost = true;
    });
    let seen = watch(&base, &game(0, json!({})), lost, |_, _, _| {});
    seen.stopped("terminal_before_menu", "terminal");
    assert_eq!(seen.game["ending"], won("p0"));
    assert!(seen.rows.is_empty());

    // Its first decision has 18 steps, and only 5 are allowed.
    let limited = game(0, json!({"max_policy_steps": 5}));
    let seen = watch(&base, &limited, hidden_triggers(0), |_, _, _| {});
    seen.stopped("terminal_before_menu", "terminal");
    let reason = "policy_step_cap_reached:5";
    let ending = unfinished("truncated", "decision_cap", reason);
    assert_eq!(seen.game["ending"], ending);
    assert!(seen.rows.is_empty());

    // The Bolt is cast, and nothing may be on the stack.
    let seed = seed_for(0, &[(3, 0)]);
    let no_stack = game(seed, json!({"max_stack_objects": 0}));
    let seen = watch(&base, &no_stack, bolt(seed), |_, _, _| {});
    seen.stopped("terminal_halted", "terminal");
    let reason = seen.game["ending"]["reason"].as_str().unwrap();
    let due = "engine_halted:StackSizeCapExceeded:source:";
    assert!(reason.starts_with(due), "{reason}");
    let ending = unfinished("halted", "fail_closed", reason);
    assert_eq!(seen.game["ending"], ending);
    assert_eq!(seen.rows.len(), 1);
}

/// Eight Nomads en-Kor of the starting player, and so many of their abilities
/// on the stack. Each costs {0} and is aimed at one of them.
fn nomads(abilities: usize) -> Option<GameState> {
    let cards = position(0, |state, actor| {
        for _ in 0..8 {
            put(state, actor, "Nomads en-Kor", Zone::Battlefield);
        }
    });
    let session = session(&game(0, json!({})));
    let mut session = session.rebuilt_with_state_v1(cards.unwrap(), &Default::default());
    for _ in 0..abilities {
        answer(&mut session, 0);
        answer(&mut session, 0);
    }
    assert_eq!(session.game_state().stack.len(), abilities);
    Some(session.game_state().clone())
}

/// Random play puts such abilities on the stack faster than they resolve.
/// Without the limit the stack grows on and on. With it the game is the same up
/// to 128 objects, and the first decision with more is never shown.
#[test]
fn issue1342_survey_play_stack_limit() {
    let base = flat_v9_policy();
    let start = nomads(124);
    let play = |limit: Option<u32>| {
        let mut game = game(0, json!({"max_physical_decisions": 70}));
        assert_eq!(game.episode.max_stack_objects, Some(128));
        game.episode.max_stack_objects = limit;
        // The source of every object on the stack, at each decision shown.
        let mut stacks: Vec<Vec<u32>> = Vec::new();
        let seen = watch(&base, &game, start.clone(), |stage, time, live| {
            if stage == "menu" && time > 1 {
                let stack = &live.session.game_state().stack;
                stacks.push(stack.iter().map(|item| item.source.0).collect());
            }
        });
        assert_eq!(seen.rows.len(), stacks.len());
        (seen, stacks)
    };
    let (free, grown) = play(None);
    let (limited, stacks) = play(Some(128));
    free.stopped("terminal_limit", "terminal");
    let sizes: Vec<usize> = grown.iter().map(Vec::len).collect();
    let over = sizes.iter().position(|&size| size > 128);
    let over = over.unwrap_or_else(|| panic!("{sizes:?}"));
    assert!(sizes[sizes.len() - 1] > 145, "{sizes:?}");

    assert!(stacks == grown[..over]);
    assert!(stacks.iter().any(|stack| stack.len() == 128));
    limited.stopped("terminal_halted", "terminal");
    let source = grown[over][128];
    let reason = format!("engine_halted:StackSizeCapExceeded:source:{source}");
    let ending = unfinished("halted", "fail_closed", &reason);
    assert_eq!(limited.game["ending"], ending);
    let mut same = free.rows[..over].to_vec();
    same[over - 1]["reply"] = json!("terminal");
    assert!(limited.rows == same);
}
