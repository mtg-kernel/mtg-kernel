//! Fixed-seat, bound human decisions with explicit V3 or V4 validation.
//!
//! This is an in-process adapter, not a BO3 runner or a human evaluation.
//! Only `HumanDecisionV1`, `HumanActionRequestV1`, `HumanActionReceiptV1`, and
//! safe errors are transport data. The session, bindings, and source V6 input
//! remain backend-only. No opponent decision is projected to a human.

mod heartfire_history_v1;
mod heartfire_v12;
pub use heartfire_history_v1::*;
mod bloom_tender_v24;
mod employment_v18;
mod labels;
mod librarian_v20;
mod optional_effect;
mod pauper;
pub use librarian_v20::*;
mod life_ward_v8;
pub use bloom_tender_v24::*;
mod ooze_v11;
pub use employment_v18::*;
mod sower_v14;
pub use sower_v14::*;
mod wildwood_v16;
pub use wildwood_v16::*;
mod cerberus_v19;
mod raid_entry_v21;
pub use cerberus_v19::*;
pub use raid_entry_v21::*;
pub mod extra_turn_v23;
pub use extra_turn_v23::*;
mod juggernaut_v25;
pub use juggernaut_v25::*;
mod ashroot_v27;
pub use ashroot_v27::*;
mod stromkirk_v28;
pub use stromkirk_v28::*;
mod crystal_v22;
pub use crystal_v22::*;
mod arahbo_v31;
mod authority_v17;
mod garruk_v30;
pub use arahbo_v31::*;
pub use authority_v17::*;
mod gourmand_v29;
pub use garruk_v30::*;
pub use gourmand_v29::{
    HumanDecisionGourmandV29, HumanGourmandExtensionsV29, HumanGourmandProjectorV29,
    HumanGourmandResolutionV29, HumanGourmandRestrictionV29, HumanGourmandSacrificeMenuV29,
    HumanGourmandSessionV29, HumanGourmandSnapshotV29,
};

mod frenzied_v15;
pub use frenzied_v15::*;
mod raid_v9;
pub mod variable_cast_v1;
pub use ooze_v11::*;
mod soul_shackled_zombie_v13;
pub use heartfire_v12::*;
mod visible;
pub use life_ward_v8::*;
pub use raid_v9::*;
pub use soul_shackled_zombie_v13::*;
pub use visible::*;

pub mod conqueror_v49;
pub mod eaten_v46;
pub mod elenda_v52;
pub mod fake_v50;
pub mod graveyard_return_v61;
mod limited_graveyard_return_v7;
mod limited_next_five_v6;
pub mod next_five_v59;
pub mod panda_v47;
pub mod prepared_v57;
pub mod ravenous_v51;
pub mod season_v48;
pub use panda_v47::{
    HumanDecisionPandaV47, HumanPandaProjectorV47, HumanPandaSessionV47, HumanPandaSnapshotV47,
};

use crate::rl::PlayerSeatV1;
use crate::rl_session::{FastActorDecisionV1, FastActorSessionV1, FlatActionDecisionBindingV3};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HumanDecisionErrorV1 {
    NotHumanTurn,
    StaleDecision,
    InvalidVisibleReference,
    UnsupportedPrompt,
    InvalidAction,
    ConflictingRetry,
    PromptSequenceExhausted,
    ExecutionFailed,
}

impl std::fmt::Display for HumanDecisionErrorV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotHumanTurn => "Waiting for the opponent.",
            Self::StaleDecision => "This choice is no longer current. Refresh the prompt.",
            Self::InvalidVisibleReference => "The visible decision could not be represented.",
            Self::UnsupportedPrompt => {
                "This decision needs a human-readable description that is not supported yet."
            }
            Self::InvalidAction => "Choose one of the actions listed in the current prompt.",
            Self::ConflictingRetry => "That prompt already accepted a different action.",
            Self::PromptSequenceExhausted => "The prompt sequence is exhausted.",
            Self::ExecutionFailed => "The game could not apply this choice.",
        })
    }
}
impl std::error::Error for HumanDecisionErrorV1 {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanActionRequestV1 {
    pub prompt_seq: u64,
    pub action_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanActionReceiptV1 {
    pub prompt_seq: u64,
    pub action_index: u32,
}

// Deliberately neither Serialize nor Debug: no transport representation for
// the private engine binding or source decision identity exists here.
struct BoundHumanDecisionV1 {
    expected: FastActorDecisionV1,
    binding: FlatActionDecisionBindingV3,
    visible: HumanDecisionV1,
    engine_action_indexes: Vec<u32>,
    cube_labels: bool,
}

/// One adapter belongs to one backend-owned human seat and match session.
/// Drivers must use fresh episode identities for new games, as the V3 session
/// contract requires. Callers cannot choose a new observer in a request.
pub struct HumanDecisionProjectorV1 {
    human_seat: PlayerSeatV1,
    use_v4_binding: bool,
    pauper_labels: bool,
    next_prompt_seq: u64,
    pending: Option<BoundHumanDecisionV1>,
    accepted: Option<HumanActionReceiptV1>,
}

/// Offline projection of recorded actor-visible data through the same menu
/// projection used by the live adapter. This creates no live action binding
/// and does not prove that the supplied record came from a legal engine state.
pub(crate) fn project_recorded_decision_v1(
    observation: &crate::policy_observation_v6::ObservationV6,
    actions: &[crate::rl::ActionSemanticV1],
    human: PlayerSeatV1,
    prompt_seq: u64,
    selected_engine_index: usize,
) -> Result<(HumanDecisionV1, u32), HumanDecisionErrorV1> {
    if selected_engine_index >= actions.len() {
        return Err(HumanDecisionErrorV1::InvalidAction);
    }
    let selected_engine_index =
        u32::try_from(selected_engine_index).map_err(|_| HumanDecisionErrorV1::InvalidAction)?;
    let (visible, engine_indexes) =
        visible::project_decision(observation, actions, human, prompt_seq)?;
    let public_index = engine_indexes
        .iter()
        .position(|index| *index == selected_engine_index)
        .ok_or(HumanDecisionErrorV1::InvalidAction)?;
    let public_index =
        u32::try_from(public_index).map_err(|_| HumanDecisionErrorV1::InvalidAction)?;
    Ok((visible, public_index))
}

// Only project_current constructs this, after authenticating the whole
// ordered candidate vector and the observer on this exact session.
#[cfg(feature = "eternal-fixtures")]
struct CubeMenu<'a> {
    session: &'a FastActorSessionV1,
    observation: &'a crate::policy_observation_v6::ObservationV6,
    actions: &'a [crate::rl::ActionSemanticV1],
}

impl HumanDecisionProjectorV1 {
    #[cfg(all(test, feature = "eternal-fixtures"))]
    pub(crate) fn engine_indexes_for_test(&self) -> &[u32] {
        &self.pending.as_ref().unwrap().engine_action_indexes
    }

    fn cube_labels(&self, session: &FastActorSessionV1) -> bool {
        cfg!(feature = "eternal-fixtures") && self.use_v4_binding && session.is_cube_v1()
    }

    pub fn new(human_seat: PlayerSeatV1) -> Self {
        Self {
            human_seat,
            use_v4_binding: false,
            pauper_labels: false,
            next_prompt_seq: 1,
            pending: None,
            accepted: None,
        }
    }

    /// Explicit opt-in for runtimes whose playing policy uses V4 references.
    /// Legacy constructors continue validating the original V3 cache.
    pub(crate) fn new_v4(human_seat: PlayerSeatV1) -> Self {
        Self {
            use_v4_binding: true,
            ..Self::new(human_seat)
        }
    }

    /// Fixed-seat Pauper play with London mulligans. Uses the same validated
    /// V4 references, public menu ordering and submission binding as V4.
    pub fn new_pauper_v4(human_seat: PlayerSeatV1) -> Self {
        Self {
            pauper_labels: true,
            ..Self::new_v4(human_seat)
        }
    }

    fn decision_input(
        &self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
    ) -> Result<
        (
            crate::policy_observation_v6::ObservationV6,
            Vec<crate::rl::ActionSemanticV1>,
            FlatActionDecisionBindingV3,
        ),
        HumanDecisionErrorV1,
    > {
        if self.use_v4_binding {
            // Validate the same live Cube rows on display and on submission.
            // Drop the encoding scope before step prepares the next decision.
            let _scope = session
                .is_cube_v1()
                .then(crate::flat_policy_v6::v9_scope_v1);
            session.human_current_decision_input_v4(expected, self.human_seat)
        } else {
            session.human_current_decision_input_v1(expected, self.human_seat)
        }
        .map_err(|_| HumanDecisionErrorV1::StaleDecision)
    }

    /// Read-only with respect to game state and RNG. Reprinting the same
    /// validated decision preserves all prompt bytes and request identity.
    pub fn project_current(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
    ) -> Result<HumanDecisionV1, HumanDecisionErrorV1> {
        if expected.acting_player != self.human_seat {
            return Err(HumanDecisionErrorV1::NotHumanTurn);
        }
        let (mut observation, mut actions, binding) = self.decision_input(session, expected)?;
        let cube_labels = self.cube_labels(session);
        if self.pauper_labels && session.is_cube_v1() {
            return Err(HumanDecisionErrorV1::UnsupportedPrompt);
        }
        if let Some(pending) = &self.pending {
            if pending.expected == expected
                && pending.binding == binding
                && pending.cube_labels == cube_labels
            {
                return Ok(pending.visible.clone());
            }
        }
        let next = self
            .next_prompt_seq
            .checked_add(1)
            .ok_or(HumanDecisionErrorV1::PromptSequenceExhausted)?;
        let mut project = || {
            #[cfg(feature = "eternal-fixtures")]
            if cube_labels {
                return visible::cube::project(
                    CubeMenu {
                        session,
                        observation: &observation,
                        actions: &actions,
                    },
                    self.next_prompt_seq,
                );
            }
            let state = session.game_state();
            if self.pauper_labels {
                let grants = pauper::trigger_grants(state, &mut observation, &mut actions)?;
                let choice = state
                    .engine
                    .pending_effect
                    .as_ref()
                    .and_then(|effect| effect.choice.as_ref())
                    .filter(|choice| PlayerSeatV1::from(choice.player()) == self.human_seat);
                return visible::project_with_labels(
                    &observation,
                    &actions,
                    self.human_seat,
                    self.next_prompt_seq,
                    Some(&grants),
                    |action, handles| {
                        if let Some(text) = optional_effect::label(
                            state,
                            action,
                            &observation,
                            handles,
                            self.human_seat,
                        )? {
                            return Ok(text);
                        }
                        pauper::label(
                            action,
                            &observation,
                            handles,
                            self.human_seat,
                            choice,
                            &grants,
                        )
                    },
                );
            }
            visible::project_with_labels(
                &observation,
                &actions,
                self.human_seat,
                self.next_prompt_seq,
                None,
                |action, handles| {
                    if let Some(text) = optional_effect::label(
                        state,
                        action,
                        &observation,
                        handles,
                        self.human_seat,
                    )? {
                        return Ok(text);
                    }
                    let text = labels::label(action, &observation, handles, self.human_seat)?;
                    Ok(labels::granted_tap(state, action, handles).unwrap_or(text))
                },
            )
        };
        let (visible, engine_action_indexes) = project()?;
        self.pending = Some(BoundHumanDecisionV1 {
            expected,
            binding,
            visible: visible.clone(),
            engine_action_indexes,
            cube_labels,
        });
        self.next_prompt_seq = next;
        Ok(visible)
    }

    /// Accept exactly one listed action at the private current binding.
    /// An immediate identical retry returns its receipt without applying it
    /// twice. Receipts contain no next-actor observation or terminal detail.
    /// A future transport driver must journal accepted commands durably; this
    /// in-memory receipt cache does not implement crash recovery.
    pub fn submit(
        &mut self,
        session: &mut FastActorSessionV1,
        request: HumanActionRequestV1,
    ) -> Result<HumanActionReceiptV1, HumanDecisionErrorV1> {
        if let Some(receipt) = &self.accepted {
            if receipt.prompt_seq == request.prompt_seq {
                return if receipt.action_index == request.action_index {
                    Ok(receipt.clone())
                } else {
                    Err(HumanDecisionErrorV1::ConflictingRetry)
                };
            }
        }
        let pending = self
            .pending
            .as_ref()
            .ok_or(HumanDecisionErrorV1::StaleDecision)?;
        if pending.visible.prompt_seq != request.prompt_seq {
            return Err(HumanDecisionErrorV1::StaleDecision);
        }
        if request.action_index as usize >= pending.visible.actions.len() {
            return Err(HumanDecisionErrorV1::InvalidAction);
        }
        let engine_index = pending.engine_action_indexes[request.action_index as usize];
        let result = if self.use_v4_binding {
            // V4 has no V3 cache. Revalidate the exact expected decision, origin,
            // legal menu and commitment before applying its private engine index.
            let (_, _, current_binding) = self.decision_input(session, pending.expected)?;
            if current_binding != pending.binding
                || self.cube_labels(session) != pending.cube_labels
            {
                return Err(HumanDecisionErrorV1::StaleDecision);
            }
            session.step(
                pending.expected.episode_id,
                pending.expected.step,
                engine_index,
            )
        } else {
            session
                .flat_policy_validate_cached_binding_v3(pending.expected, pending.binding)
                .map_err(|_| HumanDecisionErrorV1::StaleDecision)?;
            session.consume_current_flat_action_slice_v3(pending.binding, engine_index)
        };
        self.pending = None;
        result.map_err(|_| HumanDecisionErrorV1::ExecutionFailed)?;
        let receipt = HumanActionReceiptV1 {
            prompt_seq: request.prompt_seq,
            action_index: request.action_index,
        };
        self.accepted = Some(receipt.clone());
        Ok(receipt)
    }
}

mod inspiration_v37;
mod twinflame_v38;
pub use inspiration_v37::*;
pub use twinflame_v38::{
    HumanDecisionTwinflameV38, HumanTwinflameExtensionsV38, HumanTwinflameProjectorV38,
    HumanTwinflameSessionV38, HumanTwinflameSnapshotV38,
};
mod banner_v36;
mod fiery_v33;
mod zul_ashur_v35;
pub use banner_v36::*;
pub use fiery_v33::*;
mod fishing_pole_v39;
mod krenko_v34;
pub use fishing_pole_v39::*;
pub use krenko_v34::*;
pub use zul_ashur_v35::*;

mod strongbox_v32;
pub use strongbox_v32::*;

mod banishing_v26;
pub use banishing_v26::*;

mod akroma_early_v40;
mod akroma_families_v40;
pub use akroma_early_v40::{HumanEarlyV40, HumanZombieContextV40};
mod akroma_v40;
mod game_outcome_family_v40;
mod game_outcome_v41;
mod limited_common_v1;
mod limited_common_v2;
mod limited_common_v3;
mod limited_elenda_v4;
mod limited_prepared_v5;
pub use akroma_families_v40::HumanFamilyV40;
pub use akroma_v40::{
    HumanAkromaExtensionsV40, HumanAkromaGrantV40, HumanAkromaProjectorV40, HumanAkromaSessionV40,
    HumanAkromaSnapshotV40, HumanColorDepartureV40, HumanDecisionAkromaV40,
};
pub use game_outcome_family_v40::{HumanGameOutcomeFamilyV40, HumanGameOutcomeRulesV40};
pub use game_outcome_v41::{
    HumanDecisionGameOutcomeV41, HumanGameOutcomeExtensionsV41, HumanGameOutcomeProjectorV41,
    HumanGameOutcomeSessionV41, HumanGameOutcomeSnapshotV41, HumanGameOutcomeSourceV41,
};
pub use graveyard_return_v61::{
    HumanDecisionGraveyardReturnV61, HumanGraveyardReturnProjectorV61,
    HumanGraveyardReturnSessionV61, HumanGraveyardReturnSnapshotV61,
    HumanVisibleStateGraveyardReturnV61,
};
pub(crate) use limited_common_v1::project_limited_common_v1;
pub use limited_common_v1::{LimitedCombatAssignmentV1, LimitedCombatV1, LimitedCommonDecisionV1};
pub(crate) use limited_common_v2::project_limited_common_v2;
pub use limited_common_v2::LimitedCommonDecisionV2;
pub(crate) use limited_common_v3::project_limited_common_v3;
pub use limited_common_v3::LimitedCommonDecisionV3;
pub(crate) use limited_elenda_v4::project_limited_elenda_v4;
pub use limited_elenda_v4::LimitedElendaDecisionV4;
pub(crate) use limited_graveyard_return_v7::project_limited_graveyard_return_v7;
pub use limited_graveyard_return_v7::LimitedGraveyardReturnDecisionV7;
pub(crate) use limited_next_five_v6::project_limited_next_five_v6;
pub use limited_next_five_v6::LimitedNextFiveDecisionV6;
pub(crate) use limited_prepared_v5::project_limited_prepared_v5;
pub use limited_prepared_v5::LimitedPreparedDecisionV5;
pub use next_five_v59::{
    HumanDecisionNextFiveV59, HumanNextFiveActivationV59, HumanNextFiveProjectorV59,
    HumanNextFiveSessionV59, HumanNextFiveSnapshotV59, HumanNextFiveTargetV59,
    HumanVisibleStateNextFiveV59,
};

pub mod ajani_v42;
pub use ajani_v42::{
    HumanAjaniProjectorV42, HumanAjaniSessionV42, HumanAjaniSnapshotV42, HumanDecisionAjaniV42,
};

pub mod divine_v44;
pub mod hunter_v45;
pub use hunter_v45::{
    HumanDecisionHunterV45, HumanHunterProjectorV45, HumanHunterSessionV45, HumanHunterSnapshotV45,
};
pub mod faebloom_v43;
pub use divine_v44::{
    HumanDecisionDivineV44, HumanDivineProjectorV44, HumanDivineSessionV44, HumanDivineSnapshotV44,
};
pub use faebloom_v43::{
    HumanDecisionFaebloomV43, HumanFaebloomProjectorV43, HumanFaebloomSessionV43,
    HumanFaebloomSnapshotV43,
};

#[cfg(test)]
mod tests;

pub use eaten_v46::{
    HumanDecisionEatenV46, HumanEatenProjectorV46, HumanEatenSessionV46, HumanEatenSnapshotV46,
};

pub mod call_v62;
mod limited_call_v8;
pub use call_v62::{
    HumanCallProjectorV62, HumanCallSessionV62, HumanCallSnapshotV62, HumanDecisionCallV62,
    HumanVisibleStateCallV62,
};
pub(crate) use limited_call_v8::project_limited_call_v8;
pub use limited_call_v8::LimitedCallDecisionV8;

pub mod end_turn_v68;
pub use end_turn_v68::{
    HumanDecisionEndTurnV68, HumanEndTurnProjectorV68, HumanEndTurnSessionV68,
    HumanEndTurnSnapshotV68, HumanVisibleStateEndTurnV68,
};

mod limited_end_turn_v9;
pub(crate) use limited_end_turn_v9::project_limited_end_turn_v9;
pub use limited_end_turn_v9::LimitedEndTurnDecisionV9;

pub mod genesis_wave_v69;
pub use genesis_wave_v69::{
    HumanDecisionGenesisWaveV69, HumanGenesisWaveProjectorV69, HumanGenesisWaveSessionV69,
    HumanGenesisWaveSnapshotV69, HumanVisibleStateGenesisWaveV69,
};
pub(crate) mod limited_genesis_wave_v10;
pub(crate) use limited_genesis_wave_v10::project_limited_genesis_wave_v10;
pub use limited_genesis_wave_v10::LimitedGenesisWaveDecisionV10;

pub mod vivien_v70;
pub use vivien_v70::{
    HumanDecisionVivienV70, HumanVisibleStateVivienV70, HumanVivienProjectorV70,
    HumanVivienSessionV70, HumanVivienSnapshotV70,
};

pub(crate) mod limited_vivien_v11;
pub(crate) use limited_vivien_v11::project_limited_vivien_v11;
pub use limited_vivien_v11::LimitedVivienDecisionV11;

pub mod muldrotha_v71;
pub use muldrotha_v71::{
    HumanDecisionMuldrothaV71, HumanMuldrothaProjectorV71, HumanMuldrothaSessionV71,
    HumanMuldrothaSnapshotV71, HumanVisibleStateMuldrothaV71,
};
pub(crate) mod limited_muldrotha_v12;
pub(crate) use limited_muldrotha_v12::project_limited_muldrotha_v12;
pub use limited_muldrotha_v12::LimitedMuldrothaDecisionV12;

pub mod tinybones_v72;
pub use tinybones_v72::{
    HumanDecisionTinybonesV72, HumanTinybonesProjectorV72, HumanTinybonesSessionV72,
    HumanTinybonesSnapshotV72, HumanVisibleStateTinybonesV72,
};

pub(crate) mod limited_tinybones_v13;
pub(crate) use limited_tinybones_v13::project_limited_tinybones_v13;
pub use limited_tinybones_v13::LimitedTinybonesDecisionV13;

pub mod liliana_v73;
pub use liliana_v73::{
    HumanDecisionLilianaV73, HumanLilianaProjectorV73, HumanLilianaSessionV73,
    HumanLilianaSnapshotV73, HumanVisibleStateLilianaV73,
};
pub(crate) mod limited_liliana_v14;
pub(crate) use limited_liliana_v14::project_limited_liliana_v14;
pub use limited_liliana_v14::LimitedLilianaDecisionV14;

pub mod chandra_v74;
pub use chandra_v74::{
    HumanChandraProjectorV74, HumanChandraSessionV74, HumanChandraSnapshotV74,
    HumanDecisionChandraV74, HumanVisibleStateChandraV74,
};
pub(crate) mod limited_chandra_v15;
pub(crate) use limited_chandra_v15::project_limited_chandra_v15;
pub use limited_chandra_v15::LimitedChandraDecisionV15;

pub mod chosen_type_v1;
pub mod kaito_v75;
pub use kaito_v75::{
    HumanDecisionKaitoV75, HumanKaitoProjectorV75, HumanKaitoSessionV75, HumanKaitoSnapshotV75,
    HumanVisibleStateKaitoV75,
};

pub(crate) mod limited_kaito_v16;
pub(crate) use limited_kaito_v16::project_limited_kaito_v16;
pub use limited_kaito_v16::LimitedKaitoDecisionV16;

mod aberration_consumer_v1;
mod curator_consumer_v1;
mod drakuseth_consumer_v1;
mod edict_consumer_v1;
mod electroduplicate_consumer_v1;
mod embercleave_consumer_v1;
mod etali_primal_storm_consumer_v1;
mod fiend_artisan_consumer_v1;
mod greatwurm_consumer_v1;
mod harvester_consumer_v1;
mod kykar_consumer_v1;
mod lathril_consumer_v1;
mod leyline_axe_consumer_v1;
mod loot_consumer_v1;
mod moon_consumer_v1;
mod omniscience_consumer_v1;
mod progenitus_consumer_v1;
mod sphinx_lore_consumer_v1;
mod thousand_year_storm_consumer_v1;
mod tutelage_consumer_v1;
mod zimone_consumer_v1;

#[cfg(test)]
mod optional_effect_tests;
#[cfg(all(test, feature = "eternal-fixtures"))]
mod owned_draws_tests;
