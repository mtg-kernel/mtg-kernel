//! Vintage cards of the December 2026 catalog (lane 10): Gifts Ungiven.
//!
//! Each choice goes through the shared Eternal selection
//! (`eternal_cards_v1::e3`), so its rows are the ordinary effect-target rows.
//! What a player may not know stays out of the other player's view: a search
//! is private to its searcher (`ChoiceV1::chooser_private`), and so is its
//! shape, which would tell how many names the library offers
//! (`hidden_search`).

use crate::card_def::{TargetSpec, CARD_DEFS};
use crate::effect::{EffectContinuation, EffectObjectBinding, EffectOp, ExecCtx};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::EternalOpV1;
use crate::eternal_e5a_v1::bind;
use crate::event::{self, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{GameState, Target, Zone};
use crate::step_bound_v1::BoundCrossedV1;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// "Search your library for up to four cards with different names".
const GIFTS_FOUND: u16 = 4;
/// "Target opponent chooses two of those cards."
const GIFTS_CHOSEN: u16 = 2;

/// Effect leaves of this module, carried as
/// `eternal_cards_v1::EternalOpV1::PopularVintageV1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    /// Gifts Ungiven. Two choices: the search, then the opponent's pick.
    GiftsUngiven,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        match self {
            Self::GiftsUngiven => true,
        }
    }

    /// Whether the leaf begins with a search of its controller's library
    /// (`popular_w09_v1::skip_prohibited_search`).
    pub(crate) fn searches(&self) -> bool {
        match self {
            Self::GiftsUngiven => true,
        }
    }
}

/// Resolution choices of this module, carried as
/// `E3ChoiceKindV1::PopularVintageV1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ChoiceV1 {
    /// The caster's search: up to four cards. The candidates hold one card
    /// of each name, so the cards found always have different names.
    GiftsSearch,
    /// The opponent's two cards among the revealed `found`.
    GiftsPick { found: Vec<EffectObjectBinding> },
}

impl ChoiceV1 {
    /// Whether the candidates are hidden from the other player.
    pub(crate) fn chooser_private(&self) -> bool {
        self.library_search()
    }

    /// Whether the chooser sees library cards it has not looked at before.
    pub(crate) fn library_search(&self) -> bool {
        match self {
            Self::GiftsSearch => true,
            Self::GiftsPick { .. } => false,
        }
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        crate::rl::TargetSelectionPurposeV4::CardSelection
    }

    /// Object incarnations this choice refers to beyond its candidates.
    pub(crate) fn referenced_bindings(&self) -> Vec<EffectObjectBinding> {
        match self {
            Self::GiftsSearch => Vec::new(),
            Self::GiftsPick { found } => found.clone(),
        }
    }
}

/// Whether the other player must not see the shape of `choice`: how many
/// cards may be found tells how many names the library offers.
pub(crate) fn hidden_search(choice: &E3ChoiceV1) -> bool {
    matches!(&choice.kind, E3ChoiceKindV1::PopularVintageV1(kind) if kind.library_search())
}

fn op(value: OpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularVintageV1(
        value,
    )))
}

fn offer(
    continuation: &mut EffectContinuation,
    kind: ChoiceV1,
    player: PlayerId,
    cards: Vec<EffectObjectBinding>,
    (min, max): (u16, u16),
    path: Vec<u16>,
) {
    let choice = E3ChoiceV1 {
        kind: E3ChoiceKindV1::PopularVintageV1(kind),
        player,
        candidates: cards
            .iter()
            .map(|card| Target::Object(card.object))
            .collect(),
        bindings: cards,
        min,
        max,
        ordered: false,
        path,
        remaining: continuation.frames.clone(),
    };
    e3::offer(continuation, choice);
}

/// "Then shuffle", after `player` searched their library.
fn shuffle_searched(state: &mut GameState, player: PlayerId) -> Result<(), String> {
    state
        .shuffle_library(player)
        .map_err(|error| error.to_string())?;
    crate::eternal_cube_c8c_v1::note_library_searched(state, player);
    Ok(())
}

/// One card for each name in `player`'s library. Copies of a card are equal
/// for a search, since the library is shuffled afterwards. A copy whose place
/// the player knows stands for its name, so the offer never depends on the
/// order of the copies they don't know.
fn one_card_of_each_name(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    let known = state.known_library_cards(player, player);
    let place = |card: ObjectId| {
        let incarnation = state.objects.get(card).zone_change_count;
        known
            .iter()
            .find(|entry| entry.object == card && entry.zone_change_count == incarnation)
            .map_or(u32::MAX, |entry| u32::from(entry.position))
    };
    let mut by_name: BTreeMap<&str, (u32, ObjectId)> = BTreeMap::new();
    for &card in &state.players[player.index()].library {
        let name = CARD_DEFS[usize::from(state.objects.get(card).card_def)].object_name;
        let candidate = (place(card), card);
        by_name
            .entry(name)
            .and_modify(|kept| *kept = candidate.min(*kept))
            .or_insert(candidate);
    }
    by_name
        .into_values()
        .map(|(_, card)| bind(state, card))
        .collect()
}

/// Moves `to_graveyard` and `to_hand` at once, each if it is still where it
/// was found. Zone-change events, so replacements apply to each card.
fn put_found_cards(
    state: &mut GameState,
    to_graveyard: &[EffectObjectBinding],
    to_hand: &[EffectObjectBinding],
) -> Result<(), String> {
    let events = to_graveyard
        .iter()
        .map(|card| (card, Zone::Graveyard))
        .chain(to_hand.iter().map(|card| (card, Zone::Hand)))
        .filter(|&(&card, _)| bind(state, card.object) == card)
        .map(|(card, zone)| ProposedEvent::zone_change(card.object, zone))
        .collect::<Vec<_>>();
    if events.is_empty() {
        return Ok(());
    }
    event::try_propose_and_commit_batch(state, events).map_err(BoundCrossedV1::into_native_v1)
}

// ---- Gifts Ungiven ------------------------------------------------------------------

/// "Search your library for up to four cards with different names and reveal
/// them. Target opponent chooses two of those cards. Put the chosen cards
/// into your graveyard and the rest into your hand. Then shuffle."
pub fn gifts_ungiven() -> EffectOp {
    op(OpV1::GiftsUngiven)
}

fn search_for_gifts(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    path: Vec<u16>,
) -> Result<bool, String> {
    let controller = continuation.ctx.controller;
    if crate::eternal_premodern_p1a_v1::legal_player_target(
        &continuation.ctx,
        state,
        0,
        TargetSpec::TargetOpponent,
    )
    .is_none()
    {
        return Ok(false);
    }
    let cards = one_card_of_each_name(state, controller);
    if cards.is_empty() {
        shuffle_searched(state, controller)?;
        return Ok(false);
    }
    let most = u16::try_from(cards.len()).map_or(GIFTS_FOUND, |names| names.min(GIFTS_FOUND));
    offer(
        continuation,
        ChoiceV1::GiftsSearch,
        controller,
        cards,
        (0, most),
        path,
    );
    Ok(true)
}

fn reveal_gifts(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    found: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    let controller = continuation.ctx.controller;
    for card in &found {
        let position = state.players[controller.index()]
            .library
            .iter()
            .position(|&object| object == card.object)
            .ok_or("a card found for Gifts Ungiven left the library")?;
        for observer in [PlayerId::P0, PlayerId::P1] {
            // spellbench-public-reveal: the found cards are revealed (Gifts Ungiven).
            state.reveal_library_position(observer, controller, position);
        }
    }
    // With one or two cards the opponent has no choice: they go to the
    // graveyard (ruling of March 14, 2017).
    if found.len() <= usize::from(GIFTS_CHOSEN) {
        put_found_cards(state, &found, &[])?;
        shuffle_searched(state, controller)?;
        return Ok(false);
    }
    offer(
        continuation,
        ChoiceV1::GiftsPick {
            found: found.clone(),
        },
        controller.opponent(),
        found,
        (GIFTS_CHOSEN, GIFTS_CHOSEN),
        choice.path.clone(),
    );
    Ok(true)
}

fn take_gifts(
    state: &mut GameState,
    controller: PlayerId,
    found: &[EffectObjectBinding],
    chosen: &[EffectObjectBinding],
) -> Result<(), String> {
    let rest = found
        .iter()
        .copied()
        .filter(|card| !chosen.contains(card))
        .collect::<Vec<_>>();
    put_found_cards(state, chosen, &rest)?;
    shuffle_searched(state, controller)
}

// ---- Dispatch -----------------------------------------------------------------------

/// Every leaf here can ask a player something, so it needs the resumable
/// interpreter (`drive`).
pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        OpV1::GiftsUngiven => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
    }
}

/// Runs a leaf inside the resumable interpreter. `Ok(true)` when it staged a
/// choice and the continuation must suspend.
pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    op: &OpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    match op {
        OpV1::GiftsUngiven => search_for_gifts(state, continuation, path),
    }
}

/// Applies an answered choice of this module.
pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    kind: &ChoiceV1,
    bindings: Vec<EffectObjectBinding>,
) -> Result<bool, String> {
    match kind {
        ChoiceV1::GiftsSearch => reveal_gifts(state, continuation, choice, bindings),
        ChoiceV1::GiftsPick { found } => {
            take_gifts(state, continuation.ctx.controller, found, &bindings)?;
            Ok(false)
        }
    }
}
