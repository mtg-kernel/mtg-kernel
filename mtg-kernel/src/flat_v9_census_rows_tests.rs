//! #1342: a game of the by-name census offers the rows that the trainer's
//! session stores, in the same order. A JSON game with the older hand rule
//! (schemas 6 and 7) keeps its own order.
//!
//! `assert_rows_v1` runs at every decision that a coverage run visits. The
//! tests below hold the three kinds of menus on which the two orders differ,
//! each with real plays and for both seats, through the JSON session itself.

use super::*;
use crate::policy_surface_v5::{PolicyDecisionV5, PolicySurfaceV5};
use crate::rl::{
    canonical_effect_rows_v1, core_policy_action_candidates_v5,
    policy_legal_action_candidates_canonical_effects_v1, policy_observation_extensions_cube_v1,
    CorePolicyActionCandidateV1,
};
use crate::rl_session::{RlEpisodeSessionV1, RlSessionResponseV1};

/// The JSON rows of the live decision, in a game with or without the by-name
/// hand rule.
fn offered_v1(session: &FastActorSessionV1, by_name: bool) -> Vec<CorePolicyActionCandidateV1> {
    let (origin, _) = session.current_origin_and_candidates_v9().unwrap();
    let mut state = session.game_state().clone();
    state.hand_knowledge_by_name_v2 = by_name;
    // Only a combat scan's answers depend on the surface.
    let surface = PolicySurfaceV5::new_for_session();
    policy_legal_action_candidates_canonical_effects_v1(origin, &surface, &state)
        .unwrap()
        .into_iter()
        .map(|row| CorePolicyActionCandidateV1 {
            semantic: row.record.semantic,
            policy_action: row.policy_action,
        })
        .collect()
}

/// The older order, written out: the engine's rows after the frozen effect-row
/// preparation, or as they are where that refuses.
fn older_v1(session: &FastActorSessionV1) -> Vec<CorePolicyActionCandidateV1> {
    let (origin, _) = session.current_origin_and_candidates_v9().unwrap();
    let state = session.game_state();
    let mut rows = core_policy_action_candidates_v5(origin, state).unwrap();
    let actor = origin.actor(state).unwrap();
    if let Ok(extension) = policy_observation_extensions_cube_v1(state, actor) {
        let _ = canonical_effect_rows_v1(&mut rows, &extension, true, None);
    }
    rows
}

/// Checks both JSON forms at the live decision, with each row's action.
pub(super) fn assert_rows_v1(session: &FastActorSessionV1, label: &str) {
    let (origin, stored) = session.current_origin_and_candidates_v9().unwrap();
    // A combat scan needs the game's own surface, and either side has its own
    // function for one trigger of a group at a time. The paired games in
    // `by_name_parity/tests.rs` compare both.
    if matches!(
        origin,
        PolicyDecisionV5::AttackerInclusion { .. } | PolicyDecisionV5::BlockerInclusion { .. }
    ) || matches!(
        stored[0].semantic,
        ActionSemanticV1::ChooseTriggerOrderNext { .. }
    ) {
        return;
    }
    assert_eq!(offered_v1(session, true), stored, "{label}: by name");
    assert_eq!(
        offered_v1(session, false),
        older_v1(session),
        "{label}: with the older hand rule"
    );
}

/// The live menu as a JSON session sends it: with the older hand rule, then by
/// name. The second is the trainer's menu, and the first differs from it. Like
/// each game from schema 5 up, both show shroud and a Ward's payment.
fn sent_v1(session: &FastActorSessionV1) -> [Vec<ActionSemanticV1>; 2] {
    let sent = [false, true].map(|by_name| {
        let mut game = session.clone();
        let state = game.kernel_search_state_mut_for_test_v1();
        state.hand_knowledge_by_name_v2 = by_name;
        crate::rl::enable_public_shroud_v1(state);
        let json = RlEpisodeSessionV1::from_fast_session_with_effect_rows_for_test(&game, true);
        let RlSessionResponseV1::Decision(decision) = json.current_response() else {
            panic!("the JSON session has no live decision");
        };
        let rows = decision.legal_actions.into_iter();
        rows.map(|row| row.semantic).collect::<Vec<_>>()
    });
    let trainer = session.diagnostic_current_action_semantics().unwrap();
    assert_eq!(sent[1], trainer);
    assert_ne!(sent[0], trainer);
    sent
}

fn keeps_v1(menu: &[ActionSemanticV1]) -> Vec<u32> {
    let keep = |row: &ActionSemanticV1| match row {
        ActionSemanticV1::ChooseLegendPermanent { keep, .. } => keep.arena_id,
        other => panic!("not a legend row: {other:?}"),
    };
    menu.iter().map(keep).collect()
}

/// The cards that a search offers, each with the zone its row names for the
/// search's source.
fn found_v1(menu: &[ActionSemanticV1]) -> Vec<(u32, Zone)> {
    let found = |row: &ActionSemanticV1| match row {
        ActionSemanticV1::ChooseEffectTarget {
            source,
            target: TargetRefV1::Object { object },
            ..
        } => Some((object.arena_id, source.zone)),
        _ => None,
    };
    menu.iter().filter_map(found).collect()
}

/// A second Karakas arrives with a lower object number than the first. The
/// older order follows the numbers, the trainer's the battlefield, also after
/// each renumbering.
#[test]
fn issue1342_census_rows_follow_the_trainer_in_a_legend_menu() {
    for actor in SEATS {
        let mut state = ready_v1(actor);
        let second = put(&mut state, actor, "Karakas", Zone::Hand);
        let first = put(&mut state, actor, "Karakas", Zone::Battlefield);
        let mut run = RunV1::new(label_v1("census-legend", actor), actor, state);
        run.take(
            "play Karakas",
            |row| matches!(row, ActionSemanticV1::PlayLand { source, .. } if source.arena_id == second.0),
        );
        run.expect("the legend rule", |menu| legend_menu_v1(menu, 2));
        let [older, by_name] = sent_v1(&run.session);
        assert_eq!(keeps_v1(&older), [second.0, first.0]);
        assert_eq!(keeps_v1(&by_name), [first.0, second.0]);

        let mut reordered = 0;
        for seed in 1..=8 {
            let (objects, stack_items) = renumbering_v1(run.state(), seed);
            let renumbered = relabeled_session_v1(&run.session, &objects, &stack_items);
            assert_rows_v1(&renumbered, &format!("{} renumbered-{seed}", run.label));
            let [first, second] = [first, second].map(|land| objects[land.0 as usize]);
            if first > second {
                let [older, by_name] = sent_v1(&renumbered);
                assert_eq!(keeps_v1(&older), [second, first], "seed {seed}");
                assert_eq!(keeps_v1(&by_name), [first, second], "seed {seed}");
                reordered += 1;
            }
        }
        assert!(reordered > 0, "no renumbering turns the lands' numbers");
    }
}

/// Cracks `fetchland` and visits its search, which offers `card`.
fn crack_v1(run: &mut RunV1, fetchland: ObjectId, card: ObjectId) {
    run.pass_until("the fetchland's activation", |menu| {
        menu.iter().any(activate_v1(fetchland, None))
    });
    run.take("crack the fetchland", activate_v1(fetchland, None));
    run.pass_until("the search", |menu| menu.iter().any(object_target_v1(card)));
    run.visit();
}

/// A search above a Ward paid with life, which the frozen preparation refuses.
/// The older rows are the engine's then: the fetchland as it lies in the
/// graveyard, and equal cards from the top of the library down.
#[test]
fn issue1342_census_rows_follow_the_trainer_under_a_ward_paid_with_life() {
    for actor in SEATS {
        let mut cards = None;
        let mut run = bolt_the_witch_v1(actor, "census-ward-search", |state| {
            let delta = put(state, actor, "Polluted Delta", Zone::Battlefield);
            let islands = [0, 1].map(|_| put(state, actor, "Island", Zone::Library));
            state.players[actor.index()].library.reverse();
            cards = Some((delta, islands));
        });
        let (delta, [lower, upper]) = cards.unwrap();
        crack_v1(&mut run, delta, lower);
        let [older, by_name] = sent_v1(&run.session);
        assert_eq!(
            found_v1(&older),
            [(upper.0, Zone::Graveyard), (lower.0, Zone::Graveyard)]
        );
        assert_eq!(
            found_v1(&by_name),
            [(lower.0, Zone::Battlefield), (upper.0, Zone::Battlefield)]
        );
        run.settle(|_, menu| boolean_v1(menu, true));
        assert_eq!(run.refusals(), Vec::new(), "{}", run.text());
    }
}

/// A search with two equal cards, of which the player knows the place of one,
/// while an ability on the stack targets another. The older order gives the
/// lower number first, the trainer the known card.
#[test]
fn issue1342_census_rows_follow_the_trainer_between_equal_cards() {
    for actor in SEATS {
        let mut run = rule_h_search_tie_state_v1(actor);
        run.visit();
        let known = run.state().library_knowledge[actor.index()][actor.index()]
            .iter()
            .map(|entry| entry.object.0)
            .collect::<Vec<_>>();
        let [older, by_name] = sent_v1(&run.session).map(|menu| {
            let cards = found_v1(&menu).into_iter();
            cards.map(|(card, _)| card).collect::<Vec<_>>()
        });
        assert_eq!(by_name.len(), 2, "{by_name:?}");
        assert_eq!(by_name[..1], known);
        assert!(by_name[1] < by_name[0]);
        assert_eq!(older, [by_name[1], by_name[0]]);
    }
}
