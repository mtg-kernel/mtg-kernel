use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    state
}

#[test]
fn welder_publication_stops_before_priority_writes() {
    let mut state = world();
    let welder = put(&mut state, PlayerId::P0, "Goblin Welder", Zone::Battlefield);
    let rock = put(&mut state, PlayerId::P1, "Mind Stone", Zone::Battlefield);
    let donor = put(&mut state, PlayerId::P1, "Sol Ring", Zone::Graveyard);
    begin_activation(&mut state, PlayerId::P0, welder, 0);
    apply_choose_target(&mut state, Target::Object(rock)).unwrap();
    apply_choose_target(&mut state, Target::Object(donor)).unwrap();
    state.engine.priority_passes = [true, false];

    let ((_, ()), (crossed, ())) = around_receipt(&state, finalize_activation, |event| {
        matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
            if publication.source.source == welder)
    });
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(crossed.stack.last().unwrap().source, welder);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, welder))
    );
}

/// Goblin Welder's resolution commits its swap through the typed sacrifice
/// batch: the sacrifice receipt as step 65,537 ends the resolution before
/// any swap move, settled with Goblin Welder; at an exact fit the swap
/// happens.
#[test]
fn welder_resolution_sacrifice_receipt_stops_before_the_swap() {
    use crate::step_bound_v1::{
        receipt_tests_v1::start_at, steps_since_decision_v1, STEP_BOUND_V1,
    };
    let mut state = world();
    let welder = put(&mut state, PlayerId::P0, "Goblin Welder", Zone::Battlefield);
    let rock = put(&mut state, PlayerId::P1, "Mind Stone", Zone::Battlefield);
    let donor = put(&mut state, PlayerId::P1, "Sol Ring", Zone::Graveyard);
    begin_activation(&mut state, PlayerId::P0, welder, 0);
    apply_choose_target(&mut state, Target::Object(rock)).unwrap();
    apply_choose_target(&mut state, Target::Object(donor)).unwrap();
    finalize_activation(&mut state);
    assert_eq!(state.stack.last().map(|item| item.source), Some(welder));
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);

    // The exact fit: the swap happens.
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    advance_until_decision_in_driver_v1(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    advance_until_decision_in_driver_v1(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.objects.get(rock).zone, Zone::Graveyard);
    assert_eq!(fit.objects.get(donor).zone, Zone::Battlefield);

    let (_, (crossed, halt)) = around_receipt(
        &state,
        advance_until_decision_in_driver_v1,
        |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == rock),
    );
    assert_eq!(
        halt,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: welder,
        }
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, welder))
    );
    assert_eq!(crossed.objects.get(rock).zone, Zone::Battlefield);
    assert_eq!(crossed.objects.get(donor).zone, Zone::Graveyard);
}

#[test]
fn oath_publication_stops_before_placing_waiting_triggers() {
    let mut state = world();
    state.step = Step::Upkeep;
    let oath = put(
        &mut state,
        PlayerId::P0,
        "Oath of Druids",
        Zone::Battlefield,
    );
    put(
        &mut state,
        PlayerId::P1,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let upkeep = CommittedEvent::UpkeepBegan {
        player: PlayerId::P0,
    };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    state.engine.priority_passes = [true, false];

    let ((below, _), (crossed, halt)) =
        around_receipt(&state, drain_pending_triggers_or_decide, |event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == oath)
        });
    assert_eq!(below.engine.priority_passes, [false, false]);
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(
        halt,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: oath,
        })
    );
}

#[test]
fn spider_man_copy_receipt_stops_before_the_reflexive_trigger() {
    let mut state = world();
    put(&mut state, PlayerId::P1, "Llanowar Elves", Zone::Graveyard);
    let spider = put(&mut state, PlayerId::P0, "Superior Spider-Man", Zone::Hand);
    assert_ne!(spider, ObjectId(0));
    event::try_propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(spider, Zone::Battlefield),
    )
    .unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::ChooseEffectOption { source, .. } if source == spider)
    );

    let ((below, continued), (crossed, stopped)) = around_receipt(
        &state,
        |state| step(state, Action::ChooseEffectOption(1)),
        |event| matches!(event, CommittedEvent::CopyEntryProvenanceV1 { .. }),
    );
    continued.unwrap();
    stopped.unwrap();
    assert!(below
        .engine
        .pending_triggers
        .iter()
        .any(|trigger| trigger.source == spider));
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, spider))
    );
}

#[test]
fn oath_metamorph_prepared_receipt_stops_before_milling_revealed_prefix() {
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::JournalV1;
    use crate::step_bound_v1::late_writes_v1;

    let mut state = world();
    state.step = Step::Upkeep;
    let oath = put(
        &mut state,
        PlayerId::P0,
        "Oath of Druids",
        Zone::Battlefield,
    );
    assert_ne!(oath, ObjectId(0));
    put(
        &mut state,
        PlayerId::P1,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let donor = put(&mut state, PlayerId::P0, "Mind Stone", Zone::Battlefield);
    let prefix = put(&mut state, PlayerId::P0, "Island", Zone::Library);
    let metamorph = put(
        &mut state,
        PlayerId::P0,
        "Phyrexian Metamorph",
        Zone::Library,
    );
    assert_eq!(state.players[0].library, vec![prefix, metamorph]);
    let upkeep = CommittedEvent::UpkeepBegan {
        player: PlayerId::P0,
    };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0)).unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::ChooseEffectTargets { source, .. } if source == metamorph)
    );

    let donor_answer =
        |state: &mut GameState| step(state, Action::ChooseEffectTarget(Target::Object(donor)));
    let mut control = state.clone();
    donor_answer(&mut control).unwrap();
    assert_eq!(control.objects.get(prefix).zone, Zone::Graveyard);
    assert_eq!(control.objects.get(metamorph).zone, Zone::Battlefield);
    late_writes_v1::take();
    let ((_, _), (crossed, stopped)) = around_receipt(&state, donor_answer, |event| {
        matches!(event, CommittedEvent::MeddlingMageEntryV1 { journal }
            if matches!(journal.as_ref(), JournalV1::NoncastCopyPrepared { copy }
                if copy.physical.source == metamorph))
    });
    stopped.unwrap();
    assert_eq!(crossed.objects.get(prefix).zone, Zone::Library);
    assert!(!late_writes_v1::take().contains(&"Oath revealed prefix"));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, oath))
    );
}

/// An aborted Lurrus recast records the Aura's return before collecting
/// triggers and checking state-based actions, then resets priority.
#[test]
fn animate_dead_abort_receipt_stops_before_priority_reset() {
    use crate::step_bound_v1::{
        late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
        STEP_BOUND_V1,
    };

    let mut state = world();
    let p = PlayerId::P0;
    let black = crate::mana::ManaColor::B.pool_index();
    let generic = crate::mana::ManaColor::C.pool_index();
    put(&mut state, p, "Lurrus of the Dream-Den", Zone::Battlefield);
    let animate = put(&mut state, p, "Animate Dead", Zone::Hand);
    let corpse = put(&mut state, p, "Llanowar Elves", Zone::Graveyard);
    let announce = |state: &mut GameState| {
        state.players[0].mana_pool[black] = 1;
        state.players[0].mana_pool[generic] = 1;
        issue_and_step_for_test(state, Action::CastSpell(animate)).unwrap();
        issue_and_step_for_test(state, Action::ChooseTarget(Target::Object(corpse))).unwrap();
    };
    let resolve = |state: &mut GameState| {
        for _ in 0..2 {
            issue_and_step_for_test(state, Action::Pass).unwrap();
        }
        assert!(matches!(
            advance_until_decision(state),
            Decision::CastSpellOrPass { .. }
        ));
    };
    announce(&mut state);
    resolve(&mut state);
    resolve(&mut state);
    assert_eq!(state.objects.get(corpse).zone, Zone::Battlefield);
    event::propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(animate, Zone::Graveyard),
    );
    resolve(&mut state);
    assert_eq!(state.objects.get(corpse).zone, Zone::Graveyard);

    announce(&mut state);
    state.players[0].mana_pool[black] = 0;
    state.engine.priority_passes = [true, false];
    let abort = |state: &mut GameState| finalize_cast(state, Vec::new()).unwrap();
    let receipt = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::PaidCostCardCastAbortedV1 { restored }
            if restored.object == animate && restored.expected_zone == Zone::Graveyard)
    };
    let ((receipt_fit, ()), (crossed, ())) = around_receipt(
        &state,
        |state| {
            late_charges_v1::take();
            late_writes_v1::take();
            abort(state);
            assert!(late_charges_v1::take().is_empty());
            assert!(late_writes_v1::take().is_empty());
        },
        receipt,
    );
    // If the receipt fits exactly, the following SBA sweep crosses instead.
    // Neither crossing grants priority.
    for stopped in [&crossed, &receipt_fit] {
        assert_eq!(steps_since_decision_v1(stopped), STEP_BOUND_V1 + 1);
        assert_eq!(
            stopped.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, animate))
        );
        assert!(stopped.engine.event_history.last().is_some_and(receipt));
        assert_eq!(stopped.objects.get(animate).zone, Zone::Graveyard);
        assert_eq!(stopped.engine.priority_passes, [true, false]);
        assert_eq!(stopped.engine.priority_round, state.engine.priority_round);
    }

    // Budget the entire abort, including the checkpoint after the receipt.
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    abort(&mut pilot);
    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - steps_since_decision_v1(&pilot));
    abort(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert!(fit.engine.event_history.last().is_some_and(receipt));
    assert_eq!(fit.objects.get(animate).zone, Zone::Graveyard);
    assert_eq!(fit.engine.priority_passes, [false, false]);
    assert_eq!(fit.engine.priority_round, state.engine.priority_round + 1);
}

/// A1 row A49 (Animate Dead): its entry trigger's publication commits the
/// copy-entry receipt in the trigger publication tail. Made the crossing
/// (step 65,537), placement stops at Animate Dead's source; at step 65,536
/// the receipt does not cross.
#[test]
fn animate_dead_publication_stops_before_placing_waiting_triggers() {
    let mut state = world();
    let animate = put(&mut state, PlayerId::P0, "Animate Dead", Zone::Hand);
    let corpse = put(&mut state, PlayerId::P0, "Llanowar Elves", Zone::Graveyard);
    assert_ne!(animate, ObjectId(0));
    state.players[0].mana_pool[crate::mana::ManaColor::B.pool_index()] = 1;
    state.players[0].mana_pool[crate::mana::ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(animate)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(corpse))).unwrap();
    // The driver finishes the cast (its payment and publication) after the
    // last answer; until then the spell on the stack is the cast's
    // placeholder.
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(state.engine.pending_cast.is_none());
    assert_eq!(state.stack.last().map(|item| item.source), Some(animate));
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(
        state
            .engine
            .pending_triggers
            .iter()
            .any(|trigger| trigger.source == animate),
        "pending triggers {:?}; stack {:?}; the corpse is in {:?}",
        state
            .engine
            .pending_triggers
            .iter()
            .map(|trigger| trigger.source)
            .collect::<Vec<_>>(),
        state
            .stack
            .iter()
            .map(|item| item.source)
            .collect::<Vec<_>>(),
        state.objects.get(corpse).zone
    );
    state.engine.priority_passes = [true, false];

    let ((below, _), (crossed, halt)) =
        around_receipt(&state, drain_pending_triggers_or_decide, |event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == animate)
        });
    assert_eq!(below.engine.priority_passes, [false, false]);
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(
        halt,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: animate,
        })
    );
}
