//! Private, bounded prompt probes. No schedule, training, scoring of games or live inputs.

use super::*;
use crate::cube_draft_v1::uniform_index;
use crate::engine::Action;
use crate::flat_policy_v2::{
    FlatScorerActionCoreV2, FlatScorerActionRefV2, FlatScoringDecisionViewV2,
    FlatScoringOwnedBuffersV2,
};
use crate::flat_policy_v4::{FlatDecisionEncoderV4, FlatScoringDecisionViewV4};
use crate::flat_policy_v6::FlatScoringDecisionViewV9;
use crate::native_flat_tensorizer_v9::{encoded_decision_view_v9, NativeFlatTensorizerV9};
use crate::policy_surface_v5::PolicyActionV5;
use crate::rl::ActionSemanticV1 as Row;
use crate::sideboard_play_policy_v1::{FRESH_FEATURE_IDENTITY_V4, FRESH_FEATURE_IDENTITY_V9};
use crate::surface::SurfaceAction;
use crate::test_temp_dir_v1::TempTestDir;

mod reset_decks;

// Two ID-only genesis fixtures. A constant signed value identifies the model that
// actually forwarded each prompt even when both samplers would pick the same row.
pub(super) fn checkpoint(root: &Path, frozen: bool) -> (ExpandedModelSourceV1, FrozenPlayPolicyV1) {
    use flat_v9_conversion_v1::{
        write_flat_v9_portable_genesis_v1, FlatV9PortableGenesisRequestV1,
        V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1,
    };

    let v4 = FRESH_FEATURE_IDENTITY_V4;
    let descriptor = fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
        &root.join("source"),
        v4,
        |parameters| {
            for p in parameters {
                match p.name {
                    "value_head.2.weight" => p.values.fill(0.0),
                    "value_head.2.bias" => p.values.fill(if frozen { -0.5 } else { 0.5 }),
                    "scorer.2.weight" if frozen => {
                        for x in &mut p.values {
                            *x = -*x;
                        }
                    }
                    _ => {}
                }
            }
        },
    );
    let mut source = ExpandedModelSourceV1 {
        play_import: publish_json(root, "import.json", &descriptor).unwrap(),
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: v4.feature_contract_digest.into(),
            expected_feature_encoding_digest: v4.feature_encoding_digest.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    };
    let genesis = write_flat_v9_portable_genesis_v1(&FlatV9PortableGenesisRequestV1 {
        schema: V9_PORTABLE_GENESIS_REQUEST_SCHEMA_V1.into(),
        source: source.clone(),
        output_checkpoint: root.join("genesis.json"),
    })
    .unwrap();
    let pin: PinnedFileV1 = serde_json::from_value(genesis["checkpoint"].clone()).unwrap();
    let json = read_pinned_bytes(&pin).unwrap();
    let bytes = checkpoint_container_v1::convert_v1_bytes(&json).unwrap();
    let v9 = FRESH_FEATURE_IDENTITY_V9;
    source.feature_transfer = FrozenPlayObservationTransferV3 {
        expected_feature_contract_digest: v9.feature_contract_digest.into(),
        expected_feature_encoding_digest: v9.feature_encoding_digest.into(),
    };
    let path = root.join("fixture.bin");
    source.checkpoint = Some(publish_checkpoint_file_v1(&path, &bytes).unwrap());
    let math = TrainingMathV1::PortableV1;
    let (policy, id) = load_expanded_inference_bound_v1(&source, math).unwrap();
    assert_eq!(id.checkpoint_sha256, Some(sha(&bytes)));
    assert_eq!(id.state_sha256, genesis["state_sha256"].as_str().unwrap());
    assert_eq!(id.model, policy.actual_model_identity_v1());
    assert_eq!(policy.feature_identity_v1(), v9);
    assert_eq!(policy.training_math_v1(), math);
    assert_eq!(policy.input_contract_v1(), None);
    assert_eq!(policy.collection_sampler_identity_v1(), None);
    assert_eq!(
        policy.runtime_sampler_identity_v1(),
        WIDE_CATEGORICAL_SAMPLER_VERSION_V1
    );
    (source, policy)
}

// Independent arithmetic on copies only. The live index always comes from UniformPilot.
fn audit_words(n: usize, words: impl IntoIterator<Item = u64>) -> (usize, Vec<u64>) {
    let threshold = (1u128 << 64) % n as u128;
    let mut used = Vec::new();
    for word in words.into_iter().take(8) {
        used.push(word);
        if u128::from(word) >= threshold {
            return ((word % n as u64) as usize, used);
        }
    }
    panic!("fixture has no accepted word")
}

fn pilot(live: &mut SplitMix64, shadow: &mut SplitMix64, n: usize) -> (usize, Vec<u64>) {
    assert!(n > 0);
    let selected = uniform_index(live, n);
    let (expected, used) = audit_words(n, std::iter::repeat_with(|| shadow.next_u64()));
    assert_eq!(selected, expected);
    assert_eq!(live, shadow);
    (selected, used)
}

#[test]
fn issue1342_cube_m3_mixed_uniform_words() {
    use crate::unclamped_softmax_sampler_v1::unclamped_softmax_unit_v1;

    assert_eq!(audit_words(2, [1]), (1, vec![1]));
    assert_eq!(audit_words(3, [0, 1]), (1, vec![0, 1]));
    assert_eq!(unclamped_softmax_unit_v1(1).to_bits(), 0);
    assert_eq!(unclamped_softmax_unit_v1(0).to_bits(), 0);

    // Force a rejection in the concrete selector. Measure the counter increment
    // from zero and wrap its next addition to zero, whose mixed output is zero.
    let mut probe = SplitMix64::seed(0);
    let second = probe.next_u64();
    let increment = serde_json::to_value(probe).unwrap()["state"]
        .as_u64()
        .unwrap();
    let mut live = SplitMix64::seed(increment.wrapping_neg());
    let mut shadow = live;
    let (_, words) = pilot(&mut live, &mut shadow, 3);
    assert_eq!(words, vec![0, second]);
    let (index, words) = pilot(&mut live, &mut shadow, 1);
    assert_eq!((index, words.len()), (0, 1));

    // A native width-two choice that separates modulo from the high-bit rule.
    for _ in 0..64 {
        let (index, words) = pilot(&mut live, &mut shadow, 2);
        if words[0] & 1 == 1 && words[0] >> 63 == 0 {
            assert_eq!(index, 1);
            return;
        }
    }
    panic!("no distinguishing two-choice prompt")
}

fn decision(game: &FastActorSessionV1) -> FastActorDecisionV1 {
    let FastActorResponseV1::Decision(d) = game.current_response() else {
        panic!("expected a prompt")
    };
    d
}

// Check the scorer, the actor-visible rows and the executable offers by position.
// In particular a remaining trigger's occurrence number need not be its menu index.
fn check_rows(
    game: &FastActorSessionV1,
    menu: &[Row],
    actions: &[FlatScorerActionCoreV2],
    refs: &[FlatScorerActionRefV2],
) {
    let (_, offers) = game.current_origin_and_candidates_v9().unwrap();
    assert_eq!(offers.len(), menu.len());
    assert_eq!(actions.len(), menu.len());
    for (i, (row, core)) in menu.iter().zip(actions).enumerate() {
        let PolicyActionV5::Surface(SurfaceAction::Action(answer)) = &offers[i].policy_action
        else {
            panic!("expected a surface action")
        };
        match (row, answer) {
            (
                Row::ChooseLondonMulligan { mulligan, .. },
                Action::ChooseLondonMulligan { mulligan: applied },
            ) => {
                assert_eq!(menu.len(), 2);
                assert_eq!(*mulligan, i == 1);
                assert_eq!(mulligan, applied);
                let flagged = core.flags & crate::rl_session::FLAT_ACTION_FLAG_VALUE_V1 != 0;
                assert_eq!(flagged, *mulligan);
            }
            (Row::ChooseLondonBottom { actor, card, .. }, Action::ChooseLondonBottom(id)) => {
                let hand = &game.game_state().players[usize::from(seat(*actor))].hand;
                assert_eq!(hand.len(), menu.len());
                assert_eq!(hand[i], *id);
                assert_eq!(card.arena_id, id.0);
                assert_eq!(refs[i].action_index as usize, i);
                // SelfHand is the first object group, in live hand order.
                // The card token alone cannot distinguish repeated basics.
                assert_eq!(refs[i].model_object_index as usize, i);
                assert_eq!(refs[i].card_token, u32::from(card.card_db_id) + 1);
            }
            (
                Row::ChooseTriggerOrderNext {
                    trigger_index,
                    ordered_prefix,
                    pending_count,
                    ..
                },
                Action::OrderTriggers(order),
            ) => {
                let mut remaining = (0..*pending_count).filter(|j| !ordered_prefix.contains(j));
                assert_eq!(remaining.nth(i), Some(*trigger_index));
                assert_eq!(
                    order.split_last(),
                    Some((trigger_index, ordered_prefix.as_slice()))
                );
                assert_eq!(usize::from(core.option_index), *trigger_index);
                assert_eq!(refs[i].action_index as usize, i);
                assert_eq!(usize::from(refs[i].order_index), *trigger_index);
                assert_eq!(usize::from(refs[i].associated_order), ordered_prefix.len());
            }
            _ => panic!("unexpected offer {row:?} / {answer:?}"),
        }
    }
}

// The uniform chair gets the same V9 pass, including pairing, without a model forward.
fn check_uniform(
    game: &FastActorSessionV1,
    d: FastActorDecisionV1,
    menu: &[Row],
) -> Result<(), SelectionErrorV1> {
    let mut rows = FlatScoringOwnedBuffersV2 {
        objects: &mut Vec::new(),
        relations: &mut Vec::new(),
        object_subtypes: &mut Vec::new(),
        ability_uses: &mut Vec::new(),
        goads: &mut Vec::new(),
        completed_dungeons: &mut Vec::new(),
        effect_subtype_changes: &mut Vec::new(),
        context_path_elements: &mut Vec::new(),
        actions: &mut Vec::new(),
        action_refs: &mut Vec::new(),
    };
    let mut encoder = FlatDecisionEncoderV4::default();
    let encoded = game
        .encode_current_flat_scoring_decision_owned_v9(d, &mut encoder, &mut rows)
        .map_err(|e| SelectionErrorV1::encoding_v1(e, "V9", d))?;
    let common = FlatScoringDecisionViewV2::new(
        &encoded.v4.globals,
        rows.objects,
        rows.relations,
        rows.object_subtypes,
        rows.ability_uses,
        rows.goads,
        rows.completed_dungeons,
        rows.effect_subtype_changes,
        rows.context_path_elements,
        rows.actions,
        rows.action_refs,
    );
    let view = FlatScoringDecisionViewV9 {
        v4: FlatScoringDecisionViewV4::new(common, &encoded.v4.extensions),
        columns: &encoded.columns,
    };
    let mut tensor = NativeFlatDecisionTensorV2::default();
    let mut pairs = Vec::new();
    NativeFlatTensorizerV9::default()
        .fill(view, &mut tensor, &mut pairs)
        .map_err(|e| SelectionErrorV1::Other(format!("V9 tensor {e:?}")))?;
    let counts = encoded_decision_view_v9(&tensor, &pairs)
        .validate(NativePolicyValueModelConfigV1::contract_v9_cube_v1())
        .map_err(|e| SelectionErrorV1::Other(format!("V9 input {e:?}")))?;
    assert_eq!(counts.action_count, menu.len());
    check_rows(game, menu, common.actions(), common.action_refs());
    Ok(())
}

struct Chairs<'a> {
    focal: u8,
    candidate: &'a mut FrozenPlayPolicyV1,
    frozen: Option<&'a mut FrozenPlayPolicyV1>,
    uniform: SplitMix64,
    initial: [SplitMix64; 2],
    shadow: [SplitMix64; 2],
    last: Option<(Option<u16>, u8)>,
}

impl Chairs<'_> {
    fn check_streams(&self) {
        let i = usize::from(self.focal);
        let mut expected = self.initial;
        expected[i] = self.shadow[i];
        if self.frozen.is_none() {
            // The candidate's policy also keeps the uniform chair's stream.
            expected[1 - i] = self.shadow[1 - i];
        }
        assert_eq!(
            self.candidate.sampling_stream_snapshot_for_test_v1(),
            serde_json::to_vec(&expected).unwrap()
        );
        if let Some(other) = self.frozen.as_deref() {
            expected[i] = self.initial[i];
            expected[1 - i] = self.shadow[1 - i];
            assert_eq!(
                other.sampling_stream_snapshot_for_test_v1(),
                serde_json::to_vec(&expected).unwrap()
            );
        } else {
            assert_eq!(self.uniform, self.shadow[1 - i]);
        }
    }

    fn select(
        &mut self,
        game: &FastActorSessionV1,
        d: FastActorDecisionV1,
        menu: &[Row],
    ) -> Result<u32, SelectionErrorV1> {
        let actor = seat(d.acting_player);
        let shadow = &mut self.shadow[usize::from(actor)];
        if actor != self.focal && self.frozen.is_none() {
            let checked = check_uniform(game, d, menu);
            let selected = self.candidate.select_uniform_chair_v1(game);
            if let Err(expected) = checked {
                let error = selected.unwrap_err();
                assert_eq!(
                    error.encoder_refusal_kind(),
                    expected.encoder_refusal_kind()
                );
                return Err(error);
            }
            let (index, scores) = selected?;
            assert_eq!(scores.logits.len(), menu.len());
            let (expected, _) = pilot(&mut self.uniform, shadow, menu.len());
            assert_eq!(index as usize, expected);
            return Ok(index);
        }

        let policy = acting_policy_v1(
            self.candidate,
            self.frozen.as_deref_mut(),
            self.focal,
            actor,
        )?;
        let (index, scores) = policy.select_training_offset_typed_v4(game, None)?;
        assert!(scores.value.is_finite() && scores.value != 0.0);
        assert_eq!(scores.value.is_sign_positive(), actor == self.focal);
        let (rows, refs) = policy.last_scored_actions_for_test_v1();
        check_rows(game, menu, rows, refs);
        let tensor = &policy.last_scored_training_tensor_v4()?.common;
        let counts = encoded_decision_view_v9(tensor, policy.last_scored_pairing_v8()?)
            .validate(NativePolicyValueModelConfigV1::contract_v9_cube_v1())
            .unwrap();
        assert_eq!(counts.action_count, menu.len());
        let word = shadow.next_u64();
        let reference = WideCategoricalScratchV1::default()
            .sample(&scores.logits, word)
            .unwrap();
        assert_eq!(index as usize, reference);
        Ok(index)
    }

    fn submit(
        &mut self,
        game: &mut FastActorSessionV1,
    ) -> Result<Row, Box<encoder_refusal_voids_v1::EncoderRefusalV1>> {
        let d = decision(game);
        let actor = seat(d.acting_player);
        let menu = game.actor_visible_semantics_v9().unwrap();
        let offers = game.current_origin_and_candidates_v9().unwrap().1.to_vec();
        assert!(!menu.is_empty());
        assert_eq!(menu.len(), d.legal_action_count as usize);
        // Only public sources in these probes. Keep raw actions out of the scorer.
        assert_eq!(menu, game.diagnostic_current_action_semantics().unwrap());
        let result = self.select(game, d, &menu);
        self.check_streams();
        assert_eq!(decision(game), d);
        assert_eq!(
            game.current_origin_and_candidates_v9().unwrap().1,
            offers.as_slice()
        );
        let index = match result {
            Ok(index) => index,
            Err(e @ SelectionErrorV1::Encoding { .. }) => {
                return Err(Box::new(encoder_refusal_record_v1(
                    game, &d, self.focal, e, d.step, self.last,
                )));
            }
            Err(SelectionErrorV1::Other(text)) => panic!("fatal selection error {text}"),
        };
        let selected = menu[index as usize].clone();
        self.last = submitted_action_v1(true, None, actor, || {
            game.current_action_source_card_v1(index)
        });
        let source = crate::rl_session::action_source_card_db_id_v1(&selected);
        assert_eq!(self.last, Some((source, actor)));
        let physical = game.physical_decision_count();
        game.step(d.episode_id, d.step, index).unwrap();
        assert_eq!(game.policy_step_count(), d.step + 1);
        assert_eq!(
            game.physical_decision_count(),
            physical + u64::from(d.substep_index + 1 == d.substep_count)
        );
        Ok(selected)
    }
}

// Isolated engine fixture, borrowing the reset's Cube surface and counters.
// Mixed probes finish one physical decision. Frozen probes cross the wide
// sampler boundary on the first two picks, then discard the isolated state.
fn staged(template: &FastActorSessionV1, chairs: &mut Chairs<'_>, actor: PlayerId) {
    use crate::event::{propose_and_commit_batch, ProposedEvent};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    let active = u8::from(actor == PlayerId::P1);
    let idle = usize::from(1 - active);
    let mut state = ready_state_for(actor);
    state.enable_hand_knowledge_by_name_v2();
    for player in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..8 {
            put(&mut state, player, "Forest", Zone::Library);
        }
    }
    crate::flat_v9_history_v1::enable_v1(&mut state);
    let (guides, entrants): (usize, usize) = if chairs.frozen.is_some() {
        (5, 13)
    } else {
        (1, 9)
    };
    for _ in 0..guides {
        put(&mut state, actor, "Guide of Souls", Zone::Battlefield);
    }
    let batch = (0..entrants)
        .map(|_| put(&mut state, actor, "Elvish Mystic", Zone::Hand))
        .map(|id| ProposedEvent::zone_change(id, Zone::Battlefield))
        .collect();
    state.engine.event_log.clear();
    propose_and_commit_batch(&mut state, batch);
    let triggers = crate::trigger::collect_and_process(&mut state);
    assert_eq!(triggers.len(), guides * entrants);
    let width = u32::try_from(triggers.len()).unwrap();
    state.engine.pending_triggers.extend(triggers);
    let mut game = template.rebuilt_with_state_v1(state, &Default::default());
    let picks = if chairs.frozen.is_some() {
        assert_eq!(width as usize, FAST_CATEGORICAL_MAX_ACTIONS + 1);
        2
    } else {
        game.fixture_policy_headroom_v4(u64::from(width));
        width
    };
    let untouched = chairs.shadow[idle];
    let mut prefix = Vec::new();
    for k in 0..picks {
        let d = decision(&game);
        assert_eq!(seat(d.acting_player), active);
        assert_eq!(
            (d.substep_index, d.substep_count, d.legal_action_count),
            (k, width, width - k)
        );
        let Row::ChooseTriggerOrderNext {
            trigger_index,
            ordered_prefix,
            ..
        } = chairs.submit(&mut game).unwrap()
        else {
            panic!("missing trigger order")
        };
        assert_eq!(ordered_prefix, prefix);
        prefix.push(trigger_index);
        assert_eq!(chairs.shadow[idle], untouched);
    }
    if picks != width {
        return;
    }
    let FastActorResponseV1::Terminal(t) = game.current_response() else {
        panic!("expected isolated step cap")
    };
    assert_eq!(
        t.terminal_classification,
        TerminalClassificationV1::Truncated
    );
    assert_eq!(t.terminal_code, TerminalSafeCodeV2::DecisionCap);
    assert!(terminal_tuple_is_valid_v1(
        t.terminal_outcome,
        t.terminal_classification,
        t.winner,
        t.terminal_reward
    ));
    assert_eq!(
        t.deck_hashes,
        template.native_full_trajectory_deck_hashes_v1()
    );
    assert_eq!(t.policy_step_count, template.policy_step_count() + 9);
    assert_eq!(
        t.physical_decision_count,
        template.physical_decision_count() + 1
    );
    assert!(matches!(chairs.last, Some((Some(_), seat)) if seat == active));
    chairs.check_streams();
}

fn refused(mut game: FastActorSessionV1, chairs: &mut Chairs<'_>) {
    let first = decision(&game);
    chairs.submit(&mut game).unwrap();
    let d = decision(&game);
    assert_eq!(chairs.last, Some((None, 0)));
    assert_eq!(seat(d.acting_player), 1);
    let physical = game.physical_decision_count();
    chairs.check_streams();

    // Same width and header, incorrect live order. Reject before any draw.
    let before = chairs.shadow;
    game.alter_current_v9(|_, rows| rows.swap(0, 1));
    let failure = chairs.submit(&mut game).unwrap_err();
    assert_eq!(failure.kind, "Action(InvalidDecisionRelation)");
    assert!(!failure.eligible && failure.menu_cards.is_empty());
    assert_eq!(failure.step, 1);
    assert_eq!(failure.physical_decision_id, d.physical_decision_id);
    assert_eq!(failure.substep_index, d.substep_index);
    assert_eq!(failure.acting_seat, 1);
    assert_eq!(failure.acting_is_learner, chairs.focal == 1);
    assert_eq!(failure.submitted_actions, 1);
    assert_eq!(failure.last_acting_seat, Some(0));
    assert_eq!(failure.last_action_source, None);
    assert_eq!(decision(&game), d);
    assert_eq!(game.physical_decision_count(), physical);

    // The refused prompt is still current. A stale submission must not
    // advance it or consume either policy stream.
    let stale = game.step(first.episode_id, first.step, 0).unwrap_err();
    assert_eq!(
        stale.code,
        crate::rl_session::RlSessionErrorCode::ExpectedStepMismatch
    );
    assert_eq!(decision(&game), d);
    assert_eq!(game.physical_decision_count(), physical);
    assert_eq!(chairs.shadow, before);
    assert_eq!(chairs.last, Some((None, 0)));
    chairs.check_streams();
}

fn probe(
    focal: u8,
    candidate: &mut FrozenPlayPolicyV1,
    frozen: Option<(&ExpandedModelSourceV1, &mut FrozenPlayPolicyV1)>,
    corrupt: bool,
) {
    use crate::priority_action_windows_v1::SeatPriorityWindowsV1::EngineWindowsV1;
    use crate::sideboard::DeckFormatV1::Limited40V1;

    let other = usize::from(1 - focal);
    // Choose a tiny synthetic counter input before reset so the pilot must
    // mulligan, bottom from the redraw, then keep. One extra word would
    // flip the first answer to keep. Search stream copies only, never games.
    let base = if frozen.is_some() { 256 } else { 0 };
    let (seed, seeds) = (base..base + 128)
        .map(|g| (g, paired_policy_seeds_v1(g)))
        .find(|(_, seeds)| {
            if frozen.is_some() {
                return true;
            }
            let mut copy = SplitMix64::seed(seeds[other]);
            let mut shifted = copy;
            shifted.next_u64();
            let [first, _, next] = [2, 7, 2].map(|n| uniform_index(&mut copy, n));
            first == 1 && next == 0 && uniform_index(&mut shifted, 2) == 0
        })
        .unwrap();
    let decks = ["Forest", "Island"].map(|name| ExpandedDeckListV1 {
        label: name.into(),
        mainboard: vec![crate::card_def::card_id_by_name(name).unwrap(); 40],
        sideboard: vec![],
    });
    let mut e = tests::deck_format_tests::episode(decks, true, Some(Limited40V1));
    e.seed = seed;
    e.starting_player = 0;
    e.learner_seat = focal;
    e.opponent = frozen.as_ref().map(|pair| pair.0.clone());
    e.priority_windows = Some([EngineWindowsV1; 2]);
    e.cube_flat_action_contract = true;
    e.flat_v9 = true;
    e.max_physical_decisions = 16_384;
    e.max_policy_steps = 32_768;
    e.max_stack_objects = Some(128);
    // Absence is the legacy wire form. An explicit false is invalid.
    let mut wire = serde_json::to_value(&e).unwrap();
    assert!(wire.get("hand_knowledge_by_name_v2").is_none());
    let legacy = serde_json::from_value::<ExpandedEpisodeV1>(wire.clone()).unwrap();
    wire["hand_knowledge_by_name_v2"] = serde_json::json!(false);
    let err = serde_json::from_value::<ExpandedEpisodeV1>(wire).unwrap_err();
    assert!(
        err.to_string()
            .contains("hand_knowledge_by_name_v2 must be true when present"),
        "{err}"
    );
    e.hand_knowledge_by_name_v2 = true;
    cube_hand_v2::check_batch([&e]).unwrap();
    assert!(cube_hand_v2::check_batch([&legacy, &e])
        .unwrap_err()
        .contains("cannot mix Cube hand profiles"));
    let mut wrong = e.clone();
    wrong.cube_flat_action_contract = false;
    assert!(episode_session_for_test_v1(&wrong)
        .err()
        .unwrap()
        .contains("hand_knowledge_by_name_v2 requires the Cube action contract and limited40-v1"));
    let mut frozen = frozen.map(|(_, policy)| policy);
    let mut seats = [Some(&*candidate), frozen.as_deref()];
    seats.swap(0, usize::from(focal));
    require_opening_feature_identity_v1(&e, &seats).unwrap();
    assert!(e.london_keep_offset.is_none());
    let mut game = episode_session_for_test_v1(&e).unwrap();
    assert!(game.game_state().hand_knowledge_by_name_v2);
    assert!(!game.game_state().hand_departures_by_name_v1);
    assert!(game.game_state().flat_v9_history_v1.is_some());
    candidate.reset_sampling_v1(seeds);
    if let Some(policy) = frozen.as_deref_mut() {
        policy.reset_sampling_v1(seeds);
    }
    let initial = seeds.map(SplitMix64::seed);
    let mut chairs = Chairs {
        focal,
        candidate,
        frozen,
        uniform: initial[other],
        initial,
        shadow: initial,
        last: None,
    };
    chairs.check_streams();
    if corrupt {
        return refused(game, &mut chairs);
    }

    let mut exposed = [0u32; 2];
    let mut redraws = [0u8; 2];
    while game.pauper_london_pending_v1() {
        let d = decision(&game);
        assert!(d.step < 70);
        let actor = usize::from(seat(d.acting_player));
        exposed[actor] += 1;
        match chairs.submit(&mut game).unwrap() {
            Row::ChooseLondonMulligan { mulligan, .. } => redraws[actor] += u8::from(mulligan),
            Row::ChooseLondonBottom { card, .. } => {
                let hand = &game.game_state().players[actor].hand;
                assert!(hand.iter().all(|id| id.0 != card.arena_id));
            }
            _ => panic!("non-London answer before handoff"),
        }
    }
    let opening = game.pauper_opening_record_v1().unwrap();
    assert_eq!(
        opening
            .seats
            .each_ref()
            .map(|s| s.exposed_pregame_decisions),
        exposed
    );
    assert_eq!(opening.seats.each_ref().map(|s| s.mulligans_taken), redraws);
    assert!(exposed.iter().all(|&n| n > 0));
    assert_eq!(
        opening.seats.each_ref().map(|s| s.mode),
        [PauperMulliganModeV1::Learned; 2]
    );
    assert_eq!(game.policy_step_count(), u64::from(exposed[0] + exposed[1]));
    assert_eq!(game.physical_decision_count(), game.policy_step_count());
    chairs.check_streams();
    if chairs.frozen.is_none() {
        assert_eq!(opening.seats[other].mulligans_taken, 1);
        assert_eq!(exposed[other], 3);
    }
    for actor in [PlayerId::P0, PlayerId::P1] {
        staged(&game, &mut chairs, actor);
    }
}

#[test]
fn issue1342_cube_m3_mixed_both_focal_chairs() {
    let root = TempTestDir::new_v1("cube-m3-mixed");
    let (source, mut candidate) = checkpoint(&root.join("candidate"), false);
    let (opponent, mut frozen) = checkpoint(&root.join("frozen"), true);
    assert_ne!(
        source.checkpoint.unwrap().sha256,
        opponent.checkpoint.as_ref().unwrap().sha256
    );
    let fixed = frozen.actual_model_identity_v1();
    assert_ne!(
        candidate.actual_model_identity_v1().weights_sha256,
        fixed.weights_sha256
    );
    for focal in [0, 1] {
        probe(focal, &mut candidate, None, false);
        probe(focal, &mut candidate, Some((&opponent, &mut frozen)), false);
        probe(focal, &mut candidate, None, true);
        probe(focal, &mut candidate, Some((&opponent, &mut frozen)), true);
    }
    assert_eq!(frozen.actual_model_identity_v1(), fixed);
}
