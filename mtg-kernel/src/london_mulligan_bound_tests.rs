use super::*;
use crate::card_def::card_id_by_name;
use crate::engine::UnsupportedMechanic;
use crate::event::CommittedEvent;
use crate::ids::ObjectId;
use crate::step_bound_v1::{
    late_charges_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

fn redraw() -> GameState {
    let deck = [card_id_by_name("Island").unwrap(); 40];
    let mut state = crate::rl::deal_validated_deck_pair_v1(78, [&deck, &deck], PlayerId::P0);
    enable_london_mulligans_v1(&mut state).unwrap();
    answer(&mut state, Action::ChooseLondonMulligan { mulligan: true }).unwrap();
    answer(&mut state, Action::ChooseLondonMulligan { mulligan: false }).unwrap();
    state
}

fn terminal() -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: ObjectId(0),
    }
}

#[test]
fn london_redraw_returns_the_terminal_before_rebinding_or_advancing_the_stage() {
    let origin = redraw();
    let first = origin.players[0].hand[0];
    let run = |s: &mut GameState| drain_or_decide(s).unwrap().unwrap();
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    assert!(matches!(
        run(&mut pilot),
        Decision::ChooseLondonBottom { .. }
    ));
    let total = steps_since_decision_v1(&pilot);

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - total);
    assert!(matches!(run(&mut fit), Decision::ChooseLondonBottom { .. }));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.london_mulligans_v1.as_ref().unwrap().counts, [1, 0]);

    for draw in [false, true] {
        late_charges_v1::take();
        let (_, (mut crossed, decision)) = around_receipt(&origin, run, |ev| {
            if draw {
                matches!(
                    ev,
                    CommittedEvent::Draw {
                        player: PlayerId::P0,
                        ..
                    }
                )
            } else {
                matches!(ev, CommittedEvent::ZoneChange { object, from: Zone::Hand, to: Zone::Library, .. } if *object == first)
            }
        });
        assert_eq!(decision, terminal());
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert_eq!(crossed.london_mulligans_v1, origin.london_mulligans_v1);
        if !draw {
            assert_eq!(crossed.legacy_rng(), origin.legacy_rng());
        }
        let history_len = crossed.engine.event_history.len();
        assert_eq!(run(&mut crossed), terminal());
        assert_eq!(crossed.engine.event_history.len(), history_len);
        assert!(late_charges_v1::take().is_empty());
    }
}

#[test]
fn london_bottom_stops_before_publishing_new_bindings() {
    let mut origin = redraw();
    assert!(matches!(
        drain_or_decide(&mut origin).unwrap(),
        Some(Decision::ChooseLondonBottom { .. })
    ));
    let card = origin.players[0].hand[0];
    let run = |s: &mut GameState| answer(s, Action::ChooseLondonBottom(card));
    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    run(&mut pilot).unwrap();
    let total = steps_since_decision_v1(&pilot);
    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - total);
    run(&mut fit).unwrap();
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_ne!(fit.london_mulligans_v1, origin.london_mulligans_v1);
    late_charges_v1::take();
    let (_, (crossed, stopped)) = around_receipt(
        &origin,
        run,
        |ev| matches!(ev, CommittedEvent::ZoneChange { object, to: Zone::Library, .. } if *object == card),
    );
    assert!(stopped.is_err());
    assert_eq!(crossed.london_mulligans_v1, origin.london_mulligans_v1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, ObjectId(0)))
    );
    assert!(late_charges_v1::take().is_empty());
}
