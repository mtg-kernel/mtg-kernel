//! Opt-in, in-process ordering of one already issued group of 2 to 7 triggers.
//!
//! After [`PolicySurfaceV5::next_decision`], handle [`PolicyDecisionV5::is_terminal`]
//! first. A terminal outcome admits no answer. For a live decision call
//! [`NativeTriggerOrderV1::try_open`] before enumerating action candidates.
//! Continue on the existing path only for `Ok(None)`. Propagate errors.
//!
//! For `Ok(Some(order))`, give only each [`TriggerMenuV1`] to the acting policy.
//! Pass its selected original index to `pick` and call `finish` when `menu`
//! returns `None`. Dropping the order abandons its prefix without answering
//! the physical decision.
//!
//! This API uses [`PolicySurfaceV5::apply`] for an in-process decision.
//! Sessions that manage their own revisions keep their existing routing.
//! Pass the surface that issued the decision and the counters at its start.
//! Reserve policy steps for the whole group, including the last forced pick.
//! Each menu's indices refer to the leading entries of the acting observation's
//! pending triggers. To replay a partial order, open the saved in-process
//! decision again and submit the recorded indices against fresh menus.
//! The observation hash alone does not identify the ordering prefix.

use crate::engine::{self, Action, Decision};
use crate::ids::PlayerId;
use crate::policy_surface_v5::{PolicyActionV5, PolicyDecisionV5, PolicySurfaceV5};
use crate::rl::{self, ObservationV5};
use crate::state::GameState;
use crate::step_bound_v1::{self, IssuedWorldV1};
use crate::surface_v2::{SurfaceAction, SurfaceDecision};
use std::sync::Arc;

/// Counts before opening, or after a successful commit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TriggerOrderCountsV1 {
    pub policy_steps: u64,
    pub physical_decisions: u64,
}

#[derive(Clone)]
struct Occurrences {
    prefix: Vec<usize>,
    remaining: Vec<usize>,
}

impl Occurrences {
    fn new(count: usize) -> Option<Self> {
        (2..=rl::MAX_TRIGGER_ORDER_OBJECTS)
            .contains(&count)
            .then(|| Self {
                prefix: Vec::new(),
                remaining: (0..count).collect(),
            })
    }

    fn after(&self, index: usize) -> Result<Self, String> {
        let position = self
            .remaining
            .iter()
            .position(|&i| i == index)
            .ok_or("trigger occurrence is not available")?;
        let mut next = self.clone();
        next.remaining.remove(position);
        next.prefix.push(index);
        Ok(next)
    }
}

/// Acting-seat observation and original positions in its leading pending group.
/// Equal-looking occurrences keep separate positions. Placement is bottom first.
pub struct TriggerMenuV1 {
    observation: ObservationV5,
    choices: Arc<Occurrences>,
}

impl TriggerMenuV1 {
    pub fn observation(&self) -> &ObservationV5 {
        &self.observation
    }

    pub fn ordered_prefix(&self) -> &[usize] {
        &self.choices.prefix
    }

    pub fn remaining(&self) -> &[usize] {
        &self.choices.remaining
    }
}

/// Exclusive borrows keep the issued world and surface fixed across picks.
pub struct NativeTriggerOrderV1<'a> {
    state: &'a mut GameState,
    surface: &'a mut PolicySurfaceV5,
    actor: PlayerId,
    counts: TriggerOrderCountsV1,
    choices: Arc<Occurrences>,
}

impl<'a> NativeTriggerOrderV1<'a> {
    /// Other nonterminal decisions and groups above the legacy cap retain their own
    /// routing, including the existing large-group opt-in and refusals.
    pub fn try_open(
        state: &'a mut GameState,
        surface: &'a mut PolicySurfaceV5,
        decision: &PolicyDecisionV5,
        counts: TriggerOrderCountsV1,
    ) -> Result<Option<Self>, String> {
        if step_bound_v1::work_exceeded_v1(state) {
            return Err("trigger ordering cannot start past the work bound".into());
        }
        if decision.is_terminal()
            || state.engine.halted.is_some()
            || engine::check_game_over(state).is_some()
        {
            return Err("a terminal admits no trigger order".into());
        }
        let PolicyDecisionV5::Surface(SurfaceDecision::Decision(origin)) = decision else {
            return Ok(None);
        };
        let Decision::OrderTriggers { player, pending } = origin else {
            return Ok(None);
        };
        let n = pending.len();
        let choices = match Occurrences::new(n) {
            Some(choices) => choices,
            None if n < 2 => return Err("trigger order requires at least two occurrences".into()),
            None => return Ok(None),
        };
        let offer = state
            .engine
            .event_history
            .issuance_v1()
            .offer()
            .ok_or("trigger ordering requires an issued decision")?;
        let context = surface.harness_public_context();
        if surface.scan_active()
            || surface.has_hunter_order_v45()
            || context.blockers.is_some()
            || context.discard.is_some()
            || context.optional_cost.is_some()
        {
            return Err("another surface choice is open".into());
        }

        // The issued world fingerprints the queue length. Check both the
        // contents and the end of the leading same-controller group separately.
        let queue = &state.engine.pending_triggers;
        if offer.issuer != step_bound_v1::IssuerV1::Surface
            || &offer.decision != origin
            || offer.world != IssuedWorldV1::of(state)
            || !matches!(*player, PlayerId::P0 | PlayerId::P1)
            || pending
                .iter()
                .any(|p| p.controller != *player || p.placement_ordered)
            || queue.get(..n) != Some(pending.as_slice())
            || queue.get(n).is_some_and(|p| p.controller == *player)
        {
            return Err("trigger order is not the current issued group".into());
        }
        // As for cached combat choices, check restored data without consuming it.
        engine::restore_preflight_v1(state).map_err(|(_, error)| error)?;
        engine::validate_storm_cast_receipts_v1(state)?;
        engine::check_cached_cast_receipts_v1(state).map_err(|(_, error)| error)?;
        if counts.policy_steps.checked_add(n as u64).is_none()
            || counts.physical_decisions == u64::MAX
        {
            return Err("trigger order counters would overflow".into());
        }
        Ok(Some(Self {
            state,
            surface,
            actor: *player,
            counts,
            choices: Arc::new(choices),
        }))
    }

    /// The actor's ordinary V5 visibility rules and refusals apply at every pick.
    pub fn menu(&self) -> Result<Option<TriggerMenuV1>, String> {
        let remaining = self.choices.remaining.len();
        if remaining == 0 {
            return Ok(None);
        }
        let k = self.choices.prefix.len();
        let observation = rl::observe_policy_v5(
            self.state,
            self.surface,
            self.actor,
            self.counts.policy_steps,
            self.counts.physical_decisions,
            k as u32,
            (k + remaining) as u32,
        )
        .map_err(|error| error.0)?;
        Ok(Some(TriggerMenuV1 {
            observation,
            choices: Arc::clone(&self.choices),
        }))
    }

    /// Select one original index, including the forced final occurrence.
    pub fn pick(&mut self, menu: &TriggerMenuV1, index: usize) -> Result<(), String> {
        // Only this opening at this exact prefix shares the immutable allocation.
        if !Arc::ptr_eq(&self.choices, &menu.choices) {
            return Err("stale trigger order menu".into());
        }
        self.choices = Arc::new(self.choices.after(index)?);
        self.counts.policy_steps += 1;
        Ok(())
    }

    /// Consume the completed order and submit exactly one ordinary surface action.
    pub fn finish(mut self) -> Result<TriggerOrderCountsV1, String> {
        if !self.choices.remaining.is_empty() {
            return Err("trigger order is incomplete".into());
        }
        let order = Arc::unwrap_or_clone(self.choices).prefix;
        self.surface.apply(
            self.state,
            PolicyActionV5::Surface(SurfaceAction::Action(Action::OrderTriggers(order))),
        )?;
        self.counts.physical_decisions += 1;
        Ok(self.counts)
    }
}

#[cfg(test)]
mod tests;
