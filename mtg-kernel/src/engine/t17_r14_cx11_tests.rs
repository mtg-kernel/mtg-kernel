use super::t17_r12_open_sites_tests::at_bound;
use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::{put, ready_state};
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
    STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = ready_state();
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source,
    }
}

fn choose_target(state: &mut GameState, spell: ObjectId, target: Target) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::ChooseTargets { spell: source, legal_targets, .. }
            if source == spell && legal_targets.contains(&target)
    ));
    step(state, Action::ChooseTarget(target)).unwrap();
}

fn choose_cost(state: &mut GameState, spell: ObjectId, pick: ObjectId, remaining: u8) {
    assert!(matches!(
        advance_until_decision(state),
        Decision::ChooseCostTargets { source, candidates, remaining: count, .. }
            if source == spell && count == remaining && candidates.contains(&pick)
    ));
    step(state, Action::ChooseCostTarget(pick)).unwrap();
}

fn stage_fireblast(state: &mut GameState) -> (ObjectId, [ObjectId; 2]) {
    let first = put(state, P0, "Mountain", Zone::Battlefield);
    let second = put(state, P0, "Mountain", Zone::Battlefield);
    // Three Mountains are too few for the mana cost and keep both sacrifice
    // picks interactive.
    put(state, P0, "Mountain", Zone::Battlefield);
    let fireblast = put(state, P0, "Fireblast", Zone::Hand);
    issue_and_step_for_test(state, Action::CastSpell(fireblast)).unwrap();
    choose_target(state, fireblast, Target::Player(P1));
    choose_cost(state, fireblast, first, 2);
    choose_cost(state, fireblast, second, 1);
    let pending = state.engine.pending_cast.as_ref().unwrap();
    assert_eq!(pending.origin_zone, Zone::Hand);
    assert_eq!(pending.cast_mode, Some(CastMode::Alternative));
    assert_eq!(pending.sacrifice_chosen, [first, second]);
    (fireblast, [first, second])
}

fn install_portable_hole_link(state: &mut GameState) {
    let target = put(state, P1, "Wild Mongrel", Zone::Battlefield);
    let hole = put(state, P0, "Portable Hole", Zone::Hand);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    issue_and_step_for_test(state, Action::CastSpell(hole)).unwrap();
    for _ in 0..8 {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { .. } if state.stack.is_empty() => break,
            Decision::CastSpellOrPass { .. } => {
                assert_eq!(state.stack.last().map(|item| item.source), Some(hole));
                assert_eq!(resolve_top_of_stack(state), ResolutionProgress::Complete);
            }
            Decision::ChooseTargets {
                spell,
                legal_targets,
                ..
            } => {
                assert_eq!(spell, hole);
                let target = Target::Object(target);
                assert!(legal_targets.contains(&target));
                step(state, Action::ChooseTarget(target)).unwrap();
            }
            other => panic!("unexpected Portable Hole decision: {other:?}"),
        }
    }
    assert_eq!(state.objects.get(target).zone, Zone::Exile);
    let [link] = state.engine.linked_exile_records.as_slice() else {
        panic!("Portable Hole installed its link");
    };
    assert_eq!(link.source.source, hole);
    assert_eq!(link.exiled, target);
}

#[test]
fn fireblast_multi_sacrifice_stops_before_linked_batch_end() {
    let mut state = world();
    install_portable_hole_link(&mut state);
    put(&mut state, P0, "Soul-Scar Mage", Zone::Battlefield);
    put(&mut state, P1, "Dauthi Voidwalker", Zone::Battlefield);
    let (fireblast, [first, second]) = stage_fireblast(&mut state);
    assert!(crate::eternal_prevention_order_v1::may_need_choice(&state));
    assert!(event::sacrifice_batch_replaced_v1(&state, &[first, second]));

    let ((fit, decision), (crossed, stopped)) = at_bound(
        &state,
        fireblast,
        advance_until_decision_in_driver_v1,
        |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == first),
    );
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    assert!(fit.engine.pending_cast.is_none());
    // Soul-Scar Mage's prowess trigger goes on the stack above Fireblast.
    assert!(fit.stack.iter().any(|item| item.source == fireblast));
    for mountain in [first, second] {
        assert_eq!(fit.objects.get(mountain).zone, Zone::Exile);
        assert_eq!(crossed.objects.get(mountain).zone, Zone::Battlefield);
    }
    assert_eq!(stopped, bound_halt(fireblast));
    assert_eq!(
        crossed.engine.linked_exile_records,
        state.engine.linked_exile_records
    );

    // The initial advance pass can cross with the same runner installed,
    // before any payment. Its runner plus the batch opening is the state at
    // the sacrifice marker. Closing the batch changes that depth and runs
    // the linked-exile retain even with no queued departures.
    let mut expected = state.clone();
    start_at(&mut expected, STEP_BOUND_V1);
    assert_eq!(
        advance_until_decision_in_driver_v1(&mut expected),
        bound_halt(fireblast)
    );
    assert!(crate::linked_aura_operation_v1::locally_owned(&expected));
    crate::linked_aura_operation_v1::begin_batch(&mut expected);
    assert_eq!(
        crossed.engine.linked_aura_operation_v1, expected.engine.linked_aura_operation_v1,
        "the crossing must leave the batch open"
    );
}

/// These completed non-compound announcements have one advance pass before
/// final preparation. Sweep the projection's independently counted receipts
/// in the finishing call, and check the whole call at an exact fit.
fn projection_crossings(state: &GameState, spell: ObjectId, receipts: u64) -> GameState {
    let pending = state.engine.pending_cast.as_ref().unwrap();
    let definition = &card_def::CARD_DEFS[usize::from(state.objects.get(spell).card_def)];
    assert!(compound_cast_cost_v1::Costs::pending(state, pending, definition).is_none());

    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let decision = advance_until_decision_in_driver_v1(&mut pilot);
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    assert_eq!(pilot.engine.halted, None);
    assert!(pilot.engine.pending_cast.is_none());
    assert_eq!(pilot.stack.last().map(|item| item.source), Some(spell));
    let cost = steps_since_decision_v1(&pilot);
    assert!((receipts + 1..=128).contains(&cost), "fixture cost {cost}");

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    assert_eq!(advance_until_decision_in_driver_v1(&mut fit), decision);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot);

    let halt = bound_halt(spell);
    for receipt in 1..=receipts {
        let mut crossed = state.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - receipt);
        late_charges_v1::take();
        late_writes_v1::take();
        assert_eq!(
            advance_until_decision_in_driver_v1(&mut crossed),
            halt,
            "projection receipt {receipt}"
        );
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        assert_eq!(
            crossed.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, spell))
        );
        assert_eq!(
            crossed.engine.event_history, state.engine.event_history,
            "projection receipt {receipt} escaped scratch"
        );
        assert_eq!(crossed.engine.event_log, state.engine.event_log);
        assert_eq!(crossed.objects, state.objects);
        assert_eq!(crossed.players, state.players);
        assert_eq!(crossed.stack, state.stack);
        assert_eq!(
            crossed.engine.pending_cast.as_ref().map(|cast| cast.spell),
            Some(spell)
        );
        assert_eq!(crossed.hand_knowledge, state.hand_knowledge);
        assert_eq!(
            crossed.observation_journal.notes(),
            state.observation_journal.notes()
        );
        let stopped = crossed.clone();
        assert_eq!(advance_until_decision(&mut crossed), halt);
        assert_eq!(crossed, stopped);
        let charges = late_charges_v1::take();
        let writes = late_writes_v1::take();
        assert!(
            charges.is_empty(),
            "projection receipt {receipt}: {charges:?}"
        );
        assert!(
            writes.is_empty(),
            "projection receipt {receipt}: {writes:?}"
        );
    }
    fit
}

#[test]
fn fireblast_from_hand_carries_both_base_payment_projections() {
    let mut state = world();
    let (fireblast, mountains) = stage_fireblast(&mut state);
    // The preparation and the base application each commit a sacrifice and
    // a zone change for each Mountain on separate copies.
    let fit = projection_crossings(&state, fireblast, 8);
    assert_eq!(
        fit.stack.last().unwrap().v4.cast_method,
        Some(CastMethodV4::Alternative)
    );
    for mountain in mountains {
        assert_eq!(fit.objects.get(mountain).zone, Zone::Graveyard);
    }
}

#[test]
fn crop_rotation_carries_the_mana_and_additional_payment_projections() {
    let mut state = world();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let rotation = put(&mut state, P0, "Crop Rotation", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::CastSpell(rotation)).unwrap();
    choose_cost(&mut state, rotation, island, 1);

    // One Forest tap and mana addition, then a sacrifice and zone change
    // in each of the two projections of the additional cost.
    let fit = projection_crossings(&state, rotation, 6);
    assert!(fit.objects.get(forest).tapped);
    assert_eq!(fit.objects.get(island).zone, Zone::Graveyard);
}

#[test]
fn monstrous_emergence_mana_projection_stops_before_the_hand_reveal() {
    let mut state = world();
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let revealed = put(&mut state, P0, "Wild Mongrel", Zone::Hand);
    put(&mut state, P0, "Llanowar Elves", Zone::Hand);
    let target = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let emergence = put(&mut state, P0, "Monstrous Emergence", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::CastSpell(emergence)).unwrap();
    choose_target(&mut state, emergence, Target::Object(target));
    choose_cost(&mut state, emergence, revealed, 1);
    assert!(!state.hand_knowledge_by_name_v2);
    assert!(!PaidCostRefV4::capture(&state, revealed).visible_to(P1));

    // Two land taps with their mana additions. The reveal writes knowledge
    // and observation notes, so it needs the latch but does not cause a charge.
    let fit = projection_crossings(&state, emergence, 4);
    assert!(fit.objects.get(forest).tapped);
    assert!(fit.objects.get(island).tapped);
    assert_eq!(fit.objects.get(revealed).zone, Zone::Hand);
    assert!(fit.hand_knowledge[P1.index()][P0.index()]
        .iter()
        .any(|entry| entry.object == revealed));
    // The receipt's visibility was captured on the projection before the
    // live reveal. It confirms that the exact-fit projection ran the reveal.
    let payment = fit.stack.last().unwrap().v4.paid_cost_refs.as_slice();
    assert!(payment.iter().any(|reference| {
        reference.object == revealed && reference.zone == Zone::Hand && reference.visible_to(P1)
    }));
}
