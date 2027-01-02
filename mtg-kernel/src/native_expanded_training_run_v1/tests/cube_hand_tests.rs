use super::*;

fn marked() -> NativeExpandedTrainingRunV1 {
    let mut run = deck_format_schedule(
        deck_format_lists(40, 0),
        Some(crate::sideboard::DeckFormatV1::Limited40V1),
    );
    run.schema = cube_hand_v2::RUN.into();
    run.cube_hand_profile = Some(cube_hand_v2::PROFILE.into());
    run.hand_knowledge_by_name_v2 = true;
    let first = &mut run.iterations[0].episodes[0].episode;
    first.cube_flat_action_contract = true;
    first.hand_knowledge_by_name_v2 = true;
    let mut second = run.iterations[0].clone();
    second.episodes[0].episode.id = "second".into();
    run.iterations.push(second);
    run
}

#[test]
fn issue1342_schedule_is_checked_across_all_workers_and_iterations() {
    for workers in [1, 2] {
        let mut run = marked();
        run.collection_workers = workers;
        run.validate_v1().unwrap();
        for index in 0..2 {
            let mut mixed = run.clone();
            mixed.iterations[index].episodes[0]
                .episode
                .hand_knowledge_by_name_v2 = false;
            assert!(mixed.validate_v1().is_err());
            let mut wrong = run.clone();
            wrong.iterations[index].episodes[0]
                .episode
                .cube_flat_action_contract = false;
            assert!(wrong.validate_v1().is_err());
            let mut wrong = run.clone();
            wrong.iterations[index].episodes[0].episode.deck_format = None;
            assert!(wrong.validate_v1().is_err());
        }
        let mut legacy = run.clone();
        legacy.schema = SCHEMA.into();
        legacy.cube_hand_profile = None;
        legacy.hand_knowledge_by_name_v2 = false;
        assert!(legacy.validate_v1().is_err());
        for iteration in &mut legacy.iterations {
            iteration.episodes[0].episode.hand_knowledge_by_name_v2 = false;
        }
        legacy.validate_v1().unwrap();
        assert_ne!(identity(&run).unwrap(), identity(&legacy).unwrap());
        let mut episodes = resolve_episodes(&run, 0, &run.initial_source, &[]).unwrap();
        let prior = resolve_episodes(&legacy, 0, &legacy.initial_source, &[]).unwrap();
        assert_ne!(identity(&episodes).unwrap(), identity(&prior).unwrap());
        assert!(episodes[0].hand_knowledge_by_name_v2);
        check_ledgered_schedule(episodes[0].clone());
        crate::expanded_deck_training_v1::cube_hand_v2::check_batch(&episodes).unwrap();
        episodes.extend(prior);
        assert!(crate::expanded_deck_training_v1::cube_hand_v2::check_batch(&episodes).is_err());
    }
}

#[test]
fn issue1342_wire_preserves_legacy_and_refuses_aliases() {
    let original = schedule();
    let old = serde_json::to_string(&original).unwrap();
    assert!(!old.contains("hand_knowledge_by_name_v2"));
    assert!(!old.contains("cube_hand_profile"));
    let legacy = NativeExpandedTrainingRunV1::from_json_v1(&old).unwrap();
    assert_eq!(serde_json::to_string(&legacy).unwrap(), old);
    let first = &legacy.iterations[0].episodes[0].episode;
    let mut positional = json!([
        first.id,
        first.seed,
        first.starting_player,
        first.learner_seat,
        null,
        null,
        null,
        first.registered,
        first.selected,
        first.postboard,
        first.max_physical_decisions,
        first.max_policy_steps,
        null,
        null,
        null,
        null,
        null,
        null,
        null,
        null,
        false,
        false
    ]);
    assert_eq!(
        &serde_json::from_value::<ExpandedEpisodeV1>(positional.clone()).unwrap(),
        first
    );
    positional[18] = json!("limited40-v1");
    positional[20] = json!(true);
    positional.as_array_mut().unwrap().push(json!(true));
    assert!(serde_json::from_value::<ExpandedEpisodeV1>(positional).is_err());

    let run = marked();
    let input = serde_json::to_string(&run).unwrap();
    let check_input =
        |s: &str| NativeExpandedTrainingRunV1::from_json_v1(s).and_then(|c| c.validate_v1());
    check_input(&input).unwrap();
    let key = "\"hand_knowledge_by_name_v2\":true";
    assert_eq!(input.matches(key).count(), 3);
    let duplicate = input.replacen(key, &format!("{key},{key}"), 1);
    assert!(check_input(&duplicate).is_err());
    assert!(check_input(&input.replace("cube-hand/v2", "cube-hand/v1")).is_err());
    for invalid in [json!(null), json!(false), json!(1), json!("true")] {
        let mut doc = json!(run);
        doc["iterations"][1]["episodes"][0]["episode"]["hand_knowledge_by_name_v2"] =
            invalid.clone();
        assert!(check_input(&doc.to_string()).is_err());
        let mut doc = json!(run);
        doc["hand_knowledge_by_name_v2"] = invalid;
        assert!(check_input(&doc.to_string()).is_err());
    }
    for missing in ["cube_hand_profile", "hand_knowledge_by_name_v2"] {
        let mut doc = json!(run);
        doc.as_object_mut().unwrap().remove(missing);
        assert!(check_input(&doc.to_string()).is_err());
    }
}

#[test]
fn issue1342_saved_plan_and_receipts_bind_the_runtime() {
    let run = marked();
    let plan = run_plan_v1(&run, None).unwrap();
    run.check_profile_v2(&plan, None, false).unwrap();
    let legacy = schedule();
    legacy
        .check_profile_v2(&run_plan_v1(&legacy, None).unwrap(), None, false)
        .unwrap();
    for iteration in [false, true] {
        let mut record = json!({});
        run.record_profile_v2(&plan, &mut record, iteration);
        run.check_profile_v2(&record, Some(&plan), iteration)
            .unwrap();
        assert!(legacy.check_profile_v2(&record, None, iteration).is_err());
        for field in [
            "cube_hand_profile",
            "hand_knowledge_by_name_v2",
            "run_config_sha256",
            "schema",
        ] {
            let mut stripped = record.clone();
            stripped.as_object_mut().unwrap().remove(field);
            assert!(run
                .check_profile_v2(&stripped, Some(&plan), iteration)
                .is_err());
        }
        record["run_config_sha256"] = json!("a".repeat(64));
        assert!(run
            .check_profile_v2(&record, Some(&plan), iteration)
            .is_err());
    }
}

#[test]
fn issue1342_trained_starts_cannot_swap_or_drop_predecessors() {
    let mut run = marked();
    run.check_cube_start_v2(0).unwrap();
    assert!(run.check_cube_start_v2(1).is_err());
    let parent = PinnedFileV1 {
        path: run.output_directory.join("iteration.json"),
        sha256: "a".repeat(64),
    };
    run.trajectory_archive = trajectory_archive_v1::TrajectoryArchiveV1::Full {
        previous_iteration: Some(parent.clone()),
    };
    run.check_cube_start_v2(1).unwrap();
    run.encoder_refusal_voids = Some(EncoderRefusalVoidsV1 {
        eligible_kinds: vec!["UnsupportedVisibleObservation".into()],
        max_voided_slots_per_update: 1,
        max_retry_affected_slots_per_update: 1,
        max_run_void_fraction: 0.4,
        min_run_slots_for_fraction: 4,
    });
    assert!(run.check_cube_start_v2(1).is_err());
    run.encoder_refusal_previous_iteration = Some(parent.clone());
    run.check_cube_start_v2(1).unwrap();
    let mut swapped = parent;
    swapped.sha256 = "b".repeat(64);
    run.encoder_refusal_previous_iteration = Some(swapped);
    assert!(run.check_cube_start_v2(1).is_err());
    run.trajectory_archive = Default::default();
    run.check_cube_start_v2(1).unwrap();
    run.encoder_refusal_previous_iteration = None;
    assert!(run.check_cube_start_v2(1).is_err());
    schedule().check_cube_start_v2(1).unwrap();
}

/// No external deck, weights or run inputs.
#[cfg(feature = "eternal-fixtures")]
pub(super) fn cube_hand_fixture(
    label: &str,
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    NativeExpandedTrainingRunV1,
) {
    use crate::expanded_deck_training_v1::flat_v9_conversion_v1::{
        write_flat_v9_portable_genesis_v1, FlatV9PortableGenesisRequestV1,
        V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
    };
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };
    let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
        gamma: 1.0,
        lambda: 0.9,
        entropy_coefficient: 0.0,
        pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
    };
    let (root, mut run) = real_two_iteration_config_v1(label, gae, ExpandedUpdateBackendV1::Cpu);
    let genesis = write_flat_v9_portable_genesis_v1(&FlatV9PortableGenesisRequestV1 {
        schema: V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1.into(),
        source: run.initial_source.clone(),
        output_checkpoint: root.join("v9-start.json"),
    })
    .unwrap();
    run.initial_source.feature_transfer =
        crate::sideboard_play_policy_v1::FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V9.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V9.into(),
        };
    run.initial_source.checkpoint =
        Some(serde_json::from_value(genesis["checkpoint"].clone()).unwrap());
    run.training_math = TrainingMathV1::PortableV1;
    run.schema = cube_hand_v2::RUN.into();
    run.cube_hand_profile = Some(cube_hand_v2::PROFILE.into());
    run.hand_knowledge_by_name_v2 = true;
    // Regeneration requires the executable pin of a non-default archive.
    run.trajectory_archive = trajectory_archive_v1::TrajectoryArchiveV1::Light {
        sample_interval: 2,
        sample_seed: 11,
        protected_episodes: Default::default(),
        previous_iteration: None,
    };
    run.iterations.truncate(1);
    let episode = &mut run.iterations[0].episodes[0].episode;
    for (list, name) in episode.selected.iter_mut().zip(["Island", "Plains"]) {
        list.mainboard = vec![crate::card_def::card_id_by_name(name).unwrap(); 40];
        list.sideboard.clear();
    }
    episode.registered = episode.selected.clone();
    episode.deck_format = Some(crate::sideboard::DeckFormatV1::Limited40V1);
    episode.cube_flat_action_contract = true;
    episode.hand_knowledge_by_name_v2 = true;
    episode.flat_v9 = true;
    (root, run)
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1342_retry_preserves_the_scheduled_mode_in_both_collectors() {
    use crate::expanded_deck_training_v1::{
        clear_force_non_natural_seeds_for_test_v1, execute_collect_with_carried_v1,
        set_force_non_natural_seeds_for_test_v1,
    };
    let (root, mut run) = cube_hand_fixture("cube-hand-retry");
    run.max_non_natural_episode_fraction = 0.5;
    let forced = 0x1342_2026_1219;
    let scheduled = &mut run.iterations[0].episodes;
    scheduled[0].episode.seed = forced;
    let mut second = scheduled[0].clone();
    second.episode.id.push_str("-second");
    second.episode.seed += 1;
    second.episode.learner_seat = 1;
    scheduled.push(second);
    for enabled in [true, false] {
        if !enabled {
            run.schema = SCHEMA.into();
            run.cube_hand_profile = None;
            run.hand_knowledge_by_name_v2 = false;
            for item in &mut run.iterations[0].episodes {
                item.episode.hand_knowledge_by_name_v2 = false;
            }
        }
        let episodes = resolve_episodes(&run, 0, &run.initial_source, &[]).unwrap();
        let [serial, parallel] = [1, 2].map(|workers| {
            run.collection_workers = workers;
            run.validate_v1().unwrap();
            let command = collection_command(
                &run,
                0,
                &run.initial_source,
                &episodes,
                None,
                root.join(format!("collect-{enabled}-{workers}")),
            );
            set_force_non_natural_seeds_for_test_v1([forced]);
            let collected = execute_collect_with_carried_v1(command, None);
            clear_force_non_natural_seeds_for_test_v1([forced]);
            let doc = collected.unwrap();
            let ledger = read_pin(&parse_pin(&doc, "non_natural_ledger").unwrap()).unwrap();
            let entries = ledger["entries"].as_array().unwrap();
            assert_eq!(entries.len(), 1);
            assert_eq!(entries[0]["seed"], forced);
            // Require the derived seed on slot zero and every scheduled field.
            let validate = |expected: &[ExpandedEpisodeV1]| {
                validate_collection_episodes_with_sampler_v1(
                    &doc,
                    expected,
                    None,
                    run.training_math,
                    doc.get("input_contract"),
                )
            };
            let pins = validate(&episodes).unwrap();
            let mut swapped = episodes.clone();
            swapped[0].hand_knowledge_by_name_v2 = !enabled;
            assert!(validate(&swapped)
                .unwrap_err()
                .contains("episode assignment differs"));
            pins.into_iter().map(|pin| pin.sha256).collect::<Vec<_>>()
        });
        assert_eq!(serial, parallel);
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn issue1342_completed_profile_verifies_and_regenerates() {
    use trajectory_archive_v1::{regenerate_trajectories_v1, verify_trajectory_archive_v1};
    let (root, run) = cube_hand_fixture("cube-hand-archive");
    let result = run_native_expanded_training_v1(&run, None).unwrap();
    let dir = &run.output_directory;
    assert_eq!(result["complete"], true);
    assert_eq!(result["cube_hand_profile"], cube_hand_v2::PROFILE);
    assert_eq!(
        verify_trajectory_archive_v1(dir).unwrap()["completion_verified"],
        true
    );
    regenerate_trajectories_v1(dir, 0, 0, &root.join("audit"), true).unwrap();
    run_native_expanded_training_v1(&run, None).unwrap();

    let path = dir.join("completion.json");
    let mut changed = read_json(&path, SMALL_CAP).unwrap();
    changed
        .as_object_mut()
        .unwrap()
        .remove("hand_knowledge_by_name_v2");
    fs::write(&path, serde_json::to_vec(&changed).unwrap()).unwrap();
    assert!(verify_trajectory_archive_v1(dir).is_err());
    assert!(regenerate_trajectories_v1(dir, 0, 0, &root.join("stripped"), true).is_err());
    assert!(run_native_expanded_training_v1(&run, None).is_err());
}

/// A FlatV9 run hands each committed learner on in memory: the next games and
/// the next update load nothing, the validation of an update is a cache hit,
/// and the readback of each published checkpoint is a full load. A run that
/// stops and resumes after the first update writes the same checkpoints.
#[test]
fn flat_v9_run_loads_each_learner_once_and_reads_every_checkpoint_back() {
    use crate::expanded_deck_training_v1::flat_v9_conversion_v1::{
        write_flat_v9_portable_genesis_v1, FlatV9PortableGenesisRequestV1,
        V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
    };
    use crate::expanded_deck_training_v1::loaded_source_profile_v1::{
        counts_v1, reset_for_test_v1, LoadRoleV1,
    };
    use crate::native_flat_tensorizer_v9::{
        FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9,
    };
    let gae = ExpandedLossSelectionV1::GaeAdvantageValueV1 {
        gamma: 1.0,
        lambda: 0.9,
        entropy_coefficient: 0.0,
        pregame_advantage: crate::expanded_deck_training_v1::PregameAdvantageV1::default(),
    };
    let (root, mut run) =
        real_two_iteration_config_v1("flat-v9-once", gae, ExpandedUpdateBackendV1::Cpu);
    let genesis = write_flat_v9_portable_genesis_v1(&FlatV9PortableGenesisRequestV1 {
        schema: V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1.into(),
        source: run.initial_source.clone(),
        output_checkpoint: root.join("v9-start.json"),
    })
    .unwrap();
    run.initial_source.feature_transfer =
        crate::sideboard_play_policy_v1::FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V9.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V9.into(),
        };
    run.initial_source.checkpoint =
        Some(serde_json::from_value(genesis["checkpoint"].clone()).unwrap());
    run.training_math = TrainingMathV1::PortableV1;
    for iteration in &mut run.iterations {
        for planned in &mut iteration.episodes {
            planned.episode.flat_v9 = true;
        }
    }
    run.validate_v1().unwrap();
    let mut resumed = run.clone();
    resumed.output_directory = run.output_directory.with_extension("resumed");

    reset_for_test_v1();
    let straight = run_native_expanded_training_v1(&run, None).unwrap();
    let collect = counts_v1(LoadRoleV1::CollectLearner);
    assert_eq!(
        (collect.carried_policy_views, collect.cache_lookups),
        (2, 0)
    );
    let learner = counts_v1(LoadRoleV1::UpdateLearner);
    assert_eq!(
        (learner.carried_state_handoffs, learner.cache_lookups),
        (2, 0)
    );
    let readback = counts_v1(LoadRoleV1::UpdateReadback);
    // Its one lookup per update is the import's; the checkpoint has none.
    assert_eq!((readback.cache_lookups, readback.cache_kept), (2, 2));
    assert_eq!((readback.state_served, readback.identity_served), (0, 0));
    let validation = counts_v1(LoadRoleV1::UpdateValidation);
    assert!(validation.identity_served >= 2);
    assert_eq!(validation.cache_misses, 0);

    run_native_expanded_training_v1(&resumed, Some(1)).unwrap();
    let paused = run_native_expanded_training_v1(&resumed, None).unwrap();
    for index in 0..2 {
        let [a, b] = [&straight, &paused]
            .map(|result| checkpoint_document_v1(&iteration_checkpoint_v1(result, index)));
        for member in [
            "state_sha256",
            "adam_step",
            "parameters",
            "first_moments",
            "second_moments",
        ] {
            assert_eq!(a[member], b[member], "iteration {index}: {member}");
        }
    }
}
