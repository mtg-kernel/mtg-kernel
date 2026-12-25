//! Vintage cards of the December 2026 catalog (lane 10): Gifts Ungiven,
//! Necropotence and Transmute Artifact.
//!
//! Each choice goes through the shared Eternal selection
//! (`eternal_cards_v1::e3`), so its rows are the ordinary effect-target rows.
//! What a player may not know stays out of the other player's view: a search
//! is private to its searcher (`ChoiceV1::chooser_private`), and so is its
//! shape, which would tell how many names the library offers
//! (`hidden_search`). Nobody may look at a card Necropotence exiled, its
//! owner included (`exile_top_card_face_down`).

use crate::card_def::{CardType, TargetSpec, CARD_DEFS};
use crate::effect::{EffectContinuation, EffectObjectBinding, EffectOp, ExecCtx};
use crate::eternal_cards_v1::e3::{self, E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::{delayed_trigger, EternalOpV1};
use crate::eternal_e5a_v1::{active_permanents, bind, live_link};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::standard_cards_v1::StandardOpV1;
use crate::state::{
    AbilitySourceContractV4, FaceDownV1, GameState, ObjectLinkV4, StackItem, StackItemKind, Step,
    Target, Zone,
};
use crate::step_bound_v1::BoundCrossedV1;
use crate::trigger::PendingTrigger;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// "Search your library for up to four cards with different names".
const GIFTS_FOUND: u16 = 4;
/// "Target opponent chooses two of those cards."
const GIFTS_CHOSEN: u16 = 2;

const NECROPOTENCE: &str = "Necropotence";

/// What this module's cards remember between resolutions
/// (`EternalStateV1::popular_vintage`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateV1 {
    /// The cards Necropotence exiled that wait for an end step.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    necropotence: Vec<NecropotenceCardV1>,
}

impl StateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.necropotence.is_empty()
    }
}

impl std::hash::Hash for StateV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_empty() {
            b"popular-vintage/v1".hash(state);
            self.necropotence.hash(state);
        }
    }
}

/// "Put that card into your hand at the beginning of your next end step."
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct NecropotenceCardV1 {
    source: AbilitySourceContractV4,
    /// The player who exiled the card, and whose end step returns it.
    player: PlayerId,
    card: ObjectLinkV4,
    /// The turn and the active player if the card was exiled during an end
    /// step. That step has begun already, so the card waits for a later one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    exiled_in_end_step: Option<(u32, PlayerId)>,
}

/// Effect leaves of this module, carried as
/// `eternal_cards_v1::EternalOpV1::PopularVintageV1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpV1 {
    /// Gifts Ungiven. Two choices: the search, then the opponent's pick.
    GiftsUngiven,
    /// Necropotence's activated ability: exiles the top card face down.
    NecropotenceExile,
    /// Necropotence's delayed triggers of one end step: `cards` go to the
    /// hand.
    NecropotenceReturn { cards: Vec<ObjectLinkV4> },
    /// Necropotence's discard triggers of one event batch: `cards` are
    /// exiled from the graveyard.
    NecropotenceDiscard { cards: Vec<ObjectLinkV4> },
    /// Transmute Artifact. Up to three choices: the sacrifice, the search
    /// and whether to pay the difference.
    TransmuteArtifact,
}

impl OpV1 {
    pub(crate) fn contains_player_choice(&self) -> bool {
        match self {
            Self::GiftsUngiven | Self::TransmuteArtifact => true,
            Self::NecropotenceExile
            | Self::NecropotenceReturn { .. }
            | Self::NecropotenceDiscard { .. } => false,
        }
    }

    /// Whether the leaf begins with a search of its controller's library
    /// (`popular_w09_v1::skip_prohibited_search`). Transmute Artifact
    /// sacrifices first, so it asks for itself (`search_for_artifact`).
    pub(crate) fn searches(&self) -> bool {
        match self {
            Self::GiftsUngiven => true,
            Self::NecropotenceExile
            | Self::NecropotenceReturn { .. }
            | Self::NecropotenceDiscard { .. }
            | Self::TransmuteArtifact => false,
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
    /// "Sacrifice an artifact."
    TransmuteSacrifice,
    /// "Search your library for an artifact card", after an artifact of
    /// `mana_value` was sacrificed.
    TransmuteSearch { mana_value: u16 },
    /// "You may pay {X}": choosing the found card pays `difference` and puts
    /// it onto the battlefield, finishing without it leaves it to the
    /// graveyard.
    TransmutePay { difference: u8 },
}

impl ChoiceV1 {
    /// Whether the candidates are hidden from the other player.
    pub(crate) fn chooser_private(&self) -> bool {
        self.library_search()
    }

    /// Whether the chooser sees library cards it has not looked at before.
    pub(crate) fn library_search(&self) -> bool {
        match self {
            Self::GiftsSearch | Self::TransmuteSearch { .. } | Self::TransmutePay { .. } => true,
            Self::GiftsPick { .. } | Self::TransmuteSacrifice => false,
        }
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        match self {
            Self::TransmuteSacrifice => crate::rl::TargetSelectionPurposeV4::PermanentSelection,
            _ => crate::rl::TargetSelectionPurposeV4::CardSelection,
        }
    }

    /// Object incarnations this choice refers to beyond its candidates.
    pub(crate) fn referenced_bindings(&self) -> Vec<EffectObjectBinding> {
        match self {
            Self::GiftsPick { found } => found.clone(),
            _ => Vec::new(),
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

/// One card for each name among the cards of `player`'s library that `wanted`
/// accepts. Copies of a card are equal for a search, since the library is
/// shuffled afterwards. A copy whose place the player knows stands for its
/// name, so the offer never depends on the order of the copies they don't
/// know.
fn one_card_of_each_name(
    state: &GameState,
    player: PlayerId,
    wanted: impl Fn(ObjectId) -> bool,
) -> Vec<EffectObjectBinding> {
    let known = state.known_library_cards(player, player);
    let place = |card: ObjectId| {
        let incarnation = state.objects.get(card).zone_change_count;
        known
            .iter()
            .find(|entry| entry.object == card && entry.zone_change_count == incarnation)
            .map_or(u32::MAX, |entry| entry.position)
    };
    let mut by_name: BTreeMap<&str, (u32, ObjectId)> = BTreeMap::new();
    for &card in &state.players[player.index()].library {
        if !wanted(card) {
            continue;
        }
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
/// was found. Zone-change events, so replacements apply to each card. Both
/// players saw the cards, so the other player knows which went to the hand.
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
        .map(|(card, zone)| ProposedEvent::zone_change_preserving_known_identity(card.object, zone))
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
    let cards = one_card_of_each_name(state, controller, |_| true);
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

// ---- Necropotence -------------------------------------------------------------------
//
// "Skip your draw step.
// Whenever you discard a card, exile that card from your graveyard.
// Pay 1 life: Exile the top card of your library face down. Put that card into
// your hand at the beginning of your next end step."
//
// Each card has a trigger of its own in the rules. Those of one end step, and
// those of one batch of discards, are one trigger here: they are alike, they
// come at the same time, and a player cannot order more than seven triggers
// (`rl::MAX_TRIGGER_ORDER_OBJECTS`), while Necropotence easily makes twelve.
// To counter one of them still costs its controller one card
// (`counter_one_of_many`).

/// "Pay 1 life: Exile the top card of your library face down."
pub fn necropotence_exile() -> EffectOp {
    op(OpV1::NecropotenceExile)
}

/// Whether a Necropotence makes `player` skip their draw step.
pub(crate) fn skips_draw_step(state: &GameState, player: PlayerId) -> bool {
    active_permanents(state, NECROPOTENCE, Some(player))
        .next()
        .is_some()
}

/// The top card goes into exile face down and nobody may look at it, its
/// owner included. The event itself also has to hide the card: it is
/// recorded before the card is face down.
fn exile_top_card_face_down(state: &mut GameState, ctx: &ExecCtx) -> Result<(), BoundCrossedV1> {
    let player = ctx.controller;
    let (Some(source), Some(&card)) = (
        ctx.ability_source_contract,
        state.players[player.index()].library.first(),
    ) else {
        return Ok(());
    };
    let start = state.engine.event_history.len();
    event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile))?;
    for index in start..state.engine.event_history.len() {
        if matches!(state.engine.event_history[index], CommittedEvent::ZoneChange {
            object, from: Zone::Library, to: Zone::Exile, ..
        } if object == card)
        {
            state
                .observation_journal
                .record_visibility_v2(index, card, 0);
        }
    }
    if state.engine.halted.is_some() || state.objects.get(card).zone != Zone::Exile {
        return Ok(());
    }
    state.objects.get_mut(card).v4.face_down_v1 = Some(FaceDownV1 {
        disguised: false,
        lookers: 0,
        hidden_by: None,
        hidden_by_source: None,
    });
    let entry = NecropotenceCardV1 {
        source,
        player,
        card: live_link(state, card),
        exiled_in_end_step: (state.step == Step::End)
            .then(|| (state.turn_key_v1(), state.active_player)),
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .popular_vintage
        .necropotence
        .push(entry);
    Ok(())
}

/// Moves each of `cards` that is still the same object in `from` to `to`.
fn move_linked_cards(
    state: &mut GameState,
    cards: &[ObjectLinkV4],
    from: Zone,
    to: Zone,
) -> Result<(), BoundCrossedV1> {
    let events = cards
        .iter()
        .filter(|card| {
            state.objects.try_get(card.object).is_some_and(|live| {
                live.zone == from && live.zone_change_count == card.zone_change_count
            })
        })
        .map(|card| ProposedEvent::zone_change(card.object, to))
        .collect::<Vec<_>>();
    if events.is_empty() {
        return Ok(());
    }
    event::try_propose_and_commit_batch(state, events)
}

/// "Whenever you discard a card, exile that card from your graveyard." A
/// card moves from a hand to a graveyard only by being discarded.
fn discard_triggers(state: &GameState, events: &[CommittedEvent]) -> Vec<PendingTrigger> {
    let mut discarded: [Vec<ObjectLinkV4>; 2] = Default::default();
    for event in events {
        let CommittedEvent::ZoneChange {
            object,
            from: Zone::Hand,
            to: Zone::Graveyard,
            ..
        } = *event
        else {
            continue;
        };
        if let Some(live) = state.objects.try_get(object) {
            discarded[live.owner.index()].push(live_link(state, object));
        }
    }
    let mut triggers = Vec::new();
    for player in [PlayerId::P0, PlayerId::P1] {
        let cards = &discarded[player.index()];
        if cards.is_empty() {
            continue;
        }
        for source in active_permanents(state, NECROPOTENCE, Some(player)) {
            triggers.push(delayed_trigger(
                AbilitySourceContractV4::capture(state, source),
                player,
                op(OpV1::NecropotenceDiscard {
                    cards: cards.clone(),
                }),
            ));
        }
    }
    triggers
}

/// "At the beginning of your next end step". It doesn't matter whether the
/// Necropotence is still there.
fn return_trigger(state: &mut GameState, events: &[CommittedEvent]) -> Option<PendingTrigger> {
    let active = events.iter().find_map(|event| match event {
        CommittedEvent::BeginningEndStep { active_player, .. } => Some(*active_player),
        _ => None,
    })?;
    let now = (state.turn_key_v1(), active);
    let waiting = &mut state.eternal_v1.as_mut()?.popular_vintage.necropotence;
    let (due, later): (Vec<_>, Vec<_>) = waiting
        .drain(..)
        .partition(|entry| entry.player == active && entry.exiled_in_end_step != Some(now));
    *waiting = later;
    Some(delayed_trigger(
        due.first()?.source,
        active,
        op(OpV1::NecropotenceReturn {
            cards: due.iter().map(|entry| entry.card).collect(),
        }),
    ))
}

pub(crate) fn delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    let mut triggers = discard_triggers(state, events);
    triggers.extend(return_trigger(state, events));
    triggers
}

pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    name == NECROPOTENCE
        && matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularVintageV1(
                OpV1::NecropotenceReturn { .. } | OpV1::NecropotenceDiscard { .. }
            )))
        )
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    delayed_effect_matches(name, effect).then_some(TargetSpec::None)
}

/// Countering a trigger that stands for several takes one card out of it and
/// leaves the others on the stack. `false` for everything else, which the
/// caller counters as a whole.
pub(crate) fn counter_one_of_many(item: &mut StackItem) -> bool {
    let Some(EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::PopularVintageV1(
        OpV1::NecropotenceReturn { cards } | OpV1::NecropotenceDiscard { cards },
    )))) = &mut item.inline_effect
    else {
        return false;
    };
    if item.kind != StackItemKind::TriggeredAbility || cards.len() < 2 {
        return false;
    }
    cards.pop();
    true
}

// ---- Transmute Artifact -------------------------------------------------------------

/// "Sacrifice an artifact. If you do, search your library for an artifact
/// card. If that card's mana value is less than or equal to the sacrificed
/// artifact's mana value, put it onto the battlefield. If it's greater, you
/// may pay {X}, where X is the difference. If you do, put it onto the
/// battlefield. If you don't, put it into its owner's graveyard. Then
/// shuffle."
pub fn transmute_artifact() -> EffectOp {
    op(OpV1::TransmuteArtifact)
}

/// Without an artifact nothing is sacrificed, so nothing else happens.
fn offer_sacrifice(
    state: &GameState,
    continuation: &mut EffectContinuation,
    path: Vec<u16>,
) -> bool {
    let player = continuation.ctx.controller;
    let artifacts = [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|seat| state.players[seat.index()].battlefield.iter().copied())
        .filter(|&object| {
            let live = state.objects.get(object);
            live.zone == Zone::Battlefield
                && live.controller == player
                && crate::engine::object_has_type(state, object, CardType::Artifact)
        })
        .map(|object| bind(state, object))
        .collect::<Vec<_>>();
    if artifacts.is_empty() {
        return false;
    }
    offer(
        continuation,
        ChoiceV1::TransmuteSacrifice,
        player,
        artifacts,
        (1, 1),
        path,
    );
    true
}

/// Sacrifices the chosen artifact and offers the search. Its mana value is
/// the one it had on the battlefield: a token that copies nothing has 0.
fn search_for_artifact(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    sacrificed: EffectObjectBinding,
) -> Result<bool, String> {
    let player = continuation.ctx.controller;
    let mana_value = crate::engine::object_mana_value(state, sacrificed.object);
    event::log_sacrifice_owned(state, sacrificed.object, None)
        .map_err(BoundCrossedV1::into_native_v1)?;
    event::try_propose_and_commit(
        state,
        ProposedEvent::zone_change(sacrificed.object, Zone::Graveyard),
    )
    .map_err(BoundCrossedV1::into_native_v1)?;
    if state.engine.halted.is_some() || crate::popular_w09_v1::shuffle_if_blocked(state, player)? {
        return Ok(false);
    }
    let cards = one_card_of_each_name(state, player, |card| {
        crate::engine::object_has_type(state, card, CardType::Artifact)
    });
    if cards.is_empty() {
        shuffle_searched(state, player)?;
        return Ok(false);
    }
    offer(
        continuation,
        ChoiceV1::TransmuteSearch { mana_value },
        player,
        cards,
        (0, 1),
        choice.path.clone(),
    );
    Ok(true)
}

/// Mana sources that the automatic payment leaves alone, because their mana
/// costs more than a tap. The dearest come last.
const MANUAL_SOURCES: [&str; 4] = [
    "City of Traitors",
    ANCIENT_TOMB,
    "Lotus Petal",
    "Black Lotus",
];
const ANCIENT_TOMB: &str = "Ancient Tomb";
const ANCIENT_TOMB_DAMAGE: i32 = 2;

/// Makes the mana of `sources`. What is left of it stays in the pool, so a
/// source of any color makes blue, the color of the decks with this card.
fn make_mana(
    state: &mut GameState,
    player: PlayerId,
    sources: &[ObjectId],
) -> Result<bool, BoundCrossedV1> {
    for &source in sources {
        let colors = crate::engine::available_mana_ability_choices(player, source, state);
        let blue = colors.iter().find(|&&color| color == ManaColor::U);
        let Some(&color) = blue.or(colors.first()) else {
            return Ok(false);
        };
        if !crate::engine::activate_mana_in_effect_payment_v1(state, player, source, color)? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The `MANUAL_SOURCES` that `player` has to use to pay `difference`: none if
/// the automatic payment is enough, and `None` if all of them are too few.
/// Ancient Tomb doesn't count where its damage would end the game.
fn sources_to_pay(state: &GameState, player: PlayerId, difference: u8) -> Option<Vec<ObjectId>> {
    let pays = |sources: &[ObjectId]| {
        let mut trial = state.clone();
        matches!(make_mana(&mut trial, player, sources), Ok(true))
            && crate::engine::can_pay_effect_mana(player, &[], difference, &trial)
    };
    if crate::engine::can_pay_effect_mana(player, &[], difference, state) {
        return Some(Vec::new());
    }
    let life = state.players[player.index()].life;
    let tombs = usize::try_from(life.saturating_sub(1) / ANCIENT_TOMB_DAMAGE).unwrap_or(0);
    let mut sources = MANUAL_SOURCES
        .into_iter()
        .flat_map(|name| {
            let most = if name == ANCIENT_TOMB {
                tombs
            } else {
                usize::MAX
            };
            active_permanents(state, name, Some(player))
                .filter(move |&source| {
                    !crate::engine::available_mana_ability_choices(player, source, state).is_empty()
                })
                .take(most)
        })
        .collect::<Vec<_>>();
    if sources.is_empty() || !pays(&sources) {
        return None;
    }
    for index in (0..sources.len()).rev() {
        let mut fewer = sources.clone();
        fewer.remove(index);
        if pays(&fewer) {
            sources = fewer;
        }
    }
    Some(sources)
}

fn found_artifact(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    found: Option<EffectObjectBinding>,
    mana_value: u16,
) -> Result<bool, String> {
    let player = continuation.ctx.controller;
    let Some(card) = found else {
        shuffle_searched(state, player)?;
        return Ok(false);
    };
    let difference = crate::engine::object_mana_value(state, card.object)
        .checked_sub(mana_value)
        .filter(|&difference| difference > 0);
    let Some(difference) = difference else {
        put_found_artifact(state, player, card, Zone::Battlefield)?;
        return Ok(false);
    };
    match u8::try_from(difference) {
        Ok(difference) if sources_to_pay(state, player, difference).is_some() => {
            offer(
                continuation,
                ChoiceV1::TransmutePay { difference },
                player,
                vec![card],
                (0, 1),
                choice.path.clone(),
            );
            Ok(true)
        }
        _ => {
            put_found_artifact(state, player, card, Zone::Graveyard)?;
            Ok(false)
        }
    }
}

/// Moves the found card and shuffles. A card that asks a question as it
/// enters (Phyrexian Metamorph) suspends this step in the middle of the
/// move, and the engine runs the whole step again with the answer, from the
/// game before it. So the payment counts once, and the shuffle waits.
fn put_found_artifact(
    state: &mut GameState,
    player: PlayerId,
    card: EffectObjectBinding,
    zone: Zone,
) -> Result<(), String> {
    event::try_propose_and_commit(state, ProposedEvent::zone_change(card.object, zone))
        .map_err(BoundCrossedV1::into_native_v1)?;
    if state.engine.halted.is_some()
        || crate::linked_aura_operation_v1::entry_checkpoint_in_flight_v1(state)
    {
        return Ok(());
    }
    shuffle_searched(state, player)
}

fn pay_for_artifact(
    state: &mut GameState,
    choice: &E3ChoiceV1,
    paid_for: Option<EffectObjectBinding>,
    difference: u8,
) -> Result<(), String> {
    let player = choice.player;
    let Some(card) = paid_for else {
        let card = *choice
            .bindings
            .first()
            .ok_or("Transmute Artifact lost the card it found")?;
        return put_found_artifact(state, player, card, Zone::Graveyard);
    };
    let sources = sources_to_pay(state, player, difference)
        .ok_or("the payment offered for Transmute Artifact is gone")?;
    let paid = make_mana(state, player, &sources).map_err(BoundCrossedV1::into_native_v1)?
        && crate::engine::pay_effect_mana(player, &[], difference, state)
            .map_err(BoundCrossedV1::into_native_v1)?;
    if !paid {
        return Err("the payment offered for Transmute Artifact failed".into());
    }
    put_found_artifact(state, player, card, Zone::Battlefield)
}

// ---- Dispatch -----------------------------------------------------------------------

/// Runs a leaf in synchronous execution. A leaf that can ask a player
/// something needs the resumable interpreter (`drive`).
pub(crate) fn execute(op: &OpV1, ctx: &ExecCtx, state: &mut GameState) {
    let done = match op {
        OpV1::NecropotenceExile => exile_top_card_face_down(state, ctx),
        OpV1::NecropotenceReturn { cards } => {
            move_linked_cards(state, cards, Zone::Exile, Zone::Hand)
        }
        OpV1::NecropotenceDiscard { cards } => {
            move_linked_cards(state, cards, Zone::Graveyard, Zone::Exile)
        }
        OpV1::GiftsUngiven | OpV1::TransmuteArtifact => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
            return;
        }
    };
    if let Err(crossed) = done {
        crossed.settle_at(state, ctx.source);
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
        OpV1::TransmuteArtifact => Ok(offer_sacrifice(state, continuation, path)),
        OpV1::NecropotenceExile
        | OpV1::NecropotenceReturn { .. }
        | OpV1::NecropotenceDiscard { .. } => {
            execute(op, &continuation.ctx, state);
            Ok(false)
        }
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
        ChoiceV1::TransmuteSacrifice => {
            let sacrificed = *bindings.first().ok_or("no artifact was sacrificed")?;
            search_for_artifact(state, continuation, choice, sacrificed)
        }
        ChoiceV1::TransmuteSearch { mana_value } => found_artifact(
            state,
            continuation,
            choice,
            bindings.first().copied(),
            *mana_value,
        ),
        ChoiceV1::TransmutePay { difference } => {
            pay_for_artifact(state, choice, bindings.first().copied(), *difference)?;
            Ok(false)
        }
    }
}
