use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::ObservationNoteKindV1;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn resolve_top(state: &mut GameState, source: ObjectId) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(state.stack.last().map(|item| item.source), Some(source));
    assert_eq!(resolve_top_of_stack(state), ResolutionProgress::Complete);
}

fn tinker_at_sacrifice() -> (GameState, ObjectId, ObjectId, ObjectId) {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 6], &[island; 7], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.reveal_meaning_v3.enable();
    let teferi = put(&mut state, P0, "Teferi, Time Raveler", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, teferi, 4);
    let lotus = put(&mut state, P0, "Black Lotus", Zone::Battlefield);
    let bauble = put(&mut state, P0, "Mishra's Bauble", Zone::Battlefield);
    let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let shards = put(&mut state, P0, "Bone Shards", Zone::Hand);
    let twister = put(&mut state, P0, "Timetwister", Zone::Hand);
    let tinker = put(&mut state, P0, "Tinker", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 1;
    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 3;

    issue_and_step_for_test(&mut state, Action::ActivateAbility(teferi, 0)).unwrap();
    resolve_top(&mut state, teferi);
    issue_and_step_for_test(&mut state, Action::CastSpell(shards)).unwrap();
    let mut paid = false;
    for _ in 0..4 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseSpellMode { legal_modes, .. } if legal_modes.contains(&0) => {
                Action::ChooseSpellMode(0)
            }
            Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Object(target)),
            Decision::Discard { choices, .. } if choices.contains(&tinker) => {
                step(&mut state, Action::Discard(vec![tinker])).unwrap();
                paid = true;
                break;
            }
            other => panic!("unexpected decision casting Bone Shards: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert!(paid);
    let item = state.stack.last().unwrap();
    assert_eq!(item.source, shards);
    assert!(item
        .v4
        .paid_cost_refs
        .iter()
        .any(|card| card.object == tinker));
    assert_eq!(state.objects.get(tinker).zone, Zone::Graveyard);

    // Teferi's +1 lets Timetwister resolve over Bone Shards. With six
    // other cards in P0's library, the draw necessarily returns Tinker.
    issue_and_step_for_test(&mut state, Action::CastSpell(twister)).unwrap();
    resolve_top(&mut state, twister);
    assert_eq!(state.objects.get(tinker).zone, Zone::Hand);
    assert_eq!(state.stack.last().map(|item| item.source), Some(shards));
    assert_eq!(state.objects.get(lotus).zone, Zone::Battlefield);
    assert!(state.players[P0.index()].mana_pool.iter().all(|&n| n == 0));

    issue_and_step_for_test(&mut state, Action::CastSpell(tinker)).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::ChooseCostTargets { source, candidates, .. }
        if source == tinker && candidates.contains(&lotus) && candidates.contains(&bauble))
    );
    (state, tinker, lotus, shards)
}

fn assert_tinker_revealed(state: &GameState, before: &GameState, tinker: ObjectId) {
    assert!(
        state.observation_journal.notes()[before.observation_journal.notes().len()..]
            .iter()
            .any(|note| match note.kind {
                ObservationNoteKindV1::HandCardRevealed {
                    observer: P1,
                    owner: P0,
                    object,
                } => object == tinker,
                _ => false,
            })
    );
    assert!(state.hand_knowledge[P1.index()][P0.index()]
        .iter()
        .any(|entry| {
            entry.object == tinker
                && entry.zone_change_count == state.objects.get(tinker).zone_change_count
        }));
    for observer in [P0, P1] {
        let transcript = state.reveal_meaning_v3.transcript(observer).unwrap();
        let last = transcript["operations"].as_array().unwrap().last().unwrap();
        let arrival = &last["events"][0];
        assert_eq!(arrival["kind"], "hand_arrival");
        assert_eq!(arrival["card_name"], "Tinker");
        assert_eq!(arrival["evidence"]["from_zone"], "stack");
    }
}

#[test]
fn tinker_abort_crossing_stops_before_revealing_its_return_to_hand() {
    let (state, tinker, lotus, shards) = tinker_at_sacrifice();
    let finish = |state: &mut GameState| {
        step(state, Action::ChooseCostTarget(lotus)).unwrap();
        advance_until_decision_in_driver_v1(state)
    };
    let receipt = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::PaidCostCardCastAbortedV1 { restored }
            if restored.object == tinker && restored.expected_zone == Zone::Hand)
    };
    let ((receipt_fit, _), (mut crossed, (decision, charges, writes))) = around_receipt(
        &state,
        |state| {
            late_charges_v1::take();
            late_writes_v1::take();
            let decision = finish(state);
            (decision, late_charges_v1::take(), late_writes_v1::take())
        },
        receipt,
    );
    let halt = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: tinker,
    };
    assert_eq!(decision, halt);
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert!(crossed.engine.event_history.last().is_some_and(receipt));
    assert!(charges.is_empty(), "late charges: {charges:?}");
    assert!(writes.is_empty(), "late writes: {writes:?}");
    assert_eq!(crossed.stack.last().map(|item| item.source), Some(shards));
    assert_eq!(crossed.objects.get(tinker).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(lotus).zone, Zone::Battlefield);
    assert!(crossed.engine.pending_cast.is_none());
    assert_eq!(crossed.engine.priority_round, state.engine.priority_round);
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(crossed.engine.event_log, state.engine.event_log);
    assert_eq!(
        crossed.observation_journal.notes(),
        state.observation_journal.notes()
    );
    assert_eq!(crossed.hand_knowledge, state.hand_knowledge);
    for observer in [P0, P1] {
        assert_eq!(
            crossed.reveal_meaning_v3.transcript(observer),
            state.reveal_meaning_v3.transcript(observer)
        );
    }
    let stopped = crossed.clone();
    assert_eq!(advance_until_decision(&mut crossed), halt);
    assert_eq!(crossed, stopped);
    assert_eq!(
        crossed.observation_journal.notes(),
        stopped.observation_journal.notes()
    );
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());

    // The reveal runs when the receipt itself exactly fits, before the
    // next charged checkpoint gets a chance to cross.
    assert_tinker_revealed(&receipt_fit, &state, tinker);

    // Size the fit for the whole answer, including the checkpoint after
    // the abort receipt and the return to the next priority decision.
    let mut pilot = state.clone();
    let priority = finish(&mut pilot);
    assert!(matches!(
        priority,
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let cost = steps_since_decision_v1(&pilot);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(finish(&mut fit), priority);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.stack.last().map(|item| item.source), Some(shards));
    assert!(fit.engine.pending_cast.is_none());
    assert_eq!(fit.objects.get(tinker).zone, Zone::Hand);
    assert_eq!(fit.objects.get(lotus).zone, Zone::Battlefield);
    assert!(fit.engine.event_history.last().is_some_and(receipt));
    assert_tinker_revealed(&fit, &state, tinker);
}
