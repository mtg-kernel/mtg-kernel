//! #1619: a mana source with one color takes `ActivateManaAbility`, and one
//! with more takes `ActivateManaAbilityChoice`. Six places decide which: the
//! menu, the session's check of that menu, the engine's list of offered
//! answers, both of its actions, and the test for mana-only windows. A color
//! that a nearly full pool leaves out must not make them disagree, so this
//! asks all six about the same source.

use super::*;
use crate::engine::{self, Action};
use crate::policy_observation_v6::tests::put;
use crate::priority_action_windows_v1::mana_enables_action_v1;
use crate::state::{GameState, ObjectLinkV4, Step};
use crate::surface::SurfaceAction;

/// `player`'s first main phase with `green` mana, Badgermole Cub, `source`
/// and Lightning Bolt in hand. Geothermal Crevice is a 3/3 creature here, as
/// Tezzeret, Cruel Captain's emblem makes permanents.
fn scene(player: PlayerId, source: &str, green: u8) -> (GameState, ObjectId) {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 0x1619);
    state.step = Step::Main1;
    state.active_player = player;
    state.priority_player = player;
    for seat in [PlayerId::P0, PlayerId::P1] {
        put(&mut state, seat, "Island", Zone::Library);
    }
    put(&mut state, player, "Badgermole Cub", Zone::Battlefield);
    put(&mut state, player, "Lightning Bolt", Zone::Hand);
    let land = put(&mut state, player, source, Zone::Battlefield);
    if source == "Geothermal Crevice" {
        let object = state.objects.get_mut(land);
        object.counters.plus1_plus1 = 3;
        let robot = ObjectLinkV4 {
            object: land,
            zone_change_count: object.zone_change_count,
        };
        let eternal = state.eternal_v1.get_or_insert_with(Default::default);
        eternal.vintage.robots.push(robot);
    }
    state.players[player.index()].mana_pool[ManaColor::G.pool_index()] = green;
    (state, land)
}

/// The Crevice makes {R}, or {B}{G} if it is sacrificed. With 254 green only
/// the {R} has room beside the Cub's {G}, and it keeps the form it has beside
/// the {B}. The Mountain never had more than one color.
#[test]
fn issue1619_six_places_agree_on_the_form_of_a_mana_action() {
    for player in [PlayerId::P0, PlayerId::P1] {
        for (name, green, colors) in [
            ("Geothermal Crevice", 100, vec![ManaColor::R, ManaColor::B]),
            ("Geothermal Crevice", 254, vec![ManaColor::R]),
            ("Mountain", 100, vec![ManaColor::R]),
            ("Mountain", 254, vec![ManaColor::R]),
        ] {
            let label = format!("{player:?}, {name}, {green} green");
            let (mut state, land) = scene(player, name, green);
            let bare = Action::ActivateManaAbility(land);
            let named = |color| Action::ActivateManaAbilityChoice(land, color);
            let (expected, other_form) = if name == "Mountain" {
                (vec![bare], named(ManaColor::R))
            } else {
                (colors.into_iter().map(named).collect::<Vec<_>>(), bare)
            };

            // The menu (`rl::for_each_mana_action`).
            let mut session = FastActorSessionV1::from_v2_fixture_state(state.clone());
            let menu: Vec<(usize, Action)> = session
                .current
                .as_ref()
                .expect("a decision")
                .candidates
                .iter()
                .enumerate()
                .filter_map(|(index, candidate)| match &candidate.policy_action {
                    PolicyActionV5::Surface(SurfaceAction::Action(
                        action @ (Action::ActivateManaAbility(id)
                        | Action::ActivateManaAbilityChoice(id, _)),
                    )) if *id == land => Some((index, action.clone())),
                    _ => None,
                })
                .collect();
            let rows: Vec<Action> = menu.iter().map(|(_, action)| action.clone()).collect();
            assert_eq!(rows, expected, "{label}");

            // The session's check accepts this menu, and not the other form.
            let valid = |session: &FastActorSessionV1| {
                flat_validate_origin_decision_v1(session.current.as_ref().unwrap(), &session.state)
                    .is_ok()
            };
            assert!(valid(&session), "{label}");
            session.current.as_mut().unwrap().candidates[menu[0].0].policy_action =
                PolicyActionV5::Surface(SurfaceAction::Action(other_form.clone()));
            assert!(!valid(&session), "{label}");

            // The engine offers and takes the same answers.
            let decision = engine::advance_until_decision(&mut state);
            for action in &expected {
                assert!(
                    engine::decision_offers_v1(&state, &decision, action),
                    "{label}: {action:?}"
                );
                let mut next = state.clone();
                engine::step(&mut next, action.clone())
                    .unwrap_or_else(|error| panic!("{label}: {action:?}: {error}"));
            }
            assert!(
                !engine::decision_offers_v1(&state, &decision, &other_form),
                "{label}: {other_form:?}"
            );
            assert!(
                engine::step(&mut state.clone(), other_form.clone()).is_err(),
                "{label}: {other_form:?}"
            );
            // An admitted answer reaches the action itself, which has its own
            // check of the form.
            let refused = engine::step_admitted_v1(&mut state.clone(), other_form.clone());
            assert!(refused.is_err(), "{label}: {other_form:?}");

            // The test for mana-only windows finds the {R} for the Bolt on
            // its first try. It skips an action that the engine refuses.
            let test = mana_enables_action_v1(&state, player, &[land], true);
            assert!(test.enables && !test.cap_reached, "{label}: {test:?}");
            assert_eq!(test.activations, 1, "{label}");
        }
    }
}
