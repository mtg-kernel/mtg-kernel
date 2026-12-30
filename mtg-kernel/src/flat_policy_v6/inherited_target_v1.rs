//! FlatV9 inherited copy targets (C/R addendum v3, design
//! `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md` A2 IR, B43).
//!
//! A pending spell copy's inherited target is the parent spell's frozen
//! target, with its controller captured at cast time. Once a control change
//! (Dack Fayden's emblem) moved the target, the only row for that incarnation
//! names the live controller, so the scorer's exact lookup refuses it. Inside
//! the V9 scope the inherited target takes the live controller only when the
//! raw inherited target and the stack targets agree exactly, the chooser is
//! the incarnation's live controller, and no historical record or other
//! non-target reference carries the old-controller reference; the stack
//! targets keep their cast-time controller. A looker's face-down grant also
//! extends to every other reference of the same incarnation, so a face-down
//! target the new controller looks at shows one card on every reference.

use crate::policy_observation_v6::ObservationV6;
use crate::rl::{
    CardStableRefV1, FaceDownCardKnowledgeV1, SpellCopyStageV2, StackItemKindV2, TargetRefV1,
};

/// Applies B43 to the unsanitized `observation`: the inherited target's live
/// controller, then the extended face-down grants. Reads only the
/// observation.
pub(crate) fn rewrite_inherited_target_v1(observation: &mut ObservationV6) {
    if let Some(controller) = live_controller_v1(observation) {
        if let Some(pending) = observation
            .projection
            .surface
            .engine_context
            .pending_spell_copy
            .as_mut()
        {
            if let TargetRefV1::Object { object } = &mut pending.inherited_target {
                object.controller = controller;
            }
        }
    }
    extend_face_down_grants_v1(observation);
}

/// The live controller the inherited target takes, when B43's three
/// conditions hold and the controller differs.
fn live_controller_v1(observation: &ObservationV6) -> Option<crate::rl::PlayerSeatV1> {
    let surface = &observation.projection.surface;
    let pending = surface.engine_context.pending_spell_copy.as_ref()?;
    let TargetRefV1::Object { object: inherited } = &pending.inherited_target else {
        return None;
    };
    // The raw inherited target equals the parent's stack target and, past
    // the payment stage, the copy's.
    let spell_targets = |source: &CardStableRefV1| {
        surface
            .stack
            .iter()
            .find(|item| {
                item.stack_item_kind == StackItemKindV2::Spell
                    && item.source.arena_id == source.arena_id
                    && item.source.zone_change_count == source.zone_change_count
            })
            .map(|item| item.targets.as_slice())
    };
    let parent = pending.parent.as_ref()?;
    if spell_targets(parent)? != std::slice::from_ref(&pending.inherited_target) {
        return None;
    }
    let mut target_references = 2;
    if pending.stage != SpellCopyStageV2::Payment {
        let copy = pending.copy.as_ref()?;
        if spell_targets(copy)? != std::slice::from_ref(&pending.inherited_target) {
            return None;
        }
        target_references += 1;
    }
    // The chooser is the incarnation's live controller.
    let live = surface
        .battlefield
        .iter()
        .flatten()
        .map(|card| &card.stable)
        .find(|stable| {
            stable.arena_id == inherited.arena_id
                && stable.zone_change_count == inherited.zone_change_count
        })?;
    if live.controller == inherited.controller || pending.player != live.controller {
        return None;
    }
    // Nothing but the targets carries the old-controller reference.
    let value = serde_json::to_value(observation).ok()?;
    (exact_references_v1(&value, inherited) == target_references).then_some(live.controller)
}

/// Extends each face-down grant to every other reference of its
/// incarnation in the observation (same arena id and zone change count).
/// Returns whether it added a grant, which is B43's observation admission
/// even when no spell-copy choice is pending.
pub(super) fn extend_face_down_grants_v1(observation: &mut ObservationV6) -> bool {
    if observation.known_face_down_cards.is_empty() {
        return false;
    }
    let Ok(value) = serde_json::to_value(&*observation) else {
        return false;
    };
    let mut references = Vec::new();
    collect_references_v1(&value, &mut references);
    let mut extended = Vec::new();
    for grant in &observation.known_face_down_cards {
        for reference in &references {
            if reference.arena_id == grant.object.arena_id
                && reference.zone_change_count == grant.object.zone_change_count
                && *reference != grant.object
                && !observation
                    .known_face_down_cards
                    .iter()
                    .chain(extended.iter())
                    .any(|known: &FaceDownCardKnowledgeV1| known.object == *reference)
            {
                extended.push(FaceDownCardKnowledgeV1 {
                    object: reference.clone(),
                    card_db_id: grant.card_db_id,
                    card_name: grant.card_name.clone(),
                });
            }
        }
    }
    let changed = !extended.is_empty();
    observation.known_face_down_cards.extend(extended);
    changed
}

/// How many stable references in `value` equal `reference` exactly.
fn exact_references_v1(value: &serde_json::Value, reference: &CardStableRefV1) -> usize {
    let mut found = Vec::new();
    collect_references_v1(value, &mut found);
    found.iter().filter(|found| *found == reference).count()
}

/// Every stable reference in `value`, in document order.
fn collect_references_v1(value: &serde_json::Value, out: &mut Vec<CardStableRefV1>) {
    match value {
        serde_json::Value::Object(map) => {
            let keys = [
                "arena_id",
                "card_db_id",
                "owner",
                "controller",
                "zone",
                "zone_change_count",
            ];
            if keys.iter().all(|key| map.contains_key(*key)) {
                if let Ok(reference) =
                    serde_json::from_value::<CardStableRefV1>(serde_json::Value::Object(
                        keys.iter()
                            .map(|key| ((*key).to_owned(), map[*key].clone()))
                            .collect(),
                    ))
                {
                    out.push(reference);
                }
            }
            for child in map.values() {
                collect_references_v1(child, out);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                collect_references_v1(child, out);
            }
        }
        _ => {}
    }
}
