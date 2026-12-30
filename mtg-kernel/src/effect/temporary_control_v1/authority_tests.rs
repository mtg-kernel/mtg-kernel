//! Honest registered-recipient opcode fixtures, not printed card admission.
use super::*;
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::policy_observation_v6::tests::{put, ready_state, ready_state_for};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;

fn installed(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let mut state = ready_state_for(actor);
    for owner in [actor, actor.opponent()] {
        put(&mut state, owner, "Forest", Zone::Library);
    }
    let source = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    let recipient = put(
        &mut state,
        actor.opponent(),
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let mut ctx = ExecCtx::no_targets(source, actor);
    ctx.targets.push(Target::Object(recipient));
    ctx.target_contracts.push(StackTargetContractV4::capture(
        &state,
        Target::Object(recipient),
    ));
    gain_control(&ctx, 0, &mut state).unwrap();
    authority::validate(&state).unwrap();
    (state, source, recipient)
}
fn restore(state: &GameState) -> GameState {
    let bytes = serde_json::to_vec(state).unwrap();
    let restored: GameState = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(bytes, serde_json::to_vec(&restored).unwrap());
    assert_eq!(state.state_hash(), restored.state_hash());
    restored
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn cleanup_control_receipt_stops_before_returning_the_next_permanent() {
    let actor = PlayerId::P0;
    let owner = actor.opponent();
    let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
        &[],
        &[],
        crate::rl::card_name,
        17,
        actor,
    );
    state.step = crate::state::Step::Main1;
    let source = put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    let targets = ["Llanowar Elves", "Llanowar Elves"]
        .map(|name| put(&mut state, owner, name, Zone::Battlefield));
    for object in targets {
        let mut ctx = ExecCtx::no_targets(source, actor);
        ctx.targets.push(Target::Object(object));
        ctx.target_contracts.push(StackTargetContractV4::capture(
            &state,
            Target::Object(object),
        ));
        gain_control(&ctx, 0, &mut state).unwrap();
    }
    state.step = crate::state::Step::Cleanup;
    let ((below, _), (crossed, halt)) = crate::step_bound_v1::receipt_tests_v1::around_receipt(
        &state,
        |state| {
            expire_at_cleanup(state);
            crate::step_bound_v1::record_overrun_v1(state)
        },
        |event| {
            matches!(event, CommittedEvent::OrderedGraveyardControlGainedV1 { permanent, controller }
            if permanent.object == targets[1] && *controller == owner)
        },
    );
    assert_eq!(below.objects.get(targets[0]).controller, owner);
    assert_eq!(crossed.objects.get(targets[1]).controller, owner);
    assert_eq!(crossed.objects.get(targets[0]).controller, actor);
    // Cleanup has no resolving spell, ability or waiting trigger.
    assert_eq!(halt, Some(ObjectId(0)));
}

fn readonly_refusal(state: GameState, source: ObjectId) {
    for mut restored in [restore(&state), restore(&restore(&state))] {
        let before = serde_json::to_vec(&restored).unwrap();
        assert!(authority::validate(&restored).is_err());
        assert!(crate::engine::step(&mut restored, crate::engine::Action::Pass).is_err());
        assert_eq!(before, serde_json::to_vec(&restored).unwrap());
        event::propose_and_commit(
            &mut restored,
            ProposedEvent::zone_change(source, Zone::Graveyard),
        );
        assert_eq!(before, serde_json::to_vec(&restored).unwrap());
    }
}
fn control_row(state: &GameState) -> UntilEndOfTurnEffect {
    state
        .engine
        .until_end_of_turn
        .iter()
        .find(|row| {
            matches!(
                row,
                UntilEndOfTurnEffect::ResolvedObjectControlEffect { .. }
            )
        })
        .unwrap()
        .clone()
}
fn cleanup(state: &mut GameState) {
    // Native advancement must publish the End-step entry used by cleanup.
    state.step = crate::state::Step::Main2;
    state.engine.priority_passes = [false; 2];
    for _ in 0..12 {
        let decision = crate::engine::advance_until_decision(state);
        assert!(
            !matches!(decision, crate::engine::Decision::Halted { .. }),
            "{decision:?}"
        );
        if !state.engine.until_end_of_turn.iter().any(|row| {
            matches!(
                row,
                UntilEndOfTurnEffect::ResolvedObjectControlEffect { .. }
            )
        }) {
            authority::validate(state).unwrap();
            return;
        }
        match decision {
            crate::engine::Decision::CastSpellOrPass { .. } => {
                crate::engine::issue_and_step_for_test(state, crate::engine::Action::Pass).unwrap();
            }
            other => panic!("unexpected cleanup {other:?}"),
        }
    }
    panic!("cleanup did not expire control");
}

#[test]
fn committed_installation_binds_complete_row_and_refuses_erasure_rewrite_duplicates_both_seats() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (state, source, _) = installed(actor);
        for alteration in 0..6 {
            let mut forged = restore(&state);
            let row = control_row(&forged);
            let index = forged
                .engine
                .until_end_of_turn
                .iter()
                .position(|effect| effect == &row)
                .unwrap();
            match alteration {
                0 => {
                    forged.engine.until_end_of_turn.remove(index);
                }
                1 => forged.engine.until_end_of_turn.push(row),
                2 => {
                    let UntilEndOfTurnEffect::ResolvedObjectControlEffect { controller, .. } =
                        &mut forged.engine.until_end_of_turn[index]
                    else {
                        unreachable!()
                    };
                    *controller = actor.opponent();
                }
                3 => {
                    let UntilEndOfTurnEffect::ResolvedObjectControlEffect {
                        object_zone_change_count,
                        ..
                    } = &mut forged.engine.until_end_of_turn[index]
                    else {
                        unreachable!()
                    };
                    *object_zone_change_count += 1;
                }
                4 => forged.engine.event_history.retain(|event| {
                    !matches!(event, CommittedEvent::TemporaryControlInstalledV1 { .. })
                }),
                5 => {
                    let event = forged
                        .engine
                        .event_history
                        .iter()
                        .find(|event| {
                            matches!(event, CommittedEvent::TemporaryControlInstalledV1 { .. })
                        })
                        .unwrap()
                        .clone();
                    forged.engine.event_log.push(event);
                }
                _ => unreachable!(),
            }
            readonly_refusal(forged, source);
        }
    }
}

#[test]
fn actual_cleanup_authority_rejects_expiry_erasure_rewrite_duplicates_and_resurrection_both_seats()
{
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, recipient) = installed(actor);
        let saved_row = control_row(&state);
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(source, Zone::Graveyard),
        );
        state.engine.event_log.clear();
        cleanup(&mut state);
        assert_eq!(state.objects.get(recipient).controller, actor.opponent());
        authority::validate(&restore(&state)).unwrap();
        for alteration in 0..5 {
            let mut forged = restore(&state);
            let index = forged
                .engine
                .event_history
                .iter()
                .position(|event| matches!(event, CommittedEvent::TemporaryControlExpiredV1 { .. }))
                .unwrap();
            match alteration {
                0 => {
                    forged.engine.event_history.remove(index);
                }
                1 => forged
                    .engine
                    .event_history
                    .push(forged.engine.event_history[index].clone())
                    .defer_crossing_v1(),
                2 => {
                    let CommittedEvent::TemporaryControlExpiredV1 {
                        cleanup_history_index,
                        ..
                    } = &mut forged.engine.event_history[index]
                    else {
                        unreachable!()
                    };
                    *cleanup_history_index = 0;
                }
                3 => forged.engine.until_end_of_turn.push(saved_row.clone()),
                4 => forged.engine.event_history.retain(|event| {
                    !matches!(event, CommittedEvent::TemporaryControlCleanupV1 { .. })
                }),
                _ => unreachable!(),
            }
            readonly_refusal(forged, source);
        }
    }
}

// Genuine initial Cleanup discards produce the Madness priority window. A
// later physical control installation is then distinct from the expired first
// grant; neither the active player nor any journal anchor is rewritten.
pub(super) fn later_cleanup_priority(actor: PlayerId) -> (GameState, ObjectId, ObjectId) {
    let (mut state, source, recipient) = installed(actor);
    for player in [actor, actor.opponent()] {
        put(&mut state, player, "Forest", Zone::Library);
    }
    let forest = put(&mut state, actor, "Forest", Zone::Hand);
    for _ in 0..6 {
        put(&mut state, actor, "Forest", Zone::Hand);
    }
    let temper = put(&mut state, actor, "Fiery Temper", Zone::Hand);
    assert_eq!(state.players[actor.index()].hand.len(), 9);
    state.step = crate::state::Step::Main2;
    state.engine.priority_passes = [false; 2];
    for _ in 0..32 {
        let decision = crate::engine::advance_until_decision(&mut state);
        match decision {
            crate::engine::Decision::Discard {
                player,
                count,
                choices,
            } => {
                assert_eq!(player, actor);
                assert_eq!(count, 2);
                assert!(choices.contains(&forest) && choices.contains(&temper));
                crate::engine::issue_and_step_for_test(
                    &mut state,
                    crate::engine::Action::Discard(vec![forest, temper]),
                )
                .unwrap();
            }
            crate::engine::Decision::CastSpellOrPass { player, .. }
                if state.step == crate::state::Step::Cleanup && !state.stack.is_empty() =>
            {
                assert_eq!(player, actor);
                assert_eq!(state.active_player, actor);
                assert!(state.stack.iter().any(|item| item.madness_offer));
                assert_eq!(state.objects.get(recipient).controller, actor.opponent());
                assert_eq!(
                    state
                        .engine
                        .event_history
                        .iter()
                        .filter(|event| matches!(
                            event,
                            CommittedEvent::TemporaryControlCleanupV1 { .. }
                        ))
                        .count(),
                    1
                );
                return (state, source, recipient);
            }
            crate::engine::Decision::CastSpellOrPass { .. } => {
                crate::engine::issue_and_step_for_test(&mut state, crate::engine::Action::Pass)
                    .unwrap();
            }
            other => panic!("expected genuine Cleanup discard/priority, got {other:?}"),
        }
    }
    panic!("no real Cleanup Madness priority");
}
pub(super) fn finish_later_cleanup(state: &mut GameState, actor: PlayerId) {
    for _ in 0..32 {
        let decision = crate::engine::advance_until_decision(state);
        assert!(
            !matches!(
                decision,
                crate::engine::Decision::Halted { .. } | crate::engine::Decision::GameOver { .. }
            ),
            "{decision:?}"
        );
        if state.active_player != actor {
            assert_eq!(state.active_player, actor.opponent());
            return;
        }
        let action = match decision {
            crate::engine::Decision::CastSpellOrPass { .. } => crate::engine::Action::Pass,
            crate::engine::Decision::ChooseMadnessCast { player, .. } => {
                assert_eq!(player, actor);
                crate::engine::Action::ChooseMadnessCast(false)
            }
            other => panic!("unexpected actual later Cleanup response {other:?}"),
        };
        crate::engine::issue_and_step_for_test(state, action).unwrap();
    }
    panic!("real repeated Cleanup did not advance to the next player");
}

#[test]
fn later_same_cleanup_installation_expires_via_real_repeated_cleanup_before_player_flip() {
    for actor in [PlayerId::P0, PlayerId::P1] {
        let (mut state, source, recipient) = later_cleanup_priority(actor);
        let mut ctx = ExecCtx::no_targets(source, actor);
        ctx.targets.push(Target::Object(recipient));
        ctx.target_contracts.push(StackTargetContractV4::capture(
            &state,
            Target::Object(recipient),
        ));
        gain_control(&ctx, 0, &mut state).unwrap();
        authority::validate(&state).unwrap();
        let mut restored = restore(&state);
        finish_later_cleanup(&mut restored, actor);
        finish_later_cleanup(&mut state, actor);
        assert_eq!(
            serde_json::to_vec(&state).unwrap(),
            serde_json::to_vec(&restored).unwrap()
        );
        assert!(restored
            .engine
            .until_end_of_turn
            .iter()
            .all(|row| !matches!(
                row,
                UntilEndOfTurnEffect::ResolvedObjectControlEffect { .. }
            )));
        assert_eq!(restored.objects.get(recipient).controller, actor.opponent());
        authority::validate(&restored).unwrap();
        assert_eq!(
            restored
                .engine
                .event_history
                .iter()
                .filter(|event| matches!(event, CommittedEvent::TemporaryControlCleanupV1 { .. }))
                .count(),
            2
        );
    }
}

#[test]
fn ordinary_registered_program_emits_no_control_authority_and_retains_restore_bytes() {
    let mut state = ready_state();
    let source = put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
    execute(
        &EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 1,
        },
        &ExecCtx::no_targets(source, PlayerId::P0),
        &mut state,
    );
    assert!(state.engine.event_history.iter().all(|event| !matches!(
        event,
        CommittedEvent::TemporaryControlResolutionV1 { .. }
            | CommittedEvent::TemporaryControlInstalledV1 { .. }
            | CommittedEvent::TemporaryControlCleanupV1 { .. }
            | CommittedEvent::TemporaryControlExpiredV1 { .. }
    )));
    authority::validate(&state).unwrap();
    let _ = restore(&state);
}
