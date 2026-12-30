//! The record of a game that stopped early.
//!
//! `Open` copies a decision while it is open, because its answer changes the
//! objects that the menu points to. `stop_row` only puts copies together.

mod tests;

use super::*;
use crate::card_def::CARD_DEFS;
use crate::ids::ObjectId;
use crate::rl::CardStableRefV1;
use crate::rl_session::FastActorDecisionKindV1;
use crate::state::GameState;
use serde::Deserialize;
use std::cmp::Ordering;

/// Why a game stopped, in the words of section 5.3.
#[derive(Debug)]
pub(super) struct Stop {
    pub(super) class: &'static str,
    pub(super) stage: &'static str,
    pub(super) error: String,
    pub(super) refusal_kind: Option<&'static str>,
}

impl Stop {
    pub(super) fn new(class: &'static str, stage: &'static str, error: impl Into<String>) -> Self {
        Self {
            class,
            stage,
            error: error.into(),
            refusal_kind: None,
        }
    }
}

impl From<SelectionErrorV1> for Stop {
    fn from(error: SelectionErrorV1) -> Self {
        let refusal_kind = error.encoder_refusal_kind();
        // `String::from(error)` would give an older text for two kinds.
        let (class, text) = match error {
            SelectionErrorV1::Encoding { text, .. } => ("refusal_encoding", text),
            SelectionErrorV1::Other(text) => ("refusal_other", text),
        };
        Self {
            refusal_kind,
            ..Self::new(class, "score", text)
        }
    }
}

/// One decision, as far as it could be read. The default is no decision.
#[derive(Default)]
pub(super) struct Open {
    pub(super) decision: Value,
    pub(super) menu: Value,
    /// Null also if the acting player sees `menu` itself.
    pub(super) shown: Value,
    pub(super) input_digest: Value,
    pub(super) drawn: Option<u32>,
    pub(super) submitted: Option<u32>,
    pub(super) confirmed: Option<u32>,
    refs: Vec<Value>,
    /// Both forms of the menu were read to their end.
    whole: bool,
}

impl Open {
    pub(super) fn new(decision: &FastActorDecisionV1) -> Self {
        let kind = match decision.decision_kind {
            FastActorDecisionKindV1::Surface => "surface",
            FastActorDecisionKindV1::AttackerInclusion => "attacker_inclusion",
            FastActorDecisionKindV1::BlockerInclusion => "blocker_inclusion",
        };
        Self {
            decision: json!({
                "step": decision.step,
                "revision": decision.environment_revision,
                "physical_decision": decision.physical_decision_id,
                "substep": decision.substep_index,
                "substeps": decision.substep_count,
                "actor": decision.acting_player,
                "kind": kind,
                "width": decision.legal_action_count,
            }),
            ..Self::default()
        }
    }

    pub(super) fn read_menu(&mut self, session: &FastActorSessionV1) -> Result<(), Stop> {
        self.menu = json!(session.diagnostic_current_action_semantics());
        add_references("menu", &self.menu, session.game_state(), &mut self.refs)
    }

    pub(super) fn read_shown(&mut self, session: &FastActorSessionV1) -> Result<(), Stop> {
        let shown = json!(session.actor_visible_semantics_v9());
        let whole = !shown.is_null();
        if shown != self.menu {
            self.shown = shown;
            add_references("shown", &self.shown, session.game_state(), &mut self.refs)?;
        }
        self.whole = whole;
        Ok(())
    }

    pub(super) fn width(&self) -> Option<usize> {
        self.menu.as_array().map(Vec::len)
    }

    /// `shown` is null, or another form of as many actions. It is also null if
    /// that form could not be read, which never fits.
    pub(super) fn shown_fits(&self) -> bool {
        let length = self.shown.as_array().map(Vec::len);
        let other = length == self.width() && self.shown != self.menu;
        self.whole && (self.shown.is_null() || other)
    }

    /// Section 7.4: every action of the menu is one of a London opening.
    pub(super) fn in_opening(&self) -> bool {
        let kinds = ["choose_london_mulligan", "choose_london_bottom"];
        let mut menu = self.menu.as_array().into_iter().flatten();
        menu.all(|action| kinds.iter().any(|kind| action["action_kind"] == *kind))
    }

    pub(super) fn choices(&self) -> Value {
        json!({"drawn": self.drawn, "submitted": self.submitted, "confirmed": self.confirmed})
    }

    /// Section 7.6 for `choice`, once it is confirmed.
    pub(super) fn applied(&self, choice: u32) -> Value {
        let source = self
            .refs
            .iter()
            .find(|row| row["in"] == "menu" && row["action"] == choice && row["role"] == "source")
            .map(
                |row| json!({"id": row["id"], "name": row["name"], "live_name": row["live_name"]}),
            );
        json!({
            "state": "applied",
            "step": self.decision["step"],
            "action": choice,
            "semantic": self.menu[choice as usize],
            "source": source,
        })
    }
}

/// Section 7.3. `game` is the finished game row. `last` holds the last
/// confirmed choice of any kind, and the last one that had a source.
pub(super) fn stop_row(stop: &Stop, game: &Value, open: Open, last: [Value; 2]) -> Value {
    let ended = matches!(stop.class, "terminal_limit" | "terminal_halted");
    let open = if ended || open.confirmed.is_none() {
        open
    } else {
        Open::default()
    };
    // Every other class says itself whether the choice was applied.
    let unknown = matches!(stop.class, "panic" | "broken_check")
        && open.submitted.is_some()
        && open.confirmed.is_none();
    let [last_applied, last_sourced] = if unknown {
        [json!({"state": "unknown"}), json!({"state": "unknown"})]
    } else {
        last
    };
    let refs = open.refs.iter();
    let names = refs.flat_map(|row| [&row["name"], &row["live_name"]]);
    let cards: BTreeSet<&str> = names.filter_map(Value::as_str).collect();
    // A null `live_name` only says that the object has left since.
    let named = open.refs.iter().all(|row| !row["name"].is_null());
    let cards_complete = open.whole && !open.menu.is_null() && named;
    json!({
        "index": game["index"],
        "seed": game["seed"],
        "class": stop.class,
        "stage": stop.stage,
        "error": stop.error,
        "refusal_kind": stop.refusal_kind,
        "decision": open.decision,
        "menu": open.menu,
        "shown": open.shown,
        "input_digest": open.input_digest,
        "refs": open.refs,
        "cards": cards,
        "cards_complete": cards_complete,
        "last_applied": last_applied,
        "last_sourced": last_sourced,
        "choices": open.choices(),
        "counters": game["counters"],
        "ending": game["ending"],
        "streams": game["streams"],
    })
}

/// An object with exactly these keys is a reference to a card.
const REFERENCE_KEYS: [&str; 6] = [
    "arena_id",
    "card_db_id",
    "controller",
    "owner",
    "zone",
    "zone_change_count",
];

/// Section 7.5: one row for every reference in `actions`, with its names now.
/// A wrong reference is a failed check. It gets no row and ends the list.
fn add_references(
    form: &str,
    actions: &Value,
    state: &GameState,
    rows: &mut Vec<Value>,
) -> Result<(), Stop> {
    for (action, semantic) in actions.as_array().into_iter().flatten().enumerate() {
        let mut found = Vec::new();
        find_references(semantic, "", &mut found);
        for (occurrence, (role, card)) in found.into_iter().enumerate() {
            let [name, live_name] = names(card, state).map_err(|why| {
                let error = format!("wrong reference: {form} {action} {role} is {card}, but {why}");
                Stop::new("broken_check", "check", error)
            })?;
            rows.push(json!({
                "in": form,
                "action": action,
                "role": role,
                "occurrence": occurrence,
                "id": card["card_db_id"],
                "arena_id": card["arena_id"],
                "zone_change_count": card["zone_change_count"],
                "zone": card["zone"],
                "owner": card["owner"],
                "controller": card["controller"],
                "name": name,
                "live_name": live_name,
            }));
        }
    }
    Ok(())
}

/// An object's keys come sorted, so this finds references in the order of the
/// canonical text.
fn find_references<'v>(value: &'v Value, path: &str, found: &mut Vec<(String, &'v Value)>) {
    let below = |key: &str| match path {
        "" => key.to_owned(),
        path => format!("{path}.{key}"),
    };
    match value {
        Value::Object(object)
            if object.len() == REFERENCE_KEYS.len()
                && REFERENCE_KEYS.iter().all(|key| object.contains_key(*key)) =>
        {
            found.push((path.to_owned(), value));
        }
        Value::Object(object) => {
            for (key, value) in object {
                find_references(value, &below(key), found);
            }
        }
        Value::Array(items) => {
            for (position, value) in items.iter().enumerate() {
                find_references(value, &below(&position.to_string()), found);
            }
        }
        _ => {}
    }
}

/// The name of the reference's card ID, and that of the live object. They
/// differ for a face-down card, whose reference has the ID of a stand-in.
///
/// The second one is missing only if the object has left since. If it cannot be
/// found for another reason, the error says why the reference is wrong.
fn names(card: &Value, state: &GameState) -> Result<[Option<&'static str>; 2], String> {
    let card = CardStableRefV1::deserialize(card).map_err(err)?;
    let live = state.objects.try_get(ObjectId(card.arena_id));
    let live = live.ok_or("there is no such object")?;
    let live_name = match live.zone_change_count.cmp(&card.zone_change_count) {
        Ordering::Greater => None,
        Ordering::Equal => Some(name(live.card_def).ok_or("the object's card has no name")?),
        Ordering::Less => return Err(format!("the object's count is {}", live.zone_change_count)),
    };
    Ok([name(card.card_db_id), live_name])
}

/// The kernel's name for a card, if it has that card.
fn name(card: u16) -> Option<&'static str> {
    CARD_DEFS.get(usize::from(card)).map(|def| def.name)
}
