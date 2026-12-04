//! T17 round 13 (PR #1070): a crossing in a zone-change batch ends its
//! caller's work. `effect::commit_zone_change_batch` returned `Ok` after a
//! crossing, so a public mill went on to its completion work (the FlatV9
//! mill hook) after the crossing; it now returns the crossing to the
//! boundary that settles it (the Opus sweep's H-A1c).

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{late_charges_v1, late_writes_v1, receipt_tests_v1::around_receipt};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

#[test]
fn thought_scour_mill_crossing_stops_before_the_mill_completion() {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    let milled = [
        put(&mut state, P0, "Island", Zone::Library),
        put(&mut state, P0, "Swamp", Zone::Library),
        put(&mut state, P0, "Forest", Zone::Library),
    ];
    let scour = put(&mut state, P0, "Thought Scour", Zone::Hand);
    state.players[0].mana_pool[crate::mana::ManaColor::U.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(scour)).unwrap();
    for _ in 0..4 {
        match advance_until_decision(&mut state) {
            Decision::ChooseTargets { .. } => {
                step(&mut state, Action::ChooseTarget(Target::Player(P0))).unwrap();
            }
            Decision::CastSpellOrPass { .. } => break,
            other => panic!("unexpected decision casting Thought Scour: {other:?}"),
        }
    }
    assert_eq!(state.stack.last().map(|item| item.source), Some(scour));
    let library = state.players[0].library.clone();
    let milled_first = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Library, to: Zone::Graveyard, .. }
            if milled.contains(object))
    };
    let ((below, _), (crossed, (_, writes, charges))) = around_receipt(
        &state,
        |state| {
            late_writes_v1::take();
            late_charges_v1::take();
            let progress = resolve_top_of_stack(state);
            (progress, late_writes_v1::take(), late_charges_v1::take())
        },
        milled_first,
    );
    // Below the bound the mill completes and the card is drawn.
    assert_eq!(below.players[0].library.len(), library.len() - 3);
    // At the crossing nothing of the mill's tail runs: no completion work,
    // no second card, no draw.
    assert!(!writes.contains(&"public mill completion"), "{writes:?}");
    assert!(charges.is_empty(), "{charges:?}");
    assert_eq!(crossed.players[0].hand.len(), state.players[0].hand.len());
    assert_eq!(
        crossed.players[0]
            .library
            .iter()
            .filter(|card| milled.contains(card))
            .count(),
        2,
        "only the first card left the library"
    );
    let mut next = crossed.clone();
    assert_eq!(
        advance_until_decision(&mut next),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: scour,
        }
    );
}
