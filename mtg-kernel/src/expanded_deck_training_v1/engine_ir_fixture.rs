//! Bench-only entry to the real two-seat inference and trajectory recorder.
use super::*;

pub fn collect(games: u32, audit: bool) -> Value {
    let mut policy = FrozenPlayPolicyV1::training_fixture_v4();
    let state = NativePolicyValueTrainStateV1::new_v1(policy.training_model_v3()).unwrap();
    let source = ExpandedModelSourceV1 {
        play_import: PinnedFileV1 {
            path: "fixed-fixture".into(),
            sha256: "a".repeat(64),
        },
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V4.into(),
            expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V4.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    };
    let learner = ExpandedSeatBehaviorV1 {
        identity: inference_identity_v1(&source, &policy, &state).unwrap(),
        source,
    };
    let registered = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
    let deck = ExpandedDeckListV1 {
        label: "Burn".into(),
        mainboard: registered.registered_configuration().mainboard().to_vec(),
        sideboard: registered.registered_configuration().sideboard().to_vec(),
    };
    let mut episode = ExpandedEpisodeV1 {
        id: "engine-ir-burn".into(),
        seed: 2_026_091_601,
        starting_player: 0,
        learner_seat: 0,
        opponent: None,
        opponent_kind: None,
        opponent_search: None,
        registered: [deck.clone(), deck.clone()],
        selected: [deck.clone(), deck.clone()],
        postboard: false,
        max_physical_decisions: 100_000,
        max_policy_steps: 1_000_000,
        cube_flat_action_contract: false,
        flat_v9: false,
        hand_knowledge_by_name_v2: false,
        max_stack_objects: None,
        runtime_rules: None,
        reset: None,
        opening: None,
        mulligan_modes: None,
        priority_windows: None,
        london_keep_offset: None,
        deck_format: None,
    };

    let mut substeps = 0;
    let mut collect_ns = 0u128;
    let mut hashes = Vec::new();
    for game in 0..games {
        episode.seed = 2_026_091_601 + u64::from(game);
        let start = std::time::Instant::now();
        let trajectory = collect_episode(&mut policy, &learner, None, &episode).unwrap();
        collect_ns += start.elapsed().as_nanos();
        assert_eq!(
            trajectory.terminal.terminal_classification,
            TerminalClassificationV1::Natural
        );
        assert_eq!(
            trajectory.decisions.len() as u64,
            trajectory.terminal.policy_step_count
        );
        substeps += trajectory.terminal.policy_step_count;
        if audit {
            let mut hash = Sha256::new();
            serde_json::to_writer(&mut hash, &trajectory).unwrap();
            hashes.push(format!("{:x}", hash.finalize()));
        }
    }
    json!({"games":games,"substeps":substeps,"collect_ns":collect_ns,"trajectory_sha256":hashes})
}
