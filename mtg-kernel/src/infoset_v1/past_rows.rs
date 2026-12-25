//! Saved rows that name a card by something that has already happened.
//!
//! The export works on its own copy of the serialized game, so nothing here
//! changes the game. Version 1 never had a rule for these rows and doesn't
//! come here.

use super::rewrite::parse_tag;
use super::{ExportErrorV1, RefusalCodeV1};
use serde_json::Value;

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
