#![cfg(feature = "eternal-fixtures")]

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 8], &[island; 8], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn cast_bolt() -> (GameState, ObjectId) {
    let mut state = world();
    let bolt = put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(
        &mut state,
        Action::ChooseTarget(Target::Player(PlayerId::P1)),
    )
    .unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(state.stack.last().unwrap().source, bolt);
    assert_ne!(bolt, ObjectId(0));
    (state, bolt)
}

fn assert_bound_halt(state: &mut GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert_eq!(
        state.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, source))
    );
    assert_eq!(
        advance_until_decision(state),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
}

fn assert_unscoped_checkpoint(mut state: GameState) {
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - 1);
    collect_and_queue_triggers(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);

    late_charges_v1::take();
    late_writes_v1::take();
    start_at(&mut state, STEP_BOUND_V1);
    collect_and_queue_triggers(&mut state);
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(state.engine.event_history, fit.engine.event_history);
    assert_eq!(state.stack, fit.stack);
    assert_eq!(state.engine.pending_triggers, fit.engine.pending_triggers);
    assert_bound_halt(&mut state, ObjectId(0));
}

#[test]
fn unscoped_checkpoint_does_not_name_a_waiting_spell() {
    let (state, _) = cast_bolt();
    assert!(state.engine.pending_triggers.is_empty());
    assert_unscoped_checkpoint(state);
}

#[test]
fn unscoped_checkpoint_does_not_name_a_queued_trigger() {
    let mut state = world();
    let titania = put(
        &mut state,
        PlayerId::P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let lumberjack = put(
        &mut state,
        PlayerId::P0,
        "Orcish Lumberjack",
        Zone::Battlefield,
    );
    let forest = put(&mut state, PlayerId::P0, "Forest", Zone::Battlefield);
    issue_and_step_for_test(
        &mut state,
        Action::ActivateManaAbilityWithCostTarget(lumberjack, ManaColor::G, forest),
    )
    .unwrap();
    assert!(state.stack.is_empty());
    assert_eq!(state.engine.pending_triggers.len(), 1);
    assert_eq!(state.engine.pending_triggers[0].source, titania);
    assert_ne!(titania, ObjectId(0));
    assert_unscoped_checkpoint(state);
}

#[test]
fn crossing_in_resolution_names_the_resolving_spell() {
    let (mut state, bolt) = cast_bolt();
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);

    let run = |state: &mut GameState| {
        late_charges_v1::take();
        late_writes_v1::take();
        let progress = resolve_top_of_stack(state);
        (progress, late_charges_v1::take(), late_writes_v1::take())
    };
    let ((fit, (progress, _, _)), (mut crossed, (_, charges, writes))) =
        around_receipt(&state, run, |event| {
            matches!(event, CommittedEvent::ZoneChange {
                object, from: Zone::Stack, to: Zone::Graveyard, ..
            } if *object == bolt)
        });
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(progress, ResolutionProgress::Complete);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.objects.get(bolt).zone, Zone::Graveyard);
    assert!(charges.is_empty(), "late charges: {charges:?}");
    assert!(writes.is_empty(), "late writes: {writes:?}");
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_bound_halt(&mut crossed, bolt);
}
