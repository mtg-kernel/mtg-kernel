//! Replay independent V4 trees through the native collection batch contract.
//! This CPU control uses one deterministic Net8 forward per packet. It tests
//! routing, offsets and search arithmetic, not a fused or GPU implementation.
use super::*;
use crate::async_flat_scored_rollout_v1::{FlatBatchScorerErrorV1, FlatScoredFamilyCore};
use crate::ids::PlayerId;
use crate::model_guided_search_core_v4::{search, Limits, Outcome};
use crate::native_search_collection_v3::{
    Family, NativeSearchBatchScorerV3, NativeSearchDecisionViewV3, NativeSearchScorerContractV3,
    Packet, NATIVE_SEARCH_COLLECTION_IDENTITY_V3,
};
use crate::rl::ActionSemanticV1;
use std::cell::RefCell;
use std::collections::VecDeque;

type Forward = ModelGuidedSearchLeafForwardV1;
type Site = ModelGuidedSearchLeafSiteV1;
type Error = ModelGuidedSearchCoreErrorV1;

#[derive(Debug, PartialEq, Eq)]
struct Request {
    key: [u8; 32],
    site: Site,
    menu: Vec<ActionSemanticV1>,
    commitment: [u8; 16],
}

fn request(session: &FastActorSessionV1, key: [u8; 32], count: u32, site: Site) -> Request {
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        panic!("a search leaf must be live")
    };
    let menu = session.diagnostic_current_action_semantics().unwrap();
    assert_eq!(d.legal_action_count, count);
    assert_eq!(menu.len(), count as usize);
    Request {
        key,
        site,
        menu,
        commitment: session
            .kernel_search_action_token_v4(d)
            .unwrap()
            .commitment(),
    }
}

struct Leaf {
    request: Request,
    packet: Packet,
    logits: Vec<f32>,
    scalar: Forward,
}

struct Record<'a> {
    evaluator: V4SearchLeafEvaluatorV1<'a>,
    leaves: RefCell<Vec<Leaf>>,
}

impl ModelGuidedSearchLeafEvaluatorV1 for Record<'_> {
    fn evaluate_leaf_v1(
        &self,
        session: &FastActorSessionV1,
        key: [u8; 32],
        count: u32,
        site: Site,
    ) -> Result<Forward, Error> {
        let scalar = self.evaluator.evaluate_leaf_v1(session, key, count, site)?;
        let tensor = self.evaluator.tensor(session, count).unwrap();
        let output = self
            .evaluator
            .policy
            .model
            .forward_search_feature_transfer_v4(encoded_decision_view_v4(&tensor))?;
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            unreachable!()
        };
        let packet = Family::encode_packet(
            session,
            d,
            &mut FlatDecisionEncoderV4::default(),
            Packet::default(),
        )
        .unwrap();
        let request = request(session, key, count, site);
        assert_eq!(
            Family::packet_binding(&packet).commitment(),
            request.commitment
        );
        assert_eq!(Family::packet_action_count(&packet), count);
        self.leaves.borrow_mut().push(Leaf {
            request,
            packet,
            logits: output.logits,
            scalar: scalar.clone(),
        });
        Ok(scalar)
    }
}

struct CpuBatch<'a>(&'a FrozenPlayPolicyV1);

impl NativeSearchBatchScorerV3 for CpuBatch<'_> {
    fn score_batch(
        &mut self,
        contract: NativeSearchScorerContractV3,
        views: &[NativeSearchDecisionViewV3<'_>],
        offsets: &[usize],
        logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV1> {
        assert_eq!(contract.identity, NATIVE_SEARCH_COLLECTION_IDENTITY_V3);
        assert_eq!(contract.scorer_packet_version, 4);
        assert_eq!(contract.card_db_hash, KERNEL_CARDDB_HASH);
        assert_eq!(values.len(), views.len());
        assert_eq!(offsets.len(), views.len() + 1);
        assert_eq!(offsets[0], 0);
        assert_eq!(offsets.last(), Some(&logits.len()));
        let mut tensorizer = NativeFlatTensorizerV4::default();
        tensorizer.set_state_digest_v1(self.0.input_contract.is_none());
        tensorizer.set_action_digest_v1(!self.0.action_digest_off_v1());
        let mut tensor = NativeFlatDecisionTensorV4::default();
        for ((view, span), slot) in views.iter().zip(offsets.windows(2)).zip(values) {
            tensorizer.fill(*view, &mut tensor).unwrap();
            let out = self
                .0
                .model
                .forward_search_feature_transfer_v4(encoded_decision_view_v4(&tensor))
                .unwrap();
            assert_eq!(span[1] - span[0], view.common().actions().len());
            logits[span[0]..span[1]].copy_from_slice(&out.logits);
            *slot = out.value;
        }
        Ok(())
    }
}

#[derive(Default)]
struct Replay(RefCell<VecDeque<(Request, Forward)>>);

impl ModelGuidedSearchLeafEvaluatorV1 for Replay {
    fn evaluate_leaf_v1(
        &self,
        session: &FastActorSessionV1,
        key: [u8; 32],
        count: u32,
        site: Site,
    ) -> Result<Forward, Error> {
        let (expected, output) = self.0.borrow_mut().pop_front().expect("extra leaf");
        assert_eq!(request(session, key, count, site), expected);
        Ok(output)
    }
}

fn score_round(scorer: &mut impl NativeSearchBatchScorerV3, round: Vec<(&Replay, Leaf)>) {
    let mut offsets = vec![0];
    let contract = Family::packet_contract(&round[0].1.packet);
    let views: Vec<_> = round
        .iter()
        .map(|(_, leaf)| {
            assert_eq!(Family::packet_contract(&leaf.packet), contract);
            offsets.push(offsets.last().unwrap() + leaf.request.menu.len());
            Family::packet_view(&leaf.packet)
        })
        .collect();
    let mut logits = vec![f32::NAN; *offsets.last().unwrap()];
    let mut values = vec![f32::NAN; views.len()];
    scorer
        .score_batch(contract, &views, &offsets, &mut logits, &mut values)
        .unwrap();
    let bits = |xs: &[f32]| xs.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
    for (((queue, leaf), span), value) in round.into_iter().zip(offsets.windows(2)).zip(values) {
        let row = &logits[span[0]..span[1]];
        assert_eq!(bits(row), bits(&leaf.logits));
        assert_eq!(value.to_bits(), leaf.scalar.v_raw.to_bits());
        let weights = crate::deterministic_math_v1::softmax_legal_action_weights_v1(row);
        assert_eq!(bits(&weights), bits(&leaf.scalar.legal_action_weights));
        let forward = Forward {
            legal_action_weights: weights,
            v_raw: value,
        };
        queue.0.borrow_mut().push_back((leaf.request, forward));
    }
}

fn root(actor: PlayerId) -> FastActorSessionV1 {
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;
    let mut state = ready_state_for(actor);
    put(&mut state, actor, "Lightning Bolt", Zone::Hand);
    if actor == PlayerId::P1 {
        put(&mut state, actor, "Forest", Zone::Hand);
    }
    state.players[actor.index()].mana_pool[crate::mana::ManaColor::R.pool_index()] = 3;
    for owner in [actor, actor.opponent()] {
        for name in ["Forest", "Mountain", "Island"] {
            put(&mut state, owner, name, Zone::Library);
        }
    }
    FastActorSessionV1::from_v3_fixture_state(state)
}

fn check_backup(outcome: &Outcome) {
    let mut visits = vec![0u32; outcome.root_visits.len()];
    let mut sums = vec![0i64; visits.len()];
    for (ordinal, simulation) in outcome.trace.iter().enumerate() {
        assert_eq!(simulation.ordinal as usize, ordinal);
        let first = &simulation.choices[0];
        assert_eq!(first.node, 0);
        visits[first.action] += 1;
        sums[first.action] += i64::from(simulation.value);
    }
    assert_eq!(visits, outcome.root_visits);
    assert_eq!(sums, outcome.root_value_sums);
}

#[test]
fn v4_independent_search_roots_replay_through_mixed_collection_batches() {
    let policy = FrozenPlayPolicyV1::training_fixture_v4();
    let mut batch = CpuBatch(&policy);
    let roots = [root(PlayerId::P0), root(PlayerId::P1)];
    let limits = [12, 24].map(|simulations| Limits {
        simulations,
        transitions: simulations * 4,
        depth: 4,
        seed: 29,
    });
    let mut traces = Vec::new();
    let mut outcomes = Vec::new();
    let before = roots
        .each_ref()
        .map(FastActorSessionV1::diagnostic_state_hash);
    for (s, limit) in roots.iter().zip(limits) {
        let record = Record {
            evaluator: V4SearchLeafEvaluatorV1::new(&policy).unwrap(),
            leaves: RefCell::default(),
        };
        let outcome = search(s, limit, &record).unwrap();
        check_backup(&outcome);
        let leaves = record.leaves.into_inner();
        assert_eq!(outcome.census.forwards, leaves.len() as u64);
        assert!(leaves.len() > 1);
        traces.push(leaves.into_iter());
        outcomes.push(outcome);
    }
    assert_ne!(outcomes[0].root_visits.len(), outcomes[1].root_visits.len());
    let queues = [Replay::default(), Replay::default()];
    let mut reverse = true;
    loop {
        let mut round: Vec<_> = queues
            .iter()
            .zip(&mut traces)
            .filter_map(|(queue, leaves)| leaves.next().map(|leaf| (queue, leaf)))
            .collect();
        if round.is_empty() {
            break;
        }
        if reverse {
            round.reverse();
        }
        score_round(&mut batch, round);
        reverse = !reverse;
    }
    for i in 0..2 {
        let actual = search(&roots[i], limits[i], &queues[i]).unwrap();
        assert!(queues[i].0.borrow().is_empty());
        assert_eq!(actual, outcomes[i]); // includes each traversal, node, prior and selection
        assert_eq!(roots[i].diagnostic_state_hash(), before[i]);
    }
}
