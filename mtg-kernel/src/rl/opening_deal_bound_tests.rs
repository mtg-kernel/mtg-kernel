use super::{
    build_preflighted_deck_pair_environment_v2, card_name, deal_validated_deck_pair_v1,
    try_deal_opening_hands,
};
use crate::card_def::card_id_by_name;
use crate::engine::UnsupportedMechanic;
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;
use crate::step_bound_v1::{
    late_charges_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, with_bound_v1, STEP_BOUND_V1,
};

#[test]
fn opening_deal_stops_between_seats_and_before_the_next_round_in_both_builders() {
    let deck = [card_id_by_name("Island").unwrap(); 40];
    for environment_v2 in [false, true] {
        let origin = if environment_v2 {
            GameState::new_from_libraries_environment_v2_with_starting_player_v1(
                &deck,
                &deck,
                card_name,
                19,
                PlayerId::P1,
            )
        } else {
            GameState::new_from_libraries_with_starting_player_v1(
                &deck,
                &deck,
                card_name,
                19,
                PlayerId::P1,
            )
        };
        let mut pilot = origin.clone();
        start_at(&mut pilot, 0);
        try_deal_opening_hands(&mut pilot).unwrap();
        let total = steps_since_decision_v1(&pilot);
        let mut fit = origin.clone();
        start_at(&mut fit, STEP_BOUND_V1 - total);
        try_deal_opening_hands(&mut fit).unwrap();
        assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
        assert_eq!(fit.engine.halted, None);
        assert_eq!(fit.players.each_ref().map(|p| p.hand.len()), [7, 7]);

        let mut prefix = origin.clone();
        start_at(&mut prefix, 0);
        for seat in [PlayerId::P0, PlayerId::P1] {
            late_charges_v1::take();
            let (_, (mut crossed, result)) = around_receipt(
                &origin,
                try_deal_opening_hands,
                |ev| matches!(ev, CommittedEvent::Draw { player, .. } if *player == seat),
            );
            assert_eq!(result.unwrap_err().settle(&mut crossed), Some(ObjectId(0)));
            assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
            let hands = if seat == PlayerId::P0 { [1, 0] } else { [1, 1] };
            assert_eq!(crossed.players.each_ref().map(|p| p.hand.len()), hands);
            assert!(late_charges_v1::take().is_empty());

            // The constructors start with a fresh meter. Put its test limit
            // immediately before this same draw and check the returned world.
            event::try_propose_and_commit(&mut prefix, ProposedEvent::draw(seat)).unwrap();
            let at = steps_since_decision_v1(&prefix);
            let mut built = with_bound_v1(at - 1, || {
                if environment_v2 {
                    build_preflighted_deck_pair_environment_v2(19, &deck, &deck, PlayerId::P1)
                        .unwrap()
                } else {
                    deal_validated_deck_pair_v1(19, [&deck, &deck], PlayerId::P1)
                }
            });
            assert_eq!(
                built.engine.halted,
                Some((UnsupportedMechanic::StepBoundExceeded, ObjectId(0)))
            );
            assert_eq!(steps_since_decision_v1(&built), at);
            assert_eq!(built.players.each_ref().map(|p| p.hand.len()), hands);
            assert!(crate::london_mulligan_v1::enable_london_mulligans_v1(&mut built).is_err());
            assert!(built.london_mulligans_v1.is_none());
        }
    }
}
