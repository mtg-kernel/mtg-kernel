//! Static card database. `CARD_DEFS` (and `card_id_by_name`,
//! `KERNEL_CARDDB_HASH`) are generated at build time by `build.rs` from
//! `data/cards_v1.json` -- see that file for the codegen and its
//! validation (duplicate names / empty deck coverage / schema-version
//! mismatch all fail the build).
//!
//! Every card in the pinned nine-deck Pauper pool carries a complete engine
//! program. Burn includes its alternate costs, Madness, Plot, landfall,
//! modal Blasts, creature abilities, and graveyard interaction. Relic of
//! Progenitus uses effect-level graveyard selection for its targeted
//! single-card exile and implements both activated abilities.
//! Definitions without an explicit registry `engine_capability` remain
//! `NoEffect`. Supported ordinary permanents and intrinsic basic-land mana
//! are generated from metadata only after that capability gate, so registry
//! metadata alone can never make a card playable.
//!
//! Mono Red Rally's 18 cards (6 shared with Burn: Lightning Bolt, Mountain,
//! Red Elemental Blast, Relic of Progenitus, Searing Blaze, Voldaren
//! Epicure) are implemented: Burning-Tree
//! Emissary (ETB mana), Chain Lightning (mandatory damage plus the complete
//! recursive pay/copy/retarget loop -- see `effect::EffectOp::
//! OfferAffectedPlayerSpellCopy` and `engine::PendingSpellCopy`), Clockwork
//! Percussionist
//! (haste + dies-trigger impulse draw), End the
//! Festivities (mass damage to the opponent + their creatures), Experimental
//! Synthesizer (ETB/leaves impulse draw + sac-for-a-token ability), Galvanic
//! Blast (Metalcraft), Goblin Bushwhacker (Kicker-gated team pump/haste),
//! Goblin Tomb Raider (static self-boost), Great Furnace (a second Mountain),
//! Rally at the Hornburg (tokens + Human haste), and Reckless Impulse
//! (impulse draw). Cast into the Fire implements both modes, including its
//! up-to-two artifact exile selection.

use crate::effect::{
    CreatureFilter, CreatureSacrificeFilter, EffectCond, EffectOp, ImpulseDuration,
    LibraryCardFilter, ObjectRef, PlayerRef, PumpControllerScope, TargetRef,
};
use crate::mana::{Cost, ManaColor, ManaColorSetV1, Pip};
use crate::state::Zone;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardType {
    Land,
    Creature,
    Instant,
    Sorcery,
    Artifact,
    Enchantment,
    Planeswalker,
    /// Appended for the printed Kindred cards of the eternal registry
    /// (Tarfire, Kozilek's Command, Faerie Trickery), so every earlier
    /// discriminant and serialized name is unchanged. A kindred card always
    /// has another card type, and casting and resolving it follow that
    /// type's rules (308.1); its subtypes are creature types (308.3). The
    /// type itself only counts as a card type (delirium, Nethergoyf,
    /// Barrowgoyf, Atraxa, Occult Epiphany). It is not a permanent type
    /// (110.4b). The fixed type bits `rl::CardTypeFlagsV2` and
    /// `source_type_hexproof_v1::SourceTypesV1` have no Kindred bit and
    /// leave it out (the first has no Planeswalker bit either), and
    /// `rules_vector_v1` refuses it.
    Kindred,
}

impl CardType {
    /// Every card type, in discriminant order. Rules that count card types
    /// and the type lists of public forms read this list, so a type appended
    /// later is counted and listed too. Its first seven entries are the
    /// seven types those lists named before Kindred, in the same order, so
    /// they list every earlier card exactly as before.
    pub const ALL: [CardType; 8] = [
        CardType::Land,
        CardType::Creature,
        CardType::Instant,
        CardType::Sorcery,
        CardType::Artifact,
        CardType::Enchantment,
        CardType::Planeswalker,
        CardType::Kindred,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Supertype {
    Basic,
    Snow,
    /// Appended for exact nonlegendary target filtering. No current pool
    /// permanent is legendary, but the filter must remain correct as the
    /// registry grows.
    Legendary,
}

/// Fail-closed engine readiness for one registry definition. This is
/// generated from `cards_v1.json` and is deliberately independent of card
/// type: a fully supported land is executable even though it is played, not
/// cast; a token can be fully supported even though it can only be created
/// by another effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CardCapability {
    /// No executable program may be exposed by the engine.
    NoEffect,
    /// Some behavior is executable, but a full-deck preflight must reject
    /// the definition because a reachable branch is still unsupported.
    Partial,
    /// Every reachable in-scope branch is implemented.
    Full,
}

impl CardCapability {
    pub const fn is_executable(self) -> bool {
        !matches!(self, CardCapability::NoEffect)
    }

    pub const fn is_fully_supported(self) -> bool {
        matches!(self, CardCapability::Full)
    }
}

/// 105.1's subtype line, typed (per external review: "subtype queries
/// structured, typed access, not string contains"). A fully closed set --
/// one named variant per distinct subtype string across the whole
/// 136-definition pool -- rather than a named-variants-plus-string-fallback
/// design: `Subtype` is embedded in `effect::CreatureFilter` /
/// `effect::EffectOp`, which need to derive `Deserialize`, and a
/// `&'static str` payload (needed for a fallback variant to round-trip
/// arbitrary text) can't implement that (same reason `mana::Cost` doesn't
/// derive `Serialize`/`Deserialize` either -- see its own doc). A query
/// against a named variant (`Subtype::Human`) is a typed enum comparison
/// that can never silently match the wrong thing via a typo or a
/// differently-cased duplicate -- this pool's own JSON data has real
/// examples of the latter (`"Human"` and `"HUMAN"` on different cards,
/// likely an ingestion artifact upstream of this codegen, not a meaningful
/// distinction -- preserved as two distinct variants here rather than
/// silently merged, so this table stays a faithful mirror of the source
/// data). Rules queries nonetheless treat both spellings as one creature
/// type (205.3m) through `Subtype::case_twin`. `build.rs::subtype_variant`
/// panics on an unrecognized string,
/// same as `card_type_variant`/`supertype_variant`/`color_variant`, since
/// this is now a closed set the same way those are.
#[repr(u16)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Subtype {
    Ape,
    Aura,
    /// "BIRD" verbatim -- see the module doc's note on case-duplicated
    /// subtype strings.
    BirdAllCaps,
    Bird,
    Blood,
    Cat,
    Detective,
    Dragon,
    Drone,
    Druid,
    Eldrazi,
    Elf,
    Equipment,
    /// "FAERIE" verbatim -- see the module doc's note.
    FaerieAllCaps,
    Faerie,
    Food,
    Forest,
    Gate,
    Goblin,
    /// "HUMAN" verbatim -- see the module doc's note.
    HumanAllCaps,
    Hero,
    Human,
    Hydra,
    Island,
    Knight,
    /// "MONK" verbatim.
    Monk,
    /// "MOONFOLK" verbatim.
    Moonfolk,
    Monkey,
    Mountain,
    Myr,
    /// "NINJA" verbatim -- see the module doc's note.
    NinjaAllCaps,
    Ninja,
    Ouphe,
    Pirate,
    Plains,
    /// "ROGUE" verbatim -- see the module doc's note.
    RogueAllCaps,
    Ranger,
    Rat,
    Rogue,
    /// "SERPENT" verbatim.
    Serpent,
    Saga,
    Samurai,
    Shaman,
    Shapeshifter,
    Soldier,
    Spider,
    Spirit,
    Swamp,
    Toy,
    Treefolk,
    Vampire,
    /// "WIZARD" verbatim -- see the module doc's note.
    WizardAllCaps,
    Warrior,
    Wizard,
    Zombie,
    /// Appended for Bird Illusion Token. Existing stable ids are never
    /// renumbered when the closed pool gains another supported subtype.
    Illusion,
    /// Appended for Saruli Caretaker. Existing stable ids remain unchanged.
    Dryad,
    /// Appended for Tinder Wall and Wall of Roots.
    Plant,
    /// Appended for Overgrown Battlement, Tinder Wall, and Wall of Roots.
    Wall,
    /// Appended for Troll of Khazad-dum. Existing stable ids remain fixed.
    Troll,
    /// Appended for Healer of the Glade. Existing stable ids remain fixed.
    Elemental,
    /// Appended for Map Token. Existing stable ids remain fixed.
    Map,
    /// Appended for the reusable Treasure token created by Heap Gate.
    Treasure,
    /// Appended for Lotleth Giant. Existing stable ids remain fixed.
    Giant,
    /// Appended for the reusable Eldrazi Spawn token created by Writhing
    /// Chrysalis. Existing subtype ids remain unchanged.
    Spawn,
    /// Appended for Fume Spitter. Existing stable ids remain fixed.
    Phyrexian,
    /// Appended for Fume Spitter and Mesmeric Fiend.
    Horror,
    /// Appended for Mesmeric Fiend. Existing stable ids remain fixed.
    Nightmare,
    /// Appended for the reusable Clue token created by Investigate.
    /// Existing stable subtype ids remain unchanged.
    Clue,
    /// Appended for the 4/1 black Skeleton token created by Undercity's
    /// Catacombs room. Existing stable ids remain fixed.
    Skeleton,
    /// Appended for the 1/1 green Squirrel token created by Acorn Harvest.
    /// Existing stable ids remain fixed.
    Squirrel,
    /// Appended for Abandon Attachments' Strixhaven Lesson subtype (not a
    /// creature type; excluded from `CREATURE_TYPES`/`is_creature_type`
    /// same as Equipment/Aura/Gate/Saga/Map/Treasure/Clue/Food/Blood).
    /// Existing stable ids remain fixed.
    Lesson,
    /// Appended for Insectile Aberration, Delver of Secrets' transformed
    /// back face. Existing stable ids remain fixed.
    Insect,
    /// Appended for Gurmag Angler. Existing stable ids remain fixed.
    Fish,
    /// Appended for the three Urza lands' shared `"Urza's"` subtype (pauper
    /// meta wave 2). Not a creature type. Existing stable ids remain fixed;
    /// see this module's doc on append-only discriminants.
    Urzas,
    /// Appended for Urza's Tower. Not a creature type.
    Tower,
    /// Appended for Urza's Power Plant (registry spelling `"Power-Plant"`).
    /// Not a creature type.
    PowerPlant,
    /// Appended for Urza's Mine. Not a creature type.
    Mine,
    /// Appended for Conduit Pylons' printed Desert subtype (pauper meta wave
    /// 2 Task 3). Not a creature type.
    Desert,
    /// FDN types append without changing any existing observation id.
    Angel,
    Noble,
    Unicorn,
    Ajani,
    Beast,
    Cleric,
    Homunculus,
    /// Appended for Kiora and Scion of the Deep; existing ids remain fixed.
    Merfolk,
    Octopus,
    Hyena,
    Raccoon,
    Citizen,
    /// Appended for the FDN keyword-only creature batch; existing ids remain fixed.
    Turtle,
    Gremlin,
    Dinosaur,
    /// Appended for Sanguine Syphoner; existing ids remain fixed.
    Warlock,
    /// Appended for Firebrand Archer and Spitfire Lagac; existing ids remain
    /// fixed.
    Archer,
    Lizard,
    /// Appended for the FDN equipment and library-search batch.
    Golem,
    /// Appended for Eager Trufflesnout; existing ids remain fixed.
    Boar,
    /// Appended for Crackling Cyclops; existing ids remain fixed.
    Cyclops,
    /// Appended for Bigfin Bouncer; existing ids remain fixed.
    Shark,
    /// Appended for Burnished Hart; existing ids remain fixed.
    Elk,
    /// Appended for Rune-Scarred Demon; existing ids remain fixed.
    Demon,
    /// Appended for Axgard Cavalry; existing ids remain fixed.
    Dwarf,
    Berserker,
    /// Appended for the MageZero Standard family G creatures; existing ids
    /// remain fixed.
    Scout,
    Bat,
    Mercenary,
    Assassin,
    Wolf,
    Kraken,
    Djinn,
    /// Appended for MageZero Standard family D (new set keywords).
    Mouse,
    /// Artifact type of the Incubator token.
    Incubator,
    Werewolf,
    Rabbit,
    Avatar,
    Glimmer,
    Sheep,
    /// Appended for Lightshell Duo without changing existing subtype ids.
    Otter,
    /// MageZero Standard lands batch; existing ids remain fixed.
    AssemblyWorker,
    Mite,
    /// Mirrex's land subtype. Not a creature type.
    Sphere,
    /// Starting Town's land subtype. Not a creature type.
    Town,
    /// Appended for unregistered Apothecary Stomper after accepted Standard ids.
    Elephant,
    /// Appended for unregistered Scrawling Crawler, preserving accepted ids.
    Construct,
    /// Appended for unregistered Mischievous Pup, preserving existing ids.
    Dog,
    /// Appended for Ghalta; existing observation subtype ids remain fixed.
    Elder,
    /// Appended for the MageZero Standard permanents and planeswalkers.
    /// Existing stable ids remain fixed. Teferi is a planeswalker type.
    Teferi,
    God,
    Room,
    Case,
    Class,
    Liliana,
    Gnome,
    Chandra,
    Vehicle,
    Pilot,
    /// MageZero Standard creature completion; prior identities are unchanged.
    Siren,
    Praetor,
    Ox,
    Llama,
    /// Enchantment subtype of Role tokens. Not a creature type.
    Role,
    Kaito,
    /// Appended for the completed Standard catalog, preserving all prior ids.
    Wurm,
    Artificer,
    Orc,
    /// Current-main append reservations 147-148; historical old-base IDs are superseded.
    Juggernaut,
    Minotaur,
    /// Prepared Scavenging Ooze; choice-array admission remains separate.
    Ooze,
    /// Prepared Sower source; choice-array admission remains separate.
    Devil,
    /// Appended for the unregistered Fiendish Panda target grammar. Existing
    /// creature-choice projections stay frozen until printed registration.
    Bear,
    /// Appended for the Partial Flamewake Phoenix source candidate.
    Phoenix,
    /// Appended for the genuine Drake Hatcher dependency; stable ids persist.
    Drake,
    /// Appended for the eternal catalog (Utrom Monitor, the Robot token).
    /// Creature types only in `eternal-fixtures` builds.
    Utrom,
    Scientist,
    Robot,
    /// Appended for the eternal catalog's Legacy decks (the Orc Army token,
    /// Nethergoyf, Bilbo, Tamiyo). Tamiyo is a planeswalker type.
    Army,
    Lhurgoyf,
    Halfling,
    Tamiyo,
    /// Appended for the eternal catalog's wave-E3 cards (Street Wraith, Raph
    /// & Mikey, Jace). Jace is a planeswalker type.
    Wraith,
    Mutant,
    Jace,
    /// Appended for the eternal catalog's Vintage decks (Archon of Emeria,
    /// and the planeswalker types Karn and Tezzeret).
    Archon,
    Karn,
    Tezzeret,
    /// Appended for the eternal catalog's Vintage Lurrus decks (Psychic
    /// Frog, Hexing Squelcher).
    Frog,
    Sorcerer,
    /// Appended for the eternal catalog's Legacy aggro, Eldrazi and control
    /// lists (Voice of Victory, Quantum Riddler, the Sand Warrior and
    /// Eldrazi Scion tokens).
    Bard,
    Sphinx,
    Sand,
    Scion,
    /// Appended for the eternal catalog's Pauper Affinity, Tron and
    /// Ephemerate lists (Kor Skyfisher, the Crab token, Ethereal Haze's
    /// Arcane spell type).
    Crab,
    Kor,
    Arcane,
    /// Appended for the eternal catalog's wave E5a: planeswalker types (Oko,
    /// Thief of Crowns; Ugin, Eye of the Storms) and the nonbasic land
    /// types Planar Nexus has besides those already listed.
    Oko,
    Ugin,
    Cave,
    Cloud,
    Lair,
    Locus,
    Planet,
    /// Appended for the eternal catalog's Pauper Rakdos Madness and Bogles
    /// lists (Kitchen Imp, Cartouche of Solidarity's enchantment type).
    Imp,
    Cartouche,
    /// Appended for the eternal catalog's wave E7a (Abhorrent Oculus,
    /// Phyrexian Dreadnought).
    Eye,
    Dreadnought,
    /// Appended for the eternal catalog's wave E7b: planeswalker types (Dack
    /// Fayden, Minsc & Boo, Wrenn and Six), creature types (Grief and
    /// Subtlety's Incarnation, Stonecoil Serpent, the Boo token's Hamster)
    /// and Mindbreak Trap's spell type.
    Dack,
    Incarnation,
    Trap,
    Minsc,
    Snake,
    Wrenn,
    Hamster,
    /// Planeswalker type (Vivien Reid), appended after the eternal catalog's
    /// types; Sphinx (Curator of Destinies) is listed above.
    Vivien,
    /// Appended for the eternal catalog's wave E8b (Crimson Fleet
    /// Commodore).
    Ogre,
    /// Appended for the eternal catalog's wave E9b (Dauthi Voidwalker, Mai,
    /// Scornful Striker and Sowing Mycospawn).
    Dauthi,
    Ally,
    Fungus,
    /// Appended for the eternal catalog's wave E9a (Caves of Chaos
    /// Adventurer, Loki, God of Mischief, Nomads en-Kor, Painter's Servant
    /// and Samwise the Stouthearted).
    Barbarian,
    Villain,
    Nomad,
    Scarecrow,
    Peasant,
    /// Appended for the eternal catalog's Premodern wave P1b (Psychatog).
    Atog,
    /// Appended for the eternal catalog's Premodern wave P1a (Jackal Pup,
    /// Hypnotic Specter, Nantuko Shade and Mystic Enforcer).
    Jackal,
    Specter,
    Shade,
    Mystic,
    /// Appended for the eternal catalog's Premodern wave P2d (Soltari Monk
    /// and Soltari Priest). Stable ids from 240 leave 209 to 239 to wave P2a.
    Soltari = 240,
    /// Appended for the eternal catalog's Premodern wave P2b (Masticore). Wave
    /// P2b's creature type ids start at 260.
    Masticore = 260,
    /// Appended for the eternal catalog's Premodern wave P2c (Verdant
    /// Force's Saproling token). Ids from 280 are reserved for this wave.
    Saproling = 280,
    /// Appended for Premodern wave P2c (Battlefield Scrounger).
    Centaur = 281,
    /// Appended for the eternal catalog's wave S1b (Gaddock Teeg), with
    /// stable ids 320 to 339 reserved for that wave.
    Kithkin = 320,
    Advisor = 321,
    /// Appended for the eternal catalog's wave S1d.
    Rhino = 361,
    Flagbearer = 362,
    /// Appended for the eternal catalog's Premodern wave P3c (Spike
    /// Feeder), with stable ids from 380 reserved for that wave.
    Spike = 380,
    /// Appended for the eternal catalog's Premodern wave P3f (Phyrexian
    /// Processor's Minion tokens).
    Minion = 381,
    /// Appended for the eternal catalog's Vintage sideboard wave S1f (the
    /// Junk token Overencumbered creates), with stable ids from 400 reserved
    /// for that wave. An artifact type, not a creature type.
    Junk = 400,
    /// Appended for the eternal catalog's Legacy sideboard wave S1m
    /// (Extinguisher Battleship), with stable ids from 420 reserved for that
    /// wave. An artifact type, not a creature type.
    Spacecraft = 420,
    /// Appended for the eternal catalog's sideboard wave S1n (Doorkeeper
    /// Thrull), with stable ids from 440 reserved for that wave.
    Thrull = 440,
    /// Appended for Vintage Cube wave C1b (Pest Infestation's Pest tokens),
    /// with stable ids from 460 reserved for that wave.
    Pest = 460,
    /// Appended for Vintage Cube wave C3c (the Servo and Thopter tokens of
    /// Retrofitter Foundry and Thopter Foundry, and The Mightstone and
    /// Weakstone's Powerstone type), with stable ids from 580 reserved for
    /// that wave. Powerstone is an artifact type, not a creature type.
    Servo = 580,
    Thopter = 581,
    Powerstone = 582,
    /// Appended for Vintage Cube wave C4c (the Phyrexian Germ token of
    /// Nettlecyst and Kaldra Compleat and the Rebel token of Glimmer Lens),
    /// with stable ids 620 and 621. Both are creature types.
    Germ = 620,
    Rebel = 621,
    /// Appended for Vintage Cube wave C4a (Forensic Gadgeteer's Vedalken and
    /// Caustic Bronco's Horse and Mount), with stable ids 600 to 602. All
    /// three are creature types (Mount since the Outlaws of Thunder Junction
    /// set).
    Vedalken = 600,
    Horse = 601,
    Mount = 602,
    Doctor = 710,
    /// Vintage Cube wave C6c planeswalker type.
    Narset = 720,
    Garruk = 721,
    /// Appended for Pauper field wave Pf1c (Boarding Action's Klingon
    /// Warrior token), stable id 740 from the 740 to 749 range reserved for
    /// wave W1. A creature type.
    Klingon = 740,
    /// Appended for Vintage Cube wave C7 (Black Widow, Super Spy), stable id
    /// 750. A creature type.
    Spy = 750,
    /// Appended for Vintage Cube wave C8 (Zirda, the Dawnwaker; Jennifer
    /// Walters // The Sensational She-Hulk; Saheeli, Sublime Artificer),
    /// stable ids 760 to 762. Fox and Gamma are creature types; Saheeli is a
    /// planeswalker type.
    Fox = 760,
    Gamma = 761,
    Saheeli = 762,
    /// Appended for Vintage Cube wave C9 (Badgermole Cub; Elspeth, Storm Slayer;
    /// Grist, the Hunger Tide; Nissa, Who Shakes the World), stable ids 770 to
    /// 774. Badger and Mole are creature types; Elspeth, Grist, and Nissa are
    /// planeswalker types.
    Badger = 770,
    Mole = 771,
    Elspeth = 772,
    Grist = 773,
    Nissa = 774,
    /// Appended for Pauper field wave Pf2b (Pegasus Guardian and its Pegasus
    /// token), stable id 780. A creature type.
    Pegasus = 780,
    #[cfg(feature = "popular-202612-fixtures")]
    Beaver = 795,
    #[cfg(feature = "popular-202612-fixtures")]
    Nixilis = 793,
    #[cfg(feature = "popular-202612-fixtures")]
    Kree = 794,
    #[cfg(feature = "popular-202612-fixtures")]
    Dellian = 792,
    #[cfg(feature = "popular-202612-fixtures")]
    Ashiok = 791,
    #[cfg(feature = "popular-202612-fixtures")]
    Officer = 790,
}

impl Subtype {
    /// Every creature type represented by the checked-in pool, in stable-id
    /// order. Case-distinct registry spellings remain separate because their
    /// existing ids and subtype queries are intentionally preserved.
    /// Klingon (Pauper field wave Pf1c) is listed in eternal builds, so
    /// changelings have it (CR 702.73a); like the Doctor addition, this
    /// changes changelings' materialized subtype lists in eternal builds.
    pub const CREATURE_TYPES: &'static [Subtype] = &[
        Subtype::Ape,
        Subtype::BirdAllCaps,
        Subtype::Bird,
        Subtype::Cat,
        Subtype::Detective,
        Subtype::Dragon,
        Subtype::Drone,
        Subtype::Druid,
        Subtype::Eldrazi,
        Subtype::Elf,
        Subtype::FaerieAllCaps,
        Subtype::Faerie,
        Subtype::Goblin,
        Subtype::HumanAllCaps,
        Subtype::Hero,
        Subtype::Human,
        Subtype::Hydra,
        Subtype::Knight,
        Subtype::Monk,
        Subtype::Moonfolk,
        Subtype::Monkey,
        Subtype::Myr,
        Subtype::NinjaAllCaps,
        Subtype::Ninja,
        Subtype::Ouphe,
        Subtype::Pirate,
        Subtype::RogueAllCaps,
        Subtype::Ranger,
        Subtype::Rat,
        Subtype::Rogue,
        Subtype::Serpent,
        Subtype::Samurai,
        Subtype::Shaman,
        Subtype::Shapeshifter,
        Subtype::Soldier,
        Subtype::Spider,
        Subtype::Spirit,
        Subtype::Toy,
        Subtype::Treefolk,
        Subtype::Vampire,
        Subtype::WizardAllCaps,
        Subtype::Warrior,
        Subtype::Wizard,
        Subtype::Zombie,
        Subtype::Illusion,
        Subtype::Dryad,
        Subtype::Plant,
        Subtype::Wall,
        Subtype::Troll,
        Subtype::Elemental,
        Subtype::Giant,
        Subtype::Spawn,
        Subtype::Phyrexian,
        Subtype::Horror,
        Subtype::Nightmare,
        Subtype::Squirrel,
        Subtype::Insect,
        Subtype::Fish,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Angel,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Noble,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Unicorn,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Beast,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Cleric,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Homunculus,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Merfolk,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Octopus,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Hyena,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Raccoon,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Citizen,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Turtle,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Gremlin,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Dinosaur,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Warlock,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Archer,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Lizard,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Golem,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Boar,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Cyclops,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Shark,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Elk,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Demon,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Dwarf,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Berserker,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Otter,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Elephant,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Construct,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Dog,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Elder,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Ox,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Llama,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Scout,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Bat,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Mercenary,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Assassin,
        #[cfg(any(
            feature = "standard-magezero-fixtures",
            feature = "limited-fdn-fixtures"
        ))]
        Subtype::Wolf,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Kraken,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Djinn,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Mouse,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Werewolf,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Rabbit,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Avatar,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Glimmer,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Sheep,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::AssemblyWorker,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Mite,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::God,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Gnome,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Pilot,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Siren,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Praetor,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Skeleton,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Wurm,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Artificer,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Orc,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Ooze,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Scout,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Devil,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Avatar,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Drake,
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        Subtype::Phoenix,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Utrom,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Scientist,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Robot,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Army,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Lhurgoyf,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Halfling,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Wraith,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Mutant,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Archon,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Frog,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Sorcerer,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Bard,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Sphinx,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Sand,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Scion,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Crab,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Kor,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Imp,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Eye,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Dreadnought,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Incarnation,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Snake,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Hamster,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Ogre,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Dauthi,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Ally,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Fungus,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Barbarian,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Villain,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Nomad,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Scarecrow,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Peasant,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Atog,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Jackal,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Specter,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Shade,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Mystic,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Soltari,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Masticore,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Saproling,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Centaur,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Kithkin,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Advisor,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Rhino,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Flagbearer,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Spike,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Minion,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Thrull,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Pest,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Servo,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Thopter,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Germ,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Rebel,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Vedalken,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Horse,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Mount,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Doctor,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Klingon,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Spy,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Fox,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Gamma,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Badger,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Mole,
        #[cfg(feature = "eternal-fixtures")]
        Subtype::Pegasus,
        #[cfg(feature = "popular-202612-fixtures")]
        Subtype::Beaver,
        #[cfg(feature = "popular-202612-fixtures")]
        Subtype::Kree,
        #[cfg(feature = "popular-202612-fixtures")]
        Subtype::Officer,
    ];

    /// Outlaw creature types (Assassin, Mercenary, Pirate, Rogue, Warlock)
    /// present in the build. Changelings carry every listed type through
    /// their effective subtype set.
    pub const OUTLAW_TYPES: &'static [Subtype] = &[
        Subtype::Pirate,
        Subtype::Rogue,
        #[cfg(any(
            feature = "limited-fdn-fixtures",
            feature = "standard-magezero-fixtures"
        ))]
        Subtype::Warlock,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Assassin,
        #[cfg(feature = "standard-magezero-fixtures")]
        Subtype::Mercenary,
    ];

    /// Schema-v4 observation id. Existing discriminants are append-only:
    /// feature encoders may sort and embed these ids without depending on
    /// source spelling or locale-sensitive string ordering.
    pub const fn stable_id(self) -> u16 {
        self as u16
    }

    /// Checked decoding of append-only native subtype IDs. Unknown IDs stay
    /// unknown; no public choice or card permission is granted by decoding.
    pub(crate) const fn from_stable_id(id: u16) -> Option<Self> {
        Some(match id {
            0 => Subtype::Ape,
            1 => Subtype::Aura,
            2 => Subtype::BirdAllCaps,
            3 => Subtype::Bird,
            4 => Subtype::Blood,
            5 => Subtype::Cat,
            6 => Subtype::Detective,
            7 => Subtype::Dragon,
            8 => Subtype::Drone,
            9 => Subtype::Druid,
            10 => Subtype::Eldrazi,
            11 => Subtype::Elf,
            12 => Subtype::Equipment,
            13 => Subtype::FaerieAllCaps,
            14 => Subtype::Faerie,
            15 => Subtype::Food,
            16 => Subtype::Forest,
            17 => Subtype::Gate,
            18 => Subtype::Goblin,
            19 => Subtype::HumanAllCaps,
            20 => Subtype::Hero,
            21 => Subtype::Human,
            22 => Subtype::Hydra,
            23 => Subtype::Island,
            24 => Subtype::Knight,
            25 => Subtype::Monk,
            26 => Subtype::Moonfolk,
            27 => Subtype::Monkey,
            28 => Subtype::Mountain,
            29 => Subtype::Myr,
            30 => Subtype::NinjaAllCaps,
            31 => Subtype::Ninja,
            32 => Subtype::Ouphe,
            33 => Subtype::Pirate,
            34 => Subtype::Plains,
            35 => Subtype::RogueAllCaps,
            36 => Subtype::Ranger,
            37 => Subtype::Rat,
            38 => Subtype::Rogue,
            39 => Subtype::Serpent,
            40 => Subtype::Saga,
            41 => Subtype::Samurai,
            42 => Subtype::Shaman,
            43 => Subtype::Shapeshifter,
            44 => Subtype::Soldier,
            45 => Subtype::Spider,
            46 => Subtype::Spirit,
            47 => Subtype::Swamp,
            48 => Subtype::Toy,
            49 => Subtype::Treefolk,
            50 => Subtype::Vampire,
            51 => Subtype::WizardAllCaps,
            52 => Subtype::Warrior,
            53 => Subtype::Wizard,
            54 => Subtype::Zombie,
            55 => Subtype::Illusion,
            56 => Subtype::Dryad,
            57 => Subtype::Plant,
            58 => Subtype::Wall,
            59 => Subtype::Troll,
            60 => Subtype::Elemental,
            61 => Subtype::Map,
            62 => Subtype::Treasure,
            63 => Subtype::Giant,
            64 => Subtype::Spawn,
            65 => Subtype::Phyrexian,
            66 => Subtype::Horror,
            67 => Subtype::Nightmare,
            68 => Subtype::Clue,
            69 => Subtype::Skeleton,
            70 => Subtype::Squirrel,
            71 => Subtype::Lesson,
            72 => Subtype::Insect,
            73 => Subtype::Fish,
            74 => Subtype::Urzas,
            75 => Subtype::Tower,
            76 => Subtype::PowerPlant,
            77 => Subtype::Mine,
            78 => Subtype::Desert,
            79 => Subtype::Angel,
            80 => Subtype::Noble,
            81 => Subtype::Unicorn,
            82 => Subtype::Ajani,
            83 => Subtype::Beast,
            84 => Subtype::Cleric,
            85 => Subtype::Homunculus,
            86 => Subtype::Merfolk,
            87 => Subtype::Octopus,
            88 => Subtype::Hyena,
            89 => Subtype::Raccoon,
            90 => Subtype::Citizen,
            91 => Subtype::Turtle,
            92 => Subtype::Gremlin,
            93 => Subtype::Dinosaur,
            94 => Subtype::Warlock,
            95 => Subtype::Archer,
            96 => Subtype::Lizard,
            97 => Subtype::Golem,
            98 => Subtype::Boar,
            99 => Subtype::Cyclops,
            100 => Subtype::Shark,
            101 => Subtype::Elk,
            102 => Subtype::Demon,
            103 => Subtype::Dwarf,
            104 => Subtype::Berserker,
            105 => Subtype::Scout,
            106 => Subtype::Bat,
            107 => Subtype::Mercenary,
            108 => Subtype::Assassin,
            109 => Subtype::Wolf,
            110 => Subtype::Kraken,
            111 => Subtype::Djinn,
            112 => Subtype::Mouse,
            113 => Subtype::Incubator,
            114 => Subtype::Werewolf,
            115 => Subtype::Rabbit,
            116 => Subtype::Avatar,
            117 => Subtype::Glimmer,
            118 => Subtype::Sheep,
            119 => Subtype::Otter,
            120 => Subtype::AssemblyWorker,
            121 => Subtype::Mite,
            122 => Subtype::Sphere,
            123 => Subtype::Town,
            124 => Subtype::Elephant,
            125 => Subtype::Construct,
            126 => Subtype::Dog,
            127 => Subtype::Elder,
            128 => Subtype::Teferi,
            129 => Subtype::God,
            130 => Subtype::Room,
            131 => Subtype::Case,
            132 => Subtype::Class,
            133 => Subtype::Liliana,
            134 => Subtype::Gnome,
            135 => Subtype::Chandra,
            136 => Subtype::Vehicle,
            137 => Subtype::Pilot,
            138 => Subtype::Siren,
            139 => Subtype::Praetor,
            140 => Subtype::Ox,
            141 => Subtype::Llama,
            142 => Subtype::Role,
            143 => Subtype::Kaito,
            144 => Subtype::Wurm,
            145 => Subtype::Artificer,
            146 => Subtype::Orc,
            147 => Subtype::Juggernaut,
            148 => Subtype::Minotaur,
            149 => Subtype::Ooze,
            150 => Subtype::Devil,
            151 => Subtype::Bear,
            152 => Subtype::Phoenix,
            153 => Subtype::Drake,
            154 => Subtype::Utrom,
            155 => Subtype::Scientist,
            156 => Subtype::Robot,
            157 => Subtype::Army,
            158 => Subtype::Lhurgoyf,
            159 => Subtype::Halfling,
            160 => Subtype::Tamiyo,
            161 => Subtype::Wraith,
            162 => Subtype::Mutant,
            163 => Subtype::Jace,
            164 => Subtype::Archon,
            165 => Subtype::Karn,
            166 => Subtype::Tezzeret,
            167 => Subtype::Frog,
            168 => Subtype::Sorcerer,
            169 => Subtype::Bard,
            170 => Subtype::Sphinx,
            171 => Subtype::Sand,
            172 => Subtype::Scion,
            173 => Subtype::Crab,
            174 => Subtype::Kor,
            175 => Subtype::Arcane,
            176 => Subtype::Oko,
            177 => Subtype::Ugin,
            178 => Subtype::Cave,
            179 => Subtype::Cloud,
            180 => Subtype::Lair,
            181 => Subtype::Locus,
            182 => Subtype::Planet,
            183 => Subtype::Imp,
            184 => Subtype::Cartouche,
            185 => Subtype::Eye,
            186 => Subtype::Dreadnought,
            187 => Subtype::Dack,
            188 => Subtype::Incarnation,
            189 => Subtype::Trap,
            190 => Subtype::Minsc,
            191 => Subtype::Snake,
            192 => Subtype::Wrenn,
            193 => Subtype::Hamster,
            194 => Subtype::Vivien,
            195 => Subtype::Ogre,
            196 => Subtype::Dauthi,
            197 => Subtype::Ally,
            198 => Subtype::Fungus,
            199 => Subtype::Barbarian,
            200 => Subtype::Villain,
            201 => Subtype::Nomad,
            202 => Subtype::Scarecrow,
            203 => Subtype::Peasant,
            204 => Subtype::Atog,
            205 => Subtype::Jackal,
            206 => Subtype::Specter,
            207 => Subtype::Shade,
            208 => Subtype::Mystic,
            240 => Subtype::Soltari,
            260 => Subtype::Masticore,
            280 => Subtype::Saproling,
            281 => Subtype::Centaur,
            320 => Subtype::Kithkin,
            321 => Subtype::Advisor,
            361 => Subtype::Rhino,
            362 => Subtype::Flagbearer,
            380 => Subtype::Spike,
            381 => Subtype::Minion,
            400 => Subtype::Junk,
            420 => Subtype::Spacecraft,
            440 => Subtype::Thrull,
            460 => Subtype::Pest,
            580 => Subtype::Servo,
            581 => Subtype::Thopter,
            582 => Subtype::Powerstone,
            620 => Subtype::Germ,
            621 => Subtype::Rebel,
            600 => Subtype::Vedalken,
            601 => Subtype::Horse,
            602 => Subtype::Mount,
            710 => Subtype::Doctor,
            720 => Subtype::Narset,
            721 => Subtype::Garruk,
            740 => Subtype::Klingon,
            750 => Subtype::Spy,
            760 => Subtype::Fox,
            761 => Subtype::Gamma,
            762 => Subtype::Saheeli,
            770 => Subtype::Badger,
            771 => Subtype::Mole,
            772 => Subtype::Elspeth,
            773 => Subtype::Grist,
            774 => Subtype::Nissa,
            780 => Subtype::Pegasus,
            #[cfg(feature = "popular-202612-fixtures")]
            795 => Subtype::Beaver,
            #[cfg(feature = "popular-202612-fixtures")]
            793 => Subtype::Nixilis,
            #[cfg(feature = "popular-202612-fixtures")]
            794 => Subtype::Kree,
            #[cfg(feature = "popular-202612-fixtures")]
            792 => Subtype::Dellian,
            #[cfg(feature = "popular-202612-fixtures")]
            791 => Subtype::Ashiok,
            #[cfg(feature = "popular-202612-fixtures")]
            790 => Subtype::Officer,
            _ => return None,
        })
    }

    /// Complete subtype classification, independent of the frozen changeling
    /// materialization and choice-admission lists. Exhaustive over the native
    /// enum so a new variant requires a deliberate classification.
    pub(crate) const fn is_native_creature_type(self) -> bool {
        match self {
            Subtype::Ape => true,
            Subtype::Aura => false,
            Subtype::BirdAllCaps => true,
            Subtype::Bird => true,
            Subtype::Blood => false,
            Subtype::Cat => true,
            Subtype::Detective => true,
            Subtype::Dragon => true,
            Subtype::Drone => true,
            Subtype::Druid => true,
            Subtype::Eldrazi => true,
            Subtype::Elf => true,
            Subtype::Equipment => false,
            Subtype::FaerieAllCaps => true,
            Subtype::Faerie => true,
            Subtype::Food => false,
            Subtype::Forest => false,
            Subtype::Gate => false,
            Subtype::Goblin => true,
            Subtype::HumanAllCaps => true,
            Subtype::Hero => true,
            Subtype::Human => true,
            Subtype::Hydra => true,
            Subtype::Island => false,
            Subtype::Knight => true,
            Subtype::Monk => true,
            Subtype::Moonfolk => true,
            Subtype::Monkey => true,
            Subtype::Mountain => false,
            Subtype::Myr => true,
            Subtype::NinjaAllCaps => true,
            Subtype::Ninja => true,
            Subtype::Ouphe => true,
            Subtype::Pirate => true,
            Subtype::Plains => false,
            Subtype::RogueAllCaps => true,
            Subtype::Ranger => true,
            Subtype::Rat => true,
            Subtype::Rogue => true,
            Subtype::Serpent => true,
            Subtype::Saga => false,
            Subtype::Samurai => true,
            Subtype::Shaman => true,
            Subtype::Shapeshifter => true,
            Subtype::Soldier => true,
            Subtype::Spider => true,
            Subtype::Spirit => true,
            Subtype::Swamp => false,
            Subtype::Toy => true,
            Subtype::Treefolk => true,
            Subtype::Vampire => true,
            Subtype::WizardAllCaps => true,
            Subtype::Warrior => true,
            Subtype::Wizard => true,
            Subtype::Zombie => true,
            Subtype::Illusion => true,
            Subtype::Dryad => true,
            Subtype::Plant => true,
            Subtype::Wall => true,
            Subtype::Troll => true,
            Subtype::Elemental => true,
            Subtype::Map => false,
            Subtype::Treasure => false,
            Subtype::Giant => true,
            Subtype::Spawn => true,
            Subtype::Phyrexian => true,
            Subtype::Horror => true,
            Subtype::Nightmare => true,
            Subtype::Clue => false,
            Subtype::Skeleton => true,
            Subtype::Squirrel => true,
            Subtype::Lesson => false,
            Subtype::Insect => true,
            Subtype::Fish => true,
            Subtype::Urzas => false,
            Subtype::Tower => false,
            Subtype::PowerPlant => false,
            Subtype::Mine => false,
            Subtype::Desert => false,
            Subtype::Angel => true,
            Subtype::Noble => true,
            Subtype::Unicorn => true,
            Subtype::Ajani => false,
            Subtype::Beast => true,
            Subtype::Cleric => true,
            Subtype::Homunculus => true,
            Subtype::Merfolk => true,
            Subtype::Octopus => true,
            Subtype::Hyena => true,
            Subtype::Raccoon => true,
            Subtype::Citizen => true,
            Subtype::Turtle => true,
            Subtype::Gremlin => true,
            Subtype::Dinosaur => true,
            Subtype::Warlock => true,
            Subtype::Archer => true,
            Subtype::Lizard => true,
            Subtype::Golem => true,
            Subtype::Boar => true,
            Subtype::Cyclops => true,
            Subtype::Shark => true,
            Subtype::Elk => true,
            Subtype::Demon => true,
            Subtype::Dwarf => true,
            Subtype::Berserker => true,
            Subtype::Scout => true,
            Subtype::Bat => true,
            Subtype::Mercenary => true,
            Subtype::Assassin => true,
            Subtype::Wolf => true,
            Subtype::Kraken => true,
            Subtype::Djinn => true,
            Subtype::Mouse => true,
            Subtype::Incubator => false,
            Subtype::Werewolf => true,
            Subtype::Rabbit => true,
            Subtype::Avatar => true,
            Subtype::Glimmer => true,
            Subtype::Sheep => true,
            Subtype::Otter => true,
            Subtype::AssemblyWorker => true,
            Subtype::Mite => true,
            Subtype::Sphere => false,
            Subtype::Town => false,
            Subtype::Elephant => true,
            Subtype::Construct => true,
            Subtype::Dog => true,
            Subtype::Elder => true,
            Subtype::Teferi => false,
            Subtype::God => true,
            Subtype::Room => false,
            Subtype::Case => false,
            Subtype::Class => false,
            Subtype::Liliana => false,
            Subtype::Gnome => true,
            Subtype::Chandra => false,
            Subtype::Vehicle => false,
            Subtype::Pilot => true,
            Subtype::Siren => true,
            Subtype::Praetor => true,
            Subtype::Ox => true,
            Subtype::Llama => true,
            Subtype::Role => false,
            Subtype::Kaito => false,
            Subtype::Wurm => true,
            Subtype::Artificer => true,
            Subtype::Orc => true,
            Subtype::Juggernaut => true,
            Subtype::Minotaur => true,
            Subtype::Ooze => true,
            Subtype::Devil => true,
            Subtype::Bear => true,
            Subtype::Phoenix => true,
            Subtype::Drake => true,
            Subtype::Sphinx => true,
            Subtype::Vivien => false,
            Subtype::Utrom => true,
            Subtype::Scientist => true,
            Subtype::Robot => true,
            Subtype::Army => true,
            Subtype::Lhurgoyf => true,
            Subtype::Halfling => true,
            Subtype::Wraith => true,
            Subtype::Mutant => true,
            Subtype::Archon => true,
            Subtype::Frog => true,
            Subtype::Sorcerer => true,
            Subtype::Bard => true,
            Subtype::Sand => true,
            Subtype::Scion => true,
            Subtype::Crab => true,
            Subtype::Kor => true,
            Subtype::Tamiyo => false,
            Subtype::Jace => false,
            Subtype::Karn => false,
            Subtype::Tezzeret => false,
            Subtype::Arcane => false,
            Subtype::Oko => false,
            Subtype::Ugin => false,
            Subtype::Cave => false,
            Subtype::Cloud => false,
            Subtype::Lair => false,
            Subtype::Locus => false,
            Subtype::Planet => false,
            Subtype::Imp => true,
            Subtype::Cartouche => false,
            Subtype::Eye => true,
            Subtype::Dreadnought => true,
            Subtype::Dack => false,
            Subtype::Incarnation => true,
            Subtype::Trap => false,
            Subtype::Minsc => false,
            Subtype::Snake => true,
            Subtype::Wrenn => false,
            Subtype::Hamster => true,
            Subtype::Ogre => true,
            Subtype::Dauthi => true,
            Subtype::Ally => true,
            Subtype::Fungus => true,
            Subtype::Barbarian => true,
            Subtype::Villain => true,
            Subtype::Nomad => true,
            Subtype::Scarecrow => true,
            Subtype::Peasant => true,
            Subtype::Atog => true,
            Subtype::Jackal => true,
            Subtype::Specter => true,
            Subtype::Shade => true,
            Subtype::Mystic => true,
            Subtype::Soltari => true,
            Subtype::Masticore => true,
            Subtype::Saproling => true,
            Subtype::Centaur => true,
            Subtype::Kithkin => true,
            Subtype::Advisor => true,
            Subtype::Rhino => true,
            Subtype::Flagbearer => true,
            Subtype::Spike => true,
            Subtype::Minion => true,
            Subtype::Junk => false,
            Subtype::Spacecraft => false,
            Subtype::Thrull => true,
            Subtype::Pest => true,
            Subtype::Servo => true,
            Subtype::Thopter => true,
            Subtype::Powerstone => false,
            Subtype::Germ => true,
            Subtype::Rebel => true,
            Subtype::Vedalken => true,
            Subtype::Horse => true,
            Subtype::Mount => true,
            Subtype::Doctor => true,
            Subtype::Narset => false,
            Subtype::Garruk => false,
            Subtype::Klingon => true,
            Subtype::Spy => true,
            Subtype::Fox => true,
            Subtype::Gamma => true,
            Subtype::Saheeli => false,
            Subtype::Badger => true,
            Subtype::Mole => true,
            Subtype::Elspeth => false,
            Subtype::Grist => false,
            Subtype::Nissa => false,
            Subtype::Pegasus => true,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Beaver => true,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Nixilis => false,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Kree => true,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Dellian => false,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Ashiok => false,
            #[cfg(feature = "popular-202612-fixtures")]
            Subtype::Officer => true,
        }
    }

    /// The other registry spelling of the same subtype, if the pool carries
    /// it in two cases ("HUMAN" and "Human", ...). The variants stay
    /// distinct so stable ids and observations are unchanged, but 205.3m
    /// makes them one creature type: every rules comparison goes through
    /// `same_subtype_as`/`is_in_subtype_ids`, never a bare id comparison.
    pub const fn case_twin(self) -> Option<Subtype> {
        match self {
            Subtype::BirdAllCaps => Some(Subtype::Bird),
            Subtype::Bird => Some(Subtype::BirdAllCaps),
            Subtype::FaerieAllCaps => Some(Subtype::Faerie),
            Subtype::Faerie => Some(Subtype::FaerieAllCaps),
            Subtype::HumanAllCaps => Some(Subtype::Human),
            Subtype::Human => Some(Subtype::HumanAllCaps),
            Subtype::NinjaAllCaps => Some(Subtype::Ninja),
            Subtype::Ninja => Some(Subtype::NinjaAllCaps),
            Subtype::RogueAllCaps => Some(Subtype::Rogue),
            Subtype::Rogue => Some(Subtype::RogueAllCaps),
            Subtype::WizardAllCaps => Some(Subtype::Wizard),
            Subtype::Wizard => Some(Subtype::WizardAllCaps),
            _ => None,
        }
    }

    /// Whether `self` and `other` name the same subtype, ignoring the
    /// registry's case-duplicated spellings (205.3m).
    pub fn same_subtype_as(self, other: Subtype) -> bool {
        self == other || self.case_twin() == Some(other)
    }

    /// Whether a sorted, deduplicated effective-subtype id list (see
    /// `ObjectStateV4::effective_subtype_ids`) contains this subtype under
    /// either registry spelling.
    pub fn is_in_subtype_ids(self, sorted_ids: &[u16]) -> bool {
        sorted_ids.binary_search(&self.stable_id()).is_ok()
            || self
                .case_twin()
                .is_some_and(|twin| sorted_ids.binary_search(&twin.stable_id()).is_ok())
    }

    /// Whether this closed-pool subtype is a creature type. Changeling
    /// materializes every true entry into an object's effective subtype set;
    /// card, artifact, enchantment, and land subtypes remain excluded.
    pub const fn is_creature_type(self) -> bool {
        #[cfg(feature = "popular-202612-fixtures")]
        if matches!(self, Subtype::Beaver) {
            return true;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if matches!(self, Subtype::Kree) {
            return true;
        }
        #[cfg(feature = "popular-202612-fixtures")]
        if matches!(self, Subtype::Officer) {
            return true;
        }
        // Extend the Standard choice surface without changing the frozen
        // Pauper/FDN changeling projections or their subtype hashes.
        if cfg!(feature = "standard-magezero-fixtures")
            && matches!(
                self,
                Subtype::Skeleton
                    | Subtype::God
                    | Subtype::Gnome
                    | Subtype::Pilot
                    | Subtype::Wurm
                    | Subtype::Artificer
                    | Subtype::Orc
            )
        {
            return true;
        }
        // The eternal catalog's creature types, absent from every other build.
        if cfg!(feature = "eternal-fixtures")
            && matches!(
                self,
                Subtype::Utrom
                    | Subtype::Scientist
                    | Subtype::Robot
                    | Subtype::Army
                    | Subtype::Lhurgoyf
                    | Subtype::Halfling
                    | Subtype::Wraith
                    | Subtype::Mutant
                    | Subtype::Archon
                    | Subtype::Frog
                    | Subtype::Sorcerer
                    | Subtype::Bard
                    | Subtype::Sphinx
                    | Subtype::Sand
                    | Subtype::Scion
                    | Subtype::Crab
                    | Subtype::Kor
                    | Subtype::Imp
                    | Subtype::Eye
                    | Subtype::Dreadnought
                    | Subtype::Incarnation
                    | Subtype::Snake
                    | Subtype::Hamster
                    | Subtype::Ogre
                    | Subtype::Dauthi
                    | Subtype::Ally
                    | Subtype::Fungus
                    | Subtype::Barbarian
                    | Subtype::Villain
                    | Subtype::Nomad
                    | Subtype::Scarecrow
                    | Subtype::Peasant
                    | Subtype::Atog
                    | Subtype::Jackal
                    | Subtype::Specter
                    | Subtype::Shade
                    | Subtype::Mystic
                    | Subtype::Soltari
                    | Subtype::Masticore
                    | Subtype::Saproling
                    | Subtype::Centaur
                    | Subtype::Kithkin
                    | Subtype::Advisor
                    | Subtype::Rhino
                    | Subtype::Flagbearer
                    | Subtype::Spike
                    | Subtype::Minion
                    | Subtype::Thrull
                    | Subtype::Pest
                    | Subtype::Servo
                    | Subtype::Thopter
                    | Subtype::Germ
                    | Subtype::Rebel
                    | Subtype::Vedalken
                    | Subtype::Horse
                    | Subtype::Mount
                    | Subtype::Doctor
                    | Subtype::Klingon
                    | Subtype::Spy
                    | Subtype::Fox
                    | Subtype::Gamma
                    | Subtype::Badger
                    | Subtype::Mole
                    | Subtype::Pegasus
            )
        {
            return true;
        }
        matches!(
            self,
            Subtype::Ape
                | Subtype::BirdAllCaps
                | Subtype::Bird
                | Subtype::Cat
                | Subtype::Detective
                | Subtype::Dragon
                | Subtype::Drone
                | Subtype::Druid
                | Subtype::Eldrazi
                | Subtype::Elf
                | Subtype::FaerieAllCaps
                | Subtype::Faerie
                | Subtype::Goblin
                | Subtype::HumanAllCaps
                | Subtype::Hero
                | Subtype::Human
                | Subtype::Hydra
                | Subtype::Knight
                | Subtype::Monk
                | Subtype::Moonfolk
                | Subtype::Monkey
                | Subtype::Myr
                | Subtype::NinjaAllCaps
                | Subtype::Ninja
                | Subtype::Ouphe
                | Subtype::Pirate
                | Subtype::RogueAllCaps
                | Subtype::Ranger
                | Subtype::Rat
                | Subtype::Rogue
                | Subtype::Serpent
                | Subtype::Samurai
                | Subtype::Shaman
                | Subtype::Shapeshifter
                | Subtype::Soldier
                | Subtype::Spider
                | Subtype::Spirit
                | Subtype::Toy
                | Subtype::Treefolk
                | Subtype::Vampire
                | Subtype::WizardAllCaps
                | Subtype::Warrior
                | Subtype::Wizard
                | Subtype::Zombie
                | Subtype::Illusion
                | Subtype::Dryad
                | Subtype::Plant
                | Subtype::Wall
                | Subtype::Troll
                | Subtype::Elemental
                | Subtype::Giant
                | Subtype::Spawn
                | Subtype::Phyrexian
                | Subtype::Horror
                | Subtype::Nightmare
                | Subtype::Squirrel
                | Subtype::Insect
                | Subtype::Fish
                | Subtype::Beast
                | Subtype::Cleric
                | Subtype::Angel
                | Subtype::Noble
                | Subtype::Unicorn
                | Subtype::Homunculus
                | Subtype::Merfolk
                | Subtype::Octopus
                | Subtype::Otter
                | Subtype::Elephant
                | Subtype::Construct
                | Subtype::Dog
                | Subtype::Ox
                | Subtype::Llama
                | Subtype::Hyena
                | Subtype::Raccoon
                | Subtype::Citizen
                | Subtype::Turtle
                | Subtype::Gremlin
                | Subtype::Dinosaur
                | Subtype::Warlock
                | Subtype::Archer
                | Subtype::Lizard
                | Subtype::Golem
                | Subtype::Shark
                | Subtype::Elk
                | Subtype::Demon
                | Subtype::Dwarf
                | Subtype::Berserker
                | Subtype::Scout
                | Subtype::Bat
                | Subtype::Mercenary
                | Subtype::Assassin
                | Subtype::Wolf
                | Subtype::Kraken
                | Subtype::Djinn
                | Subtype::Mouse
                | Subtype::Werewolf
                | Subtype::Rabbit
                | Subtype::Avatar
                | Subtype::Glimmer
                | Subtype::Sheep
                | Subtype::AssemblyWorker
                | Subtype::Mite
                | Subtype::Siren
                | Subtype::Praetor
                | Subtype::Elder
                | Subtype::Juggernaut
                | Subtype::Minotaur
                | Subtype::Ooze
                | Subtype::Devil
                | Subtype::Bear
                | Subtype::Phoenix
                | Subtype::Drake
        )
    }
}

/// What a spell/ability needs targeted at cast/activation time.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetSpec {
    #[default]
    None,
    /// Exactly 1 target: any creature on either battlefield, or either
    /// player.
    AnyTarget,
    /// Exactly 2 targets, in order, the second dependent on the first
    /// (Searing Blaze): target any player, then target a creature *that
    /// player controls*. `engine::legal_targets_for`'s second-pick pool is
    /// computed from the first pick, not independently.
    PlayerThenTheirCreature,
    /// Exactly 1 target: any spell currently on the stack, regardless of
    /// card type or color (Counterspell; also Pyroblast's counter mode,
    /// whose color is checked at resolution rather than targeting -- see
    /// `EffectCond::TargetIsColor`).
    AnySpellOnStack,
    /// Exactly 1 target: an instant spell currently on the stack (Dispel).
    /// This filters by the targeted stack object's card definition, so both
    /// physical instant spells and instant spell copies qualify while
    /// activated/triggered abilities do not.
    InstantSpellOnStack,
    /// Exactly 1 target: a *blue* spell currently on the stack (Red
    /// Elemental Blast's counter mode -- color is filtered at targeting).
    BlueSpellOnStack,
    /// Exactly 1 target: any permanent on either battlefield (Pyroblast's
    /// destroy mode).
    AnyPermanent,
    /// Exactly 1 target: any *blue* permanent on either battlefield (Red
    /// Elemental Blast's destroy mode).
    BluePermanent,
    /// Exactly 1 target: either player. Unlike `AnyTarget`, this never
    /// offers creatures (Mental Note/Thought Scour style mill spells).
    /// Appended to preserve every existing variant's derived hash identity.
    AnyPlayer,
    /// Exactly 1 target: a *red* spell currently on the stack (Blue
    /// Elemental Blast's counter mode -- color is filtered at targeting).
    /// Appended so every pre-existing target-spec discriminant remains
    /// stable in snapshots and diagnostic hashes.
    RedSpellOnStack,
    /// Exactly 1 target: any *red* permanent on either battlefield (Blue
    /// Elemental Blast's destroy mode). Appended for the same identity
    /// reason as `RedSpellOnStack`.
    RedPermanent,
    /// Exactly 1 target: any nonland permanent on either battlefield
    /// (Deem Inferior). Appended so every pre-existing target-spec
    /// discriminant and serialized snapshot identity remains stable.
    NonlandPermanent,
    /// Exactly 1 target: any creature on either battlefield. Appended so
    /// every pre-existing target-spec discriminant and serialized snapshot
    /// identity remains stable.
    Creature,
    /// Exactly 1 target: a creature without the Legendary supertype.
    /// Appended for Cast Down without changing any earlier target identity.
    NonlegendaryCreature,
    /// Exactly 1 target: an artifact or enchantment spell on the stack
    /// (Annul). Appended so every pre-existing target-spec discriminant and
    /// serialized snapshot identity remains stable.
    ArtifactOrEnchantmentSpellOnStack,
    /// Exactly 1 target: a sorcery spell on the stack (Envelop). Appended
    /// for the same identity-preservation reason.
    SorcerySpellOnStack,
    /// Exactly 1 target: a noncreature spell on the stack (Spell Pierce).
    /// Type filtering happens at targeting time and is rechecked at
    /// resolution through the shared stack-target contract.
    NoncreatureSpellOnStack,
    /// Exactly 1 target: an artifact spell on the stack (Steel Sabotage's
    /// first mode).
    ArtifactSpellOnStack,
    /// Exactly 1 target: an artifact permanent on either battlefield (Steel
    /// Sabotage's second mode).
    ArtifactPermanent,
    /// Exactly 1 target: a creature or land card in either graveyard.
    /// Appended for Pulse of Murasa without changing any earlier target
    /// identity.
    CreatureOrLandCardInGraveyard,
    /// Exactly one creature controlled by the activating player. Map
    /// Token's Explore ability is the first consumer.
    ControlledCreature,
    /// Zero, one, or two creature cards in the activating player's own
    /// graveyard. Blood Fountain may legally announce none.
    UpToTwoCreatureCardsInOwnGraveyard,
    /// Zero, one, or two distinct battlefield creatures. Cast into the
    /// Fire's damage mode is the first consumer.
    UpToTwoCreatures,
    /// Exactly two distinct artifact permanents. Dust to Dust requires both
    /// targets to be announced even though either may later become illegal.
    ExactlyTwoArtifactPermanents,
    /// Exactly one enchantment permanent. Thraben Charm's second mode is the
    /// first consumer.
    EnchantmentPermanent,
    /// Zero, one, or two distinct players. The kernel is strictly two-player,
    /// so this is the complete bounded form of "any number of target players."
    UpToTwoPlayers,
    /// Exactly one creature card in the targeting player's own graveyard.
    /// Appended for Dread Return without changing any earlier target identity.
    CreatureCardInOwnGraveyard,
    /// Exactly the targeting player's opponent. Appended for targeted ETB
    /// abilities such as Lotleth Giant in this strictly two-player kernel.
    TargetOpponent,
    /// Exactly one creature controlled by an opponent of the announcing
    /// player. Humbling Elder is the first consumer.
    OpponentControlledCreature,
    /// Exactly one spell whose printed mana value is no greater than the
    /// number of permanents the announcing player controls with either of
    /// the named effective subtypes. The two-subtype form preserves the
    /// registry's case-distinct Faerie spellings without making the rules
    /// query card-name-specific.
    SpellManaValueAtMostControlledSubtypes {
        first: Subtype,
        second: Option<Subtype>,
    },
    /// Zero, one, or two distinct cards in either player's graveyard.
    /// Faerie Macabre may legally announce no target, and its two targets
    /// may come from different graveyards.
    UpToTwoCardsInGraveyards,
    /// Exactly one battlefield creature other than the targeting spell or
    /// ability's own source incarnation. Older snapshots also used this
    /// tag for Journey to Nowhere's "target creature" trigger.
    CreatureOtherThanSource,
    /// Zero or one tapped creature on either battlefield. Cryogen Relic may
    /// activate without a target, but any selected target must be tapped.
    UpToOneTappedCreature,
    /// Exactly one noncreature artifact permanent. Gorilla Shaman derives X
    /// from this target's printed mana value.
    NoncreatureArtifactPermanent,
    /// Exactly one land permanent on either battlefield. Appended for
    /// Cleansing Wildfire without changing any earlier target identity.
    Land,
    /// Exactly one artifact or enchantment controlled by an opponent of the
    /// announcing player. Appended for Masked Vandal and Troublemaker Ouphe
    /// without changing any existing target identity.
    OpponentArtifactOrEnchantmentPermanent,
    /// Exactly one creature on either battlefield whose printed colors do
    /// not include black. Appended for Snuff Out without changing any
    /// earlier target identity.
    NonblackCreature,
    /// Either player's artifact or enchantment. Cathar Commando may target
    /// its controller's own permanent. Existing target identities stay fixed.
    ArtifactOrEnchantmentPermanent,
    ControlledCreatureThenOpponentCreature,
    ControlledCreatureThenOpponentCreatureOrPlaneswalker,
    AttackingOrBlockingCreature,
    NonlandPermanentCardInOwnGraveyardManaValueAtMost(u16),
    /// One creature or planeswalker on either battlefield (Hero's Downfall).
    CreatureOrPlaneswalker,
    /// One artifact, enchantment, or creature with flying (Broken Wings).
    ArtifactEnchantmentOrFlyingCreature,
    /// One artifact, enchantment, or creature with power 4 or greater
    /// (Make Your Move).
    ArtifactEnchantmentOrCreaturePowerAtLeastFour,
    /// One nonland permanent an opponent controls (Meteor Golem).
    OpponentNonlandPermanent,
    /// A creature spell on the stack (Essence Scatter).
    CreatureSpellOnStack,
    /// Exactly one creature that is not an outlaw (Assassin, Mercenary,
    /// Pirate, Rogue or Warlock, counting changelings as every type).
    /// Shoot the Sheriff is the first consumer. Ids 42-46 are claimed by
    /// in-flight FDN batches, so MageZero Standard specs start at 47.
    NonOutlawCreature,
    /// Exactly one creature whose current toughness is 4 or greater (Destroy
    /// Evil's first mode).
    CreatureToughnessAtLeastFour,
    /// Exactly one creature, enchantment, or planeswalker (Get Lost).
    CreatureEnchantmentOrPlaneswalker,
    /// A creature card in the controller's own graveyard with at most this
    /// printed mana value (Extraction Specialist).
    CreatureCardInOwnGraveyardManaValueAtMost(u16),
    /// Exactly 1 target: a spell on the stack controlled by someone other
    /// than the targeting player (Hullbreaker Horror).
    SpellYouDontControl,
    // MageZero Standard family D (stable ids 52-54).
    /// Exactly one creature the announcing player controls other than the
    /// targeting source, or other than the creature a trigger names
    /// ("target creature you control other than that creature").
    AnotherControlledCreature,
    /// Exactly one creature with this subtype the announcing player
    /// controls ("target Mouse you control").
    ControlledCreatureWithSubtype(Subtype),
    /// Zero or one nontoken card in either graveyard.
    UpToOneCardInGraveyards,
    // MageZero Standard lands batch (stable ids 55-56).
    /// Exactly one attacking creature with the named effective subtype
    /// (Mishra's Foundry's "target attacking Assembly-Worker").
    AttackingCreatureWithSubtype(Subtype),
    /// Exactly one permanent the announcing player controls with any of the
    /// named effective subtypes (Rockface Village's "target Lizard, Mouse,
    /// Otter, or Raccoon you control").
    ControlledPermanentWithAnySubtype([Subtype; 4]),
    /// One permanent card from the controller's graveyard, including a land.
    PermanentCardInOwnGraveyard,
    /// Zero or one controlled battlefield permanent other than the exact
    /// source incarnation captured by this ability.
    UpToOneOtherControlledPermanent,
    /// Zero to two controlled creatures other than the captured source incarnation.
    UpToTwoOtherControlledCreatures,
    /// A single-object target filter owned by the Standard catalog's card
    /// module. Stable id 60 follows the ids 42-59 that the FDN and other
    /// Standard batches claim.
    StandardV1(crate::standard_cards_v1::StandardTargetV1),
    /// Any number of controlled creatures, with placement-time allocations.
    CounterDistribution,
    CreaturePowerPlusToughnessAtMostFive,
    NonartifactCreature,
    ArtifactCreatureEnchantmentOrPlaneswalker,
    AnotherAttackingCreature,
    UpToOneOtherCreature,
    ControlledNoncreatureArtifactPermanent,
    CardInOwnGraveyardWithAnySubtype([Subtype; 4]),
    OpponentArtifactEnchantmentOrNonbasicLand,
    LegendaryCreature,
    CreatureWithStunCounter,
    StackObject,
    StackAbility,
    AnotherCreatureOrPlaneswalker,
    UpToOneStackAbility,
    AnotherArtifactOrCreature,
    UpToTwoOtherCreaturesDifferentControllers,
    ArtifactOrEnchantmentThenPlayer,
    /// One currently attacking effective creature. Condemn is the first consumer.
    AttackingCreature,
    /// Exactly two distinct effective creatures with different current controllers.
    TwoCreaturesWithDifferentControllers,
    /// Unkicked exactly one controlled creature; kicked any finite number.
    /// Appended after composed Condemn60 and Run Away Together61.
    KickerControlledCreatures,
    /// Exactly one nontoken card in either player's graveyard.
    CardInGraveyards,
    /// Zero to two distinct nontoken cards from one physical graveyard.
    /// Stable id 66 is reserved for this unregistered FDN successor.
    UpToTwoCardsInSingleGraveyard,
    /// Fiery Annihilation: mandatory creature, optional attached Equipment.
    CreatureThenUpToOneAttachedEquipment,
    /// Exactly one other nontoken, non-Bear creature card in the controller's
    /// graveyard. The signed bound is captured source power, not a fixed
    /// printed mana value. A negative bound offers no targets.
    AnotherNonBearCreatureCardInOwnGraveyardManaValueAtMost(i32),
    /// Exactly one spell with this mana value (Mental Misstep's "target
    /// spell with mana value 1"). Appended for the eternal catalog.
    SpellWithManaValueV1(u16),
    /// Exactly one other nonland permanent controlled by the trigger controller.
    AnotherControlledNonlandPermanent,
    /// One creature card in the trigger controller's graveyard whose printed
    /// mana value is at most the original source incarnation's current power,
    /// or its last-known power after that incarnation leaves.
    CreatureCardInOwnGraveyardManaValueAtMostSourcePower,
}

impl TargetSpec {
    /// Stable append-only identity used by tests and semantic tooling. This
    /// remains explicit now that the grammar includes a parameterized target
    /// filter and Rust no longer permits a direct enum-to-integer cast.
    pub const fn stable_id(self) -> u8 {
        match self {
            TargetSpec::None => 0,
            TargetSpec::AnyTarget => 1,
            TargetSpec::PlayerThenTheirCreature => 2,
            TargetSpec::AnySpellOnStack => 3,
            TargetSpec::InstantSpellOnStack => 4,
            TargetSpec::BlueSpellOnStack => 5,
            TargetSpec::AnyPermanent => 6,
            TargetSpec::BluePermanent => 7,
            TargetSpec::AnyPlayer => 8,
            TargetSpec::RedSpellOnStack => 9,
            TargetSpec::RedPermanent => 10,
            TargetSpec::NonlandPermanent => 11,
            TargetSpec::Creature => 12,
            TargetSpec::NonlegendaryCreature => 13,
            TargetSpec::ArtifactOrEnchantmentSpellOnStack => 14,
            TargetSpec::SorcerySpellOnStack => 15,
            TargetSpec::NoncreatureSpellOnStack => 16,
            TargetSpec::ArtifactSpellOnStack => 17,
            TargetSpec::ArtifactPermanent => 18,
            TargetSpec::CreatureOrLandCardInGraveyard => 19,
            TargetSpec::ControlledCreature => 20,
            TargetSpec::UpToTwoCreatureCardsInOwnGraveyard => 21,
            TargetSpec::UpToTwoCreatures => 22,
            TargetSpec::ExactlyTwoArtifactPermanents => 23,
            TargetSpec::EnchantmentPermanent => 24,
            TargetSpec::UpToTwoPlayers => 25,
            TargetSpec::CreatureCardInOwnGraveyard => 26,
            TargetSpec::TargetOpponent => 27,
            TargetSpec::OpponentControlledCreature => 28,
            TargetSpec::SpellManaValueAtMostControlledSubtypes { .. } => 29,
            TargetSpec::UpToTwoCardsInGraveyards => 30,
            TargetSpec::CreatureOtherThanSource => 31,
            TargetSpec::UpToOneTappedCreature => 32,
            TargetSpec::NoncreatureArtifactPermanent => 33,
            TargetSpec::Land => 34,
            TargetSpec::OpponentArtifactOrEnchantmentPermanent => 35,
            TargetSpec::NonblackCreature => 36,
            TargetSpec::ArtifactOrEnchantmentPermanent => 37,
            TargetSpec::ControlledCreatureThenOpponentCreature => 38,
            TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker => 39,
            TargetSpec::AttackingOrBlockingCreature => 40,
            TargetSpec::NonlandPermanentCardInOwnGraveyardManaValueAtMost(_) => 41,
            TargetSpec::CreatureOrPlaneswalker => 42,
            TargetSpec::ArtifactEnchantmentOrFlyingCreature => 43,
            TargetSpec::ArtifactEnchantmentOrCreaturePowerAtLeastFour => 44,
            TargetSpec::OpponentNonlandPermanent => 45,
            TargetSpec::CreatureSpellOnStack => 46,
            TargetSpec::NonOutlawCreature => 47,
            TargetSpec::CreatureToughnessAtLeastFour => 48,
            TargetSpec::CreatureEnchantmentOrPlaneswalker => 49,
            TargetSpec::CreatureCardInOwnGraveyardManaValueAtMost(_) => 50,
            TargetSpec::SpellYouDontControl => 51,
            TargetSpec::AnotherControlledCreature => 52,
            TargetSpec::ControlledCreatureWithSubtype(_) => 53,
            TargetSpec::UpToOneCardInGraveyards => 54,
            TargetSpec::AttackingCreatureWithSubtype(_) => 55,
            TargetSpec::ControlledPermanentWithAnySubtype(_) => 56,
            TargetSpec::PermanentCardInOwnGraveyard => 57,
            TargetSpec::UpToOneOtherControlledPermanent => 58,
            TargetSpec::UpToTwoOtherControlledCreatures => 59,
            TargetSpec::StandardV1(_) => 60,
            TargetSpec::CounterDistribution => 70,
            TargetSpec::CreaturePowerPlusToughnessAtMostFive => 90,
            TargetSpec::NonartifactCreature => 91,
            TargetSpec::ArtifactCreatureEnchantmentOrPlaneswalker => 92,
            TargetSpec::AnotherAttackingCreature => 93,
            TargetSpec::UpToOneOtherCreature => 94,
            TargetSpec::ControlledNoncreatureArtifactPermanent => 71,
            TargetSpec::CardInOwnGraveyardWithAnySubtype(_) => 95,
            TargetSpec::OpponentArtifactEnchantmentOrNonbasicLand => 96,
            TargetSpec::LegendaryCreature => 97,
            TargetSpec::CreatureWithStunCounter => 72,
            TargetSpec::StackObject => 98,
            TargetSpec::StackAbility => 99,
            TargetSpec::AnotherCreatureOrPlaneswalker => 100,
            TargetSpec::UpToOneStackAbility => 73,
            TargetSpec::AnotherArtifactOrCreature => 101,
            TargetSpec::UpToTwoOtherCreaturesDifferentControllers => 102,
            TargetSpec::ArtifactOrEnchantmentThenPlayer => 74,
            TargetSpec::AttackingCreature => 61,
            TargetSpec::TwoCreaturesWithDifferentControllers => 62,
            TargetSpec::KickerControlledCreatures => 63,
            TargetSpec::CardInGraveyards => 65,
            TargetSpec::UpToTwoCardsInSingleGraveyard => 66,
            TargetSpec::CreatureThenUpToOneAttachedEquipment => 64,
            TargetSpec::AnotherNonBearCreatureCardInOwnGraveyardManaValueAtMost(_) => 103,
            TargetSpec::SpellWithManaValueV1(_) => 140,
            TargetSpec::AnotherControlledNonlandPermanent => 104,
            TargetSpec::CreatureCardInOwnGraveyardManaValueAtMostSourcePower => 105,
        }
    }
}

/// Combat-relevant keyword abilities, as a bitset. Only `Flying`/`Reach`
/// (blocker legality) and `Haste` (summoning-sickness exemption) are
/// actually set by any card in this increment's pool (Sneaky Snacker,
/// Masked Meower); the rest exist so the shape is right the next time a
/// keyword-bearing card needs one -- in particular `FIRST_STRIKE`/
/// `DOUBLE_STRIKE` back the two-wave combat-damage hook in `engine.rs`
/// even though nothing in Mono-Red Burn has first strike.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub struct Keywords(pub u32);

impl Keywords {
    pub const NONE: Keywords = Keywords(0);
    pub const FLYING: Keywords = Keywords(1 << 0);
    pub const REACH: Keywords = Keywords(1 << 1);
    pub const HASTE: Keywords = Keywords(1 << 2);
    pub const VIGILANCE: Keywords = Keywords(1 << 3);
    pub const TRAMPLE: Keywords = Keywords(1 << 4);
    pub const FIRST_STRIKE: Keywords = Keywords(1 << 5);
    pub const DOUBLE_STRIKE: Keywords = Keywords(1 << 6);
    pub const DEATHTOUCH: Keywords = Keywords(1 << 7);
    pub const MENACE: Keywords = Keywords(1 << 8);
    pub const DEFENDER: Keywords = Keywords(1 << 9);
    pub const LIFELINK: Keywords = Keywords(1 << 10);
    pub const HEXPROOF: Keywords = Keywords(1 << 11);
    pub const INDESTRUCTIBLE: Keywords = Keywords(1 << 12);
    pub const PROTECTION_FROM_MONOCOLORED: Keywords = Keywords(1 << 13);
    pub const ISLANDWALK: Keywords = Keywords(1 << 14);
    /// The permanent spell may be cast whenever its controller has
    /// priority, using the same timing permission as an instant.
    pub const FLASH: Keywords = Keywords(1 << 15);
    /// The object can't be blocked, unconditionally (509.1b analog for a
    /// granted rather than printed evasion ability). Artful Dodge is the
    /// first consumer -- see `engine::legal_blockers_for`'s `ISLANDWALK`
    /// check, which this sits beside.
    pub const CANT_BE_BLOCKED: Keywords = Keywords(1 << 16);
    /// Toxic 1 (702.164): combat damage this creature deals to a player also
    /// gives that player a poison counter. The Phyrexian Mite token is the
    /// first consumer.
    pub const TOXIC_1: Keywords = Keywords(1 << 17);
    /// This permanent cannot be targeted by any player (702.18).
    pub const SHROUD: Keywords = Keywords(1 << 18);
    /// Protection from every object (702.16j), not a color-quality shortcut.
    pub const PROTECTION_FROM_EVERYTHING: Keywords = Keywords(1 << 19);
    /// Infect (702.90): deals damage to creatures as -1/-1 counters and to
    /// players as poison counters. Appended for Vintage Cube wave C9a
    /// (Blightsteel Colossus).
    pub const INFECT: Keywords = Keywords(1 << 20);

    pub const fn has(self, other: Keywords) -> bool {
        self.0 & other.0 != 0
    }
}

/// Stable W/U/B/R/G/C bit positions used by schema-v4 object colors,
/// landwalk, and color-selection contracts.
pub const fn mana_color_mask(color: ManaColor) -> u8 {
    match color {
        ManaColor::W => 1 << 0,
        ManaColor::U => 1 << 1,
        ManaColor::B => 1 << 2,
        ManaColor::R => 1 << 3,
        ManaColor::G => 1 << 4,
        ManaColor::C => 1 << 5,
    }
}

pub fn mana_colors_mask(colors: &[ManaColor]) -> u8 {
    colors
        .iter()
        .fold(0, |mask, &color| mask | mana_color_mask(color))
}

impl std::ops::BitOr for Keywords {
    type Output = Keywords;
    fn bitor(self, rhs: Keywords) -> Keywords {
        Keywords(self.0 | rhs.0)
    }
}

/// Typed filter for a chosen permanent paid as an activation cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermanentFilterDef {
    /// A permanent with both the Land card type and the named effective
    /// subtype. Control is checked independently from the ownership-oriented
    /// battlefield vectors.
    LandWithSubtype(Subtype),
    /// A permanent with the Creature card type and the named effective
    /// color. Control and untapped status are checked independently by the
    /// cost component that consumes this filter.
    CreatureWithColor(ManaColor),
    /// A permanent with the Artifact card type. Appended for Glint Hawk's
    /// "return an artifact you control" ETB cost without changing any
    /// existing filter identity.
    Artifact,
    /// A creature (Ramosian Rally's "tap an untapped creature you
    /// control"). Appended for the eternal catalog.
    CreatureV1,
    /// A tapped creature (web-slinging's "return a tapped creature you
    /// control to its owner's hand"). Appended for the eternal catalog.
    TappedCreatureV1,
    /// An attacking creature no creature blocks (sneak's "return an
    /// unblocked attacker you control to hand"). Appended for the eternal
    /// catalog.
    UnblockedAttackingCreatureV1,
    /// A permanent with this effective subtype (Wirewood Symbiote's "Return an
    /// Elf you control to its owner's hand"). Appended for Premodern wave P2b.
    WithSubtypeV1(Subtype),
    /// A land (Deprive's "return a land you control to its owner's hand").
    /// Appended for Pauper field wave Pf1b.
    LandV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PermanentFilter {
    /// A controlled permanent whose definition has either the Artifact or
    /// Creature card type. Artifact creatures and artifact lands match once.
    ArtifactOrCreature,
    /// A controlled artifact permanent. Artifact creatures and artifact
    /// lands match, while permanents without the Artifact type do not.
    Artifact,
    /// A controlled permanent with the Creature card type. Appended for
    /// Dread Return's flashback cost.
    Creature,
    /// A controlled permanent with the Land card type. Appended for Raze's
    /// "sacrifice a land" additional cost. `Hash`/`Serialize`/`Deserialize`
    /// were added to this enum's derive list alongside this variant so it
    /// can be embedded in `effect::EffectOp::PumpAllUntilEndOfTurn`, which
    /// (like every other `EffectOp` variant) must derive those traits.
    Land,
    /// A controlled artifact other than the ability's own source
    /// (Repurposing Bay's "Sacrifice another artifact"). Appended.
    AnotherArtifact,
    Token,
    /// A controlled Desert (Lazotep Quarry's "Sacrifice a Desert").
    /// Appended for the eternal catalog.
    DesertV1,
    /// A controlled blue permanent (Abjure's "sacrifice a blue
    /// permanent"). Appended for the eternal catalog.
    BlueV1,
    /// A controlled nonland permanent (Bolas's Citadel's "Sacrifice ten
    /// nonland permanents"). Appended for the eternal catalog.
    NonlandV1,
    /// A controlled permanent with this effective subtype, excluding the cost source.
    AnotherWithSubtype(Subtype),
    /// A controlled artifact or creature other than the cost source
    /// (Broadside Bombardiers' boast). Appended for the eternal catalog.
    AnotherArtifactOrCreatureV1,
    /// A controlled Forest or Plains (Knight of the Reliquary). Appended for
    /// the eternal catalog.
    ForestOrPlainsV1,
    /// A controlled permanent with this effective subtype, the cost source
    /// included (Siege-Gang Commander's "Sacrifice a Goblin"). Appended for
    /// the eternal catalog.
    WithSubtypeV1(Subtype),
    /// A controlled green creature (Natural Order's "sacrifice a green
    /// creature"). Appended for Vintage Cube wave C1b.
    GreenCreatureV1,
    /// A controlled artifact that is not a token (Thopter Foundry's
    /// "Sacrifice a nontoken artifact"). Appended for Vintage Cube wave C3c.
    NontokenArtifactV1,
    #[cfg(feature = "popular-202612-fixtures")]
    NontokenBlackCreatureV1,
    /// Any permanent controlled by the payer, including the source.
    #[cfg(feature = "popular-202612-fixtures")]
    AnyV1,
}

/// One component of a composite cost. Composable (a real cost is `&'static
/// [CostComponent]`) rather than card-shaped, matching the `EffectOp`
/// philosophy in `effect.rs`. A filtered sacrifice carries its count and
/// permanent filter independently of the card naming the cost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CostComponent {
    /// Tap the source permanent (activated abilities only -- casting a
    /// spell has no source permanent to tap).
    Tap,
    /// Sacrifice the source permanent itself.
    SacrificeSelf,
    /// Exile the source permanent/card itself.
    ExileSelf,
    /// Discard the source card itself from its owner's hand. Unlike
    /// `DiscardCards`, this is not an interactive choice: typecycling and
    /// ordinary Cycling bind the activating card as the cost's exact object.
    /// Kept distinct from `SacrificeSelf` because discard replacements and
    /// future cycle/discard event hooks apply to a hand-zone move, not a
    /// battlefield sacrifice.
    DiscardSelf,
    /// Discard `n` cards from hand, chosen by the payer (`engine::Decision::Discard`).
    DiscardCards(u8),
    /// Sacrifice `n` controlled lands. Exact lands are staged one at a time
    /// through `engine::Decision::ChooseCostTargets`; the public
    /// `PendingCast::sacrifice_chosen` compatibility field also carries the
    /// mutually-exclusive Escape graveyard selection family.
    SacrificeLands(u8),
    /// Sacrifice `count` controlled permanents matching `filter`, announced
    /// one at a time through `Decision::ChooseCostTargets`.
    SacrificeControlled {
        count: u8,
        filter: PermanentFilter,
    },
    /// An ordinary mana payment, solved by `mana::solve` same as a spell's
    /// printed cost.
    Mana(Cost),
    /// Pay a fixed amount of life. Unlike Phyrexian mana this is a mandatory
    /// non-mana component, so the payer must have at least this much life and
    /// may legally pay down to exactly zero.
    PayLife(u8),
    /// Exile `n` other cards from the payer's own graveyard. The source is
    /// excluded even before 601.2a moves it to the stack, and the exact cards
    /// are staged through `engine::Decision::ChooseCostTargets` before any
    /// mana or zone-change payment commits. Escape is the first consumer.
    ExileOtherCardsFromOwnGraveyard(u8),
    /// Return exactly one controlled permanent matching `filter` to its
    /// owner's hand. The physical object is selected through the generic
    /// cost-target staging before any payment commits. Appended for Quirion
    /// Ranger without changing any existing cost recipe identity.
    ReturnControlledPermanentToOwnersHand(PermanentFilterDef),
    /// Tap one other untapped permanent the payer controls with the named
    /// effective subtype. The physical object is chosen during activation
    /// staging and paid atomically with the remaining components.
    TapOtherUntappedControlledPermanentWithSubtype(Subtype),
    /// Tap one untapped permanent the payer controls matching the typed
    /// filter. Unlike the preceding activation-only form, this component
    /// may appear in an alternative casting cost such as flashback.
    TapUntappedControlledPermanent(PermanentFilterDef),
    /// Reveal the payer's complete hand, but only if it contains no card of
    /// the named type. The reveal itself is the cost, so it happens during
    /// payment after the spell has left hand for the stack. Land Grant is
    /// the first consumer.
    RevealHandIfNoCardsWithType(CardType),
    /// Return one controlled unblocked attacking creature to its owner's
    /// hand. This component also owns ninjutsu's exact post-blockers combat
    /// timing gate, so hand-zone abilities using it cannot be offered in an
    /// ordinary priority window.
    ReturnControlledUnblockedAttackerToOwnersHand,
    /// As an additional casting cost, choose either one creature the caster
    /// controls or one creature card in their hand. A hand choice is
    /// publicly revealed and the exact incarnation is frozen on the spell.
    ChooseControlledCreatureOrRevealCreatureCardFromHand,
    /// Tap `count` untapped permanents the payer controls matching `filter`
    /// (Warden of the Inner Sky: "Tap three untapped artifacts and/or
    /// creatures you control"). The source itself qualifies, and creatures
    /// tap regardless of summoning sickness because this is not {T}.
    /// Activations only; staged one pick at a time like
    /// `SacrificeControlled`.
    TapControlled {
        count: u8,
        filter: PermanentFilter,
    },
    /// Remove `n` +1/+1 counters from among creatures the payer controls
    /// (MageZero Standard, Hopeful Initiate). Paid without a choice: each
    /// counter comes off the controlled creature with the most +1/+1
    /// counters, earliest on the battlefield first on ties.
    RemovePlusOneCountersFromControlledCreatures(u8),
    /// Convoke (MageZero Standard, Knight-Errant of Eos), carried as the
    /// card's alternative cost: pay this mana cost with as many untapped
    /// creatures the payer controls as `standard_keywords_v1::convoke_plan`
    /// can use (at least one), the rest with mana. The creatures are chosen
    /// deterministically; whether to convoke at all is the ordinary cast
    /// mode choice.
    ConvokeMana(crate::mana::Cost),
    /// Sacrifice `count` other creatures the payer currently controls.
    /// The source is excluded from both selection and atomic payment.
    /// Appended for Hungry Ghoul, preserving all older cost variants.
    SacrificeOtherControlledCreatures(u8),
    /// A planeswalker loyalty cost (606.4): a positive amount puts that many
    /// loyalty counters on the source, a negative one removes that many and
    /// requires at least as many. Any ability with this component is a
    /// loyalty ability, so it is sorcery-speed and shares the source's
    /// one-loyalty-activation-per-turn limit (606.3). Appended for the
    /// Standard planeswalkers.
    Loyalty(i32),
    /// Choose X and remove X loyalty counters as the activation cost.
    LoyaltyX,
    /// Tap any selected creatures with total crew power at least this value.
    Crew(u8),
    /// Craft with artifact's material (702.167a): exile one other artifact
    /// the payer controls or one artifact card from their own graveyard.
    /// The exact object is staged through `Decision::ChooseCostTargets`
    /// before any payment commits. Appended for the Standard craft cards.
    ExileCraftArtifactMaterial,
    /// "Remove a net counter from this" (Braided Net). The counters live in
    /// `standard_cards_v1`'s per-incarnation state.
    RemoveNetCounterFromSelf,
    RemoveChargeCounterFromSelf,
    /// Identifies one actual Pole grant and taps that payer-controlled Pole
    /// attached to this exact host. This is a named source cost, not a spell
    /// target or an unrestricted artifact-tap cost.
    TapFishingPoleAttachedToSource,
    /// Mandatory additional cost, announced independently of the printed cost.
    /// The mana branch contains exactly one Mana component; the other branch
    /// sacrifices one currently controlled creature, without targeting it.
    SacrificeCreatureOrPayMana(&'static [CostComponent]),
    /// Remove an exact typed quantity from the ability source before stacking.
    RemoveSourceCountersV1 {
        kind: crate::drake_hatcher_v1::SourceCounterKindV1,
        count: u16,
    },
    /// "Pay {E}{E}..." (107.14): remove this many energy counters from the
    /// payer. Appended for the eternal catalog (Inventor's Axe's equip).
    PayEnergyV1(u8),
    /// "Exile a blue card from your hand" (Force of Will): one card of this
    /// color from the payer's hand, other than the spell itself, chosen
    /// privately through `Decision::ChooseCostTargets`. Appended for the
    /// eternal catalog.
    ExileCardFromHandWithColorV1(ManaColor),
    /// "Exile any number of other cards from your graveyard with N or more
    /// card types among them" (Nethergoyf's escape). Cards are chosen one
    /// at a time until the chosen set covers N card types. Appended for the
    /// eternal catalog.
    ExileOtherGraveyardCardsWithCardTypesV1(u8),
    /// "Return two Islands you control to their owner's hand" (Gush):
    /// `count` distinct controlled permanents matching `filter`, chosen one
    /// at a time through `Decision::ChooseCostTargets` before any payment
    /// commits. Appended for the eternal catalog.
    ReturnControlledPermanentsToOwnersHandV1 {
        count: u8,
        filter: PermanentFilterDef,
    },
    /// "Tap three untapped white creatures you control" (Battle Screech's
    /// flashback): `count` distinct untapped permanents the payer controls
    /// matching `filter`, chosen one at a time through
    /// `Decision::ChooseCostTargets`. Creatures tap regardless of summoning
    /// sickness, since this is not {T}. Appended for the eternal catalog.
    TapUntappedControlledPermanentsV1 {
        count: u8,
        filter: PermanentFilterDef,
    },
    /// "Exile two blue cards from your hand" (Commandeer): `count` distinct
    /// cards of `color` from the payer's hand, other than the spell itself,
    /// chosen privately one at a time through `Decision::ChooseCostTargets`.
    /// Appended for the eternal catalog.
    ExileCardsFromHandWithColorV1 {
        count: u8,
        color: ManaColor,
    },
    /// "Remove a +1/+1 counter from this creature" (Golgari Grave-Troll).
    /// Appended for the eternal catalog.
    RemovePlusOneCounterFromSelfV1,
    /// "Discard a land card" (retrace, which Wrenn and Six's emblem grants):
    /// `count` distinct land cards from the payer's hand, chosen privately
    /// one at a time through `Decision::ChooseCostTargets`. Appended for the
    /// eternal catalog.
    DiscardLandCardsV1(u8),
    /// "Exile X cards from your graveyard" (Skeletal Scrying's additional
    /// cost), or "Exile X blue cards from your graveyard" with `blue_only`
    /// (Flash of Insight's flashback): exactly the announced X cards other
    /// than the spell, chosen privately one at a time through
    /// `Decision::ChooseCostTargets`. Appended for the eternal catalog.
    ExileXCardsFromOwnGraveyardV1 {
        blue_only: bool,
    },
    /// "Discard an Island card and another card" (Foil's alternative cost):
    /// two distinct cards from the payer's hand other than the spell, the
    /// first an Island card, chosen privately through
    /// `Decision::ChooseCostTargets`. Appended for the eternal catalog.
    DiscardIslandAndAnotherCardV1,
    /// "Exile the top card of your library" (Phyrexian Devourer). The exiled
    /// card is frozen in the ability's cost provenance. Appended for the
    /// eternal catalog (Premodern wave P2c).
    ExileTopCardOfLibraryV1,
    /// "Put three cards from your graveyard on the bottom of your library"
    /// (Battlefield Scrounger): `n` cards chosen like
    /// `ExileOtherCardsFromOwnGraveyard`'s, moved to the library bottom
    /// instead. Appended for the eternal catalog (Premodern wave P2c).
    PutOtherCardsFromOwnGraveyardOnLibraryBottomV1(u8),
    /// "Tap another untapped creature you control" (station, 702.184a):
    /// one untapped creature the payer controls, whoever owns it, other
    /// than the source, chosen through `Decision::ChooseCostTargets` like
    /// `TapOtherUntappedControlledPermanentWithSubtype`. Creatures tap
    /// regardless of summoning sickness, since this is not {T}. The tapped
    /// creature's paid-cost reference records its power, refreshed as
    /// last-known information if it leaves. Activations only. Appended for
    /// the eternal catalog (Legacy sideboard wave S1m).
    TapOtherUntappedControlledCreatureV1,
    /// "Return this permanent to its owner's hand" as a cost (Recurring
    /// Nightmare): the source itself moves from the battlefield to its
    /// owner's hand as the ability is put on the stack. Activations only.
    /// Appended for the eternal catalog (Vintage Cube wave C5c).
    ReturnSelfToOwnersHandV1,
}

impl CostComponent {
    pub const fn is_loyalty(self) -> bool {
        matches!(self, Self::Loyalty(_) | Self::LoyaltyX)
    }
}

/// Optional additional costs chosen while announcing a spell. The selected
/// physical cards or permanents are staged separately in `engine::PendingCast`
/// and paid atomically with the spell's other costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OptionalAdditionalCostDef {
    /// Exile any number of cards from the caster's own graveyard whose
    /// printed mana values total at least this amount.
    CollectEvidence { minimum_mana_value: u16 },
    /// Sacrifice one controlled artifact, enchantment, or token.
    Bargain,
    /// Casualty N: sacrifice one controlled creature with power N or
    /// greater; when the spell is cast this way it is copied
    /// (MageZero Standard, Make Disappear).
    Casualty(u8),
    /// Put a -1/-1 counter on one creature you control.
    #[cfg(feature = "popular-202612-fixtures")]
    BlightOneV1,
}

/// Static rules carried by a permanent while it is attached. The host link
/// itself is incarnation-bound in `ObjectStateV4::attached_to`; this
/// definition describes what a valid attachment requires and grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentDef {
    AuraCreature {
        prevents_untap: bool,
    },
    AuraCreatureOverride(CreatureCharacteristicsOverrideDef),
    /// Enchanted creature gets a static power/toughness bonus and keywords.
    AuraCreatureStatic(AuraCreatureStaticDef),
    /// Enchant artifact; add creature characteristics without removing types.
    AuraArtifactAnimation(AnimationDef),
    /// Enchant creature, land, or planeswalker; layer 4 only Land, layer 5
    /// colorless, layer 6 lose other abilities and gain `{T}: Add {C}`.
    AuraLandOverride,
}

impl AttachmentDef {
    pub fn host_matches(self, state: &crate::state::GameState, host: crate::ids::ObjectId) -> bool {
        if self == Self::AuraLandOverride {
            [CardType::Creature, CardType::Land, CardType::Planeswalker]
                .into_iter()
                .any(|kind| crate::engine::object_has_type(state, host, kind))
        } else {
            crate::engine::object_has_type(state, host, self.enchanted_type())
        }
    }
    pub const fn enchanted_type(self) -> CardType {
        match self {
            Self::AuraArtifactAnimation(_) => CardType::Artifact,
            Self::AuraLandOverride => CardType::Land,
            _ => CardType::Creature,
        }
    }
    pub const fn is_creature_aura(self) -> bool {
        matches!(
            self,
            Self::AuraCreature { .. } | Self::AuraCreatureOverride(_) | Self::AuraCreatureStatic(_)
        )
    }
}

/// Layer 6 keywords and layer 7c power/toughness granted to the enchanted
/// creature. With `per_controlled_subtype`, the bonus is multiplied by the
/// number of permanents of that subtype the Aura's controller controls
/// (Blanchwood Armor's Forests); otherwise it applies once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuraCreatureStaticDef {
    pub power: i16,
    pub toughness: i16,
    pub keywords: Keywords,
    pub per_controlled_subtype: Option<Subtype>,
}

/// Layer 3 through 7b characteristics supplied by an attached creature Aura.
/// Printed identity, supertypes and later-layer modifications are preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatureCharacteristicsOverrideDef {
    pub name: &'static str,
    pub subtype: Subtype,
    pub colors: &'static [ManaColor],
    pub power: i16,
    pub toughness: i16,
    pub loses_abilities: bool,
}

/// The ordered alternative cost you may pay instead of a spell's printed
/// mana cost (601.2b), plus the condition (if any) required to offer it.
/// Fireblast and Land Grant's alternative costs are always offerable
/// (`AltCostCondition::Always`); Snuff Out is the first consumer whose
/// alternative cost is conditioned on the caster's own battlefield.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AltCostDef {
    pub components: &'static [CostComponent],
    pub condition: AltCostCondition,
}

/// Whether an `AltCostDef` may currently be offered and paid. Evaluated
/// against the caster's battlefield both at offer time
/// (`engine::payable_cast_modes`/`engine::is_castable_now`) and again at
/// payment time (`engine::remaining_cast_payment_is_payable`), since a
/// Swamp present when the cast began could leave play before payment
/// completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AltCostCondition {
    /// No condition: the alternative cost is always offerable if payable
    /// (Fireblast, Land Grant).
    Always,
    /// The caster must control a permanent with the named subtype (Snuff
    /// Out: "If you control a Swamp...").
    ControlsPermanentWithSubtype(Subtype),
    /// Warp: "You may cast this card from your hand for its warp cost."
    /// A permanent spell cast this way is exiled at the beginning of the
    /// next end step and may be cast from exile on a later turn
    /// (`standard_keywords_v1`).
    WarpFromHand,
    /// Impending N: cast from hand for this cost, the permanent enters with
    /// N time counters and isn't a creature while it has any
    /// (`ObjectStateV4::time_counters_v1`, `standard_keywords_v1`).
    ImpendingFromHand {
        time_counters: u8,
    },
    DisguiseFromHand,
    /// "If it's not your turn" (Force of Negation). Appended for the
    /// eternal catalog.
    NotYourTurnV1,
    /// Foretell (702.143): cast from exile on a later turn for its foretell
    /// cost, only after the card was foretold (Behold the Multiverse). The
    /// quote hook in `eternal_pauper_e6a_v1` ties it to the foretold card.
    /// Appended for the eternal catalog.
    ForetoldV1,
    /// Web-slinging (702.188): cast from hand for this cost, returning a
    /// tapped creature you control (Spider-Man, Web-Slinger). Appended for
    /// the eternal catalog.
    WebSlingingV1,
    /// Sneak (702.190): cast from hand for this cost during the declare
    /// blockers step, returning an unblocked attacker you control; the
    /// permanent enters tapped and attacking (Leonardo, Big Brother,
    /// `eternal_pauper_e6b_v1`). Appended for the eternal catalog.
    SneakV1,
    /// Disturb (702.146): cast from the graveyard transformed for this cost
    /// (Lunarch Veteran, `eternal_pauper_e6b_v1`). Appended for the eternal
    /// catalog.
    DisturbV1,
    /// "If an opponent cast three or more spells this turn" (Mindbreak
    /// Trap). Appended for the eternal catalog.
    OpponentCastThreeSpellsThisTurnV1,
    /// Dash (702.109): cast from hand for this cost; the permanent gains
    /// haste and returns to its owner's hand at the beginning of the next
    /// end step (Ragavan, `eternal_vintage_e7b_v1`). Appended for the
    /// eternal catalog.
    DashV1,
    /// All effective battlefield creatures, under either controller.
    BattlefieldCreatureCountAtLeast(u16),
    /// Teamwork N (Crossover Collaboration): its optional additional cost of
    /// tapping any number of untapped creatures you control with total
    /// power N or more, modeled as an alternative cost of the same mana plus
    /// that tapping. The creatures are chosen through the convoke selection
    /// (`standard_cast_convoke`). Appended for the eternal catalog.
    TeamworkV1(u8),
    /// "If this spell is the first spell you've cast this game" (Once Upon a
    /// Time, `eternal_legacy_e8a_v1`). Appended for the eternal catalog.
    FirstSpellThisGameV1,
    /// "If an opponent controls a Plains and you control a Swamp" (Massacre,
    /// `eternal_sideboard_s1a_v1`). Appended for the eternal catalog.
    OpponentPlainsYouSwampV1,
    /// Ravenous Trap: "If an opponent had three or more cards put into their
    /// graveyard from anywhere this turn". Appended for the eternal catalog's
    /// wave S1c.
    OpponentThreeCardsToGraveyardThisTurnV1,
    /// "If an opponent controls an Island and you control a Mountain" (Mogg
    /// Salvage, `eternal_premodern_p3b_v1`). Appended for the eternal
    /// catalog's wave P3b.
    OpponentIslandYouMountainV1,
    /// "If it's your turn" (Mine Collapse, Vintage Cube wave C1c). Appended
    /// for the eternal catalog.
    YourTurnV1,
    /// Boarding Action may pay its Beam me up cost only from its graveyard.
    BeamMeUpV1,
    /// Prototype (CR 718): cast with the card's prototype mana cost, color,
    /// mana value and base power/toughness on the stack and battlefield
    /// (Boulderbranch Golem, Pauper field wave Pf2c).
    PrototypeV1,
}

/// The ordered cost of casting a card from the graveyard via flashback
/// (702.10), exiling it instead of returning it to the graveyard whenever it
/// would leave the stack. An ordered component slice supports composite costs
/// such as Deep Analysis's `{1}{U}`, pay 3 life without making flashback a
/// parallel card-shaped cost system.
pub struct FlashbackDef {
    pub cost: &'static [CostComponent],
}

/// The ordered alternative cost for casting a card from its owner's
/// graveyard via escape (702.138). Unlike flashback, escape does not replace
/// where the spell goes when it later leaves the stack; its graveyard exile
/// component is paid while casting and is represented explicitly here.
pub struct EscapeDef {
    pub cost: &'static [CostComponent],
}

/// A non-mana activated ability (605/602 use the stack, unlike a mana
/// ability). Permanent abilities, hand-zone Cycling/typecycling, and
/// graveyard abilities such as Embalm share the same no-target,
/// inline-`EffectOp` stack representation (see `state::StackItem::inline_effect`).
///
/// `Clone`/`Copy` let `engine::resolved_activated_ability` return this
/// by value: a printed ability borrowed straight out of `CardDef::
/// activated_abilities`, or one synthesized on the fly from an attached
/// Equipment's `GrantedActivatedAbilityDef` (Viridian Longbow), behind the
/// same owned type so every activation call site treats both uniformly.
#[derive(Debug, Clone, Copy)]
pub struct ActivatedAbilityDef {
    pub cost: &'static [CostComponent],
    pub target_spec: TargetSpec,
    pub effect: fn() -> EffectOp,
    /// Zone in which the printed ability may be activated. Existing
    /// permanent abilities use `Battlefield`; Cycling/typecycling use
    /// `Hand`. This is definition data rather than a card-name branch, so a
    /// future card with abilities in multiple zones composes normally.
    pub activation_zone: Zone,
    /// True iff this ability may only be activated at sorcery speed
    /// (`ActivateAsSorceryActivatedAbility` in Java -- Experimental
    /// Synthesizer's "Activate only as a sorcery."). Checked by
    /// `engine::available_activatable_abilities` via the same
    /// `sorcery_speed_timing_ok` helper a sorcery-speed cast/Plot action
    /// uses. `false` for Masked Meower's and the Blood token's abilities,
    /// which have no such restriction in their Java source.
    pub sorcery_speed_only: bool,
    /// Additional activation-time target restriction layered on top of
    /// `target_spec`. This is definition data so combat-relative targets such
    /// as "a creature this source is blocking" do not become card-name
    /// branches in the engine. Resolution rechecks this filter together with
    /// the ordinary target specification and incarnation contract.
    pub activation_target_filter: ActivationTargetFilter,
    /// Printed per-turn activation limit, counted on this source incarnation.
    /// `None` means unrestricted. Appended for Quirion Ranger without
    /// changing any existing ability selector.
    pub max_activations_per_turn: Option<u8>,
    /// Transforming-card face this ability is printed on. `None` means the
    /// card's only face (every single-faced card); `Some(face)` limits the
    /// ability to a battlefield permanent showing that face. Appended for the
    /// Standard double-faced legends.
    pub face: Option<u8>,
}

impl ActivatedAbilityDef {
    /// True iff this is a planeswalker loyalty ability (606.3).
    pub fn is_loyalty_ability(&self) -> bool {
        self.cost.iter().any(|component| component.is_loyalty())
    }

    /// The loyalty counters this ability's cost adds (positive) or removes.
    pub fn loyalty_delta(&self) -> Option<i32> {
        self.cost.iter().find_map(|component| match component {
            CostComponent::Loyalty(delta) => Some(*delta),
            _ => None,
        })
    }
}

/// A source-relative restriction that applies while announcing a non-mana
/// activated ability. Appended as a separate vocabulary so serialized
/// `TargetSpec` discriminants remain untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationTargetFilter {
    TargetSpecOnly,
    CreatureBlockedBySource,
    CreatureSubtype(Subtype),
}

/// Cost paid by one printed mana ability. Special mana costs live here rather
/// than in `CostComponent` because they resolve without the stack and may need
/// an object choice in the same atomic action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManaAbilityCostDef {
    TapSelf,
    SacrificeSelf,
    TapSelfAndOtherUntappedControlledCreature,
    PutMinus0Minus1CounterOnSelf,
    /// Treasure's printed `{T}, Sacrifice this artifact` cost. Keeping the
    /// combined cost atomic prevents either half from being approximated.
    TapAndSacrificeSelf,
    /// No object cost at all beyond the ability's own mana cost: Barrels of
    /// Blasting Jelly's `{1}: Add one mana of any color` has no tap symbol.
    /// Appended for pauper meta wave 2 Task 3; existing discriminants remain
    /// fixed.
    None,
    /// `{T}, Pay N life` (Starting Town). Paying life is not damage, and
    /// needs at least N life (119.4). Appended; existing discriminants
    /// remain fixed.
    TapSelfPayLife(u8),
    /// "Discard your hand, Sacrifice this artifact" with "Activate only as
    /// an instant" (Lion's Eye Diamond): only while its controller holds
    /// priority with nothing being cast, activated or resolved. Appended for
    /// the eternal catalog.
    DiscardHandAndSacrificeSelfV1,
    /// "{T}, Sacrifice a creature" (Lazotep Quarry): the creature is the
    /// activation's cost target. Appended for the eternal catalog.
    TapSelfSacrificeControlledCreatureV1,
    /// "Sacrifice a Goblin" (Skirk Prospector): a controlled permanent with
    /// this subtype, the source included, is the activation's cost target;
    /// no tap. Appended for the eternal catalog.
    SacrificeControlledWithSubtypeV1(Subtype),
    /// Tap two untapped controlled permanents of this effective subtype.
    /// Neither payment is the tap symbol, so either creature may be sick.
    TapTwoControlledPermanentsWithSubtypeV1(Subtype),
    /// "{T}, Sacrifice a Forest" (Orcish Lumberjack): taps the source and
    /// sacrifices a controlled permanent with this effective subtype.
    /// Appended for Vintage Cube wave C7b.
    TapSelfSacrificeControlledWithSubtypeV1(Subtype),
    /// "Tap an untapped artifact you control" (Urza, Lord High Artificer):
    /// taps any untapped controlled artifact without the tap symbol, so
    /// summoning sickness does not restrict either Urza or the artifact.
    /// Appended for Vintage Cube wave C7b.
    TapUntappedControlledArtifactV1,
    /// "{0}: ... Activate only during your turn" (Vivi Ornitier): no tap or
    /// object cost, payable only while its controller is the active player.
    /// Appended for Vintage Cube wave C7b.
    NoneOwnTurnOnlyV1,
}

/// Amount of the chosen color added by a mana ability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManaAbilityAmountDef {
    Fixed(u8),
    ControlledCreaturesWithKeyword(Keywords),
    /// Evaluate one shared board-dependent value at activation resolution.
    /// Appended for Priest of Titania without renumbering existing variants.
    Dynamic(DynamicValueDef),
    /// One unit of every W/U/B/R/G color among controlled permanents.
    /// The primary action color identifies the ability, not one chosen output.
    EachControlledPermanentColor,
    /// Exactly these colors at once ("{T}: Add {U}{B}", Dimir Aqueduct).
    /// The primary action color identifies the ability, not one chosen output.
    FixedColorsV1(&'static [ManaColor]),
    /// One mana for each charge counter on the ability's own source
    /// ("{T}: Add {C} for each charge counter on this artifact", Everflowing
    /// Chalice). Appended for the eternal catalog. It reads the source, so
    /// `rich_mana_ability_amount_for_source_v1` evaluates it.
    ChargeCountersOnSourceV1,
    /// X mana in any combination of the two listed colors, where X is the
    /// source's effective power clamped at 0 (Vivi Ornitier). The primary
    /// action color identifies the ability, and when X > 0 the split is
    /// chosen immediately without using the stack. Appended for Vintage Cube
    /// wave C7b.
    SourcePowerAnyCombinationV1(&'static [ManaColor]),
}

/// A reusable integer derived from current game state. All consumers sample
/// this at effect or mana-ability resolution, never at announcement time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DynamicValueDef {
    /// Count every battlefield permanent, regardless of controller, whose
    /// effective subtype set contains the named subtype.
    BattlefieldPermanentsWithSubtype(Subtype),
    /// A literal signed value routed through the same exact-incarnation
    /// duration machinery as board-dependent pumps.
    Fixed(i32),
    /// Count cards of the named type in the evaluating controller's
    /// graveyard. The controller is supplied by the effect or mana-ability
    /// context at the moment the value is sampled.
    ControllerGraveyardCardsWithType(CardType),
    /// `amount_when_met` when the evaluating controller controls at least
    /// one battlefield permanent matching *each* entry of `required`, and
    /// `amount_otherwise` when any entry has no match. The two-entry array
    /// keeps the enum `Copy`, `Serialize`, and `Deserialize` (a slice or
    /// `Vec` payload would not), which every `DynamicValueDef` consumer
    /// relies on. Appended for the Urza lands' `UrzaTerrainValue` without
    /// renumbering existing variants.
    AmountIfControllerControlsEach {
        required: [SubtypeConjunctionDef; 2],
        amount_when_met: u8,
        amount_otherwise: u8,
    },
    /// Count battlefield permanents the evaluating controller controls whose
    /// effective subtypes include the named subtype (Flow of Knowledge's
    /// "each Island you control").
    ControlledPermanentsWithSubtype(Subtype),
    /// Count battlefield permanents currently controlled by the evaluating
    /// player with this effective card type, including tokens and copies.
    ControlledPermanentsWithType(CardType),
    /// Count distinct mana values among currently controlled nonland
    /// battlefield permanents. Tokens participate, and X is zero off-stack.
    DistinctManaValuesAmongControlledNonlandPermanents,
    /// Current life total of the captured evaluating controller.
    ControllerLifeTotal,
    /// Urza's Workshop: 1, or with metalcraft (three or more artifacts) the
    /// number of Urza's lands the evaluating controller controls.
    /// Appended for the eternal catalog.
    UrzasLandsIfMetalcraftV1,
    /// Undermountain Adventurer: 2, or 6 once the evaluating controller has
    /// completed a dungeon. Appended for the eternal catalog.
    SixIfDungeonCompletedElseTwoV1,
    /// The cards in all graveyards named as the definition with this id
    /// (Accumulated Knowledge). Appended for the eternal catalog.
    GraveyardCardsNamedV1(u16),
}

/// Two subtypes a *single* permanent must carry at once, e.g. the Urza's
/// Mine piece is a permanent whose effective subtypes contain both
/// `Subtype::Urzas` and `Subtype::Mine`. A pair of independent single-type
/// queries would wrongly assemble Tron from an unrelated Mine and an
/// unrelated Urza's land, which is exactly what XMage's per-piece
/// `FilterControlledPermanent` conjunction prevents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubtypeConjunctionDef {
    pub first: Subtype,
    pub second: Subtype,
}

/// Reusable definition for a single printed mana ability whose cost, amount,
/// or side effect is richer than the legacy tap-and-add-one substrate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManaAbilityDef {
    pub cost: ManaAbilityCostDef,
    pub amount: ManaAbilityAmountDef,
    pub controller_damage: u8,
    pub max_activations_per_turn: Option<u8>,
}

/// An additional printed mana ability beyond a card's legacy primary
/// tap-for-one choice set. Its color choices must be disjoint from every
/// other printed mana ability on the same card so the stable
/// source-plus-color action identifies exactly one ability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdditionalManaAbilityDef {
    pub colors: &'static [ManaColor],
    pub mana_cost: Cost,
    pub ability: ManaAbilityDef,
}

/// A data-owned conditional entry rule layered on top of the ordinary
/// `enters_battlefield_tapped` flag. The entering permanent itself is
/// excluded from the count, matching "other" in the printed condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntersBattlefieldTappedUnlessDef {
    pub controller_controls_other_subtype: Subtype,
    pub minimum_count: u8,
}

/// Untapped-entry conditions on the entering permanent's controller, kept
/// beside `EntersBattlefieldTappedUnlessDef` so that definition's generated
/// identity is unchanged. "Other lands" excludes the entering permanent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntersTappedUnlessControllerDef {
    /// Fastlands: "unless you control two or fewer other lands".
    ControlsAtMostOtherLands(u8),
    /// Slowlands: "unless you control two or more other lands".
    ControlsAtLeastOtherLands(u8),
    /// Starting Town: "unless it's your first, second, or third turn of the
    /// game" -- the controller is the active player and `GameState::turn`
    /// (each player's own turn count in this two-player kernel) is at most
    /// this value.
    WithinOwnFirstTurns(u8),
    /// Abandoned Air Temple: "unless you control a basic land". Appended for
    /// the eternal catalog (wave C2b).
    ControlsBasicLandV1,
    /// Conditional entry on either of two land types.
    #[cfg(feature = "popular-202612-fixtures")]
    ControlsEitherSubtypeV1(Subtype, Subtype),
}

/// An activation restriction on one additional printed mana ability
/// (XMage `ActivateIfConditionManaAbility`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManaAbilityConditionDef {
    /// The verges: "Activate only if you control a [first] or a [second]."
    ControllerControlsPermanentWithEitherSubtype {
        first: Subtype,
        second: Subtype,
    },
    /// Mirrex: "Activate only if this land entered the battlefield this
    /// turn."
    SourceEnteredThisTurn,
    ControlledLegendaryPermanentHasColor(ManaColor),
    /// Reflecting Pool: "Activate only if a land you control other than a
    /// Reflecting Pool could produce this type of mana." Appended for the
    /// eternal catalog (Premodern wave P2c).
    ControllerOtherLandCouldProduceV1(ManaColor),
    /// Fanatic of Rhonas's ferocious ability: "Activate only if you control a
    /// creature with power N or greater." Appended for Vintage Cube wave C5a.
    ControllerControlsCreatureWithPowerAtLeastV1(u8),
    #[cfg(feature = "popular-202612-fixtures")]
    SourceEnteredThisTurnOrControlsBasicLandV1,
}

/// What a restricted mana ability's mana may pay for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum ManaSpendRestrictionDef {
    /// "Spend this mana only to cast a creature spell."
    CreatureSpell,
    LegendarySpell,
    Unrestricted,
    CreatureSpellOrCreatureAbility,
    /// "Spend this mana only to cast a creature spell of the chosen type"
    /// (Cavern of Souls): the creature type chosen as the source entered.
    /// Appended for the eternal catalog.
    CreatureSpellOfChosenTypeV1,
    /// "Spend this mana only to cast artifact spells" (Mishra's Workshop).
    /// Appended for the eternal catalog.
    ArtifactSpellV1,
    /// "Spend this mana only to cast colorless Eldrazi spells or activate
    /// abilities of colorless Eldrazi" (Eldrazi Temple). Appended for the
    /// eternal catalog.
    ColorlessEldraziSpellV1,
    /// Spend only on casting a spell with the named subtype, never an activation.
    SpellWithSubtype(Subtype),
    /// None is a definition-owned chosen-type template; floating units
    /// always bind Some to the original producing entry incarnation.
    ChosenCreatureTypeV60(Option<crate::creature_types_v60::CreatureTypeV60>),
    /// "Spend this mana only to cast a noncreature spell" (Chandra, Chill of
    /// Compliance). Appended for the eternal catalog.
    NoncreatureSpellV1,
    /// "This mana can't be spent to cast nonartifact spells" (The Mightstone
    /// and Weakstone): it may cast artifact spells and pay every cost that is
    /// not part of casting a spell. A spell payment accepts it only for an
    /// artifact spell; an ability payment (`mana::plan_activation_mana_v1`)
    /// and every other payment (`mana::plan_noncast_payment_v1`) accept it.
    /// Appended for Vintage Cube wave C3c.
    PowerstoneV1,
    /// Mana from Great Hall or Tablet that can only pay for an instant or sorcery spell.
    #[cfg(feature = "popular-202612-fixtures")]
    InstantOrSorcerySpellV1,
}

/// A `{T}: Add one mana of a listed color` ability whose mana carries a
/// spending restriction. Spell payment offers the source only for eligible
/// casts. Explicit activation retains the restriction on each floating unit,
/// including after its producing incarnation leaves the battlefield.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestrictedManaAbilityDef {
    pub colors: &'static [ManaColor],
    pub restriction: ManaSpendRestrictionDef,
}

/// "This permanent becomes a [power]/[toughness] [colors] [subtypes]
/// creature [with keywords] until end of turn. It's still a land."
/// (XMage `BecomesCreatureSourceEffect` over a `CreatureToken`). The source
/// keeps its printed types and gains Creature, plus Artifact when
/// `artifact` is set; its base power and toughness, colors and creature
/// subtypes become the listed ones; the keywords are added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationDef {
    /// False for animations with no stated duration, such as Soulstone Sanctuary.
    pub until_end_of_turn: bool,
    pub power: i16,
    pub toughness: i16,
    pub artifact: bool,
    pub colors: &'static [ManaColor],
    pub subtypes: &'static [Subtype],
    pub keywords: Keywords,
}

/// Reduces the generic mana of one printed activated ability, by
/// `activated_abilities` index, by one for each permanent its controller
/// controls matching `per` (XMage `LegendaryCreatureCostAdjuster` for the
/// Kamigawa channel lands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivatedAbilityGenericReductionDef {
    pub ability_index: u8,
    pub per: ActivatedAbilityReductionCountDef,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivatedAbilityReductionCountDef {
    ControlledLegendaryCreatures,
}

/// One alternative mode of a spell, with its own target shape and resolution
/// program. `engine::Decision::ChooseSpellMode` selects the printed index
/// before targeting begins.
pub struct ModeDef {
    pub target_spec: TargetSpec,
    pub effect: fn() -> EffectOp,
}

/// The alternative spell characteristics of an Omen card. The physical
/// card remains one front-face object in every non-stack zone; choosing this
/// definition while casting changes only the spell's cost, card types,
/// targeting, resolution program, and successful stack departure.
pub struct OmenDef {
    pub cost: Cost,
    pub types: &'static [CardType],
    pub target_spec: TargetSpec,
    pub effect: fn() -> EffectOp,
}

/// Bestow's alternative spell characteristics. Form zero remains the
/// ordinary creature spell; this form is an Aura spell with its own X cost
/// and creature target.
pub struct BestowDef {
    pub cost: Cost,
    pub target_spec: TargetSpec,
}

/// Adventure's alternative spell characteristics (Fang Dragon's Forktail
/// Sweep). Form zero remains the ordinary creature spell, castable from hand
/// at its own printed timing; this form is the named instant/sorcery,
/// castable from hand at sorcery/instant speed per its own `types`. Unlike
/// Bestow/Omen, resolving this form does not send the physical card to its
/// normal post-resolution zone: `engine::finish_resolved_stack_item` exiles
/// it and stamps `ObjectStateV4::on_adventure = true` instead, so the
/// creature face may later be cast from exile -- see that flag's doc.
pub struct AdventureDef {
    pub name: &'static str,
    pub cost: Cost,
    pub types: &'static [CardType],
    pub target_spec: TargetSpec,
    pub effect: fn() -> EffectOp,
}

/// A deterministic value sampled while deriving a spell's total generic
/// mana cost. Kept data-driven and card-name-neutral so the same cast-cost
/// path can serve battlefield reducers (Affinity), graveyard reducers
/// (Cryptic Serpent/Tolarian Terror), and turn counters (Deem Inferior)
/// without teaching the engine individual card names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DynamicCountDef {
    /// Count permanents the caster controls that have any listed card type.
    ControllerBattlefieldAnyType(&'static [CardType]),
    /// Count cards in the caster's graveyard that have any listed type.
    ControllerGraveyardAnyType(&'static [CardType]),
    /// Count cards the caster has drawn during the current turn.
    ControllerDrawsThisTurn,
    /// One iff the controller has both a creature with the named subtype
    /// and a creature without it. Of One Mind uses Human.
    ControllerHasCreatureWithAndWithoutSubtype(Subtype),
    /// One iff a chosen spell target is a tapped battlefield creature.
    SpellTargetsTappedCreature,
    /// Count currently controlled permanents with the effective named subtype.
    ControllerBattlefieldSubtype(Subtype),
    /// One iff a currently controlled permanent has the effective named subtype.
    ControllerHasPermanentSubtype(Subtype),
    /// Nonnegative total effective power of the caster's live creatures.
    /// Negative powers contribute before the aggregate is floored at zero.
    ControllerCreatureTotalPower,
    CreaturesAttackedThisTurn,
    /// Cards the caster cycled or discarded this turn (Hollow One).
    /// Appended for the eternal catalog.
    CardsCycledOrDiscardedThisTurnV1,
    /// Count live, effectively creature permanents the caster currently
    /// controls that remain in the native combat attacker's roster. This is
    /// not the declaration/event count and becomes zero after combat ends.
    ControllerAttackingCreatures,
    /// One iff a chosen spell target is a tapped battlefield permanent
    /// (Ride's End). Appended for the eternal catalog.
    SpellTargetsTappedPermanentV1,
    /// One iff there are ten or more creature cards in all graveyards
    /// together (Avatar of Woe). Appended for the eternal catalog.
    TenCreatureCardsInAllGraveyardsV1,
    /// One iff a chosen spell target is a blue spell on the stack (Mystical
    /// Dispute). Appended for the eternal catalog's wave S1c.
    SpellTargetsBlueSpellV1,
}

/// Reduces only the generic portion of a spell's mana cost, flooring at
/// zero. Colored, hybrid, Phyrexian, and X pips are never removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GenericCostReductionDef {
    pub generic_per_count: u8,
    pub count: DynamicCountDef,
}

/// Printed Ward payments supported by the reusable opponent-target trigger.
/// New colored or nonmana costs require their own explicit variant rather
/// than an approximation through generic mana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WardCostDef {
    Generic(u8),
    /// Wardâ€”Collect evidence N (MageZero Standard, Axebane Ferox).
    CollectEvidence(u16),
    /// Wardâ€”Pay N life, printed on the transform back face only
    /// (MageZero Standard, Moonrage Brute).
    BackFacePayLife(u8),
    /// Wardâ€”Discard a card, printed on both faces (MageZero Standard,
    /// Graveyard Trespasser).
    DiscardCard,
    /// Ward on the front face requiring a chosen life payment.
    PayLife(u8),
}

/// Alternate battlefield characteristics for a transforming permanent's
/// back face. The physical card definition and stable card id remain those
/// of the front face; live characteristic queries select this immutable
/// record from `ObjectStateV4::face_index`.
pub struct TransformFaceDef {
    pub name: &'static str,
    pub types: &'static [CardType],
    pub subtypes: &'static [Subtype],
    pub colors: &'static [ManaColor],
    pub power: Option<i16>,
    pub toughness: Option<i16>,
    pub keywords: Keywords,
}

/// Ordered chapter programs for a Saga. Index zero is chapter I. A Saga's
/// final chapter is therefore `chapter_effects.len()`; the engine uses the
/// same definition both to create chapter triggers and to apply the final-
/// chapter state-based action.
pub struct SagaDef {
    pub chapter_effects: &'static [fn() -> EffectOp],
}

/// A non-mana activated ability an Equipment grants to whichever creature it
/// is attached to (Viridian Longbow's "{T}: deal 1 damage to any target").
/// Deliberately narrower than `ActivatedAbilityDef`: a granted ability is
/// always usable at instant speed on the battlefield, has no source-relative
/// target filter beyond `target_spec`, and no per-turn activation cap in this
/// pool, so those fields aren't carried here -- `engine::
/// equipped_granted_activated_ability` fills them in with those fixed
/// defaults when it synthesizes the full `ActivatedAbilityDef` the rest of
/// the activation machinery consumes.
///
/// No `PartialEq`/`Eq`: like `ActivatedAbilityDef`/`ModeDef`/`OmenDef`, this
/// carries a raw `fn() -> EffectOp` pointer, whose equality is not
/// meaningful across codegen units (`unpredictable_function_pointer_
/// comparisons`); nothing in this pool compares two ability definitions for
/// equality, only their individual fields.
#[derive(Debug, Clone, Copy)]
pub struct GrantedActivatedAbilityDef {
    pub cost: &'static [CostComponent],
    pub target_spec: TargetSpec,
    pub effect: fn() -> EffectOp,
}

/// Viridian Longbow's granted ability: "This creature deals 1 damage to any
/// target." Hand-written (not build.rs's `AbilityEffectRecipe` codegen,
/// which only walks `CardDef::activated_abilities`/omen recipes) because
/// this effect belongs to `EquipmentDef::granted_activated_ability`, a
/// separate table keyed by the Equipment's own name rather than the
/// creature that ends up with the ability.
fn longbow_ping() -> EffectOp {
    EffectOp::DealDamage {
        target: TargetRef::Target(0),
        amount: 1,
    }
}

pub(crate) fn fishing_pole_bait() -> EffectOp {
    EffectOp::FishingPoleAddBaitV39
}

/// Reusable static and triggered grants produced by an attached Equipment.
/// The attachment relation itself is incarnation-bound in `state.rs`; this
/// definition contains only printed characteristics and granted abilities.
///
/// No `PartialEq`/`Eq` since `GrantedActivatedAbilityDef` (nested via
/// `granted_activated_ability`) has none -- see that type's doc.
#[derive(Debug, Clone, Copy)]
pub struct EquipmentDef {
    pub power_delta: i16,
    pub toughness_delta: i16,
    /// The power/toughness deltas apply only during the Equipment
    /// controller's turn (Quick-Draw Katana: "During your turn, equipped
    /// creature gets +2/+0"). Keyword grants already split by turn through
    /// `controller_turn_keywords`/`other_turn_keywords`.
    pub pt_controller_turn_only: bool,
    pub add_subtype: Option<Subtype>,
    pub controller_turn_keywords: Keywords,
    pub other_turn_keywords: Keywords,
    pub noncreature_spell_damage_to_each_opponent: u8,
    pub job_select: bool,
    /// A non-mana activated ability the equipped creature gains while this
    /// Equipment is attached to it (Viridian Longbow). `None` for every
    /// other Equipment in the pool.
    pub granted_activated_ability: Option<GrantedActivatedAbilityDef>,
}

impl EquipmentDef {
    /// The power and toughness deltas this Equipment currently grants,
    /// given whether it is its controller's turn.
    pub fn pt_deltas(&self, controller_turn: bool) -> (i16, i16) {
        if self.pt_controller_turn_only && !controller_turn {
            (0, 0)
        } else {
            (self.power_delta, self.toughness_delta)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EntersWithPlusOneCountersDef {
    pub count: i32,
    pub if_kicked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CombatStaticRulesDef {
    pub must_attack_each_combat: bool,
    pub cant_be_blocked_by_subtype: Option<Subtype>,
}

impl CombatStaticRulesDef {
    pub const NONE: Self = Self {
        must_attack_each_combat: false,
        cant_be_blocked_by_subtype: None,
    };
}

/// A genuine pre-entry choice. `None` on CardDef means no such choice and
/// remains distinct from the older land descriptor's excluded color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AsEntersColorChoiceDefV1 {
    AnyWubrg,
}

/// Choose a legal creature type before entry, count the pre-entry controlled
/// creatures of that type for fellowship counters, then grant a current-counter
/// anthem to controlled creatures of that type. No predecessor meaning covers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CreatureTypeEntryDefV1 {
    FellowshipAndChosenTypeAnthem,
    ChosenTypeCreatureSpellOrAbilityMana,
}

/// A printed continuous power/toughness modification using the source's
/// own pre-entry color choice and its current controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChosenColorCreatureBoostDefV1 {
    pub power: i16,
    pub toughness: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum GameOutcomeProtectionDefV1 {
    ControllerCannotLoseAndOpponentsCannotWin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlledCreatureGrantDef {
    pub keywords: Keywords,
    /// WUBRG color bits, evaluated against all source colors.
    pub protection_color_mask: u8,
}

/// Printed damage replacement evaluated from each live source's current controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DamageReplacementDefV1 {
    DoubleControlledSourceToOpponent,
}

/// Token creation and counter placement are distinct replacement events.
/// Counter payments are not effect counter placements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TokenCounterReplacementDefV48 {
    DoubleEffectTokensAndControlledPermanentCounters,
    /// Each OTHER controlled permanent of this subtype enters with one
    /// additional +1/+1 counter per already-controlled permanent of that subtype.
    OtherControlledSubtypeEntry(Subtype),
}

/// One additive, battlefield-only self bonus. The threshold reads the live
/// controller's life against the supported game's `state::STARTING_LIFE`.
/// Multiple satisfied entries all apply; later entries do not replace earlier
/// bonuses. Losing printed abilities suppresses the entire descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct StartingLifeSelfBonusDefV1 {
    pub minimum_above_start: u16,
    pub power: i16,
    pub toughness: i16,
    pub keywords: Keywords,
}

/// Source-dependent hexproof restricts opponents' sources, not all targeting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SourceTypeHexproofDefV1 {
    Instants,
}

pub struct CardDef {
    pub name: &'static str,
    pub capability: CardCapability,
    pub cost: Cost,
    /// A spell-local generic cost reducer evaluated by the shared cast
    /// legality/payment pipeline. `None` for cards without this text.
    pub generic_cost_reduction: Option<GenericCostReductionDef>,
    /// Static Ward cost materialized when an opposing spell or ability
    /// finishes targeting this permanent. `None` means no implemented Ward.
    pub ward_cost: Option<WardCostDef>,
    /// Printed protection applying to this card as a spell, including copies.
    /// It does not protect the permanent's activated or triggered abilities.
    pub spell_cannot_be_countered: bool,
    /// The spell's program reads the amount of mana spent to cast it, so the
    /// cast records it on the stack item (`StackStateV4::mana_spent`).
    pub records_mana_spent: bool,
    /// Printed Equipment behavior shared by attachments, effective
    /// characteristics, cast triggers, and RL continuous-effect projection.
    pub equipment: Option<EquipmentDef>,
    pub types: &'static [CardType],
    /// This card's creature/land/artifact subtypes (105.1's subtype line),
    /// e.g. `[Subtype::Human, Subtype::Shaman]` for Burning-Tree Emissary --
    /// see `Subtype`'s own doc for why this is a fully-enumerated closed set.
    /// Read where a card's *own* effect needs it (Rally at the Hornburg's
    /// `CreatureFilter::ControlledWithSubtype(Subtype::Human)` -- see
    /// `effect.rs`).
    pub subtypes: &'static [Subtype],
    pub supertypes: &'static [Supertype],
    pub power: Option<i16>,
    pub toughness: Option<i16>,
    pub starting_loyalty: Option<u16>,
    /// Applied during every entry before triggers and state-based actions.
    pub enters_with_plus_one_counters: Option<EntersWithPlusOneCountersDef>,
    /// Continuously grants this keyword to controlled creatures with +1/+1 counters.
    pub controlled_counter_keyword: Option<Keywords>,
    /// Printed prohibition on game outcomes, independent of creature keywords.
    pub game_outcome_protection_v1: Option<GameOutcomeProtectionDefV1>,
    /// Immutable continuous grants to every currently controlled creature.
    pub controlled_creature_grant: Option<ControlledCreatureGrantDef>,
    pub is_land: bool,
    pub produces_mana: &'static [ManaColor],
    /// This card's color identity per 105.1/202.2 (the color of mana
    /// symbols in its mana cost) -- empty for a colorless card. The four
    /// Blast cards inspect this through `EffectCond::TargetIsColor` or the
    /// color-filtered target specs. This is deliberately bounded to the
    /// current pool's static colors: XMage's `getColor(game)` also observes
    /// continuous color-changing effects, which this kernel does not yet
    /// model.
    pub colors: &'static [ManaColor],
    pub target_spec: TargetSpec,
    pub keywords: Keywords,
    /// Program run when the spell resolves off the stack. `None` = not
    /// implemented this increment (present in the table, not castable).
    pub spell_effect: fn() -> Option<EffectOp>,
    /// Program run when the card's mana ability is activated. `None` = no
    /// mana ability (or not implemented). This legacy function-pointer form
    /// represents single-color abilities. `mana_ability_choices` below is
    /// authoritative for multi-color permanents.
    pub mana_ability: fn() -> Option<EffectOp>,
    /// `Some` iff this card has an alternative cost you may pay instead of
    /// its mana cost (Fireblast, Snuff Out). Choosing between them is a real
    /// decision (`engine::Decision::ChooseCastMode`) when both are legal;
    /// `AltCostDef::condition` gates whether the alternative is legal at all.
    pub alt_cost: Option<AltCostDef>,
    /// `Some` iff this card has Kicker (`KickerAbility`): an optional
    /// additional cost you may pay as you cast it, stamped onto the spell's
    /// own `state::StackItem::kicked` once paid (`engine::finalize_cast`)
    /// and carried from there into its resolution/ETB context so a later
    /// triggered ability can check `EffectCond::WasKicked`. Only Goblin
    /// Bushwhacker's `Kicker {R}` this increment. Unlike
    /// `additional_cost` (mandatory) or `alt_cost` (replaces the printed
    /// cost), this is paid *in addition to* whichever of those two costs
    /// this cast otherwise settles on -- see `engine::Decision::
    /// ChooseKicker`/`mana::can_pay_combined`.
    pub kicker_cost: Option<Cost>,
    /// `Some` iff this card has a mandatory additional cost paid on top of
    /// its mana cost (Grab the Prize's discard).
    pub additional_cost: Option<&'static [CostComponent]>,
    /// `Some` iff this card can be cast from the graveyard for its
    /// flashback cost (Faithless Looting, Lava Dart, Deep Analysis).
    pub flashback: Option<FlashbackDef>,
    pub activated_abilities: &'static [ActivatedAbilityDef],
    /// `Some` iff this card can be Plotted (`PlotAbility`): exiled from
    /// hand for this cost at sorcery speed, then castable for free (any
    /// later turn, still sorcery speed) -- `engine::plot_action_candidates`/
    /// `engine::is_plotted_castable_now`. Only Highway Robbery in this pool.
    pub plot_cost: Option<Cost>,
    /// `Some` iff this card has Madness (`MadnessAbility`): whenever it
    /// would be discarded, it's exiled instead, and its owner may cast it
    /// for this cost rather than putting it into the graveyard --
    /// `engine::PendingMadness`/`Decision::ChooseMadnessCast`. Only Fiery
    /// Temper in this pool.
    pub madness_cost: Option<Cost>,
    /// `Some` iff this spell is modal with a second mode (the Blast cards'
    /// destroy mode) -- see `ModeDef`'s doc.
    pub mode2: Option<ModeDef>,
    /// Optional third printed mode. Piracy Charm is the first consumer.
    pub mode3: Option<ModeDef>,
    /// Additional printed mode combinations, starting at index 3.
    pub additional_modes: &'static [ModeDef],
    /// Replaces the target specification when the kicker is paid.
    pub kicked_target_spec: Option<TargetSpec>,
    /// A permanent token (`cards_v1.json`'s own `is_token`, e.g. Blood),
    /// never itself a deck card -- read by `trigger::sba_fixed_point` for
    /// 111.8/704.5d ("if a token is in a zone other than the battlefield,
    /// it ceases to exist -- this is a state-based action"). Only `Blood
    /// Token` this increment.
    pub is_token: bool,
    /// `Some` iff this card can be cast from its owner's graveyard for an
    /// escape cost. Appended independently from `flashback` because the two
    /// mechanics have different stack-departure contracts.
    pub escape: Option<EscapeDef>,
    /// Exact colors available from this permanent's repeatable tap-for-mana
    /// abilities. This is deliberately distinct from `produces_mana`, which
    /// also includes one-shot production such as Burning-Tree Emissary's ETB
    /// trigger. Appended to preserve prior generated field identities.
    pub mana_ability_choices: &'static [ManaColor],
    /// Whether this permanent enters the battlefield tapped. The shared
    /// zone-change commit path enforces this for every battlefield entry.
    pub enters_battlefield_tapped: bool,
    /// A single printed mana ability whose rules are not exactly "tap this:
    /// add one of the selected color." `None` preserves the legacy automatic
    /// payment path for basics, artifact lands, bridges, and ordinary mana
    /// creatures.
    pub mana_ability_def: Option<ManaAbilityDef>,
    /// Minimum number of creatures required to block this attacker once it
    /// is blocked. Zero and one both mean the ordinary one-or-more rule;
    /// Troll of Khazad-dum is the first value above one (three).
    pub minimum_blockers: u8,
    /// Alternative Omen spell characteristics, if any. Appended so all
    /// pre-existing generated `CardDef` field identities stay fixed.
    pub omen: Option<OmenDef>,
    /// Printed mana value from the registry. This remains constant even when
    /// Affinity or another reducer changes the amount actually paid.
    pub mana_value: u16,
    /// True iff the primary printed mana ability can add the color stored in
    /// `ObjectStateV4::chosen_color` in addition to its fixed choices.
    pub mana_ability_includes_chosen_color: bool,
    /// An as-this-enters choice excluding the named color. The engine stages
    /// the choice before the permanent moves to the battlefield.
    pub as_enters_choose_color_other_than: Option<ManaColor>,
    /// Additional printed mana abilities with costs richer than the primary
    /// legacy tap-for-one shape. Appended so all earlier CardDef fields and
    /// generated bindings retain their identities.
    pub additional_mana_abilities: &'static [AdditionalManaAbilityDef],
    /// Public copiable object name when it differs from the registry's
    /// unique lookup label. Embalm tokens copy the source card's name while
    /// retaining a distinct generated definition id.
    pub object_name: &'static str,
    /// A conditional replacement for unconditional tapped entry. `None`
    /// preserves the existing `enters_battlefield_tapped` behavior.
    pub enters_battlefield_tapped_unless: Option<EntersBattlefieldTappedUnlessDef>,
    /// A permanent spell that enters attached uses this definition both for
    /// attachment state-based actions and for continuous host restrictions.
    /// Appended so every existing generated field identity remains fixed.
    pub attachment: Option<AttachmentDef>,
    /// Alternate battlefield face, if this card can transform. Appended so
    /// all existing generated field identities remain fixed.
    pub transform_face: Option<TransformFaceDef>,
    /// Ordered Saga chapter programs. Appended independently from subtype
    /// metadata because not every card with a printed Saga subtype is
    /// necessarily executable.
    pub saga: Option<SagaDef>,
    /// Optional cast-time additional cost, if any. Appended so all existing
    /// generated field identities remain fixed.
    pub optional_additional_cost: Option<OptionalAdditionalCostDef>,
    /// True iff the object has Changeling and therefore every creature type
    /// in the closed subtype registry. Appended independently from ordinary
    /// printed subtypes so Shapeshifter remains visible as printed metadata.
    pub changeling: bool,
    /// Alternative Bestow spell characteristics. Appended so every earlier
    /// generated field identity remains stable.
    pub bestow: Option<BestowDef>,
    /// True iff this spell has Delve (702.65): each card its controller
    /// exiles from their own graveyard while casting it pays for {1} of its
    /// generic cost, up to the printed generic amount. Only Gurmag Angler
    /// this increment. Appended so every earlier generated field identity
    /// remains stable; see `mana::delve_payment_plan` for the payment-time
    /// mechanics and `build.rs`'s `delve_for` for the source table.
    pub delve: bool,
    /// Alternative Adventure spell characteristics, if any. Appended so
    /// every earlier generated field identity remains stable; see
    /// `AdventureDef`'s doc and `build.rs`'s `adventure_for` for the source
    /// table.
    pub adventure: Option<AdventureDef>,
    /// True iff this permanent can't be blocked by creatures controlled by
    /// whoever currently holds the monarchy (Azure Fleet Admiral). Read by
    /// `engine::legal_blockers_for`. Appended so every earlier generated
    /// field identity remains stable.
    pub cant_be_blocked_by_monarchs_creatures: bool,
    /// Amount added by the primary simple tap. `None` means one mana.
    ///
    /// Deliberately distinct from `mana_ability_def`: a card with a rich
    /// `ManaAbilityDef` is excluded from `is_automatic_payment_mana_source`
    /// and can only be used through an explicit activation action, which for
    /// twelve of Urzatron's lands would change the whole deck's action
    /// surface. A conditional yield instead stays on the automatic payment
    /// path, where `mana::gather_sources` samples it into
    /// `mana::ManaSource::yield_per_tap`. Appended so every earlier
    /// generated field identity remains stable.
    pub conditional_tap_yield: Option<DynamicValueDef>,
    /// Controller-relative untapped-entry condition (fastlands, slowlands,
    /// Starting Town). `None` for every other card. Appended so every
    /// earlier generated field identity remains stable.
    pub enters_tapped_unless_controller: Option<EntersTappedUnlessControllerDef>,
    /// Activation conditions for `additional_mana_abilities`, by index.
    /// Empty, or one entry per additional ability.
    pub additional_mana_ability_conditions: &'static [Option<ManaAbilityConditionDef>],
    /// Tap-for-one mana abilities whose mana is restricted to certain
    /// spells; see `RestrictedManaAbilityDef`.
    pub restricted_mana_abilities: &'static [RestrictedManaAbilityDef],
    /// What this permanent becomes when one of its abilities animates it.
    pub animation: Option<AnimationDef>,
    /// Generic-cost reducers for printed activated abilities.
    pub activated_ability_generic_reductions: &'static [ActivatedAbilityGenericReductionDef],
    /// Printed combat rules, active only on the live front-face creature.
    pub combat_static_rules: CombatStaticRulesDef,
    pub as_enters_color_choice_v1: Option<AsEntersColorChoiceDefV1>,
    pub chosen_color_creature_boost_v1: Option<ChosenColorCreatureBoostDefV1>,
    pub damage_replacement_v1: Option<DamageReplacementDefV1>,
    pub token_counter_replacement_v48: Option<TokenCounterReplacementDefV48>,
    /// Empty adds no catalog identity token and preserves all prior recipes.
    pub starting_life_self_bonuses_v1: &'static [StartingLifeSelfBonusDefV1],
    pub source_type_hexproof_v1: Option<SourceTypeHexproofDefV1>,
    /// Definition-owned controlled, other, nontoken death recipe. Absent
    /// descriptors preserve predecessor trigger and catalog identities.
    pub other_controlled_nontoken_death_v1: Option<OtherControlledNontokenDeathDefV1>,
    /// Distinct native type-entry and fellowship anthem descriptor. Earlier
    /// complete printing/meaning shapes explicitly refuse a present value.
    pub creature_type_entry_v1: Option<CreatureTypeEntryDefV1>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OtherControlledNontokenDeathDefV1 {
    MayRevealCreatureToHandRandomBottom,
}

impl CardDef {
    /// The reserved C key distinguishes a two-face land choice from the Gates'
    /// four-color prompts. It is never an option or an ability of a Pathway.
    pub(crate) fn land_play_choice_key(&self) -> Option<ManaColor> {
        #[cfg(feature = "popular-202612-fixtures")]
        if crate::popular_w05_v1::is_pathway(self) {
            return Some(ManaColor::C);
        }
        self.as_enters_choose_color_other_than
            .filter(|&color| color != ManaColor::C)
    }

    /// Printed alternative spell form selected by the shared Omen/Adventure
    /// cast method. Other alternative costs (including Bestow) retain the
    /// ordinary printed mana value and must not use this definition.
    pub fn omen_spell_form(&self) -> Option<(Cost, &'static [CardType])> {
        self.adventure
            .as_ref()
            .map(|form| (form.cost, form.types))
            .or_else(|| self.omen.as_ref().map(|form| (form.cost, form.types)))
    }

    pub fn has_type(&self, t: CardType) -> bool {
        self.types.contains(&t)
    }

    pub fn types_for_face(&self, face_index: u8) -> &'static [CardType] {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.types;
            }
        }
        self.types
    }

    pub fn subtypes_for_face(&self, face_index: u8) -> &'static [Subtype] {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.subtypes;
            }
        }
        self.subtypes
    }

    pub fn colors_for_face(&self, face_index: u8) -> &'static [ManaColor] {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.colors;
            }
        }
        self.colors
    }

    pub fn power_for_face(&self, face_index: u8) -> Option<i16> {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.power;
            }
        }
        self.power
    }

    pub fn toughness_for_face(&self, face_index: u8) -> Option<i16> {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.toughness;
            }
        }
        self.toughness
    }

    pub fn keywords_for_face(&self, face_index: u8) -> Keywords {
        if face_index == 1 {
            if let Some(face) = &self.transform_face {
                return face.keywords;
            }
        }
        self.keywords
    }

    pub fn printed_mode_target(&self, mode: u8, kicked: bool) -> Option<TargetSpec> {
        if kicked && self.kicked_target_spec.is_some() {
            return self.kicked_target_spec;
        }
        match mode {
            0 => Some(self.target_spec),
            1 => self.mode2.as_ref().map(|m| m.target_spec),
            2 => self.mode3.as_ref().map(|m| m.target_spec),
            _ => self
                .additional_modes
                .get(usize::from(mode) - 3)
                .map(|m| m.target_spec),
        }
    }
    pub fn printed_mode_effect(&self, mode: u8) -> Option<EffectOp> {
        match mode {
            0 => (self.spell_effect)(),
            1 => self.mode2.as_ref().map(|m| (m.effect)()),
            2 => self.mode3.as_ref().map(|m| (m.effect)()),
            _ => self
                .additional_modes
                .get(usize::from(mode) - 3)
                .map(|m| (m.effect)()),
        }
    }

    pub fn is_castable(&self) -> bool {
        self.is_executable() && !self.is_land && !self.is_token
    }

    pub const fn is_executable(&self) -> bool {
        self.capability.is_executable()
    }

    pub const fn has_full_support(&self) -> bool {
        self.capability.is_fully_supported()
    }

    pub fn mana_ability_program(&self) -> Option<EffectOp> {
        (self.is_executable() && self.mana_ability_choices.len() == 1)
            .then(|| (self.mana_ability)())
            .flatten()
    }

    pub fn has_mana_ability(&self) -> bool {
        self.is_executable()
            && (!self.mana_ability_choices.is_empty()
                || self.mana_ability_includes_chosen_color
                || !self.additional_mana_abilities.is_empty()
                || !self.restricted_mana_abilities.is_empty()
                || self.missing_mana_color_v1().is_some())
    }

    /// {C} for the Eldrazi Scion token, whose row names no color for "Sacrifice
    /// this token: Add {C}" (#1651). Its fields identify it. Every other row
    /// without a color still makes nothing. This goes when the row is
    /// corrected.
    pub(crate) fn missing_mana_color_v1(&self) -> Option<ManaColor> {
        let ability = self.mana_ability_def?;
        (self.mana_ability_choices.is_empty()
            && !self.mana_ability_includes_chosen_color
            && self.produces_mana.is_empty()
            && matches!(
                ability,
                ManaAbilityDef {
                    cost: ManaAbilityCostDef::SacrificeSelf,
                    amount: ManaAbilityAmountDef::Fixed(1),
                    controller_damage: 0,
                    max_activations_per_turn: None,
                }
            )
            && self.is_token
            && self.subtypes.contains(&Subtype::Scion))
        .then_some(ManaColor::C)
    }

    /// Automatic spell-cost payment may only tap sources whose entire printed
    /// mana ability is the legacy tap-and-add-one program. Richer abilities
    /// remain fully playable through explicit mana actions, preventing the
    /// solver from silently skipping sacrifice, damage, counter, or object
    /// costs.
    pub fn is_automatic_payment_mana_source(&self) -> bool {
        self.is_executable()
            && !self.mana_ability_choices.is_empty()
            && self.mana_ability_def.is_none()
    }

    /// Non-allocating core of [`Self::primary_mana_ability_choices`]. Writes
    /// into `out` instead of returning an owned `Vec`, for hot paths (such as
    /// flat-action validation) that must not touch the heap. `out` is
    /// appended to, not cleared, so a fresh `ManaColorSetV1` is expected.
    pub(crate) fn primary_mana_ability_choices_into(
        &self,
        chosen_color: Option<ManaColor>,
        out: &mut ManaColorSetV1,
    ) {
        #[cfg(feature = "popular-202612-fixtures")]
        if crate::popular_w05_v1::is_pathway(self) {
            // Definition-only consumers see both faces. A live source always
            // supplies the selector for its actual battlefield face.
            if let Some(color) = chosen_color {
                if self.mana_ability_choices.contains(&color) {
                    out.push(color);
                }
                return;
            }
        }
        for &color in self.mana_ability_choices {
            out.push(color);
        }
        if let Some(color) = self.missing_mana_color_v1() {
            out.push(color);
        }
        if self.mana_ability_includes_chosen_color {
            if let Some(color) = chosen_color {
                if !out.contains(color) {
                    out.push(color);
                }
            }
        }
    }

    /// Exact colors the primary printed mana ability can currently produce.
    /// Chosen-color lands remain fail closed until their entry choice has
    /// populated the incarnation-local object state.
    pub fn primary_mana_ability_choices(&self, chosen_color: Option<ManaColor>) -> Vec<ManaColor> {
        let mut choices = ManaColorSetV1::new();
        self.primary_mana_ability_choices_into(chosen_color, &mut choices);
        choices.as_slice().to_vec()
    }

    /// Every currently legal color across all printed mana abilities.
    pub fn all_mana_ability_choices(&self, chosen_color: Option<ManaColor>) -> Vec<ManaColor> {
        let mut choices = self.primary_mana_ability_choices(chosen_color);
        for additional in self.additional_mana_abilities {
            for &color in additional.colors {
                if !choices.contains(&color) {
                    choices.push(color);
                }
            }
        }
        choices
    }

    /// Stable printed-ability index used by per-turn limits and public
    /// provenance. A rich definition represents one printed ability even when
    /// that ability offers several colors; legacy dual lands retain one index
    /// per separately printed color ability.
    pub fn mana_ability_index(
        &self,
        choice: ManaColor,
        chosen_color: Option<ManaColor>,
    ) -> Option<u16> {
        let primary = self.primary_mana_ability_choices(chosen_color);
        if let Some(choice_index) = primary.iter().position(|candidate| *candidate == choice) {
            return Some(
                if self.mana_ability_def.is_some() || self.mana_ability_includes_chosen_color {
                    0
                } else {
                    u16::try_from(choice_index).ok()?
                },
            );
        }
        let primary_ability_count =
            if self.mana_ability_def.is_some() || self.mana_ability_includes_chosen_color {
                u16::from(!primary.is_empty())
            } else {
                u16::try_from(primary.len()).ok()?
            };
        let mut found = None;
        for (index, additional) in self.additional_mana_abilities.iter().enumerate() {
            if additional.colors.contains(&choice) {
                if found.is_some() {
                    return None;
                }
                found = Some(primary_ability_count + u16::try_from(index).ok()?);
            }
        }
        found
    }

    /// Builds the exact tap-and-add program for one printed mana ability.
    /// A dual land has two legal programs, each adding exactly one mana.
    pub fn mana_ability_program_for(
        &self,
        choice: ManaColor,
        chosen_color: Option<ManaColor>,
    ) -> Option<EffectOp> {
        (self.is_executable()
            && self.mana_ability_def.is_none()
            && self
                .primary_mana_ability_choices(chosen_color)
                .contains(&choice))
        .then(|| {
            // Sample the planner's yield at resolution. A chosen tap can
            // add zero even though the planner skips that ability.
            let add = match self.conditional_tap_yield {
                Some(amount) => EffectOp::AddManaDynamic {
                    player: PlayerRef::Controller,
                    color: choice,
                    amount,
                },
                None => EffectOp::AddMana {
                    player: PlayerRef::Controller,
                    colors: vec![choice],
                },
            };
            EffectOp::Sequence(vec![
                EffectOp::TapObject {
                    object: ObjectRef::ThisSource,
                },
                add,
            ])
        })
    }

    pub const fn is_playable_land(&self) -> bool {
        self.is_land && self.is_executable()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeckPreflightError {
    UnknownCardDefinition {
        index: usize,
        card_def: u16,
    },
    TokenInDeck {
        index: usize,
        card_def: u16,
        name: &'static str,
    },
    NotFullySupported {
        index: usize,
        card_def: u16,
        name: &'static str,
        capability: CardCapability,
    },
    RequiresNativeOpening {
        index: usize,
        card_def: u16,
        name: &'static str,
    },
    RequiresOrderedGraveyardOwnerV1 {
        index: usize,
        card_def: u16,
        name: &'static str,
    },
}

impl fmt::Display for DeckPreflightError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DeckPreflightError::UnknownCardDefinition { index, card_def } => {
                write!(f, "deck card {index} references unknown definition {card_def}")
            }
            DeckPreflightError::TokenInDeck {
                index,
                card_def,
                name,
            } => write!(
                f,
                "deck card {index} ({name}, definition {card_def}) is a token and cannot be a deck entry"
            ),
            DeckPreflightError::NotFullySupported {
                index,
                card_def,
                name,
                capability,
            } => write!(
                f,
                "deck card {index} ({name}, definition {card_def}) is not fully supported: {capability:?}"
            ),
            DeckPreflightError::RequiresNativeOpening {
                index,
                card_def,
                name,
            } => write!(
                f,
                "deck card {index} ({name}, definition {card_def}) requires the native opening profile"
            ),
            DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
                index,
                card_def,
                name,
            } => write!(
                f,
                "deck card {index} ({name}, definition {card_def}) requires the ordered graveyard owner"
            ),
        }
    }
}

impl std::error::Error for DeckPreflightError {}

/// Admits explicitly `Full` printings to ordinary environment construction.
/// Printings requiring the native opening owner or the ordered graveyard owner
/// use their separate registrations.
pub fn preflight_fully_supported_deck(card_defs: &[u16]) -> Result<(), DeckPreflightError> {
    for (index, &card_def) in card_defs.iter().enumerate() {
        let Some(def) = CARD_DEFS.get(card_def as usize) else {
            return Err(DeckPreflightError::UnknownCardDefinition { index, card_def });
        };
        if def.is_token {
            return Err(DeckPreflightError::TokenInDeck {
                index,
                card_def,
                name: def.name,
            });
        }
        if !def.has_full_support() {
            return Err(DeckPreflightError::NotFullySupported {
                index,
                card_def,
                name: def.name,
                capability: def.capability,
            });
        }
        if crate::eternal_opening_v1::requires_native_opening(def) {
            return Err(DeckPreflightError::RequiresNativeOpening {
                index,
                card_def,
                name: def.name,
            });
        }
        if crate::full_text_v1::owns_definition(def) {
            return Err(DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
                index,
                card_def,
                name: def.name,
            });
        }
    }
    Ok(())
}

/// Refuses cards outside the game that require the ordered graveyard owner,
/// and checks nothing else so existing outside-the-game inputs are unchanged.
pub fn preflight_outside_the_game(card_defs: &[u16]) -> Result<(), DeckPreflightError> {
    for (index, &card_def) in card_defs.iter().enumerate() {
        let Some(def) = CARD_DEFS.get(card_def as usize) else {
            continue;
        };
        if crate::full_text_v1::owns_definition(def) {
            return Err(DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
                index,
                card_def,
                name: def.name,
            });
        }
    }
    Ok(())
}

pub fn no_effect() -> Option<EffectOp> {
    None
}

include!(concat!(env!("OUT_DIR"), "/card_defs.rs"));

// All earlier catalogs keep their exact canonical lookup for deck rows.
#[cfg(not(feature = "popular-202612-fixtures"))]
pub(crate) use self::card_id_by_name as imported_deck_card_id;

#[cfg(all(test, feature = "eternal-fixtures"))]
#[path = "kindred_v1_tests.rs"]
mod kindred_v1_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effect::{EffectCond, ObjectRef, PlayerRef, TargetRef};
    use crate::state::Zone;

    #[test]
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    fn creature_type_choice_ids_preserve_pauper_and_foundations_profiles() {
        // Preserve the ordered lists from ddff546a, with Elder appended to
        // Foundations by v68, Ooze149, then Scout, Devil and Avatar in this candidate.
        // These also define the changeling subtype
        // projection and creature-type choice surface in these profiles.
        let expected: &[u16] = &[
            0, 2, 3, 5, 6, 7, 8, 9, 10, 11, 13, 14, 18, 19, 20, 21, 22, 24, 25, 26, 27, 29, 30, 31,
            32, 33, 35, 36, 37, 38, 39, 41, 42, 43, 44, 45, 46, 48, 49, 50, 51, 52, 53, 54, 55, 56,
            57, 58, 59, 60, 63, 64, 65, 66, 67, 70, 72, 73,
        ];
        let mut expected = expected.to_vec();
        if cfg!(feature = "limited-fdn-fixtures") {
            expected.extend_from_slice(&[
                79, 80, 81, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94, 95, 96, 97, 98, 99,
                100, 101, 102, 103, 104, 119, 124, 125, 126, 127, 109, 149,
            ]);
            expected.extend_from_slice(&[
                Subtype::Scout.stable_id(),
                Subtype::Devil.stable_id(),
                Subtype::Avatar.stable_id(),
                Subtype::Drake.stable_id(),
                Subtype::Phoenix.stable_id(),
            ]);
        }
        assert_eq!(
            Subtype::CREATURE_TYPES
                .iter()
                .map(|value| value.stable_id())
                .collect::<Vec<_>>(),
            expected
        );
        #[cfg(feature = "limited-fdn-fixtures")]
        {
            let changeling = crate::state::ObjectStateV4::from_card_def(
                card_id_by_name("Masked Vandal").expect("genuine changeling printing"),
            );
            assert!(changeling
                .effective_subtype_ids
                .contains(&Subtype::Phoenix.stable_id()));
            assert!(changeling
                .effective_subtype_ids
                .contains(&Subtype::Drake.stable_id()));
        }
    }

    #[test]
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    fn card_defs_len_matches_pool() {
        // Hero Token remains id 159 and Clue Token remains id 160. Skeleton
        // Token is appended as id 161 without renumbering earlier ids.
        // Terminate, Ancient Grudge, Artful Dodge, Abandon Attachments, and
        // Acorn Harvest are appended as ids 162-166 and Squirrel Token as
        // id 167, again without renumbering earlier ids. Suffocating Fumes,
        // Arms of Hadar, Smash to Smithereens, and Raze are appended as ids
        // 168-171, again without renumbering earlier ids. Snuff Out,
        // Contaminated Aquifer, Ice Tunnel, Kessig Flamebreather, Gixian
        // Infiltrator, Webweaver Changeling, and Glint Hawk are appended as
        // ids 172-178, again without renumbering earlier ids. Delver of
        // Secrets is appended as id 179, again without renumbering earlier
        // ids. Gurmag Angler and Viridian Longbow are appended as ids
        // 180-181. Fang Dragon and Azure Fleet Admiral are appended as ids
        // 182-183, again without renumbering earlier ids. Urza's Tower,
        // Urza's Power Plant, and Urza's Mine are appended as ids 184-186
        // (pauper meta wave 2 Task 2), again without renumbering earlier
        // ids. Bojuka Bog, Conduit Pylons, Expedition Map, Bonder's
        // Ornament, and Barrels of Blasting Jelly are appended as ids
        // 187-191 (pauper meta wave 2 Task 3), again without renumbering
        // earlier ids.
        // The `limited-fdn-fixtures` feature appends six FDN fixture
        // definitions as ids 192-197 after every Pauper definition; later FDN
        // batches append through id 472 (Partial Replication and Midnight Snack, Hatcher and full Drake token, Partial Quandary, Spinner, Phoenix, Elenda, Full Ravenous and Fake, Hunters, Eaten Alive, Panda, Ajani Cat Token, Twinflame, Fish Token, Fishing Pole, Akroma, Herald,
        // Inspiration, Banner, Kellan, Soulstone, Zul, Krenko, Crystal, Fiery, Strongbox, Arahbo, Garruk, Gourmand, Stromkirk, Banishing,
        // Temporal, Bloom, Gutless, Gorehorn and Librarian; earlier ids persist).
        // Seven Full candidates retain ids 444-448 and 450-451; five unaccepted Full candidates retain ids 452-456,
        // followed by Partial registrations through Kaito and Ninja Token at 495.
        assert_eq!(
            CARD_DEFS.len(),
            if cfg!(feature = "limited-fdn-fixtures") {
                496
            } else {
                192
            }
        );
        #[cfg(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        {
            let fake = card_id_by_name("Fake Your Own Death").unwrap();
            assert_eq!(fake, 442);
            assert_eq!(card_id_by_name("Elenda, Saint of Dusk"), Some(444));
            assert_eq!(card_id_by_name("Flamewake Phoenix"), Some(445));
            assert_eq!(
                CARD_DEFS[usize::from(fake)].capability,
                CardCapability::Full
            );
            assert_eq!(card_id_by_name("Krenko, Mob Boss"), Some(426));
            assert_eq!(card_id_by_name("Zul Ashur, Lich Lord"), Some(427));
            assert_eq!(card_id_by_name("Soulstone Sanctuary"), Some(428));
            assert_eq!(card_id_by_name("Kellan, Planar Trailblazer"), Some(429));
            assert_eq!(card_id_by_name("Heraldic Banner"), Some(430));
            assert_eq!(card_id_by_name("Inspiration from Beyond"), Some(431));
            assert_eq!(card_id_by_name("Herald of Eternal Dawn"), Some(432));
            assert_eq!(card_id_by_name("Akroma's Memorial"), Some(433));
            assert_eq!(card_id_by_name("Fishing Pole"), Some(434));
            assert_eq!(card_id_by_name("Fish Token"), Some(435));
            assert_eq!(card_id_by_name("Twinflame Tyrant"), Some(436));
            assert_eq!(card_id_by_name("Ajani Cat Token"), Some(437));
            assert_eq!(card_id_by_name("Ajani, Caller of the Pride"), Some(215));
            assert_eq!(CARD_DEFS[215].capability, CardCapability::Full);
            assert_eq!(card_id_by_name("Fake Your Own Death"), Some(442));
            assert_eq!(card_id_by_name("Ravenous Amulet"), Some(443));
            assert_eq!(card_id_by_name("Spinner of Souls"), Some(446));
            assert_eq!(card_id_by_name("Painful Quandary"), Some(447));
            assert_eq!(card_id_by_name("Drake Hatcher"), Some(448));
            assert_eq!(card_id_by_name("Drake Token"), Some(449));
            assert_eq!(card_id_by_name("Bloodthirsty Conqueror"), Some(450));
            assert_eq!(card_id_by_name("Doubling Season"), Some(451));
            assert_eq!(CARD_DEFS[449].capability, CardCapability::Full);
        }
    }

    #[test]
    #[cfg(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    fn raid_entry_definitions_append_after_paladin_skyknight_and_sire() {
        for (name, id, mana_value, power, toughness) in [
            ("Inspiring Paladin", 387, 3, 3, 3),
            ("Skyknight Squire", 388, 2, 1, 1),
            ("Sire of Seven Deaths", 389, 7, 7, 7),
            ("Skyship Buccaneer", 390, 5, 4, 3),
            ("Goblin Boarders", 391, 3, 3, 2),
        ] {
            assert_eq!(card_id_by_name(name), Some(id));
            let definition = &CARD_DEFS[id as usize];
            assert_eq!(definition.capability, CardCapability::Full);
            assert_eq!(
                (
                    definition.mana_value,
                    definition.power,
                    definition.toughness
                ),
                (mana_value, Some(power), Some(toughness))
            );
            assert!(definition.is_executable());
        }
        assert!(CARD_DEFS[390].keywords.has(Keywords::FLYING));
        assert_eq!(crate::trigger::triggers_for(390).len(), 1);
        assert!(crate::trigger::triggers_for(391).is_empty());
        assert_eq!(card_id_by_name("Gorehorn Raider"), Some(412));
        assert_eq!(card_id_by_name("Gutless Plunderer"), Some(413));
        assert_eq!(card_id_by_name("Arahbo, the First Fang"), Some(422));
        assert_eq!(card_id_by_name("Strongbox Raider"), Some(423));
        assert_eq!(card_id_by_name("Fiery Annihilation"), Some(424));
        assert_eq!(card_id_by_name("Crystal Barricade"), Some(425));
    }

    #[test]
    fn target_spec_variants_are_append_only() {
        let stable_ordinals = [
            (TargetSpec::None, 0),
            (TargetSpec::AnyTarget, 1),
            (TargetSpec::PlayerThenTheirCreature, 2),
            (TargetSpec::AnySpellOnStack, 3),
            (TargetSpec::InstantSpellOnStack, 4),
            (TargetSpec::BlueSpellOnStack, 5),
            (TargetSpec::AnyPermanent, 6),
            (TargetSpec::BluePermanent, 7),
            (TargetSpec::AnyPlayer, 8),
            (TargetSpec::RedSpellOnStack, 9),
            (TargetSpec::RedPermanent, 10),
            (TargetSpec::NonlandPermanent, 11),
            (TargetSpec::Creature, 12),
            (TargetSpec::NonlegendaryCreature, 13),
            (TargetSpec::ArtifactOrEnchantmentSpellOnStack, 14),
            (TargetSpec::SorcerySpellOnStack, 15),
            (TargetSpec::NoncreatureSpellOnStack, 16),
            (TargetSpec::ArtifactSpellOnStack, 17),
            (TargetSpec::ArtifactPermanent, 18),
            (TargetSpec::CreatureOrLandCardInGraveyard, 19),
            (TargetSpec::ControlledCreature, 20),
            (TargetSpec::UpToTwoCreatureCardsInOwnGraveyard, 21),
            (TargetSpec::UpToTwoCreatures, 22),
            (TargetSpec::ExactlyTwoArtifactPermanents, 23),
            (TargetSpec::EnchantmentPermanent, 24),
            (TargetSpec::UpToTwoPlayers, 25),
            (TargetSpec::CreatureCardInOwnGraveyard, 26),
            (TargetSpec::TargetOpponent, 27),
            (TargetSpec::OpponentControlledCreature, 28),
            (
                TargetSpec::SpellManaValueAtMostControlledSubtypes {
                    first: Subtype::Faerie,
                    second: Some(Subtype::FaerieAllCaps),
                },
                29,
            ),
            (TargetSpec::UpToTwoCardsInGraveyards, 30),
            (TargetSpec::CreatureOtherThanSource, 31),
            (TargetSpec::UpToOneTappedCreature, 32),
            (TargetSpec::NoncreatureArtifactPermanent, 33),
            (TargetSpec::Land, 34),
            (TargetSpec::OpponentArtifactOrEnchantmentPermanent, 35),
            (TargetSpec::NonblackCreature, 36),
            (TargetSpec::ArtifactOrEnchantmentPermanent, 37),
            (TargetSpec::ControlledCreatureThenOpponentCreature, 38),
            (
                TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker,
                39,
            ),
            (TargetSpec::AttackingOrBlockingCreature, 40),
            (TargetSpec::CreatureOrPlaneswalker, 42),
            (TargetSpec::ArtifactEnchantmentOrFlyingCreature, 43),
            (
                TargetSpec::ArtifactEnchantmentOrCreaturePowerAtLeastFour,
                44,
            ),
            (TargetSpec::OpponentNonlandPermanent, 45),
            (TargetSpec::CreatureSpellOnStack, 46),
            (TargetSpec::NonOutlawCreature, 47),
            (TargetSpec::CreatureToughnessAtLeastFour, 48),
            (TargetSpec::CreatureEnchantmentOrPlaneswalker, 49),
            (TargetSpec::AnotherControlledCreature, 52),
            (
                TargetSpec::ControlledCreatureWithSubtype(Subtype::Mouse),
                53,
            ),
            (TargetSpec::UpToOneCardInGraveyards, 54),
            (
                TargetSpec::AttackingCreatureWithSubtype(Subtype::AssemblyWorker),
                55,
            ),
            (
                TargetSpec::ControlledPermanentWithAnySubtype([
                    Subtype::Lizard,
                    Subtype::Mouse,
                    Subtype::Otter,
                    Subtype::Raccoon,
                ]),
                56,
            ),
            (TargetSpec::PermanentCardInOwnGraveyard, 57),
            (TargetSpec::UpToOneOtherControlledPermanent, 58),
            (TargetSpec::UpToTwoOtherControlledCreatures, 59),
            (TargetSpec::CounterDistribution, 70),
            (TargetSpec::ControlledNoncreatureArtifactPermanent, 71),
            (TargetSpec::CreatureWithStunCounter, 72),
            (TargetSpec::UpToOneStackAbility, 73),
            (TargetSpec::ArtifactOrEnchantmentThenPlayer, 74),
            (TargetSpec::AttackingCreature, 61),
            (TargetSpec::TwoCreaturesWithDifferentControllers, 62),
            (TargetSpec::KickerControlledCreatures, 63),
            (TargetSpec::CreatureThenUpToOneAttachedEquipment, 64),
        ];
        for (target_spec, ordinal) in stable_ordinals {
            assert_eq!(target_spec.stable_id(), ordinal);
        }
        assert_eq!(
            serde_json::to_string(&TargetSpec::CreatureOrLandCardInGraveyard).unwrap(),
            "\"CreatureOrLandCardInGraveyard\""
        );
        assert_eq!(
            serde_json::from_str::<TargetSpec>("\"CreatureOrLandCardInGraveyard\"").unwrap(),
            TargetSpec::CreatureOrLandCardInGraveyard
        );
    }

    #[test]
    #[cfg(not(feature = "limited-fdn-fixtures"))]
    fn card_db_hash_v34_is_frozen() {
        // Version 34 folds in `conditional_tap_yield`, the board-dependent
        // per-tap mana amount carried by the three Urza lands, appended
        // after `cant_be_blocked_by_monarchs_creatures` without renumbering
        // prior definitions. Version 33 folded in Fang Dragon's Adventure
        // characteristics/effect (Forktail Sweep) and Azure Fleet Admiral's
        // `cant_be_blocked_by_monarchs_creatures` static flag.
        assert_eq!(KERNEL_CARDDB_HASH, 0x0777_a480_28de_38d7);
    }

    #[test]
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    #[cfg(feature = "limited-fdn-fixtures")]
    fn card_db_hash_full_pool_provisional_fdn_is_frozen() {
        const EXPECTED_FDN: u64 = 0x748d_36e2_5484_c9f3;
        assert_eq!(KERNEL_CARDDB_HASH, EXPECTED_FDN);
    }

    /// The eternal catalog (`kernel_carddb_eternal/v1`): Pauper prefix,
    /// Standard registry, then `data/eternal_v1/cards_v1.json`. A card wave
    /// re-pins this value; a Standard append would also move it.
    #[test]
    #[cfg(feature = "eternal-fixtures")]
    #[cfg(not(feature = "eternal-anonymous-copy-fixtures"))]
    fn card_db_hash_eternal_v1_is_frozen() {
        const EXPECTED_ETERNAL: u64 = 0x3629_1805_5ae2_4c1d;
        assert_eq!(
            KERNEL_CARDDB_HASH, EXPECTED_ETERNAL,
            "eternal catalog hash {KERNEL_CARDDB_HASH:#018x}"
        );
    }

    /// Each variant's position in `CardType::ALL`. Exhaustive, so a new
    /// variant fails to compile here until it is placed in the list.
    fn card_type_index(card_type: CardType) -> usize {
        match card_type {
            CardType::Land => 0,
            CardType::Creature => 1,
            CardType::Instant => 2,
            CardType::Sorcery => 3,
            CardType::Artifact => 4,
            CardType::Enchantment => 5,
            CardType::Planeswalker => 6,
            CardType::Kindred => 7,
        }
    }

    #[test]
    fn card_type_all_lists_every_type_once_in_discriminant_order() {
        for (index, &card_type) in CardType::ALL.iter().enumerate() {
            assert_eq!(card_type_index(card_type), index);
            assert_eq!(card_type as usize, index);
        }
        // The seven types the fixed public type lists named before Kindred,
        // in their order, so those lists are unchanged for every other card.
        assert_eq!(
            CardType::ALL[..7],
            [
                CardType::Land,
                CardType::Creature,
                CardType::Instant,
                CardType::Sorcery,
                CardType::Artifact,
                CardType::Enchantment,
                CardType::Planeswalker,
            ]
        );
        for (card_type, name) in [
            (CardType::Land, "\"Land\""),
            (CardType::Planeswalker, "\"Planeswalker\""),
            (CardType::Kindred, "\"Kindred\""),
        ] {
            assert_eq!(serde_json::to_string(&card_type).unwrap(), name);
            assert_eq!(serde_json::from_str::<CardType>(name).unwrap(), card_type);
        }
    }

    /// Only the printed Kindred cards of the eternal registry have the type,
    /// each with Instant as its other type. The Pauper, FDN and Standard
    /// registries have none, so their catalog hashes are unchanged.
    #[test]
    fn only_the_printed_kindred_cards_are_kindred() {
        let mut kindred: Vec<&str> = CARD_DEFS
            .iter()
            .filter(|def| def.has_type(CardType::Kindred))
            .map(|def| def.name)
            .collect();
        kindred.sort_unstable();
        let expected: &[&str] = if cfg!(feature = "eternal-fixtures") {
            &["Faerie Trickery", "Kozilek's Command", "Tarfire"]
        } else {
            &[]
        };
        assert_eq!(kindred, expected);
        for def in CARD_DEFS
            .iter()
            .filter(|def| def.has_type(CardType::Kindred))
        {
            assert_eq!(
                def.types,
                &[CardType::Kindred, CardType::Instant],
                "{}",
                def.name
            );
            assert!(def.transform_face.is_none(), "{}", def.name);
        }
    }

    #[test]
    fn card_names_are_unique() {
        let mut names: Vec<&str> = CARD_DEFS.iter().map(|c| c.name).collect();
        let before = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), before, "duplicate card names in CARD_DEFS");
    }

    #[test]
    fn catalog_check_name_lookup_matches_first_definition() {
        let check = |name: &str| {
            let first = CARD_DEFS.iter().position(|def| def.name == name);
            assert_eq!(card_id_by_name(name), first.map(|id| id as u16), "{name:?}");
        };
        check("");
        for def in &CARD_DEFS {
            check(def.name);
            check(&format!("{} ", def.name));
            if let Some((last, _)) = def.name.char_indices().next_back() {
                check(&def.name[..last]);
                check(&format!("{}!", &def.name[..last]));
            }
        }
    }

    #[test]
    fn lookup_by_name_round_trips_id() {
        for (i, def) in CARD_DEFS.iter().enumerate() {
            assert_eq!(
                card_id_by_name(def.name),
                Some(i as u16),
                "name={}",
                def.name
            );
        }
        assert_eq!(card_id_by_name("Not A Real Card"), None);
    }

    // covers: Insectile Aberration: visible_name_resolves_to_face_index_1
    #[test]
    fn visible_name_resolves_faces() {
        let delver = card_id_by_name("Delver of Secrets").expect("Delver of Secrets in CARD_DEFS");
        assert_eq!(
            card_id_by_visible_name("Delver of Secrets"),
            Some((delver, 0))
        );
        assert_eq!(
            card_id_by_visible_name("Insectile Aberration"),
            Some((delver, 1))
        );
        // A second transforming card confirms the back-face table isn't
        // just a single-entry special case.
        let modern_age = card_id_by_name("The Modern Age").expect("The Modern Age in CARD_DEFS");
        assert_eq!(
            card_id_by_visible_name("The Modern Age"),
            Some((modern_age, 0))
        );
        assert_eq!(
            card_id_by_visible_name("Vector Glider"),
            Some((modern_age, 1))
        );
        assert_eq!(card_id_by_visible_name("Nonexistent"), None);

        // Every front face resolves to face 0, matching `card_id_by_name`.
        for (i, def) in CARD_DEFS.iter().enumerate() {
            assert_eq!(
                card_id_by_visible_name(def.name),
                Some((i as u16, 0)),
                "front face name={}",
                def.name
            );
        }
    }

    #[test]
    fn cryptic_serpent_has_the_generic_graveyard_spell_reducer() {
        let def = &CARD_DEFS[card_id_by_name("Cryptic Serpent").unwrap() as usize];
        assert_eq!(def.capability, CardCapability::Full);
        assert_eq!(def.cost.generic, 5);
        assert_eq!(
            def.cost.pips,
            &[Pip::Colored(ManaColor::U), Pip::Colored(ManaColor::U)]
        );
        assert_eq!(
            def.generic_cost_reduction,
            Some(GenericCostReductionDef {
                generic_per_count: 1,
                count: DynamicCountDef::ControllerGraveyardAnyType(&[
                    CardType::Instant,
                    CardType::Sorcery,
                ]),
            })
        );
        assert!(def.is_castable());
    }

    #[test]
    fn affinity_cards_share_the_artifact_reducer_and_keep_their_own_programs() {
        let reducer = Some(GenericCostReductionDef {
            generic_per_count: 1,
            count: DynamicCountDef::ControllerBattlefieldAnyType(&[CardType::Artifact]),
        });

        let enforcer = &CARD_DEFS[card_id_by_name("Myr Enforcer").unwrap() as usize];
        assert_eq!(enforcer.capability, CardCapability::Full);
        assert_eq!(enforcer.cost.generic, 7);
        assert!(enforcer.cost.pips.is_empty());
        assert_eq!(enforcer.generic_cost_reduction, reducer);
        assert_eq!(enforcer.types, &[CardType::Artifact, CardType::Creature]);
        assert_eq!((enforcer.power, enforcer.toughness), (Some(4), Some(4)));
        assert!(matches!(
            (enforcer.spell_effect)(),
            Some(EffectOp::MoveObject {
                object: ObjectRef::ThisSource,
                to_zone: Zone::Battlefield,
            })
        ));

        let thoughtcast = &CARD_DEFS[card_id_by_name("Thoughtcast").unwrap() as usize];
        assert_eq!(thoughtcast.capability, CardCapability::Full);
        assert_eq!(thoughtcast.cost.generic, 4);
        assert_eq!(thoughtcast.cost.pips, &[Pip::Colored(ManaColor::U)]);
        assert_eq!(thoughtcast.generic_cost_reduction, reducer);
        assert_eq!(thoughtcast.types, &[CardType::Sorcery]);
        assert_eq!(
            (thoughtcast.spell_effect)(),
            Some(EffectOp::DrawCards {
                player: PlayerRef::Controller,
                count: 2,
            })
        );
    }

    #[test]
    fn tolarian_terror_composes_the_shared_reducer_and_generic_ward() {
        let def = &CARD_DEFS[card_id_by_name("Tolarian Terror").unwrap() as usize];
        assert_eq!(def.capability, CardCapability::Full);
        assert_eq!(def.cost.generic, 6);
        assert_eq!(def.cost.pips, &[Pip::Colored(ManaColor::U)]);
        assert_eq!((def.power, def.toughness), (Some(5), Some(5)));
        assert_eq!(
            def.generic_cost_reduction,
            Some(GenericCostReductionDef {
                generic_per_count: 1,
                count: DynamicCountDef::ControllerGraveyardAnyType(&[
                    CardType::Instant,
                    CardType::Sorcery,
                ]),
            })
        );
        assert_eq!(def.ward_cost, Some(WardCostDef::Generic(2)));
        assert!(def.is_castable());
    }

    #[test]
    fn ward_costs_fail_closed_outside_the_static_generic_creature_shape() {
        for def in CARD_DEFS.iter().filter(|def| def.ward_cost.is_some()) {
            assert!(def.is_castable(), "{} is not executable", def.name);
            // Dusk Rose Reliquary (Standard catalog) is the one warded
            // artifact; ward on a noncreature permanent uses the same
            // targeted-permanent trigger.
            assert!(
                def.has_type(CardType::Creature) || def.has_type(CardType::Artifact),
                "{} is not a creature or artifact",
                def.name
            );
            match def.ward_cost.unwrap() {
                WardCostDef::Generic(amount) => assert_ne!(amount, 0, "{} has Ward 0", def.name),
                WardCostDef::CollectEvidence(amount) => {
                    assert_ne!(amount, 0, "{} has Ward 0", def.name)
                }
                WardCostDef::BackFacePayLife(amount) | WardCostDef::PayLife(amount) => {
                    assert_ne!(amount, 0, "{} has Ward 0", def.name)
                }
                WardCostDef::DiscardCard => {}
            }
        }
    }

    /// The ward number of a public card row (`rl::public_ward_generic_v1`)
    /// knows one face of a card. A card with ward {N} and a back face would
    /// show the number on both.
    #[test]
    fn no_card_with_a_generic_ward_cost_has_a_back_face() {
        let warded = CARD_DEFS
            .iter()
            .filter(|def| matches!(def.ward_cost, Some(WardCostDef::Generic(_))))
            .collect::<Vec<_>>();
        assert!(!warded.is_empty());
        for def in warded {
            let modal = crate::eternal_cube_c8a_v1::back_face_mana_value(def.name);
            assert!(
                def.transform_face.is_none() && modal.is_none(),
                "{} has a back face",
                def.name
            );
        }
    }

    #[test]
    fn generic_reducers_fail_closed_outside_the_certified_printed_cost_shape() {
        for def in CARD_DEFS
            .iter()
            .filter(|def| def.generic_cost_reduction.is_some())
        {
            assert!(def.is_castable(), "{} is not executable", def.name);
            assert_ne!(
                def.generic_cost_reduction.unwrap().generic_per_count,
                0,
                "{} has a zero reducer",
                def.name
            );
            assert_eq!(
                def.cost.x_count, 0,
                "{} has an X cost outside the certified reducer shape",
                def.name
            );
            assert!(
                def.alt_cost.is_none(),
                "{} has an alternative cost",
                def.name
            );
            assert!(def.kicker_cost.is_none(), "{} has kicker", def.name);
            assert!(
                def.additional_cost.is_none(),
                "{} has an additional cost",
                def.name
            );
            assert!(def.flashback.is_none(), "{} has flashback", def.name);
            assert!(def.escape.is_none(), "{} has escape", def.name);
            assert!(def.plot_cost.is_none(), "{} has plot", def.name);
            assert!(def.madness_cost.is_none(), "{} has madness", def.name);
        }
    }

    #[test]
    fn intrinsic_basic_lands_derive_the_exact_subtype_mana_ability() {
        for (name, color) in [
            ("Mountain", ManaColor::R),
            ("Island", ManaColor::U),
            ("Forest", ManaColor::G),
            ("Swamp", ManaColor::B),
            ("Snow-Covered Forest", ManaColor::G),
        ] {
            let id = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in pool"));
            let def = &CARD_DEFS[id as usize];
            assert!(def.is_land, "{name}");
            assert!(def.supertypes.contains(&Supertype::Basic), "{name}");
            assert_eq!(def.produces_mana, &[color], "{name}");
            assert!(def.is_executable(), "{name}");
            assert!(def.has_full_support(), "{name}");
            assert!(!def.is_castable(), "lands aren't cast: {name}");
            match def.mana_ability_program() {
                Some(EffectOp::Sequence(ops)) => {
                    assert_eq!(
                        ops,
                        vec![
                            EffectOp::TapObject {
                                object: ObjectRef::ThisSource
                            },
                            EffectOp::AddMana {
                                player: PlayerRef::Controller,
                                colors: vec![color]
                            },
                        ],
                        "{name}"
                    );
                }
                other => panic!("{name}: expected tap+add-mana sequence, got {other:?}"),
            }
        }
    }

    #[test]
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    fn capability_is_the_fail_closed_source_for_programs_and_deck_preflight() {
        let expected_partial: &[(u16, &str)] = if cfg!(feature = "limited-fdn-fixtures") {
            &[
                (457, "Alesha, Who Laughs at Fate"),
                (458, "Nine-Lives Familiar"),
                (459, "Valkyrie's Call"),
                (460, "Perforating Artist"),
                (461, "Niv-Mizzet, Visionary"),
                (462, "Embercleave"),
                (463, "Banner of Kinship"),
                (464, "Drakuseth, Maw of Flames"),
                (465, "Zimone, Paradox Sculptor"),
                (466, "Sphinx's Tutelage"),
                (467, "Consuming Aberration"),
                (468, "Lathril, Blade of the Elves"),
                (469, "Blasphemous Edict"),
                (470, "Secluded Courtyard"),
                (471, "Electroduplicate"),
                (472, "Curator of Destinies"),
                (473, "Loot, Exuberant Explorer"),
                (474, "Kykar, Zephyr Awakener"),
                (475, "Kykar Spirit Token"),
                (476, "Quilled Greatwurm"),
                (477, "Sphinx of Forgotten Lore"),
                (478, "Omniscience"),
                (479, "Abyssal Harvester"),
                (480, "Progenitus"),
                (481, "Etali, Primal Storm"),
                (482, "Leyline Axe"),
                (483, "Fiend Artisan"),
                (484, "Imprisoned in the Moon"),
                (485, "Thousand-Year Storm"),
                (486, "Time Stop"),
                (487, "Genesis Wave"),
                (488, "Vivien Reid"),
                (489, "Muldrotha, the Gravetide"),
                (490, "Tinybones, Bauble Burglar"),
                (491, "Liliana, Dreadhorde General"),
                (492, "Zombie Token"),
                (493, "Chandra, Flameshaper"),
                (494, "Kaito, Cunning Infiltrator"),
                (495, "Ninja Token"),
            ]
        } else {
            &[]
        };
        let partial = CARD_DEFS
            .iter()
            .enumerate()
            .filter(|(_, def)| def.capability == CardCapability::Partial)
            .map(|(id, def)| (id as u16, def.name))
            .collect::<Vec<_>>();
        assert_eq!(partial.as_slice(), expected_partial);
        let full = CARD_DEFS
            .iter()
            .filter(|def| def.capability == CardCapability::Full)
            .count();
        assert_eq!(
            full,
            CARD_DEFS.len() - expected_partial.len(),
            "every other definition remains Full"
        );
        for &(id, name) in expected_partial {
            assert_eq!(card_id_by_name(name), Some(id));
            assert!(CARD_DEFS[usize::from(id)].is_executable());
            assert!(!CARD_DEFS[usize::from(id)].has_full_support());
            let result = preflight_fully_supported_deck(&[card_id_by_name("Forest").unwrap(), id]);
            if CARD_DEFS[usize::from(id)].is_token {
                assert!(
                    matches!(result,Err(DeckPreflightError::TokenInDeck{index:1,card_def,name:actual})if card_def==id && actual==name)
                );
            } else {
                assert!(
                    matches!(result,Err(DeckPreflightError::NotFullySupported {index:1,card_def,name:actual,capability:CardCapability::Partial})if card_def==id && actual==name)
                );
            }
        }
        #[cfg(feature = "limited-fdn-fixtures")]
        {
            let non_full: Vec<_> = CARD_DEFS
                .iter()
                .enumerate()
                .filter(|(_, def)| def.capability != CardCapability::Full)
                .map(|(id, def)| (id, def.name, def.capability))
                .collect();
            assert_eq!(
                non_full,
                expected_partial
                    .iter()
                    .map(|(id, name)| (usize::from(*id), *name, CardCapability::Partial))
                    .collect::<Vec<_>>()
            );
            for id in [444, 445, 446, 447, 448, 450, 451] {
                assert_eq!(CARD_DEFS[id as usize].capability, CardCapability::Full);
                assert!(preflight_fully_supported_deck(&[id]).is_ok());
            }
            for (id, name) in [(442, "Fake Your Own Death"), (443, "Ravenous Amulet")] {
                assert_eq!(card_id_by_name(name), Some(id));
                assert!(preflight_fully_supported_deck(&[id]).is_ok());
            }
        }
        #[cfg(feature = "limited-fdn-fixtures")]
        assert!(preflight_fully_supported_deck(&[
            card_id_by_name("Dwynen, Gilt-Leaf Daen").unwrap()
        ])
        .is_ok());

        let supported = ["Island", "Counterspell", "Mountain"]
            .map(|name| card_id_by_name(name).expect("card in registry"));
        assert!(preflight_fully_supported_deck(&supported).is_ok());
        assert!(preflight_fully_supported_deck(&[card_id_by_name("Winding Way").unwrap()]).is_ok());
        assert!(preflight_fully_supported_deck(&[
            card_id_by_name("Island").unwrap(),
            card_id_by_name("Tolarian Terror").unwrap(),
        ])
        .is_ok());
        if let Some(unsupported_id) = CARD_DEFS
            .iter()
            .position(|def| !def.is_token && def.capability == CardCapability::NoEffect)
        {
            let unsupported = [card_id_by_name("Island").unwrap(), unsupported_id as u16];
            let err = preflight_fully_supported_deck(&unsupported)
                .expect_err("a no-effect card must remain fail closed");
            assert!(matches!(
                err,
                DeckPreflightError::NotFullySupported {
                    index: 1,
                    capability: CardCapability::NoEffect,
                    ..
                }
            ));
        }
        assert!(preflight_fully_supported_deck(&[
            card_id_by_name("Island").unwrap(),
            card_id_by_name("Mountain").unwrap(),
        ])
        .is_ok());
        assert!(matches!(
            preflight_fully_supported_deck(&[u16::MAX]),
            Err(DeckPreflightError::UnknownCardDefinition { .. })
        ));
        assert!(matches!(
            preflight_fully_supported_deck(&[card_id_by_name("Blood Token").unwrap()]),
            Err(DeckPreflightError::TokenInDeck {
                name: "Blood Token",
                ..
            })
        ));
    }

    #[test]
    #[cfg(feature = "eternal-fixtures")]
    fn preflight_outside_the_game_refuses_volrath_and_accepts_other_cards() {
        let forest = card_id_by_name("Forest").unwrap();
        let extrapolate = card_id_by_name("Extrapolate the Impossible").unwrap();
        let volrath = card_id_by_name("Volrath's Shapeshifter").unwrap();

        assert!(preflight_outside_the_game(&[forest, extrapolate]).is_ok());
        let error = preflight_outside_the_game(&[forest, volrath]).unwrap_err();
        assert_eq!(
            error,
            DeckPreflightError::RequiresOrderedGraveyardOwnerV1 {
                index: 1,
                card_def: volrath,
                name: "Volrath's Shapeshifter",
            }
        );
        assert!(
            error
                .to_string()
                .contains("requires the ordered graveyard owner"),
            "{error}"
        );
    }

    #[test]
    fn winding_way_program_freezes_resolution_choice_and_printed_option_order() {
        let winding = &CARD_DEFS[card_id_by_name("Winding Way").unwrap() as usize];
        assert_eq!(winding.capability, CardCapability::Full);
        assert_eq!(winding.target_spec, TargetSpec::None);
        assert!(winding.is_castable());
        assert_eq!(
            (winding.spell_effect)(),
            Some(EffectOp::Choice {
                controller: PlayerRef::Controller,
                options: vec![
                    EffectOp::RevealTopAndPartitionByType {
                        player: PlayerRef::Controller,
                        count: 4,
                        card_type: CardType::Creature,
                        matching_to: Zone::Hand,
                        rest_to: Zone::Graveyard,
                    },
                    EffectOp::RevealTopAndPartitionByType {
                        player: PlayerRef::Controller,
                        count: 4,
                        card_type: CardType::Land,
                        matching_to: Zone::Hand,
                        rest_to: Zone::Graveyard,
                    },
                ],
            })
        );
    }

    #[test]
    fn preordain_program_is_generated_as_scry_two_then_draw_one() {
        let preordain = &CARD_DEFS[card_id_by_name("Preordain").unwrap() as usize];
        assert_eq!(preordain.capability, CardCapability::Full);
        assert_eq!(preordain.target_spec, TargetSpec::None);
        assert!(preordain.is_castable());
        assert_eq!(
            (preordain.spell_effect)(),
            Some(EffectOp::Sequence(vec![
                EffectOp::Scry {
                    player: PlayerRef::Controller,
                    count: 2,
                },
                EffectOp::DrawCards {
                    player: PlayerRef::Controller,
                    count: 1,
                },
            ]))
        );
    }

    #[test]
    fn supported_hunter_and_nonbasic_mana_metadata_are_exact() {
        let hunter = &CARD_DEFS[card_id_by_name("Avenging Hunter").unwrap() as usize];
        assert!(hunter.has_type(CardType::Creature));
        assert!(hunter.is_executable());
        assert!(hunter.is_castable());
        assert!(hunter.keywords.has(Keywords::TRAMPLE));
        assert_eq!(
            (hunter.spell_effect)(),
            Some(EffectOp::MoveObject {
                object: ObjectRef::ThisSource,
                to_zone: Zone::Battlefield,
            })
        );

        for name in ["Burning-Tree Emissary", "Azorius Guildgate"] {
            let def = &CARD_DEFS[card_id_by_name(name).unwrap() as usize];
            assert!(
                !def.produces_mana.is_empty(),
                "test requires mana metadata: {name}"
            );
            assert!(
                def.mana_ability_program().is_none(),
                "metadata alone must not grant {name} a tappable mana ability"
            );
        }

        let landscape = &CARD_DEFS[card_id_by_name("Twisted Landscape").unwrap() as usize];
        assert_eq!(landscape.produces_mana, &[ManaColor::C]);
        assert_eq!(
            landscape.mana_ability_program(),
            Some(EffectOp::Sequence(vec![
                EffectOp::TapObject {
                    object: ObjectRef::ThisSource,
                },
                EffectOp::AddMana {
                    player: PlayerRef::Controller,
                    colors: vec![ManaColor::C],
                },
            ]))
        );
    }

    #[test]
    fn the_four_burn_spells_deal_exactly_their_printed_damage_to_any_target() {
        let expected = [
            ("Lightning Bolt", 3),
            ("Fiery Temper", 3),
            ("Fireblast", 4),
            ("Lava Dart", 1),
        ];
        for (name, amount) in expected {
            let id = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in pool"));
            let def = &CARD_DEFS[id as usize];
            assert_eq!(def.target_spec, TargetSpec::AnyTarget, "{name}");
            match (def.spell_effect)() {
                Some(EffectOp::DealDamage {
                    target: TargetRef::Target(0),
                    amount: a,
                }) => {
                    assert_eq!(a, amount, "{name}");
                }
                other => panic!("{name}: expected DealDamage to Target(0), got {other:?}"),
            }
        }
    }

    #[test]
    fn vanilla_creatures_resolve_straight_to_battlefield() {
        for name in [
            "Guttersnipe",
            "Masked Meower",
            "Voldaren Epicure",
            "Sneaky Snacker",
        ] {
            let id = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in pool"));
            let def = &CARD_DEFS[id as usize];
            assert!(def.has_type(CardType::Creature), "{name}");
            assert_eq!(def.target_spec, TargetSpec::None, "{name}");
            match (def.spell_effect)() {
                Some(EffectOp::MoveObject {
                    object: ObjectRef::ThisSource,
                    to_zone: Zone::Battlefield,
                }) => {}
                other => panic!("{name}: expected MoveObject to Battlefield, got {other:?}"),
            }
        }
    }

    #[test]
    fn pauper_counterspell_wave_is_fully_supported() {
        for name in [
            "Annul",
            "Envelop",
            "Force Spike",
            "Spell Pierce",
            "Steel Sabotage",
        ] {
            let id = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in pool"));
            assert!(CARD_DEFS[id as usize].has_full_support(), "{name}");
            assert!(CARD_DEFS[id as usize].is_castable(), "{name}");
        }
    }

    #[test]
    fn relic_of_progenitus_is_enabled() {
        let name = "Relic of Progenitus";
        let id = card_id_by_name(name).unwrap_or_else(|| panic!("{name} in pool"));
        let def = &CARD_DEFS[id as usize];
        assert!(def.is_castable(), "{name}");
        assert_eq!(def.activated_abilities.len(), 2, "{name}");
    }

    /// The Eldrazi Scion token's row names no color for its mana ability, so
    /// its {C} comes from the shared definition (#1651). It has to stay the
    /// only such card. A new row that forgets its color fails here instead of
    /// making mana. Once the Scion's row is corrected, this goes.
    #[test]
    fn issue1651_only_the_scion_gets_a_color_that_its_row_lacks() {
        let expected = if cfg!(feature = "eternal-fixtures") {
            vec!["Eldrazi Scion Token"]
        } else {
            Vec::new()
        };
        let mut no_color = Vec::new();
        let mut supplied = Vec::new();
        for def in CARD_DEFS.iter() {
            if def.mana_ability_def.is_some()
                && def.mana_ability_choices.is_empty()
                && !def.mana_ability_includes_chosen_color
            {
                no_color.push(def.name);
            }
            let colors = def.primary_mana_ability_choices(None);
            if colors != def.mana_ability_choices {
                assert_eq!(colors, [ManaColor::C], "{}", def.name);
                assert!(def.has_mana_ability(), "{}", def.name);
                assert!(!def.is_automatic_payment_mana_source(), "{}", def.name);
                supplied.push(def.name);
            }
        }
        assert_eq!(no_color, expected);
        assert_eq!(supplied, expected);
    }

    #[test]
    fn highway_robbery_is_castable_and_plottable() {
        let id = card_id_by_name("Highway Robbery").expect("Highway Robbery in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(def.is_castable());
        assert_eq!(def.target_spec, TargetSpec::None);
        assert!(matches!(
            (def.spell_effect)(),
            Some(EffectOp::MayPayCostThen {
                discard: 1,
                sacrifice_lands: 1,
                ..
            })
        ));
        let plot_cost = def
            .plot_cost
            .expect("Highway Robbery should have Plot {1}{R}");
        assert_eq!(plot_cost.generic, 1);
        assert_eq!(plot_cost.pips, &[Pip::Colored(ManaColor::R)]);
    }

    #[test]
    fn fiery_temper_has_madness_r() {
        let id = card_id_by_name("Fiery Temper").expect("Fiery Temper in pool");
        let def = &CARD_DEFS[id as usize];
        let madness_cost = def
            .madness_cost
            .expect("Fiery Temper should have Madness {R}");
        assert_eq!(madness_cost.generic, 0);
        assert_eq!(madness_cost.pips, &[Pip::Colored(ManaColor::R)]);
    }

    #[test]
    fn searing_blaze_targets_player_then_their_creature() {
        let id = card_id_by_name("Searing Blaze").expect("Searing Blaze in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(def.is_castable());
        assert_eq!(def.target_spec, TargetSpec::PlayerThenTheirCreature);
    }

    #[test]
    fn counterspell_and_dispel_share_the_counter_program_with_distinct_filters() {
        let counterspell = &CARD_DEFS[card_id_by_name("Counterspell").unwrap() as usize];
        let dispel = &CARD_DEFS[card_id_by_name("Dispel").unwrap() as usize];

        assert!(counterspell.has_full_support());
        assert!(dispel.has_full_support());
        assert_eq!(counterspell.target_spec, TargetSpec::AnySpellOnStack);
        assert_eq!(dispel.target_spec, TargetSpec::InstantSpellOnStack);
        assert_eq!((counterspell.spell_effect)(), (dispel.spell_effect)());
        #[cfg(not(feature = "limited-fdn-fixtures"))]
        let expected_condition = EffectCond::TargetInZone(0, Zone::Stack);
        #[cfg(feature = "limited-fdn-fixtures")]
        let expected_condition = EffectCond::TargetSpellCanBeCountered(0);
        assert!(matches!(
            (counterspell.spell_effect)(),
            Some(EffectOp::Conditional { cond, .. }) if cond == expected_condition
        ));
    }

    #[test]
    fn all_four_blasts_are_modal_with_symmetric_target_timing() {
        for (name, spell_spec, permanent_spec) in [
            (
                "Blue Elemental Blast",
                TargetSpec::RedSpellOnStack,
                TargetSpec::RedPermanent,
            ),
            (
                "Hydroblast",
                TargetSpec::AnySpellOnStack,
                TargetSpec::AnyPermanent,
            ),
            (
                "Pyroblast",
                TargetSpec::AnySpellOnStack,
                TargetSpec::AnyPermanent,
            ),
            (
                "Red Elemental Blast",
                TargetSpec::BlueSpellOnStack,
                TargetSpec::BluePermanent,
            ),
        ] {
            let def = &CARD_DEFS[card_id_by_name(name).unwrap() as usize];
            assert!(def.is_castable(), "{name}");
            assert_eq!(def.target_spec, spell_spec, "{name}");
            assert_eq!(
                def.mode2.as_ref().map(|mode| mode.target_spec),
                Some(permanent_spec),
                "{name}"
            );
        }

        let beb = &CARD_DEFS[card_id_by_name("Blue Elemental Blast").unwrap() as usize];
        let reb = &CARD_DEFS[card_id_by_name("Red Elemental Blast").unwrap() as usize];
        assert_eq!((beb.spell_effect)(), (reb.spell_effect)());
        assert_eq!(
            (beb.mode2.as_ref().unwrap().effect)(),
            (reb.mode2.as_ref().unwrap().effect)()
        );

        let hydro = &CARD_DEFS[card_id_by_name("Hydroblast").unwrap() as usize];
        assert!(matches!(
            (hydro.spell_effect)(),
            Some(EffectOp::Conditional {
                cond: EffectCond::TargetIsColor(0, ManaColor::R),
                ..
            })
        ));
    }

    #[test]
    fn card_colors_are_populated_from_the_json_pool() {
        let bolt = &CARD_DEFS[card_id_by_name("Lightning Bolt").unwrap() as usize];
        assert_eq!(bolt.colors, &[ManaColor::R]);
        let relic = &CARD_DEFS[card_id_by_name("Relic of Progenitus").unwrap() as usize];
        assert!(relic.colors.is_empty(), "Relic of Progenitus is colorless");
    }

    #[test]
    fn grab_the_prize_is_castable_with_a_mandatory_discard_additional_cost() {
        let id = card_id_by_name("Grab the Prize").expect("Grab the Prize in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(def.is_castable());
        assert_eq!(
            def.additional_cost,
            Some([CostComponent::DiscardCards(1)].as_slice())
        );
    }

    #[test]
    fn fireblast_has_a_sacrifice_two_mountains_alt_cost() {
        let id = card_id_by_name("Fireblast").expect("Fireblast in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(
            def.alt_cost,
            Some(AltCostDef {
                components: [CostComponent::SacrificeControlled {
                    count: 2,
                    filter: PermanentFilter::WithSubtypeV1(Subtype::Mountain)
                }]
                .as_slice(),
                condition: AltCostCondition::Always,
            })
        );
    }

    #[test]
    fn snuff_out_has_a_pay_four_life_alt_cost_conditioned_on_a_swamp() {
        let id = card_id_by_name("Snuff Out").expect("Snuff Out in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(
            def.alt_cost,
            Some(AltCostDef {
                components: [CostComponent::PayLife(4)].as_slice(),
                condition: AltCostCondition::ControlsPermanentWithSubtype(Subtype::Swamp),
            })
        );
    }

    #[test]
    fn faithless_looting_and_lava_dart_have_flashback() {
        let looting = &CARD_DEFS[card_id_by_name("Faithless Looting").unwrap() as usize];
        let looting_cost = looting.flashback.as_ref().unwrap().cost;
        assert!(matches!(looting_cost, [CostComponent::Mana(_)]));
        let lava_dart = &CARD_DEFS[card_id_by_name("Lava Dart").unwrap() as usize];
        let lava_dart_cost = lava_dart.flashback.as_ref().unwrap().cost;
        assert!(matches!(
            lava_dart_cost,
            [CostComponent::SacrificeControlled {
                count: 1,
                filter: PermanentFilter::WithSubtypeV1(Subtype::Mountain)
            }]
        ));
    }

    #[test]
    fn deep_analysis_composes_targeted_draw_and_ordered_flashback_cost() {
        let deep = &CARD_DEFS[card_id_by_name("Deep Analysis").unwrap() as usize];
        assert_eq!(deep.capability, CardCapability::Full);
        assert_eq!(deep.target_spec, TargetSpec::AnyPlayer);
        let flashback = deep.flashback.as_ref().expect("Deep Analysis flashback");
        assert!(matches!(
            flashback.cost,
            [
                CostComponent::Mana(Cost {
                    pips: [Pip::Colored(ManaColor::U)],
                    generic: 1,
                    x_count: 0,
                }),
                CostComponent::PayLife(3)
            ]
        ));
        assert!(matches!(
            (deep.spell_effect)(),
            Some(EffectOp::DrawCards {
                player: PlayerRef::Target(0),
                count: 2,
            })
        ));
    }

    #[test]
    fn masked_meower_has_haste_and_a_draw_activated_ability() {
        let id = card_id_by_name("Masked Meower").expect("Masked Meower in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(def.keywords.has(Keywords::HASTE));
        assert_eq!(def.activated_abilities.len(), 1);
        assert_eq!(
            def.activated_abilities[0].cost,
            [CostComponent::DiscardCards(1), CostComponent::SacrificeSelf].as_slice()
        );
    }

    #[test]
    fn sneaky_snacker_has_flying() {
        let id = card_id_by_name("Sneaky Snacker").expect("Sneaky Snacker in pool");
        assert!(CARD_DEFS[id as usize].keywords.has(Keywords::FLYING));
    }

    #[test]
    fn bird_illusion_token_is_append_only_blue_flying_one_one() {
        assert_eq!(Subtype::Zombie.stable_id(), 54);
        assert_eq!(Subtype::Illusion.stable_id(), 55);

        let id = card_id_by_name("Bird Illusion Token")
            .expect("Bird Illusion Token should be codegen'd as a token");
        assert_eq!(
            id, 135,
            "new token must append without renumbering pool ids"
        );
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.capability, CardCapability::Full);
        assert!(def.is_token);
        assert!(!def.is_castable());
        assert_eq!(def.colors, &[ManaColor::U]);
        assert_eq!(def.types, &[CardType::Creature]);
        assert_eq!(def.subtypes, &[Subtype::Bird, Subtype::Illusion]);
        assert_eq!(def.power, Some(1));
        assert_eq!(def.toughness, Some(1));
        assert!(def.keywords.has(Keywords::FLYING));
    }

    #[test]
    fn blood_token_exists_with_its_draw_a_card_ability() {
        let id =
            card_id_by_name("Blood Token").expect("Blood Token should be codegen'd as a token");
        let def = &CARD_DEFS[id as usize];
        assert!(!def.is_castable(), "tokens are never cast");
        assert_eq!(def.activated_abilities.len(), 1);
    }

    // ---- Rally at the Hornburg increment -----------------------------

    #[test]
    fn great_furnace_is_a_second_mountain_that_is_also_an_artifact() {
        let id = card_id_by_name("Great Furnace").expect("Great Furnace in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(def.is_land);
        assert!(def.has_type(CardType::Artifact));
        assert_eq!(def.produces_mana, &[ManaColor::R]);
        assert!(!def.is_castable());
        assert!((def.mana_ability)().is_some());
    }

    #[test]
    fn burning_tree_emissary_has_hybrid_cost_and_no_spell_effect_of_its_own() {
        let id = card_id_by_name("Burning-Tree Emissary").expect("Burning-Tree Emissary in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(
            def.cost.pips,
            &[
                Pip::Hybrid(ManaColor::R, ManaColor::G),
                Pip::Hybrid(ManaColor::R, ManaColor::G)
            ]
        );
        assert_eq!(def.subtypes, &[Subtype::Human, Subtype::Shaman]);
        match (def.spell_effect)() {
            Some(EffectOp::MoveObject {
                object: ObjectRef::ThisSource,
                to_zone: Zone::Battlefield,
            }) => {}
            other => panic!("expected MoveObject to Battlefield, got {other:?}"),
        }
    }

    #[test]
    fn chain_lightning_deals_3_damage_then_offers_the_copy_cost() {
        let id = card_id_by_name("Chain Lightning").expect("Chain Lightning in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.target_spec, TargetSpec::AnyTarget);
        match (def.spell_effect)() {
            Some(EffectOp::Sequence(ops)) => {
                assert_eq!(ops.len(), 2);
                assert_eq!(
                    ops[0],
                    EffectOp::DealDamage {
                        target: TargetRef::Target(0),
                        amount: 3
                    }
                );
                assert_eq!(
                    ops[1],
                    EffectOp::OfferAffectedPlayerSpellCopy {
                        affected: TargetRef::Target(0)
                    }
                );
            }
            other => {
                panic!("expected a 2-op Sequence (damage, then the copy offer), got {other:?}")
            }
        }
    }

    #[test]
    fn cast_into_the_fire_uses_the_variable_target_modal_program() {
        let id = card_id_by_name("Cast into the Fire").expect("Cast into the Fire in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.capability, CardCapability::Full);
        assert!(def.is_castable());
        assert_eq!(def.target_spec, TargetSpec::UpToTwoCreatures);
        assert_eq!(
            (def.spell_effect)(),
            Some(EffectOp::DamageAllTargets { amount: 1 })
        );
    }

    #[test]
    fn goblin_bushwhacker_has_kicker_r_and_no_static_haste() {
        let id = card_id_by_name("Goblin Bushwhacker").expect("Goblin Bushwhacker in pool");
        let def = &CARD_DEFS[id as usize];
        let kicker = def
            .kicker_cost
            .expect("Goblin Bushwhacker should have Kicker {R}");
        assert_eq!(kicker.generic, 0);
        assert_eq!(kicker.pips, &[Pip::Colored(ManaColor::R)]);
        assert!(
            !def.keywords.has(Keywords::HASTE),
            "haste is conditional on Kicker, not a static keyword"
        );
    }

    #[test]
    fn goblin_tomb_raider_has_no_static_haste_either() {
        // "As long as you control an artifact, gets +1/+0 and has haste" is
        // a conditional static ability (`engine::static_self_boost_for`),
        // not an unconditional `Keywords` bit.
        let id = card_id_by_name("Goblin Tomb Raider").expect("Goblin Tomb Raider in pool");
        let def = &CARD_DEFS[id as usize];
        assert!(!def.keywords.has(Keywords::HASTE));
        assert_eq!(def.power, Some(1));
        assert_eq!(def.toughness, Some(2));
    }

    #[test]
    fn clockwork_percussionist_has_haste() {
        let id =
            card_id_by_name("Clockwork Percussionist").expect("Clockwork Percussionist in pool");
        assert!(CARD_DEFS[id as usize].keywords.has(Keywords::HASTE));
    }

    #[test]
    fn experimental_synthesizer_has_a_sorcery_speed_only_sacrifice_ability() {
        let id =
            card_id_by_name("Experimental Synthesizer").expect("Experimental Synthesizer in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.activated_abilities.len(), 1);
        let ability = &def.activated_abilities[0];
        assert!(ability.sorcery_speed_only);
        assert_eq!(
            ability.cost,
            [
                CostComponent::Mana(Cost {
                    pips: &[Pip::Colored(ManaColor::R)],
                    generic: 2,
                    x_count: 0
                }),
                CostComponent::SacrificeSelf
            ]
            .as_slice()
        );
    }

    #[test]
    fn galvanic_blast_is_conditional_on_metalcraft() {
        let id = card_id_by_name("Galvanic Blast").expect("Galvanic Blast in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.target_spec, TargetSpec::AnyTarget);
        assert!(matches!(
            (def.spell_effect)(),
            Some(EffectOp::Conditional {
                cond: EffectCond::ControlsArtifactCount(3),
                ..
            })
        ));
    }

    #[test]
    fn end_the_festivities_hits_the_opponent_and_their_creatures() {
        let id = card_id_by_name("End the Festivities").expect("End the Festivities in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(def.target_spec, TargetSpec::None);
        assert_eq!(
            (def.spell_effect)(),
            Some(EffectOp::DamageOpponentAndTheirCreatures { amount: 1 })
        );
    }

    #[test]
    fn reckless_impulse_exiles_two_cards_until_owners_next_turn() {
        let id = card_id_by_name("Reckless Impulse").expect("Reckless Impulse in pool");
        let def = &CARD_DEFS[id as usize];
        assert_eq!(
            (def.spell_effect)(),
            Some(EffectOp::ImpulseDraw {
                count: 2,
                duration: crate::effect::ImpulseDuration::UntilOwnersNextTurn
            })
        );
    }

    #[test]
    fn rally_at_the_hornburg_creates_two_tokens_and_pumps_humans() {
        let id = card_id_by_name("Rally at the Hornburg").expect("Rally at the Hornburg in pool");
        let def = &CARD_DEFS[id as usize];
        match (def.spell_effect)() {
            Some(EffectOp::Sequence(ops)) => {
                assert_eq!(ops.len(), 3);
                assert!(matches!(ops[0], EffectOp::CreateToken { .. }));
                assert!(matches!(ops[1], EffectOp::CreateToken { .. }));
                assert!(matches!(
                    ops[2],
                    EffectOp::PumpControlled {
                        filter: crate::effect::CreatureFilter::ControlledWithSubtype(
                            Subtype::Human
                        ),
                        grant_haste: true,
                        ..
                    }
                ));
            }
            other => panic!("expected a 3-op Sequence, got {other:?}"),
        }
    }

    #[test]
    fn human_soldier_and_samurai_tokens_exist() {
        let hst = card_id_by_name("Human Soldier Token")
            .expect("Human Soldier Token should be codegen'd as a token");
        let def = &CARD_DEFS[hst as usize];
        assert!(!def.is_castable());
        assert_eq!(def.power, Some(1));
        assert_eq!(def.toughness, Some(1));
        assert_eq!(def.subtypes, &[Subtype::Human, Subtype::Soldier]);

        let samurai =
            card_id_by_name("Samurai Token").expect("Samurai Token should be codegen'd as a token");
        let sdef = &CARD_DEFS[samurai as usize];
        assert_eq!(sdef.power, Some(2));
        assert_eq!(sdef.toughness, Some(2));
        assert!(sdef.keywords.has(Keywords::VIGILANCE));
    }
}
