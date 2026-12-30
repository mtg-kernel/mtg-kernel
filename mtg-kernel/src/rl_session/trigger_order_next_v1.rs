//! Sequential ordering of one large simultaneous trigger group in the flat
//! V3 and CubeV1 sessions of `limited40-v1` (Cube) games (#1036).
//!
//! A group above `rl::MAX_TRIGGER_ORDER_OBJECTS` cannot be offered as one
//! menu of complete permutations. For a gated session the group instead
//! opens the PolicySurfaceV5 Hunter-v45 ordering prefix for exactly that
//! group: substep `k` offers the `n - k` occurrences not yet chosen, in
//! pending order (`rl::hunter_trigger_order_candidates_v45`, the helper the
//! JSON Limited session's `rl::limited_trigger_order_candidates_v1` wraps),
//! and the last pick commits the one complete `Action::OrderTriggers`. Every
//! permutation stays reachable; only the policy step counter advances
//! between picks, and the physical decision completes once.
//!
//! Groups of at most `MAX_TRIGGER_ORDER_OBJECTS`, every other contract mode
//! and every session whose decks are not `limited40-v1` keep their existing
//! single permutation decision (and, above the cap, its fail-closed stop).

use super::*;

/// The #1036 gate (lead ruling B): only `limited40-v1` (Cube) sessions may
/// order a group above `MAX_TRIGGER_ORDER_OBJECTS` one occurrence at a time.
/// Pauper and every other format keep today's fail-closed stop.
pub(super) fn trigger_order_next_gate_v1(
    deck_format: Option<crate::sideboard::DeckFormatV1>,
) -> bool {
    cfg!(feature = "limited-fdn-fixtures")
        && deck_format == Some(crate::sideboard::DeckFormatV1::Limited40V1)
}

/// The occurrence menu of one prefix of an open group.
#[cfg(feature = "limited-fdn-fixtures")]
pub(super) fn trigger_order_next_candidates_v1(
    player: PlayerId,
    pending: &[crate::trigger::PendingTrigger],
    prefix: &[usize],
    state: &crate::state::GameState,
) -> Result<Vec<CorePolicyActionCandidateV1>, RlContractError> {
    crate::rl::hunter_trigger_order_candidates_v45(player, pending, prefix, state)
}

#[cfg(not(feature = "limited-fdn-fixtures"))]
pub(super) fn trigger_order_next_candidates_v1(
    _player: PlayerId,
    _pending: &[crate::trigger::PendingTrigger],
    _prefix: &[usize],
    _state: &crate::state::GameState,
) -> Result<Vec<CorePolicyActionCandidateV1>, RlContractError> {
    Err(RlContractError(
        "sequential trigger ordering requires limited-fdn-fixtures".into(),
    ))
}

impl FastActorSessionV1 {
    /// Whether this session's contract mode orders an open group by prefix.
    pub(super) fn trigger_order_next_mode_v1(&self) -> bool {
        matches!(
            self.flat_action_contract_mode,
            FlatActionContractModeV1::V3 | FlatActionContractModeV1::CubeV1
        )
    }

    /// Opens the ordering prefix when a gated session surfaces a group above
    /// the cap. A no-op for every other decision, mode and session (and in
    /// every build without `limited-fdn-fixtures`, whose gate never holds).
    pub(super) fn open_trigger_order_next_v1(
        &mut self,
        surfaced: &PolicyDecisionV5,
    ) -> Result<(), String> {
        let large_group = matches!(
            surfaced,
            PolicyDecisionV5::Surface(SurfaceDecision::Decision(Decision::OrderTriggers {
                pending,
                ..
            })) if pending.len() > crate::rl::MAX_TRIGGER_ORDER_OBJECTS
        );
        if !large_group
            || !self.trigger_order_next_mode_v1()
            || !self.surface.limited40_trigger_order_next_v1()
            || self.surface.has_hunter_order_v45()
        {
            return Ok(());
        }
        self.surface
            .open_trigger_order_next_v1(&self.state, surfaced, self.environment_revision)
    }
}

impl FastActorSessionV1 {
    /// Whether `semantic` is a next-occurrence row of this session's open
    /// group (#1036). False for every other row, mode and session.
    pub(super) fn trigger_order_next_row_v1(&self, semantic: &ActionSemanticV1) -> bool {
        #[cfg(feature = "limited-fdn-fixtures")]
        {
            self.trigger_order_next_mode_v1()
                && self.surface.has_hunter_order_v45()
                && matches!(semantic, ActionSemanticV1::ChooseTriggerOrderNext { .. })
        }
        #[cfg(not(feature = "limited-fdn-fixtures"))]
        {
            let _ = semantic;
            false
        }
    }

    /// The V4 flat slice's origin proof while a group is open (#1036): the
    /// surface still owns exactly the surfaced group and prefix, this decision
    /// carries its substeps, and the menu is the shared helper's exact menu.
    /// `Ok(false)` when no group is open, so the ordinary proof runs instead.
    pub(super) fn validate_trigger_order_next_origin_v1(
        &self,
        current: &FastActorCurrentDecisionV1,
    ) -> Result<bool, FlatActionDecisionSliceErrorV1> {
        use FlatActionDecisionSliceErrorV1 as E;
        if !self.trigger_order_next_mode_v1() || !self.surface.has_hunter_order_v45() {
            return Ok(false);
        }
        if current.environment_revision != self.environment_revision
            || current.bound_policy_step_count != self.policy_step_count
            || current.bound_physical_decision_count != self.physical_decision_count
            || current.decision_kind != FastActorDecisionKindV1::Surface
        {
            return Err(E::CorruptCurrentBinding);
        }
        if !self
            .surface
            .validate_hunter_order_header_v45(
                &self.state,
                self.environment_revision,
                &current.origin_decision,
                (current.substep_index, current.substep_count),
            )
            .map_err(|_| E::InvalidDecisionRelation)?
        {
            return Err(E::InvalidDecisionRelation);
        }
        let (player, pending, prefix) = self
            .surface
            .hunter_order_parts_v45(&self.state)
            .map_err(|_| E::InvalidDecisionRelation)?
            .ok_or(E::InvalidDecisionRelation)?;
        let menu = trigger_order_next_candidates_v1(player, pending, prefix, &self.state)
            .map_err(|_| E::InvalidDecisionRelation)?;
        if current.actor != player || menu.is_empty() || menu != current.candidates {
            return Err(E::InvalidDecisionRelation);
        }
        Ok(true)
    }
}

/// A next-occurrence row's engine action is its own prefix extended by
/// exactly its occurrence (#1036).
pub(super) fn validate_trigger_order_next_pair_v1(
    candidate: &CorePolicyActionCandidateV1,
) -> Result<(), FlatActionDecisionSliceErrorV1> {
    #[cfg(feature = "limited-fdn-fixtures")]
    if let (
        ActionSemanticV1::ChooseTriggerOrderNext {
            trigger_index,
            ordered_prefix,
            ..
        },
        PolicyActionV5::Surface(crate::surface::SurfaceAction::Action(
            crate::engine::Action::OrderTriggers(order),
        )),
    ) = (&candidate.semantic, &candidate.policy_action)
    {
        if order.len() == ordered_prefix.len() + 1
            && order.starts_with(ordered_prefix)
            && order.last() == Some(trigger_index)
        {
            return Ok(());
        }
    }
    let _ = candidate;
    Err(FlatActionDecisionSliceErrorV1::InvalidDecisionRelation)
}

/// The FlatV7 row of one next occurrence (#1036). It reuses action-kind
/// column 26 (`OrderTriggers`) with one `PendingSources` reference: the
/// occurrence's pending position (`order_index`) and the stack slot it takes
/// (`associated_order`, the prefix length), as a full permutation row names
/// each of its positions. `option_index`/`option_count` are the occurrence
/// index and group size, `selected_count` the prefix length and `remaining`
/// the occurrences still to place, this one included. The feature layout and
/// contract digest are unchanged; a full permutation row never sets these
/// fields, and this row appears only inside a group above the cap.
pub(super) fn trigger_order_next_flat_core_v1<F>(
    semantic: &ActionSemanticV1,
    expected_actor: PlayerSeatV1,
    ref_start: u32,
    emit_ref: &mut F,
) -> Result<FlatActionCoreV1, FlatActionDecisionSliceErrorV1>
where
    F: FnMut(
        FlatActionRefRoleV1,
        u16,
        u16,
        &CardStableRefV1,
    ) -> Result<(), FlatActionDecisionSliceErrorV1>,
{
    use FlatActionDecisionSliceErrorV1 as E;
    #[cfg(feature = "limited-fdn-fixtures")]
    if let ActionSemanticV1::ChooseTriggerOrderNext {
        actor,
        source,
        trigger_index,
        ordered_prefix,
        pending_count,
    } = semantic
    {
        if *actor != expected_actor {
            return Err(E::ActingPlayerMismatch);
        }
        if *pending_count <= crate::rl::MAX_TRIGGER_ORDER_OBJECTS
            || *trigger_index >= *pending_count
            || ordered_prefix.len() >= *pending_count
            || ordered_prefix.contains(trigger_index)
        {
            return Err(E::InvalidTriggerOrder);
        }
        let narrow = |value: usize| u16::try_from(value).map_err(|_| E::CheckedIntegerRange);
        emit_ref(
            FlatActionRefRoleV1::PendingSources,
            narrow(*trigger_index)?,
            narrow(ordered_prefix.len())?,
            source,
        )?;
        return Ok(FlatActionCoreV1 {
            kind: FlatActionKindV1::OrderTriggers,
            option_index: narrow(*trigger_index)?,
            option_count: narrow(*pending_count)?,
            selected_count: narrow(ordered_prefix.len())?,
            // The exact remainder is option_count minus selected_count.
            // The legacy byte lane saturates when that value exceeds 255.
            remaining: (*pending_count - ordered_prefix.len()).min(usize::from(u8::MAX)) as u8,
            ref_start,
            ref_len: 1,
            ..FlatActionCoreV1::default()
        });
    }
    let _ = (semantic, expected_actor, ref_start, emit_ref);
    Err(E::UnsupportedActionSemantic)
}

#[cfg(all(test, feature = "limited-fdn-fixtures"))]
mod tests;
