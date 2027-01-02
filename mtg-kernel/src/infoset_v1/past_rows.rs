//! Saved rows that name a card by something that has already happened.
//!
//! The export works on its own copy of the serialized game, so nothing here
//! changes the game. Version 1 has no rule for discards and for rows without
//! names, and refuses them. In all versions a row goes when the viewer has lost
//! its card.

use super::export::{contract_incarnations, waiting_rows_v1};
use super::projection::ProjectionV1;
use super::rewrite::parse_tag;
use super::{ExportErrorV1, RefusalCodeV1};
use crate::ids::ObjectId;
use crate::state::GameState;
use serde_json::{json, Value};

/// `(player, place in the event history, card)` for each card that an effect
/// or a cost moved out of a hand this turn.
const DISCARDS_V1: &str = "/eternal_v1/s1b/resolution_effect_discards";

/// The card in the zone change at place `at` of the event history.
fn moved_card<'a>(tagged: &'a Value, at: &Value) -> Option<&'a Value> {
    let at = usize::try_from(at.as_u64()?).ok()?;
    Some(&tagged["engine"]["event_history"][at]["ZoneChange"]["object"])
}

/// Takes out the rows of discarded cards, so that the walk doesn't read them
/// as live links to cards that may be hidden again. Each one only repeats a
/// zone change of the history. Rows that don't stay where they are, and the
/// walk refuses them.
pub(super) fn take_discards(tagged: &mut Value) -> Option<Value> {
    let rows = tagged.pointer(DISCARDS_V1)?.as_array()?;
    let repeats = |row: &Value| {
        row.as_array().is_some_and(|row| row.len() == 3)
            && parse_tag(&row[2]).is_some()
            && moved_card(tagged, &row[1]) == Some(&row[2])
    };
    if !rows.iter().all(repeats) {
        return None;
    }
    tagged.pointer_mut(DISCARDS_V1).map(Value::take)
}

/// Puts the rows back once the history is rewritten. Each names what its zone
/// change names by now: the card, or the stand-in for a card that the viewer
/// can't follow from there. So the rows show nothing that the history doesn't.
pub(super) fn restore_discards(
    tagged: &mut Value,
    rows: Option<Value>,
) -> Result<(), ExportErrorV1> {
    let Some(mut rows) = rows else {
        return Ok(());
    };
    for row in rows.as_array_mut().into_iter().flatten() {
        let card = moved_card(tagged, &row[1]).filter(|card| card.is_u64());
        let Some(card) = card.cloned() else {
            let detail = "a discard row lost its zone change";
            return Err(ExportErrorV1::refuse(RefusalCodeV1::R2, detail));
        };
        row[2] = card;
    }
    if let Some(field) = tagged.pointer_mut(DISCARDS_V1) {
        *field = rows;
    }
    Ok(())
}

/// Lists of rows `[card, zone change count, ...]`. The walk needs names to know
/// what the numbers are.
const UNNAMED_V1: [&str; 12] = [
    "/standard_v1/class_levels",
    "/standard_v1/crewed_creatures",
    "/standard_v1/hasty_copies",
    "/standard_v1/end_step_sacrifices",
    "/standard_v1/last_charge",
    "/standard_v1/phyrexians",
    "/standard_v1/everflames",
    "/standard_v1/solved_cases",
    "/standard_v1/graveyard_casts",
    "/standard_v1/net_locks",
    "/eternal_v1/c6b/graveyard_entries",
    "/eternal_v1/c6b/six_casts",
];

/// Chandra's +1 saves a list of pairs (exiled cards, already cast one).
/// Only the cards inside each group need names.
const EXILE_GROUPS_V1: &str = "/standard_v1/exile_cast_groups";

fn exile_groups(tagged: &mut Value) -> impl Iterator<Item = &mut Vec<Value>> {
    tagged
        .pointer_mut(EXILE_GROUPS_V1)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get_mut(0)?.as_array_mut())
}

/// Rows `[[Vehicle, zone change count], creatures]`.
const CREW_V1: &str = "/standard_v1/crew_members";

/// The Eternal fields that hold rows `[Urza's Saga, chapter, timestamp]`.
const VINTAGE_V1: &str = "/eternal_v1/vintage";
/// The saved name of that list. The walk takes every number below a name with
/// "timestamp" for one.
const SAGA_GRANTS_V1: &str = "saga_grant_timestamps";
/// Its name while its rows have names.
const NAMED_SAGA_GRANTS_V1: &str = "saga_grants";

/// Whether `row` is `[card, zone change count, ...]`.
fn is_unnamed(row: &Value) -> bool {
    row.as_array()
        .is_some_and(|row| row.len() >= 2 && parse_tag(&row[0]).is_some() && row[1].is_u64())
}

/// Names the entries of such a row.
fn name(row: &mut Value) {
    if let Value::Array(mut entries) = row.take() {
        let rest = entries.split_off(2);
        *row = json!({"object": entries[0], "zone_change_count": entries[1], "rest": rest});
    }
}

/// Undoes [`name`].
fn unname(row: &mut Value) {
    if row.get("rest").is_none() {
        return;
    }
    let mut entries = vec![row["object"].take(), row["zone_change_count"].take()];
    if let Value::Array(rest) = row["rest"].take() {
        entries.extend(rest);
    }
    *row = Value::Array(entries);
}

/// Names the entries of the rows that the walk can't read otherwise. A list
/// with any other shape stays as it is, and the walk refuses it.
pub(super) fn name_rows(tagged: &mut Value) {
    for path in UNNAMED_V1 {
        let rows = tagged.pointer_mut(path).and_then(Value::as_array_mut);
        if let Some(rows) = rows.filter(|rows| rows.iter().all(is_unnamed)) {
            rows.iter_mut().for_each(name);
        }
    }
    for cards in exile_groups(tagged) {
        if cards.iter().all(is_unnamed) {
            cards.iter_mut().for_each(name);
        }
    }
    let vintage = tagged.pointer_mut(VINTAGE_V1);
    if let Some(vintage) = vintage.and_then(Value::as_object_mut) {
        let grants = vintage.get(SAGA_GRANTS_V1).and_then(Value::as_array);
        let grants = grants.into_iter().flatten().map(|row| {
            let [host, chapter, timestamp] = row.as_array()?.as_slice() else {
                return None;
            };
            Some(json!({"host": host, "chapter": chapter, "timestamp": timestamp}))
        });
        if let Some(grants @ [_, ..]) = grants.collect::<Option<Vec<_>>>().as_deref() {
            vintage.insert(NAMED_SAGA_GRANTS_V1.into(), json!(grants));
            vintage.remove(SAGA_GRANTS_V1);
        }
    }
    let crews = tagged.pointer_mut(CREW_V1).and_then(Value::as_array_mut);
    let is_crew = |row: &Value| {
        let row = row.as_array().filter(|row| row.len() == 2);
        row.is_some_and(|row| is_unnamed(&row[0]) && row[1].is_array())
    };
    if let Some(crews) = crews.filter(|crews| crews.iter().all(is_crew)) {
        for row in crews {
            let creatures = row[1].take();
            let mut vehicle = row[0].take();
            if let Some(vehicle) = vehicle.as_array_mut() {
                vehicle.push(creatures);
            }
            name(&mut vehicle);
            *row = vehicle;
        }
    }
}

/// Gives the rows their saved shape again, after the last walk.
pub(super) fn unname_rows(tagged: &mut Value) {
    for cards in exile_groups(tagged) {
        cards.iter_mut().for_each(unname);
    }
    let vintage = tagged.pointer_mut(VINTAGE_V1);
    if let Some(vintage) = vintage.and_then(Value::as_object_mut) {
        if let Some(Value::Array(mut grants)) = vintage.remove(NAMED_SAGA_GRANTS_V1) {
            for row in &mut grants {
                *row = json!([row["host"], row["chapter"], row["timestamp"]]);
            }
            vintage.insert(SAGA_GRANTS_V1.into(), Value::Array(grants));
        }
    }
    for path in UNNAMED_V1.into_iter().chain([CREW_V1]) {
        let rows = tagged.pointer_mut(path).and_then(Value::as_array_mut);
        rows.into_iter().flatten().for_each(unname);
    }
    let crews = tagged.pointer_mut(CREW_V1).and_then(Value::as_array_mut);
    for row in crews.into_iter().flatten() {
        if let Some([vehicle, count, creatures]) = row.as_array().map(Vec::as_slice) {
            *row = json!([[vehicle, count], creatures]);
        }
    }
}

/// Lists in which each row is about one card, or about a card and the source
/// of an effect on it, as they were at one time. The engine can still read
/// the row for a current object or a waiting ability, including the cast
/// of the permanent whose ability waits even after it has left play. When
/// the same card is played again, most lists replace its old row. A row that
/// stayed would tell that it was the other one of two equal cards.
const PAST_ROWS_V1: [&str; 20] = [
    "/standard_v1/reflection_delayed_bindings",
    "/standard_v1/crew_members",
    "/eternal_v1/delve_instants_and_sorceries",
    "/eternal_v1/c2a/passage_types",
    "/eternal_v1/e3/cavern_types",
    "/eternal_v1/e3/imprints",
    "/eternal_v1/e5a/emissary_types",
    "/eternal_v1/e5b/escaped_casts",
    "/eternal_v1/e5b/hamlet_names",
    "/eternal_v1/e5b/hand_casts",
    "/eternal_v1/e7b/revoker_names",
    "/eternal_v1/lurrus/needle_names",
    "/eternal_v1/p3b/plague_types",
    "/eternal_v1/pf2c/prototyped_permanents",
    "/eternal_v1/s1a/flute_names",
    "/eternal_v1/s1g/alpine_names",
    "/eternal_v1/vintage/chosen_names",
    "/eternal_v1/vintage/saga_abilities",
    "/eternal_v1/vintage/saga_grants",
    "/eternal_v1/vintage/cast_mana",
];

/// Two more such lists. In a game with a copied permanent they are history
/// records and keep every row.
const PAST_COLORS_V1: [&str; 2] = [
    "/eternal_v1/lurrus/colors_spent",
    "/eternal_v1/s1b/explosives",
];

/// The card that `value` names, with its zone change count.
fn link(value: &Value) -> Option<(ObjectId, u32)> {
    let card = value.get("object").or_else(|| value.get("source"))?;
    let count = value.get("zone_change_count");
    let count = count.or_else(|| value.get("expected_zone_change_count"))?;
    Some((parse_tag(card)?, u32::try_from(count.as_u64()?).ok()?))
}

/// Drops the rows about a card that the viewer has lost since. What the viewer
/// has lost depends only on what they saw, so the export doesn't show that a
/// row is missing. This goes for a card with a unique name too, for example an
/// Engineered Explosives that was shuffled away and came back face down.
pub(super) fn drop_lost_rows(
    state: &GameState,
    projection: &ProjectionV1,
    copied: bool,
    tagged: &mut Value,
    unresolved_return: impl Fn(ObjectId) -> bool,
) {
    // A waiting ability may read its source's row. A later cast of the
    // same physical card must not keep that earlier incarnation's choice.
    let pins: Vec<_> = contract_incarnations(state).collect();
    let lost = |value: &Value| {
        let Some((card, count)) = link(value).filter(|entry| !pins.contains(entry)) else {
            return false;
        };
        if unresolved_return(card) || !projection.tracked(card) {
            // A cast that was taken back leaves no event, so the count of a
            // hidden card may be ahead of what the viewer saw.
            return count < state.objects.get(card).zone_change_count;
        }
        let span = projection.span_of(card, count);
        span.is_some_and(|span| projection.lapse_after(card, span).is_some())
    };
    let colors = PAST_COLORS_V1.into_iter().filter(|_| !copied);
    for path in PAST_ROWS_V1.into_iter().chain(UNNAMED_V1).chain(colors) {
        let Some(rows) = tagged.pointer_mut(path).and_then(Value::as_array_mut) else {
            continue;
        };
        // Raptor and Phlage look back from their battlefield contracts
        // to the spell that entered. No other list gets this exception.
        let cast = matches!(
            path,
            "/eternal_v1/e5b/hand_casts" | "/eternal_v1/e5b/escaped_casts"
        );
        let still_needed = |(card, count)| {
            waiting_rows_v1(state)
                .filter_map(|item| item.v4.ability_source_contract)
                .any(|source| {
                    source.source == card
                        && source.zone == crate::state::Zone::Battlefield
                        && source.zone_change_count.checked_sub(1) == Some(count)
                })
        };
        rows.retain(|row| {
            if cast && link(row).is_some_and(still_needed) {
                return true;
            }
            let named = [row.get("host"), row.get("land"), row.get("spell")];
            let parts = [Some(row), row.get(0), row.get(1)];
            let mut parts = named.into_iter().chain(parts).flatten();
            !parts.any(lost)
        });
    }
    // The other members still share the same limit, even if the card
    // that spent it is now hidden. Never forget the group's spent flag.
    for cards in exile_groups(tagged) {
        cards.retain(|card| !lost(card));
    }
    let groups = tagged.pointer_mut(EXILE_GROUPS_V1);
    if let Some(groups) = groups.and_then(Value::as_array_mut) {
        groups.retain(|group| !group[0].as_array().is_some_and(Vec::is_empty));
    }
    let crews = tagged.pointer_mut(CREW_V1).and_then(Value::as_array_mut);
    for row in crews.into_iter().flatten() {
        // Version 1 keeps the saved shape, and its walk refuses it.
        if let Some(creatures) = row.pointer_mut("/rest/0").and_then(Value::as_array_mut) {
            creatures.retain(|creature| !lost(creature));
        }
    }
}
