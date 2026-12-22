//! Brain Freeze after two Lotus Petals. The starting zones, mana and two
//! legacy save boundaries are synthetic. All casts, copies, choices and
//! priority passes use the Cube engine-windows session.

use super::*;
use crate::event::CommittedEvent;
use crate::event_history_v1::EventKindV1::{
    self, StormCopiesCreatedV1 as Batch, StormCopyTargetsFinalizedV1 as Finalized,
    StormTriggerPlacedV1 as Placed,
};
use crate::state::Target;

const STORM: [EventKindV1; 3] = [Placed, Batch, Finalized];

#[track_caller]
fn answer(game: &mut FastActorSessionV1, pick: impl Fn(&ActionSemanticV1) -> bool) {
    let d = decision_v1(game);
    let menu = game.actor_visible_semantics_v9().unwrap();
    let index = menu
        .iter()
        .position(pick)
        .unwrap_or_else(|| panic!("missing answer at {d:?} in {menu:?}"));
    game.step(d.episode_id, d.step, index.try_into().unwrap())
        .unwrap();
}

fn waiting(active: PlayerId) -> FastActorSessionV1 {
    let mut state = ready_v1(active);
    let petals = [(); 2].map(|()| put(&mut state, active, "Lotus Petal", Zone::Hand));
    let freeze = put(&mut state, active, "Brain Freeze", Zone::Hand);
    add_mana_v1(&mut state, active, &[(ManaColor::U, 1), (ManaColor::C, 1)]);
    // Give the other seat an alternative to passing in both priority rounds.
    put(&mut state, active.opponent(), "Lightning Bolt", Zone::Hand);
    add_mana_v1(&mut state, active.opponent(), &[(ManaColor::R, 1)]);
    let mut game = FastActorSessionV1::from_cube_v1_engine_windows_fixture_state(state);
    for petal in petals {
        answer(&mut game, cast_v1(petal));
        answer(&mut game, is_pass_v1);
        answer(&mut game, is_pass_v1);
        assert!(game.game_state().stack.is_empty());
    }
    answer(&mut game, cast_v1(freeze));
    answer(&mut game, player_target_v1(active.opponent()));
    game
}

fn restore(template: &FastActorSessionV1, state: &GameState) -> FastActorSessionV1 {
    let saved = serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap();
    engine::validate_storm_cast_receipts_v1(&saved).unwrap();
    engine::check_restored_world_v1(&saved).unwrap();
    imported_session_v1(template, saved, &[])
}

fn storm_records(state: &GameState) -> impl Iterator<Item = &CommittedEvent> {
    state
        .engine
        .event_history
        .iter()
        .filter(|event| STORM.contains(&event.kind_v1()))
}

fn storm_kinds(state: &GameState) -> Vec<EventKindV1> {
    storm_records(state).map(CommittedEvent::kind_v1).collect()
}

// As in storm_legacy_batches_continue_as_their_build_left_them, model a
// save from before Storm bookkeeping. Fork only before the first answer.
fn legacy(game: &FastActorSessionV1, missing: EventKindV1) -> FastActorSessionV1 {
    assert!(matches!(missing, Placed | Batch));
    let mut state = game.game_state().clone();
    assert_eq!(storm_kinds(&state), [missing]);
    let history = &mut state.engine.event_history;
    let before = history.len();
    history.retain(|event| event.kind_v1() != missing);
    assert_eq!(before, history.len() + 1);
    restore(game, &state)
}

#[track_caller]
fn same_inputs(a: &NativeFlatDecisionTensorV2, b: &NativeFlatDecisionTensorV2) {
    let bits = |values: &[f32]| values.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    assert_eq!(bits(&a.state), bits(&b.state));
    assert_eq!(bits(&a.object_features), bits(&b.object_features));
    assert_eq!(bits(&a.edge_features), bits(&b.edge_features));
    assert_eq!(bits(&a.action_features), bits(&b.action_features));
    assert_eq!(bits(&a.action_ref_features), bits(&b.action_ref_features));
    assert_eq!(a.object_card_ids, b.object_card_ids);
    assert_eq!(a.object_groups, b.object_groups);
    assert_eq!(a.object_node_ids, b.object_node_ids);
    assert_eq!(a.edge_source_indices, b.edge_source_indices);
    assert_eq!(a.edge_target_indices, b.edge_target_indices);
    assert_eq!(a.action_ref_card_ids, b.action_ref_card_ids);
    assert_eq!(a.action_ref_action_indices, b.action_ref_action_indices);
    assert_eq!(a.action_ref_node_indices, b.action_ref_node_indices);
}

// Match one decision across histories, including a fresh import of each.
// The continuation identifies the current copy even on identical menus.
#[track_caller]
fn check_window(seat: PlayerId, cases: &[(&FastActorSessionV1, &[EventKindV1])]) {
    let (live, records) = cases[0];
    let state = live.game_state();
    let history = &state.engine.event_history;
    let count = |kind| {
        history
            .iter()
            .filter(|event| event.kind_v1() == kind)
            .count()
    };
    let copies = if records.contains(&Batch) { 2 } else { 0 };
    assert_eq!(count(EventKindV1::SpellCast), 3);
    assert_eq!(count(EventKindV1::SpellCopyCreatedV1), copies);
    assert_eq!(
        state.stack.iter().filter(|item| item.is_copy).count(),
        copies
    );
    let menu = live.actor_visible_semantics_v9().unwrap();
    if count(Finalized) < copies {
        assert!(state.engine.pending_effect.is_some());
        assert!(menu.iter().any(is_finish_v1));
    } else {
        assert!(state.engine.pending_effect.is_none());
        assert!(menu.iter().any(is_pass_v1));
    }
    let observation = live.flat_v9_observation_json_v1(decision_v1(live)).unwrap();
    let (input, pairs) = encode_v1(live).unwrap();
    assert!(pairs.is_empty());
    let digest = tensor_digest_v1(&input, &pairs);
    for &(game, expected) in cases {
        let restored = restore(game, game.game_state());
        for current in [game, &restored] {
            let actual = current.game_state();
            assert_eq!(storm_kinds(actual), expected);
            // Preserve every ordinary receipt and the exact surviving records.
            let retained = history.iter().filter(|event| {
                let kind = event.kind_v1();
                !STORM.contains(&kind) || expected.contains(&kind)
            });
            assert!(retained.eq(actual.engine.event_history.iter()));
            assert_eq!(actual.stack, state.stack);
            assert_eq!(actual.engine.pending_effect, state.engine.pending_effect);
            let d = decision_v1(current);
            assert_eq!(d.acting_player, PlayerSeatV1::from(seat));
            assert_eq!(
                current.current_origin_and_candidates_v9(),
                live.current_origin_and_candidates_v9()
            );
            assert_eq!(current.actor_visible_semantics_v9().unwrap(), menu);
            assert_eq!(current.flat_v9_observation_json_v1(d).unwrap(), observation);
            let (tensor, pairing) = encode_v1(current).unwrap();
            same_inputs(&input, &tensor);
            assert_eq!(pairing, pairs);
            assert_eq!(tensor_digest_v1(&tensor, &pairing), digest);
        }
    }
}

// At the second prompt, changing the first copy's public target must reach
// the scorer even though both answers wrote the same finalization.
fn check_retarget(active: PlayerId, kept: &FastActorSessionV1, changed: &FastActorSessionV1) {
    assert!(storm_records(kept.game_state()).eq(storm_records(changed.game_state())));
    for (game, target) in [(kept, active.opponent()), (changed, active)] {
        let state = game.game_state();
        assert_eq!(storm_kinds(state), [Placed, Batch, Finalized]);
        assert!(state.stack[1].is_copy);
        assert_eq!(state.stack[1].targets, [Target::Player(target)]);
        let observation = game.flat_v9_observation_json_v1(decision_v1(game)).unwrap();
        let public_target = TargetRefV1::Player {
            player: PlayerSeatV1::from(target),
        };
        assert_eq!(
            observation["projection"]["stack"][1]["targets"],
            serde_json::to_value([public_target]).unwrap()
        );
    }
    assert_eq!(
        kept.game_state().engine.pending_effect,
        changed.game_state().engine.pending_effect
    );
    assert_eq!(
        kept.current_origin_and_candidates_v9(),
        changed.current_origin_and_candidates_v9()
    );
    let (a, pairs_a) = encode_v1(kept).unwrap();
    let (b, pairs_b) = encode_v1(changed).unwrap();
    assert_eq!(pairs_a, pairs_b);
    assert_ne!(a, b);
    assert_ne!(
        tensor_digest_v1(&a, &pairs_a),
        tensor_digest_v1(&b, &pairs_b)
    );
}

#[test]
fn flat_v9_storm_history_preserves_matched_brain_freeze_inputs() {
    for active in SEATS {
        let mut live = waiting(active);
        assert_eq!(live.game_state().active_player, active);
        let mut legacy_trigger = legacy(&live, Placed);
        for seat in [active, active.opponent()] {
            check_window(seat, &[(&live, &[Placed]), (&legacy_trigger, &[])]);
            answer(&mut live, is_pass_v1);
            answer(&mut legacy_trigger, is_pass_v1);
        }

        // A legacy trigger makes a recorded batch. A legacy batch will
        // continue without writing any finalizations.
        let mut legacy_batch = legacy(&legacy_trigger, Batch);
        let mut retargeted = live.clone();
        answer(&mut retargeted, |row| {
            matches!(row, ActionSemanticV1::ChooseEffectTarget {
                target: TargetRefV1::Player { player }, ..
            } if *player == PlayerSeatV1::from(active))
        });
        let records = [Placed, Batch, Finalized, Finalized];
        for finalized in 0..2 {
            let prefix = &records[..2 + finalized];
            check_window(
                active,
                &[
                    (&live, prefix),
                    (&legacy_trigger, &prefix[1..]),
                    (&legacy_batch, &[]),
                ],
            );
            if finalized == 1 {
                check_retarget(active, &live, &retargeted);
            }
            for game in [&mut live, &mut legacy_trigger, &mut legacy_batch] {
                answer(game, |row| {
                    matches!(row, ActionSemanticV1::FinishEffectSelection { .. })
                });
            }
        }

        // Both copies are still on the stack at each seat's next priority.
        for seat in [active, active.opponent()] {
            check_window(
                seat,
                &[
                    (&live, &records),
                    (&legacy_trigger, &records[1..]),
                    (&legacy_batch, &[]),
                ],
            );
            if seat == active {
                for game in [&mut live, &mut legacy_trigger, &mut legacy_batch] {
                    answer(game, is_pass_v1);
                }
            }
        }
    }
}
