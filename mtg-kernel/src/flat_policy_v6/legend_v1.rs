//! FlatV9 legend keep-one (design `FLAT-V9-ACTION-COVERAGE-DESIGN-v8.md`
//! B10-B12): the pending legend checkpoint's groups, each with its members in
//! public order.
//!
//! The engine collects a group's members by iterating objects, so in arena-id
//! order (`legend_rule_v1.rs` `groups`). No FlatV9 ordering may follow an
//! identifier (A3 rule 7), so every V9 row, reference and edge uses each
//! member's rank in its controller's battlefield list instead, which the
//! observation shows.

use crate::ids::{ObjectId, PlayerId};
use crate::state::GameState;

/// One group of the pending legend checkpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LegendGroupV9 {
    pub(crate) controller: PlayerId,
    /// The engine's member order: the issued menu's order.
    pub(crate) engine_members: Vec<ObjectId>,
    /// The same members in public order.
    pub(crate) members: Vec<ObjectId>,
    /// Each member's public rank, in `members` order: its position in its
    /// controller's battlefield list (design v8 B10).
    pub(crate) ranks: Vec<usize>,
    /// The kept member of an already decided group.
    pub(crate) kept: Option<ObjectId>,
}

/// The pending legend checkpoint's groups and the index of the group the
/// next choice decides; None without a pending checkpoint. Errs when a member
/// is not in its controller's battlefield list or the kept members are not a
/// prefix.
pub(crate) fn legend_groups_v1(
    state: &GameState,
) -> Result<Option<(Vec<LegendGroupV9>, usize)>, ()> {
    let Some(pending) = state.pending_legend_rule_v1.as_ref() else {
        return Ok(None);
    };
    let mut groups = Vec::new();
    for (controller, engine_members, kept) in pending.public_groups() {
        let list = &state.players[controller.index()].battlefield;
        let mut ranked = engine_members
            .iter()
            .map(|&member| {
                list.iter()
                    .position(|&id| id == member)
                    .map(|position| (position, member))
                    .ok_or(())
            })
            .collect::<Result<Vec<_>, ()>>()?;
        ranked.sort_unstable();
        groups.push(LegendGroupV9 {
            controller,
            engine_members,
            members: ranked.iter().map(|&(_, member)| member).collect(),
            ranks: ranked.iter().map(|&(rank, _)| rank).collect(),
            kept,
        });
    }
    let current = groups
        .iter()
        .take_while(|group| group.kept.is_some())
        .count();
    if groups[current..].iter().any(|group| group.kept.is_some()) {
        return Err(());
    }
    Ok(Some((groups, current)))
}

/// The group being decided, with its index, for a decision of the pending
/// legend checkpoint.
pub(crate) fn current_legend_group_v1(state: &GameState) -> Result<(usize, LegendGroupV9), ()> {
    let (groups, current) = legend_groups_v1(state)?.ok_or(())?;
    let group = groups.get(current).cloned().ok_or(())?;
    Ok((current, group))
}

/// `(group index, public rank, group size)` of `keep` in the group being
/// decided (design v8 B11: `number`, `option_index`, `option_count`). The
/// public rank is the member's position in its controller's battlefield
/// list (B10), not its place among the group's members.
pub(crate) fn legend_keep_position_v1(
    state: &GameState,
    keep: ObjectId,
) -> Result<(usize, usize, usize), ()> {
    let (index, group) = current_legend_group_v1(state)?;
    let member = group
        .members
        .iter()
        .position(|&member| member == keep)
        .ok_or(())?;
    Ok((index, group.ranks[member], group.members.len()))
}

/// Reorders a legend menu's rows into its members' public order (B10). Errs
/// when a row is not a keep of the group being decided.
pub(crate) fn legend_public_order_v1(
    state: &GameState,
    candidates: &mut [crate::rl::CorePolicyActionCandidateV1],
) -> Result<(), ()> {
    let (_, group) = current_legend_group_v1(state)?;
    let mut ranked = candidates
        .iter()
        .map(|candidate| match &candidate.semantic {
            crate::rl::ActionSemanticV1::ChooseLegendPermanent { keep, .. } => group
                .members
                .iter()
                .position(|member| member.0 == keep.arena_id)
                .ok_or(()),
            _ => Err(()),
        })
        .collect::<Result<Vec<_>, ()>>()?
        .into_iter()
        .zip(candidates.iter().cloned())
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(rank, _)| *rank);
    for (slot, (_, candidate)) in candidates.iter_mut().zip(ranked) {
        *slot = candidate;
    }
    Ok(())
}
