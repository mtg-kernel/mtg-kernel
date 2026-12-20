//! One staged order per starter. A source can repeat even within one incarnation.

use super::*;
use crate::engine::Action;
use crate::event::{propose_and_commit, propose_and_commit_batch, ProposedEvent};
use crate::flat_policy_v2::{
    FlatObjectGroupV2, FlatObjectSourceKindV2, FlatScorerActionCoreV2, FlatScorerActionRefV2,
    FlatScoringDecisionViewV2, FlatScoringOwnedBuffersV2, FlatZoneV2,
};
use crate::flat_policy_v4::{FlatDecisionEncoderV4, FlatScoringDecisionViewV4};
use crate::flat_policy_v6::FlatScoringDecisionViewV9;
use crate::native_flat_tensorizer_v2::{object_node_to_raw_v9, NativeFlatDecisionTensorV2};
use crate::native_flat_tensorizer_v9::NativeFlatTensorizerV9;
use crate::policy_observation_v7::HistoricalSourceContextV7;
use crate::policy_surface_v5::PolicyActionV5;
use crate::rl::{CardStableRefV1, TerminalClassificationV1, TerminalOutcomeV1, TerminalSafeCodeV2};
use crate::rl_session::{FlatActionObjectGroupV1, FlatActionObjectV2};
use crate::state::{AbilitySourceContractV4, StackItemKind};
use crate::surface::SurfaceAction;

const COUNT: usize = 18;

// Resolve the scorer's raw object indices and the tensor's projected nodes against
// the original pending positions. Neither index is a compact menu position.
fn check_scored(
    game: &FastActorSessionV1,
    policy: &FrozenPlayPolicyV1,
    frozen: &[CardStableRefV1],
    remaining: &[usize],
) {
    let d = decision(game);
    let mut rows = FlatScoringOwnedBuffersV2 {
        objects: &mut Vec::new(),
        relations: &mut Vec::new(),
        object_subtypes: &mut Vec::new(),
        ability_uses: &mut Vec::new(),
        goads: &mut Vec::new(),
        completed_dungeons: &mut Vec::new(),
        effect_subtype_changes: &mut Vec::new(),
        context_path_elements: &mut Vec::new(),
        actions: &mut Vec::new(),
        action_refs: &mut Vec::new(),
    };
    let mut encoder = FlatDecisionEncoderV4::default();
    let encoded = game
        .encode_current_flat_scoring_decision_owned_v9(d, &mut encoder, &mut rows)
        .unwrap();
    let common = FlatScoringDecisionViewV2::new(
        &encoded.v4.globals,
        rows.objects,
        rows.relations,
        rows.object_subtypes,
        rows.ability_uses,
        rows.goads,
        rows.completed_dungeons,
        rows.effect_subtype_changes,
        rows.context_path_elements,
        rows.actions,
        rows.action_refs,
    );
    let view = FlatScoringDecisionViewV9 {
        v4: FlatScoringDecisionViewV4::new(common, &encoded.v4.extensions),
        columns: &encoded.columns,
    };
    let (actions, refs) = policy.last_scored_actions_for_test_v1();
    assert_eq!((actions, refs), (common.actions(), common.action_refs()));
    let tensor = &policy.last_scored_training_tensor_v4().unwrap().common;
    let mut expected = NativeFlatDecisionTensorV2::default();
    let mut pairs = Vec::new();
    let mut tensorizer = NativeFlatTensorizerV9::default();
    tensorizer.set_state_digest_v1(policy.input_contract_v1().is_none());
    tensorizer.set_action_digest_v1(!policy.action_digest_off_v1());
    tensorizer.fill(view, &mut expected, &mut pairs).unwrap();
    assert_eq!(tensor, &expected);
    assert_eq!(policy.last_scored_pairing_v8().unwrap(), pairs.as_slice());
    let scored_view = encoded_decision_view_v9(&expected, &pairs);
    assert_eq!(
        policy.last_observation_digest_v1().unwrap(),
        observation_digest_v1(ForwardPathV1::TransferV9, &scored_view)
    );

    let records = &encoded.v4.extensions.historical_public_sources;
    assert_eq!(records.len(), COUNT);
    // With an empty stack the historical ordinal ceiling is one.
    let mut models = [None; COUNT];
    for record in records {
        let HistoricalSourceContextV7::PendingTrigger { position } = record.context else {
            panic!("unexpected historical source");
        };
        let j = position as usize;
        assert!(models[j].replace(record.model_object_index).is_none());
        let object = &common.objects()[record.model_object_index as usize];
        assert_eq!(object.group, FlatObjectGroupV2::PendingContext);
        assert_eq!(object.source_kind, FlatObjectSourceKindV2::Pending);
        assert_eq!(object.visible_ordinal, 1 + position);
        assert_eq!(object.card_token, u32::from(frozen[j].card_db_id) + 1);
        assert_eq!(object.zone, Some(FlatZoneV2::Battlefield));
    }

    let width = remaining.len();
    let k = COUNT - width;
    let objects = game.v4_action_slice_objects_v9(d).unwrap();
    assert_eq!(
        (actions.len(), refs.len(), objects.len()),
        (width, width, width)
    );
    assert_eq!(tensor.action_features.len(), width * 196);
    assert_eq!(tensor.action_ref_features.len(), width * 25);
    assert_eq!(tensor.action_ref_card_ids.len(), width);
    assert_eq!(tensor.action_ref_action_indices.len(), width);
    for (i, &j) in remaining.iter().enumerate() {
        let token = u32::from(frozen[j].card_db_id) + 1;
        assert_eq!(
            objects[i],
            FlatActionObjectV2 {
                card_token: token,
                group: FlatActionObjectGroupV1::HistoricalPublicSource,
                actor_visible_ordinal: (1 + j) as u16,
                owner_relative: 0,
                controller_relative: 0,
                zone: FlatZoneV2::Battlefield as u8,
                zone_change_count: frozen[j].zone_change_count,
            }
        );
        assert_eq!(
            actions[i],
            FlatScorerActionCoreV2 {
                kind: FlatScorerActionKindV2::OrderTriggers,
                option_index: j as u16,
                option_count: COUNT as u16,
                selected_count: k as u16,
                remaining: width as u8,
                ref_start: i as u32,
                ref_len: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            refs[i],
            FlatScorerActionRefV2 {
                action_index: i as u32,
                projection_role_id: role(FlatActionRefRoleV1::PendingSources),
                order_index: j as u16,
                associated_order: k as u16,
                card_token: token,
                model_object_index: models[j].unwrap(),
            }
        );
        assert_eq!(tensor.action_ref_action_indices[i], i as i64);
        assert_eq!(tensor.action_ref_card_ids[i], i64::from(token));
        let mut features = [0.0; 25];
        // PendingSources, self owner, self controller, Battlefield.
        for column in [9, 10, 13, 18] {
            features[column] = 1.0;
        }
        features[23] = j as f32 / 32.0;
        features[24] = k as f32 / 32.0;
        assert_eq!(&tensor.action_ref_features[i * 25..(i + 1) * 25], &features);
    }

    let node_to_raw = object_node_to_raw_v9(view.v4).unwrap();
    let ordered = |nodes: &[i64]| {
        nodes.len() == width
            && nodes.iter().zip(refs).all(|(&node, r)| {
                node_to_raw.get(node as usize).copied() == Some(r.model_object_index as usize)
            })
    };
    assert!(ordered(&tensor.action_ref_node_indices));
    if k == 1 {
        // Swap only two node indices that refer to the very same Guide.
        let b = (1..width)
            .find(|&i| frozen[remaining[i]] == frozen[remaining[0]])
            .unwrap();
        let mut swapped = tensor.action_ref_node_indices.clone();
        assert_ne!(swapped[0], swapped[b]);
        assert_eq!(
            tensor.object_card_ids[swapped[0] as usize],
            tensor.object_card_ids[swapped[b] as usize]
        );
        swapped.swap(0, b);
        assert!(!ordered(&swapped));
    }
}

#[test]
fn issue1342_uniform_frozen_trigger_occurrences() {
    let base = flat_v9_policy();
    let pool = fixture_pool();
    let templates = prepare(&pool, &predeal(&pool), &base).unwrap();
    assert_eq!(templates.len(), 2);
    for (index, (seed, template)) in templates.into_iter().enumerate() {
        let actor = template.game_state().starting_player;
        let expected = [(u64::MAX, PlayerId::P1), (0, PlayerId::P0)][index];
        assert_eq!((seed, actor), expected);
        let seat = PlayerSeatV1::from(actor);
        let mut state = ready_state_for(actor);
        state.enable_hand_knowledge_by_name_v2();
        crate::flat_v9_history_v1::enable_v1(&mut state);
        let guides = [0, 1].map(|_| put(&mut state, actor, "Guide of Souls", Zone::Battlefield));
        assert_ne!(guides[0], guides[1]);
        let batch = (0..9)
            .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
            .map(|id| ProposedEvent::zone_change(id, Zone::Battlefield))
            .collect();
        state.engine.event_log.clear();
        propose_and_commit_batch(&mut state, batch);
        let saved = crate::trigger::collect_and_process(&mut state);
        assert_eq!(saved.len(), COUNT);
        for guide in guides {
            assert_eq!(saved.iter().filter(|t| t.source == guide).count(), 9);
        }
        let frozen: Vec<_> = saved
            .iter()
            .map(|t| {
                let contract = AbilitySourceContractV4::capture(&state, t.source);
                assert_eq!(t.controller, actor);
                assert_eq!(t.source_contract, Some(contract));
                assert_eq!(contract.zone, Zone::Battlefield);
                card_ref(&state, t.source).unwrap()
            })
            .collect();
        state.engine.pending_triggers.extend(saved.iter().cloned());
        for guide in guides {
            propose_and_commit(&mut state, ProposedEvent::zone_change(guide, Zone::Library));
        }
        state.engine.event_log.clear();
        let mut game = template.rebuilt_with_state_v1(state, &Default::default());
        game.fixture_policy_headroom_v4(COUNT as u64);
        let before = game.game_state().clone();
        assert!(game.is_cube_v1() && before.flat_v9_history_v1.is_some());
        assert!(before.hand_knowledge_by_name_v2 && !before.hand_departures_by_name_v1);
        assert!(before.stack.is_empty());
        assert_eq!(before.engine.pending_triggers, saved);
        let mut live = frozen.clone();
        for (t, source) in saved.iter().zip(&mut live) {
            assert!(crate::trigger::pending_trigger_hidden_source_v1(&before, t));
            source.zone = Zone::Library;
            source.zone_change_count += 1;
            assert_eq!(card_ref(&before, t.source).unwrap(), *source);
        }

        let mut draws = Draws::new(&base, seed);
        let mut pair = SplitMix64::seed(seed ^ 0x5041_4952_504f_4c31);
        let mut actors = [pair.next_u64(), pair.next_u64()].map(SplitMix64::seed);
        let mut uniform = SplitMix64::seed(seed ^ 0x756e_6966_6f72_6d00);
        assert_eq!(
            draws.policy.feature_identity_v1(),
            FRESH_FEATURE_IDENTITY_V9
        );
        assert_eq!(draws.actors, actors);
        assert_eq!(draws.uniform, uniform);
        let mut confirmed = Vec::new();
        let mut prefix = Vec::new();
        for k in 0..COUNT {
            let d = decision(&game);
            let remaining: Vec<_> = (0..COUNT).filter(|j| !prefix.contains(j)).collect();
            let width = COUNT - k;
            assert_eq!(game.game_state(), &before);
            assert_eq!(d.acting_player, seat);
            assert_eq!((d.step, d.physical_decision_id), (k as u64, 0));
            assert_eq!((d.substep_index, d.substep_count), (k as u32, COUNT as u32));
            assert_eq!(d.legal_action_count as usize, width);
            let menu = game.actor_visible_semantics_v9().unwrap();
            let (_, offers) = game.current_origin_and_candidates_v9().unwrap();
            assert_eq!(
                (menu.len(), offers.len(), remaining.len()),
                (width, width, width)
            );
            for (i, &j) in remaining.iter().enumerate() {
                let row = |source| Row::ChooseTriggerOrderNext {
                    actor: seat,
                    source,
                    trigger_index: j,
                    ordered_prefix: prefix.clone(),
                    pending_count: COUNT,
                };
                assert_eq!(offers[i].semantic, row(live[j].clone()));
                assert_eq!(menu[i], row(frozen[j].clone()));
                let mut order = prefix.clone();
                order.push(j);
                assert_eq!(
                    offers[i].policy_action,
                    PolicyActionV5::Surface(SurfaceAction::Action(Action::OrderTriggers(order)))
                );
                assert_eq!(
                    game.current_action_source_card_v1(i as u32),
                    Some(live[j].card_db_id)
                );
            }

            let (sampled, scores) = draws
                .policy
                .select_training_offset_typed_v4(&game, None)
                .unwrap_or_else(|err| panic!("{err:?} at {d:?}, prefix {prefix:?}"));
            assert_eq!(scores.logits.len(), width);
            check_scored(&game, &draws.policy, &frozen, &remaining);
            let policy_word = draws.actors[actor.index()].next_u64();
            assert_eq!(policy_word, actors[actor.index()].next_u64());
            assert_eq!(draws.actors, actors);
            assert_eq!(
                draws.policy.sampling_stream_snapshot_for_test_v1(),
                serde_json::to_vec(&actors).unwrap()
            );
            let reference = WideCategoricalScratchV1::default()
                .sample(&scores.logits, policy_word)
                .unwrap();
            assert_eq!(sampled as usize, reference);
            let word = draws.uniform.next_u64();
            assert_eq!(word, uniform.next_u64());
            assert_ne!(word, policy_word);
            assert_eq!(draws.uniform, uniform);
            let ordinal = (word % width as u64) as u32;
            let j = remaining[ordinal as usize];
            let choice = Choice {
                prompt: d,
                menu,
                sampled,
                word,
                ordinal,
                source: game.current_action_source_card_v1(ordinal),
            };
            assert_eq!(
                choice.source,
                action_source_card_db_id_v1(choice.selected())
            );
            if width == 1 {
                // The forced final selection has consumed both words but has not committed.
                assert_eq!((sampled, ordinal), (0, 0));
                let mut stale = game.clone();
                let mut prior = confirmed.clone();
                let error = choice
                    .apply(&mut stale, d.step - 1, &mut prior)
                    .unwrap_err();
                assert_eq!(error.code, RlSessionErrorCode::ExpectedStepMismatch);
                assert_eq!(prior, confirmed);
                assert_eq!(decision(&stale), d);
                assert_eq!(stale.actor_visible_semantics_v9().unwrap(), choice.menu);
                assert_eq!(stale.current_origin_and_candidates_v9().unwrap().1, offers);
                assert_eq!(stale.game_state(), &before);
                assert_eq!(stale.policy_step_count(), d.step);
                assert_eq!(stale.physical_decision_count(), 0);
            }
            choice.apply(&mut game, d.step, &mut confirmed).unwrap();
            prefix.push(j);
            assert_eq!(confirmed.len(), k + 1);
        }

        assert!(confirmed.iter().any(|c| c.sampled != c.ordinal));
        assert!(confirmed
            .iter()
            .zip(&prefix)
            .any(|(c, &j)| c.ordinal as usize != j));
        let FastActorResponseV1::Terminal(t) = game.current_response() else {
            panic!("expected a policy cap after the complete order");
        };
        assert_eq!(t.episode_id, confirmed[0].prompt.episode_id);
        assert_eq!(&t.deck_ids, template.deck_ids_v1());
        assert_eq!(
            t.deck_hashes,
            template.native_full_trajectory_deck_hashes_v1()
        );
        assert_eq!(
            t.terminal_classification,
            TerminalClassificationV1::Truncated
        );
        assert_eq!(t.terminal_outcome, TerminalOutcomeV1::Truncated);
        assert_eq!(t.terminal_code, TerminalSafeCodeV2::DecisionCap);
        assert_eq!(t.terminal_reason, "policy_step_cap_reached:18");
        assert_eq!((t.winner, t.terminal_reward), (None, [0, 0]));
        assert_eq!((t.policy_step_count, t.physical_decision_count), (18, 1));
        let state = game.game_state();
        assert!(state.engine.pending_triggers.is_empty());
        assert_eq!(state.stack.len(), COUNT);
        for (item, &j) in state.stack.iter().zip(&prefix) {
            let pending = &saved[j];
            assert_eq!(item.kind, StackItemKind::TriggeredAbility);
            assert_eq!(item.source, pending.source);
            assert_eq!(item.controller, pending.controller);
            assert_eq!(item.v4.ability_source_contract, pending.source_contract);
            assert_eq!(item.inline_effect.as_ref(), Some(&pending.effect));
        }
    }
}
