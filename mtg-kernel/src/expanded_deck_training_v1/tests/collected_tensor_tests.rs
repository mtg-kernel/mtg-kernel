//! A scored tensor lives only until the next forward on that policy. Compare
//! the persisted bytes with the independently owned API across buffer reuse.
use super::*;
use crate::sideboard_play_policy_v1::OWNED_TRAINING_TENSORS_V1;

fn copies() -> usize {
    OWNED_TRAINING_TENSORS_V1.with(std::cell::Cell::get)
}

fn check_capture(
    policy: &mut FrozenPlayPolicyV1,
    reference: &mut FrozenPlayPolicyV1,
    session: &FastActorSessionV1,
) -> TensorBitsV1 {
    let v4 = policy.feature_identity_v1().generation == FreshLineageGenerationV1::V4;
    let before = copies();
    let (selected, scores) = if v4 {
        policy
            .select_training_offset_typed_v4(session, None)
            .unwrap()
    } else {
        policy.select_training_v3(session).unwrap()
    };
    let saved = TensorBitsV1::capture_scored_v1(policy, true).unwrap();
    assert!(TensorBitsV1::capture_scored_v1(policy, false)
        .unwrap()
        .is_empty_v1());
    assert_eq!(copies(), before);

    let (expected, raw, tensor) = if v4 {
        let (index, raw, owned) = reference.select_with_training_tensor_v4(session).unwrap();
        (index, raw, owned.common)
    } else {
        let (index, raw, owned) = reference.select_with_training_tensor_v3(session).unwrap();
        (index, raw, owned.common)
    };
    assert_eq!(copies(), before + 1);
    let mut old = TensorBitsV1::from_tensor(&tensor);
    if reference.feature_identity_v1().feature_contract_digest
        == crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8
    {
        old.pairing_node_indices = reference.last_scored_pairing_v8().unwrap().to_vec();
    }
    assert_eq!(
        serde_json::to_vec(&saved).unwrap(),
        serde_json::to_vec(&old).unwrap()
    );
    assert_eq!(selected, expected);
    assert_eq!(bits(&scores.logits), bits(&raw.logits));
    assert_eq!(scores.value.to_bits(), raw.value.to_bits());
    assert_eq!(
        policy.sampling_stream_snapshot_for_test_v1(),
        reference.sampling_stream_snapshot_for_test_v1()
    );
    saved
}

#[test]
fn direct_capture_matches_owned_rows_and_both_seat_streams() {
    let sessions = [actor_session(0), actor_session(1)];
    for make_policy in [
        FrozenPlayPolicyV1::training_fixture_v3 as fn() -> FrozenPlayPolicyV1,
        FrozenPlayPolicyV1::training_fixture_v4,
        || {
            FrozenPlayPolicyV1::training_fixture_v4()
                .into_flat_v7_transfer_v1()
                .unwrap()
        },
        || {
            FrozenPlayPolicyV1::training_fixture_v4()
                .into_flat_v8_v1()
                .unwrap()
        },
    ] {
        let mut policy = make_policy();
        let mut reference = make_policy();
        policy.reset_sampling_v1([42, 97]);
        reference.reset_sampling_v1([42, 97]);
        for seat in [0, 1, 1, 0] {
            let tensor = check_capture(&mut policy, &mut reference, &sessions[seat]);
            assert!(!tensor.is_empty_v1());
            assert!(tensor.pairing_node_indices.is_empty());
        }
    }
}

#[test]
fn paired_capture_survives_the_next_unpaired_score() {
    use crate::policy_observation_v6::tests::{put, ready_state};
    use crate::state::{Step, Zone};
    let mut state = ready_state();
    let attacker = put(&mut state, PlayerId::P0, "Myr Enforcer", Zone::Battlefield);
    for _ in 0..2 {
        put(&mut state, PlayerId::P1, "Myr Enforcer", Zone::Battlefield);
    }
    state.step = Step::DeclareBlockers;
    state.priority_player = PlayerId::P1;
    state.engine.combat.attackers_declared = true;
    state.engine.combat.attackers = vec![attacker];
    let mut session = FastActorSessionV1::from_v3_fixture_state(state);
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        panic!("first blocker")
    };
    assert_eq!(d.legal_action_count, 2);
    session.step(d.episode_id, d.step, 1).unwrap();

    let v8 = || {
        FrozenPlayPolicyV1::training_fixture_v4()
            .into_flat_v8_v1()
            .unwrap()
    };
    let mut policy = v8();
    let mut reference = v8();
    policy.reset_sampling_v1([1, 2]);
    reference.reset_sampling_v1([1, 2]);
    let first = check_capture(&mut policy, &mut reference, &session);
    assert_eq!(first.pairing_node_indices.len(), 2);
    let bytes = serde_json::to_vec(&first).unwrap();
    let next = check_capture(&mut policy, &mut reference, &actor_session(0));
    assert!(next.pairing_node_indices.is_empty());
    assert_eq!(serde_json::to_vec(&first).unwrap(), bytes);
}

#[test]
fn london_refusal_preserves_draws_without_owned_tensor_copies() {
    // Stop after each physical seat has made one London announcement.
    let mut episode = test_episode(0, None);
    episode.seed = 0x0005_0010_5105;
    episode.opening = Some(PauperOpeningV1::LondonV1);
    episode.mulligan_modes = Some([PauperMulliganModeV1::Learned; 2]);
    let offset = london_keep_offset_v1::LondonKeepOffsetV1::Scalar(2.0);
    episode.london_keep_offset = Some(offset);
    let v7 = || {
        FrozenPlayPolicyV1::training_fixture_v4()
            .into_flat_v7_transfer_v1()
            .unwrap()
    };
    let mut reference = v7();
    reference.reset_sampling_v1(paired_policy_seeds_v1(episode.seed));
    let mut session = episode_session_v1(&episode, &episode.configurations().unwrap()).unwrap();
    for actor in [0, 1] {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("announcement")
        };
        assert_eq!(seat(d.acting_player), actor);
        let (index, _, _) = reference
            .select_with_training_tensor_offset_v4(&session, Some(offset.resolve_v1().unwrap()))
            .unwrap();
        session.step(d.episode_id, d.step, index).unwrap();
    }
    encoder_refusal_voids_v1::inject_refusal_for_test_v1(
        episode.seed,
        2,
        crate::flat_policy_v2::FlatDecisionErrorV2::UnsupportedVisibleObservation,
    );
    for omit_opponent_tensors in [false, true] {
        let mut policy = v7();
        let learner = test_behavior(&policy, false);
        let before = copies();
        let result = collect_episode_hooked_with_options_v1(
            &mut policy,
            &learner,
            None,
            &episode,
            None,
            CollectionEpisodeOptionsV1 {
                typed_refusals: true,
                omit_opponent_tensors,
                ..Default::default()
            },
        )
        .unwrap_err();
        let CollectEpisodeErrorV1::EncoderRefusal(refusal) = result else {
            panic!("unexpected refusal: {result}")
        };
        assert_eq!(refusal.kind, "UnsupportedVisibleObservation");
        assert_eq!(
            (
                refusal.step,
                refusal.submitted_actions,
                refusal.last_acting_seat
            ),
            (2, 2, Some(1))
        );
        assert_eq!(copies(), before);
        assert_eq!(
            policy.sampling_stream_snapshot_for_test_v1(),
            reference.sampling_stream_snapshot_for_test_v1()
        );
    }
}

#[test]
fn ordinary_collector_never_requests_an_owned_tensor() {
    // One decision through each untyped production branch. The session ends
    // before the next policy step, after the first selection was submitted.
    let mut episode = test_episode(0, None);
    episode.max_policy_steps = 1;
    let session = episode_session_v1(&episode, &episode.configurations().unwrap()).unwrap();
    let FastActorResponseV1::Decision(first) = session.current_response() else {
        panic!("one-step fixture needs a decision")
    };
    episode.learner_seat = 1 - seat(first.acting_player);

    for make_policy in [
        FrozenPlayPolicyV1::training_fixture_v3 as fn() -> FrozenPlayPolicyV1,
        FrozenPlayPolicyV1::training_fixture_v4,
    ] {
        for omit_opponent_tensors in [false, true] {
            let mut policy = make_policy();
            let learner = test_behavior(&policy, false);
            let before = copies();
            let result = collect_episode_hooked_with_options_v1(
                &mut policy,
                &learner,
                None,
                &episode,
                None,
                CollectionEpisodeOptionsV1 {
                    omit_opponent_tensors,
                    ..Default::default()
                },
            )
            .unwrap_err();
            let CollectEpisodeErrorV1::NonNatural(terminal) = result else {
                panic!("expected the step cap: {result}")
            };
            assert_eq!(terminal.terminal_reason, "policy_step_cap_reached:1");
            assert_eq!(terminal.policy_step_count, 1);
            assert_eq!(copies(), before);
        }
    }
}
