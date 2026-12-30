use super::*;
use crate::eternal_lurrus_v1;
use crate::extra_turn_v1::RemovalV1;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{late_writes_v1, receipt_tests_v1::around_receipt};

#[test]
fn tidebinder_stops_at_springheart_counter_receipt_before_suppression() {
    use crate::copy_entry_v1::{CounteredAbilityKindV1, ProvenanceV1};

    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 4], &[island; 4], crate::rl::card_name, 17);
    state.step = Step::Main1;
    let source = put(
        &mut state,
        PlayerId::P0,
        "Springheart Nantuko",
        Zone::Battlefield,
    );
    let land = put(&mut state, PlayerId::P0, "Forest", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    let target = state.stack.last().unwrap().v4.stack_item_id;
    let (below, crossed) = assert_tidebinder_receipt_boundary(state, target, |event| {
        matches!(event, CommittedEvent::CopyEntryProvenanceV1 { journal }
            if matches!(journal.as_ref(), ProvenanceV1::AbilityCountered { stack_item, kind: CounteredAbilityKindV1::SpringheartLandfall { .. } } if *stack_item == target))
    });
    let suppressed = |state: &GameState| {
        state
            .objects
            .get(source)
            .v4
            .creature_upgrade
            .as_ref()
            .is_some_and(|upgrade| !upgrade.suppressed_by.is_empty())
    };
    assert!(suppressed(&below));
    assert!(!suppressed(&crossed));
}

#[test]
fn tidebinder_stops_at_emrakul_counter_receipt_before_scanning_stack() {
    let (mut state, emrakul) = paid_spell(PlayerId::P0, "Emrakul, the Aeons Torn", 0, 15);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    let target = state.stack.last().unwrap().v4.stack_item_id;
    let (_, crossed) = assert_tidebinder_receipt_boundary(state, target, |event| {
        matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::Countered }
            if item.v4.stack_item_id == target)
    });
    assert!(crossed
        .stack
        .iter()
        .any(|item| item.source == emrakul && item.kind == StackItemKind::Spell));
}

fn assert_tidebinder_receipt_boundary(
    mut state: GameState,
    target: StackItemId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let player = PlayerId::P1;
    let tidebinder = put(&mut state, player, "Tishana's Tidebinder", Zone::Hand);
    assert_ne!(tidebinder, ObjectId(0));
    state.priority_player = player;
    state.players[player.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[player.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    begin_cast(&mut state, player, tidebinder);
    finalize_cast(&mut state, Vec::new()).unwrap();
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(
        matches!(drain_pending_triggers_or_decide(&mut state), Some(Decision::ChooseTargets { spell, .. }) if spell == tidebinder)
    );
    apply_choose_target(&mut state, Target::StackItem(target)).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    let source_contract = AbilitySourceContractV4::capture(&state, tidebinder);
    assert!(crate::eternal_premodern_p3d_v1::resolving_ability_source(&state).is_none());

    late_writes_v1::take();
    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, receipt);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(!crossed
        .stack
        .iter()
        .any(|item| item.v4.stack_item_id == target));
    assert!(!late_writes_v1::take().contains(&"Tidebinder stack scan"));
    assert_eq!(
        crate::eternal_premodern_p3d_v1::resolving_ability_source(&crossed),
        Some(source_contract)
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, tidebinder))
    );
    (below, crossed)
}

fn paid_spell(caster: PlayerId, name: &str, blue: u8, generic: u8) -> (GameState, ObjectId) {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries_with_starting_player_v1(
        &[island; 8],
        &[island; 8],
        crate::rl::card_name,
        17,
        caster,
    );
    state.step = Step::Main1;
    let spell = put(&mut state, caster, name, Zone::Hand);
    let pool = &mut state.players[caster.index()].mana_pool;
    pool[ManaColor::U.pool_index()] = blue;
    pool[ManaColor::C.pool_index()] = generic;
    begin_cast(&mut state, caster, spell);
    finalize_cast(&mut state, Vec::new()).unwrap();
    assert_eq!(state.stack.last().unwrap().source, spell);
    (state, spell)
}

#[test]
fn emrakul_publication_stops_before_trigger_placement_tail() {
    let (mut state, emrakul) = paid_spell(PlayerId::P0, "Emrakul, the Aeons Torn", 0, 15);
    state.engine.priority_passes = [true, false];
    let ((below, _), (crossed, halt)) =
        around_receipt(&state, drain_pending_triggers_or_decide, |event| {
            matches!(event, CommittedEvent::ExtraTurnOwnerPublishedV1 { item }
                if item.source == emrakul && item.kind == StackItemKind::TriggeredAbility)
        });
    assert_eq!(below.engine.priority_passes, [false, false]);
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(
        halt,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: emrakul
        })
    );
}

fn assert_native_crossing(state: &GameState, receipt: impl Fn(&CommittedEvent) -> bool) {
    let (_, (_, result)) = around_receipt(
        state,
        |state| {
            let item = state.stack.pop().unwrap();
            let mut ctx = ExecCtx::no_targets(item.source, item.controller);
            ctx.stack_item_id = Some(item.v4.stack_item_id);
            ctx.ability_source_contract = item.v4.ability_source_contract;
            ctx.targets.clone_from(&item.targets);
            ctx.target_contracts.clone_from(&item.v4.target_contracts);
            let program = item.inline_effect.clone().unwrap_or_else(|| {
                let def =
                    &card_def::CARD_DEFS[usize::from(state.objects.get(item.source).card_def)];
                (def.spell_effect)().unwrap()
            });
            effect::begin_resumable_resolution(&program, &ctx, item, state)
        },
        receipt,
    );
    assert_eq!(
        result.unwrap_err(),
        crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1
    );
}

#[test]
fn lutri_time_walk_copy_crossing_keeps_the_copy_without_restoring_lutri() {
    let (mut state, walk) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    let lutri = put(
        &mut state,
        PlayerId::P0,
        "Lutri, the Spellchaser",
        Zone::Hand,
    );
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, lutri);
    finalize_cast(&mut state, Vec::new()).unwrap();
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(
        matches!(drain_pending_triggers_or_decide(&mut state), Some(Decision::ChooseTargets { spell, .. }) if spell == lutri)
    );
    apply_choose_target(&mut state, Target::Object(walk)).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(state.stack.last().unwrap().source, lutri);

    let receipt = |event: &CommittedEvent| matches!(event, CommittedEvent::ExtraTurnOwnerPublishedV1 { item } if item.is_copy);
    assert_native_crossing(&state, receipt);
    let ((below, continued), (crossed, stopped)) =
        around_receipt(&state, resolve_top_of_stack, receipt);
    assert_eq!(continued, ResolutionProgress::Complete);
    let copy = crossed.stack.last().expect("copy publication committed");
    assert!(copy.is_copy);
    assert_eq!(below.stack, crossed.stack);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.engine.pending_effect.is_none());
    assert!(!crossed.stack.iter().any(|item| item.source == lutri));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, copy.source))
    );
}

#[test]
fn unpayable_mana_leak_settles_a_time_walk_counter_crossing() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let leak = put(&mut state, PlayerId::P0, "Mana Leak", Zone::Hand);
    state.priority_player = PlayerId::P0;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, leak);
    apply_choose_target(&mut state, Target::Object(walk)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();

    let receipt = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::Countered }
            if item.source == walk)
    };
    assert_native_crossing(&state, receipt);
    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, receipt);
    assert_eq!(below.objects.get(walk).zone, Zone::Graveyard);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.stack.is_empty());
    assert!(crossed.engine.pending_effect.is_none());
    assert_eq!(crossed.objects.get(walk).zone, Zone::Stack);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, leak))
    );
}

#[test]
fn mana_drain_stops_after_time_walk_counter_receipt() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let drain = put(&mut state, PlayerId::P0, "Mana Drain", Zone::Hand);
    state.priority_player = PlayerId::P0;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
    begin_cast(&mut state, PlayerId::P0, drain);
    apply_choose_target(&mut state, Target::Object(walk)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    let mut control = state.clone();
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Complete
    );
    assert_eq!(
        eternal_lurrus_v1::lurrus_state(&mut control)
            .mana_drains
            .len(),
        1
    );

    let ((below, _), (mut crossed, stopped)) = around_receipt(
        &state,
        resolve_top_of_stack,
        |event| {
            matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::Countered }
            if item.source == walk)
        },
    );
    assert_eq!(below.objects.get(walk).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(walk).zone, Zone::Stack);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, drain))
    );
    assert!(eternal_lurrus_v1::lurrus_state(&mut crossed)
        .mana_drains
        .is_empty());
}

#[test]
fn aang_stops_after_physical_time_walk_departure_receipt() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let aang = put(&mut state, PlayerId::P0, "Aang, Swift Savior", Zone::Hand);
    state.priority_player = PlayerId::P0;
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    begin_cast(&mut state, PlayerId::P0, aang);
    finalize_cast(&mut state, Vec::new()).unwrap();
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(
        matches!(drain_pending_triggers_or_decide(&mut state), Some(Decision::ChooseTargets { spell, .. }) if spell == aang)
    );
    apply_choose_target(&mut state, Target::Object(walk)).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::LeftStackWithoutResolving }
            if item.source == walk)
    });
    assert_eq!(crossed.objects.get(walk).zone, Zone::Exile);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, aang))
    );
    assert!(below
        .engine
        .exile_play_permissions
        .iter()
        .any(|permission| permission.object == walk));
    assert!(!crossed
        .engine
        .exile_play_permissions
        .iter()
        .any(|permission| permission.object == walk));
}

#[test]
fn virtual_time_walk_cease_stops_before_clearing_relations() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let (copy, copy_id) = copy_spell_for(&mut state, walk, PlayerId::P1).unwrap();
    late_writes_v1::take();
    let (_, (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ExtraTurnVirtualCeasedV1 { stack_item_id, .. }
            if *stack_item_id == copy_id)
    });
    // Re-fit (round 20): main's copy record now charges after the cease
    // receipt, so the fit run is sized to the whole resolution.
    let mut pilot = state.clone();
    crate::step_bound_v1::receipt_tests_v1::start_at(&mut pilot, 0);
    assert_eq!(
        resolve_top_of_stack(&mut pilot),
        ResolutionProgress::Complete
    );
    let cost = crate::step_bound_v1::steps_since_decision_v1(&pilot);
    let mut below = state.clone();
    crate::step_bound_v1::receipt_tests_v1::start_at(
        &mut below,
        crate::step_bound_v1::STEP_BOUND_V1 - cost,
    );
    let continued = resolve_top_of_stack(&mut below);
    assert_eq!(
        crate::step_bound_v1::steps_since_decision_v1(&below),
        crate::step_bound_v1::STEP_BOUND_V1
    );
    assert_eq!(continued, ResolutionProgress::Complete);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(below
        .engine
        .event_history
        .iter()
        .any(|event| matches!(event,
        CommittedEvent::ExtraTurnOwnerRemovedV1 { item, .. } if item.source == copy)));
    assert!(!crossed
        .stack
        .iter()
        .any(|item| item.v4.stack_item_id == copy_id));
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(crossed.stack.last().unwrap().source, walk);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, copy))
    );
}

#[test]
fn extra_turn_resolved_receipt_stops_before_starting_scheduler() {
    let (state, walk) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    let ((_, _), (crossed, progress)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::Resolved }
            if item.source == walk)
    });
    assert_eq!(progress, ResolutionProgress::Suspended);
    assert!(crossed.extra_turn_v1.is_none());
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, walk))
    );
}

#[test]
fn extra_turn_started_receipt_stops_before_installing_scheduler() {
    let (state, walk) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    let ((below, _), (crossed, _)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ExtraTurnStartedV1 { .. })
    });
    assert!(below.extra_turn_v1.is_some());
    assert!(crossed.extra_turn_v1.is_none());
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, walk))
    );
}

#[test]
fn extra_turn_scheduled_receipt_stops_before_queueing_turn() {
    let (state, walk) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    let ((below, _), (crossed, _)) = around_receipt(
        &state,
        resolve_top_of_stack,
        |event| matches!(event, CommittedEvent::ExtraTurnScheduledV1 { item } if item.source == walk),
    );
    assert_eq!(below.extra_turn_v1.unwrap().queued.len(), 1);
    assert!(crossed.extra_turn_v1.unwrap().queued.is_empty());
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, walk))
    );
}

#[test]
fn extra_turn_began_receipt_stops_before_advancing_turn() {
    let (mut state, walk) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    state.step = Step::Cleanup;
    let ((below, ()), (crossed, ())) = around_receipt(&state, advance_step, |event| {
        matches!(event, CommittedEvent::ExtraTurnBeganV1 { .. })
    });
    assert_eq!(below.turn_key_v1(), state.turn_key_v1() + 1);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, walk))
    );
    assert_eq!(crossed.extra_turn_v1, state.extra_turn_v1);
    assert_eq!(crossed.turn, state.turn);
    assert_eq!(crossed.active_player, state.active_player);
}
