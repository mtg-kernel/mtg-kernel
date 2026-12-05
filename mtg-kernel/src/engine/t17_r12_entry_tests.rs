//! T17 round 12 (PR #1070): an interval an earlier charge already carried
//! past the bound admits no further work. `engine::step` refuses the answer
//! before any validation, admission or dispatch, and both typed event
//! adapters and the typed sacrifice batch return the crossing before any
//! preflight, copy, scan, receipt or move. In every build.

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], |c| format!("card-{c}"), 1);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    state
}

/// The interval as if `steps` charges were already taken in it; the rest of
/// the budget is kept.
fn pad(state: &mut GameState, steps: u64) {
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
}

/// The halt the settlement recorded, and the driver returns it without
/// appending.
fn assert_settled_halt(state: &mut GameState) {
    let source = match state.engine.halted {
        Some((BOUND_HALT, source)) => source,
        other => panic!("expected the bound halt, got {other:?}"),
    };
    let events = state.engine.event_history.len();
    assert_eq!(
        advance_until_decision(state),
        Decision::Halted {
            mechanic: BOUND_HALT,
            source,
        }
    );
    assert_eq!(state.engine.event_history.len(), events);
}

fn take_late_work() -> (Vec<String>, Vec<&'static str>, u64) {
    (
        late_charges_v1::take(),
        late_writes_v1::take(),
        crate::full_text_v1::late_donor_scans_v1::take(),
    )
}

#[test]
fn a_step_on_an_already_crossed_interval_is_refused_before_admission() {
    let mut state = world();
    put(&mut state, P0, "Guttersnipe", Zone::Battlefield);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    // An earlier append carried this interval past the bound.
    pad(&mut state, STEP_BOUND_V1 + 1);
    let before = state.clone();
    let events = state.engine.event_history.len();
    take_late_work();
    let refusal = step(&mut state, Action::Pass).unwrap_err();
    assert!(
        refusal.starts_with("the decision driver's interval already crossed its work bound"),
        "{refusal}"
    );
    assert_eq!(take_late_work(), (Vec::new(), Vec::new(), 0));
    assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1 + 1);
    assert_eq!(state.engine.event_history.len(), events);
    assert_eq!(state.priority_player, before.priority_player);
    assert_eq!(state.engine.priority_passes, before.engine.priority_passes);
    assert_eq!(state.stack, before.stack);
    assert_settled_halt(&mut state);
    // A second answer meets the recorded halt and changes nothing.
    let halted = state.clone();
    assert!(step(&mut state, Action::Pass).is_err());
    assert_eq!(state, halted);
}

#[test]
fn the_typed_event_adapter_returns_an_already_crossed_entry_untouched() {
    let mut state = world();
    let creature = put(&mut state, P0, "Guttersnipe", Zone::Battlefield);
    pad(&mut state, STEP_BOUND_V1 + 1);
    let before = state.clone();
    take_late_work();
    let crossed = crate::event::try_propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(creature, Zone::Graveyard),
    )
    .unwrap_err();
    assert_eq!(take_late_work(), (Vec::new(), Vec::new(), 0));
    assert_eq!(state, before, "a crossed entry changed the world");
    assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1 + 1);
    assert_eq!(state.objects.get(creature).zone, Zone::Battlefield);
    crossed.settle(&mut state);
    assert_settled_halt(&mut state);
}

#[test]
fn the_typed_batch_adapter_returns_an_already_crossed_entry_untouched() {
    let mut state = world();
    let first = put(&mut state, P0, "Guttersnipe", Zone::Battlefield);
    let second = put(&mut state, P0, "Masked Meower", Zone::Battlefield);
    pad(&mut state, STEP_BOUND_V1 + 1);
    let before = state.clone();
    take_late_work();
    let crossed = crate::event::try_propose_and_commit_batch(
        &mut state,
        vec![
            ProposedEvent::zone_change(first, Zone::Graveyard),
            ProposedEvent::zone_change(second, Zone::Graveyard),
        ],
    )
    .unwrap_err();
    assert_eq!(take_late_work(), (Vec::new(), Vec::new(), 0));
    assert_eq!(state, before, "a crossed entry changed the world");
    assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1 + 1);
    crossed.settle(&mut state);
    assert_settled_halt(&mut state);
}

#[test]
fn the_typed_sacrifice_batch_returns_an_already_crossed_entry_untouched() {
    let mut state = world();
    let victim = put(&mut state, P0, "Guttersnipe", Zone::Battlefield);
    pad(&mut state, STEP_BOUND_V1 + 1);
    let before = state.clone();
    take_late_work();
    let crossed = crate::event::try_propose_and_commit_sacrifice_batch(
        &mut state,
        victim,
        vec![ProposedEvent::zone_change(victim, Zone::Graveyard)],
    )
    .unwrap_err();
    assert_eq!(take_late_work(), (Vec::new(), Vec::new(), 0));
    assert_eq!(state, before, "a crossed entry changed the world");
    assert!(!state.engine.event_history.iter().any(
        |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == victim)
    ));
    crossed.settle(&mut state);
    assert_settled_halt(&mut state);
}
