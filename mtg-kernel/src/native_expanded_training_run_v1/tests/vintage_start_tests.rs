//! The Vintage opening through the run driver
//! (`docs/design/vintage_training_start_v1.md`): the run file's own refusals,
//! and one tiny run that collects, updates, stops, goes on and whose stored
//! episodes replay to the same end.

use super::*;
use crate::expanded_deck_training_v1::flat_v9_conversion_v1::{
    write_flat_v9_portable_genesis_v1, FlatV9PortableGenesisRequestV1,
    V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
};
use crate::expanded_deck_training_v1::london_keep_offset_v1::LondonKeepOffsetV1;
use crate::expanded_deck_training_v1::tests::vintage_start_tests::{
    list, replay_stored_episode_v1, seed_with_powder_v1, stored_pregame_v1, vintage,
};
use crate::expanded_deck_training_v1::{ExpandedDeckListV1, PregameAdvantageV1};
use crate::native_flat_tensorizer_v9::{FEATURE_CONTRACT_DIGEST_V9, FEATURE_ENCODING_DIGEST_V9};
use crate::rl_session::pauper_london_v1::PauperOpeningV1;

const LURRUS: &str = "Lurrus of the Dream-Den";

/// `vintage_run_of` on two small decks. Seat zero has a companion.
fn vintage_run(
    label: &str,
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    NativeExpandedTrainingRunV1,
) {
    vintage_run_of(
        label,
        [
            list(
                "vintage-black",
                &[("Swamp", 36), ("Mox Jet", 4)],
                &[(LURRUS, 1), ("Dismember", 3), ("Grafdigger's Cage", 2)],
            ),
            list(
                "vintage-white",
                &[("Plains", 36), ("Mox Pearl", 4)],
                &[("Portable Hole", 2), ("Pithing Needle", 1)],
            ),
        ],
    )
}

/// Two updates of one self-play game each, from a fresh FlatV9 start with
/// random weights, with the terminal pregame advantage of the project's
/// London runs.
fn vintage_run_of(
    label: &str,
    lists: [ExpandedDeckListV1; 2],
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    NativeExpandedTrainingRunV1,
) {
    let (root, mut run) = real_two_iteration_config_v1(
        label,
        ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.9,
            entropy_coefficient: 0.0,
            pregame_advantage: PregameAdvantageV1::TerminalV1,
        },
        ExpandedUpdateBackendV1::Cpu,
    );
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
    for (index, iteration) in run.iterations.iter_mut().enumerate() {
        let mut episode = vintage(lists.clone());
        episode.id = format!("{label}-{index}");
        episode.seed = 2_026_122_500 + index as u64;
        episode.learner_seat = index as u8;
        episode.starting_player = index as u8;
        iteration.episodes[0].episode = episode;
    }
    (root, run)
}

#[test]
fn vintage_start_run_file_is_checked_before_any_game() {
    let (_root, run) = vintage_run("vintage-start-checks");
    run.validate_v1().unwrap();

    // The run file goes out and back in, and differs from the London v1 run
    // of the same games only in the opening's name.
    let text = serde_json::to_string(&run).unwrap();
    let read = NativeExpandedTrainingRunV1::from_json_v1(&text).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), text);
    let mut london = run.clone();
    for iteration in &mut london.iterations {
        iteration.episodes[0].episode.opening = Some(PauperOpeningV1::LondonV1);
    }
    london.validate_v1().unwrap();
    let london_text = serde_json::to_string(&london).unwrap();
    assert_eq!(text.matches(r#""opening":"vintage-london-v1""#).count(), 2);
    assert_eq!(
        text.replace(
            r#""opening":"vintage-london-v1""#,
            r#""opening":"london-v1""#
        ),
        london_text
    );
    assert_ne!(identity(&run).unwrap(), identity(&london).unwrap());

    // Two companions the deck allows, in the last game of the run.
    let mut two = run.clone();
    let lists = [
        list(
            "two",
            &[("Swamp", 40)],
            &[(LURRUS, 1), ("Lutri, the Spellchaser", 1)],
        ),
        list("other", &[("Plains", 40)], &[]),
    ];
    let episode = &mut two.iterations[1].episodes[0].episode;
    episode.registered = lists.clone();
    episode.selected = lists;
    let error = two.validate_v1().unwrap_err();
    assert!(error.contains("more than one companion"), "{error}");
    assert!(run_native_expanded_training_v1(&two, None).is_err());
    assert!(!two.output_directory.join("iterations").exists());
    for iteration in &mut two.iterations {
        iteration.episodes[0].episode.opening = Some(PauperOpeningV1::LondonV1);
    }
    two.validate_v1().unwrap();

    // One game of the run with another opening, or with none.
    for opening in [Some(PauperOpeningV1::LondonV1), None] {
        let mut mixed = run.clone();
        let episode = &mut mixed.iterations[1].episodes[0].episode;
        episode.opening = opening;
        if opening.is_none() {
            episode.mulligan_modes = None;
            episode.priority_windows = None;
        }
        let error = mixed.validate_v1().unwrap_err();
        assert!(error.contains("every episode of a run"), "{error}");
    }

    // The Cube flat contract is part of the opening.
    let mut plain = run.clone();
    plain.schema = SCHEMA.into();
    plain.cube_hand_profile = None;
    plain.hand_knowledge_by_name_v2 = false;
    for iteration in &mut plain.iterations {
        iteration.episodes[0].episode.hand_knowledge_by_name_v2 = false;
    }
    plain.validate_v1().unwrap();
    plain.iterations[1].episodes[0]
        .episode
        .cube_flat_action_contract = false;
    let error = plain.validate_v1().unwrap_err();
    assert!(
        error.contains("vintage-london-v1 requires cube_flat_action_contract"),
        "{error}"
    );
}

#[test]
fn vintage_start_run_collects_updates_stops_goes_on_and_replays() {
    let (_root, run) = vintage_run("vintage-start-run");
    let mut resumed = run.clone();
    resumed.output_directory = run.output_directory.with_extension("resumed");
    let straight = run_native_expanded_training_v1(&run, None).unwrap();
    assert_eq!(straight["complete"], true);
    let first = run_native_expanded_training_v1(&resumed, Some(1)).unwrap();
    assert_ne!(first["complete"], true);
    let second = run_native_expanded_training_v1(&resumed, None).unwrap();
    assert_eq!(second["complete"], true);
    for index in 0..2 {
        let [a, b] = [&straight, &second]
            .map(|result| checkpoint_document_v1(&iteration_checkpoint_v1(result, index)));
        for member in [
            "state_sha256",
            "adam_step",
            "parameters",
            "first_moments",
            "second_moments",
        ] {
            assert_eq!(a[member], b[member], "update {index}: {member}");
        }
        assert_eq!(a["adam_step"], index + 1);

        let receipt: PinnedFileV1 =
            serde_json::from_value(second["iterations"][index].clone()).unwrap();
        let receipt = read_pin(&receipt).unwrap();
        let collection = read_pin(&parse_pin(&receipt, "collection").unwrap()).unwrap();
        let stored: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        assert_eq!(stored.len(), 1);
        let mut episode = replay_stored_episode_v1(&stored[0]);
        // The run writes the opponent it assigned into the stored episode.
        assert!(episode.opponent.take().is_some());
        assert_eq!(episode, run.iterations[index].episodes[0].episode);
    }
}

/// Serum Powder decisions go through parallel collection, the stored files
/// and a prepared update, with the keep offset and the terminal pregame
/// advantage. The update counts every pregame decision of the learner, the
/// offers among them.
#[test]
fn vintage_start_run_learns_from_serum_powder_decisions() {
    let deck = |label: &str, land: &str| list(label, &[(land, 36), ("Serum Powder", 4)], &[]);
    let (_root, mut run) = vintage_run_of(
        "vintage-start-powder",
        [
            deck("powder-black", "Swamp"),
            deck("powder-white", "Plains"),
        ],
    );
    run.collection_workers = 2;
    run.preparation_workers = 2;
    for iteration in &mut run.iterations {
        let first = &mut iteration.episodes[0];
        first.episode.london_keep_offset = Some(LondonKeepOffsetV1::Scalar(2.5));
        let mut second = first.clone();
        second.episode.id.push_str("-other-seat");
        second.episode.seed += 1_000;
        second.episode.learner_seat ^= 1;
        iteration.episodes.push(second);
        for scheduled in &mut iteration.episodes {
            let episode = &mut scheduled.episode;
            episode.seed = seed_with_powder_v1(episode, episode.seed);
        }
    }
    let result = run_native_expanded_training_v1(&run, None).unwrap();
    assert_eq!(result["complete"], true);
    let mut used = 0;
    for index in 0..2 {
        let receipt: PinnedFileV1 =
            serde_json::from_value(result["iterations"][index].clone()).unwrap();
        let receipt = read_pin(&receipt).unwrap();
        let collection = read_pin(&parse_pin(&receipt, "collection").unwrap()).unwrap();
        let stored: Vec<PinnedFileV1> =
            serde_json::from_value(collection["trajectories"].clone()).unwrap();
        assert_eq!(stored.len(), 2);
        let mut pregame = 0;
        for pin in &stored {
            let learner = usize::from(replay_stored_episode_v1(pin).learner_seat);
            let found = stored_pregame_v1(pin);
            assert!(found.offers[learner] > 0, "update {index}: {found:?}");
            pregame += found.decisions[learner];
            used += found.used[learner];
        }
        let update = iteration_update_v1(&result, index);
        assert_eq!(update["pregame_advantage"]["mode"], "terminal_v1");
        assert_eq!(
            update["pregame_advantage"]["pregame_groups"], pregame,
            "update {index}"
        );
    }
    assert!(used > 0, "the learner never used a Serum Powder");
}
