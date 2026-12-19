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
