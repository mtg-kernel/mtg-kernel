//! Card programs for the MageZero Standard catalog's non-creature permanent,
//! planeswalker and transforming-legend families (inventory families E and F).
//!
//! Every program here is selected by printed card name from the registry, so
//! catalogs without these names never reach it. Behavior was read from each
//! card's XMage source (`magefree/mage` master).

use crate::card_def::{CardDef, CardType, Keywords, Subtype, CARD_DEFS};
use crate::effect::{EffectObjectBinding, EffectOp, ExecCtx, PlayerRef};
use crate::event::{self, CommittedEvent, DamageProposed, ProposedEvent};
use crate::ids::{ObjectId, PlayerId};
use crate::mana::ManaColor;
use crate::state::{GameState, Target, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use crate::step_bound_v1::{self, BoundCrossedV1, ChargeV1};
use crate::trigger::{TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[path = "drakuseth_v1_tests.rs"]
pub(crate) mod drakuseth_tests;

/// Per-game state for this module's cards. Absent until one of them needs
/// it, so other catalogs keep their snapshots and hashes.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandardStateV1 {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    last_mana_sources: Vec<crate::state::ObjectLinkV4>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paid_spells: Vec<(crate::state::ObjectLinkV4, Vec<crate::state::ObjectLinkV4>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) resolution_play: Option<crate::engine::resolution_cast_v1::ResolutionPlayV1>,
    /// Turn number and, per player, the noncombat damage dealt that turn by
    /// red sources they controlled (Temple of Power's activation condition).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    red_noncombat_damage: Option<(u32, [u32; 2])>,
    /// Unlocked doors of Room permanents, per exact battlefield incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    rooms: Vec<RoomDoorsV1>,
    /// Turn number and, per player, the life gained and the life lost that
    /// turn (Lunar Convocation). Paying life is losing it (119.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    life_this_turn: Option<(u32, [u32; 2], [u32; 2])>,
    /// Turn number and the creatures declared as attackers that turn (Case
    /// of the Gateway Express).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attackers_this_turn: Option<(u32, u32)>,
    /// Solved Case permanents, per exact battlefield incarnation (719.3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    solved_cases: Vec<(ObjectId, u32)>,
    /// Class levels above 1, per exact battlefield incarnation (716.2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    class_levels: Vec<(ObjectId, u32, u8)>,
    /// "You may cast this card from your graveyard" grants: card, its
    /// graveyard incarnation, the player who may cast it, and the turn the
    /// grant ends with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) graveyard_casts: Vec<(ObjectId, u32, PlayerId, u32)>,
    /// Discards still owed by a resolving ability after its current
    /// discard lands: the ability, the player and the count.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    queued_discards: Vec<(crate::ids::StackItemId, PlayerId, u32)>,
    /// Creatures that became Phyrexian in addition to their other types
    /// (Breach the Multiverse), per exact battlefield incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    phyrexians: Vec<(ObjectId, u32)>,
    /// Token copies that have haste as part of their copy effect
    /// (Reflection of Kiki-Jiki), per exact battlefield incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hasty_copies: Vec<(ObjectId, u32)>,
    /// "Sacrifice it at the beginning of the next end step" delayed
    /// triggers: the permanent's exact incarnation and the player who
    /// controls the delayed trigger.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    end_step_sacrifices: Vec<(ObjectId, u32, crate::state::AbilitySourceContractV4)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reflection_delayed_bindings: Vec<(EffectObjectBinding, crate::state::AbilitySourceContractV4)>,
    /// The Irencrag incarnations that became Everflame, Heroes' Legacy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    everflames: Vec<(ObjectId, u32)>,
    /// Permanents Braided Net tapped whose activated abilities can't be
    /// activated for as long as they remain tapped, per exact incarnation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    net_locks: Vec<(ObjectId, u32)>,
    /// Cards exiled together by Chandra, Hope's Beacon's +1, of which only
    /// one may be cast: each card's exile incarnation, and whether one of
    /// them was cast.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    exile_cast_groups: Vec<(Vec<(ObjectId, u32)>, bool)>,
    /// Creatures that are copies of a card exiled with Assimilation Aegis
    /// while that Aegis stays attached, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    aegis_copies: Vec<AegisCopyV1>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cauldron_uses: Vec<(
        crate::state::ObjectLinkV4,
        crate::state::ObjectLinkV4,
        u16,
        u32,
        PlayerId,
    )>,
    /// Every definition a permanent incarnation has had through an
    /// Assimilation Aegis copy, so its abilities already on the stack stay
    /// valid when the copy starts or ends.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    copied_card_defs: Vec<(ObjectId, u32, u16)>,
    /// Exact Vehicles currently affected by a resolved crew effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    crewed_creatures: Vec<(ObjectId, u32)>,
    /// Physical creatures that paid crew this turn, even when they later untap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    crew_members: Vec<((ObjectId, u32), Vec<EffectObjectBinding>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    last_charge: Vec<(ObjectId, u32, i32)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ninja_emblems: Option<[u16; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    loyalty_x_paid: Vec<(crate::ids::StackItemId, u8)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    ninjutsu_targets: Vec<(crate::ids::StackItemId, crate::state::ObjectLinkV4)>,
}

/// One Assimilation Aegis copy effect: the Aegis and the creature, per exact
/// battlefield incarnation, and the creature's values from before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AegisCopyV1 {
    aegis: (ObjectId, u32),
    host: (ObjectId, u32),
    card_def: u16,
    name: String,
    face_index: u8,
    color_mask: u8,
    subtype_ids: Vec<u16>,
    ward_generic: u16,
    #[serde(default, skip_serializing_if = "nightmare_false_v1")]
    copied_nightmare_v1: bool,
    #[serde(default)]
    attachment_timestamp: u64,
}

fn nightmare_false_v1(value: &bool) -> bool {
    !*value
}
impl std::hash::Hash for AegisCopyV1 {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.aegis.hash(h);
        self.host.hash(h);
        self.card_def.hash(h);
        self.name.hash(h);
        self.face_index.hash(h);
        self.color_mask.hash(h);
        self.subtype_ids.hash(h);
        self.ward_generic.hash(h);
        self.attachment_timestamp.hash(h);
        if self.copied_nightmare_v1 {
            "copied-nightmare/v1".hash(h);
            self.copied_nightmare_v1.hash(h);
        }
    }
}

/// The doors of one Room permanent incarnation: bit 0 is the left door,
/// bit 1 the right door. A Room absent from the list has both doors locked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RoomDoorsV1 {
    object: ObjectId,
    zone_change_count: u32,
    unlocked: u8,
}

/// Native target filters owned by this module
/// (`TargetSpec::StandardV1`). "Opponent" is relative to the targeting
/// controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StandardTargetV1 {
    /// A nonland permanent an opponent controls with mana value at most N.
    OpponentNonlandPermanentManaValueAtMost(u8),
    /// A nonland permanent an opponent controls.
    OpponentNonlandPermanent,
    /// An artifact or creature an opponent controls.
    OpponentArtifactOrCreature,
    /// An artifact the targeting controller controls.
    ControlledArtifact,
    /// An instant or sorcery card in the targeting controller's graveyard.
    InstantOrSorceryCardInOwnGraveyard,
    /// Another nonlegendary creature the targeting controller controls.
    AnotherNonlegendaryControlledCreature,
    /// Another nonland permanent (any controller).
    AnotherNonlandPermanent,
    /// "Each of up to two targets": two distinct any-targets (115.4).
    UpToTwoAnyTargets,
    /// "Up to one target creature."
    UpToOneCreature,
    /// A card in any graveyard.
    CardInAGraveyard,
    TappedOpponentCreature,
    CrewedSourceThisTurn,
    /// Two "target creature" words (Agony Warp): exactly two targets, each
    /// any creature, and both may name the same creature (115.3).
    TwoCreaturesV1,
    /// "Target nonbasic land" (Wasteland).
    NonbasicLandV1,
    /// "Each of one or two targets": one or two distinct any-targets
    /// (Prismari Charm).
    OneOrTwoAnyTargetsV1,
    /// "Target instant or sorcery spell" (Flusterstorm).
    InstantOrSorcerySpellV1,
    /// "Target spell with a single target" (Misdirection).
    SpellWithSingleTargetV1,
    /// "Target spell or nonland permanent an opponent controls" (Sink into
    /// Stupor).
    OpponentSpellOrNonlandPermanentV1,
    /// "Another target artifact" (Manifold Key).
    AnotherArtifactV1,
    /// "Target attacking Cleric, Rogue, Warrior, or Wizard" (Seasoned
    /// Dungeoneer).
    AttackingClericRogueWarriorOrWizardV1,
    /// "Any number of target nonland, nontoken permanents you control"
    /// (Paradoxical Outcome): distinct targets, none required.
    AnyNumberControlledNonlandNontokenPermanentsV1,
    /// "Up to one target noncreature artifact" (Karn, the Great Creator).
    UpToOneNoncreatureArtifactV1,
    /// "Target player" then "target artifact" (two of Flame of Anor's modes).
    PlayerThenArtifactV1,
    /// "Target player" then "target creature" (two of Flame of Anor's modes).
    PlayerThenCreatureV1,
    /// "Target artifact" then "target creature" (two of Flame of Anor's
    /// modes). Different target words may name one artifact creature
    /// (115.3).
    ArtifactThenCreatureV1,
    /// "Up to one other target nonland permanent" (Phelia, Exuberant
    /// Shepherd).
    UpToOneOtherNonlandPermanentV1,
    /// "Target triggered ability or colorless spell" (Consign to Memory).
    TriggeredAbilityOrColorlessSpellV1,
    /// Eldrazi Confluence's chosen modes: `creatures` "target creature"
    /// slots, then `permanents` "target nonland permanent" slots. Each slot
    /// may name an object another slot named (115.3).
    CreaturesThenNonlandPermanentsV1 {
        creatures: u8,
        permanents: u8,
    },
    /// "Two target artifacts, creatures, and/or lands you control" (Ghostly
    /// Flicker): exactly two distinct targets.
    TwoControlledArtifactsCreaturesOrLandsV1,
    /// "Target player" twice (Kozilek's Command's first two modes); the two
    /// target words may name one player (115.3).
    PlayerThenPlayerV1,
    /// "Target player" then "up to X target cards from graveyards"
    /// (Kozilek's Command): a player, then any number of distinct cards.
    PlayerThenGraveyardCardsV1,
    /// "Target creature" then "up to X target cards from graveyards"
    /// (Kozilek's Command).
    CreatureThenGraveyardCardsV1,
    /// "Up to one target permanent that's one or more colors" (Ugin, Eye of
    /// the Storms).
    UpToOneColoredPermanentV1,
    /// "Target artifact or creature you control and target creature an
    /// opponent controls with power 3 or less" (Oko, Thief of Crowns).
    ControlledArtifactOrCreatureThenOpponentSmallCreatureV1,
    /// "Enchant Forest" (Utopia Sprawl): a land with the Forest subtype,
    /// any controller.
    ForestV1,
    /// "Up to one target creature defending player controls" (Greatsword
    /// of Tyr): a creature the opponent controls.
    UpToOneOpponentCreatureV1,
    /// "Target artifact card in your graveyard" (Emry, Lurker of the Loch).
    ArtifactCardInOwnGraveyardV1,
    /// "Target artifact card with mana value N or less from your graveyard"
    /// (Goblin Engineer).
    ArtifactCardInOwnGraveyardManaValueAtMostV1(u8),
    /// "Target creature card from a graveyard" (Reanimate, Animate Dead).
    CreatureCardInAGraveyardV1,
    /// "Up to three target land cards from your graveyard" (Life from the
    /// Loam): distinct targets, none required.
    UpToThreeLandCardsInOwnGraveyardV1,
    /// "Target artifact a player controls and target artifact card in that
    /// player's graveyard" (Goblin Welder).
    ArtifactThenArtifactCardInItsControllersGraveyardV1,
    /// "Target nonland permanent with mana value N or less", any
    /// controller (Abrupt Decay). Wave E7b's filters follow
    /// (`eternal_vintage_e7b_v1::targets`).
    NonlandPermanentManaValueAtMostV1(u8),
    /// "Target permanent an opponent controls" (Assassin's Trophy).
    OpponentPermanentV1,
    /// "Any number of target spells" (Mindbreak Trap): distinct spells,
    /// none required.
    AnyNumberOfSpellsV1,
    /// "Up to one target creature spell or planeswalker spell" (Subtlety).
    UpToOneCreatureOrPlaneswalkerSpellV1,
    /// "Target land card from a graveyard" (Deathrite Shaman).
    LandCardInAGraveyardV1,
    /// "Target instant or sorcery card from a graveyard" (Deathrite
    /// Shaman).
    InstantOrSorceryCardInAGraveyardV1,
    /// "Up to one target land card from your graveyard" (Wrenn and Six).
    UpToOneLandCardInOwnGraveyardV1,
    /// "Target land card from your graveyard" (Carnivorous Cultivator).
    LandCardInOwnGraveyardV1,
    /// "Up to one target creature with trample or haste" (Minsc & Boo).
    UpToOneCreatureWithTrampleOrHasteV1,
    /// A mandatory first any-target, then zero to two OTHER any-targets.
    /// Slots remain ordered even when an earlier target becomes illegal.
    OneToThreeDistinctAnyTargetsV1,
    /// Zero to two distinct creatures the targeting player controls.
    UpToTwoControlledCreatures,
    /// Zero to two distinct artifacts and/or creatures that player controls.
    UpToTwoControlledArtifactsOrCreatures,
    /// One physical creature card put into any graveyard during this turn.
    CreatureCardPutIntoGraveyardThisTurnV1,
    /// Imprisoned in the Moon's exact battlefield union.
    CreatureLandOrPlaneswalkerV1,
    ArtifactEnchantmentOrFlyingCreatureV1,
    UpToEightCreaturesOrPlaneswalkersV74,
    /// Zero or one creature controlled by the targeting player.
    UpToOneControlledCreatureV1,
    /// "Target creature or Vehicle" (Ride's End), any controller.
    CreatureOrVehicleV1,
    /// "Another target permanent" (Flickerwisp). Wave E8a's filters follow
    /// (`eternal_legacy_e8a_v1::targets`).
    AnotherPermanentV1,
    /// "Up to one target artifact or enchantment" (Loran of the Third
    /// Path).
    UpToOneArtifactOrEnchantmentV1,
    /// "Up to one target artifact, creature, or enchantment" (Teferi, Time
    /// Raveler).
    UpToOneArtifactCreatureOrEnchantmentV1,
    /// "Target artifact or creature" (Chandra, Chill of Compliance).
    ArtifactOrCreatureV1,
    /// "Up to one target nonbasic land" (White Orchid Phantom).
    UpToOneNonbasicLandV1,
    /// "Up to one target nonland, nontoken permanent you don't control with
    /// mana value N or less" (Skyclave Apparition).
    UpToOneOpponentNonlandNontokenManaValueAtMostV1(u8),
    /// "Target opponent and up to one target creature they control" (Cloak
    /// and Dagger, Entwined).
    OpponentThenUpToOneTheirCreatureV1,
    /// "For each opponent, up to one target creature or planeswalker that
    /// player controls" in a two-player game (Lich's Relic).
    UpToOneOpponentCreatureOrPlaneswalkerV1,
    /// "Target creature you control" then "up to one target creature you
    /// don't control" (Bridgeworks Battle). Wave E9b's filters follow
    /// (`eternal_e9b_v1::targets`).
    ControlledCreatureThenUpToOneOpponentCreatureV1,
    /// "Two target creatures": two different creatures (Step Through).
    TwoDistinctCreaturesV1,
    /// "Up to one target noncreature, nonland permanent an opponent controls
    /// with mana value N or less" (Thief of Existence).
    UpToOneOpponentNoncreatureNonlandPermanentManaValueAtMostV1(u8),
    /// "4 damage divided as you choose among any number of target creatures
    /// and/or planeswalkers" (Fury): four picks, one point of damage each,
    /// and a creature may be picked again. Wave E9a's filters follow
    /// (`eternal_legacy_e9a_v1::targets`).
    DividedFourDamageCreaturesOrPlaneswalkersV1,
    /// "X damage divided as you choose among up to two target creatures
    /// and/or planeswalkers" (Shatterskull Smashing).
    DividedXDamageUpToTwoV1,
    /// "Up to one target player" (Endurance).
    UpToOnePlayerV1,
    /// "Up to one target permanent card in your graveyard that was put there
    /// from the battlefield this turn" (Samwise the Stouthearted).
    UpToOnePermanentCardDiedThisTurnV1,
    /// "Target creature with power less than or equal to the number of
    /// treasure counters on this enchantment" (Legacy's Allure). Premodern
    /// wave P1b's filters follow (`eternal_premodern_p1b_v1::targets`).
    CreaturePowerAtMostTreasureCountersV1,
    /// "Target Assembly-Worker creature" (Mishra's Factory).
    AssemblyWorkerCreatureV1,
    /// "2 damage divided as you choose among one or two targets" (Fire):
    /// two picks among creatures, planeswalkers and players, one point of
    /// damage each; a target may be picked twice. Premodern wave P1a's
    /// filters follow (`eternal_premodern_p1a_v1::targets`).
    DividedTwoDamageAnyTargetsV1,
    /// "Target creature with mana value N or less" (Smother).
    CreatureManaValueAtMostV1(u8),
    /// "Target player shuffles up to three target cards from their graveyard
    /// into their library" (Gaea's Blessing): a player, then up to three
    /// cards in that player's graveyard. Premodern wave P2a's filters follow
    /// (`eternal_premodern_p2a_v1::targets`).
    PlayerThenUpToThreeOfTheirGraveyardCardsV1,
    /// "Target artifact defending player controls" (Goblin Vandal).
    OpponentArtifactV1,
    /// "Target artifact or land" (Pillage). Premodern wave P2d's filters
    /// follow (`eternal_premodern_p2d_v1::targets`).
    ArtifactOrLandV1,
    /// "Target permanent you control" (Devoted Caretaker).
    ControlledPermanentV1,
    /// "Target player shuffles up to two target cards from their graveyard
    /// into their library" (Krosan Reclamation) and "exile two target
    /// lands" (Petradon): Premodern wave P2c's filters
    /// (`eternal_premodern_p2c_v1::targets`).
    PlayerThenUpToTwoOfTheirGraveyardCardsV1,
    TwoLandsV1,
    /// A filter of eternal wave S1d (`eternal_sideboard_s1d_v1::targets`).
    S1dV1(crate::eternal_sideboard_s1d_v1::targets::S1dTargetV1),
    /// "Target creature or planeswalker with mana value N or less" (Long
    /// Goodbye). Wave S1c's filters follow
    /// (`eternal_sideboard_s1c_v1::targets`).
    CreatureOrPlaneswalkerManaValueAtMostV1(u8),
    /// "Target creature or enchantment an opponent controls" (Feed the
    /// Swarm).
    OpponentCreatureOrEnchantmentV1,
    /// "Target noncreature artifact or noncreature enchantment" (Haywire
    /// Mite). Sideboard wave S1a's filters follow
    /// (`eternal_sideboard_s1a_v1::targets`).
    NoncreatureArtifactOrEnchantmentV1,
    /// "Target black or red permanent" (Celestial Purge).
    BlackOrRedPermanentV1,
    /// "Target creature with power or toughness 1 or less" (Warping Wail).
    CreaturePowerOrToughnessAtMostOneV1,
    /// "Up to two target artifacts and/or enchantments" (Force of Vigor).
    UpToTwoArtifactsOrEnchantmentsV1,
    /// "Target enchantment, instant, or sorcery spell" (Swan Song).
    EnchantmentInstantOrSorcerySpellV1,
    /// "Target card in a graveyard other than a basic land card" (Surgical
    /// Extraction).
    NonbasicLandCardInAGraveyardV1,
    /// "4 damage divided among any number of target creatures"
    /// (Pyrokinesis): four picks, one point each. Wave S1b's filters follow
    /// (`eternal_sideboard_s1b_v1::targets`); Stern Dismissal and Extirpate
    /// use S1c's and S1a's filters above.
    DividedFourDamageCreaturesV1,
    /// "Target creature or Vehicle you control" (Perilous Snare).
    ControlledCreatureOrVehicleV1,
    /// "Target nonblack creature with mana value X" for a fixed X
    /// (Plaguebearer): Premodern wave P3b's filter
    /// (`eternal_premodern_p3b_v1::targets`).
    NonblackCreatureManaValueV1(u8),
    /// "Distribute two -2/-1 counters among one or two target creatures"
    /// (Contagion): two picks, one counter each. Premodern wave P3f's
    /// filter (`eternal_premodern_p3f_v1::targets`).
    DividedTwoCountersCreaturesV1,
    /// "Up to one target artifact, creature, or planeswalker an opponent
    /// controls" (Azure Beastbinder). Vintage wave S1e's filter
    /// (`eternal_sideboard_s1e_v1::targets`).
    UpToOneOpponentArtifactCreatureOrPlaneswalkerV1,
    /// "Target noncreature permanent" (Extinguisher Battleship). Legacy
    /// sideboard wave S1m's filters follow
    /// (`eternal_sideboard_s1m_v1::targets`).
    NoncreaturePermanentV1,
    /// Fiery Confluence's chosen "Destroy target artifact" modes: this many
    /// "target artifact" slots, each of which may name an artifact another
    /// slot named (700.2d).
    RepeatableArtifactsV1(u8),
    /// Auramancer (Premodern wave P3h): "target enchantment card from your
    /// graveyard".
    EnchantmentCardInOwnGraveyardV1,
    /// Apostle's Blessing (wave S1n): "target artifact or creature you
    /// control".
    ControlledArtifactOrCreatureV1,
    /// Kiora's Dismissal (wave S1n): "any number of target enchantments".
    AnyNumberEnchantmentsV1,
    /// "Target creature spell with power or toughness 2 or less" (Stern
    /// Scolding, Vintage Cube wave C1a).
    CreatureSpellPowerOrToughnessAtMostTwoV1,
    /// A filter of eternal wave C1c (`eternal_cube_c1c_v1::targets`).
    C1cV1(crate::eternal_cube_c1c_v1::targets::C1cTargetV1),
    /// A filter of eternal wave C1a (`eternal_cube_c1a_v1::targets`).
    C1aV1(crate::eternal_cube_c1a_v1::targets::C1aTargetV1),
    /// A filter of eternal wave C1b (`eternal_cube_c1b_v1::targets`).
    C1bV1(crate::eternal_cube_c1b_v1::targets::C1bTargetV1),
    /// A filter of eternal wave C2c (`eternal_cube_c2c_v1::targets`).
    C2cV1(crate::eternal_cube_c2c_v1::targets::C2cTargetV1),
    /// A filter of eternal wave C4c (`eternal_cube_c4c_v1::targets`).
    C4cV1(crate::eternal_cube_c4c_v1::targets::C4cTargetV1),
    /// A filter of eternal wave C4a (`eternal_cube_c4a_v1::targets`).
    C4aV1(crate::eternal_cube_c4a_v1::targets::C4aTargetV1),
    /// A filter of eternal wave S1o (`eternal_sideboard_s1o_v1::targets`).
    S1oV1(crate::eternal_sideboard_s1o_v1::targets::S1oTargetV1),
    /// A filter of eternal wave S1q (`eternal_sideboard_s1q_v1::targets`).
    S1qV1(crate::eternal_sideboard_s1q_v1::targets::S1qTargetV1),
    /// Metamorphosis Fanatic: zero or one creature card from your graveyard.
    UpToOneCreatureCardInOwnGraveyardV1,
    /// Night Nurse: a permanent card put into your graveyard this turn.
    PermanentCardInOwnGraveyardThisTurnV1,
    /// Exactly one tapped creature, controlled by either player.
    TappedCreatureV1,
    /// Zero, one or two distinct lands, controlled by either player.
    UpToTwoLandsV1,
    /// Questing Beast: "target planeswalker that player controls" (opponent's
    /// planeswalker in a two-player game). Appended for Vintage Cube wave C7b.
    OpponentPlaneswalkerV1,
    /// Guardian Scalelord: a nonland permanent card in your graveyard with
    /// mana value at most the attacking creature's power.
    NonlandPermanentCardInOwnGraveyardManaValueAtMostSourcePowerV1,
    /// Regrowth (Vintage Cube wave C8a): "target card from your graveyard".
    CardInOwnGraveyardV1,
    /// Saheeli, Sublime Artificer (-2): target artifact you control, then
    /// another target artifact or creature you control. Appended for Vintage
    /// Cube wave C8b.
    ControlledArtifactThenAnotherControlledArtifactOrCreatureV1,
    /// A filter of eternal wave C8c (`eternal_cube_c8c_v1::targets`).
    C8cV1(crate::eternal_cube_c8c_v1::targets::C8cTargetV1),
    /// A filter of eternal wave C9a (`eternal_cube_c9a_v1::targets`).
    C9aV1(crate::eternal_cube_c9a_v1::targets::C9aTargetV1),
    /// A filter of eternal wave C9c (`eternal_cube_c9c_v1::targets`).
    C9cV1(crate::eternal_cube_c9c_v1::targets::C9cTargetV1),
    /// Alter Reality (Premodern wave P3i): "target spell or permanent".
    /// Appended to preserve existing target discriminants.
    SpellOrPermanentV1,
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW06V1(crate::popular_w06_v1::TargetsV1),
    /// Obsidian Charmaw's mandatory target.
    #[cfg(feature = "popular-202612-fixtures")]
    OpponentNonbasicLandV1,
    /// Modular targets a permanent with both types.
    #[cfg(feature = "popular-202612-fixtures")]
    ArtifactCreatureV1,
    #[cfg(feature = "popular-202612-fixtures")]
    PopularW07V1(crate::popular_w07_v1::TargetV1),
}

impl StandardTargetV1 {
    /// How many targets this filter takes, and how many at least.
    pub(crate) fn counts(self) -> (u8, u8) {
        if let Some(counts) = crate::eternal_sideboard_s1d_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1b_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_legacy_e9a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p1b_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p2a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p2d_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p2c_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p1a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p3b_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p3f_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1e_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1m_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_premodern_p3h_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1n_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c1c_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c1a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c1b_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c2c_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c4c_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c4a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1o_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_sideboard_s1q_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c8c_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c9a_v1::targets::counts(self) {
            return counts;
        }
        if let Some(counts) = crate::eternal_cube_c9c_v1::targets::counts(self) {
            return counts;
        }
        match self {
            #[cfg(feature = "popular-202612-fixtures")]
            Self::PopularW06V1(filter) => {
                let count = filter.slots().len() as u8;
                (count, count)
            }
            Self::UpToTwoAnyTargets
            | Self::UpToTwoControlledCreatures
            | Self::UpToTwoControlledArtifactsOrCreatures => (2, 0),
            Self::OneToThreeDistinctAnyTargetsV1 => (3, 1),
            Self::UpToOneCreature | Self::UpToOneControlledCreatureV1 => (1, 0),
            Self::UpToEightCreaturesOrPlaneswalkersV74 => (8, 0),
            Self::TwoCreaturesV1 | Self::TwoDistinctCreaturesV1 => (2, 2),
            Self::ControlledCreatureThenUpToOneOpponentCreatureV1 => (2, 1),
            Self::UpToOneOpponentNoncreatureNonlandPermanentManaValueAtMostV1(_) => (1, 0),
            Self::OneOrTwoAnyTargetsV1 => (2, 1),
            Self::AnyNumberControlledNonlandNontokenPermanentsV1 => (64, 0),
            Self::UpToOneNoncreatureArtifactV1 => (1, 0),
            Self::PlayerThenArtifactV1
            | Self::PlayerThenCreatureV1
            | Self::ArtifactThenCreatureV1
            | Self::PlayerThenPlayerV1
            | Self::ControlledArtifactOrCreatureThenOpponentSmallCreatureV1 => (2, 2),
            Self::PlayerThenGraveyardCardsV1 | Self::CreatureThenGraveyardCardsV1 => (64, 1),
            Self::UpToOneColoredPermanentV1 => (1, 0),
            Self::UpToThreeLandCardsInOwnGraveyardV1 => (3, 0),
            Self::ArtifactThenArtifactCardInItsControllersGraveyardV1 => (2, 2),
            Self::UpToOneOtherNonlandPermanentV1 => (1, 0),
            Self::TwoControlledArtifactsCreaturesOrLandsV1 => (2, 2),
            Self::UpToOneOpponentCreatureV1 => (1, 0),
            Self::AnyNumberOfSpellsV1 => (64, 0),
            Self::UpToOneCreatureOrPlaneswalkerSpellV1
            | Self::UpToOneLandCardInOwnGraveyardV1
            | Self::UpToOneCreatureWithTrampleOrHasteV1 => (1, 0),
            Self::UpToOneArtifactOrEnchantmentV1
            | Self::UpToOneArtifactCreatureOrEnchantmentV1
            | Self::UpToOneNonbasicLandV1
            | Self::UpToOneOpponentNonlandNontokenManaValueAtMostV1(_)
            | Self::UpToOneOpponentCreatureOrPlaneswalkerV1 => (1, 0),
            Self::OpponentThenUpToOneTheirCreatureV1 => (2, 1),
            Self::CreaturesThenNonlandPermanentsV1 {
                creatures,
                permanents,
            } => {
                let count = creatures.saturating_add(permanents);
                (count, count)
            }
            Self::UpToOneCreatureCardInOwnGraveyardV1 => (1, 0),
            Self::UpToTwoLandsV1 => (2, 0),
            Self::ControlledArtifactThenAnotherControlledArtifactOrCreatureV1 => (2, 2),
            _ => (1, 1),
        }
    }
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
mod kaito_target_prerequisite_tests {
    use super::*;

    #[test]
    fn optional_controlled_creature_domain_preserves_controller_and_old_filter_both_seats() {
        for actor in [PlayerId::P0, PlayerId::P1] {
            // Native scene primitives test the target domain, not a Kaito cast.
            let mut state = crate::extra_turn_v1::tests::ready(actor);
            let controlled = crate::policy_observation_v6::tests::put(
                &mut state,
                actor,
                "Llanowar Elves",
                Zone::Battlefield,
            );
            let opposing = crate::policy_observation_v6::tests::put(
                &mut state,
                actor.opponent(),
                "Llanowar Elves",
                Zone::Battlefield,
            );
            crate::policy_observation_v6::tests::put(
                &mut state,
                actor,
                "Forest",
                Zone::Battlefield,
            );
            let filter = StandardTargetV1::UpToOneControlledCreatureV1;
            assert_eq!(filter.counts(), (1, 0));
            assert_eq!(
                legal_targets(filter, actor, None, None, &[], &state),
                [Target::Object(controlled)]
            );
            let old = legal_targets(
                StandardTargetV1::UpToOneCreature,
                actor,
                None,
                None,
                &[],
                &state,
            );
            assert_eq!(old.len(), 2);
            assert!(old.contains(&Target::Object(controlled)));
            assert!(old.contains(&Target::Object(opposing)));
            let restored: GameState =
                serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
            assert_eq!(
                legal_targets(filter, actor, None, None, &[], &restored),
                [Target::Object(controlled)]
            );
        }
    }
}

impl StandardTargetV1 {
    /// For a filter whose slots take different kinds of targets, the card
    /// type target slot `slot` takes, or `None` for a player slot.
    pub(crate) fn slot_kind(self, slot: usize) -> Option<Option<CardType>> {
        match (self, slot) {
            #[cfg(feature = "popular-202612-fixtures")]
            (Self::PopularW06V1(filter), index)
                if matches!(
                    filter.slots().get(index),
                    Some(
                        crate::card_def::TargetSpec::AnyPlayer
                            | crate::card_def::TargetSpec::AnyTarget
                    )
                ) =>
            {
                Some(None)
            }
            (Self::PlayerThenArtifactV1 | Self::PlayerThenCreatureV1, 0)
            | (Self::PlayerThenPlayerV1, 0 | 1)
            | (Self::PlayerThenGraveyardCardsV1, 0)
            | (Self::PlayerThenUpToThreeOfTheirGraveyardCardsV1, 0)
            | (Self::PlayerThenUpToTwoOfTheirGraveyardCardsV1, 0)
            | (Self::OpponentThenUpToOneTheirCreatureV1, 0)
            | (Self::UpToOnePlayerV1, 0) => Some(None),
            (Self::PlayerThenArtifactV1, 1) | (Self::ArtifactThenCreatureV1, 0) => {
                Some(Some(CardType::Artifact))
            }
            (
                Self::PlayerThenCreatureV1
                | Self::ArtifactThenCreatureV1
                | Self::OpponentThenUpToOneTheirCreatureV1,
                1,
            ) => Some(Some(CardType::Creature)),
            _ => None,
        }
    }

    /// Whether this filter's slots take different kinds of targets.
    pub(crate) fn per_slot(self) -> bool {
        matches!(
            self,
            Self::PlayerThenArtifactV1 | Self::PlayerThenCreatureV1 | Self::ArtifactThenCreatureV1
        )
    }

    fn in_graveyard(self) -> bool {
        matches!(
            self,
            Self::InstantOrSorceryCardInOwnGraveyard
                | Self::CardInAGraveyard
                | Self::CreatureCardPutIntoGraveyardThisTurnV1
                | Self::ArtifactCardInOwnGraveyardV1
                | Self::ArtifactCardInOwnGraveyardManaValueAtMostV1(_)
                | Self::CreatureCardInAGraveyardV1
                | Self::UpToThreeLandCardsInOwnGraveyardV1
                | Self::CardInOwnGraveyardV1
        ) || crate::eternal_sideboard_s1d_v1::targets::in_graveyard(self)
            || crate::eternal_vintage_e7b_v1::targets::in_graveyard(self)
            || crate::eternal_legacy_e9a_v1::targets::in_graveyard(self)
            || crate::eternal_sideboard_s1a_v1::targets::in_graveyard(self)
            || crate::eternal_premodern_p3h_v1::targets::in_graveyard(self)
            || crate::eternal_sideboard_s1o_v1::targets::in_graveyard(self)
            || crate::eternal_cube_c6b_v1::targets::owns(self)
            || crate::eternal_cube_c7c_v1::targets::owns(self)
    }

    /// Wave E7a's filters (`eternal_legacy_e7a_v1`).
    fn eternal_e7a(self) -> bool {
        matches!(
            self,
            Self::ArtifactCardInOwnGraveyardV1
                | Self::ArtifactCardInOwnGraveyardManaValueAtMostV1(_)
                | Self::CreatureCardInAGraveyardV1
                | Self::UpToThreeLandCardsInOwnGraveyardV1
                | Self::ArtifactThenArtifactCardInItsControllersGraveyardV1
        )
    }

    /// Filters whose targets are spells on the stack.
    fn on_stack(self) -> bool {
        #[cfg(feature = "popular-202612-fixtures")]
        if let Self::PopularW06V1(filter) = self {
            return filter.stack_only();
        }
        matches!(
            self,
            Self::InstantOrSorcerySpellV1
                | Self::SpellWithSingleTargetV1
                | Self::TriggeredAbilityOrColorlessSpellV1
                | Self::CreatureSpellPowerOrToughnessAtMostTwoV1
        ) || crate::eternal_sideboard_s1d_v1::targets::on_stack(self)
            || crate::eternal_vintage_e7b_v1::targets::on_stack(self)
            || crate::eternal_sideboard_s1a_v1::targets::on_stack(self)
    }
}

/// The zone a `TargetSpec::StandardV1` target is chosen in.
pub(crate) fn target_zone(target: StandardTargetV1) -> Zone {
    #[cfg(feature = "popular-202612-fixtures")]
    if let StandardTargetV1::PopularW07V1(filter) = target {
        return filter.zone();
    }
    if target.in_graveyard() {
        Zone::Graveyard
    } else if target.on_stack() {
        Zone::Stack
    } else {
        Zone::Battlefield
    }
}

/// Whether an object target of `target` may be in `zone`. Sink into
/// Stupor's filter takes a spell or a permanent.
pub(crate) fn target_zone_allows(target: StandardTargetV1, zone: Zone) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if let StandardTargetV1::PopularW06V1(filter) = target {
        return filter.slots().iter().any(|slot| match slot {
            crate::card_def::TargetSpec::AnySpellOnStack => zone == Zone::Stack,
            crate::card_def::TargetSpec::StandardV1(inner) => target_zone_allows(*inner, zone),
            crate::card_def::TargetSpec::AnyTarget => zone == Zone::Battlefield,
            _ => false,
        });
    }
    zone == target_zone(target)
        || crate::eternal_cube_c1c_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c1a_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c1b_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c2c_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c4c_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c4a_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c8c_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c9a_v1::targets::zone_allows(target, zone)
        || crate::eternal_cube_c9c_v1::targets::zone_allows(target, zone)
        || (matches!(
            target,
            StandardTargetV1::OpponentSpellOrNonlandPermanentV1
                | StandardTargetV1::SpellOrPermanentV1
        ) && zone == Zone::Stack)
        || (matches!(
            target,
            StandardTargetV1::PlayerThenGraveyardCardsV1
                | StandardTargetV1::PlayerThenUpToThreeOfTheirGraveyardCardsV1
                | StandardTargetV1::PlayerThenUpToTwoOfTheirGraveyardCardsV1
                | StandardTargetV1::CreatureThenGraveyardCardsV1
                | StandardTargetV1::ArtifactThenArtifactCardInItsControllersGraveyardV1
        ) && zone == Zone::Graveyard)
}

/// The legal choices of wave E7a's filters after the already chosen
/// `prefix`, or `None` for every other filter.
fn eternal_e7a_legal_targets(
    target: StandardTargetV1,
    controller: PlayerId,
    prefix: &[Target],
    state: &GameState,
) -> Option<Vec<Target>> {
    use StandardTargetV1 as S;
    if !target.eternal_e7a() {
        return None;
    }
    let graveyard = |player: PlayerId, filter: StandardTargetV1| {
        state.players[player.index()]
            .graveyard
            .iter()
            .copied()
            .filter(|&card| {
                crate::eternal_legacy_e7a_v1::graveyard_target_matches(
                    filter, controller, card, state,
                )
            })
            .map(Target::Object)
            .filter(|candidate| !prefix.contains(candidate))
            .collect::<Vec<_>>()
    };
    Some(match (target, prefix.len()) {
        (
            S::ArtifactCardInOwnGraveyardV1 | S::ArtifactCardInOwnGraveyardManaValueAtMostV1(_),
            0,
        ) => graveyard(controller, target),
        (S::UpToThreeLandCardsInOwnGraveyardV1, slot) if slot < 3 => graveyard(controller, target),
        (S::CreatureCardInAGraveyardV1, 0) => [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .flat_map(|player| graveyard(player, target))
            .collect(),
        (S::ArtifactThenArtifactCardInItsControllersGraveyardV1, 0) => [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
            .filter(|&id| {
                state.objects.get(id).zone == Zone::Battlefield
                    && crate::engine::object_has_type(state, id, CardType::Artifact)
            })
            .map(Target::Object)
            .collect(),
        (S::ArtifactThenArtifactCardInItsControllersGraveyardV1, 1) => {
            let Some(Target::Object(artifact)) = prefix.first().copied() else {
                return Some(Vec::new());
            };
            let player = state.objects.get(artifact).controller;
            state.players[player.index()]
                .graveyard
                .iter()
                .copied()
                .filter(|&card| {
                    let live = state.objects.get(card);
                    live.owner == player
                        && !live.v4.is_token
                        && live.spell_copy_origin.is_none()
                        && CARD_DEFS[live.card_def as usize].has_type(CardType::Artifact)
                })
                .map(Target::Object)
                .collect()
        }
        _ => Vec::new(),
    })
}

/// The legal choices of wave E5a's slot-dependent filters after the
/// already chosen `prefix`, or `None` for every other filter.
fn eternal_e5a_legal_targets(
    target: StandardTargetV1,
    controller: PlayerId,
    prefix: &[Target],
    state: &GameState,
) -> Option<Vec<Target>> {
    use StandardTargetV1 as S;
    let battlefield = || {
        [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
            .filter(|&id| state.objects.get(id).zone == Zone::Battlefield)
    };
    let has = |id, card_type| crate::engine::object_has_type(state, id, card_type);
    let players = || [PlayerId::P0, PlayerId::P1].map(Target::Player).to_vec();
    let graveyard_cards = || {
        [PlayerId::P0, PlayerId::P1]
            .into_iter()
            .flat_map(|player| state.players[player.index()].graveyard.iter().copied())
            .filter(|&id| !state.objects.get(id).v4.is_token)
            .map(Target::Object)
            .filter(|candidate| !prefix.contains(candidate))
            .collect::<Vec<_>>()
    };
    Some(match (target, prefix.len()) {
        (S::PlayerThenPlayerV1, 0 | 1) | (S::PlayerThenGraveyardCardsV1, 0) => players(),
        (S::CreatureThenGraveyardCardsV1, 0) => battlefield()
            .filter(|&id| has(id, CardType::Creature))
            .map(Target::Object)
            .collect(),
        (S::PlayerThenGraveyardCardsV1 | S::CreatureThenGraveyardCardsV1, slot) if slot < 64 => {
            graveyard_cards()
        }
        (S::UpToOneColoredPermanentV1, 0) => battlefield()
            .filter(|&id| crate::engine::object_color_mask(state, id) & 0b1_1111 != 0)
            .map(Target::Object)
            .collect(),
        (S::ControlledArtifactOrCreatureThenOpponentSmallCreatureV1, 0) => battlefield()
            .filter(|&id| {
                state.objects.get(id).controller == controller
                    && (has(id, CardType::Artifact) || has(id, CardType::Creature))
            })
            .map(Target::Object)
            .collect(),
        (S::ControlledArtifactOrCreatureThenOpponentSmallCreatureV1, 1) => battlefield()
            .filter(|&id| {
                state.objects.get(id).controller != controller
                    && has(id, CardType::Creature)
                    && crate::engine::effective_power(state, id) <= 3
            })
            .map(Target::Object)
            .collect(),
        (
            S::PlayerThenPlayerV1
            | S::PlayerThenGraveyardCardsV1
            | S::CreatureThenGraveyardCardsV1
            | S::UpToOneColoredPermanentV1
            | S::ControlledArtifactOrCreatureThenOpponentSmallCreatureV1,
            _,
        ) => Vec::new(),
        _ => return None,
    })
}

/// Whether the stack spell `source` (not the one being announced) matches
/// a spell filter for `controller`.
fn stack_spell_matches(
    target: StandardTargetV1,
    controller: PlayerId,
    source: ObjectId,
    state: &GameState,
) -> bool {
    let announcing = state
        .engine
        .pending_cast
        .as_ref()
        .map(|pending| pending.spell);
    if Some(source) == announcing {
        return false;
    }
    let Some(item) = state
        .stack
        .iter()
        .find(|item| item.kind == crate::state::StackItemKind::Spell && item.source == source)
    else {
        return false;
    };
    match target {
        StandardTargetV1::InstantOrSorcerySpellV1 => {
            crate::engine::stack_spell_has_type(state, item, CardType::Instant)
                || crate::engine::stack_spell_has_type(state, item, CardType::Sorcery)
        }
        StandardTargetV1::SpellWithSingleTargetV1 => item.targets.len() == 1,
        StandardTargetV1::CreatureSpellPowerOrToughnessAtMostTwoV1 => {
            crate::eternal_cube_c1a_v1::creature_spell_power_or_toughness_at_most_two(state, item)
        }
        StandardTargetV1::EnchantmentInstantOrSorcerySpellV1 => {
            crate::eternal_sideboard_s1a_v1::targets::spell_matches(state, item)
        }
        StandardTargetV1::OpponentSpellOrNonlandPermanentV1 => item.controller != controller,
        StandardTargetV1::SpellOrPermanentV1 => true,
        StandardTargetV1::TriggeredAbilityOrColorlessSpellV1 => {
            crate::eternal_e5a_v1::is_colorless(state, source)
        }
        _ => false,
    }
}

/// The legal choices for `target`, in battlefield or graveyard order, after
/// the already chosen `prefix`.
pub(crate) fn legal_targets(
    target: StandardTargetV1,
    controller: PlayerId,
    source: Option<(ObjectId, u32)>,
    text_color_origin: Option<crate::text_color_change_v1::TargetOriginV1>,
    prefix: &[Target],
    state: &GameState,
) -> Vec<Target> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let StandardTargetV1::PopularW06V1(filter) = target {
        return filter.legal(controller, source, text_color_origin, prefix.len(), state);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let StandardTargetV1::PopularW07V1(filter) = target {
        return filter.legal(controller, source, prefix, state);
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1d_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = eternal_e5a_legal_targets(target, controller, prefix, state) {
        return targets;
    }
    if let Some(targets) = eternal_e7a_legal_targets(target, controller, prefix, state) {
        return targets;
    }
    if let Some(targets) = crate::eternal_vintage_e7b_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) = crate::eternal_legacy_e8a_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1b_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_e9b_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_legacy_e9a_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p1b_v1::targets::legal_targets(target, source, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p2a_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p2d_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p2c_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1a_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p1a_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_premodern_p3b_v1::targets::legal_targets(
        target,
        text_color_origin,
        prefix,
        state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p3f_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1e_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1m_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_premodern_p3h_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1n_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1c_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c1c_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_cube_c1a_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c1b_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_cube_c2c_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c4c_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c4a_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_sideboard_s1o_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_sideboard_s1q_v1::targets::legal_targets(target, prefix, state)
    {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c6b_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_cube_c7c_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c8b_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if let Some(targets) = crate::eternal_cube_c8c_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) = crate::eternal_cube_c9a_v1::targets::legal_targets(
        target, controller, source, prefix, state,
    ) {
        return targets;
    }
    if let Some(targets) =
        crate::eternal_cube_c9c_v1::targets::legal_targets(target, controller, prefix, state)
    {
        return targets;
    }
    if target.per_slot() {
        return match target.slot_kind(prefix.len()) {
            Some(None) => [PlayerId::P0, PlayerId::P1].map(Target::Player).to_vec(),
            Some(Some(card_type)) => [PlayerId::P0, PlayerId::P1]
                .iter()
                .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
                .filter(|&id| crate::engine::object_has_type(state, id, card_type))
                .map(Target::Object)
                .collect(),
            None => Vec::new(),
        };
    }
    if let StandardTargetV1::CreaturesThenNonlandPermanentsV1 {
        creatures,
        permanents,
    } = target
    {
        // Each mode's "target" word may name an object another named.
        let slot = prefix.len();
        let wanted = if slot < usize::from(creatures) {
            Some(true)
        } else if slot < usize::from(creatures) + usize::from(permanents) {
            Some(false)
        } else {
            None
        };
        let Some(creature_slot) = wanted else {
            return Vec::new();
        };
        return [PlayerId::P0, PlayerId::P1]
            .iter()
            .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
            .filter(|&id| {
                if creature_slot {
                    crate::engine::object_has_type(state, id, CardType::Creature)
                } else {
                    !crate::engine::object_has_type(state, id, CardType::Land)
                }
            })
            .map(Target::Object)
            .collect();
    }
    if target == StandardTargetV1::TriggeredAbilityOrColorlessSpellV1 {
        let announcing = state
            .engine
            .pending_cast
            .as_ref()
            .map(|pending| pending.spell);
        return state
            .stack
            .iter()
            .filter(|item| item.v4.stack_item_id != crate::ids::StackItemId::default())
            .filter_map(|item| match item.kind {
                crate::state::StackItemKind::TriggeredAbility => {
                    Some(Target::StackItem(item.v4.stack_item_id))
                }
                crate::state::StackItemKind::Spell
                    if Some(item.source) != announcing
                        && source.is_none_or(|(id, _)| id != item.source)
                        && stack_spell_matches(target, controller, item.source, state) =>
                {
                    Some(Target::Object(item.source))
                }
                _ => None,
            })
            .filter(|candidate| !prefix.contains(candidate))
            .collect();
    }
    if matches!(
        target,
        StandardTargetV1::UpToTwoAnyTargets
            | StandardTargetV1::OneOrTwoAnyTargetsV1
            | StandardTargetV1::OneToThreeDistinctAnyTargetsV1
    ) {
        // 115.4: a creature, player or planeswalker; each target once.
        let players = [PlayerId::P0, PlayerId::P1].map(Target::Player);
        let permanents = [PlayerId::P0, PlayerId::P1]
            .iter()
            .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
            .filter(|&id| {
                crate::engine::object_has_type(state, id, CardType::Creature)
                    || crate::engine::object_has_type(state, id, CardType::Planeswalker)
            })
            .map(Target::Object);
        return players
            .into_iter()
            .chain(permanents)
            .filter(|candidate| !prefix.contains(candidate))
            .collect();
    }
    if target.on_stack()
        || matches!(
            target,
            StandardTargetV1::OpponentSpellOrNonlandPermanentV1
                | StandardTargetV1::SpellOrPermanentV1
        )
    {
        let spells = state
            .stack
            .iter()
            .filter(|item| item.kind == crate::state::StackItemKind::Spell)
            .map(|item| item.source)
            .filter(|&spell| stack_spell_matches(target, controller, spell, state))
            .filter(|&spell| source.is_none_or(|(id, _)| id != spell))
            .map(Target::Object);
        let permanents = if matches!(
            target,
            StandardTargetV1::OpponentSpellOrNonlandPermanentV1
                | StandardTargetV1::SpellOrPermanentV1
        ) {
            [PlayerId::P0, PlayerId::P1]
                .iter()
                .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
                .filter(|&id| target_matches(target, controller, id, state))
                .map(Target::Object)
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        return spells
            .chain(permanents)
            .filter(|candidate| !prefix.contains(candidate))
            .collect();
    }
    let candidates: Vec<ObjectId> = if matches!(
        target,
        StandardTargetV1::CardInAGraveyard
            | StandardTargetV1::CreatureCardPutIntoGraveyardThisTurnV1
    ) {
        [PlayerId::P0, PlayerId::P1]
            .iter()
            .flat_map(|player| state.players[player.index()].graveyard.iter().copied())
            .collect()
    } else if target.in_graveyard() {
        state.players[controller.index()].graveyard.clone()
    } else {
        [PlayerId::P0, PlayerId::P1]
            .iter()
            .flat_map(|player| state.players[player.index()].battlefield.iter().copied())
            .collect()
    };
    candidates
        .into_iter()
        .filter(|&id| {
            !matches!(
                target,
                StandardTargetV1::UpToEightCreaturesOrPlaneswalkersV74
                    | StandardTargetV1::UpToTwoLandsV1
                    | StandardTargetV1::UpToTwoControlledCreatures
                    | StandardTargetV1::UpToTwoControlledArtifactsOrCreatures
            ) || !prefix.contains(&Target::Object(id))
        })
        .filter(|&id| target_matches(target, controller, id, state))
        .filter(|&id| {
            target != StandardTargetV1::CrewedSourceThisTurn
                || source.is_some_and(|key| {
                    state.standard_v1.as_ref().is_some_and(|standard| {
                        standard.crew_members.iter().any(|(vehicle, members)| {
                            *vehicle == key
                                && members.iter().any(|binding| {
                                    binding.object == id
                                        && binding.expected_zone_change_count
                                            == state.objects.get(id).zone_change_count
                                })
                        })
                    })
                })
        })
        .filter(|&id| {
            !matches!(
                target,
                StandardTargetV1::AnotherNonlegendaryControlledCreature
                    | StandardTargetV1::AnotherNonlandPermanent
                    | StandardTargetV1::AnotherArtifactV1
                    | StandardTargetV1::UpToOneOtherNonlandPermanentV1
            ) || Some(id) != source.map(|(id, _)| id)
        })
        // "Any number of target" permanents are distinct (115.3), as are
        // Ghostly Flicker's two targets.
        .filter(|&id| {
            !matches!(
                target,
                StandardTargetV1::AnyNumberControlledNonlandNontokenPermanentsV1
                    | StandardTargetV1::TwoControlledArtifactsCreaturesOrLandsV1
            ) || !prefix.contains(&Target::Object(id))
        })
        .map(Target::Object)
        .collect()
}

/// Whether `object` satisfies `target` for `controller`.
pub(crate) fn target_matches(
    target: StandardTargetV1,
    controller: PlayerId,
    object: ObjectId,
    state: &GameState,
) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    #[cfg(feature = "popular-202612-fixtures")]
    if let StandardTargetV1::PopularW07V1(filter) = target {
        return filter.matches(controller, object, state);
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1d_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_vintage_e7b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_e9b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if target == StandardTargetV1::CreatureCardPutIntoGraveyardThisTurnV1 {
        return crate::effect::harvester_v1::eligible(state, object);
    }
    if let Some(matches) =
        crate::eternal_legacy_e8a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_legacy_e9a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p1b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) = crate::eternal_premodern_p2a_v1::targets::target_matches(target) {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p2c_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p2d_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p1a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p3b_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p3f_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1e_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1m_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_premodern_p3h_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1n_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c1c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c1a_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c1b_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c2c_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c4c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c4a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1o_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_sideboard_s1q_v1::targets::target_matches(target, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c6b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c7c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c8b_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c8c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c9a_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if let Some(matches) =
        crate::eternal_cube_c9c_v1::targets::target_matches(target, controller, object, state)
    {
        return matches;
    }
    if target == StandardTargetV1::CardInAGraveyard {
        return live.zone == Zone::Graveyard && !live.v4.is_token;
    }
    if target == StandardTargetV1::CardInOwnGraveyardV1 {
        return live.zone == Zone::Graveyard
            && live.owner == controller
            && !live.v4.is_token
            && live.spell_copy_origin.is_none();
    }
    if target == StandardTargetV1::ArtifactThenArtifactCardInItsControllersGraveyardV1 {
        return match live.zone {
            Zone::Battlefield => crate::engine::object_has_type(state, object, CardType::Artifact),
            Zone::Graveyard => {
                !live.v4.is_token && CARD_DEFS[live.card_def as usize].has_type(CardType::Artifact)
            }
            _ => false,
        };
    }
    if target.eternal_e7a() {
        return crate::eternal_legacy_e7a_v1::graveyard_target_matches(
            target, controller, object, state,
        );
    }
    if target.in_graveyard() {
        let def = &CARD_DEFS[live.card_def as usize];
        return live.zone == Zone::Graveyard
            && live.owner == controller
            && !live.v4.is_token
            && (def.has_type(CardType::Instant) || def.has_type(CardType::Sorcery));
    }
    if live.zone == Zone::Stack {
        return (target.on_stack()
            || matches!(
                target,
                StandardTargetV1::OpponentSpellOrNonlandPermanentV1
                    | StandardTargetV1::SpellOrPermanentV1
            ))
            && stack_spell_matches(target, controller, object, state);
    }
    if live.zone != Zone::Battlefield || target.on_stack() {
        return false;
    }
    let has = |card_type| crate::engine::object_has_type(state, object, card_type);
    match target {
        StandardTargetV1::UpToEightCreaturesOrPlaneswalkersV74 => {
            has(CardType::Creature) || has(CardType::Planeswalker)
        }
        StandardTargetV1::ArtifactEnchantmentOrFlyingCreatureV1 => {
            has(CardType::Artifact)
                || has(CardType::Enchantment)
                || has(CardType::Creature)
                    && crate::engine::has_effective_keyword(state, object, Keywords::FLYING)
        }
        StandardTargetV1::CreatureLandOrPlaneswalkerV1 => {
            has(CardType::Creature) || has(CardType::Land) || has(CardType::Planeswalker)
        }
        StandardTargetV1::OpponentNonlandPermanentManaValueAtMost(maximum) => {
            live.controller != controller
                && !has(CardType::Land)
                && mana_value(state, object) <= u16::from(maximum)
        }
        StandardTargetV1::OpponentNonlandPermanent => {
            live.controller != controller && !has(CardType::Land)
        }
        StandardTargetV1::OpponentArtifactOrCreature => {
            live.controller != controller && (has(CardType::Artifact) || has(CardType::Creature))
        }
        StandardTargetV1::ControlledArtifact => {
            live.controller == controller && has(CardType::Artifact)
        }
        StandardTargetV1::UpToTwoControlledCreatures
        | StandardTargetV1::UpToOneControlledCreatureV1 => {
            live.controller == controller && has(CardType::Creature)
        }
        StandardTargetV1::UpToTwoControlledArtifactsOrCreatures => {
            live.controller == controller && (has(CardType::Artifact) || has(CardType::Creature))
        }
        StandardTargetV1::AnotherNonlandPermanent => !has(CardType::Land),
        StandardTargetV1::UpToTwoAnyTargets
        | StandardTargetV1::OneOrTwoAnyTargetsV1
        | StandardTargetV1::OneToThreeDistinctAnyTargetsV1 => {
            has(CardType::Creature) || has(CardType::Planeswalker)
        }
        #[cfg(feature = "popular-202612-fixtures")]
        StandardTargetV1::ArtifactCreatureV1 => has(CardType::Artifact) && has(CardType::Creature),
        #[cfg(feature = "popular-202612-fixtures")]
        StandardTargetV1::OpponentNonbasicLandV1 => {
            live.controller != controller
                && has(CardType::Land)
                && !crate::engine::effective_supertypes(state, object)
                    .contains(&crate::card_def::Supertype::Basic)
        }
        StandardTargetV1::NonbasicLandV1 => {
            has(CardType::Land)
                && !crate::engine::effective_supertypes(state, object)
                    .contains(&crate::card_def::Supertype::Basic)
        }
        StandardTargetV1::UpToOneCreature
        | StandardTargetV1::CrewedSourceThisTurn
        | StandardTargetV1::TwoCreaturesV1 => has(CardType::Creature),
        StandardTargetV1::TappedOpponentCreature => {
            live.controller != controller && live.tapped && has(CardType::Creature)
        }
        StandardTargetV1::CardInAGraveyard
        | StandardTargetV1::CreatureCardPutIntoGraveyardThisTurnV1 => false,
        StandardTargetV1::AnotherNonlegendaryControlledCreature => {
            live.controller == controller
                && has(CardType::Creature)
                && !crate::engine::effective_supertypes(state, object)
                    .contains(&crate::card_def::Supertype::Legendary)
        }
        StandardTargetV1::InstantOrSorceryCardInOwnGraveyard => false,
        StandardTargetV1::OpponentSpellOrNonlandPermanentV1 => {
            live.controller != controller && !has(CardType::Land)
        }
        StandardTargetV1::InstantOrSorcerySpellV1 | StandardTargetV1::SpellWithSingleTargetV1 => {
            false
        }
        StandardTargetV1::AnotherArtifactV1 => has(CardType::Artifact),
        StandardTargetV1::AttackingClericRogueWarriorOrWizardV1 => {
            has(CardType::Creature)
                && state.engine.combat.attackers.contains(&object)
                && [
                    Subtype::Cleric,
                    Subtype::Rogue,
                    Subtype::Warrior,
                    Subtype::Wizard,
                ]
                .into_iter()
                .any(|subtype| crate::engine::has_effective_subtype(state, object, subtype))
        }
        StandardTargetV1::AnyNumberControlledNonlandNontokenPermanentsV1 => {
            live.controller == controller && !has(CardType::Land) && !live.v4.is_token
        }
        StandardTargetV1::UpToOneNoncreatureArtifactV1 => {
            has(CardType::Artifact) && !has(CardType::Creature)
        }
        // Slot-dependent; `legal_targets` decides by slot.
        StandardTargetV1::PlayerThenArtifactV1
        | StandardTargetV1::PlayerThenCreatureV1
        | StandardTargetV1::ArtifactThenCreatureV1
        | StandardTargetV1::ControlledArtifactOrCreatureThenOpponentSmallCreatureV1 => {
            has(CardType::Artifact) || has(CardType::Creature)
        }
        StandardTargetV1::UpToOneOtherNonlandPermanentV1 => !has(CardType::Land),
        StandardTargetV1::TriggeredAbilityOrColorlessSpellV1 => false,
        StandardTargetV1::CreaturesThenNonlandPermanentsV1 { .. } => {
            has(CardType::Creature) || !has(CardType::Land)
        }
        StandardTargetV1::TwoControlledArtifactsCreaturesOrLandsV1 => {
            live.controller == controller
                && (has(CardType::Artifact) || has(CardType::Creature) || has(CardType::Land))
        }
        StandardTargetV1::PlayerThenPlayerV1 | StandardTargetV1::PlayerThenGraveyardCardsV1 => {
            false
        }
        StandardTargetV1::CreatureThenGraveyardCardsV1 => has(CardType::Creature),
        StandardTargetV1::UpToOneColoredPermanentV1 => {
            crate::engine::object_color_mask(state, object) & 0b1_1111 != 0
        }
        StandardTargetV1::ForestV1 => {
            has(CardType::Land)
                && crate::engine::has_effective_subtype(state, object, Subtype::Forest)
        }
        StandardTargetV1::UpToOneOpponentCreatureV1 => {
            live.controller != controller && has(CardType::Creature)
        }
        StandardTargetV1::CreatureOrVehicleV1 => {
            has(CardType::Creature)
                || crate::engine::has_effective_subtype(state, object, Subtype::Vehicle)
        }
        // Graveyard filters, answered above.
        StandardTargetV1::ArtifactCardInOwnGraveyardV1
        | StandardTargetV1::ArtifactCardInOwnGraveyardManaValueAtMostV1(_)
        | StandardTargetV1::CreatureCardInAGraveyardV1
        | StandardTargetV1::UpToThreeLandCardsInOwnGraveyardV1
        | StandardTargetV1::ArtifactThenArtifactCardInItsControllersGraveyardV1 => false,
        // Answered by `eternal_vintage_e7b_v1::targets` above.
        StandardTargetV1::NonlandPermanentManaValueAtMostV1(_)
        | StandardTargetV1::OpponentPermanentV1
        | StandardTargetV1::AnyNumberOfSpellsV1
        | StandardTargetV1::UpToOneCreatureOrPlaneswalkerSpellV1
        | StandardTargetV1::LandCardInAGraveyardV1
        | StandardTargetV1::InstantOrSorceryCardInAGraveyardV1
        | StandardTargetV1::UpToOneLandCardInOwnGraveyardV1
        | StandardTargetV1::LandCardInOwnGraveyardV1
        | StandardTargetV1::UpToOneCreatureWithTrampleOrHasteV1 => false,
        // Answered by `eternal_legacy_e8a_v1::targets` above.
        StandardTargetV1::AnotherPermanentV1
        | StandardTargetV1::UpToOneArtifactOrEnchantmentV1
        | StandardTargetV1::UpToOneArtifactCreatureOrEnchantmentV1
        | StandardTargetV1::ArtifactOrCreatureV1
        | StandardTargetV1::UpToOneNonbasicLandV1
        | StandardTargetV1::UpToOneOpponentNonlandNontokenManaValueAtMostV1(_)
        | StandardTargetV1::OpponentThenUpToOneTheirCreatureV1
        | StandardTargetV1::UpToOneOpponentCreatureOrPlaneswalkerV1 => false,
        // Answered by `eternal_e9b_v1::targets` above.
        StandardTargetV1::ControlledCreatureThenUpToOneOpponentCreatureV1
        | StandardTargetV1::TwoDistinctCreaturesV1
        | StandardTargetV1::UpToOneOpponentNoncreatureNonlandPermanentManaValueAtMostV1(_) => false,
        // Answered by `eternal_legacy_e9a_v1::targets` above.
        StandardTargetV1::DividedFourDamageCreaturesOrPlaneswalkersV1
        | StandardTargetV1::DividedXDamageUpToTwoV1
        | StandardTargetV1::UpToOnePlayerV1
        | StandardTargetV1::UpToOnePermanentCardDiedThisTurnV1 => false,
        // Answered by `eternal_premodern_p1b_v1::targets` above.
        StandardTargetV1::CreaturePowerAtMostTreasureCountersV1
        | StandardTargetV1::AssemblyWorkerCreatureV1 => false,
        // Answered by `eternal_premodern_p2a_v1::targets` above.
        StandardTargetV1::PlayerThenUpToThreeOfTheirGraveyardCardsV1 => false,
        // Answered by `eternal_premodern_p1a_v1::targets` above.
        StandardTargetV1::DividedTwoDamageAnyTargetsV1
        | StandardTargetV1::CreatureManaValueAtMostV1(_)
        | StandardTargetV1::OpponentArtifactV1 => false,
        // Answered by `eternal_premodern_p2d_v1::targets` above.
        StandardTargetV1::ArtifactOrLandV1 | StandardTargetV1::ControlledPermanentV1 => false,
        // Answered by `eternal_premodern_p2c_v1::targets` above.
        StandardTargetV1::PlayerThenUpToTwoOfTheirGraveyardCardsV1
        | StandardTargetV1::TwoLandsV1 => false,
        // Answered by `eternal_sideboard_s1d_v1::targets` above.
        StandardTargetV1::S1dV1(_) => false,
        // Answered by `eternal_sideboard_s1c_v1::targets` above.
        StandardTargetV1::CreatureOrPlaneswalkerManaValueAtMostV1(_)
        | StandardTargetV1::OpponentCreatureOrEnchantmentV1 => false,
        // Answered by `eternal_sideboard_s1a_v1::targets` above or, for a
        // spell on the stack, by `stack_spell_matches`.
        StandardTargetV1::NoncreatureArtifactOrEnchantmentV1
        | StandardTargetV1::BlackOrRedPermanentV1
        | StandardTargetV1::CreaturePowerOrToughnessAtMostOneV1
        | StandardTargetV1::UpToTwoArtifactsOrEnchantmentsV1
        | StandardTargetV1::EnchantmentInstantOrSorcerySpellV1
        | StandardTargetV1::NonbasicLandCardInAGraveyardV1 => false,
        // Answered by `eternal_sideboard_s1b_v1::targets` above.
        StandardTargetV1::DividedFourDamageCreaturesV1
        | StandardTargetV1::ControlledCreatureOrVehicleV1 => false,
        // Answered by `eternal_premodern_p3b_v1::targets` above.
        StandardTargetV1::NonblackCreatureManaValueV1(_) => false,
        // Answered by `eternal_premodern_p3f_v1::targets` above.
        StandardTargetV1::DividedTwoCountersCreaturesV1 => false,
        // Answered by `eternal_sideboard_s1e_v1::targets` above.
        StandardTargetV1::UpToOneOpponentArtifactCreatureOrPlaneswalkerV1 => false,
        // Answered by `eternal_sideboard_s1m_v1::targets` above.
        StandardTargetV1::NoncreaturePermanentV1 | StandardTargetV1::RepeatableArtifactsV1(_) => {
            false
        }
        // Answered by `eternal_premodern_p3h_v1::targets` above.
        StandardTargetV1::EnchantmentCardInOwnGraveyardV1 => false,
        // Answered by `eternal_sideboard_s1n_v1::targets` above.
        StandardTargetV1::ControlledArtifactOrCreatureV1
        | StandardTargetV1::AnyNumberEnchantmentsV1 => false,
        // A spell on the stack, answered by `stack_spell_matches`.
        StandardTargetV1::CreatureSpellPowerOrToughnessAtMostTwoV1 => false,
        // Answered by `eternal_cube_c1c_v1::targets` above.
        StandardTargetV1::C1cV1(_) => false,
        // Answered by `eternal_cube_c1a_v1::targets` above.
        StandardTargetV1::C1aV1(_) => false,
        // Answered by `eternal_cube_c1b_v1::targets` above.
        StandardTargetV1::C1bV1(_) => false,
        // Answered by `eternal_cube_c2c_v1::targets` above.
        StandardTargetV1::C2cV1(_) => false,
        // Answered by `eternal_cube_c4c_v1::targets` above.
        StandardTargetV1::C4cV1(_) => false,
        // Answered by `eternal_cube_c4a_v1::targets` above.
        StandardTargetV1::C4aV1(_) => false,
        #[cfg(feature = "popular-202612-fixtures")]
        StandardTargetV1::PopularW07V1(_) => false,
        // Answered by `eternal_sideboard_s1o_v1::targets` above.
        StandardTargetV1::S1oV1(_) => false,
        // Answered by `eternal_sideboard_s1q_v1::targets` above.
        StandardTargetV1::S1qV1(_) => false,
        StandardTargetV1::UpToOneCreatureCardInOwnGraveyardV1 => false,
        StandardTargetV1::PermanentCardInOwnGraveyardThisTurnV1 => false,
        StandardTargetV1::TappedCreatureV1 => live.tapped && has(CardType::Creature),
        StandardTargetV1::UpToTwoLandsV1 => has(CardType::Land),
        StandardTargetV1::OpponentPlaneswalkerV1 => {
            live.controller == controller.opponent() && has(CardType::Planeswalker)
        }
        StandardTargetV1::NonlandPermanentCardInOwnGraveyardManaValueAtMostSourcePowerV1
        | StandardTargetV1::CardInOwnGraveyardV1
        | StandardTargetV1::ControlledArtifactThenAnotherControlledArtifactOrCreatureV1
        | StandardTargetV1::C8cV1(_)
        | StandardTargetV1::C9aV1(_)
        | StandardTargetV1::C9cV1(_) => false,
        StandardTargetV1::SpellOrPermanentV1 => true,
        #[cfg(feature = "popular-202612-fixtures")]
        StandardTargetV1::PopularW06V1(filter) => (0..filter.slots().len()).any(|index| {
            filter
                .legal(controller, None, None, index, state)
                .contains(&Target::Object(object))
        }),
    }
}

/// Effect leaves owned by this module. Appended to `EffectOp` as one variant
/// so earlier serialized programs keep their shapes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StandardOpV1 {
    /// Put loyalty counters on the resolving ability's own source, if it is
    /// still the same battlefield planeswalker incarnation.
    AddLoyaltyToSource {
        amount: u8,
    },
    /// `player` chooses one permanent they control matching `filter` (a
    /// public choice, not targeted) and `action` applies to it. With one
    /// candidate the choice is automatic; with none nothing happens.
    PlayerChoosesControlledPermanent {
        player: PlayerRef,
        filter: StandardPermanentFilterV1,
        action: StandardChosenActionV1,
    },
    /// The answered half of `PlayerChoosesControlledPermanent`: interpreter
    /// owned, never part of a generated program.
    ApplyChosenPermanent {
        chosen: EffectObjectBinding,
        action: StandardChosenActionV1,
    },
    /// Each nonland permanent `player` controls goes into its owner's
    /// library, then every affected library is shuffled.
    ShuffleNonlandPermanentsIntoLibraries {
        player: PlayerRef,
    },
    /// Transform the resolving ability's source to its other face, if it is
    /// still the same battlefield incarnation.
    TransformSource,
    /// Trigger-time template for "you lose that much life": materialized to
    /// `CecilDarkness` with the damage event's amount.
    BindCecilDarkness,
    /// Cecil, Dark Knight: its controller loses `amount` life. Then if their
    /// life total is at most half their starting life total, untap the
    /// source and transform it.
    CecilDarkness {
        amount: u32,
    },
    /// Other attacking creatures the controller controls gain `keywords`
    /// until end of turn.
    OtherAttackersGainUntilEndOfTurn {
        keywords: Keywords,
    },
    /// The source, put into a graveyard from the battlefield by the event
    /// that triggered this ability, returns to the battlefield tapped and
    /// transformed under its owner's control.
    ReturnSourceTappedAndTransformed,
    /// Blue Sun's Twilight: gain control of target creature (mana value at
    /// most X); if X is 5 or more, create a token that's a copy of it.
    GainControlOfTargetCreatureCopyAtXFive,
    /// A Room spell resolves: it enters the battlefield, and if it was cast,
    /// the door of the half that was cast becomes unlocked (709.5).
    RoomEnters,
    /// Unlock `door` of the ability's source Room, if it is still the same
    /// battlefield incarnation and that door is locked.
    UnlockSourceDoor {
        door: u8,
    },
    /// A resolving Aura spell enters the battlefield attached to its target
    /// (303.4f), for this module's Auras whose enchant restriction is not
    /// "enchant creature".
    AuraEnters,
    /// Lunar Convocation: "if you gained life this turn, each opponent loses
    /// `amount` life", the intervening condition rechecked on resolution
    /// (603.4).
    OpponentLosesLifeIfYouGainedLife {
        amount: u8,
    },
    /// Lunar Convocation: "if you gained and lost life this turn, create"
    /// the token, the intervening condition rechecked on resolution.
    CreateTokenIfYouGainedAndLostLife {
        token_def: u16,
    },
    /// Case of the Gateway Express: each creature you control deals 1
    /// damage to the target creature, simultaneously.
    EachControlledCreatureDealsOneDamageToTarget,
    /// A Case's "to solve" end-step ability: the source becomes solved if
    /// it is still the same unsolved incarnation and its condition holds.
    SolveSourceCase,
    /// A Class's level-up ability resolves: the source gains `level` if it
    /// is still the same incarnation at the level before it (716.2a).
    GainClassLevel {
        level: u8,
    },
    /// Case of the Uneaten Feast: creature cards now in your graveyard gain
    /// "You may cast this card from your graveyard" until end of turn.
    GraveyardCreaturesCastableThisTurn,
    /// Liliana of the Veil's +1: each player discards `count` cards, the
    /// controller first. Like `EffectOp::DiscardCards`, it must be the last
    /// leaf of its program.
    EachPlayerDiscards {
        count: u32,
    },
    /// Liliana of the Veil's -6: the controller separates all permanents
    /// `player` controls into two piles, and `player` sacrifices all
    /// permanents in the pile of their choice.
    SeparatePilesThenSacrifice {
        player: PlayerRef,
    },
    /// The separated piles, waiting for `player` to choose one:
    /// interpreter owned.
    ChooseSacrificePile {
        player: PlayerId,
        pile_a: Vec<EffectObjectBinding>,
        pile_b: Vec<EffectObjectBinding>,
    },
    /// `player` sacrifices the chosen pile's still-present permanents:
    /// interpreter owned.
    SacrificePile {
        player: PlayerId,
        pile: Vec<EffectObjectBinding>,
    },
    /// Breach the Multiverse: for each player in turn order, the controller
    /// chooses a creature or planeswalker card in that player's graveyard
    /// (not targeted); the chosen cards then enter under the controller's
    /// control together.
    PutCreatureOrPlaneswalkerFromEachGraveyard,
    /// The chosen cards, one per graveyard that had one: interpreter owned.
    PutChosenCardsOntoBattlefield {
        cards: Vec<EffectObjectBinding>,
    },
    /// Each creature the controller controls becomes a Phyrexian in
    /// addition to its other types, for as long as it stays on the
    /// battlefield.
    ControlledCreaturesBecomePhyrexian,
    /// Fable of the Mirror-Breaker chapter II: `player` may discard up to
    /// `count` cards, then draws as many as they discarded.
    MayDiscardUpToThenDraw {
        player: PlayerRef,
        count: u8,
    },
    /// The chosen hand cards: interpreter owned.
    DiscardChosenThenDraw {
        player: PlayerId,
        cards: Vec<EffectObjectBinding>,
    },
    /// Reflection of Kiki-Jiki: create a token copy of the target, except
    /// it has haste, and sacrifice it at the beginning of the next end step.
    CopyTargetWithHasteSacrificeAtEndStep,
    /// The delayed trigger: its controller sacrifices the source, if it is
    /// still the same battlefield incarnation under their control.
    SacrificeSourceAtEndStep,
    /// Repurposing Bay: search your library for an artifact card with mana
    /// value one more than the sacrificed artifact's, put it onto the
    /// battlefield, then shuffle.
    SearchArtifactWithManaValueOneMoreThanSacrificed,
    /// The Irencrag: "you may have The Irencrag become a legendary Equipment
    /// artifact named Everflame, Heroes' Legacy".
    MayBecomeEverflame,
    /// The accepted choice: interpreter owned.
    BecomeEverflame {
        source: EffectObjectBinding,
    },
    /// Craft (702.167a): the source, exiled to pay the ability's cost,
    /// returns to the battlefield transformed under its owner's control.
    ReturnExiledSourceTransformed,
    /// Braided Net: tap target permanent; its activated abilities can't be
    /// activated for as long as it remains tapped.
    TapTargetAndLockActivations,
    /// Braided Quipu: draw a card for each artifact the controller
    /// controls, then put the source into its owner's library third from
    /// the top.
    DrawPerArtifactThenSourceThirdFromTop,
    /// Chandra, Hope's Beacon's +2: "Add two mana in any combination of
    /// colors", one choice among the fifteen combinations.
    ChooseTwoManaInAnyCombination,
    /// Chandra's +1: exile the top five cards of your library; until the end
    /// of your next turn, you may cast an instant or sorcery spell from
    /// among them.
    ExileTopFiveMayCastOneInstantOrSorcery,
    /// Chandra's -X: it deals `amount` damage to each of its targets.
    DamageEachTarget {
        amount: u8,
    },
    /// Chandra's copy trigger template, bound to the cast spell when the
    /// trigger fires (`materialize_event`).
    BindCopyCastSpell,
    /// Copy `spell`; its controller may choose new targets for the copy.
    CopySpellMayChooseNewTargets {
        spell: ObjectId,
    },
    /// The answered target for the copy: interpreter owned.
    RetargetSpellCopy {
        copy: crate::ids::StackItemId,
        target: Target,
    },
    /// Exile the targeted graveyard card with this ability's source
    /// (Agatha's Soul Cauldron), linking it to that source incarnation.
    ExileTargetCardWithSource,
    /// Use the X chosen and paid by this exact activation.
    DamageEachTargetChosenX,
    /// Crew and the Chariot's alternate animation affect only types, not P/T.
    SourceBecomesArtifactCreatureUntilEndOfTurn,
    BankbusterAfterDraw,
    KaitoEmblem,
    DrawIfOpponentLostLifeThisTurn,
    SacrificeBoundAtEndStep {
        object: EffectObjectBinding,
    },
    BindEtaliPoison,
    EtaliPoison {
        player: PlayerId,
        amount: u16,
    },
    /// Definition-owned sacrifice ability using committed departing source P/T.
    /// Appended to preserve all predecessor operation discriminants.
    SourceLastPowerDamageV1,
    /// Untap only the captured ability-source incarnation, through stun replacement.
    UntapCapturedSourceV1,
    ZulAshurPermissionV1,
    /// A leaf owned by the eternal catalog's card module.
    EternalV1(crate::eternal_cards_v1::EternalOpV1),
    /// Captured ability damage to the ORIGINAL first and subsequent target slots.
    /// Drakuseth uses four for slot zero and three for each optional other slot.
    DamageTargetsByPositionV1 {
        first_amount: u8,
        other_amount: u8,
    },
    /// Put one +1/+1 counter on each declared controlled-creature target.
    PutPlusOneCountersOnTargets,
    /// Add the current number of every counter kind to each declared target,
    /// through the normal placement replacements and checked native widths.
    DoubleAllCountersOnTargets,
    /// CR 724. Only an authentic native resolving Time Stop may run this leaf.
    EndTurnV1,
    VivienReidEmblemV1,
}

impl StandardOpV1 {
    /// Whether this leaf can yield a player decision, so its program must use
    /// the resumable interpreter.
    pub(crate) fn contains_player_choice(&self) -> bool {
        matches!(
            self,
            Self::PlayerChoosesControlledPermanent { .. }
                | Self::SeparatePilesThenSacrifice { .. }
                | Self::PutCreatureOrPlaneswalkerFromEachGraveyard
                | Self::MayDiscardUpToThenDraw { .. }
                | Self::SearchArtifactWithManaValueOneMoreThanSacrificed
                | Self::MayBecomeEverflame
                | Self::ChooseTwoManaInAnyCombination
                | Self::CopySpellMayChooseNewTargets { .. }
        ) || matches!(self, Self::EternalV1(op) if op.contains_player_choice())
    }

    /// The exact object incarnations this leaf is bound to.
    pub(crate) fn bound_objects(&self) -> Vec<EffectObjectBinding> {
        match self {
            Self::SacrificeBoundAtEndStep { object } => vec![*object],
            Self::ApplyChosenPermanent { chosen, .. } => vec![*chosen],
            Self::ChooseSacrificePile { pile_a, pile_b, .. } => {
                pile_a.iter().chain(pile_b).copied().collect()
            }
            Self::SacrificePile { pile, .. } => pile.clone(),
            Self::PutChosenCardsOntoBattlefield { cards }
            | Self::DiscardChosenThenDraw { cards, .. } => cards.clone(),
            Self::BecomeEverflame { source } => vec![*source],
            _ => Vec::new(),
        }
    }

    /// Interpreter-owned leaves that a generated program may never contain.
    pub(crate) fn is_bound_continuation(&self) -> bool {
        matches!(
            self,
            Self::ApplyChosenPermanent { .. }
                | Self::ChooseSacrificePile { .. }
                | Self::SacrificePile { .. }
                | Self::PutChosenCardsOntoBattlefield { .. }
                | Self::DiscardChosenThenDraw { .. }
                | Self::BecomeEverflame { .. }
                | Self::RetargetSpellCopy { .. }
                | Self::EternalV1(
                    crate::eternal_cards_v1::EternalOpV1::OwnedDrawCompletedV1 { .. }
                )
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StandardPermanentFilterV1 {
    Any,
    /// A land (Dimir Aqueduct's "return a land you control").
    Land,
    /// An Army (amass, 701.47a).
    ArmyV1,
    /// A creature, offered only while the chooser has completed no dungeon
    /// (White Plume Adventurer untaps all creatures instead once they have).
    CreatureUnlessCompletedDungeonV1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StandardChosenActionV1 {
    ReturnToOwnersHand,
    /// Put this many +1/+1 counters on it (amass, 701.47a).
    PutPlusOneCountersV1(u8),
    /// Untap it (White Plume Adventurer).
    UntapV1,
}

/// The exact battlefield permanents `player` controls that match `filter`,
/// in battlefield order.
pub(crate) fn controlled_permanent_candidates(
    state: &GameState,
    player: PlayerId,
    filter: StandardPermanentFilterV1,
) -> Vec<EffectObjectBinding> {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&object| {
            let live = state.objects.get(object);
            live.zone == Zone::Battlefield
                && live.controller == player
                && match filter {
                    StandardPermanentFilterV1::Any => true,
                    StandardPermanentFilterV1::Land => {
                        crate::engine::object_has_type(state, object, CardType::Land)
                    }
                    StandardPermanentFilterV1::ArmyV1 => {
                        crate::engine::has_effective_subtype(state, object, Subtype::Army)
                    }
                    StandardPermanentFilterV1::CreatureUnlessCompletedDungeonV1 => {
                        crate::engine::object_has_type(state, object, CardType::Creature)
                            && state.players[player.index()]
                                .dungeon
                                .completed_dungeons
                                .is_empty()
                    }
                }
        })
        .map(|object| EffectObjectBinding {
            object,
            expected_zone: Zone::Battlefield,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect()
}

/// Applies a chosen-permanent action to its exact bound incarnation.
pub(crate) fn apply_chosen_permanent(
    state: &mut GameState,
    chosen: EffectObjectBinding,
    action: StandardChosenActionV1,
) {
    let live = state.objects.get(chosen.object);
    if live.zone != chosen.expected_zone
        || live.zone_change_count != chosen.expected_zone_change_count
    {
        return;
    }
    match action {
        StandardChosenActionV1::ReturnToOwnersHand => {
            event::propose_and_commit(state, ProposedEvent::zone_change(chosen.object, Zone::Hand))
        }
        StandardChosenActionV1::PutPlusOneCountersV1(count) => {
            let controller = live.controller;
            if event::add_plus_one_counters(state, chosen.object, controller, i32::from(count))
                .is_err()
            {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    chosen.object,
                ));
            }
        }
        StandardChosenActionV1::UntapV1 => {
            crate::engine::attempt_untap(state, chosen.object);
        }
    }
}

/// True iff the resolving ability's source is still the incarnation that
/// created it, on the battlefield.
/// Kaito, Bane of Nightmares' +0: "draw a card for each opponent who lost
/// life this turn" in two-player play.
pub(crate) fn opponent_lost_life_this_turn(state: &GameState, ctx: &ExecCtx) -> bool {
    state
        .standard_v1
        .as_ref()
        .and_then(|s| s.life_this_turn)
        .is_some_and(|(turn, _, lost)| {
            turn == state.turn_key_v1() && lost[ctx.controller.opponent().index()] > 0
        })
}

/// Braided Quipu's draw count: the artifacts `player` controls now.
pub(crate) fn controlled_artifact_count(state: &GameState, player: PlayerId) -> u32 {
    let artifacts = state.players[player.index()]
        .battlefield
        .iter()
        .filter(|&&id| crate::engine::object_has_type(state, id, CardType::Artifact))
        .count();
    u32::try_from(artifacts).unwrap_or(u32::MAX)
}

/// "then put Braided Quipu into its owner's library third from the top",
/// if it is still the same battlefield incarnation.
pub(crate) fn put_source_third_from_top(ctx: &ExecCtx, state: &mut GameState) {
    if source_incarnation_live(ctx, state) {
        event::propose_and_commit(
            state,
            ProposedEvent::public_library_insert(ctx.source, event::LibraryPlacement::ThirdFromTop),
        );
    }
}

fn source_incarnation_live(ctx: &ExecCtx, state: &GameState) -> bool {
    let Some(contract) = ctx.ability_source_contract else {
        return false;
    };
    state.objects.try_get(ctx.source).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && live.card_def == contract.card_def
            && live.zone_change_count == contract.zone_change_count
    })
}

/// True iff the ability source is the same battlefield incarnation with a
/// second face.
fn transformable_source(ctx: &ExecCtx, state: &GameState) -> bool {
    source_incarnation_live(ctx, state)
        && CARD_DEFS[state.objects.get(ctx.source).card_def as usize]
            .transform_face
            .is_some()
}

fn transform_resolving_source(ctx: &ExecCtx, state: &mut GameState) {
    if transformable_source(ctx, state)
        && !crate::copy_entry_v1::cannot_transform_in_place(state, ctx.source)
    {
        let face = 1 - state.objects.get(ctx.source).v4.face_index.min(1);
        event::propose_and_commit(state, ProposedEvent::transform_in_place(ctx.source, face));
    }
}

pub(crate) fn register_reflection_delayed_sacrifice(
    state: &mut GameState,
    binding: EffectObjectBinding,
    source: crate::state::AbilitySourceContractV4,
) {
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    standard.reflection_delayed_bindings.push((binding, source));
    standard
        .hasty_copies
        .push((binding.object, binding.expected_zone_change_count));
    standard
        .end_step_sacrifices
        .push((binding.object, binding.expected_zone_change_count, source));
}

pub(crate) fn execute(op: &StandardOpV1, ctx: &ExecCtx, state: &mut GameState) {
    if let Err(crossed) = try_execute(op, ctx, state) {
        crossed.settle_at(state, ctx.source);
    }
}

pub(crate) fn try_execute(op: &StandardOpV1, ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    step_bound_v1::crossed_v1(state)?;
    match op {
        StandardOpV1::EternalV1(op) => return crate::eternal_cards_v1::execute(op, ctx, state),
        StandardOpV1::VivienReidEmblemV1 => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        StandardOpV1::EndTurnV1 => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        StandardOpV1::PutPlusOneCountersOnTargets => {
            crate::counter_target_effects_v1::execute(
                crate::counter_target_effects_v1::CounterTargetEffectV1::PutPlusOne,
                ctx,
                state,
            );
        }
        StandardOpV1::DoubleAllCountersOnTargets => {
            crate::counter_target_effects_v1::execute(
                crate::counter_target_effects_v1::CounterTargetEffectV1::DoubleEachKind,
                ctx,
                state,
            );
        }
        StandardOpV1::ZulAshurPermissionV1 => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                ctx.source,
            ));
        }
        StandardOpV1::UntapCapturedSourceV1 => {
            crate::slumbering_cerberus_v1::untap_captured_source(ctx, state);
        }
        StandardOpV1::SourceLastPowerDamageV1 => {
            crate::source_power_activation_v1::execute(ctx, state);
        }
        StandardOpV1::SacrificeBoundAtEndStep { object } => {
            if state.objects.try_get(object.object).is_some_and(|live| {
                live.zone == Zone::Battlefield
                    && live.zone_change_count == object.expected_zone_change_count
                    && live.controller == ctx.controller
            }) {
                event::log_sacrifice(state, object.object);
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change(object.object, Zone::Graveyard),
                );
            }
        }
        StandardOpV1::BindEtaliPoison => {}
        StandardOpV1::EtaliPoison { player, amount } => {
            crate::standard_legends_v1::give_poison(state, ctx.controller, *player, *amount);
        }
        StandardOpV1::KaitoEmblem => {
            let counts = state
                .standard_v1
                .get_or_insert_with(Default::default)
                .ninja_emblems
                .get_or_insert([0, 0]);
            counts[ctx.controller.index()] = counts[ctx.controller.index()].saturating_add(1);
        }
        StandardOpV1::DrawIfOpponentLostLifeThisTurn => {
            if opponent_lost_life_this_turn(state, ctx) {
                crate::effect::execute(
                    &EffectOp::DrawCards {
                        player: PlayerRef::Controller,
                        count: 1,
                    },
                    ctx,
                    state,
                );
            }
        }

        StandardOpV1::BankbusterAfterDraw => {
            let Some(contract) = ctx.ability_source_contract else {
                return Ok(());
            };
            let charge = if source_incarnation_live(ctx, state) {
                state.objects.get(ctx.source).counters.charge
            } else {
                state
                    .standard_v1
                    .as_ref()
                    .and_then(|standard| {
                        standard.last_charge.iter().find(|(id, zcc, _)| {
                            *id == ctx.source && *zcc == contract.zone_change_count
                        })
                    })
                    .map_or(0, |(_, _, n)| *n)
            };
            if charge == 0 {
                for name in ["Treasure Token", "Pilot Token"] {
                    #[cfg(test)]
                    step_bound_v1::late_writes_v1::note_if_crossed(
                        state,
                        "Bankbuster token iteration",
                    );
                    let op = EffectOp::CreateToken {
                        token_def: crate::card_def::card_id_by_name(name)
                            .expect("Bankbuster token"),
                        controller: PlayerRef::Controller,
                    };
                    crate::effect::try_execute_v1(&op, ctx, state)?;
                }
            }
        }
        StandardOpV1::TransformSource => transform_resolving_source(ctx, state),
        StandardOpV1::SourceBecomesArtifactCreatureUntilEndOfTurn => {
            if source_incarnation_live(ctx, state) {
                let key = (ctx.source, state.objects.get(ctx.source).zone_change_count);
                let standard = state.standard_v1.get_or_insert_with(Default::default);
                if !standard.crewed_creatures.contains(&key) {
                    standard.crewed_creatures.push(key);
                }
                #[cfg(feature = "eternal-fixtures")]
                crate::eternal_cube_c9b_v1::note_crewed(state, ctx.source);
            }
        }
        StandardOpV1::DamageEachTargetChosenX => {
            for index in 0..ctx.targets.len() {
                #[cfg(test)]
                step_bound_v1::late_writes_v1::note_if_crossed(
                    state,
                    "variable damage target iteration",
                );
                if ctx.target_incarnation_matches(index, state)
                    && crate::engine::effect_target_is_legal(
                        state,
                        ctx.source,
                        ctx.controller,
                        crate::card_def::TargetSpec::StandardV1(
                            StandardTargetV1::UpToTwoAnyTargets,
                        ),
                        &ctx.targets,
                        index,
                    )
                {
                    event::try_propose_and_commit(
                        state,
                        crate::event::damage_from_exec_ctx_v1(
                            ctx,
                            ctx.targets[index],
                            i32::from(ctx.x_value),
                        ),
                    )?;
                }
            }
        }
        StandardOpV1::RoomEnters => room_enters(ctx, state)?,
        StandardOpV1::AuraEnters => return aura_enters_battlefield(ctx, state),
        StandardOpV1::OpponentLosesLifeIfYouGainedLife { amount } => {
            if life_changed_this_turn(state, ctx.controller, false) {
                event::propose_and_commit(
                    state,
                    ProposedEvent::life_loss(ctx.controller.opponent(), i32::from(*amount)),
                );
            }
        }
        StandardOpV1::CreateTokenIfYouGainedAndLostLife { token_def } => {
            if life_changed_this_turn(state, ctx.controller, true) {
                event::propose_and_commit(
                    state,
                    ProposedEvent::create_token(*token_def, ctx.controller),
                );
            }
        }
        StandardOpV1::EachControlledCreatureDealsOneDamageToTarget => {
            let Some(Target::Object(target)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            let live = state.objects.get(target);
            if !ctx.target_incarnation_matches(0, state)
                || live.zone != Zone::Battlefield
                || live.controller == ctx.controller
                || !crate::engine::object_has_type(state, target, CardType::Creature)
            {
                return Ok(());
            }
            let damage = state.players[ctx.controller.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
                .map(|id| ProposedEvent::damage(id, Target::Object(target), 1))
                .collect::<Vec<_>>();
            if !damage.is_empty() {
                event::propose_and_commit_batch(state, damage);
            }
        }
        StandardOpV1::GainClassLevel { level } => {
            if source_incarnation_live(ctx, state)
                && class_level(state, ctx.source).checked_add(1) == Some(*level)
            {
                set_class_level(state, ctx.source, *level);
            }
        }
        StandardOpV1::GraveyardCreaturesCastableThisTurn => {
            let turn = state.turn_key_v1();
            let grants = state.players[ctx.controller.index()]
                .graveyard
                .iter()
                .copied()
                .filter(|&id| {
                    let def = &CARD_DEFS[state.objects.get(id).card_def as usize];
                    def.has_type(CardType::Creature)
                        || (cfg!(feature = "eternal-fixtures")
                            && crate::eternal_cube_c9c_v1::is_grist_card(def.name))
                })
                .map(|id| {
                    (
                        id,
                        state.objects.get(id).zone_change_count,
                        ctx.controller,
                        turn,
                    )
                })
                .collect::<Vec<_>>();
            let standard = state.standard_v1.get_or_insert_with(Default::default);
            standard.graveyard_casts.retain(|grant| grant.3 == turn);
            standard.graveyard_casts.extend(grants);
        }
        StandardOpV1::SolveSourceCase => {
            if source_incarnation_live(ctx, state)
                && !case_solved(state, ctx.source)
                && case_condition_met(state, ctx.source)
            {
                let zone_change_count = state.objects.get(ctx.source).zone_change_count;
                let standard = state.standard_v1.get_or_insert_with(Default::default);
                standard.solved_cases.push((ctx.source, zone_change_count));
            }
        }
        StandardOpV1::UnlockSourceDoor { door } => {
            if source_incarnation_live(ctx, state) {
                unlock_door(state, ctx.source, *door);
            }
        }
        StandardOpV1::BindCecilDarkness => {}
        StandardOpV1::CecilDarkness { amount } => {
            let amount = i32::try_from(*amount).unwrap_or(i32::MAX);
            if amount > 0 {
                event::propose_and_commit(state, ProposedEvent::life_loss(ctx.controller, amount));
            }
            if state.players[ctx.controller.index()].life <= crate::state::STARTING_LIFE / 2
                && source_incarnation_live(ctx, state)
                && state.objects.get(ctx.source).v4.face_index == 0
            {
                crate::engine::attempt_untap(state, ctx.source);
                transform_resolving_source(ctx, state);
            }
        }
        StandardOpV1::OtherAttackersGainUntilEndOfTurn { keywords } => {
            let attackers = state
                .engine
                .combat
                .attackers
                .iter()
                .copied()
                .filter(|&id| {
                    let live = state.objects.get(id);
                    id != ctx.source
                        && live.zone == Zone::Battlefield
                        && live.controller == ctx.controller
                })
                .collect::<Vec<_>>();
            for object_id in attackers {
                let timestamp = crate::engine::next_timestamp(state);
                state.engine.until_end_of_turn.push(
                    crate::engine::UntilEndOfTurnEffect::ResolvedObjectKeywordEffect {
                        object_id,
                        object_zone_change_count: state.objects.get(object_id).zone_change_count,
                        layer: crate::engine::Layers::ABILITY_ADDING,
                        timestamp,
                        duration: crate::engine::EffectDuration::EndOfTurn,
                        keywords: *keywords,
                    },
                );
            }
        }
        StandardOpV1::GainControlOfTargetCreatureCopyAtXFive => {
            let Some(Target::Object(object)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            let live = state.objects.get(object);
            if live.zone != Zone::Battlefield
                || !crate::engine::object_has_type(state, object, CardType::Creature)
                || mana_value(state, object) > ctx.x_value
            {
                return Ok(());
            }
            try_gain_control(state, object, ctx.controller)?;
            if ctx.x_value >= 5 {
                if token_copy_form(state, object).is_none() {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ));
                    return Ok(());
                }
                try_create_token_copy(state, object, ctx.controller)?;
            }
        }
        StandardOpV1::ReturnSourceTappedAndTransformed => {
            let Some(contract) = ctx.ability_source_contract else {
                return Ok(());
            };
            let Some(card) = state.objects.try_get(ctx.source) else {
                return Ok(());
            };
            // Only the card the dying permanent became, still in the
            // graveyard it went to (400.7).
            if card.card_def != contract.card_def
                || card.zone != Zone::Graveyard
                || card.zone_change_count != contract.zone_change_count + 1
            {
                return Ok(());
            }
            let owner = card.owner;
            let mut entry = ProposedEvent::transformed_battlefield_return(ctx.source, 1, owner);
            if let ProposedEvent::ZoneChange(change) = &mut entry {
                change.force_battlefield_tapped = true;
            }
            event::propose_and_commit(state, entry);
        }
        StandardOpV1::ReturnExiledSourceTransformed => {
            let Some(contract) = ctx.ability_source_contract else {
                return Ok(());
            };
            let Some(card) = state.objects.try_get(ctx.source) else {
                return Ok(());
            };
            // Only the card the source became when the cost exiled it
            // (400.7).
            if card.card_def != contract.card_def
                || card.zone != Zone::Exile
                || card.zone_change_count != contract.zone_change_count + 1
            {
                return Ok(());
            }
            let owner = card.owner;
            event::propose_and_commit(
                state,
                ProposedEvent::transformed_battlefield_return(ctx.source, 1, owner),
            );
        }
        StandardOpV1::TapTargetAndLockActivations => {
            let Some(Target::Object(object)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            if !ctx.target_incarnation_matches(0, state)
                || !target_matches(
                    StandardTargetV1::AnotherNonlandPermanent,
                    ctx.controller,
                    object,
                    state,
                )
            {
                return Ok(());
            }
            // A tapped permanent can't become tapped again (Eternal builds).
            if !(cfg!(feature = "eternal-fixtures") && state.objects.get(object).tapped) {
                event::propose_and_commit(state, ProposedEvent::tap(object));
            }
            let live = state.objects.get(object);
            if live.tapped && live.zone == Zone::Battlefield {
                let incarnation = (object, live.zone_change_count);
                let standard = state.standard_v1.get_or_insert_with(Default::default);
                if !standard.net_locks.contains(&incarnation) {
                    standard.net_locks.push(incarnation);
                }
            }
        }
        StandardOpV1::DrawPerArtifactThenSourceThirdFromTop => {
            for _ in 0..controlled_artifact_count(state, ctx.controller) {
                event::try_propose_and_commit(state, ProposedEvent::draw(ctx.controller))?;
            }
            put_source_third_from_top(ctx, state);
        }
        StandardOpV1::ExileTopFiveMayCastOneInstantOrSorcery => {
            exile_top_five_may_cast_one(state, ctx.controller)?;
        }
        StandardOpV1::DamageTargetsByPositionV1 {
            first_amount,
            other_amount,
        } => {
            // The registered Drakuseth producer executes through its private
            // pre-removal loan. A serialized context cannot mint that loan.
            if ctx
                .ability_source_contract
                .is_some_and(|s| crate::drakuseth_damage_source_v76::owns_definition(s.card_def))
            {
                return Ok(());
            }
            let Some(source) = ctx.ability_source_contract.filter(|source| {
                source.source == ctx.source && source.controller == ctx.controller
            }) else {
                return Ok(());
            };
            let events = ctx
                .targets
                .iter()
                .enumerate()
                .filter_map(|(index, target)| {
                    if ctx.target_incarnation_matches(index, state)
                        && crate::engine::effect_target_is_legal_from_ability_source(
                            state,
                            source,
                            ctx.controller,
                            crate::card_def::TargetSpec::StandardV1(
                                StandardTargetV1::OneToThreeDistinctAnyTargetsV1,
                            ),
                            &ctx.targets,
                            index,
                        )
                    {
                        Some(event::damage_from_exec_ctx_v1(
                            ctx,
                            *target,
                            i32::from(if index == 0 {
                                *first_amount
                            } else {
                                *other_amount
                            }),
                        ))
                    } else {
                        None
                    }
                })
                .collect();
            // Resolve all legal original slots in one batch. No target-vector
            // compaction, intermediate SBA, or artificial extra damage event.
            event::propose_and_commit_batch(state, events);
        }
        StandardOpV1::DamageEachTarget { amount } => {
            for index in 0..ctx.targets.len() {
                if ctx.target_incarnation_matches(index, state)
                    && crate::engine::effect_target_is_legal(
                        state,
                        ctx.source,
                        ctx.controller,
                        crate::card_def::TargetSpec::StandardV1(
                            StandardTargetV1::UpToTwoAnyTargets,
                        ),
                        &ctx.targets,
                        index,
                    )
                {
                    event::try_propose_and_commit(
                        state,
                        crate::event::damage_from_exec_ctx_v1(
                            ctx,
                            ctx.targets[index],
                            i32::from(*amount),
                        ),
                    )?;
                }
            }
        }
        StandardOpV1::BindCopyCastSpell => {}
        StandardOpV1::ExileTargetCardWithSource => return exile_card_with_source(ctx, state),
        StandardOpV1::AddLoyaltyToSource { amount } => {
            if source_incarnation_live(ctx, state) {
                crate::planeswalker_v1::change_loyalty_effect(
                    state,
                    ctx.source,
                    i32::from(*amount),
                );
            }
        }
        StandardOpV1::ShuffleNonlandPermanentsIntoLibraries { player } => {
            let player = ctx.resolve_player(*player, state);
            let moving = state.players[player.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&object| !crate::engine::object_has_type(state, object, CardType::Land))
                .collect::<Vec<_>>();
            if moving.is_empty() {
                return Ok(());
            }
            let mut owners = moving
                .iter()
                .map(|&object| state.objects.get(object).owner)
                .collect::<Vec<_>>();
            owners.sort_unstable();
            owners.dedup();
            event::try_propose_and_commit_batch(
                state,
                moving
                    .into_iter()
                    .map(|object| ProposedEvent::zone_change(object, Zone::Library))
                    .collect(),
            )?;
            for owner in owners {
                #[cfg(test)]
                crate::step_bound_v1::late_writes_v1::note_if_crossed(
                    state,
                    "Teferi library shuffle",
                );
                if state.shuffle_library(owner).is_err() {
                    state.engine.halted = Some((
                        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                        ctx.source,
                    ));
                    return Ok(());
                }
            }
        }
        StandardOpV1::EachPlayerDiscards { count } => {
            // The controller discards now; the opponent's discard is queued
            // until it lands (`stage_queued_discard`).
            state.engine.pending_discard = Some(crate::engine::PendingDiscard {
                player: ctx.controller,
                count: *count,
                resume: crate::engine::DiscardResume::None,
            });
            crate::engine::record_unbound_discard_owner_v1(state, Some(ctx.source));
            if let Some(stack_item_id) = ctx.stack_item_id {
                let opponent = ctx.controller.opponent();
                let opponent_blocked = cfg!(feature = "eternal-fixtures")
                    && crate::eternal_cube_c9c_v1::opponent_effect_cant_cause_discard_or_sacrifice(
                        state,
                        ctx.controller,
                        opponent,
                    );
                if !opponent_blocked {
                    let standard = state.standard_v1.get_or_insert_with(Default::default);
                    standard
                        .queued_discards
                        .push((stack_item_id, opponent, *count));
                }
            }
        }
        StandardOpV1::ControlledCreaturesBecomePhyrexian => {
            become_phyrexian(state, ctx.controller);
        }
        StandardOpV1::CopyTargetWithHasteSacrificeAtEndStep => {
            let Some(Target::Object(object)) = ctx.targets.first().copied() else {
                return Ok(());
            };
            if !ctx.target_incarnation_matches(0, state)
                || !target_matches(
                    StandardTargetV1::AnotherNonlegendaryControlledCreature,
                    ctx.controller,
                    object,
                    state,
                )
                || object == ctx.source
            {
                return Ok(());
            }
            let Some((definition, face)) = token_copy_form(state, object) else {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    ctx.source,
                ));
                return Ok(());
            };
            if crate::doubling_season_v48::requires_successor(state)
                || (cfg!(feature = "eternal-fixtures")
                    && crate::eternal_cube_c9c_v1::token_doubler_count(state, ctx.controller) > 0)
            {
                let source = ctx.ability_source_contract.unwrap_or_else(|| {
                    crate::state::AbilitySourceContractV4::capture(state, ctx.source)
                });
                let copied_nightmare =
                    match crate::effect::harvester_v1::copiable_nightmare(state, object) {
                        Ok(value) => value,
                        Err(_) => return Ok(()),
                    };
                let mut proposal = ProposedEvent::create_token(definition, ctx.controller);
                if let ProposedEvent::CreateToken(token) = &mut proposal {
                    token.entry_face_index = (face != 0).then_some(face);
                    token.initialization_v48 = Some(crate::doubling_season_v48::TokenEntryV48 {
                        copied: true,
                        copied_nightmare_v1: copied_nightmare,
                        #[cfg(feature = "popular-202612-fixtures")]
                        creature_grant_v1: crate::copy_entry_v1::creature_grant(state, object),
                        // Its haste comes with the delayed sacrifice.
                        sacrifice_at_end_step: Some(source),
                        copied_end_step_sacrifices_v1: match event::copiable_token_abilities_v1(
                            state, object,
                        ) {
                            Ok(count) => count,
                            Err(_) => return Ok(()),
                        },
                        ..Default::default()
                    });
                }
                let prototyped =
                    crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, object);
                if prototyped {
                    crate::eternal_pauper_pf2c_v1::set_pending_token_prototyped(state, true);
                }
                let mut exceptions = crate::copy_entry_v1::copiable_exceptions(state, object);
                // It has its own haste already.
                exceptions.added_haste = false;
                let created =
                    crate::eternal_cube_c8b_v1::with_token_mods(state, exceptions, |state| {
                        event::try_propose_and_commit_batch(state, vec![proposal])
                    });
                if prototyped {
                    crate::eternal_pauper_pf2c_v1::set_pending_token_prototyped(state, false);
                }
                return created;
            }
            // In Standard the only copy modifier is haste, which Reflection
            // already records with its delayed sacrifice below.
            let created = if !cfg!(feature = "eternal-fixtures")
                && crate::copy_entry_v1::copiable_haste(state, object)
            {
                create_staged_token_copy(state, object, ctx.controller, false)?
            } else {
                try_create_token_copy(state, object, ctx.controller)?
            };
            if let Some(token) = created {
                let incarnation = (token, state.objects.get(token).zone_change_count);
                let source = ctx.ability_source_contract.unwrap_or_else(|| {
                    crate::state::AbilitySourceContractV4::capture(state, ctx.source)
                });
                let binding = EffectObjectBinding {
                    object: token,
                    expected_zone: Zone::Battlefield,
                    expected_zone_change_count: incarnation.1,
                };
                register_reflection_delayed_sacrifice(state, binding, source);
            }
        }
        StandardOpV1::SacrificeSourceAtEndStep => {
            let Some(contract) = ctx.ability_source_contract else {
                return Ok(());
            };
            let Some(live) = state.objects.try_get(ctx.source) else {
                return Ok(());
            };
            if live.zone == Zone::Battlefield
                && live.zone_change_count == contract.zone_change_count
                && live.controller == ctx.controller
            {
                event::log_sacrifice(state, ctx.source);
                event::propose_and_commit(
                    state,
                    ProposedEvent::zone_change(ctx.source, Zone::Graveyard),
                );
            }
        }
        StandardOpV1::PlayerChoosesControlledPermanent { .. }
        | StandardOpV1::ApplyChosenPermanent { .. }
        | StandardOpV1::SeparatePilesThenSacrifice { .. }
        | StandardOpV1::ChooseSacrificePile { .. }
        | StandardOpV1::SacrificePile { .. }
        | StandardOpV1::PutCreatureOrPlaneswalkerFromEachGraveyard
        | StandardOpV1::PutChosenCardsOntoBattlefield { .. }
        | StandardOpV1::MayDiscardUpToThenDraw { .. }
        | StandardOpV1::DiscardChosenThenDraw { .. }
        | StandardOpV1::SearchArtifactWithManaValueOneMoreThanSacrificed
        | StandardOpV1::MayBecomeEverflame
        | StandardOpV1::BecomeEverflame { .. }
        | StandardOpV1::ChooseTwoManaInAnyCombination
        | StandardOpV1::CopySpellMayChooseNewTargets { .. }
        | StandardOpV1::RetargetSpellCopy { .. } => {
            panic!("choice-bearing effects must use the resumable interpreter")
        }
    }
    step_bound_v1::crossed_v1(state)
}

/// A permanent's mana value (202.3), from its card's mana cost.
fn mana_value(state: &GameState, object: ObjectId) -> u16 {
    crate::engine::object_mana_value(state, object)
}

/// `player` gains control of `object` indefinitely (until it leaves the
/// battlefield). It is summoning sick for its new controller, and leaves
/// combat (506.4).
#[cfg(test)]
pub(crate) fn gain_control(state: &mut GameState, object: ObjectId, player: PlayerId) {
    try_gain_control(state, object, player).expect("fixture control transfer fits the step bound");
}

pub(crate) fn try_gain_control(
    state: &mut GameState,
    object: ObjectId,
    player: PlayerId,
) -> crate::step_bound_v1::ChargeV1 {
    crate::step_bound_v1::crossed_v1(state)?;
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield || live.controller == player {
        return Ok(());
    }
    let previous = live.controller;
    state.players[previous.index()]
        .battlefield
        .retain(|&id| id != object);
    state.players[player.index()].battlefield.push(object);
    let live = state.objects.get_mut(object);
    live.controller = player;
    live.summoning_sick = true;
    state.engine.combat.remove_from_combat(object);
    crate::full_text_v1::record_control_gained(state, object)?;
    // Echo is owed by whoever controls the creature since their last upkeep.
    #[cfg(feature = "eternal-fixtures")]
    {
        crate::eternal_premodern_p2b_v1::control_changed(state, object);
        crate::eternal_premodern_p2d_v1::control_changed(state, object, player);
    }
    // A suspend cast's haste ends with its caster's control (wave S1e).
    #[cfg(feature = "eternal-fixtures")]
    crate::eternal_sideboard_s1e_v1::control_changed(state, object);
    Ok(())
}

/// Creates a token that's a copy of `original` (707.2): the same card
/// definition and shown face, without counters, damage or other state.
pub(crate) fn create_token_copy(
    state: &mut GameState,
    original: ObjectId,
    controller: PlayerId,
) -> Option<ObjectId> {
    try_create_token_copy(state, original, controller)
        .ok()
        .flatten()
}

pub(crate) fn try_create_token_copy(
    state: &mut GameState,
    original: ObjectId,
    controller: PlayerId,
) -> Result<Option<ObjectId>, BoundCrossedV1> {
    step_bound_v1::crossed_v1(state)?;
    if !is_face_down_permanent(state, original)
        && !crate::linked_aura_operation_v1::locally_owned(state)
        && (crate::heraldic_banner_v1::owns_definition(state.objects.get(original).card_def)
            || crate::banner_of_kinship_v1::entry::owns_entry_definition(
                state.objects.get(original).card_def,
            ))
    {
        if state.objects.get(original).zone != Zone::Battlefield {
            return Ok(None);
        }
        let source = crate::state::AbilitySourceContractV4::capture(state, original);
        let history_start = state.engine.event_history.len();
        crate::linked_aura_operation_v1::event(
            state,
            if crate::banner_of_kinship_v1::entry::owns_entry_definition(source.card_def) {
                crate::linked_aura_operation_v1::OperationV1::CopyTokenKinshipV1 {
                    source,
                    controller,
                }
            } else {
                crate::linked_aura_operation_v1::OperationV1::CopyTokenV36 { source, controller }
            },
        );
        step_bound_v1::crossed_v1(state)?;
        return Ok(state
            .engine
            .event_history
            .range_v2(history_start..)
            .iter()
            .find_map(|event| match event {
                CommittedEvent::CreateToken { object, .. } => Some(*object),
                _ => None,
            }));
    }
    try_create_token_copy_without_banner_owner(state, original, controller)
}

pub(crate) fn create_token_copy_without_banner_owner(
    state: &mut GameState,
    original: ObjectId,
    controller: PlayerId,
) -> Option<ObjectId> {
    try_create_token_copy_without_banner_owner(state, original, controller)
        .ok()
        .flatten()
}

pub(crate) fn try_create_token_copy_without_banner_owner(
    state: &mut GameState,
    original: ObjectId,
    controller: PlayerId,
) -> Result<Option<ObjectId>, BoundCrossedV1> {
    let exceptions = crate::copy_entry_v1::copiable_exceptions(state, original);
    let shows_exceptions = exceptions.shows();
    let prototyped = crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, original);
    if prototyped {
        crate::eternal_pauper_pf2c_v1::set_pending_token_prototyped(state, true);
    }
    let created = crate::eternal_cube_c8b_v1::with_token_mods(state, exceptions, |state| {
        create_staged_token_copy(state, original, controller, shows_exceptions)
    });
    if prototyped {
        crate::eternal_pauper_pf2c_v1::set_pending_token_prototyped(state, false);
    }
    created
}

/// Whether `object` is face down on the battlefield. A permanent that has left copies as it
/// last was there (CR 608.2h), also if its card is now face down in exile.
fn is_face_down_permanent(state: &GameState, object: ObjectId) -> bool {
    let live = state.objects.get(object);
    live.zone == Zone::Battlefield && live.v4.face_down_v1.is_some()
}

/// The definition and face of a token copy of `original`. A face-down permanent copies as a
/// creature without a name, never as the hidden card (CR 707.2, 708.2a). Without a token of its
/// own for that, the catalog's face-down form serves, face up. A disguised permanent also has
/// ward {2}, which `create_staged_token_copy` adds in Standard. `None` if neither fits.
fn token_copy_form(state: &GameState, original: ObjectId) -> Option<(u16, u8)> {
    if !is_face_down_permanent(state, original) {
        let live = state.objects.get(original);
        return Some((live.card_def, live.v4.face_index));
    }
    crate::card_def::card_id_by_name(crate::self_reflection_v1::ANONYMOUS_BLUEPRINT)
        .filter(|id| crate::self_reflection_v1::anonymous_blueprint_is_exact(*id))
        .or_else(|| {
            crate::copy_entry_v1::face_down_copy_values(state, original)
                .map(|values| values.card_def)
        })
        .or_else(|| crate::copy_entry_v1::disguised_copy_form(state.objects.get(original)))
        .map(|nameless| (nameless, 0))
}

/// A copy of a disguised creature, or of such a copy, has its ward {2} (CR 702.168a).
fn give_disguise_ward(state: &mut GameState, token: Option<ObjectId>, warded: bool) {
    if let Some(token) = token.filter(|_| warded) {
        state.objects.get_mut(token).v4.ward_generic = 2;
    }
}

/// The token is created with the face it copies (CR 707.8a). It never turns over.
/// `shows_exceptions` tells whether the copy effects on `original` added more than haste.
fn create_staged_token_copy(
    state: &mut GameState,
    original: ObjectId,
    controller: PlayerId,
    shows_exceptions: bool,
) -> Result<Option<ObjectId>, BoundCrossedV1> {
    step_bound_v1::crossed_v1(state)?;
    let Some((card_def, face)) = token_copy_form(state, original) else {
        // A card that didn't ask first must not go on without its token.
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            original,
        ));
        return Ok(None);
    };
    let warded = crate::copy_entry_v1::has_disguise_ward(state.objects.get(original));
    let Ok(copied_abilities) = event::copiable_token_abilities_v1(state, original) else {
        return Ok(None);
    };
    let Ok(copied_nightmare) = crate::effect::harvester_v1::copiable_nightmare(state, original)
    else {
        return Ok(None);
    };
    #[cfg(feature = "popular-202612-fixtures")]
    let creature_grant_v1 = crate::copy_entry_v1::creature_grant(state, original);
    #[cfg(feature = "popular-202612-fixtures")]
    let has_grant = !creature_grant_v1.is_empty();
    #[cfg(not(feature = "popular-202612-fixtures"))]
    let has_grant = false;
    if crate::doubling_season_v48::requires_successor(state)
        || (cfg!(feature = "eternal-fixtures")
            && crate::eternal_cube_c9c_v1::token_doubler_count(state, controller) > 0)
        || copied_abilities != 0
        || copied_nightmare
        || has_grant
        || shows_exceptions
        || (face != 0 && CARD_DEFS[usize::from(card_def)].transform_face.is_some())
    {
        let mut proposal = ProposedEvent::create_token(card_def, controller);
        if let ProposedEvent::CreateToken(token) = &mut proposal {
            token.entry_face_index = (face != 0).then_some(face);
            token.initialization_v48 = Some(crate::doubling_season_v48::TokenEntryV48 {
                copied: true,
                copied_end_step_sacrifices_v1: copied_abilities,
                copied_nightmare_v1: copied_nightmare,
                #[cfg(feature = "popular-202612-fixtures")]
                creature_grant_v1,
                ..Default::default()
            });
        }
        let start = state.engine.event_history.len();
        event::try_propose_and_commit_batch(state, vec![proposal])?;
        #[cfg(test)]
        step_bound_v1::late_writes_v1::note_if_crossed(state, "token copy batch receipt lookup");
        let created = state
            .engine
            .event_history
            .range_v2(start..)
            .iter()
            .find_map(|event| match event {
                CommittedEvent::CreateToken { object, .. } => Some(*object),
                _ => None,
            });
        give_disguise_ward(state, created, warded);
        return Ok(created);
    }
    let start = state.engine.event_log.len();
    event::try_propose_and_commit(state, ProposedEvent::create_token(card_def, controller))?;
    #[cfg(test)]
    step_bound_v1::late_writes_v1::note_if_crossed(state, "token copy receipt lookup");
    let created = state.engine.event_log[start..]
        .iter()
        .find_map(|event| match event {
            CommittedEvent::CreateToken { object, .. } => Some(*object),
            _ => None,
        });
    if let Some(token) = created {
        state.objects.get_mut(token).v4.is_token = true;
    }
    give_disguise_ward(state, created, warded);
    Ok(created)
}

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

// ---- Teferi, Temporal Pilgrim -------------------------------------------

fn teferi_draw_loyalty() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::AddLoyaltyToSource { amount: 1 })
}

const TEFERI_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::ControllerDraws,
    teferi_draw_loyalty,
)];

/// "-2: Create a 2/2 blue Spirit creature token with vigilance and 'Whenever
/// you draw a card, put a +1/+1 counter on this creature.'"
pub fn teferi_create_spirit() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Teferi Spirit Token")
            .expect("Teferi Spirit Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

/// "-12: Target opponent chooses a permanent they control and returns it to
/// its owner's hand. Then they shuffle each nonland permanent they control
/// into its owner's library."
pub fn teferi_ultimate() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::StandardV1(StandardOpV1::PlayerChoosesControlledPermanent {
            player: PlayerRef::Target(0),
            filter: StandardPermanentFilterV1::Any,
            action: StandardChosenActionV1::ReturnToOwnersHand,
        }),
        EffectOp::StandardV1(StandardOpV1::ShuffleNonlandPermanentsIntoLibraries {
            player: PlayerRef::Target(0),
        }),
    ])
}

fn spirit_draw_counter() -> EffectOp {
    EffectOp::BindPlusOnePlusOneCounterToTriggerSource
}

const TEFERI_SPIRIT_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::ControllerDraws,
    spirit_draw_counter,
)];

// ---- Cecil, Dark Knight // Cecil, Redeemed Paladin ----------------------

fn cecil_darkness() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::BindCecilDarkness)
}

fn cecil_protect() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::OtherAttackersGainUntilEndOfTurn {
        keywords: Keywords::INDESTRUCTIBLE,
    })
}

const CECIL_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::DealsDamage, cecil_darkness),
    TriggeredAbilityDef {
        face_index: 1,
        ..trigger(TriggerCondition::Attacks, cecil_protect)
    },
];

/// Replaces a trigger-time template with the event's data, if `effect` is
/// one of this module's templates.
pub(crate) fn materialize_event(
    effect: &EffectOp,
    event: &CommittedEvent,
    state: &GameState,
) -> Option<EffectOp> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(bound) = crate::popular_w07_v1::materialize_event(effect, event, state) {
        return Some(bound);
    }
    if *effect == crate::standard_legends_v1::jodah::template() {
        return crate::standard_legends_v1::jodah::materialize(state, event);
    }
    #[cfg(feature = "eternal-fixtures")]
    if let Some(effect) = crate::eternal_vintage_v1::materialize_event(effect, event, state) {
        return Some(effect);
    }
    match (effect, event) {
        (
            EffectOp::StandardV1(StandardOpV1::BindEtaliPoison),
            CommittedEvent::CombatDamageToPlayer { player, amount, .. },
        ) => Some(EffectOp::StandardV1(StandardOpV1::EtaliPoison {
            player: *player,
            amount: u16::try_from(*amount).unwrap_or(0),
        })),
        (
            EffectOp::StandardV1(StandardOpV1::BindCecilDarkness),
            CommittedEvent::Damage { amount, .. },
        ) => Some(EffectOp::StandardV1(StandardOpV1::CecilDarkness {
            amount: u32::try_from(*amount).unwrap_or(0),
        })),
        (
            EffectOp::StandardV1(StandardOpV1::BindCopyCastSpell),
            CommittedEvent::SpellCast { spell, .. },
        ) => state
            .stack
            .iter()
            .find(|item| item.source == *spell && item.kind == crate::state::StackItemKind::Spell)
            .map(|item| EffectOp::CopySpellSnapshot {
                spell: Box::new(item.clone()),
            }),
        _ => None,
    }
}

/// Whether `effect` is a trigger-time materialization of `template`.
pub(crate) fn template_matches(template: &EffectOp, effect: &EffectOp) -> bool {
    if crate::standard_legends_v1::jodah::template_matches(template, effect) {
        return true;
    }
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_vintage_v1::template_matches(template, effect) {
        return true;
    }
    matches!(
        (template, effect),
        (
            EffectOp::StandardV1(StandardOpV1::BindEtaliPoison),
            EffectOp::StandardV1(StandardOpV1::EtaliPoison { .. })
        ) | (
            EffectOp::StandardV1(StandardOpV1::BindCecilDarkness),
            EffectOp::StandardV1(StandardOpV1::CecilDarkness { .. }),
        ) | (
            EffectOp::StandardV1(StandardOpV1::BindCopyCastSpell),
            EffectOp::CopySpellSnapshot { .. },
        )
    )
}

// ---- Polukranos Reborn // Polukranos, Engine of Ruin ----------------------

/// "{6}{W/P}: Transform Polukranos Reborn. Activate only as a sorcery." and
/// Temple of Power's transform ability.
pub fn transform_source() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::TransformSource)
}

fn polukranos_hydras() -> EffectOp {
    let token = |name| crate::card_def::card_id_by_name(name).expect("Phyrexian Hydra token");
    EffectOp::Sequence(vec![
        EffectOp::CreateToken {
            token_def: token("Phyrexian Hydra Reach Token"),
            controller: PlayerRef::Controller,
        },
        EffectOp::CreateToken {
            token_def: token("Phyrexian Hydra Lifelink Token"),
            controller: PlayerRef::Controller,
        },
    ])
}

/// Trigger conditions owned by this module. Appended to `TriggerCondition`
/// as one variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandardTriggerV1 {
    /// "Whenever this or another nontoken Hydra you control dies", printed on
    /// the back face.
    ThisOrAnotherNontokenHydraYouControlDies,
    /// "At the beginning of your end step", printed on a Room door, which
    /// works only while that door is unlocked.
    ControllerEndStepWhileDoorUnlocked {
        door: u8,
    },
    /// "When you unlock this door."
    YouUnlockThisDoor {
        door: u8,
    },
    /// "At the beginning of your end step, if you gained life this turn"
    /// (and, with `require_lost`, "and lost life").
    ControllerEndStepIfLifeChanged {
        require_lost: bool,
    },
    /// "Whenever another artifact you control with mana value N or greater
    /// enters."
    AnotherControlledArtifactEntersManaValueAtLeast(u8),
    /// A Case's "to solve": at the beginning of your end step, if this Case
    /// is unsolved and its condition holds (719.4).
    ControllerEndStepSolveCase,
    /// "At the beginning of combat on your turn."
    ControllerBeginningOfCombat,
    /// "When this Class becomes level N" (716.2c).
    ClassBecomesLevel {
        level: u8,
    },
    /// "Whenever you cast an instant or sorcery spell", printed at a Class
    /// level, so it works only from that level on.
    YouCastInstantOrSorceryAtClassLevel {
        level: u8,
    },
    /// "Whenever a legendary creature you control enters", on a permanent
    /// that has not become Everflame.
    ControlledLegendaryCreatureEntersUnlessEverflame,
    /// "Whenever you cast an instant or sorcery spell, ... This ability
    /// triggers only once each turn" (`trigger_limit_per_turn`).
    YouCastInstantOrSorceryOncePerTurn,
    YouCastLegendarySpellFromHand,
    /// "When a creature card is exiled this way" (Agatha's Soul Cauldron).
    CreatureCardExiledWithThis,
    ControllerPrecombatMain,
    CastArtifactOrCreatureUsingSourceMana,
    AegisAttached,
    /// A trigger condition owned by the eternal catalog's card module.
    EternalV1(crate::eternal_cards_v1::EternalTriggerV1),
}

/// How many times each turn a trigger condition may trigger, if limited.
pub(crate) fn trigger_limit_per_turn(condition: StandardTriggerV1) -> Option<u16> {
    match condition {
        StandardTriggerV1::YouCastInstantOrSorceryOncePerTurn => Some(1),
        _ => None,
    }
}

const POLUKRANOS_TRIGGERS: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    face_index: 1,
    ..trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ThisOrAnotherNontokenHydraYouControlDies),
        polukranos_hydras,
    )
}];

/// The face `object` showed when the zone change at `events[index]` took
/// it off the battlefield, or `None` when that event is not its departure.
pub(crate) fn departure_face(
    events: &[CommittedEvent],
    index: usize,
    object: ObjectId,
) -> Option<u8> {
    let CommittedEvent::ZoneChange {
        object: moved,
        from: Zone::Battlefield,
        ..
    } = events.get(index)?
    else {
        return None;
    };
    if *moved != object {
        return None;
    }
    Some(
        events[..index]
            .iter()
            .rev()
            .take(3)
            .find_map(|event| match event {
                CommittedEvent::LeftBattlefieldFaceV1 {
                    object: departed,
                    face_index,
                    ..
                } if *departed == object => Some(*face_index),
                CommittedEvent::LeftBattlefieldCopyV1 { source, face_index }
                    if source.source == object =>
                {
                    Some(*face_index)
                }
                _ => None,
            })
            .unwrap_or(0),
    )
}

/// Whether a departure from the battlefield records its face, so leave
/// triggers printed on one face see the face that left.
pub(crate) fn records_departure_face(def: &CardDef) -> bool {
    def.transform_face.is_some()
        && (matches!(def.name, POLUKRANOS | OJER | CECIL)
            || (cfg!(feature = "eternal-fixtures") && def.name == "Lunarch Veteran"))
}

pub(crate) fn trigger_matches(
    condition: StandardTriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    match condition {
        StandardTriggerV1::EternalV1(condition) => {
            crate::eternal_cards_v1::trigger_matches(condition, events, index, source, state)
        }
        StandardTriggerV1::AegisAttached => false, // captured by attach_object_exact
        StandardTriggerV1::ControllerPrecombatMain => {
            // The caller skips the zone, face and ability checks, because
            // this kind of condition also covers departures. Both cards with
            // this trigger print it on the front face of a permanent.
            let live = state.objects.get(source);
            matches!(
                events[index],
                CommittedEvent::BeginningPrecombatMainV1 { active_player }
                    if active_player == live.controller
            ) && live.zone == Zone::Battlefield
                && live.v4.face_index == 0
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
        }
        StandardTriggerV1::CastArtifactOrCreatureUsingSourceMana => {
            let CommittedEvent::SpellCast { spell, controller } = events[index] else {
                return false;
            };
            let live = state.objects.get(source);
            let key = crate::state::ObjectLinkV4 {
                object: source,
                zone_change_count: live.zone_change_count,
            };
            let spell_key = crate::state::ObjectLinkV4 {
                object: spell,
                zone_change_count: state.objects.get(spell).zone_change_count,
            };
            controller == live.controller
                && state.stack.iter().any(|item| {
                    item.source == spell
                        && item.kind == crate::state::StackItemKind::Spell
                        && [CardType::Artifact, CardType::Creature]
                            .into_iter()
                            .any(|kind| crate::engine::stack_spell_has_type(state, item, kind))
                })
                && state.standard_v1.as_ref().is_some_and(|value| {
                    value
                        .paid_spells
                        .iter()
                        .any(|(s, sources)| *s == spell_key && sources.contains(&key))
                })
        }
        StandardTriggerV1::ControllerBeginningOfCombat => {
            let live = state.objects.get(source);
            matches!(
                events[index],
                CommittedEvent::BeginningOfCombat { active_player }
                    if active_player == live.controller
            ) && live.zone == Zone::Battlefield
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
        }
        StandardTriggerV1::CreatureCardExiledWithThis => {
            let CommittedEvent::ZoneChange {
                object,
                to: Zone::Exile,
                ..
            } = events[index]
            else {
                return false;
            };
            let live = state.objects.get(source);
            let exiled = state.objects.get(object);
            live.zone == Zone::Battlefield
                && exiled.zone == Zone::Exile
                && !exiled.v4.is_token
                && exiled.v4.exiled_by
                    == Some(crate::state::ObjectLinkV4 {
                        object: source,
                        zone_change_count: live.zone_change_count,
                    })
                && (CARD_DEFS[exiled.card_def as usize].has_type(CardType::Creature)
                    || (cfg!(feature = "eternal-fixtures")
                        && crate::eternal_cube_c9c_v1::is_grist_card(
                            CARD_DEFS[exiled.card_def as usize].name,
                        )))
        }
        StandardTriggerV1::ClassBecomesLevel { level } => matches!(
            events[index],
            CommittedEvent::ClassLevelGainedV1 { object, zone_change_count, level: gained }
                if object == source
                    && gained == level
                    && zone_change_count == state.objects.get(source).zone_change_count
        ),
        StandardTriggerV1::YouCastInstantOrSorceryOncePerTurn => {
            let CommittedEvent::SpellCast { spell, controller } = events[index] else {
                return false;
            };
            let live = state.objects.get(source);
            controller == live.controller
                && live.zone == Zone::Battlefield
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
                && state.stack.iter().any(|item| {
                    item.source == spell
                        && item.kind == crate::state::StackItemKind::Spell
                        && (crate::engine::stack_spell_has_type(state, item, CardType::Instant)
                            || crate::engine::stack_spell_has_type(state, item, CardType::Sorcery))
                })
        }
        StandardTriggerV1::YouCastLegendarySpellFromHand => {
            crate::standard_legends_v1::jodah::trigger_matches(state, source, &events[index])
        }
        StandardTriggerV1::YouCastInstantOrSorceryAtClassLevel { level } => {
            let CommittedEvent::SpellCast { spell, controller } = events[index] else {
                return false;
            };
            let live = state.objects.get(source);
            controller == live.controller
                && live.zone == Zone::Battlefield
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
                && class_level(state, source) >= level
                && state.stack.iter().any(|item| {
                    item.source == spell
                        && item.kind == crate::state::StackItemKind::Spell
                        && (crate::engine::stack_spell_has_type(state, item, CardType::Instant)
                            || crate::engine::stack_spell_has_type(state, item, CardType::Sorcery))
                })
        }
        StandardTriggerV1::ControllerEndStepIfLifeChanged { require_lost } => {
            let live = state.objects.get(source);
            controller_end_step(events, index, source, state)
                && life_changed_this_turn(state, live.controller, require_lost)
        }
        StandardTriggerV1::ControllerEndStepSolveCase => {
            controller_end_step(events, index, source, state)
                && !case_solved(state, source)
                && case_condition_met(state, source)
        }
        StandardTriggerV1::ControlledLegendaryCreatureEntersUnlessEverflame => {
            let Some(object) = crate::trigger::battlefield_entry_object(&events[index]) else {
                return false;
            };
            let live = state.objects.get(source);
            live.zone == Zone::Battlefield
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
                && !is_everflame(state, source)
                && state.objects.get(object).controller == live.controller
                && crate::engine::object_has_type(state, object, CardType::Creature)
                && crate::engine::effective_supertypes(state, object)
                    .contains(&crate::card_def::Supertype::Legendary)
        }
        StandardTriggerV1::AnotherControlledArtifactEntersManaValueAtLeast(minimum) => {
            let Some(object) = crate::trigger::battlefield_entry_object(&events[index]) else {
                return false;
            };
            let live = state.objects.get(source);
            live.zone == Zone::Battlefield
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
                && object != source
                && state.objects.get(object).controller == live.controller
                && crate::engine::object_has_type(state, object, CardType::Artifact)
                && mana_value(state, object) >= u16::from(minimum)
        }
        StandardTriggerV1::ControllerEndStepWhileDoorUnlocked { door } => {
            let live = state.objects.get(source);
            matches!(
                events[index],
                CommittedEvent::BeginningEndStep { active_player, .. }
                    if active_player == live.controller
            ) && live.zone == Zone::Battlefield
                && door_unlocked(state, source, door)
        }
        StandardTriggerV1::YouUnlockThisDoor { door } => matches!(
            events[index],
            CommittedEvent::RoomDoorUnlockedV1 { object, zone_change_count, door: unlocked }
                if object == source
                    && unlocked == door
                    && zone_change_count == state.objects.get(source).zone_change_count
        ),
        StandardTriggerV1::ThisOrAnotherNontokenHydraYouControlDies => {
            let CommittedEvent::ZoneChange {
                object,
                from: Zone::Battlefield,
                to: Zone::Graveyard,
                controller_before,
            } = &events[index]
            else {
                return false;
            };
            if *object == source {
                return departure_face(events, index, source) == Some(1);
            }
            // The source sees another Hydra die while it is on the
            // battlefield showing this face, or as it leaves alongside it.
            let source_live = state.objects.get(source);
            let watching = (source_live.zone == Zone::Battlefield
                && source_live.v4.face_index == 1
                && crate::continuous_characteristics_v1::printed_abilities_active(state, source))
                || events.iter().enumerate().any(|(i, _)| {
                    departure_face(events, i, source) == Some(1)
                        && matches!(
                            events[i],
                            CommittedEvent::ZoneChange {
                                to: Zone::Graveyard,
                                ..
                            }
                        )
                });
            let source_controller = if source_live.zone == Zone::Battlefield {
                source_live.controller
            } else {
                events
                    .iter()
                    .find_map(|event| match event {
                        CommittedEvent::ZoneChange {
                            object,
                            from: Zone::Battlefield,
                            controller_before,
                            ..
                        } if *object == source => Some(*controller_before),
                        _ => None,
                    })
                    .unwrap_or(source_live.controller)
            };
            let died = state.objects.get(*object);
            let def = &CARD_DEFS[died.card_def as usize];
            watching
                && *controller_before == source_controller
                && !died.v4.is_token
                && def.has_type(CardType::Creature)
                && def.subtypes.contains(&Subtype::Hydra)
        }
    }
}

// ---- Ojer Axonil, Deepest Might // Temple of Power -------------------------

const CECIL: &str = "Cecil, Dark Knight";
const POLUKRANOS: &str = "Polukranos Reborn";
const OJER: &str = "Ojer Axonil, Deepest Might";

fn ojer_returns() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::ReturnSourceTappedAndTransformed)
}

const OJER_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::LeftBattlefieldToGraveyard,
    ojer_returns,
)];

/// "If a red source you control would deal an amount of noncombat damage
/// less than Ojer Axonil's power to an opponent, that source deals damage
/// equal to Ojer Axonil's power instead."
pub(crate) fn replace_damage(state: &GameState, damage: &mut DamageProposed) {
    let power = applicable_ojers(state, damage)
        .map(|(_, power)| power)
        .max();
    if let Some(power) = power {
        damage.amount = power;
    }
}

fn ojer_source_controller(state: &GameState, damage: &DamageProposed) -> Option<PlayerId> {
    if damage.is_combat || damage.amount <= 0 {
        return None;
    }
    let Target::Player(damaged) = damage.target else {
        return None;
    };
    let source = state.objects.try_get(damage.source)?;
    let controller = damage
        .historical_facts(state)
        .expect("validated historical source")
        .map_or(source.controller, |facts| facts.source.controller);
    if damaged != controller.opponent()
        || crate::event::damage_color_mask(state, damage)
            & crate::card_def::mana_colors_mask(&[ManaColor::R])
            == 0
    {
        return None;
    }
    Some(controller)
}

fn active_ojers(state: &GameState, controller: PlayerId) -> impl Iterator<Item = ObjectId> + '_ {
    state.players[controller.index()]
        .battlefield
        .iter()
        .copied()
        .filter(move |id| {
            let live = state.objects.get(*id);
            live.v4.face_index == 0
                && CARD_DEFS[live.card_def as usize].name == OJER
                && crate::continuous_characteristics_v1::printed_abilities_active(state, *id)
        })
}

pub(crate) fn has_active_ojer(state: &GameState, controller: PlayerId) -> bool {
    active_ojers(state, controller).next().is_some()
}

pub(crate) fn matching_ojers<'a>(
    state: &'a GameState,
    damage: &DamageProposed,
) -> impl Iterator<Item = (ObjectId, i32)> + 'a {
    ojer_source_controller(state, damage)
        .into_iter()
        .flat_map(move |controller| active_ojers(state, controller))
        .map(move |id| (id, crate::engine::effective_power(state, id)))
}

pub(crate) fn applicable_ojers<'a>(
    state: &'a GameState,
    damage: &DamageProposed,
) -> impl Iterator<Item = (ObjectId, i32)> + 'a {
    let amount = damage.amount;
    matching_ojers(state, damage).filter(move |(_, power)| amount < *power)
}

/// Records noncombat damage dealt by red sources for Temple of Power.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn after_damage(state: &mut GameState, source: ObjectId, amount: i32, is_combat: bool) {
    if is_combat || amount <= 0 {
        return;
    }
    let Some(live) = state.objects.try_get(source) else {
        return;
    };
    if crate::engine::object_color_mask(state, source)
        & crate::card_def::mana_colors_mask(&[ManaColor::R])
        == 0
    {
        return;
    }
    let controller = live.controller;
    let turn = state.turn_key_v1();
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    let (recorded_turn, totals) = standard.red_noncombat_damage.get_or_insert((turn, [0, 0]));
    if *recorded_turn != turn {
        *recorded_turn = turn;
        *totals = [0, 0];
    }
    let total = &mut totals[controller.index()];
    *total = total.saturating_add(amount.unsigned_abs());
}

#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn after_historical_damage(
    state: &mut GameState,
    facts: crate::event::HistoricalDamageSourceV1,
    amount: i32,
    is_combat: bool,
) {
    if is_combat
        || amount <= 0
        || facts.color_mask & crate::card_def::mana_color_mask(ManaColor::R) == 0
    {
        return;
    }
    let turn = state.turn_key_v1();
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    let (recorded_turn, totals) = standard.red_noncombat_damage.get_or_insert((turn, [0, 0]));
    if *recorded_turn != turn {
        *recorded_turn = turn;
        *totals = [0, 0];
    }
    let total = &mut totals[facts.source.controller.index()];
    *total = total.saturating_add(amount.unsigned_abs());
}

fn red_noncombat_damage_this_turn(state: &GameState, player: PlayerId) -> u32 {
    state
        .standard_v1
        .as_ref()
        .and_then(|standard| standard.red_noncombat_damage)
        .filter(|(turn, _)| *turn == state.turn_key_v1())
        .map_or(0, |(_, totals)| totals[player.index()])
}

/// Restrictions printed on this module's abilities. The caller checks
/// the host's locks separately, including for abilities from a donor.
pub(crate) fn activation_allowed(
    state: &GameState,
    source: ObjectId,
    def: &CardDef,
    ability_index: usize,
) -> bool {
    #[cfg(feature = "eternal-fixtures")]
    if !crate::eternal_vintage_v1::activation_allowed(state, source, def.name, ability_index) {
        return false;
    }
    if def.name == ROOM {
        // A door can be unlocked only while it is locked.
        return u8::try_from(ability_index)
            .is_ok_and(|door| door < 2 && !door_unlocked(state, source, door));
    }
    if def.name == THE_IRENCRAG {
        // Equip {3} exists only once it is Everflame.
        return is_everflame(state, source);
    }
    if def.name == CASE_OF_THE_UNEATEN_FEAST {
        // "Solved -- Sacrifice this Case: ..."
        return case_solved(state, source);
    }
    if is_class(def.name) {
        // Level N+1 can be gained only at level N (716.2a).
        return usize::from(class_level(state, source)) == ability_index + 1;
    }
    if def.transform_face.is_none() {
        return true;
    }
    match (def.name, ability_index) {
        // "Activate only if red sources you controlled dealt 4 or more
        // noncombat damage this turn."
        (OJER, 0) => {
            red_noncombat_damage_this_turn(state, state.objects.get(source).controller) >= 4
        }
        _ => true,
    }
}

/// Whether `def` is a land card with a basic land type. All mana of such a card
/// comes with its types (305.6), as a test checks for every one.
pub(crate) fn has_basic_land_type(def: &CardDef) -> bool {
    def.is_land
        && def.subtypes.iter().any(|subtype| {
            matches!(
                subtype,
                Subtype::Plains
                    | Subtype::Island
                    | Subtype::Swamp
                    | Subtype::Mountain
                    | Subtype::Forest
            )
        })
}

/// Whether the land card `object` lost the mana of its own abilities with its land
/// types (305.6). Swift Reconfiguration made it a Vehicle (205.1a). That is all the
/// mana such a card has, and no other rule in `mana_abilities_active` but the lock
/// is about one. Mana that an effect grants it isn't part of this. The card is
/// asked first, because that is cheap and enough for every other permanent. A copy
/// keeps its mana for now, see `shows_its_own_front`.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn mana_left_with_land_types(
    state: &GameState,
    object: ObjectId,
    def: &CardDef,
) -> bool {
    has_basic_land_type(def)
        && !crate::engine::object_has_type(state, object, CardType::Land)
        && crate::eternal_legacy_e8a_v1::statics::shows_its_own_front(state, object)
}

/// Whether `object`'s mana abilities exist on the face it shows.
pub(crate) fn mana_abilities_active(state: &GameState, object: ObjectId, def: &CardDef) -> bool {
    if activations_locked(state, object) {
        return false;
    }
    #[cfg(feature = "eternal-fixtures")]
    if mana_left_with_land_types(state, object, def) {
        return false;
    }
    #[cfg(feature = "eternal-fixtures")]
    if let Some(active) = crate::eternal_vintage_v1::mana_abilities_active(state, object, def.name)
    {
        return active;
    }
    if def.name == THE_IRENCRAG {
        // Everflame loses all other abilities.
        return !is_everflame(state, object);
    }
    !matches!(def.name, OJER | "Thousand Moons Smithy")
        || state.objects.get(object).v4.face_index == 1
}

/// Triggered abilities of this module's cards, by registry name.
pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        "Drakuseth, Maw of Flames" => &DRAKUSETH_TRIGGERS_V1,
        "Etali, Primal Storm" => &ETALI_PRIMAL_STORM_TRIGGERS_V1,
        "Thousand Moons Smithy" => &SMITHY_TRIGGERS,
        "Etali, Primal Conqueror" => &ETALI_TRIGGERS,
        "Subterranean Schooner" => &SCHOONER_TRIGGERS,
        "Spring-Loaded Sawblades" => &SAWBLADES_TRIGGERS,
        "Teferi, Temporal Pilgrim" => &TEFERI_TRIGGERS,
        "Teferi Spirit Token" => &TEFERI_SPIRIT_TRIGGERS,
        CECIL => &CECIL_TRIGGERS,
        POLUKRANOS => &POLUKRANOS_TRIGGERS,
        OJER => &OJER_TRIGGERS,
        ROOM => &ROOM_TRIGGERS,
        CANDY_TRAIL => &SCRY_TWO_ON_ENTRY_TRIGGERS,
        WARLEADERS_CALL => &WARLEADERS_CALL_TRIGGERS,
        LUNAR_CONVOCATION => &LUNAR_CONVOCATION_TRIGGERS,
        SIMULACRUM_SYNTHESIZER => &SIMULACRUM_SYNTHESIZER_TRIGGERS,
        CASE_OF_THE_GATEWAY_EXPRESS => &GATEWAY_EXPRESS_TRIGGERS,
        CASE_OF_THE_UNEATEN_FEAST => &UNEATEN_FEAST_TRIGGERS,
        INNKEEPERS_TALENT => &INNKEEPERS_TALENT_TRIGGERS,
        STORMCHASERS_TALENT => &STORMCHASERS_TALENT_TRIGGERS,
        FABLE_GOBLIN_SHAMAN_TOKEN => &FABLE_GOBLIN_SHAMAN_TRIGGERS,
        THE_IRENCRAG => &THE_IRENCRAG_TRIGGERS,
        CLAY_FIRED_BRICKS => &CLAY_FIRED_BRICKS_TRIGGERS,
        CHANDRA => &CHANDRA_TRIGGERS,
        "Jodah, the Unifier" => &JODAH_TRIGGERS,
        AGATHAS_SOUL_CAULDRON => &CAULDRON_TRIGGERS,
        ASSIMILATION_AEGIS => &AEGIS_TRIGGERS,
        "Otter Prowess Token" => &PROWESS_TRIGGERS,
        SEAM_RIP | DUSK_ROSE_RELIQUARY | SHELTERED_BY_GHOSTS | HARDLIGHT_CONTAINMENT => {
            &EXILE_UNTIL_LEAVES_TRIGGERS
        }
        _ => crate::eternal_cards_v1::triggers_for(name),
    }
}

/// FDN193. Target zero is mandatory; optional targets keep their original slots.
pub fn drakuseth_attack_v1() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::DamageTargetsByPositionV1 {
        first_amount: 4,
        other_amount: 3,
    })
}

fn etali_primal_storm_attack_v1() -> EffectOp {
    EffectOp::ExileTopEachPlayerThenCastV1
}
// FDN194 follows the actual contiguous Progenitus480 prerequisite.
static ETALI_PRIMAL_STORM_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: etali_primal_storm_attack_v1,
}];

static DRAKUSETH_TRIGGERS_V1: [TriggeredAbilityDef; 1] = [TriggeredAbilityDef {
    condition: TriggerCondition::Attacks,
    home_zone: Zone::Battlefield,
    intervening_if_kicked: false,
    intervening_if_controls_another_source_card: false,
    face_index: 0,
    effect: drakuseth_attack_v1,
}];

// ---- Blue Sun's Twilight ---------------------------------------------------

const BLUE_SUNS_TWILIGHT: &str = "Blue Sun's Twilight";

pub fn blue_suns_twilight() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::GainControlOfTargetCreatureCopyAtXFive)
}

/// "Target creature with mana value X or less": Blue Sun's Twilight, and
/// Dominate in eternal builds (wave P3c).
pub(crate) fn x_bounded_creature_target(def: &CardDef) -> bool {
    // March reuses the same mana-value bound. Its own target predicate
    // admits artifacts and enchantments as well as creatures.
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w04_v1::is_march(def) {
        return true;
    }
    (def.cost.x_count != 0 && def.name == BLUE_SUNS_TWILIGHT)
        || (cfg!(feature = "eternal-fixtures")
            && crate::eternal_premodern_p3c_v1::statics::x_bounded_creature_target(def))
}

/// Whether this card's spell targets depend on more than its target spec.
pub(crate) fn filters_cast_targets(def: &CardDef) -> bool {
    x_bounded_creature_target(def)
}

/// "Target creature with mana value X or less": the kernel announces X after
/// targets, so a creature is a legal choice when some payable X reaches its
/// mana value, and X is then at least that mana value (`minimum_x`).
pub(crate) fn cast_target_allowed(
    def: &CardDef,
    source: ObjectId,
    controller: PlayerId,
    target: Target,
    state: &GameState,
) -> bool {
    match target {
        Target::Object(object) if x_bounded_creature_target(def) => {
            crate::engine::x_target_is_payable(
                def,
                source,
                controller,
                target,
                mana_value(state, object),
                state,
            )
        }
        _ => true,
    }
}

/// The least X this spell may announce with these targets.
pub(crate) fn minimum_x(def: &CardDef, targets: &[Target], state: &GameState) -> u8 {
    if cfg!(feature = "eternal-fixtures") {
        if let Some(minimum) = crate::eternal_e5a_v1::choices::minimum_x(def.name, targets, state) {
            return minimum;
        }
        if let Some(minimum) = crate::eternal_legacy_e9a_v1::statics::minimum_x(def.name, targets) {
            return minimum;
        }
        // Pest Infestation: "up to X target artifacts and/or enchantments".
        if let Some(minimum) = crate::eternal_cube_c1b_v1::minimum_x(def.name, targets) {
            return minimum;
        }
        // Thieving Skydiver: "Kicker {X}. X can't be 0."
        if let Some(minimum) = crate::eternal_cube_c8c_v1::minimum_x(def.name, state) {
            return minimum;
        }
        // "Exile X cards from your graveyard" (wave P1a): X is the number
        // of cards the cast chose to exile. Sickening Shoal's alternative
        // cost (wave S1e): X is the exiled card's mana value.
        if let Some(pending) = state.engine.pending_cast.as_ref() {
            if state
                .objects
                .try_get(pending.spell)
                .is_some_and(|spell| std::ptr::eq(&CARD_DEFS[spell.card_def as usize], def))
            {
                if let Some(x) = crate::engine::forced_cast_x(pending, def, state) {
                    return u8::try_from(x).unwrap_or(u8::MAX);
                }
            }
        }
    }
    match targets.first() {
        Some(Target::Object(object)) if x_bounded_creature_target(def) => {
            u8::try_from(mana_value(state, *object)).unwrap_or(u8::MAX)
        }
        _ => 0,
    }
}

// ---- Rooms: Unholy Annex // Ritual Chamber ---------------------------------

const ROOM: &str = "Unholy Annex // Ritual Chamber";

/// Room doors share the cast-mode machinery, but choosing the right door is
/// a choice of spell characteristics, not an alternative payment cost.
pub(crate) fn room_cast_mana_value(
    def: &CardDef,
    method: crate::state::CastMethodV4,
) -> Option<u16> {
    if def.name != ROOM {
        return None;
    }
    match method {
        crate::state::CastMethodV4::Normal => Some(3),
        crate::state::CastMethodV4::Alternative => Some(5),
        _ => None,
    }
}

/// CR709.5 and the DSK release notes: only unlocked doors contribute their
/// names, costs and colors on the battlefield. Elsewhere both halves apply,
/// except on the stack, where only the chosen half applies.
/// https://magic.wizards.com/en/news/feature/duskmourn-house-of-horror-release-notes
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn room_characteristics(
    state: &GameState,
    object: ObjectId,
) -> Option<(&'static str, u16, u8)> {
    let live = state.objects.get(object);
    let def = &CARD_DEFS[live.card_def as usize];
    if def.name != ROOM {
        return None;
    }
    let (left, right) = def.name.split_once(" // ")?;
    let doors = if live.zone == Zone::Battlefield {
        u8::from(door_unlocked(state, object, 0)) | (u8::from(door_unlocked(state, object, 1)) << 1)
    } else if live.zone == Zone::Stack {
        let method = state
            .stack
            .iter()
            .find(|item| item.source == object && item.kind == crate::state::StackItemKind::Spell)
            .and_then(|item| item.v4.cast_method)
            .or_else(|| {
                live.v4
                    .spell_cast_origin
                    .and_then(|origin| origin.finalized_method)
            });
        if method == Some(crate::state::CastMethodV4::Alternative) {
            2
        } else {
            1
        }
    } else {
        3
    };
    Some(match doors {
        0 => ("", 0, 0),
        1 => (left, 3, crate::card_def::mana_color_mask(ManaColor::B)),
        2 => (right, 5, crate::card_def::mana_color_mask(ManaColor::B)),
        _ => (ROOM, 8, crate::card_def::mana_color_mask(ManaColor::B)),
    })
}

/// Whether `door` (0 left, 1 right) of this exact Room incarnation is
/// unlocked.
pub(crate) fn door_unlocked(state: &GameState, object: ObjectId, door: u8) -> bool {
    let live = state.objects.get(object);
    live.zone == Zone::Battlefield
        && state.standard_v1.as_ref().is_some_and(|standard| {
            standard.rooms.iter().any(|room| {
                room.object == object
                    && room.zone_change_count == live.zone_change_count
                    && room.unlocked & (1 << door) != 0
            })
        })
}

/// Unlocks `door` of a battlefield Room and records the unlock event that
/// "when you unlock this door" abilities trigger on. Unlocking an unlocked
/// door does nothing.
fn unlock_door(state: &mut GameState, object: ObjectId, door: u8) {
    if door > 1 || door_unlocked(state, object, door) {
        return;
    }
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield {
        return;
    }
    let zone_change_count = live.zone_change_count;
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    // Forget Rooms that have since left the battlefield.
    let objects = &state.objects;
    standard.rooms.retain(|room| {
        objects.try_get(room.object).is_some_and(|live| {
            live.zone == Zone::Battlefield && live.zone_change_count == room.zone_change_count
        })
    });
    match standard
        .rooms
        .iter_mut()
        .find(|room| room.object == object && room.zone_change_count == zone_change_count)
    {
        Some(room) => room.unlocked |= 1 << door,
        None => standard.rooms.push(RoomDoorsV1 {
            object,
            zone_change_count,
            unlocked: 1 << door,
        }),
    }
    state
        .engine
        .event_log
        .push(CommittedEvent::RoomDoorUnlockedV1 {
            object,
            zone_change_count,
            door,
        });
}

/// A resolving Room spell enters the battlefield. The half that was cast is
/// the one whose door unlocks: the left half is the card's normal cost and
/// the right half its alternative cost.
fn room_enters(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    let door = match state
        .objects
        .get(ctx.source)
        .v4
        .spell_cast_origin
        .and_then(|origin| origin.finalized_method)
    {
        Some(crate::state::CastMethodV4::Normal) => Some(0),
        Some(crate::state::CastMethodV4::Alternative) => Some(1),
        _ => None,
    };
    crate::effect::try_execute_v1(
        &EffectOp::MoveObject {
            object: crate::effect::ObjectRef::ThisSource,
            to_zone: Zone::Battlefield,
        },
        ctx,
        state,
    )?;
    if let Some(door) = door {
        #[cfg(test)]
        step_bound_v1::late_reads_v1::note_if_crossed(state, "Room entry destination");
        if state.objects.get(ctx.source).zone == Zone::Battlefield {
            unlock_door(state, ctx.source, door);
        }
    }
    Ok(())
}

pub fn room_enters_program() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::RoomEnters)
}

/// Unlocking a door is a special action (709.5e): it doesn't use the stack.
pub fn unlock_left_door() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::UnlockSourceDoor { door: 0 })
}

pub fn unlock_right_door() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::UnlockSourceDoor { door: 1 })
}

/// Whether this activated ability is a special action that takes effect
/// as soon as its cost is paid instead of using the stack.
pub(crate) fn is_special_action(def: &CardDef, ability_index: u8) -> bool {
    def.name == ROOM && ability_index < 2
}

/// Performs a paid special action of `source`.
pub(crate) fn special_action(state: &mut GameState, source: ObjectId, ability_index: u8) {
    unlock_door(state, source, ability_index);
}

/// Unholy Annex: "At the beginning of your end step, draw a card. If you
/// control a Demon, each opponent loses 2 life and you gain 2 life.
/// Otherwise, you lose 2 life."
fn unholy_annex_end_step() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::Conditional {
            cond: crate::effect::EffectCond::ControlsOtherSubtypeCount {
                subtype: Subtype::Demon,
                minimum_count: 1,
            },
            then: Box::new(EffectOp::Sequence(vec![
                EffectOp::LoseLife {
                    player: PlayerRef::Opponent,
                    amount: 2,
                },
                EffectOp::GainLife {
                    player: PlayerRef::Controller,
                    amount: 2,
                },
            ])),
            else_: Box::new(EffectOp::LoseLife {
                player: PlayerRef::Controller,
                amount: 2,
            }),
        },
    ])
}

/// Ritual Chamber: "When you unlock this door, create a 6/6 black Demon
/// creature token with flying."
fn ritual_chamber_demon() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Demon Flying Token")
            .expect("Demon Flying Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

const ROOM_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerEndStepWhileDoorUnlocked {
            door: 0,
        }),
        unholy_annex_end_step,
    ),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::YouUnlockThisDoor { door: 1 }),
        ritual_chamber_demon,
    ),
];

// ---- Exile until this leaves, and Auras -------------------------------------

const SEAM_RIP: &str = "Seam Rip";
const DUSK_ROSE_RELIQUARY: &str = "Dusk Rose Reliquary";
const SHELTERED_BY_GHOSTS: &str = "Sheltered by Ghosts";
const HARDLIGHT_CONTAINMENT: &str = "Hardlight Containment";

fn exile_target_until_source_leaves() -> EffectOp {
    EffectOp::ExileTargetLinkedToSource {
        object: crate::effect::ObjectRef::Target(0),
    }
}

/// "When this enters, exile target ... until this leaves the battlefield."
const EXILE_UNTIL_LEAVES_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::Etb,
    exile_target_until_source_leaves,
)];

/// The target of a triggered ability of this module's cards, by printed
/// name and the trigger's effect; `None` when the module doesn't own it.
pub(crate) fn trigger_target_spec(
    name: &str,
    effect: &EffectOp,
) -> Option<crate::card_def::TargetSpec> {
    use crate::card_def::TargetSpec;
    if let Some(spec) = crate::eternal_cards_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    if name == "Subterranean Schooner" {
        return Some(TargetSpec::StandardV1(
            StandardTargetV1::CrewedSourceThisTurn,
        ));
    }
    if name == "Spring-Loaded Sawblades" {
        return Some(TargetSpec::StandardV1(
            StandardTargetV1::TappedOpponentCreature,
        ));
    }
    if name == CASE_OF_THE_GATEWAY_EXPRESS && *effect == gateway_express_damage() {
        return Some(TargetSpec::OpponentControlledCreature);
    }
    if name == AGATHAS_SOUL_CAULDRON && *effect == cauldron_counter() {
        return Some(TargetSpec::ControlledCreature);
    }
    if name == INNKEEPERS_TALENT && *effect == innkeeper_counter() {
        return Some(TargetSpec::ControlledCreature);
    }
    if name == STORMCHASERS_TALENT && *effect == stormchaser_regrowth() {
        return Some(TargetSpec::StandardV1(
            StandardTargetV1::InstantOrSorceryCardInOwnGraveyard,
        ));
    }
    if *effect != exile_target_until_source_leaves() {
        return None;
    }
    Some(match name {
        SEAM_RIP => {
            TargetSpec::StandardV1(StandardTargetV1::OpponentNonlandPermanentManaValueAtMost(2))
        }
        DUSK_ROSE_RELIQUARY => TargetSpec::StandardV1(StandardTargetV1::OpponentArtifactOrCreature),
        SHELTERED_BY_GHOSTS => TargetSpec::StandardV1(StandardTargetV1::OpponentNonlandPermanent),
        HARDLIGHT_CONTAINMENT => TargetSpec::OpponentControlledCreature,
        ASSIMILATION_AEGIS => TargetSpec::StandardV1(StandardTargetV1::UpToOneCreature),
        _ => return None,
    })
}

pub fn aura_enters() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::AuraEnters)
}

/// Whether `def` is one of this module's Auras.
pub(crate) fn is_aura(def: &CardDef) -> bool {
    matches!(def.name, SHELTERED_BY_GHOSTS | HARDLIGHT_CONTAINMENT)
        || (cfg!(feature = "eternal-fixtures") && crate::eternal_pauper_e6b_v1::is_aura(def))
}

/// Whether this module's Aura `def`, controlled by `controller`, may
/// enchant `host`: Sheltered by Ghosts "enchant creature you control",
/// Hardlight Containment "enchant artifact you control". `None` for every
/// other definition.
pub(crate) fn aura_host_legal(
    def: &CardDef,
    controller: PlayerId,
    host: ObjectId,
    state: &GameState,
) -> Option<bool> {
    let live = state.objects.get(host);
    let type_ok = |card_type| crate::engine::object_has_type(state, host, card_type);
    let card_type = match def.name {
        SHELTERED_BY_GHOSTS => CardType::Creature,
        HARDLIGHT_CONTAINMENT => CardType::Artifact,
        _ => return crate::eternal_pauper_e6b_v1::aura_host_legal(def, controller, host, state),
    };
    Some(live.zone == Zone::Battlefield && live.controller == controller && type_ok(card_type))
}

fn aura_enters_battlefield(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    let Some(Target::Object(host)) = ctx.targets.first().copied() else {
        return Ok(());
    };
    let def = &CARD_DEFS[state.objects.get(ctx.source).card_def as usize];
    let legal = state.objects.get(ctx.source).zone == Zone::Stack
        && ctx.target_incarnation_matches(0, state)
        && aura_host_legal(def, ctx.controller, host, state) == Some(true);
    if !legal {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            ctx.source,
        ));
        return Ok(());
    }
    event::try_propose_and_commit(
        state,
        ProposedEvent::zone_change(ctx.source, Zone::Battlefield),
    )?;
    let aura = state.objects.get(ctx.source);
    if aura.zone != Zone::Battlefield {
        return Ok(());
    }
    let aura_generation = aura.zone_change_count;
    let host_generation = state.objects.get(host).zone_change_count;
    if state
        .attach_object_exact(ctx.source, aura_generation, host, host_generation)
        .is_err()
    {
        state.engine.halted = Some((
            crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            ctx.source,
        ));
    }
    Ok(())
}

/// Ward amounts `host` gains from this module's Auras attached to it
/// ("Enchanted permanent has ward {N}").
pub(crate) fn granted_wards(state: &GameState, host: ObjectId) -> Vec<u8> {
    granted_wards_after(state, host, None)
}

/// `granted_wards`, only those whose source is later than `after` (613.7).
pub(crate) fn granted_wards_after(
    state: &GameState,
    host: ObjectId,
    after: Option<u64>,
) -> Vec<u8> {
    let is_later = |source: ObjectId| {
        after.is_none_or(|after| state.objects.get(source).v4.layer_timestamp > Some(after))
    };
    let Some(host_live) = state.objects.try_get(host) else {
        return Vec::new();
    };
    let link = crate::state::ObjectLinkV4 {
        object: host,
        zone_change_count: host_live.zone_change_count,
    };
    let mut wards = host_live
        .attachments
        .iter()
        .filter_map(|&attached| {
            let aura = state.objects.try_get(attached)?;
            if aura.zone != Zone::Battlefield || aura.v4.attached_to != Some(link) {
                return None;
            }
            granted_ward_of(CARD_DEFS[aura.card_def as usize].name).filter(|_| is_later(attached))
        })
        .collect::<Vec<_>>();
    // Innkeeper's Talent level 2: "Permanents you control with counters on
    // them have ward {1}."
    if host_live.zone == Zone::Battlefield && has_counters(state, host) {
        let talents = classes_at(state, host_live.controller, INNKEEPERS_TALENT, 2);
        wards.extend(talents.filter(|&talent| is_later(talent)).map(|_| 1));
    }
    wards
}

fn granted_ward_of(name: &str) -> Option<u8> {
    match name {
        SHELTERED_BY_GHOSTS => Some(2),
        HARDLIGHT_CONTAINMENT => Some(1),
        _ => None,
    }
}

/// Whether some definition in this catalog grants ward `generic`, so a
/// ward trigger restored after its Aura left can still be recognized.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn ward_grant_exists(generic: u8) -> bool {
    CARD_DEFS
        .iter()
        .any(|def| granted_ward_of(def.name) == Some(generic))
}

// ---- Life, attack and anthem watchers --------------------------------------

/// Records a life total change for this turn's "gained life"/"lost life"
/// conditions.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn record_life(state: &mut GameState, player: PlayerId, gained: i32, lost: i32) {
    if gained <= 0 && lost <= 0 {
        return;
    }
    let turn = state.turn_key_v1();
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    let (recorded_turn, gains, losses) =
        standard
            .life_this_turn
            .get_or_insert((turn, [0, 0], [0, 0]));
    if *recorded_turn != turn {
        *recorded_turn = turn;
        *gains = [0, 0];
        *losses = [0, 0];
    }
    let index = player.index();
    gains[index] = gains[index].saturating_add(gained.max(0).unsigned_abs());
    losses[index] = losses[index].saturating_add(lost.max(0).unsigned_abs());
}

pub(crate) fn life_gained_this_turn(state: &GameState, player: PlayerId) -> u32 {
    state
        .standard_v1
        .as_ref()
        .and_then(|standard| standard.life_this_turn)
        .filter(|(turn, _, _)| *turn == state.turn_key_v1())
        .map_or(0, |(_, gains, _)| gains[player.index()])
}

fn life_changed_this_turn(state: &GameState, player: PlayerId, require_lost: bool) -> bool {
    state
        .standard_v1
        .as_ref()
        .and_then(|standard| standard.life_this_turn)
        .filter(|(turn, _, _)| *turn == state.turn_key_v1())
        .is_some_and(|(_, gains, losses)| {
            gains[player.index()] > 0 && (!require_lost || losses[player.index()] > 0)
        })
}

/// Records declared attackers for this turn's "creatures attacked this
/// turn" count.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn record_attackers(state: &mut GameState, count: usize) {
    if count == 0 {
        return;
    }
    let turn = state.turn_key_v1();
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    let (recorded_turn, total) = standard.attackers_this_turn.get_or_insert((turn, 0));
    if *recorded_turn != turn {
        *recorded_turn = turn;
        *total = 0;
    }
    *total = total.saturating_add(u32::try_from(count).unwrap_or(u32::MAX));
}

fn attackers_this_turn(state: &GameState) -> u32 {
    state.creatures_attacked_this_turn_v1()
}

/// "At the beginning of your end step", for a source on the battlefield
/// whose printed abilities function.
fn controller_end_step(
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    let live = state.objects.get(source);
    matches!(
        events[index],
        CommittedEvent::BeginningEndStep { active_player, .. } if active_player == live.controller
    ) && live.zone == Zone::Battlefield
        && crate::continuous_characteristics_v1::printed_abilities_active(state, source)
}

#[cfg(all(test, feature = "standard-magezero-fixtures"))]
#[path = "controlled_boost_tests.rs"]
mod controlled_boost_tests;

/// Power and toughness this module's static abilities give `object`:
/// Warleader's Call's and a solved Case of the Gateway Express's anthems,
/// and the Construct token's "+1/+1 for each artifact you control".
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn controlled_boost(state: &GameState, object: ObjectId) -> (i128, i128) {
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield
        || !crate::engine::object_has_type(state, object, CardType::Creature)
    {
        return (0, 0);
    }
    let controller = live.controller;
    let emblems = ninja_emblems(state).map_or(0, |counts| counts[controller.index()]);
    let emblem_boost = if emblems != 0
        && (crate::engine::has_effective_subtype(state, object, Subtype::Ninja)
            || crate::engine::has_effective_subtype(state, object, Subtype::NinjaAllCaps))
    {
        i128::from(emblems)
    } else {
        0
    };
    let construct = CARD_DEFS[live.card_def as usize].name == KARN_CONSTRUCT_TOKEN;
    let mut boost = (emblem_boost, emblem_boost);
    let mut artifacts = 0_i128;
    for &id in &state.players[controller.index()].battlefield {
        if construct && crate::engine::object_has_type(state, id, CardType::Artifact) {
            artifacts += 1;
        }
        let name = CARD_DEFS[state.objects.get(id).card_def as usize].name;
        if !matches!(
            name,
            WARLEADERS_CALL | CASE_OF_THE_GATEWAY_EXPRESS | CLAY_FIRED_BRICKS
        ) || !crate::continuous_characteristics_v1::printed_abilities_active(state, id)
        {
            continue;
        }
        if name == CLAY_FIRED_BRICKS {
            // Cosmium Kiln: "Creatures you control get +1/+1."
            if state.objects.get(id).v4.face_index == 1 {
                boost.0 += 1;
                boost.1 += 1;
            }
        } else if name == WARLEADERS_CALL {
            boost.0 += 1;
            boost.1 += 1;
        } else if case_solved(state, id) {
            boost.0 += 1;
        }
    }
    if construct && crate::continuous_characteristics_v1::printed_abilities_active(state, object) {
        boost.0 += artifacts;
        boost.1 += artifacts;
    }
    // It That Heralds the End: "Other colorless creatures you control get
    // +1/+1."
    #[cfg(feature = "eternal-fixtures")]
    {
        let lord = crate::eternal_legacy_e5b_v1::controlled_boost(state, object);
        boost.0 += lord.0;
        boost.1 += lord.1;
        // Leonardo, Big Brother: "+1/+0 for each other creature you control."
        let leonardo = crate::eternal_pauper_e6b_v1::controlled_boost(state, object);
        boost.0 += leonardo.0;
        boost.1 += leonardo.1;
        // Dark Matter Manipulator, Wight of the Reliquary, Lion Sash.
        let e8a = crate::eternal_legacy_e8a_v1::statics::controlled_boost(state, object);
        boost.0 += e8a.0;
        boost.1 += e8a.1;
        // Knight of the Reliquary, Elvish Reclaimer.
        let e9a = crate::eternal_legacy_e9a_v1::statics::controlled_boost(state, object);
        boost.0 += e9a.0;
        boost.1 += e9a.1;
        // Nettlecyst, and an animated Iron Man Armor (Vintage Cube wave C4c).
        let c4c = crate::eternal_cube_c4c_v1::controlled_boost(state, object);
        boost.0 += c4c.0;
        boost.1 += c4c.1;
        // Carnage Interpreter's +2/+2 and Keen-Eyed Curator's +4/+4 (Vintage
        // Cube wave C5a).
        let c5a = crate::eternal_cube_c5a_v1::controlled_boost(state, object);
        boost.0 += c5a.0;
        boost.1 += c5a.1;
    }
    boost
}

// ---- Candy Trail, Warleader's Call, Lunar Convocation, Simulacrum ----------

const CANDY_TRAIL: &str = "Candy Trail";
const WARLEADERS_CALL: &str = "Warleader's Call";
const LUNAR_CONVOCATION: &str = "Lunar Convocation";
const SIMULACRUM_SYNTHESIZER: &str = "Simulacrum Synthesizer";
const KARN_CONSTRUCT_TOKEN: &str = "Karn Construct Token";

fn scry_two() -> EffectOp {
    EffectOp::Scry {
        player: PlayerRef::Controller,
        count: 2,
    }
}

/// "When this enters, scry 2."
const SCRY_TWO_ON_ENTRY_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, scry_two)];

/// Candy Trail: "{2}, {T}, Sacrifice this: You gain 3 life and draw a card."
pub fn candy_trail_sacrifice() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 3,
        },
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
    ])
}

fn warleaders_call_damage() -> EffectOp {
    EffectOp::DealDamage {
        target: crate::effect::TargetRef::Opponent,
        amount: 1,
    }
}

/// "Whenever a creature you control enters, this deals 1 damage to each
/// opponent." Its anthem is `controlled_boost`.
const WARLEADERS_CALL_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::OtherControlledCreatureEnters { subtype: None },
    warleaders_call_damage,
)];

fn lunar_convocation_drain() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::OpponentLosesLifeIfYouGainedLife { amount: 1 })
}

fn lunar_convocation_bat() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::CreateTokenIfYouGainedAndLostLife {
        token_def: crate::card_def::card_id_by_name("Bat Flying Token")
            .expect("Bat Flying Token in CARD_DEFS"),
    })
}

const LUNAR_CONVOCATION_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerEndStepIfLifeChanged {
            require_lost: false,
        }),
        lunar_convocation_drain,
    ),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerEndStepIfLifeChanged {
            require_lost: true,
        }),
        lunar_convocation_bat,
    ),
];

fn simulacrum_construct() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(KARN_CONSTRUCT_TOKEN)
            .expect("Karn Construct Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

const SIMULACRUM_SYNTHESIZER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, scry_two),
    trigger(
        TriggerCondition::StandardV1(
            StandardTriggerV1::AnotherControlledArtifactEntersManaValueAtLeast(3),
        ),
        simulacrum_construct,
    ),
];

// ---- Cases -------------------------------------------------------------------

const CASE_OF_THE_GATEWAY_EXPRESS: &str = "Case of the Gateway Express";

/// Whether `object`'s current battlefield incarnation is a solved Case.
pub(crate) fn case_solved(state: &GameState, object: ObjectId) -> bool {
    let zone_change_count = state.objects.get(object).zone_change_count;
    state
        .standard_v1
        .as_ref()
        .is_some_and(|standard| standard.solved_cases.contains(&(object, zone_change_count)))
}

/// A Case's "to solve" condition.
fn case_condition_met(state: &GameState, object: ObjectId) -> bool {
    match CARD_DEFS[state.objects.get(object).card_def as usize].name {
        // "Three or more creatures attacked this turn."
        CASE_OF_THE_GATEWAY_EXPRESS => attackers_this_turn(state) >= 3,
        // "You've gained 5 or more life this turn."
        CASE_OF_THE_UNEATEN_FEAST => {
            life_gained_this_turn(state, state.objects.get(object).controller) >= 5
        }
        _ => false,
    }
}

fn gateway_express_damage() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EachControlledCreatureDealsOneDamageToTarget)
}

fn solve_source_case() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::SolveSourceCase)
}

/// "When this Case enters, choose target creature you don't control. Each
/// creature you control deals 1 damage to that creature." To solve: three
/// or more creatures attacked this turn. Solved: creatures you control get
/// +1/+0 (`controlled_boost`).
const GATEWAY_EXPRESS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, gateway_express_damage),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerEndStepSolveCase),
        solve_source_case,
    ),
];

// ---- Classes -----------------------------------------------------------------

const INNKEEPERS_TALENT: &str = "Innkeeper's Talent";
const STORMCHASERS_TALENT: &str = "Stormchaser's Talent";

fn is_class(name: &str) -> bool {
    matches!(name, INNKEEPERS_TALENT | STORMCHASERS_TALENT)
}

/// A Class permanent's level; a Class enters at level 1 (716.3).
pub(crate) fn class_level(state: &GameState, object: ObjectId) -> u8 {
    let zone_change_count = state.objects.get(object).zone_change_count;
    state
        .standard_v1
        .as_ref()
        .and_then(|standard| {
            standard
                .class_levels
                .iter()
                .find(|(id, count, _)| *id == object && *count == zone_change_count)
        })
        .map_or(1, |(_, _, level)| *level)
}

fn set_class_level(state: &mut GameState, object: ObjectId, level: u8) {
    let zone_change_count = state.objects.get(object).zone_change_count;
    let live = |entry: &(ObjectId, u32, u8)| {
        state
            .objects
            .try_get(entry.0)
            .is_some_and(|live| live.zone == Zone::Battlefield && live.zone_change_count == entry.1)
    };
    let mut levels = state
        .standard_v1
        .as_ref()
        .map(|standard| standard.class_levels.clone())
        .unwrap_or_default();
    levels.retain(|entry| live(entry) && entry.0 != object);
    levels.push((object, zone_change_count, level));
    state
        .standard_v1
        .get_or_insert_with(Default::default)
        .class_levels = levels;
    let committed = CommittedEvent::ClassLevelGainedV1 {
        object,
        zone_change_count,
        level,
    };
    state.engine.event_log.push(committed.clone());
    state
        .engine
        .event_history
        .push(committed)
        .defer_crossing_v1();
}

pub fn gain_level_two() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::GainClassLevel { level: 2 })
}

pub fn gain_level_three() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::GainClassLevel { level: 3 })
}

/// Whether `player` controls a permanent showing a Class at `level` or
/// higher with functioning abilities, counted once per such Class.
fn controlled_classes_at(state: &GameState, player: PlayerId, name: &str, level: u8) -> u32 {
    u32::try_from(classes_at(state, player, name, level).count()).unwrap_or(u32::MAX)
}

/// The Classes that `controlled_classes_at` counts.
fn classes_at<'a>(
    state: &'a GameState,
    player: PlayerId,
    name: &'a str,
    level: u8,
) -> impl Iterator<Item = ObjectId> + 'a {
    state.players[player.index()]
        .battlefield
        .iter()
        .copied()
        .filter(move |&id| {
            CARD_DEFS[state.objects.get(id).card_def as usize].name == name
                && class_level(state, id) >= level
                && crate::continuous_characteristics_v1::printed_abilities_active(state, id)
        })
}

/// Innkeeper's Talent level 3: "If you would put one or more counters on a
/// permanent or player, put twice that many of each of those kinds of
/// counters on that permanent or player instead." Each such Class doubles
/// again (616.1).
pub(crate) fn scale_counters(state: &GameState, player: PlayerId, count: i32) -> i32 {
    if count <= 0 {
        return count;
    }
    let doublings = controlled_classes_at(state, player, INNKEEPERS_TALENT, 3);
    (0..doublings).fold(count, |count, _| count.saturating_mul(2))
}

pub(crate) fn counter_modifier_doublings_v48(state: &GameState, player: PlayerId) -> u32 {
    controlled_classes_at(state, player, INNKEEPERS_TALENT, 3)
}

/// Checked signed placement for the explicitly selected replacement component.
/// Old callers retain their historical scalar arithmetic.
pub(crate) fn scale_counters_checked_v48(
    state: &GameState,
    player: PlayerId,
    count: i32,
) -> Result<i32, String> {
    if count < 0 {
        return Err("negative counter modifier input".into());
    }
    (0..controlled_classes_at(state, player, INNKEEPERS_TALENT, 3)).try_fold(count, |amount, _| {
        amount
            .checked_mul(2)
            .ok_or_else(|| "counter modifier overflow".into())
    })
}

/// Native-width loyalty placement. The signed helper remains unchanged for
/// old callers; the V48 transfer adapter must not narrow an unsigned ledger.
pub(crate) fn scale_loyalty_counters_v48(
    state: &GameState,
    player: PlayerId,
    count: u32,
) -> Result<u32, String> {
    (0..controlled_classes_at(state, player, INNKEEPERS_TALENT, 3)).try_fold(count, |amount, _| {
        amount
            .checked_mul(2)
            .ok_or_else(|| "loyalty modifier overflow".into())
    })
}

/// Whether `object` has any counters on it.
fn has_counters(state: &GameState, object: ObjectId) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_counters_v1::CounterV1::ALL
        .into_iter()
        .any(|kind| crate::popular_counters_v1::counter_count(state, object, kind) > 0)
    {
        return true;
    }
    let live = state.objects.get(object);
    let counters = &live.counters;
    counters.plus1_plus1 > 0
        || counters.minus1_minus1 > 0
        || counters.minus0_minus1 > 0
        || counters.stun > 0
        || counters.lore > 0
        || counters.oil > 0
        || counters.net > 0
        || counters.charge > 0
        || counters.incubation > 0
        || counters.fellowship > 0
        || counters.stash > 0
        || live.v4.lifelink_keyword_counters > 0
        || live.v4.time_counters_v1 > 0
        || live
            .v4
            .creature_upgrade
            .as_ref()
            .is_some_and(|u| u.finality > 0)
        || crate::planeswalker_v1::loyalty(state, object).is_some_and(|loyalty| loyalty > 0)
        || (cfg!(feature = "eternal-fixtures")
            && crate::eternal_cube_c9b_v1::level_counters(state, object) > 0)
}

fn innkeeper_counter() -> EffectOp {
    EffectOp::AddCountersToTarget {
        target_index: 0,
        optional: false,
        plus1_plus1: 1,
        lifelink: 0,
        stun: 0,
    }
}

/// Level 1: "At the beginning of combat on your turn, put a +1/+1 counter
/// on target creature you control." Level 2's ward is `granted_wards`;
/// level 3's doubling is `scale_counters`.
const INNKEEPERS_TALENT_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::ControllerBeginningOfCombat),
    innkeeper_counter,
)];

fn otter_token() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Otter Prowess Token")
            .expect("Otter Prowess Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

fn stormchaser_regrowth() -> EffectOp {
    EffectOp::MoveObject {
        object: crate::effect::ObjectRef::Target(0),
        to_zone: Zone::Hand,
    }
}

/// Level 1: an Otter on entry. Level 2: "When this Class becomes level 2,
/// return target instant or sorcery card from your graveyard to your hand."
/// Level 3: "Whenever you cast an instant or sorcery spell, create" an
/// Otter.
const STORMCHASERS_TALENT_TRIGGERS: [TriggeredAbilityDef; 3] = [
    trigger(TriggerCondition::Etb, otter_token),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ClassBecomesLevel { level: 2 }),
        stormchaser_regrowth,
    ),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::YouCastInstantOrSorceryAtClassLevel {
            level: 3,
        }),
        otter_token,
    ),
];

fn prowess_boost() -> EffectOp {
    EffectOp::BindTemporaryBoostToTriggerSource {
        power: 1,
        toughness: 1,
    }
}

/// Prowess (702.108): "Whenever you cast a noncreature spell, this creature
/// gets +1/+1 until end of turn."
const PROWESS_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::CastNoncreatureSpell,
    prowess_boost,
)];

// ---- Case of the Uneaten Feast ----------------------------------------------

const CASE_OF_THE_UNEATEN_FEAST: &str = "Case of the Uneaten Feast";

/// Whether `holder` may cast `object` from its graveyard incarnation
/// `zone_change_count` this turn.
pub(crate) fn graveyard_cast_granted(
    state: &GameState,
    object: ObjectId,
    holder: PlayerId,
    zone_change_count: u32,
) -> bool {
    graveyard_cast_granted_without_retrace(state, object, holder, zone_change_count)
        || (cfg!(feature = "eternal-fixtures")
            && crate::eternal_vintage_e7b_v1::retrace_permission(state, object, holder))
}

/// The graveyard cast grants other than retrace (Wrenn and Six's emblem),
/// which adds a cost the others don't.
pub(crate) fn graveyard_cast_granted_without_retrace(
    state: &GameState,
    object: ObjectId,
    holder: PlayerId,
    zone_change_count: u32,
) -> bool {
    standard_graveyard_cast_granted(state, object, holder, zone_change_count)
        || (cfg!(feature = "eternal-fixtures")
            && (crate::eternal_e5a_v1::permissions::will_permission(state, object, holder)
                || crate::eternal_legacy_e7a_v1::emry_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )
                || crate::eternal_lurrus_v1::lurrus_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )
                || crate::eternal_pauper_e6b_v1::disturb_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )
                || crate::eternal_legacy_e8a_v1::statics::hogaak_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )
                || crate::eternal_cube_c8a_v1::jace_graveyard_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )
                || crate::eternal_cube_c9b_v1::serra_paragon_permission(
                    state,
                    object,
                    holder,
                    zone_change_count,
                )))
}

/// The graveyard cast grants other than Lurrus of the Dream-Den's.
pub(crate) fn standard_graveyard_cast_granted(
    state: &GameState,
    object: ObjectId,
    holder: PlayerId,
    zone_change_count: u32,
) -> bool {
    crate::zul_ashur_v1::permission(state, object, holder, zone_change_count)
        || state.standard_v1.as_ref().is_some_and(|standard| {
            standard.graveyard_casts.contains(&(
                object,
                zone_change_count,
                holder,
                state.turn_key_v1(),
            ))
        })
}

fn gain_one_life() -> EffectOp {
    EffectOp::GainLife {
        player: PlayerRef::Controller,
        amount: 1,
    }
}

/// "Solved -- Sacrifice this Case: Creature cards in your graveyard gain
/// 'You may cast this card from your graveyard' until end of turn." Usable
/// only while solved (`activation_allowed`).
pub fn uneaten_feast_grant() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::GraveyardCreaturesCastableThisTurn)
}

/// "Whenever a creature you control enters, you gain 1 life." To solve:
/// you've gained 5 or more life this turn.
const UNEATEN_FEAST_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(
        TriggerCondition::OtherControlledCreatureEnters { subtype: None },
        gain_one_life,
    ),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerEndStepSolveCase),
        solve_source_case,
    ),
];

// ---- Liliana of the Veil -------------------------------------------------------

/// After a resolving ability's discard lands, stages the next discard that
/// ability still owes, keeping it on the stack. Returns whether one was
/// staged.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn stage_queued_discard(
    state: &mut GameState,
    stack_item_id: crate::ids::StackItemId,
    source: ObjectId,
) -> bool {
    let Some(standard) = state.standard_v1.as_mut() else {
        return false;
    };
    let Some(index) = standard
        .queued_discards
        .iter()
        .position(|(item, _, _)| *item == stack_item_id)
    else {
        return false;
    };
    let (_, player, count) = standard.queued_discards.remove(index);
    state.engine.pending_discard = Some(crate::engine::PendingDiscard {
        player,
        count,
        resume: crate::engine::DiscardResume::FinishAbilityResolution { stack_item_id },
    });
    crate::engine::record_discard_owner_v1(state, stack_item_id, source);
    true
}

pub fn each_player_discards_one() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EachPlayerDiscards { count: 1 })
}

pub fn target_player_sacrifices_creature() -> EffectOp {
    EffectOp::SacrificeCreature {
        player: PlayerRef::Target(0),
        filter: crate::effect::CreatureSacrificeFilter::Any,
    }
}

// ---- Fable of the Mirror-Breaker // Reflection of Kiki-Jiki ---------------

const FABLE_GOBLIN_SHAMAN_TOKEN: &str = "Fable Goblin Shaman Token";

/// Chapter I: a 2/2 red Goblin Shaman with "Whenever this creature
/// attacks, create a Treasure token."
pub fn fable_chapter_one() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(FABLE_GOBLIN_SHAMAN_TOKEN)
            .expect("Fable Goblin Shaman Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

/// Chapter II: "You may discard up to two cards. If you do, draw that many
/// cards."
pub fn fable_chapter_two() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::MayDiscardUpToThenDraw {
        player: PlayerRef::Controller,
        count: 2,
    })
}

/// Chapter III: exile the Saga, then return it transformed.
pub fn fable_chapter_three() -> EffectOp {
    EffectOp::TransformSagaSource
}

fn goblin_shaman_treasure() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Treasure Token")
            .expect("Treasure Token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    }
}

const FABLE_GOBLIN_SHAMAN_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Attacks, goblin_shaman_treasure)];

pub fn reflection_of_kiki_jiki_copy() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::CopyTargetWithHasteSacrificeAtEndStep)
}

/// The exact cards in `player`'s hand, in hand order.
pub(crate) fn hand_candidates(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    state.players[player.index()]
        .hand
        .iter()
        .map(|&card| EffectObjectBinding {
            object: card,
            expected_zone: Zone::Hand,
            expected_zone_change_count: state.objects.get(card).zone_change_count,
        })
        .collect()
}

/// `player` discards the chosen cards still in their hand together. The
/// returned count feeds the subsequent draw instructions.
pub(crate) fn discard_chosen(
    state: &mut GameState,
    player: PlayerId,
    cards: &[EffectObjectBinding],
) -> u32 {
    let ids = hand_candidates(state, player)
        .into_iter()
        .filter(|binding| cards.contains(binding))
        .map(|binding| binding.object)
        .collect::<Vec<_>>();
    let count = ids.len() as u32;
    if count != 0 {
        #[cfg(feature = "eternal-fixtures")]
        crate::eternal_cube_c7a_v1::note_discards(state, &ids);
        let present = ids
            .into_iter()
            .map(|object| ProposedEvent::zone_change(object, Zone::Graveyard))
            .collect::<Vec<_>>();
        event::propose_and_commit_batch(state, present);
    }
    count
}

/// Whether `link` is or was a token that Reflection of Kiki-Jiki created. Sneak
/// Attack marks its creature in the same list, but that is a card.
pub(crate) fn is_reflection_token(state: &GameState, link: crate::state::ObjectLinkV4) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard
            .hasty_copies
            .contains(&(link.object, link.zone_change_count))
    }) && state
        .objects
        .try_get(link.object)
        .is_some_and(|live| live.v4.is_token)
}

/// Whether another copy covers the haste that Reflection of Kiki-Jiki's token
/// `object` was created with. The token may be a copy of a card that itself
/// enters as a copy (Phantasmal Image). That copy effect applies after
/// Reflection's and replaces its ability (CR 613.2a, 707.9e). `None` if an
/// older save has two or more copies on it without their order.
pub(crate) fn reflection_haste_is_covered(state: &GameState, object: ObjectId) -> Option<bool> {
    if crate::eternal_cube_c8b_v1::entered_as_copy(state, object) {
        return Some(true);
    }
    crate::copy_order_v1::copies(state, object).map(|copies| !copies.is_empty())
}

/// Whether Reflection of Kiki-Jiki created a token in this game.
pub(crate) fn has_had_reflection_token(state: &GameState) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard.hasty_copies.iter().any(|&(object, _)| {
            state
                .objects
                .try_get(object)
                .is_some_and(|live| live.v4.is_token)
        })
    })
}

/// Whether `object` has haste from Reflection of Kiki-Jiki or Sneak Attack.
/// Reflection's token is a copy "except it has haste". That is part of the
/// token's own copiable values (CR 707.9), so another copy effect on the token
/// covers it, and an effect that removes its abilities removes it. Sneak
/// Attack's creature is a card that gained haste, and it keeps it. An older
/// save without the order of its copies keeps it too.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn has_copied_haste(state: &GameState, object: ObjectId) -> bool {
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    state.objects.try_get(object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && standard
                .hasty_copies
                .contains(&(object, live.zone_change_count))
            && !(live.v4.is_token
                && (reflection_haste_is_covered(state, object) == Some(true)
                    || !crate::continuous_characteristics_v1::printed_abilities_active(
                        state, object,
                    )))
    })
}

/// Whether `contract` names a battlefield incarnation that Reflection of
/// Kiki-Jiki created, the only source of its delayed sacrifice trigger.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn is_hasty_copy_incarnation(
    state: &GameState,
    contract: crate::state::AbilitySourceContractV4,
) -> bool {
    contract.zone == Zone::Battlefield
        && state.standard_v1.as_ref().is_some_and(|standard| {
            standard
                .hasty_copies
                .contains(&(contract.source, contract.zone_change_count))
        })
}

/// The "sacrifice it at the beginning of the next end step" delayed
/// triggers that the beginning of an end step sets off (603.7). Each fires
/// once; one whose permanent already left the battlefield is dropped.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn end_step_delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<crate::trigger::PendingTrigger> {
    if !events
        .iter()
        .any(|event| matches!(event, CommittedEvent::BeginningEndStep { .. }))
    {
        return Vec::new();
    }
    let Some(standard) = state.standard_v1.as_mut() else {
        return Vec::new();
    };
    let due = std::mem::take(&mut standard.end_step_sacrifices);
    due.into_iter()
        .filter(|&(object, zone_change_count, _)| {
            let live = state.objects.get(object);
            live.zone == Zone::Battlefield && live.zone_change_count == zone_change_count
        })
        .map(|(object, generation, source_contract)| {
            let controller = source_contract.controller;
            crate::trigger::PendingTrigger {
                controller,
                source: source_contract.source,
                effect: EffectOp::StandardV1(StandardOpV1::SacrificeBoundAtEndStep {
                    object: EffectObjectBinding {
                        object,
                        expected_zone: Zone::Battlefield,
                        expected_zone_change_count: generation,
                    },
                }),
                is_madness_offer: false,
                kicked: false,
                target_spec: crate::card_def::TargetSpec::None,
                targets: Vec::new(),
                target_contracts: Vec::new(),
                placement_ordered: false,
                source_contract: Some(source_contract),
                granted_by: None,
                optional_additional_cost_paid: None,
                paid_cost_refs: Vec::new(),
            }
        })
        .collect()
}

// ---- The Irencrag // Everflame, Heroes' Legacy -----------------------------

const THE_IRENCRAG: &str = "The Irencrag";
const EVERFLAME: &str = "Everflame, Heroes' Legacy";

fn irencrag_may_become_everflame() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::MayBecomeEverflame)
}

const THE_IRENCRAG_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(
        StandardTriggerV1::ControlledLegendaryCreatureEntersUnlessEverflame,
    ),
    irencrag_may_become_everflame,
)];

/// Whether `object` is a battlefield incarnation that became Everflame.
pub(crate) fn is_everflame(state: &GameState, object: ObjectId) -> bool {
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    state.objects.try_get(object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && standard
                .everflames
                .contains(&(object, live.zone_change_count))
    })
}

/// The ability source as the exact battlefield incarnation that may become
/// Everflame, if it still is that incarnation and has not already.
pub(crate) fn everflame_candidate(state: &GameState, ctx: &ExecCtx) -> Option<EffectObjectBinding> {
    if !source_incarnation_live(ctx, state) || is_everflame(state, ctx.source) {
        return None;
    }
    Some(EffectObjectBinding {
        object: ctx.source,
        expected_zone: Zone::Battlefield,
        expected_zone_change_count: state.objects.get(ctx.source).zone_change_count,
    })
}

/// The Irencrag becomes Everflame, Heroes' Legacy for as long as this
/// incarnation stays on the battlefield: a legendary Equipment artifact
/// with equip {3} and "Equipped creature gets +3/+3" that loses its other
/// abilities. Its name changes too (layer 3).
pub(crate) fn become_everflame(state: &mut GameState, source: EffectObjectBinding) {
    let live = state.objects.get(source.object);
    if live.zone != Zone::Battlefield || live.zone_change_count != source.expected_zone_change_count
    {
        return;
    }
    let incarnation = (source.object, source.expected_zone_change_count);
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    if !standard.everflames.contains(&incarnation) {
        standard.everflames.push(incarnation);
    }
    state.objects.get_mut(source.object).name = EVERFLAME.to_string();
}

// ---- Repurposing Bay -------------------------------------------------------

pub fn repurposing_bay_search() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::SearchArtifactWithManaValueOneMoreThanSacrificed)
}

/// The search filter for Repurposing Bay's ability: an artifact card with
/// mana value one more than the artifact sacrificed to pay its cost, from
/// the payment's frozen last-known card (`None` without exactly one).
pub(crate) fn repurposing_bay_filter(ctx: &ExecCtx) -> Option<crate::effect::LibraryCardFilter> {
    let [sacrificed] = ctx.paid_cost_refs.as_slice() else {
        return None;
    };
    let mana_value = sacrificed.mana_value()?;
    Some(crate::effect::LibraryCardFilter::ArtifactWithManaValue(
        mana_value.checked_add(1)?,
    ))
}

// ---- Breach the Multiverse ------------------------------------------------

pub fn breach_the_multiverse() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::MillCards {
            player: PlayerRef::Controller,
            count: 10,
        },
        EffectOp::MillCards {
            player: PlayerRef::Opponent,
            count: 10,
        },
        EffectOp::StandardV1(StandardOpV1::PutCreatureOrPlaneswalkerFromEachGraveyard),
        EffectOp::StandardV1(StandardOpV1::ControlledCreaturesBecomePhyrexian),
    ])
}

/// Breach the Multiverse's choices in order: each player, starting with
/// `controller`, whose graveyard holds a creature or planeswalker card,
/// with those cards as exact incarnations in graveyard order.
pub(crate) fn breach_stages(
    state: &GameState,
    controller: PlayerId,
) -> Vec<(PlayerId, Vec<EffectObjectBinding>)> {
    [controller, controller.opponent()]
        .into_iter()
        .map(|player| {
            let cards = state.players[player.index()]
                .graveyard
                .iter()
                .copied()
                .filter(|&card| {
                    let def = &CARD_DEFS[state.objects.get(card).card_def as usize];
                    def.types.contains(&CardType::Creature)
                        || def.types.contains(&CardType::Planeswalker)
                })
                .map(|card| EffectObjectBinding {
                    object: card,
                    expected_zone: Zone::Graveyard,
                    expected_zone_change_count: state.objects.get(card).zone_change_count,
                })
                .collect::<Vec<_>>();
            (player, cards)
        })
        .filter(|(_, cards)| !cards.is_empty())
        .collect()
}

/// The chosen cards still in their graveyards enter the battlefield under
/// `controller`'s control simultaneously.
pub(crate) fn put_chosen_onto_battlefield(
    state: &mut GameState,
    controller: PlayerId,
    cards: &[EffectObjectBinding],
) {
    let present = cards
        .iter()
        .filter(|binding| {
            let live = state.objects.get(binding.object);
            live.zone == Zone::Graveyard
                && live.zone_change_count == binding.expected_zone_change_count
        })
        .map(|binding| {
            let mut proposed = ProposedEvent::zone_change(binding.object, Zone::Battlefield);
            if let ProposedEvent::ZoneChange(change) = &mut proposed {
                change.battlefield_controller = Some(controller);
            }
            proposed
        })
        .collect::<Vec<_>>();
    if !present.is_empty() {
        event::propose_and_commit_batch(state, present);
    }
}

fn become_phyrexian(state: &mut GameState, controller: PlayerId) {
    let creatures = state.players[controller.index()]
        .battlefield
        .iter()
        .copied()
        .filter(|&id| crate::engine::object_has_type(state, id, CardType::Creature))
        .map(|id| (id, state.objects.get(id).zone_change_count))
        .collect::<Vec<_>>();
    if creatures.is_empty() {
        return;
    }
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    for creature in creatures {
        if !standard.phyrexians.contains(&creature) {
            standard.phyrexians.push(creature);
        }
    }
}

/// Whether `object` is a battlefield creature that Breach the Multiverse
/// made a Phyrexian.
#[cfg(feature = "standard-magezero-fixtures")]
pub(crate) fn is_phyrexian(state: &GameState, object: ObjectId) -> bool {
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    live.zone == Zone::Battlefield
        && standard
            .phyrexians
            .contains(&(object, live.zone_change_count))
        && crate::engine::object_has_type(state, object, CardType::Creature)
}

pub fn liliana_piles() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::SeparatePilesThenSacrifice {
        player: PlayerRef::Target(0),
    })
}

/// Every permanent `player` controls, as exact incarnations, in battlefield
/// order.
pub(crate) fn pile_candidates(state: &GameState, player: PlayerId) -> Vec<EffectObjectBinding> {
    controlled_permanent_candidates(state, player, StandardPermanentFilterV1::Any)
}

/// `player` sacrifices every permanent of `pile` that is still the same
/// incarnation under their control, simultaneously.
pub(crate) fn sacrifice_pile(
    state: &mut GameState,
    player: PlayerId,
    pile: &[EffectObjectBinding],
) {
    let present = pile
        .iter()
        .filter(|binding| {
            let live = state.objects.get(binding.object);
            live.zone == Zone::Battlefield
                && live.zone_change_count == binding.expected_zone_change_count
                && live.controller == player
        })
        .map(|binding| binding.object)
        .collect::<Vec<_>>();
    if present.is_empty() {
        return;
    }
    for &object in &present {
        if event::log_sacrifice_owned(state, object, None).is_err() {
            return;
        }
    }
    event::propose_and_commit_batch(
        state,
        present
            .into_iter()
            .map(|object| ProposedEvent::zone_change(object, Zone::Graveyard))
            .collect(),
    );
}

// ---- Craft: Clay-Fired Bricks // Cosmium Kiln ------------------------------

const CLAY_FIRED_BRICKS: &str = "Clay-Fired Bricks";
const COSMIUM_GNOME_TOKEN: &str = "Cosmium Gnome Token";

/// "Craft with artifact {N}: Exile this artifact and another artifact you
/// control or an artifact card from your graveyard: Return this card
/// transformed under its owner's control. Craft only as a sorcery."
pub fn craft_return_transformed() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::ReturnExiledSourceTransformed)
}

/// "When Clay-Fired Bricks enters, search your library for a basic Plains
/// card, reveal it, put it into your hand, then shuffle. You gain 2 life."
fn clay_fired_bricks_entry() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::SearchLibraryToHand {
            player: PlayerRef::Controller,
            filter: crate::effect::LibraryCardFilter::BasicLandWithAnySubtype([Subtype::Plains; 3]),
        },
        EffectOp::GainLife {
            player: PlayerRef::Controller,
            amount: 2,
        },
    ])
}

/// "When Cosmium Kiln enters, create two 1/1 colorless Gnome artifact
/// creature tokens."
fn cosmium_kiln_entry() -> EffectOp {
    let gnome = || EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name(COSMIUM_GNOME_TOKEN)
            .expect("Gnome token in CARD_DEFS"),
        controller: PlayerRef::Controller,
    };
    EffectOp::Sequence(vec![gnome(), gnome()])
}

const CLAY_FIRED_BRICKS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, clay_fired_bricks_entry),
    TriggeredAbilityDef {
        face_index: 1,
        ..trigger(TriggerCondition::Etb, cosmium_kiln_entry)
    },
];

// ---- Craft: Braided Net // Braided Quipu ----------------------------------

/// "{T}, Remove a net counter from Braided Net: Tap another target nonland
/// permanent. Its activated abilities can't be activated for as long as it
/// remains tapped."
pub fn braided_net_tap() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::TapTargetAndLockActivations)
}

/// "{3}{U}, {T}: Draw a card for each artifact you control, then put
/// Braided Quipu into its owner's library third from the top."
pub fn braided_quipu_draw() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::DrawPerArtifactThenSourceThirdFromTop)
}

/// Net counters on `object`: a Braided Net battlefield incarnation enters
/// with three (its front face's replacement) and keeps the rest.
pub(crate) fn net_counters(state: &GameState, object: ObjectId) -> i32 {
    state
        .objects
        .try_get(object)
        .filter(|live| live.zone == Zone::Battlefield)
        .map_or(0, |live| live.counters.net)
}
pub(crate) fn remove_net_counter(state: &mut GameState, object: ObjectId) {
    if net_counters(state, object) > 0 {
        state.objects.get_mut(object).counters.net -= 1;
    }
}

/// Whether Braided Net stops `object`'s activated abilities: it is the
/// incarnation Net tapped and it is still tapped.
pub(crate) fn activations_locked(state: &GameState, object: ObjectId) -> bool {
    // Clarion Conqueror and Karn, the Great Creator: "can't be activated".
    #[cfg(feature = "eternal-fixtures")]
    if crate::eternal_vintage_v1::activations_prohibited(state, object) {
        return true;
    }
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    state.objects.try_get(object).is_some_and(|live| {
        live.tapped
            && standard
                .net_locks
                .contains(&(object, live.zone_change_count))
    })
}

/// Ends Braided Net's lock on every permanent that untapped or left; run
/// after anything untaps a permanent.
pub(crate) fn release_untapped_locks(state: &mut GameState) {
    let Some(standard) = state.standard_v1.as_ref() else {
        return;
    };
    if standard.net_locks.is_empty() {
        return;
    }
    let held = standard
        .net_locks
        .iter()
        .copied()
        .filter(|&(object, zone_change_count)| {
            state.objects.try_get(object).is_some_and(|live| {
                live.tapped
                    && live.zone == Zone::Battlefield
                    && live.zone_change_count == zone_change_count
            })
        })
        .collect();
    if let Some(standard) = state.standard_v1.as_mut() {
        standard.net_locks = held;
    }
}

// ---- Chandra, Hope's Beacon ----------------------------------------------

const CHANDRA: &str = "Chandra, Hope's Beacon";

const JODAH_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::YouCastLegendarySpellFromHand),
    crate::standard_legends_v1::jodah::template,
)];

fn chandra_copy() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::BindCopyCastSpell)
}

/// "Whenever you cast an instant or sorcery spell, copy it. You may choose
/// new targets for the copy. This ability triggers only once each turn."
const CHANDRA_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::YouCastInstantOrSorceryOncePerTurn),
    chandra_copy,
)];

/// +2: "Add two mana in any combination of colors."
pub fn chandra_two_mana() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::ChooseTwoManaInAnyCombination)
}

/// +1: "Exile the top five cards of your library. Until the end of your
/// next turn, you may cast an instant or sorcery spell from among those
/// exiled cards."
pub fn chandra_impulse() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::ExileTopFiveMayCastOneInstantOrSorcery)
}

/// The resolving activation carries the selected X in its frozen stack context.
pub fn chandra_minus_x() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::DamageEachTargetChosenX)
}

/// The fifteen two-mana color combinations, in WUBRG order.
pub(crate) fn two_mana_combinations(player: PlayerRef) -> Vec<EffectOp> {
    let colors = [
        ManaColor::W,
        ManaColor::U,
        ManaColor::B,
        ManaColor::R,
        ManaColor::G,
    ];
    let mut options = Vec::with_capacity(15);
    for (index, &first) in colors.iter().enumerate() {
        for &second in &colors[index..] {
            options.push(EffectOp::AddMana {
                player,
                colors: vec![first, second],
            });
        }
    }
    options
}

fn exile_top_five_may_cast_one(state: &mut GameState, player: PlayerId) -> ChargeV1 {
    let mut group = Vec::new();
    for _ in 0..5 {
        let Some(&top) = state.players[player.index()].library.first() else {
            break;
        };
        event::try_propose_and_commit(state, ProposedEvent::zone_change(top, Zone::Exile))?;
        let live = state.objects.get(top);
        let def = &CARD_DEFS[live.card_def as usize];
        if live.zone != Zone::Exile
            || !def.is_castable()
            || !(def.has_type(CardType::Instant) || def.has_type(CardType::Sorcery))
        {
            continue;
        }
        let zone_change_count = live.zone_change_count;
        state
            .engine
            .exile_play_permissions
            .push(crate::engine::PlayPermission {
                object: top,
                without_mana_cost: Default::default(),
                any_mana_type: Default::default(),
                holder: player,
                zone_change_generation: zone_change_count,
                play_or_cast: crate::engine::PlayOrCast::Cast,
                expiry: crate::engine::PlayPermissionExpiry::UntilHoldersNextTurn {
                    holder_turn_started: false,
                },
            });
        group.push((top, zone_change_count));
    }
    if group.len() > 1 {
        state
            .standard_v1
            .get_or_insert_with(Default::default)
            .exile_cast_groups
            .push((group, false));
    }
    Ok(())
}

/// Whether `object` was exiled with others of which one was already cast.
pub(crate) fn exile_cast_group_spent(state: &GameState, object: ObjectId) -> bool {
    let Some(standard) = state.standard_v1.as_ref() else {
        return false;
    };
    let zone_change_count = state.objects.get(object).zone_change_count;
    standard
        .exile_cast_groups
        .iter()
        .any(|(members, spent)| *spent && members.contains(&(object, zone_change_count)))
}

/// Marks the group a card cast from exile belonged to as spent.
pub(crate) fn note_spell_cast(state: &mut GameState, spell: ObjectId) {
    let key = crate::state::ObjectLinkV4 {
        object: spell,
        zone_change_count: state.objects.get(spell).zone_change_count,
    };
    if let Some(standard) = state.standard_v1.as_mut() {
        let sources = std::mem::take(&mut standard.last_mana_sources);
        if !sources.is_empty() {
            standard.paid_spells.push((key, sources));
        }
    }
    let Some(standard) = state.standard_v1.as_mut() else {
        return;
    };
    let Some(live) = state.objects.try_get(spell) else {
        return;
    };
    let Some(exiled) = live.zone_change_count.checked_sub(1) else {
        return;
    };
    for (members, spent) in &mut standard.exile_cast_groups {
        if members.contains(&(spell, exiled)) {
            *spent = true;
        }
    }
}

// ---- Assimilation Aegis ------------------------------------------------------

const ASSIMILATION_AEGIS: &str = "Assimilation Aegis";
fn aegis_copy_template() -> EffectOp {
    EffectOp::CreatureChoiceV1(
        crate::standard_creature_choices_v1::CreatureChoiceV1::AegisCopy {
            host: crate::state::ObjectLinkV4 {
                object: ObjectId(0),
                zone_change_count: 0,
            },
            attachment_timestamp: 0,
        },
    )
}
const AEGIS_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, exile_target_until_source_leaves),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::AegisAttached),
        aegis_copy_template,
    ),
];

pub(crate) fn active_aegis_copy(state: &GameState, object: ObjectId) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard
            .aegis_copies
            .iter()
            .any(|copy| copy.host == (object, state.objects.get(object).zone_change_count))
    })
}

/// Whether a copy effect applies to `object` now, whether it entered as a copy or
/// became one.
pub(crate) fn is_a_copy(state: &GameState, object: ObjectId) -> bool {
    active_aegis_copy(state, object)
        || crate::eternal_vintage_v1::active_copy(state, object)
        || crate::eternal_legacy_e7a_v1::active_copy(state, object)
        || crate::eternal_cube_c8b_v1::active_copy(state, object)
        || crate::eternal_cube_c8c_v1::active_copy(state, object)
}

/// Whether the copies recorded for `object` leave open which card it is, although
/// none runs now:
/// - It was a copy in this stay. With the saved order of its copies (`copy_order_v1`)
///   its card is known, but this still says "open". So a Vehicle that was a copy once
///   keeps `main`'s behavior until it leaves, in new games too. The reason is a game
///   from an older save without that order (#1211). There, when Shifting Woodland's
///   copy ends, a lasting copy made by Thespian's Stage's ability ends with it,
///   although it shouldn't, and afterwards nothing tells the two games apart.
/// - It shows another card than its own. Only a game from an older save gets there.
///   When two copies overlap in it and the earlier one ends first, the later one puts
///   back what the earlier one had made of the permanent. The game doesn't correct
///   that, also not when the permanent leaves and comes back. The first definition
///   recorded for `object`, in this stay or an earlier one, is its own card: each copy
///   records what it replaces before what it brings.
///
/// This may only keep a new rule from applying. It never says what `object` has.
pub(crate) fn copies_leave_its_card_open(state: &GameState, object: ObjectId) -> bool {
    let (Some(live), Some(standard)) = (state.objects.try_get(object), &state.standard_v1) else {
        return false;
    };
    let mut recorded = standard
        .copied_card_defs
        .iter()
        .filter(|&&(id, _, _)| id == object);
    let own = recorded.clone().next().map(|&(_, _, own)| own);
    own.is_some_and(|own| own != live.card_def)
        || recorded.any(|&(_, stay, _)| stay == live.zone_change_count)
}

/// Recover the physical definition in older, noncast saves without an exile-departure receipt.
/// Metamorph's as-entry copy is always the bottom layer. Later Aegis and Curie
/// records can retain intermediate forms, so ambiguous or contradictory evidence refuses.
pub(crate) fn archived_copy_printing(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
    live_definition: u16,
) -> Option<u16> {
    let mut entered = state
        .eternal_v1
        .iter()
        .flat_map(|e| {
            e.vintage
                .copies
                .iter()
                .map(|copy| (copy.host, copy.card_def, true))
                .chain(
                    e.c8b
                        .permanent_copies
                        .iter()
                        .map(|copy| (copy.host, copy.card_def, false)),
                )
        })
        .filter(|(copy_host, _, _)| *copy_host == host);
    if let Some((_, card_def, is_metamorph)) = entered.next() {
        return (entered.next().is_none()
            && CARD_DEFS.get(usize::from(card_def)).is_some_and(|d| {
                if is_metamorph {
                    d.name == "Phyrexian Metamorph"
                } else {
                    matches!(
                        d.name,
                        crate::eternal_cube_c8b_v1::PHANTASMAL_IMAGE
                            | crate::eternal_cube_c8b_v1::SUPERIOR_SPIDER_MAN
                    ) || crate::copy_entry_v1::has_creature_copy_rule(d.name)
                }
            }))
        .then_some(card_def);
    }
    let key = (host.object, host.zone_change_count);
    let physical = match crate::copy_order_v1::lowest_printing(state, host) {
        Some(printing) => printing,
        None => unordered_copy_printing(state, host)?.unwrap_or(live_definition),
    };
    let first = state.standard_v1.as_ref().and_then(|s| {
        s.copied_card_defs
            .iter()
            .find(|&&(id, generation, _)| (id, generation) == key)
    });
    first
        .is_none_or(|&(_, _, definition)| definition == physical)
        .then_some(physical)
}

/// The definition of `object` as its own card, beneath every copy effect on
/// it. If an older save's records can't tell, the one it shows.
pub(crate) fn printing_beneath_copies(state: &GameState, object: ObjectId) -> u16 {
    let live = state.objects.get(object);
    let host = crate::state::ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    archived_copy_printing(state, host, live.card_def).unwrap_or(live.card_def)
}

/// What the one copy on `host` without a saved order was made over, `Some(None)`
/// if there is no copy. `None` if several copies disagree.
fn unordered_copy_printing(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
) -> Option<Option<u16>> {
    let key = (host.object, host.zone_change_count);
    let aegis = state
        .standard_v1
        .as_ref()
        .and_then(|s| s.aegis_copies.iter().find(|copy| copy.host == key))
        .map(|copy| copy.card_def);
    let mut permanent = state
        .eternal_v1
        .iter()
        .flat_map(|e| {
            e.e7a
                .copies
                .iter()
                .map(|copy| (copy.host, copy.card_def))
                .chain(
                    e.c8b
                        .saheeli_copies
                        .iter()
                        .map(|copy| (copy.host, copy.card_def)),
                )
                .chain(
                    e.c8c
                        .absorbing_copies
                        .iter()
                        .map(|copy| (copy.host, copy.orig_card_def)),
                )
        })
        .filter(|(copy_host, _)| *copy_host == host);
    let saved = permanent.next().map(|(_, card_def)| card_def);
    if permanent.next().is_some() || matches!((aegis, saved), (Some(a), Some(b)) if a != b) {
        return None;
    }
    Some(aegis.or(saved))
}

/// Definition of a copied permanent immediately before this departure.
/// The marker precedes the ordinary zone-change event and survives copies ending.
pub(crate) fn copied_departure_at(
    events: &[CommittedEvent],
    index: usize,
    object: ObjectId,
) -> Option<crate::state::AbilitySourceContractV4> {
    if !matches!(events.get(index),Some(CommittedEvent::ZoneChange { object: moved, from: Zone::Battlefield, .. }) if *moved == object)
    {
        return None;
    }
    events[..index]
        .iter()
        .rev()
        .take_while(|event| !matches!(event, CommittedEvent::ZoneChange { .. }))
        .find_map(|event| match event {
            CommittedEvent::LeftBattlefieldCopyV1 { source, .. } if source.source == object => {
                Some(*source)
            }
            _ => None,
        })
}

/// Include an effective definition hidden beneath a current Aegis copy when
/// selecting a characteristic-only final-zone preflight. No hidden zones are read.
pub(crate) fn has_battlefield_copy_origin_v1(state: &GameState, selected: fn(u16) -> bool) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard.aegis_copies.iter().any(|copy| {
            selected(copy.card_def)
                && state.objects.try_get(copy.host.0).is_some_and(|live| {
                    live.zone == Zone::Battlefield && live.zone_change_count == copy.host.1
                })
        })
    })
}

/// End expired copy effects before state-based actions. Starting one is a
/// separate mandatory attachment trigger, resolved by the controller.
pub(crate) fn refresh_aegis_copies(state: &mut GameState) {
    while let Some(index) = state.standard_v1.as_ref().and_then(|standard| {
        standard.aegis_copies.iter().position(|copy| {
            state.objects.try_get(copy.aegis.0).is_none_or(|live| {
                live.zone != Zone::Battlefield
                    || live.zone_change_count != copy.aegis.1
                    || live.v4.attached_to
                        != Some(crate::state::ObjectLinkV4 {
                            object: copy.host.0,
                            zone_change_count: copy.host.1,
                        })
                    || live.v4.layer_timestamp.unwrap_or(0) != copy.attachment_timestamp
            })
        })
    }) {
        end_aegis_copy(state, index);
    }
}

pub(crate) fn aegis_attached(
    state: &mut GameState,
    aegis: ObjectId,
    host: crate::state::ObjectLinkV4,
) {
    use crate::standard_creature_choices_v1::CreatureChoiceV1;
    let live = state.objects.get(aegis);
    if CARD_DEFS[live.card_def as usize].name != ASSIMILATION_AEGIS
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, aegis)
        || !crate::engine::object_has_type(state, host.object, CardType::Creature)
    {
        return;
    }
    let source = crate::state::AbilitySourceContractV4::capture(state, aegis);
    let effect = EffectOp::CreatureChoiceV1(CreatureChoiceV1::AegisCopy {
        host,
        attachment_timestamp: live.v4.layer_timestamp.unwrap_or(0),
    });
    state
        .legend_pending_v1
        .get_or_insert_with(Vec::new)
        .push(crate::trigger::PendingTrigger {
            controller: source.controller,
            source: aegis,
            effect,
            target_spec: crate::card_def::TargetSpec::None,
            is_madness_offer: false,
            kicked: false,
            targets: Vec::new(),
            target_contracts: Vec::new(),
            placement_ordered: false,
            source_contract: Some(source),
            granted_by: None,
            optional_additional_cost_paid: None,
            paid_cost_refs: Vec::new(),
        });
}

pub(crate) fn aegis_copy_candidates(
    state: &GameState,
    ctx: &ExecCtx,
    host: crate::state::ObjectLinkV4,
    timestamp: u64,
) -> Vec<EffectObjectBinding> {
    let Some(source) = ctx.ability_source_contract else {
        return Vec::new();
    };
    let source_link = crate::state::ObjectLinkV4 {
        object: source.source,
        zone_change_count: source.zone_change_count,
    };
    if source.attached_to != Some(host)
        || state.objects.try_get(source.source).is_none_or(|live| {
            live.zone != Zone::Battlefield
                || live.zone_change_count != source.zone_change_count
                || live.v4.attached_to != Some(host)
                || live.v4.layer_timestamp.unwrap_or(0) != timestamp
        })
        || state.objects.try_get(host.object).is_none_or(|live| {
            live.zone != Zone::Battlefield || live.zone_change_count != host.zone_change_count
        })
    {
        return Vec::new();
    }
    state
        .exile
        .iter()
        .filter_map(|&object| {
            let card = state.objects.get(object);
            (card.zone == Zone::Exile
                && card.v4.exiled_by == Some(source_link)
                && !card.v4.is_token
                && (CARD_DEFS[card.card_def as usize].has_type(CardType::Creature)
                    || (cfg!(feature = "eternal-fixtures")
                        && crate::eternal_cube_c9c_v1::is_grist_card(
                            CARD_DEFS[card.card_def as usize].name,
                        ))))
            .then_some(EffectObjectBinding {
                object,
                expected_zone: Zone::Exile,
                expected_zone_change_count: card.zone_change_count,
            })
        })
        .collect()
}

/// The cards the choice offers: those Assimilation Aegis's own ability
/// exiled. A permanent that is or was also an Agatha's Soul Cauldron marks the
/// cards that ability exiled as well, but they belong to that ability
/// (CR 607.2a). Only the Aegis's exile leaves a linked record.
pub(crate) fn aegis_choice_candidates(
    state: &GameState,
    ctx: &ExecCtx,
    host: crate::state::ObjectLinkV4,
    timestamp: u64,
) -> Vec<EffectObjectBinding> {
    let mut candidates = aegis_copy_candidates(state, ctx, host, timestamp);
    candidates.retain(|chosen| {
        ctx.ability_source_contract.is_some_and(|source| {
            state.engine.linked_exile_records.iter().any(|record| {
                record.source.source == source.source
                    && record.source.zone_change_count == source.zone_change_count
                    && record.source.card_def == source.card_def
                    && record.exiled == chosen.object
                    && record.exiled_zone_change_count == chosen.expected_zone_change_count
            })
        })
    });
    candidates
}

pub(crate) fn apply_aegis_copy(
    state: &mut GameState,
    ctx: &ExecCtx,
    host: crate::state::ObjectLinkV4,
    timestamp: u64,
    chosen: EffectObjectBinding,
) {
    if !aegis_copy_candidates(state, ctx, host, timestamp).contains(&chosen) {
        return;
    }
    let source = ctx.ability_source_contract.expect("validated Aegis source");
    let copied = state.objects.get(chosen.object).card_def;
    let kind = crate::copy_order_v1::CopyKindV1::Aegis {
        aegis: crate::state::ObjectLinkV4 {
            object: source.source,
            zone_change_count: source.zone_change_count,
        },
        attachment_timestamp: timestamp,
    };
    crate::copy_order_v1::start(state, host, kind);
    let live = state.objects.get_mut(host.object);
    let record = AegisCopyV1 {
        aegis: (source.source, source.zone_change_count),
        host: (host.object, host.zone_change_count),
        attachment_timestamp: timestamp,
        card_def: live.card_def,
        name: std::mem::take(&mut live.name),
        face_index: live.v4.face_index,
        color_mask: live.v4.effective_color_mask,
        subtype_ids: std::mem::take(&mut live.v4.effective_subtype_ids),
        ward_generic: live.v4.ward_generic,
        copied_nightmare_v1: live.v4.copied_nightmare_v1,
    };
    let record_nightmare = record.copied_nightmare_v1;
    let had = [record.card_def, copied].map(|def| (host.object, host.zone_change_count, def));
    let base = crate::state::ObjectStateV4::from_card_def(copied);
    live.card_def = copied;
    live.name = CARD_DEFS[copied as usize].object_name.into();
    live.v4.face_index = 0;
    live.v4.effective_color_mask = base.effective_color_mask;
    live.v4.effective_subtype_ids = base.effective_subtype_ids;
    crate::eternal_cube_c8b_v1::show_copied_ward(live);
    live.v4.copied_nightmare_v1 = false;
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    standard.aegis_copies.push(record);
    for entry in had {
        if !standard.copied_card_defs.contains(&entry) {
            standard.copied_card_defs.push(entry);
        }
    }
    crate::effect::harvester_v1::record_layer(state, host.object, record_nightmare);
}

/// Records definitions a battlefield incarnation has had through a copy
/// effect other than Assimilation Aegis (Phyrexian Metamorph), so its
/// abilities already on the stack stay valid.
pub(crate) fn note_copied_definitions(
    state: &mut GameState,
    object: ObjectId,
    zone_change_count: u32,
    definitions: &[u16],
) {
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    for &definition in definitions {
        let entry = (object, zone_change_count, definition);
        if !standard.copied_card_defs.contains(&entry) {
            standard.copied_card_defs.push(entry);
        }
    }
}

/// Whether `object`'s battlefield incarnation `zone_change_count` was ever
/// `card_def` through a copy effect.
pub(crate) fn had_card_def(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
    card_def: u16,
) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard
            .copied_card_defs
            .contains(&(object, zone_change_count, card_def))
    })
}

/// Whether `object`'s battlefield incarnation `zone_change_count` was ever any
/// `card_def` matching `predicate` through a copy effect.
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn had_card_def_matching(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
    mut predicate: impl FnMut(u16) -> bool,
) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard
            .copied_card_defs
            .iter()
            .any(|&(obj, zcc, def)| obj == object && zcc == zone_change_count && predicate(def))
    })
}

/// First `card_def` recorded in `copied_card_defs` for `(object, zone_change_count)`
/// where `f(card_def)` returns `Some(value)`.
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn find_had_card_def<T>(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
    mut f: impl FnMut(u16) -> Option<T>,
) -> Option<T> {
    state.standard_v1.as_ref().and_then(|standard| {
        standard
            .copied_card_defs
            .iter()
            .filter(|&&(obj, zcc, _)| obj == object && zcc == zone_change_count)
            .find_map(|&(_, _, def)| f(def))
    })
}

/// The Assimilation Aegis copies on `host`, oldest first.
pub(crate) fn aegis_copy_kinds(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
) -> Vec<crate::copy_order_v1::CopyKindV1> {
    state
        .standard_v1
        .iter()
        .flat_map(|standard| &standard.aegis_copies)
        .filter(|copy| copy.host == (host.object, host.zone_change_count))
        .map(|copy| crate::copy_order_v1::CopyKindV1::Aegis {
            aegis: crate::state::ObjectLinkV4 {
                object: copy.aegis.0,
                zone_change_count: copy.aegis.1,
            },
            attachment_timestamp: copy.attachment_timestamp,
        })
        .collect()
}

/// The definition the oldest Assimilation Aegis copy on `host` saved.
pub(crate) fn first_aegis_printing(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
) -> Option<u16> {
    let index = aegis_copy_index(state, host, 0)?;
    Some(state.standard_v1.as_ref()?.aegis_copies[index].card_def)
}

/// Where Assimilation Aegis copy number `rank` on `host` is in the list.
fn aegis_copy_index(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
    rank: usize,
) -> Option<usize> {
    state
        .standard_v1
        .as_ref()?
        .aegis_copies
        .iter()
        .enumerate()
        .filter(|(_, copy)| copy.host == (host.object, host.zone_change_count))
        .nth(rank)
        .map(|(index, _)| index)
}

/// Removes that copy's record. Returns how the creature looked before it, and
/// whether the creature was a Nightmare in addition.
pub(crate) fn take_aegis_copy(
    state: &mut GameState,
    host: crate::state::ObjectLinkV4,
    rank: usize,
) -> Option<(crate::copy_order_v1::SavedLookV1, bool)> {
    let index = aegis_copy_index(state, host, rank)?;
    let record = state.standard_v1.as_mut()?.aegis_copies.remove(index);
    let look = crate::copy_order_v1::SavedLookV1 {
        card_def: record.card_def,
        name: record.name,
        face_index: record.face_index,
        color_mask: record.color_mask,
        subtype_ids: record.subtype_ids,
        ward_generic: Some(record.ward_generic),
    };
    Some((look, record.copied_nightmare_v1))
}

/// That copy now saves `look`, with `ward` unless its own stays.
pub(crate) fn give_aegis_copy(
    state: &mut GameState,
    host: crate::state::ObjectLinkV4,
    rank: usize,
    look: crate::copy_order_v1::SavedLookV1,
    ward: Option<u16>,
) {
    let Some(index) = aegis_copy_index(state, host, rank) else {
        return;
    };
    let Some(standard) = state.standard_v1.as_mut() else {
        return;
    };
    let record = &mut standard.aegis_copies[index];
    record.card_def = look.card_def;
    record.name = look.name;
    record.face_index = look.face_index;
    record.color_mask = look.color_mask;
    record.subtype_ids = look.subtype_ids;
    if let Some(ward) = ward {
        record.ward_generic = ward;
    }
}

/// An Assimilation Aegis copy on battlefield permanent `host` ended. The Aegis
/// copy that now has number `rank` saves whether the creature was a Nightmare.
/// Without one, the creature is that again.
pub(crate) fn pass_on_aegis_nightmare(
    state: &mut GameState,
    host: crate::state::ObjectLinkV4,
    rank: usize,
    nightmare: bool,
    record_layer: bool,
) {
    if let Some(index) = aegis_copy_index(state, host, rank) {
        if let Some(standard) = state.standard_v1.as_mut() {
            standard.aegis_copies[index].copied_nightmare_v1 = nightmare;
        }
        return;
    }
    let live = state.objects.get_mut(host.object);
    let prior = std::mem::replace(&mut live.v4.copied_nightmare_v1, nightmare);
    if record_layer {
        crate::effect::harvester_v1::record_layer(state, host.object, prior);
    }
}

/// Ends the copy at `index`: a later copy of the same creature inherits the
/// values it saved; otherwise the creature gets them back.
fn end_aegis_copy(state: &mut GameState, index: usize) {
    end_aegis_copy_inner(state, index, true);
}
fn end_aegis_copy_inner(state: &mut GameState, index: usize, record_layer: bool) {
    let Some(standard) = state.standard_v1.as_ref() else {
        return;
    };
    let host = standard.aegis_copies[index].host;
    let rank = standard.aegis_copies[..index]
        .iter()
        .filter(|copy| copy.host == host)
        .count();
    let host = crate::state::ObjectLinkV4 {
        object: host.0,
        zone_change_count: host.1,
    };
    if crate::copy_order_v1::end_aegis(state, host, rank, !record_layer) {
        return;
    }
    let Some(standard) = state.standard_v1.as_mut() else {
        return;
    };
    let record = standard.aegis_copies.remove(index);
    if let Some(later) = standard.aegis_copies[index..]
        .iter_mut()
        .find(|copy| copy.host == record.host)
    {
        later.card_def = record.card_def;
        later.name = record.name;
        later.face_index = record.face_index;
        later.color_mask = record.color_mask;
        later.subtype_ids = record.subtype_ids;
        later.ward_generic = record.ward_generic;
        later.copied_nightmare_v1 = record.copied_nightmare_v1;
        return;
    }
    if state
        .objects
        .try_get(record.host.0)
        .is_none_or(|live| live.zone_change_count != record.host.1)
    {
        return;
    }
    let live = state.objects.get_mut(record.host.0);
    live.card_def = record.card_def;
    live.name = record.name;
    live.v4.face_index = record.face_index;
    live.v4.effective_color_mask = record.color_mask;
    live.v4.effective_subtype_ids = record.subtype_ids;
    let prior_nightmare = live.v4.copied_nightmare_v1;
    if live.v4.face_down_v1.is_some() {
        live.v4.ward_generic = record.ward_generic;
    } else {
        // The record may be from before the creature was turned face up.
        crate::eternal_cube_c8b_v1::show_copied_ward(live);
    }
    live.v4.copied_nightmare_v1 = record.copied_nightmare_v1;
    if record_layer {
        crate::effect::harvester_v1::record_layer(state, record.host.0, prior_nightmare);
    }
}

/// A copied creature leaving the battlefield stops being a copy first, so
/// it arrives in its new zone as its own card.
#[cfg(feature = "limited-fdn-fixtures")]
pub(crate) fn end_aegis_copies_before_departure(state: &mut GameState, object: ObjectId) {
    let zone_change_count = state.objects.get(object).zone_change_count;
    while let Some(index) = state.standard_v1.as_ref().and_then(|standard| {
        standard
            .aegis_copies
            .iter()
            .rposition(|copy| copy.host == (object, zone_change_count))
    }) {
        end_aegis_copy_inner(state, index, false);
    }
}

// ---- Agatha's Soul Cauldron --------------------------------------------------

const AGATHAS_SOUL_CAULDRON: &str = "Agatha's Soul Cauldron";

/// "{T}: Exile target card from a graveyard."
pub fn cauldron_exile() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::ExileTargetCardWithSource)
}

fn cauldron_counter() -> EffectOp {
    EffectOp::PutPlusOnePlusOneCounter {
        object: crate::effect::ObjectRef::Target(0),
    }
}

/// "When a creature card is exiled this way, put a +1/+1 counter on target
/// creature you control."
const CAULDRON_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::StandardV1(StandardTriggerV1::CreatureCardExiledWithThis),
    cauldron_counter,
)];

fn exile_card_with_source(ctx: &ExecCtx, state: &mut GameState) -> ChargeV1 {
    let Some(Target::Object(card)) = ctx.targets.first().copied() else {
        return Ok(());
    };
    if !ctx.target_incarnation_matches(0, state) || state.objects.get(card).zone != Zone::Graveyard
    {
        return Ok(());
    }
    event::try_propose_and_commit(state, ProposedEvent::zone_change(card, Zone::Exile))?;
    let Some(source) = ctx.ability_source_contract else {
        return Ok(());
    };
    // Eternal catalog: a Cauldron that left before its ability resolved
    // (sacrificed, or swapped by Goblin Welder) links nothing; a mark on its
    // past incarnation would be unreadable.
    if cfg!(feature = "eternal-fixtures")
        && state.objects.try_get(source.source).is_none_or(|live| {
            live.zone != Zone::Battlefield || live.zone_change_count != source.zone_change_count
        })
    {
        return Ok(());
    }
    if state.objects.get(card).zone == Zone::Exile {
        state.objects.get_mut(card).v4.exiled_by = Some(crate::state::ObjectLinkV4 {
            object: source.source,
            zone_change_count: source.zone_change_count,
        });
    }
    Ok(())
}

/// The creature cards exiled with the Agatha's Soul Cauldron `player`
/// controls, in object order. A card with a linked record was exiled by
/// another ability of that permanent, for example while it was an
/// Assimilation Aegis (CR 607.2a).
fn cauldron_exiled_creature_cards(state: &GameState, player: PlayerId) -> Vec<ObjectId> {
    let cauldrons = controlled_cauldrons(state, player);
    if cauldrons.is_empty() {
        return Vec::new();
    }
    state
        .exile
        .iter()
        .copied()
        .filter(|&id| {
            let live = state.objects.get(id);
            !live.v4.is_token
                && live
                    .v4
                    .exiled_by
                    .is_some_and(|link| cauldrons.contains(&link))
                && !state.engine.linked_exile_records.iter().any(|record| {
                    record.exiled == id && record.exiled_zone_change_count == live.zone_change_count
                })
                && (CARD_DEFS[live.card_def as usize].has_type(CardType::Creature)
                    || (cfg!(feature = "eternal-fixtures")
                        && crate::eternal_cube_c9c_v1::is_grist_card(
                            CARD_DEFS[live.card_def as usize].name,
                        )))
        })
        .collect()
}

/// Front-face battlefield ability, identified independently of its current
/// position in the host's action list. Simple tap-for-mana abilities use
/// local slots after the ordinary activated abilities.
pub(crate) fn cauldron_ability_of(
    card_def: u16,
    local: u16,
) -> Option<crate::card_def::ActivatedAbilityDef> {
    use crate::card_def::{ActivatedAbilityDef, ActivationTargetFilter, CostComponent, TargetSpec};
    let def = CARD_DEFS.get(card_def as usize)?;
    if let Some(ability) = def.activated_abilities.get(usize::from(local)) {
        return (ability.activation_zone == Zone::Battlefield
            && ability.face.is_none_or(|face| face == 0)
            && !ability.is_loyalty_ability())
        .then_some(*ability);
    }
    // Double-faced creatures in this catalog have their separate land mana
    // ability only on the back. An exiled card has its front characteristics.
    if def.transform_face.is_some() || !def.is_automatic_payment_mana_source() {
        return None;
    }
    let color = *def
        .mana_ability_choices
        .get(usize::from(local) - def.activated_abilities.len())?;
    let effect = match color {
        ManaColor::W => cauldron_white as fn() -> EffectOp,
        ManaColor::U => cauldron_blue,
        ManaColor::B => cauldron_black,
        ManaColor::R => cauldron_red,
        ManaColor::G => cauldron_green,
        ManaColor::C => cauldron_colorless,
    };
    Some(ActivatedAbilityDef {
        cost: &[CostComponent::Tap],
        target_spec: TargetSpec::None,
        effect,
        activation_zone: Zone::Battlefield,
        sorcery_speed_only: false,
        activation_target_filter: ActivationTargetFilter::TargetSpecOnly,
        max_activations_per_turn: None,
        face: None,
    })
}
fn cauldron_white() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::W],
    }
}
fn cauldron_blue() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::U],
    }
}
fn cauldron_black() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::B],
    }
}
fn cauldron_red() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::R],
    }
}
fn cauldron_green() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::G],
    }
}
fn cauldron_colorless() -> EffectOp {
    EffectOp::AddMana {
        player: PlayerRef::Controller,
        colors: vec![ManaColor::C],
    }
}

/// Dense actions include every local ability instead of reserving eight
/// slots per exiled card. Equivalent unrestricted choices need only one
/// action; restricted abilities retain their separate granting identities.
pub(crate) fn cauldron_granted_abilities(
    state: &GameState,
    host: ObjectId,
) -> Vec<(u8, ObjectId, u16, crate::card_def::ActivatedAbilityDef)> {
    let live = state.objects.get(host);
    if live.zone != Zone::Battlefield
        || live.counters.plus1_plus1 <= 0
        || !crate::engine::object_has_type(state, host, CardType::Creature)
    {
        return Vec::new();
    }
    let printed = CARD_DEFS[live.card_def as usize].activated_abilities.len();
    let first = crate::engine::cauldron_activation_start(state, host, printed);
    let mut granted: Vec<(u8, ObjectId, u16, crate::card_def::ActivatedAbilityDef)> = Vec::new();
    for card in cauldron_exiled_creature_cards(state, live.controller) {
        let donor = state.objects.get(card);
        let cauldron = donor.v4.exiled_by.expect("exiled with a live Cauldron");
        // The static grant uses the Cauldron's timestamp. Changing a land's
        // basic land types leaves granted abilities intact (CR 305.7).
        if !crate::continuous_characteristics_v1::granted_ability_survives(
            state,
            host,
            state
                .objects
                .get(cauldron.object)
                .v4
                .layer_timestamp
                .unwrap_or(0),
        ) {
            continue;
        }
        let def = &CARD_DEFS[donor.card_def as usize];
        for local in 0..def.activated_abilities.len() + def.mana_ability_choices.len() {
            let local = u16::try_from(local).expect("catalog ability count fits u16");
            let Some(ability) = cauldron_ability_of(donor.card_def, local) else {
                continue;
            };
            let once = def.name == "Surge Engine" && local == 2;
            if !once
                && ability.max_activations_per_turn.is_none()
                && granted.iter().any(|(_, _, _, earlier)| {
                    earlier.max_activations_per_turn.is_none()
                        && earlier.cost == ability.cost
                        && earlier.target_spec == ability.target_spec
                        && earlier.sorcery_speed_only == ability.sorcery_speed_only
                        && earlier.activation_target_filter == ability.activation_target_filter
                        && (earlier.effect)() == (ability.effect)()
                })
            {
                continue;
            }
            let index = u8::try_from(first + granted.len())
                .expect("distinct Cauldron actions exceed the engine action index capacity");
            assert_ne!(
                index, 255,
                "Cauldron action collides with turn-face-up action"
            );
            granted.push((index, card, local, ability));
        }
    }
    granted
}

pub(crate) fn capture_cauldron_grant(
    state: &GameState,
    host: ObjectId,
    index: u8,
) -> crate::cauldron_grants_v1::CauldronGrantRecordV1 {
    use crate::cauldron_grants_v1::{CauldronGrantRecordV1, CauldronGrantV1};
    use crate::state::AbilitySourceContractV4;
    CauldronGrantRecordV1(
        cauldron_granted_abilities(state, host)
            .into_iter()
            .find(|entry| entry.0 == index)
            .map(|(_, card, local_index, _)| CauldronGrantV1 {
                host: AbilitySourceContractV4::capture(state, host),
                donor: AbilitySourceContractV4::capture(state, card),
                local_index,
            }),
    )
}

pub(crate) fn cauldron_activation_allowed(
    state: &GameState,
    host: ObjectId,
    donor: ObjectId,
    local: u16,
) -> bool {
    let def = &CARD_DEFS[state.objects.get(donor).card_def as usize];
    let Some(ability) = cauldron_ability_of(state.objects.get(donor).card_def, local) else {
        return false;
    };
    if !activation_allowed(state, host, def, usize::from(local)) {
        return false;
    }
    let once = def.name == "Surge Engine" && local == 2;
    #[cfg(feature = "popular-202612-fixtures")]
    let once = once || (def.name == crate::popular_w08_v1::CAPTAIN && local == 0);
    let used = state.standard_v1.as_ref().map_or(0, |standard| {
        standard
            .cauldron_uses
            .iter()
            .filter(|(h, d, i, t, p)| {
                h.object == host
                    && h.zone_change_count == state.objects.get(host).zone_change_count
                    && d.object == donor
                    && d.zone_change_count == state.objects.get(donor).zone_change_count
                    && *i == local
                    && (once || (*t == state.turn_key_v1() && *p == state.active_player))
            })
            .count()
    });
    if ability
        .max_activations_per_turn
        .is_some_and(|limit| used >= usize::from(limit))
    {
        return false;
    }
    match (def.name, local) {
        ("Surge Engine", 1) => {
            !crate::engine::has_effective_keyword(state, host, Keywords::DEFENDER)
        }
        ("Surge Engine", 2) => crate::engine::object_color_mask(state, host) & 2 != 0 && used == 0,
        #[cfg(feature = "popular-202612-fixtures")]
        (crate::popular_w08_v1::CAPTAIN, 0) => used == 0,
        ("Hired Claw", 0) => {
            state.player_lost_life_this_turn_v1(state.objects.get(host).controller.opponent())
        }
        _ => true,
    }
}

pub(crate) fn note_cauldron_activation(
    state: &mut GameState,
    grant: crate::cauldron_grants_v1::CauldronGrantV1,
) {
    let host = crate::state::ObjectLinkV4 {
        object: grant.host.source,
        zone_change_count: grant.host.zone_change_count,
    };
    let donor = crate::state::ObjectLinkV4 {
        object: grant.donor.source,
        zone_change_count: grant.donor.zone_change_count,
    };
    let turn = state.turn_key_v1();
    let active = state.active_player;
    state
        .standard_v1
        .get_or_insert_with(Default::default)
        .cauldron_uses
        .push((host, donor, grant.local_index, turn, active));
}

/// Mana abilities borrowed from the separate legacy mana definition have
/// the same immediate resolution as a printed tap-for-mana ability.
pub(crate) fn activate_cauldron_mana(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    index: u8,
) -> Result<bool, step_bound_v1::StopV1> {
    step_bound_v1::crossed_v1(state)?;
    let Some(grant) = capture_cauldron_grant(state, source, index).0 else {
        return Ok(false);
    };
    let def = &CARD_DEFS[grant.donor.card_def as usize];
    if usize::from(grant.local_index) < def.activated_abilities.len() {
        return Ok(false);
    }
    let Some(ability) = cauldron_ability_of(grant.donor.card_def, grant.local_index) else {
        return Ok(false);
    };
    let EffectOp::AddMana { colors, .. } = (ability.effect)() else {
        return Ok(false);
    };
    crate::engine::pay_creature_tap(state, player, source, ability.cost, colors.first().copied())?;
    event::try_propose_and_commit(state, ProposedEvent::tap(source))?;
    event::try_propose_and_commit(state, ProposedEvent::mana_add(player, colors))?;
    // Badgermole Cub and the other triggers on this tap (106.12a, 605.4a).
    #[cfg(feature = "eternal-fixtures")]
    crate::engine::observe_payment_tap(state, player, source, false)?;
    note_cauldron_activation(state, grant);
    state.engine.priority_passes = [false, false];
    state.engine.mana_ability_activations += 1;
    state.engine.last_mana_ability_activator = Some(player);
    Ok(true)
}

/// "You may spend mana as though it were mana of any color to activate
/// abilities of creatures you control": with an Agatha's Soul Cauldron, a
/// creature's activation cost asks for generic mana in place of its colored
/// and hybrid symbols. Phyrexian symbols retain their two-life alternative;
/// a printed colorless symbol still requires colorless mana.
pub(crate) fn spend_as_any_color(
    state: &GameState,
    player: PlayerId,
    source: ObjectId,
    cost: crate::mana::Cost,
) -> crate::mana::Cost {
    if cost.pips.is_empty() || !controls_cauldron(state, player) {
        return cost;
    }
    let live = state.objects.get(source);
    if live.zone != Zone::Battlefield
        || live.controller != player
        || !crate::engine::object_has_type(state, source, CardType::Creature)
    {
        return cost;
    }
    // Cost holds registry-lifetime slices. Intern each finite printed recipe
    // once, rather than leaking a new slice at every legality query.
    static COSTS: std::sync::OnceLock<
        std::sync::Mutex<std::collections::HashMap<crate::mana::Cost, crate::mana::Cost>>,
    > = std::sync::OnceLock::new();
    let mut costs = COSTS
        .get_or_init(Default::default)
        .lock()
        .expect("Cauldron cost cache");
    *costs.entry(cost).or_insert_with(|| {
        use crate::mana::Pip;
        let mut generic = cost.generic;
        let pips = cost
            .pips
            .iter()
            .filter_map(|pip| match *pip {
                Pip::Colored(ManaColor::C) => Some(*pip),
                Pip::Colored(_) | Pip::Hybrid(_, _) => {
                    generic = generic
                        .checked_add(1)
                        .expect("printed activation cost fits u8");
                    None
                }
                Pip::Phyrexian(color) | Pip::PhyrexianAnyColor(color) => {
                    Some(Pip::PhyrexianAnyColor(color))
                }
            })
            .collect::<Vec<_>>();
        crate::mana::Cost {
            pips: Box::leak(pips.into_boxed_slice()),
            generic,
            x_count: cost.x_count,
        }
    })
}

fn cauldron_card_def() -> Option<u16> {
    static CAULDRON: std::sync::OnceLock<Option<u16>> = std::sync::OnceLock::new();
    *CAULDRON.get_or_init(|| crate::card_def::card_id_by_name(AGATHAS_SOUL_CAULDRON))
}

/// The Agatha's Soul Cauldron incarnations `player` controls with their
/// abilities.
fn controlled_cauldrons(state: &GameState, player: PlayerId) -> Vec<crate::state::ObjectLinkV4> {
    let Some(cauldron) = cauldron_card_def() else {
        return Vec::new();
    };
    state.players[player.index()]
        .battlefield
        .iter()
        .filter_map(|&id| {
            let live = state.objects.get(id);
            (live.card_def == cauldron
                && crate::continuous_characteristics_v1::printed_abilities_active(state, id))
            .then_some(crate::state::ObjectLinkV4 {
                object: id,
                zone_change_count: live.zone_change_count,
            })
        })
        .collect()
}

fn controls_cauldron(state: &GameState, player: PlayerId) -> bool {
    cauldron_card_def().is_some() && !controlled_cauldrons(state, player).is_empty()
}

pub(crate) fn record_crew(state: &mut GameState, vehicle: ObjectId, creatures: &[ObjectId]) {
    let key = (vehicle, state.objects.get(vehicle).zone_change_count);
    let bindings = creatures
        .iter()
        .map(|&object| EffectObjectBinding {
            object,
            expected_zone: Zone::Battlefield,
            expected_zone_change_count: state.objects.get(object).zone_change_count,
        })
        .collect::<Vec<_>>();
    let standard = state.standard_v1.get_or_insert_with(Default::default);
    if let Some((_, members)) = standard.crew_members.iter_mut().find(|(id, _)| *id == key) {
        for binding in bindings {
            if !members.contains(&binding) {
                members.push(binding);
            }
        }
    } else {
        standard.crew_members.push((key, bindings));
    }
}
pub(crate) fn is_crewed_creature(state: &GameState, object: ObjectId) -> bool {
    state.objects.try_get(object).is_some_and(|live| {
        live.zone == Zone::Battlefield
            && state.standard_v1.as_ref().is_some_and(|standard| {
                standard
                    .crewed_creatures
                    .contains(&(object, live.zone_change_count))
            })
    })
}
/// Whether `object` was crewed this turn in its stay `zone_change_count` on the
/// battlefield, also if it has left since.
pub(crate) fn was_crewed_this_turn(
    state: &GameState,
    object: ObjectId,
    zone_change_count: u32,
) -> bool {
    state.standard_v1.as_ref().is_some_and(|standard| {
        standard
            .crewed_creatures
            .contains(&(object, zone_change_count))
    })
}
/// Only a resolved Crew effect on this battlefield incarnation can
/// change an attachment's legality when it ends.
pub(crate) fn has_expiring_crew(state: &GameState) -> bool {
    let Some(standard) = &state.standard_v1 else {
        return false;
    };
    standard
        .crewed_creatures
        .iter()
        .any(|&(object, generation)| {
            state.objects.try_get(object).is_some_and(|live| {
                live.zone == Zone::Battlefield && live.zone_change_count == generation
            })
        })
}
pub(crate) fn source_type_crew_input(state: &GameState) -> Vec<(ObjectId, u32)> {
    state
        .standard_v1
        .as_ref()
        .map_or_else(Vec::new, |s| s.crewed_creatures.clone())
}
pub(crate) fn restore_source_type_crew_input(state: &mut GameState, input: Vec<(ObjectId, u32)>) {
    if !input.is_empty() {
        state
            .standard_v1
            .get_or_insert_with(Default::default)
            .crewed_creatures = input;
    }
}
pub fn crew_animation() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::SourceBecomesArtifactCreatureUntilEndOfTurn)
}
pub(crate) fn cleanup(state: &mut GameState) {
    if let Some(standard) = state.standard_v1.as_mut() {
        standard.crewed_creatures.clear();
        standard.graveyard_casts.clear();
    }
}
pub(crate) fn begin_turn(state: &mut GameState) {
    if let Some(standard) = state.standard_v1.as_mut() {
        standard.life_this_turn = None;
        standard.red_noncombat_damage = None;
        standard.attackers_this_turn = None;
        standard.crew_members.clear();
    }
}

/// These counters are placed as the permanent enters, before its ETB trigger.
pub(crate) fn initialize_entry_counters(
    state: &mut GameState,
    object: ObjectId,
    input: Option<&crate::doubling_season_v48::ReplacementInputV48>,
) {
    let live = state.objects.get(object);
    let name = CARD_DEFS[live.card_def as usize].name;
    if live.v4.face_index != 0 || !matches!(name, "Braided Net" | "Reckoner Bankbuster") {
        return;
    }
    if (crate::doubling_season_v48::requires_successor(state)
        || input.is_some_and(|input| !input.seasons.is_empty()))
        && !crate::continuous_characteristics_v1::printed_abilities_active(state, object)
    {
        return;
    }
    let count = match crate::doubling_season_v48::entry_amount(state, input, live.controller, 3) {
        Ok(count) => count,
        Err(_) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                object,
            ));
            return;
        }
    };
    match name {
        "Braided Net" => state.objects.get_mut(object).counters.net = count,
        "Reckoner Bankbuster" => state.objects.get_mut(object).counters.charge = count,
        _ => {}
    }
}

pub(crate) fn before_departure(state: &mut GameState, object: ObjectId) {
    let live = state.objects.get(object);
    if live.zone == Zone::Battlefield
        && CARD_DEFS[live.card_def as usize].name == "Reckoner Bankbuster"
    {
        let entry = (object, live.zone_change_count, live.counters.charge);
        state
            .standard_v1
            .get_or_insert_with(Default::default)
            .last_charge
            .push(entry);
    }
}
pub fn bankbuster_draw() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::DrawCards {
            player: PlayerRef::Controller,
            count: 1,
        },
        EffectOp::StandardV1(StandardOpV1::BankbusterAfterDraw),
    ])
}
fn schooner_explore() -> EffectOp {
    EffectOp::ExploreTarget {
        object: crate::effect::ObjectRef::Target(0),
    }
}
fn sawblades_damage() -> EffectOp {
    EffectOp::DealDamage {
        target: crate::effect::TargetRef::Target(0),
        amount: 5,
    }
}
const SCHOONER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Attacks, schooner_explore)];
const SAWBLADES_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, sawblades_damage)];

pub fn kaito_emblem() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::KaitoEmblem)
}
pub fn kaito_surveil_draw() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::Surveil {
            player: PlayerRef::Controller,
            count: 2,
        },
        EffectOp::StandardV1(StandardOpV1::DrawIfOpponentLostLifeThisTurn),
    ])
}
pub fn kaito_stun() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::TapObject {
            object: crate::effect::ObjectRef::Target(0),
        },
        EffectOp::AddCountersToTarget {
            target_index: 0,
            optional: false,
            plus1_plus1: 0,
            lifelink: 0,
            stun: 2,
        },
    ])
}
pub(crate) fn kaito_is_creature(state: &GameState, id: ObjectId) -> bool {
    // This effect starts in layer 4. Removing its ability in layer 6
    // cannot stop the type or base P/T changes (613.6); the hexproof
    // grant is separately ordered against ability removal in layer 6.
    state.objects.try_get(id).is_some_and(|o| {
        o.zone == Zone::Battlefield
            && CARD_DEFS[o.card_def as usize].name == "Kaito, Bane of Nightmares"
            && o.v4.face_down_v1.is_none()
            && state.active_player == o.controller
            && crate::planeswalker_v1::loyalty(state, id).is_some_and(|n| n > 0)
    })
}
pub(crate) fn ninja_emblems(state: &GameState) -> Option<[u16; 2]> {
    state.standard_v1.as_ref().and_then(|s| s.ninja_emblems)
}
pub(crate) fn record_ninjutsu_target(
    state: &mut GameState,
    stack: crate::ids::StackItemId,
    target: crate::state::ObjectLinkV4,
) {
    state
        .standard_v1
        .get_or_insert_with(Default::default)
        .ninjutsu_targets
        .push((stack, target));
}
pub(crate) fn ninjutsu_target(
    state: &GameState,
    stack: Option<crate::ids::StackItemId>,
) -> Option<crate::state::ObjectLinkV4> {
    let stack = stack?;
    state
        .standard_v1
        .as_ref()?
        .ninjutsu_targets
        .iter()
        .find(|(id, _)| *id == stack)
        .map(|(_, target)| *target)
}

fn etali_exile_cast() -> EffectOp {
    EffectOp::ExileUntilThenCastV1 {
        players: vec![PlayerRef::Controller, PlayerRef::Opponent],
        predicate: crate::effect::ExileCastPredicateV1::Nonland,
        return_rest_to_bottom: false,
    }
}
fn etali_poison() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::BindEtaliPoison)
}
const ETALI_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, etali_exile_cast),
    TriggeredAbilityDef {
        face_index: 1,
        ..trigger(TriggerCondition::DealsCombatDamageToPlayer, etali_poison)
    },
];

fn smithy_gnome() -> EffectOp {
    EffectOp::CreateToken {
        token_def: crate::card_def::card_id_by_name("Gnome Soldier Token").expect("Smithy token"),
        controller: PlayerRef::Controller,
    }
}
fn smithy_transform() -> EffectOp {
    EffectOp::SelectObjectsV1 {
        rule: crate::effect::ObjectSelectionRuleV1 {
            player: PlayerRef::Controller,
            zone: Zone::Battlefield,
            any_player: false,
            filter: crate::effect::ObjectSelectionFilterV1::UntappedArtifactOrCreature,
            min: 0,
            max: 5,
            action: crate::effect::ObjectSelectionActionV1::TapFiveThenTransformSource,
        },
    }
}
const SMITHY_TRIGGERS: [TriggeredAbilityDef; 3] = [
    trigger(TriggerCondition::Etb, smithy_gnome),
    trigger(
        TriggerCondition::StandardV1(StandardTriggerV1::ControllerPrecombatMain),
        smithy_transform,
    ),
    TriggeredAbilityDef {
        face_index: 1,
        ..trigger(
            TriggerCondition::StandardV1(StandardTriggerV1::CastArtifactOrCreatureUsingSourceMana),
            smithy_gnome,
        )
    },
];
pub(crate) fn clear_payment_sources(state: &mut GameState) {
    if let Some(value) = state.standard_v1.as_mut() {
        value.last_mana_sources.clear();
    }
}
pub(crate) fn remember_payment_sources(
    state: &mut GameState,
    player: PlayerId,
    plan: &crate::mana::PaymentPlan,
) {
    let mut sources = plan
        .taps
        .iter()
        .filter_map(|(id, _)| {
            let live = state.objects.get(*id);
            (CARD_DEFS[live.card_def as usize].name == "Thousand Moons Smithy"
                && live.v4.face_index == 1)
                .then_some(crate::state::ObjectLinkV4 {
                    object: *id,
                    zone_change_count: live.zone_change_count,
                })
        })
        .collect::<Vec<_>>();
    for &index in &plan.restricted_pool_used {
        let unit = &state.players[player.index()].restricted_mana_pool.0[index];
        if CARD_DEFS[unit.source_card_def as usize].name == "Thousand Moons Smithy"
            && !sources.contains(&unit.source)
        {
            sources.push(unit.source);
        }
    }
    if !sources.is_empty() {
        state
            .standard_v1
            .get_or_insert_with(Default::default)
            .last_mana_sources
            .extend(sources);
    }
}
pub(crate) fn record_floating_mana(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
) {
    let live = state.objects.get(source);
    if CARD_DEFS[live.card_def as usize].name != "Thousand Moons Smithy" || live.v4.face_index != 1
    {
        return;
    }
    let unit = crate::mana::RestrictedManaUnitV1 {
        color,
        restriction: crate::card_def::ManaSpendRestrictionDef::Unrestricted,
        source: crate::state::ObjectLinkV4 {
            object: source,
            zone_change_count: live.zone_change_count,
        },
        source_card_def: live.card_def,
    };
    state.players[player.index()].mana_pool[color.pool_index()] -= 1;
    state.players[player.index()]
        .restricted_mana_pool
        .0
        .push(unit);
}
pub(crate) fn gnome_base_stats(state: &GameState, id: ObjectId) -> Option<(i32, i32)> {
    let live = state.objects.get(id);
    if live.zone != Zone::Battlefield
        || CARD_DEFS[live.card_def as usize].name != "Gnome Soldier Token"
        || !crate::continuous_characteristics_v1::printed_abilities_active(state, id)
    {
        return None;
    }
    let count = state.players[live.controller.index()]
        .battlefield
        .iter()
        .filter(|&&object| {
            [CardType::Artifact, CardType::Creature]
                .into_iter()
                .any(|kind| crate::engine::object_has_type(state, object, kind))
        })
        .count() as i32;
    Some((count, count))
}

pub(crate) fn record_loyalty_x(state: &mut GameState, item: crate::ids::StackItemId, x: u8) {
    state
        .standard_v1
        .get_or_insert_with(Default::default)
        .loyalty_x_paid
        .push((item, x));
}
pub(crate) fn paid_loyalty_x(state: &GameState, item: crate::ids::StackItemId) -> Option<u8> {
    state
        .standard_v1
        .as_ref()?
        .loyalty_x_paid
        .iter()
        .find_map(|(id, x)| (*id == item).then_some(*x))
}

pub(crate) fn reflection_delayed_is_valid(
    state: &GameState,
    source: crate::state::AbilitySourceContractV4,
    object: EffectObjectBinding,
) -> bool {
    state.standard_v1.as_ref().is_some_and(|value| {
        value
            .reflection_delayed_bindings
            .contains(&(object, source))
    })
}

impl StandardStateV1 {
    pub(crate) fn saved_copy_printings_v1(
        &self,
    ) -> impl Iterator<Item = (ObjectId, Option<ObjectId>, u16)> + '_ {
        self.aegis_copies
            .iter()
            .map(|copy| (copy.host.0, Some(copy.aegis.0), copy.card_def))
            .chain(
                self.copied_card_defs
                    .iter()
                    .map(|&(host, _, printing)| (host, None, printing)),
            )
    }

    /// Exact-incarnation references that prevent hidden-object resampling.
    pub(crate) fn references_incarnation(&self, same: impl Fn(ObjectId, u32) -> bool) -> bool {
        let link = |x: &crate::state::ObjectLinkV4| same(x.object, x.zone_change_count);
        let ability = |x: &crate::state::AbilitySourceContractV4| {
            same(x.source, x.zone_change_count) || x.attached_to.as_ref().is_some_and(&link)
        };
        self.last_mana_sources.iter().any(&link)
            || self
                .paid_spells
                .iter()
                .any(|(spell, sources)| link(spell) || sources.iter().any(&link))
            || self
                .rooms
                .iter()
                .any(|x| same(x.object, x.zone_change_count))
            || self
                .solved_cases
                .iter()
                .chain(&self.phyrexians)
                .chain(&self.hasty_copies)
                .chain(&self.everflames)
                .chain(&self.net_locks)
                .chain(&self.crewed_creatures)
                .any(|&(id, generation)| same(id, generation))
            || self
                .class_levels
                .iter()
                .any(|&(id, generation, _)| same(id, generation))
            || self
                .graveyard_casts
                .iter()
                .any(|&(id, generation, _, _)| same(id, generation))
            || self
                .end_step_sacrifices
                .iter()
                .any(|&(id, generation, source)| same(id, generation) || ability(&source))
            || self
                .reflection_delayed_bindings
                .iter()
                .any(|(b, a)| same(b.object, b.expected_zone_change_count) || ability(a))
            || self
                .exile_cast_groups
                .iter()
                .any(|(cards, _)| cards.iter().any(|&(id, generation)| same(id, generation)))
            || self
                .aegis_copies
                .iter()
                .any(|x| same(x.aegis.0, x.aegis.1) || same(x.host.0, x.host.1))
            || self
                .copied_card_defs
                .iter()
                .any(|&(id, generation, _)| same(id, generation))
            || self.crew_members.iter().any(|((id, generation), members)| {
                same(*id, *generation)
                    || members
                        .iter()
                        .any(|b| same(b.object, b.expected_zone_change_count))
            })
            || self
                .last_charge
                .iter()
                .any(|&(id, generation, _)| same(id, generation))
            || self.ninjutsu_targets.iter().any(|(_, target)| link(target))
    }
}

#[cfg(all(test, feature = "standard-magezero-fixtures"))]
mod cauldron_payment_tests {
    use super::*;
    use crate::mana::{Cost, Pip};

    #[test]
    fn permission_retains_phyrexian_life_choice_and_exact_colorless_requirement() {
        let cauldron = crate::card_def::card_id_by_name("Agatha's Soul Cauldron").unwrap();
        let creature = crate::card_def::card_id_by_name("Gingerbrute").unwrap();
        let mut state = GameState::new_from_libraries(
            &[cauldron, creature],
            &[creature; 8],
            |id| CARD_DEFS[id as usize].object_name.into(),
            43,
        );
        for _ in 0..2 {
            let card = state.draw_card(PlayerId::P0).unwrap();
            state.move_hand_to_battlefield(PlayerId::P0, card);
        }
        let source = *state.players[0]
            .battlefield
            .iter()
            .find(|id| state.objects.get(**id).card_def == creature)
            .unwrap();
        let cost = Cost {
            pips: &[
                Pip::Colored(ManaColor::W),
                Pip::Phyrexian(ManaColor::G),
                Pip::Colored(ManaColor::C),
            ],
            generic: 0,
            x_count: 0,
        };
        let transformed = spend_as_any_color(&state, PlayerId::P0, source, cost);
        assert_eq!(transformed.generic, 1);
        assert_eq!(
            transformed.pips,
            &[
                Pip::PhyrexianAnyColor(ManaColor::G),
                Pip::Colored(ManaColor::C)
            ]
        );
        // The planner the engine uses for an activation of `source`.
        let plan_for = |state: &GameState| {
            crate::mana::plan_activation_mana_v1(&transformed, 0, PlayerId::P0, state, source, &[])
        };
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 3;
        assert!(plan_for(&state).is_none());
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 2;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
        let plan = plan_for(&state).unwrap();
        assert_eq!(plan.life_paid, 0);
        state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
        state.players[0].life = 2;
        let plan = plan_for(&state).unwrap();
        assert_eq!(plan.life_paid, 2);
        state.players[0].life = 1;
        assert!(plan_for(&state).is_none());
    }
}
