//! Card programs for the eternal catalog's Vintage Lurrus lists (wave E4b,
//! `docs/design/eternal_formats_support_v1.md`): companions, Lurrus of the
//! Dream-Den, and the cards that complete the Lurrus decks.
//!
//! `eternal_cards_v1` forwards its effect leaves, trigger conditions and
//! state here, and the engine calls the hooks below only in
//! `eternal-fixtures` builds. Every table is keyed by a printed name that
//! occurs only in the eternal registry, so the Pauper, FDN and Standard
//! catalogs never reach it. Behavior was read from each card's current
//! Oracle text and, where present, its XMage source.
//!
//! A companion (702.139) waits face up in exile, the public zone the policy
//! observation shows, until its owner pays {3} to put it into their hand.
//! No card in the catalog interacts with it there: Karn, the Great Creator's
//! -2 finds only artifacts, and linked exiles name their own cards.
#![cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]

use crate::card_def::{CardDef, CardType, CostComponent, Keywords, Subtype, TargetSpec, CARD_DEFS};
use crate::effect::{
    EffectCond, EffectOp, ExecCtx, LibraryLookCount, LibraryPickFilterV1, LibraryPickRule,
    LibraryPickSelectionV1, ObjectRef, PlayerRef,
};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::standard_cards_v1::{StandardOpV1, StandardTargetV1};
use crate::state::{
    AbilitySourceContractV4, GameObject, GameState, ObjectLinkV4, ObjectStateV4, Step, Target, Zone,
};
use crate::step_bound_v1::{crossed_v1, ChargeV1, StopV1};
use crate::trigger::{PendingTrigger, TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};
use std::hash::{Hash, Hasher};

/// Per-game state for this module's cards, kept inside
/// `eternal_cards_v1::EternalStateV1`. Default (and absent from snapshots)
/// until one of these cards needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LurrusStateV1 {
    /// Each player's companion, by the exile incarnation it began the game
    /// as.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub companions: Vec<CompanionV1>,
    /// Lurrus of the Dream-Den's graveyard casts: the Lurrus whose
    /// permission each used, the turn, and the cast card's graveyard
    /// incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lurrus_casts: Vec<LurrusCastV1>,
    /// Graveyard cards Snapcaster Mage gave flashback until end of turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flashback_grants: Vec<TurnGrantV1>,
    /// Graveyard incarnations announced as a spell through the escape
    /// Underworld Breach grants, so the spell keeps its escape on the stack
    /// even if the Breach leaves.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breach_escapes: Vec<ObjectLinkV4>,
    /// Mana Drain: "At the beginning of your next main phase, add an amount
    /// of {C} equal to that spell's mana value."
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mana_drains: Vec<ManaDrainV1>,
    /// Forth Eorlingas!: "Whenever one or more creatures you control deal
    /// combat damage to one or more players this turn, you become the
    /// monarch."
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub monarch_watches: Vec<MonarchWatchV1>,
    /// Printed and delayed triggers detected by engine hooks, waiting for
    /// the next trigger collection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_triggers: Vec<QueuedTriggerV1>,
    /// Pithing Needles and the card name each chose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needle_names: Vec<(ObjectLinkV4, ChosenCardNameV1)>,
    /// How many colors of mana were spent to cast each Prismatic Ending
    /// still on the stack (converge).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub colors_spent: Vec<(ObjectLinkV4, u8)>,
}

impl LurrusStateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A chosen card name, as the definition it is printed on. The name of a
/// front face is saved as the bare definition id, as it was before back faces
/// could be named, so older saves load and keep their hashes. The name of a
/// double-faced card's back face is saved as `{"back": id}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ChosenCardNameV1 {
    Front(u16),
    Back { back: u16 },
}

impl Hash for ChosenCardNameV1 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match *self {
            Self::Front(id) => id.hash(state),
            // No definition has this id.
            Self::Back { back } => (u16::MAX, back).hash(state),
        }
    }
}

impl ChosenCardNameV1 {
    /// The name itself, if the registry has that definition and face.
    pub fn name(self) -> Option<&'static str> {
        match self {
            Self::Front(id) => Some(CARD_DEFS.get(usize::from(id))?.object_name),
            Self::Back { back } => {
                let face = CARD_DEFS.get(usize::from(back))?.transform_face.as_ref()?;
                Some(face.name)
            }
        }
    }

    /// The definition, if this is the name of its front face.
    pub(crate) fn front(self) -> Option<u16> {
        match self {
            Self::Front(id) => Some(id),
            Self::Back { .. } => None,
        }
    }
}

/// A player's companion card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanionV1 {
    pub player: PlayerId,
    pub card: ObjectLinkV4,
}

/// One use of a Lurrus of the Dream-Den's graveyard permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LurrusCastV1 {
    pub lurrus: ObjectLinkV4,
    pub turn: u32,
    pub card: ObjectLinkV4,
}

/// A permission on one card incarnation for the turn with key `turn`
/// and active player `active`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnGrantV1 {
    pub card: ObjectLinkV4,
    pub turn: u32,
    pub active: PlayerId,
}

/// A Mana Drain waiting for its controller's next main phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManaDrainV1 {
    pub controller: PlayerId,
    pub source: AbilitySourceContractV4,
    pub amount: u16,
}

/// A Forth Eorlingas! monarch trigger for one turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MonarchWatchV1 {
    pub controller: PlayerId,
    pub turn: u32,
    pub active: PlayerId,
    pub source: AbilitySourceContractV4,
}

/// A triggered ability queued by an engine hook.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedTriggerV1 {
    pub source: AbilitySourceContractV4,
    pub controller: PlayerId,
    pub op: LurrusOpV1,
}

/// Trigger conditions owned by this module, carried as
/// `eternal_cards_v1::EternalTriggerV1::LurrusV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LurrusTriggerV1 {
    /// "At the beginning of the end step" (Underworld Breach): every end
    /// step, whoever's turn it is.
    BeginningOfEachEndStepV1,
}

/// Effect leaves owned by this module, carried as
/// `eternal_cards_v1::EternalOpV1::LurrusV1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LurrusOpV1 {
    /// Gitaxian Probe: the controller looks at target 0's hand.
    LookAtTargetHandV1,
    /// Swords to Plowshares: exile target 0; its controller gains life
    /// equal to its power.
    ExileTargetCreatureGainPowerV1,
    /// Flame of Anor's chosen modes, each with the target slot it uses.
    FlameOfAnorV1 {
        draw: Option<u8>,
        artifact: Option<u8>,
        creature: Option<u8>,
        spec: TargetSpec,
    },
    /// Forth Eorlingas!: create X `token_def` tokens and watch this turn's
    /// combat damage for the monarch trigger.
    ForthEorlingasV1 { token_def: u16 },
    /// Mana Drain: counter target 0 and schedule the mana.
    ManaDrainV1,
    /// Mana Drain's delayed trigger: the controller adds `amount` {C}.
    AddColorlessV1 { amount: u16 },
    /// Prismatic Ending: exile target 0 if its mana value is at most the
    /// number of colors spent to cast this spell.
    ConvergeExileTargetV1,
    /// Snapcaster Mage: target 0 gains flashback until end of turn.
    GrantFlashbackV1,
    /// "This creature gains flying until end of turn" for this ability's
    /// source incarnation (Psychic Frog).
    SourceGainsFlyingV1,
    /// Psychic Frog's combat damage trigger: draw a card.
    FrogDrawV1,
    /// Forth Eorlingas!'s trigger: the controller becomes the monarch.
    BecomeMonarchV1,
}

fn lurrus(op: LurrusOpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        crate::eternal_cards_v1::EternalOpV1::LurrusV1(op),
    ))
}

pub(crate) const LURRUS: &str = "Lurrus of the Dream-Den";
const SNAPCASTER_MAGE: &str = "Snapcaster Mage";
const THUNDERTRAP_TRAINER: &str = "Thundertrap Trainer";
const THUNDERTRAP_TOKEN: &str = "Thundertrap Trainer Offspring Token";
const PORTABLE_HOLE: &str = "Portable Hole";
const SOUL_GUIDE_LANTERN: &str = "Soul-Guide Lantern";
const UNDERWORLD_BREACH: &str = "Underworld Breach";
const PSYCHIC_FROG: &str = "Psychic Frog";
const HEXING_SQUELCHER: &str = "Hexing Squelcher";
const NULL_ROD: &str = "Null Rod";
const PITHING_NEEDLE: &str = "Pithing Needle";
const MOX_OPAL: &str = "Mox Opal";
const FLAME_OF_ANOR: &str = "Flame of Anor";
const MANA_DRAIN: &str = "Mana Drain";
const FORTH_EORLINGAS: &str = "Forth Eorlingas!";
const PRISMATIC_ENDING: &str = "Prismatic Ending";

pub(crate) fn lurrus_state(state: &mut GameState) -> &mut LurrusStateV1 {
    &mut state.eternal_v1.get_or_insert_with(Default::default).lurrus
}

fn read_state(state: &GameState) -> Option<&LurrusStateV1> {
    state.eternal_v1.as_ref().map(|eternal| &eternal.lurrus)
}

fn halt(state: &mut GameState, source: ObjectId) {
    state.engine.halted = Some((
        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
        source,
    ));
}

fn live_link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn link_live_in(state: &GameState, link: ObjectLinkV4, zone: Zone) -> bool {
    state
        .objects
        .try_get(link.object)
        .is_some_and(|live| live.zone == zone && live.zone_change_count == link.zone_change_count)
}

/// Whether `object` is a front-face battlefield permanent named `name`
/// whose printed abilities apply.
fn active_named(state: &GameState, object: ObjectId, name: &str) -> bool {
    state.objects.try_get(object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && live.v4.face_index == 0
            && CARD_DEFS
                .get(live.card_def as usize)
                .is_some_and(|def| def.name == name && def.is_executable())
            && crate::continuous_characteristics_v1::printed_abilities_active(state, object)
    })
}

/// The battlefield permanents named `name` whose printed abilities apply,
/// optionally only those `controller` controls.
fn active_permanents<'a>(
    state: &'a GameState,
    name: &'a str,
    controller: Option<PlayerId>,
) -> impl Iterator<Item = ObjectId> + 'a {
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(move |player| state.players[player.index()].battlefield.iter().copied())
        .filter(move |&object| {
            active_named(state, object, name)
                && controller.is_none_or(|player| state.objects.get(object).controller == player)
        })
}

fn definition_name(state: &GameState, object: ObjectId) -> Option<&'static str> {
    let live = state.objects.try_get(object)?;
    CARD_DEFS.get(live.card_def as usize).map(|def| def.name)
}

/// A permanent card (110.4a): an artifact, creature, enchantment, land or
/// planeswalker card.
fn is_permanent_card(def: &CardDef) -> bool {
    [
        CardType::Artifact,
        CardType::Creature,
        CardType::Enchantment,
        CardType::Land,
        CardType::Planeswalker,
    ]
    .into_iter()
    .any(|card_type| def.has_type(card_type))
}

/// Whether `player` holds priority at sorcery speed (307.1).
fn sorcery_timing(state: &GameState, player: PlayerId) -> bool {
    state.priority_player == player
        && state.active_player == player
        && state.stack.is_empty()
        && matches!(state.step, Step::Main1 | Step::Main2)
        && state.engine.pending_cast.is_none()
        && state.engine.pending_activation.is_none()
        && state.engine.pending_effect.is_none()
}

// ---- Companions ----------------------------------------------------------------

/// Whether `deck` meets companion `companion`'s deck condition, or `None`
/// when `companion` is not a supported companion. Lurrus of the Dream-Den:
/// "Each permanent card in your starting deck has mana value 2 or less."
pub fn companion_condition_met(companion: u16, deck: &[u16]) -> Option<bool> {
    let def = CARD_DEFS.get(usize::from(companion))?;
    if !def.has_full_support() || def.is_token {
        return None;
    }
    match def.name {
        LURRUS => Some(deck.iter().all(|&id| {
            CARD_DEFS
                .get(usize::from(id))
                .is_some_and(|card| !is_permanent_card(card) || card.mana_value <= 2)
        })),
        // Yorion, Sky Nomad (wave E8a): "Your starting deck contains at
        // least twenty cards more than the minimum deck size", sixty for
        // these constructed formats.
        "Yorion, Sky Nomad" => Some(deck.len() >= 80),
        // Lutri, the Spellchaser (wave C4a): "Each nonland card in your
        // starting deck has a different name." Lands, however many, are free.
        "Lutri, the Spellchaser" => {
            let mut seen = std::collections::HashSet::new();
            Some(deck.iter().all(|&id| {
                CARD_DEFS
                    .get(usize::from(id))
                    .is_some_and(|card| card.is_land || seen.insert(card.name))
            }))
        }
        // Zirda, the Dawnwaker (wave C8c): "Each permanent card in your
        // starting deck has an activated ability."
        "Zirda, the Dawnwaker" => Some(crate::eternal_cube_c8c_v1::zirda_companion_condition_met(
            deck,
        )),
        _ => None,
    }
}

/// Puts each player's companion, if any, face up in exile before the game
/// begins.
pub fn add_companions(state: &mut GameState, companions: [Option<u16>; 2]) {
    for player in [PlayerId::P0, PlayerId::P1] {
        let Some(card_def) = companions[player.index()] else {
            continue;
        };
        let id = state.objects.push(GameObject {
            card_def,
            name: CARD_DEFS[usize::from(card_def)].object_name.into(),
            owner: player,
            controller: player,
            zone: Zone::Exile,
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: Default::default(),
            attachments: Vec::new(),
            v4: ObjectStateV4::from_card_def(card_def),
            spell_copy_origin: None,
            plotted_turn: None,
            zone_change_count: 0,
        });
        state.exile.push(id);
        lurrus_state(state).companions.push(CompanionV1 {
            player,
            card: ObjectLinkV4 {
                object: id,
                zone_change_count: 0,
            },
        });
    }
}

/// Whether `source` is a companion still waiting in exile.
pub(crate) fn is_companion_source(state: &GameState, source: ObjectId) -> bool {
    read_state(state).is_some_and(|lurrus| {
        lurrus.companions.iter().any(|companion| {
            companion.card.object == source && link_live_in(state, companion.card, Zone::Exile)
        })
    })
}

/// The companion `player` may put into their hand right now: "you may put
/// it into your hand from outside the game for {3} as a sorcery" (702.139c),
/// a special action offered as the card's ability 0.
pub(crate) fn companion_action(state: &GameState, player: PlayerId) -> Option<ObjectId> {
    let companion = read_state(state)?
        .companions
        .iter()
        .find(|companion| companion.player == player)?;
    (link_live_in(state, companion.card, Zone::Exile)
        && state.exile.contains(&companion.card.object)
        && state.objects.get(companion.card.object).owner == player
        && sorcery_timing(state, player)
        && crate::engine::can_pay_effect_mana(player, &[], 3, state))
    .then_some(companion.card.object)
}

/// Pays {3} and puts `player`'s companion into their hand. The card stays
/// known to the opponent, who saw it in exile. No stack, no priority pass.
pub(crate) fn put_companion_into_hand(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
) -> Result<(), String> {
    try_put_companion_into_hand(state, player, source).map_err(|stop| match stop {
        StopV1::Crossed(crossed) => {
            crossed.settle_at(state, source);
            crate::step_bound_v1::RECONSTRUCTION_CROSSED_V1.to_owned()
        }
        StopV1::Refused(reason) => reason,
    })
}

fn try_put_companion_into_hand(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
) -> Result<(), StopV1> {
    crossed_v1(state)?;
    if companion_action(state, player) != Some(source) {
        return Err("the companion special action is not available".into());
    }
    let paid = crate::engine::pay_effect_mana(player, &[], 3, state)?;
    if !paid {
        return Err("the companion's {3} is not payable".into());
    }
    event::try_propose_and_commit(state, ProposedEvent::zone_change(source, Zone::Hand))?;
    if state.objects.get(source).zone == Zone::Hand {
        // spellbench-public-reveal: hand card revealed by the card rules.
        state.reveal_distinct_hand_card(player.opponent(), player, source)?;
    }
    Ok(())
}

// ---- Lurrus of the Dream-Den -------------------------------------------------------

/// The Lurrus of the Dream-Den `holder` controls whose permission is unused
/// this turn.
fn unused_lurrus(state: &GameState, holder: PlayerId) -> Option<ObjectLinkV4> {
    let turn = state.turn_key_v1();
    active_permanents(state, LURRUS, Some(holder))
        .map(|object| live_link(state, object))
        .find(|link| {
            read_state(state).is_none_or(|lurrus| {
                !lurrus
                    .lurrus_casts
                    .iter()
                    .any(|cast| cast.lurrus == *link && cast.turn == turn)
            })
        })
}

/// Lurrus of the Dream-Den: "Once during each of your turns, you may cast a
/// permanent spell with mana value 2 or less from your graveyard." Whether
/// `holder` may cast the graveyard incarnation (`object`, `zone_change_count`)
/// this way. A card already cast this way this turn keeps its permission
/// while it is on the stack.
pub(crate) fn lurrus_permission(
    state: &GameState,
    object: ObjectId,
    holder: PlayerId,
    zone_change_count: u32,
) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    if !lurrus_card(state, object, holder) {
        return false;
    }
    let card = ObjectLinkV4 {
        object,
        zone_change_count,
    };
    let turn = state.turn_key_v1();
    if read_state(state).is_some_and(|lurrus| {
        lurrus
            .lurrus_casts
            .iter()
            .any(|cast| cast.card == card && cast.turn == turn)
    }) {
        return true;
    }
    let in_graveyard_or_announcing = (live.zone == Zone::Graveyard
        && live.zone_change_count == zone_change_count)
        || state.engine.pending_cast.as_ref().is_some_and(|pending| {
            pending.spell == object && pending.origin_zone == Zone::Graveyard
        });
    in_graveyard_or_announcing
        && state.active_player == holder
        && unused_lurrus(state, holder).is_some()
}

/// Whether `object` is a card Lurrus of the Dream-Den lets `holder` cast: a
/// nontoken permanent card with mana value 2 or less that `holder` owns.
fn lurrus_card(state: &GameState, object: ObjectId, holder: PlayerId) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    let Some(def) = CARD_DEFS.get(live.card_def as usize) else {
        return false;
    };
    live.owner == holder
        && !live.v4.is_token
        && live.spell_copy_origin.is_none()
        && !def.is_token
        && !def.is_land
        && is_permanent_card(def)
        && def.mana_value <= 2
}

/// Records the Lurrus permission a graveyard cast just used, unless another
/// permission (Case of the Uneaten Feast) covered it. Lurrus grants only a
/// permanent spell with mana value 2 or less in its controller's own turn, so
/// any other graveyard cast (retrace, or a cast in another player's turn) is
/// never charged to it.
pub(crate) fn note_graveyard_permission_cast(
    state: &mut GameState,
    spell: ObjectId,
    origin_zone_change_count: u32,
    controller: PlayerId,
) {
    if crate::standard_cards_v1::standard_graveyard_cast_granted(
        state,
        spell,
        controller,
        origin_zone_change_count,
    ) || crate::eternal_e5a_v1::permissions::will_permission(state, spell, controller)
        || state.active_player != controller
        || !lurrus_card(state, spell, controller)
    {
        return;
    }
    let card = ObjectLinkV4 {
        object: spell,
        zone_change_count: origin_zone_change_count,
    };
    let turn = state.turn_key_v1();
    if read_state(state).is_some_and(|lurrus| {
        lurrus
            .lurrus_casts
            .iter()
            .any(|cast| cast.card == card && cast.turn == turn)
    }) {
        return;
    }
    let Some(lurrus) = unused_lurrus(state, controller) else {
        return;
    };
    let casts = &mut lurrus_state(state).lurrus_casts;
    casts.retain(|cast| cast.turn == turn);
    casts.push(LurrusCastV1 { lurrus, turn, card });
}

// ---- Granted flashback and escape -------------------------------------------------

struct GrantedCosts {
    flashback: [CostComponent; 1],
    escape: [CostComponent; 2],
    escape_form1: Option<[CostComponent; 2]>,
}

/// Index-aligned with `CARD_DEFS`: the flashback cost "equal to its mana
/// cost" and Underworld Breach's escape cost "equal to the card's mana cost
/// plus exile three other cards from your graveyard".
fn granted_costs() -> &'static [GrantedCosts] {
    static TABLE: std::sync::OnceLock<Vec<GrantedCosts>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        CARD_DEFS
            .iter()
            .map(|def| {
                let escape_form1 = if !def.is_land
                    && !def.is_token
                    && !crate::eternal_sideboard_s1d_v1::statics::is_overload(def.name)
                {
                    def.adventure
                        .as_ref()
                        .map(|adventure| adventure.cost)
                        .or_else(|| def.omen.as_ref().map(|omen| omen.cost))
                        .map(|cost| {
                            [
                                CostComponent::Mana(cost),
                                CostComponent::ExileOtherCardsFromOwnGraveyard(3),
                            ]
                        })
                } else {
                    None
                };
                GrantedCosts {
                    flashback: [CostComponent::Mana(def.cost)],
                    escape: [
                        CostComponent::Mana(def.cost),
                        CostComponent::ExileOtherCardsFromOwnGraveyard(3),
                    ],
                    escape_form1,
                }
            })
            .collect()
    })
}

fn definition_index(definition: &CardDef) -> Option<usize> {
    CARD_DEFS
        .iter()
        .position(|candidate| std::ptr::eq(candidate, definition))
}

/// The flashback cost Snapcaster Mage gives an instant or sorcery card.
pub(crate) fn granted_flashback_cost(definition: &CardDef) -> Option<&'static [CostComponent]> {
    if !cfg!(feature = "eternal-fixtures")
        || !(definition.has_type(CardType::Instant) || definition.has_type(CardType::Sorcery))
    {
        return None;
    }
    let index = definition_index(definition)?;
    Some(granted_costs()[index].flashback.as_slice())
}

/// The escape cost Underworld Breach gives a nonland card.
pub(crate) fn granted_escape_cost(definition: &CardDef) -> Option<&'static [CostComponent]> {
    if !cfg!(feature = "eternal-fixtures") || definition.is_land || definition.is_token {
        return None;
    }
    let index = definition_index(definition)?;
    Some(granted_costs()[index].escape.as_slice())
}

/// The escape cost Underworld Breach gives a nonland card's second spell form
/// (Adventure, Split right half, or Omen; never Overload or Bestow).
pub(crate) fn granted_escape_cost_form1(definition: &CardDef) -> Option<&'static [CostComponent]> {
    if !cfg!(feature = "eternal-fixtures") || definition.is_land || definition.is_token {
        return None;
    }
    let index = definition_index(definition)?;
    granted_costs()[index]
        .escape_form1
        .as_ref()
        .map(|cost| cost.as_slice())
}

fn turn_grant_active(state: &GameState, grant: &TurnGrantV1) -> bool {
    grant.turn == state.turn_key_v1() && grant.active == state.active_player
}

/// Whether the graveyard incarnation (`object`, `zone_change_count`) has
/// flashback granted by Snapcaster Mage this turn.
pub(crate) fn flashback_granted(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
) -> bool {
    let card = ObjectLinkV4 {
        object,
        zone_change_count,
    };
    read_state(state).is_some_and(|lurrus| {
        lurrus
            .flashback_grants
            .iter()
            .any(|grant| grant.card == card && turn_grant_active(state, grant))
    })
}

/// Whether the graveyard incarnation (`object`, `zone_change_count`) has
/// the escape Underworld Breach grants: "Each nonland card in your
/// graveyard has escape." A spell announced through it keeps it.
pub(crate) fn escape_granted(state: &GameState, object: ObjectId, zone_change_count: u32) -> bool {
    let card = ObjectLinkV4 {
        object,
        zone_change_count,
    };
    if read_state(state).is_some_and(|lurrus| lurrus.breach_escapes.contains(&card)) {
        return true;
    }
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    live.zone == Zone::Graveyard
        && live.zone_change_count == zone_change_count
        && !live.v4.is_token
        && live.spell_copy_origin.is_none()
        && CARD_DEFS
            .get(live.card_def as usize)
            .is_some_and(|def| granted_escape_cost(def).is_some())
        && active_permanents(state, UNDERWORLD_BREACH, Some(live.owner))
            .next()
            .is_some()
}

/// Records a spell announced through Underworld Breach's escape.
pub(crate) fn note_breach_escape(state: &mut GameState, object: ObjectId, zone_change_count: u32) {
    let card = ObjectLinkV4 {
        object,
        zone_change_count,
    };
    let escapes = &mut lurrus_state(state).breach_escapes;
    if !escapes.contains(&card) {
        escapes.push(card);
    }
}

// ---- Spells --------------------------------------------------------------------------

/// Demonic Tutor: "Search your library for a card, put that card into your
/// hand, then shuffle." Hidden from the opponent.
pub fn demonic_tutor() -> EffectOp {
    EffectOp::SearchLibraryToHand {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::AnyCard,
    }
}

/// Merchant Scroll: "Search your library for a blue instant card, reveal
/// that card, put it into your hand, then shuffle."
pub fn merchant_scroll() -> EffectOp {
    EffectOp::SearchLibraryToHand {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::BlueInstantV1,
    }
}

fn look_top_pick(count: u8, pick: u8) -> EffectOp {
    EffectOp::LookTopPickToHandBottomRest {
        player: PlayerRef::Controller,
        count: LibraryLookCount::Fixed(count),
        pick,
        choose_rest_order: true,
    }
}

/// Flow State: "Look at the top three cards of your library. Put one of
/// them into your hand and the rest on the bottom of your library in any
/// order. If there is an instant card and a sorcery card in your graveyard,
/// instead put two of them into your hand and the rest on the bottom of
/// your library in any order."
pub fn flow_state() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::And(
            Box::new(EffectCond::ControllerGraveyardHasType(CardType::Instant)),
            Box::new(EffectCond::ControllerGraveyardHasType(CardType::Sorcery)),
        ),
        then: Box::new(look_top_pick(3, 2)),
        else_: Box::new(look_top_pick(3, 1)),
    }
}

/// Dig Through Time: "Look at the top seven cards of your library. Put two
/// of them into your hand and the rest on the bottom of your library in any
/// order." Delve is the card's own `CardDef::delve`.
pub fn dig_through_time() -> EffectOp {
    look_top_pick(7, 2)
}

/// Force of Negation: "Counter target noncreature spell. If that spell is
/// countered this way, exile it instead of putting it into its owner's
/// graveyard." Its alternative cost is the card's own `CardDef::alt_cost`.
pub fn force_of_negation() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::TargetSpellCanBeCountered(0),
        then: Box::new(EffectOp::MoveObject {
            object: ObjectRef::Target(0),
            to_zone: Zone::Exile,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

/// Gitaxian Probe: "Look at target player's hand. Draw a card."
pub fn gitaxian_probe() -> EffectOp {
    EffectOp::Sequence(vec![
        lurrus(LurrusOpV1::LookAtTargetHandV1),
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

/// Swords to Plowshares: "Exile target creature. Its controller gains life
/// equal to its power."
pub fn swords_to_plowshares() -> EffectOp {
    lurrus(LurrusOpV1::ExileTargetCreatureGainPowerV1)
}

/// Prismatic Ending: "Converge -- Exile target nonland permanent if its
/// mana value is less than or equal to the number of colors of mana spent
/// to cast this spell."
pub fn prismatic_ending() -> EffectOp {
    lurrus(LurrusOpV1::ConvergeExileTargetV1)
}

/// Brain Freeze: "Target player mills three cards." Storm is its cast
/// trigger (`eternal_cards_v1::e3`).
pub fn brain_freeze() -> EffectOp {
    EffectOp::MillCards {
        player: PlayerRef::Target(0),
        count: 3,
    }
}

/// Mana Drain: "Counter target spell. At the beginning of your next main
/// phase, add an amount of {C} equal to that spell's mana value." The mana
/// comes even if the spell can't be countered (XMage).
pub fn mana_drain() -> EffectOp {
    lurrus(LurrusOpV1::ManaDrainV1)
}

/// Forth Eorlingas!: "Create X 2/2 red Human Knight creature tokens with
/// trample and haste. Whenever one or more creatures you control deal
/// combat damage to one or more players this turn, you become the monarch."
pub fn forth_eorlingas() -> EffectOp {
    lurrus(LurrusOpV1::ForthEorlingasV1 {
        token_def: crate::card_def::card_id_by_name("Human Knight Token")
            .expect("Human Knight Token in CARD_DEFS"),
    })
}

/// Flame of Anor's modes: "Target player draws two cards.", "Destroy
/// target artifact." and "Flame of Anor deals 5 damage to target
/// creature." Modes 3 to 5 are the pairs a Wizard's controller may choose
/// (`spell_mode_allowed`).
fn flame(
    draw: Option<u8>,
    artifact: Option<u8>,
    creature: Option<u8>,
    spec: TargetSpec,
) -> EffectOp {
    lurrus(LurrusOpV1::FlameOfAnorV1 {
        draw,
        artifact,
        creature,
        spec,
    })
}

pub fn flame_of_anor_draw() -> EffectOp {
    flame(Some(0), None, None, TargetSpec::AnyPlayer)
}

pub fn flame_of_anor_artifact() -> EffectOp {
    flame(None, Some(0), None, TargetSpec::ArtifactPermanent)
}

pub fn flame_of_anor_creature() -> EffectOp {
    flame(None, None, Some(0), TargetSpec::Creature)
}

pub fn flame_of_anor_draw_artifact() -> EffectOp {
    flame(
        Some(0),
        Some(1),
        None,
        TargetSpec::StandardV1(StandardTargetV1::PlayerThenArtifactV1),
    )
}

pub fn flame_of_anor_draw_creature() -> EffectOp {
    flame(
        Some(0),
        None,
        Some(1),
        TargetSpec::StandardV1(StandardTargetV1::PlayerThenCreatureV1),
    )
}

pub fn flame_of_anor_artifact_creature() -> EffectOp {
    flame(
        None,
        Some(0),
        Some(1),
        TargetSpec::StandardV1(StandardTargetV1::ArtifactThenCreatureV1),
    )
}

pub(crate) fn flame_draw_target(
    state: &GameState,
    ctx: &ExecCtx,
    slot: u8,
    spec: TargetSpec,
) -> Option<PlayerId> {
    let index = usize::from(slot);
    let Some(&Target::Player(player)) = ctx.targets.get(index) else {
        return None;
    };
    (ctx.target_incarnation_matches(index, state)
        && crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            spec,
            &ctx.targets,
            index,
        ))
    .then_some(player)
}

/// The selected nondraw modes resolve in printed order after the draw mode.
pub(crate) fn finish_flame_of_anor(
    state: &mut GameState,
    ctx: &ExecCtx,
    artifact: Option<u8>,
    creature: Option<u8>,
    spec: TargetSpec,
) -> ChargeV1 {
    if let Some(slot) = artifact {
        if legal_object_target(ctx, state, usize::from(slot), spec).is_some() {
            crate::effect::try_execute_v1(
                &EffectOp::DestroyObject {
                    object: ObjectRef::Target(slot),
                },
                ctx,
                state,
            )?;
        }
    }
    if let Some(slot) = creature {
        #[cfg(test)]
        crate::step_bound_v1::late_writes_v1::note_if_crossed(
            state,
            "Flame of Anor creature target",
        );
        if legal_object_target(ctx, state, usize::from(slot), spec).is_some() {
            crate::effect::try_execute_v1(
                &EffectOp::DealDamage {
                    target: crate::effect::TargetRef::Target(slot),
                    amount: 5,
                },
                ctx,
                state,
            )?;
        }
    }
    Ok(())
}

/// Flame of Anor: "Choose one. If you control a Wizard as you cast this
/// spell, you may choose two instead." Whether `controller` may choose
/// printed form `mode` of the card named `name`.
pub(crate) fn spell_mode_allowed(
    state: &GameState,
    name: &str,
    mode: u8,
    controller: PlayerId,
) -> bool {
    name != FLAME_OF_ANOR
        || mode < 3
        || state.players[controller.index()]
            .battlefield
            .iter()
            .any(|&object| {
                state.objects.get(object).controller == controller
                    && crate::engine::has_effective_subtype(state, object, Subtype::Wizard)
            })
}

// ---- Activated ability programs ------------------------------------------------------

/// Soul-Guide Lantern: "Exile each opponent's graveyard."
pub fn exile_opponents_graveyard() -> EffectOp {
    EffectOp::ExilePlayersGraveyard {
        player: PlayerRef::Opponent,
    }
}

/// Psychic Frog: "This creature gains flying until end of turn."
pub fn psychic_frog_flying() -> EffectOp {
    lurrus(LurrusOpV1::SourceGainsFlyingV1)
}

/// The companion special action's printed slot. The engine performs it as a
/// special action (`put_companion_into_hand`) and never puts this program
/// on the stack.
pub fn companion_to_hand() -> EffectOp {
    EffectOp::Sequence(Vec::new())
}

// ---- Triggered abilities ------------------------------------------------------------

const fn trigger(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

const fn lurrus_trigger(
    condition: LurrusTriggerV1,
    effect: fn() -> EffectOp,
) -> TriggeredAbilityDef {
    trigger(
        TriggerCondition::StandardV1(crate::standard_cards_v1::StandardTriggerV1::EternalV1(
            crate::eternal_cards_v1::EternalTriggerV1::LurrusV1(condition),
        )),
        effect,
    )
}

/// Offspring {4}: "When this creature enters, if its offspring cost was
/// paid, create a 1/1 token copy of it."
fn thundertrap_offspring() -> EffectOp {
    EffectOp::Conditional {
        cond: EffectCond::WasKicked,
        then: Box::new(EffectOp::CreateToken {
            token_def: crate::card_def::card_id_by_name(THUNDERTRAP_TOKEN)
                .expect("Thundertrap Trainer Offspring Token in CARD_DEFS"),
            controller: PlayerRef::Controller,
        }),
        else_: Box::new(EffectOp::Sequence(Vec::new())),
    }
}

/// Thundertrap Trainer: "When this creature enters, look at the top four
/// cards of your library. You may reveal a noncreature, nonland card from
/// among them and put it into your hand. Put the rest on the bottom of your
/// library in a random order."
fn thundertrap_look() -> EffectOp {
    EffectOp::LookTopSelectV1 {
        player: PlayerRef::Controller,
        count: LibraryLookCount::Fixed(4),
        rule: LibraryPickRule {
            pick: 1,
            choose_rest_order: false,
            selection: Some(LibraryPickSelectionV1 {
                without_mana_cost: crate::engine::FreeCastV1(false),
                filter: LibraryPickFilterV1::NoncreatureNonlandV1,
                optional: true,
                destination: Zone::Hand,
                reveal_selected: true,
            }),
        },
        pick_x: false,
    }
}

/// Snapcaster Mage: "When this creature enters, target instant or sorcery
/// card in your graveyard gains flashback until end of turn. The flashback
/// cost is equal to its mana cost."
fn snapcaster_grant() -> EffectOp {
    lurrus(LurrusOpV1::GrantFlashbackV1)
}

/// Portable Hole: "When this artifact enters, exile target nonland
/// permanent an opponent controls with mana value 2 or less until this
/// artifact leaves the battlefield."
fn portable_hole_exile() -> EffectOp {
    EffectOp::ExileTargetLinkedToSource {
        object: ObjectRef::Target(0),
    }
}

/// Soul-Guide Lantern: "When this artifact enters, exile target card from a
/// graveyard."
fn lantern_exile() -> EffectOp {
    EffectOp::MoveAllTargets {
        to_zone: Zone::Exile,
    }
}

/// Underworld Breach: "At the beginning of the end step, sacrifice this
/// enchantment."
fn breach_sacrifice() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        crate::eternal_cards_v1::EternalOpV1::SacrificeSourceV1,
    ))
}

const THUNDERTRAP_TRIGGERS: [TriggeredAbilityDef; 2] = [
    TriggeredAbilityDef {
        intervening_if_kicked: true,
        ..trigger(TriggerCondition::Etb, thundertrap_offspring)
    },
    trigger(TriggerCondition::Etb, thundertrap_look),
];
const SNAPCASTER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, snapcaster_grant)];
const PORTABLE_HOLE_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, portable_hole_exile)];
const LANTERN_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, lantern_exile)];
const BREACH_TRIGGERS: [TriggeredAbilityDef; 1] = [lurrus_trigger(
    LurrusTriggerV1::BeginningOfEachEndStepV1,
    breach_sacrifice,
)];

/// Triggered abilities of this module's cards.
pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        THUNDERTRAP_TRAINER | THUNDERTRAP_TOKEN => &THUNDERTRAP_TRIGGERS,
        SNAPCASTER_MAGE => &SNAPCASTER_TRIGGERS,
        PORTABLE_HOLE => &PORTABLE_HOLE_TRIGGERS,
        SOUL_GUIDE_LANTERN => &LANTERN_TRIGGERS,
        UNDERWORLD_BREACH => &BREACH_TRIGGERS,
        // Waves E5a and E5b own disjoint card names.
        _ => match crate::eternal_e5a_v1::triggers_for(name) {
            [] => crate::eternal_legacy_e5b_v1::triggers_for(name),
            e5a => e5a,
        },
    }
}

fn own_trigger_effect(name: &str, effect: &EffectOp) -> bool {
    triggers_for(name)
        .iter()
        .any(|trigger| (trigger.effect)() == *effect)
        || delayed_effect_matches(name, effect)
}

/// Target specs of this module's triggered abilities, per ability.
pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    // `triggers_for` falls through to waves E5a and E5b, so they answer first.
    if let Some(spec) = crate::eternal_e5a_v1::trigger_target_spec(name, effect)
        .or_else(|| crate::eternal_legacy_e5b_v1::trigger_target_spec(name, effect))
    {
        return Some(spec);
    }
    if !own_trigger_effect(name, effect) {
        return None;
    }
    Some(
        if name == SNAPCASTER_MAGE && *effect == snapcaster_grant() {
            TargetSpec::StandardV1(StandardTargetV1::InstantOrSorceryCardInOwnGraveyard)
        } else if name == PORTABLE_HOLE && *effect == portable_hole_exile() {
            TargetSpec::StandardV1(StandardTargetV1::OpponentNonlandPermanentManaValueAtMost(2))
        } else if name == SOUL_GUIDE_LANTERN && *effect == lantern_exile() {
            TargetSpec::StandardV1(StandardTargetV1::CardInAGraveyard)
        } else {
            TargetSpec::None
        },
    )
}

/// Queued and delayed triggers owned by this module's cards.
pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    match name {
        PSYCHIC_FROG => *effect == lurrus(LurrusOpV1::FrogDrawV1),
        MANA_DRAIN => matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(
                crate::eternal_cards_v1::EternalOpV1::LurrusV1(LurrusOpV1::AddColorlessV1 { .. })
            ))
        ),
        FORTH_EORLINGAS => *effect == lurrus(LurrusOpV1::BecomeMonarchV1),
        _ => {
            crate::eternal_e5a_v1::delayed_effect_matches(name, effect)
                || crate::eternal_legacy_e5b_v1::delayed_effect_matches(name, effect)
        }
    }
}

pub(crate) fn trigger_matches(
    condition: LurrusTriggerV1,
    events: &[CommittedEvent],
    index: usize,
    _source: ObjectId,
    _state: &GameState,
) -> bool {
    match condition {
        LurrusTriggerV1::BeginningOfEachEndStepV1 => {
            matches!(events[index], CommittedEvent::BeginningEndStep { .. })
        }
    }
}

/// The source contract of a delayed trigger created by a resolving spell
/// (Mana Drain, Forth Eorlingas!). An ability's source contract can't name
/// the stack, so the trigger is bound to the card's current incarnation
/// when it triggers, after the spell has left the stack.
fn spell_delayed_source(
    state: &GameState,
    recorded: AbilitySourceContractV4,
    controller: PlayerId,
) -> Option<AbilitySourceContractV4> {
    let live = state.objects.try_get(recorded.source)?;
    if live.zone == Zone::Stack
        || live.card_def != recorded.card_def
        || live.owner != recorded.owner
        || live.zone_change_count < recorded.zone_change_count
    {
        return None;
    }
    let mut contract = AbilitySourceContractV4::capture(state, recorded.source);
    contract.controller = controller;
    Some(contract)
}

fn queue_trigger(
    state: &mut GameState,
    source: AbilitySourceContractV4,
    controller: PlayerId,
    op: LurrusOpV1,
) {
    lurrus_state(state).queued_triggers.push(QueuedTriggerV1 {
        source,
        controller,
        op,
    });
}

/// The triggers this collection puts on the stack that no printed trigger
/// condition matches.
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    _events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return Vec::new();
    };
    if eternal.lurrus.queued_triggers.is_empty() {
        return Vec::new();
    }
    std::mem::take(&mut eternal.lurrus.queued_triggers)
        .into_iter()
        .map(|queued| {
            crate::eternal_cards_v1::delayed_trigger(
                queued.source,
                queued.controller,
                lurrus(queued.op),
            )
        })
        .collect()
}

/// A combat damage batch was dealt (`engine::deal_combat_damage`): Psychic
/// Frog's "Whenever this creature deals combat damage to a player or
/// planeswalker, draw a card." and Forth Eorlingas!'s monarch trigger.
pub(crate) fn note_combat_damage(state: &mut GameState, events: &[CommittedEvent]) {
    if crossed_v1(state).is_err() {
        return;
    }
    let mut frogs: Vec<ObjectId> = Vec::new();
    let mut damaged_players_by: Vec<PlayerId> = Vec::new();
    for event in events {
        match *event {
            CommittedEvent::Damage {
                source,
                target,
                amount,
            } if amount > 0 => {
                let to_player_or_planeswalker = match target {
                    Target::Player(_) => true,
                    Target::Object(object) => {
                        crate::engine::object_has_type(state, object, CardType::Planeswalker)
                    }
                    Target::StackItem(_) => false,
                };
                if to_player_or_planeswalker
                    && definition_name(state, source) == Some(PSYCHIC_FROG)
                    && !frogs.contains(&source)
                {
                    frogs.push(source);
                }
            }
            CommittedEvent::CombatDamageToPlayer { source, amount, .. } if amount > 0 => {
                if let Some(live) = state.objects.try_get(source) {
                    if !damaged_players_by.contains(&live.controller) {
                        damaged_players_by.push(live.controller);
                    }
                }
            }
            _ => {}
        }
    }
    for frog in frogs {
        let live = state.objects.get(frog);
        let controller = live.controller;
        let printed = live.v4.face_index == 0
            && (live.zone != Zone::Battlefield
                || crate::continuous_characteristics_v1::printed_abilities_active(state, frog));
        if !printed {
            continue;
        }
        let source = AbilitySourceContractV4::capture(state, frog);
        queue_trigger(state, source, controller, LurrusOpV1::FrogDrawV1);
    }
    let turn = state.turn_key_v1();
    let active = state.active_player;
    let watches = read_state(state)
        .map(|lurrus| {
            lurrus
                .monarch_watches
                .iter()
                .copied()
                .filter(|watch| {
                    watch.turn == turn
                        && watch.active == active
                        && damaged_players_by.contains(&watch.controller)
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for watch in watches {
        if let Some(source) = spell_delayed_source(state, watch.source, watch.controller) {
            queue_trigger(state, source, watch.controller, LurrusOpV1::BecomeMonarchV1);
        }
    }
}

/// A main phase began for the active player: Mana Drain's delayed triggers
/// for that player, and Static Prison's first-main-phase trigger.
pub(crate) fn begin_main_phase(state: &mut GameState) -> Vec<PendingTrigger> {
    let mut triggers = crate::eternal_legacy_e5b_v1::begin_main_phase(state);
    triggers.extend(mana_drains_due(state));
    // Carpet of Flowers (sideboard wave S1a).
    triggers.extend(crate::eternal_sideboard_s1a_v1::begin_main_phase(state));
    // Coalition Relic (Vintage Cube wave C2c).
    triggers.extend(crate::eternal_cube_c2c_v1::begin_main_phase(state));
    triggers
}

fn mana_drains_due(state: &mut GameState) -> Vec<PendingTrigger> {
    let player = state.active_player;
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return Vec::new();
    };
    if eternal.lurrus.mana_drains.is_empty() {
        return Vec::new();
    }
    let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut eternal.lurrus.mana_drains)
        .into_iter()
        .partition(|drain| drain.controller == player);
    eternal.lurrus.mana_drains = rest;
    for drain in due {
        if let Some(source) = spell_delayed_source(state, drain.source, drain.controller) {
            queue_trigger(
                state,
                source,
                drain.controller,
                LurrusOpV1::AddColorlessV1 {
                    amount: drain.amount,
                },
            );
        }
    }
    // A main phase begins without trigger events, so the event-driven
    // collection would not pick these up: they go straight to the pending
    // triggers.
    delayed_triggers(state, &[])
}

/// The beginning of `active`'s turn ends this module's turn-bound records.
/// Lurrus' graveyard casts carry only the turn key, which both turns of a
/// round share, so a new turn ends them all.
pub(crate) fn begin_turn(state: &mut GameState, active: PlayerId) {
    let turn = state.turn_key_v1();
    if let Some(eternal) = state.eternal_v1.as_mut() {
        let lurrus = &mut eternal.lurrus;
        lurrus
            .flashback_grants
            .retain(|grant| grant.turn == turn && grant.active == active);
        lurrus
            .monarch_watches
            .retain(|watch| watch.turn == turn && watch.active == active);
        lurrus.lurrus_casts.clear();
    }
}

// ---- Statics -----------------------------------------------------------------------

/// Hexing Squelcher: "Spells you control can't be countered."
pub(crate) fn spell_cannot_be_countered(state: &GameState, object: ObjectId) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    live.zone == Zone::Stack
        && active_permanents(state, HEXING_SQUELCHER, Some(live.controller))
            .next()
            .is_some()
}

/// Hexing Squelcher: 'Other creatures you control have "Ward--Pay 2
/// life."' One ward ability per Squelcher granting it to `object`, unless a
/// later effect removed the abilities of `object`.
pub(crate) fn granted_life_wards(state: &GameState, object: ObjectId) -> usize {
    let Some(live) = state.objects.try_get(object) else {
        return 0;
    };
    if live.zone != Zone::Battlefield
        || !crate::engine::object_has_type(state, object, CardType::Creature)
    {
        return 0;
    }
    active_permanents(state, HEXING_SQUELCHER, Some(live.controller))
        .filter(|&squelcher| {
            squelcher != object
                && crate::continuous_characteristics_v1::granted_ward_survives(
                    state, object, squelcher,
                )
        })
        .count()
}

/// Whether a life ward waiting on the stack could come from a Hexing
/// Squelcher. The ward doesn't need its Squelcher any more (113.7a), so one in
/// any zone counts, and so does a permanent that was one before a copy effect
/// changed it. A hidden zone can hold the only one, but in a real game the
/// ward itself already shows that a Squelcher was on the battlefield.
pub(crate) fn life_ward_grant_exists(state: &GameState) -> bool {
    let is_squelcher = |card_def: u16| {
        CARD_DEFS
            .get(usize::from(card_def))
            .is_some_and(|def| def.name == HEXING_SQUELCHER)
    };
    state
        .objects
        .iter()
        .any(|(_, live)| is_squelcher(live.card_def))
        || state.standard_v1.as_ref().is_some_and(|standard| {
            standard
                .saved_copy_printings_v1()
                .any(|(_, _, printing)| is_squelcher(printing))
        })
}

/// Null Rod: "Activated abilities of artifacts can't be activated."
pub(crate) fn activations_prohibited(state: &GameState, object: ObjectId) -> bool {
    state
        .objects
        .try_get(object)
        .is_some_and(|live| live.zone == Zone::Battlefield)
        && crate::engine::object_has_type(state, object, CardType::Artifact)
        && (active_permanents(state, NULL_ROD, None).next().is_some()
            // Stony Silence (wave S1b) says the same of artifacts.
            || active_permanents(
                state,
                crate::eternal_sideboard_s1b_v1::STONY_SILENCE,
                None,
            )
            .next()
            .is_some())
}

/// Pithing Needle: "Activated abilities of sources with the chosen name
/// can't be activated unless they're mana abilities." Whether a non-mana
/// ability of `source` may be activated.
pub(crate) fn activation_allowed(state: &GameState, source: ObjectId) -> bool {
    let Some(lurrus) = read_state(state) else {
        return true;
    };
    if lurrus.needle_names.is_empty() {
        return true;
    }
    let name = crate::engine::effective_name(state, source);
    !lurrus.needle_names.iter().any(|(needle, named)| {
        link_live_in(state, *needle, Zone::Battlefield)
            && active_named(state, needle.object, PITHING_NEEDLE)
            // A saved name that no card has stops nothing.
            && named.name() == Some(name)
    })
}

/// Mox Opal: "Metalcraft -- {T}: Add one mana of any color. Activate only
/// if you control three or more artifacts."
pub(crate) fn mana_abilities_active(
    state: &GameState,
    object: ObjectId,
    name: &str,
) -> Option<bool> {
    if name != MOX_OPAL {
        // The modal double-faced cards' land faces (wave E9b).
        return crate::eternal_e9b_v1::mana_abilities_active(state, object, name);
    }
    let controller = state.objects.get(object).controller;
    let artifacts = state.players[controller.index()]
        .battlefield
        .iter()
        .filter(|&&permanent| {
            state.objects.get(permanent).controller == controller
                && crate::engine::object_has_type(state, permanent, CardType::Artifact)
        })
        .count();
    Some(artifacts >= 3)
}

/// Records how many colors of mana were spent to cast `spell`: Prismatic
/// Ending's converge, the sunburst of Engineered Explosives and Pentad Prism,
/// and Phyrexian Metamorph, which may enter as a copy of a sunburst artifact.
pub(crate) fn note_colors_spent(state: &mut GameState, spell: ObjectId, colors: u8) {
    let name = definition_name(state, spell);
    let converge = cfg!(feature = "popular-202612-fixtures") && name == Some("Together as One");
    if !converge
        && !matches!(
            name,
            Some(
                PRISMATIC_ENDING | "Engineered Explosives" | "Pentad Prism" | "Phyrexian Metamorph"
            )
        )
    {
        return;
    }
    let link = live_link(state, spell);
    let on_stack = state
        .stack
        .iter()
        .map(|item| item.source)
        .collect::<Vec<_>>();
    let records = &mut lurrus_state(state).colors_spent;
    records.retain(|(record, _)| record.object != spell && on_stack.contains(&record.object));
    records.push((link, colors));
}

/// The colors of mana spent to cast `spell` (Engineered Explosives'
/// sunburst).
pub(crate) fn colors_spent_on(state: &GameState, spell: ObjectId) -> u8 {
    colors_spent(state, spell)
}

fn colors_spent(state: &GameState, spell: ObjectId) -> u8 {
    let Some(live) = state.objects.try_get(spell) else {
        return 0;
    };
    read_state(state)
        .and_then(|lurrus| {
            lurrus.colors_spent.iter().find(|(record, _)| {
                record.object == spell && record.zone_change_count == live.zone_change_count
            })
        })
        .map_or(0, |(_, colors)| *colors)
}

// ---- Pithing Needle's name ------------------------------------------------------------

/// The front names `player` may choose for a Pithing Needle: the names of
/// the objects visible to them, as definition ids in ascending order, one
/// per name. Visible objects are those on the battlefield, in graveyards,
/// in exile, on the stack and in `player`'s hand. Naming a card nobody can
/// see would have no effect this game, so the choice is limited to these
/// (a documented simplification of "choose a card name").
pub fn needle_name_options(state: &GameState, player: PlayerId) -> Vec<u16> {
    let mut options: Vec<u16> = Vec::new();
    let mut names: Vec<&str> = Vec::new();
    for object in visible_objects(state, player) {
        let name = CARD_DEFS[usize::from(object.card_def)].object_name;
        // A face-up copy of a face-down creature has no name either.
        let nameless = name.is_empty() || crate::copy_entry_v1::is_face_down_form(object.card_def);
        if nameless || names.contains(&name) {
            continue;
        }
        names.push(name);
        options.push(object.card_def);
    }
    options.sort_unstable();
    options
}

/// Every name `player` may choose for a Pithing Needle, in menu order: the
/// front names, then the back names of the double-faced cards among the same
/// objects that are in a public zone, by ascending definition id. A player may
/// choose the name of either face, and naming one doesn't name the other
/// (201.4). The back names come last, so each front name keeps its place in
/// the menu. A card in `player`'s hand adds no back name, because the length
/// of the menu would then tell that the hand holds a double-faced card.
pub fn needle_menu(state: &GameState, player: PlayerId) -> Vec<ChosenCardNameV1> {
    let mut menu: Vec<ChosenCardNameV1> = needle_name_options(state, player)
        .into_iter()
        .map(ChosenCardNameV1::Front)
        .collect();
    let mut names: Vec<&str> = menu.iter().filter_map(|option| option.name()).collect();
    let mut backs: Vec<u16> = visible_objects(state, player)
        .into_iter()
        .filter(|object| {
            matches!(
                object.zone,
                Zone::Battlefield | Zone::Graveyard | Zone::Exile | Zone::Stack
            )
        })
        .map(|object| object.card_def)
        .collect();
    backs.sort_unstable();
    for back in backs {
        // A token's name isn't a card name.
        if CARD_DEFS[usize::from(back)].is_token {
            continue;
        }
        let option = ChosenCardNameV1::Back { back };
        if let Some(name) = option.name().filter(|name| !names.contains(name)) {
            names.push(name);
            menu.push(option);
        }
    }
    menu
}

/// The objects `player` can see, as [`needle_name_options`] describes them,
/// except those without a registered definition. An object can come twice.
fn visible_objects(state: &GameState, player: PlayerId) -> Vec<&GameObject> {
    let mut objects: Vec<ObjectId> = Vec::new();
    for seat in [PlayerId::P0, PlayerId::P1] {
        objects.extend(state.players[seat.index()].battlefield.iter().copied());
        objects.extend(state.players[seat.index()].graveyard.iter().copied());
    }
    objects.extend(state.exile.iter().copied());
    objects.extend(state.stack.iter().map(|item| item.source));
    objects.extend(state.players[player.index()].hand.iter().copied());
    objects
        .into_iter()
        .filter_map(|object| state.objects.try_get(object))
        .filter(|live| live.v4.face_down_v1.is_none())
        .filter(|live| usize::from(live.card_def) < CARD_DEFS.len())
        .collect()
}

/// The Pithing Needle that just entered and has not chosen a name.
pub(crate) fn needle_needing_name(state: &GameState) -> Option<ObjectId> {
    let id = crate::card_def::card_id_by_name(PITHING_NEEDLE)?;
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
        .find(|&object| {
            let live = state.objects.get(object);
            live.card_def == id
                && live.v4.face_index == 0
                && !read_state(state).is_some_and(|lurrus| {
                    lurrus
                        .needle_names
                        .iter()
                        .any(|(needle, _)| *needle == live_link(state, object))
                })
        })
}

/// "As this artifact enters, choose a card name": the pending choice, as an
/// option per name in [`needle_menu`].
pub(crate) fn entry_choice_decision(state: &GameState) -> Option<crate::engine::Decision> {
    let needle = needle_needing_name(state)?;
    let player = state.objects.get(needle).controller;
    Some(crate::engine::Decision::ChooseEffectOption {
        player,
        source: needle,
        option_count: u16::try_from(needle_menu(state, player).len())
            .unwrap_or(u16::MAX)
            .max(1),
    })
}

/// Answers the pending Pithing Needle name choice. `Ok(false)` when no
/// Needle is choosing.
pub(crate) fn answer_entry_choice(state: &mut GameState, option: u16) -> Result<bool, String> {
    let Some(needle) = needle_needing_name(state) else {
        return Ok(false);
    };
    let player = state.objects.get(needle).controller;
    let named = needle_menu(state, player)
        .get(usize::from(option))
        .copied()
        .or_else(|| {
            (option == 0).then(|| ChosenCardNameV1::Front(state.objects.get(needle).card_def))
        })
        .ok_or("card name option is out of range")?;
    let link = live_link(state, needle);
    let names = &mut lurrus_state(state).needle_names;
    names.retain(|(host, _)| host.object != needle);
    names.push((link, named));
    Ok(true)
}

/// The definition whose front name a Pithing Needle chose. `None` if it chose
/// a back face's name.
pub fn needle_name(state: &GameState, needle: ObjectId) -> Option<u16> {
    let link = live_link(state, needle);
    read_state(state)?
        .needle_names
        .iter()
        .find(|(host, _)| *host == link)
        .and_then(|(_, named)| named.front())
}

// ---- Execution ----------------------------------------------------------------------

/// Target `index`, if it is an object still legal for the resolving spell
/// or ability under `spec`.
fn legal_object_target(
    ctx: &ExecCtx,
    state: &GameState,
    index: usize,
    spec: TargetSpec,
) -> Option<ObjectId> {
    let Some(Target::Object(object)) = ctx.targets.get(index).copied() else {
        return None;
    };
    (ctx.target_incarnation_matches(index, state)
        && state.objects.get(object).zone == Zone::Battlefield
        && crate::engine::effect_target_is_legal(
            state,
            ctx.source,
            ctx.controller,
            spec,
            &ctx.targets,
            index,
        ))
    .then_some(object)
}

/// The resolving ability's source, if it is still the incarnation that
/// created the ability, on the battlefield.
fn live_ability_source(ctx: &ExecCtx, state: &GameState) -> Option<ObjectId> {
    let contract = ctx.ability_source_contract?;
    let live = state.objects.try_get(contract.source)?;
    (live.zone == Zone::Battlefield && live.zone_change_count == contract.zone_change_count)
        .then_some(contract.source)
}

fn exile_creature_and_gain_life(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    crossed_v1(state)?;
    let Some(object) = legal_object_target(ctx, state, 0, TargetSpec::Creature) else {
        return Ok(());
    };
    let controller = state.objects.get(object).controller;
    let power = crate::engine::effective_power(state, object);
    event::try_propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile))?;
    if power > 0 {
        event::try_propose_and_commit(state, ProposedEvent::life_gain(controller, power))?;
    }
    Ok(())
}

pub(crate) fn execute(op: &LurrusOpV1, ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    match op {
        LurrusOpV1::LookAtTargetHandV1 => {
            let Some(Target::Player(player)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            if player == ctx.controller || !ctx.target_incarnation_matches(0, state) {
                return Ok(());
            }
            for card in state.players[player.index()].hand.clone() {
                // spellbench-reviewed-look: the card rules let a player look at the other hand.
                // Round 22: a crossing string arrives latched (the guard).
                if crate::step_bound_v1::is_err_latched_v1(
                    state.reveal_distinct_hand_card(ctx.controller, player, card),
                    state,
                ) {
                    halt(state, ctx.source);
                    return crossed_v1(state);
                }
            }
        }
        LurrusOpV1::ExileTargetCreatureGainPowerV1 => {
            if let Err(crossed) = exile_creature_and_gain_life(ctx, state) {
                crossed.settle_at(state, ctx.source);
            }
        }
        LurrusOpV1::FlameOfAnorV1 {
            draw,
            artifact,
            creature,
            spec,
        } => {
            // Each chosen mode acts on its own target if that target is
            // still legal (608.2b); the others still happen.
            if let Some(player) = draw.and_then(|slot| flame_draw_target(state, ctx, slot, *spec)) {
                if !crate::eternal_cards_v1::owned_draws_v1::draw_uninterrupted(state, player, 2) {
                    return crossed_v1(state);
                }
            }
            finish_flame_of_anor(state, ctx, *artifact, *creature, *spec)?;
        }
        LurrusOpV1::ForthEorlingasV1 { token_def } => {
            // A crossing in the tokens ends the program: no monarch watch
            // follows.
            if ctx.x_value > 0 {
                crate::effect::try_execute_v1(
                    &EffectOp::CreateTokensDynamic {
                        token_def: *token_def,
                        controller: PlayerRef::Controller,
                        count: crate::card_def::DynamicValueDef::Fixed(i32::from(ctx.x_value)),
                        tapped: false,
                    },
                    ctx,
                    state,
                )?;
            }
            let source = AbilitySourceContractV4::capture(state, ctx.source);
            let watch = MonarchWatchV1 {
                controller: ctx.controller,
                turn: state.turn_key_v1(),
                active: state.active_player,
                source,
            };
            lurrus_state(state).monarch_watches.push(watch);
        }
        LurrusOpV1::ManaDrainV1 => {
            let Some(Target::Object(spell)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            if !ctx.target_incarnation_matches(0, state) {
                return Ok(());
            }
            let Some(item) = state
                .stack
                .iter()
                .find(|item| {
                    item.kind == crate::state::StackItemKind::Spell && item.source == spell
                })
                .cloned()
            else {
                return Ok(());
            };
            let amount = crate::engine::stack_spell_mana_value(state, &item);
            let countered = crate::engine::counter_stack_item_by_id(state, item.v4.stack_item_id);
            crossed_v1(state)?;
            if countered.is_err() {
                halt(state, ctx.source);
                return Ok(());
            }
            let source = AbilitySourceContractV4::capture(state, ctx.source);
            lurrus_state(state).mana_drains.push(ManaDrainV1 {
                controller: ctx.controller,
                source,
                amount,
            });
        }
        LurrusOpV1::AddColorlessV1 { amount } => {
            if *amount > 0 {
                event::propose_and_commit(
                    state,
                    ProposedEvent::mana_add(
                        ctx.controller,
                        vec![ManaColor::C; usize::from(*amount)],
                    ),
                );
            }
        }
        LurrusOpV1::ConvergeExileTargetV1 => {
            let Some(object) = legal_object_target(ctx, state, 0, TargetSpec::NonlandPermanent)
            else {
                return Ok(());
            };
            let colors = colors_spent(state, ctx.source);
            if crate::engine::object_mana_value(state, object) <= u16::from(colors) {
                event::propose_and_commit(state, ProposedEvent::zone_change(object, Zone::Exile));
            }
        }
        LurrusOpV1::GrantFlashbackV1 => {
            let Some(Target::Object(card)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            let live = state.objects.get(card);
            if !ctx.target_incarnation_matches(0, state)
                || live.zone != Zone::Graveyard
                || live.owner != ctx.controller
            {
                return Ok(());
            }
            let grant = TurnGrantV1 {
                card: live_link(state, card),
                turn: state.turn_key_v1(),
                active: state.active_player,
            };
            let grants = &mut lurrus_state(state).flashback_grants;
            if !grants.contains(&grant) {
                grants.push(grant);
            }
        }
        LurrusOpV1::SourceGainsFlyingV1 => {
            let Some(source) = live_ability_source(ctx, state) else {
                return Ok(());
            };
            let binding = crate::effect::EffectObjectBinding {
                object: source,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: state.objects.get(source).zone_change_count,
            };
            crate::effect::install_temporary_boost(state, binding, 0, 0, Keywords::FLYING);
        }
        LurrusOpV1::FrogDrawV1 => crate::effect::execute(
            &EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
            ctx,
            state,
        ),
        LurrusOpV1::BecomeMonarchV1 => crate::effect::execute(&EffectOp::BecomeMonarch, ctx, state),
    }
    crossed_v1(state)
}

#[cfg(test)]
mod chosen_card_name_tests {
    use super::*;

    fn hash(value: &impl Hash) -> u64 {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    /// Saves from before back faces could be named hold a bare definition id.
    #[test]
    fn issue1828_a_front_name_keeps_its_saved_form_and_hash() {
        let link = ObjectLinkV4 {
            object: ObjectId(3),
            zone_change_count: 1,
        };
        let old: Vec<(ObjectLinkV4, u16)> = vec![(link, 7)];
        let front = vec![(link, ChosenCardNameV1::Front(7))];
        let back = vec![(link, ChosenCardNameV1::Back { back: 7 })];
        let saved = serde_json::to_string(&old).unwrap();
        assert_eq!(serde_json::to_string(&front).unwrap(), saved);
        let read = |text: &str| serde_json::from_str::<Vec<(ObjectLinkV4, ChosenCardNameV1)>>(text);
        assert_eq!(read(&saved).unwrap(), front);
        assert_eq!(hash(&front), hash(&old));

        let saved = serde_json::to_string(&back).unwrap();
        assert!(saved.contains(r#"{"back":7}"#), "{saved}");
        assert_eq!(read(&saved).unwrap(), back);
        assert_ne!(hash(&back), hash(&front));
        assert!(read(&saved.replace(r#""back":7"#, r#""back":7,"side":1"#)).is_err());
    }
}
