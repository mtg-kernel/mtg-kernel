//! Encoder-checked uniform selection (`encoder_checked_uniform_v1`; Cube M2
//! T9 `bytes-v1` and the T13 uniform arm): the FlatV9 learner plays every
//! chair, and each decision, London choices and forced rows included, runs
//! the policy's own FlatV9 encoder, tensorizer and scorer checks before its
//! uniform draw. The comparisons are between two code paths of this head on
//! seeded Pauper 40-card deals (no network fixture beyond the trainer's own).

use super::*;
use crate::encoder_checked_uniform_v1::{
    UniformSelectionCountsV1, ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1,
};
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::state::SplitMix64;
use crate::unclamped_softmax_sampler_v1::unclamped_softmax_unit_v1;

/// Decisions driven per deal by the bounded session test.
const MAX_DECISIONS: usize = 240;

fn deck(id: &str) -> ExpandedDeckListV1 {
    let registered = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
    let cards = registered.registered_configuration().mainboard();
    ExpandedDeckListV1 {
        label: id.into(),
        mainboard: (0..40).map(|i| cards[i * cards.len() / 40]).collect(),
        sideboard: Vec::new(),
    }
}

/// A Cube-shaped FlatV9 episode: `limited40-v1`, the T4 contract, FlatV9
/// history, London with learned mulligans in both seats, self-play.
fn flat_v9_episode(seed: u64, starting_player: u8) -> ExpandedEpisodeV1 {
    let mut episode =
        super::deck_format_tests::episode([deck("Burn"), deck("Elves")], true, Some(Limited40V1));
    episode.id = format!("uniform-{seed}-{starting_player}");
    episode.seed = seed;
    episode.starting_player = starting_player;
    episode.cube_flat_action_contract = true;
    episode.flat_v9 = true;
    episode
}

/// The FlatV9 fixture policy with live new columns (so its FlatV9 inputs
/// move its outputs).
pub(super) fn flat_v9_policy() -> FrozenPlayPolicyV1 {
    let hidden = crate::native_policy_value_net_v1::HIDDEN_DIM_V1;
    let object: Vec<f32> = (0..hidden * crate::flat_policy_v6::FLAT_V9_OBJECT_EXTRA_DIM_V1)
        .map(|i| 0.05 * ((i % 7) as f32 - 3.0))
        .collect();
    let state: Vec<f32> = (0..hidden * crate::flat_policy_v6::FLAT_V9_STATE_EXTRA_DIM_V1)
        .map(|i| 0.05 * ((i % 5) as f32 - 2.0))
        .collect();
    FrozenPlayPolicyV1::training_fixture_v4()
        .into_flat_v8_v1()
        .unwrap()
        .into_flat_v9_v1(&object, &state)
        .unwrap()
}

fn uniform_policy() -> FrozenPlayPolicyV1 {
    let mut policy = flat_v9_policy();
    CollectionSamplerV1::EncoderCheckedUniformV1
        .apply_to_learner_v1(&mut policy)
        .unwrap();
    policy
}

/// Learner metadata for the collector (the trajectory's behavior record); the
/// FlatV9 policy itself plays.
fn learner_behavior(checkpoint: bool) -> ExpandedSeatBehaviorV1 {
    test_behavior(&FrozenPlayPolicyV1::training_fixture_v4(), checkpoint)
}

fn bits(values: &[f32]) -> Vec<u32> {
    values.iter().map(|value| value.to_bits()).collect()
}

/// Every decision of a seeded FlatV9 London deal, in both seats and with
/// either seat starting: the uniform policy's encoding, tensor, logits and
/// value equal an ordinary FlatV9 policy's on the same session, the draw is
/// `floor(u * n)` from that seat's own stream, and the counts by chair equal
/// the decisions each chair made. London choices and forced (width-1) rows
/// are among them.
#[test]
fn uniform_chairs_check_the_flat_v9_encoder_before_every_draw() {
    let mut london_rows = 0usize;
    let mut forced_rows = 0usize;
    for (seed, starting_player) in [(0x0009_0013_0001u64, 0u8), (0x0009_0013_0002, 1)] {
        let episode = flat_v9_episode(seed, starting_player);
        let mut session = episode_session_v1(&episode, &episode.configurations().unwrap()).unwrap();
        let mut policy = uniform_policy();
        let mut reference = flat_v9_policy();
        let seeds = crate::paired_bo1_harness_v1::paired_policy_seeds_v1(seed);
        policy.reset_sampling_v1(seeds);
        reference.reset_sampling_v1(seeds);
        let mut streams = seeds.map(SplitMix64::seed);
        let mut expected = UniformSelectionCountsV1::default();
        for _ in 0..MAX_DECISIONS {
            let FastActorResponseV1::Decision(d) = session.current_response() else {
                break;
            };
            let london = session.pauper_london_pending_v1();
            let reference_scores = reference.score_fast_session_v1(&session).unwrap();
            let reference_tensor = reference.last_scored_training_tensor_v4().unwrap().clone();
            let reference_pairs = reference.last_scored_pairing_v8().unwrap().to_vec();
            let (selected, scores, tensor) = policy
                .select_with_training_tensor_offset_typed_v4(&session, None)
                .unwrap();
            assert_eq!(tensor.common, reference_tensor.common);
            assert_eq!(policy.last_scored_pairing_v8().unwrap(), reference_pairs);
            assert_eq!(bits(&scores.logits), bits(&reference_scores.logits));
            assert_eq!(scores.value.to_bits(), reference_scores.value.to_bits());
            let seat = usize::from(seat(d.acting_player));
            let width = d.legal_action_count;
            let draw = streams[seat].next_u64();
            assert_eq!(
                selected,
                (unclamped_softmax_unit_v1(draw) * f64::from(width)).floor() as u32
            );
            expected.checked[seat] += 1;
            expected.selected[seat] += 1;
            assert_eq!(
                policy.uniform_selection_counts_v1().unwrap().unwrap(),
                expected
            );
            london_rows += usize::from(london);
            forced_rows += usize::from(width == 1);
            session.step(d.episode_id, d.step, selected).unwrap();
        }
        assert!(expected.covers_both_chairs_v1(), "{expected:?}");
        // A new game starts the counts again.
        policy.reset_sampling_v1(seeds);
        assert_eq!(
            policy.uniform_selection_counts_v1().unwrap().unwrap(),
            UniformSelectionCountsV1::default()
        );
    }
    assert!(london_rows >= 4, "London rows {london_rows}");
    assert!(forced_rows > 0, "no forced rows were exercised");
}

/// The mode is FlatV9-only and collection-only: other policies refuse it,
/// collection forks keep it with zero counts, frozen-opponent forks drop it,
/// and its identity is named exactly when it is on. A scoring call that is
/// not a uniform selection leaves a pending check that the next check or a
/// count read refuses.
#[test]
fn uniform_selection_is_flat_v9_collection_only_and_fails_closed() {
    let uniform = CollectionSamplerV1::EncoderCheckedUniformV1;
    assert_eq!(
        serde_json::to_value(uniform).unwrap(),
        json!(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
    );
    assert_eq!(
        uniform.identity_v1(),
        Some(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
    );
    let mut document = json!({});
    CollectionSamplerV1::Legacy.record_v1(&mut document);
    assert_eq!(document, json!({}));
    for mut other in [
        FrozenPlayPolicyV1::training_fixture_v4(),
        FrozenPlayPolicyV1::training_fixture_v4()
            .into_flat_v8_v1()
            .unwrap(),
    ] {
        let error = uniform.apply_to_learner_v1(&mut other).unwrap_err();
        assert!(error.contains("FlatV9"), "{error}");
        assert_eq!(other.collection_sampler_identity_v1(), None);
    }
    let mut unclamped = flat_v9_policy();
    CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1
        .apply_to_learner_v1(&mut unclamped)
        .unwrap();
    assert!(uniform.apply_to_learner_v1(&mut unclamped).is_err());

    let plain = flat_v9_policy();
    assert_eq!(plain.collection_sampler_identity_v1(), None);
    assert!(plain.uniform_selection_counts_v1().is_none());
    let mut policy = uniform_policy();
    assert_eq!(
        policy.collection_sampler_identity_v1(),
        Some(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
    );
    assert!(policy.duplicate_loaded_v1().is_err());
    let fork = policy.fork_for_collection_v3().unwrap();
    assert_eq!(
        fork.collection_sampler_identity_v1(),
        Some(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
    );
    assert_eq!(
        fork.uniform_selection_counts_v1().unwrap().unwrap(),
        UniformSelectionCountsV1::default()
    );
    let frozen = fork.with_legacy_collection_sampler_v1();
    assert_eq!(frozen.collection_sampler_identity_v1(), None);
    assert!(frozen.uniform_selection_counts_v1().is_none());

    // A bare score records its check; the selection that never followed is
    // refused at the next check and at the count read.
    let episode = flat_v9_episode(0x0009_0013_0003, 0);
    let mut session = episode_session_v1(&episode, &episode.configurations().unwrap()).unwrap();
    policy.reset_sampling_v1(crate::paired_bo1_harness_v1::paired_policy_seeds_v1(
        episode.seed,
    ));
    policy.score_fast_session_v1(&session).unwrap();
    assert!(policy.uniform_selection_counts_v1().unwrap().is_err());
    let error = policy
        .select_with_training_tensor_offset_typed_v4(&session, None)
        .map(|_| ())
        .map_err(String::from)
        .unwrap_err();
    assert!(error.contains("never selected"), "{error}");
    // After a fresh reset the same decision selects normally.
    policy.reset_sampling_v1(crate::paired_bo1_harness_v1::paired_policy_seeds_v1(
        episode.seed,
    ));
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        panic!("expected a decision");
    };
    let (selected, _, _) = policy
        .select_with_training_tensor_offset_typed_v4(&session, None)
        .unwrap();
    session.step(d.episode_id, d.step, selected).unwrap();
    let counts = policy.uniform_selection_counts_v1().unwrap().unwrap();
    assert_eq!(counts.checked, counts.selected);
    assert_eq!(counts.selected.iter().sum::<u64>(), 1);
}

/// The collector keeps a typed encoder refusal under uniform chairs: the
/// refusal stops the game as `EncoderRefusal` with its kind, no selection is
/// made at the refused decision, and every earlier decision was checked and
/// selected in its own chair. A uniform policy also refuses an opponent.
#[test]
fn uniform_chairs_keep_typed_encoder_refusals_and_refuse_opponents() {
    let seed = 0x0009_0013_0004u64;
    let refused_step = 9u64;
    encoder_refusal_voids_v1::inject_refusal_for_test_v1(
        seed,
        refused_step,
        crate::flat_policy_v2::FlatDecisionErrorV2::UnsupportedVisibleObservation,
    );
    let episode = flat_v9_episode(seed, 0);
    let mut policy = uniform_policy();
    let learner = learner_behavior(false);
    let error = collect_episode_hooked_with_options_v1(
        &mut policy,
        &learner,
        None,
        &episode,
        None,
        CollectionEpisodeOptionsV1 {
            typed_refusals: true,
            ..Default::default()
        },
    )
    .unwrap_err();
    let CollectEpisodeErrorV1::EncoderRefusal(refusal) = error else {
        panic!("expected a typed encoder refusal, got {error}");
    };
    assert_eq!(refusal.kind, "UnsupportedVisibleObservation");
    assert_eq!(refusal.step, refused_step);
    let counts = policy.uniform_selection_counts_v1().unwrap().unwrap();
    assert!(counts.every_selection_checked_v1(), "{counts:?}");
    assert_eq!(
        counts.selected.iter().sum::<u64>(),
        refusal.submitted_actions
    );
    assert_eq!(refusal.submitted_actions, refused_step);

    // An episode that names an opponent is refused before any decision.
    let opponent_policy = flat_v9_policy();
    let mut opponent = LoadedOpponentV1 {
        behavior: learner_behavior(true),
        policy: opponent_policy,
    };
    let mut with_opponent = flat_v9_episode(seed + 1, 0);
    with_opponent.opponent = Some(opponent.behavior.source.clone());
    let error = collect_episode(&mut policy, &learner, Some(&mut opponent), &with_opponent)
        .unwrap_err()
        .to_string();
    assert!(error.contains("plays both chairs itself"), "{error}");
}

#[test]
fn uniform_collection_refuses_retry_before_opening_sources() {
    let error = execute_v1(ExpandedTrainingCommandV1::CollectParallel {
        source: learner_behavior(false).source,
        episodes: vec![flat_v9_episode(0x0009_0013_0006, 0)],
        workers: 2,
        collection_sampler: CollectionSamplerV1::EncoderCheckedUniformV1,
        max_non_natural_episode_fraction: 0.01,
        training_math: TrainingMathV1::default(),
        ex1: None,
        record_envelope: RecordEnvelopeV1::None,
        trajectory_format: TrajectoryRecordFormatV1::BinaryV1,
        encoder_refusal_voids: None,
        output_directory: PathBuf::from("uniform-collection-forbidden-output"),
    })
    .unwrap_err();
    assert!(error.contains("measurement refuses retries"), "{error}");
}

/// One complete uniform FlatV9 London game: the collector's trajectory
/// names the selector on every row, replays under trajectory validation,
/// its counts equal its rows by chair, and a changed draw or a dropped
/// selector identity fails replay. The update's trajectory reader refuses
/// it as measurement-only.
#[test]
#[ignore = "root-owned native qualification: one real complete game"]
fn uniform_chairs_collect_a_complete_flat_v9_london_game_that_replays() {
    let episode = flat_v9_episode(0x0009_0013_0005, 1);
    let mut policy = uniform_policy();
    let learner = learner_behavior(false);
    let trajectory = collect_episode(&mut policy, &learner, None, &episode).unwrap();
    validate_trajectory(&trajectory).unwrap();
    assert_eq!(
        trajectory.learner_sampler.as_deref(),
        Some(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
    );
    assert!(trajectory.decisions.iter().all(|row| {
        row.sampler_identity.as_deref() == Some(ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1)
            && !row.tensor.is_empty_v1()
    }));
    let counts = policy.uniform_selection_counts_v1().unwrap().unwrap();
    counts
        .matches_rows_v1(trajectory.decisions.iter().map(|row| row.actor))
        .unwrap();
    assert!(counts.covers_both_chairs_v1(), "{counts:?}");
    let pregame: u32 = trajectory
        .opening_record
        .as_ref()
        .unwrap()
        .seats
        .iter()
        .map(|seat| seat.exposed_pregame_decisions)
        .sum();
    assert!(pregame >= 2);

    let wide = trajectory
        .decisions
        .iter()
        .position(|row| row.actor == episode.learner_seat && row.logits.len() > 1)
        .unwrap();
    let mut changed = trajectory.clone();
    let row = &mut changed.decisions[wide];
    let search_override = SearchPlayedRowV1 {
        step: row.step,
        policy_selected: row.selected,
    };
    row.selected = (row.selected + 1) % row.logits.len() as u32;
    assert!(validate_trajectory(&changed).is_err());
    // A forged search override cannot replace the uniform draw during replay.
    changed.search_played = Some(vec![search_override]);
    let error = validate_trajectory(&changed).unwrap_err();
    assert!(error.contains("refuses search-played rows"), "{error}");
    let mut unnamed = trajectory.clone();
    unnamed.learner_sampler = None;
    assert!(validate_trajectory(&unnamed).is_err());
    let mut relabelled = trajectory.clone();
    relabelled.feature_contract_digest =
        crate::native_flat_tensorizer_v8::FEATURE_CONTRACT_DIGEST_V8.into();
    relabelled.feature_encoding_digest =
        crate::native_flat_tensorizer_v8::FEATURE_ENCODING_DIGEST_V8.into();
    let error = validate_trajectory(&relabelled).unwrap_err();
    assert!(
        error.contains("requires the FlatV9 feature identity"),
        "{error}"
    );

    let directory = std::env::temp_dir().join(format!(
        "uniform-selector-update-refusal-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&directory);
    fs::create_dir_all(&directory).unwrap();
    let pin = publish_json(&directory, "episode-0000.json", &trajectory).unwrap();
    let error = read_trajectory_batch_v1(&[pin], 1).unwrap_err();
    assert!(error.contains("measurement-only"), "{error}");
    fs::remove_dir_all(&directory).unwrap();
}
