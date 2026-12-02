use super::*;
use crate::eternal_cube_c9a_v1::{self, C9aOpV1};
use crate::eternal_lurrus_v1::{self, LurrusOpV1};
use crate::extra_turn_v1::{self, RemovalV1};
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{late_writes_v1, receipt_tests_v1::around_receipt};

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

fn target_ctx(state: &GameState, source: ObjectId, target: ObjectId) -> ExecCtx {
    let mut ctx = ExecCtx::no_targets(source, PlayerId::P0);
    ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(state, source));
    ctx.targets.push(Target::Object(target));
    ctx.target_contracts.push(StackTargetContractV4::capture(
        state,
        Target::Object(target),
    ));
    ctx
}

#[test]
fn mana_drain_stops_after_time_walk_counter_receipt() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let drain = put(&mut state, PlayerId::P0, "Mana Drain", Zone::Graveyard);
    let ctx = target_ctx(&state, drain, walk);
    let run =
        |state: &mut GameState| eternal_lurrus_v1::execute(&LurrusOpV1::ManaDrainV1, &ctx, state);
    let mut control = state.clone();
    run(&mut control);
    assert_eq!(
        eternal_lurrus_v1::lurrus_state(&mut control)
            .mana_drains
            .len(),
        1
    );

    let ((below, ()), (mut crossed, ())) = around_receipt(&state, run, |event| {
        matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::Countered }
            if item.source == walk)
    });
    assert_eq!(below.objects.get(walk).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(walk).zone, Zone::Stack);
    assert!(eternal_lurrus_v1::lurrus_state(&mut crossed)
        .mana_drains
        .is_empty());
}

#[test]
fn aang_stops_after_physical_time_walk_departure_receipt() {
    let (mut state, walk) = paid_spell(PlayerId::P1, "Time Walk", 1, 1);
    let aang = put(
        &mut state,
        PlayerId::P0,
        "Aang, Swift Savior",
        Zone::Battlefield,
    );
    let ctx = target_ctx(&state, aang, walk);
    let ((below, ()), (crossed, ())) = around_receipt(
        &state,
        |state| eternal_cube_c9a_v1::execute(&C9aOpV1::AangAirbendV1, &ctx, state),
        |event| {
            matches!(event, CommittedEvent::ExtraTurnOwnerRemovedV1 { item, outcome: RemovalV1::LeftStackWithoutResolving }
            if item.source == walk)
        },
    );
    assert_eq!(crossed.objects.get(walk).zone, Zone::Exile);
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
    let ((below, _), (crossed, result)) = around_receipt(
        &state,
        |state| apply_live_stack_spell_departure(state, copy, Zone::Exile),
        |event| {
            matches!(event, CommittedEvent::ExtraTurnVirtualCeasedV1 { stack_item_id, .. }
            if *stack_item_id == copy_id)
        },
    );
    assert!(result.unwrap());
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
}

#[test]
fn extra_turn_started_receipt_stops_before_installing_scheduler() {
    let (state, _) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    let ((below, _), (crossed, _)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ExtraTurnStartedV1 { .. })
    });
    assert!(below.extra_turn_v1.is_some());
    assert!(crossed.extra_turn_v1.is_none());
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
}

#[test]
fn extra_turn_began_receipt_stops_before_advancing_turn() {
    let (mut state, _) = paid_spell(PlayerId::P0, "Time Walk", 1, 1);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    state.step = Step::Cleanup;
    let ((below, continued), (crossed, stopped)) =
        around_receipt(&state, extra_turn_v1::begin_next_turn, |event| {
            matches!(event, CommittedEvent::ExtraTurnBeganV1 { .. })
        });
    assert!(continued.unwrap());
    assert_eq!(below.turn_key_v1(), state.turn_key_v1() + 1);
    assert!(matches!(
        stopped,
        Err(crate::step_bound_v1::StopV1::Crossed(_))
    ));
    assert_eq!(crossed.extra_turn_v1, state.extra_turn_v1);
    assert_eq!(crossed.turn, state.turn);
    assert_eq!(crossed.active_player, state.active_player);
}
