use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    state
}

fn activate_loyalty(
    state: &mut GameState,
    name: &str,
    ability: u8,
    target: Option<Target>,
) -> ObjectId {
    let source = put(state, P0, name, Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(state, source, 5);
    issue_and_step_for_test(state, Action::ActivateAbility(source, ability)).unwrap();
    if let Some(target) = target {
        issue_and_step_for_test(state, Action::ChooseEffectTarget(target)).unwrap();
    }
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    let item = state
        .stack
        .last()
        .expect("the activated ability is on the stack");
    assert_eq!(item.source, source);
    assert_eq!(item.kind, StackItemKind::ActivatedAbility);
    assert_eq!(item.targets, target.into_iter().collect::<Vec<_>>());
    source
}

fn stack_combat_trigger(state: &mut GameState, source: ObjectId, target: Option<Target>) {
    for _ in 0..2 {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
    let mut decision = advance_until_decision(state);
    if let Some(target) = target {
        assert!(matches!(
            decision,
            Decision::ChooseTargets { legal_targets, .. } if legal_targets.contains(&target)
        ));
        step(state, Action::ChooseTarget(target)).unwrap();
        decision = advance_until_decision(state);
    }
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    assert_eq!(state.step, Step::BeginCombat);
    let item = state
        .stack
        .last()
        .expect("the combat trigger is on the stack");
    assert_eq!(item.source, source);
    assert_eq!(item.kind, StackItemKind::TriggeredAbility);
    assert_eq!(item.targets, target.into_iter().collect::<Vec<_>>());
}

fn resolve_at_counter_boundary(
    state: &GameState,
    source: ObjectId,
    recipient: ObjectId,
    amount: i32,
) -> (GameState, GameState) {
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    assert_eq!(
        resolve_top_of_stack(&mut pilot),
        ResolutionProgress::Complete
    );
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost), "fixture cost {cost}");

    let mut fits = state.clone();
    start_at(&mut fits, STEP_BOUND_V1 - cost);
    assert_eq!(
        resolve_top_of_stack(&mut fits),
        ResolutionProgress::Complete
    );
    assert_eq!(steps_since_decision_v1(&fits), STEP_BOUND_V1);
    assert!(crossed_v1(&fits).is_ok());
    assert_eq!(fits.engine.halted, None);
    assert_eq!(fits, pilot);

    let placed = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::PlusOneCountersAdded { object, player: P0, count, .. }
            if *object == recipient && *count == amount)
    };
    let (_, (mut crossed, (progress, charges, writes))) = around_receipt(
        state,
        |branch| {
            late_charges_v1::take();
            late_writes_v1::take();
            let progress = resolve_top_of_stack(branch);
            (progress, late_charges_v1::take(), late_writes_v1::take())
        },
        placed,
    );
    assert_eq!(progress, ResolutionProgress::Suspended);
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert!(charges.is_empty(), "{charges:?}");
    assert!(writes.is_empty(), "{writes:?}");
    assert!(crossed.engine.event_history.last().is_some_and(placed));
    assert!(crossed.engine.event_log.last().is_some_and(placed));
    assert_ne!(source, recipient);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    let stopped = crossed.clone();
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
    assert_eq!(crossed, stopped);
    (fits, crossed)
}

#[test]
fn elspeth_zero_crossing_stops_the_counter_loop_and_flying_grants() {
    let mut state = world();
    let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let second = put(&mut state, P0, "Elvish Mystic", Zone::Battlefield);
    let elspeth = activate_loyalty(&mut state, "Elspeth, Storm Slayer", 1, None);

    let (fits, crossed) = resolve_at_counter_boundary(&state, elspeth, first, 1);
    for creature in [first, second] {
        assert_eq!(fits.objects.get(creature).counters.plus1_plus1, 1);
        assert!(fits.engine.until_next_turn_keywords.iter().any(|effect| {
            effect.object_id == creature && effect.keywords.has(Keywords::FLYING)
        }));
    }
    assert_eq!(crossed.objects.get(first).counters.plus1_plus1, 1);
    assert_eq!(crossed.objects.get(second).counters.plus1_plus1, 0);
    assert!(crossed.engine.until_next_turn_keywords.is_empty());
    assert_eq!(
        crossed.engine.next_effect_timestamp,
        state.engine.next_effect_timestamp
    );
}

#[test]
fn nissa_plus_one_crossing_stops_before_untapping_and_animating() {
    let mut state = world();
    let land = put(&mut state, P0, "Forest", Zone::Battlefield);
    state.objects.get_mut(land).tapped = true;
    let nissa = activate_loyalty(
        &mut state,
        "Nissa, Who Shakes the World",
        0,
        Some(Target::Object(land)),
    );

    let (fits, crossed) = resolve_at_counter_boundary(&state, nissa, land, 3);
    assert_eq!(fits.objects.get(land).counters.plus1_plus1, 3);
    assert!(!fits.objects.get(land).tapped);
    assert!(fits.eternal_v1.as_ref().is_some_and(|eternal| eternal
        .c9c
        .nissa_animated_lands
        .iter()
        .any(|record| record.land.object == land)));
    assert_eq!(crossed.objects.get(land).counters.plus1_plus1, 3);
    assert!(crossed.objects.get(land).tapped);
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|eternal| eternal.c9c.nissa_animated_lands.is_empty()));
    assert_eq!(
        crossed.engine.next_effect_timestamp,
        state.engine.next_effect_timestamp
    );
}

#[test]
fn ouroboroid_crossing_stops_before_placing_counters_on_the_next_creature() {
    let mut state = world();
    let first = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let ouroboroid = put(&mut state, P0, "Ouroboroid", Zone::Battlefield);
    state.objects.get_mut(ouroboroid).counters.plus1_plus1 = 2;
    stack_combat_trigger(&mut state, ouroboroid, None);

    let (fits, crossed) = resolve_at_counter_boundary(&state, ouroboroid, first, 3);
    assert_eq!(fits.objects.get(first).counters.plus1_plus1, 3);
    assert_eq!(fits.objects.get(ouroboroid).counters.plus1_plus1, 5);
    assert_eq!(crossed.objects.get(first).counters.plus1_plus1, 3);
    assert_eq!(crossed.objects.get(ouroboroid).counters.plus1_plus1, 2);
}

#[test]
fn okoye_crossing_stops_before_marking_the_chosen_creature() {
    let mut state = world();
    let okoye = put(
        &mut state,
        P0,
        "Okoye, Mighty and Adored",
        Zone::Battlefield,
    );
    let creature = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    stack_combat_trigger(&mut state, okoye, Some(Target::Object(creature)));

    let (fits, crossed) = resolve_at_counter_boundary(&state, okoye, creature, 1);
    assert_eq!(fits.objects.get(creature).counters.plus1_plus1, 1);
    let marks = &fits.eternal_v1.as_ref().unwrap().c4b.okoye_marks;
    assert_eq!(marks.len(), 1);
    assert_eq!(marks[0].creature, creature);
    assert_eq!(marks[0].source.source, okoye);
    assert_eq!(crossed.objects.get(creature).counters.plus1_plus1, 1);
    assert!(crossed
        .eternal_v1
        .as_ref()
        .is_none_or(|eternal| eternal.c4b.okoye_marks.is_empty()));
}
