use super::*;
use crate::card_def::card_id_by_name;
use crate::engine::UnsupportedMechanic;
use crate::ids::ObjectId;
use crate::step_bound_v1::{
    late_charges_v1, receipt_tests_v1::start_at, steps_since_decision_v1, STEP_BOUND_V1,
};

fn opening() -> HumanOpeningV1 {
    let island = card_id_by_name("Island").unwrap();
    HumanOpeningV1::new_with_format(
        1,
        73,
        256,
        8192,
        ["p0".into(), "p1".into()],
        [vec![island; 40], vec![island; 40]],
        PlayerId::P0,
        PlayerId::P0,
        Some(DeckFormatV1::Limited40V1),
        Some(64),
    )
    .unwrap()
}

fn check_unchanged_hand(opening: &HumanOpeningV1, before: &GameState) {
    assert_eq!(
        opening.state.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, ObjectId(0)))
    );
    assert_eq!(steps_since_decision_v1(&opening.state), STEP_BOUND_V1 + 1);
    assert_eq!(opening.state.players, before.players);
    assert_eq!(
        opening.state.engine.event_history,
        before.engine.event_history
    );
    assert_eq!(
        opening.state.environment_randomization_v2(),
        before.environment_randomization_v2()
    );
    assert_eq!(
        opening.state.observation_journal.notes(),
        before.observation_journal.notes()
    );
    assert!(late_charges_v1::take().is_empty());
}

#[test]
fn staged_mulligan_carries_a_return_or_redraw_crossing_without_publishing_the_hand() {
    let mut pilot = opening();
    start_at(&mut pilot.state, 0);
    pilot.mulligan_checked().unwrap();
    let total = steps_since_decision_v1(&pilot.state);

    // Measure the two native event calls on the same initial hand and shuffle.
    let mut prefix = opening().state;
    start_at(&mut prefix, 0);
    let player = PlayerId::P0;
    let hand = prefix.players[0].hand.clone();
    let mut return_cost = 0;
    for card in hand {
        event::try_propose_and_commit(&mut prefix, ProposedEvent::zone_change(card, Zone::Library))
            .unwrap();
        if return_cost == 0 {
            return_cost = steps_since_decision_v1(&prefix);
        }
    }
    prefix.shuffle_library(player).unwrap();
    event::try_propose_and_commit(&mut prefix, ProposedEvent::draw(player)).unwrap();
    let redraw_cost = steps_since_decision_v1(&prefix);
    assert!(0 < return_cost && return_cost < redraw_cost && redraw_cost < total);

    let mut fit = opening();
    start_at(&mut fit.state, STEP_BOUND_V1 - total);
    fit.mulligan_checked().unwrap();
    assert_eq!(steps_since_decision_v1(&fit.state), STEP_BOUND_V1);
    assert_eq!(fit.state.engine.halted, None);
    assert_eq!(fit.mulligans_taken, 1);
    assert_eq!(fit.state.players[0].hand, pilot.state.players[0].hand);
    for at in [return_cost, redraw_cost] {
        let mut crossed = opening();
        let before = crossed.state.clone();
        start_at(&mut crossed.state, STEP_BOUND_V1 + 1 - at);
        late_charges_v1::take();
        assert!(matches!(
            crossed.mulligan_checked(),
            Err(HumanOpeningErrorV1::Engine(_))
        ));
        check_unchanged_hand(&crossed, &before);
        assert_eq!(crossed.mulligans_taken, 0);
        assert!(matches!(
            crossed.keep_checked(),
            Err(HumanOpeningErrorV1::Engine(_))
        ));
        assert_eq!(crossed.phase, HumanOpeningPhaseV1::Mulligan);
    }
}

#[test]
fn staged_bottom_keeps_the_live_hand_and_phase_on_crossing() {
    let ready_to_bottom = || {
        let mut opening = opening();
        opening.mulligan_checked().unwrap();
        opening.keep_checked().unwrap();
        opening
    };
    let mut pilot = ready_to_bottom();
    start_at(&mut pilot.state, 0);
    pilot.bottom_checked(&[0]).unwrap();
    let cost = steps_since_decision_v1(&pilot.state);
    assert!(cost > 0);

    let mut fit = ready_to_bottom();
    start_at(&mut fit.state, STEP_BOUND_V1 - cost);
    fit.bottom_checked(&[0]).unwrap();
    assert_eq!(steps_since_decision_v1(&fit.state), STEP_BOUND_V1);
    assert_eq!(fit.state.engine.halted, None);
    assert_eq!(fit.phase, HumanOpeningPhaseV1::Ready);
    assert_eq!(fit.state.players[0].hand.len(), 6);

    let mut crossed = ready_to_bottom();
    let before = crossed.state.clone();
    late_charges_v1::take();
    start_at(&mut crossed.state, STEP_BOUND_V1 + 1 - cost);
    assert!(matches!(
        crossed.bottom_checked(&[0]),
        Err(HumanOpeningErrorV1::Engine(_))
    ));
    check_unchanged_hand(&crossed, &before);
    assert_eq!(crossed.phase, HumanOpeningPhaseV1::Bottom);
    assert_eq!(crossed.mulligans_taken, 1);
}
