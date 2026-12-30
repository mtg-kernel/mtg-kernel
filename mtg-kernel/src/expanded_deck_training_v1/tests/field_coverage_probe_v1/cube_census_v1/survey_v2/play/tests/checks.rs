//! Section 5.4: every check that the program makes itself. Each case spoils
//! what one check looks at, right before it looks.
//!
//! `check` stage 1 comes after the reset. Decision `k`, counted from 1, has
//! the stages `4k - 2` to `4k + 1`: before scoring, after scoring, after the
//! draw and after the step.

use super::*;

type Meddle = fn(&mut Live<'_, '_>);

/// Plays game 0 as it is dealt and meddles at one point of it.
fn spoiled(base: &FrozenPlayPolicyV1, point: (&str, u32), meddle: Meddle) -> Seen {
    dealt(base, |stage, time, live| {
        if (stage, time) == point {
            meddle(live);
        }
    })
}

/// Takes a word from the policy's stream of `seat`.
fn take_word(live: &mut Live<'_, '_>, seat: usize) {
    let mut streams = live.draws.streams().policy;
    streams[seat].next_u64();
    let states = streams.map(|stream| json!(stream)["state"].as_u64().unwrap());
    live.draws.policy.reset_sampling_v1(states);
}

/// The opening's last two values in the game row.
fn opening_ends(seen: &Seen) -> Value {
    json!(OPENING_ENDS.map(|key| &seen.game["opening"][key]))
}

/// After the reset, before any decision is open.
#[test]
fn issue1342_survey_play_checks_after_the_reset() {
    let base = flat_v9_policy();
    let answered: Meddle = |live| answer(live.session, 0);
    // The first decision has 18 steps, of which this session allows only 5. The
    // deal allows more.
    let limited: Meddle = |live| {
        let short = session(&game(0, json!({"max_policy_steps": 5})));
        let state = hidden_triggers(0).unwrap();
        *live.session = short.rebuilt_with_state_v1(state, &Default::default());
    };
    let limit = r#"the reason "policy_step_cap_reached:5" at [0, 0] fits the ending: false"#;
    let counters = spoiled(&base, ("menu", 1), answered);
    let ending = spoiled(&base, ("menu", 1), limited);
    for (seen, error) in [
        (counters, "counters after the reset: [1, 1], not [0, 0]"),
        (ending, limit),
    ] {
        assert!(seen.broken(error)["decision"].is_null());
        assert_eq!(seen.game["streams"], streams(0, 0, [0, 0]));
        assert!(seen.rows.is_empty());
    }

    // Each wrong value is kept in the row.
    for (key, wrong) in [
        ("cube_actions", json!(false)),
        ("hand_knowledge_by_name_v2", json!(false)),
        ("hand_departures_by_name_v1", json!(true)),
        ("mulligan_modes", json!(["learned", "keep_seven"])),
        ("library_sha256", json!("0".repeat(64))),
        ("pregame_decisions", json!([1, 1])),
        ("first_turn", json!("p0")),
    ] {
        let seen = dealt(&base, |stage, time, live| {
            if (stage, time) == ("check", 1) {
                live.record.opening[key] = wrong.clone();
            }
        });
        assert!(seen.broken("opening: ")["decision"].is_null());
        assert_eq!(seen.game["opening"][key], wrong);
    }

    // The program reads these values itself. In the first game the second
    // player is not asked for a mulligan, and in the second one a turn has
    // begun already.
    let modes = json!(["learned", "keep_seven"]);
    let game = game(0, json!({"mulligan_modes": modes}));
    let seen = watch(&base, &game, None, |_, _, _| {});
    assert!(seen.broken("opening: ")["decision"].is_null());
    assert_eq!(seen.game["opening"]["mulligan_modes"], modes);
    let seen = spoiled(&base, ("reset", 1), |live| {
        *live.session = live.session.census_edited_clone_v1(|state| {
            let history = state.flat_v9_history_v1.as_mut().unwrap();
            history.current_active = Some(PlayerId(0));
        });
    });
    assert!(seen.broken("opening: ")["decision"].is_null());
    assert_eq!(opening_ends(&seen), json!([null, "p0"]));
}

/// The first decision of the dealt game, up to its counters.
#[test]
fn issue1342_survey_play_checks_of_a_decision() {
    // When to meddle, the failed check, and the words that are gone then from
    // the uniform stream and from that of the acting seat.
    let cases: [(&str, u32, Meddle, &str, u64, u64); 12] = [
        (
            "menu",
            2,
            |live| live.session.alter_current_v9(|_, rows| rows.truncate(1)),
            "menu length: Some(1), not Some(2)",
            0,
            0,
        ),
        (
            "menu",
            1,
            |live| live.session.alter_current_v9(|_, rows| rows.clear()),
            "the menu has an action: false, not true",
            0,
            0,
        ),
        (
            "check",
            2,
            |live| live.record.open.shown = json!([live.record.open.menu[0]]),
            "the shown menu fits: false, not true",
            0,
            0,
        ),
        (
            "check",
            2,
            |live| live.record.open.shown = live.record.open.menu.clone(),
            "the shown menu fits: false, not true",
            0,
            0,
        ),
        // A session without an open decision has no second form of the menu.
        (
            "check",
            2,
            |live| {
                let mut ended = session(&game(0, json!({"max_physical_decisions": 1})));
                answer(&mut ended, 0);
                live.record.open.read_shown(&ended).unwrap();
            },
            "the shown menu fits: false, not true",
            0,
            0,
        ),
        (
            "check",
            3,
            |live| answer(live.session, 0),
            "decision after scoring: ",
            0,
            1,
        ),
        (
            "check",
            3,
            |live| live.record.scored.as_mut().unwrap().logit_bits.push(0),
            "number of scores: 3, not 2",
            0,
            1,
        ),
        (
            "check",
            3,
            |live| live.record.scored.as_mut().unwrap().choice = 2,
            "the policy's choice 2 is below 2: false, not true",
            0,
            1,
        ),
        (
            "check",
            3,
            |live| live.record.scored.as_mut().unwrap().pairs.push(0),
            "length of pairs modulo 2: 1, not 0",
            0,
            1,
        ),
        (
            "score",
            1,
            |live| take_word(live, 0),
            "streams after scoring: ",
            0,
            2,
        ),
        (
            "draw",
            1,
            |live| {
                live.draws.uniform.next_u64();
            },
            "streams after the draw: ",
            2,
            1,
        ),
        (
            "check",
            5,
            |live| answer(live.session, 0),
            "counters after the step: [2, 2], not [1, 1]",
            1,
            1,
        ),
    ];
    let base = flat_v9_policy();
    for (stage, time, meddle, error, uniform, policy) in cases {
        let seen = spoiled(&base, (stage, time), meddle);
        let stop = seen.broken(error);
        assert_eq!(stop["decision"]["step"], 0);
        assert_eq!(stop["decision"]["actor"], "p0");
        assert_eq!(stop["choices"]["drawn"].is_u64(), uniform > 0);
        assert_eq!(stop["streams"], streams(0, uniform, [policy, 0]));
    }
}

/// Section 7.1: the five numbers of a decision, each of them wrong once.
#[test]
fn issue1342_survey_play_checks_of_the_numbers() {
    let whole = game(0, json!({}));
    let FastActorResponseV1::Decision(first) = session(&whole).current_response() else {
        panic!("no open decision");
    };
    let decision = |numbers: [u64; 5]| FastActorDecisionV1 {
        step: numbers[0],
        environment_revision: numbers[1],
        physical_decision_id: numbers[2],
        substep_index: numbers[3] as u32,
        substep_count: numbers[4] as u32,
        ..first
    };
    let mut record = Record::new(&whole);
    // The counters, the next part of a physical decision, and numbers that fit.
    for (after, part, fit) in [
        ([0, 0], [0, 0], [0, 0, 0, 0, 1]),
        ([7, 4], [0, 0], [7, 7, 4, 0, 3]),
        ([8, 4], [1, 3], [8, 8, 4, 1, 3]),
        ([9, 4], [2, 3], [9, 9, 4, 2, 3]),
    ] {
        (record.after, record.part) = (after, part);
        // No menu was read, so numbers that fit fail at the next check.
        let mut error = |numbers| record.check_decision(&decision(numbers)).unwrap_err().error;
        assert!(error(fit).starts_with("menu length: None"));
        for i in 0..5 {
            let mut wrong = vec![fit[i] + 1, fit[i].wrapping_sub(1)];
            if (i, part) == (4, [0, 0]) {
                // A new physical decision may have any number of parts but 0.
                wrong = vec![0];
            }
            for number in wrong {
                let mut numbers = fit;
                numbers[i] = number;
                let error = error(numbers);
                assert!(error.starts_with("numbers of the decision: "), "{error}");
            }
        }
    }

    // The same in a game: the revision begins again, and the counters do not.
    let seen = watch(
        &flat_v9_policy(),
        &whole,
        passing(0),
        |stage, time, live| {
            if (stage, time) == ("step", 2) {
                let state = live.session.game_state().clone();
                let again = live
                    .session
                    .rebuilt_with_state_v1(state, &Default::default());
                *live.session = again;
            }
        },
    );
    let error = "numbers of the decision: [2, 1, 2, 0, 1], not [2, 2, 2, 0, 1]";
    assert_eq!(seen.broken(error)["decision"]["revision"], 1);
    assert_eq!(seen.rows.len(), 2);
}

/// Section 7.1: the deal's two limits. The session keeps them itself, so only
/// a session with other limits than the deal can break these checks.
#[test]
fn issue1342_survey_play_checks_of_the_limits() {
    let limited = game(
        0,
        json!({"max_physical_decisions": 4, "max_policy_steps": 9}),
    );
    let FastActorResponseV1::Decision(first) = session(&limited).current_response() else {
        panic!("no open decision");
    };
    let fits = "menu length: None";
    let physical = "physical decision 4 is below the limit 4: false, not true";
    let steps = "the 10 steps to the end of this group are within the limit 9: false, not true";
    let mut record = Record::new(&limited);
    // The counters, and which part of how many is open.
    for (after, [part, parts], error) in [
        ([3, 3], [0, 1], fits),
        ([4, 4], [0, 1], physical),
        ([8, 3], [0, 1], fits),
        ([9, 3], [0, 1], steps),
        ([6, 3], [0, 3], fits),
        ([6, 3], [0, 4], steps),
        ([8, 3], [2, 3], fits),
        ([8, 3], [1, 3], steps),
    ] {
        record.after = after;
        record.part = if part == 0 { [0, 0] } else { [part, parts] };
        let decision = FastActorDecisionV1 {
            step: after[0],
            environment_revision: after[0],
            physical_decision_id: after[1],
            substep_index: part,
            substep_count: parts,
            ..first
        };
        let seen = record.check_decision(&decision).unwrap_err().error;
        assert!(seen.starts_with(error), "{after:?} {part}: {seen}");
    }

    // The same in a game, whose fourth decision is one too many.
    for (key, error) in [
        (
            "max_physical_decisions",
            "physical decision 3 is below the limit 3: false, not true",
        ),
        (
            "max_policy_steps",
            "the 4 steps to the end of this group are within the limit 3: false, not true",
        ),
    ] {
        let limited = game(0, json!({key: 3}));
        let seen = watch(&flat_v9_policy(), &limited, None, |stage, time, live| {
            if (stage, time) == ("menu", 1) {
                *live.session = session(&game(0, json!({})));
            }
        });
        assert_eq!(seen.broken(error)["decision"]["step"], 3);
        assert_eq!(seen.rows.len(), 3);
    }
}

/// A typed refusal has no result to check. The decision and the words are
/// checked all the same, and a failed check keeps the text of the refusal.
#[test]
fn issue1342_survey_play_checks_after_a_refusal() {
    // The encoder refuses the second decision. No word may be gone then.
    let base = flat_v9_policy();
    let cases: [(&str, u32, Meddle, &str, u64); 2] = [
        (
            "score",
            2,
            |live| take_word(live, 1),
            "streams after scoring: ",
            1,
        ),
        (
            "check",
            7,
            |live| *live.session = session(&game(0, json!({}))),
            "decision after scoring: ",
            0,
        ),
    ];
    for (stage, time, meddle, error, words) in cases {
        let seen = dealt(&base, |at, count, live| {
            if (at, count) == ("score", 2) {
                live.session.alter_current_v9(|_, rows| rows.swap(0, 1));
            }
            if (at, count) == (stage, time) {
                meddle(live);
            }
        });
        let stop = seen.broken(error);
        let text = stop["error"].as_str().unwrap();
        let first = "; after refusal_encoding: V9 actor-visible encoding: ";
        assert!(text.contains(first), "{text}");
        assert!(stop["refusal_kind"].is_null());
        assert_eq!(stop["decision"]["step"], 1);
        assert_eq!(stop["streams"], streams(0, 1, [1, words]));
    }

    // The policy refuses the first decision. Only one word may be gone then,
    // and only that of the acting seat.
    let base = endless_policy();
    let cases: [(Meddle, bool, u64, [u64; 2]); 4] = [
        (|live| take_word(live, 0), true, 0, [1, 0]),
        (|live| take_word(live, 1), false, 0, [0, 1]),
        (
            |live| {
                take_word(live, 0);
                take_word(live, 0);
            },
            false,
            0,
            [2, 0],
        ),
        (
            |live| {
                live.draws.uniform.next_u64();
            },
            false,
            1,
            [0, 0],
        ),
    ];
    for (meddle, fits, uniform, policy) in cases {
        let seen = spoiled(&base, ("score", 1), meddle);
        let stop = if fits {
            seen.stopped("refusal_other", "score")
        } else {
            seen.broken("streams after scoring: ")
        };
        let text = stop["error"].as_str().unwrap();
        assert_eq!(text.contains("; after refusal_other: "), !fits);
        assert_eq!(stop["streams"], streams(0, uniform, policy));
        assert!(stop["choices"]["drawn"].is_null());
    }

    // A result that is not finite is checked like any other.
    let seen = spoiled(&flat_v9_policy(), ("check", 3), |live| {
        let scored = live.record.scored.as_mut().unwrap();
        scored.value_bits = f32::NAN.to_bits();
        scored.pairs.push(0);
    });
    let both = "length of pairs modulo 2: 1, not 0; after refusal_other: a score is not finite";
    assert_eq!(seen.broken(both)["error"], both);
}

/// A reply that is not the session's own, and an ending that is not the
/// deal's. The choice before it is not confirmed.
#[test]
fn issue1342_survey_play_checks_of_a_reply() {
    // Casting the Bolt and passing leave the same counters, so only the reply
    // tells that the session is not the one that was answered.
    let base = flat_v9_policy();
    let seed = seed_for(0, &[(3, 0)]);
    let mut passed = None;
    let other = watch(
        &base,
        &game(seed, json!({})),
        bolt(seed),
        |stage, time, live| match (stage, time) {
            ("step", 1) => {
                let mut other = live.session.clone();
                answer(&mut other, 2);
                passed = Some(other);
            }
            ("check", 5) => *live.session = passed.take().unwrap(),
            _ => {}
        },
    );
    let stop = other.broken("response after the step: ");
    assert_eq!(stop["decision"]["step"], 0);
    assert!(stop["choices"]["submitted"].is_u64());

    let limited = spoiled(&base, ("menu", 1), |live| {
        *live.session = session(&game(0, json!({"max_physical_decisions": 2})));
    });
    let reason = "physical_decision_cap_reached:2";
    let error = format!("the reason {reason:?} at [2, 2] fits the ending: false, not true");
    let stop = limited.broken(&error);
    assert_eq!(stop["decision"]["step"], 1);
    assert!(stop["choices"]["submitted"].is_u64());
    let ending = unfinished("truncated", "decision_cap", reason);
    assert_eq!(stop["ending"], ending);
}

/// The kernel's object for an ending with these values and counters. `real` is
/// one that it made itself.
fn made_up(real: &Value, ending: &Value, counters: [u64; 2]) -> RlSessionTerminalV1 {
    let mut row = real.clone();
    for (key, value) in [
        ("terminal_classification", &ending["classification"]),
        ("terminal_outcome", &ending["outcome"]),
        ("terminal_code", &ending["code"]),
        ("winner", &ending["winner"]),
        ("terminal_reward", &ending["reward"]),
        ("terminal_reason", &ending["reason"]),
        ("policy_step_count", &json!(counters[0])),
        ("physical_decision_count", &json!(counters[1])),
    ] {
        assert!(row.get(key).is_some(), "{key}");
        row[key] = value.clone();
    }
    serde_json::from_value(row).expect("an ending")
}

/// Every rule of section 7.1 for endings, with the deal's limits 90 and 40.
#[test]
fn issue1342_survey_play_checks_of_an_ending() {
    let limits = json!({"max_policy_steps": 90, "max_physical_decisions": 40});
    let limited = game(0, limits);
    let mut record = Record::new(&limited);
    let real = {
        let mut session = session(&game(0, json!({"max_physical_decisions": 1})));
        answer(&mut session, 0);
        let FastActorResponseV1::Terminal(ending) = session.current_response() else {
            panic!("no ending");
        };
        json!(ending)
    };
    let fits = |ending: &Value, after: [u64; 2]| {
        let ending = made_up(&real, ending, after);
        let checked = record.check_ending(&ending, after);
        checked.is_ok()
    };

    // The table, and all of its rows with one value of another row.
    let mut draw = won("p0");
    draw["outcome"] = json!("draw");
    draw["winner"] = Value::Null;
    draw["reward"] = json!([0, 0]);
    let limit = |reason: &str| unfinished("truncated", "decision_cap", reason);
    let halt = |reason: &str| unfinished("halted", "fail_closed", reason);
    let table = [
        won("p0"),
        won("p1"),
        draw,
        limit("physical_decision_cap_reached:40"),
        limit("policy_step_cap_reached:90"),
        halt("engine_halted:made up"),
        halt("fail_closed:made up"),
    ];
    for row in &table {
        for other in &table {
            for key in keys(row) {
                let mut mixed = row.clone();
                mixed[key] = other[key].clone();
                assert_eq!(fits(&mixed, [90, 40]), table.contains(&mixed), "{mixed}");
            }
        }
    }

    // The reason has the deal's own limit, and the counters fit it.
    let [physical, steps] = ["physical_decision_cap_reached:", "policy_step_cap_reached:"];
    for (reason, number, after, due) in [
        (physical, "40", [55, 40], true),
        (physical, "40", [55, 39], false),
        (physical, "40", [55, 41], false),
        (physical, "41", [55, 41], false),
        (physical, "90", [90, 40], false),
        (physical, "", [55, 40], false),
        (steps, "90", [90, 7], true),
        (steps, "90", [73, 7], true),
        (steps, "90", [91, 7], false),
        (steps, "91", [90, 7], false),
        (steps, "40", [40, 40], false),
        (steps, "", [90, 7], false),
    ] {
        let reason = format!("{reason}{number}");
        assert_eq!(fits(&limit(&reason), after), due, "{reason} at {after:?}");
    }
    // A natural end has any other reason, and a halt begins with one of two.
    for start in [physical, steps, "engine_halted:", "fail_closed:"] {
        for (reason, natural) in [(start.to_owned(), false), (format!("not {start}"), true)] {
            let mut ending = won("p1");
            ending["reason"] = json!(reason);
            assert_eq!(fits(&ending, [9, 9]), natural, "{reason}");
            let halted = !natural && ![physical, steps].contains(&start);
            assert_eq!(fits(&halt(&reason), [9, 9]), halted, "{reason}");
        }
    }

    // It has the session's counters.
    for (counters, due) in [([9, 8], true), ([8, 8], false), ([9, 9], false)] {
        let ending = made_up(&real, &won("p0"), counters);
        assert_eq!(record.check_ending(&ending, [9, 8]).is_ok(), due);
    }

    // After a step error only a halt fits, and it meets the same rules.
    record.after = [9, 9];
    for (ending, due) in [
        (halt("fail_closed:made up"), true),
        (halt("made up"), false),
        (won("p0"), false),
    ] {
        let response = FastActorResponseV1::Terminal(made_up(&real, &ending, [9, 9]));
        assert_eq!(record.check_halted(&response).is_ok(), due, "{ending}");
    }

    // A choice inside a group can halt the game, but it meets no limit. The
    // opening goes on here, so its last two values are null.
    record.opening = record.required.clone();
    for key in OPENING_ENDS {
        record.opening[key] = Value::Null;
    }
    let cut = "a limit ends the game inside a group: true, not false";
    for (ending, after, due) in [
        (limit("policy_step_cap_reached:90"), [10, 10], None),
        (limit("policy_step_cap_reached:90"), [10, 9], Some(cut)),
        (halt("fail_closed:made up"), [10, 9], None),
    ] {
        let reply = FastActorResponseV1::Terminal(made_up(&real, &ending, after));
        let stop = record.check_reply(0, &reply, after).err();
        let error = stop.map(|stop| stop.error);
        assert_eq!(error.as_deref(), due, "{ending} at {after:?}");
    }
}

/// The session after a step error, which must be as it was before. A failed
/// check keeps the text of the step error.
#[test]
fn issue1342_survey_play_checks_after_a_step_error() {
    let after_a_choice = |changes: Value| {
        let mut session = session(&game(0, changes));
        answer(&mut session, 0);
        session
    };
    let one_keeps = json!({"mulligan_modes": ["learned", "keep_seven"]});
    let one_choice = json!({"max_physical_decisions": 1});
    for (other, error) in [
        (
            session(&game(0, json!({}))),
            "counters after the step error: [0, 0], not [1, 1]",
        ),
        // Here the first choice has ended the opening.
        (after_a_choice(one_keeps), "opening after the step error: "),
        (
            after_a_choice(one_choice),
            "ending after the step error: Truncated, not Halted",
        ),
    ] {
        let mut other = Some(other);
        let seen = dealt(&flat_v9_policy(), |stage, time, live| match (stage, time) {
            ("step", 2) => live.session.alter_current_v9(|_, rows| rows.clear()),
            ("check", 9) => *live.session = other.take().unwrap(),
            _ => {}
        });
        let stop = seen.broken(error);
        let text = stop["error"].as_str().unwrap();
        let first = "; after step_error: SelectedIndexOutOfRange";
        assert!(text.contains(first), "{text}");
        assert_eq!(stop["decision"]["step"], 1);
        assert_eq!(seen.rows.len(), 1);
    }
}

/// The opening's last two values, wrong before every score and after every
/// step. The opening has two choices here, and two more come after it.
#[test]
fn issue1342_survey_play_checks_of_the_opening() {
    let base = flat_v9_policy();
    let four = game(0, json!({"max_physical_decisions": 4}));
    let right = watch(&base, &four, None, |_, _, _| {});
    right.stopped("terminal_limit", "terminal");
    assert_eq!(opening_ends(&right), json!([[1, 1], "p0"]));

    let early = [
        json!([[1, 1], "p0"]),
        json!([[1, 1], null]),
        json!([null, "p0"]),
    ];
    let late = [
        json!([null, "p0"]),
        json!([[1, 1], null]),
        json!([[1, 2], "p0"]),
        json!([[2, 0], "p0"]),
        json!([[1, 1], "p1"]),
        json!([null, null]),
    ];
    for (time, step, wrong) in [
        (2, 0, &early[..]),
        (5, 0, &early[..]),
        (6, 1, &early[..]),
        // The last choice of the opening. No menu tells yet that it is over,
        // so two nulls would fit.
        (9, 1, &late[..5]),
        (10, 2, &late[..]),
        (13, 2, &late[..]),
        (14, 3, &late[..]),
        (17, 3, &late[..]),
    ] {
        for wrong in wrong {
            let seen = watch(&base, &four, None, |stage, count, live| {
                if (stage, count) == ("check", time) {
                    set_opening(live, wrong);
                }
            });
            let stop = seen.broken("opening: ");
            assert_eq!(stop["decision"]["step"], step, "{wrong}");
            let submitted = time % 4 == 1;
            assert_eq!(stop["choices"]["submitted"].is_u64(), submitted, "{wrong}");
            assert_eq!(opening_ends(&seen), *wrong);
        }
    }

    // Each seat has at least one choice, so the first one cannot be the last.
    let seen = spoiled(&base, ("check", 5), |live| {
        set_opening(live, &json!([[1, 0], "p0"]));
    });
    seen.broken("a seat made no choice in the opening: true, not false");

    // No menu of the opening comes after another one, whatever the values are.
    let mut keep = None;
    let seen = dealt(&base, |stage, time, live| match (stage, time) {
        ("menu", 1) => live
            .session
            .alter_current_v9(|_, rows| keep = Some(rows[0].clone())),
        ("menu", 5) => live
            .session
            .alter_current_v9(|_, rows| rows.fill(keep.clone().unwrap())),
        ("check", 14) => set_opening(live, &json!([null, null])),
        _ => {}
    });
    let stop = seen.broken("a menu of the opening comes after it: true, not false");
    assert_eq!(stop["decision"]["step"], 3);
}

/// A session that has lost its opening shows two nulls, like one whose opening
/// goes on. The first other menu or a natural end tells them apart.
#[test]
fn issue1342_survey_play_checks_of_a_lost_opening() {
    let base = flat_v9_policy();
    let lost = |second_has_lost: bool| {
        let first = session(&game(0, json!({})));
        let mut session = first.rebuilt_with_state_v1(passing(0).unwrap(), &Default::default());
        answer(&mut session, 0);
        session.census_edited_clone_v1(|state| {
            state.flat_v9_history_v1 = None;
            state.players[1].has_lost = second_has_lost;
        })
    };
    for (second_has_lost, step) in [(false, 2), (true, 1)] {
        let seen = dealt(&base, |stage, time, live| {
            if (stage, time) == ("step", 2) {
                *live.session = lost(second_has_lost);
            }
        });
        let stop = seen.broken("opening: ");
        assert_eq!(stop["decision"]["step"], step);
        assert_eq!(seen.rows.len(), step);
        assert_eq!(opening_ends(&seen), json!([null, null]));
        let ending = if second_has_lost {
            won("p0")
        } else {
            Value::Null
        };
        assert_eq!(stop["ending"], ending);
    }

    // The session loses the first turn while a decision after the opening is
    // open. The program reads both values again for every decision.
    let seen = spoiled(&base, ("menu", 4), |live| {
        let lost = |state: &mut GameState| state.flat_v9_history_v1 = None;
        *live.session = live.session.census_edited_clone_v1(lost);
    });
    let stop = seen.broken("opening: ");
    assert_eq!(stop["decision"]["step"], 2);
    assert!(stop["choices"]["drawn"].is_null());
    assert_eq!(opening_ends(&seen), json!([[1, 1], null]));
}

/// Games that end in their opening, and with its last choice. `watch` has
/// compared both values with the menus.
#[test]
fn issue1342_survey_play_games_that_end_with_the_opening() {
    let base = flat_v9_policy();
    for (limit, over) in [(1, false), (2, true)] {
        let game = game(0, json!({"max_physical_decisions": limit}));
        let seen = watch(&base, &game, None, |_, _, _| {});
        seen.stopped("terminal_limit", "terminal");
        assert_eq!(seen.game["opening"]["first_turn"].is_string(), over);
    }
    let seen = spoiled(&base, ("step", 2), |live| {
        let lost = |state: &mut GameState| state.players[1].has_lost = true;
        *live.session = live.session.census_edited_clone_v1(lost);
    });
    assert_eq!(seen.game["class"], "natural");
    assert_eq!(seen.game["ending"], won("p0"));
    assert_eq!(seen.rows.len(), 2);
}
