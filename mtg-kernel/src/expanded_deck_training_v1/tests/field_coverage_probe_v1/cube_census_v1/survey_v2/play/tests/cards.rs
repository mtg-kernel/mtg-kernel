//! The cards of a stop, section 7.5, and the last choices, section 7.6.
//! `check_cards` has already compared `refs` with the text of the menus.

use super::*;
use crate::rl::{ActionSemanticV1, CardStableRefV1};

/// A source that is found under both names.
fn source(name: &str) -> Value {
    json!({"id": card(name), "name": name, "live_name": name})
}

/// Several actions name the Caretaker, and all of them aim at the Bushwhacker.
/// The choice before them came from the Island, which is in no action now.
#[test]
fn issue1342_survey_play_every_card_in_a_menu() {
    let base = flat_v9_policy();
    let stopped_at = |seed, decision| {
        let cards = position(seed, |state, actor| {
            for name in ["Island", "Saruli Caretaker", "Goblin Bushwhacker"] {
                put(state, actor, name, Zone::Battlefield);
            }
        });
        let point = panic_at(("score", decision));
        watch(&base, &game(seed, json!({})), cards, point)
    };
    let first = stopped_at(0, 1);
    let menu = first.stopped("panic", "score")["menu"].as_array().unwrap();
    let from_island = |action: &Value| action["source"]["card_db_id"] == card("Island");
    let tap = menu.iter().position(from_island).unwrap();

    let seed = seed_for(0, &[(menu.len() as u64, tap as u64)]);
    let seen = stopped_at(seed, 2);
    let stop = seen.stopped("panic", "score");
    let mut due = Vec::new();
    for action in 0..menu.len() - 2 {
        due.push(json!([action, 0, "cost_target", "Goblin Bushwhacker"]));
        due.push(json!([action, 1, "source", "Saruli Caretaker"]));
    }
    assert!(due.len() > 2);
    let found = stop["refs"].as_array().unwrap().iter().map(|row| {
        assert_eq!(row["name"], row["live_name"]);
        json!([row["action"], row["occurrence"], row["role"], row["name"]])
    });
    assert_eq!(found.collect::<Vec<_>>(), due);
    let cards = json!(["Goblin Bushwhacker", "Saruli Caretaker"]);
    assert_eq!(stop["cards"], cards);
    assert_eq!(stop["cards_complete"], true);
    for key in ["last_applied", "last_sourced"] {
        assert_eq!(stop[key]["step"], 0);
        assert_eq!(stop[key]["action"], tap);
        assert_eq!(stop[key]["source"], source("Island"));
    }
}

/// The Bolt is cast and aimed, and then its player passes. A Pass has no
/// source, and the open menu does not name the Bolt.
#[test]
fn issue1342_survey_play_last_choices() {
    let seed = seed_for(0, &[(3, 0), (3, 2)]);
    let game = game(seed, json!({}));
    let point = panic_at(("score", 4));
    let seen = watch(&flat_v9_policy(), &game, bolt(seed), point);
    let stop = seen.stopped("panic", "score");
    let pass = |actor: &str| json!({"action_kind": "pass", "actor": actor});
    assert_eq!(stop["menu"], json!([pass("p1")]));
    assert_eq!(stop["refs"], json!([]));
    assert_eq!(stop["cards_complete"], true);

    let applied = json!({
        "state": "applied",
        "step": 2,
        "action": 0,
        "semantic": pass("p0"),
        "source": null,
    });
    assert_eq!(stop["last_applied"], applied);
    let sourced = &stop["last_sourced"];
    assert_eq!(sourced["step"], 1);
    assert_eq!(sourced["action"], 2);
    assert_eq!(sourced["semantic"]["action_kind"], "choose_target");
    assert_eq!(sourced["source"], source("Lightning Bolt"));
}

/// The same game with two wrong references. An ID without a name makes the
/// list incomplete and hides nothing else. A card that is no longer there is
/// ordinary.
#[test]
fn issue1342_survey_play_incomplete_cards() {
    type Break = fn(&mut CardStableRefV1);
    let bolt_name = json!("Lightning Bolt");
    let cases: [(Break, [&Value; 2], bool); 2] = [
        (
            |card| card.card_db_id = u16::MAX,
            [&Value::Null, &bolt_name],
            false,
        ),
        (
            |card| card.zone_change_count += 1,
            [&bolt_name, &Value::Null],
            true,
        ),
    ];
    let cards = json!(["Island", "Lightning Bolt"]);
    for (break_it, names, complete) in cases {
        let seen = watch(
            &flat_v9_policy(),
            &game(0, json!({})),
            bolt(0),
            |stage, time, live| {
                assert!((stage, time) != ("score", 1), "made up");
                if (stage, time) == ("menu", 2) {
                    live.session.alter_current_v9(|_, rows| {
                        let ActionSemanticV1::CastSpell { source, .. } = &mut rows[0].semantic
                        else {
                            panic!("the first action is not a spell");
                        };
                        break_it(source);
                    });
                }
            },
        );
        let stop = seen.stopped("panic", "score");
        let first = &stop["refs"][0];
        assert_eq!([&first["name"], &first["live_name"]], names);
        assert_eq!(stop["cards"], cards);
        assert_eq!(stop["cards_complete"], complete);
    }

    // The menu was read, and then what the player sees of it was not.
    let session = session(&game(0, json!({})));
    let session = session.rebuilt_with_state_v1(bolt(0).unwrap(), &Default::default());
    let FastActorResponseV1::Decision(decision) = session.current_response() else {
        panic!("no open decision");
    };
    let mut open = Open::new(&decision);
    open.read_menu(&session);
    let stop = Stop::new("panic", "menu", "made up");
    let row = stop_row(&stop, &json!({}), open, [Value::Null, Value::Null]);
    assert_eq!(row["refs"].as_array().unwrap().len(), 2);
    assert_eq!(row["cards"], cards);
    assert_eq!(row["cards_complete"], false);
}

/// The menu shows that both Guides have gone to the library. The player must
/// not learn that and sees them as they were, so no live card fits that form.
/// The list is complete all the same.
#[test]
fn issue1342_survey_play_hidden_cards() {
    let game = game(0, json!({}));
    let point = panic_at(("score", 2));
    let seen = watch(&flat_v9_policy(), &game, hidden_triggers(0), point);
    let stop = seen.stopped("panic", "score");
    let refs = stop["refs"].as_array().unwrap();
    assert_eq!(refs.len(), 2 * 17);
    for row in refs {
        let live = row["in"] == "menu";
        let zone = if live { "Library" } else { "Battlefield" };
        assert_eq!(row["zone"], zone);
        assert_eq!(row["name"], "Guide of Souls");
        assert_eq!(row["live_name"].is_string(), live);
    }
    assert_eq!(stop["cards"], json!(["Guide of Souls"]));
    assert_eq!(stop["cards_complete"], true);

    assert_eq!(seen.rows[0]["shown"].as_array().unwrap().len(), 18);
    let applied = &stop["last_applied"];
    assert_eq!(applied["semantic"]["source"]["zone"], "Library");
    assert_eq!(applied["source"], source("Guide of Souls"));
}
