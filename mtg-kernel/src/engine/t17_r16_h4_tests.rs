use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
    STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn checkpoint_boundary(mut state: GameState, action: Action, source: ObjectId) -> GameState {
    assert_ne!(source, ObjectId(0));
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));

    // These boards need one SBA sweep after the action's receipts. Meter
    // the issued answer on a copy and put that last charge at the boundary.
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    step(&mut pilot, action.clone()).unwrap();
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "answer cost: {cost}");

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    step(&mut fit, action.clone()).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    let mut crossed = state;
    start_at(&mut crossed, STEP_BOUND_V1 + 1 - cost);
    late_charges_v1::take();
    late_writes_v1::take();
    step(&mut crossed, action).unwrap();
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let site = late_charges_v1::crossing_site().expect("the crossing charged a step");
    assert!(site.contains("step_bound_v1.rs:"), "crossed at {site}");
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
    fit
}

#[test]
fn land_play_checkpoint_names_the_played_land() {
    let mut state = world();
    let land = put(&mut state, P0, "Island", Zone::Hand);

    let fit = checkpoint_boundary(state, Action::PlayLand(land), land);
    assert_eq!(fit.objects.get(land).zone, Zone::Battlefield);
    assert_eq!(fit.players[P0.index()].lands_played_this_turn, 1);
}

#[test]
fn companion_checkpoint_names_the_companion() {
    let mut state = world();
    let lurrus = card_def::card_id_by_name("Lurrus of the Dream-Den").unwrap();
    crate::eternal_lurrus_v1::add_companions(&mut state, [Some(lurrus), None]);
    let companion = state.exile[0];
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 3;

    let fit = checkpoint_boundary(state, Action::ActivateAbility(companion, 0), companion);
    assert_eq!(fit.objects.get(companion).zone, Zone::Hand);
    assert_eq!(
        fit.players[P0.index()].mana_pool[ManaColor::C.pool_index()],
        0
    );
}

#[test]
fn arena_exert_checkpoint_names_the_arena() {
    let mut state = world();
    let arena = put(&mut state, P0, "Arena of Glory", Zone::Battlefield);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;

    let fit = checkpoint_boundary(state, Action::ActivateAbility(arena, 0), arena);
    assert!(fit.objects.get(arena).v4.skip_next_untap);
    assert_eq!(fit.players[P0.index()].restricted_mana_pool.0.len(), 2);
}

#[test]
fn cauldron_mana_checkpoint_names_the_creature_activating_the_grant() {
    let mut state = world();
    let cauldron = put(&mut state, P0, "Agatha's Soul Cauldron", Zone::Battlefield);
    let host = put(&mut state, P0, "Mother of Runes", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Graveyard);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(cauldron, 0)).unwrap();
    for _ in 0..16 {
        let answer = match advance_until_decision(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = if state.objects.get(elves).zone == Zone::Graveyard {
                    Target::Object(elves)
                } else {
                    Target::Object(host)
                };
                assert!(legal_targets.contains(&target));
                Action::ChooseTarget(target)
            }
            Decision::ChooseEffectTargets { legal_targets, .. } => {
                let target = Target::Object(host);
                assert!(legal_targets.contains(&target));
                Action::ChooseEffectTarget(target)
            }
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected Cauldron decision: {other:?}"),
        };
        step(&mut state, answer).unwrap();
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(elves).zone, Zone::Exile);
    assert_eq!(state.objects.get(host).counters.plus1_plus1, 1);
    let index = crate::standard_cards_v1::cauldron_granted_abilities(&state, host)
        .into_iter()
        .find(|(_, donor, _, _)| *donor == elves)
        .unwrap()
        .0;

    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    assert_eq!(state.stack.last().unwrap().source, bolt);

    let fit = checkpoint_boundary(state, Action::ActivateAbility(host, index), host);
    assert!(fit.objects.get(host).tapped);
    assert_eq!(
        fit.players[P0.index()].mana_pool[ManaColor::G.pool_index()],
        1
    );
    assert_eq!(fit.stack.last().unwrap().source, bolt);
}
