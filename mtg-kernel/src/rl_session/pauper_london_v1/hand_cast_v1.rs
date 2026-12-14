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
    // The driver has exclusive access to the session from reset. In
    // particular no edited/redeterminized state can reuse the binding that
    // advance validated. Apply the *issued* candidate on a disposable copy.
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
            || current.environment_revision != self.environment_revision
            || current.bound_policy_step_count != self.policy_step_count
            || current.bound_physical_decision_count != self.physical_decision_count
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
        let revision = self
            .environment_revision
            .checked_add(1)
            .ok_or("revision exhausted")?;
        let steps = self
            .policy_step_count
            .checked_add(2)
            .filter(|n| *n <= self.max_policy_steps)
            .ok_or("manual cast needs two policy steps")?;
        let physical = self
            .physical_decision_count
            .checked_add(1)
            .filter(|n| *n <= self.max_physical_decisions)
            .ok_or("physical decision limit reached")?;

        let mut actor = Box::new(self.clone());
        let issued = actor.current.take().ok_or("missing cast decision")?;
        let proof = FastActorCurrentCandidateProofV1::from_current(
            &actor.surface,
            &issued,
            selected as usize,
            revision,
        )
        .ok_or("missing cast candidate")?;
        actor
            .surface
            .apply_fast_actor_current_candidate_in_place(&mut actor.state, proof)
            .map_err(|_| "could not stage the issued hand cast")?;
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
        actor.flat_action_cache_spare = issued.flat_action_cache;
        actor.flat_action_cache_spare_v2 = issued.flat_action_cache_v2;
        actor.environment_revision = revision;
        actor.policy_step_count = steps;
        actor.physical_decision_count = physical;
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
