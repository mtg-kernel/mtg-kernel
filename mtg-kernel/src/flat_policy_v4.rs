//! Explicit V4 scorer producer for the fresh-lineage (V7 observation-schema)
//! extension to the rich V6 observation. Additive sibling of
//! `flat_policy_v3.rs`; the V3 producer (`encode_current_flat_scoring_decision_owned_v3`,
//! `build_scoring_owned_v3`, `register_extensions_v3`) is never called from
//! here and stays byte-identical.
//!
//! Row layouts for every extension kind except `historical_public_sources`
//! are reused directly from `flat_policy_v3.rs` (`FlatPendingCastObjectCostV3`,
//! `FlatDecisionLocalLibraryV3`, `FlatPendingChosenCreatureCostV3`,
//! `FlatFinalizedChosenCreatureCostV3`, `FlatWardPaymentV3`,
//! `FlatQueuedWardPaymentV3`): nothing about those fields changes in this
//! fork. Only the historical-source row's `context` field widens from
//! `HistoricalSourceContextV6` to `HistoricalSourceContextV7`.

use crate::flat_policy_v2::{
    FlatDecisionEncoderV2, FlatDecisionErrorV2, FlatGlobalsV2, FlatScoringDecisionViewV2,
    FlatScoringOwnedBuffersV2,
};
use crate::flat_policy_v3::{
    FlatDecisionLocalLibraryV3, FlatFinalizedChosenCreatureCostV3, FlatPendingCastObjectCostV3,
    FlatPendingChosenCreatureCostV3, FlatQueuedWardPaymentV3, FlatWardPaymentV3,
};
use crate::policy_observation_v6::ObservationV6;
pub use crate::policy_observation_v7::HistoricalSourceContextV7;
use crate::rl::StackItemKindV2;
use crate::rl_session::{
    FastActorDecisionV1, FastActorSessionV1, FlatActionDecisionBindingV3,
    FlatActionDecisionSliceErrorV1,
};

pub const FLAT_POLICY_TYPED_LAYOUT_VERSION_V4: u32 = 4;
pub const FLAT_SCORER_PACKET_VERSION_V4: u32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlatHistoricalPublicSourceV4 {
    pub context: HistoricalSourceContextV7,
    pub stack_item_kind: StackItemKindV2,
    pub model_object_index: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FlatScoringExtensionsV4 {
    /// Only newly introduced physical rows, in V4 registration order. Rows
    /// reused from common public or legitimately known groups are excluded.
    pub appended_object_indices: Vec<u32>,
    pub pending_cast_object_cost: Option<FlatPendingCastObjectCostV3>,
    pub decision_local_library: Option<FlatDecisionLocalLibraryV3>,
    pub historical_public_sources: Vec<FlatHistoricalPublicSourceV4>,
    pub pending_chosen_creature_cost: Option<FlatPendingChosenCreatureCostV3>,
    pub finalized_chosen_creature_costs: Vec<FlatFinalizedChosenCreatureCostV3>,
    pub pending_ward_payment: Option<FlatWardPaymentV3>,
    pub queued_ward_payments: Vec<FlatQueuedWardPaymentV3>,
    /// FlatV7 only: the London facts of a pregame decision
    /// (`rl_session::pauper_london_v1`). None at every in-game decision; the
    /// V4 tensorizer refuses a decision where it is Some.
    pub london_pregame: Option<FlatLondonPregameV7>,
    /// The decision belongs to a CubeV1 session
    /// (`FlatActionContractModeV1::CubeV1`). The V4/V7 tensorizer then admits
    /// the CubeV1 action rows `native_flat_tensorizer_v2::ActionRowsV3`
    /// names; false for every frozen mode, which keeps refusing them.
    pub cube_flat_action_v1: bool,
    /// The decision was encoded inside the FlatV9 action-coverage scope
    /// (`flat_policy_v6::v9_scope_v1`, design v8 B2) of a CubeV1 session.
    /// The native tensorizer admits the FlatV9 Cube rows (legend and
    /// stack-item targets) only when it is set, so FlatV4, V7 and V8 scoring
    /// of the same Cube session keeps refusing them.
    pub cube_flat_action_v9: bool,
    /// FlatV9 stack-item targets (design v8 B20): the appended detached
    /// rows of departed or divergent captured sources, group
    /// HistoricalStackTarget. Each is also in `appended_object_indices`.
    /// Empty unless `cube_flat_action_v9`.
    pub cube_v9_stack_target_rows: Vec<u32>,
}

/// Public London facts at a pregame decision, actor-relative `[self,
/// opponent]` (design docs/design/pauper_london_mulligans_v1.md, section 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatLondonPregameV7 {
    /// The bottom phase; otherwise the announcement phase.
    pub bottom: bool,
    pub mulligans_taken: [u8; 2],
    pub kept: [bool; 2],
    /// Announced a mulligan in the current round.
    pub announced_mulligan: [bool; 2],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FlatDecisionV4 {
    pub binding: FlatActionDecisionBindingV3,
    pub globals: FlatGlobalsV2,
    pub extensions: FlatScoringExtensionsV4,
}

/// The common value types are storage layouts, not a V2 identity assertion.
/// Construction is crate-private. Public accessors expose validated scorer data.
#[derive(Clone, Copy)]
pub struct FlatScoringDecisionViewV4<'a> {
    common: FlatScoringDecisionViewV2<'a>,
    extensions: &'a FlatScoringExtensionsV4,
}

impl<'a> FlatScoringDecisionViewV4<'a> {
    pub(crate) fn new(
        common: FlatScoringDecisionViewV2<'a>,
        extensions: &'a FlatScoringExtensionsV4,
    ) -> Self {
        Self { common, extensions }
    }

    pub fn common(self) -> FlatScoringDecisionViewV2<'a> {
        self.common
    }

    pub fn extensions(self) -> &'a FlatScoringExtensionsV4 {
        self.extensions
    }
}

#[derive(Default)]
pub(crate) struct FlatDecisionEncoderV4 {
    pub(crate) common: FlatDecisionEncoderV2,
}

#[cfg(all(test, feature = "eternal-fixtures"))]
thread_local! {
    static OBSERVATIONS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many observations V4 scores on this thread have built themselves since
/// the last call.
#[cfg(all(test, feature = "eternal-fixtures"))]
pub(crate) fn take_observations_built_v1() -> usize {
    OBSERVATIONS_BUILT.with(|count| count.replace(0))
}

impl FastActorSessionV1 {
    /// V4 sibling of `encode_current_flat_scoring_decision_owned_v3`,
    /// reachable (compiles, callable, tested) from the same
    /// `expanded_deck_training_v1`-family scoring entry point shape without
    /// switching existing callers. Native search collection V3 explicitly opts in.
    pub(crate) fn encode_current_flat_scoring_decision_owned_v4(
        &self,
        expected: FastActorDecisionV1,
        encoder: &mut FlatDecisionEncoderV4,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<FlatDecisionV4, FlatDecisionErrorV2> {
        self.encode_observed_flat_scoring_decision_owned_v4(expected, None, encoder, buffers)
    }

    /// [`Self::encode_current_flat_scoring_decision_owned_v4`] for a caller
    /// that may already have this decision's `flat_policy_observation_v4`.
    pub(crate) fn encode_observed_flat_scoring_decision_owned_v4(
        &self,
        expected: FastActorDecisionV1,
        observation: Option<ObservationV6>,
        encoder: &mut FlatDecisionEncoderV4,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<FlatDecisionV4, FlatDecisionErrorV2> {
        crate::rl::scoring_extensions_v4::during_score(
            self.game_state(),
            crate::kernel_native_search_opponent_v1::player_id_v1(expected.acting_player),
            self.is_cube_v1(),
            || self.build_flat_scoring_decision_v4(expected, observation, encoder, buffers),
        )
    }

    /// The observation the V4 scorer family encodes: the caller's, or a new
    /// one. Building it describes every visible card, the largest part of a
    /// score, so a caller that already has it hands it on.
    pub(crate) fn scorer_observation_v4(
        &self,
        expected: FastActorDecisionV1,
        observation: Option<ObservationV6>,
    ) -> Result<ObservationV6, FlatActionDecisionSliceErrorV1> {
        match observation {
            Some(observation) => Ok(observation),
            None => {
                #[cfg(all(test, feature = "eternal-fixtures"))]
                OBSERVATIONS_BUILT.with(|count| count.set(count.get() + 1));
                self.flat_policy_observation_v4(expected)
            }
        }
    }

    fn build_flat_scoring_decision_v4(
        &self,
        expected: FastActorDecisionV1,
        observation: Option<ObservationV6>,
        encoder: &mut FlatDecisionEncoderV4,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<FlatDecisionV4, FlatDecisionErrorV2> {
        let observation = if self.is_cube_v1() {
            let observation = self.scorer_observation_v4(expected, observation)?;
            if observation.projection.public_shroud.is_some() {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let actor =
                crate::kernel_native_search_opponent_v1::player_id_v1(observation.acting_player);
            let cube_v6 =
                crate::rl::policy_observation_extensions_cube_v1(self.game_state(), actor)
                    .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
            let cube_v7 =
                crate::policy_observation_v7::policy_observation_extensions_v7_for_cube_v1(
                    self.game_state(),
                    actor,
                )
                .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
            // Inside the FlatV9 scope the Cube builders accept a life-payment
            // Ward, so the frozen rows are compared with that flag set too
            // (design v8 B7); outside it the frozen builder keeps refusing.
            let frozen_v7 = if crate::flat_policy_v6::in_v9_scope_v1() {
                crate::policy_observation_v7::policy_observation_extensions_v7_accepting_life_ward(
                    self.game_state(),
                    actor,
                )
            } else {
                crate::policy_observation_v7::policy_observation_extensions_v7(
                    self.game_state(),
                    actor,
                )
            }
            .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
            // The common builder is golden-bound. Prove its frozen rows are
            // exactly the separately produced Cube rows before consuming them.
            // The one allowed difference is a decision-local library that only
            // CubeV1 builds (`rl::cube_v1_decision_local_library`), which the
            // common builder then consumes from the Cube producer.
            let mut cube_v7_frozen_rows = cube_v7.clone();
            if frozen_v7.decision_local_library.is_none() {
                cube_v7_frozen_rows.decision_local_library = None;
            }
            if observation.extensions != cube_v6 || cube_v7_frozen_rows != frozen_v7 {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            Some(observation)
        } else {
            observation
        };
        let mut decision =
            encoder
                .common
                .build_scoring_owned_v4(self, expected, observation, buffers)?;
        // FlatV7: the London facts of a pregame decision; None in-game.
        decision.extensions.london_pregame = self
            .flat_london_pregame_v7()
            .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
        decision.extensions.cube_flat_action_v1 = self.is_cube_v1();
        decision.extensions.cube_flat_action_v9 =
            self.is_cube_v1() && crate::flat_policy_v6::in_v9_scope_v1();
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::PlayerId;
    use crate::native_flat_tensorizer_v4::{NativeFlatDecisionTensorV4, NativeFlatTensorizerV4};
    use crate::policy_observation_v7::HistoricalSourceContextV7;
    use crate::rl_session::{
        avenging_hunter_undercity_arena_choose_targets_state_v1, hidden_order_triggers_state_v1,
        shuffle_trigger_source_into_library_v1, FastActorResponseV1, FastActorSessionV1,
    };

    #[derive(Debug, Default, PartialEq, Eq)]
    struct OwnedScoringV4 {
        objects: Vec<crate::flat_policy_v2::FlatObjectCoreV2>,
        relations: Vec<crate::flat_policy_v2::FlatRelationV2>,
        object_subtypes: Vec<crate::flat_policy_v2::FlatObjectSubtypeV2>,
        ability_uses: Vec<crate::flat_policy_v2::FlatObjectAbilityUseV2>,
        goads: Vec<crate::flat_policy_v2::FlatObjectGoadV2>,
        completed_dungeons: Vec<crate::flat_policy_v2::FlatCompletedDungeonV2>,
        effect_subtype_changes: Vec<crate::flat_policy_v2::FlatEffectSubtypeChangeV2>,
        context_path_elements: Vec<crate::flat_policy_v2::FlatContextPathElementV2>,
        actions: Vec<crate::flat_policy_v2::FlatScorerActionCoreV2>,
        action_refs: Vec<crate::flat_policy_v2::FlatScorerActionRefV2>,
    }

    impl OwnedScoringV4 {
        fn buffers(&mut self) -> FlatScoringOwnedBuffersV2<'_> {
            FlatScoringOwnedBuffersV2 {
                objects: &mut self.objects,
                relations: &mut self.relations,
                object_subtypes: &mut self.object_subtypes,
                ability_uses: &mut self.ability_uses,
                goads: &mut self.goads,
                completed_dungeons: &mut self.completed_dungeons,
                effect_subtype_changes: &mut self.effect_subtype_changes,
                context_path_elements: &mut self.context_path_elements,
                actions: &mut self.actions,
                action_refs: &mut self.action_refs,
            }
        }

        fn encode(
            &mut self,
            session: &FastActorSessionV1,
        ) -> Result<FlatDecisionV4, FlatDecisionErrorV2> {
            let FastActorResponseV1::Decision(expected) = session.current_response() else {
                panic!(
                    "fixture is not a live decision: {:?}",
                    session.current_response()
                );
            };
            session.encode_current_flat_scoring_decision_owned_v4(
                expected,
                &mut FlatDecisionEncoderV4::default(),
                &mut self.buffers(),
            )
        }

        fn view<'a>(&'a self, decision: &'a FlatDecisionV4) -> FlatScoringDecisionViewV4<'a> {
            FlatScoringDecisionViewV4::new(
                FlatScoringDecisionViewV2::new(
                    &decision.globals,
                    &self.objects,
                    &self.relations,
                    &self.object_subtypes,
                    &self.ability_uses,
                    &self.goads,
                    &self.completed_dungeons,
                    &self.effect_subtype_changes,
                    &self.context_path_elements,
                    &self.actions,
                    &self.action_refs,
                ),
                &decision.extensions,
            )
        }
    }

    #[test]
    fn v4_scoped_extensions_match_rebuilt_rows_tensors_and_outputs() {
        use crate::native_flat_tensorizer_v4::encoded_decision_view_v4;
        use crate::native_policy_value_net_v1::{
            NativePolicyValueModelConfigV1, NativePolicyValueNetV1,
        };
        use crate::rl::scoring_extensions_v4::take_counts;

        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let compare = |session: FastActorSessionV1| {
            let FastActorResponseV1::Decision(expected) = session.current_response() else {
                panic!("missing decision");
            };
            take_counts();
            let mut control = OwnedScoringV4::default();
            let rebuilt = session
                .build_flat_scoring_decision_v4(
                    expected,
                    None,
                    &mut FlatDecisionEncoderV4::default(),
                    &mut control.buffers(),
                )
                .unwrap();
            assert_eq!(take_counts(), (0, 0));
            let mut actual = OwnedScoringV4::default();
            let scored = actual.encode(&session).unwrap();
            assert_eq!(take_counts(), (1, 2), "one build and two hits in one score");
            assert_eq!(scored, rebuilt);
            assert_eq!(actual, control);

            let encode = |view| {
                let mut tensorizer = NativeFlatTensorizerV4::default();
                let mut tensor = NativeFlatDecisionTensorV4::default();
                tensorizer.fill(view, &mut tensor).unwrap();
                let canonical = tensorizer.canonical_observation_v1().to_vec();
                assert!(!canonical.is_empty());
                let output = model
                    .forward_feature_transfer_v4(encoded_decision_view_v4(&tensor))
                    .unwrap();
                assert_eq!(output.logits.len(), expected.legal_action_count as usize);
                assert!(!output.logits.is_empty());
                let t = &tensor.common;
                let bits = t
                    .state
                    .iter()
                    .chain(&t.object_features)
                    .chain(&t.edge_features)
                    .chain(&t.action_features)
                    .chain(&t.action_ref_features)
                    .chain(&output.logits)
                    .chain([&output.value])
                    .map(|v| v.to_bits())
                    .collect::<Vec<_>>();
                (canonical, tensor, bits)
            };
            assert_eq!(encode(actual.view(&scored)), encode(control.view(&rebuilt)));
            scored.extensions
        };
        for actor in [PlayerId::P0, PlayerId::P1] {
            let state = crate::rl_session::search_library_fixture_v3(
                actor,
                0,
                &["Forest", "Forest", "Island"],
                false,
                false,
                false,
            );
            assert!(compare(FastActorSessionV1::from_v3_fixture_state(state))
                .decision_local_library
                .is_some());
        }

        let (mut state, hunter) =
            crate::rl_session::avenging_hunter_hidden_source_with_stack_historical_rows_state_v1();
        shuffle_trigger_source_into_library_v1(&mut state, hunter, PlayerId::P0);
        let rows = compare(FastActorSessionV1::from_v3_fixture_state(state));
        use HistoricalSourceContextV7::{PendingTrigger, Stack};
        assert_eq!(
            rows.historical_public_sources
                .iter()
                .map(|row| row.context)
                .collect::<Vec<_>>(),
            [
                Stack { stack_index: 1 },
                Stack { stack_index: 2 },
                PendingTrigger { position: 0 }
            ]
        );
    }

    #[test]
    fn v4_failed_score_drops_the_entry_and_preserves_the_published_rows() {
        use crate::rl::scoring_extensions_v4::take_counts;
        let session = FastActorSessionV1::from_v3_fixture_state(public_counter_state_v1().0);
        let mut control = OwnedScoringV4::default();
        let expected = control.encode(&session).unwrap();
        let mut output = OwnedScoringV4::default();
        assert_eq!(output.encode(&session).unwrap(), expected);
        take_counts();
        for (oil, error) in [
            (0, FlatDecisionErrorV2::UnsupportedVisibleObservation),
            (1, FlatDecisionErrorV2::ObservationContract),
        ] {
            let (mut state, card) = public_counter_state_v1();
            state.objects.get_mut(card).counters.charge = 1;
            state.objects.get_mut(card).counters.oil = oil;
            let bad = FastActorSessionV1::from_v3_fixture_state(state);
            assert_eq!(output.encode(&bad), Err(error));
            assert_eq!(take_counts(), (1, 1));
            assert_eq!(output, control);
            crate::rl::policy_observation_extensions_v6(bad.game_state(), PlayerId::P0).unwrap();
            assert_eq!(take_counts(), (0, 0));
            assert_eq!(output.encode(&session).unwrap(), expected);
            assert_eq!(take_counts(), (1, 2));
            assert_eq!(output, control);
        }
    }

    #[cfg(not(feature = "limited-fdn-fixtures"))]
    #[test]
    fn v4_discard_projection_and_cube_keep_their_own_producers() {
        use crate::engine::{self, Action};
        use crate::policy_observation_v6::tests::{advance_to_end_for, put, ready_state};
        use crate::rl::scoring_extensions_v4::take_counts;
        let mut state = ready_state();
        for _ in 0..4 {
            put(&mut state, PlayerId::P0, "Island", crate::state::Zone::Hand);
            put(&mut state, PlayerId::P0, "Snap", crate::state::Zone::Hand);
        }
        // A large hand alone takes the short cleanup path in the base
        // catalog. Real damage must remain on the live board at discard.
        let card = put(
            &mut state,
            PlayerId::P0,
            "Myr Enforcer",
            crate::state::Zone::Battlefield,
        );
        state.objects.get_mut(card).damage = 2;
        state.players[0].lands_played_this_turn = 1;
        advance_to_end_for(&mut state, PlayerId::P0);
        for _ in 0..2 {
            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        }
        let cleanup = FastActorSessionV1::from_v3_fixture_state(state);
        assert!(engine::ordinary_cleanup_v1::newly_staged_discard(
            cleanup.game_state()
        ));
        assert_eq!(cleanup.game_state().objects.get(card).damage, 2);
        let FastActorResponseV1::Decision(discard) = cleanup.current_response() else {
            panic!("missing discard");
        };
        let projected = cleanup.flat_policy_observation_v4(discard).unwrap();
        assert_eq!(projected.projection.surface.battlefield[0][0].damage, 0);
        let cube = FastActorSessionV1::from_cube_v1_fixture_state(public_counter_state_v1().0);
        assert!(cube.is_cube_v1() && cube.game_state().engine.pending_discard.is_none());
        for session in [&cleanup, &cube] {
            take_counts();
            let mut actual = OwnedScoringV4::default();
            let scored = actual.encode(session).unwrap();
            assert_eq!(take_counts(), (0, 0));
            assert_eq!(scored.extensions.cube_flat_action_v1, session.is_cube_v1());
        }
    }

    fn public_counter_state_v1() -> (crate::state::GameState, crate::ids::ObjectId) {
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::Zone;

        let mut state = ready_state();
        let card = put(&mut state, PlayerId::P0, "Mountain", Zone::Battlefield);
        put(&mut state, PlayerId::P0, "Mountain", Zone::Hand);
        (state, card)
    }

    #[test]
    fn v4_public_charge_counters_are_unsupported_visible_observation() {
        let (mut state, card) = public_counter_state_v1();
        state.objects.get_mut(card).counters.charge = 1;
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("expected a live decision");
        };
        let observation = session.flat_policy_observation_v4(expected).unwrap();
        assert_eq!(
            observation.projection.surface.battlefield[0][0]
                .counters
                .charge,
            1
        );
        assert_eq!(
            OwnedScoringV4::default().encode(&session).map(|_| ()),
            Err(FlatDecisionErrorV2::UnsupportedVisibleObservation)
        );
    }

    #[test]
    fn v4_public_oil_and_net_counters_remain_observation_contract_faults() {
        for (oil, net, charge) in [(1, 0, 0), (0, 1, 0), (1, 0, 1), (0, 1, 1)] {
            let (mut state, card) = public_counter_state_v1();
            let counters = &mut state.objects.get_mut(card).counters;
            counters.oil = oil;
            counters.net = net;
            counters.charge = charge;
            let session = FastActorSessionV1::from_v3_fixture_state(state);
            assert_eq!(
                OwnedScoringV4::default().encode(&session).map(|_| ()),
                Err(FlatDecisionErrorV2::ObservationContract),
                "oil={oil} net={net} charge={charge}"
            );
        }
    }

    /// Mox Diamond resolving for P0, stopped at its entry choice. With no
    /// land card in hand the only legal answer is "put it into the
    /// graveyard": `ChooseEffectOption` with one option.
    #[cfg(feature = "eternal-fixtures")]
    fn mox_diamond_entry_choice_v1(land_in_hand: bool) -> (FastActorSessionV1, u16) {
        use crate::engine::{self, Action, Decision};
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::Zone;

        let mut state = ready_state();
        let mox = put(&mut state, PlayerId::P0, "Mox Diamond", Zone::Hand);
        if land_in_hand {
            put(&mut state, PlayerId::P0, "Mountain", Zone::Hand);
        }
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(mox)).unwrap();
        let option_count = loop {
            match engine::advance_until_decision(&mut state) {
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => {
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
                }
                Decision::ChooseEffectOption {
                    player,
                    source,
                    option_count,
                } => {
                    assert_eq!((player, source), (PlayerId::P0, mox));
                    break option_count;
                }
                other => panic!("unexpected decision before the entry choice: {other:?}"),
            }
        };
        (
            FastActorSessionV1::from_v3_fixture_state(state),
            option_count,
        )
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn v4_mox_diamond_single_option_entry_choice_is_unsupported_legal_action() {
        use crate::rl_session::FlatActionDecisionSliceErrorV1;

        let (session, option_count) = mox_diamond_entry_choice_v1(false);
        assert_eq!(option_count, 1);
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("expected the entry choice");
        };
        assert_eq!(decision.legal_action_count, 1);
        let refusal = OwnedScoringV4::default().encode(&session).map(|_| ());
        assert_eq!(
            refusal,
            Err(FlatDecisionErrorV2::Action(
                FlatActionDecisionSliceErrorV1::UnsupportedLegalAction
            ))
        );
        assert_eq!(
            crate::encoder_refusal_kind_v1::encoder_refusal_kind_v1(&refusal.unwrap_err()),
            "Action(UnsupportedLegalAction)"
        );
        // The same choice with a land card to discard has a row.
        let (session, option_count) = mox_diamond_entry_choice_v1(true);
        assert_eq!(option_count, 2);
        assert!(OwnedScoringV4::default().encode(&session).is_ok());
    }

    fn stack_fixture_v1(actor: PlayerId, hidden_variant: bool) -> FastActorSessionV1 {
        use crate::engine::{self, Action, Decision};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{Target, Zone};
        let opponent = if actor == PlayerId::P0 {
            PlayerId::P1
        } else {
            PlayerId::P0
        };
        let mut state = crate::policy_observation_v6::tests::ready_state_with_turn_authority(actor);
        if hidden_variant {
            put(&mut state, opponent, "Gut Shot", Zone::Hand);
        }
        let target = put(&mut state, opponent, "Tolarian Terror", Zone::Battlefield);
        let spells = ["Lightning Bolt", "Lightning Bolt"]
            .map(|name| put(&mut state, actor, name, Zone::Hand));
        // Keep a real choice for this actor after both casts. The session skips
        // forced passes, which would otherwise expose the opponent's own hand.
        put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        if !hidden_variant {
            put(&mut state, opponent, "Lotus Petal", Zone::Hand);
        }
        for owner in [actor, opponent] {
            for name in if hidden_variant {
                ["Mountain", "Forest"]
            } else {
                ["Forest", "Mountain"]
            } {
                put(&mut state, owner, name, Zone::Library);
            }
        }
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 8;
        for spell in spells {
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            engine::issue_and_step_for_test(
                &mut state,
                Action::ChooseTarget(Target::Object(target)),
            )
            .unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
        }
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("expected stack decision");
        };
        assert_eq!(decision.acting_player as usize, actor.index());
        session
    }

    fn issue567_ninjutsu_worlds(
        actor: PlayerId,
        enable_knowledge: impl FnOnce(&mut crate::state::GameState),
        activate_twice: bool,
    ) -> [[crate::state::GameState; 2]; 2] {
        use crate::engine::{self, Action, Decision};
        use crate::event::{self, ProposedEvent};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state_with_turn_authority};
        use crate::state::{Step, Zone};

        let mut initial = ready_state_with_turn_authority(actor);
        enable_knowledge(&mut initial);
        let observer = actor.opponent();
        let known = put(
            &mut initial,
            actor,
            "Ninja of the Deep Hours",
            Zone::Battlefield,
        );
        event::propose_and_commit(&mut initial, ProposedEvent::zone_change(known, Zone::Hand));
        let hidden = put(
            &mut initial,
            actor,
            "Ninja of the Deep Hours",
            Zone::Library,
        );
        assert_eq!(initial.draw_card(actor), Some(hidden));
        assert_eq!(initial.known_hand_cards(observer, actor)[0].object, known);

        let attackers = ["Faerie Seer", "Faerie Miscreant"].map(|name| {
            let id = put(&mut initial, actor, name, Zone::Battlefield);
            initial.objects.get_mut(id).tapped = true;
            id
        });
        initial.step = Step::DeclareBlockers;
        initial.engine.combat.attackers_declared = true;
        initial.engine.combat.blockers_declared = true;
        initial.engine.combat.attackers = attackers.to_vec();
        initial.players[actor.index()].mana_pool[ManaColor::U.pool_index()] =
            if activate_twice { 4 } else { 2 };
        // Give the observer a real response, so the session cannot skip this
        // decision as a forced pass.
        put(&mut initial, observer, "Lightning Bolt", Zone::Hand);
        initial.players[observer.index()].mana_pool[ManaColor::R.pool_index()] = 1;

        [known, hidden].map(|ninja| {
            let mut state = initial.clone();
            let sources = if activate_twice {
                vec![known, ninja]
            } else {
                vec![ninja]
            };
            for (source, returned) in sources.into_iter().zip(attackers) {
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::CastSpellOrPass { activatable_abilities, .. }
                        if activatable_abilities.contains(&(source, 0))
                ));
                engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0))
                    .unwrap();
                if let Decision::ChooseCostTargets { candidates, .. } =
                    engine::advance_until_decision(&mut state)
                {
                    assert!(candidates.contains(&returned));
                    engine::issue_and_step_for_test(&mut state, Action::ChooseCostTarget(returned))
                        .unwrap();
                }
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::CastSpellOrPass { .. }
                ));
                assert_eq!(state.objects.get(returned).zone, Zone::Hand);
            }
            assert_eq!(state.stack.last().unwrap().source, ninja);
            assert_eq!(state.objects.get(ninja).zone, Zone::Hand);

            if state.priority_player == actor {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert_eq!(state.priority_player, observer);
            let stacked = state.clone();
            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.stack.len(), usize::from(activate_twice));
            assert_eq!(state.objects.get(ninja).zone, Zone::Battlefield);
            if state.priority_player == actor {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            assert_eq!(state.priority_player, observer);
            [stacked, state]
        })
    }

    #[test]
    fn pauper_search_skips_either_hidden_copy_of_the_same_public_ability() {
        use crate::regret_census_v1::stage4a::pauper_play::opponent_hand_ability;
        for actor in [PlayerId::P0, PlayerId::P1] {
            for [stacked, resolved] in issue567_ninjutsu_worlds(
                actor,
                crate::state::GameState::enable_hand_knowledge_by_name_v2,
                false,
            ) {
                assert!(opponent_hand_ability(&stacked, actor.opponent()));
                assert!(!opponent_hand_ability(&resolved, actor.opponent()));
            }
        }
    }

    fn issue567_ninja_row_count(state: &crate::state::GameState, actor: PlayerId) -> usize {
        let observation = crate::rl::observe_policy_v5(
            state,
            &crate::policy_surface_v5::PolicySurfaceV5::new(),
            actor.opponent(),
            0,
            0,
            0,
            1,
        )
        .unwrap();
        observation.known_hand_cards[actor.index()]
            .iter()
            .filter(|row| row.card_name == "Ninja of the Deep Hours")
            .count()
    }

    #[test]
    fn issue567_ambiguous_ninjutsu_reveal_has_identical_opponent_tensors() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let [known, hidden] = issue567_ninjutsu_worlds(
                actor,
                crate::state::GameState::enable_hand_knowledge_by_name_v2,
                false,
            );
            let mut encoder = FlatDecisionEncoderV4::default();
            for ((known, hidden), expected) in known.into_iter().zip(hidden).zip([1, 0]) {
                assert_eq!(issue567_ninja_row_count(&known, actor), expected);
                assert_eq!(issue567_ninja_row_count(&hidden, actor), expected);
                let tensors = [known, hidden]
                    .map(|state| issue567_tensor(state, actor.opponent(), &mut encoder));
                assert_eq!(tensors[0], tensors[1], "observer tensor for {actor:?}");
            }
        }
    }

    fn issue567_encode(
        state: crate::state::GameState,
        observer: PlayerId,
        encoder: &mut FlatDecisionEncoderV4,
    ) -> (OwnedScoringV4, FlatDecisionV4) {
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected an observer response decision");
        };
        assert_eq!(current.acting_player as usize, observer.index());
        assert!(current.legal_action_count >= 2);
        let mut owned = OwnedScoringV4::default();
        let decision = session
            .encode_current_flat_scoring_decision_owned_v4(current, encoder, &mut owned.buffers())
            .unwrap();
        (owned, decision)
    }

    fn issue567_tensor(
        state: crate::state::GameState,
        observer: PlayerId,
        encoder: &mut FlatDecisionEncoderV4,
    ) -> (
        crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2,
        Vec<i64>,
    ) {
        let (owned, decision) = issue567_encode(state, observer, encoder);
        issue567_tensor_view(owned.view(&decision))
    }

    fn issue567_tensor_view(
        view: FlatScoringDecisionViewV4<'_>,
    ) -> (
        crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2,
        Vec<i64>,
    ) {
        use crate::native_flat_tensorizer_v2::NativeFlatDecisionTensorV2;
        use crate::native_flat_tensorizer_v8::NativeFlatTensorizerV8;

        let mut tensor = NativeFlatDecisionTensorV2::default();
        let mut pairing = Vec::new();
        let mut tensorizer = NativeFlatTensorizerV8::default();
        tensorizer.set_state_digest_v1(true);
        tensorizer.fill(view, &mut tensor, &mut pairing).unwrap();
        (tensor, pairing)
    }

    /// `actor` sacrifices a permanent for the bargain of Beseech the Mirror.
    /// Returns the games where `actor` and then the opponent has priority, and
    /// the permanent.
    #[cfg(feature = "eternal-fixtures")]
    fn issue1654_bargained(
        actor: PlayerId,
        owner: PlayerId,
        paid: &str,
    ) -> ([crate::state::GameState; 2], crate::ids::ObjectId) {
        use crate::engine::{self, Action, Decision};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state_with_turn_authority};
        use crate::state::Zone;

        let mut state = ready_state_with_turn_authority(actor);
        for player in [PlayerId::P0, PlayerId::P1] {
            for name in ["Island", "Forest", "Mountain", "Swamp"] {
                put(&mut state, player, name, Zone::Library);
            }
            // Each player keeps a response, so that no pass is forced.
            put(&mut state, player, "Lightning Bolt", Zone::Hand);
            state.players[player.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        }
        let paid = put(&mut state, owner, paid, Zone::Battlefield);
        if owner != actor {
            state.players[owner.index()].battlefield.clear();
            state.players[actor.index()].battlefield.push(paid);
            state.objects.get_mut(paid).controller = actor;
        }
        let beseech = put(&mut state, actor, "Beseech the Mirror", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 4;
        engine::advance_until_decision(&mut state);
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(beseech)).unwrap();
        loop {
            let action = match engine::advance_until_decision(&mut state) {
                Decision::ChooseEffectOption { .. } => Action::ChooseEffectOption(1),
                Decision::ChooseCostTargets { .. } => Action::ChooseCostTarget(paid),
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("unexpected choice: {other:?}"),
            };
            engine::issue_and_step_for_test(&mut state, action).unwrap();
        }
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.priority_player, actor);
        let mut passed = state.clone();
        engine::issue_and_step_for_test(&mut passed, Action::Pass).unwrap();
        engine::advance_until_decision(&mut passed);
        assert_eq!(passed.priority_player, actor.opponent());
        ([state, passed], paid)
    }

    /// The object and relation rows that the first flat encoder shows to
    /// `viewer`, who has priority.
    #[cfg(feature = "eternal-fixtures")]
    fn issue1654_first_rows(
        state: &crate::state::GameState,
        viewer: PlayerId,
    ) -> (
        Vec<crate::flat_policy_v1::FlatObjectCoreV1>,
        Vec<crate::flat_policy_v1::FlatRelationV1>,
    ) {
        use crate::flat_policy_v1::{FlatDecisionEncoderV1, FlatScoringOwnedBuffersV1};

        // The first encoder reads only a session of its own version.
        let template = FastActorSessionV1::reset_with_limits(23, 91, 10_000, 10_000);
        let session =
            FastActorSessionV1::import_infoset_with_surface_v1(&template, state.clone(), 0, None);
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected a decision");
        };
        assert_eq!(current.acting_player as usize, viewer.index());
        let (mut objects, mut relations) = (Vec::new(), Vec::new());
        session
            .encode_current_flat_scoring_decision_owned_v1(
                current,
                &mut FlatDecisionEncoderV1::default(),
                &mut FlatScoringOwnedBuffersV1 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut Vec::new(),
                    ability_uses: &mut Vec::new(),
                    goads: &mut Vec::new(),
                    completed_dungeons: &mut Vec::new(),
                    effect_subtype_changes: &mut Vec::new(),
                    context_path_elements: &mut Vec::new(),
                    actions: &mut Vec::new(),
                    action_refs: &mut Vec::new(),
                },
            )
            .unwrap();
        (objects, relations)
    }

    /// How many paid cards both flat encoders show to `viewer`. A card that is
    /// still where the payment put it has a single row, so this counts the
    /// relations from a spell to its payment.
    #[cfg(feature = "eternal-fixtures")]
    fn issue1654_paid_relations(state: &crate::state::GameState, viewer: PlayerId) -> [usize; 2] {
        use crate::flat_policy_v1::FlatRelationRoleV1;
        use crate::flat_policy_v2::FlatRelationRoleV2;

        let (_, first) = issue1654_first_rows(state, viewer);
        let mut encoder = FlatDecisionEncoderV4::default();
        let (second, _) = issue567_encode(state.clone(), viewer, &mut encoder);
        let first = first
            .iter()
            .filter(|relation| relation.role == FlatRelationRoleV1::PaidCost);
        let second = second
            .relations
            .iter()
            .filter(|relation| relation.role == FlatRelationRoleV2::PaidCost);
        [first.count(), second.count()]
    }

    /// Blightsteel Colossus pays for a spell and is shuffled into a library
    /// (#1654). No observation, tensor or flat row tells either player where it
    /// is, also after a reload and after its owner drew a card. The name starts
    /// with issue567, because CI runs those tests with these cards.
    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue567_a_payment_shuffled_into_a_library_stays_hidden() {
        use crate::event::{propose_and_commit, ProposedEvent};
        use crate::policy_surface_v5::PolicySurfaceV5;
        use crate::rl::{observe_policy_v5, observe_policy_v6, observe_v2};
        use crate::state::{GameState, Zone};
        use crate::surface_v2::HarnessSurfaceV2;

        // Everything `viewer` is shown while they have priority.
        let shown = |state: &GameState, viewer: PlayerId| {
            let surface = PolicySurfaceV5::new();
            let harness = observe_v2(state, &HarnessSurfaceV2::new(), viewer, 0).unwrap();
            let v5 = observe_policy_v5(state, &surface, viewer, 0, 0, 0, 1).unwrap();
            let v6 = observe_policy_v6(state, &surface, viewer, 0, 0, 0, 1).unwrap();
            let rows = issue1654_first_rows(state, viewer);
            let mut encoder = FlatDecisionEncoderV4::default();
            let tensor = issue567_tensor(state.clone(), viewer, &mut encoder);
            let text = [
                serde_json::to_string(&harness).unwrap(),
                serde_json::to_string(&v5).unwrap(),
                serde_json::to_string(&v6).unwrap(),
            ];
            (text, rows, tensor)
        };
        let reload = |state: &GameState| -> GameState {
            serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
        };

        for actor in [PlayerId::P0, PlayerId::P1] {
            for owner in [PlayerId::P0, PlayerId::P1] {
                // A payment in a graveyard is shown to both.
                let (public, _) = issue1654_bargained(actor, owner, "Great Furnace");
                for (state, viewer) in public.iter().zip([actor, actor.opponent()]) {
                    assert_eq!(issue1654_paid_relations(state, viewer), [1, 1]);
                }

                let (hidden, colossus) = issue1654_bargained(actor, owner, "Blightsteel Colossus");
                for (state, viewer) in hidden.iter().zip([actor, actor.opponent()]) {
                    assert_eq!(state.objects.get(colossus).zone, Zone::Library);
                    assert_eq!(issue1654_paid_relations(state, viewer), [0, 0]);
                    let seen = shown(state, viewer);
                    for text in &seen.0 {
                        assert!(!text.contains(&format!("\"arena_id\":{},", colossus.0)));
                    }
                    assert!(seen == shown(&reload(state), viewer), "after a reload");

                    // The Colossus at each place of the library, and what the
                    // other player sees once its owner drew the top card.
                    let mut after_draw = Vec::new();
                    for place in 0..state.players[owner.index()].library.len() {
                        let mut other = state.clone();
                        let library = &mut other.players[owner.index()].library;
                        library.retain(|&card| card != colossus);
                        library.insert(place, colossus);
                        assert!(seen == shown(&other, viewer), "place {place}");
                        if viewer != owner {
                            propose_and_commit(&mut other, ProposedEvent::draw(owner));
                            let drawn = other.objects.get(colossus).zone == Zone::Hand;
                            assert_eq!(drawn, place == 0);
                            for state in [reload(&other), other] {
                                after_draw.push(shown(&state, viewer));
                            }
                        }
                    }
                    for view in &after_draw {
                        assert!(*view == after_draw[0], "after a draw");
                    }
                }
            }
        }
    }

    #[test]
    fn issue567_two_stack_items_do_not_link_equal_or_distinct_sources() {
        let actor = PlayerId::P0;
        let [[same, _], [different, _]] = issue567_ninjutsu_worlds(
            actor,
            crate::state::GameState::enable_hand_knowledge_by_name_v2,
            true,
        );
        assert_eq!(same.stack.len(), 2);
        assert_eq!(different.stack.len(), 2);
        assert_eq!(same.stack[0].source, same.stack[1].source);
        assert_ne!(different.stack[0].source, different.stack[1].source);
        let mut encoder = FlatDecisionEncoderV4::default();
        assert_eq!(
            issue567_tensor(same, actor.opponent(), &mut encoder),
            issue567_tensor(different, actor.opponent(), &mut encoder),
        );
    }

    #[test]
    fn issue567_monstrous_emergence_keeps_public_cost_without_identifying_a_copy() {
        use crate::engine::{self, Action, Decision};
        use crate::flat_policy_v2::{FlatObjectGroupV2, FlatRelationRoleV2};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::state::{Target, Zone};

        let mut initial = ready_state();
        initial.enable_hand_knowledge_by_name_v2();
        let actor = PlayerId::P0;
        let observer = actor.opponent();
        let spell = put(&mut initial, actor, "Monstrous Emergence", Zone::Hand);
        let known = put(&mut initial, actor, "Avenging Hunter", Zone::Hand);
        let hidden = put(&mut initial, actor, "Avenging Hunter", Zone::Hand);
        initial.reveal_hand_card(observer, actor, known).unwrap();
        put(&mut initial, actor, "Sacred Cat", Zone::Battlefield);
        let target = put(&mut initial, observer, "Tinder Wall", Zone::Battlefield);
        put(&mut initial, observer, "Lightning Bolt", Zone::Hand);
        initial.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 2;
        initial.players[observer.index()].mana_pool[ManaColor::R.pool_index()] = 1;
        engine::issue_and_step_for_test(&mut initial, Action::CastSpell(spell)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut initial),
            Decision::ChooseTargets { .. }
        ));
        engine::issue_and_step_for_test(&mut initial, Action::ChooseTarget(Target::Object(target)))
            .unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut initial),
            Decision::ChooseEffectOption {
                option_count: 2,
                ..
            }
        ));
        engine::issue_and_step_for_test(&mut initial, Action::ChooseEffectOption(1)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut initial),
            Decision::ChooseCostTargets { .. }
        ));

        let mut encoder = FlatDecisionEncoderV4::default();
        let tensors = [known, hidden].map(|chosen| {
            let mut state = initial.clone();
            engine::issue_and_step_for_test(&mut state, Action::ChooseCostTarget(chosen)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.known_hand_cards(observer, actor).len(), 1);
            let paid = &state.stack.last().unwrap().v4.paid_cost_refs[0];
            assert_eq!(paid.object, chosen);
            assert!(paid.visible_to(observer));
            if state.priority_player == actor {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            let (owned, decision) = issue567_encode(state, observer, &mut encoder);
            let [cost] = decision
                .extensions
                .finalized_chosen_creature_costs
                .as_slice()
            else {
                panic!("expected one publicly revealed creature payment");
            };
            let chosen_row = owned.objects[cost.chosen_object as usize];
            let hunter = crate::card_def::card_id_by_name("Avenging Hunter").unwrap();
            assert_eq!(cost.power_lki, 5);
            assert_eq!(chosen_row.card_token, u32::from(hunter) + 1);
            assert_eq!(chosen_row.group, FlatObjectGroupV2::HistoricalPaidCost);
            assert!(owned.relations.iter().any(|relation| {
                relation.role == FlatRelationRoleV2::PaidCost
                    && relation.primary_order == cost.stack_index
                    && relation.source_object == Some(cost.source_object)
                    && relation.target_object == Some(cost.chosen_object)
            }));
            issue567_tensor_view(owned.view(&decision))
        });
        assert_eq!(tensors[0], tensors[1]);
    }

    #[test]
    fn issue567_default_and_departure_v1_retain_their_reveal_contract() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            let default = issue567_ninjutsu_worlds(actor, |_| {}, false);
            let departure_v1 = issue567_ninjutsu_worlds(
                actor,
                crate::state::GameState::enable_hand_departures_by_name_v1,
                false,
            );
            for worlds in [default, departure_v1] {
                let counts =
                    worlds.map(|world| world.map(|state| issue567_ninja_row_count(&state, actor)));
                assert_eq!(counts, [[1, 0], [2, 1]]);
            }
        }
    }

    #[test]
    fn issue567_reused_encoder_clears_the_v2_hand_source_mode() {
        let actor = PlayerId::P0;
        let [[v2, _], _] = issue567_ninjutsu_worlds(
            actor,
            crate::state::GameState::enable_hand_knowledge_by_name_v2,
            false,
        );
        let [[historical, _], _] = issue567_ninjutsu_worlds(actor, |_| {}, false);
        let [[departure_v1, _], _] = issue567_ninjutsu_worlds(
            actor,
            crate::state::GameState::enable_hand_departures_by_name_v1,
            false,
        );
        let observer = actor.opponent();
        let mut encoder = FlatDecisionEncoderV4::default();
        let fresh_historical = issue567_tensor(
            historical.clone(),
            observer,
            &mut FlatDecisionEncoderV4::default(),
        );
        let v2_tensor = issue567_tensor(v2.clone(), observer, &mut encoder);
        assert_ne!(v2_tensor, fresh_historical);
        assert_eq!(
            issue567_tensor(historical, observer, &mut encoder),
            fresh_historical
        );
        assert_eq!(issue567_tensor(v2, observer, &mut encoder), v2_tensor);
        assert_eq!(
            issue567_tensor(departure_v1, observer, &mut encoder),
            fresh_historical
        );
    }

    #[test]
    fn issue567_reset_only_session_opt_in_survives_snapshot_replay() {
        let mut session =
            FastActorSessionV1::reset_with_limits(23, 91, 128, 1024).into_flat_action_v3();
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected a reset decision");
        };
        let before = OwnedScoringV4::default().encode(&session).unwrap();
        session.enable_hand_knowledge_by_name_v2().unwrap();
        let after = OwnedScoringV4::default().encode(&session).unwrap();
        assert_eq!(before, after);
        assert!(session.game_state().hand_knowledge_by_name_v2);
        let snapshot = session.snapshot_v1();
        let first = session.step(current.episode_id, current.step, 0).unwrap();
        let hash = session.diagnostic_state_hash();
        assert!(session.enable_hand_knowledge_by_name_v2().is_err());
        session.restore_v1(&snapshot);
        assert!(session.game_state().hand_knowledge_by_name_v2);
        assert_eq!(
            session.step(current.episode_id, current.step, 0).unwrap(),
            first
        );
        assert_eq!(session.diagnostic_state_hash(), hash);
    }

    #[test]
    fn issue567_v3_and_v5_actor_encoders_hide_the_hand_source_copy() {
        use crate::flat_policy_v3::FlatDecisionEncoderV3;
        use crate::flat_policy_v5::FlatDecisionEncoderV5;

        let actor = PlayerId::P0;
        let [[known, _], [hidden, _]] = issue567_ninjutsu_worlds(
            actor,
            crate::state::GameState::enable_hand_knowledge_by_name_v2,
            false,
        );
        let v3 = [known.clone(), hidden.clone()].map(|state| {
            let session = FastActorSessionV1::from_v3_fixture_state(state);
            let FastActorResponseV1::Decision(current) = session.current_response() else {
                panic!("expected a V3 response decision");
            };
            assert_eq!(current.acting_player as usize, actor.opponent().index());
            let mut owned = OwnedScoringV4::default();
            let decision = session
                .encode_current_flat_scoring_decision_owned_v3(
                    current,
                    &mut FlatDecisionEncoderV3::default(),
                    &mut owned.buffers(),
                )
                .unwrap();
            (owned, decision.globals, decision.extensions)
        });
        assert_eq!(v3[0], v3[1]);
        let v5 = [known, hidden].map(|state| {
            let session = FastActorSessionV1::from_v5_fixture_state(state);
            let FastActorResponseV1::Decision(current) = session.current_response() else {
                panic!("expected a V5 response decision");
            };
            assert_eq!(current.acting_player as usize, actor.opponent().index());
            let mut owned = OwnedScoringV4::default();
            let decision = session
                .encode_current_flat_scoring_decision_owned_v5(
                    current,
                    &mut FlatDecisionEncoderV5::default(),
                    &mut owned.buffers(),
                )
                .unwrap();
            (owned, decision.globals, decision.extensions)
        });
        assert_eq!(v5[0], v5[1]);
    }

    #[cfg(feature = "standard-magezero-fixtures")]
    #[test]
    fn issue567_ward_binds_the_public_channel_stack_position() {
        use crate::engine::{self, Action, Decision};
        use crate::flat_policy_v3::FlatDecisionEncoderV3;
        use crate::flat_policy_v5::FlatDecisionEncoderV5;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::{put, ready_state};
        use crate::policy_observation_v6::HistoricalSourceContextV6;
        use crate::policy_observation_v7::HistoricalSourceContextV7;
        use crate::state::{Target, Zone};

        let mut state = ready_state();
        state.enable_hand_knowledge_by_name_v2();
        let source = put(
            &mut state,
            PlayerId::P0,
            "Otawara, Soaring City",
            Zone::Hand,
        );
        let target = put(
            &mut state,
            PlayerId::P1,
            "Tolarian Terror",
            Zone::Battlefield,
        );
        put(&mut state, PlayerId::P1, "Lightning Bolt", Zone::Hand);
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 6;
        state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
        engine::issue_and_step_for_test(&mut state, Action::ActivateAbility(source, 0)).unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::ChooseTargets { .. }
        ));
        engine::issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(target)))
            .unwrap();
        assert!(matches!(
            engine::advance_until_decision(&mut state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.objects.get(source).zone, Zone::Graveyard);
        if state.priority_player == PlayerId::P0 {
            engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap();
        }
        let session = FastActorSessionV1::from_v3_fixture_state(state.clone());
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected the Ward controller's response decision");
        };
        assert_eq!(current.acting_player as usize, PlayerId::P1.index());
        let mut owned = OwnedScoringV4::default();
        let v3 = session
            .encode_current_flat_scoring_decision_owned_v3(
                current,
                &mut FlatDecisionEncoderV3::default(),
                &mut owned.buffers(),
            )
            .unwrap();
        let ward = &v3.extensions.queued_ward_payments[0].payment;
        let stack_index = ward.targeting_stack_index;
        let source_row = v3
            .extensions
            .historical_public_sources
            .iter()
            .find(|row| row.context == HistoricalSourceContextV6::Stack { stack_index })
            .unwrap()
            .model_object_index;
        assert_eq!(ward.targeting_source_object, source_row);

        let v4 = owned.encode(&session).unwrap();
        let ward = &v4.extensions.queued_ward_payments[0].payment;
        let source_row = v4
            .extensions
            .historical_public_sources
            .iter()
            .find(|row| row.context == HistoricalSourceContextV7::Stack { stack_index })
            .unwrap()
            .model_object_index;
        assert_eq!(ward.targeting_source_object, source_row);

        let session = FastActorSessionV1::from_v5_fixture_state(state);
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected the V5 Ward controller's response decision");
        };
        let v5 = session
            .encode_current_flat_scoring_decision_owned_v5(
                current,
                &mut FlatDecisionEncoderV5::default(),
                &mut owned.buffers(),
            )
            .unwrap();
        let ward = &v5.extensions.queued_ward_payments[0].payment;
        let source_row = v5
            .extensions
            .historical_public_sources
            .iter()
            .find(|row| row.context == HistoricalSourceContextV7::Stack { stack_index })
            .unwrap()
            .model_object_index;
        assert_eq!(ward.targeting_source_object, source_row);
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn issue567_v2_pending_chancellor_source_stays_public_after_hidden_departure() {
        use crate::engine::{self, Action, Decision};
        use crate::event::{self, ProposedEvent};
        use crate::flat_policy_v2::{
            FlatContextSubroleV2, FlatObjectGroupV2, FlatRelationPayloadV2,
        };
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{GameState, Step, Zone};

        let island = crate::card_def::card_id_by_name("Island").unwrap();
        let mut state = GameState::new_from_libraries(
            &[island; 20],
            &[island; 20],
            crate::rl::card_name,
            0x4348_414e,
        );
        state.enable_hand_knowledge_by_name_v2();
        let chancellor = put(
            &mut state,
            PlayerId::P1,
            "Chancellor of the Annex",
            Zone::Hand,
        );
        for _ in 0..32 {
            match engine::advance_until_decision(&mut state) {
                Decision::ChooseEffectOption {
                    player: PlayerId::P1,
                    ..
                } => {
                    engine::issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0))
                        .unwrap();
                }
                Decision::CastSpellOrPass { .. }
                    if state.step == Step::Main1 && state.stack.is_empty() =>
                {
                    break
                }
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                }
                other => panic!("expected opening reveal or priority, got {other:?}"),
            }
        }
        assert_eq!(state.step, Step::Main1);
        assert_eq!(
            state.known_hand_cards(PlayerId::P0, PlayerId::P1)[0].object,
            chancellor
        );
        event::propose_and_commit(
            &mut state,
            ProposedEvent::private_top_library_insert(chancellor),
        );
        assert!(state
            .known_hand_cards(PlayerId::P0, PlayerId::P1)
            .is_empty());

        let mox = put(&mut state, PlayerId::P0, "Mox Pearl", Zone::Hand);
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        engine::issue_and_step_for_test(&mut state, Action::CastSpell(mox)).unwrap();
        for _ in 0..16 {
            match engine::advance_until_decision(&mut state) {
                Decision::ChooseEffectOption {
                    player: PlayerId::P0,
                    ..
                } => break,
                Decision::CastSpellOrPass { .. } => {
                    engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
                }
                other => panic!("expected Chancellor tax or priority, got {other:?}"),
            }
        }
        assert!(state.engine.pending_effect.is_some());
        let session = FastActorSessionV1::from_v2_fixture_state(state);
        let FastActorResponseV1::Decision(current) = session.current_response() else {
            panic!("expected the V2 tax payment decision");
        };
        assert_eq!(current.acting_player as usize, PlayerId::P0.index());
        let mut owned = OwnedScoringV4::default();
        session
            .encode_current_flat_scoring_decision_owned_v2(
                current,
                &mut FlatDecisionEncoderV2::default(),
                &mut owned.buffers(),
            )
            .unwrap();
        let source_row = owned
            .relations
            .iter()
            .find_map(|relation| match relation.payload {
                FlatRelationPayloadV2::Context(context)
                    if context.subrole == FlatContextSubroleV2::PendingEffectSource =>
                {
                    relation.target_object
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(
            owned.objects[source_row as usize].group,
            FlatObjectGroupV2::PendingContext
        );
        let chancellor = crate::card_def::card_id_by_name("Chancellor of the Annex").unwrap();
        assert_eq!(
            owned.objects[source_row as usize].card_token,
            u32::from(chancellor) + 1
        );
        assert!(!owned.action_refs.is_empty());
        assert!(owned
            .action_refs
            .iter()
            .all(|reference| reference.model_object_index == source_row));
    }

    #[test]
    fn public_stack_actual_v4_binding_zero_parity_and_hidden_invariance() {
        use crate::native_policy_value_net_v1::stack_inputs_v1::*;
        use crate::native_policy_value_net_v1::{
            NativePolicyValueModelConfigV1, NativePolicyValueNetV1, NativePolicyValueOutputV1,
        };
        use crate::public_stack_features_v1::*;
        let base =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let zero = NativeStackInputNetV1::new(base.clone(), StackInputWeightsV1::zero()).unwrap();
        let weights = (0..64 * INPUT_WIDTH)
            .map(|i| ((i * 17 % 23) as f32 - 11.0) * 0.003)
            .collect();
        let nonzero =
            NativeStackInputNetV1::new(base.clone(), StackInputWeightsV1::new(weights).unwrap())
                .unwrap();
        let bits = |out: &NativePolicyValueOutputV1| {
            out.logits
                .iter()
                .chain(std::iter::once(&out.value))
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        };
        for actor in [PlayerId::P0, PlayerId::P1] {
            let mut previous = None;
            for hidden in [false, true] {
                let session = stack_fixture_v1(actor, hidden);
                let mut owned = OwnedScoringV4::default();
                let decision = owned.encode(&session).unwrap();
                let view = owned.view(&decision);
                let encoded = encode_stack_decision_v1(view).unwrap();
                let mut legacy = NativeFlatDecisionTensorV4::default();
                NativeFlatTensorizerV4::default()
                    .fill(view, &mut legacy)
                    .unwrap();
                assert_eq!(
                    encoded.legacy, legacy,
                    "no change to legacy tensors or legal action references"
                );
                let baselines = encoded
                    .stack
                    .rows
                    .iter()
                    .filter(|r| r.features[1] == 1.0)
                    .collect::<Vec<_>>();
                assert_eq!(
                    baselines.len(),
                    4,
                    "two spells and their two Ward abilities"
                );
                let spells = baselines
                    .iter()
                    .filter(|r| r.features[8] == 1.0)
                    .collect::<Vec<_>>();
                assert_eq!(spells.len(), 2);
                assert_ne!(spells[0].source_node, spells[1].source_node);
                assert_eq!(
                    encoded.legacy.common.object_card_ids[spells[0].source_node],
                    encoded.legacy.common.object_card_ids[spells[1].source_node]
                );
                let abilities = baselines
                    .iter()
                    .filter(|r| r.features[10] == 1.0)
                    .collect::<Vec<_>>();
                assert_eq!(abilities.len(), 2);
                assert_eq!(abilities[0].source_node, abilities[1].source_node);
                assert_ne!(
                    abilities[0].features[2], abilities[1].features[2],
                    "same-source abilities retain distinct stack positions"
                );
                let legacy_output = base.forward_feature_transfer_v4(encoded.view()).unwrap();
                assert_eq!(bits(&zero.forward(&encoded).unwrap()), bits(&legacy_output));
                let changed = bits(&nonzero.forward(&encoded).unwrap());
                assert_ne!(
                    changed,
                    bits(&legacy_output),
                    "stack messages must reach model outputs"
                );
                assert_eq!(
                    changed,
                    bits(&nonzero.forward(&encoded).unwrap()),
                    "deterministic replay"
                );
                let json = serde_json::to_string(&encoded.stack).unwrap();
                for forbidden in ["arena_id", "zone_change_count", "rng"] {
                    assert!(!json.contains(forbidden));
                }
                let decoded: StackFeatureRowsV1 = serde_json::from_str(&json).unwrap();
                assert_eq!(decoded, encoded.stack);
                if let Some((old, old_output)) = &previous {
                    assert_eq!(&encoded, old);
                    assert_eq!(&changed, old_output);
                } else {
                    previous = Some((encoded, changed));
                }
            }
        }
    }

    #[test]
    fn public_stack_duplicate_card_attributes_bind_by_instance_and_reject_bad_rows() {
        use crate::flat_policy_v2::{FlatRelationPayloadV2, FlatRelationRoleV2};
        use crate::public_stack_features_v1::*;
        let session = stack_fixture_v1(PlayerId::P0, false);
        let mut owned = OwnedScoringV4::default();
        let decision = owned.encode(&session).unwrap();
        // Deliberate model-input fixtures: same-card spells with different public
        // metadata. No assertion that Lightning Bolt itself supports these costs.
        let spell_orders: Vec<_> = owned
            .relations
            .iter()
            .filter_map(|r| match r.payload {
                FlatRelationPayloadV2::Stack(p)
                    if r.secondary_order == 0 && p.stack_item_kind == 0 =>
                {
                    Some(r.primary_order)
                }
                _ => None,
            })
            .collect();
        for r in &mut owned.relations {
            if r.role != FlatRelationRoleV2::StackTarget {
                continue;
            }
            if let FlatRelationPayloadV2::Stack(p) = &mut r.payload {
                if r.primary_order == spell_orders[0] {
                    p.kicked = true;
                    p.x_value = 3;
                    p.mode_chosen = 1;
                    p.cast_method = 3;
                    p.is_flashback = true;
                }
                if r.primary_order == spell_orders[1] {
                    p.kicked = false;
                    p.x_value = 65535;
                    p.mode_chosen = 255;
                    p.cast_method = 2;
                    p.is_copy = true;
                }
            }
        }
        let encoded = encode_stack_decision_v1(owned.view(&decision)).unwrap();
        for (index, order) in spell_orders.iter().enumerate() {
            let rows = encoded
                .stack
                .rows
                .iter()
                .filter(|r| r.features[2] == *order as f32 / 32.0)
                .collect::<Vec<_>>();
            assert!(rows.len() >= 2);
            assert!(rows.iter().all(|r| r.source_node == rows[0].source_node));
            for r in rows {
                assert_eq!(r.features[15], f32::from(index == 0));
                assert_eq!(r.features[25 + if index == 0 { 1 } else { 255 }], 1.0);
                assert_eq!(r.features[16 + if index == 0 { 3 } else { 2 }], 1.0);
                assert_eq!(
                    r.features[289..305]
                        .iter()
                        .enumerate()
                        .map(|(b, v)| if *v == 1.0 { 1u16 << b } else { 0 })
                        .sum::<u16>(),
                    if index == 0 { 3 } else { 65535 }
                );
            }
        }
        let mut bad = encoded.stack.clone();
        bad.rows[0].source_node = bad.object_count;
        assert!(bad.validate(bad.object_count).is_err());
        let mut bad = encoded.stack.clone();
        bad.rows[0].features[0] = f32::NAN;
        assert!(bad.validate(bad.object_count).is_err());
        let mut bad = encoded.stack.clone();
        bad.rows.remove(0);
        assert!(bad.validate(bad.object_count).is_err());
        let mut bad = encoded.stack.clone();
        bad.rows[1].features[15] = 1.0 - bad.rows[1].features[15];
        assert!(bad.validate(bad.object_count).is_err());
    }

    fn stack_simple_fixture_v1(
        actor: PlayerId,
        hidden: bool,
        scenario: &str,
    ) -> FastActorSessionV1 {
        use crate::engine::{self, Action, Decision};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{Target, Zone};
        let opponent = if actor == PlayerId::P0 {
            PlayerId::P1
        } else {
            PlayerId::P0
        };
        let mut state = crate::policy_observation_v6::tests::ready_state_with_turn_authority(actor);
        if hidden {
            put(&mut state, opponent, "Gut Shot", Zone::Hand);
        }
        let source = put(
            &mut state,
            actor,
            if scenario == "kicked" {
                "Goblin Bushwhacker"
            } else {
                "Lightning Bolt"
            },
            Zone::Hand,
        );
        put(&mut state, actor, "Lightning Bolt", Zone::Hand);
        if !hidden {
            put(&mut state, opponent, "Lotus Petal", Zone::Hand);
        }
        for owner in [actor, opponent] {
            for name in if hidden {
                ["Forest", "Mountain"]
            } else {
                ["Mountain", "Forest"]
            } {
                put(&mut state, owner, name, Zone::Library);
            }
        }
        state.players[actor.index()].mana_pool[ManaColor::R.pool_index()] = 8;
        match scenario {
            "player" => {
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
                engine::issue_and_step_for_test(
                    &mut state,
                    Action::ChooseTarget(Target::Player(opponent)),
                )
                .unwrap();
            }
            "kicked" => {
                engine::issue_and_step_for_test(&mut state, Action::CastSpell(source)).unwrap();
                assert!(matches!(
                    engine::advance_until_decision(&mut state),
                    Decision::ChooseKicker { .. }
                ));
                engine::issue_and_step_for_test(&mut state, Action::ChooseKicker(true)).unwrap();
            }
            "empty" => {}
            _ => panic!("unknown scenario"),
        }
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            panic!("fixture skipped decision");
        };
        assert_eq!(decision.acting_player as usize, actor.index());
        session
    }

    #[test]
    #[ignore = "requires pinned g115 checkpoint and fresh MTG_STACK_EXPORT path"]
    fn public_stack_g115_zero_parity_and_export_reference() {
        use crate::native_policy_value_net_v1::stack_inputs_v1::*;
        use crate::native_policy_value_net_v1::{
            NativePolicyValueModelConfigV1, NativePolicyValueNetV1,
        };
        use crate::public_stack_features_v1::*;
        use serde_json::{json, Value};
        use sha2::{Digest, Sha256};
        let path = std::env::var("MTG_STACK_CHECKPOINT").unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let sha = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(
            sha,
            "88c0b997708c2b5156b44f3940ad9d5d682f78ac24d346978bb3c9f34c59e8d1"
        );
        let source: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            source["feature_contract_digest"],
            crate::native_flat_tensorizer_v4::FEATURE_CONTRACT_DIGEST_V4
        );
        assert_eq!(
            source["feature_encoding_digest"],
            crate::native_flat_tensorizer_v4::FEATURE_ENCODING_DIGEST_V4
        );
        // The g115 checkpoint records the catalog it was trained on (v34), not
        // the live one; split so the live-catalog repin tool leaves it alone.
        assert_eq!(source["card_db_hash"], concat!("064a7c98", "9255ab3c"));
        let mut base =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut parameters = base.parameter_snapshot_v1();
        let raw = source["parameters"].as_array().unwrap();
        assert_eq!(parameters.len(), raw.len());
        for (p, r) in parameters.iter_mut().zip(raw) {
            assert_eq!(r["name"], p.name);
            assert_eq!(
                serde_json::from_value::<Vec<usize>>(r["shape"].clone()).unwrap(),
                p.shape
            );
            p.values = serde_json::from_value::<Vec<u32>>(r["values"].clone())
                .unwrap()
                .into_iter()
                .map(f32::from_bits)
                .collect();
        }
        base.replace_parameter_snapshot_v1(&parameters).unwrap();
        let weights: Vec<f32> = (0..64 * INPUT_WIDTH)
            .map(|i| ((i * 17 % 23) as f32 - 11.0) * 0.003)
            .collect();
        let zero = NativeStackInputNetV1::new(base.clone(), StackInputWeightsV1::zero()).unwrap();
        let nonzero = NativeStackInputNetV1::new(
            base.clone(),
            StackInputWeightsV1::new(weights.clone()).unwrap(),
        )
        .unwrap();
        let bits = |o: &crate::native_policy_value_net_v1::NativePolicyValueOutputV1| {
            o.logits
                .iter()
                .chain(std::iter::once(&o.value))
                .map(|v| v.to_bits())
                .collect::<Vec<_>>()
        };
        let mut samples = Vec::new();
        for actor in [PlayerId::P0, PlayerId::P1] {
            for scenario in ["ward", "player", "kicked", "empty"] {
                let mut previous = None;
                for hidden in [false, true] {
                    let session = if scenario == "ward" {
                        stack_fixture_v1(actor, hidden)
                    } else {
                        stack_simple_fixture_v1(actor, hidden, scenario)
                    };
                    let mut owned = OwnedScoringV4::default();
                    let decision = owned.encode(&session).unwrap();
                    let mut encoded = encode_stack_decision_v1(owned.view(&decision)).unwrap();
                    if std::env::var("MTG_STACK_PERMUTED_EXPORT").is_ok() {
                        let kind = match scenario {
                            "ward" => 0,
                            "player" => 1,
                            "kicked" => 2,
                            "empty" => 3,
                            _ => unreachable!(),
                        };
                        let mut rng = crate::state::SplitMix64::seed(
                            918273 + actor.index() as u64 * 4 + kind,
                        );
                        encoded.stack.permutation =
                            Some(StackColumnPermutationV1::sample(&mut rng));
                    }
                    let legacy = base.forward_feature_transfer_v4(encoded.view()).unwrap();
                    let z = zero.forward(&encoded).unwrap();
                    let n = nonzero.forward(&encoded).unwrap();
                    assert_eq!(bits(&legacy), bits(&z));
                    if scenario == "empty" {
                        assert!(encoded.stack.rows.is_empty());
                        assert_eq!(bits(&legacy), bits(&n));
                    } else {
                        assert_ne!(bits(&legacy), bits(&n));
                    }
                    if scenario == "player" {
                        assert!(encoded
                            .stack
                            .rows
                            .iter()
                            .any(|r| r.features[308] == 1.0 && r.target_node.is_none()));
                    }
                    if scenario == "kicked" {
                        assert_eq!(encoded.stack.rows.len(), 1);
                        assert_eq!(encoded.stack.rows[0].features[15], 1.0);
                    }
                    assert_eq!(bits(&n), bits(&nonzero.forward(&encoded).unwrap()));
                    if let Some((old, output)) = &previous {
                        assert_eq!(&encoded, old);
                        assert_eq!(&bits(&n), output);
                    } else {
                        previous = Some((encoded.clone(), bits(&n)));
                    }
                    let t = &encoded.legacy.common;
                    let mut native = serde_json::Map::new();
                    macro_rules! field {
                        ($name:ident) => {
                            native.insert(stringify!($name).into(), json!(t.$name));
                        };
                    }
                    field!(state);
                    field!(object_features);
                    field!(object_card_ids);
                    field!(object_groups);
                    field!(object_node_ids);
                    field!(edge_features);
                    field!(edge_source_indices);
                    field!(edge_target_indices);
                    field!(action_features);
                    field!(action_ref_features);
                    field!(action_ref_card_ids);
                    field!(action_ref_action_indices);
                    field!(action_ref_node_indices);
                    samples.push(json!({"actor":actor.index(),"scenario":scenario,"hidden_variant":hidden,"native":native,"stack":encoded.stack,
                    "zero":{"logits":z.logits,"value":z.value},"nonzero":{"logits":n.logits,"value":n.value}}));
                }
            }
        }
        let report = json!({"schema":"public-stack-g115-reference/v1","architecture":ARCHITECTURE,"checkpoint":path,"checkpoint_sha256":sha,
            "weights":weights,"samples":samples,"zero_native_bit_exact":true,"hidden_pairs_bit_exact":true,
            "non_claim":"Bounded engineering only; no training integration or strength evidence."});
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(std::env::var("MTG_STACK_EXPORT").unwrap())
            .unwrap();
        serde_json::to_writer_pretty(file, &report).unwrap();
    }

    #[test]
    fn public_stack_engine_cast_kicker_without_targets_is_present() {
        use crate::engine::{self, Action, Decision};
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::public_stack_features_v1::*;
        use crate::state::Zone;
        for kicked in [false, true] {
            let mut state = crate::policy_observation_v6::tests::ready_state();
            state.players[0].mana_pool[ManaColor::R.pool_index()] = 5;
            let spell = put(&mut state, PlayerId::P0, "Goblin Bushwhacker", Zone::Hand);
            put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
            engine::issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::ChooseKicker { .. }
            ));
            engine::issue_and_step_for_test(&mut state, Action::ChooseKicker(kicked)).unwrap();
            assert!(matches!(
                engine::advance_until_decision(&mut state),
                Decision::CastSpellOrPass { .. }
            ));
            assert_eq!(state.stack.len(), 1);
            assert_eq!(state.stack[0].kicked, kicked);
            let session = FastActorSessionV1::from_v3_fixture_state(state);
            let mut owned = OwnedScoringV4::default();
            let decision = owned.encode(&session).unwrap();
            let encoded = encode_stack_decision_v1(owned.view(&decision)).unwrap();
            assert_eq!(encoded.stack.stack_items, 1);
            assert_eq!(encoded.stack.rows.len(), 1);
            assert_eq!(encoded.stack.rows[0].features[15], f32::from(kicked));
            assert!(encoded.stack.rows[0].target_node.is_none());
        }
    }

    #[cfg(not(any(
        feature = "limited-fdn-fixtures",
        feature = "standard-magezero-fixtures"
    )))]
    #[test]
    fn v4_structured_public_features_use_visible_nodes_and_explicit_colors() {
        use crate::event::install_color_damage_prevention;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::public_cost_features_v1::{catalog_v1, from_actor_v4_v1};
        use crate::state::Zone;
        let mut samples = Vec::new();
        for actor in [PlayerId::P0, PlayerId::P1] {
            let opponent = if actor == PlayerId::P0 {
                PlayerId::P1
            } else {
                PlayerId::P0
            };
            for colors in [vec![], vec![ManaColor::W], vec![ManaColor::B, ManaColor::R]] {
                let mut paired = Vec::new();
                for hidden in [false, true] {
                    let mut state = crate::policy_observation_v6::tests::ready_state();
                    state.active_player = actor;
                    state.priority_player = actor;
                    // Different hidden identities and allocation before visible cards.
                    if hidden {
                        put(&mut state, opponent, "Gut Shot", Zone::Hand);
                    }
                    for name in [
                        "Island",
                        "Counterspell",
                        "Burning-Tree Emissary",
                        "Nyxborn Hydra",
                    ] {
                        put(&mut state, actor, name, Zone::Hand);
                    }
                    put(&mut state, actor, "Sacred Cat", Zone::Battlefield);
                    let source = put(&mut state, actor, "Prismatic Strands", Zone::Graveyard);
                    if !hidden {
                        put(&mut state, opponent, "Lotus Petal", Zone::Hand);
                    }
                    for name in if hidden {
                        ["Mountain", "Forest"]
                    } else {
                        ["Forest", "Mountain"]
                    } {
                        put(&mut state, opponent, name, Zone::Library);
                    }
                    for color in &colors {
                        install_color_damage_prevention(&mut state, source, *color).unwrap();
                    }
                    let session = FastActorSessionV1::from_v3_fixture_state(state);
                    let FastActorResponseV1::Decision(d) = session.current_response() else {
                        panic!("expected live decision")
                    };
                    let (observation, actions) =
                        crate::paired_bo1_harness_v1::PairedBo1PolicyInputV1::new(&session, d)
                            .diagnostic_visible_v1()
                            .unwrap();
                    let mut owned = OwnedScoringV4::default();
                    let encoded = owned.encode(&session).unwrap();
                    let mut tensor = NativeFlatDecisionTensorV4::default();
                    NativeFlatTensorizerV4::default()
                        .fill(owned.view(&encoded), &mut tensor)
                        .unwrap();
                    let public =
                        from_actor_v4_v1(&observation, &tensor.common.object_card_ids).unwrap();
                    for (bit, value) in public.state.iter().enumerate().take(5) {
                        assert_eq!(
                            *value,
                            f32::from(colors.iter().any(|c| c.pool_index() == bit))
                        );
                    }
                    assert_eq!(public.objects.len(), tensor.common.object_card_ids.len());
                    for forbidden in ["Gut Shot", "Lotus Petal", "Mountain", "Forest"] {
                        let token =
                            i64::from(crate::card_def::card_id_by_name(forbidden).unwrap()) + 1;
                        assert!(!tensor.common.object_card_ids.contains(&token));
                    }
                    assert!(from_actor_v4_v1(&observation, &[-1]).is_err());
                    assert!(from_actor_v4_v1(&observation, &[i64::MIN]).is_err());
                    assert!(from_actor_v4_v1(&observation, &[65536]).is_err());
                    assert_eq!(
                        from_actor_v4_v1(&observation, &[0]).unwrap().objects,
                        vec![vec![0.0; 32]]
                    );
                    let t = &tensor.common;
                    samples.push(serde_json::json!({"actor":actor.index(),"hidden_variant":hidden,
                        "observation":observation,"actions":actions,"public":public,
                        "native":{"state":t.state,"object_features":t.object_features,"object_card_ids":t.object_card_ids,
                            "object_groups":t.object_groups,"object_node_ids":t.object_node_ids,"edge_features":t.edge_features,
                            "edge_source_indices":t.edge_source_indices,"edge_target_indices":t.edge_target_indices,
                            "action_features":t.action_features,"action_ref_features":t.action_ref_features,
                            "action_ref_card_ids":t.action_ref_card_ids,"action_ref_action_indices":t.action_ref_action_indices,
                            "action_ref_node_indices":t.action_ref_node_indices}}));
                    paired.push(public);
                }
                assert_eq!(
                    paired[0], paired[1],
                    "hidden cards or allocation changed public features"
                );
            }
        }
        if let Ok(path) = std::env::var("MTG_PUBLIC_FEATURE_SAMPLES") {
            let output = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)
                .unwrap();
            serde_json::to_writer(
                output,
                &serde_json::json!({"catalog":catalog_v1().unwrap(),"samples":samples}),
            )
            .unwrap();
        }
    }

    #[cfg(any(
        feature = "limited-fdn-fixtures",
        feature = "standard-magezero-fixtures"
    ))]
    #[test]
    fn v4_structured_public_features_refuse_unqualified_catalogs() {
        // The auxiliary contract is pinned to the default Pauper registry.
        // Limited/Standard must never inherit its feature admission.
        assert_eq!(
            crate::public_cost_features_v1::catalog_v1().unwrap_err(),
            "structured-feature contract registry differs"
        );
    }

    /// The pre-fix aliasing reproduction is preserved in commit 4877f86f.
    /// The same engine states must now differ in the actual model input.
    #[test]
    fn v4_prevention_is_visible_in_actual_tensors_both_seats() {
        use crate::event::{install_color_damage_prevention, propose_and_commit, ProposedEvent};
        use crate::ids::PlayerId;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{Target, Zone};
        for actor in [PlayerId::P0, PlayerId::P1] {
            let opponent = if actor == PlayerId::P0 {
                PlayerId::P1
            } else {
                PlayerId::P0
            };
            let mut plain =
                crate::policy_observation_v6::tests::ready_state_with_turn_authority(actor);
            let strands = put(&mut plain, actor, "Prismatic Strands", Zone::Graveyard);
            put(&mut plain, actor, "Sacred Cat", Zone::Battlefield);
            let red = put(&mut plain, opponent, "Voldaren Epicure", Zone::Battlefield);
            let mut protected = plain.clone();
            install_color_damage_prevention(&mut protected, strands, ManaColor::R).unwrap();
            assert_ne!(plain, protected);
            let mut tensors = Vec::new();
            let mut views = Vec::new();
            for state in [plain.clone(), protected.clone()] {
                let session = FastActorSessionV1::from_v3_fixture_state(state);
                let FastActorResponseV1::Decision(decision) = session.current_response() else {
                    panic!("expected live decision")
                };
                views.push(
                    crate::paired_bo1_harness_v1::PairedBo1PolicyInputV1::new(&session, decision)
                        .diagnostic_visible_v1()
                        .unwrap(),
                );
                let mut owned = OwnedScoringV4::default();
                let encoded = owned.encode(&session).unwrap();
                let mut tensor = NativeFlatDecisionTensorV4::default();
                NativeFlatTensorizerV4::default()
                    .fill(owned.view(&encoded), &mut tensor)
                    .unwrap();
                tensors.push(tensor);
            }
            assert_eq!(
                views[0].1, views[1].1,
                "prevention must not change legal menus"
            );
            assert_ne!(
                views[0].0, views[1].0,
                "public prevention must distinguish observations"
            );
            let shields: Vec<_> = views[1]
                .0
                .projection
                .surface
                .continuous_effects
                .iter()
                .filter(|e| e.prevent_damage_from_color_mask != 0)
                .collect();
            assert_eq!(shields.len(), 1);
            assert_eq!(shields[0].prevent_damage_from_color_mask, 8);
            assert_ne!(
                tensors[0], tensors[1],
                "public prevention must distinguish native features"
            );
            propose_and_commit(
                &mut plain,
                ProposedEvent::damage(red, Target::Player(actor), 5),
            );
            propose_and_commit(
                &mut protected,
                ProposedEvent::damage(red, Target::Player(actor), 5),
            );
            assert_eq!(plain.players[actor.index()].life, 15);
            assert_eq!(protected.players[actor.index()].life, 20);
            eprintln!("seat {}: corrected visible observation and native tensors differ, legal menu unchanged; same red damage leaves life 15 versus 20", actor.index());
        }
    }

    fn prevention_tensor(
        state: crate::state::GameState,
    ) -> (
        crate::policy_observation_v6::ObservationV6,
        NativeFlatDecisionTensorV4,
    ) {
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let FastActorResponseV1::Decision(d) = session.current_response() else {
            panic!("expected live decision")
        };
        let (observation, _) =
            crate::paired_bo1_harness_v1::PairedBo1PolicyInputV1::new(&session, d)
                .diagnostic_visible_v1()
                .unwrap();
        let mut owned = OwnedScoringV4::default();
        let encoded = owned.encode(&session).unwrap();
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(owned.view(&encoded), &mut tensor)
            .unwrap();
        (observation, tensor)
    }

    #[test]
    fn v4_prevention_aggregation_hides_source_and_replacement_allocation() {
        use crate::event::install_color_damage_prevention;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::Zone;
        let mut a = crate::policy_observation_v6::tests::ready_state();
        put(&mut a, PlayerId::P0, "Sacred Cat", Zone::Battlefield);
        let first = put(&mut a, PlayerId::P1, "Prismatic Strands", Zone::Library);
        let second = put(&mut a, PlayerId::P1, "Mountain", Zone::Library);
        put(&mut a, PlayerId::P1, "Counterspell", Zone::Hand);
        let mut b = a.clone();
        install_color_damage_prevention(&mut a, first, ManaColor::R).unwrap();
        install_color_damage_prevention(&mut a, first, ManaColor::U).unwrap();
        b.engine.next_replacement_id = 891;
        b.players[1].library.reverse();
        // Public shield does not track its originating card after resolution.
        // A different hidden object reference is deliberately adversarial here.
        install_color_damage_prevention(&mut b, second, ManaColor::U).unwrap();
        install_color_damage_prevention(&mut b, second, ManaColor::R).unwrap();
        install_color_damage_prevention(&mut b, second, ManaColor::R).unwrap();
        let (view_a, tensor_a) = prevention_tensor(a);
        let (view_b, tensor_b) = prevention_tensor(b);
        assert_eq!(view_a, view_b);
        assert_eq!(tensor_a, tensor_b);
        let effects: Vec<_> = view_a
            .projection
            .surface
            .continuous_effects
            .iter()
            .filter(|e| e.prevent_damage_from_color_mask != 0)
            .collect();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].prevent_damage_from_color_mask, 10);
        assert!(
            effects[0].global && effects[0].source.is_none() && effects[0].controller.is_none()
        );
        assert!(effects[0].affected_objects.is_empty() && effects[0].affected_players.is_empty());
    }

    #[test]
    fn v4_prevention_expires_on_either_turn_counter_or_active_player_change() {
        use crate::event::install_color_damage_prevention;
        use crate::mana::ManaColor;
        use crate::policy_observation_v6::tests::put;
        use crate::state::Zone;
        for color in [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ] {
            let mut original = crate::policy_observation_v6::tests::ready_state();
            let source = put(
                &mut original,
                PlayerId::P0,
                "Prismatic Strands",
                Zone::Graveyard,
            );
            put(&mut original, PlayerId::P0, "Sacred Cat", Zone::Battlefield);
            install_color_damage_prevention(&mut original, source, color).unwrap();
            let mask = |state| {
                prevention_tensor(state)
                    .0
                    .projection
                    .surface
                    .continuous_effects
                    .iter()
                    .fold(0, |m, e| m | e.prevent_damage_from_color_mask)
            };
            assert_eq!(
                mask(original.clone()),
                crate::card_def::mana_color_mask(color)
            );
            let mut next_counter = original.clone();
            if cfg!(all(
                feature = "limited-fdn-fixtures",
                not(feature = "standard-magezero-fixtures")
            )) {
                for player in [PlayerId::P0, PlayerId::P1] {
                    put(&mut next_counter, player, "Forest", Zone::Library);
                }
                crate::policy_observation_v6::tests::advance_to_next_main_for(
                    &mut next_counter,
                    PlayerId::P0,
                );
                assert_ne!(next_counter.turn, original.turn);
                assert_eq!(next_counter.active_player, original.active_player);
            } else {
                next_counter.turn += 1;
            }
            assert_eq!(mask(next_counter), 0);
            let mut next_actor = original;
            if cfg!(all(
                feature = "limited-fdn-fixtures",
                not(feature = "standard-magezero-fixtures")
            )) {
                let original_turn = next_actor.turn;
                put(&mut next_actor, PlayerId::P1, "Forest", Zone::Library);
                crate::policy_observation_v6::tests::advance_to_next_main_for(
                    &mut next_actor,
                    PlayerId::P1,
                );
                assert_eq!(next_actor.turn, original_turn);
                assert_eq!(next_actor.active_player, PlayerId::P1);
            } else {
                next_actor.active_player = PlayerId::P1;
                next_actor.priority_player = PlayerId::P1;
            }
            assert_eq!(mask(next_actor), 0);
        }
    }

    /// Hidden `ChooseTargets` fixture (item 14's regression list) driven
    /// through the V4 producer/registry/tensorizer end to end: the row
    /// produced must be a real `PendingTrigger { position: 0 }` historical
    /// source, not the V3-only ad hoc `append_pending_trigger_frozen_source_authority_v3`
    /// mechanism (which item 15 confirms the V4 path never calls -- it does
    /// not exist as a code path here at all).
    #[test]
    fn v4_hidden_choose_targets_produces_a_pending_trigger_row_not_an_ad_hoc_one() {
        let (mut state, hunter, _goaded, _ordinary) =
            avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        shuffle_trigger_source_into_library_v1(&mut state, hunter, PlayerId::P0);
        let session = FastActorSessionV1::from_v3_fixture_state(state);

        let extensions_v7 = crate::policy_observation_v7::policy_observation_extensions_v7(
            session.game_state(),
            PlayerId::P0,
        )
        .unwrap();
        let trigger_rows: Vec<_> = extensions_v7
            .historical_public_sources
            .iter()
            .filter(|row| {
                matches!(
                    row.context,
                    HistoricalSourceContextV7::PendingTrigger { .. }
                )
            })
            .collect();
        assert_eq!(trigger_rows.len(), 1);
        assert_eq!(
            trigger_rows[0].context,
            HistoricalSourceContextV7::PendingTrigger { position: 0 }
        );

        let mut owned = OwnedScoringV4::default();
        let decision = owned
            .encode(&session)
            .expect("V4 fixture production encoding");
        let hist = &decision.extensions.historical_public_sources;
        assert_eq!(hist.len(), 1);
        assert!(matches!(
            hist[0].context,
            HistoricalSourceContextV7::PendingTrigger { position: 0 }
        ));

        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .expect("V4 tensor fill must succeed for the hidden ChooseTargets fixture");
    }

    fn multi_hidden_scoring_case(count: usize) {
        let (state, _sources) = hidden_order_triggers_state_v1(count);
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let mut owned = OwnedScoringV4::default();
        let decision = owned.encode(&session).unwrap_or_else(|e| {
            panic!("V4 scoring must succeed for {count} simultaneous hidden triggers: {e:?}")
        });
        let hist = &decision.extensions.historical_public_sources;
        assert_eq!(hist.len(), count);
        let mut positions: Vec<u32> = hist
            .iter()
            .map(|row| match row.context {
                HistoricalSourceContextV7::PendingTrigger { position } => position,
                other => panic!("expected PendingTrigger, found {other:?}"),
            })
            .collect();
        positions.sort_unstable();
        assert_eq!(positions, (0..count as u32).collect::<Vec<_>>());

        // Collision-freedom at the registry layer: every row's registered
        // object index is distinct, and (via the tensorizer, which enforces
        // (group, visible_ordinal) uniqueness through
        // `build_object_projection_for_rows_v2`'s `ObjectOrder` check) the
        // full pipeline accepts all `count` rows without error.
        let object_indices: std::collections::BTreeSet<_> =
            hist.iter().map(|row| row.model_object_index).collect();
        assert_eq!(object_indices.len(), count);

        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .unwrap_or_else(|e| {
                panic!(
                    "V4 tensor fill must succeed for {count} simultaneous hidden triggers: {e:?}"
                )
            });
    }

    #[test]
    fn v4_registry_two_simultaneously_hidden_triggers_are_collision_free() {
        multi_hidden_scoring_case(2);
    }

    #[test]
    fn v4_registry_seven_simultaneously_hidden_triggers_are_collision_free() {
        multi_hidden_scoring_case(7);
    }

    /// Adversarial-review MAJOR-finding regression, full pipeline: two
    /// simultaneously hidden pending triggers sharing one physical source
    /// object (one permanent with two abilities, both hidden) must produce
    /// two distinct registry rows -- never one row reused for both
    /// positions -- and the action-slice layer and the registry layer must
    /// agree (both succeed, or both fail identically; never one succeeding
    /// while the other errors). This proves both layers together, not just
    /// the action-slice layer alone (`rl_session::flat_action_v4`'s own
    /// `v4_two_hidden_positions_sharing_one_physical_source_resolve_distinctly`
    /// proves that layer in isolation).
    #[test]
    fn v4_shared_physical_source_across_two_hidden_positions_gets_two_registry_rows() {
        let (state, _shared_object) =
            crate::rl_session::hidden_order_triggers_shared_source_state_v1();
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let mut owned = OwnedScoringV4::default();
        let decision = owned
            .encode(&session)
            .expect("both layers must agree and succeed for the shared-physical-source case");
        let hist = &decision.extensions.historical_public_sources;
        assert_eq!(
            hist.len(),
            2,
            "one row per hidden position, even though the physical card is shared"
        );
        let mut positions: Vec<u32> = hist
            .iter()
            .map(|row| match row.context {
                HistoricalSourceContextV7::PendingTrigger { position } => position,
                other => panic!("expected PendingTrigger, found {other:?}"),
            })
            .collect();
        positions.sort_unstable();
        assert_eq!(positions, vec![0, 1]);
        let model_indices: std::collections::BTreeSet<_> =
            hist.iter().map(|row| row.model_object_index).collect();
        assert_eq!(
            model_indices.len(),
            2,
            "the two positions must map to two distinct model rows, not one row reused twice"
        );

        // The action-slice layer (independently exercised in full by
        // rl_session::flat_action_v4's own test) must also succeed for this
        // exact fixture and agree on two distinct ordinals -- checked here
        // via the tensorizer, which is the only consumer that would notice
        // a mismatch between the two layers (`ObjectOrder`/`ObjectShape`).
        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .expect("both layers must be mutually consistent for the shared-physical-source case");
    }

    /// fg-b regression, full pipeline: two pending triggers whose shared
    /// source token ceased to exist before they were ordered. The observation
    /// already projects their source as unknown (`visible_card_ref` requires
    /// zone-list membership); the registry must add one `PendingTrigger` row
    /// per position so the action slice's frozen-contract references link,
    /// and the tensorizer must accept the result.
    #[test]
    fn v4_order_triggers_from_a_ceased_token_get_pending_trigger_rows_end_to_end() {
        let (state, _token) =
            crate::rl_session::ceased_token_order_triggers_shared_source_state_v1();
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let mut owned = OwnedScoringV4::default();
        let decision = owned
            .encode(&session)
            .expect("V4 scoring must encode OrderTriggers from a ceased token");
        let hist = &decision.extensions.historical_public_sources;
        let mut positions: Vec<u32> = hist
            .iter()
            .map(|row| match row.context {
                HistoricalSourceContextV7::PendingTrigger { position } => position,
                other => panic!("expected PendingTrigger, found {other:?}"),
            })
            .collect();
        positions.sort_unstable();
        assert_eq!(positions, vec![0, 1]);
        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .expect("both layers must agree for the ceased-token case");
    }

    /// The `ChooseTargets` side of the same fix: a targeted pending trigger
    /// whose source is in no zone list. The source here is moved to the
    /// graveyard and removed by `cease_to_exist`, which yields the same
    /// encoder state as a token that died before its trigger was placed.
    /// Every `ChooseTarget` and `FinishTargetSelection` candidate names that
    /// source; each must resolve to the frozen `PendingTrigger { position: 0 }`
    /// row, end to end.
    #[test]
    fn v4_choose_targets_from_a_ceased_source_gets_a_pending_trigger_row_end_to_end() {
        use crate::state::Zone;
        let (mut state, hunter, _goaded, _ordinary) =
            avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        state.players[PlayerId::P0.index()]
            .battlefield
            .retain(|&id| id != hunter);
        {
            let live = state.objects.get_mut(hunter);
            live.zone = Zone::Graveyard;
            live.zone_change_count += 1;
        }
        state.players[PlayerId::P0.index()].graveyard.push(hunter);
        assert!(crate::event::cease_to_exist(&mut state, hunter));
        assert!(crate::trigger::pending_trigger_ceased_source_v1(
            &state,
            &state.engine.pending_triggers[0]
        ));
        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let mut owned = OwnedScoringV4::default();
        let decision = owned
            .encode(&session)
            .expect("V4 scoring must encode ChooseTargets from a ceased source");
        let hist = &decision.extensions.historical_public_sources;
        assert_eq!(hist.len(), 1);
        assert_eq!(
            hist[0].context,
            HistoricalSourceContextV7::PendingTrigger { position: 0 }
        );
        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .expect("both layers must agree for the ceased ChooseTargets case");
    }

    /// Issue #674 regression: `Decision::ChooseTriggerMode` from either a
    /// ceased source (`cease_to_exist`) or a hidden library source
    /// (`shuffle_trigger_source_into_library_v1`) substitutes the frozen
    /// `source_contract` on every `ChooseSpellMode` candidate and reconciles
    /// end to end against `PendingTrigger { position: 0 }`.
    #[cfg(feature = "limited-fdn-fixtures")]
    #[test]
    fn v4_choose_trigger_mode_from_ceased_or_hidden_source_gets_a_pending_trigger_row_end_to_end() {
        use crate::rl_session::choose_trigger_mode_fixture_state_v1;
        use crate::state::Zone;

        for ceased in [true, false] {
            let (mut state, stomper) = choose_trigger_mode_fixture_state_v1();
            if ceased {
                state.players[PlayerId::P0.index()]
                    .battlefield
                    .retain(|&id| id != stomper);
                {
                    let live = state.objects.get_mut(stomper);
                    live.zone = Zone::Graveyard;
                    live.zone_change_count += 1;
                }
                state.players[PlayerId::P0.index()].graveyard.push(stomper);
                assert!(crate::event::cease_to_exist(&mut state, stomper));
                assert!(crate::trigger::pending_trigger_ceased_source_v1(
                    &state,
                    &state.engine.pending_triggers[0]
                ));
            } else {
                shuffle_trigger_source_into_library_v1(&mut state, stomper, PlayerId::P0);
                assert!(crate::trigger::pending_trigger_hidden_source_v1(
                    &state,
                    &state.engine.pending_triggers[0]
                ));
            }
            let session = FastActorSessionV1::from_v3_fixture_state(state);
            let mut owned = OwnedScoringV4::default();
            let decision = owned
                .encode(&session)
                .expect("V4 scoring must encode ChooseTriggerMode from a ceased or hidden source");
            let hist = &decision.extensions.historical_public_sources;
            assert_eq!(hist.len(), 1);
            assert_eq!(
                hist[0].context,
                HistoricalSourceContextV7::PendingTrigger { position: 0 }
            );
            let view = owned.view(&decision);
            let mut tensor = NativeFlatDecisionTensorV4::default();
            NativeFlatTensorizerV4::default()
                .fill(view, &mut tensor)
                .expect("both layers must agree for ChooseTriggerMode frozen source");
        }
    }

    /// Dimension-stability check (plan section 3, step 7): encoding a
    /// common, non-hidden fixture through V3 and V4 must produce numerically
    /// identical object/edge feature widths -- proving mechanically, not
    /// just by reading `feature_contract_v4.json`, that adding the
    /// `PendingTrigger` context arm did not widen the tensor.
    #[test]
    fn v4_and_v3_tensor_widths_are_identical_for_a_shared_fixture() {
        use crate::flat_policy_v3::{FlatDecisionEncoderV3, FlatScoringDecisionViewV3};
        use crate::native_flat_tensorizer_v3::{
            NativeFlatDecisionTensorV3, NativeFlatTensorizerV3,
        };

        // A real, working ChooseTargets decision with actual objects and no
        // hidden/extension content -- `crate::policy_observation_v6::tests::ready_state()` alone (no objects at
        // all) does not reach an active decision through
        // `FastActorSessionV1::from_v3_fixture_state`'s
        // `advance_to_decision_or_terminal`.
        let (state, _hunter, _goaded, _ordinary) =
            avenging_hunter_undercity_arena_choose_targets_state_v1(false);
        let session = FastActorSessionV1::from_v3_fixture_state(state);

        #[derive(Default)]
        struct OwnedScoringV3Local {
            objects: Vec<crate::flat_policy_v2::FlatObjectCoreV2>,
            relations: Vec<crate::flat_policy_v2::FlatRelationV2>,
            object_subtypes: Vec<crate::flat_policy_v2::FlatObjectSubtypeV2>,
            ability_uses: Vec<crate::flat_policy_v2::FlatObjectAbilityUseV2>,
            goads: Vec<crate::flat_policy_v2::FlatObjectGoadV2>,
            completed_dungeons: Vec<crate::flat_policy_v2::FlatCompletedDungeonV2>,
            effect_subtype_changes: Vec<crate::flat_policy_v2::FlatEffectSubtypeChangeV2>,
            context_path_elements: Vec<crate::flat_policy_v2::FlatContextPathElementV2>,
            actions: Vec<crate::flat_policy_v2::FlatScorerActionCoreV2>,
            action_refs: Vec<crate::flat_policy_v2::FlatScorerActionRefV2>,
        }
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("fixture must have an active decision");
        };
        let mut v3_owned = OwnedScoringV3Local::default();
        let v3_decision = session
            .encode_current_flat_scoring_decision_owned_v3(
                expected,
                &mut FlatDecisionEncoderV3::default(),
                &mut FlatScoringOwnedBuffersV2 {
                    objects: &mut v3_owned.objects,
                    relations: &mut v3_owned.relations,
                    object_subtypes: &mut v3_owned.object_subtypes,
                    ability_uses: &mut v3_owned.ability_uses,
                    goads: &mut v3_owned.goads,
                    completed_dungeons: &mut v3_owned.completed_dungeons,
                    effect_subtype_changes: &mut v3_owned.effect_subtype_changes,
                    context_path_elements: &mut v3_owned.context_path_elements,
                    actions: &mut v3_owned.actions,
                    action_refs: &mut v3_owned.action_refs,
                },
            )
            .unwrap();
        let v3_view = FlatScoringDecisionViewV3::new(
            FlatScoringDecisionViewV2::new(
                &v3_decision.globals,
                &v3_owned.objects,
                &v3_owned.relations,
                &v3_owned.object_subtypes,
                &v3_owned.ability_uses,
                &v3_owned.goads,
                &v3_owned.completed_dungeons,
                &v3_owned.effect_subtype_changes,
                &v3_owned.context_path_elements,
                &v3_owned.actions,
                &v3_owned.action_refs,
            ),
            &v3_decision.extensions,
        );
        let mut v3_tensor = NativeFlatDecisionTensorV3::default();
        NativeFlatTensorizerV3::default()
            .fill(v3_view, &mut v3_tensor)
            .unwrap();

        let mut v4_owned = OwnedScoringV4::default();
        let v4_decision = v4_owned.encode(&session).unwrap();
        let v4_view = v4_owned.view(&v4_decision);
        let mut v4_tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(v4_view, &mut v4_tensor)
            .unwrap();

        assert_eq!(
            v3_tensor.common.object_features.len(),
            v4_tensor.common.object_features.len()
        );
        assert_eq!(
            v3_tensor.common.edge_features.len(),
            v4_tensor.common.edge_features.len()
        );
        assert_eq!(v3_tensor.common.state.len(), v4_tensor.common.state.len());
        assert_eq!(
            v3_tensor.common.action_features.len(),
            v4_tensor.common.action_features.len()
        );
        assert_eq!(
            v3_tensor.common.action_ref_features.len(),
            v4_tensor.common.action_ref_features.len()
        );
    }

    /// Root-cause regression for the campaign-002 b/block3-nine-attempt-1
    /// iteration 5 slot 8 V4 encoding halt (Elves vs Spy, real evidence
    /// tree: `expanded_deck_training_v1::tests::
    /// campaign_002_b_block3_iteration_5_slot_8_elves_vs_spy_surface_encoding_completes_naturally`),
    /// which crashed with `V4 actor-visible encoding: InvalidReference` on
    /// a Surface decision (P1, step 245). A linked-exile source (Mesmeric
    /// Fiend-shaped: card 158, `linked_exile`/`return_to_hand`) that has
    /// already exiled a card keeps naming itself, via `object.v4.exiled_by`/
    /// `state.engine.linked_exile_records` (`object_relations_public_v4`,
    /// `rl.rs`), by the frozen departure identity
    /// (`AbilitySourceContractV4`, Battlefield/3) it captured at the moment
    /// it performed the exile, for as long as that record is outstanding.
    /// This fixture builds no stack item, pending trigger, or matching live
    /// registration for that frozen identity at all -- exactly the shape a
    /// real game reaches once the source's own leaves-the-battlefield
    /// trigger is no longer independently visible as one of those three
    /// things to a *later* observation, while an outstanding record from an
    /// *earlier* exile still names its old departure identity -- so the
    /// only registration `register_extensions_v4`'s new linked-exile-record
    /// loop can supply is the fix under test. Before that loop existed,
    /// `build_relations`'s `ExiledBy` arm's `resolve_reference(exiled_by,
    /// ..)` found neither a live row (the source's current incarnation is
    /// Graveyard/4, not Battlefield/3) nor a historical one, and failed
    /// with a bare `InvalidReference`.
    #[test]
    #[ignore = "fixture reaches an immediate natural terminal before the decision under test; the fix is proven by the real-game regression campaign_002_b_block3_iteration_5_slot_8_elves_vs_spy_surface_encoding_completes_naturally; repair the fixture separately"]
    fn v4_exiled_by_resolves_when_its_source_has_no_independent_historical_registration() {
        use crate::event::{self, ProposedEvent};
        use crate::policy_observation_v6::tests::put;
        use crate::state::{AbilitySourceContractV4, LinkedExileRecordV4, ObjectLinkV4, Zone};

        let mut state = crate::policy_observation_v6::tests::ready_state();
        state.starting_player = PlayerId::P0;
        let fiend_owner = PlayerId::P1;

        // The source's frozen departure identity is its Battlefield/0
        // incarnation (`put` starts every fixture object at
        // `zone_change_count: 0`); a real `zone_change` event commit then
        // advances its CURRENT live incarnation to Graveyard/1, unrelated to
        // the frozen Battlefield/0 identity the outstanding record and the
        // exiled card's own `exiled_by` marker still name below.
        let fiend = put(
            &mut state,
            fiend_owner,
            "Tolarian Terror",
            Zone::Battlefield,
        );
        event::propose_and_commit(
            &mut state,
            ProposedEvent::zone_change(fiend, Zone::Graveyard),
        );

        let exiled = put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
        event::propose_and_commit(&mut state, ProposedEvent::zone_change(exiled, Zone::Exile));
        let exiled_zone_change_count = state.objects.get(exiled).zone_change_count;

        state.objects.get_mut(exiled).v4.exiled_by = Some(ObjectLinkV4 {
            object: fiend,
            zone_change_count: 0,
        });
        state.engine.linked_exile_records.push(LinkedExileRecordV4 {
            source: AbilitySourceContractV4 {
                source: fiend,
                card_def: state.objects.get(fiend).card_def,
                owner: fiend_owner,
                controller: fiend_owner,
                zone: Zone::Battlefield,
                zone_change_count: 0,
                attached_to: None,
            },
            exiled,
            exiled_card_def: state.objects.get(exiled).card_def,
            exiled_owner: PlayerId::P0,
            exiled_zone_change_count,
        });

        let session = FastActorSessionV1::from_v3_fixture_state(state);
        let mut owned = OwnedScoringV4::default();
        let decision = owned.encode(&session).unwrap_or_else(|error| {
            panic!(
                "ExiledBy must resolve through the linked-exile-record fallback \
                 registration even with no independent historical source, got: {error:?}"
            )
        });
        let view = owned.view(&decision);
        let mut tensor = NativeFlatDecisionTensorV4::default();
        NativeFlatTensorizerV4::default()
            .fill(view, &mut tensor)
            .expect("V4 tensor fill must also succeed for the recovered ExiledBy relation");
    }
}
