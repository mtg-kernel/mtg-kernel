//! FlatV9 wish cards (`flat_policy_v6/wish_cards_v1.rs`) in the trainer: a
//! game with such a choice is stored, read back, checked and learned from.
//!
//! The start of the game is synthetic: Karn's wish is its first decision and
//! the opponent has no library, so it loses at its first draw. The policy
//! plays every decision, as the collector lets it.

use super::super::cube_d9_collector_v1::write_fixture_export_v1;
use super::*;
use crate::eternal_outside_game_v1::set_outside_the_game;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::rl::ActionSemanticV1;
use crate::sideboard::DeckFormatV1::Limited40V1;
use crate::state::{Step, Zone};

fn card(name: &str) -> u16 {
    crate::card_def::card_id_by_name(name).unwrap_or_else(|| panic!("no card {name}"))
}

fn wish_episode() -> ExpandedEpisodeV1 {
    let list = |label: &str| ExpandedDeckListV1 {
        label: label.into(),
        mainboard: vec![card("Forest"); 40],
        sideboard: Vec::new(),
    };
    let lists = [list("wish-p0"), list("wish-p1")];
    let mut episode = super::deck_format_tests::episode(lists, false, Some(Limited40V1));
    episode.id = "vintage-wish".into();
    episode.starting_player = 0;
    episode.learner_seat = 0;
    episode.cube_flat_action_contract = true;
    episode.flat_v9 = true;
    episode
}

fn answer(session: &mut FastActorSessionV1, pick: impl Fn(&ActionSemanticV1) -> bool) -> bool {
    let menu = session.diagnostic_current_action_semantics().unwrap();
    let Some(index) = menu.iter().position(pick) else {
        return false;
    };
    let FastActorResponseV1::Decision(d) = session.current_response() else {
        panic!("the game ended");
    };
    session
        .step(d.episode_id, d.step, u32::try_from(index).unwrap())
        .unwrap();
    true
}

/// `episode`'s session, moved to Karn's wish among `outside` as its first
/// decision.
fn wish_session(episode: &ExpandedEpisodeV1, outside: &[&str]) -> FastActorSessionV1 {
    let fresh = episode_session_v1(episode, &episode.configurations().unwrap()).unwrap();
    let same = std::collections::BTreeMap::new();
    let mut state = fresh.game_state().clone();
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    let outside = outside.iter().map(|name| card(name)).collect();
    set_outside_the_game(&mut state, [outside, Vec::new()]);
    let karn = put(
        &mut state,
        PlayerId::P0,
        "Karn, the Great Creator",
        Zone::Hand,
    );
    state.players[0].mana_pool[ManaColor::C.pool_index()] += 4;
    for object in std::mem::take(&mut state.players[1].library) {
        state.objects.get_mut(object).zone = Zone::Graveyard;
        state.players[1].graveyard.push(object);
    }
    let mut session = fresh.rebuilt_with_state_v1(state, &same);
    let pass = |row: &ActionSemanticV1| matches!(row, ActionSemanticV1::Pass { .. });
    let minus_two = |row: &ActionSemanticV1| {
        matches!(row, ActionSemanticV1::ActivateAbility { source, ability_index: 1, .. }
            if source.arena_id == karn.0)
    };
    assert!(answer(&mut session, |row| {
        matches!(row, ActionSemanticV1::CastSpell { source, .. } if source.arena_id == karn.0)
    }));
    while !answer(&mut session, minus_two) {
        assert!(answer(&mut session, pass), "Karn never entered");
    }
    while !session
        .diagnostic_current_action_semantics()
        .unwrap()
        .iter()
        .any(|row| matches!(row, ActionSemanticV1::ChooseEffectOption { .. }))
    {
        assert!(answer(&mut session, pass), "the wish never came");
    }
    fresh.rebuilt_with_state_v1(session.game_state().clone(), &same)
}

/// The rows of `session` until its game ends, as the collector stores them.
fn play(
    policy: &mut FrozenPlayPolicyV1,
    session: &mut FastActorSessionV1,
) -> (Vec<DecisionRecordV1>, RlSessionTerminalV1) {
    let mut decisions = Vec::new();
    loop {
        let d = match session.current_response() {
            FastActorResponseV1::Terminal(terminal) => return (decisions, terminal),
            FastActorResponseV1::Decision(d) => d,
        };
        assert!(decisions.len() < 2_000, "the game never ends");
        let (selected, scores) = policy
            .select_training_offset_typed_v4(session, None)
            .unwrap();
        decisions.push(DecisionRecordV1 {
            step: d.step,
            physical_decision_id: d.physical_decision_id,
            substep_index: d.substep_index,
            substep_count: d.substep_count,
            actor: seat(d.acting_player),
            selected,
            logits: bits(&scores.logits),
            value: scores.value.to_bits(),
            tensor: TensorBitsV1::capture_scored_v1(policy, true).unwrap(),
            sampler_identity: policy
                .collection_sampler_identity_v1()
                .or_else(|| decision_sampler_identity_v1(scores.logits.len()))
                .map(str::to_owned),
        });
        session.step(d.episode_id, d.step, selected).unwrap();
    }
}

fn trajectory(
    policy: &mut FrozenPlayPolicyV1,
    state_sha256: &str,
    episode: ExpandedEpisodeV1,
    outside: &[&str],
) -> ExpandedTrajectoryV1 {
    let mut session = wish_session(&episode, outside);
    policy.reset_sampling_v1(paired_policy_seeds_v1(episode.seed));
    let (decisions, terminal) = play(policy, &mut session);
    let configurations = episode.configurations().unwrap();
    ExpandedTrajectoryV1 {
        schema: trajectory_schema_v1(policy.identity_v1(), None).into(),
        feature_contract_digest: no_state_digest_v1::effective_contract_digest_v1(policy),
        feature_encoding_digest: policy.feature_identity_v1().feature_encoding_digest.into(),
        card_db_hash: format!("{KERNEL_CARDDB_HASH:016x}"),
        source_import: policy.identity_v1().clone(),
        behavior_state_sha256: state_sha256.into(),
        seat_behaviors: None,
        configuration_sha256: configurations
            .each_ref()
            .map(|configuration| hex(&configuration.mainboard_sha256_v1())),
        episode,
        decisions,
        terminal,
        learner_sampler: policy.collection_sampler_identity_v1().map(str::to_owned),
        training_math: policy.training_math_v1(),
        input_contract: no_state_digest_v1::policy_contract_record_v1(policy).unwrap(),
        opening_record: None,
        search_played: None,
        opponent_tensors_omitted: false,
    }
}

/// The card tokens that a stored row's Card references name, in menu order.
fn shown(row: &DecisionRecordV1) -> Vec<i64> {
    let tensor = row.tensor.tensor();
    let width = crate::native_flat_tensorizer_v2::NATIVE_FLAT_ACTION_REF_FEATURE_DIM_V2;
    tensor
        .action_ref_features
        .chunks_exact(width)
        .zip(&tensor.action_ref_card_ids)
        .filter(|(features, _)| features[2] == 1.0)
        .map(|(_, &token)| token)
        .collect()
}

#[test]
fn vintage_wish_rows_pass_a_stored_game_and_an_update() {
    let root = crate::test_temp_dir_v1::TempTestDir::new_v1("vintage-wish-update");
    let export = write_fixture_export_v1(root.path(), &"5e".repeat(32)).unwrap();
    let (mut policy, learner) = load_expanded_inference_any_math_v1(&export.source).unwrap();
    let outside = ["Sol Ring", "Mana Vault", "Manifold Key"];
    let played = trajectory(&mut policy, &learner.state_sha256, wish_episode(), &outside);
    let mut tokens = outside.map(|name| i64::from(card(name)) + 1);
    tokens.sort_unstable();
    assert_eq!(shown(&played.decisions[0]), tokens);
    assert_eq!(played.decisions[0].logits.len(), 4);
    validate_trajectory(&played).unwrap();

    let games = root.path().join("games");
    fs::create_dir_all(&games).unwrap();
    let pin = publish_json(&games, "episode-0000.json", &played).unwrap();
    let stored = read_trajectory_batch_v1(std::slice::from_ref(&pin), 1).unwrap();
    assert_eq!(
        serde_json::to_vec(&stored[0]).unwrap(),
        serde_json::to_vec(&played).unwrap()
    );
    // The stored tensors give the played outputs again, and the wish is the
    // learner's first group.
    let groups = replay_learner_groups_v1(0, &stored[0], &policy, None).unwrap();
    assert_eq!(shown(groups[0].2[0].0), tokens);

    let updated = execute_v1(ExpandedTrainingCommandV1::Update {
        card_semantics: None,
        line_b: None,
        source: export.source.clone(),
        trajectories: vec![pin],
        learning_rate: 0.0003,
        value_coefficient: 0.5,
        update_backend: ExpandedUpdateBackendV1::Cpu,
        update_backward_execution: UpdateBackwardExecutionV1::Sequential,
        loss_selection: ExpandedLossSelectionV1::GaeAdvantageValueV1 {
            gamma: 1.0,
            lambda: 0.95,
            entropy_coefficient: 0.0,
            pregame_advantage: PregameAdvantageV1::default(),
        },
        training_math: policy.training_math_v1(),
        record_format: CheckpointRecordFormatV1::V1,
        output_directory: root.path().join("update"),
    })
    .unwrap();
    let checkpoint: PinnedFileV1 = serde_json::from_value(updated["checkpoint"].clone()).unwrap();
    let saved: ExpandedCheckpointV1 = read_pinned(&checkpoint).unwrap();
    assert_eq!(saved.adam_step, learner.adam_step + 1);
    assert_ne!(saved.state_sha256, learner.state_sha256);
}
