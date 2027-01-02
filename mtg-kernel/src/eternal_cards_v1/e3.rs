//! Eternal wave E3: Legacy Doomsday, Sneak and Show, Aluren and Omni-Tell
//! (`docs/design/eternal_formats_support_v1.md`).
//!
//! Every table here is keyed by a printed name that occurs only in the
//! eternal registry. Resolution choices use one typed selection
//! (`E3ChoiceV1`) that the generic effect interpreter stages, validates and
//! answers through `EffectTargetSelectionPurpose::EternalV1` and
//! `EffectFrame::EternalSelectionV1`, so the interpreter keeps a single hook
//! per stage.

use super::{eternal, printed_battlefield_source, EternalOpV1, EternalTriggerV1};
use crate::card_def::{
    card_id_by_name, AltCostCondition, CardDef, CardType, Subtype, TargetSpec, TransformFaceDef,
    CARD_DEFS,
};
use crate::effect::{
    EffectContinuation, EffectFrame, EffectObjectBinding, EffectOp, EffectTargetCandidate,
    EffectTargetSelectionPurpose, ExecCtx, ObjectSelectionActionV1, PendingEffectChoice, PlayerRef,
};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::mana::{ManaColor, Pip};
use crate::state::{
    AbilitySourceContractV4, CastMethodV4, GameState, ObjectLinkV4, StackItemKind,
    StackTargetContractV4, Target, Zone,
};
use crate::step_bound_v1::{self, ChargeV1, StopV1};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};
use std::hash::Hash;

pub(crate) mod dungeons;

pub(crate) const THE_ONE_RING: &str = "The One Ring";
pub(crate) const CHROME_MOX: &str = "Chrome Mox";
pub(crate) const SINK_INTO_STUPOR: &str = "Sink into Stupor";
pub(crate) const CAVERN_OF_SOULS: &str = "Cavern of Souls";
pub(crate) const CITY_OF_TRAITORS: &str = "City of Traitors";
pub(crate) const STREET_WRAITH: &str = "Street Wraith";
pub(crate) const FLUSTERSTORM: &str = "Flusterstorm";
pub(crate) const THASSAS_ORACLE: &str = "Thassa's Oracle";
pub(crate) const BRAIN_FREEZE: &str = "Brain Freeze";
pub(crate) const TENDRILS_OF_AGONY: &str = "Tendrils of Agony";
pub(crate) const GALVANIC_RELAY: &str = "Galvanic Relay";
pub(crate) const GRAPESHOT: &str = "Grapeshot";
pub(crate) const EMPTY_THE_WARRENS: &str = "Empty the Warrens";
pub(crate) const SCATTERSHOT: &str = "Scattershot";

/// Per-game state of the E3 cards, inside `EternalStateV1::e3`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct E3StateV1 {
    /// Players with protection from everything until their next turn (The
    /// One Ring).
    #[serde(default, skip_serializing_if = "no_players")]
    pub protected_players: [bool; 2],
    /// Burden counters per The One Ring incarnation. An entry outlives its
    /// permanent as last-known information for its upkeep trigger.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub burden_counters: Vec<(ObjectLinkV4, u32)>,
    /// Chrome Mox incarnations and the card each exiled with its imprint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub imprints: Vec<(ObjectLinkV4, ObjectLinkV4)>,
    /// The creature type chosen as each Cavern of Souls incarnation entered.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cavern_types: Vec<(ObjectLinkV4, Subtype)>,
    /// Land-face incarnations (Soporific Springs, Witch-Blessed Meadow)
    /// still choosing whether to pay 3 life or be tapped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub springs_entering: Vec<ObjectLinkV4>,
    /// Spell incarnations that can't be countered (Cavern of Souls).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uncounterable_spells: Vec<ObjectLinkV4>,
    /// Lands just played, for "when you play another land" (City of
    /// Traitors), until the next trigger collection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lands_played: Vec<(PlayerId, ObjectLinkV4)>,
    /// Veil of Summer effects, each for the turn it resolved.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub veils: Vec<VeilV1>,
    /// Which players cast a blue or black spell this turn, once the
    /// public printings alone can no longer answer Veil's draw question.
    #[serde(default, skip_serializing_if = "VeilCastsV1::is_empty")]
    pub veil_casts: VeilCastsV1,
    /// Targets of each original Storm spell, including subsequent redirects.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub storm_casts: Vec<StormCastV1>,
    /// Set only on a projected state: cost quotes of this hand card ask
    /// about its cast without paying its mana cost (Omniscience, Aluren).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_quote: Option<ObjectId>,
    /// Dungeon room abilities set off since the last trigger collection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub room_triggers: Vec<dungeons::RoomTriggerV1>,
    /// Creatures that get -4/-0 until their `holder`'s next turn (Fungi
    /// Cavern).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weakened: Vec<UntilNextTurnV1>,
    /// Creatures that can't attack until their `holder`'s next turn (Twisted
    /// Caverns).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pacified: Vec<UntilNextTurnV1>,
}

/// An effect on one permanent incarnation until `holder`'s next turn.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UntilNextTurnV1 {
    pub object: ObjectLinkV4,
    pub holder: PlayerId,
}

/// One resolved Veil of Summer: its controller's spells can't be countered
/// and they and `permanents` have hexproof from blue and from black, for
/// the turn with key `turn`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VeilV1 {
    pub player: PlayerId,
    pub turn: u32,
    pub permanents: Vec<ObjectLinkV4>,
}

/// An absent override preserves the old hash and serialized form. A pair
/// of false values is significant (for example, after red Fire).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VeilCastsV1(Option<[bool; 2]>);

impl VeilCastsV1 {
    fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl Hash for VeilCastsV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if let Some(casts) = self.0 {
            "veil-casts/v1".hash(state);
            casts.hash(state);
        }
    }
}

/// The original spell's targets, keyed by its cast's stack identity. The same
/// physical card can be cast again while its first Storm trigger is waiting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StormCastV1 {
    pub item: StackItemId,
    pub target_spec: TargetSpec,
    pub targets: Vec<Target>,
    pub contracts: Vec<StackTargetContractV4>,
    /// Older saves only have the targets announced at cast time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_v1: Option<StormOriginalV1>,
}

impl Hash for StormCastV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.item.hash(state);
        self.target_spec.hash(state);
        self.targets.hash(state);
        self.contracts.hash(state);
        if let Some(original) = &self.original_v1 {
            "storm-original/v1".hash(state);
            original.hash(state);
        }
    }
}

/// While the spell is live, its own row independently attests its targets.
/// At departure keep that row's contracts, including each target's original
/// generation, even if that target has itself already changed zones.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum StormOriginalV1 {
    Live,
    Departed {
        // The cast's stack id already binds the physical source through
        // its receipt. A live object link here would pin a returned card
        // in the opposing player's hand during infoset export.
        item: StackItemId,
        contracts: Vec<StackTargetContractV4>,
    },
}

fn no_players(players: &[bool; 2]) -> bool {
    !players[0] && !players[1]
}

fn e3(state: &GameState) -> Option<&E3StateV1> {
    state.eternal_v1.as_ref()?.e3.as_deref()
}

pub(crate) fn e3_mut(state: &mut GameState) -> &mut E3StateV1 {
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .e3
        .get_or_insert_with(Default::default)
}

fn halt(state: &mut GameState, source: ObjectId) {
    state.engine.halted = Some((
        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
        source,
    ));
}

fn link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

fn link_live(state: &GameState, link: ObjectLinkV4, zone: Zone) -> bool {
    state
        .objects
        .try_get(link.object)
        .is_some_and(|live| live.zone == zone && live.zone_change_count == link.zone_change_count)
}

fn bind(state: &GameState, object: ObjectId) -> EffectObjectBinding {
    let live = state.objects.get(object);
    EffectObjectBinding {
        object,
        expected_zone: live.zone,
        expected_zone_change_count: live.zone_change_count,
    }
}

fn binding_live(state: &GameState, binding: EffectObjectBinding) -> bool {
    state.objects.try_get(binding.object).is_some_and(|live| {
        live.zone == binding.expected_zone
            && live.zone_change_count == binding.expected_zone_change_count
    })
}

fn printed(state: &GameState, object: ObjectId) -> &'static crate::card_def::CardDef {
    &CARD_DEFS[state.objects.get(object).card_def as usize]
}

/// The cards in `player`'s hand matching `keep`, bound to their hand
/// incarnations, in hand order.
fn hand_bindings(
    state: &GameState,
    player: PlayerId,
    keep: impl Fn(&crate::card_def::CardDef) -> bool,
) -> Vec<EffectObjectBinding> {
    state.players[player.index()]
        .hand
        .iter()
        .copied()
        .filter(|&card| {
            let live = state.objects.get(card);
            live.zone == Zone::Hand && live.owner == player && keep(printed(state, card))
        })
        .map(|card| bind(state, card))
        .collect()
}

// ---- The selection framework -----------------------------------------------

/// What an E3 resolution choice decides.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum E3ChoiceKindV1 {
    /// Chrome Mox's imprint: up to one nonartifact, nonland card from the
    /// controller's hand, exiled and linked to the Mox incarnation.
    ImprintV1 { mox: ObjectLinkV4 },
    /// Misdirection: the new target of the targeted spell.
    RetargetSpellV1 { spell: StackItemId },
    /// A Storm copy may choose a new target (or keep its own); `rest` are
    /// the later copies still to choose.
    RetargetCopyV1 {
        copy: StackItemId,
        rest: Vec<StackItemId>,
    },
    /// Doomsday: exactly five (or all) cards from the controller's library
    /// and graveyard, in order; the first chosen ends on top.
    DoomsdayV1,
    /// Thassa's Oracle: up to one of the looked-at top cards stays on top.
    /// `devotion` is X, `prefix` the cards looked at.
    OracleV1 {
        devotion: u32,
        prefix: Vec<EffectObjectBinding>,
    },
    /// Show and Tell: up to one card from the chooser's hand. `chosen` are
    /// the earlier players' cards, `later` the players still to choose.
    ShowAndTellV1 {
        chosen: Vec<EffectObjectBinding>,
        later: Vec<PlayerId>,
    },
    /// Sneak Attack: up to one creature card from the controller's hand.
    SneakAttackV1 { source: AbilitySourceContractV4 },
    /// Annihilator: the defending player's permanents to sacrifice.
    AnnihilatorV1,
    /// Atraxa: the next revealed card to put into the hand, keeping one
    /// distinct card type per picked card. Finishing ends the choice.
    AtraxaV1 {
        revealed: Vec<EffectObjectBinding>,
        picked: Vec<EffectObjectBinding>,
    },
    /// Scry: the looked-at `prefix`; first the cards kept on top in order,
    /// then (`top` chosen) the order of the rest on the bottom.
    ScryV1 {
        prefix: Vec<EffectObjectBinding>,
        top: Option<Vec<EffectObjectBinding>>,
    },
    /// Veils of Fear (room 2: discard) or Sandfall Cell (room 4:
    /// sacrifice): up to one card, or lose 2 life. `chosen` are the earlier
    /// players' answers, `later` the players still to choose.
    PunisherV1 {
        room: u16,
        chosen: Vec<(PlayerId, Option<EffectObjectBinding>)>,
        later: Vec<PlayerId>,
    },
    /// Oubliette: the discard (stage 0), then a creature, an artifact and a
    /// land to sacrifice (stages 1 to 3).
    OublietteV1 {
        discard: Option<EffectObjectBinding>,
        chosen: Vec<EffectObjectBinding>,
        stage: u8,
    },
    /// Acererak's attack: the opponent may sacrifice a creature, or
    /// `controller` creates a Zombie.
    ZombieUnlessSacrificeV1 { controller: PlayerId },
    /// Mad Wizard's Lair: up to one of the `drawn` cards to cast without
    /// paying its mana cost.
    MadWizardV1 { drawn: Vec<EffectObjectBinding> },
    /// A choice owned by the Legacy aggro, Eldrazi and control lists'
    /// module (`eternal_legacy_e5b_v1`).
    E5bV1(crate::eternal_legacy_e5b_v1::E5bChoiceV1),
    /// A choice owned by the Pauper Affinity, Tron and Ephemerate lists'
    /// module (`eternal_pauper_e6a_v1`).
    E6aV1(crate::eternal_pauper_e6a_v1::E6aChoiceV1),
    /// A wave E5a choice (`eternal_e5a_v1::choices`).
    E5aV1(crate::eternal_e5a_v1::E5aChoiceV1),
    /// A choice owned by the Pauper Bogles, white aggro and Rakdos Madness
    /// lists' module (`eternal_pauper_e6b_v1`).
    E6bV1(crate::eternal_pauper_e6b_v1::E6bChoiceV1),
    /// A wave E7a choice (`eternal_legacy_e7a_v1`).
    E7aV1(crate::eternal_legacy_e7a_v1::E7aChoiceV1),
    /// A choice owned by the Vintage graveyard and tempo lists' module
    /// (`eternal_vintage_e7b_v1`).
    E7bV1(crate::eternal_vintage_e7b_v1::E7bChoiceV1),
    /// A wave E8b choice (`eternal_pauper_e8b_v1`).
    E8bV1(crate::eternal_pauper_e8b_v1::E8bChoiceV1),
    /// A wave E8a choice (`eternal_legacy_e8a_v1`).
    E8aV1(crate::eternal_legacy_e8a_v1::E8aChoiceV1),
    /// A wave E9b choice (`eternal_e9b_v1`).
    E9bV1(crate::eternal_e9b_v1::E9bChoiceV1),
    /// A wave E9a choice (`eternal_legacy_e9a_v1`).
    E9aV1(crate::eternal_legacy_e9a_v1::E9aChoiceV1),
    /// A Premodern wave P1b choice (`eternal_premodern_p1b_v1`).
    P1bV1(crate::eternal_premodern_p1b_v1::P1bChoiceV1),
    /// A Premodern wave P2a choice (`eternal_premodern_p2a_v1`).
    P2aV1(crate::eternal_premodern_p2a_v1::P2aChoiceV1),
    /// A Premodern wave P1a choice (`eternal_premodern_p1a_v1`).
    P1aV1(crate::eternal_premodern_p1a_v1::P1aChoiceV1),
    /// A Premodern wave P2c choice. Appended to preserve existing hashes.
    P2cV1(crate::eternal_premodern_p2c_v1::P2cChoiceV1),
    /// A choice owned by the outside-the-game zone's module (Karn's exile
    /// card, learn's discard).
    OutsideGameV1(crate::eternal_outside_game_v1::OutsideGameChoiceV1),
    /// A wave S1c choice (`eternal_sideboard_s1c_v1`).
    S1cV1(crate::eternal_sideboard_s1c_v1::S1cChoiceV1),
    /// Surgical Extraction's optional subset of the target owner's matches.
    SurgicalExtractionV1,
    /// Extirpate's optional hidden matches. Public graveyard matches are mandatory.
    ExtirpateV1,
    /// A wave S1g choice (`eternal_sideboard_s1g_v1`). Appended to preserve
    /// existing hashes.
    S1gV1(crate::eternal_sideboard_s1g_v1::S1gChoiceV1),
    /// A Vintage Cube wave C1a choice (`eternal_cube_c1a_v1`).
    C1aV1(crate::eternal_cube_c1a_v1::C1aChoiceV1),
    /// A Vintage Cube wave C1c choice (`eternal_cube_c1c_v1`).
    C1cV1(crate::eternal_cube_c1c_v1::C1cChoiceV1),
    /// A Vintage Cube wave C1b choice (`eternal_cube_c1b_v1`).
    C1bV1(crate::eternal_cube_c1b_v1::C1bChoiceV1),
    /// A Vintage Cube wave C3a choice (`eternal_cube_c3a_v1`).
    C3aV1(crate::eternal_cube_c3a_v1::C3aChoiceV1),
    /// A sideboard wave S1o choice (`eternal_sideboard_s1o_v1`). Appended to
    /// preserve existing hashes.
    S1oV1(crate::eternal_sideboard_s1o_v1::S1oChoiceV1),
    /// A Vintage Cube wave C5d choice (`eternal_cube_c5d_v1`).
    C5dV1(crate::eternal_cube_c5d_v1::C5dChoiceV1),
    /// A Vintage Cube wave C5b choice (`eternal_cube_c5b_v1`).
    C5bV1(crate::eternal_cube_c5b_v1::C5bChoiceV1),
    /// Gut's optional sacrifice of an artifact or another creature.
    C6aGutSacrificeV1,
    /// Vintage Cube wave C6b's private hand discard.
    C6bV1(crate::eternal_cube_c6b_v1::C6bChoiceV1),
    /// A Pauper field wave Pf1a choice (`eternal_pauper_pf1a_v1`).
    Pf1aV1(crate::eternal_pauper_pf1a_v1::Pf1aChoiceV1),
    /// A Pauper field wave Pf1b choice (`eternal_pauper_pf1b_v1`).
    Pf1bV1(crate::eternal_pauper_pf1b_v1::Pf1bChoiceV1),
    /// A Vintage Cube wave C7a choice (`eternal_cube_c7a_v1`).
    C7aV1(crate::eternal_cube_c7a_v1::C7aChoiceV1),
    /// A Vintage Cube wave C8a choice (`eternal_cube_c8a_v1`).
    C8aV1(crate::eternal_cube_c8a_v1::C8aChoiceV1),
    /// A Vintage Cube wave C8c choice (`eternal_cube_c8c_v1`).
    C8cV1(crate::eternal_cube_c8c_v1::C8cChoiceV1),
    /// A Vintage Cube wave C9a choice (`eternal_cube_c9a_v1`).
    C9aV1(crate::eternal_cube_c9a_v1::C9aChoiceV1),
    /// A Vintage Cube wave C9c choice (`eternal_cube_c9c_v1`).
    C9cV1(crate::eternal_cube_c9c_v1::C9cChoiceV1),
    /// A Pauper field wave Pf2a choice (`eternal_pauper_pf2a_v1`).
    Pf2aV1(crate::eternal_pauper_pf2a_v1::Pf2aChoiceV1),
    /// A Pauper field wave Pf2b choice (`eternal_pauper_pf2b_v1`).
    Pf2bV1(crate::eternal_pauper_pf2b_v1::Pf2bChoiceV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW09V1(crate::popular_w09_v1::ChoiceV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW10V1(crate::popular_w10_v1::ChoiceV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW08V1(crate::popular_w08_v1::ChoiceV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW04V1(crate::popular_w04_v1::ChoiceV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW07V1(crate::popular_w07_v1::ChoiceV1),
}

/// One staged E3 resolution choice. `candidates` are the offered targets in
/// order; `bindings` binds every object candidate and any mandatory Extirpate
/// graveyard match to its incarnation.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct E3ChoiceV1 {
    pub kind: E3ChoiceKindV1,
    pub player: PlayerId,
    pub candidates: Vec<Target>,
    pub bindings: Vec<EffectObjectBinding>,
    pub min: u16,
    pub max: u16,
    pub ordered: bool,
    pub path: Vec<u16>,
    pub remaining: Vec<EffectFrame>,
}

impl E3ChoiceV1 {
    pub(crate) fn is_ugin_search(&self) -> bool {
        matches!(
            self.kind,
            E3ChoiceKindV1::E5aV1(crate::eternal_e5a_v1::E5aChoiceV1::UginSearchV1)
        )
    }

    pub(crate) fn is_extraction_search(&self) -> bool {
        #[cfg(feature = "popular-202612-fixtures")]
        if matches!(
            self.kind,
            E3ChoiceKindV1::PopularW04V1(crate::popular_w04_v1::ChoiceV1::Vendetta { .. })
        ) {
            return true;
        }
        matches!(
            self.kind,
            E3ChoiceKindV1::SurgicalExtractionV1 | E3ChoiceKindV1::ExtirpateV1
        )
    }

    /// Whether the candidates are hidden from the other player (hand or
    /// library cards).
    pub(crate) fn chooser_private(&self) -> bool {
        if let E3ChoiceKindV1::E5bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E6aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E6bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E7aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E7bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E8bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E8aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E9bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::S1cV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::S1gV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::E9aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::P1bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::P2aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::P2cV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::P1aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::OutsideGameV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C1aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C1cV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C1bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C3aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::S1oV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C5dV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if matches!(
            &self.kind,
            E3ChoiceKindV1::C6bV1(crate::eternal_cube_c6b_v1::C6bChoiceV1::SixReturnLandV1)
        ) {
            return false;
        }
        if let E3ChoiceKindV1::C6bV1(_) = &self.kind {
            return true;
        }
        if let E3ChoiceKindV1::Pf1aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::Pf1bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C7aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C8aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C8cV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C9aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::C9cV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let E3ChoiceKindV1::PopularW09V1(kind) = &self.kind {
            return kind.chooser_private();
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let E3ChoiceKindV1::PopularW10V1(kind) = &self.kind {
            return kind.chooser_private();
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let E3ChoiceKindV1::PopularW08V1(kind) = &self.kind {
            return kind.chooser_private();
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let E3ChoiceKindV1::PopularW04V1(kind) = &self.kind {
            return kind.chooser_private();
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if let E3ChoiceKindV1::PopularW07V1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::Pf2aV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        if let E3ChoiceKindV1::Pf2bV1(kind) = &self.kind {
            return kind.chooser_private();
        }
        matches!(
            self.kind,
            E3ChoiceKindV1::ImprintV1 { .. }
                | E3ChoiceKindV1::DoomsdayV1
                | E3ChoiceKindV1::OracleV1 { .. }
                | E3ChoiceKindV1::ShowAndTellV1 { .. }
                | E3ChoiceKindV1::SneakAttackV1 { .. }
                | E3ChoiceKindV1::ScryV1 { .. }
                | E3ChoiceKindV1::PunisherV1 { room: 2, .. }
                | E3ChoiceKindV1::OublietteV1 { stage: 0, .. }
                | E3ChoiceKindV1::E5aV1(_)
                | E3ChoiceKindV1::SurgicalExtractionV1
                | E3ChoiceKindV1::ExtirpateV1
        )
    }

    /// Whether the chooser sees library cards it has not looked at before
    /// (a search).
    pub(crate) fn library_search(&self) -> bool {
        match &self.kind {
            E3ChoiceKindV1::DoomsdayV1
            | E3ChoiceKindV1::SurgicalExtractionV1
            | E3ChoiceKindV1::ExtirpateV1 => true,
            E3ChoiceKindV1::E5aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::E7aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::E8aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::E9aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::P1bV1(kind) => kind.library_search(),
            E3ChoiceKindV1::P2aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::P2cV1(kind) => kind.library_search(),
            E3ChoiceKindV1::P1aV1(kind) => kind.library_search(),
            E3ChoiceKindV1::C9cV1(kind) => kind.library_search(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW07V1(kind) => kind.library_search(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW04V1(kind) => kind.library_search(),
            _ => false,
        }
    }

    /// An unordered Cube tutor search. Portent's look is visible to its
    /// chooser but retains the original top-three order.
    pub(crate) fn cube_positionless_library_search_v1(&self) -> bool {
        self.library_search()
            && !matches!(
                self.kind,
                E3ChoiceKindV1::P1aV1(
                    crate::eternal_premodern_p1a_v1::P1aChoiceV1::PortentOrderV1 { .. }
                )
            )
    }

    pub(crate) fn public_purpose(&self) -> crate::rl::TargetSelectionPurposeV4 {
        match &self.kind {
            E3ChoiceKindV1::E5bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E6aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E6bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E7aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E7bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E8bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E8aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E9bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::S1cV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::S1gV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C1aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C1cV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C1bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C3aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::S1oV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C5bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C5dV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::E9aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::P1bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::P2aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::P2cV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::P1aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::OutsideGameV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::ImprintV1 { .. }
            | E3ChoiceKindV1::DoomsdayV1
            | E3ChoiceKindV1::OracleV1 { .. }
            | E3ChoiceKindV1::ShowAndTellV1 { .. }
            | E3ChoiceKindV1::SneakAttackV1 { .. }
            | E3ChoiceKindV1::AtraxaV1 { .. }
            | E3ChoiceKindV1::PunisherV1 { room: 2, .. }
            | E3ChoiceKindV1::OublietteV1 { stage: 0, .. }
            | E3ChoiceKindV1::MadWizardV1 { .. }
            | E3ChoiceKindV1::SurgicalExtractionV1
            | E3ChoiceKindV1::ExtirpateV1
            | E3ChoiceKindV1::E5aV1(_) => crate::rl::TargetSelectionPurposeV4::CardSelection,
            E3ChoiceKindV1::AnnihilatorV1
            | E3ChoiceKindV1::PunisherV1 { .. }
            | E3ChoiceKindV1::OublietteV1 { .. }
            | E3ChoiceKindV1::ZombieUnlessSacrificeV1 { .. } => {
                crate::rl::TargetSelectionPurposeV4::PermanentSelection
            }
            E3ChoiceKindV1::ScryV1 { .. } => crate::rl::TargetSelectionPurposeV4::LibraryOrder,
            E3ChoiceKindV1::RetargetSpellV1 { .. } | E3ChoiceKindV1::RetargetCopyV1 { .. } => {
                crate::rl::TargetSelectionPurposeV4::EffectTargets
            }
            E3ChoiceKindV1::C6aGutSacrificeV1 => {
                crate::rl::TargetSelectionPurposeV4::PermanentSelection
            }
            E3ChoiceKindV1::C6bV1(_) => crate::rl::TargetSelectionPurposeV4::CardSelection,
            E3ChoiceKindV1::Pf1aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::Pf1bV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C7aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C8aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C8cV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C9aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::C9cV1(kind) => kind.public_purpose(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW09V1(kind) => kind.public_purpose(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW10V1(kind) => kind.public_purpose(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW08V1(kind) => kind.public_purpose(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW04V1(kind) => kind.public_purpose(),
            #[cfg(feature = "popular-202612-fixtures")]
            E3ChoiceKindV1::PopularW07V1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::Pf2aV1(kind) => kind.public_purpose(),
            E3ChoiceKindV1::Pf2bV1(kind) => kind.public_purpose(),
        }
    }

    /// Every object incarnation this choice refers to.
    pub(crate) fn referenced_bindings(&self) -> Vec<EffectObjectBinding> {
        let mut out = self.bindings.clone();
        if let E3ChoiceKindV1::ShowAndTellV1 { chosen, .. } = &self.kind {
            out.extend(chosen.iter().copied());
        }
        match &self.kind {
            E3ChoiceKindV1::AtraxaV1 { revealed, .. } => out.extend(revealed.iter().copied()),
            E3ChoiceKindV1::ScryV1 { prefix, .. } => out.extend(prefix.iter().copied()),
            E3ChoiceKindV1::PunisherV1 { chosen, .. } => {
                out.extend(chosen.iter().filter_map(|(_, card)| *card));
            }
            E3ChoiceKindV1::OublietteV1 {
                discard, chosen, ..
            } => {
                out.extend(*discard);
                out.extend(chosen.iter().copied());
            }
            E3ChoiceKindV1::MadWizardV1 { drawn } => out.extend(drawn.iter().copied()),
            E3ChoiceKindV1::E5bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E6aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E6bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E7aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E7bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E8bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E8aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E9bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::S1cV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::S1gV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C1aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C1bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C3aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::S1oV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C5bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C5dV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::E9aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::P1bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::P2aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::P2cV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::P1aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::Pf1bV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C7aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C8aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C8cV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C9aV1(kind) => out.extend(kind.referenced_bindings()),
            E3ChoiceKindV1::C9cV1(kind) => out.extend(kind.referenced_bindings()),
            _ => {}
        }
        if let E3ChoiceKindV1::ImprintV1 { mox } = self.kind {
            out.push(EffectObjectBinding {
                object: mox.object,
                expected_zone: Zone::Battlefield,
                expected_zone_change_count: mox.zone_change_count,
            });
        }
        out
    }

    fn binding_for(&self, target: Target) -> Option<EffectObjectBinding> {
        let Target::Object(object) = target else {
            return None;
        };
        self.bindings
            .iter()
            .copied()
            .find(|binding| binding.object == object)
    }

    pub(crate) fn prompt(&self) -> PendingEffectChoice {
        PendingEffectChoice::SelectTargets {
            player: self.player,
            path: self.path.clone(),
            selected: Vec::new(),
            legal: self
                .candidates
                .iter()
                .map(|&target| EffectTargetCandidate {
                    target,
                    expected_object: self.binding_for(target),
                })
                .collect(),
            min_targets: self.min,
            max_targets: self.max,
            ordered: self.ordered,
            purpose: EffectTargetSelectionPurpose::EternalV1 {
                choice: Box::new(self.clone()),
            },
        }
    }
}

/// Stages `choice` as the continuation's pending choice.
pub(crate) fn offer(continuation: &mut EffectContinuation, choice: E3ChoiceV1) {
    continuation.choice = Some(choice.prompt());
}

/// Checks a live prompt against its typed choice.
#[allow(clippy::too_many_arguments)]
pub(crate) fn validate_selection(
    state: &GameState,
    pending: &EffectContinuation,
    choice: &E3ChoiceV1,
    chooser: PlayerId,
    path: &[u16],
    selected: &[EffectTargetCandidate],
    legal: &[EffectTargetCandidate],
    min: u16,
    max: u16,
    ordered: bool,
) -> Result<(), String> {
    if chooser != choice.player
        || path != choice.path.as_slice()
        || ordered != choice.ordered
        || max != choice.max
        || min > choice.max
        || pending.frames != choice.remaining
    {
        return Err("eternal choice prompt changed its shape".to_string());
    }
    // A Storm copy's retarget prompt is the one `stage_copy_retargets`
    // offers (round 8, audit finding 5).
    if matches!(choice.kind, E3ChoiceKindV1::RetargetCopyV1 { .. })
        && (min != choice.min || !storm_retarget_offered_v1(state, pending.ctx.controller, choice))
    {
        return Err("Storm copy retarget prompt changed its shape".to_string());
    }
    if let E3ChoiceKindV1::E8aV1(
        crate::eternal_legacy_e8a_v1::E8aChoiceV1::VialHandToBattlefieldV1 { paid_at },
    ) = &choice.kind
    {
        crate::eternal_legacy_e8a_v1::validate_vial_hand_choice(state, pending, choice, *paid_at)?;
        if min != 0
            || selected.len() > 1
            || !legal.iter().map(|candidate| candidate.target).eq(choice
                .candidates
                .iter()
                .copied()
                .filter(|target| !selected.iter().any(|candidate| candidate.target == *target)))
        {
            return Err("Aether Vial hand prompt changed its original menu order".into());
        }
    }
    if matches!(
        &choice.kind,
        E3ChoiceKindV1::E8aV1(crate::eternal_legacy_e8a_v1::E8aChoiceV1::HandToBattlefieldV1)
    ) {
        crate::eternal_legacy_e8a_v1::validate_legacy_hand_choice(state, pending)?;
    }
    let mut offered = selected
        .iter()
        .chain(legal)
        .map(|candidate| candidate.target)
        .collect::<Vec<_>>();
    let mut expected = choice.candidates.clone();
    offered.sort_by_key(target_key);
    expected.sort_by_key(target_key);
    if offered != expected {
        return Err("eternal choice candidates changed".to_string());
    }
    for candidate in selected.iter().chain(legal) {
        if candidate.expected_object != choice.binding_for(candidate.target) {
            return Err("eternal choice candidate binding changed".to_string());
        }
    }
    for binding in &choice.bindings {
        if !binding_live(state, *binding) {
            return Err("eternal choice candidate left its zone".to_string());
        }
    }
    // An older save may offer a spell without a land to sacrifice for it, or
    // leave out a spell that has one now. Both stop before an answer counts.
    let lacks_land = choice.candidates.iter().any(|&candidate| {
        dungeons::resolution_cast_card(choice, &[candidate]).is_some_and(|card| {
            crate::engine::lacks_lands_to_cast_v1(state, choice.player, card.object)
        })
    });
    if lacks_land {
        return Err("eternal choice offers a spell without a land to sacrifice".to_string());
    }
    if crate::eternal_cube_c9a_v1::leaves_out_a_land_spell(state, choice) {
        return Err("eternal choice leaves out a spell that can be cast".to_string());
    }
    Ok(())
}

/// Checks that a cast which the last answer chose still has its land to
/// sacrifice. The interpreter uses the answer up before it starts the cast, so
/// an older save without the land has to stop here.
pub(crate) fn validate_answered_cast(
    state: &GameState,
    pending: &EffectContinuation,
) -> Result<(), String> {
    if pending.choice.is_some() {
        return Ok(());
    }
    let card = match pending.frames.last() {
        Some(EffectFrame::Program { op, .. }) => return validate_offered_cast(state, pending, op),
        Some(EffectFrame::EternalSelectionV1 { choice, selected }) => {
            dungeons::resolution_cast_card(choice, selected)
        }
        Some(EffectFrame::ExilePlay { choice, play: true }) => choice.card,
        Some(EffectFrame::ExileBatchSelect { selected, .. }) => selected.first().copied(),
        Some(EffectFrame::ApplySelectedObjectsV1 { rule, selected, .. })
            if rule.action == ObjectSelectionActionV1::CastFromGraveyardV1 =>
        {
            selected.first().copied()
        }
        _ => None,
    };
    let player = pending.ctx.controller;
    let lacks_land = |card: EffectObjectBinding| {
        crate::engine::lacks_lands_to_cast_v1(state, player, card.object)
    };
    if card.is_some_and(lacks_land) {
        return Err("the chosen spell has no land to sacrifice".to_string());
    }
    Ok(())
}

/// Checks that a cast `op` offers with a yes or no still has its land to
/// sacrifice. An older save may offer one without, and Amped Raptor takes the
/// energy first.
pub(crate) fn validate_offered_cast(
    state: &GameState,
    pending: &EffectContinuation,
    op: &EffectOp,
) -> Result<(), String> {
    use crate::eternal_e9b_v1::E9bOpV1;
    use crate::eternal_legacy_e5b_v1::E5bOpV1;
    use crate::eternal_legacy_e7a_v1::E7aOpV1;
    let EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::EternalV1(op)) = op else {
        return Ok(());
    };
    let card = match op {
        EternalOpV1::E5bV1(E5bOpV1::RaptorCastV1 { card })
        | EternalOpV1::E9bV1(E9bOpV1::CascadeCastV1 { card }) => card.object,
        EternalOpV1::E7aV1(E7aOpV1::SuspendCastV1 { card }) => card.object,
        _ => return Ok(()),
    };
    if crate::engine::lacks_lands_to_cast_v1(state, pending.ctx.controller, card) {
        return Err("the offered spell has no land to sacrifice".to_string());
    }
    Ok(())
}

fn target_key(target: &Target) -> (u8, u64) {
    match *target {
        Target::Object(object) => (0, u64::from(object.0)),
        Target::Player(player) => (1, player.index() as u64),
        Target::StackItem(item) => (2, item.0),
    }
}

/// A native refusal leaves a held continuation through the same interface as
/// a crossing. Keep the resolving source while that continuation is off-stack.
pub(crate) fn settle_resolution_result<T>(
    state: &mut GameState,
    source: ObjectId,
    result: Result<T, StopV1>,
) -> Result<T, String> {
    // Round 23 (audit finding 11): a refusal is classified against this world
    // before the meter decides, so a crossing string is never forwarded
    // unchecked.
    let result = match result {
        Err(StopV1::Refused(refusal)) => Err(step_bound_v1::classify_refusal_v1(state, refusal)),
        other => other,
    };
    let crossed = match result {
        Err(StopV1::Crossed(crossed)) => crossed,
        other => match step_bound_v1::crossed_v1(state) {
            Ok(()) => return other.map_err(StopV1::into_native_v1),
            Err(crossed) => crossed,
        },
    };
    crossed.settle_at(state, source);
    Err(step_bound_v1::RECONSTRUCTION_CROSSED_V1.into())
}

/// Applies an answered choice. `Ok(true)` when it staged a further choice.
pub(crate) fn finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    selected: &[Target],
) -> Result<bool, String> {
    let result = try_finish_selection(state, continuation, choice, selected);
    settle_resolution_result(state, continuation.ctx.source, result)
}

fn try_finish_selection(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    choice: &E3ChoiceV1,
    selected: &[Target],
) -> Result<bool, StopV1> {
    step_bound_v1::crossed_v1(state)?;
    if continuation.frames != choice.remaining
        || selected.len() > usize::from(choice.max)
        || selected.len() < usize::from(choice.min).min(choice.candidates.len())
        || selected.iter().enumerate().any(|(index, target)| {
            !choice.candidates.contains(target) || selected[..index].contains(target)
        })
    {
        return Err("eternal choice answer changed".into());
    }
    let bindings = selected
        .iter()
        .filter_map(|&target| choice.binding_for(target))
        .collect::<Vec<_>>();
    if bindings
        .iter()
        .any(|binding| !binding_live(state, *binding))
    {
        return Err("eternal choice answer is stale".into());
    }
    match &choice.kind {
        E3ChoiceKindV1::ImprintV1 { mox } => {
            if let Some(card) = bindings.first() {
                imprint(state, *mox, card.object)?;
            }
            Ok(false)
        }
        E3ChoiceKindV1::RetargetSpellV1 { spell } => {
            if let Some(&target) = selected.first() {
                let resolving = Some(&continuation.resolving_item);
                crate::engine::retarget_spell_v1(state, *spell, target, resolving)?;
            }
            Ok(false)
        }
        E3ChoiceKindV1::RetargetCopyV1 { copy, rest } => {
            // Keeping the inherited target preserves its incarnation. Choosing
            // the same physical card after a flicker targets a new object.
            let inherited = state
                .stack
                .iter()
                .find(|row| row.v4.stack_item_id == *copy && row.is_copy)
                .and_then(|row| row.v4.target_contracts.first());
            let target = selected.first().copied().filter(|&target| {
                !inherited.is_some_and(|&contract| {
                    crate::engine::target_contract_matches_live(state, target, contract)
                })
            });
            finalize_storm_copy_targets(state, *copy, target)?;
            stage_copy_retargets(state, continuation, rest.clone(), choice.path.clone())
        }
        E3ChoiceKindV1::DoomsdayV1 => {
            let chosen = bindings
                .iter()
                .map(|binding| binding.object)
                .collect::<Vec<_>>();
            apply_doomsday(state, choice.player, &chosen)?;
            Ok(false)
        }
        E3ChoiceKindV1::OracleV1 { devotion, prefix } => {
            let kept = bindings.first().map(|binding| binding.object);
            apply_oracle(state, choice.player, *devotion, prefix, kept)?;
            Ok(false)
        }
        E3ChoiceKindV1::ShowAndTellV1 { chosen, later } => {
            let mut chosen = chosen.clone();
            chosen.extend(bindings.first().copied());
            stage_show_and_tell(state, continuation, later, chosen, choice.path.clone())
        }
        E3ChoiceKindV1::SneakAttackV1 { source } => {
            if let Some(card) = bindings.first() {
                sneak_in(state, *source, card.object)?;
            }
            Ok(false)
        }
        E3ChoiceKindV1::AnnihilatorV1 => {
            sacrifice_all(state, choice.player, &bindings)?;
            Ok(false)
        }
        E3ChoiceKindV1::ScryV1 { .. }
        | E3ChoiceKindV1::PunisherV1 { .. }
        | E3ChoiceKindV1::OublietteV1 { .. }
        | E3ChoiceKindV1::ZombieUnlessSacrificeV1 { .. }
        | E3ChoiceKindV1::MadWizardV1 { .. } => {
            dungeons::finish(state, continuation, choice, bindings)
        }
        E3ChoiceKindV1::E5bV1(kind) => crate::eternal_legacy_e5b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::E6aV1(kind) => crate::eternal_pauper_e6a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::E6bV1(kind) => crate::eternal_pauper_e6b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::E7bV1(kind) => {
            return crate::eternal_vintage_e7b_v1::finish_selection(
                state,
                continuation,
                choice,
                kind,
                bindings,
                selected,
            )
        }
        E3ChoiceKindV1::E8aV1(kind) => {
            return crate::eternal_legacy_e8a_v1::finish_selection(
                state,
                continuation,
                choice,
                kind,
                bindings,
            )
        }
        E3ChoiceKindV1::E9aV1(kind) => crate::eternal_legacy_e9a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::P1bV1(kind) => crate::eternal_premodern_p1b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::P2cV1(kind) => crate::eternal_premodern_p2c_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::P2aV1(kind) => crate::eternal_premodern_p2a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::P1aV1(kind) => crate::eternal_premodern_p1a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::OutsideGameV1(kind) => crate::eternal_outside_game_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::AtraxaV1 { revealed, picked } => {
            let mut picked = picked.clone();
            let done = bindings.is_empty();
            picked.extend(bindings.first().copied());
            return stage_atraxa(
                state,
                continuation,
                choice.player,
                revealed.clone(),
                picked,
                choice.path.clone(),
                done,
            );
        }
        E3ChoiceKindV1::E5aV1(kind) => {
            crate::eternal_e5a_v1::choices::finish(state, continuation, choice, kind, bindings)
        }
        E3ChoiceKindV1::E7aV1(kind) => crate::eternal_legacy_e7a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::E8bV1(kind) => crate::eternal_pauper_e8b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::E9bV1(kind) => {
            crate::eternal_e9b_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        E3ChoiceKindV1::S1cV1(kind) => crate::eternal_sideboard_s1c_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::S1gV1(kind) => crate::eternal_sideboard_s1g_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C1aV1(kind) => {
            return crate::eternal_cube_c1a_v1::finish_selection(
                state,
                continuation,
                choice,
                kind,
                bindings,
            );
        }
        E3ChoiceKindV1::C1cV1(kind) => crate::eternal_cube_c1c_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C1bV1(kind) => crate::eternal_cube_c1b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
            selected,
        ),
        E3ChoiceKindV1::C3aV1(kind) => crate::eternal_cube_c3a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::S1oV1(kind) => crate::eternal_sideboard_s1o_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C5dV1(kind) => crate::eternal_cube_c5d_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C5bV1(kind) => crate::eternal_cube_c5b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::SurgicalExtractionV1 => crate::eternal_sideboard_s1a_v1::surgical::finish(
            state,
            continuation,
            choice,
            &bindings,
            crate::eternal_sideboard_s1a_v1::surgical::ExtractionV1::Surgical,
        ),
        E3ChoiceKindV1::ExtirpateV1 => crate::eternal_sideboard_s1a_v1::surgical::finish(
            state,
            continuation,
            choice,
            &bindings,
            crate::eternal_sideboard_s1a_v1::surgical::ExtractionV1::Extirpate,
        ),
        E3ChoiceKindV1::C6aGutSacrificeV1 => {
            crate::eternal_cube_c6a_v1::finish_gut_sacrifice(state, continuation, choice, bindings)
        }
        E3ChoiceKindV1::C6bV1(kind) => {
            crate::eternal_cube_c6b_v1::finish_selection(state, continuation, kind, bindings)
        }
        E3ChoiceKindV1::Pf1aV1(kind) => crate::eternal_pauper_pf1a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::Pf1bV1(kind) => crate::eternal_pauper_pf1b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C7aV1(kind) => crate::eternal_cube_c7a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C8aV1(kind) => crate::eternal_cube_c8a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C8cV1(kind) => crate::eternal_cube_c8c_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C9aV1(kind) => crate::eternal_cube_c9a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::C9cV1(kind) => crate::eternal_cube_c9c_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        #[cfg(feature = "popular-202612-fixtures")]
        E3ChoiceKindV1::PopularW09V1(kind) => {
            crate::popular_w09_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        E3ChoiceKindV1::PopularW10V1(kind) => {
            crate::popular_w10_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        E3ChoiceKindV1::PopularW08V1(kind) => {
            crate::popular_w08_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        E3ChoiceKindV1::PopularW04V1(kind) => {
            crate::popular_w04_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        E3ChoiceKindV1::PopularW07V1(kind) => {
            crate::popular_w07_v1::finish_selection(state, continuation, choice, kind, bindings)
        }
        E3ChoiceKindV1::Pf2aV1(kind) => crate::eternal_pauper_pf2a_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
        E3ChoiceKindV1::Pf2bV1(kind) => crate::eternal_pauper_pf2b_v1::finish_selection(
            state,
            continuation,
            choice,
            kind,
            bindings,
        ),
    }
    .map_err(StopV1::from)
}

/// Runs an E3 leaf inside the resumable interpreter. `Ok(true)` when it
/// staged a choice and the continuation must suspend.
pub(crate) fn drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    op: &EternalOpV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let result = try_drive(state, continuation, op, path);
    settle_resolution_result(state, continuation.ctx.source, result)
}

fn try_drive(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    op: &EternalOpV1,
    path: Vec<u16>,
) -> Result<bool, StopV1> {
    step_bound_v1::crossed_v1(state)?;
    match op {
        op if super::owned_draws_v1::recognizes(op) => {
            super::owned_draws_v1::begin(state, continuation, op, &path)?;
            Ok(false)
        }
        EternalOpV1::OwnedDrawCompletedV1 { ordinal } => {
            super::owned_draws_v1::complete(state, continuation, *ordinal, &path)?;
            Ok(continuation.choice.is_some())
        }
        EternalOpV1::MayImprintFromHandV1 => {
            let Some(contract) = continuation.ctx.ability_source_contract else {
                return Err("imprint lost its source".into());
            };
            let player = continuation.ctx.controller;
            let cards = hand_bindings(state, player, |def| {
                !def.has_type(CardType::Artifact) && !def.has_type(CardType::Land)
            });
            if cards.is_empty() {
                return Ok(false);
            }
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::ImprintV1 {
                        mox: ObjectLinkV4 {
                            object: contract.source,
                            zone_change_count: contract.zone_change_count,
                        },
                    },
                    player,
                    candidates: cards
                        .iter()
                        .map(|card| Target::Object(card.object))
                        .collect(),
                    bindings: cards,
                    min: 0,
                    max: 1,
                    ordered: false,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::ChangeTargetOfTargetSpellV1 => {
            let Some(Target::Object(spell)) = continuation.ctx.targets.first().copied() else {
                return Ok(false);
            };
            if !continuation.ctx.target_incarnation_matches(0, state) {
                return Ok(false);
            }
            let Some(item) = state
                .stack
                .iter()
                .find(|item| item.kind == StackItemKind::Spell && item.source == spell)
                .map(|item| item.v4.stack_item_id)
            else {
                return Ok(false);
            };
            // Misdirection itself can be the new target (#1346).
            let candidates = crate::engine::with_resolving_row_v1(
                state,
                &continuation.resolving_item,
                |state| crate::engine::spell_retarget_candidates_v1(state, item),
            );
            if candidates.is_empty() {
                // 115.7a: with no other legal target, the target is unchanged.
                return Ok(false);
            }
            let bindings = candidates
                .iter()
                .filter_map(|target| match *target {
                    Target::Object(object) => Some(bind(state, object)),
                    _ => None,
                })
                .collect();
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::RetargetSpellV1 { spell: item },
                    player: continuation.ctx.controller,
                    candidates,
                    bindings,
                    min: 1,
                    max: 1,
                    ordered: false,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::SearchBasicLandIfAtMostLandsV1 { lands } => {
            // "If you control four or fewer lands, search your library for a
            // basic land card, put it onto the battlefield tapped, then
            // shuffle." Checked as it resolves.
            if controlled_land_count(state, continuation.ctx.controller) <= usize::from(*lands) {
                continuation.frames.push(EffectFrame::Program {
                    op: EffectOp::SearchLibraryCardsToDestination {
                        player: PlayerRef::Controller,
                        filter: crate::effect::LibraryCardFilter::BasicLand,
                        max_targets: 1,
                        destination: crate::effect::LibrarySearchDestinationV1::Battlefield {
                            tapped: true,
                        },
                    },
                    path,
                });
            }
            Ok(false)
        }
        EternalOpV1::DoomsdayPileV1 => {
            let player = continuation.ctx.controller;
            let library = state.players[player.index()].library.as_slice();
            #[cfg(feature = "popular-202612-fixtures")]
            let library = if crate::popular_w09_v1::self_search_blocked(state, player, player) {
                &[]
            } else {
                library
            };
            let cards = library
                .iter()
                .copied()
                .chain(graveyard_card_ids(state, player))
                .map(|card| bind(state, card))
                .collect::<Vec<_>>();
            let count = cards.len().min(5);
            if count <= 1 && count == cards.len() {
                let chosen = cards.iter().map(|card| card.object).collect::<Vec<_>>();
                apply_doomsday(state, player, &chosen)?;
                return Ok(false);
            }
            let count = u16::try_from(count).unwrap_or(5);
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::DoomsdayV1,
                    player,
                    candidates: cards
                        .iter()
                        .map(|card| Target::Object(card.object))
                        .collect(),
                    bindings: cards,
                    min: count,
                    max: count,
                    ordered: true,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::ThassasOracleV1 => {
            let player = continuation.ctx.controller;
            let devotion = devotion_to_blue(state, player);
            let library = state.players[player.index()].library.clone();
            let looked = library
                .len()
                .min(usize::try_from(devotion).unwrap_or(usize::MAX));
            // Only the controller looks.
            state.reveal_library_top(player, player, looked);
            let prefix = library[..looked]
                .iter()
                .map(|&card| bind(state, card))
                .collect::<Vec<_>>();
            if prefix.is_empty() {
                apply_oracle(state, player, devotion, &prefix, None)?;
                return Ok(false);
            }
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::OracleV1 {
                        devotion,
                        prefix: prefix.clone(),
                    },
                    player,
                    candidates: prefix
                        .iter()
                        .map(|card| Target::Object(card.object))
                        .collect(),
                    bindings: prefix,
                    min: 0,
                    max: 1,
                    ordered: false,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::EnterRoomV1 { dungeon, room } => {
            dungeons::enter_selected_room(state, continuation, *dungeon, *room)?;
            Ok(false)
        }
        EternalOpV1::RoomAbilityV1 { dungeon, room } => {
            dungeons::resolve_room(state, continuation, *dungeon, *room, path)
        }
        EternalOpV1::RoomBoundV1 { dungeon, room, .. } => {
            dungeons::occurrences::validate_resolving(state, continuation)?;
            dungeons::resolve_room(state, continuation, *dungeon, *room, path)
        }
        EternalOpV1::AcererakEntersV1 => {
            dungeons::resolve_acererak_enters(state, continuation, path)?;
            Ok(false)
        }
        EternalOpV1::AcererakAttacksV1 => {
            dungeons::resolve_acererak_attacks(state, continuation, path)
        }
        EternalOpV1::AnnihilatorV1 { count } => {
            let defender = continuation.ctx.controller.opponent();
            if crate::eternal_cube_c9c_v1::opponent_effect_cant_cause_discard_or_sacrifice(
                state,
                continuation.ctx.controller,
                defender,
            ) {
                return Ok(false);
            }
            let permanents = controlled_permanents(state, defender);
            if permanents.len() <= usize::from(*count) {
                sacrifice_all(state, defender, &permanents)?;
                return Ok(false);
            }
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::AnnihilatorV1,
                    player: defender,
                    candidates: permanents
                        .iter()
                        .map(|permanent| Target::Object(permanent.object))
                        .collect(),
                    bindings: permanents,
                    min: u16::from(*count),
                    max: u16::from(*count),
                    ordered: false,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::AtraxaRevealV1 => {
            let player = continuation.ctx.controller;
            let library = state.players[player.index()].library.clone();
            let count = library.len().min(10);
            reveal_top_to_all(state, player, count);
            let revealed = library[..count]
                .iter()
                .map(|&card| bind(state, card))
                .collect();
            return stage_atraxa(
                state,
                continuation,
                player,
                revealed,
                Vec::new(),
                path,
                false,
            );
        }
        EternalOpV1::ShowAndTellV1 => {
            use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::show_and_tell;
            if show_and_tell::printed(&continuation.resolving_item) {
                if !path.is_empty() {
                    return Err("Show and Tell changed its native root".into());
                }
                // Round 23 (audit finding 11): a linked crossing string is
                // classified against the resolving world, not wrapped as a
                // refusal.
                return crate::linked_aura_operation_v1::resolve_show_and_tell(state, continuation)
                    .map_err(|refusal| step_bound_v1::classify_refusal_v1(state, refusal));
            }
            let first = state.active_player;
            stage_show_and_tell(
                state,
                continuation,
                &[first, first.opponent()],
                Vec::new(),
                path,
            )
        }
        EternalOpV1::SneakAttackV1 => {
            let Some(source) = continuation.ctx.ability_source_contract else {
                return Err("Sneak Attack lost its source".into());
            };
            let player = continuation.ctx.controller;
            let cards = hand_bindings(
                state,
                player,
                crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def,
            );
            if cards.is_empty() {
                return Ok(false);
            }
            offer(
                continuation,
                E3ChoiceV1 {
                    kind: E3ChoiceKindV1::SneakAttackV1 { source },
                    player,
                    candidates: cards
                        .iter()
                        .map(|card| Target::Object(card.object))
                        .collect(),
                    bindings: cards,
                    min: 0,
                    max: 1,
                    ordered: false,
                    path,
                    remaining: continuation.frames.clone(),
                },
            );
            Ok(true)
        }
        EternalOpV1::E5bV1(op) => {
            crate::eternal_legacy_e5b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E6aV1(op) => {
            crate::eternal_pauper_e6a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E5aV1(op) => {
            crate::eternal_e5a_v1::choices::drive(state, continuation, op, path)
        }
        EternalOpV1::E6bV1(op) => {
            crate::eternal_pauper_e6b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E7aV1(op) => {
            crate::eternal_legacy_e7a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E7bV1(op) => {
            return crate::eternal_vintage_e7b_v1::drive(state, continuation, op, path);
        }
        EternalOpV1::E8bV1(op) => {
            crate::eternal_pauper_e8b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E8aV1(op) => {
            return crate::eternal_legacy_e8a_v1::drive(state, continuation, op, path);
        }
        EternalOpV1::E9bV1(op) => crate::eternal_e9b_v1::drive(state, continuation, op, path),
        EternalOpV1::S1dV1(op) => {
            crate::eternal_sideboard_s1d_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1cV1(op) => {
            crate::eternal_sideboard_s1c_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1aV1(crate::eternal_sideboard_s1a_v1::S1aOpV1::SurgicalExtractionV1) => {
            crate::eternal_sideboard_s1a_v1::surgical::drive(
                state,
                continuation,
                path,
                crate::eternal_sideboard_s1a_v1::surgical::ExtractionV1::Surgical,
            )
        }
        EternalOpV1::S1bV1(op) => {
            crate::eternal_sideboard_s1b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::E9aV1(op) => {
            crate::eternal_legacy_e9a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P1bV1(op) => {
            crate::eternal_premodern_p1b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P2aV1(op) => {
            crate::eternal_premodern_p2a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P2cV1(op) => {
            crate::eternal_premodern_p2c_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P1aV1(op) => {
            crate::eternal_premodern_p1a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P3hV1(op) => {
            crate::eternal_premodern_p3h_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1nV1(op) => {
            crate::eternal_sideboard_s1n_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::C1aV1(op) => crate::eternal_cube_c1a_v1::drive(state, continuation, op, path),
        EternalOpV1::C1bV1(op) => crate::eternal_cube_c1b_v1::drive(state, continuation, op, path),
        EternalOpV1::C1cV1(op) => crate::eternal_cube_c1c_v1::drive(state, continuation, op, path),
        EternalOpV1::C2aV1(op) => crate::eternal_cube_c2a_v1::drive(state, continuation, op, path),
        EternalOpV1::C2bV1(op) => crate::eternal_cube_c2b_v1::drive(state, continuation, op, path),
        EternalOpV1::C2cV1(op) => crate::eternal_cube_c2c_v1::drive(state, continuation, op, path),
        EternalOpV1::C3aV1(op) => crate::eternal_cube_c3a_v1::drive(state, continuation, op, path),
        EternalOpV1::C3bV1(op) => crate::eternal_cube_c3b_v1::drive(state, continuation, op, path),
        EternalOpV1::C3cV1(op) => crate::eternal_cube_c3c_v1::drive(state, continuation, op, path),
        EternalOpV1::C4aV1(op) => crate::eternal_cube_c4a_v1::drive(state, continuation, op, path),
        EternalOpV1::C4bV1(op) => crate::eternal_cube_c4b_v1::drive(state, continuation, op, path),
        EternalOpV1::C4cV1(op) => crate::eternal_cube_c4c_v1::drive(state, continuation, op, path),
        EternalOpV1::S1oV1(op) => {
            crate::eternal_sideboard_s1o_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1qV1(op) => {
            crate::eternal_sideboard_s1q_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::C5aV1(op) => crate::eternal_cube_c5a_v1::drive(state, continuation, op, path),
        EternalOpV1::C5bV1(op) => crate::eternal_cube_c5b_v1::drive(state, continuation, op, path),
        EternalOpV1::C5cV1(op) => crate::eternal_cube_c5c_v1::drive(state, continuation, op, path),
        EternalOpV1::C5dV1(op) => crate::eternal_cube_c5d_v1::drive(state, continuation, op, path),
        EternalOpV1::C6aV1(op) => crate::eternal_cube_c6a_v1::drive(state, continuation, op, path),
        EternalOpV1::C6bV1(op) => crate::eternal_cube_c6b_v1::drive(state, continuation, op, path),
        EternalOpV1::C6cV1(op) => crate::eternal_cube_c6c_v1::drive(state, continuation, op, path),
        EternalOpV1::Pf1aV1(op) => {
            crate::eternal_pauper_pf1a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::Pf1bV1(op) => {
            crate::eternal_pauper_pf1b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::Pf1cV1(op) => {
            crate::eternal_pauper_pf1c_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::C7aV1(op) => crate::eternal_cube_c7a_v1::drive(state, continuation, op, path),
        EternalOpV1::C7bV1(op) => crate::eternal_cube_c7b_v1::drive(state, continuation, op, path),
        EternalOpV1::C7cV1(op) => crate::eternal_cube_c7c_v1::drive(state, continuation, op, path),
        EternalOpV1::C8aV1(op) => crate::eternal_cube_c8a_v1::drive(state, continuation, op, path),
        EternalOpV1::C8bV1(op) => crate::eternal_cube_c8b_v1::drive(state, continuation, op, path),
        EternalOpV1::C8cV1(op) => crate::eternal_cube_c8c_v1::drive(state, continuation, op, path),
        EternalOpV1::C9aV1(op) => crate::eternal_cube_c9a_v1::drive(state, continuation, op, path),
        EternalOpV1::C9bV1(op) => crate::eternal_cube_c9b_v1::drive(state, continuation, op, path),
        EternalOpV1::C9cV1(op) => crate::eternal_cube_c9c_v1::drive(state, continuation, op, path),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW09V1(op) => {
            crate::popular_w09_v1::drive(state, continuation, op, path)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW10V1(op) => {
            crate::popular_w10_v1::drive(state, continuation, op, path)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW06V1(op) => {
            crate::popular_w06_v1::drive(state, continuation, op, path)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW08V1(op) => {
            crate::popular_w08_v1::drive(state, continuation, op, path)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW04V1(op) => {
            crate::popular_w04_v1::drive(state, continuation, op, path)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW07V1(op) => {
            crate::popular_w07_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::Pf2aV1(op) => {
            crate::eternal_pauper_pf2a_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::Pf2bV1(op) => {
            crate::eternal_pauper_pf2b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::Pf2cV1(op) => {
            crate::eternal_pauper_pf2c_v1::execute(op, &continuation.ctx, state);
            Ok(false)
        }
        EternalOpV1::P3iV1(op) => {
            crate::eternal_premodern_p3i_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::DelayedUpkeepDrawV1 => crate::eternal_vintage_e7b_v1::dredge::drive_draws(
            state,
            continuation,
            PlayerRef::Controller,
            1,
            path,
        ),
        EternalOpV1::VintageV1(
            crate::eternal_vintage_v1::VintageOpV1::CovetedJewelChangesHandsV1,
        ) => {
            crate::eternal_vintage_v1::begin_coveted_jewel_draws(state, continuation, &path)?;
            Ok(false)
        }
        EternalOpV1::VintageV1(crate::eternal_vintage_v1::VintageOpV1::ParadoxicalOutcomeV1) => {
            crate::eternal_vintage_v1::paradoxical_outcome_v1::begin(state, continuation, &path)?;
            Ok(false)
        }
        EternalOpV1::VintageV1(
            crate::eternal_vintage_v1::VintageOpV1::ParadoxicalOutcomeDrawCompletedV1 { ordinal },
        ) => {
            crate::eternal_vintage_v1::paradoxical_outcome_v1::complete(
                state,
                continuation,
                *ordinal,
                &path,
            )?;
            Ok(false)
        }
        EternalOpV1::P2bV1(op) => {
            crate::eternal_premodern_p2b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::P2dV1(op) => {
            return crate::eternal_premodern_p2d_v1::drive(state, continuation, op, path);
        }
        EternalOpV1::P3bV1(op) => {
            crate::eternal_premodern_p3b_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1eV1(op) => {
            crate::eternal_sideboard_s1e_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1fV1(op) => {
            crate::eternal_sideboard_s1f_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::S1gV1(op) => {
            crate::eternal_sideboard_s1g_v1::drive(state, continuation, op, path)
        }
        EternalOpV1::OutsideGameV1(op) => {
            crate::eternal_outside_game_v1::drive(state, continuation, op, path)
        }
        other => {
            super::execute(other, &continuation.ctx, state)?;
            Ok(false)
        }
    }
    .map_err(StopV1::from)
}

/// Whether `op` may stage a choice, so its program enters the interpreter.
pub(crate) fn contains_player_choice(op: &EternalOpV1) -> bool {
    matches!(
        op,
        EternalOpV1::MayImprintFromHandV1
            | EternalOpV1::ChangeTargetOfTargetSpellV1
            | EternalOpV1::SearchBasicLandIfAtMostLandsV1 { .. }
            | EternalOpV1::DoomsdayPileV1
            | EternalOpV1::ThassasOracleV1
            | EternalOpV1::ShowAndTellV1
            | EternalOpV1::SneakAttackV1
            | EternalOpV1::AnnihilatorV1 { .. }
            | EternalOpV1::AtraxaRevealV1
            | EternalOpV1::RoomAbilityV1 { .. }
            | EternalOpV1::RoomBoundV1 { .. }
            | EternalOpV1::AcererakEntersV1
            | EternalOpV1::AcererakAttacksV1
    ) || matches!(op, EternalOpV1::E5bV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::E6aV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::E6bV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::E7bV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::E8aV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::E9aV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::P1bV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::P2aV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::P2cV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::P1aV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::P2bV1(op) if op.contains_player_choice())
        || matches!(op, EternalOpV1::OutsideGameV1(op) if op.contains_player_choice())
}

/// The cards (not tokens or copies) in `player`'s graveyard, in order.
fn graveyard_card_ids(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    state.players[player.index()]
        .graveyard
        .iter()
        .copied()
        .filter(|&card| {
            let object = state.objects.get(card);
            object.owner == player && !object.v4.is_token && object.spell_copy_origin.is_none()
        })
        .collect()
}

/// "The player wins the game": in a two-player game the opponent loses,
/// unless an opponent's effect forbids `player` from winning.
fn win_game(state: &mut GameState, player: PlayerId) {
    // The crossing guard first: a crossed interval scans no protection.
    if crate::step_bound_v1::allow_natural_terminal_v1(state)
        && !crate::game_outcome_protection_v1::cannot_win(state, player)
    {
        state.players[player.opponent().index()].has_lost = true;
    }
}

// ---- Doomsday ----------------------------------------------------------------------

/// Doomsday: "Search your library and graveyard for five cards and exile
/// the rest. Put the chosen cards on top of your library in any order. You
/// lose half your life, rounded up."
pub fn doomsday() -> EffectOp {
    EffectOp::Sequence(vec![
        eternal(EternalOpV1::DoomsdayPileV1),
        EffectOp::LoseHalfLifeRoundedUp {
            player: PlayerRef::Controller,
        },
    ])
}

/// Exiles every other card of `player`'s library and graveyard, then makes
/// `chosen` (first on top) the whole library. Only `player` knows its order.
fn apply_doomsday(
    state: &mut GameState,
    player: PlayerId,
    chosen: &[ObjectId],
) -> Result<(), StopV1> {
    let exiled = state.players[player.index()]
        .library
        .iter()
        .copied()
        .chain(graveyard_card_ids(state, player))
        .filter(|card| !chosen.contains(card))
        .map(|card| ProposedEvent::zone_change(card, Zone::Exile))
        .collect::<Vec<_>>();
    if !exiled.is_empty() {
        event::try_propose_and_commit_batch(state, exiled)?;
    }
    for &card in chosen {
        if state.objects.get(card).zone == Zone::Graveyard {
            event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Library))?;
        }
    }
    let library = &state.players[player.index()].library;
    if library.len() != chosen.len() || chosen.iter().any(|card| !library.contains(card)) {
        return Err("Doomsday's pile is not the whole library".into());
    }
    state.reorder_library_top(player, chosen, &[player])?;
    step_bound_v1::crossed_v1(state)?;
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w09_v1::self_search_blocked(state, player, player) {
        return Ok(());
    }
    #[cfg(feature = "eternal-fixtures")]
    crate::eternal_cube_c8c_v1::note_library_searched(state, player);
    Ok(())
}

// ---- Thassa's Oracle -----------------------------------------------------------------

/// "Each {U} in the mana costs of permanents you control counts toward
/// your devotion to blue." Permanents showing a face without a mana cost
/// count nothing.
pub(crate) fn devotion_to_blue(state: &GameState, player: PlayerId) -> u32 {
    let blue = |pip: &Pip| match *pip {
        Pip::Colored(color) | Pip::Phyrexian(color) | Pip::PhyrexianAnyColor(color) => {
            color == ManaColor::U
        }
        Pip::Hybrid(first, second) => first == ManaColor::U || second == ManaColor::U,
    };
    state.players[player.index()]
        .battlefield
        .iter()
        .map(|&permanent| {
            let object = state.objects.get(permanent);
            if object.v4.face_index != 0 || object.v4.face_down_v1.is_some() {
                return 0;
            }
            CARD_DEFS.get(object.card_def as usize).map_or(0, |def| {
                def.cost.pips.iter().filter(|pip| blue(pip)).count()
            })
        })
        .sum::<usize>()
        .try_into()
        .unwrap_or(u32::MAX)
}

/// Thassa's Oracle's entry: "look at the top X cards of your library,
/// where X is your devotion to blue. Put up to one of them on top of your
/// library and the rest on the bottom of your library in a random order. If
/// X is greater than or equal to the number of cards in your library, you
/// win the game."
fn thassas_oracle() -> EffectOp {
    eternal(EternalOpV1::ThassasOracleV1)
}

fn apply_oracle(
    state: &mut GameState,
    player: PlayerId,
    devotion: u32,
    prefix: &[EffectObjectBinding],
    kept: Option<ObjectId>,
) -> Result<(), String> {
    if !prefix.is_empty() {
        let expected = prefix
            .iter()
            .map(|card| ObjectLinkV4 {
                object: card.object,
                zone_change_count: card.expected_zone_change_count,
            })
            .collect::<Vec<_>>();
        let top = kept.into_iter().collect::<Vec<_>>();
        let bottom = prefix
            .iter()
            .map(|card| card.object)
            .filter(|card| Some(*card) != kept)
            .collect::<Vec<_>>();
        state.apply_scry_result(player, &expected, &top, &bottom)?;
        state
            .randomize_library_bottom_v1(player, bottom.len())
            .map_err(|error| error.to_string())?;
    }
    let library = u32::try_from(state.players[player.index()].library.len()).unwrap_or(u32::MAX);
    if devotion >= library {
        win_game(state, player);
    }
    Ok(())
}

// ---- Jace, Wielder of Mysteries ------------------------------------------------------

pub(crate) const JACE: &str = "Jace, Wielder of Mysteries";

/// Jace's +1: "Target player mills two cards. Draw a card."
pub fn jace_plus_one() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::MillCards {
            player: PlayerRef::Target(0),
            count: 2,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

/// Jace's -8: "Draw seven cards. Then if your library has no cards in it,
/// you win the game."
pub fn jace_minus_eight() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 7,
        },
        eternal(EternalOpV1::WinIfLibraryEmptyV1),
    ])
}

/// Jace's static ability: "If you would draw a card while your library has
/// no cards in it, you win the game instead."
pub(crate) fn wins_instead_of_drawing_from_empty_library(
    state: &GameState,
    player: PlayerId,
) -> bool {
    state.players[player.index()].library.is_empty()
        && jace_draw_replacement_source(state, player).is_some()
}

pub(crate) fn jace_draw_replacement_source(
    state: &GameState,
    player: PlayerId,
) -> Option<ObjectId> {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .find(|&permanent| {
            state.objects.get(permanent).controller == player
                && printed_battlefield_source(state, permanent, JACE)
        })
}

/// Applies Jace's replacement for a draw `player` would make.
pub(crate) fn replace_empty_library_draw(state: &mut GameState, player: PlayerId) {
    win_game(state, player);
}

// ---- Lion's Eye Diamond -----------------------------------------------------------------

/// "Activate only as an instant": while `player` holds priority with no
/// spell being cast, ability being activated or effect resolving.
pub(crate) fn instant_speed_mana_ability_allowed(state: &GameState, player: PlayerId) -> bool {
    state.priority_player == player
        && state.engine.pending_cast.is_none()
        && state.engine.pending_activation.is_none()
        && state.engine.pending_effect.is_none()
        && state.engine.pending_discard.is_none()
}

// ---- Ancient Tomb -------------------------------------------------------------
// "{T}: Add {C}{C}. This land deals 2 damage to you." is the generic rich
// mana ability (`build_eternal_v1::mana_ability_def_for`).

// ---- The One Ring ------------------------------------------------------------

/// "When The One Ring enters, if you cast it, you gain protection from
/// everything until your next turn."
fn one_ring_protection() -> EffectOp {
    eternal(EternalOpV1::ProtectionFromEverythingUntilYourNextTurnV1)
}

/// "At the beginning of your upkeep, you lose 1 life for each burden
/// counter on The One Ring."
fn one_ring_upkeep() -> EffectOp {
    eternal(EternalOpV1::LoseLifePerBurdenCounterV1)
}

/// "{T}: Put a burden counter on The One Ring, then draw a card for each
/// burden counter on The One Ring."
pub fn the_one_ring_draw() -> EffectOp {
    eternal(EternalOpV1::BurdenCounterThenDrawV1)
}

fn burden_count(state: &GameState, ring: ObjectLinkV4) -> u32 {
    e3(state)
        .and_then(|e3| {
            e3.burden_counters
                .iter()
                .find(|(entry, _)| *entry == ring)
                .map(|(_, count)| *count)
        })
        .unwrap_or(0)
}

fn ring_link(source: AbilitySourceContractV4) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    }
}

pub(super) fn ring_burden_count(state: &GameState, source: AbilitySourceContractV4) -> u32 {
    burden_count(state, ring_link(source))
}

pub(super) fn quote_ring_draw_count(state: &GameState, source: AbilitySourceContractV4) -> u32 {
    let ring = ring_link(source);
    burden_count(state, ring).saturating_add(u32::from(link_live(state, ring, Zone::Battlefield)))
}

pub(super) fn begin_ring_draws(state: &mut GameState, source: AbilitySourceContractV4) -> u32 {
    let ring = ring_link(source);
    let count = burden_count(state, ring);
    if !link_live(state, ring, Zone::Battlefield) {
        // The original incarnation's counters survive its departure as LKI.
        return count;
    }
    let total = count.saturating_add(1);
    let counters = &mut e3_mut(state).burden_counters;
    if let Some((_, count)) = counters.iter_mut().find(|(entry, _)| *entry == ring) {
        *count = total;
    } else {
        counters.push((ring, total));
    }
    total
}

/// Whether `player` has protection from everything (The One Ring).
pub(crate) fn player_protected(state: &GameState, player: PlayerId) -> bool {
    e3(state).is_some_and(|e3| e3.protected_players[player.index()])
}

/// Damage an E3 protection prevents: all damage to a player with
/// protection from everything, and damage from colored spells to Emrakul.
pub(crate) fn damage_prevented_by_protection(
    state: &GameState,
    source: ObjectId,
    target: Target,
) -> bool {
    let protected = match target {
        Target::Player(player) => player_protected(state, player),
        Target::Object(object) => {
            protected_from_spell(state, object, source)
                || crate::eternal_pauper_e6b_v1::protected_from_source(state, object, source)
                || crate::eternal_vintage_e7b_v1::statics::protected_from_source(
                    state, object, source,
                )
                // Devoted Caretaker (wave P2d).
                || crate::eternal_premodern_p2d_v1::statics::protected_from_source(
                    state, object, source,
                )
                // Figure of Fable (protection from opponents) and Hexdrinker
                // LEVEL 3-7 (protection from instants), Vintage Cube wave C9b.
                || crate::eternal_cube_c9b_v1::protected_from_damage(state, object, source)
        }
        Target::StackItem(_) => false,
    };
    protected || crate::eternal_e5a_v1::statics::damage_prevented(state, source, target)
}

// ---- Chrome Mox ----------------------------------------------------------------

/// "Imprint -- When this artifact enters, you may exile a nonartifact,
/// nonland card from your hand."
fn chrome_mox_imprint() -> EffectOp {
    eternal(EternalOpV1::MayImprintFromHandV1)
}

fn imprint(state: &mut GameState, mox: ObjectLinkV4, card: ObjectId) -> ChargeV1 {
    event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile))?;
    let live = state.objects.get(card);
    if live.zone != Zone::Exile {
        return Ok(());
    }
    let exiled = ObjectLinkV4 {
        object: card,
        zone_change_count: live.zone_change_count,
    };
    let e3 = e3_mut(state);
    e3.imprints.retain(|(entry, _)| *entry != mox);
    e3.imprints.push((mox, exiled));
    Ok(())
}

/// "{T}: Add one mana of any of the exiled card's colors." The colors a
/// Chrome Mox can add, empty for every other permanent.
pub(crate) fn imprint_mana_colors(state: &GameState, object: ObjectId) -> Vec<ManaColor> {
    let Some(e3) = e3(state) else {
        return Vec::new();
    };
    let Some(live) = state.objects.try_get(object) else {
        return Vec::new();
    };
    if live.zone != Zone::Battlefield || !printed_battlefield_source(state, object, CHROME_MOX) {
        return Vec::new();
    }
    let mox = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    let Some(&(_, card)) = e3.imprints.iter().find(|(entry, _)| *entry == mox) else {
        return Vec::new();
    };
    if !link_live(state, card, Zone::Exile) {
        return Vec::new();
    }
    let mask = crate::engine::object_color_mask(state, card.object);
    [
        ManaColor::W,
        ManaColor::U,
        ManaColor::B,
        ManaColor::R,
        ManaColor::G,
    ]
    .into_iter()
    .filter(|&color| mask & crate::card_def::mana_color_mask(color) != 0)
    .collect()
}

// ---- Misdirection --------------------------------------------------------------

/// Misdirection: "Change the target of target spell with a single target."
pub fn misdirection() -> EffectOp {
    eternal(EternalOpV1::ChangeTargetOfTargetSpellV1)
}

// ---- Sink into Stupor // Soporific Springs --------------------------------------

/// Sink into Stupor: "Return target spell or nonland permanent an opponent
/// controls to its owner's hand."
pub fn sink_into_stupor() -> EffectOp {
    EffectOp::MoveObject {
        object: crate::effect::ObjectRef::Target(0),
        to_zone: Zone::Hand,
    }
}

/// Modal double-faced cards whose back face is a land played from hand:
/// Sink into Stupor // Soporific Springs and wave E4's Witch Enchanter //
/// Witch-Blessed Meadow.
pub(crate) fn has_land_back_face(name: &str) -> bool {
    name == SINK_INTO_STUPOR
        || name == "Witch Enchanter"
        || crate::eternal_e9b_v1::has_land_back_face(name)
        || crate::eternal_legacy_e9a_v1::statics::has_land_back_face(name)
}

/// Whether `card` is a modal double-faced card in its owner's hand whose
/// land face can be played.
pub(crate) fn playable_land_back_face(state: &GameState, card: ObjectId) -> bool {
    state.objects.try_get(card).is_some_and(|live| {
        live.zone == Zone::Hand
            && CARD_DEFS
                .get(live.card_def as usize)
                .is_some_and(|def| def.is_executable() && has_land_back_face(def.name))
    })
}

/// Plays the land face of a modal double-faced card. "As this land enters,
/// you may pay 3 life. If you don't, it enters tapped." is asked right after
/// it enters, before anything else happens. Under Blood Moon the land has lost
/// that ability as it enters, so nobody is asked and the land isn't tapped for it
/// (614.12). Something else, such as Root Maze, can still tap it.
/// `removal_timestamp` still misses some of these effects (#1451, #1497).
pub(crate) fn play_land_back_face(
    state: &mut GameState,
    player: PlayerId,
    card: ObjectId,
) -> ChargeV1 {
    event::try_propose_and_commit(
        state,
        ProposedEvent::transformed_battlefield_return(card, 1, player),
    )?;
    let live = state.objects.get(card);
    if live.zone == Zone::Battlefield
        && live.v4.face_index == 1
        && crate::eternal_legacy_e8a_v1::statics::removal_timestamp(state, card).is_none()
    {
        let entering = link(state, card);
        e3_mut(state).springs_entering.push(entering);
        #[cfg(feature = "eternal-fixtures")]
        crate::engine::stage_eternal_entry_owner_v1(state);
    }
    Ok(())
}

/// The mana value of a permanent showing a modal double-faced card's back
/// face (0 for land faces, 6 for The Sensational She-Hulk). `None` for every
/// other object.
pub(crate) fn back_face_mana_value(state: &GameState, object: ObjectId) -> Option<u16> {
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield || live.v4.face_index != 1 {
        return None;
    }
    let name = CARD_DEFS.get(live.card_def as usize)?.name;
    if has_land_back_face(name) {
        Some(0)
    } else {
        crate::eternal_cube_c8a_v1::back_face_mana_value(name)
    }
}

/// The back face chosen by a spell cast. A land back or a face reached
/// only by transforming a permanent has no corresponding cast.
pub(crate) fn spell_back_face(def: &CardDef, method: CastMethodV4) -> Option<&TransformFaceDef> {
    if method != CastMethodV4::Alternative {
        return None;
    }
    match def.alt_cost?.condition {
        AltCostCondition::DisturbV1 => def.transform_face.as_ref(),
        AltCostCondition::Always if def.name == crate::eternal_cube_c8a_v1::JENNIFER_WALTERS => {
            def.transform_face.as_ref()
        }
        _ => None,
    }
}

/// Moving to the stack resets the source's stored subtypes to its front.
/// Read the chosen cast instead, without changing the saved source contract.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn stack_spell_back_face(
    state: &GameState,
    id: ObjectId,
    object: &crate::state::GameObject,
) -> Option<&'static TransformFaceDef> {
    if object.zone != Zone::Stack || object.v4.face_down_v1.is_some() {
        return None;
    }
    let def = CARD_DEFS.get(usize::from(object.card_def))?;
    let back = spell_back_face(def, CastMethodV4::Alternative)?;
    let alternative =
        if let Some(pending) = state.engine.pending_cast.as_ref().filter(|p| p.spell == id) {
            pending.cast_mode == Some(crate::engine::CastMode::Alternative)
        } else if object.spell_copy_origin.is_some() {
            state.stack.iter().any(|item| {
                item.kind == StackItemKind::Spell
                    && item.source == id
                    && item.v4.cast_method == Some(CastMethodV4::Alternative)
            })
        } else {
            object
                .v4
                .spell_cast_origin
                .and_then(|origin| origin.finalized_method)
                == Some(CastMethodV4::Alternative)
        };
    alternative.then_some(back)
}

// ---- Cavern of Souls -------------------------------------------------------------

/// Cavern, Secluded Courtyard and Shared Triumph offer the distinct creature
/// types on the chooser's own castable faces, in stable subtype order. A card
/// that is a copy of something else still counts as itself.
pub fn cavern_type_options(state: &GameState, player: PlayerId) -> Vec<Subtype> {
    let own = state.objects.iter().filter(|(_, object)| {
        object.owner == player && !object.v4.is_token && object.spell_copy_origin.is_none()
    });
    cavern_types_for_cards(
        own.map(|(id, _)| crate::standard_cards_v1::printing_beneath_copies(state, id)),
    )
}

/// The sealed actor supplies authenticated mainboard IDs here. It never
/// needs to reconstruct the menu from hidden objects in a live game.
pub(crate) fn cavern_types_for_cards(cards: impl Iterator<Item = u16>) -> Vec<Subtype> {
    let mut types: Vec<Subtype> = Vec::new();
    let mut add = |subtype: Subtype| {
        if !subtype.is_creature_type() {
            return;
        }
        // A shuffled library and the authenticated deck can visit case
        // twins in opposite orders. Choose the lower ID present in both
        // traversals, since Human (21) and HUMAN (19) straddle Hero (20).
        match types
            .iter_mut()
            .find(|known| known.same_subtype_as(subtype))
        {
            Some(known) if subtype.stable_id() < known.stable_id() => *known = subtype,
            Some(_) => {}
            None => types.push(subtype),
        }
    };
    for id in cards {
        let Some(def) = CARD_DEFS.get(usize::from(id)) else {
            continue;
        };
        if crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(def) {
            for &subtype in def.subtypes {
                add(subtype);
            }
            if crate::eternal_cube_c9c_v1::is_grist_card(def.name) {
                add(Subtype::Insect);
            }
        }
        if let Some(back) = spell_back_face(def, CastMethodV4::Alternative)
            .filter(|face| face.types.contains(&CardType::Creature))
        {
            for &subtype in back.subtypes {
                add(subtype);
            }
        }
    }
    types.sort_by_key(|subtype| subtype.stable_id());
    if types.is_empty() {
        types.push(Subtype::CREATURE_TYPES[0]);
    }
    types
}

/// The creature type chosen for `cavern`, if it is a Cavern of Souls that
/// has chosen one.
pub(crate) fn cavern_chosen_type(state: &GameState, cavern: ObjectId) -> Option<Subtype> {
    let live = state.objects.try_get(cavern)?;
    let entry = ObjectLinkV4 {
        object: cavern,
        zone_change_count: live.zone_change_count,
    };
    cavern_type_at_entry(state, entry)
}

/// Floating mana belongs to the entry that produced it, even after the
/// land leaves or returns with a different choice.
pub(crate) fn cavern_type_at_entry(state: &GameState, entry: ObjectLinkV4) -> Option<Subtype> {
    e3(state)?
        .cavern_types
        .iter()
        .find(|(cavern, _)| *cavern == entry)
        .map(|(_, subtype)| *subtype)
}

/// The as-enters choices still owed by permanents that have just entered
/// (Cavern of Souls' creature type, Soporific Springs' life payment), as a
/// decision for the next one.
pub(crate) fn entry_choice_decision(state: &GameState) -> Option<crate::engine::Decision> {
    entry_choice_issuer_v1(state).map(|(_, decision)| decision)
}

/// The legacy entry chain selects its live records while staging. Settlement
/// uses the staged source, so its cost does not depend on either the number
/// of possible entries or the size of a choice's menu.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn entry_choice_source_at_staging_v1(state: &GameState) -> Option<ObjectId> {
    use crate::eternal_legacy_e9a_v1::statics as e9a;

    let mox = || {
        let mox = crate::eternal_legacy_e7a_v1::live_mox_entry(state)?;
        let player = state.objects.try_get(mox.object)?.controller;
        let hand_len = state.players.get(player.index())?.hand.len();
        (hand_len < usize::from(u16::MAX)
            || crate::eternal_legacy_e7a_v1::hand_land_cards(state, player).len()
                < usize::from(u16::MAX))
        .then_some(mox.object)
    };
    let source = mox()
        .or_else(|| live_springs_entry(state).map(|entry| entry.object))
        .or_else(|| crate::eternal_lurrus_v1::needle_needing_name(state))
        .or_else(|| crate::eternal_e5a_v1::statics::emissary_needing_type(state))
        .or_else(|| crate::eternal_vintage_e7b_v1::dredge::choice_source_at_staging_v1(state))
        .or_else(|| crate::eternal_vintage_e7b_v1::statics::revoker_needing_name(state))
        .or_else(|| crate::eternal_legacy_e8a_v1::statics::lair_needing_color(state))
        .or_else(|| e9a::deeps_needing_choice(state))
        .or_else(|| e9a::painter_needing_color(state))
        .or_else(|| crate::eternal_premodern_p2a_v1::statics::pending_entry_source_v1(state))
        .or_else(|| crate::eternal_premodern_p2d_v1::statics::triumph_needing_type(state))
        .or_else(|| crate::eternal_premodern_p3b_v1::statics::plague_needing_type(state))
        .or_else(|| crate::eternal_premodern_p3e_v1::pending_entry_source_v1(state))
        .or_else(|| crate::eternal_premodern_p3f_v1::processor_needing_payment(state))
        .or_else(|| crate::eternal_sideboard_s1g_v1::moon_needing_name(state))
        .or_else(|| {
            crate::eternal_cube_c2a_v1::live_passage_pending(state).map(|entry| entry.object)
        })
        .or_else(|| crate::eternal_cube_c7b_v1::pending_combo_mana_source_v1(state))
        .or_else(|| crate::eternal_cube_c8b_v1::entry_choice_source_at_staging_v1(state));
    #[cfg(feature = "popular-202612-fixtures")]
    let source = source.or_else(|| crate::popular_w02_v1::behold_source(state));
    source.or_else(|| cavern_needing_type(state))
}

/// Which issuer of this chain owns a pending as-enters or Miracle choice
/// (FlatV9 interposed effect authority, design v8 B23 and B25). `Other` names
/// every issuer the pool cannot reach, which FlatV9 never admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EntryChoiceIssuerV1 {
    Miracle,
    MoxDiamond,
    /// Soporific Springs' land faces and the shocklands: the life fee.
    EntryLifePayment {
        fee: u8,
    },
    Painter,
    MultiversalPassageType,
    ViviOrnitier,
    PhantasmalImageCopy,
    SuperiorSpiderManCopy,
    Other,
}

/// [`entry_choice_decision`] with the issuer that produced the decision, in
/// the chain's exact order. Reads only.
pub(crate) fn entry_choice_issuer_v1(
    state: &GameState,
) -> Option<(EntryChoiceIssuerV1, crate::engine::Decision)> {
    use EntryChoiceIssuerV1 as I;
    // Miracle: whether to reveal a card drawn as its owner's first.
    if let Some(decision) = crate::eternal_legacy_e5b_v1::pending_decision(state) {
        return Some((I::Miracle, decision));
    }
    // Mox Diamond's discard.
    if let Some(decision) = crate::eternal_legacy_e7a_v1::entry_choice_decision(state) {
        return Some((I::MoxDiamond, decision));
    }
    if let Some(entering) = live_springs_entry(state) {
        let player = state.objects.get(entering.object).controller;
        // Option 1 pays the entry life cost (3 for the land faces, 2 for the
        // shocklands), which a player with less cannot pay (119.4).
        let cost = entry_life_cost(state, entering.object);
        let option_count = if state.players[player.index()].life >= cost {
            2
        } else {
            1
        };
        return Some((
            I::EntryLifePayment {
                fee: u8::try_from(cost).unwrap_or(u8::MAX),
            },
            crate::engine::Decision::ChooseEffectOption {
                player,
                source: entering.object,
                option_count,
            },
        ));
    }
    // Pithing Needle: "As this artifact enters, choose a card name."
    if let Some(decision) = crate::eternal_lurrus_v1::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Serra's Emissary: "As this creature enters, choose a card type."
    if let Some(decision) = crate::eternal_e5a_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // The draw step's dredge choice; Phyrexian Revoker's name.
    if let Some(decision) = crate::eternal_vintage_e7b_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Valgavoth's Lair's color.
    if let Some(decision) = crate::eternal_legacy_e8a_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Echoing Deeps' copy; Painter's Servant's color.
    if let Some(decision) = crate::eternal_legacy_e9a_v1::statics::entry_choice_decision(state) {
        let issuer = if crate::eternal_legacy_e9a_v1::statics::painter_needs_color_v1(state) {
            I::Painter
        } else {
            I::Other
        };
        return Some((issuer, decision));
    }
    // Bane of the Living's X (Premodern wave P2a).
    if let Some(decision) = crate::eternal_premodern_p2a_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Shared Triumph's creature type (Premodern wave P2d).
    if let Some(decision) = crate::eternal_premodern_p2d_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Engineered Plague's creature type (Premodern sideboard wave P3b).
    if let Some(decision) = crate::eternal_premodern_p3b_v1::statics::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Winter Orb's untap step land (Premodern sideboard wave P3e).
    if let Some(decision) = crate::eternal_premodern_p3e_v1::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Phyrexian Processor's life payment (Premodern sideboard wave P3f).
    if let Some(decision) = crate::eternal_premodern_p3f_v1::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Alpine Moon's land name (Legacy sideboard wave S1g).
    if let Some(decision) = crate::eternal_sideboard_s1g_v1::entry_choice_decision(state) {
        return Some((I::Other, decision));
    }
    // Multiversal Passage's basic land type (Vintage Cube wave C2a).
    if let Some(decision) = crate::eternal_cube_c2a_v1::entry_choice_decision(state) {
        return Some((I::MultiversalPassageType, decision));
    }
    // Vivi Ornitier's dynamic mana combination choice (Vintage Cube wave C7b).
    if let Some(decision) = crate::eternal_cube_c7b_v1::entry_choice_decision(state) {
        return Some((I::ViviOrnitier, decision));
    }
    // Phantasmal Image and Superior Spider-Man as-enters copies (Vintage Cube
    // wave C8b).
    if let Some(decision) = crate::eternal_cube_c8b_v1::entry_choice_decision(state) {
        let issuer = match crate::eternal_cube_c8b_v1::entry_copy_choice_v1(state) {
            Some((true, _)) => I::PhantasmalImageCopy,
            Some((false, _)) => I::SuperiorSpiderManCopy,
            None => I::Other,
        };
        return Some((issuer, decision));
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(decision) = crate::popular_w02_v1::behold_decision(state) {
        return Some((I::Other, decision));
    }
    let cavern = cavern_needing_type(state)?;
    let player = state.objects.get(cavern).controller;
    Some((
        I::Other,
        crate::engine::Decision::ChooseEffectOption {
            player,
            source: cavern,
            option_count: u16::try_from(cavern_type_options(state, player).len())
                .unwrap_or(u16::MAX),
        },
    ))
}

fn cavern_needing_type(state: &GameState) -> Option<ObjectId> {
    let id = card_id_by_name(CAVERN_OF_SOULS)?;
    [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
        .find(|&object| {
            let card_def = state.objects.get(object).card_def;
            // Wave E9b's Secluded Courtyard chooses its type the same way.
            (card_def == id || crate::eternal_e9b_v1::chooses_creature_type(card_def))
                && cavern_chosen_type(state, object).is_none()
        })
}

fn live_springs_entry(state: &GameState) -> Option<ObjectLinkV4> {
    e3(state)?
        .springs_entering
        .iter()
        .copied()
        .find(|&entering| link_live(state, entering, Zone::Battlefield))
}

/// The life an "as this enters, you may pay N life. If you don't, it enters
/// tapped" land asks for: 2 for the shocklands and Multiversal Passage
/// (Vintage Cube wave C2a), 3 for the modal land faces.
fn entry_life_cost(state: &GameState, object: ObjectId) -> i32 {
    state
        .objects
        .try_get(object)
        .and_then(|live| CARD_DEFS.get(live.card_def as usize))
        .and_then(|def| crate::eternal_cube_c2a_v1::as_enters_life_cost(def.name))
        .unwrap_or(3)
}

/// Starts the as-enters life payment of a land that just entered the
/// battlefield (the shocklands and Multiversal Passage). A controller with
/// too little life to pay cannot be offered the choice: the land simply
/// enters tapped.
pub(crate) fn note_life_entry(state: &mut GameState, object: ObjectId) {
    let player = state.objects.get(object).controller;
    if state.players[player.index()].life >= entry_life_cost(state, object) {
        let entering = link(state, object);
        let list = &mut e3_mut(state).springs_entering;
        if !list.contains(&entering) {
            list.push(entering);
            #[cfg(feature = "eternal-fixtures")]
            crate::engine::stage_eternal_entry_owner_v1(state);
        }
    } else {
        state.objects.get_mut(object).tapped = true;
    }
}

/// Whether an as-enters choice is pending.
pub(crate) fn entry_choice_pending(state: &GameState) -> bool {
    entry_choice_decision(state).is_some()
}

/// Answers the pending as-enters choice.
pub(crate) fn answer_entry_choice(state: &mut GameState, option: u16) -> Result<(), String> {
    let result = answer_entry_choice_inner(state, option);
    #[cfg(feature = "eternal-fixtures")]
    if result.is_ok() && !crate::step_bound_v1::work_exceeded_v1(state) {
        crate::engine::stage_eternal_entry_owner_v1(state);
    }
    result
}

fn answer_entry_choice_inner(state: &mut GameState, option: u16) -> Result<(), String> {
    if crate::eternal_legacy_e7a_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if let Some(entering) = live_springs_entry(state) {
        let player = state.objects.get(entering.object).controller;
        let cost = entry_life_cost(state, entering.object);
        if option == 1 && state.players[player.index()].life < cost {
            return Err(format!("the land needs {cost} life to pay"));
        }
        if option > 1 {
            return Err("the land face's life payment has two options".to_string());
        }
        let still_entering = e3(state)
            .map(|e3| {
                e3.springs_entering
                    .iter()
                    .copied()
                    .filter(|&other| {
                        other != entering && link_live(state, other, Zone::Battlefield)
                    })
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        e3_mut(state).springs_entering = still_entering;
        // A game saved before #1752 can still ask this about a land face that
        // entered under Blood Moon. If `removal_timestamp` finds the effect,
        // neither answer changes whether the land is tapped, and nobody pays.
        if state.objects.get(entering.object).v4.face_index == 1
            && crate::eternal_legacy_e8a_v1::statics::removal_timestamp(state, entering.object)
                .is_some()
        {
            return Ok(());
        }
        if option == 0 {
            // "If you don't, it enters tapped."
            if !state.objects.get(entering.object).tapped {
                event::propose_and_commit(state, ProposedEvent::tap(entering.object));
            }
        } else {
            event::propose_and_commit(state, ProposedEvent::life_loss(player, cost));
        }
        return Ok(());
    }
    if crate::eternal_lurrus_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_e5a_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_vintage_e7b_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_legacy_e8a_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_legacy_e9a_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_premodern_p2a_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_premodern_p2d_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_premodern_p3b_v1::statics::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_premodern_p3e_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_premodern_p3f_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_sideboard_s1g_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_cube_c2a_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_cube_c7b_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    if crate::eternal_cube_c8b_v1::answer_entry_choice(state, option)? {
        return Ok(());
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w02_v1::answer_behold(state, option)? {
        return Ok(());
    }
    let cavern = cavern_needing_type(state).ok_or("no as-enters choice is pending")?;
    let player = state.objects.get(cavern).controller;
    let options = cavern_type_options(state, player);
    let subtype = *options
        .get(usize::from(option))
        .ok_or("creature type option is out of range")?;
    let entry = link(state, cavern);
    let floating: Vec<_> = state
        .players
        .iter()
        .flat_map(|seat| &seat.restricted_mana_pool.0)
        .filter(|unit| unit.source.object == cavern)
        .map(|unit| unit.source)
        .collect();
    let e3 = e3_mut(state);
    e3.cavern_types
        .retain(|(old, _)| old.object != cavern || floating.contains(old));
    e3.cavern_types.push((entry, subtype));
    Ok(())
}

/// Inspect the selected creature spell and its final payment before pool
/// indices disappear or a nonmana cost moves the source. A granted mana
/// ability may supply a color even when Cavern's own ability cannot.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn paid_with_cavern(
    state: &GameState,
    player: PlayerId,
    plan: &crate::mana::PaymentPlan,
    spell_subtypes: &[u16],
) -> bool {
    let Some(cavern) = card_id_by_name(CAVERN_OF_SOULS) else {
        return false;
    };
    plan.taps.iter().any(|&(source, color)| {
        color != ManaColor::C
            && !plan.granted_taps.contains(&source)
            && state.objects.get(source).card_def == cavern
            && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
            && crate::standard_cards_v1::mana_abilities_active(
                state,
                source,
                &CARD_DEFS[cavern as usize],
            )
            && cavern_chosen_type(state, source)
                .is_some_and(|ty| ty.is_in_subtype_ids(spell_subtypes))
    }) || plan.restricted_pool_used.iter().any(|&index| {
        state.players[player.index()]
            .restricted_mana_pool
            .0
            .get(index)
            .is_some_and(|unit| {
                unit.source_card_def == cavern
                    && unit.restriction
                        == crate::card_def::ManaSpendRestrictionDef::CreatureSpellOfChosenTypeV1
            })
    })
}

/// Marks the spell `spell` on the stack as one that can't be countered, as a
/// Cavern of Souls does (Delighted Halfling, Vintage Cube wave C5a).
pub(crate) fn mark_spell_uncounterable(state: &mut GameState, spell: ObjectId) {
    let spell = link(state, spell);
    let e3 = e3_mut(state);
    if !e3.uncounterable_spells.contains(&spell) {
        e3.uncounterable_spells.push(spell);
    }
}

/// Whether the spell `object` on the stack can't be countered by an E3
/// effect (Cavern of Souls, Veil of Summer).
pub(crate) fn spell_cannot_be_countered(state: &GameState, object: ObjectId) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    let entry = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    e3(state).is_some_and(|e3| e3.uncounterable_spells.contains(&entry))
        || active_veils(state, live.controller).next().is_some()
        || crate::eternal_lurrus_v1::spell_cannot_be_countered(state, object)
}

// ---- Triggers and op execution ---------------------------------------------------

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

const fn eternal_trigger(
    condition: EternalTriggerV1,
    effect: fn() -> EffectOp,
) -> TriggeredAbilityDef {
    trigger(
        TriggerCondition::StandardV1(crate::standard_cards_v1::StandardTriggerV1::EternalV1(
            condition,
        )),
        effect,
    )
}

const THE_ONE_RING_TRIGGERS: [TriggeredAbilityDef; 2] = [
    eternal_trigger(EternalTriggerV1::EntersAfterCastV1, one_ring_protection),
    trigger(
        TriggerCondition::BeginningOfUpkeep {
            controller_only: true,
        },
        one_ring_upkeep,
    ),
];
const CHROME_MOX_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, chrome_mox_imprint)];
const THASSAS_ORACLE_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, thassas_oracle)];
/// Storm: "When you cast this spell, copy it ..." functions from the stack.
const FLUSTERSTORM_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    home_zone: Zone::Stack,
    ..trigger(TriggerCondition::CastSelf, storm_trigger)
}];
/// Emrakul: "When you cast this spell, take an extra turn after this one",
/// annihilator 6, and "When Emrakul is put into a graveyard from anywhere,
/// its owner shuffles their graveyard into their library."
const EMRAKUL_TRIGGERS: [TriggeredAbilityDef; 3] = [
    TriggeredAbilityDef {
        home_zone: Zone::Stack,
        ..trigger(TriggerCondition::CastSelf, crate::extra_turn_v1::recipe)
    },
    trigger(TriggerCondition::Attacks, annihilator_six),
    TriggeredAbilityDef {
        home_zone: Zone::Graveyard,
        ..eternal_trigger(
            EternalTriggerV1::PutIntoGraveyardFromAnywhereV1,
            shuffle_graveyard_into_library,
        )
    },
];
const ATRAXA_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(TriggerCondition::Etb, atraxa_reveal)];
const RAPH_AND_MIKEY_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Attacks, raph_and_mikey_attack)];
/// Acererak: "When Acererak enters, if you haven't completed Tomb of
/// Annihilation, return Acererak to its owner's hand and venture into the
/// dungeon." and its attack trigger.
const ACERERAK_TRIGGERS: [TriggeredAbilityDef; 2] = [
    eternal_trigger(
        EternalTriggerV1::EntersIfTombNotCompletedV1,
        dungeons::acererak_enters,
    ),
    trigger(TriggerCondition::Attacks, dungeons::acererak_attacks),
];

pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        THE_ONE_RING => &THE_ONE_RING_TRIGGERS,
        CHROME_MOX => &CHROME_MOX_TRIGGERS,
        FLUSTERSTORM | BRAIN_FREEZE | TENDRILS_OF_AGONY | GALVANIC_RELAY | GRAPESHOT
        | EMPTY_THE_WARRENS | SCATTERSHOT => &FLUSTERSTORM_TRIGGERS,
        THASSAS_ORACLE => &THASSAS_ORACLE_TRIGGERS,
        EMRAKUL => &EMRAKUL_TRIGGERS,
        ATRAXA => &ATRAXA_TRIGGERS,
        RAPH_AND_MIKEY => &RAPH_AND_MIKEY_TRIGGERS,
        dungeons::ACERERAK => &ACERERAK_TRIGGERS,
        _ => &[],
    }
}

pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    match name {
        dungeons::ACERERAK => Some(dungeons::trigger_target_spec(effect)),
        THE_ONE_RING | CHROME_MOX | CITY_OF_TRAITORS | FLUSTERSTORM | BRAIN_FREEZE
        | TENDRILS_OF_AGONY | GALVANIC_RELAY | GRAPESHOT | EMPTY_THE_WARRENS | THASSAS_ORACLE
        | EMRAKUL | ATRAXA | RAPH_AND_MIKEY | SCATTERSHOT => Some(TargetSpec::None),
        _ => None,
    }
}

/// Matches the E3 trigger conditions. `source` is the trigger's source.
pub(crate) fn trigger_matches(
    condition: EternalTriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    match condition {
        EternalTriggerV1::EntersAfterCastV1 => {
            // "if you cast it": a permanent spell resolving enters from the
            // stack. The condition cannot change before resolution.
            matches!(
                events[index],
                CommittedEvent::ZoneChange {
                    object,
                    from: Zone::Stack,
                    to: Zone::Battlefield,
                    ..
                } if object == source
            ) && state.objects.get(source).spell_copy_origin.is_none()
        }
        EternalTriggerV1::EntersIfTombNotCompletedV1 => {
            matches!(
                events[index],
                CommittedEvent::ZoneChange {
                    object,
                    to: Zone::Battlefield,
                    ..
                } if object == source
            ) && dungeons::acererak_entered(state, source)
        }
        EternalTriggerV1::PutIntoGraveyardFromAnywhereV1 => {
            // Emrakul: functions from the graveyard it was just put into.
            let live = state.objects.get(source);
            matches!(
                events[index],
                CommittedEvent::ZoneChange {
                    object,
                    to: Zone::Graveyard,
                    ..
                } if object == source
            ) && live.zone == Zone::Graveyard
                && state.players[live.owner.index()]
                    .graveyard
                    .contains(&source)
                && !live.v4.is_token
                && live.spell_copy_origin.is_none()
                && printed(state, source).name == EMRAKUL
        }
        _ => false,
    }
}

pub(crate) fn execute(op: &EternalOpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        EternalOpV1::ProtectionFromEverythingUntilYourNextTurnV1 => {
            e3_mut(state).protected_players[ctx.controller.index()] = true;
        }
        EternalOpV1::LoseLifePerBurdenCounterV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                return;
            };
            let count = ring_burden_count(state, contract);
            if count > 0 {
                event::propose_and_commit(
                    state,
                    ProposedEvent::life_loss(
                        ctx.controller,
                        i32::try_from(count).unwrap_or(i32::MAX),
                    ),
                );
            }
        }
        EternalOpV1::BurdenCounterThenDrawV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                halt(state, ctx.source);
                return;
            };
            let count = begin_ring_draws(state, contract);
            super::owned_draws_v1::draw_uninterrupted(state, ctx.controller, count);
        }
        EternalOpV1::SacrificeSourceV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                return;
            };
            let source = ObjectLinkV4 {
                object: contract.source,
                zone_change_count: contract.zone_change_count,
            };
            if link_live(state, source, Zone::Battlefield)
                && state.objects.get(source.object).controller == ctx.controller
            {
                event::log_sacrifice(state, source.object);
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change(source.object, Zone::Graveyard),
                );
            }
        }
        EternalOpV1::VeilOfSummerV1 => {
            let player = ctx.controller;
            if !opponent_cast_blue_or_black_spell_this_turn(state, player)
                || super::owned_draws_v1::draw_uninterrupted(state, player, 1)
            {
                apply_veil_protection(state, player);
            }
        }
        EternalOpV1::EnterRoomV1 { .. } => halt(state, ctx.source),
        EternalOpV1::RevealUntilCreatureAttackingV1 => {
            match reveal_until_creature_attacking(state, ctx.controller) {
                Ok(()) => {}
                Err(StopV1::Crossed(crossed)) => {
                    crossed.settle_at(state, ctx.source);
                }
                Err(StopV1::Refused(_)) => halt(state, ctx.source),
            }
        }
        EternalOpV1::WinIfLibraryEmptyV1 => {
            if state.players[ctx.controller.index()].library.is_empty() {
                win_game(state, ctx.controller);
            }
        }
        EternalOpV1::MayImprintFromHandV1
        | EternalOpV1::ChangeTargetOfTargetSpellV1
        | EternalOpV1::SearchBasicLandIfAtMostLandsV1 { .. }
        | EternalOpV1::DoomsdayPileV1
        | EternalOpV1::ThassasOracleV1
        | EternalOpV1::ShowAndTellV1
        | EternalOpV1::SneakAttackV1
        | EternalOpV1::AnnihilatorV1 { .. }
        | EternalOpV1::AtraxaRevealV1
        | EternalOpV1::RoomAbilityV1 { .. }
        | EternalOpV1::RoomBoundV1 { .. }
        | EternalOpV1::AcererakEntersV1
        | EternalOpV1::AcererakAttacksV1 => {
            // Choice leaves run only inside the resumable interpreter.
            halt(state, ctx.source);
        }
        _ => halt(state, ctx.source),
    }
}

/// The beginning of `player`'s turn ends their "until your next turn"
/// effects.
pub(crate) fn begin_turn(state: &mut GameState, player: PlayerId) {
    if let Some(e3) = state.eternal_v1.as_mut().and_then(|e| e.e3.as_deref_mut()) {
        e3.protected_players[player.index()] = false;
        e3.weakened.retain(|effect| effect.holder != player);
        e3.pacified.retain(|effect| effect.holder != player);
        // Veil of Summer lasts "this turn". Its records carry the turn key,
        // which both turns of a round share, so a new turn ends them all.
        e3.veils.clear();
        // Casts still count during cleanup priority, even after protection
        // expires. Only the next turn starts a new cast history.
        e3.veil_casts = VeilCastsV1::default();
    }
}

/// Whether `player` may be targeted by `controller`'s spell or ability from
/// `source` under E3 protections: The One Ring's protection from
/// everything, Veil of Summer's hexproof from blue and from black.
pub(crate) fn player_targetable(
    state: &GameState,
    player: PlayerId,
    controller: PlayerId,
    source: Option<ObjectId>,
) -> bool {
    !player_protected(state, player)
        // Solitary Confinement and True Believer: "You have shroud."
        // (Premodern waves P1b and P3a)
        && !crate::eternal_premodern_p1b_v1::statics::player_has_shroud(state, player)
        // Leyline of Sanctity: "You have hexproof." (wave S1b)
        && (controller == player || !crate::eternal_sideboard_s1b_v1::player_hexproof(state, player))
        && (controller == player
            || active_veils(state, player).next().is_none()
            || !source_blue_or_black(state, source))
        // Serra's Emissary: protection from the chosen card type.
        && !source.is_some_and(|source| {
            crate::eternal_e5a_v1::statics::player_protected_from(state, player, source)
        })
}

/// Whether `object` may be targeted by `controller`'s spell or ability from
/// `source` under E3 protections (Veil of Summer's hexproof from blue and
/// from black).
pub(crate) fn object_targetable(
    state: &GameState,
    object: ObjectId,
    controller: PlayerId,
    source: Option<ObjectId>,
) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return true;
    };
    // Serra's Emissary: creatures with protection from the chosen card type.
    if source.is_some_and(|source| {
        crate::eternal_e5a_v1::statics::object_protected_from(state, object, source)
    }) {
        return false;
    }
    // Figure of Fable: protection from each of your opponents (Vintage Cube
    // wave C9b).
    if live.zone == Zone::Battlefield
        && crate::eternal_cube_c9b_v1::protected_from_targeting(state, object, controller)
    {
        return false;
    }
    // Benevolent Blessing's protection from a color, Stonecoil Serpent's
    // protection from multicolored.
    if live.zone == Zone::Battlefield
        && source.is_some_and(|source| {
            crate::eternal_pauper_e6b_v1::protected_from_source(state, object, source)
                || crate::eternal_vintage_e7b_v1::statics::protected_from_source(
                    state, object, source,
                )
                // Devoted Caretaker (wave P2d).
                || crate::eternal_premodern_p2d_v1::statics::protected_from_source(
                    state, object, source,
                )
        })
    {
        return false;
    }
    if live.controller == controller || live.zone != Zone::Battlefield {
        return true;
    }
    let entry = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    !(active_veils(state, live.controller).any(|veil| veil.permanents.contains(&entry))
        && source_blue_or_black(state, source))
}

// ---- Veil of Summer ---------------------------------------------------------------

/// Veil of Summer: "Draw a card if an opponent has cast a blue or black
/// spell this turn. Spells you control can't be countered this turn. You
/// and permanents you control gain hexproof from blue and from black until
/// end of turn."
pub fn veil_of_summer() -> EffectOp {
    eternal(EternalOpV1::VeilOfSummerV1)
}

fn blue_or_black_mask() -> u8 {
    crate::card_def::mana_color_mask(ManaColor::U) | crate::card_def::mana_color_mask(ManaColor::B)
}

fn printed_blue_or_black(def: &crate::card_def::CardDef) -> bool {
    crate::card_def::mana_colors_mask(def.colors) & blue_or_black_mask() != 0
}

fn printed_veil_casts(state: &GameState, skip_latest_cast: bool) -> [bool; 2] {
    let mut casts = [false; 2];
    for (caster, def) in crate::eternal_e5a_v1::cast_printings_this_turn(state, skip_latest_cast) {
        casts[caster.index()] |= printed_blue_or_black(def);
    }
    casts
}

/// A split half, Painter's Servant or Mycosynth Lattice can change the
/// answer. Capture it while the finalized spell is still on the stack.
fn note_veil_cast(state: &mut GameState, spell: ObjectId, caster: PlayerId, printed: bool) {
    let qualifies = crate::engine::object_color_mask(state, spell) & blue_or_black_mask() != 0;
    let mut casts = match e3(state).and_then(|e3| e3.veil_casts.0) {
        Some(casts) if qualifies => casts,
        // SpellCast is already in history. Seed both players from the
        // earlier casts, excluding this one's potentially misleading card.
        None if qualifies != printed => printed_veil_casts(state, true),
        _ => return,
    };
    if !casts[caster.index()] {
        casts[caster.index()] = qualifies;
        e3_mut(state).veil_casts = VeilCastsV1(Some(casts));
    }
}

/// Whether an opponent of `player` cast a blue or black spell this turn.
pub(super) fn opponent_cast_blue_or_black_spell_this_turn(
    state: &GameState,
    player: PlayerId,
) -> bool {
    let casts = e3(state)
        .and_then(|e3| e3.veil_casts.0)
        .unwrap_or_else(|| printed_veil_casts(state, false));
    casts[player.opponent().index()]
}

pub(super) fn apply_veil_protection(state: &mut GameState, player: PlayerId) {
    let permanents = state.players[player.index()]
        .battlefield
        .iter()
        .map(|&object| link(state, object))
        .collect();
    let turn = state.turn_key_v1();
    let e3 = e3_mut(state);
    e3.veils.retain(|veil| veil.turn == turn);
    e3.veils.push(VeilV1 {
        player,
        turn,
        permanents,
    });
}

fn active_veils(state: &GameState, player: PlayerId) -> impl Iterator<Item = &VeilV1> {
    let turn = state.turn_key_v1();
    e3(state)
        .into_iter()
        .flat_map(|e3| e3.veils.iter())
        .filter(move |veil| veil.player == player && veil.turn == turn)
}

/// Veil's current shield tested against an original departed source's colors.
pub(crate) fn veil_protects_from_colors(
    state: &GameState,
    target: Target,
    controller: PlayerId,
    colors: u8,
) -> bool {
    if colors & blue_or_black_mask() == 0 {
        return false;
    }
    match target {
        Target::Player(player) => {
            player != controller && active_veils(state, player).next().is_some()
        }
        Target::Object(object) => state.objects.try_get(object).is_some_and(|live| {
            live.zone == Zone::Battlefield
                && live.controller != controller
                && active_veils(state, live.controller).any(|veil| {
                    veil.permanents.contains(&ObjectLinkV4 {
                        object,
                        zone_change_count: live.zone_change_count,
                    })
                })
        }),
        Target::StackItem(_) => false,
    }
}

/// Whether a targeting source is blue or black.
fn source_blue_or_black(state: &GameState, source: Option<ObjectId>) -> bool {
    source.is_some_and(|source| {
        state.objects.try_get(source).is_some()
            && crate::engine::object_color_mask(state, source) & blue_or_black_mask() != 0
    })
}

// ---- Edge of Autumn --------------------------------------------------------------

fn controlled_land_count(state: &GameState, player: PlayerId) -> usize {
    state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&object| crate::engine::object_has_type(state, object, CardType::Land))
        .count()
}

/// Edge of Autumn's spell ability. Its cycling is an activated ability.
pub fn edge_of_autumn() -> EffectOp {
    eternal(EternalOpV1::SearchBasicLandIfAtMostLandsV1 { lands: 4 })
}

// ---- Dark Ritual, Personal Tutor ---------------------------------------------------

/// Dark Ritual: "Add {B}{B}{B}."
pub fn dark_ritual() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::B, ManaColor::B, ManaColor::B],
    }
}

/// Personal Tutor: "Search your library for a sorcery card, reveal it, then
/// shuffle and put that card on top."
pub fn personal_tutor() -> EffectOp {
    EffectOp::SearchLibraryCardsToDestination {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::CardWithTypeV1(CardType::Sorcery),
        max_targets: 1,
        destination: crate::effect::LibrarySearchDestinationV1::LibraryTopAfterShuffle,
    }
}

// ---- Flusterstorm and Storm copies -------------------------------------------------

/// Cards with Storm in this module.
pub(crate) fn has_storm(name: &str) -> bool {
    name == FLUSTERSTORM
        || name == BRAIN_FREEZE
        || name == TENDRILS_OF_AGONY
        || name == GALVANIC_RELAY
        || name == GRAPESHOT
        || name == EMPTY_THE_WARRENS
        || name == SCATTERSHOT
}

/// Whether a Storm trigger copies a targeted spell, whose copies may choose
/// new targets.
pub(crate) fn targeted_storm(binding: &crate::effect::StormCopyBindingV1) -> bool {
    targeted_storm_printing(binding.source_contract.card_def)
}

/// Whether Storm copies of the printing `card_def` choose new targets in the
/// retarget flow (`storm_copies`): a Storm spell with a target. Restore
/// reads the printing from the batch's cast receipt (round 6), so this
/// depends on the printing alone.
pub(crate) fn targeted_storm_printing(card_def: u16) -> bool {
    CARD_DEFS
        .get(usize::from(card_def))
        .is_some_and(|def| has_storm(def.name) && def.target_spec != TargetSpec::None)
}

/// The Storm cast records (`StormCastV1`) this game keeps.
pub(crate) fn storm_cast_records_v1(state: &GameState) -> &[StormCastV1] {
    e3(state)
        .map(|e3| e3.storm_casts.as_slice())
        .unwrap_or_default()
}

/// Starts a record for the original spell. A copy is never a new cast.
pub(crate) fn note_cast(state: &mut GameState, stack_item: StackItemId) {
    let Some(item) = state
        .stack
        .iter()
        .find(|item| item.v4.stack_item_id == stack_item && item.kind == StackItemKind::Spell)
    else {
        return;
    };
    let (spell, caster) = (item.source, item.controller);
    let live = state.objects.get(spell);
    let Some(def) = CARD_DEFS.get(usize::from(live.card_def)) else {
        return;
    };
    let printed = live.v4.face_down_v1.is_none() && printed_blue_or_black(def);
    if has_storm(def.name) {
        let record = StormCastV1 {
            item: stack_item,
            target_spec: item.v4.target_spec.unwrap_or_default(),
            targets: item.targets.clone(),
            contracts: item.v4.target_contracts.clone(),
            original_v1: (!item.targets.is_empty()).then_some(StormOriginalV1::Live),
        };
        e3_mut(state).storm_casts.push(record);
    }
    note_veil_cast(state, spell, caster, printed);
}

/// A redirect changes the live original. A stack exit captures its final row
/// before removal. Neither operation can change the record of a sibling copy
/// or another cast of the same card. Return the identity of a legacy record
/// upgraded here so callers outside Storm resolution can retire it if idle.
pub(crate) fn observe_storm_original(
    eternal: &mut Option<super::EternalStateV1>,
    item: &crate::state::StackItem,
    leaving: bool,
) -> Option<StackItemId> {
    if item.kind != StackItemKind::Spell || item.is_copy || item.targets.is_empty() {
        return None;
    }
    item.v4.source_contract?;
    let record = eternal
        .as_mut()
        .and_then(|state| state.e3.as_deref_mut())
        .and_then(|e3| {
            e3.storm_casts
                .iter_mut()
                .find(|record| record.item == item.v4.stack_item_id)
        })?;
    let legacy = record.original_v1.is_none();
    // A pre-#1172 save may have been redirected before it was loaded.
    // Upgrade from the actual row, including on its way off the stack.
    if !leaving || legacy {
        record.targets.clone_from(&item.targets);
        record.contracts.clone_from(&item.v4.target_contracts);
    }
    record.original_v1 = Some(if leaving {
        StormOriginalV1::Departed {
            item: item.v4.stack_item_id,
            contracts: item.v4.target_contracts.clone(),
        }
    } else {
        StormOriginalV1::Live
    });
    legacy.then_some(record.item)
}

/// "Storm (When you cast this spell, copy it for each spell cast before it
/// this turn. You may choose new targets for the copies.)" for a targeted
/// spell: create the copies with the original's targets, then offer each
/// copy a new target in turn. `Ok(true)` when a choice is staged.
pub(crate) fn storm_copies(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    binding: crate::effect::StormCopyBindingV1,
    path: Vec<u16>,
) -> Result<bool, String> {
    let ctx = &continuation.ctx;
    if ctx.source != binding.source_contract.source
        || ctx.controller != binding.source_contract.controller
        || !ctx.targets.is_empty()
    {
        return Err("Storm resolution context changed from its bound trigger".to_string());
    }
    // Old saves can still have a live, already redirected original. A
    // suspended batch does not re-enter this function, so its offered
    // targets remain exactly as saved.
    if let Some(original) = state.stack.iter().find(|row| {
        row.v4.stack_item_id == binding.producing_stack_item && row.kind == StackItemKind::Spell
    }) {
        // This trigger itself needs the row until the last copy choice.
        let _ = observe_storm_original(&mut state.eternal_v1, original, false);
    }
    let record = e3(state)
        .and_then(|e3| {
            e3.storm_casts
                .iter()
                .find(|record| record.item == binding.producing_stack_item)
                .cloned()
        })
        .ok_or("Storm copies lost the targets of their cast")?;
    let trigger = ctx
        .stack_item_id
        .filter(|id| *id != StackItemId::default() && *id != binding.producing_stack_item)
        .ok_or("Storm resolution context changed from its bound trigger")?;
    // A crossing is latched in `state` by the copies' transaction (round 21).
    let copies = crate::engine::create_targeted_storm_copies_v1(
        state,
        trigger,
        binding,
        &record.targets,
        &record.contracts,
        record.target_spec,
    )
    .map_err(crate::step_bound_v1::StopV1::into_native_v1)?;
    step_bound_v1::crossed_native_v1(state)?;
    stage_copy_retargets(state, continuation, copies, path)
}

/// Finalizes a Storm copy's targets, chosen anew or kept, and records it
/// (`StormCopyTargetsFinalizedV1`, round 4): restore counts these records to
/// tell which copy the next retarget prompt offers. An answered copy and one
/// kept automatically write the same record. Bookkeeping: no step charge.
///
/// A copy whose batch has no batch record was made before the records
/// existed (a save from before #1165, restored at its retarget prompt): it
/// keeps that build's record-less convention and writes none (round 5).
fn finalize_storm_copy_targets(
    state: &mut GameState,
    copy: StackItemId,
    target: Option<Target>,
) -> Result<(), String> {
    crate::engine::finish_spell_copy_targets(state, copy, target)?;
    // A crossing ends the interval at its charge: nothing is read or written
    // after it (rounds 6 and 7), and the caller stops there too (round 8,
    // audit finding 10).
    step_bound_v1::crossed_native_v1(state)?;
    let recorded = state
        .engine
        .event_history
        .of_kinds_v2(&[crate::event_history_v1::EventKindV1::StormCopiesCreatedV1])
        .any(|(_, event)| {
            matches!(event, CommittedEvent::StormCopiesCreatedV1 { copies, .. }
                if copies.contains(&copy))
        });
    if recorded {
        state
            .engine
            .event_history
            .push_uncharged_v1(CommittedEvent::StormCopyTargetsFinalizedV1 { copy });
    }
    Ok(())
}

/// Offers the next Storm copy a new target. Copies without another legal
/// target keep theirs.
fn stage_copy_retargets(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    mut copies: Vec<StackItemId>,
    path: Vec<u16>,
) -> Result<bool, String> {
    while !copies.is_empty() {
        // Nothing runs on after a crossing (round 8, audit finding 10).
        #[cfg(test)]
        step_bound_v1::late_reads_v1::note_if_crossed(state, "Storm copy retarget staging");
        step_bound_v1::crossed_native_v1(state)?;
        let copy = copies.remove(0);
        let candidates = crate::engine::spell_copy_retarget_candidates(state, copy);
        if candidates.is_empty() {
            finalize_storm_copy_targets(state, copy, None)?;
            continue;
        }
        let choice = retarget_copy_choice_v1(
            state,
            continuation.ctx.controller,
            copy,
            copies,
            candidates,
            path,
            continuation.frames.clone(),
        );
        offer(continuation, choice);
        return Ok(true);
    }
    Ok(false)
}

/// The retarget prompt for a Storm copy: its trigger's controller chooses up
/// to one of the copy's retarget candidates, unordered.
fn retarget_copy_choice_v1(
    state: &GameState,
    player: PlayerId,
    copy: StackItemId,
    rest: Vec<StackItemId>,
    candidates: Vec<Target>,
    path: Vec<u16>,
    remaining: Vec<EffectFrame>,
) -> E3ChoiceV1 {
    let bindings = candidates
        .iter()
        .filter_map(|target| match *target {
            Target::Object(object) => Some(bind(state, object)),
            _ => None,
        })
        .collect();
    E3ChoiceV1 {
        kind: E3ChoiceKindV1::RetargetCopyV1 { copy, rest },
        player,
        candidates,
        bindings,
        min: 0,
        max: 1,
        ordered: false,
        path,
        remaining,
    }
}

/// Whether `choice` is the retarget prompt `stage_copy_retargets` offers the
/// controller `player` of a resolving Storm trigger for its copy (round 8,
/// audit finding 5): exactly that copy's candidates (some), with their
/// bindings, up to one unordered, at the program's root, with no frames left
/// to resume. The candidates are compared as a set: a rebuilt game can
/// renumber their identities, and with them the order the engine lists
/// them in (B21).
pub(crate) fn storm_retarget_offered_v1(
    state: &GameState,
    player: PlayerId,
    choice: &E3ChoiceV1,
) -> bool {
    let E3ChoiceKindV1::RetargetCopyV1 { copy, rest } = &choice.kind else {
        return false;
    };
    let mut offered = crate::engine::spell_copy_retarget_candidates(state, *copy);
    let mut saved = choice.candidates.clone();
    offered.sort_by_key(target_key);
    saved.sort_by_key(target_key);
    !offered.is_empty()
        && saved == offered
        && *choice
            == retarget_copy_choice_v1(
                state,
                player,
                *copy,
                rest.clone(),
                choice.candidates.clone(),
                Vec::new(),
                Vec::new(),
            )
}

/// Flusterstorm: "Counter target instant or sorcery spell unless its
/// controller pays {1}."
pub fn flusterstorm() -> EffectOp {
    EffectOp::CounterTargetUnlessPaysGeneric {
        target: crate::effect::TargetRef::Target(0),
        generic: 1,
    }
}

fn storm_trigger() -> EffectOp {
    EffectOp::MaterializeStormCopies
}

// ---- City of Traitors ----------------------------------------------------------------

/// Records a land played by `player` (a special action), for "When you play
/// another land, sacrifice this land."
pub(crate) fn note_land_played(state: &mut GameState, player: PlayerId, land: ObjectId) {
    let Some(city) = card_id_by_name(CITY_OF_TRAITORS) else {
        return;
    };
    let watched = state.players[player.index()]
        .battlefield
        .iter()
        .any(|&object| object != land && state.objects.get(object).card_def == city);
    if watched {
        let played = link(state, land);
        e3_mut(state).lands_played.push((player, played));
    }
}

fn sacrifice_source() -> EffectOp {
    eternal(EternalOpV1::SacrificeSourceV1)
}

/// The E3 triggers this collection sets off that have no printed trigger
/// condition of their own (City of Traitors' "when you play another land").
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    _events: &[CommittedEvent],
) -> Vec<crate::trigger::PendingTrigger> {
    let mut triggers = dungeons::room_triggers(state);
    let Some(played) = state
        .eternal_v1
        .as_mut()
        .and_then(|eternal| eternal.e3.as_deref_mut())
        .map(|e3| std::mem::take(&mut e3.lands_played))
    else {
        return triggers;
    };
    let Some(city) = card_id_by_name(CITY_OF_TRAITORS) else {
        return triggers;
    };
    for (player, land) in played {
        for &object in &state.players[player.index()].battlefield {
            if object != land.object
                && state.objects.get(object).card_def == city
                && printed_battlefield_source(state, object, CITY_OF_TRAITORS)
            {
                triggers.push(super::delayed_trigger(
                    AbilitySourceContractV4::capture(state, object),
                    player,
                    sacrifice_source(),
                ));
            }
        }
    }
    triggers
}

/// Triggers this module creates outside the printed trigger tables.
pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    match name {
        CITY_OF_TRAITORS => *effect == sacrifice_source(),
        FLUSTERSTORM | BRAIN_FREEZE | TENDRILS_OF_AGONY | GALVANIC_RELAY | GRAPESHOT
        | EMPTY_THE_WARRENS | SCATTERSHOT => {
            matches!(effect, EffectOp::CreateStormCopies { .. })
        }
        dungeons::ACERERAK => dungeons::delayed_effect_matches(effect),
        _ => false,
    }
}

/// Fungi Cavern's -4/-0 and Jace, Telepath Unbound's -2/-0 on `object`, until
/// their holders' next turns.
pub(crate) fn power_modifier(state: &GameState, object: ObjectId) -> i32 {
    let c8a_mod = crate::eternal_cube_c8a_v1::power_modifier(state, object);
    let Some(e3) = e3(state) else {
        return c8a_mod;
    };
    if !state
        .objects
        .try_get(object)
        .is_some_and(|live| live.zone == Zone::Battlefield)
    {
        return c8a_mod;
    }
    let entry = link(state, object);
    let count = e3
        .weakened
        .iter()
        .filter(|effect| effect.object == entry)
        .count();
    (-4 * i32::try_from(count).unwrap_or(i32::MAX / 4)).saturating_add(c8a_mod)
}

/// Twisted Caverns: `object` can't attack until its holder's next turn.
pub(crate) fn cant_attack(state: &GameState, object: ObjectId) -> bool {
    // Ensnaring Bridge and kicked Orim's Chant (wave E9a).
    if crate::eternal_legacy_e9a_v1::statics::cant_attack(state, object) {
        return true;
    }
    // Goblin Goon (wave P1a).
    if crate::eternal_premodern_p1a_v1::statics::cant_attack(state, object) {
        return true;
    }
    // Veteran Brawlers (wave P2d).
    if crate::eternal_premodern_p2d_v1::statics::cant_attack(state, object) {
        return true;
    }
    // Light of Day (wave S1c).
    if crate::eternal_sideboard_s1c_v1::statics::cant_attack(state, object) {
        return true;
    }
    // Overencumbered's unpaid combat trigger (wave S1f).
    if crate::eternal_sideboard_s1f_v1::cant_attack(state, object) {
        return true;
    }
    e3(state).is_some_and(|e3| {
        state.objects.try_get(object).is_some_and(|live| {
            let entry = ObjectLinkV4 {
                object,
                zone_change_count: live.zone_change_count,
            };
            e3.pacified.iter().any(|effect| effect.object == entry)
        })
    })
}

// ---- Street Wraith --------------------------------------------------------------------

/// Street Wraith's swampwalk: it can't be blocked while the defending player
/// controls a Swamp.
pub(crate) fn blocker_allowed(state: &GameState, attacker: ObjectId, blocker: ObjectId) -> bool {
    if !printed_battlefield_source(state, attacker, STREET_WRAITH) {
        return true;
    }
    let defender = state.objects.get(blocker).controller;
    !state.players[defender.index()]
        .battlefield
        .iter()
        .any(|&permanent| {
            crate::engine::object_has_type(state, permanent, CardType::Land)
                && crate::engine::has_effective_subtype(state, permanent, Subtype::Swamp)
        })
}

// ---- Omniscience and Aluren ---------------------------------------------------------

pub(crate) const OMNISCIENCE: &str = "Omniscience";
pub(crate) const ALUREN: &str = "Aluren";

/// Whether `player` controls a permanent named `name` whose printed
/// abilities apply.
fn controls_named(state: &GameState, player: PlayerId, name: &str) -> bool {
    state.players[player.index()]
        .battlefield
        .iter()
        .any(|&object| {
            state.objects.get(object).controller == player
                && printed_battlefield_source(state, object, name)
        })
}

/// Aluren: "Any player may cast creature spells with mana value 3 or less
/// without paying their mana costs and as though they had flash." Whether
/// `card` is such a creature card while an Aluren is on the battlefield.
pub(crate) fn aluren_flash(state: &GameState, card: ObjectId) -> bool {
    crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(printed(state, card))
        && crate::engine::object_mana_value(state, card) <= 3
        && [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .any(|player| controls_named(state, player, ALUREN))
}

/// Whether `player` may cast the hand card `card` without paying its mana
/// cost in some printed form (Omniscience: "You may cast spells from your
/// hand without paying their mana costs"; Aluren).
pub(crate) fn hand_free_permission_any_form(
    state: &GameState,
    card: ObjectId,
    player: PlayerId,
) -> bool {
    state
        .objects
        .try_get(card)
        .is_some_and(|live| live.zone == Zone::Hand && live.owner == player)
        && (controls_named(state, player, OMNISCIENCE) || aluren_flash(state, card))
}

/// Whether the cost quote of `source` in printed form `mode` is for a cast
/// without paying its mana cost: the pending hand cast has not chosen to pay
/// it, or a castability quote asks about the free cast (`free_quote`).
pub(crate) fn free_hand_cast_selected(
    state: &GameState,
    source: ObjectId,
    player: PlayerId,
    mode: u8,
) -> bool {
    let Some(live) = state.objects.try_get(source) else {
        return false;
    };
    let selected = match live.zone {
        Zone::Hand => e3(state).is_some_and(|e3| e3.free_quote == Some(source)),
        Zone::Stack => state.engine.pending_cast.as_ref().is_some_and(|pending| {
            pending.spell == source
                && pending.controller == player
                && matches!(
                    pending.hand_free_cast_v1,
                    Some(
                        crate::engine::HandFreeCastV1::Undecided
                            | crate::engine::HandFreeCastV1::WithoutManaCost
                    )
                )
        }),
        _ => false,
    };
    selected
        && (controls_named(state, player, OMNISCIENCE)
            || (mode == 0 && aluren_flash(state, source)))
}

/// Marks a projected state so cost quotes of `card` ask about its cast
/// without paying its mana cost.
pub(crate) fn set_free_quote(state: &mut GameState, card: Option<ObjectId>) {
    e3_mut(state).free_quote = card;
}

// ---- Show and Tell ------------------------------------------------------------------

/// The cards Show and Tell lets `player` put onto the battlefield: an
/// artifact, creature, enchantment or land card in their hand. An Aura
/// would need a host chosen as it enters (303.4f), which the engine models
/// only for Aura spells, so Auras are not offered, except one that enchants
/// a player: Overencumbered enters enchanting its controller's opponent
/// (wave S1f).
pub(crate) fn show_and_tell_cards(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    hand_bindings(state, player, show_and_tell_eligible)
}

pub(crate) fn show_and_tell_eligible(def: &crate::card_def::CardDef) -> bool {
    ([
        CardType::Artifact,
        CardType::Creature,
        CardType::Enchantment,
        CardType::Land,
    ]
    .into_iter()
    .any(|card_type| def.has_type(card_type))
        || crate::eternal_cube_c9c_v1::is_grist_card(def.name))
        && (!def.subtypes.contains(&Subtype::Aura)
            || crate::eternal_sideboard_s1f_v1::enchants_player(def))
}

/// Show and Tell: "Each player may put an artifact, creature, enchantment,
/// or land card from their hand onto the battlefield."
pub fn show_and_tell() -> EffectOp {
    eternal(EternalOpV1::ShowAndTellV1)
}

/// Stages the Show and Tell choice of the first player from `players` with
/// a card to offer, or puts the `chosen` cards onto the battlefield. 101.4:
/// the active player chooses first, then the other player, then the cards
/// enter at once.
fn stage_show_and_tell(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    players: &[PlayerId],
    chosen: Vec<EffectObjectBinding>,
    path: Vec<u16>,
) -> Result<bool, String> {
    for (index, &player) in players.iter().enumerate() {
        let cards = show_and_tell_cards(state, player);
        if cards.is_empty() {
            continue;
        }
        offer(
            continuation,
            E3ChoiceV1 {
                kind: E3ChoiceKindV1::ShowAndTellV1 {
                    chosen,
                    later: players[index + 1..].to_vec(),
                },
                player,
                candidates: cards
                    .iter()
                    .map(|card| Target::Object(card.object))
                    .collect(),
                bindings: cards,
                min: 0,
                max: 1,
                ordered: false,
                path,
                remaining: continuation.frames.clone(),
            },
        );
        return Ok(true);
    }
    if chosen.iter().any(|binding| !binding_live(state, *binding)) {
        return Err("a Show and Tell card left its owner's hand".to_string());
    }
    // Historical Show and Tell prompts and spell copies use this continuation.
    // A Metamorph copy requires the physical paid producer and private answers.
    if chosen.iter().any(|binding| {
        crate::eternal_sideboard_s1b_v1::meddling_mage_entry::vial::is_physical_metamorph_in_hand(
            state,
            binding.object,
        )
    }) {
        return Err("Show and Tell Metamorph requires its native paid resolution".into());
    }
    for binding in &chosen {
        let owner = state.objects.get(binding.object).owner;
        // spellbench-public-reveal: both players have now chosen their cards.
        state.reveal_hand_card(owner.opponent(), owner, binding.object)?;
    }
    if !chosen.is_empty() {
        event::propose_and_commit_batch(
            state,
            chosen
                .into_iter()
                .map(|binding| ProposedEvent::zone_change(binding.object, Zone::Battlefield))
                .collect(),
        );
    }
    Ok(false)
}

// ---- Sneak Attack -------------------------------------------------------------------

/// Sneak Attack: "{R}: You may put a creature card from your hand onto the
/// battlefield. That creature gains haste. Sacrifice the creature at the
/// beginning of the next end step."
pub fn sneak_attack() -> EffectOp {
    eternal(EternalOpV1::SneakAttackV1)
}

/// Puts the chosen creature card onto the battlefield with haste and its
/// end-step sacrifice, controlled by the ability's controller.
fn sneak_in(state: &mut GameState, source: AbilitySourceContractV4, card: ObjectId) -> ChargeV1 {
    event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Battlefield))?;
    let live = state.objects.get(card);
    if live.zone != Zone::Battlefield {
        return Ok(());
    }
    let binding = bind(state, card);
    crate::standard_cards_v1::register_reflection_delayed_sacrifice(state, binding, source);
    Ok(())
}

// ---- Emrakul, the Aeons Torn --------------------------------------------------------

pub(crate) const EMRAKUL: &str = "Emrakul, the Aeons Torn";

fn annihilator_six() -> EffectOp {
    eternal(EternalOpV1::AnnihilatorV1 { count: 6 })
}

fn shuffle_graveyard_into_library() -> EffectOp {
    eternal(EternalOpV1::ShuffleGraveyardIntoLibrary)
}

/// "Protection from spells that are one or more colors": whether `object`
/// is an Emrakul that the colored spell `source` can't target or damage.
pub(crate) fn protected_from_spell(state: &GameState, object: ObjectId, source: ObjectId) -> bool {
    printed_battlefield_source(state, object, EMRAKUL)
        && state.objects.try_get(source).is_some_and(|live| {
            (live.zone == Zone::Stack
                && state
                    .stack
                    .iter()
                    .any(|item| item.kind == StackItemKind::Spell && item.source == source))
                // A nonland card about to be cast: its targets are checked
                // before it becomes a spell (castability).
                || (matches!(
                    live.zone,
                    Zone::Hand | Zone::Graveyard | Zone::Exile | Zone::Library
                ) && crate::card_def::CARD_DEFS
                    .get(usize::from(live.card_def))
                    .is_some_and(|def| !def.is_land))
        })
        && crate::engine::object_color_mask(state, source) != 0
}

/// The permanents `player` controls, bound to their incarnations.
fn controlled_permanents(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| state.objects.get(object).controller == player)
        .map(|object| bind(state, object))
        .collect()
}

/// Sacrifices every still-live permanent in `chosen` that `player`
/// controls, at once.
fn sacrifice_all(
    state: &mut GameState,
    player: PlayerId,
    chosen: &[EffectObjectBinding],
) -> ChargeV1 {
    let live = chosen
        .iter()
        .copied()
        .filter(|binding| {
            binding_live(state, *binding) && state.objects.get(binding.object).controller == player
        })
        .collect::<Vec<_>>();
    if live.is_empty() {
        return Ok(());
    }
    for binding in &live {
        #[cfg(test)]
        step_bound_v1::late_writes_v1::note_if_crossed(state, "annihilator sacrifice iteration");
        event::log_sacrifice_owned(state, binding.object, None)?;
    }
    #[cfg(test)]
    step_bound_v1::late_writes_v1::note_if_crossed(state, "annihilator sacrifice batch proposal");
    event::try_propose_and_commit_batch(
        state,
        live.iter()
            .map(|binding| ProposedEvent::zone_change(binding.object, Zone::Graveyard))
            .collect(),
    )
}

// ---- Atraxa, Grand Unifier ----------------------------------------------------------

pub(crate) const ATRAXA: &str = "Atraxa, Grand Unifier";

fn atraxa_reveal() -> EffectOp {
    eternal(EternalOpV1::AtraxaRevealV1)
}

/// The card types (205.2a) of the printed card `card`.
fn card_types(state: &GameState, card: ObjectId) -> Vec<CardType> {
    let mut types = printed(state, card).types.to_vec();
    types.sort_by_key(|card_type| *card_type as u8);
    types.dedup();
    types
}

/// Whether each of `cards` can stand for a different card type (Atraxa:
/// "For each card type, you may put a card of that type").
fn distinct_types_cover(state: &GameState, cards: &[ObjectId]) -> bool {
    fn assign(index: usize, options: &[Vec<CardType>], used: &mut Vec<CardType>) -> bool {
        if index == options.len() {
            return true;
        }
        for card_type in &options[index] {
            if !used.contains(card_type) {
                used.push(*card_type);
                if assign(index + 1, options, used) {
                    return true;
                }
                used.pop();
            }
        }
        false
    }
    let options = cards
        .iter()
        .map(|&card| card_types(state, card))
        .collect::<Vec<_>>();
    assign(0, &options, &mut Vec::new())
}

/// Offers Atraxa's next card, or ends the choice (when `done` or nothing
/// more can be taken): picked cards go to the hand and the rest of the
/// revealed cards to the bottom in a random order.
fn stage_atraxa(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    player: PlayerId,
    revealed: Vec<EffectObjectBinding>,
    picked: Vec<EffectObjectBinding>,
    path: Vec<u16>,
    done: bool,
) -> Result<bool, StopV1> {
    if revealed
        .iter()
        .any(|binding| !binding_live(state, *binding))
    {
        return Err("an Atraxa card left the library".into());
    }
    let chosen = picked
        .iter()
        .map(|binding| binding.object)
        .collect::<Vec<_>>();
    let candidates = revealed
        .iter()
        .copied()
        .filter(|binding| {
            !picked.contains(binding) && {
                let mut with = chosen.clone();
                with.push(binding.object);
                distinct_types_cover(state, &with)
            }
        })
        .collect::<Vec<_>>();
    if !done && !candidates.is_empty() {
        offer(
            continuation,
            E3ChoiceV1 {
                kind: E3ChoiceKindV1::AtraxaV1 { revealed, picked },
                player,
                candidates: candidates
                    .iter()
                    .map(|card| Target::Object(card.object))
                    .collect(),
                bindings: candidates,
                min: 0,
                max: 1,
                ordered: false,
                path,
                remaining: continuation.frames.clone(),
            },
        );
        return Ok(true);
    }
    for card in &chosen {
        event::try_propose_and_commit(state, ProposedEvent::zone_change(*card, Zone::Hand))?;
    }
    let rest = revealed
        .iter()
        .filter(|binding| !picked.contains(binding))
        .collect::<Vec<_>>();
    bottom_in_random_order(
        state,
        player,
        &rest
            .iter()
            .map(|binding| ObjectLinkV4 {
                object: binding.object,
                zone_change_count: binding.expected_zone_change_count,
            })
            .collect::<Vec<_>>(),
    )?;
    Ok(false)
}

/// Puts `cards`, the current top of `player`'s library in order, on the
/// bottom in a random order.
fn bottom_in_random_order(
    state: &mut GameState,
    player: PlayerId,
    cards: &[ObjectLinkV4],
) -> Result<(), String> {
    if cards.is_empty() {
        return Ok(());
    }
    let objects = cards.iter().map(|card| card.object).collect::<Vec<_>>();
    state.apply_scry_result(player, cards, &[], &objects)?;
    state
        .randomize_library_bottom_v1(player, objects.len())
        .map_err(|error| error.to_string())
}

/// Reveals the top `count` cards of `player`'s library to both players.
fn reveal_top_to_all(state: &mut GameState, player: PlayerId, count: usize) {
    // spellbench-public-reveal: public reveal to both players.
    for observer in [PlayerId::P0, PlayerId::P1] {
        state.reveal_library_top(observer, player, count);
    }
}

// ---- Raph & Mikey, Troublemakers ----------------------------------------------------

pub(crate) const RAPH_AND_MIKEY: &str = "Raph & Mikey, Troublemakers";

fn raph_and_mikey_attack() -> EffectOp {
    eternal(EternalOpV1::RevealUntilCreatureAttackingV1)
}

/// "Reveal cards from the top of your library until you reveal a creature
/// card. Put that card onto the battlefield tapped and attacking and the
/// rest on the bottom of your library in a random order."
fn reveal_until_creature_attacking(state: &mut GameState, player: PlayerId) -> Result<(), StopV1> {
    let library = state.players[player.index()].library.clone();
    let found = library.iter().position(|&card| {
        crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def(printed(state, card))
    });
    let revealed = found.map_or(library.len(), |index| index + 1);
    reveal_top_to_all(state, player, revealed);
    let rest = library[..found.unwrap_or(library.len())]
        .iter()
        .map(|&card| link(state, card))
        .collect::<Vec<_>>();
    if let Some(index) = found {
        let creature = library[index];
        event::try_propose_and_commit(
            state,
            ProposedEvent::zone_change(creature, Zone::Battlefield),
        )?;
        if state.objects.get(creature).zone == Zone::Battlefield {
            state.objects.get_mut(creature).tapped = true;
            let is_creature = crate::engine::object_has_type(state, creature, CardType::Creature);
            let combat = &mut state.engine.combat;
            if is_creature
                && combat.attackers_declared
                && state.active_player == player
                && matches!(
                    state.step,
                    crate::state::Step::DeclareAttackers
                        | crate::state::Step::DeclareBlockers
                        | crate::state::Step::CombatDamage
                )
                && !combat.attackers.contains(&creature)
            {
                combat.attackers.push(creature);
            }
        }
    }
    bottom_in_random_order(state, player, &rest).map_err(StopV1::from)
}
