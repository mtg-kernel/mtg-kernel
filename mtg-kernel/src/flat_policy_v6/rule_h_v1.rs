//! FlatV9 rule H (design `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md` A3 rule 2,
//! B20): on a decision A4 admits for S, every node reference to a hidden
//! source occurrence resolves to that occurrence's single detached node, and
//! every node V9 adds or relocates sits at a canonical key.
//!
//! V8 binds a hidden stack source to any row with the same arena id, zone
//! change count and controller (`flat_policy_v2.rs`
//! `add_validated_historical_source_v3`), for example one of two same-name
//! known-hand rows, so which physical copy supplied an ability could reach a
//! tensor. The rewrite below edits only the public V4 tables after the
//! relaxed encode returns (`flat_policy_v2.rs` stays untouched, B1), and the
//! reorder places the appended rows in key order.

use super::additions_v1::hidden_from_actor_v1;
use crate::flat_policy_v2::{
    FlatContextSubroleV2, FlatDecisionErrorV2, FlatObjectCoreV2, FlatObjectGroupV2,
    FlatObjectSourceKindV2, FlatRelationPayloadV2, FlatRelationRoleV2, FlatScoringOwnedBuffersV2,
};
use crate::flat_policy_v4::{FlatDecisionV4, HistoricalSourceContextV7};
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{CardStableRefV1, TargetRefV1};

/// Reads one of the test-only [`switches`]; always false outside tests.
macro_rules! fix_disabled {
    ($switch:ident) => {{
        #[cfg(test)]
        {
            switches::$switch.with(std::cell::Cell::get)
        }
        #[cfg(not(test))]
        {
            false
        }
    }};
}

/// Whether B21 disabled the search tie rule (test builds only).
pub(crate) fn search_tie_disabled_v1() -> bool {
    fix_disabled!(NO_SEARCH_TIE)
}

/// Whether B21 disabled the legend public order (test builds only).
pub(crate) fn legend_order_disabled_v1() -> bool {
    fix_disabled!(NO_LEGEND_ORDER)
}

/// Whether the decision is one A4 admits for S: a stack row targets a stack
/// entry (S observation), or the menu offers one (S action).
pub(crate) fn s_decision_v1(
    observation: &ObservationV6,
    candidates: Option<&[crate::rl::CorePolicyActionCandidateV1]>,
) -> bool {
    observation.projection.surface.stack.iter().any(|item| {
        item.targets
            .iter()
            .any(|target| matches!(target, TargetRefV1::StackItem { .. }))
    }) || candidates.is_some_and(|candidates| {
        candidates.iter().any(|candidate| {
            matches!(
                &candidate.semantic,
                crate::rl::ActionSemanticV1::ChooseTarget {
                    target: TargetRefV1::StackItem { .. },
                    ..
                }
            )
        })
    })
}

fn relative_v1(
    seat: crate::rl::PlayerSeatV1,
    actor: crate::rl::PlayerSeatV1,
) -> crate::flat_policy_v2::FlatRelativePlayerV2 {
    if seat == actor {
        crate::flat_policy_v2::FlatRelativePlayerV2::SelfPlayer
    } else {
        crate::flat_policy_v2::FlatRelativePlayerV2::Opponent
    }
}

/// The rule H row of an occurrence: the form V8 gives an unlinked source
/// (group PendingContext, source kind Pending, V8's ordinal for the record,
/// the captured card, owner, controller and zone, no details).
fn detached_row_v1(
    source: &CardStableRefV1,
    actor: crate::rl::PlayerSeatV1,
    ordinal: u32,
) -> FlatObjectCoreV2 {
    FlatObjectCoreV2 {
        card_token: u32::from(source.card_db_id) + 1,
        group: FlatObjectGroupV2::PendingContext,
        source_kind: FlatObjectSourceKindV2::Pending,
        visible_ordinal: ordinal,
        owner: relative_v1(source.owner, actor),
        controller: relative_v1(source.controller, actor),
        zone: Some(super::additions_v1::flat_zone_v1(source.zone)),
        ..FlatObjectCoreV2::default()
    }
}

/// The rule H rewrite and the canonical reorder (B20), run once after the
/// relaxed V4 encode on a decision A4 admits for S.
///
/// For each hidden Stack or PendingEffect record, the node is V8's fresh row
/// for that record when it has one, otherwise a new row of the rule H form.
/// The occurrence's slots then move to it, each found by its table position:
/// (1) the record's `model_object_index`; (2) both endpoints of the entry's
/// self relation; (3) the source endpoint of every target relation of the
/// entry; (4) the source endpoint of its PaidCost relations; (5) for the
/// PendingEffect record, the target endpoint of the pending-effect source
/// context relation; (6) the generic Ward records' targeting and Ward
/// sources; (7) every scorer reference to the record's HistoricalPublicSource
/// action object, found through the V4 action slice (`slice_objects`, one
/// per scorer reference, in order).
///
/// The appended rows are then rebuilt in key order: search rows (0, n), then
/// each historical record's appended node (1, c, j). V9's own S rows follow
/// at key (2, t, s).
pub(crate) fn rewrite_v1(
    observation: &ObservationV6,
    v4: &mut FlatDecisionV4,
    buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    slice_objects: &mut dyn FnMut() -> Result<
        Vec<crate::rl_session::FlatActionObjectV2>,
        FlatDecisionErrorV2,
    >,
) -> Result<(), FlatDecisionErrorV2> {
    let surface = &observation.projection.surface;
    let actor = observation.acting_player;
    let original = v4.extensions.appended_object_indices.clone();
    let mut created: Vec<u32> = Vec::new();
    let mut references: Option<Vec<crate::rl_session::FlatActionObjectV2>> = None;
    let rewrite = !fix_disabled!(NO_REWRITE);
    for index in 0..v4.extensions.historical_public_sources.len() {
        let record = &v4.extensions.historical_public_sources[index];
        let (source, ordinal, entry) = match record.context {
            HistoricalSourceContextV7::Stack { stack_index } => {
                let item = surface
                    .stack
                    .get(
                        usize::try_from(stack_index)
                            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                    )
                    .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                (&item.source, stack_index, Some(stack_index))
            }
            HistoricalSourceContextV7::PendingEffect => {
                let source = surface
                    .engine_context
                    .pending_effect
                    .as_ref()
                    .and_then(|pending| pending.source.as_ref())
                    .ok_or(FlatDecisionErrorV2::ObservationContract)?;
                let ordinal = u32::try_from(surface.stack.len())
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
                (source, ordinal, None)
            }
            // Already one fresh row per position, never hidden from the
            // actor (C6 row R8).
            HistoricalSourceContextV7::PendingTrigger { .. } => continue,
        };
        if !rewrite || !hidden_from_actor_v1(source, actor) {
            continue;
        }
        let old = record.model_object_index;
        let fresh = original.contains(&old)
            && buffers
                .objects
                .get(usize::try_from(old).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?)
                .is_some_and(|row| row.group == FlatObjectGroupV2::PendingContext)
            && !v4.extensions.historical_public_sources[..index]
                .iter()
                .any(|prior| prior.model_object_index == old);
        if fresh {
            continue;
        }
        let node = u32::try_from(buffers.objects.len())
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        buffers
            .objects
            .push(detached_row_v1(source, actor, ordinal));
        created.push(node);
        // Slot 1.
        v4.extensions.historical_public_sources[index].model_object_index = node;
        match entry {
            Some(stack_index) => {
                for relation in buffers.relations.iter_mut() {
                    if relation.primary_order != stack_index {
                        continue;
                    }
                    match relation.role {
                        // Slot 2: the self relation.
                        FlatRelationRoleV2::StackTarget if relation.secondary_order == 0 => {
                            relation.source_object = Some(node);
                            relation.target_object = Some(node);
                        }
                        // Slots 3 and 4: target and paid-cost relations.
                        FlatRelationRoleV2::StackTarget | FlatRelationRoleV2::PaidCost => {
                            relation.source_object = Some(node);
                        }
                        _ => {}
                    }
                }
                // Slot 6.
                if let Some(ward) = v4.extensions.pending_ward_payment.as_mut() {
                    if ward.targeting_stack_index == stack_index {
                        ward.targeting_source_object = node;
                    }
                }
                for queued in &mut v4.extensions.queued_ward_payments {
                    if queued.payment.targeting_stack_index == stack_index {
                        queued.payment.targeting_source_object = node;
                    }
                    if queued.stack_index == stack_index {
                        queued.payment.ward_source_object = node;
                    }
                }
            }
            None => {
                // Slot 5.
                for relation in buffers.relations.iter_mut() {
                    if relation.role == FlatRelationRoleV2::PendingContext
                        && matches!(
                            relation.payload,
                            FlatRelationPayloadV2::Context(data)
                                if data.subrole == FlatContextSubroleV2::PendingEffectSource
                        )
                    {
                        relation.target_object = Some(node);
                    }
                }
                // Slot 6: a resolving hidden Ward trigger.
                if let Some(ward) = v4.extensions.pending_ward_payment.as_mut() {
                    ward.ward_source_object = node;
                }
            }
        }
        // Slot 7.
        if references.is_none() {
            references = Some(slice_objects()?);
        }
        let objects = references
            .as_ref()
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
        if objects.len() != buffers.action_refs.len() {
            return Err(FlatDecisionErrorV2::InconsistentReference);
        }
        let ordinal = u16::try_from(index).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        for (reference, object) in buffers.action_refs.iter_mut().zip(objects) {
            if object.group == crate::rl_session::FlatActionObjectGroupV1::HistoricalPublicSource
                && object.actor_visible_ordinal == ordinal
            {
                reference.model_object_index = node;
            }
        }
    }
    if fix_disabled!(NO_REORDER) {
        // v6's placement: V8's list, then the new nodes.
        v4.extensions.appended_object_indices.extend(created);
        return Ok(());
    }
    let mut rebuilt: Vec<u32> = Vec::with_capacity(original.len() + created.len());
    if let Some(search) = &v4.extensions.decision_local_library {
        for &row in &search.object_indices {
            if original.contains(&row) && !rebuilt.contains(&row) {
                rebuilt.push(row);
            }
        }
    }
    for record in &v4.extensions.historical_public_sources {
        let row = record.model_object_index;
        if (original.contains(&row) || created.contains(&row)) && !rebuilt.contains(&row) {
            rebuilt.push(row);
        }
    }
    if original.iter().any(|row| !rebuilt.contains(row)) {
        return Err(FlatDecisionErrorV2::InconsistentReference);
    }
    v4.extensions.appended_object_indices = rebuilt;
    Ok(())
}

/// Test-only switches that disable one fix each, so the B21 property test
/// can prove it detects every known gap. Always off outside tests.
#[cfg(test)]
pub(crate) mod switches {
    use std::cell::Cell;
    thread_local! {
        pub(crate) static NO_REWRITE: Cell<bool> = const { Cell::new(false) };
        pub(crate) static NO_REORDER: Cell<bool> = const { Cell::new(false) };
        pub(crate) static NO_SEARCH_TIE: Cell<bool> = const { Cell::new(false) };
        pub(crate) static NO_LEGEND_ORDER: Cell<bool> = const { Cell::new(false) };
    }
}
