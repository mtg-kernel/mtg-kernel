#![cfg(feature = "eternal-fixtures")]

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_reads_v1, late_writes_v1, take_driver_counts_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every tested source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn answer_at(origin: &GameState, steps: u64, answer: &Action) -> (GameState, Decision) {
    let mut state = origin.clone();
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
    step(&mut state, answer.clone()).unwrap();
    let decision = advance_until_decision(&mut state);
    (state, decision)
}

/// Find the least allowance that reaches the next decision. The issuing
/// driver resets the meter, so check its recorded count for the exact fit
/// and again with one fewer step available for the final pass.
fn last_pass_names(
    origin: &GameState,
    answer: Action,
    expected: &Decision,
    owner: ObjectId,
) -> GameState {
    assert_eq!(&answer_at(origin, 0, &answer).1, expected);
    let cost = (1..=256)
        .find(|&cost| answer_at(origin, STEP_BOUND_V1 - cost, &answer).1 == *expected)
        .expect("the answer's work fits within 256 steps");
    let fit_steps = STEP_BOUND_V1 - cost;
    take_driver_counts_v1();
    assert_eq!(&answer_at(origin, fit_steps, &answer).1, expected);
    assert_eq!(take_driver_counts_v1().last().copied(), Some(STEP_BOUND_V1));

    late_charges_v1::take();
    late_reads_v1::take();
    late_writes_v1::take();
    let (crossed, stop) = answer_at(origin, fit_steps + 1, &answer);
    let late_charges = late_charges_v1::take();
    let late_reads = late_reads_v1::take();
    let late_writes = late_writes_v1::take();
    assert_eq!(
        take_driver_counts_v1().last().copied(),
        Some(STEP_BOUND_V1 + 1)
    );
    assert_eq!(
        stop,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: owner,
        }
    );
    assert!(
        late_charges.is_empty(),
        "charges after the crossing: {late_charges:?}"
    );
    assert!(
        late_writes.is_empty(),
        "writes after the crossing: {late_writes:?}"
    );
    assert!(
        late_reads.is_empty(),
        "size-dependent reads after the crossing: {late_reads:?}"
    );
    crossed
}

fn priority_for(state: &mut GameState, player: PlayerId) {
    for _ in 0..4 {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { player: holder, .. } if holder == player => return,
            Decision::CastSpellOrPass { .. } => step(state, Action::Pass).unwrap(),
            other => panic!("unexpected decision before {player:?}'s priority: {other:?}"),
        }
    }
    panic!("{player:?} never received priority");
}

fn before_resolving_top(state: &mut GameState) {
    priority_for(state, P0);
    step(state, Action::Pass).unwrap();
    priority_for(state, P1);
}

fn pending_effect_source(state: &GameState) -> Option<ObjectId> {
    state.engine.pending_effect.as_ref().map(|p| p.ctx.source)
}

#[test]
fn relic_discard_pass_names_relic_without_scanning_stack() {
    let mut state = world();
    let relic = put(&mut state, P0, "Relic of Sauron", Zone::Battlefield);
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
    let consider = put(&mut state, P0, "Consider", Zone::Hand);
    let first = put(&mut state, P0, "Island", Zone::Library);
    let second = put(&mut state, P0, "Island", Zone::Library);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;

    issue_and_step_for_test(&mut state, Action::CastSpell(brainstorm)).unwrap();
    priority_for(&mut state, P0);
    step(&mut state, Action::CastSpell(consider)).unwrap();
    priority_for(&mut state, P0);
    step(&mut state, Action::ActivateAbility(relic, 0)).unwrap();
    before_resolving_top(&mut state);

    let expected = Decision::Discard {
        player: P0,
        count: 1,
        choices: vec![first, second],
    };
    // The unfixed settlement's probe reports "pending owner stack scan".
    let crossed = last_pass_names(&state, Action::Pass, &expected, relic);
    let sources: Vec<_> = crossed.stack.iter().map(|item| item.source).collect();
    assert_eq!(sources, [brainstorm, consider, relic]);
    let retained = crossed.stack.last().unwrap().v4.stack_item_id;
    assert!(matches!(
        crossed.engine.pending_discard.as_ref().map(|p| &p.resume),
        Some(DiscardResume::FinishAbilityResolution { stack_item_id, .. })
            if *stack_item_id == retained
    ));
}

#[test]
fn flash_pass_before_painters_color_names_painter() {
    let mut state = world();
    let flash = put(&mut state, P0, "Flash", Zone::Hand);
    let painter = put(&mut state, P0, "Painter's Servant", Zone::Hand);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(flash)).unwrap();
    before_resolving_top(&mut state);
    step(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectTargets { player: P0, source, legal_targets, .. }
            if source == flash && legal_targets.contains(&Target::Object(painter))
    ));

    let expected = Decision::ChooseEffectOption {
        player: P0,
        source: painter,
        option_count: 5,
    };
    let answer = Action::ChooseEffectTarget(Target::Object(painter));
    let crossed = last_pass_names(&state, answer, &expected, painter);
    assert_eq!(pending_effect_source(&crossed), Some(flash));
    let servant = crossed.objects.get(painter);
    assert_eq!(servant.zone, Zone::Battlefield);
    assert_eq!(servant.v4.chosen_color, None);
}

#[test]
fn brainstorm_pass_before_the_miracle_reveal_names_fanatic() {
    let mut state = world();
    let brainstorm = put(&mut state, P0, "Brainstorm", Zone::Hand);
    let fanatic = put(&mut state, P0, "Metamorphosis Fanatic", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    assert_eq!(state.players[0].draws_this_turn, 0);
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(brainstorm)).unwrap();
    before_resolving_top(&mut state);

    let expected = Decision::ChooseEffectOption {
        player: P0,
        source: fanatic,
        option_count: 2,
    };
    let crossed = last_pass_names(&state, Action::Pass, &expected, fanatic);
    assert_eq!(pending_effect_source(&crossed), Some(brainstorm));
    // The reveal is staged but not yet issued: the crossing is the driver's
    // pass before it. The fit run above reached the reveal itself.
    assert_eq!(crossed.objects.get(fanatic).zone, Zone::Hand);
}

#[test]
fn vivi_pass_before_the_mana_choice_names_vivi() {
    let mut state = world();
    let vivi = put(&mut state, P0, "Vivi Ornitier", Zone::Battlefield);
    state.objects.get_mut(vivi).counters.plus1_plus1 = 1;
    priority_for(&mut state, P0);

    let expected = Decision::ChooseEffectOption {
        player: P0,
        source: vivi,
        option_count: 2,
    };
    let crossed = last_pass_names(&state, Action::ActivateManaAbility(vivi), &expected, vivi);
    assert!(crossed.stack.is_empty());
    assert_eq!(
        crate::eternal_cube_c7b_v1::pending_combo_mana_v1(&crossed).map(|choice| choice.source),
        Some(vivi)
    );
}
