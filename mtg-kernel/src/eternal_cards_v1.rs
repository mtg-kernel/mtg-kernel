//! Card programs for the Pauper, Legacy and Vintage catalog
//! (`data/eternal_v1/cards_v1.json`, `docs/design/eternal_formats_support_v1.md`).
//!
//! Every table here is keyed by a printed name that occurs only in the
//! eternal registry, so the Pauper, FDN and Standard catalogs never reach it.
//! The shared primitives it adds (energy, replicate, two-target spells, fixed
//! two-color mana) are inert until one of these cards uses them. Behavior was
//! read from each card's Oracle text and, where present, its XMage source.
//!
//! Engine hooks into this module are compiled only in `eternal-fixtures`
//! builds, so the other catalogs pay nothing for them.
#![cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]

use crate::card_def::{
    card_id_by_name, CardType, CombatStaticRulesDef, DynamicValueDef, Keywords, Subtype,
    TargetSpec, CARD_DEFS,
};
use crate::effect::{
    EffectOp, ExecCtx, LibraryLookCount, LibraryPickFilterV1, LibraryPickRule,
    LibraryPickSelectionV1, ObjectRef, PlayerRef, TargetRef,
};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::{Cost, ManaColor, Pip};
use crate::standard_cards_v1::{
    StandardChosenActionV1, StandardOpV1, StandardPermanentFilterV1, StandardTriggerV1,
};
use crate::state::{AbilitySourceContractV4, GameState, ObjectLinkV4, Target, Zone};
use crate::step_bound_v1::{self, ChargeV1};
use crate::trigger::{PendingTrigger, TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

pub mod e3;
pub(crate) mod owned_draws_v1;
pub use e3::{
    dark_ritual, doomsday, edge_of_autumn, flusterstorm, jace_minus_eight, jace_plus_one,
    misdirection, personal_tutor, show_and_tell, sink_into_stupor, sneak_attack, the_one_ring_draw,
    veil_of_summer,
};

/// Per-game state for this module's cards. Absent until one of them needs
/// it, so every other catalog keeps its snapshots and hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EternalStateV1 {
    /// Energy counters per player (107.14), indexed by `PlayerId::index`.
    #[serde(default)]
    pub energy: [u32; 2],
    /// "Draw a card at the beginning of the next turn's upkeep" (the
    /// Baubles), waiting for the next `UpkeepBegan`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub upkeep_draws: Vec<DelayedUpkeepDrawV1>,
    /// Murktide Regent spells and how many instant and sorcery cards their
    /// Delve exiled, keyed by the spell's stack incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub delve_instants_and_sorceries: Vec<(ObjectLinkV4, u32)>,
    /// The active player's first actual draw in their draw step (Orcish Bowmasters'
    /// "except the first one they draw in each of their draw steps").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_step_draw: Option<DrawStepDrawV1>,
    /// Tamiyo, Seasoned Scholar's +2, until its controller's next turn:
    /// "whenever a creature attacks you or a planeswalker you control, it
    /// gets -1/-0 until end of turn".
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attack_shrinks: Vec<DelayedUpkeepDrawV1>,
    /// Attackers just declared against an `attack_shrinks` controller,
    /// waiting for the next trigger collection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shrinking_attackers: Vec<ObjectLinkV4>,
    /// Emblems with "You have no maximum hand size", per player.
    #[serde(default, skip_serializing_if = "is_no_emblem")]
    pub no_maximum_hand_size: [bool; 2],
    /// State of the wave-E3 cards (`e3::E3StateV1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e3: Option<Box<e3::E3StateV1>>,
    /// The Vintage cards' state (`eternal_vintage_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_vintage_v1::VintageStateV1::is_empty"
    )]
    pub vintage: crate::eternal_vintage_v1::VintageStateV1,
    /// The Vintage Lurrus lists' state (`eternal_lurrus_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_lurrus_v1::LurrusStateV1::is_empty"
    )]
    pub lurrus: crate::eternal_lurrus_v1::LurrusStateV1,
    /// The Legacy aggro, Eldrazi and control lists' state
    /// (`eternal_legacy_e5b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_legacy_e5b_v1::E5bStateV1::is_empty"
    )]
    pub e5b: crate::eternal_legacy_e5b_v1::E5bStateV1,
    /// The Pauper Affinity, Tron and Ephemerate lists' state
    /// (`eternal_pauper_e6a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_e6a_v1::E6aStateV1::is_empty"
    )]
    pub e6a: crate::eternal_pauper_e6a_v1::E6aStateV1,
    /// Wave E5a's state (`eternal_e5a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_e5a_v1::E5aStateV1::is_empty"
    )]
    pub e5a: crate::eternal_e5a_v1::E5aStateV1,
    /// The Pauper Bogles, white aggro and Rakdos Madness lists' state
    /// (`eternal_pauper_e6b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_e6b_v1::E6bStateV1::is_empty"
    )]
    pub e6b: crate::eternal_pauper_e6b_v1::E6bStateV1,
    /// Wave E7a's state (`eternal_legacy_e7a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_legacy_e7a_v1::E7aStateV1::is_empty"
    )]
    pub e7a: crate::eternal_legacy_e7a_v1::E7aStateV1,
    /// The Vintage graveyard and tempo lists' state
    /// (`eternal_vintage_e7b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_vintage_e7b_v1::E7bStateV1::is_empty"
    )]
    pub e7b: crate::eternal_vintage_e7b_v1::E7bStateV1,
    /// Wave E8b's state (`eternal_pauper_e8b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_e8b_v1::E8bStateV1::is_empty"
    )]
    pub e8b: crate::eternal_pauper_e8b_v1::E8bStateV1,
    /// Wave E8a's state (`eternal_legacy_e8a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_legacy_e8a_v1::E8aStateV1::is_empty"
    )]
    pub e8a: crate::eternal_legacy_e8a_v1::E8aStateV1,
    /// Wave E9b's state (`eternal_e9b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_e9b_v1::E9bStateV1::is_empty"
    )]
    pub e9b: crate::eternal_e9b_v1::E9bStateV1,
    /// Wave S1d's state (`eternal_sideboard_s1d_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1d_v1::S1dStateV1::is_empty"
    )]
    pub s1d: crate::eternal_sideboard_s1d_v1::S1dStateV1,
    /// Wave S1b's state (`eternal_sideboard_s1b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1b_v1::S1bStateV1::is_empty"
    )]
    pub s1b: crate::eternal_sideboard_s1b_v1::S1bStateV1,
    /// Wave E9a's state (`eternal_legacy_e9a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_legacy_e9a_v1::E9aStateV1::is_empty"
    )]
    pub e9a: crate::eternal_legacy_e9a_v1::E9aStateV1,
    /// Premodern wave P1b's state (`eternal_premodern_p1b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p1b_v1::P1bStateV1::is_empty"
    )]
    pub p1b: crate::eternal_premodern_p1b_v1::P1bStateV1,
    /// Premodern wave P2a's state (`eternal_premodern_p2a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p2a_v1::P2aStateV1::is_empty"
    )]
    pub p2a: crate::eternal_premodern_p2a_v1::P2aStateV1,
    /// Premodern wave P2c's state (`eternal_premodern_p2c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p2c_v1::P2cStateV1::is_empty"
    )]
    pub p2c: crate::eternal_premodern_p2c_v1::P2cStateV1,
    /// Premodern wave P2d's state (`eternal_premodern_p2d_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p2d_v1::P2dStateV1::is_empty"
    )]
    pub p2d: crate::eternal_premodern_p2d_v1::P2dStateV1,
    /// Sideboard wave S1a's state (`eternal_sideboard_s1a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1a_v1::S1aStateV1::is_empty"
    )]
    pub s1a: crate::eternal_sideboard_s1a_v1::S1aStateV1,
    /// Premodern wave P1a's state (`eternal_premodern_p1a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p1a_v1::P1aStateV1::is_empty"
    )]
    pub p1a: crate::eternal_premodern_p1a_v1::P1aStateV1,
    /// Premodern wave P2b's state (`eternal_premodern_p2b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p2b_v1::P2bStateV1::is_empty"
    )]
    pub p2b: crate::eternal_premodern_p2b_v1::P2bStateV1,
    /// Each player's cards outside the game (`eternal_outside_game_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_outside_game_v1::OutsideGameStateV1::is_empty"
    )]
    pub outside_game: crate::eternal_outside_game_v1::OutsideGameStateV1,
    /// Premodern sideboard wave P3b's state (`eternal_premodern_p3b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p3b_v1::P3bStateV1::is_empty"
    )]
    pub p3b: crate::eternal_premodern_p3b_v1::P3bStateV1,
    /// Premodern sideboard wave P3d's state (`eternal_premodern_p3d_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p3d_v1::P3dStateV1::is_empty"
    )]
    pub p3d: crate::eternal_premodern_p3d_v1::P3dStateV1,
    /// Premodern sideboard wave P3e's state (`eternal_premodern_p3e_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p3e_v1::P3eStateV1::is_empty"
    )]
    pub p3e: crate::eternal_premodern_p3e_v1::P3eStateV1,
    /// Premodern sideboard wave P3f's state (`eternal_premodern_p3f_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_premodern_p3f_v1::P3fStateV1::is_empty"
    )]
    pub p3f: crate::eternal_premodern_p3f_v1::P3fStateV1,
    /// Vintage sideboard wave S1e's state (`eternal_sideboard_s1e_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1e_v1::S1eStateV1::is_empty"
    )]
    pub s1e: crate::eternal_sideboard_s1e_v1::S1eStateV1,
    /// Vintage sideboard wave S1f's state (`eternal_sideboard_s1f_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1f_v1::S1fStateV1::is_empty"
    )]
    pub s1f: crate::eternal_sideboard_s1f_v1::S1fStateV1,
    /// Legacy sideboard wave S1g's state (`eternal_sideboard_s1g_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1g_v1::S1gStateV1::is_empty"
    )]
    pub s1g: crate::eternal_sideboard_s1g_v1::S1gStateV1,
    /// Sideboard wave S1n's state (`eternal_sideboard_s1n_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1n_v1::S1nStateV1::is_empty"
    )]
    pub s1n: crate::eternal_sideboard_s1n_v1::S1nStateV1,
    /// Vintage Cube wave C1c's state (`eternal_cube_c1c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c1c_v1::C1cStateV1::is_empty"
    )]
    pub c1c: crate::eternal_cube_c1c_v1::C1cStateV1,
    /// Vintage Cube wave C2a's state (`eternal_cube_c2a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c2a_v1::C2aStateV1::is_empty"
    )]
    pub c2a: crate::eternal_cube_c2a_v1::C2aStateV1,
    /// Vintage Cube wave C2c's state (`eternal_cube_c2c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c2c_v1::C2cStateV1::is_empty"
    )]
    pub c2c: crate::eternal_cube_c2c_v1::C2cStateV1,
    /// Vintage Cube wave C3c's state (`eternal_cube_c3c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c3c_v1::C3cStateV1::is_empty"
    )]
    pub c3c: crate::eternal_cube_c3c_v1::C3cStateV1,
    /// Vintage Cube wave C4c's state (`eternal_cube_c4c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c4c_v1::C4cStateV1::is_empty"
    )]
    pub c4c: crate::eternal_cube_c4c_v1::C4cStateV1,
    /// Vintage Cube wave C4a's state (`eternal_cube_c4a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c4a_v1::C4aStateV1::is_empty"
    )]
    pub c4a: crate::eternal_cube_c4a_v1::C4aStateV1,
    /// Vintage Cube wave C4b's state (`eternal_cube_c4b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c4b_v1::C4bStateV1::is_empty"
    )]
    pub c4b: crate::eternal_cube_c4b_v1::C4bStateV1,
    /// Sideboard wave S1o's state (`eternal_sideboard_s1o_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1o_v1::S1oStateV1::is_empty"
    )]
    pub s1o: crate::eternal_sideboard_s1o_v1::S1oStateV1,
    /// Sideboard wave S1q's state (`eternal_sideboard_s1q_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_sideboard_s1q_v1::S1qStateV1::is_empty"
    )]
    pub s1q: crate::eternal_sideboard_s1q_v1::S1qStateV1,
    /// Vintage Cube wave C5a's state (`eternal_cube_c5a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c5a_v1::C5aStateV1::is_empty"
    )]
    pub c5a: crate::eternal_cube_c5a_v1::C5aStateV1,
    /// Vintage Cube wave C5b's state (`eternal_cube_c5b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c5b_v1::C5bStateV1::is_empty"
    )]
    pub c5b: crate::eternal_cube_c5b_v1::C5bStateV1,
    /// Vintage Cube wave C5d's state (`eternal_cube_c5d_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c5d_v1::C5dStateV1::is_empty"
    )]
    pub c5d: crate::eternal_cube_c5d_v1::C5dStateV1,
    /// Vintage Cube wave C5c's state (`eternal_cube_c5c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c5c_v1::C5cStateV1::is_empty"
    )]
    pub c5c: crate::eternal_cube_c5c_v1::C5cStateV1,
    /// Vintage Cube wave C6a's graveyard departures and source power.
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c6a_v1::C6aStateV1::is_empty"
    )]
    pub c6a: crate::eternal_cube_c6a_v1::C6aStateV1,
    /// Vintage Cube wave C6b's resolution-local discard counts.
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c6b_v1::C6bStateV1::is_empty"
    )]
    pub c6b: crate::eternal_cube_c6b_v1::C6bStateV1,
    /// Silver counters on exact exiled card incarnations, independent of Karn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub c6c_silver_cards: Vec<ObjectLinkV4>,
    /// Persistent emblems and delayed end-step actions of Vintage Cube C6c.
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c6c_v1::C6cStateV1::is_empty"
    )]
    pub c6c: crate::eternal_cube_c6c_v1::C6cStateV1,
    /// Pauper field wave Pf1c's state: Fling's sacrificed power and Hallow's
    /// shields (`eternal_pauper_pf1c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_pf1c_v1::Pf1cStateV1::is_empty"
    )]
    pub pf1c: crate::eternal_pauper_pf1c_v1::Pf1cStateV1,
    /// Vintage Cube wave C7a's state: concealed exile grants, Scarlett's
    /// blocking ban, Fanatic entry staging, Malcolm's chorus counters and
    /// free graveyard casts, and Chandra's paid exile casts and emblems
    /// (`eternal_cube_c7a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c7a_v1::C7aStateV1::is_empty"
    )]
    pub c7a: crate::eternal_cube_c7a_v1::C7aStateV1,
    /// Vintage Cube wave C7b's state: Vivi's pending mana combination,
    /// Questing Beast's combat damage triggers and Palace Jailer's exiles
    /// (`eternal_cube_c7b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c7b_v1::C7bStateV1::is_empty"
    )]
    pub c7b: crate::eternal_cube_c7b_v1::C7bStateV1,
    /// Vintage Cube wave C7c's state: per-color cast mana, The Wondrous
    /// Wasp's ability removals, Woodfall Primus's persist entry counters, and
    /// Guardian Scalelord's backup-granted attack triggers
    /// (`eternal_cube_c7c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c7c_v1::C7cStateV1::is_empty"
    )]
    pub c7c: crate::eternal_cube_c7c_v1::C7cStateV1,
    /// Vintage Cube wave C8a's state: Bonecrusher Giant spell-target triggers,
    /// Jace, Telepath Unbound power debuffs, graveyard cast permissions and
    /// emblems, and The Sensational She-Hulk damage triggers and once-per-turn
    /// usage (`eternal_cube_c8a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c8a_v1::C8aStateV1::is_empty"
    )]
    pub c8a: crate::eternal_cube_c8a_v1::C8aStateV1,
    /// Vintage Cube wave C8b's state: Phantasmal Image and Superior Spider-Man
    /// entry copies, copiable modifications, Saheeli temporary copies, and
    /// Vaultborn Tyrant death-copy LKI (`eternal_cube_c8b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c8b_v1::C8bStateV1::is_empty"
    )]
    pub c8b: crate::eternal_cube_c8b_v1::C8bStateV1,
    /// Vintage Cube wave C8c's state: Pyrogoyf LKI, Elite Spellbinder exile
    /// tax, Librarian/Skydiver cast X, Librarian opponent-search triggers,
    /// Zirda can't-block marks, and Absorbing Man copy records
    /// (`eternal_cube_c8c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c8c_v1::C8cStateV1::is_empty"
    )]
    pub c8c: crate::eternal_cube_c8c_v1::C8cStateV1,
    /// Vintage Cube wave C9a's state: Aang airbent exile permissions,
    /// Badgermole Cub earthbend animations and delayed returns, Batroc
    /// multikicker/LKI records, and Fear of Missing Out attack/extra-combat
    /// state (`eternal_cube_c9a_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c9a_v1::C9aStateV1::is_empty"
    )]
    pub c9a: crate::eternal_cube_c9a_v1::C9aStateV1,
    /// Vintage Cube wave C9b's state: Figure of Destiny and Figure of Fable
    /// characteristic forms, Hexdrinker level counters, Nadu trigger counts,
    /// Serra Paragon graveyard plays and granted dies triggers, and Swift
    /// Reconfiguration post-attachment crew timestamps (`eternal_cube_c9b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c9b_v1::C9bStateV1::is_empty"
    )]
    pub c9b: crate::eternal_cube_c9b_v1::C9bStateV1,
    /// Vintage Cube wave C9c's state: Nissa animated lands and emblems, and
    /// Through the Breach haste and end-step sacrifices (`eternal_cube_c9c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_cube_c9c_v1::C9cStateV1::is_empty"
    )]
    pub c9c: crate::eternal_cube_c9c_v1::C9cStateV1,
    /// Pauper field wave Pf2b's state: Aurora Eidolon finite prevention
    /// shields (`eternal_pauper_pf2b_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_pf2b_v1::Pf2bStateV1::is_empty"
    )]
    pub pf2b: crate::eternal_pauper_pf2b_v1::Pf2bStateV1,
    /// Pauper field wave Pf2c's state: Boulderbranch Golem prototype
    /// permanents and LKI power, and Inside Out P/T switches
    /// (`eternal_pauper_pf2c_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::eternal_pauper_pf2c_v1::Pf2cStateV1::is_empty"
    )]
    pub pf2c: crate::eternal_pauper_pf2c_v1::Pf2cStateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_counters_v1::StateV1::is_empty"
    )]
    pub popular_counters: crate::popular_counters_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w07_v1::StateV1::is_empty"
    )]
    pub popular_w07: crate::popular_w07_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w04_v1::StateV1::is_empty"
    )]
    pub popular_w04: crate::popular_w04_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w08_v1::StateV1::is_empty"
    )]
    pub popular_w08: crate::popular_w08_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w03_v1::StateV1::is_empty"
    )]
    pub popular_w03: crate::popular_w03_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w06_v1::StateV1::is_empty"
    )]
    pub popular_w06: crate::popular_w06_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w10_v1::StateV1::is_empty"
    )]
    pub popular_w10: crate::popular_w10_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w05_v1::StateV1::is_empty"
    )]
    pub popular_w05: crate::popular_w05_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w01_v1::StateV1::is_empty"
    )]
    pub popular_w01: crate::popular_w01_v1::StateV1,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(
        default,
        skip_serializing_if = "crate::popular_w02_v1::StateV1::is_empty"
    )]
    pub popular_w02: crate::popular_w02_v1::StateV1,
    /// Which copy effect came first, for permanents with two or more
    /// (`copy_order_v1`).
    #[serde(
        default,
        skip_serializing_if = "crate::copy_order_v1::CopyOrderV1::is_empty"
    )]
    pub copy_order: crate::copy_order_v1::CopyOrderV1,
}

fn is_no_emblem(emblems: &[bool; 2]) -> bool {
    !emblems[0] && !emblems[1]
}

/// One delayed upkeep draw: the activated ability's source incarnation and
/// its controller, who draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DelayedUpkeepDrawV1 {
    pub controller: PlayerId,
    pub source: AbilitySourceContractV4,
}

/// The turn-based draw of one draw step: the turn, the drawing player and
/// that draw's ordinal among their draws this turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawStepDrawV1 {
    pub turn: u32,
    pub player: PlayerId,
    pub ordinal: u32,
}

/// Trigger conditions owned by this module, carried as
/// `StandardTriggerV1::EternalV1`. Each matcher checks the source's own
/// battlefield presence, since Standard conditions skip the generic check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EternalTriggerV1 {
    /// "Whenever an instant or sorcery card leaves your graveyard"
    /// (Murktide Regent).
    InstantOrSorceryCardLeavesYourGraveyard,
    /// "Whenever one or more permanent cards are put into your graveyard
    /// from anywhere while this creature has a -1/-1 counter on it"
    /// (Moonshadow). One trigger per collected event batch.
    PermanentCardsToYourGraveyardWhileMinusCounter,
    /// "Whenever an opponent draws a card except the first one they draw in
    /// each of their draw steps" (Orcish Bowmasters).
    OpponentDrawsExceptFirstInDrawStep,
    /// "When this enters, if you cast it" (The One Ring): it entered from
    /// the stack as a resolving permanent spell.
    EntersAfterCastV1,
    /// "When this is put into a graveyard from anywhere" (Emrakul, the
    /// Aeons Torn). Functions from the graveyard.
    PutIntoGraveyardFromAnywhereV1,
    /// "When this enters, if you haven't completed Tomb of Annihilation"
    /// (Acererak the Archlich).
    EntersIfTombNotCompletedV1,
    /// A condition owned by the Vintage cards' module.
    VintageV1(crate::eternal_vintage_v1::VintageTriggerV1),
    /// A condition owned by the Vintage Lurrus lists' module.
    LurrusV1(crate::eternal_lurrus_v1::LurrusTriggerV1),
    /// A condition owned by the Legacy aggro, Eldrazi and control lists'
    /// module.
    E5bV1(crate::eternal_legacy_e5b_v1::E5bTriggerV1),
    /// A condition owned by the Pauper Affinity, Tron and Ephemerate lists'
    /// module.
    E6aV1(crate::eternal_pauper_e6a_v1::E6aTriggerV1),
    /// A condition owned by wave E5a's module.
    E5aV1(crate::eternal_e5a_v1::E5aTriggerV1),
    /// A condition owned by the Pauper Bogles, white aggro and Rakdos
    /// Madness lists' module.
    E6bV1(crate::eternal_pauper_e6b_v1::E6bTriggerV1),
    /// A condition owned by wave E7a's module.
    E7aV1(crate::eternal_legacy_e7a_v1::E7aTriggerV1),
    /// A condition owned by the Vintage graveyard and tempo lists' module.
    E7bV1(crate::eternal_vintage_e7b_v1::E7bTriggerV1),
    /// A condition owned by wave E8b's module.
    E8bV1(crate::eternal_pauper_e8b_v1::E8bTriggerV1),
    /// A condition owned by wave E8a's module.
    E8aV1(crate::eternal_legacy_e8a_v1::E8aTriggerV1),
    /// A condition owned by Vintage Cube wave C4a's module.
    C4aV1(crate::eternal_cube_c4a_v1::C4aTriggerV1),
    /// A condition owned by Vintage Cube wave C4b's module (Sage of the
    /// Skies' cast trigger, which functions on the stack).
    C4bV1(crate::eternal_cube_c4b_v1::C4bTriggerV1),
    /// A condition owned by Vintage Cube wave C5d's module (Proft's Eidetic
    /// Memory's combat trigger).
    C5dV1(crate::eternal_cube_c5d_v1::C5dTriggerV1),
    /// A condition owned by Vintage Cube wave C5b's module (Worldspine
    /// Wurm's graveyard trigger, Titania's land trigger).
    C5bV1(crate::eternal_cube_c5b_v1::C5bTriggerV1),
    /// Vintage Cube wave C6a's graveyard and exile conditions.
    C6aV1(crate::eternal_cube_c6a_v1::C6aTriggerV1),
    /// Vintage Cube wave C7c's per-color cast mana and Persist conditions.
    C7cV1(crate::eternal_cube_c7c_v1::C7cTriggerV1),
    /// Vintage Cube wave C8b's Vaultborn Tyrant entry condition.
    C8bV1(crate::eternal_cube_c8b_v1::C8bTriggerV1),
    /// Vintage Cube wave C8c's card-to-library trigger condition.
    C8cV1(crate::eternal_cube_c8c_v1::C8cTriggerV1),
    /// Pauper field wave Pf2a's Spirit Mascot graveyard-departure condition.
    Pf2aV1(crate::eternal_pauper_pf2a_v1::Pf2aTriggerV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW01V1(crate::popular_w01_v1::TriggerV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW05V1(crate::popular_w05_v1::TriggerV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW03V1(crate::popular_w03_v1::TriggerV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW08V1(crate::popular_w08_v1::TriggerV1),
}

/// Effect leaves owned by this module, carried as
/// `StandardOpV1::EternalV1` so `EffectOp` keeps its shape.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EternalOpV1 {
    /// The controller gets `amount` energy counters ("you get {E}{E}").
    GainEnergy { amount: u8 },
    /// Target `index` gets `pumps[index]` until end of turn, for each target
    /// still legal on resolution (608.2b). Each "target creature" may name
    /// the same creature (115.3), as in Agony Warp.
    PumpEachLegalTargetV1 { pumps: Vec<(i32, i32)> },
    /// Draw `normal` cards, or `from_graveyard` instead if this spell was
    /// cast from a graveyard (Plunder the Trollshaws).
    DrawCastFromGraveyardV1 { normal: u8, from_graveyard: u8 },
    /// The controller shuffles their graveyard into their library
    /// (Campfire). No commanders exist in these games.
    ShuffleGraveyardIntoLibrary,
    /// Destroy the target creature if its mana value is at most `normal`,
    /// or at most `revolt` if a permanent left the battlefield under the
    /// controller's control this turn (Fatal Push).
    DestroyTargetCreatureManaValueAtMostRevoltV1 { normal: u16, revolt: u16 },
    /// Deal `normal` damage to the target, or `delirium` if the controller
    /// has four or more card types among cards in their graveyard (Unholy
    /// Heat).
    DamageTargetDeliriumV1 { normal: i32, delirium: i32 },
    /// Deal `amount` damage to each target still legal under `spec`, as one
    /// simultaneous batch (Prismari Charm).
    DamageEachLegalTargetV1 { amount: i32, spec: TargetSpec },
    /// The controller looks at the top card of the target player's library
    /// (Mishra's Bauble). Only the controller learns it.
    LookAtTopOfTargetLibraryV1,
    /// The controller looks at a card at random in the target player's
    /// hand (Urza's Bauble). Only the controller learns it.
    LookAtRandomCardInTargetHandV1,
    /// "Draw a card at the beginning of the next turn's upkeep": registers
    /// the delayed trigger for this ability's source incarnation.
    DrawAtNextUpkeepV1,
    /// The delayed trigger itself: its controller draws a card.
    DelayedUpkeepDrawV1,
    /// Amass's first half: create a 0/0 black Orc Army creature token if the
    /// controller controls no Army (701.47a).
    CreateOrcArmyIfNoneV1,
    /// Remove a -1/-1 counter from this ability's source incarnation, if it
    /// has one (Moonshadow).
    RemoveMinusOneCounterFromSourceV1,
    /// Exile this ability's source incarnation, then return it to the
    /// battlefield transformed under its owner's control (Tamiyo).
    ExileThenReturnTransformedV1,
    /// Tamiyo's +2: until the controller's next turn, each creature that
    /// attacks them or a planeswalker they control gets -1/-0 until end of
    /// turn.
    ShrinkAttackersUntilYourNextTurnV1,
    /// The delayed trigger itself: `attacker` gets -1/-0 until end of turn.
    ShrinkAttackerV1 { attacker: ObjectLinkV4 },
    /// Tamiyo's -7: "Draw cards equal to half the number of cards in your
    /// library, rounded up. You get an emblem with 'You have no maximum hand
    /// size.'"
    DrawHalfLibraryThenNoMaximumHandSizeV1,
    /// The controller gains protection from everything until their next
    /// turn (The One Ring).
    ProtectionFromEverythingUntilYourNextTurnV1,
    /// The controller loses 1 life for each burden counter on this
    /// ability's source incarnation (The One Ring).
    LoseLifePerBurdenCounterV1,
    /// Put a burden counter on the source, then draw a card for each burden
    /// counter on it (The One Ring).
    BurdenCounterThenDrawV1,
    /// "You may exile a nonartifact, nonland card from your hand" linked to
    /// the source (Chrome Mox's imprint). A choice.
    MayImprintFromHandV1,
    /// "Change the target of target spell with a single target"
    /// (Misdirection). A choice.
    ChangeTargetOfTargetSpellV1,
    /// "If you control `lands` or fewer lands, search your library for a
    /// basic land card, put it onto the battlefield tapped, then shuffle"
    /// (Edge of Autumn). A choice.
    SearchBasicLandIfAtMostLandsV1 { lands: u8 },
    /// Sacrifice this ability's source incarnation if its controller still
    /// controls it (City of Traitors).
    SacrificeSourceV1,
    /// Veil of Summer's effect.
    VeilOfSummerV1,
    /// Doomsday's pile: exactly five (or all) cards of the controller's
    /// library and graveyard become the library in a chosen order; the rest
    /// are exiled. A choice.
    DoomsdayPileV1,
    /// Thassa's Oracle's entry look and devotion win. A choice.
    ThassasOracleV1,
    /// "If your library has no cards in it, you win the game" (Jace's -8).
    WinIfLibraryEmptyV1,
    /// Show and Tell's effect. A choice.
    ShowAndTellV1,
    /// Sneak Attack's ability. A choice.
    SneakAttackV1,
    /// "Defending player sacrifices `count` permanents" (annihilator). A
    /// choice.
    AnnihilatorV1 { count: u8 },
    /// Atraxa, Grand Unifier's entry reveal. A choice.
    AtraxaRevealV1,
    /// Raph & Mikey, Troublemakers' attack trigger.
    RevealUntilCreatureAttackingV1,
    /// Move the controller's venture marker into a dungeon room
    /// (`e3::dungeons`).
    EnterRoomV1 { dungeon: u16, room: u16 },
    /// A dungeon room's ability. May be a choice.
    RoomAbilityV1 { dungeon: u16, room: u16 },
    /// Acererak the Archlich's entry trigger. A choice.
    AcererakEntersV1,
    /// Acererak the Archlich's attack trigger. A choice.
    AcererakAttacksV1,
    /// A leaf owned by the Vintage cards' module.
    VintageV1(crate::eternal_vintage_v1::VintageOpV1),
    /// A leaf owned by the Vintage Lurrus lists' module.
    LurrusV1(crate::eternal_lurrus_v1::LurrusOpV1),
    /// A leaf owned by the Legacy aggro, Eldrazi and control lists' module.
    E5bV1(crate::eternal_legacy_e5b_v1::E5bOpV1),
    /// A leaf owned by the Pauper Affinity, Tron and Ephemerate lists'
    /// module.
    E6aV1(crate::eternal_pauper_e6a_v1::E6aOpV1),
    /// A leaf owned by wave E5a's module.
    E5aV1(crate::eternal_e5a_v1::E5aOpV1),
    /// A leaf owned by the Pauper Bogles, white aggro and Rakdos Madness
    /// lists' module.
    E6bV1(crate::eternal_pauper_e6b_v1::E6bOpV1),
    /// A leaf owned by wave E7a's module.
    E7aV1(crate::eternal_legacy_e7a_v1::E7aOpV1),
    /// A leaf owned by the Vintage graveyard and tempo lists' module.
    E7bV1(crate::eternal_vintage_e7b_v1::E7bOpV1),
    /// A leaf owned by wave E8b's module.
    E8bV1(crate::eternal_pauper_e8b_v1::E8bOpV1),
    /// A leaf owned by wave E8a's module.
    E8aV1(crate::eternal_legacy_e8a_v1::E8aOpV1),
    /// A leaf owned by wave E9b's module.
    E9bV1(crate::eternal_e9b_v1::E9bOpV1),
    /// A leaf owned by wave E9a's module.
    E9aV1(crate::eternal_legacy_e9a_v1::E9aOpV1),
    /// A leaf owned by Premodern wave P1b's module.
    P1bV1(crate::eternal_premodern_p1b_v1::P1bOpV1),
    /// A leaf owned by Premodern wave P2a's module.
    P2aV1(crate::eternal_premodern_p2a_v1::P2aOpV1),
    /// A leaf owned by Premodern wave P2d's module.
    P2dV1(crate::eternal_premodern_p2d_v1::P2dOpV1),
    /// A leaf owned by Premodern wave P1a's module.
    P1aV1(crate::eternal_premodern_p1a_v1::P1aOpV1),
    /// A leaf owned by Premodern wave P2b's module.
    P2bV1(crate::eternal_premodern_p2b_v1::P2bOpV1),
    /// A leaf owned by Premodern wave P2c's module. Appended to preserve
    /// existing stack and continuation hash discriminants.
    P2cV1(crate::eternal_premodern_p2c_v1::P2cOpV1),
    /// A leaf owned by the outside-the-game zone's module (wishes, learn).
    OutsideGameV1(crate::eternal_outside_game_v1::OutsideGameOpV1),
    /// A leaf owned by sideboard wave S1a's module.
    S1aV1(crate::eternal_sideboard_s1a_v1::S1aOpV1),
    /// A leaf owned by wave S1b's module.
    S1bV1(crate::eternal_sideboard_s1b_v1::S1bOpV1),
    /// A leaf owned by wave S1c's module.
    S1cV1(crate::eternal_sideboard_s1c_v1::S1cOpV1),
    /// A leaf owned by wave S1d's module.
    S1dV1(crate::eternal_sideboard_s1d_v1::S1dOpV1),
    /// Internal completion of one native draw attempt in an owned instruction.
    OwnedDrawCompletedV1 { ordinal: u32 },
    /// Room trigger bound to the exact native venture occurrence.
    RoomBoundV1 {
        entered_at: usize,
        dungeon: u16,
        room: u16,
    },
    /// A leaf owned by Premodern sideboard wave P3a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3aV1(crate::eternal_premodern_p3a_v1::P3aOpV1),
    /// A leaf owned by Premodern sideboard wave P3b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3bV1(crate::eternal_premodern_p3b_v1::P3bOpV1),
    /// A leaf owned by Premodern sideboard wave P3c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3cV1(crate::eternal_premodern_p3c_v1::P3cOpV1),
    /// A leaf owned by Premodern sideboard wave P3d's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3dV1(crate::eternal_premodern_p3d_v1::P3dOpV1),
    /// A leaf owned by Premodern sideboard wave P3e's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3eV1(crate::eternal_premodern_p3e_v1::P3eOpV1),
    /// A leaf owned by Premodern sideboard wave P3f's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3fV1(crate::eternal_premodern_p3f_v1::P3fOpV1),
    /// A leaf owned by Vintage sideboard wave S1e's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    S1eV1(crate::eternal_sideboard_s1e_v1::S1eOpV1),
    /// A leaf owned by Vintage sideboard wave S1f's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    S1fV1(crate::eternal_sideboard_s1f_v1::S1fOpV1),
    /// A leaf owned by Legacy sideboard wave S1g's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    S1gV1(crate::eternal_sideboard_s1g_v1::S1gOpV1),
    /// A leaf owned by Legacy sideboard wave S1l's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    S1lV1(crate::eternal_sideboard_s1l_v1::S1lOpV1),
    /// A leaf owned by Legacy sideboard wave S1m's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    S1mV1(crate::eternal_sideboard_s1m_v1::S1mOpV1),
    /// A leaf owned by Premodern sideboard wave P3h's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    P3hV1(crate::eternal_premodern_p3h_v1::P3hOpV1),
    /// A leaf owned by sideboard wave S1n's module. Appended to preserve
    /// existing stack and continuation hash discriminants.
    S1nV1(crate::eternal_sideboard_s1n_v1::S1nOpV1),
    /// A leaf owned by Vintage Cube wave C1a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C1aV1(crate::eternal_cube_c1a_v1::C1aOpV1),
    /// A leaf owned by Vintage Cube wave C1b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C1bV1(crate::eternal_cube_c1b_v1::C1bOpV1),
    /// A leaf owned by Vintage Cube wave C1c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C1cV1(crate::eternal_cube_c1c_v1::C1cOpV1),
    /// A leaf owned by Vintage Cube wave C2a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C2aV1(crate::eternal_cube_c2a_v1::C2aOpV1),
    /// A leaf owned by Vintage Cube wave C2b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C2bV1(crate::eternal_cube_c2b_v1::C2bOpV1),
    /// A leaf owned by Vintage Cube wave C2c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C2cV1(crate::eternal_cube_c2c_v1::C2cOpV1),
    /// A leaf owned by Vintage Cube wave C3a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C3aV1(crate::eternal_cube_c3a_v1::C3aOpV1),
    /// A leaf owned by Vintage Cube wave C3b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C3bV1(crate::eternal_cube_c3b_v1::C3bOpV1),
    /// A leaf owned by Vintage Cube wave C3c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C3cV1(crate::eternal_cube_c3c_v1::C3cOpV1),
    /// A leaf owned by Vintage Cube wave C4a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C4aV1(crate::eternal_cube_c4a_v1::C4aOpV1),
    /// A leaf owned by Vintage Cube wave C4b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C4bV1(crate::eternal_cube_c4b_v1::C4bOpV1),
    /// A leaf owned by Vintage Cube wave C4c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C4cV1(crate::eternal_cube_c4c_v1::C4cOpV1),
    /// A leaf owned by sideboard wave S1o's module. Appended to preserve
    /// existing stack and continuation hash discriminants.
    S1oV1(crate::eternal_sideboard_s1o_v1::S1oOpV1),
    /// A leaf owned by sideboard wave S1q's module. Appended to preserve
    /// existing stack and continuation hash discriminants.
    S1qV1(crate::eternal_sideboard_s1q_v1::S1qOpV1),
    /// A leaf owned by Vintage Cube wave C5a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C5aV1(crate::eternal_cube_c5a_v1::C5aOpV1),
    /// A leaf owned by Vintage Cube wave C5b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C5bV1(crate::eternal_cube_c5b_v1::C5bOpV1),
    /// A leaf owned by Vintage Cube wave C5c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C5cV1(crate::eternal_cube_c5c_v1::C5cOpV1),
    /// A leaf owned by Vintage Cube wave C5d's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C5dV1(crate::eternal_cube_c5d_v1::C5dOpV1),
    /// A leaf owned by Vintage Cube wave C6a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C6aV1(crate::eternal_cube_c6a_v1::C6aOpV1),
    /// A leaf owned by Vintage Cube wave C6b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C6bV1(crate::eternal_cube_c6b_v1::C6bOpV1),
    /// A leaf owned by Vintage Cube wave C6c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C6cV1(crate::eternal_cube_c6c_v1::C6cOpV1),
    /// A leaf owned by Pauper field wave Pf1a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    Pf1aV1(crate::eternal_pauper_pf1a_v1::Pf1aOpV1),
    /// A leaf owned by Pauper field wave Pf1b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    Pf1bV1(crate::eternal_pauper_pf1b_v1::Pf1bOpV1),
    /// A leaf owned by Pauper field wave Pf1c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    Pf1cV1(crate::eternal_pauper_pf1c_v1::Pf1cOpV1),
    /// A leaf owned by Vintage Cube wave C7a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C7aV1(crate::eternal_cube_c7a_v1::C7aOpV1),
    /// A leaf owned by Vintage Cube wave C7b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C7bV1(crate::eternal_cube_c7b_v1::C7bOpV1),
    /// A leaf owned by Vintage Cube wave C7c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C7cV1(crate::eternal_cube_c7c_v1::C7cOpV1),
    /// A leaf owned by Vintage Cube wave C8a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C8aV1(crate::eternal_cube_c8a_v1::C8aOpV1),
    /// A leaf owned by Vintage Cube wave C8b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C8bV1(crate::eternal_cube_c8b_v1::C8bOpV1),
    /// A leaf owned by Vintage Cube wave C8c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C8cV1(crate::eternal_cube_c8c_v1::C8cOpV1),
    /// A leaf owned by Vintage Cube wave C9a's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C9aV1(crate::eternal_cube_c9a_v1::C9aOpV1),
    /// A leaf owned by Vintage Cube wave C9b's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C9bV1(crate::eternal_cube_c9b_v1::C9bOpV1),
    /// A leaf owned by Vintage Cube wave C9c's module. Appended to
    /// preserve existing stack and continuation hash discriminants.
    C9cV1(crate::eternal_cube_c9c_v1::C9cOpV1),
    /// A leaf owned by Pauper field wave Pf2a's module.
    Pf2aV1(crate::eternal_pauper_pf2a_v1::Pf2aOpV1),
    /// A leaf owned by Pauper field wave Pf2b's module.
    Pf2bV1(crate::eternal_pauper_pf2b_v1::Pf2bOpV1),
    /// A leaf owned by Pauper field wave Pf2c's module.
    Pf2cV1(crate::eternal_pauper_pf2c_v1::Pf2cOpV1),
    /// A leaf owned by Premodern wave P3i's module (Alter Reality). Appended
    /// to preserve existing stack and continuation hash discriminants.
    P3iV1(crate::eternal_premodern_p3i_v1::P3iOpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW02V1(crate::popular_w02_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW01V1(crate::popular_w01_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW05V1(crate::popular_w05_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW09V1(crate::popular_w09_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW10V1(crate::popular_w10_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW06V1(crate::popular_w06_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW03V1(crate::popular_w03_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW08V1(crate::popular_w08_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW04V1(crate::popular_w04_v1::OpV1),
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW07V1(crate::popular_w07_v1::OpV1),
}

/// Whether `condition` triggers on its source's own arrival in the zone it
/// now occupies (entering the battlefield, or Emrakul put into a
/// graveyard), so the trigger's source is that new incarnation rather than
/// the one that left.
pub(crate) fn arrival_condition(condition: crate::trigger::TriggerCondition) -> bool {
    cfg!(feature = "eternal-fixtures")
        && match condition {
            crate::trigger::TriggerCondition::StandardV1(
                crate::standard_cards_v1::StandardTriggerV1::EternalV1(condition),
            ) => match condition {
                EternalTriggerV1::EntersAfterCastV1
                | EternalTriggerV1::EntersIfTombNotCompletedV1
                | EternalTriggerV1::PutIntoGraveyardFromAnywhereV1 => true,
                EternalTriggerV1::E5bV1(condition) => {
                    crate::eternal_legacy_e5b_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E6aV1(condition) => {
                    crate::eternal_pauper_e6a_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E6bV1(condition) => {
                    crate::eternal_pauper_e6b_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E7aV1(condition) => {
                    crate::eternal_legacy_e7a_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E7bV1(condition) => {
                    crate::eternal_vintage_e7b_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E8bV1(condition) => {
                    crate::eternal_pauper_e8b_v1::arrival_condition(condition)
                }
                EternalTriggerV1::E8aV1(condition) => {
                    crate::eternal_legacy_e8a_v1::arrival_condition(condition)
                }
                EternalTriggerV1::C4aV1(condition) => {
                    crate::eternal_cube_c4a_v1::arrival_condition(condition)
                }
                EternalTriggerV1::C5bV1(condition) => {
                    crate::eternal_cube_c5b_v1::arrival_condition(condition)
                }
                EternalTriggerV1::C7cV1(condition) => {
                    crate::eternal_cube_c7c_v1::arrival_condition(condition)
                }
                EternalTriggerV1::C8bV1(condition) => {
                    crate::eternal_cube_c8b_v1::arrival_condition(condition)
                }
                _ => false,
            },
            _ => false,
        }
}

impl EternalOpV1 {
    /// Whether this leaf can yield a player decision, so its program must use
    /// the resumable interpreter.
    pub(crate) fn contains_player_choice(&self) -> bool {
        match self {
            EternalOpV1::E5aV1(op) => op.contains_player_choice(),
            EternalOpV1::E7aV1(op) => op.contains_player_choice(),
            EternalOpV1::E8bV1(op) => op.contains_player_choice(),
            EternalOpV1::E8aV1(op) => op.contains_player_choice(),
            EternalOpV1::E9bV1(op) => op.contains_player_choice(),
            EternalOpV1::S1dV1(op) => op.contains_player_choice(),
            EternalOpV1::S1bV1(op) => op.contains_player_choice(),
            EternalOpV1::E9aV1(op) => op.contains_player_choice(),
            EternalOpV1::P1bV1(op) => op.contains_player_choice(),
            EternalOpV1::P2aV1(op) => op.contains_player_choice(),
            EternalOpV1::P2cV1(op) => op.contains_player_choice(),
            EternalOpV1::P2dV1(op) => op.contains_player_choice(),
            EternalOpV1::P1aV1(op) => op.contains_player_choice(),
            EternalOpV1::P2bV1(op) => op.contains_player_choice(),
            EternalOpV1::OutsideGameV1(op) => op.contains_player_choice(),
            EternalOpV1::S1cV1(op) => op.contains_player_choice(),
            EternalOpV1::S1aV1(op) => op.contains_player_choice(),
            EternalOpV1::P3aV1(op) => op.contains_player_choice(),
            EternalOpV1::P3bV1(op) => op.contains_player_choice(),
            EternalOpV1::P3cV1(op) => op.contains_player_choice(),
            EternalOpV1::P3dV1(op) => op.contains_player_choice(),
            EternalOpV1::P3eV1(op) => op.contains_player_choice(),
            EternalOpV1::P3fV1(op) => op.contains_player_choice(),
            EternalOpV1::S1eV1(op) => op.contains_player_choice(),
            EternalOpV1::S1fV1(op) => op.contains_player_choice(),
            EternalOpV1::S1gV1(op) => op.contains_player_choice(),
            EternalOpV1::P3hV1(op) => op.contains_player_choice(),
            EternalOpV1::S1nV1(op) => op.contains_player_choice(),
            EternalOpV1::C1aV1(op) => op.contains_player_choice(),
            EternalOpV1::C1bV1(op) => op.contains_player_choice(),
            EternalOpV1::C1cV1(op) => op.contains_player_choice(),
            EternalOpV1::C2aV1(op) => op.contains_player_choice(),
            EternalOpV1::C2bV1(op) => op.contains_player_choice(),
            EternalOpV1::C2cV1(op) => op.contains_player_choice(),
            EternalOpV1::C3aV1(op) => op.contains_player_choice(),
            EternalOpV1::C3bV1(op) => op.contains_player_choice(),
            EternalOpV1::C3cV1(op) => op.contains_player_choice(),
            EternalOpV1::C4aV1(op) => op.contains_player_choice(),
            EternalOpV1::C4bV1(op) => op.contains_player_choice(),
            EternalOpV1::C4cV1(op) => op.contains_player_choice(),
            EternalOpV1::S1oV1(op) => op.contains_player_choice(),
            EternalOpV1::S1qV1(op) => op.contains_player_choice(),
            EternalOpV1::C5aV1(op) => op.contains_player_choice(),
            EternalOpV1::C5bV1(op) => op.contains_player_choice(),
            EternalOpV1::C5cV1(op) => op.contains_player_choice(),
            EternalOpV1::C5dV1(op) => op.contains_player_choice(),
            EternalOpV1::C6aV1(op) => op.contains_player_choice(),
            EternalOpV1::C6bV1(op) => op.contains_player_choice(),
            EternalOpV1::C6cV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf1aV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf1bV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf1cV1(op) => op.contains_player_choice(),
            EternalOpV1::C7aV1(op) => op.contains_player_choice(),
            EternalOpV1::C7bV1(op) => op.contains_player_choice(),
            EternalOpV1::C7cV1(op) => op.contains_player_choice(),
            EternalOpV1::C8aV1(op) => op.contains_player_choice(),
            EternalOpV1::C8bV1(op) => op.contains_player_choice(),
            EternalOpV1::C8cV1(op) => op.contains_player_choice(),
            EternalOpV1::C9aV1(op) => op.contains_player_choice(),
            EternalOpV1::C9bV1(op) => op.contains_player_choice(),
            EternalOpV1::C9cV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf2aV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf2bV1(op) => op.contains_player_choice(),
            EternalOpV1::Pf2cV1(op) => op.contains_player_choice(),
            EternalOpV1::P3iV1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW07V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW04V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW08V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW06V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW10V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW09V1(op) => op.contains_player_choice(),
            #[cfg(feature = "popular-202612-fixtures")]
            EternalOpV1::PopularW02V1(op) => op.contains_player_choice(),
            _ => e3::contains_player_choice(self),
        }
    }

    /// Whether the resumable interpreter runs this leaf through its own
    /// driver: a leaf with a player decision, a draw with a replacement
    /// choice, or a wave E5a departure (Kozilek's Command's exiles after
    /// its draw, Flash's payment or sacrifice) that first matches the
    /// resolution's earlier events. Those departures stage no decision.
    pub(crate) fn drives_in_resumable(&self) -> bool {
        self.contains_player_choice()
            || owned_draws_v1::recognizes(self)
            || matches!(
                self,
                EternalOpV1::E5aV1(
                    crate::eternal_e5a_v1::E5aOpV1::ExileGraveyardTargetsAfterDrawV1 { .. }
                        | crate::eternal_e5a_v1::E5aOpV1::ExileCreatureAfterDrawV1 { .. }
                        | crate::eternal_e5a_v1::E5aOpV1::FlashPayV1 { .. }
                        | crate::eternal_e5a_v1::E5aOpV1::FlashSacrificeV1 { .. }
                )
            )
            || matches!(self, EternalOpV1::OwnedDrawCompletedV1 { .. } | EternalOpV1::EnterRoomV1 { .. })
            || matches!(self, EternalOpV1::DelayedUpkeepDrawV1)
            || matches!(self, EternalOpV1::E7aV1(crate::eternal_legacy_e7a_v1::E7aOpV1::EchoOfEonsV1))
            || matches!(
                self,
                EternalOpV1::VintageV1(
                    crate::eternal_vintage_v1::VintageOpV1::CovetedJewelChangesHandsV1
                    | crate::eternal_vintage_v1::VintageOpV1::ParadoxicalOutcomeV1
                    | crate::eternal_vintage_v1::VintageOpV1::ParadoxicalOutcomeDrawCompletedV1 { .. }
                )
            )
            || matches!(self, EternalOpV1::P1aV1(op) if op.draws())
            || matches!(
                self,
                EternalOpV1::E8bV1(crate::eternal_pauper_e8b_v1::E8bOpV1::RingLootV1)
            )
    }
}

/// The number of energy counters `player` has.
pub fn energy(state: &GameState, player: PlayerId) -> u32 {
    state
        .eternal_v1
        .as_ref()
        .map_or(0, |eternal| eternal.energy[player.index()])
}

/// Pays an energy cost, or returns `None` without change if `player` has
/// fewer than `amount` energy counters.
pub(crate) fn pay_energy(state: &mut GameState, player: PlayerId, amount: u8) -> Option<()> {
    let available = energy(state, player);
    let remaining = available.checked_sub(u32::from(amount))?;
    if amount > 0 {
        state.eternal_v1.get_or_insert_with(Default::default).energy[player.index()] = remaining;
    }
    Some(())
}

/// Replicate (702.56): the cost paid once per copy. The number of payments
/// is announced like X and stored as the spell's X value; the spell's mana
/// cost has no X, so its mana value is unchanged.
pub fn replicate_cost(name: &str) -> Option<Cost> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(cost) = crate::popular_w03_v1::replicate_cost(name) {
        return Some(cost);
    }
    match name {
        "Lose Focus" | "Gigadrowse" => Some(Cost {
            pips: &[Pip::Colored(ManaColor::U)],
            generic: 0,
            x_count: 0,
        }),
        _ => crate::eternal_legacy_e5b_v1::replicate_cost(name),
    }
}

const fn etb(effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition: TriggerCondition::Etb,
        home_zone: Zone::Battlefield,
        intervening_if_kicked: false,
        intervening_if_controls_another_source_card: false,
        face_index: 0,
        effect,
    }
}

const MELDED_MOXITE: &str = "Melded Moxite";
const INVENTORS_AXE: &str = "Inventor's Axe";
const BALEFUL_STRIX: &str = "Baleful Strix";
const GIANTS_BOULDER: &str = "Giant's Boulder";
const AUGUR_OF_BOLAS: &str = "Augur of Bolas";
const THORN_OF_THE_BLACK_ROSE: &str = "Thorn of the Black Rose";
const DIMIR_AQUEDUCT: &str = "Dimir Aqueduct";
const DRAGONS_RAGE_CHANNELER: &str = "Dragon's Rage Channeler";
const MURKTIDE_REGENT: &str = "Murktide Regent";
const MOONSHADOW: &str = "Moonshadow";
const ORCISH_BOWMASTERS: &str = "Orcish Bowmasters";
const NETHERGOYF: &str = "Nethergoyf";
const BRAZEN_BORROWER: &str = "Brazen Borrower";
const MISHRAS_BAUBLE: &str = "Mishra's Bauble";
const URZAS_BAUBLE: &str = "Urza's Bauble";
const ORC_ARMY_TOKEN: &str = "Orc Army Token";
const TAMIYO: &str = "Tamiyo, Inquisitive Student";
const BILBO: &str = "Bilbo, Thief in the Night";

const fn trigger(condition: TriggerCondition, effect: fn() -> EffectOp) -> TriggeredAbilityDef {
    TriggeredAbilityDef {
        condition,
        ..etb(effect)
    }
}

const fn eternal_trigger(
    condition: EternalTriggerV1,
    effect: fn() -> EffectOp,
) -> TriggeredAbilityDef {
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::EternalV1(condition)),
        effect,
    )
}

fn eternal(op: EternalOpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(op))
}

/// "Whenever you cast a noncreature spell, surveil 1."
fn surveil_one() -> EffectOp {
    EffectOp::Surveil {
        player: PlayerRef::Controller,
        count: 1,
    }
}

/// "Put a +1/+1 counter on this creature."
fn plus_one_counter_on_source() -> EffectOp {
    EffectOp::AddPlusOneCounterToAbilitySource
}

fn remove_minus_one_counter_from_source() -> EffectOp {
    eternal(EternalOpV1::RemoveMinusOneCounterFromSourceV1)
}

/// Orcish Bowmasters: "this creature deals 1 damage to any target. Then
/// amass Orcs 1." Amass (701.47a): if you control no Army, create a 0/0
/// black Orc Army creature token; then put a +1/+1 counter on an Army you
/// control, chosen if there are several.
fn bowmasters_ping_then_amass() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DealDamage {
            target: TargetRef::Target(0),
            amount: 1,
        },
        eternal(EternalOpV1::CreateOrcArmyIfNoneV1),
        EffectOp::StandardV1(StandardOpV1::PlayerChoosesControlledPermanent {
            player: PlayerRef::Controller,
            filter: StandardPermanentFilterV1::ArmyV1,
            action: StandardChosenActionV1::PutPlusOneCountersV1(1),
        }),
    ])
}

pub(crate) fn delayed_upkeep_draw() -> EffectOp {
    eternal(EternalOpV1::DelayedUpkeepDrawV1)
}

/// "`searcher` may search their library ...": `searcher` chooses between
/// doing nothing (the first option) and `search`. A player who declines
/// neither searches nor shuffles; a player who searches may still find
/// nothing when the search names a quality (701.23b) and then shuffles, so
/// both answers stay open even with no matching card in the library.
pub(crate) fn may_search(searcher: PlayerRef, search: EffectOp) -> EffectOp {
    EffectOp::Choice {
        controller: searcher,
        options: vec![EffectOp::Sequence(Vec::new()), search],
    }
}

/// "Whenever Bilbo attacks, you may cast an artifact, instant, or sorcery
/// spell from your graveyard." The cast happens during the resolution and
/// pays its costs; `exiled_instead_of_graveyard` applies the rest.
fn bilbo_cast_from_graveyard() -> EffectOp {
    EffectOp::SelectObjectsV1 {
        rule: crate::effect::ObjectSelectionRuleV1 {
            player: PlayerRef::Controller,
            zone: Zone::Graveyard,
            any_player: false,
            filter: crate::effect::ObjectSelectionFilterV1::CastableArtifactInstantOrSorceryV1,
            min: 0,
            max: 1,
            action: crate::effect::ObjectSelectionActionV1::CastFromGraveyardV1,
        },
    }
}

/// "Whenever Tamiyo attacks, investigate."
fn tamiyo_investigate() -> EffectOp {
    EffectOp::CreateToken {
        token_def: card_id_by_name("Clue Token").expect("Clue Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

/// "When you draw your third card in a turn, exile Tamiyo, then return her
/// to the battlefield transformed under her owner's control."
fn tamiyo_transform() -> EffectOp {
    eternal(EternalOpV1::ExileThenReturnTransformedV1)
}

/// "When this artifact enters, you may discard a card. If you do, draw two
/// cards."
fn may_discard_then_draw_two() -> EffectOp {
    crate::eternal_vintage_e7b_v1::may_discard_then_draw(2)
}

/// "When this Equipment enters, you get {E}{E}."
fn get_two_energy() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(EternalOpV1::GainEnergy {
        amount: 2,
    }))
}

/// "When this Equipment enters, attach it to target creature you control."
fn attach_to_target() -> EffectOp {
    EffectOp::AttachSourceToTarget {
        object: ObjectRef::Target(0),
    }
}

fn draw_one() -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 1,
    }
}

fn scry_two() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 2,
    }
}

/// "Look at the top three cards of your library. You may reveal an instant
/// or sorcery card from among them and put it into your hand. Put the rest
/// on the bottom of your library in any order." The look is private; only
/// the revealed card becomes public.
fn augur_look() -> EffectOp {
    EffectOp::LookTopSelectV1 {
        player: PlayerRef::Controller,
        count: LibraryLookCount::Fixed(3),
        rule: LibraryPickRule {
            pick: 1,
            choose_rest_order: true,
            selection: Some(LibraryPickSelectionV1 {
                without_mana_cost: crate::engine::FreeCastV1(false),
                filter: LibraryPickFilterV1::InstantOrSorcery,
                optional: true,
                destination: Zone::Hand,
                reveal_selected: true,
            }),
        },
        pick_x: false,
    }
}

fn become_monarch() -> EffectOp {
    EffectOp::BecomeMonarch
}

/// "When this land enters, return a land you control to its owner's hand."
/// Not targeted; the land is chosen on resolution and may be this one.
fn return_controlled_land() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::PlayerChoosesControlledPermanent {
        player: PlayerRef::Controller,
        filter: StandardPermanentFilterV1::Land,
        action: StandardChosenActionV1::ReturnToOwnersHand,
    })
}

const MELDED_MOXITE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(may_discard_then_draw_two)];
const INVENTORS_AXE_TRIGGERS: [TriggeredAbilityDef; 2] =
    [etb(get_two_energy), etb(attach_to_target)];
const BALEFUL_STRIX_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(draw_one)];
const GIANTS_BOULDER_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(scry_two)];
const AUGUR_OF_BOLAS_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(augur_look)];
const THORN_OF_THE_BLACK_ROSE_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(become_monarch)];
const DIMIR_AQUEDUCT_TRIGGERS: [TriggeredAbilityDef; 1] = [etb(return_controlled_land)];
const DRAGONS_RAGE_CHANNELER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::CastNoncreatureSpell, surveil_one)];
const MURKTIDE_REGENT_TRIGGERS: [TriggeredAbilityDef; 1] = [eternal_trigger(
    EternalTriggerV1::InstantOrSorceryCardLeavesYourGraveyard,
    plus_one_counter_on_source,
)];
const MOONSHADOW_TRIGGERS: [TriggeredAbilityDef; 1] = [eternal_trigger(
    EternalTriggerV1::PermanentCardsToYourGraveyardWhileMinusCounter,
    remove_minus_one_counter_from_source,
)];
const BILBO_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::Attacks,
    bilbo_cast_from_graveyard,
)];
const TAMIYO_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Attacks, tamiyo_investigate),
    trigger(TriggerCondition::DrawNth(3), tamiyo_transform),
];
const ORCISH_BOWMASTERS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    etb(bowmasters_ping_then_amass),
    eternal_trigger(
        EternalTriggerV1::OpponentDrawsExceptFirstInDrawStep,
        bowmasters_ping_then_amass,
    ),
];

/// Triggered abilities of this module's cards.
pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w07_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w04_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w08_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w03_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w05_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w01_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let triggers = crate::popular_w09_v1::triggers_for(name);
        if !triggers.is_empty() {
            return triggers;
        }
    }
    // Premodern wave P2c's cards head the chain.
    let p2c = crate::eternal_premodern_p2c_v1::triggers_for(name);
    if !p2c.is_empty() {
        return p2c;
    }
    match name {
        MELDED_MOXITE => &MELDED_MOXITE_TRIGGERS,
        INVENTORS_AXE => &INVENTORS_AXE_TRIGGERS,
        BALEFUL_STRIX => &BALEFUL_STRIX_TRIGGERS,
        GIANTS_BOULDER => &GIANTS_BOULDER_TRIGGERS,
        AUGUR_OF_BOLAS => &AUGUR_OF_BOLAS_TRIGGERS,
        THORN_OF_THE_BLACK_ROSE => &THORN_OF_THE_BLACK_ROSE_TRIGGERS,
        DIMIR_AQUEDUCT => &DIMIR_AQUEDUCT_TRIGGERS,
        DRAGONS_RAGE_CHANNELER => &DRAGONS_RAGE_CHANNELER_TRIGGERS,
        MURKTIDE_REGENT => &MURKTIDE_REGENT_TRIGGERS,
        MOONSHADOW => &MOONSHADOW_TRIGGERS,
        ORCISH_BOWMASTERS => &ORCISH_BOWMASTERS_TRIGGERS,
        TAMIYO => &TAMIYO_TRIGGERS,
        BILBO => &BILBO_TRIGGERS,
        _ => match e3::triggers_for(name) {
            [] => crate::eternal_vintage_v1::triggers_for(name),
            triggers => triggers,
        },
    }
}

/// Target specs of this module's triggered abilities, per ability.
pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w07_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w04_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w08_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w03_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w10_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w05_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w01_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(spec) = crate::popular_w09_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Sideboard wave S1a's cards fall through the other waves' trigger
    // tables, which would answer for them, so they answer first.
    if let Some(spec) = crate::eternal_sideboard_s1a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage sideboard wave S1e's printed triggers, the tail of those tables,
    // answer as early, as does suspend's trigger on any card Suspend exiled.
    if let Some(spec) = crate::eternal_sideboard_s1e_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage sideboard wave S1f's queued triggers.
    if let Some(spec) = crate::eternal_sideboard_s1f_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legacy sideboard wave S1g's printed and queued triggers.
    if let Some(spec) = crate::eternal_sideboard_s1g_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legacy sideboard wave S1l's printed trigger.
    if let Some(spec) = crate::eternal_sideboard_s1l_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legacy sideboard wave S1m's printed trigger.
    if let Some(spec) = crate::eternal_sideboard_s1m_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3h's printed and queued triggers, the tail of
    // those trigger tables.
    if let Some(spec) = crate::eternal_premodern_p3h_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legacy sideboard wave S1o's printed triggers.
    if let Some(spec) = crate::eternal_sideboard_s1o_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legacy sideboard wave S1q's printed triggers and Saga chapters.
    if let Some(spec) = crate::eternal_sideboard_s1q_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C1a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c1a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C1b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c1b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C1c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c1c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C2a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c2a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C2b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c2b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C2c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c2c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C3a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c3a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C3b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c3b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C3c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c3c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C4a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c4a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C4b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c4b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C4c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c4c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C5a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c5a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C5b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c5b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C5c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c5c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C5d's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c5d_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C6a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c6a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C6b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c6b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C6c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c6c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Pauper field wave Pf1a's printed and queued triggers.
    if let Some(spec) = crate::eternal_pauper_pf1a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Pauper field wave Pf1b's printed and queued triggers.
    if let Some(spec) = crate::eternal_pauper_pf1b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Pauper field wave Pf1c's printed and queued triggers.
    if let Some(spec) = crate::eternal_pauper_pf1c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C7a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c7a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C7b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c7b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C7c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c7c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C8a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c8a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C8b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c8b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C8c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c8c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C9a's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c9a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C9b's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c9b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Vintage Cube wave C9c's printed and queued triggers.
    if let Some(spec) = crate::eternal_cube_c9c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Pauper field waves Pf2a, Pf2b and Pf2c printed and queued triggers.
    if let Some(spec) = crate::eternal_pauper_pf2a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    if let Some(spec) = crate::eternal_pauper_pf2b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    if let Some(spec) = crate::eternal_pauper_pf2c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3a's queued triggers.
    if let Some(spec) = crate::eternal_premodern_p3a_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3b's printed triggers.
    if let Some(spec) = crate::eternal_premodern_p3b_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3c's printed triggers.
    if let Some(spec) = crate::eternal_premodern_p3c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3d's queued triggers.
    if let Some(spec) = crate::eternal_premodern_p3d_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern sideboard wave P3f's queued triggers.
    if let Some(spec) = crate::eternal_premodern_p3f_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Premodern wave P2c.
    if let Some(spec) = crate::eternal_premodern_p2c_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    // Legolas's Quick Reflexes' trigger, granted to any creature (wave E9a).
    if let Some(spec) = crate::eternal_legacy_e9a_v1::granted_trigger_target_spec(effect) {
        return Some(spec);
    }
    // Guardian Scalelord's Backup 1 attack trigger, granted to any creature
    // (Vintage Cube wave C7c).
    if let Some(spec) = crate::eternal_cube_c7c_v1::granted_trigger_target_spec(effect) {
        return Some(spec);
    }
    // Nadu, Winged Wisdom's targeting trigger and Serra Paragon's dies trigger,
    // granted to any permanent (Vintage Cube wave C9b).
    if let Some(spec) = crate::eternal_cube_c9b_v1::granted_trigger_target_spec(effect) {
        return Some(spec);
    }
    match name {
        INVENTORS_AXE => Some(if *effect == attach_to_target() {
            TargetSpec::ControlledCreature
        } else {
            TargetSpec::None
        }),
        ORCISH_BOWMASTERS => Some(if *effect == bowmasters_ping_then_amass() {
            TargetSpec::AnyTarget
        } else {
            TargetSpec::None
        }),
        DRAGONS_RAGE_CHANNELER
        | MURKTIDE_REGENT
        | MOONSHADOW
        | MISHRAS_BAUBLE
        | URZAS_BAUBLE
        | TAMIYO
        | BILBO => Some(TargetSpec::None),
        _ => e3::trigger_target_spec(name, effect)
            .or_else(|| crate::eternal_vintage_v1::trigger_target_spec(name, effect)),
    }
}

/// Agony Warp: "Target creature gets -3/-0 until end of turn. Target
/// creature gets -0/-3 until end of turn."
pub fn agony_warp() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        EternalOpV1::PumpEachLegalTargetV1 {
            pumps: vec![(-3, 0), (0, -3)],
        },
    ))
}

/// Plunder the Trollshaws: "Draw a card. If this spell was cast from a
/// graveyard, draw two cards instead." Flashback is the card's own
/// `CardDef::flashback`.
pub fn plunder_the_trollshaws() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        EternalOpV1::DrawCastFromGraveyardV1 {
            normal: 1,
            from_graveyard: 2,
        },
    ))
}

/// Thoughtseize: "Target player reveals their hand. You choose a nonland
/// card from it. That player discards that card. You lose 2 life." The
/// target may be the caster.
pub fn thoughtseize() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::RevealTargetHandChooseNonlandDiscard {
            player: PlayerRef::Target(0),
        },
        EffectOp::LoseLife {
            player: PlayerRef::Controller,
            amount: 2,
        },
    ])
}

/// Fatal Push: "Destroy target creature if it has mana value 2 or less.
/// Revolt -- Destroy that creature if it has mana value 4 or less instead
/// if a permanent left the battlefield under your control this turn."
pub fn fatal_push() -> EffectOp {
    eternal(EternalOpV1::DestroyTargetCreatureManaValueAtMostRevoltV1 {
        normal: 2,
        revolt: 4,
    })
}

/// Unholy Heat: "Unholy Heat deals 2 damage to target creature or
/// planeswalker. Delirium -- Unholy Heat deals 6 damage instead if there are
/// four or more card types among cards in your graveyard."
pub fn unholy_heat() -> EffectOp {
    eternal(EternalOpV1::DamageTargetDeliriumV1 {
        normal: 2,
        delirium: 6,
    })
}

/// Prismari Charm's first mode: "Surveil 2, then draw a card."
pub fn prismari_charm_surveil_draw() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::Surveil {
            player: PlayerRef::Controller,
            count: 2,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

/// Prismari Charm's second mode: "Prismari Charm deals 1 damage to each of
/// one or two targets."
pub fn prismari_charm_damage() -> EffectOp {
    eternal(EternalOpV1::DamageEachLegalTargetV1 {
        amount: 1,
        spec: TargetSpec::StandardV1(
            crate::standard_cards_v1::StandardTargetV1::OneOrTwoAnyTargetsV1,
        ),
    })
}

/// "Return target ... permanent to its owner's hand" (Prismari Charm's third
/// mode, Petty Theft).
pub fn return_target_to_owners_hand() -> EffectOp {
    EffectOp::MoveAllTargets {
        to_zone: Zone::Hand,
    }
}

/// Mishra's Bauble's ability: "Look at the top card of target player's
/// library. Draw a card at the beginning of the next turn's upkeep."
pub fn mishras_bauble() -> EffectOp {
    EffectOp::Sequence(vec![
        eternal(EternalOpV1::LookAtTopOfTargetLibraryV1),
        eternal(EternalOpV1::DrawAtNextUpkeepV1),
    ])
}

/// Urza's Bauble's ability: "Look at a card at random in target player's
/// hand. You draw a card at the beginning of the next turn's upkeep."
pub fn urzas_bauble() -> EffectOp {
    EffectOp::Sequence(vec![
        eternal(EternalOpV1::LookAtRandomCardInTargetHandV1),
        eternal(EternalOpV1::DrawAtNextUpkeepV1),
    ])
}

/// Tamiyo, Seasoned Scholar's +2: "Until your next turn, whenever a creature
/// attacks you or a planeswalker you control, it gets -1/-0 until end of
/// turn."
pub fn tamiyo_plus_two() -> EffectOp {
    eternal(EternalOpV1::ShrinkAttackersUntilYourNextTurnV1)
}

/// Tamiyo, Seasoned Scholar's -3: "Return target instant or sorcery card
/// from your graveyard to your hand. If it's a green card, add one mana of
/// any color."
pub fn tamiyo_minus_three() -> EffectOp {
    let return_it = EffectOp::MoveAllTargets {
        to_zone: Zone::Hand,
    };
    let any_color = EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: [
            ManaColor::W,
            ManaColor::U,
            ManaColor::B,
            ManaColor::R,
            ManaColor::G,
        ]
        .into_iter()
        .map(|color| EffectOp::AddMana {
            player: PlayerRef::Controller,
            colors: vec![color],
        })
        .collect(),
    };
    EffectOp::Conditional {
        cond: crate::effect::EffectCond::TargetIsColor(0, ManaColor::G),
        then: Box::new(EffectOp::Sequence(vec![return_it.clone(), any_color])),
        else_: Box::new(return_it),
    }
}

/// Tamiyo, Seasoned Scholar's -7.
pub fn tamiyo_minus_seven() -> EffectOp {
    eternal(EternalOpV1::DrawHalfLibraryThenNoMaximumHandSizeV1)
}

/// Campfire's second ability: commanders do not exist in these games, so
/// it shuffles the controller's graveyard into their library.
pub fn campfire_shuffle_graveyard() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        EternalOpV1::ShuffleGraveyardIntoLibrary,
    ))
}

pub(crate) fn execute(op: &EternalOpV1, ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    step_bound_v1::crossed_v1(state)?;
    match op {
        EternalOpV1::VintageV1(op) => crate::eternal_vintage_v1::execute(op, ctx, state),
        EternalOpV1::LurrusV1(op) => return crate::eternal_lurrus_v1::execute(op, ctx, state),
        EternalOpV1::E5bV1(op) => crate::eternal_legacy_e5b_v1::execute(op, ctx, state),
        EternalOpV1::E6aV1(op) => crate::eternal_pauper_e6a_v1::execute(op, ctx, state),
        EternalOpV1::E5aV1(op) => crate::eternal_e5a_v1::execute(op, ctx, state),
        EternalOpV1::E6bV1(op) => crate::eternal_pauper_e6b_v1::execute(op, ctx, state),
        EternalOpV1::E7aV1(op) => crate::eternal_legacy_e7a_v1::execute(op, ctx, state),
        EternalOpV1::E7bV1(op) => return crate::eternal_vintage_e7b_v1::execute(op, ctx, state),
        EternalOpV1::E8bV1(op) => crate::eternal_pauper_e8b_v1::execute(op, ctx, state),
        EternalOpV1::E8aV1(op) => return crate::eternal_legacy_e8a_v1::execute(op, ctx, state),
        EternalOpV1::E9bV1(op) => crate::eternal_e9b_v1::execute(op, ctx, state),
        EternalOpV1::S1dV1(op) => crate::eternal_sideboard_s1d_v1::execute(op, ctx, state),
        EternalOpV1::S1bV1(op) => crate::eternal_sideboard_s1b_v1::execute(op, ctx, state),
        EternalOpV1::E9aV1(op) => crate::eternal_legacy_e9a_v1::execute(op, ctx, state),
        EternalOpV1::P1bV1(op) => crate::eternal_premodern_p1b_v1::execute(op, ctx, state),
        EternalOpV1::P2aV1(op) => crate::eternal_premodern_p2a_v1::execute(op, ctx, state),
        EternalOpV1::P2cV1(op) => return crate::eternal_premodern_p2c_v1::execute(op, ctx, state),
        EternalOpV1::P2dV1(op) => return crate::eternal_premodern_p2d_v1::execute(op, ctx, state),
        EternalOpV1::P1aV1(op) => crate::eternal_premodern_p1a_v1::execute(op, ctx, state),
        EternalOpV1::P2bV1(op) => crate::eternal_premodern_p2b_v1::execute(op, ctx, state),
        EternalOpV1::OutsideGameV1(op) => crate::eternal_outside_game_v1::execute(op, ctx, state),
        EternalOpV1::S1cV1(op) => crate::eternal_sideboard_s1c_v1::execute(op, ctx, state),
        EternalOpV1::S1aV1(op) => crate::eternal_sideboard_s1a_v1::execute(op, ctx, state),
        EternalOpV1::P3aV1(op) => crate::eternal_premodern_p3a_v1::execute(op, ctx, state),
        EternalOpV1::P3bV1(op) => crate::eternal_premodern_p3b_v1::execute(op, ctx, state),
        EternalOpV1::P3cV1(op) => return crate::eternal_premodern_p3c_v1::execute(op, ctx, state),
        EternalOpV1::P3dV1(op) => crate::eternal_premodern_p3d_v1::execute(op, ctx, state),
        EternalOpV1::P3eV1(op) => crate::eternal_premodern_p3e_v1::execute(op, ctx, state),
        EternalOpV1::P3fV1(op) => crate::eternal_premodern_p3f_v1::execute(op, ctx, state),
        EternalOpV1::S1eV1(op) => crate::eternal_sideboard_s1e_v1::execute(op, ctx, state),
        EternalOpV1::S1fV1(op) => crate::eternal_sideboard_s1f_v1::execute(op, ctx, state),
        EternalOpV1::S1gV1(op) => crate::eternal_sideboard_s1g_v1::execute(op, ctx, state),
        EternalOpV1::S1lV1(op) => crate::eternal_sideboard_s1l_v1::execute(op, ctx, state),
        EternalOpV1::S1mV1(op) => crate::eternal_sideboard_s1m_v1::execute(op, ctx, state)?,
        EternalOpV1::P3hV1(op) => crate::eternal_premodern_p3h_v1::execute(op, ctx, state),
        EternalOpV1::S1nV1(op) => crate::eternal_sideboard_s1n_v1::execute(op, ctx, state),
        EternalOpV1::C1aV1(op) => crate::eternal_cube_c1a_v1::execute(op, ctx, state),
        EternalOpV1::C1bV1(op) => crate::eternal_cube_c1b_v1::execute(op, ctx, state),
        EternalOpV1::C1cV1(op) => crate::eternal_cube_c1c_v1::execute(op, ctx, state),
        EternalOpV1::C2aV1(op) => crate::eternal_cube_c2a_v1::execute(op, ctx, state),
        EternalOpV1::C2bV1(op) => crate::eternal_cube_c2b_v1::execute(op, ctx, state),
        EternalOpV1::C2cV1(op) => crate::eternal_cube_c2c_v1::execute(op, ctx, state),
        EternalOpV1::C3aV1(op) => crate::eternal_cube_c3a_v1::execute(op, ctx, state),
        EternalOpV1::C3bV1(op) => crate::eternal_cube_c3b_v1::execute(op, ctx, state),
        EternalOpV1::C3cV1(op) => crate::eternal_cube_c3c_v1::execute(op, ctx, state),
        EternalOpV1::C4aV1(op) => crate::eternal_cube_c4a_v1::execute(op, ctx, state),
        EternalOpV1::C4bV1(op) => crate::eternal_cube_c4b_v1::execute(op, ctx, state),
        EternalOpV1::C4cV1(op) => crate::eternal_cube_c4c_v1::execute(op, ctx, state),
        EternalOpV1::S1oV1(op) => crate::eternal_sideboard_s1o_v1::execute(op, ctx, state),
        EternalOpV1::S1qV1(op) => crate::eternal_sideboard_s1q_v1::execute(op, ctx, state),
        EternalOpV1::C5aV1(op) => crate::eternal_cube_c5a_v1::execute(op, ctx, state),
        EternalOpV1::C5bV1(op) => crate::eternal_cube_c5b_v1::execute(op, ctx, state),
        EternalOpV1::C5cV1(op) => crate::eternal_cube_c5c_v1::execute(op, ctx, state),
        EternalOpV1::C5dV1(op) => crate::eternal_cube_c5d_v1::execute(op, ctx, state),
        EternalOpV1::C6aV1(op) => crate::eternal_cube_c6a_v1::execute(op, ctx, state),
        EternalOpV1::C6bV1(op) => crate::eternal_cube_c6b_v1::execute(op, ctx, state),
        EternalOpV1::C6cV1(op) => crate::eternal_cube_c6c_v1::execute(op, ctx, state),
        EternalOpV1::Pf1aV1(op) => crate::eternal_pauper_pf1a_v1::execute(op, ctx, state),
        EternalOpV1::Pf1bV1(op) => crate::eternal_pauper_pf1b_v1::execute(op, ctx, state),
        EternalOpV1::Pf1cV1(op) => crate::eternal_pauper_pf1c_v1::execute(op, ctx, state),
        EternalOpV1::C7aV1(op) => crate::eternal_cube_c7a_v1::execute(op, ctx, state),
        EternalOpV1::C7bV1(op) => crate::eternal_cube_c7b_v1::execute(op, ctx, state),
        EternalOpV1::C7cV1(op) => crate::eternal_cube_c7c_v1::execute(op, ctx, state),
        EternalOpV1::C8aV1(op) => crate::eternal_cube_c8a_v1::execute(op, ctx, state),
        EternalOpV1::C8bV1(op) => crate::eternal_cube_c8b_v1::execute(op, ctx, state),
        EternalOpV1::C8cV1(op) => crate::eternal_cube_c8c_v1::execute(op, ctx, state),
        EternalOpV1::C9aV1(op) => crate::eternal_cube_c9a_v1::execute(op, ctx, state),
        EternalOpV1::C9bV1(op) => crate::eternal_cube_c9b_v1::execute(op, ctx, state),
        EternalOpV1::C9cV1(op) => crate::eternal_cube_c9c_v1::execute(op, ctx, state),
        EternalOpV1::Pf2aV1(op) => crate::eternal_pauper_pf2a_v1::execute(op, ctx, state),
        EternalOpV1::Pf2bV1(op) => crate::eternal_pauper_pf2b_v1::execute(op, ctx, state),
        EternalOpV1::Pf2cV1(op) => crate::eternal_pauper_pf2c_v1::execute(op, ctx, state),
        EternalOpV1::P3iV1(op) => crate::eternal_premodern_p3i_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW07V1(op) => crate::popular_w07_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW04V1(op) => crate::popular_w04_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW08V1(op) => crate::popular_w08_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW03V1(op) => crate::popular_w03_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW06V1(op) => crate::popular_w06_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW10V1(op) => crate::popular_w10_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW09V1(op) => crate::popular_w09_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW05V1(op) => crate::popular_w05_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW01V1(op) => crate::popular_w01_v1::execute(op, ctx, state),
        #[cfg(feature = "popular-202612-fixtures")]
        EternalOpV1::PopularW02V1(op) => crate::popular_w02_v1::execute(op, ctx, state),
        EternalOpV1::GainEnergy { amount } => {
            let eternal = state.eternal_v1.get_or_insert_with(Default::default);
            let counters = &mut eternal.energy[ctx.controller.index()];
            *counters = counters.saturating_add(u32::from(*amount));
        }
        EternalOpV1::PumpEachLegalTargetV1 { pumps } => {
            let Some(def) = state
                .objects
                .try_get(ctx.source)
                .and_then(|source| CARD_DEFS.get(source.card_def as usize))
            else {
                return Ok(());
            };
            let spec = def.target_spec;
            for (index, &(power, toughness)) in pumps.iter().enumerate() {
                let Ok(slot) = u8::try_from(index) else {
                    return Ok(());
                };
                if !ctx.target_incarnation_matches(index, state)
                    || !crate::engine::effect_target_is_legal(
                        state,
                        ctx.source,
                        ctx.controller,
                        spec,
                        &ctx.targets,
                        index,
                    )
                {
                    continue;
                }
                crate::effect::execute(
                    &EffectOp::PumpTargetUntilEndOfTurnDynamic {
                        target: TargetRef::Target(slot),
                        power: DynamicValueDef::Fixed(power),
                        toughness: DynamicValueDef::Fixed(toughness),
                    },
                    ctx,
                    state,
                );
            }
        }
        EternalOpV1::DrawCastFromGraveyardV1 {
            normal,
            from_graveyard,
        } => {
            crate::effect::execute(
                &EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: owned_draws_v1::graveyard_cast_count(
                        state,
                        ctx.source,
                        *normal,
                        *from_graveyard,
                    ),
                },
                ctx,
                state,
            );
        }
        EternalOpV1::ShuffleGraveyardIntoLibrary => {
            let player = ctx.controller;
            let cards = state.players[player.index()].graveyard.clone();
            if !cards.is_empty() {
                event::try_propose_and_commit_batch(
                    state,
                    cards
                        .into_iter()
                        .map(|card| ProposedEvent::zone_change(card, Zone::Library))
                        .collect(),
                )?;
            }
            if state.shuffle_library(player).is_err() {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
            }
        }
        EternalOpV1::DestroyTargetCreatureManaValueAtMostRevoltV1 { normal, revolt } => {
            let Some(Target::Object(object)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            if !ctx.target_incarnation_matches(0, state)
                || state.objects.get(object).zone != Zone::Battlefield
            {
                return Ok(());
            }
            let maximum = if permanent_left_battlefield_this_turn(state, ctx.controller) {
                *revolt
            } else {
                *normal
            };
            if crate::engine::object_mana_value(state, object) <= maximum {
                crate::effect::execute(
                    &EffectOp::DestroyObject {
                        object: ObjectRef::Target(0),
                    },
                    ctx,
                    state,
                );
            }
        }
        EternalOpV1::DamageTargetDeliriumV1 { normal, delirium } => {
            let amount = if controller_has_delirium(ctx.controller, state) {
                *delirium
            } else {
                *normal
            };
            crate::effect::execute(
                &EffectOp::DealDamage {
                    target: TargetRef::Target(0),
                    amount,
                },
                ctx,
                state,
            );
        }
        EternalOpV1::DamageEachLegalTargetV1 { amount, spec } => {
            let events = (0..ctx.targets.len())
                .filter(|&index| {
                    ctx.target_incarnation_matches(index, state)
                        && crate::engine::effect_target_is_legal(
                            state,
                            ctx.source,
                            ctx.controller,
                            *spec,
                            &ctx.targets,
                            index,
                        )
                })
                .map(|index| ProposedEvent::damage(ctx.source, ctx.targets[index], *amount))
                .collect::<Vec<_>>();
            if !events.is_empty() {
                event::propose_and_commit_batch(state, events);
            }
        }
        EternalOpV1::LookAtTopOfTargetLibraryV1 => {
            if let Some(Target::Player(player)) = ctx.targets.first().copied() {
                // spellbench-reviewed-look: rules-granted look at another library.
                state.reveal_library_top(ctx.controller, player, 1);
            }
        }
        EternalOpV1::LookAtRandomCardInTargetHandV1 => {
            let Some(Target::Player(player)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            match state.random_hand_card_v1(player) {
                Ok(Some(card)) => {
                    // spellbench-reviewed-look: the card rules let a player look at the other hand.
                    if state
                        .reveal_hand_card(ctx.controller, player, card)
                        .is_err()
                    {
                        state.engine.halted = Some((
                            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                            ctx.source,
                        ));
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ));
                }
            }
        }
        EternalOpV1::DrawAtNextUpkeepV1 => {
            let Some(source) = ctx.ability_source_contract else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
                return Ok(());
            };
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .upkeep_draws
                .push(DelayedUpkeepDrawV1 {
                    controller: ctx.controller,
                    source,
                });
        }
        EternalOpV1::DelayedUpkeepDrawV1 => crate::effect::execute(
            &EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 1,
            },
            ctx,
            state,
        ),
        EternalOpV1::CreateOrcArmyIfNoneV1 => {
            let controls_army = state.players[ctx.controller.index()]
                .battlefield
                .iter()
                .any(|&object| crate::engine::has_effective_subtype(state, object, Subtype::Army));
            if controls_army {
                return Ok(());
            }
            let Some(token_def) = card_id_by_name(ORC_ARMY_TOKEN) else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
                return Ok(());
            };
            crate::effect::execute(
                &EffectOp::CreateToken {
                    token_def,
                    controller: PlayerRef::Controller,
                },
                ctx,
                state,
            );
        }
        EternalOpV1::ExileThenReturnTransformedV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
                return Ok(());
            };
            let Some(live) = state.objects.try_get(contract.source) else {
                return Ok(());
            };
            if live.zone != Zone::Battlefield
                || live.zone_change_count != contract.zone_change_count
                || live.v4.face_index != 0
                || CARD_DEFS
                    .get(usize::from(live.card_def))
                    .is_none_or(|def| def.transform_face.is_none())
            {
                return Ok(());
            }
            let owner = live.owner;
            let Some(exile_generation) = live.zone_change_count.checked_add(1) else {
                return Ok(());
            };
            event::try_propose_and_commit(
                state,
                ProposedEvent::zone_change(contract.source, Zone::Exile),
            )?;
            // Leaving the battlefield may clear a copied definition. Only this
            // exile incarnation, with a permanent back face, can return (712.11a).
            if state.engine.halted.is_none()
                && state
                    .objects
                    .try_get(contract.source)
                    .is_some_and(|exiled| {
                        exiled.zone == Zone::Exile
                            && exiled.zone_change_count == exile_generation
                            && exiled.owner == owner
                            && !exiled.v4.is_token
                            && event::battlefield_back_face_v1(exiled.card_def).is_some()
                    })
            {
                event::try_propose_and_commit(
                    state,
                    ProposedEvent::transformed_battlefield_return(contract.source, 1, owner),
                )?;
            }
        }
        EternalOpV1::ShrinkAttackersUntilYourNextTurnV1 => {
            let Some(source) = ctx.ability_source_contract else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
                return Ok(());
            };
            state
                .eternal_v1
                .get_or_insert_with(Default::default)
                .attack_shrinks
                .push(DelayedUpkeepDrawV1 {
                    controller: ctx.controller,
                    source,
                });
        }
        EternalOpV1::ShrinkAttackerV1 { attacker } => {
            let Some(live) = state.objects.try_get(attacker.object) else {
                return Ok(());
            };
            if live.zone == Zone::Battlefield
                && live.zone_change_count == attacker.zone_change_count
                && crate::engine::object_has_type(state, attacker.object, CardType::Creature)
            {
                crate::effect::install_temporary_boost(
                    state,
                    crate::effect::EffectObjectBinding {
                        object: attacker.object,
                        expected_zone: Zone::Battlefield,
                        expected_zone_change_count: attacker.zone_change_count,
                    },
                    -1,
                    0,
                    Keywords::NONE,
                );
            }
        }
        EternalOpV1::DrawHalfLibraryThenNoMaximumHandSizeV1 => {
            let count = owned_draws_v1::half_library_count(
                state.players[ctx.controller.index()].library.len(),
            );
            crate::effect::try_execute_v1(
                &EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count,
                },
                ctx,
                state,
            )?;
            owned_draws_v1::remove_maximum_hand_size(state, ctx.controller);
        }
        EternalOpV1::OwnedDrawCompletedV1 { .. } => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        EternalOpV1::ProtectionFromEverythingUntilYourNextTurnV1
        | EternalOpV1::LoseLifePerBurdenCounterV1
        | EternalOpV1::BurdenCounterThenDrawV1
        | EternalOpV1::MayImprintFromHandV1
        | EternalOpV1::ChangeTargetOfTargetSpellV1
        | EternalOpV1::SearchBasicLandIfAtMostLandsV1 { .. }
        | EternalOpV1::SacrificeSourceV1
        | EternalOpV1::VeilOfSummerV1
        | EternalOpV1::DoomsdayPileV1
        | EternalOpV1::ThassasOracleV1
        | EternalOpV1::WinIfLibraryEmptyV1
        | EternalOpV1::ShowAndTellV1
        | EternalOpV1::SneakAttackV1
        | EternalOpV1::AnnihilatorV1 { .. }
        | EternalOpV1::AtraxaRevealV1
        | EternalOpV1::RevealUntilCreatureAttackingV1
        | EternalOpV1::EnterRoomV1 { .. }
        | EternalOpV1::RoomAbilityV1 { .. }
        | EternalOpV1::RoomBoundV1 { .. }
        | EternalOpV1::AcererakEntersV1
        | EternalOpV1::AcererakAttacksV1 => e3::execute(op, ctx, state),
        EternalOpV1::RemoveMinusOneCounterFromSourceV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                return Ok(());
            };
            let Some(live) = state.objects.try_get(contract.source) else {
                return Ok(());
            };
            if live.zone == Zone::Battlefield
                && live.zone_change_count == contract.zone_change_count
                && live.counters.minus1_minus1 > 0
            {
                state
                    .objects
                    .get_mut(contract.source)
                    .counters
                    .minus1_minus1 -= 1;
            }
        }
    }
    step_bound_v1::crossed_v1(state)
}

/// The number of distinct card types among `cards` (delirium, Nethergoyf).
/// Cards outside the stack have only their front-face characteristics.
/// Kindred is a card type, so a Kindred Instant counts as two.
pub fn card_type_count(state: &GameState, cards: &[ObjectId]) -> usize {
    card_type_count_by_id(
        cards
            .iter()
            .filter_map(|&id| state.objects.try_get(id).map(|o| o.card_def)),
    )
}

pub(crate) fn card_type_count_by_id(cards: impl Iterator<Item = u16> + Clone) -> usize {
    CardType::ALL
        .iter()
        .filter(|&&kind| {
            cards.clone().any(|id| {
                CARD_DEFS.get(usize::from(id)).is_some_and(|def| {
                    def.has_type(kind)
                        || (kind == CardType::Creature
                            && crate::eternal_cube_c9c_v1::is_grist_card(def.name))
                })
            })
        })
        .count()
}

/// The cards in `player`'s graveyard.
fn graveyard_cards(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    state.players[player.index()]
        .graveyard
        .iter()
        .copied()
        .filter(|&card| {
            let object = state.objects.get(card);
            !object.v4.is_token && object.spell_copy_origin.is_none()
        })
        .collect()
}

/// Delirium: four or more card types among cards in `player`'s graveyard.
pub fn controller_has_delirium(player: PlayerId, state: &GameState) -> bool {
    card_type_count(state, &graveyard_cards(state, player)) >= 4
}

/// Where this turn begins in `event_history`, for what left the battlefield or
/// went to a graveyard this turn.
///
/// Everything since this turn's `UpkeepBegan` belongs to it. Before that come
/// this turn's untap step and, with nothing between them, the end and cleanup
/// steps of the turn before. What happened there is this turn's only if a
/// witness that this turn has begun stands before it: `begin_due_returns`
/// records one before the first Undiscovered Paradise that returns because the
/// active player tapped it. The first-life-gain ledger records the same event
/// later in the untap step, which proves nothing about what came earlier. In a
/// game saved without the witness the turn begins at its upkeep.
pub(crate) fn this_turn_begins_at(state: &GameState) -> usize {
    let (this_turn, now_active) = state.turn_id_v1();
    let mut begins_at = None;
    for (at, event) in state.engine.event_history.iter().enumerate().rev() {
        match event {
            CommittedEvent::UpkeepBegan { .. } if begins_at.is_some() => break,
            CommittedEvent::UpkeepBegan { .. } => begins_at = Some(at + 1),
            CommittedEvent::LifeGainTurnBeganV1 {
                turn,
                active_player,
            } if begins_at.is_some() && *turn == this_turn && *active_player == now_active => {
                begins_at = Some(at);
            }
            _ => {}
        }
    }
    begins_at.unwrap_or(0)
}

/// Revolt: whether a permanent left the battlefield under `player`'s
/// control this turn.
pub fn permanent_left_battlefield_this_turn(state: &GameState, player: PlayerId) -> bool {
    state
        .engine
        .event_history
        .range_v2(this_turn_begins_at(state)..)
        .iter()
        .any(|event| {
            matches!(
                event,
                CommittedEvent::ZoneChange {
                    from: Zone::Battlefield,
                    controller_before,
                    ..
                } if *controller_before == player
            )
        })
}

fn definition_name(state: &GameState, object: ObjectId) -> Option<&'static str> {
    let live = state.objects.try_get(object)?;
    CARD_DEFS.get(live.card_def as usize).map(|def| def.name)
}

/// Whether `source` is a front-face battlefield permanent named `name`
/// whose printed abilities apply.
fn printed_battlefield_source(state: &GameState, source: ObjectId, name: &str) -> bool {
    state.objects.try_get(source).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && live.v4.face_index == 0
            && CARD_DEFS
                .get(live.card_def as usize)
                .is_some_and(|def| def.name == name && def.is_executable())
            && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
    })
}

/// Dragon's Rage Channeler's delirium flying.
pub(crate) fn conditional_self_keywords(state: &GameState, id: ObjectId) -> Keywords {
    // Carnage Interpreter's menace and Keen-Eyed Curator's trample (Vintage
    // Cube wave C5a).
    let dash = crate::eternal_vintage_e7b_v1::statics::conditional_keywords(state, id)
        | crate::eternal_cube_c5a_v1::conditional_keywords(state, id);
    if printed_battlefield_source(state, id, DRAGONS_RAGE_CHANNELER)
        && controller_has_delirium(state.objects.get(id).controller, state)
    {
        Keywords::FLYING | dash
    } else {
        dash
    }
}

/// Dragon's Rage Channeler's delirium "attacks each combat if able". `None`
/// for every other card, which keeps its printed combat statics.
pub(crate) fn combat_static_rules(
    state: &GameState,
    source: ObjectId,
) -> Option<CombatStaticRulesDef> {
    let rules = dragons_rage_combat_rules(state, source);
    // Goblin Rabblemaster: "Other Goblin creatures you control attack each
    // combat if able." (wave E9a)
    let printed = rules.unwrap_or_else(|| {
        let def = &CARD_DEFS[state.objects.get(source).card_def as usize];
        if crate::continuous_characteristics_v1::printed_abilities_active(state, source) {
            def.combat_static_rules
        } else {
            CombatStaticRulesDef::NONE
        }
    });
    crate::eternal_legacy_e9a_v1::statics::combat_static_rules(state, source, printed).or(rules)
}

fn dragons_rage_combat_rules(state: &GameState, source: ObjectId) -> Option<CombatStaticRulesDef> {
    if definition_name(state, source)? != DRAGONS_RAGE_CHANNELER {
        return None;
    }
    let active = printed_battlefield_source(state, source, DRAGONS_RAGE_CHANNELER)
        && crate::engine::object_has_type(state, source, CardType::Creature)
        && controller_has_delirium(state.objects.get(source).controller, state);
    Some(if active {
        CombatStaticRulesDef {
            must_attack_each_combat: true,
            cant_be_blocked_by_subtype: None,
        }
    } else {
        CombatStaticRulesDef::NONE
    })
}

/// Brazen Borrower: "This creature can block only creatures with flying."
pub(crate) fn blocker_allowed(state: &GameState, attacker: ObjectId, blocker: ObjectId) -> bool {
    (!printed_battlefield_source(state, blocker, BRAZEN_BORROWER)
        || crate::engine::has_effective_keyword(state, attacker, Keywords::FLYING))
        && e3::blocker_allowed(state, attacker, blocker)
        && crate::eternal_vintage_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_e5a_v1::statics::blocker_allowed(state, attacker, blocker)
        && crate::eternal_pauper_e6b_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_legacy_e7a_v1::blocker_allowed(state, attacker, blocker)
        && !crate::eternal_vintage_e7b_v1::statics::protected_from_source(state, attacker, blocker)
        && crate::eternal_pauper_e8b_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_e9b_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_legacy_e9a_v1::statics::blocker_allowed(state, blocker)
        && crate::eternal_premodern_p2d_v1::statics::blocker_allowed(state, blocker)
        && crate::eternal_premodern_p2c_v1::statics::blocker_allowed(state, attacker, blocker)
        && crate::eternal_premodern_p1a_v1::statics::blocker_allowed(state, attacker, blocker)
        && crate::eternal_sideboard_s1c_v1::statics::blocker_allowed(state, blocker)
        && crate::eternal_sideboard_s1e_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_cube_c7a_v1::blocker_allowed(state, blocker)
        && crate::eternal_cube_c7b_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_cube_c8c_v1::blocker_allowed(state, attacker, blocker)
        && crate::eternal_cube_c9b_v1::blocker_allowed(state, attacker, blocker)
}

/// Nethergoyf: "Nethergoyf's power is equal to the number of card types
/// among cards in your graveyard and its toughness is equal to that number
/// plus 1." A characteristic-defining ability works in every zone.
pub(crate) fn characteristic_defining_power(state: &GameState, id: ObjectId) -> Option<i32> {
    // Unlicensed Hearse sets both stats (wave S1o).
    if let Some(value) = crate::eternal_sideboard_s1o_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    // Terravore sets both stats (wave P1a).
    if let Some(value) =
        crate::eternal_premodern_p1a_v1::statics::characteristic_defining_power(state, id)
    {
        return Some(value);
    }
    // Multani, Maro-Sorcerer sets both stats (wave P3c).
    if let Some(value) =
        crate::eternal_premodern_p3c_v1::statics::characteristic_defining_power(state, id)
    {
        return Some(value);
    }
    // Phyrexian Processor's Minion tokens set both stats (wave P3f).
    if let Some(value) = crate::eternal_premodern_p3f_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    if let Some(value) = crate::eternal_e9b_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    // Pyrogoyf (Vintage Cube wave C8c): power = card types in all graveyards.
    if let Some(value) = crate::eternal_cube_c8c_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    // Grist, the Hunger Tide (Vintage Cube wave C9c): 1/1 Insect creature outside the battlefield.
    if let Some(value) = crate::eternal_cube_c9c_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    // Seize the Storm's Elemental token sets both stats.
    if let Some(value) = crate::eternal_pauper_e8b_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    if definition_name(state, id)? != NETHERGOYF {
        // Skyclave Apparition's Illusion tokens (wave E8a).
        if let Some(size) =
            crate::eternal_legacy_e8a_v1::statics::characteristic_defining_power(state, id)
        {
            return Some(size);
        }
        return crate::eternal_vintage_v1::characteristic_defining_power(state, id);
    }
    let controller = state.objects.get(id).controller;
    i32::try_from(card_type_count(state, &graveyard_cards(state, controller))).ok()
}

pub(crate) fn characteristic_defining_toughness(state: &GameState, id: ObjectId) -> Option<i32> {
    if let Some(value) =
        crate::eternal_premodern_p1a_v1::statics::characteristic_defining_power(state, id)
    {
        return Some(value);
    }
    if let Some(value) =
        crate::eternal_premodern_p3c_v1::statics::characteristic_defining_power(state, id)
    {
        return Some(value);
    }
    if let Some(value) = crate::eternal_premodern_p3f_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    // Barrowgoyf's toughness is its power plus 1.
    if let Some(value) = crate::eternal_e9b_v1::characteristic_defining_toughness(state, id) {
        return Some(value);
    }
    // Pyrogoyf's toughness is its power plus 1 (Vintage Cube wave C8c).
    if let Some(value) = crate::eternal_cube_c8c_v1::characteristic_defining_toughness(state, id) {
        return Some(value);
    }
    // Grist, the Hunger Tide (Vintage Cube wave C9c): 1/1 outside the battlefield.
    if let Some(value) = crate::eternal_cube_c9c_v1::characteristic_defining_toughness(state, id) {
        return Some(value);
    }
    if let Some(value) = crate::eternal_pauper_e8b_v1::characteristic_defining_power(state, id) {
        return Some(value);
    }
    if definition_name(state, id)? != NETHERGOYF {
        // Karn's and the Tezzeret emblem's animations and the Illusion
        // tokens set both stats.
        return characteristic_defining_power(state, id);
    }
    characteristic_defining_power(state, id).map(|power| power + 1)
}

/// "Enters with" counters: Murktide Regent's +1/+1 counter for each
/// instant and sorcery card its Delve exiled, Moonshadow's six -1/-1
/// counters.
pub(crate) fn apply_entry_counters(
    state: &mut GameState,
    object: ObjectId,
    input: Option<&crate::doubling_season_v48::ReplacementInputV48>,
) {
    // Metamorphosis Fanatic's entry-time Metamorph copy and lifelink counter
    // (Vintage Cube wave C7a). Runs first so copied definitions inherit their
    // own entry counters and lore counters.
    crate::eternal_cube_c7a_v1::apply_entry_counters(state, object, input);
    crate::eternal_vintage_e7b_v1::statics::apply_entry_counters(state, object, input);
    crate::eternal_legacy_e8a_v1::statics::apply_entry_counters(state, object);
    crate::eternal_legacy_e9a_v1::statics::apply_entry_counters(state, object, input);
    crate::eternal_premodern_p2c_v1::statics::apply_entry_counters(state, object, input);
    crate::eternal_premodern_p1b_v1::statics::apply_entry_counters(state, object);
    crate::eternal_premodern_p2a_v1::statics::apply_entry_counters(state, object);
    crate::eternal_premodern_p2d_v1::apply_entry(state, object);
    crate::eternal_premodern_p1a_v1::statics::apply_entry_counters(state, object);
    crate::eternal_premodern_p2b_v1::statics::apply_entry_counters(state, object);
    // The shocklands' and Multiversal Passage's as-enters choices (Vintage
    // Cube wave C2a).
    crate::eternal_cube_c2a_v1::apply_entry(state, object);
    // Baloth Prime's six stun counters (Vintage Cube wave C5a).
    crate::eternal_cube_c5a_v1::apply_entry(state, object, input);
    // Woodfall Primus's Persist -1/-1 entry counter (Vintage Cube wave C7c).
    crate::eternal_cube_c7c_v1::apply_entry_counters(state, object, input);
    // Batroc the Leaper's multikicker +1/+1 entry counters (Vintage Cube wave C9a).
    crate::eternal_cube_c9a_v1::apply_entry_counters(state, object, input);
    // Serra Paragon's granted dies trigger on spells cast from graveyard
    // (Vintage Cube wave C9b).
    crate::eternal_cube_c9b_v1::apply_entry(state, object);
    let Some(name) = definition_name(state, object) else {
        return;
    };
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield || live.v4.face_index != 0 {
        return;
    }
    let (controller, zone_change_count) = (live.controller, live.zone_change_count);
    match name {
        MURKTIDE_REGENT => {
            let Some(eternal) = state.eternal_v1.as_mut() else {
                return;
            };
            let Some(position) =
                eternal
                    .delve_instants_and_sorceries
                    .iter()
                    .position(|(spell, _)| {
                        spell.object == object
                            && spell.zone_change_count.checked_add(1) == Some(zone_change_count)
                    })
            else {
                return;
            };
            let (_, count) = eternal.delve_instants_and_sorceries.remove(position);
            if count == 0 {
                return;
            }
            let count = i32::try_from(count).unwrap_or(i32::MAX);
            match crate::doubling_season_v48::entry_amount(state, input, controller, count)
                .and_then(|amount| {
                    state
                        .objects
                        .get(object)
                        .counters
                        .plus1_plus1
                        .checked_add(amount)
                        .ok_or_else(|| "entry counter overflow".to_string())
                }) {
                Ok(total) => state.objects.get_mut(object).counters.plus1_plus1 = total,
                Err(_) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        object,
                    ))
                }
            }
        }
        MOONSHADOW => {
            if input.map_or_else(
                || crate::eternal_sideboard_s1n_v1::controls_darksteel_angel(state, controller),
                |captured| captured.entry_prevents_minus1_minus1_v1,
            ) {
                return;
            }
            match crate::doubling_season_v48::entry_amount(state, input, controller, 6)
                .and_then(|count| i16::try_from(count).map_err(|error| error.to_string()))
            {
                Ok(count) => state.objects.get_mut(object).counters.minus1_minus1 = count,
                Err(_) => {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        object,
                    ))
                }
            }
        }
        _ => crate::eternal_legacy_e7a_v1::apply_entry_counters(state, object),
    }
}

/// Records how many instant and sorcery cards a Murktide Regent spell's
/// Delve exiled, for its "enters with" counters.
pub(crate) fn note_delve_exile(state: &mut GameState, spell: ObjectId, exiled: &[ObjectId]) {
    if definition_name(state, spell) != Some(MURKTIDE_REGENT) {
        return;
    }
    let count = exiled
        .iter()
        .filter(|&&card| {
            state.objects.try_get(card).is_some_and(|object| {
                let def = &CARD_DEFS[object.card_def as usize];
                def.has_type(CardType::Instant) || def.has_type(CardType::Sorcery)
            })
        })
        .count();
    let link = ObjectLinkV4 {
        object: spell,
        zone_change_count: state.objects.get(spell).zone_change_count,
    };
    let eternal = state.eternal_v1.get_or_insert_with(Default::default);
    eternal
        .delve_instants_and_sorceries
        .retain(|(recorded, _)| recorded.object != spell);
    eternal
        .delve_instants_and_sorceries
        .push((link, u32::try_from(count).unwrap_or(u32::MAX)));
}

pub(crate) fn is_first_draw_in_draw_step(state: &GameState, player: PlayerId) -> bool {
    state.step == crate::state::Step::Draw
        && state.active_player == player
        && !state
            .eternal_v1
            .as_ref()
            .and_then(|eternal| eternal.draw_step_draw)
            .is_some_and(|marker| {
                marker.player == player && (marker.turn, marker.player) == state.turn_id_v1()
            })
}

/// Records the ordinal of the first actual draw in the active player's draw
/// step. A replacement such as dredge does not consume this exemption. The
/// marker's player is the active player, so its turn key and player name the
/// turn it was made in.
pub(crate) fn note_draw_step_draw(state: &mut GameState, player: PlayerId) {
    if !is_first_draw_in_draw_step(state, player) {
        return;
    }
    let has_bowmasters = card_id_by_name(ORCISH_BOWMASTERS).is_some_and(|bowmasters| {
        state
            .objects
            .iter()
            .any(|(_, object)| object.card_def == bowmasters)
    });
    // Hullbreacher (wave S1c) ignores the same draw.
    if !has_bowmasters && !crate::eternal_sideboard_s1c_v1::statics::needs_draw_step_marker(state) {
        return;
    }
    let marker = DrawStepDrawV1 {
        turn: state.turn_key_v1(),
        player,
        ordinal: state.players[player.index()].draws_this_turn,
    };
    state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .draw_step_draw = Some(marker);
}

pub(crate) fn delayed_trigger(
    source: AbilitySourceContractV4,
    controller: PlayerId,
    effect: EffectOp,
) -> PendingTrigger {
    PendingTrigger {
        controller,
        source: source.source,
        effect,
        is_madness_offer: false,
        kicked: false,
        target_spec: TargetSpec::None,
        targets: Vec::new(),
        target_contracts: Vec::new(),
        placement_ordered: false,
        source_contract: Some(source),
        granted_by: None,
        optional_additional_cost_paid: None,
        paid_cost_refs: Vec::new(),
    }
}

/// What `events` tell about `object` from `index` on, up to its next departure
/// from the battlefield. Several permanents can be sacrificed before the first
/// of them moves, so the events of others can lie between.
pub(crate) fn until_departure(
    events: &[CommittedEvent],
    index: usize,
    object: ObjectId,
) -> impl Iterator<Item = &CommittedEvent> {
    events[index..].iter().take_while(move |event| {
        !matches!(event, CommittedEvent::ZoneChange {
            object: moved,
            from: Zone::Battlefield,
            ..
        } if *moved == object)
    })
}

/// Which of `events` are sacrifices of a permanent that was face down, by
/// index. It was a 2/2 creature without a name, abilities or other types
/// (708.2a), whatever the card is, and a sacrifice looks back at that
/// (603.10a).
///
/// Each sacrifice is matched with the same permanent's next departure. The note
/// that it left without its abilities names the exact stay on the battlefield,
/// and the manifested record says whether it was face down in that stay. That
/// record is enough here: only manifesting can turn a land or Heaped Harvest
/// face down.
fn face_down_sacrifices(state: &GameState, events: &[CommittedEvent]) -> Vec<usize> {
    let Some(eternal) = state.eternal_v1.as_ref() else {
        return Vec::new();
    };
    let manifested = &eternal.e7a.manifested;
    if manifested.is_empty() {
        return Vec::new();
    }
    let was_face_down = |index: usize, sacrificed: ObjectId| {
        until_departure(events, index, sacrificed).any(|event| {
            matches!(event, CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange {
                object,
                zone_change_count,
            } if *object == sacrificed
                && manifested.contains(&ObjectLinkV4 {
                    object: sacrificed,
                    zone_change_count: *zone_change_count,
                }))
        })
    };
    events
        .iter()
        .enumerate()
        .filter_map(|(index, event)| match event {
            CommittedEvent::Sacrificed { object, .. } if was_face_down(index, *object) => {
                Some(index)
            }
            _ => None,
        })
        .collect()
}

/// The delayed triggers this collection sets off (603.7): the Baubles'
/// draws at the beginning of an upkeep and Tamiyo's attack shrinks.
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    // Read first: wave E7a below drops the record of a permanent that left.
    let face_down = face_down_sacrifices(state, events);
    let mut triggers = legacy_delayed_triggers(state, events);
    let vintage = crate::eternal_vintage_v1::delayed_triggers(state, events);
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    #[cfg(test)]
    step_bound_v1::late_writes_v1::note_if_crossed(state, "Eternal Vintage observer tail");
    triggers.extend(vintage);
    triggers.extend(crate::eternal_lurrus_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_legacy_e5b_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_pauper_e6a_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_e5a_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_pauper_e6b_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_legacy_e7a_v1::delayed_triggers(
        state, events,
    ));
    let e7b = crate::eternal_vintage_e7b_v1::delayed_triggers(state, events);
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    triggers.extend(e7b);
    triggers.extend(crate::eternal_pauper_e8b_v1::delayed_triggers(
        state, events, &face_down,
    ));
    triggers.extend(crate::eternal_legacy_e8a_v1::delayed_triggers(
        state, events,
    ));
    let e9b = crate::eternal_e9b_v1::delayed_triggers(state, events);
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Arcane Denial dispatch tail");
    triggers.extend(e9b);
    triggers.extend(crate::eternal_sideboard_s1b_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_legacy_e9a_v1::delayed_triggers(
        state, events,
    ));
    // Queues into wave P1a's queue, which is drained below.
    crate::eternal_premodern_p2c_v1::delayed_triggers(state, events);
    let p1b = crate::eternal_premodern_p1b_v1::delayed_triggers(state, events);
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Standstill dispatch tail");
    triggers.extend(p1b);
    triggers.extend(crate::eternal_premodern_p2a_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_premodern_p2d_v1::delayed_triggers(
        state, events,
    ));
    // Queues into wave P1a's queue, which is drained below.
    triggers.extend(crate::eternal_premodern_p3a_v1::delayed_triggers(
        state, events,
    ));
    // Lurking Skirge's trigger, queued the same way (Premodern wave P3f).
    triggers.extend(crate::eternal_premodern_p3f_v1::delayed_triggers(
        state, events,
    ));
    // Follows suspend casts for their haste (Vintage wave S1e).
    triggers.extend(crate::eternal_sideboard_s1e_v1::delayed_triggers(
        state, events,
    ));
    // Overencumbered's triggers, queued the same way (Vintage wave S1f).
    triggers.extend(crate::eternal_sideboard_s1f_v1::delayed_triggers(
        state, events,
    ));
    // Drop of Honey's state trigger, queued the same way (Legacy wave S1g).
    triggers.extend(crate::eternal_sideboard_s1g_v1::delayed_triggers(
        state, events,
    ));
    let p1a = crate::eternal_premodern_p1a_v1::delayed_triggers(state, events);
    if step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Portent dispatch tail");
    triggers.extend(p1a);
    triggers.extend(crate::eternal_premodern_p2b_v1::delayed_triggers(
        state, events,
    ));
    triggers.extend(crate::eternal_sideboard_s1a_v1::delayed_triggers(
        state, events,
    ));
    // Fastbond's land-play damage (Vintage Cube wave C2c).
    triggers.extend(crate::eternal_cube_c2c_v1::delayed_triggers(state, events));
    // Staff of the Storyteller's and Currency Converter's triggers (Vintage
    // Cube wave C3c).
    triggers.extend(crate::eternal_cube_c3c_v1::delayed_triggers(state, events));
    // Skullclamp's draws, Umezawa's Jitte's and Kaldra Compleat's combat
    // damage triggers, Glimmer Lens, Astrologian's Planisphere, Sword of the
    // Meek and Smuggler's Copter's block trigger (Vintage Cube wave C4c).
    triggers.extend(crate::eternal_cube_c4c_v1::delayed_triggers(state, events));
    // Magecraft's copy half, Sage of the Skies, Screaming Nemesis and Okoye
    // (Vintage Cube wave C4b).
    triggers.extend(crate::eternal_cube_c4b_v1::delayed_triggers(state, events));
    // Ginger's upkeep triggers and Baloth Prime's land sacrifice triggers
    // (Vintage Cube wave C5a).
    triggers.extend(crate::eternal_cube_c5a_v1::delayed_triggers(
        state, events, &face_down,
    ));
    // Memory Jar's end step action and the influence ledger's upkeep (Vintage
    // Cube wave C5d).
    triggers.extend(crate::eternal_cube_c5d_v1::delayed_triggers(state, events));
    // Corpse Dance's end-step exile and Necromancy's cast bookkeeping
    // (Vintage Cube wave C5c).
    triggers.extend(crate::eternal_cube_c5c_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c6c_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c7a_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c7b_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c7c_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c8a_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c8c_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c9a_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c9b_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_cube_c9c_v1::delayed_triggers(state, events));
    triggers.extend(crate::eternal_pauper_pf2b_v1::delayed_triggers(
        state, events,
    ));
    #[cfg(feature = "popular-202612-fixtures")]
    triggers.extend(crate::popular_w10_v1::delayed_triggers(state, events));
    #[cfg(feature = "popular-202612-fixtures")]
    triggers.extend(crate::popular_w03_v1::delayed_triggers(state, events));
    #[cfg(feature = "popular-202612-fixtures")]
    triggers.extend(crate::popular_w08_v1::delayed_triggers(state, events));
    #[cfg(feature = "popular-202612-fixtures")]
    triggers.extend(crate::popular_w07_v1::delayed_triggers(state));
    triggers
}

fn legacy_delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    let upkeep = events
        .iter()
        .any(|event| matches!(event, CommittedEvent::UpkeepBegan { .. }));
    let active = state.active_player;
    let mut triggers = e3::delayed_triggers(state, events);
    let Some(eternal_state) = state.eternal_v1.as_mut() else {
        return triggers;
    };
    if upkeep {
        triggers.extend(
            std::mem::take(&mut eternal_state.upkeep_draws)
                .into_iter()
                .map(|draw| delayed_trigger(draw.source, draw.controller, delayed_upkeep_draw())),
        );
    }
    let attackers = std::mem::take(&mut eternal_state.shrinking_attackers);
    for shrink in eternal_state
        .attack_shrinks
        .iter()
        .filter(|shrink| shrink.controller != active)
    {
        for &attacker in &attackers {
            triggers.push(delayed_trigger(
                shrink.source,
                shrink.controller,
                eternal(EternalOpV1::ShrinkAttackerV1 { attacker }),
            ));
        }
    }
    triggers
}

/// Delayed triggers this module creates, owned by their source's card.
pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w07_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w04_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w08_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w03_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w10_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w01_v1::delayed_effect_matches(name, effect) {
        return true;
    }
    // Abilities other permanents grant any creature (The Tabernacle at
    // Pendrell Vale), or that a Curie keeps as a copy of any creature.
    if crate::eternal_legacy_e7a_v1::granted_trigger_effect(effect)
        || crate::eternal_pauper_e8b_v1::granted_trigger_effect(effect)
        || crate::eternal_legacy_e9a_v1::granted_trigger_effect(effect)
        || crate::eternal_cube_c7c_v1::granted_trigger_effect(effect)
        || crate::eternal_cube_c9b_v1::granted_trigger_effect(effect)
    {
        return true;
    }
    if crate::eternal_premodern_p2c_v1::delayed_effect_matches(name, effect)
        || e3::delayed_effect_matches(name, effect)
        || crate::eternal_e9b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_sideboard_s1a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_sideboard_s1b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_premodern_p3a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_premodern_p3d_v1::delayed_effect_matches(name, effect)
        || crate::eternal_premodern_p3f_v1::delayed_effect_matches(name, effect)
        || crate::eternal_premodern_p3h_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c1a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c1b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c1c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c2a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c2b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c2c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c3a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c3b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c3c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c4a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c4b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c4c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c5a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c5b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c5c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c5d_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c6a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c6b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c6c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf1a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf1b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf1c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c7a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c7b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c7c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c8a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c8b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c8c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c9a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c9b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_cube_c9c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf2a_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf2b_v1::delayed_effect_matches(name, effect)
        || crate::eternal_pauper_pf2c_v1::delayed_effect_matches(name, effect)
        || crate::eternal_sideboard_s1e_v1::delayed_effect_matches(name, effect)
        || crate::eternal_sideboard_s1f_v1::delayed_effect_matches(name, effect)
        || crate::eternal_sideboard_s1g_v1::delayed_effect_matches(name, effect)
    {
        return true;
    }
    match name {
        MISHRAS_BAUBLE | URZAS_BAUBLE => *effect == delayed_upkeep_draw(),
        TAMIYO => matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(
                EternalOpV1::ShrinkAttackerV1 { .. }
            ))
        ),
        _ => crate::eternal_vintage_v1::delayed_effect_matches(name, effect),
    }
}

/// Records the attackers just declared against a player with an active
/// Tamiyo +2, for the next trigger collection. Every attacker of the
/// defending player attacks them or a planeswalker they control.
pub(crate) fn note_attackers_declared(state: &mut GameState) {
    // Exalted's triggers (Vintage Cube wave C3b).
    crate::eternal_cube_c3b_v1::note_attackers_declared(state);
    let active = state.active_player;
    let attackers = state
        .engine
        .combat
        .attackers
        .iter()
        .map(|&object| ObjectLinkV4 {
            object,
            zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect::<Vec<_>>();
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return;
    };
    if eternal
        .attack_shrinks
        .iter()
        .any(|shrink| shrink.controller != active)
    {
        eternal.shrinking_attackers = attackers;
    }
}

/// The beginning of `player`'s turn ends their "until your next turn"
/// effects.
pub(crate) fn begin_turn(state: &mut GameState, player: PlayerId) {
    #[cfg(feature = "popular-202612-fixtures")]
    crate::popular_w10_v1::begin_turn(state, player);
    #[cfg(feature = "popular-202612-fixtures")]
    crate::popular_w01_v1::begin_turn(state, player);
    crate::eternal_vintage_v1::begin_turn(state, player);
    crate::eternal_lurrus_v1::begin_turn(state, player);
    crate::eternal_legacy_e5b_v1::begin_turn(state, player);
    crate::eternal_pauper_e6a_v1::begin_turn(state, player);
    crate::eternal_e5a_v1::begin_turn(state, player);
    crate::eternal_legacy_e7a_v1::begin_turn(state, player);
    crate::eternal_legacy_e8a_v1::begin_turn(state, player);
    crate::eternal_legacy_e9a_v1::begin_turn(state, player);
    crate::eternal_premodern_p2c_v1::begin_turn(state, player);
    crate::eternal_premodern_p2d_v1::begin_turn(state, player);
    crate::eternal_premodern_p1a_v1::begin_turn(state, player);
    crate::eternal_premodern_p2b_v1::begin_turn(state, player);
    crate::eternal_premodern_p3b_v1::begin_turn(state, player);
    crate::eternal_premodern_p3d_v1::begin_turn(state, player);
    crate::eternal_premodern_p3e_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1b_v1::begin_turn(state, player);
    crate::eternal_premodern_p3f_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1e_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1f_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1g_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1d_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1n_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1o_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1q_v1::begin_turn(state, player);
    crate::eternal_sideboard_s1a_v1::begin_turn(state, player);
    crate::eternal_cube_c6c_v1::begin_turn(state, player);
    crate::eternal_cube_c7a_v1::begin_turn(state, player);
    crate::eternal_cube_c7c_v1::begin_turn(state, player);
    crate::eternal_cube_c8a_v1::begin_turn(state, player);
    crate::eternal_cube_c8c_v1::begin_turn(state, player);
    crate::eternal_cube_c9a_v1::begin_turn(state, player);
    crate::eternal_cube_c9b_v1::begin_turn(state, player);
    crate::eternal_cube_c9c_v1::begin_turn(state, player);
    crate::eternal_pauper_pf2b_v1::begin_turn(state, player);
    crate::eternal_pauper_pf2c_v1::begin_turn(state, player);
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal
            .attack_shrinks
            .retain(|shrink| shrink.controller != player);
    }
    e3::begin_turn(state, player);
}

/// Whether `player` has an emblem with "You have no maximum hand size", or
/// controls a Proft's Eidetic Memory.
pub(crate) fn no_maximum_hand_size(state: &GameState, player: PlayerId) -> bool {
    state
        .eternal_v1
        .as_ref()
        .is_some_and(|eternal| eternal.no_maximum_hand_size[player.index()])
        || crate::eternal_cube_c5d_v1::removes_hand_limit(state, player)
}

/// `player`'s draws this turn up to and including `events[index]`.
fn draw_ordinal_at(
    events: &[CommittedEvent],
    index: usize,
    player: PlayerId,
    state: &GameState,
) -> u32 {
    let is_draw = |event: &CommittedEvent| matches!(event, CommittedEvent::Draw { player: drawer, object: Some(_) } if *drawer == player);
    let in_batch = events.iter().filter(|event| is_draw(event)).count() as u32;
    let through = events[..=index]
        .iter()
        .filter(|event| is_draw(event))
        .count() as u32;
    state.players[player.index()]
        .draws_this_turn
        .saturating_sub(in_batch)
        .saturating_add(through)
}

/// Whether `event` puts a permanent card into `player`'s graveyard.
fn permanent_card_to_graveyard(
    state: &GameState,
    event: &CommittedEvent,
    player: PlayerId,
) -> bool {
    let CommittedEvent::ZoneChange {
        object,
        to: Zone::Graveyard,
        ..
    } = event
    else {
        return false;
    };
    state.objects.try_get(*object).is_some_and(|card| {
        let def = &CARD_DEFS[card.card_def as usize];
        card.owner == player
            && !card.v4.is_token
            && !def.is_token
            && card.spell_copy_origin.is_none()
            && [
                CardType::Artifact,
                CardType::Creature,
                CardType::Enchantment,
                CardType::Land,
                CardType::Planeswalker,
            ]
            .into_iter()
            .any(|card_type| def.has_type(card_type))
    })
}

pub(crate) fn trigger_matches(
    condition: EternalTriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    if condition == EternalTriggerV1::PutIntoGraveyardFromAnywhereV1 {
        return e3::trigger_matches(condition, events, index, source, state);
    }
    // These conditions check their own source, which may show a back face.
    if let EternalTriggerV1::E6bV1(condition) = condition {
        return crate::eternal_pauper_e6b_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    // These conditions check their own source, which may be in a graveyard.
    if let EternalTriggerV1::E7bV1(condition) = condition {
        return crate::eternal_vintage_e7b_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    if let EternalTriggerV1::E8aV1(condition) = condition {
        return crate::eternal_legacy_e8a_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    if let EternalTriggerV1::E5bV1(condition) = condition {
        if crate::eternal_legacy_e5b_v1::functions_on_stack(condition) {
            return crate::eternal_legacy_e5b_v1::trigger_matches(
                condition, events, index, source, state,
            );
        }
    }
    // Wave C5b's conditions check their own source (it may be in a graveyard).
    if let EternalTriggerV1::C5bV1(condition) = condition {
        return crate::eternal_cube_c5b_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    // Wave C4b's condition functions while its source is a spell on the stack.
    if let EternalTriggerV1::C4bV1(condition) = condition {
        return crate::eternal_cube_c4b_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    // Wave C7c's conditions check their own source (Persist matches a card
    // that just moved to the graveyard).
    if let EternalTriggerV1::C7cV1(condition) = condition {
        return crate::eternal_cube_c7c_v1::trigger_matches(
            condition, events, index, source, state,
        );
    }
    let Some(name) = definition_name(state, source) else {
        return false;
    };
    if !printed_battlefield_source(state, source, name) {
        return false;
    }
    let controller = state.objects.get(source).controller;
    match condition {
        EternalTriggerV1::VintageV1(condition) => {
            crate::eternal_vintage_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::LurrusV1(condition) => {
            crate::eternal_lurrus_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::E5bV1(condition) => {
            crate::eternal_legacy_e5b_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::E6aV1(condition) => {
            crate::eternal_pauper_e6a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::E5aV1(condition) => {
            crate::eternal_e5a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::E6bV1(_)
        | EternalTriggerV1::E7bV1(_)
        | EternalTriggerV1::E8aV1(_)
        | EternalTriggerV1::C4bV1(_)
        | EternalTriggerV1::C5bV1(_)
        | EternalTriggerV1::C7cV1(_) => false,
        EternalTriggerV1::E7aV1(condition) => {
            crate::eternal_legacy_e7a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::E8bV1(condition) => {
            crate::eternal_pauper_e8b_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::C4aV1(condition) => {
            crate::eternal_cube_c4a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::C5dV1(condition) => {
            crate::eternal_cube_c5d_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::C6aV1(condition) => {
            crate::eternal_cube_c6a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::C8bV1(condition) => {
            crate::eternal_cube_c8b_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::C8cV1(condition) => {
            crate::eternal_cube_c8c_v1::trigger_matches(condition, events, index, source, state)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalTriggerV1::PopularW01V1(condition) => {
            crate::popular_w01_v1::trigger_matches(condition, events, index, source, state)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalTriggerV1::PopularW05V1(condition) => {
            crate::popular_w05_v1::trigger_matches(condition, events, index, source, state)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalTriggerV1::PopularW03V1(condition) => {
            crate::popular_w03_v1::trigger_matches(condition, events, index, source, state)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        EternalTriggerV1::PopularW08V1(condition) => {
            crate::popular_w08_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::Pf2aV1(condition) => {
            crate::eternal_pauper_pf2a_v1::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::InstantOrSorceryCardLeavesYourGraveyard => {
            let CommittedEvent::ZoneChange {
                object,
                from: Zone::Graveyard,
                ..
            } = events[index]
            else {
                return false;
            };
            state.objects.try_get(object).is_some_and(|card| {
                let def = &CARD_DEFS[card.card_def as usize];
                card.owner == controller
                    && !card.v4.is_token
                    && card.spell_copy_origin.is_none()
                    && (def.has_type(CardType::Instant) || def.has_type(CardType::Sorcery))
            })
        }
        EternalTriggerV1::PermanentCardsToYourGraveyardWhileMinusCounter => {
            state.objects.get(source).counters.minus1_minus1 > 0
                && permanent_card_to_graveyard(state, &events[index], controller)
                && !events[..index]
                    .iter()
                    .any(|event| permanent_card_to_graveyard(state, event, controller))
        }
        EternalTriggerV1::EntersAfterCastV1
        | EternalTriggerV1::PutIntoGraveyardFromAnywhereV1
        | EternalTriggerV1::EntersIfTombNotCompletedV1 => {
            e3::trigger_matches(condition, events, index, source, state)
        }
        EternalTriggerV1::OpponentDrawsExceptFirstInDrawStep => {
            let CommittedEvent::Draw {
                player,
                object: Some(_),
            } = events[index]
            else {
                return false;
            };
            if player == controller {
                return false;
            }
            let ordinal = draw_ordinal_at(events, index, player, state);
            !state
                .eternal_v1
                .as_ref()
                .and_then(|eternal| eternal.draw_step_draw)
                .is_some_and(|marker| {
                    // The marker's player drew it in their own draw step, so
                    // it exempts a draw only in that same turn, never in the
                    // other player's turn of the same round.
                    (marker.turn, marker.player) == state.turn_id_v1()
                        && marker.player == player
                        && marker.ordinal == ordinal
                })
        }
    }
}

/// Bilbo, Thief in the Night: "Spells you cast from anywhere other than your
/// hand cost {1} less to cast." The generic reduction `player` gets for
/// casting `source`, one per Bilbo they control.
pub(crate) fn outside_hand_cast_reduction(
    state: &GameState,
    source: ObjectId,
    player: PlayerId,
) -> u32 {
    let Some(object) = state.objects.try_get(source) else {
        return 0;
    };
    let origin = if object.zone == Zone::Stack {
        object.v4.spell_cast_origin.map(|origin| origin.origin_zone)
    } else {
        Some(object.zone)
    };
    if origin.is_none_or(|zone| zone == Zone::Hand) {
        return 0;
    }
    let bilbos = state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&permanent| {
            state.objects.get(permanent).controller == player
                && printed_battlefield_source(state, permanent, BILBO)
        })
        .count();
    u32::try_from(bilbos).unwrap_or(u32::MAX)
}

/// Bilbo's "If an instant or sorcery spell cast this way would be put into
/// your graveyard, exile it instead": a spell cast from its owner's graveyard
/// by a resolving instruction.
pub(crate) fn exiled_instead_of_graveyard(
    state: &GameState,
    item: &crate::state::StackItem,
) -> bool {
    // Rebound (Ephemerate) exiles a resolving spell cast from hand, and
    // Burning Wish exiles itself.
    if crate::eternal_pauper_e6a_v1::rebounds_on_departure(state, item)
        || crate::eternal_legacy_e7a_v1::exiles_on_departure(state, item)
        || crate::eternal_cube_c8a_v1::exiles_on_departure(state, item)
    {
        return true;
    }
    !item.is_copy
        && !crate::eternal_cube_c7a_v1::is_malcolm_free_cast(state, item.source)
        && item
            .v4
            .source_contract
            .and_then(|contract| contract.spell_cast_origin)
            .is_some_and(|origin| {
                origin.origin_zone == Zone::Graveyard
                    && matches!(
                        origin.route,
                        crate::state::SpellCastRouteV4::ResolvingEffectV1 { .. }
                    )
            })
        && (crate::engine::stack_spell_has_type(state, item, CardType::Instant)
            || crate::engine::stack_spell_has_type(state, item, CardType::Sorcery))
}
