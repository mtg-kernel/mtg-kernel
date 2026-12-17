//! A hand cast may stop once between the surface's apply and the next
//! advance. Only the Pauper driver can resume this private continuation.

use super::*;
use crate::engine::manual_payment_v1::{self, Choice};
use crate::rl::CardStableRefV1;
use crate::surface::SurfaceAction;

pub(crate) struct StagedHandCastV1 {
    actor: Box<FastActorSessionV1>,
    choices: Vec<Choice>,
}

impl FastActorSessionV1 {
    // Neither ordinary recorder has a row for an extra payment answer.
    // A session clone also intentionally drops any armed trace receipt.
    pub(crate) fn check_hand_recording_v1(&self) -> Result<(), String> {
        #[cfg(feature = "gameplay-decision-trace-v1")]
        if self
            .trace_pending
            .0
            .lock()
            .map_err(|_| "trace unavailable")?
            .is_some()
        {
            return Err("manual payment cannot consume an armed gameplay trace".into());
        }
        #[cfg(feature = "eternal-fixtures")]
        if crate::flat_policy_v6::recorder_v1::recording_v1() {
            return Err("manual payment does not support the FlatV9 recorder".into());
        }
        Ok(())
    }

    pub(crate) fn stage_hand_cast_v1(
        &self,
        selected: u32,
    ) -> Result<Option<(CardStableRefV1, StagedHandCastV1)>, String> {
        let current = self.current.as_ref().ok_or("no current action")?;
        let row = current
            .candidates
            .get(selected as usize)
            .ok_or("invalid action index")?;
        let (spell, source) = match (&row.policy_action, &row.semantic) {
            (
                PolicyActionV5::Surface(SurfaceAction::Action(Action::CastSpell(id))),
                ActionSemanticV1::CastSpell { actor, source },
            ) if *actor == current.actor.into()
                && source.arena_id == id.0
                && source.zone == Zone::Hand =>
            {
                (*id, source.clone())
            }
            (PolicyActionV5::Surface(SurfaceAction::Action(Action::CastSpell(_))), _)
            | (_, ActionSemanticV1::CastSpell { .. }) => {
                return Err("manual payment requires a hand cast".into())
            }
            _ => return Ok(None),
        };
        if self.terminal.is_some()
            || current.substep_index != 0
            || current.substep_count != 1
            || self.pauper_london_pending_v1()
            || crate::step_bound_v1::work_exceeded_v1(&self.state)
            || crate::rl::card_ref(&self.state, spell).map_err(|e| e.to_string())? != source
        {
            return Err("manual payment requires the current hand cast".into());
        }

        // Reserve both policy answers before offering a menu. The cast
        // remains a single physical decision and advances the revision once.
        self.check_hand_recording_v1()?;
        self.validate_step_contract_v1()
            .map_err(|e| e.to_string())?;
        let steps = self
            .policy_step_count
            .checked_add(2)
            .filter(|n| *n <= self.max_policy_steps)
            .ok_or("manual cast needs two policy steps")?;
        if self.physical_decision_count >= self.max_physical_decisions {
            return Err("physical decision limit reached".into());
        }

        let mut actor = Box::new(self.clone());
        actor
            .apply_prechecked_action_v1(
                self.episode_id,
                self.policy_step_count,
                selected,
                FastActorApplyPathV1::InPlace,
            )
            .map_err(|e| e.to_string())?;
        let pending = actor
            .state
            .engine
            .pending_cast
            .as_ref()
            .ok_or("cast was not staged")?;
        if pending.controller != current.actor || pending.spell != spell {
            return Err("staged cast does not match the selected spell".into());
        }
        let choices = manual_payment_v1::choices(&actor.state)?;
        if choices.is_empty() {
            return Err("no supported way to pay for the selected cast".into());
        }
        actor.policy_step_count = steps;
        Ok(Some((source, StagedHandCastV1 { actor, choices })))
    }
}

impl StagedHandCastV1 {
    pub(crate) fn choices(&self) -> &[Choice] {
        &self.choices
    }

    pub(crate) fn finish(&self, index: usize) -> Result<Box<FastActorSessionV1>, String> {
        let choice = *self.choices.get(index).ok_or("invalid payment index")?;
        // Keep even the pending choice unchanged if final validation fails.
        let mut actor = self.actor.clone();
        manual_payment_v1::commit(&mut actor.state, choice)?;
        actor.advance_to_decision_or_terminal();
        Ok(actor)
    }
}
