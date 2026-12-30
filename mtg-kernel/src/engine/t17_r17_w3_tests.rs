use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn upkeep() -> (GameState, ObjectId, ObjectId) {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Upkeep;
    state.turn = 2;
    let first = put(&mut state, P0, "Island", Zone::Library);
    let second = put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P1, "Island", Zone::Library);
    (state, first, second)
}

fn ready_for_draw(mut state: GameState) -> GameState {
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P1, .. }
    ));
    step(&mut state, Action::Pass).unwrap();
    assert_eq!(state.step, Step::Upkeep);
    assert!(state.stack.is_empty());
    state
}

fn draw_receipt(object: ObjectId) -> impl Fn(&CommittedEvent) -> bool {
    move |event| matches!(event, CommittedEvent::Draw { player: P0, object: Some(card) } if *card == object)
}

fn assert_draw_receipt_source(
    state: &GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) {
    // The in-driver entry point leaves the interval counter available for
    // inspection. Both upkeep priority passes were already admitted by step.
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let priority = advance_until_decision_in_driver_v1(&mut pilot);
    assert!(matches!(
        priority,
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(pilot.step, Step::Draw);
    let cost = steps_since_decision_v1(&pilot);

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(advance_until_decision_in_driver_v1(&mut fit), priority);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);

    let (_, (mut crossed, (decision, charges, writes))) = around_receipt(
        state,
        |state| {
            late_charges_v1::take();
            late_writes_v1::take();
            let decision = advance_until_decision_in_driver_v1(state);
            (decision, late_charges_v1::take(), late_writes_v1::take())
        },
        receipt,
    );
    let expected = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    };
    assert_eq!(decision, expected);
    assert!(charges.is_empty(), "late charges: {charges:?}");
    assert!(writes.is_empty(), "late writes: {writes:?}");
    assert_eq!(advance_until_decision(&mut crossed), expected);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn draw_step_extra_draw_names_quantum_riddler() {
    let (mut state, first, second) = upkeep();
    let riddler = put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let state = ready_for_draw(state);
    assert_draw_receipt_source(&state, riddler, draw_receipt(second));
    assert_draw_receipt_source(&state, ObjectId(0), draw_receipt(first));
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn draw_step_extra_draw_replaced_by_treasure_names_hullbreacher() {
    let (mut state, _, _) = upkeep();
    put(&mut state, P0, "Quantum Riddler", Zone::Battlefield);
    let hullbreacher = put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let treasure = card_def::card_id_by_name("Treasure Token").unwrap();
    let state = ready_for_draw(state);
    assert_draw_receipt_source(
        &state,
        hullbreacher,
        |event| matches!(event, CommittedEvent::CreateToken { token_def, controller: P1, .. } if *token_def == treasure),
    );
}
