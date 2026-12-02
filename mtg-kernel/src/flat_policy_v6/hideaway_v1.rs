//! FlatV9 departed hideaway links (C/R addendum v3, design
//! `FLAT-V9-ACTION-COVERAGE-ADDENDUM-CR-v3.md` A2 R1, B40).
//!
//! Hideaway exiles the chosen card face down and records its source on the
//! card (`effect/standard_exile.rs`). Once the source has left the
//! battlefield, the observation's `ExiledBy` relation names a departed
//! incarnation that no row represents, so every encode refuses it. Inside
//! the V9 scope such a relation is dropped when the card's own record names
//! exactly that incarnation, the incarnation is not live, and nothing else in
//! the observation or the engine's linked-exile records names it. The V9
//! extension exports exactly the dropped pairs, so the Python reference drops
//! only a relation equal to one of them.

use crate::ids::ObjectId;
use crate::policy_observation_v6::ObservationV6;
use crate::rl::{CardStableRefV1, ObjectRelationPublicV4};
use crate::state::{GameState, Zone};
use serde::{Deserialize, Serialize};

/// The hideaway producers whose source a link may name (A2 R1). Only
/// Shelldock Isle is in the Cube pool.
const HIDEAWAY_SOURCES_V1: [&str; 2] = ["Shelldock Isle", "Collector's Cage"];

/// One validated departed hideaway link: the relation's two endpoints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DepartedHideawayLinkV1 {
    pub(crate) object: CardStableRefV1,
    pub(crate) exiled_by: CardStableRefV1,
}

/// The `ExiledBy` relations of the unsanitized `observation` that B40 drops,
/// in relation order.
pub(crate) fn departed_hideaway_links_v1(
    state: &GameState,
    observation: &ObservationV6,
) -> Vec<DepartedHideawayLinkV1> {
    let relations = &observation.projection.surface.object_relations;
    let candidates: Vec<_> = relations
        .iter()
        .filter_map(|relation| match relation {
            ObjectRelationPublicV4::ExiledBy { object, exiled_by }
                if validated_departed_link_v1(state, object, exiled_by) =>
            {
                Some(DepartedHideawayLinkV1 {
                    object: object.clone(),
                    exiled_by: exiled_by.clone(),
                })
            }
            _ => None,
        })
        .collect();
    if candidates.is_empty() {
        return candidates;
    }
    // Unresolved: no reference other than the relation's own endpoint names
    // the incarnation anywhere in the observation.
    let Ok(value) = serde_json::to_value(observation) else {
        return Vec::new();
    };
    candidates
        .into_iter()
        .filter(|link| {
            incarnation_references_v1(
                &value,
                link.exiled_by.arena_id,
                link.exiled_by.zone_change_count,
            ) == 1
        })
        .collect()
}

/// Removes every relation equal to one of `links` from `observation`.
pub(crate) fn drop_departed_hideaway_links_v1(
    observation: &mut ObservationV6,
    links: &[DepartedHideawayLinkV1],
) {
    if links.is_empty() {
        return;
    }
    observation
        .projection
        .surface
        .object_relations
        .retain(|relation| match relation {
            ObjectRelationPublicV4::ExiledBy { object, exiled_by } => !links
                .iter()
                .any(|link| link.object == *object && link.exiled_by == *exiled_by),
            ObjectRelationPublicV4::AttachedTo { .. } => true,
        });
}

/// The relation's shape, the card's own record and the departure (A2 R1).
fn validated_departed_link_v1(
    state: &GameState,
    object: &CardStableRefV1,
    exiled_by: &CardStableRefV1,
) -> bool {
    let Some(sentinel) = crate::card_def::card_id_by_name("Face-down card") else {
        return false;
    };
    if object.zone != Zone::Exile
        || object.card_db_id != sentinel
        || exiled_by.zone != Zone::Battlefield
        || !crate::card_def::CARD_DEFS
            .get(usize::from(exiled_by.card_db_id))
            .is_some_and(|definition| HIDEAWAY_SOURCES_V1.contains(&definition.name))
    {
        return false;
    }
    let Some(card) = state.objects.try_get(ObjectId(object.arena_id)) else {
        return false;
    };
    let Some(face) = card.v4.face_down_v1 else {
        return false;
    };
    let (Some(link), Some(contract)) = (face.hidden_by, face.hidden_by_source) else {
        return false;
    };
    let names_exactly = card.zone == Zone::Exile
        && card.zone_change_count == object.zone_change_count
        && !face.disguised
        && link.object.0 == exiled_by.arena_id
        && link.zone_change_count == exiled_by.zone_change_count
        && contract.source == link.object
        && contract.zone_change_count == link.zone_change_count
        && contract.zone == Zone::Battlefield
        && contract.card_def == exiled_by.card_db_id
        && crate::rl::PlayerSeatV1::from(contract.owner) == exiled_by.owner
        && crate::rl::PlayerSeatV1::from(contract.controller) == exiled_by.controller;
    if !names_exactly {
        return false;
    }
    let departed = state
        .objects
        .try_get(link.object)
        .is_none_or(|source| source.zone_change_count != link.zone_change_count);
    let linked_exile = state.engine.linked_exile_records.iter().any(|record| {
        record.source.source == link.object
            && record.source.zone_change_count == link.zone_change_count
    });
    departed && !linked_exile
}

/// How many stable references in `value` name the incarnation
/// (`arena_id`, `zone_change_count`).
fn incarnation_references_v1(value: &serde_json::Value, arena_id: u32, zcc: u32) -> usize {
    match value {
        serde_json::Value::Object(map) => {
            let own = map.contains_key("card_db_id")
                && map.get("arena_id").and_then(serde_json::Value::as_u64)
                    == Some(u64::from(arena_id))
                && map
                    .get("zone_change_count")
                    .and_then(serde_json::Value::as_u64)
                    == Some(u64::from(zcc));
            usize::from(own)
                + map
                    .values()
                    .map(|child| incarnation_references_v1(child, arena_id, zcc))
                    .sum::<usize>()
        }
        serde_json::Value::Array(items) => items
            .iter()
            .map(|child| incarnation_references_v1(child, arena_id, zcc))
            .sum(),
        _ => 0,
    }
}
