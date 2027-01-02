use super::*;
use crate::flat_policy_v2::FlatDecisionErrorV2;
use crate::rl_session::FlatActionDecisionSliceErrorV1;

const UVO: FlatDecisionErrorV2 = FlatDecisionErrorV2::UnsupportedVisibleObservation;
const ULA: FlatDecisionErrorV2 =
    FlatDecisionErrorV2::Action(FlatActionDecisionSliceErrorV1::UnsupportedLegalAction);

fn command_v1(eligible: &[&str], per_update: u32, union: u32) -> EncoderRefusalVoidsCommandV1 {
    EncoderRefusalVoidsCommandV1 {
        config: EncoderRefusalVoidsV1 {
            eligible_kinds: eligible.iter().map(|kind| (*kind).to_owned()).collect(),
            max_voided_slots_per_update: per_update,
            max_retry_affected_slots_per_update: union,
            max_run_void_fraction: 0.5,
            min_run_slots_for_fraction: 1_000,
        },
        context: EncoderRefusalVoidContextV1 {
            run_config_sha256: "ab".repeat(32),
            iteration: 0,
            prior_voided_slots: 0,
            prior_scheduled_slots: 0,
        },
    }
}

pub(in crate::expanded_deck_training_v1) fn both_kinds_v1() -> EncoderRefusalVoidsCommandV1 {
    command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 8, 8)
}

pub(in crate::expanded_deck_training_v1) struct FixtureV1 {
    pub(in crate::expanded_deck_training_v1) root: crate::test_temp_dir_v1::TempTestDir,
    pub(in crate::expanded_deck_training_v1) source: ExpandedModelSourceV1,
    pub(in crate::expanded_deck_training_v1) episodes: Vec<ExpandedEpisodeV1>,
}

/// A synthetic FlatV4 learner (self-play, learner seat 0) and `count`
/// Pauper episodes whose seeds start at `base_seed`; each test uses its own
/// seeds because the injections are process-wide.
pub(in crate::expanded_deck_training_v1) fn fixture_v1(
    label: &str,
    base_seed: u64,
    count: u64,
) -> FixtureV1 {
    let identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
    let root = crate::test_temp_dir_v1::TempTestDir::new_v1(label);
    let source_struct =
        fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
            &root.join("source"),
            identity,
            |_parameters| {},
        );
    let descriptor_path = root.join("descriptor.json");
    let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
    fs::write(&descriptor_path, &descriptor_bytes).unwrap();
    let source = ExpandedModelSourceV1 {
        play_import: PinnedFileV1 {
            path: descriptor_path.canonicalize().unwrap(),
            sha256: sha(&descriptor_bytes),
        },
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: identity.feature_encoding_digest.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    };
    let deck = |id: &str| {
        let registration =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
        let cards = registration.registered_configuration();
        ExpandedDeckListV1 {
            label: id.into(),
            mainboard: cards.mainboard().to_vec(),
            sideboard: cards.sideboard().to_vec(),
        }
    };
    let decks = [deck("Affinity"), deck("Terror")];
    let episodes = (0..count)
        .map(|index| ExpandedEpisodeV1 {
            id: format!("{label}-{index}"),
            seed: base_seed + index,
            starting_player: (index % 2) as u8,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: decks.clone(),
            selected: decks.clone(),
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            max_stack_objects: None,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            priority_windows: None,
            london_keep_offset: None,
            deck_format: None,
            cube_flat_action_contract: false,
            hand_knowledge_by_name_v2: false,
            flat_v9: false,
        })
        .collect();
    FixtureV1 {
        root,
        source,
        episodes,
    }
}

fn collect_v1(
    fixture: &FixtureV1,
    episodes: Vec<ExpandedEpisodeV1>,
    workers: usize,
    fraction: f32,
    voids: Option<EncoderRefusalVoidsCommandV1>,
    name: &str,
) -> Result<Value, String> {
    execute_v1(ExpandedTrainingCommandV1::CollectParallel {
        source: fixture.source.clone(),
        episodes,
        workers,
        max_non_natural_episode_fraction: fraction,
        collection_sampler: CollectionSamplerV1::Legacy,
        training_math: TrainingMathV1::PlatformLibm,
        ex1: None,
        record_envelope: Default::default(),
        trajectory_format: Default::default(),
        encoder_refusal_voids: voids,
        output_directory: fixture.root.join(name),
    })
}

fn read_json_v1<T: for<'de> Deserialize<'de>>(path: &Path) -> T {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn ledger_v1(directory: &Path) -> EncoderRefusalVoidLedgerV1 {
    read_json_v1(&directory.join(ENCODER_REFUSAL_VOID_LEDGER_FILE_V1))
}

fn strip_paths_v1(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| key != "path")
                .map(|(key, value)| (key, strip_paths_v1(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(strip_paths_v1).collect()),
        other => other,
    }
}

/// The deterministic artifacts of a collection directory: every file's
/// bytes, with `collection.json`'s timing and worker fields removed and the
/// pins' directory paths dropped from both final records.
fn deterministic_artifacts_v1(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let mut bytes = fs::read(&path).unwrap();
        if name == "collection.json" || name == COLLECTION_STOP_FILE_V1 {
            let mut value: Value = serde_json::from_slice(&bytes).unwrap();
            if let Some(object) = value.as_object_mut() {
                for key in [
                    "collection_elapsed_seconds",
                    "collection_initialization_seconds",
                    "collection_worker_timings",
                    "collection_workers_requested",
                    "collection_workers_started",
                    "collection_backend",
                ] {
                    object.remove(key);
                }
            }
            bytes = serde_json::to_vec(&strip_paths_v1(value)).unwrap();
        }
        files.insert(name, bytes);
    }
    files
}

fn trajectory_seed_v1(directory: &Path, slot: usize) -> u64 {
    let value: Value = read_json_v1(&directory.join(format!("episode-{slot:04}.json")));
    value["episode"]["seed"].as_u64().unwrap()
}

pub(in crate::expanded_deck_training_v1) fn void_at_v1(slot: usize) -> EncoderRefusalVoidEntryV1 {
    EncoderRefusalVoidEntryV1 {
        slot,
        attempt: 1,
        episode_id: format!("e{slot}"),
        scheduled_seed: 1,
        attempt_seed: 1,
        decks: ["a".into(), "b".into()],
        configuration_sha256: ["0".repeat(64), "0".repeat(64)],
        starting_player: 0,
        learner_seat: 0,
        outcome: VoidOutcomeV1::Retried,
        refusal: EncoderRefusalV1 {
            kind: "UnsupportedVisibleObservation".into(),
            eligible: true,
            text: "V4 actor-visible encoding: UnsupportedVisibleObservation".into(),
            step: 0,
            physical_decision_id: 0,
            substep_index: 0,
            decision_kind: "Surface".into(),
            acting_seat: 0,
            acting_is_learner: true,
            submitted_actions: 0,
            last_action_source: None,
            last_acting_seat: None,
            menu_cards: Vec::new(),
        },
    }
}

pub(in crate::expanded_deck_training_v1) fn halt_at_v1(slot: usize) -> NonNaturalLedgerEntryV1 {
    NonNaturalLedgerEntryV1 {
        slot,
        attempt: 1,
        episode_id: format!("e{slot}"),
        seed: 1,
        decks: ["a".into(), "b".into()],
        starting_player: 0,
        terminal_classification: TerminalClassificationV1::Halted,
        terminal_reason: "halted".into(),
        error_text: NON_NATURAL_ERROR_TEXT_V1.into(),
        step: 1,
        #[cfg(feature = "eternal-fixtures")]
        charge: None,
    }
}

// ---- Wire and validation ------------------------------------------------------

#[test]
fn void_config_validates_kinds_fractions_and_context() {
    assert!(both_kinds_v1().validate_v1().is_ok());
    assert!(command_v1(&["UnsupportedVisibleObservation"], 0, 0)
        .validate_v1()
        .is_ok());
    for kinds in [
        &[][..],
        &[
            "UnsupportedVisibleObservation",
            "Action(UnsupportedLegalAction)",
        ][..],
        &["ObservationContract"][..],
        &["Action(UnsupportedActionSemantic)"][..],
        &[
            "UnsupportedVisibleObservation",
            "UnsupportedVisibleObservation",
        ][..],
    ] {
        assert!(command_v1(kinds, 1, 1).validate_v1().is_err(), "{kinds:?}");
    }
    for fraction in [-0.1, 1.0, f64::NAN, f64::INFINITY] {
        let mut command = both_kinds_v1();
        command.config.max_run_void_fraction = fraction;
        assert!(command.validate_v1().is_err(), "{fraction}");
    }
    let mut command = both_kinds_v1();
    command.config.min_run_slots_for_fraction = 0;
    assert!(command.validate_v1().is_err());
    let mut command = both_kinds_v1();
    command.context.iteration = 2;
    assert!(
        command.validate_v1().is_err(),
        "priors are required after iteration 0"
    );
    command.context.prior_scheduled_slots = 32;
    command.context.prior_voided_slots = 33;
    assert!(command.validate_v1().is_err());
    command.context.prior_voided_slots = 1;
    assert!(command.validate_v1().is_ok());
    command.context.prior_scheduled_slots = u64::MAX;
    assert!(
        command.validate_v1().is_err(),
        "cumulative counts stay bounded"
    );
    command.context.prior_scheduled_slots = 32;
    command.context.run_config_sha256 = "AB".repeat(32);
    assert!(command.validate_v1().is_err());
}

#[test]
fn void_command_wire_round_trips_and_refuses_unknown_keys() {
    let value = serde_json::to_value(both_kinds_v1()).unwrap();
    let restored: EncoderRefusalVoidsCommandV1 = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(restored, both_kinds_v1());
    let mut extra = value.clone();
    extra["config"]["max_voided_fraction"] = json!(0.1);
    assert!(serde_json::from_value::<EncoderRefusalVoidsCommandV1>(extra).is_err());
    let mut extra = value;
    extra["context"]["surprise"] = json!(1);
    assert!(serde_json::from_value::<EncoderRefusalVoidsCommandV1>(extra).is_err());
}

#[test]
fn void_collection_refuses_ex1_reset_one_worker_and_bad_kinds() {
    let fixture = fixture_v1("t15-validate", 2_026_112_800, 2);
    assert!(validate_voiding_batch_v1(&fixture.episodes, true).is_err());
    assert!(validate_voiding_batch_v1(&fixture.episodes, false).is_ok());
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        1,
        0.0,
        Some(both_kinds_v1()),
        "one-worker",
    )
    .unwrap_err();
    assert!(error.contains("single collection worker"), "{error}");
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.0,
        Some(command_v1(&["ObservationContract"], 1, 1)),
        "bad-kind",
    )
    .unwrap_err();
    assert!(error.contains("not retry-eligible"), "{error}");
    assert!(!fixture.root.join("bad-kind").exists());
}

// ---- Caps -----------------------------------------------------------------------

#[test]
fn caps_are_separate_and_report_the_first_crossed() {
    let reason = |command: &EncoderRefusalVoidsCommandV1,
                  voids: &[EncoderRefusalVoidEntryV1],
                  halts: &[NonNaturalLedgerEntryV1],
                  fraction: f32| {
        collection_stop_v1(command, 16, &BTreeMap::new(), voids, halts, fraction)
            .map(|(reason, _, _)| reason)
    };
    let command = command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 1, 2);
    // One voided slot (its two attempts count once) and one halted slot.
    let mut second = void_at_v1(3);
    second.attempt = 2;
    let voids = [void_at_v1(3), second];
    assert_eq!(reason(&command, &voids, &[halt_at_v1(5)], 0.0625), None);
    // Per-update voided slots: two distinct slots exceed 1.
    assert_eq!(
        reason(&command, &[void_at_v1(3), void_at_v1(4)], &[], 0.0),
        Some(CollectionStopReasonV1::PerUpdateCap)
    );
    // Zero allowed (M3 below N = 16): any void stops.
    let zero = command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 0, 2);
    assert_eq!(
        reason(&zero, &[void_at_v1(3)], &[], 0.0),
        Some(CollectionStopReasonV1::PerUpdateCap)
    );
    // Union: one voided and two halted slots are three, above 2; the same
    // slot in both ledgers counts once.
    assert_eq!(
        reason(
            &command,
            &[void_at_v1(3)],
            &[halt_at_v1(4), halt_at_v1(5)],
            0.5
        ),
        Some(CollectionStopReasonV1::RetryAffectedUnionCap)
    );
    assert_eq!(
        reason(
            &command,
            &[void_at_v1(3)],
            &[halt_at_v1(3), halt_at_v1(5)],
            0.5
        ),
        None
    );
    // The legacy non-natural fraction keeps its own meaning.
    assert_eq!(
        reason(&command, &[], &[halt_at_v1(4), halt_at_v1(5)], 0.0625),
        Some(CollectionStopReasonV1::NonNaturalCap)
    );
    // Run fraction: strict, cumulative, only after the declared minimum.
    let mut run = command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 4, 4);
    run.config.max_run_void_fraction = 0.005;
    run.config.min_run_slots_for_fraction = 2_000;
    run.context = EncoderRefusalVoidContextV1 {
        run_config_sha256: "cd".repeat(32),
        iteration: 120,
        prior_voided_slots: 9,
        prior_scheduled_slots: 1_920,
    };
    // 1,936 scheduled: below the minimum, never checked.
    assert_eq!(reason(&run, &[void_at_v1(1)], &[], 0.0), None);
    // 2,000 scheduled and 10 voided: 0.005 is not above 0.005.
    run.context.prior_scheduled_slots = 1_984;
    assert_eq!(reason(&run, &[void_at_v1(1)], &[], 0.0), None);
    // 11 voided: above.
    assert_eq!(
        reason(&run, &[void_at_v1(1), void_at_v1(2)], &[], 0.0),
        Some(CollectionStopReasonV1::RunCap)
    );
    // A failing slot is reported before any cap, lowest slot first.
    let failures = BTreeMap::from([
        (
            7,
            SlotFailureV1 {
                reason: CollectionStopReasonV1::OtherFatal,
                text: "seven".into(),
            },
        ),
        (
            2,
            SlotFailureV1 {
                reason: CollectionStopReasonV1::RetryExhausted,
                text: "two".into(),
            },
        ),
    ]);
    assert_eq!(
        collection_stop_v1(
            &command,
            16,
            &failures,
            &[void_at_v1(3), void_at_v1(4)],
            &[],
            0.0
        ),
        Some((
            CollectionStopReasonV1::RetryExhausted,
            Some(2),
            "two".into()
        ))
    );
}

// ---- Collection -----------------------------------------------------------------

fn observed_attempt_v1(
    handle: &m3_progress_v1::Attempt,
    scheduled: &ExpandedEpisodeV1,
    slot: usize,
    attempt: u32,
    end: m3_progress_v1::End,
) -> m3_progress_v1::Sample {
    assert_eq!(
        handle.game,
        m3_progress_v1::Game {
            update: 37,
            pair_index: slot / 2,
            slot,
            episode_id: scheduled.id.clone(),
            scheduled_seed: scheduled.seed,
        }
    );
    let seed = if attempt == 1 {
        scheduled.seed
    } else {
        derived_retry_seed_v1(&scheduled.id, scheduled.seed, attempt - 1)
    };
    assert_eq!((handle.attempt, handle.attempt_seed), (attempt, seed));
    let sample = handle.sample(std::time::Instant::now());
    assert_eq!(sample.end, Some(end));
    sample
}

/// Replay the stored choices against their pre-step menus. The trajectory
/// contains the selected index and actor, but no last-action source.
fn replay_submissions_v1(trajectory: &ExpandedTrajectoryV1) -> Vec<(Option<String>, u8)> {
    let mut session = episode_session_for_test_v1(&trajectory.episode).unwrap();
    let mut submissions = Vec::new();
    for row in &trajectory.decisions {
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("trajectory outlasted the session");
        };
        assert_eq!(row.step, session.policy_step_count());
        assert_eq!(row.physical_decision_id, session.physical_decision_count());
        assert_eq!(row.actor, seat(d.acting_player));
        let source = session.current_action_source_card_v1(row.selected);
        submissions.push((source.and_then(card_name_v1), row.actor));
        session.step(d.episode_id, d.step, row.selected).unwrap();
    }
    assert_eq!(
        session.policy_step_count(),
        trajectory.terminal.policy_step_count
    );
    assert_eq!(
        session.physical_decision_count(),
        trajectory.terminal.physical_decision_count
    );
    submissions
}

#[test]
fn m3_observes_the_serial_control_and_both_parallel_retry_paths() {
    use m3_progress_v1::{channel, End};

    let fixture = fixture_v1("m3-collector", 2_026_121_900, 2);
    let sibling = &fixture.episodes[0];
    let game = &fixture.episodes[1];
    // Serial control for the original deal. Both parallel collectors below
    // discard this natural trajectory after the test-only conversion.
    let baseline = fixture.root.join("serial");
    let (observer, starts) = channel(37);
    let command = ExpandedTrainingCommandV1::Collect {
        source: fixture.source.clone(),
        episodes: vec![game.clone()],
        max_non_natural_episode_fraction: 0.0,
        collection_sampler: CollectionSamplerV1::Legacy,
        training_math: TrainingMathV1::PlatformLibm,
        ex1: None,
        output_directory: baseline.clone(),
    };
    execute_command_v1(command, None, None, false, false, Some(observer)).unwrap();
    let original: ExpandedTrajectoryV1 = read_json_v1(&baseline.join("episode-0000.json"));
    assert_eq!(&original.episode, game);
    let original_actions = replay_submissions_v1(&original);
    let serial = observed_attempt_v1(&starts.try_recv().unwrap(), game, 0, 1, End::Natural);
    assert_eq!(
        serial.physical_decisions,
        original.terminal.physical_decision_count
    );
    assert_eq!(serial.last_submission(), original_actions.last().cloned());
    assert!(starts.try_recv().is_err());

    let parallel = |name: &str, typed: bool| {
        let directory = fixture.root.join(name);
        let command = ExpandedTrainingCommandV1::CollectParallel {
            source: fixture.source.clone(),
            episodes: fixture.episodes.clone(),
            workers: 2,
            max_non_natural_episode_fraction: 0.5,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: typed.then(both_kinds_v1),
            output_directory: directory.clone(),
        };
        let (observer, starts) = channel(37);
        set_force_non_natural_seeds_for_test_v1([game.seed]);
        let result =
            execute_command_v1(command, None, None, false, false, Some(observer)).map(|_| ());
        clear_force_non_natural_seeds_for_test_v1([game.seed]);
        if typed {
            let error = result.expect_err("the sibling retry must panic");
            assert!(error.contains("injected collection panic"), "{error}");
        } else {
            result.unwrap();
        }
        // Keep per-game start order, without assuming which worker won dispatch.
        let (others, attempts): (Vec<_>, Vec<_>) =
            starts.try_iter().partition(|h| h.game.slot == 0);
        assert_eq!(attempts.len(), 2);
        let first = observed_attempt_v1(&attempts[0], game, 1, 1, End::NonNatural);
        let second = observed_attempt_v1(&attempts[1], game, 1, 2, End::Natural);
        let halts: NonNaturalLedgerV1 = read_json_v1(&directory.join("non-natural.json"));
        assert_eq!(halts.entries.len(), 1);
        let halt = &halts.entries[0];
        assert_eq!((halt.slot, halt.attempt, halt.seed), (1, 1, game.seed));
        assert_eq!(halt.episode_id, game.id);
        assert_eq!(
            halt.terminal_classification,
            original.terminal.terminal_classification
        );
        assert_eq!(halt.step, original.terminal.policy_step_count);
        assert_eq!(first.physical_decisions, serial.physical_decisions);
        assert_eq!(first.last_submission(), serial.last_submission());
        let retry: ExpandedTrajectoryV1 = read_json_v1(&directory.join("episode-0001.json"));
        assert_eq!(retry.episode.id, game.id);
        assert_eq!(retry.episode.seed, attempts[1].attempt_seed);
        assert_eq!(
            second.physical_decisions,
            retry.terminal.physical_decision_count
        );
        assert_eq!(
            second.last_submission(),
            replay_submissions_v1(&retry).last().cloned()
        );
        (others, retry.terminal)
    };

    let (starts, retry) = parallel("ordinary", false);
    assert_eq!(starts.len(), 1);
    let other = observed_attempt_v1(&starts[0], sibling, 0, 1, End::Natural);
    let played: ExpandedTrajectoryV1 =
        read_json_v1(&fixture.root.join("ordinary/episode-0000.json"));
    assert_eq!(&played.episode, sibling);
    let actions = replay_submissions_v1(&played);
    assert_eq!(
        other.physical_decisions,
        played.terminal.physical_decision_count
    );
    assert_eq!(other.last_submission(), actions.last().cloned());
    assert!(
        [&original.terminal, &retry, &played.terminal]
            .iter()
            .any(|t| t.physical_decision_count < t.policy_step_count),
        "the fixture must distinguish physical decisions from policy steps"
    );

    // Refuse immediately after an actual sourced action, then panic on its
    // retry. The other slot must still retain both its halt and its success.
    let index = actions
        .windows(2)
        .position(|pair| pair[0].0.is_some())
        .expect("a sourced submission before the last decision");
    let refused = &played.decisions[index + 1];
    inject_refusal_for_test_v1(sibling.seed, refused.step, UVO);
    inject_panic_for_test_v1(derived_retry_seed_v1(&sibling.id, sibling.seed, 1));
    let (starts, _) = parallel("typed", true);
    assert_eq!(starts.len(), 2);
    let failed = observed_attempt_v1(&starts[0], sibling, 0, 1, End::EncoderRefusal);
    let panicked = observed_attempt_v1(&starts[1], sibling, 0, 2, End::Panicked);
    let ledger = ledger_v1(&fixture.root.join("typed"));
    assert_eq!(ledger.entries.len(), 1);
    let entry = &ledger.entries[0];
    assert_eq!(
        (entry.slot, entry.attempt, entry.attempt_seed),
        (0, 1, sibling.seed)
    );
    assert_eq!(entry.outcome, VoidOutcomeV1::Retried);
    assert_eq!(entry.refusal.step, refused.step);
    assert_eq!(entry.refusal.submitted_actions, refused.step);
    assert_eq!(
        entry.refusal.physical_decision_id,
        refused.physical_decision_id
    );
    assert_eq!(failed.physical_decisions, refused.physical_decision_id);
    assert_eq!(failed.last_submission(), Some(actions[index].clone()));
    assert_eq!(entry.refusal.last_action_source, actions[index].0);
    assert_eq!(entry.refusal.last_acting_seat, Some(actions[index].1));
    assert_eq!(panicked.physical_decisions, 0);
    assert_eq!(panicked.last_submission(), None);
}

#[test]
fn m3_reversed_dispatch_keeps_saved_slots_on_a_reused_worker() {
    let fixture = fixture_v1("m3-dispatch", 2_026_121_910, 2);
    let episodes = &fixture.episodes;
    let (policy, identity, _) =
        load_collection_policy_and_identity_v1(&fixture.source, None).unwrap();
    let learner = ExpandedSeatBehaviorV1 {
        source: fixture.source.clone(),
        identity,
    };
    // Slot 1 retries once. Both slots then hit an unlisted refusal before
    // submitting anything. One context makes the reversed dispatch exact.
    let config = command_v1(&["UnsupportedVisibleObservation"], 8, 8).config;
    let first = &episodes[1];
    inject_refusal_for_test_v1(first.seed, 0, UVO);
    inject_refusal_for_test_v1(derived_retry_seed_v1(&first.id, first.seed, 1), 0, ULA);
    inject_refusal_for_test_v1(episodes[0].seed, 0, ULA);
    let (observer, starts) = m3_progress_v1::channel(37);
    let (results, _) = phase1_parallel_collection::ordered_parallel_jobs_scheduled_v1(
        vec![policy],
        &[1, 0],
        |policy, slot| {
            let out = collect_slot_voiding_v1(
                policy,
                &learner,
                None,
                &episodes[slot],
                slot,
                0.0,
                &config,
                false,
                Some(&observer),
            );
            assert_eq!(
                out.result.unwrap_err().reason,
                CollectionStopReasonV1::FatalRefusal
            );
            Ok(out.voids)
        },
        |_, _| {},
    )
    .unwrap();
    assert_eq!(results[0].len(), 1);
    assert_eq!(results[1].len(), 2);
    for (slot, n) in [(1, 1), (1, 2), (0, 1)] {
        let handle = starts.try_recv().unwrap();
        let sample = observed_attempt_v1(
            &handle,
            &episodes[slot],
            slot,
            n,
            m3_progress_v1::End::EncoderRefusal,
        );
        let entry = &results[slot][n as usize - 1];
        assert_eq!(
            (entry.slot, entry.attempt_seed),
            (slot, handle.attempt_seed)
        );
        assert_eq!(sample.physical_decisions, 0);
        assert_eq!(sample.last_submission(), None);
    }
    assert!(starts.try_recv().is_err());
}

/// An eligible refusal on slot 1's first attempt is voided and retried on
/// the derived seed, slot 2 refuses at its first decision; each retried game
/// equals its derived-seed game on a fresh collection, and every
/// deterministic artifact is the same at 2, 3 and 4 workers.
#[test]
fn eligible_refusal_is_voided_retried_and_worker_invariant() {
    let fixture = fixture_v1("t15-eligible", 2_026_112_810, 4);
    let scheduled = fixture.episodes[1].seed;
    inject_refusal_for_test_v1(scheduled, 3, UVO);
    inject_refusal_for_test_v1(fixture.episodes[2].seed, 0, ULA);
    let mut artifacts = Vec::new();
    for workers in [2, 3, 4] {
        let name = format!("w{workers}");
        let result = collect_v1(
            &fixture,
            fixture.episodes.clone(),
            workers,
            0.0,
            Some(both_kinds_v1()),
            &name,
        )
        .unwrap();
        assert_eq!(result["encoder_refusal_attempts"], 2);
        let summary = &result["encoder_refusal_void_summary"];
        assert_eq!(summary["voided_slots"], json!([1, 2]));
        assert_eq!(summary["retry_affected_union_slots"], json!([1, 2]));
        assert_eq!(
            summary["by_kind"]["UnsupportedVisibleObservation"]["voided_slots"],
            1
        );
        assert_eq!(
            summary["by_kind"]["Action(UnsupportedLegalAction)"]["attempts"],
            1
        );
        assert_eq!(summary["by_acting_role"]["learner"]["scheduled_slots"], 4);
        assert_eq!(
            summary["by_kind"]["UnsupportedVisibleObservation"]["scheduled_slots"],
            4
        );
        let seats = &summary["by_acting_seat"];
        assert_eq!(
            seats["0"]["voided_slots"].as_u64().unwrap()
                + seats["1"]["voided_slots"].as_u64().unwrap(),
            2
        );
        // The first-decision refusal has no charged card.
        assert!(
            summary["by_charged_card"]["(none)"]["voided_slots"]
                .as_u64()
                .unwrap()
                >= 1
        );
        assert_eq!(summary["by_charged_card"]["(none)"]["scheduled_slots"], 4);
        let deck_cards = summary["by_deck_card"].as_object().unwrap();
        assert!(!deck_cards.is_empty());
        for rate in deck_cards.values() {
            assert_eq!(rate["voided_slots"], 2);
            assert_eq!(rate["scheduled_slots"], 4);
        }
        artifacts.push(deterministic_artifacts_v1(&fixture.root.join(&name)));
    }
    assert_eq!(artifacts[0], artifacts[1]);
    assert_eq!(artifacts[0], artifacts[2]);
    let directory = fixture.root.join("w2");
    let ledger = ledger_v1(&directory);
    assert_eq!(ledger.entries.len(), 2);
    let first = &ledger.entries[0];
    assert_eq!((first.slot, first.attempt), (1, 1));
    assert_eq!(first.outcome, VoidOutcomeV1::Retried);
    assert_eq!(first.attempt_seed, scheduled);
    assert_eq!(first.refusal.kind, "UnsupportedVisibleObservation");
    assert!(first.refusal.eligible);
    assert_eq!(first.refusal.step, 3);
    assert_eq!(first.refusal.submitted_actions, 3);
    assert!(first.refusal.last_acting_seat.is_some());
    assert!(first
        .refusal
        .text
        .starts_with("V4 actor-visible encoding: UnsupportedVisibleObservation; decision="));
    let opening = &ledger.entries[1];
    assert_eq!(opening.refusal.kind, "Action(UnsupportedLegalAction)");
    assert_eq!(opening.refusal.submitted_actions, 0);
    assert_eq!(opening.refusal.last_action_source, None);
    assert_eq!(opening.refusal.last_acting_seat, None);
    let derived = derived_retry_seed_v1(&fixture.episodes[1].id, scheduled, 1);
    assert_eq!(trajectory_seed_v1(&directory, 1), derived);
    assert_eq!(trajectory_seed_v1(&directory, 0), fixture.episodes[0].seed);
    // No residue: the retried slots equal their derived-seed games collected
    // without any refusal.
    let mut direct = fixture.episodes.clone();
    direct[1].seed = derived;
    direct[2].seed = derived_retry_seed_v1(&fixture.episodes[2].id, fixture.episodes[2].seed, 1);
    collect_v1(&fixture, direct, 2, 0.0, None, "direct").unwrap();
    for slot in [1, 2] {
        let name = format!("episode-{slot:04}.json");
        assert_eq!(
            fs::read(directory.join(&name)).unwrap(),
            fs::read(fixture.root.join("direct").join(&name)).unwrap(),
            "slot {slot}"
        );
    }
    // The update side accepts the published seeds.
    let receipt: Value = read_json_v1(&directory.join("collection.json"));
    let void_pin: PinnedFileV1 =
        serde_json::from_value(receipt["encoder_refusal_void_ledger"].clone()).unwrap();
    let overrides = voided_retry_seed_overrides_v1(
        &void_pin,
        2,
        None,
        &both_kinds_v1().config.eligible_kinds,
        &fixture.episodes,
    )
    .unwrap();
    assert_eq!(overrides[0], None);
    assert_eq!(overrides[1], Some(derived));
    assert_eq!(overrides[3], None);
}

#[test]
fn clean_update_keeps_card_exposure_in_aggregate_denominators() {
    let fixture = fixture_v1("t15-clean-exposure", 2_026_112_950, 3);
    let command = both_kinds_v1();
    let clean = void_summary_v1(&command, &fixture.episodes[..2], &[], &[]).unwrap();
    let card = clean["by_deck_card"]
        .as_object()
        .unwrap()
        .iter()
        .find(|(_, rate)| rate["scheduled_slots"] == 2)
        .map(|(name, _)| name)
        .expect("the first two episodes share their decks");
    let affected_episode = &fixture.episodes[2..];
    inject_refusal_for_test_v1(affected_episode[0].seed, 0, UVO);
    let affected = collect_v1(
        &fixture,
        affected_episode.to_vec(),
        2,
        0.5,
        Some(command),
        "affected",
    )
    .unwrap();
    let affected = &affected["encoder_refusal_void_summary"]["by_deck_card"][card];
    assert_eq!(clean["by_deck_card"][card]["voided_slots"], 0);
    assert_eq!(affected["voided_slots"], 1);
    assert_eq!(
        clean["by_deck_card"][card]["scheduled_slots"]
            .as_u64()
            .unwrap()
            + affected["scheduled_slots"].as_u64().unwrap(),
        3
    );
}

/// Slot 2 halts non-naturally at attempt 1 and is refused at attempt 2;
/// attempt 3 uses the chain's third seed. Each entry sits in its own ledger,
/// the union verifier accepts them, and the slot counts once in the union.
#[test]
fn mixed_non_natural_and_refusal_share_one_attempt_chain() {
    let fixture = fixture_v1("t15-mixed", 2_026_112_820, 4);
    let episode = fixture.episodes[2].clone();
    let second = derived_retry_seed_v1(&episode.id, episode.seed, 1);
    let third = derived_retry_seed_v1(&episode.id, episode.seed, 2);
    set_force_non_natural_seeds_for_test_v1([episode.seed]);
    inject_refusal_for_test_v1(second, 2, UVO);
    let result = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.5,
        Some(both_kinds_v1()),
        "mixed",
    );
    clear_force_non_natural_seeds_for_test_v1([episode.seed]);
    let result = result.unwrap();
    let directory = fixture.root.join("mixed");
    assert_eq!(trajectory_seed_v1(&directory, 2), third);
    let voids = ledger_v1(&directory);
    assert_eq!(voids.entries.len(), 1);
    assert_eq!((voids.entries[0].slot, voids.entries[0].attempt), (2, 2));
    assert_eq!(voids.entries[0].attempt_seed, second);
    let halts: NonNaturalLedgerV1 = read_json_v1(&directory.join("non-natural.json"));
    assert_eq!(halts.entries.len(), 1);
    assert_eq!((halts.entries[0].slot, halts.entries[0].attempt), (2, 1));
    let summary = &result["encoder_refusal_void_summary"];
    assert_eq!(summary["voided_slots"], json!([2]));
    assert_eq!(summary["non_natural_slots"], json!([2]));
    assert_eq!(summary["retry_affected_union_slots"], json!([2]));
    let void_pin: PinnedFileV1 =
        serde_json::from_value(result["encoder_refusal_void_ledger"].clone()).unwrap();
    let halt_pin: PinnedFileV1 =
        serde_json::from_value(result["non_natural_ledger"].clone()).unwrap();
    let kinds = both_kinds_v1().config.eligible_kinds;
    let overrides =
        voided_retry_seed_overrides_v1(&void_pin, 1, Some(&halt_pin), &kinds, &fixture.episodes)
            .unwrap();
    assert_eq!(overrides[2], Some(third));
    // The legacy verifier over the non-natural ledger alone expects the
    // second seed; with a void pin the union verifier is the one that applies.
    assert_eq!(
        ledgered_retry_seed_overrides_v1(&halt_pin, &fixture.episodes).unwrap()[2],
        Some(second)
    );
    // A count mismatch, or a run that does not list the kind, is refused.
    assert!(voided_retry_seed_overrides_v1(
        &void_pin,
        2,
        Some(&halt_pin),
        &kinds,
        &fixture.episodes
    )
    .is_err());
    assert!(voided_retry_seed_overrides_v1(
        &void_pin,
        1,
        Some(&halt_pin),
        &["Action(UnsupportedLegalAction)".to_owned()],
        &fixture.episodes
    )
    .is_err());
    // Without the void ledger, the attempt chain has a gap at attempt 2.
    let (empty_pin, _) = write_void_ledger_v1(&fixture, "empty-voids", Vec::new());
    let mut with_third = halts.clone();
    with_third.entries.push(NonNaturalLedgerEntryV1 {
        attempt: 3,
        seed: third,
        ..halts.entries[0].clone()
    });
    let (third_pin, _) = write_halt_ledger_v1(&fixture, "gap-halts", with_third);
    assert!(voided_retry_seed_overrides_v1(
        &empty_pin,
        0,
        Some(&third_pin),
        &kinds,
        &fixture.episodes
    )
    .is_err());
}

/// One slot exhausts its three attempts on eligible refusals, one is refused
/// with a fatal kind and one panics. Every slot still runs, the stop names
/// the lowest failing slot, and the ledgers, stop record and published
/// episodes are byte-equal at 2, 3 and 4 workers.
#[test]
fn exhaustion_fatal_kind_and_panic_stop_deterministically() {
    let fixture = fixture_v1("t15-stop", 2_026_112_830, 6);
    let exhausted = fixture.episodes[1].clone();
    inject_refusal_for_test_v1(exhausted.seed, 1, UVO);
    for retry in 1..=2 {
        inject_refusal_for_test_v1(
            derived_retry_seed_v1(&exhausted.id, exhausted.seed, retry),
            1,
            ULA,
        );
    }
    inject_refusal_for_test_v1(
        fixture.episodes[2].seed,
        4,
        FlatDecisionErrorV2::Action(FlatActionDecisionSliceErrorV1::CorruptCurrentBinding),
    );
    inject_panic_for_test_v1(fixture.episodes[3].seed);
    // Slot 4 is voided at attempt 1 and panics at attempt 2: its first entry
    // is kept.
    let later_panic = fixture.episodes[4].clone();
    inject_refusal_for_test_v1(later_panic.seed, 2, UVO);
    inject_panic_for_test_v1(derived_retry_seed_v1(&later_panic.id, later_panic.seed, 1));
    let mut artifacts = Vec::new();
    for workers in [2, 3, 4] {
        let name = format!("w{workers}");
        let error = collect_v1(
            &fixture,
            fixture.episodes.clone(),
            workers,
            0.0,
            Some(both_kinds_v1()),
            &name,
        )
        .unwrap_err();
        assert!(
            error.starts_with("V4 actor-visible encoding: Action(UnsupportedLegalAction)"),
            "{error}"
        );
        let directory = fixture.root.join(&name);
        assert!(!directory.join("collection.json").exists());
        let stop: Value = read_json_v1(&directory.join(COLLECTION_STOP_FILE_V1));
        assert_eq!(stop["schema"], COLLECTION_STOP_SCHEMA_V1);
        assert_eq!(stop["reason"], "retry_exhausted");
        assert_eq!(stop["failing_slot"], 1);
        // The slots after the failing ones still ran.
        assert!(directory.join("episode-0005.json").exists());
        assert!(!directory.join("episode-0004.json").exists());
        assert_eq!(stop["counts"]["voided_slots"], json!([1, 4]));
        assert_eq!(stop["counts"]["refused_slots"], json!([1, 2, 4]));
        assert!(directory.join("episode-0000.json").exists());
        artifacts.push(deterministic_artifacts_v1(&directory));
    }
    assert_eq!(artifacts[0], artifacts[1]);
    assert_eq!(artifacts[0], artifacts[2]);
    let ledger = ledger_v1(&fixture.root.join("w2"));
    let outcomes: Vec<_> = ledger
        .entries
        .iter()
        .map(|entry| {
            (
                entry.slot,
                entry.attempt,
                entry.outcome,
                entry.refusal.kind.as_str(),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        [
            (
                1,
                1,
                VoidOutcomeV1::Retried,
                "UnsupportedVisibleObservation"
            ),
            (
                1,
                2,
                VoidOutcomeV1::Retried,
                "Action(UnsupportedLegalAction)"
            ),
            (
                1,
                3,
                VoidOutcomeV1::Exhausted,
                "Action(UnsupportedLegalAction)"
            ),
            (2, 1, VoidOutcomeV1::Fatal, "Action(CorruptCurrentBinding)"),
            (
                4,
                1,
                VoidOutcomeV1::Retried,
                "UnsupportedVisibleObservation"
            ),
        ]
    );
    assert!(!ledger.entries[3].refusal.eligible);
}

/// An eligible-by-table kind the run does not list is fatal, and so is a
/// ruled-fatal observation kind.
#[test]
fn unlisted_and_fatal_kinds_stop_the_collection() {
    let fixture = fixture_v1("t15-unlisted", 2_026_112_840, 2);
    inject_refusal_for_test_v1(fixture.episodes[0].seed, 2, ULA);
    let only_observation = command_v1(&["UnsupportedVisibleObservation"], 2, 2);
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.0,
        Some(only_observation),
        "unlisted",
    )
    .unwrap_err();
    assert!(error.contains("Action(UnsupportedLegalAction)"), "{error}");
    let directory = fixture.root.join("unlisted");
    let stop: Value = read_json_v1(&directory.join(COLLECTION_STOP_FILE_V1));
    assert_eq!(stop["reason"], "fatal_refusal");
    let entry = &ledger_v1(&directory).entries[0];
    assert_eq!(entry.outcome, VoidOutcomeV1::Fatal);
    assert!(entry.refusal.eligible, "eligible by the table, not listed");

    let fixture = fixture_v1("t15-observation", 2_026_112_845, 2);
    inject_refusal_for_test_v1(
        fixture.episodes[1].seed,
        2,
        FlatDecisionErrorV2::ObservationContract,
    );
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.0,
        Some(both_kinds_v1()),
        "observation",
    )
    .unwrap_err();
    assert!(error.contains("ObservationContract"), "{error}");
}

/// Cap 1 with two voided slots: both ledgers and the stop record are
/// written, and there is no collection receipt.
#[test]
fn per_update_cap_stops_after_the_ledgers() {
    let fixture = fixture_v1("t15-cap", 2_026_112_850, 3);
    inject_refusal_for_test_v1(fixture.episodes[0].seed, 1, UVO);
    inject_refusal_for_test_v1(fixture.episodes[2].seed, 1, UVO);
    let command = command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 1, 4);
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.25,
        Some(command),
        "capped",
    )
    .unwrap_err();
    assert!(error.contains("max_voided_slots_per_update 1"), "{error}");
    let directory = fixture.root.join("capped");
    assert!(directory.join(ENCODER_REFUSAL_VOID_LEDGER_FILE_V1).exists());
    assert!(directory.join("non-natural.json").exists());
    assert!(!directory.join("collection.json").exists());
    let stop: Value = read_json_v1(&directory.join(COLLECTION_STOP_FILE_V1));
    assert_eq!(stop["reason"], "per_update_cap");
    assert_eq!(stop["counts"]["voided_slots"], json!([0, 2]));
    assert_eq!(stop["run_config_sha256"], "ab".repeat(32));

    // The same batch within the per-update caps crosses the run fraction:
    // 2 voided of 103 scheduled is above 0.01 once 100 slots are past.
    let mut run = command_v1(&RETRY_ELIGIBLE_ENCODER_REFUSAL_KINDS_V1, 4, 4);
    run.config.max_run_void_fraction = 0.01;
    run.config.min_run_slots_for_fraction = 100;
    run.context.iteration = 1;
    run.context.prior_scheduled_slots = 100;
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.25,
        Some(run.clone()),
        "run-capped",
    )
    .unwrap_err();
    assert!(error.contains("max_run_void_fraction 0.01"), "{error}");
    let stop: Value = read_json_v1(
        &fixture
            .root
            .join("run-capped")
            .join(COLLECTION_STOP_FILE_V1),
    );
    assert_eq!(stop["reason"], "run_cap");
    assert!(!fixture.root.join("run-capped/collection.json").exists());
    // Below the declared minimum the run fraction is not checked.
    run.config.min_run_slots_for_fraction = 104;
    collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.25,
        Some(run),
        "below-minimum",
    )
    .unwrap();
}

/// A process killed between the ledgers and the final record leaves the
/// ledgers and neither final file; collecting again reaches the same ledger
/// and publishes.
#[test]
fn ledgers_are_published_before_the_final_record() {
    let fixture = fixture_v1("t15-boundary", 2_026_112_860, 2);
    inject_refusal_for_test_v1(fixture.episodes[1].seed, 2, UVO);
    let killed = fixture.root.join("killed");
    inject_failure_after_ledgers_for_test_v1(&killed);
    let error = collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.0,
        Some(both_kinds_v1()),
        "killed",
    )
    .unwrap_err();
    assert_eq!(error, "injected failure after the ledgers");
    assert!(killed.join(ENCODER_REFUSAL_VOID_LEDGER_FILE_V1).exists());
    assert!(!killed.join("collection.json").exists());
    assert!(!killed.join(COLLECTION_STOP_FILE_V1).exists());
    collect_v1(
        &fixture,
        fixture.episodes.clone(),
        2,
        0.0,
        Some(both_kinds_v1()),
        "rerun",
    )
    .unwrap();
    let rerun = fixture.root.join("rerun");
    assert_eq!(
        fs::read(killed.join(ENCODER_REFUSAL_VOID_LEDGER_FILE_V1)).unwrap(),
        fs::read(rerun.join(ENCODER_REFUSAL_VOID_LEDGER_FILE_V1)).unwrap()
    );
    assert!(rerun.join("collection.json").exists());
}

// ---- Update-side verifier -------------------------------------------------------

fn write_void_ledger_v1(
    fixture: &FixtureV1,
    name: &str,
    entries: Vec<EncoderRefusalVoidEntryV1>,
) -> (PinnedFileV1, u64) {
    let count = entries.len() as u64;
    let path = fixture.root.join(format!("{name}.json"));
    let bytes = serde_json::to_vec(&EncoderRefusalVoidLedgerV1 {
        schema: ENCODER_REFUSAL_VOID_LEDGER_SCHEMA_V1.into(),
        entries,
    })
    .unwrap();
    fs::write(&path, &bytes).unwrap();
    (
        PinnedFileV1 {
            path,
            sha256: sha(&bytes),
        },
        count,
    )
}

fn write_halt_ledger_v1(
    fixture: &FixtureV1,
    name: &str,
    ledger: NonNaturalLedgerV1,
) -> (PinnedFileV1, u64) {
    let count = ledger.entries.len() as u64;
    let path = fixture.root.join(format!("{name}.json"));
    let bytes = serde_json::to_vec(&ledger).unwrap();
    fs::write(&path, &bytes).unwrap();
    (
        PinnedFileV1 {
            path,
            sha256: sha(&bytes),
        },
        count,
    )
}

/// The scheduled game in `slot` halted after one policy step.
#[cfg(feature = "eternal-fixtures")]
fn scheduled_halt_v1(fixture: &FixtureV1, slot: usize) -> NonNaturalLedgerEntryV1 {
    let episode = &fixture.episodes[slot];
    NonNaturalLedgerEntryV1 {
        episode_id: episode.id.clone(),
        seed: episode.seed,
        starting_player: episode.starting_player,
        decks: episode.selected.each_ref().map(|deck| deck.label.clone()),
        ..halt_at_v1(slot)
    }
}

/// A by-name run charges every halt to an action. A row without that is an
/// error there, and a row with it is one everywhere else.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn ledgers_name_a_charged_action_exactly_in_by_name_runs() {
    use m3_halt_charge_v1::HaltChargeV1;
    let fixture = fixture_v1("t15-charge", 2_026_122_390, 2);
    let mut by_name = fixture.episodes.clone();
    for episode in &mut by_name {
        episode.hand_knowledge_by_name_v2 = true;
    }
    let plain = scheduled_halt_v1(&fixture, 1);
    let with_charge = |last_action, physical_decisions| {
        let mut entry = plain.clone();
        entry.charge = Some(HaltChargeV1::new(last_action, physical_decisions));
        entry
    };
    let charged = with_charge(Some((None, 1)), 1);
    let invalid = with_charge(Some((None, 2)), 1);
    let too_many = with_charge(Some((None, 1)), 2);
    let no_action = with_charge(None, 0);
    let kinds = both_kinds_v1().config.eligible_kinds;
    let (voids, _) = write_void_ledger_v1(&fixture, "no-voids", Vec::new());
    let episode = &fixture.episodes[1];
    let second = derived_retry_seed_v1(&episode.id, episode.seed, 1);
    for (name, entry, in_by_name, elsewhere) in [
        ("plain", plain, false, true),
        ("charged", charged, true, false),
        ("invalid", invalid, false, false),
        ("too-many", too_many, false, false),
        ("no-action", no_action, false, false),
    ] {
        let ledger = NonNaturalLedgerV1 {
            schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
            entries: vec![entry],
        };
        let (halts, _) = write_halt_ledger_v1(&fixture, name, ledger);
        let with_voids = |episodes: &[ExpandedEpisodeV1]| {
            voided_retry_seed_overrides_v1(&voids, 0, Some(&halts), &kinds, episodes)
        };
        let expected = |accepted: bool| accepted.then(|| vec![None, Some(second)]);
        assert_eq!(with_voids(&by_name).ok(), expected(in_by_name), "{name}");
        assert_eq!(
            with_voids(&fixture.episodes).ok(),
            expected(elsewhere),
            "{name}"
        );
        // Without void rules no run charges its halts.
        for episodes in [&by_name, &fixture.episodes] {
            assert_eq!(
                ledgered_retry_seed_overrides_v1(&halts, episodes).ok(),
                expected(elsewhere),
                "{name}"
            );
        }
    }
}

/// A resume reads the ledgers of a saved collection again. In a run that
/// charges none of its halts it takes a row without a `charge`, but not one
/// that says `null`.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_resume_refuses_a_null_charge() {
    let fixture = fixture_v1("t15-null-charge", 2_026_122_395, 2);
    let (command, episodes) = (both_kinds_v1(), &fixture.episodes);
    let halts = vec![scheduled_halt_v1(&fixture, 1)];
    let summary = void_summary_v1(&command, episodes, &[], &halts).unwrap();
    let (voids, count) = write_void_ledger_v1(&fixture, "no-voids", Vec::new());
    let mut ledger = json!(NonNaturalLedgerV1 {
        schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
        entries: halts,
    });
    let resume = |name: &str, ledger: &Value| {
        let saved = json!({
            "encoder_refusal_voids": command,
            "encoder_refusal_void_ledger": voids,
            "encoder_refusal_attempts": count,
            "encoder_refusal_void_summary": summary,
            "non_natural_ledger": publish_json(&fixture.root, name, ledger).unwrap(),
        });
        validate_completed_void_collection_v1(&saved, &command, episodes, 0.5)
    };
    let second = derived_retry_seed_v1(&episodes[1].id, episodes[1].seed, 1);
    assert_eq!(
        resume("left-out.json", &ledger).unwrap(),
        [None, Some(second)]
    );
    ledger["entries"][0]["charge"] = Value::Null;
    let error = resume("null.json", &ledger).unwrap_err();
    assert!(
        error.contains("null, expected a `charge` object"),
        "{error}"
    );
}

#[test]
fn union_verifier_refuses_inconsistent_ledgers() {
    let fixture = fixture_v1("t15-verifier", 2_026_112_870, 3);
    let episodes = fixture.episodes.clone();
    let kinds = both_kinds_v1().config.eligible_kinds;
    let entry = |slot: usize, attempt: u32| {
        let episode = &episodes[slot];
        let seed = if attempt == 1 {
            episode.seed
        } else {
            derived_retry_seed_v1(&episode.id, episode.seed, attempt - 1)
        };
        let refusal = void_at_v1(slot).refusal;
        void_entry_v1(
            episode,
            slot,
            attempt,
            seed,
            VoidOutcomeV1::Retried,
            refusal,
        )
        .unwrap()
    };
    let check = |name: &str, entries: Vec<EncoderRefusalVoidEntryV1>| {
        let (pin, count) = write_void_ledger_v1(&fixture, name, entries);
        voided_retry_seed_overrides_v1(&pin, count, None, &kinds, &episodes)
    };
    assert_eq!(
        check("ok", vec![entry(0, 1), entry(0, 2), entry(2, 1)]).unwrap(),
        [
            Some(derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 2)),
            None,
            Some(derived_retry_seed_v1(&episodes[2].id, episodes[2].seed, 1)),
        ]
    );
    assert!(check("empty", Vec::new())
        .unwrap()
        .iter()
        .all(Option::is_none));
    let mut wrong_seed = entry(0, 2);
    wrong_seed.attempt_seed ^= 1;
    assert!(check("wrong-seed", vec![entry(0, 1), wrong_seed]).is_err());
    assert!(check("duplicate", vec![entry(0, 1), entry(0, 1)]).is_err());
    assert!(check("gap", vec![entry(0, 2)]).is_err());
    assert!(check("three", vec![entry(0, 1), entry(0, 2), entry(0, 3)]).is_err());
    let mut fatal = entry(1, 1);
    fatal.outcome = VoidOutcomeV1::Fatal;
    assert!(check("fatal", vec![fatal]).is_err());
    let mut unlisted = entry(1, 1);
    unlisted.refusal.kind = "ObservationContract".into();
    assert!(check("unlisted", vec![unlisted.clone()]).is_err());
    // A ruled-fatal kind is refused even when the caller lists it.
    let (pin, _) = write_void_ledger_v1(&fixture, "listed-fatal", vec![unlisted]);
    assert!(voided_retry_seed_overrides_v1(
        &pin,
        1,
        None,
        &["ObservationContract".to_owned()],
        &episodes
    )
    .is_err());
    let mut other_deck = entry(1, 1);
    other_deck.configuration_sha256[0] = "1".repeat(64);
    assert!(check("deck", vec![other_deck]).is_err());
    let (pin, _) = write_void_ledger_v1(&fixture, "count", vec![entry(0, 1)]);
    assert!(voided_retry_seed_overrides_v1(&pin, 2, None, &kinds, &episodes).is_err());
    // Across ledgers: the same (slot, attempt) twice is refused, and a void
    // may follow a halt on the shared chain.
    let mut halt = halt_at_v1(0);
    halt.episode_id = episodes[0].id.clone();
    halt.seed = episodes[0].seed;
    halt.decks = episodes[0]
        .selected
        .each_ref()
        .map(|deck| deck.label.clone());
    halt.starting_player = episodes[0].starting_player;
    let (halt_pin, _) = write_halt_ledger_v1(
        &fixture,
        "halts",
        NonNaturalLedgerV1 {
            schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
            entries: vec![halt],
        },
    );
    let (pin, _) = write_void_ledger_v1(&fixture, "collide", vec![entry(0, 1)]);
    assert!(voided_retry_seed_overrides_v1(&pin, 1, Some(&halt_pin), &kinds, &episodes).is_err());
    let (pin, _) = write_void_ledger_v1(&fixture, "follows", vec![entry(0, 2)]);
    assert_eq!(
        voided_retry_seed_overrides_v1(&pin, 1, Some(&halt_pin), &kinds, &episodes).unwrap()[0],
        Some(derived_retry_seed_v1(&episodes[0].id, episodes[0].seed, 2))
    );
}
