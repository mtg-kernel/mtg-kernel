use super::*;
use crate::actor_graph_v1::{feature, DirectRecordV1, ACTOR_GRAPH_PROFILE_V1};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Case {
    profile: String,
    record: DirectRecordV1,
    live_rows: Vec<usize>,
}

fn cases() -> BTreeMap<String, ActorGraphV1> {
    let data: BTreeMap<String, Case> = serde_json::from_slice(include_bytes!(
        "../../../../data/actor_graph_v1/public_cases_v1.json"
    ))
    .unwrap();
    data.into_iter()
        .map(|(name, case)| {
            assert_eq!(case.profile, ACTOR_GRAPH_PROFILE_V1);
            (
                name,
                ActorGraphV1 {
                    profile: ACTOR_GRAPH_PROFILE_V1,
                    record: case.record,
                    live_rows: case.live_rows,
                },
            )
        })
        .collect()
}

fn recipe(graphs: &BTreeMap<String, ActorGraphV1>) -> RecipeV1 {
    let mut leaves = BTreeSet::new();
    let mut labels = BTreeSet::new();
    let entity_ids = [
        0,
        feature("PLAYER"),
        feature("PERMANENT"),
        feature("CARD"),
        feature("STACK_OBJECT"),
        feature("ABILITY"),
    ];
    for g in graphs.values() {
        leaves.extend(
            g.record
                .indices
                .iter()
                .copied()
                .filter(|id| !entity_ids.contains(id)),
        );
        labels.extend(g.record.edge_label.iter().copied());
    }
    RecipeV1 {
        width: 8,
        heads: 2,
        hidden: 12,
        leaf_dropout_ppm: 0,
        leaves: leaves.into_iter().collect(),
        labels: labels.into_iter().collect(),
    }
}

// Synthetic parameters exactly shared with test_entity_native_parity_v1.py.
fn model(recipe: RecipeV1) -> TrainerV1 {
    let mut values = vec![];
    for tensor in recipe.tensors().unwrap() {
        assert_eq!(tensor.offset, values.len());
        for j in 0..tensor.len {
            let i = (tensor.offset + j + 1) as u64;
            let bits = ((i * 2_654_435_761) ^ ((i * 2_246_822_519) >> 13)) & 127;
            let mut v = (bits as f32 - 63.5) / 512.;
            if tensor.name.contains("norm") && tensor.name.ends_with(".weight") {
                v += 1.;
            }
            if tensor.name == "edge_embedding.weight" && j < recipe.width {
                v = 0.;
            }
            values.push(v);
        }
    }
    TrainerV1::new(recipe, values, 4567).unwrap()
}

fn examples(graphs: &BTreeMap<String, ActorGraphV1>) -> Vec<ExampleV1<'_>> {
    graphs
        .values()
        .enumerate()
        .map(|(i, graph)| ExampleV1 {
            graph,
            visits: &[1, 2, 3][..graph.live_rows.len()],
            value: (i as f32 - 4.) / 4.,
        })
        .collect()
}

#[derive(Deserialize)]
struct Reference {
    cases: Vec<String>,
    parameters: usize,
    tensors_sha256: String,
    logits: Vec<Vec<f32>>,
    values: Vec<f32>,
    loss: f32,
    gradient_probes: Vec<(usize, f32, f32)>,
}

fn near(actual: f32, expected: f32, name: &str) {
    assert!(
        (actual - expected).abs() <= 5e-6 + 1e-4 * expected.abs(),
        "{name}: native {actual} vs reference {expected}"
    );
}

#[test]
fn native_entity_v1_matches_reference_layout_logits_value_loss_and_gradients() {
    let reference: Reference = serde_json::from_slice(include_bytes!(
        "../../../../data/actor_graph_v1/native_reference_v1.json"
    ))
    .unwrap();
    let graphs = cases();
    let m = model(recipe(&graphs));
    assert_eq!(reference.cases, graphs.keys().cloned().collect::<Vec<_>>());
    assert_eq!(m.weights().len(), reference.parameters);
    let mut sha = Sha256::new();
    for t in &m.layout.tensors {
        sha.update(format!("{} {:?}\n", t.name, t.shape));
    }
    assert_eq!(format!("{:x}", sha.finalize()), reference.tensors_sha256);
    let outputs = m
        .scorer(0)
        .unwrap()
        .score(&graphs.values().collect::<Vec<_>>())
        .unwrap();
    assert_eq!(outputs.len(), reference.logits.len());
    assert_eq!(outputs.len(), reference.values.len());
    for (i, output) in outputs.iter().enumerate() {
        near(output.value, reference.values[i], &reference.cases[i]);
        assert_eq!(output.logits.len(), reference.logits[i].len());
        for (&a, &b) in output.logits.iter().zip(&reference.logits[i]) {
            near(a, b, &reference.cases[i]);
        }
    }
    let (report, gradient, _) = m.gradient(&examples(&graphs)).unwrap();
    near(report.loss, reference.loss, "loss");
    assert_eq!(
        report.forward,
        WorkV1 {
            local_queries: 128,
            local_tokens: 1206,
            cache_hits: 0,
            global_queries: 146,
            global_pairs_per_head: 1210
        }
    );
    assert_eq!(m.layout.tensors.len(), reference.gradient_probes.len());
    for (t, (pos, expected, norm)) in m.layout.tensors.iter().zip(reference.gradient_probes) {
        let g = &gradient[t.offset..t.offset + t.len];
        near(g[pos], expected, &t.name);
        let l2 = g.iter().map(|&v| f64::from(v).powi(2)).sum::<f64>().sqrt();
        near(l2 as f32, norm, &t.name);
    }
}

#[test]
fn native_entity_v1_reuses_visible_context_without_reusing_other_choices_or_weights() {
    let mut graphs = cases();
    let mut m = model(recipe(&graphs));
    let before = {
        let mut scorer = m.scorer(1024).unwrap();
        let all = graphs.values().collect::<Vec<_>>();
        let expected = m.scorer(0).unwrap().score(&all).unwrap();
        assert_eq!(scorer.score(&all).unwrap(), expected);
        let first = scorer.work();
        assert_eq!(
            first,
            WorkV1 {
                local_queries: 60,
                local_tokens: 630,
                cache_hits: 68,
                global_queries: 146,
                global_pairs_per_head: 1210
            }
        );
        for (g, output) in all.iter().zip(expected).rev() {
            assert_eq!(scorer.score(&[g]).unwrap(), [output]);
        }
        assert_eq!(scorer.work().cache_hits - first.cache_hits, 128);
        assert_eq!(scorer.work().local_tokens, first.local_tokens);
        assert_eq!(
            scorer.work().global_pairs_per_head,
            2 * first.global_pairs_per_head
        );
        let unknown = &graphs["priority"];
        let island = &graphs["known_Island"];
        let mountain = &graphs["known_Mountain"];
        let before = scorer.score(&[unknown]).unwrap();
        assert_ne!(
            scorer.score(&[island]).unwrap(),
            scorer.score(&[mountain]).unwrap()
        );
        assert_eq!(scorer.score(&[unknown]).unwrap(), before);
        let mut eviction = m.scorer(1).unwrap();
        assert_eq!(eviction.score(&[unknown]).unwrap(), before);
        graphs.get_mut("priority").unwrap().live_rows.reverse();
        let mut reversed = before[0].clone();
        reversed.logits.reverse();
        assert_eq!(scorer.score(&[&graphs["priority"]]).unwrap(), [reversed]);
        graphs.get_mut("priority").unwrap().live_rows.reverse();
        before
    };
    m.update(&examples(&graphs), 0.0001).unwrap();
    let mut after = m.scorer(1024).unwrap();
    assert_eq!(after.work().cache_hits, 0);
    assert_ne!(after.score(&[&graphs["priority"]]).unwrap(), before);
}

#[test]
fn native_entity_v1_complete_state_replays_with_dropout_and_refuses_wrong_identity() {
    let graphs = cases();
    let mut cfg = recipe(&graphs);
    cfg.leaf_dropout_ppm = 250_000;
    let mut m = model(cfg.clone());
    let data = examples(&graphs);
    m.update(&data, 0.0001).unwrap();
    let bytes = m.checkpoint().unwrap();
    let hash: [u8; 32] = Sha256::digest(&bytes).into();
    let mut resumed = TrainerV1::restore(&cfg, &bytes, hash).unwrap();
    assert_eq!(resumed.step(), 1);
    assert_eq!(resumed.checkpoint().unwrap(), bytes);
    assert_eq!(
        m.update(&data, 0.0001).unwrap(),
        resumed.update(&data, 0.0001).unwrap()
    );
    assert_eq!(m.step(), 2);
    assert_eq!(m.checkpoint().unwrap(), resumed.checkpoint().unwrap());
    assert!(TrainerV1::restore(&cfg, &bytes, [0; 32]).is_err());
    cfg.leaves.swap(0, 1);
    assert!(TrainerV1::restore(&cfg, &bytes, hash).is_err());
}

#[test]
fn native_entity_v1_live_choice_hides_library_and_replays_one_legal_step() {
    use crate::ids::PlayerId;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::rl_session::FastActorResponseV1;
    use crate::state::Zone;

    let mut net = model(recipe(&cases()));
    for actor in [PlayerId::P0, PlayerId::P1] {
        let session = |top: &str| {
            let mut s = ready_state_for(actor);
            put(&mut s, actor, "Forest", Zone::Hand);
            put(&mut s, actor.opponent(), top, Zone::Library);
            put(&mut s, actor.opponent(), "Swamp", Zone::Library);
            FastActorSessionV1::from_v3_fixture_state(s)
        };
        let mut first = session("Island");
        let other = session("Mountain");
        let FastActorResponseV1::Decision(d) = first.current_response() else {
            panic!("priority expected")
        };
        let mut scorer = net.scorer(1024).unwrap();
        let before = first.snapshot_v1();
        let (graph, scores) = scorer.score_session(&first, d).unwrap();
        assert_eq!(other.current_response(), FastActorResponseV1::Decision(d));
        assert_eq!(scorer.score_session(&other, d).unwrap().1, scores);
        assert_eq!(scores.logits.len(), 2);
        let pick = u32::from(scores.logits[1] > scores.logits[0]);
        first.step(d.episode_id, d.step, pick).unwrap();
        assert!(scorer.score_session(&first, d).is_err());
        let after = first.diagnostic_state_hash();
        first.restore_v1(&before);
        assert_eq!(scorer.score_session(&first, d).unwrap().1, scores);
        first.step(d.episode_id, d.step, pick).unwrap();
        assert_eq!(after, first.diagnostic_state_hash());
        // This target checks the interface only, not the quality of the move.
        net.update(
            &[ExampleV1 {
                graph: &graph,
                visits: &[2, 1],
                value: 0.,
            }],
            0.0001,
        )
        .unwrap();
    }
}

#[test]
fn native_entity_v1_limits_invalid_targets_and_unknown_menus_fail_atomically() {
    let mut graphs = cases();
    let mut cfg = recipe(&graphs);
    let mut m = model(cfg.clone());
    let before = m.checkpoint().unwrap();
    assert!(m.scorer(65_537).is_err());
    let g = &graphs["priority"];
    let good = ExampleV1 {
        graph: g,
        visits: &[2, 1],
        value: 1.,
    };
    let bad = ExampleV1 {
        graph: g,
        visits: &[0, 0],
        value: -1.,
    };
    assert!(m.update(&[good, bad], 0.001).is_err());
    let mut scorer = m.scorer(1).unwrap();
    assert!(scorer.score(&[g; 65]).is_err());
    let corrupt = graphs.get_mut("priority").unwrap();
    corrupt.live_rows[0] = corrupt.live_rows[1];
    assert!(scorer.score(&[corrupt]).is_err());
    corrupt.record.indices.resize(4097, 0);
    corrupt.record.values.resize(4097, 0);
    assert!(scorer.score(&[corrupt]).is_err());
    cfg.heads = 0;
    assert!(cfg.tensors().is_err());
    assert_eq!(before, m.checkpoint().unwrap());
}

#[test]
fn native_entity_v1_singleton_trains_value_only_and_ignores_absent_features() {
    let mut graphs = cases();
    let mut cfg = recipe(&graphs);
    cfg.leaves.retain(|&id| id == feature("IsDecisionPlayer"));
    cfg.labels.clear();
    let m = model(cfg);
    let g = graphs.get_mut("priority").unwrap();
    g.live_rows.truncate(1);
    g.record.policy_node = g.live_rows.clone();
    let output = m.scorer(0).unwrap().score(&[g]).unwrap().pop().unwrap();
    let (report, grad, _) = m
        .gradient(&[ExampleV1 {
            graph: g,
            visits: &[1],
            value: 1.,
        }])
        .unwrap();
    near(report.loss, (output.value - 1.).powi(2), "forced loss");
    for t in &m.layout.tensors {
        let slice = &grad[t.offset..t.offset + t.len];
        if t.name.starts_with("priority_head.") {
            assert!(slice.iter().all(|&v| v == 0.));
        }
    }
    assert!(grad.iter().any(|&v| v != 0.));
}

#[cfg(not(feature = "limited-fdn-fixtures"))]
#[test]
fn native_entity_v1_seven_equal_triggers_score_live_rows_and_commit_once() {
    use crate::actor_graph_v1::trigger_graph_v1;
    use crate::card_def::card_id_by_name;
    use crate::event::{self, ProposedEvent};
    use crate::ids::PlayerId;
    use crate::policy_surface_v5::PolicySurfaceV5;
    use crate::state::{GameState, Step, Zone};
    use crate::step_bound_v1::native_trigger_order_v1::NativeTriggerOrderV1;

    // Seven equal-looking triggers, all from the same live permanent.
    let land = card_id_by_name("Swamp").unwrap();
    let mut deck = [land; 8];
    deck[0] = card_id_by_name("Gixian Infiltrator").unwrap();
    let mut state = GameState::new_from_libraries(&deck, &[], crate::rl::card_name, 11);
    state.step = Step::Main1;
    let mut moves = Vec::new();
    for _ in deck {
        let id = state.draw_card(PlayerId::P0).unwrap();
        moves.push(ProposedEvent::zone_change(id, Zone::Battlefield));
    }
    event::propose_and_commit_batch(&mut state, moves);
    let lands: Vec<_> = state.players[0]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| state.objects.get(id).card_def == land)
        .collect();
    assert_eq!(lands.len(), 7);
    event::commit_sacrifice_death_group_v1(&mut state, &lands);
    state.engine.pending_triggers = crate::trigger::collect_and_process(&mut state);
    let mut surface = PolicySurfaceV5::new();
    let decision = surface.next_decision(&mut state).unwrap();
    let mut order =
        NativeTriggerOrderV1::try_open(&mut state, &mut surface, &decision, Default::default())
            .unwrap()
            .unwrap();

    let net = model(recipe(&cases()));
    let mut cached = net.scorer(1024).unwrap();
    let mut direct = net.scorer(0).unwrap();
    let mut original = Vec::new();
    let mut picked = Vec::new();
    let mut total = 0;
    // Replay menu positions. After the first pick a position no longer
    // necessarily equals the original index required by the live driver.
    for row in [0, 1, 2, 3, 2, 1, 0] {
        let menu = order.menu().unwrap().unwrap();
        assert_eq!(menu.ordered_prefix(), picked.as_slice());
        let graph =
            trigger_graph_v1(menu.observation(), menu.ordered_prefix(), menu.remaining()).unwrap();
        if picked.is_empty() {
            let triggers = &menu
                .observation()
                .projection
                .surface
                .engine_context
                .pending_triggers;
            assert!(triggers.windows(2).all(|pair| pair[0] == pair[1]));
            original.clone_from(&graph.live_rows);
        }
        let expected: Vec<_> = menu.remaining().iter().map(|&i| original[i]).collect();
        assert_eq!(graph.live_rows, expected);
        let out = cached.score(&[&graph]).unwrap();
        assert_eq!(out, direct.score(&[&graph]).unwrap());
        assert_eq!(out[0].logits.len(), 7 - picked.len());
        total += out[0].logits.len();
        let index = menu.remaining()[row];
        order.pick(&menu, index).unwrap();
        picked.push(index);
    }
    assert_eq!(total, 28);
    assert_eq!(picked, [0, 2, 4, 6, 5, 3, 1]);
    assert!(order.menu().unwrap().is_none());
    let counts = order.finish().unwrap();
    assert_eq!(counts.policy_steps, 7);
    assert_eq!(counts.physical_decisions, 1);
    assert_eq!(state.stack.len(), 7);
}
