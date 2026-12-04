//! FlatV9 action-coverage additions (design `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md`):
//! the edges V9 appends after every V8 edge, computed from the decision's V4
//! tables after the relaxed V4 encode.
//!
//! Every edge uses the existing 41-wide edge row (`native_flat_tensorizer_v2`
//! `edge_row_v2`), so no width changes. The edges appear only at decisions
//! the base contract refused (design A4), in a fixed order: stack-item target
//! edges (S), then life-payment Ward edges (W, pending then queued), then
//! legend-member edges (L).
//!
//! Nodes are named by raw rows of the V4 object table, as the V5 successor
//! names them (B8, B19): a public card by its actor-relative group and
//! position, a spell on the stack by its stack position, and a nonspell stack
//! entry's or pending effect's source by its V4 historical record.

use super::seat_index_v1;
use crate::flat_policy_v2::{
    FlatDecisionErrorV2, FlatObjectCoreV2, FlatObjectGroupV2, FlatObjectSourceKindV2,
    FlatRelationRoleV2,
};
use crate::flat_policy_v4::{FlatDecisionV4, HistoricalSourceContextV7};
use crate::policy_observation_v6::ObservationV6;
use crate::policy_observation_v8::{QueuedWardLifePaymentV8, WardLifePaymentV8};
use crate::rl::{
    BooleanChoicePurposeV4, CardStableRefV1, PendingEffectChoiceSemanticV4, PlayerSeatV1,
    StackItemKindV2, TargetRefV1,
};
use crate::state::GameState;
use serde::{Deserialize, Serialize};

/// Subrole of a pending life-payment Ward edge (the V5 successor's).
pub(crate) const SUBROLE_WARD_LIFE_PENDING_V1: u32 = 38;
/// Subrole of a queued life-payment Ward edge (the V5 successor's).
pub(crate) const SUBROLE_WARD_LIFE_QUEUED_V1: u32 = 39;

/// One FlatV9 edge between two raw rows of the decision's V4 object table.
/// The V9 tensorizer maps both rows to nodes and appends the edge after every
/// V8 edge, in list order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct FlatV9EdgeV1 {
    pub(crate) source_object: u32,
    pub(crate) target_object: u32,
    pub(crate) role: FlatRelationRoleV2,
    pub(crate) primary: u32,
    pub(crate) secondary: u32,
    pub(crate) associated: u32,
    pub(crate) extra: Vec<f32>,
}

/// The life-payment Ward records of a decision (design v8 B8), present in
/// the FlatV9 extension only when a life Ward trigger is on the stack or
/// resolving: the payer's pending payment and every queued Ward trigger, as
/// the V8 observation reports them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FlatV9WardLifePaymentsV1 {
    pub(crate) pending: Option<WardLifePaymentV8>,
    pub(crate) queued: Vec<QueuedWardLifePaymentV8>,
}

/// Whether a life-payment Ward trigger is on the stack or resolving: the
/// exact predicate on which the frozen Cube builders refuse (`rl.rs`
/// `life-payment Ward requires its typed observation successor`).
pub(crate) fn life_ward_present_v1(state: &GameState) -> bool {
    let pending = state
        .engine
        .pending_effect
        .as_ref()
        .map(|pending| &pending.resolving_item);
    state.stack.iter().chain(pending).any(|item| {
        matches!(
            item.inline_effect.as_ref(),
            Some(crate::effect::EffectOp::CounterUnlessPaysLifeWithChoice { .. })
        )
    })
}

/// The decision's life-payment Ward records, or None without a life Ward.
pub(super) fn ward_life_payments_v1(
    state: &GameState,
) -> Result<Option<FlatV9WardLifePaymentsV1>, FlatDecisionErrorV2> {
    if !life_ward_present_v1(state) {
        return Ok(None);
    }
    let (pending, queued) = crate::policy_observation_v8::life_ward_payments_v8(state)
        .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
    Ok(Some(FlatV9WardLifePaymentsV1 { pending, queued }))
}

/// The raw row of the V4 historical record with `context`.
pub(super) fn historical_row_v1(
    v4: &FlatDecisionV4,
    context: HistoricalSourceContextV7,
) -> Result<u32, FlatDecisionErrorV2> {
    v4.extensions
        .historical_public_sources
        .iter()
        .find(|row| row.context == context)
        .map(|row| row.model_object_index)
        .ok_or(FlatDecisionErrorV2::InvalidReference)
}

/// The raw row of stack entry `index`'s source: a spell's own stack row, or
/// a nonspell entry's V4 historical record (`Stack { index }`).
pub(super) fn stack_source_row_v1(
    observation: &ObservationV6,
    v4: &FlatDecisionV4,
    objects: &[FlatObjectCoreV2],
    index: u32,
) -> Result<u32, FlatDecisionErrorV2> {
    let item = observation
        .projection
        .surface
        .stack
        .get(usize::try_from(index).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?)
        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
    if item.stack_item_kind != StackItemKindV2::Spell {
        return historical_row_v1(v4, HistoricalSourceContextV7::Stack { stack_index: index });
    }
    let mut rows = objects.iter().enumerate().filter(|(_, object)| {
        object.group == FlatObjectGroupV2::Stack
            && object.source_kind == FlatObjectSourceKindV2::Stack
            && object.visible_ordinal == index
    });
    let row = rows.next().ok_or(FlatDecisionErrorV2::InvalidReference)?.0;
    if rows.next().is_some() {
        return Err(FlatDecisionErrorV2::InconsistentReference);
    }
    u32::try_from(row).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)
}

/// The actor-relative player features of an edge's extra values
/// (`native_flat_tensorizer_v2` `relative_features_v2`).
pub(super) fn relative_player_v1(player: PlayerSeatV1, actor: PlayerSeatV1) -> [f32; 3] {
    if player == actor {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    }
}

/// The life-payment Ward edges (design v8 B8): the V5 successor's subroles
/// 38 and 39, layout, validation and order, on the V4 rows. Pending only at
/// the payer's own `PayCost` Boolean with no generic pending record and
/// enough life; queued entries are triggered abilities above their
/// targeter, strictly increasing, with no generic overlap.
pub(super) fn ward_life_edges_v1(
    observation: &ObservationV6,
    payments: Option<&FlatV9WardLifePaymentsV1>,
    v4: &FlatDecisionV4,
    objects: &[FlatObjectCoreV2],
) -> Result<Vec<FlatV9EdgeV1>, FlatDecisionErrorV2> {
    let Some(payments) = payments else {
        return Ok(Vec::new());
    };
    let surface = &observation.projection.surface;
    let actor = observation.acting_player;
    let mut edges = Vec::new();
    let mut push = |ward: &WardLifePaymentV8,
                    source: &CardStableRefV1,
                    ward_row: u32,
                    subrole: u32,
                    trigger_index: u32|
     -> Result<(), FlatDecisionErrorV2> {
        let targeting = surface
            .stack
            .get(ward.targeting_stack_index as usize)
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
        if ward.life == 0
            || targeting.controller != ward.payer
            || !targeting.targets.iter().any(|target| {
                matches!(target,
                    TargetRefV1::Object { object } if object.arena_id == source.arena_id
                        && object.zone_change_count == source.zone_change_count)
            })
        {
            return Err(FlatDecisionErrorV2::InconsistentReference);
        }
        let mut extra = relative_player_v1(ward.payer, actor).to_vec();
        extra.push(super::scaled_v1(i64::from(ward.life), 32.0));
        edges.push(FlatV9EdgeV1 {
            source_object: ward_row,
            target_object: stack_source_row_v1(
                observation,
                v4,
                objects,
                ward.targeting_stack_index,
            )?,
            role: FlatRelationRoleV2::PendingContext,
            primary: ward.targeting_stack_index,
            secondary: subrole,
            associated: trigger_index,
            extra,
        });
        Ok(())
    };
    if let Some(ward) = &payments.pending {
        let pending = surface
            .engine_context
            .pending_effect
            .as_ref()
            .ok_or(FlatDecisionErrorV2::ObservationContract)?;
        let source = pending
            .source
            .as_ref()
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
        if v4.extensions.pending_ward_payment.is_some()
            || ward.payer != actor
            || surface.life_totals[seat_index_v1(actor)] < i32::from(ward.life)
            || !matches!(pending.choice.as_ref(), Some(PendingEffectChoiceSemanticV4::Boolean {
                player, purpose: BooleanChoicePurposeV4::PayCost, ..
            }) if *player == actor)
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        let ward_row = historical_row_v1(v4, HistoricalSourceContextV7::PendingEffect)?;
        push(ward, source, ward_row, SUBROLE_WARD_LIFE_PENDING_V1, 0)?;
    }
    for (index, ward) in payments.queued.iter().enumerate() {
        let trigger = surface
            .stack
            .get(ward.stack_index as usize)
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
        if trigger.stack_item_kind != StackItemKindV2::TriggeredAbility
            || ward.payment.targeting_stack_index >= ward.stack_index
            || payments.queued[..index]
                .iter()
                .any(|prior| prior.stack_index >= ward.stack_index)
            || v4
                .extensions
                .queued_ward_payments
                .iter()
                .any(|prior| prior.stack_index == ward.stack_index)
        {
            return Err(FlatDecisionErrorV2::InconsistentReference);
        }
        let ward_row = historical_row_v1(
            v4,
            HistoricalSourceContextV7::Stack {
                stack_index: ward.stack_index,
            },
        )?;
        push(
            &ward.payment,
            &trigger.source,
            ward_row,
            SUBROLE_WARD_LIFE_QUEUED_V1,
            ward.stack_index,
        )?;
    }
    Ok(edges)
}

/// Subrole of a legend-member edge (design v8 B12; unused by every earlier
/// contract, which stop at 40).
pub(crate) const SUBROLE_LEGEND_MEMBER_V1: u32 = 41;

/// The raw row of a battlefield permanent: its public row, by its
/// controller's actor-relative battlefield group and its position there.
pub(super) fn battlefield_row_v1(
    observation: &ObservationV6,
    objects: &[FlatObjectCoreV2],
    object: crate::ids::ObjectId,
    controller: crate::ids::PlayerId,
) -> Result<u32, FlatDecisionErrorV2> {
    let seat = PlayerSeatV1::from(controller);
    let ordinal = observation.projection.surface.battlefield[seat_index_v1(seat)]
        .iter()
        .position(|card| card.stable.arena_id == object.0)
        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
    let group = if seat == observation.acting_player {
        FlatObjectGroupV2::SelfBattlefield
    } else {
        FlatObjectGroupV2::OpponentBattlefield
    };
    let ordinal = u32::try_from(ordinal).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
    let mut rows = objects.iter().enumerate().filter(|(_, row)| {
        row.group == group
            && row.source_kind == FlatObjectSourceKindV2::Card
            && row.visible_ordinal == ordinal
    });
    let row = rows.next().ok_or(FlatDecisionErrorV2::InvalidReference)?.0;
    if rows.next().is_some() {
        return Err(FlatDecisionErrorV2::InconsistentReference);
    }
    u32::try_from(row).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)
}

/// The legend-member edges (design v8 B12): one self edge per member of
/// every pending group, the opponent's included, in (group, public rank)
/// order. Primary is the group index, associated the member's public rank,
/// and the extra values are the controller (self, opponent), whether the
/// member was kept, whether its group is decided and whether it is the group
/// being decided. The projected `pending_legend_rule` must be the engine's
/// public legend state, group for group.
pub(super) fn legend_edges_v1(
    state: &GameState,
    observation: &ObservationV6,
    objects: &[FlatObjectCoreV2],
) -> Result<Vec<FlatV9EdgeV1>, FlatDecisionErrorV2> {
    let Some(projected) = observation
        .projection
        .surface
        .engine_context
        .pending_legend_rule
        .as_ref()
    else {
        return Ok(Vec::new());
    };
    let (groups, current) = super::legend_groups_v1(state)
        .map_err(|()| FlatDecisionErrorV2::ObservationContract)?
        .ok_or(FlatDecisionErrorV2::ObservationContract)?;
    if projected.len() != groups.len()
        || current >= groups.len()
        || !projected.iter().zip(&groups).all(|(projected, group)| {
            projected.controller == PlayerSeatV1::from(group.controller)
                && projected.candidates.len() == group.engine_members.len()
                && projected
                    .candidates
                    .iter()
                    .zip(&group.engine_members)
                    .all(|(card, member)| card.arena_id == member.0)
                && projected.kept.as_ref().map(|card| card.arena_id)
                    == group.kept.map(|kept| kept.0)
        })
    {
        return Err(FlatDecisionErrorV2::InconsistentReference);
    }
    let actor = observation.acting_player;
    let mut edges = Vec::new();
    for (index, group) in groups.iter().enumerate() {
        let mine = PlayerSeatV1::from(group.controller) == actor;
        for (&member, &rank) in group.members.iter().zip(&group.ranks) {
            let row = battlefield_row_v1(observation, objects, member, group.controller)?;
            edges.push(FlatV9EdgeV1 {
                source_object: row,
                target_object: row,
                role: FlatRelationRoleV2::PendingContext,
                primary: u32::try_from(index)
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                secondary: SUBROLE_LEGEND_MEMBER_V1,
                associated: u32::try_from(rank)
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                extra: vec![
                    f32::from(mine),
                    f32::from(!mine),
                    f32::from(group.kept == Some(member)),
                    f32::from(index < current),
                    f32::from(index == current),
                ],
            });
        }
    }
    Ok(edges)
}

/// Whether a captured source is hidden from the actor (design v8 A3 rule 2):
/// in a library, or in a hand the actor does not own.
pub(super) fn hidden_from_actor_v1(source: &CardStableRefV1, actor: PlayerSeatV1) -> bool {
    source.zone == crate::state::Zone::Library
        || (source.zone == crate::state::Zone::Hand && source.owner != actor)
}

fn relative_v1(
    seat: PlayerSeatV1,
    actor: PlayerSeatV1,
) -> crate::flat_policy_v2::FlatRelativePlayerV2 {
    if seat == actor {
        crate::flat_policy_v2::FlatRelativePlayerV2::SelfPlayer
    } else {
        crate::flat_policy_v2::FlatRelativePlayerV2::Opponent
    }
}

pub(super) fn flat_zone_v1(zone: crate::state::Zone) -> crate::flat_policy_v2::FlatZoneV2 {
    use crate::flat_policy_v2::FlatZoneV2 as F;
    use crate::state::Zone as Z;
    match zone {
        Z::Library => F::Library,
        Z::Hand => F::Hand,
        Z::Battlefield => F::Battlefield,
        Z::Graveyard => F::Graveyard,
        Z::Stack => F::Stack,
        Z::Exile => F::Exile,
        Z::Command => F::Command,
    }
}

/// The raw row the actor may link to exactly `captured` (design v8 B20,
/// visible sources): a public card row (battlefield, graveyard or exile) of
/// the exact incarnation, or one of the actor's own hand rows.
fn linkable_row_v1(
    observation: &ObservationV6,
    objects: &[FlatObjectCoreV2],
    captured: &CardStableRefV1,
) -> Result<Option<u32>, FlatDecisionErrorV2> {
    let surface = &observation.projection.surface;
    let actor = observation.acting_player;
    let mut found: Option<(FlatObjectGroupV2, usize)> = None;
    for seat in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
        let index = seat_index_v1(seat);
        let mine = seat == actor;
        if let Some(position) = surface.battlefield[index]
            .iter()
            .position(|card| card.stable == *captured)
        {
            let group = if mine {
                FlatObjectGroupV2::SelfBattlefield
            } else {
                FlatObjectGroupV2::OpponentBattlefield
            };
            found = Some((group, position));
        }
        if let Some(position) = surface.graveyards[index]
            .iter()
            .position(|card| card.stable == *captured)
        {
            let group = if mine {
                FlatObjectGroupV2::SelfGraveyard
            } else {
                FlatObjectGroupV2::OpponentGraveyard
            };
            found = Some((group, position));
        }
    }
    if let Some(position) = surface
        .exile
        .iter()
        .position(|card| card.stable == *captured)
    {
        found = Some((FlatObjectGroupV2::Exile, position));
    }
    if let Some(position) = observation
        .own_hand
        .iter()
        .position(|card| card.stable == *captured)
    {
        found = Some((FlatObjectGroupV2::SelfHand, position));
    }
    let Some((group, position)) = found else {
        return Ok(None);
    };
    let ordinal = u32::try_from(position).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
    let mut rows = objects.iter().enumerate().filter(|(_, row)| {
        row.group == group
            && row.source_kind == FlatObjectSourceKindV2::Card
            && row.visible_ordinal == ordinal
    });
    let row = rows.next().ok_or(FlatDecisionErrorV2::InvalidReference)?.0;
    if rows.next().is_some() {
        return Err(FlatDecisionErrorV2::InconsistentReference);
    }
    u32::try_from(row)
        .map(Some)
        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)
}

/// The stack-item target edges (design v8 B19, B20): one StackTarget edge
/// per StackItem slot of every stack row, in (targeting index, slot) order.
/// Primary is the targeting index, secondary the slot, associated the
/// targeted index plus one while it is live (0 once departed); the extra
/// values are `[1, live, kind one-hot (3), controller self, controller
/// opponent, captured card differs]`.
///
/// The edge's target node carries the captured identity. A live target whose
/// captured source is hidden, or agrees with the entry's public source,
/// binds to the targeted entry's own source node (after the rule H rewrite,
/// the occurrence's detached node). Every other target (departed, or a
/// visible captured card that differs) binds to a row the actor may link
/// with exactly the captured identity, else to one appended detached row,
/// group HistoricalStackTarget, shared by every slot naming its entry. A
/// hidden departed target never links. The appended rows follow every V8
/// row, at key (2, t, s): the first slot naming them, which is also their
/// ordinal in V8's historical stack-target form.
pub(super) fn stack_target_edges_v1(
    observation: &ObservationV6,
    v4: &mut FlatDecisionV4,
    objects: &mut Vec<FlatObjectCoreV2>,
) -> Result<Vec<FlatV9EdgeV1>, FlatDecisionErrorV2> {
    let surface = &observation.projection.surface;
    let actor = observation.acting_player;
    let mut edges = Vec::new();
    // Appended rows by the targeted entry's transport id, which never
    // reaches a tensor.
    let mut appended: Vec<(u64, u32)> = Vec::new();
    for (targeting, item) in surface.stack.iter().enumerate() {
        let targeting =
            u32::try_from(targeting).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        for (slot, target) in item.targets.iter().enumerate() {
            let TargetRefV1::StackItem {
                stack_item_id,
                stack_index,
                source: captured,
                controller,
                kind,
            } = target
            else {
                continue;
            };
            let slot = u32::try_from(slot).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            let kind_code = super::stack_targets_v1::kind_code_v1(*kind)
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            let hidden = hidden_from_actor_v1(captured, actor);
            let public = match stack_index {
                Some(index) => Some(
                    surface
                        .stack
                        .get(
                            usize::try_from(*index)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?,
                ),
                None => None,
            };
            if let Some(entry) = public {
                if entry.stack_item_kind != *kind
                    || entry.controller != *controller
                    || entry.source.arena_id != captured.arena_id
                    || entry.source.zone_change_count != captured.zone_change_count
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
            }
            let differs =
                public.is_some_and(|entry| entry.source.card_db_id != captured.card_db_id);
            let target_row = match (stack_index, hidden || !differs) {
                (Some(index), true) => stack_source_row_v1(observation, v4, objects, *index)?,
                _ => {
                    let linked = if hidden {
                        None
                    } else {
                        linkable_row_v1(observation, objects, captured)?
                    };
                    match linked {
                        Some(row) => row,
                        None => match appended.iter().find(|(id, _)| id == stack_item_id) {
                            Some(&(_, row)) => row,
                            None => {
                                let row = u32::try_from(objects.len())
                                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
                                objects.push(FlatObjectCoreV2 {
                                    card_token: u32::from(captured.card_db_id) + 1,
                                    group: FlatObjectGroupV2::HistoricalStackTarget,
                                    source_kind: FlatObjectSourceKindV2::Target,
                                    visible_ordinal: targeting
                                        .checked_mul(65_536)
                                        .and_then(|value| value.checked_add(slot))
                                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?,
                                    owner: relative_v1(captured.owner, actor),
                                    controller: relative_v1(captured.controller, actor),
                                    zone: Some(flat_zone_v1(captured.zone)),
                                    ..FlatObjectCoreV2::default()
                                });
                                v4.extensions.appended_object_indices.push(row);
                                v4.extensions.cube_v9_stack_target_rows.push(row);
                                appended.push((*stack_item_id, row));
                                row
                            }
                        },
                    }
                }
            };
            let mut extra = vec![
                1.0,
                f32::from(u8::from(stack_index.is_some())),
                0.0,
                0.0,
                0.0,
            ];
            extra[2 + usize::from(kind_code)] = 1.0;
            extra.push(f32::from(u8::from(*controller == actor)));
            extra.push(f32::from(u8::from(*controller != actor)));
            extra.push(f32::from(u8::from(differs)));
            edges.push(FlatV9EdgeV1 {
                source_object: stack_source_row_v1(observation, v4, objects, targeting)?,
                target_object: target_row,
                role: FlatRelationRoleV2::StackTarget,
                primary: targeting,
                secondary: slot,
                associated: stack_index.map_or(Ok(0), |index| {
                    index
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)
                })?,
                extra,
            });
        }
    }
    Ok(edges)
}
