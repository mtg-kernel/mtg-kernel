//! Identical FlatV9 observations and menus can give different forward inputs.
//! Check the linked and by-name graphs in both orders, then revisit each
//! through a saved game while keeping the same scorer and prediction cache.

use super::*;
use crate::fast_sampler::{WideCategoricalScratchV1, WIDE_CATEGORICAL_SAMPLER_VERSION_V1};
use crate::flat_policy_v6::{FLAT_V9_OBJECT_EXTRA_DIM_V1, FLAT_V9_STATE_EXTRA_DIM_V1};
use crate::inference_cache_v1::InferenceCacheV1;
use crate::native_policy_value_net_v1::HIDDEN_DIM_V1;
use crate::sideboard_play_policy_v1::{FreshLineageGenerationV1, FrozenPlayPolicyV1};
use crate::state::SplitMix64;
use crate::training_math_v1::TrainingMathV1;

struct Policies {
    plain: FrozenPlayPolicyV1,
    cached: FrozenPlayPolicyV1,
}

impl Policies {
    fn new() -> Self {
        let object: Vec<_> = (0..HIDDEN_DIM_V1 * FLAT_V9_OBJECT_EXTRA_DIM_V1)
            .map(|i| 0.05 * ((i % 7) as f32 - 3.0))
            .collect();
        let state: Vec<_> = (0..HIDDEN_DIM_V1 * FLAT_V9_STATE_EXTRA_DIM_V1)
            .map(|i| 0.05 * ((i % 5) as f32 - 2.0))
            .collect();
        let mut plain = FrozenPlayPolicyV1::training_fixture_v4()
            .into_flat_v8_v1()
            .unwrap()
            .into_flat_v9_v1(&object, &state)
            .unwrap();
        plain.set_training_math_v1(TrainingMathV1::PortableV1);
        assert_eq!(
            plain.feature_identity_v1().feature_contract_digest,
            crate::native_flat_tensorizer_v9::FEATURE_CONTRACT_DIGEST_V9
        );
        assert_eq!(
            plain.runtime_sampler_identity_v1(),
            WIDE_CATEGORICAL_SAMPLER_VERSION_V1
        );
        assert_eq!(plain.collection_sampler_identity_v1(), None);
        let mut cached = plain.duplicate_loaded_v1().unwrap();
        cached
            .attach_inference_cache_v1(&InferenceCacheV1::shared(1 << 20))
            .unwrap();
        Self { plain, cached }
    }

    // One policy call supplies all three results, even on the forced pass.
    // Replay the owned input separately, without predictions or cached rows.
    fn select(
        &self,
        policy: &mut FrozenPlayPolicyV1,
        game: &FastActorSessionV1,
        direct: &Reading,
        draw: u64,
    ) -> (u32, Vec<u32>, u32) {
        let (index, scores, stored) = policy.select_with_training_tensor_v4(game).unwrap();
        let pairs = policy.last_scored_pairing_v8().unwrap().to_vec();
        assert_eq!(pairs, direct.pairs);
        let (got, want) = (&stored.common, &direct.input);
        assert_eq!(got, want); // Includes all ordered integer fields.
        for (a, b) in [
            (&got.state, &want.state),
            (&got.object_features, &want.object_features),
            (&got.edge_features, &want.edge_features),
            (&got.action_features, &want.action_features),
            (&got.action_ref_features, &want.action_ref_features),
        ] {
            assert_eq!(bits(a), bits(b));
        }
        let replay = self
            .plain
            .score_replay_tensor_ref_v1(FreshLineageGenerationV1::V4, got, &pairs, None)
            .unwrap();
        let logits = bits(&scores.logits);
        assert_eq!(logits.len(), decision_v1(game).legal_action_count as usize);
        assert_eq!(bits(&replay.logits), logits);
        assert_eq!(replay.value.to_bits(), scores.value.to_bits());
        let expected = WideCategoricalScratchV1::default()
            .sample(&replay.logits, draw)
            .unwrap();
        assert_eq!(index as usize, expected);
        (index, logits, scores.value.to_bits())
    }

    fn check_order(&self, visits: [(&FastActorSessionV1, &Reading); 4], distinct: u64) {
        let cache = self.cached.inference_cache_v1().unwrap();
        cache.lock().unwrap().reset();
        let mut warm = self.cached.fork_for_collection_v3().unwrap();
        let mut scratch = self.plain.duplicate_loaded_v1().unwrap();
        assert!(scratch.inference_cache_v1().is_none());
        let seeds = [0x1342_0001, 0x1342_0002];
        warm.reset_sampling_v1(seeds);
        scratch.reset_sampling_v1(seeds);
        let mut streams = seeds.map(SplitMix64::seed);
        let mut predictions = Vec::new();

        for (i, (game, direct)) in visits.into_iter().enumerate() {
            // Only the cold policy resets between calls. SplitMix64 seeds
            // are its serialized positions before the next physical draw.
            let mut cold = self.plain.duplicate_loaded_v1().unwrap();
            cold.reset_sampling_v1(streams.map(|rng| {
                serde_json::to_value(rng).unwrap()["state"]
                    .as_u64()
                    .unwrap()
            }));
            let before = serde_json::to_vec(&streams).unwrap();
            let draw = streams[decision_v1(game).acting_player as usize].next_u64();
            let after = serde_json::to_vec(&streams).unwrap();
            let visit = |policy: &mut FrozenPlayPolicyV1| {
                assert_eq!(policy.sampling_stream_snapshot_for_test_v1(), before);
                let result = self.select(policy, game, direct, draw);
                assert_eq!(policy.sampling_stream_snapshot_for_test_v1(), after);
                result
            };
            let expected = visit(&mut cold);
            // Hits bypass row work. Exercise reusable scratch independently
            // with whatever row caching the process enables.
            assert_eq!(visit(&mut scratch), expected, "uncached visit {i}");
            assert_eq!(visit(&mut warm), expected, "cached visit {i}");
            predictions.push((expected.1, expected.2));

            let calls = i as u64 + 1;
            let misses = calls.min(distinct);
            let guard = cache.lock().unwrap();
            let s = guard.stats();
            assert_eq!(
                (s.requests, s.misses, s.hits, s.forwards, s.inserts),
                (calls, misses, calls - misses, misses, misses),
                "prediction accounting at visit {i}"
            );
        }
        // A swapped hit must be observable even on the forced pass.
        // Compare score bits, excluding the sampled action.
        assert_eq!(predictions[0] == predictions[1], distinct == 1);
        assert_eq!(predictions[2], predictions[1]);
        assert_eq!(predictions[3], predictions[0]);
    }

    fn check_pair(
        &self,
        games: [&FastActorSessionV1; 2],
        nodes: [usize; 2],
        check: impl Fn(usize, &Reading, &serde_json::Value),
    ) {
        let [old, named] = games;
        let d = decision_v1(old);
        assert_eq!(decision_v1(named), d);
        assert_eq!(
            old.current_origin_and_candidates_v9().unwrap(),
            named.current_origin_and_candidates_v9().unwrap()
        );
        // The inputs differ only by the key that names the rule by name.
        let wires = games.map(python_input_v1);
        assert_eq!(
            without_hand_rule_v1(&wires[0].0, false),
            without_hand_rule_v1(&wires[1].0, true)
        );
        assert_eq!(wires[0].1, wires[1].1);
        assert_eq!(wires[0].1.len(), d.legal_action_count as usize);
        let menu = serde_json::Value::Array(wires[0].1.clone());
        let reads = [0usize, 1].map(|i| {
            let read = Scorer::default().read(games[i]);
            assert_eq!(read.input.object_node_ids.len(), nodes[i]);
            check(i, &read, &menu);
            read
        });
        let distinct = if nodes[0] == nodes[1] {
            assert_same(&reads[0], &reads[1]);
            1
        } else {
            assert_ne!(reads[0].input, reads[1].input);
            2
        };

        let loaded = [0usize, 1].map(|i| {
            let game = games[i];
            let bytes = serde_json::to_vec(game.game_state()).unwrap();
            let saved: GameState = serde_json::from_slice(&bytes).unwrap();
            for state in [game.game_state(), &saved] {
                assert_eq!(state.hand_knowledge_by_name_v2, i == 1);
                assert!(!state.hand_departures_by_name_v1);
            }
            let rebuilt = rebuilt_at_v1(game, saved, &[], &[]).unwrap();
            assert_eq!(rebuilt.game_state().hand_knowledge_by_name_v2, i == 1);
            assert!(!rebuilt.game_state().hand_departures_by_name_v1);
            let mut expected = d;
            expected.environment_revision = decision_v1(&rebuilt).environment_revision;
            assert_eq!(decision_v1(&rebuilt), expected);
            assert_eq!(
                rebuilt.current_origin_and_candidates_v9(),
                game.current_origin_and_candidates_v9()
            );
            assert_eq!(python_input_v1(&rebuilt), wires[i]);
            assert_same(&reads[i], &Scorer::default().read(&rebuilt));
            rebuilt
        });
        for [a, b] in [[0usize, 1], [1, 0]] {
            self.check_order(
                [
                    (games[a], &reads[a]),
                    (games[b], &reads[b]),
                    (&loaded[b], &reads[b]),
                    (&loaded[a], &reads[a]),
                ],
                distinct,
            );
        }
    }
}

#[test]
fn flat_v9_hand_modes_share_predictions_only_for_equal_inputs() {
    let policies = Policies::new();
    for seat in SEATS {
        let twins = [false, true].map(|mode| miracle_in_mode(seat, World::First, mode));
        let games = twins.each_ref().map(|twin| &twin.game);
        policies.check_pair(games, [3, 4], |i, read, _| {
            if i == 0 {
                let raw = object_node_to_raw_v9(read.rows.view(&read.decision.v4)).unwrap();
                assert_eq!(raw, [0, 1, 2]);
                assert_eq!(read.input.edge_source_indices, [1, 2, 1]);
                assert_eq!(read.input.edge_target_indices, [1, 2, 1]);
                twins[i].check_actions(Window::Response, read, &raw);
            } else {
                twins[i].check_source(games[i]);
                twins[i].check_nodes(Window::Response, read);
            }
        });

        let board = Nightmare::new(seat);
        let mut paid = [false, true].map(|mode| board.pay(mode));
        for actor in [seat, seat.opponent()] {
            let responding = actor != seat;
            if responding {
                for game in &mut paid {
                    answer(game, 1); // Owner passes with both costs paid.
                }
            }
            let nodes = if responding { [5, 6] } else { [5, 5] };
            policies.check_pair(paid.each_ref(), nodes, |i, read, menu| {
                let game = &paid[i];
                assert_eq!(player_of_v1(decision_v1(game).acting_player), actor);
                board.check_payment(game.game_state(), actor, i == 1);
                check_graph(read, responding, i == 1);
                board.check_menu(game, actor, menu, read);
            });
        }
    }
}
