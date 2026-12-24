//! Card programs for the eternal catalog's Vintage cards (wave E4: Jewel
//! Shops and Mono-White Initiative, `docs/design/eternal_formats_support_v1.md`).
//!
//! `eternal_cards_v1` forwards its effect leaves, trigger conditions, state
//! and triggered-ability tables here. Every table is keyed by a printed name
//! that occurs only in the eternal registry, so the Pauper, FDN and Standard
//! catalogs never reach it. Behavior was read from each card's current
//! Oracle text and, where present, its XMage source.
#![cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]

use crate::card_def::{CardType, Supertype, TargetSpec, CARD_DEFS};
use crate::effect::{EffectContinuation, EffectFrame, EffectOp, ExecCtx, PlayerRef};
use crate::event::{self, CommittedEvent, ProposedEvent};
use crate::ids::{ObjectId, PlayerId, StackItemId};
use crate::mana::ManaColor;
use crate::standard_cards_v1::{
    StandardChosenActionV1, StandardOpV1, StandardPermanentFilterV1, StandardTargetV1,
};
use crate::state::{AbilitySourceContractV4, GameState, ObjectLinkV4, Step, Target, Zone};
use crate::trigger::{PendingTrigger, TriggerCondition, TriggeredAbilityDef};
use serde::{Deserialize, Serialize};

pub(crate) mod paradoxical_outcome_v1;

/// Per-game state for this module's cards, kept inside
/// `eternal_cards_v1::EternalStateV1`. Default (and absent from snapshots)
/// until one of these cards needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VintageStateV1 {
    /// Printed triggers detected outside the event stream (Coveted Jewel's
    /// unblocked attackers, Mana Vault's draw step), waiting for the next
    /// trigger collection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued_triggers: Vec<QueuedTriggerV1>,
    /// Only in older saves: turns their players chose to skip with a tapped
    /// Time Vault in the end step before, applied when the turn would begin.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn_skips: Vec<TurnSkipV1>,
    /// Time Vault's question about the turn that would begin, while it is open.
    #[serde(default, skip_serializing_if = "TurnQuestionSlotV1::is_empty")]
    pub turn_question: TurnQuestionSlotV1,
    /// Permanents with protection from creatures until the end of the turn
    /// with this turn key (Seasoned Dungeoneer).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_from_creatures: Vec<(ObjectLinkV4, u32)>,
    /// How much mana, and whether any colored mana, was spent to cast each
    /// spell still on the stack (Vexing Bauble, Void Mirror).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cast_mana: Vec<CastManaV1>,
    /// Noncreature artifacts animated by Karn, the Great Creator's +1, with
    /// the player whose next turn ends the effect.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub karn_animated: Vec<(ObjectLinkV4, PlayerId)>,
    /// Artifacts a Tezzeret, Cruel Captain emblem made 0/0 Robot artifact
    /// creatures.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub robots: Vec<ObjectLinkV4>,
    /// Tezzeret, Cruel Captain emblems: their owner and the planeswalker
    /// whose ability created each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tezzeret_emblems: Vec<(PlayerId, AbilitySourceContractV4)>,
    /// Highest chapter gained per incarnation, also used by the public view.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saga_abilities: Vec<(ObjectLinkV4, u8)>,
    /// The timestamp of each Urza's Saga chapter grant, by Saga and chapter:
    /// the grant is an effect of the chapter ability that resolved (613.7).
    #[serde(default, skip_serializing_if = "SagaGrantTimestampsV1::is_empty")]
    pub saga_grant_timestamps: SagaGrantTimestampsV1,
    /// Permanents that entered as a copy (Phyrexian Metamorph), with their
    /// own definition and name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<CopyV1>,
    /// Anointed Peacekeepers and the definition whose name each chose.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chosen_names: Vec<(ObjectLinkV4, u16)>,
    /// Chancellors of the Annex revealed from an opening hand, waiting for
    /// the revealing player's opponent to cast their first spell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chancellor_reveals: Vec<AbilitySourceContractV4>,
    /// Whether opening-hand reveals were offered this game.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub opening_hand_offered: bool,
    /// Whether each player has cast a spell this game, tracked once
    /// opening-hand reveals were offered.
    #[serde(default, skip_serializing_if = "no_spells_cast")]
    pub cast_a_spell: [bool; 2],
}

fn no_spells_cast(cast: &[bool; 2]) -> bool {
    !cast[0] && !cast[1]
}

/// Urza's Saga chapter grants as (Saga, chapter, timestamp). Empty, it adds
/// nothing to the state hash, so a game without such a grant keeps its hash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SagaGrantTimestampsV1(pub Vec<(ObjectLinkV4, u8, u64)>);

impl SagaGrantTimestampsV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::hash::Hash for SagaGrantTimestampsV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.0.is_empty() {
            std::hash::Hash::hash(&"saga-grant-timestamps/v1", state);
            std::hash::Hash::hash(&self.0, state);
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct PhysicalFaceV1(u8);

impl PhysicalFaceV1 {
    fn is_front(&self) -> bool {
        self.0 == 0
    }
}

impl std::hash::Hash for PhysicalFaceV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if !self.is_front() {
            std::hash::Hash::hash(b"metamorph-physical-face/v1", state);
            std::hash::Hash::hash(&self.0, state);
        }
    }
}

/// A permanent that is a copy of another definition until it leaves the
/// battlefield (Phyrexian Metamorph), with the values it had before.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyV1 {
    pub host: ObjectLinkV4,
    #[serde(default, skip_serializing_if = "PhysicalFaceV1::is_front")]
    pub physical_face: PhysicalFaceV1,
    pub card_def: u16,
    pub name: String,
    pub color_mask: u8,
    pub subtype_ids: Vec<u16>,
}

impl VintageStateV1 {
    pub(crate) fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A printed triggered ability queued by an engine hook.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QueuedTriggerV1 {
    pub source: AbilitySourceContractV4,
    pub controller: PlayerId,
    pub op: VintageOpV1,
}

/// Time Vault: "If you would begin your turn while this artifact is tapped,
/// you may skip that turn instead. If you do, untap this artifact."
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnSkipV1 {
    pub player: PlayerId,
    pub vault: ObjectLinkV4,
}

/// A turn would begin, and its player is asked whether to skip it with a tapped
/// Time Vault instead.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnQuestionV1 {
    /// Whose turn would begin.
    pub player: PlayerId,
    /// Whose turn was the last one that wasn't skipped.
    pub last_active: PlayerId,
    /// The Vault the question is about.
    pub vault: ObjectLinkV4,
    /// The player's other Vaults they don't skip this turn with.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declined: Vec<ObjectLinkV4>,
}

/// The open question, if there is one. Without one it adds nothing to the state
/// hash.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TurnQuestionSlotV1(pub Option<TurnQuestionV1>);

impl TurnQuestionSlotV1 {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }
}

impl std::hash::Hash for TurnQuestionSlotV1 {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if let Some(question) = &self.0 {
            std::hash::Hash::hash(&"time-vault-turn-question/v1", state);
            std::hash::Hash::hash(question, state);
        }
    }
}

/// The mana spent to cast one spell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CastManaV1 {
    pub spell: ObjectLinkV4,
    pub total: u16,
    pub colored: bool,
}

/// Trigger conditions owned by this module, carried as
/// `eternal_cards_v1::EternalTriggerV1::VintageV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VintageTriggerV1 {
    /// "Whenever a player casts a spell, if no mana was spent to cast it"
    /// (Vexing Bauble).
    SpellCastWithoutManaV1,
    /// "Whenever a player casts a spell, if no colored mana was spent to
    /// cast it" (Void Mirror).
    SpellCastWithoutColoredManaV1,
    /// "At the beginning of each opponent's upkeep" (White Plume
    /// Adventurer).
    OpponentUpkeepV1,
    /// The beginning of the end step before a turn of the source's controller,
    /// while the source is tapped: where Time Vault asked in older saves. It
    /// doesn't trigger any more. Its definition stays for those saves.
    EndStepBeforeYourTurnWhileTappedV1,
    /// "Whenever an artifact you control enters" (Tezzeret, Cruel Captain).
    ControlledArtifactEntersV1,
}

/// Effect leaves owned by this module, carried as
/// `eternal_cards_v1::EternalOpV1::VintageV1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VintageOpV1 {
    /// Mana Crypt: "flip a coin. If you lose the flip, this artifact deals
    /// `damage` damage to you." The flip uses the game's seeded randomness.
    FlipCoinLoseSourceDamagesControllerV1 { damage: u8 },
    /// Coveted Jewel: "that player draws three cards and gains control of
    /// this artifact. Untap it." That player is the attacking opponent of
    /// the Jewel's controller when the ability triggered.
    CovetedJewelChangesHandsV1,
    /// Trigger template: "counter that spell" for the spell whose cast
    /// triggered the ability.
    BindCounterCastSpellV1,
    /// Counter the spell with this exact stack incarnation, if it is still
    /// on the stack.
    CounterCastSpellV1 { spell: StackItemId },
    /// Untap this ability's source incarnation (Mana Vault's upkeep
    /// payment).
    UntapSourceV1,
    /// Mana Vault: "if this artifact is tapped, it deals 1 damage to you."
    SourceDamagesControllerIfTappedV1 { damage: u8 },
    /// Time Vault's chosen skip in an older save: record it for the
    /// controller's next turn.
    ScheduleTurnSkipV1,
    /// White Plume Adventurer: untap all creatures the controller controls
    /// if they have completed a dungeon.
    UntapAllCreaturesIfCompletedDungeonV1,
    /// Target 0 gains protection from creatures until end of turn (Seasoned
    /// Dungeoneer).
    ProtectTargetFromCreaturesV1,
    /// Paradoxical Outcome: return every still-legal target to its owner's
    /// hand, then draw a card for each card returned to the controller's
    /// hand.
    ParadoxicalOutcomeV1,
    /// Karn, the Great Creator's +1: target 0, if any, becomes an artifact
    /// creature with power and toughness each equal to its mana value until
    /// the controller's next turn.
    KarnAnimateTargetV1,
    /// Tezzeret, Cruel Captain's 0: untap target 0; if it's an artifact
    /// creature, put a +1/+1 counter on it.
    TezzeretUntapTargetV1,
    /// Tezzeret's -7: the controller gets the emblem.
    TezzeretEmblemV1,
    /// The emblem's ability: three +1/+1 counters on target 0; if it's not a
    /// creature, it becomes a 0/0 Robot artifact creature.
    TezzeretEmblemCountersV1,
    /// An Urza's Saga chapter: the Saga gains its chapter `level` ability.
    SagaGainsAbilityV1 { level: u8 },
    /// The resolving permanent spell enters the battlefield as itself, if
    /// it is still on the stack (Phyrexian Metamorph copying nothing).
    EnterIfStillOnStackV1,
    /// Anointed Peacekeeper: the controller looks at the opponent's hand.
    LookAtOpponentHandV1,
    /// Anointed Peacekeeper enters with the name of definition `named`
    /// chosen.
    EnterNamingV1 { named: u16 },
    /// Chancellor of the Annex is revealed from its owner's opening hand.
    RevealFromOpeningHandV1,
    /// Trigger template: "counter it unless that player pays {1}" for the
    /// spell whose cast triggered the ability.
    BindCounterUnlessPaysOneV1,
    /// The spell's controller pays {1} if able; otherwise the spell is
    /// countered.
    PayOneOrCounterV1 { spell: StackItemId },
    /// Completes one attempted draw in the original combat trigger. The
    /// third completion transfers and untaps that original source.
    CovetedJewelDrawCompletedV1 { ordinal: u16 },
    /// Completes one draw attempt in a suspended Paradoxical Outcome.
    ParadoxicalOutcomeDrawCompletedV1 { ordinal: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct JewelDrawProgressV1 {
    item: StackItemId,
    source: AbilitySourceContractV4,
    completed: u16,
}

fn vintage(op: VintageOpV1) -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::EternalV1(
        crate::eternal_cards_v1::EternalOpV1::VintageV1(op),
    ))
}

const MANA_CRYPT: &str = "Mana Crypt";
const MANA_VAULT: &str = "Mana Vault";
const TIME_VAULT: &str = "Time Vault";
const COVETED_JEWEL: &str = "Coveted Jewel";
const VEXING_BAUBLE: &str = "Vexing Bauble";
const VOID_MIRROR: &str = "Void Mirror";
const TRINISPHERE: &str = "Trinisphere";
const ARCHON_OF_EMERIA: &str = "Archon of Emeria";
const CLARION_CONQUEROR: &str = "Clarion Conqueror";
const KARN: &str = "Karn, the Great Creator";
const WHITE_PLUME_ADVENTURER: &str = "White Plume Adventurer";
const SEASONED_DUNGEONEER: &str = "Seasoned Dungeoneer";
pub(crate) const MISHRAS_WORKSHOP: &str = "Mishra's Workshop";
const TEZZERET: &str = "Tezzeret, Cruel Captain";
pub(crate) const URZAS_SAGA: &str = "Urza's Saga";
const WITCH_ENCHANTER: &str = "Witch Enchanter";
pub(crate) const ANOINTED_PEACEKEEPER: &str = "Anointed Peacekeeper";
const CHANCELLOR: &str = "Chancellor of the Annex";

/// Cards whose "When this creature enters, you take the initiative" makes
/// them the Initiative designation's source (Avenging Hunter in Pauper).
pub(crate) fn initiative_granter(name: &str) -> bool {
    name == "Avenging Hunter"
        || (cfg!(feature = "eternal-fixtures")
            && (matches!(name, SEASONED_DUNGEONEER | WHITE_PLUME_ADVENTURER)
                || crate::eternal_pauper_e8b_v1::initiative_granter(name)
                || crate::eternal_legacy_e9a_v1::initiative_granter(name)))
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

const fn vintage_trigger(
    condition: VintageTriggerV1,
    effect: fn() -> EffectOp,
) -> TriggeredAbilityDef {
    trigger(
        TriggerCondition::StandardV1(crate::standard_cards_v1::StandardTriggerV1::EternalV1(
            crate::eternal_cards_v1::EternalTriggerV1::VintageV1(condition),
        )),
        effect,
    )
}

/// Mana Crypt: "At the beginning of your upkeep, flip a coin. If you lose
/// the flip, this artifact deals 3 damage to you."
fn mana_crypt_flip() -> EffectOp {
    vintage(VintageOpV1::FlipCoinLoseSourceDamagesControllerV1 { damage: 3 })
}

/// Mana Vault: "At the beginning of your upkeep, you may pay {4}. If you
/// do, untap this artifact."
fn mana_vault_upkeep() -> EffectOp {
    EffectOp::MayPayManaThen {
        player: PlayerRef::Controller,
        colored: Vec::new(),
        generic: 4,
        then: Box::new(vintage(VintageOpV1::UntapSourceV1)),
    }
}

/// Mana Vault: "At the beginning of your draw step, if this artifact is
/// tapped, it deals 1 damage to you."
fn mana_vault_draw_step() -> EffectOp {
    vintage(VintageOpV1::SourceDamagesControllerIfTappedV1 { damage: 1 })
}

/// Time Vault in an older save: whether to skip the controller's next turn and
/// untap it then. Now the question comes when that turn would begin
/// (`turn_would_begin`).
fn time_vault_skip_choice() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            vintage(VintageOpV1::ScheduleTurnSkipV1),
            EffectOp::Sequence(Vec::new()),
        ],
    }
}

fn draw_three() -> EffectOp {
    EffectOp::DrawCards {
        player: PlayerRef::Controller,
        count: 3,
    }
}

pub(crate) fn is_coveted_jewel_entry_draw(ctx: &ExecCtx, player: PlayerRef, count: u32) -> bool {
    player == PlayerRef::Controller
        && count == 3
        && ctx.ability_source_contract.is_some_and(|source| {
            CARD_DEFS
                .get(usize::from(source.card_def))
                .is_some_and(|def| def.object_name == COVETED_JEWEL)
        })
}

pub(crate) fn coveted_jewel_changes_hands() -> EffectOp {
    vintage(VintageOpV1::CovetedJewelChangesHandsV1)
}

fn coveted_jewel_draw_frames() -> [EffectFrame; 6] {
    let draw = |ordinal| EffectFrame::Program {
        op: EffectOp::DrawCards {
            player: PlayerRef::Opponent,
            count: 1,
        },
        path: vec![ordinal],
    };
    let completed = |ordinal| EffectFrame::Program {
        op: vintage(VintageOpV1::CovetedJewelDrawCompletedV1 { ordinal }),
        path: vec![ordinal + 3],
    };
    [
        completed(2),
        draw(2),
        completed(1),
        draw(1),
        completed(0),
        draw(0),
    ]
}

pub(crate) fn begin_coveted_jewel_draws(
    state: &mut GameState,
    continuation: &mut EffectContinuation,
    path: &[u16],
) -> Result<(), String> {
    if !path.is_empty()
        || !continuation.frames.is_empty()
        || state.coveted_jewel_draw_progress_v1.is_some()
    {
        return Err("Coveted Jewel lost its original combat trigger path".into());
    }
    if !continuation.resolving_item.is_copy {
        return crate::eternal_cards_v1::owned_draws_v1::begin_jewel_combat(state, continuation);
    }
    let item = continuation
        .ctx
        .stack_item_id
        .ok_or("Coveted Jewel lost its stack item")?;
    let source = continuation
        .ctx
        .ability_source_contract
        .ok_or("Coveted Jewel lost its original source")?;
    state.coveted_jewel_draw_progress_v1 = Some(JewelDrawProgressV1 {
        item,
        source,
        completed: 0,
    });
    continuation.frames.extend(coveted_jewel_draw_frames());
    Ok(())
}

fn coveted_jewel_progress_matches(state: &GameState, ctx: &ExecCtx, ordinal: u16) -> bool {
    state
        .coveted_jewel_draw_progress_v1
        .is_some_and(|progress| {
            Some(progress.item) == ctx.stack_item_id
                && Some(progress.source) == ctx.ability_source_contract
                && progress.completed == ordinal
        })
}

pub(crate) fn abandon_coveted_jewel_draws(state: &mut GameState, ctx: &ExecCtx) {
    if state
        .coveted_jewel_draw_progress_v1
        .is_some_and(|progress| {
            Some(progress.item) == ctx.stack_item_id
                && Some(progress.source) == ctx.ability_source_contract
        })
    {
        state.coveted_jewel_draw_progress_v1 = None;
    }
}

pub(crate) fn coveted_jewel_draw_stage_matches(
    state: &GameState,
    ctx: &ExecCtx,
    path: &[u16],
    remaining: &[EffectFrame],
) -> bool {
    let [ordinal @ 0..=2] = path else {
        return false;
    };
    coveted_jewel_progress_matches(state, ctx, *ordinal)
        && remaining == &coveted_jewel_draw_frames()[..5 - 2 * usize::from(*ordinal)]
}

fn counter_cast_spell() -> EffectOp {
    vintage(VintageOpV1::BindCounterCastSpellV1)
}

fn take_initiative() -> EffectOp {
    EffectOp::TakeInitiative {
        player: PlayerRef::Controller,
    }
}

/// White Plume Adventurer: "untap a creature you control. If you've
/// completed a dungeon, untap all creatures you control instead."
fn white_plume_untap() -> EffectOp {
    EffectOp::Sequence(vec![
        vintage(VintageOpV1::UntapAllCreaturesIfCompletedDungeonV1),
        EffectOp::StandardV1(StandardOpV1::PlayerChoosesControlledPermanent {
            player: PlayerRef::Controller,
            filter: StandardPermanentFilterV1::CreatureUnlessCompletedDungeonV1,
            action: StandardChosenActionV1::UntapV1,
        }),
    ])
}

/// Seasoned Dungeoneer: "target attacking Cleric, Rogue, Warrior, or Wizard
/// gains protection from creatures until end of turn. It explores."
fn dungeoneer_attack() -> EffectOp {
    EffectOp::Sequence(vec![
        vintage(VintageOpV1::ProtectTargetFromCreaturesV1),
        EffectOp::ExploreTarget {
            object: crate::effect::ObjectRef::Target(0),
        },
    ])
}

fn add_loyalty() -> EffectOp {
    EffectOp::StandardV1(StandardOpV1::AddLoyaltyToSource { amount: 1 })
}

fn chancellor_tax() -> EffectOp {
    vintage(VintageOpV1::BindCounterUnlessPaysOneV1)
}

/// Chancellor of the Annex's opening-hand reveal, offered as the game's
/// first upkeep begins.
fn chancellor_reveal_choice() -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Controller,
        options: vec![
            vintage(VintageOpV1::RevealFromOpeningHandV1),
            EffectOp::Sequence(Vec::new()),
        ],
    }
}

/// "Counter that spell unless that player pays {1}": the spell's
/// controller chooses whether to pay.
fn counter_unless_pays_one(spell: StackItemId) -> EffectOp {
    EffectOp::Choice {
        controller: PlayerRef::Opponent,
        options: vec![
            vintage(VintageOpV1::PayOneOrCounterV1 { spell }),
            vintage(VintageOpV1::CounterCastSpellV1 { spell }),
        ],
    }
}

/// Witch Enchanter: "When this creature enters, destroy target artifact or
/// enchantment an opponent controls."
fn witch_enchanter_etb() -> EffectOp {
    EffectOp::DestroyObject {
        object: crate::effect::ObjectRef::Target(0),
    }
}

fn tezzeret_emblem_counters() -> EffectOp {
    vintage(VintageOpV1::TezzeretEmblemCountersV1)
}

const TEZZERET_TRIGGERS: [TriggeredAbilityDef; 1] = [vintage_trigger(
    VintageTriggerV1::ControlledArtifactEntersV1,
    add_loyalty,
)];
const CHANCELLOR_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::OpponentCastsSpellV1,
    chancellor_tax,
)];
const WITCH_ENCHANTER_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, witch_enchanter_etb)];

const MANA_CRYPT_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::BeginningOfUpkeep {
        controller_only: true,
    },
    mana_crypt_flip,
)];
const MANA_VAULT_TRIGGERS: [TriggeredAbilityDef; 1] = [trigger(
    TriggerCondition::BeginningOfUpkeep {
        controller_only: true,
    },
    mana_vault_upkeep,
)];
const TIME_VAULT_TRIGGERS: [TriggeredAbilityDef; 1] = [vintage_trigger(
    VintageTriggerV1::EndStepBeforeYourTurnWhileTappedV1,
    time_vault_skip_choice,
)];
const COVETED_JEWEL_TRIGGERS: [TriggeredAbilityDef; 1] =
    [trigger(TriggerCondition::Etb, draw_three)];
const VEXING_BAUBLE_TRIGGERS: [TriggeredAbilityDef; 1] = [vintage_trigger(
    VintageTriggerV1::SpellCastWithoutManaV1,
    counter_cast_spell,
)];
const VOID_MIRROR_TRIGGERS: [TriggeredAbilityDef; 1] = [vintage_trigger(
    VintageTriggerV1::SpellCastWithoutColoredManaV1,
    counter_cast_spell,
)];
const WHITE_PLUME_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, take_initiative),
    vintage_trigger(VintageTriggerV1::OpponentUpkeepV1, white_plume_untap),
];
const SEASONED_DUNGEONEER_TRIGGERS: [TriggeredAbilityDef; 2] = [
    trigger(TriggerCondition::Etb, take_initiative),
    trigger(TriggerCondition::ControllerAttacks, dungeoneer_attack),
];

/// Triggered abilities of this module's cards.
pub(crate) fn triggers_for(name: &str) -> &'static [TriggeredAbilityDef] {
    match name {
        MANA_CRYPT => &MANA_CRYPT_TRIGGERS,
        MANA_VAULT => &MANA_VAULT_TRIGGERS,
        TIME_VAULT => &TIME_VAULT_TRIGGERS,
        COVETED_JEWEL => &COVETED_JEWEL_TRIGGERS,
        VEXING_BAUBLE => &VEXING_BAUBLE_TRIGGERS,
        VOID_MIRROR => &VOID_MIRROR_TRIGGERS,
        WHITE_PLUME_ADVENTURER => &WHITE_PLUME_TRIGGERS,
        SEASONED_DUNGEONEER => &SEASONED_DUNGEONEER_TRIGGERS,
        TEZZERET => &TEZZERET_TRIGGERS,
        CHANCELLOR => &CHANCELLOR_TRIGGERS,
        WITCH_ENCHANTER => &WITCH_ENCHANTER_TRIGGERS,
        _ => crate::eternal_lurrus_v1::triggers_for(name),
    }
}

/// Whether `effect` is one of this module's trigger programs or a
/// trigger-time materialization of one, for `card`.
fn own_trigger_effect(name: &str, effect: &EffectOp) -> bool {
    triggers_for(name).iter().any(|trigger| {
        let template = (trigger.effect)();
        template == *effect || template_matches(&template, effect)
    }) || delayed_effect_matches(name, effect)
}

/// Target specs of this module's triggered abilities, per ability.
pub(crate) fn trigger_target_spec(name: &str, effect: &EffectOp) -> Option<TargetSpec> {
    // `triggers_for` falls through to E4b's cards, so they answer first.
    if let Some(spec) = crate::eternal_lurrus_v1::trigger_target_spec(name, effect) {
        return Some(spec);
    }
    if !own_trigger_effect(name, effect) {
        return None;
    }
    Some(
        if name == SEASONED_DUNGEONEER && *effect == dungeoneer_attack() {
            TargetSpec::StandardV1(StandardTargetV1::AttackingClericRogueWarriorOrWizardV1)
        } else if name == WITCH_ENCHANTER && *effect == witch_enchanter_etb() {
            TargetSpec::OpponentArtifactOrEnchantmentPermanent
        } else if name == TEZZERET && *effect == tezzeret_emblem_counters() {
            TargetSpec::StandardV1(StandardTargetV1::ControlledArtifact)
        } else {
            TargetSpec::None
        },
    )
}

/// Trigger-time bindings: "that spell" for Vexing Bauble and Void Mirror.
pub(crate) fn materialize_event(
    effect: &EffectOp,
    event: &CommittedEvent,
    state: &GameState,
) -> Option<EffectOp> {
    let chancellor = *effect == chancellor_tax();
    if *effect != counter_cast_spell() && !chancellor {
        return None;
    }
    let CommittedEvent::SpellCast { spell, .. } = event else {
        return None;
    };
    let spell = cast_stack_item(state, *spell)?;
    Some(if chancellor {
        counter_unless_pays_one(spell)
    } else {
        vintage(VintageOpV1::CounterCastSpellV1 { spell })
    })
}

/// The stack incarnation of the spell `source` just cast.
fn cast_stack_item(state: &GameState, source: ObjectId) -> Option<StackItemId> {
    state
        .stack
        .iter()
        .find(|item| item.source == source && item.kind == crate::state::StackItemKind::Spell)
        .map(|item| item.v4.stack_item_id)
}

/// Whether `effect` is Chancellor of the Annex's counter-unless-pays choice
/// bound to some spell.
fn is_counter_unless_pays_one(effect: &EffectOp) -> bool {
    let EffectOp::Choice {
        controller: PlayerRef::Opponent,
        options,
    } = effect
    else {
        return false;
    };
    match options.as_slice() {
        [EffectOp::StandardV1(StandardOpV1::EternalV1(
            crate::eternal_cards_v1::EternalOpV1::VintageV1(VintageOpV1::PayOneOrCounterV1 {
                spell,
            }),
        )), second] => *second == vintage(VintageOpV1::CounterCastSpellV1 { spell: *spell }),
        _ => false,
    }
}

/// Whether `effect` is a trigger-time materialization of `template`.
pub(crate) fn template_matches(template: &EffectOp, effect: &EffectOp) -> bool {
    if *template == chancellor_tax() {
        return is_counter_unless_pays_one(effect);
    }
    *template == counter_cast_spell()
        && matches!(
            effect,
            EffectOp::StandardV1(StandardOpV1::EternalV1(
                crate::eternal_cards_v1::EternalOpV1::VintageV1(
                    VintageOpV1::CounterCastSpellV1 { .. }
                )
            ))
        )
}

/// Queued printed triggers owned by this module's cards (Coveted Jewel,
/// Mana Vault's draw step).
pub(crate) fn delayed_effect_matches(name: &str, effect: &EffectOp) -> bool {
    match name {
        COVETED_JEWEL => *effect == coveted_jewel_changes_hands(),
        MANA_VAULT => *effect == mana_vault_draw_step(),
        TEZZERET => *effect == tezzeret_emblem_counters(),
        CHANCELLOR => *effect == chancellor_reveal_choice() || is_counter_unless_pays_one(effect),
        _ => crate::eternal_lurrus_v1::delayed_effect_matches(name, effect),
    }
}

fn halt(state: &mut GameState, source: ObjectId) {
    state.engine.halted = Some((
        crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
        source,
    ));
}

/// The resolving ability's source, if it is still the incarnation that
/// created the ability, on the battlefield.
fn live_ability_source(ctx: &ExecCtx, state: &GameState) -> Option<ObjectId> {
    let contract = ctx.ability_source_contract?;
    let live = state.objects.try_get(contract.source)?;
    (live.zone == Zone::Battlefield && live.zone_change_count == contract.zone_change_count)
        .then_some(contract.source)
}

fn vintage_state(state: &mut GameState) -> &mut VintageStateV1 {
    &mut state
        .eternal_v1
        .get_or_insert_with(Default::default)
        .vintage
}

pub(crate) fn finish_coveted_jewel_transfer(ctx: &ExecCtx, state: &mut GameState) {
    if let Some(jewel) = live_ability_source(ctx, state) {
        if crate::standard_cards_v1::try_gain_control(state, jewel, ctx.controller.opponent())
            .is_err()
        {
            return;
        }
        crate::engine::attempt_untap(state, jewel);
    }
}

pub(crate) fn execute(op: &VintageOpV1, ctx: &ExecCtx, state: &mut GameState) {
    match op {
        VintageOpV1::FlipCoinLoseSourceDamagesControllerV1 { damage } => {
            match state.flip_coin_v1(ctx.controller) {
                Ok(true) => {}
                Ok(false) => event::propose_and_commit(
                    state,
                    ProposedEvent::damage(
                        ctx.source,
                        Target::Player(ctx.controller),
                        i32::from(*damage),
                    ),
                ),
                Err(_) => halt(state, ctx.source),
            }
        }
        VintageOpV1::CovetedJewelChangesHandsV1 => {
            if crate::eternal_cards_v1::owned_draws_v1::draw_uninterrupted(
                state,
                ctx.controller.opponent(),
                3,
            ) {
                finish_coveted_jewel_transfer(ctx, state);
            }
        }
        VintageOpV1::CovetedJewelDrawCompletedV1 { ordinal } => {
            if *ordinal > 2 || !coveted_jewel_progress_matches(state, ctx, *ordinal) {
                halt(state, ctx.source);
            } else if *ordinal == 2 {
                state.coveted_jewel_draw_progress_v1 = None;
                finish_coveted_jewel_transfer(ctx, state);
            } else {
                state
                    .coveted_jewel_draw_progress_v1
                    .as_mut()
                    .unwrap()
                    .completed += 1;
            }
        }
        VintageOpV1::BindCounterCastSpellV1 => halt(state, ctx.source),
        VintageOpV1::CounterCastSpellV1 { spell } => {
            if let Err(crate::step_bound_v1::StopV1::Refused(_)) =
                crate::engine::counter_stack_item_by_id(state, *spell)
            {
                halt(state, ctx.source);
            }
        }
        VintageOpV1::UntapSourceV1 => {
            if let Some(source) = live_ability_source(ctx, state) {
                crate::engine::attempt_untap(state, source);
            }
        }
        VintageOpV1::SourceDamagesControllerIfTappedV1 { damage } => {
            if live_ability_source(ctx, state)
                .is_some_and(|source| state.objects.get(source).tapped)
            {
                event::propose_and_commit(
                    state,
                    ProposedEvent::damage(
                        ctx.source,
                        Target::Player(ctx.controller),
                        i32::from(*damage),
                    ),
                );
            }
        }
        VintageOpV1::ScheduleTurnSkipV1 => {
            let Some(vault) = live_ability_source(ctx, state) else {
                return;
            };
            let live = state.objects.get(vault);
            if !live.tapped || live.controller != ctx.controller {
                return;
            }
            let link = ObjectLinkV4 {
                object: vault,
                zone_change_count: live.zone_change_count,
            };
            let player = ctx.controller;
            let skips = &mut vintage_state(state).turn_skips;
            if !skips
                .iter()
                .any(|skip| skip.player == player && skip.vault == link)
            {
                skips.push(TurnSkipV1 {
                    player,
                    vault: link,
                });
            }
        }
        VintageOpV1::UntapAllCreaturesIfCompletedDungeonV1 => {
            let player = ctx.controller;
            if state.players[player.index()]
                .dungeon
                .completed_dungeons
                .is_empty()
            {
                return;
            }
            let creatures = state.players[player.index()]
                .battlefield
                .iter()
                .copied()
                .filter(|&object| {
                    let live = state.objects.get(object);
                    live.zone == Zone::Battlefield
                        && live.controller == player
                        && crate::engine::object_has_type(state, object, CardType::Creature)
                })
                .collect::<Vec<_>>();
            for creature in creatures {
                crate::engine::attempt_untap(state, creature);
            }
        }
        VintageOpV1::ProtectTargetFromCreaturesV1 => {
            let Some(Target::Object(object)) = ctx.targets.first().copied() else {
                return;
            };
            if !ctx.target_incarnation_matches(0, state)
                || state.objects.get(object).zone != Zone::Battlefield
            {
                return;
            }
            let link = ObjectLinkV4 {
                object,
                zone_change_count: state.objects.get(object).zone_change_count,
            };
            let turn = state.turn_key_v1();
            let protected = &mut vintage_state(state).protected_from_creatures;
            protected.retain(|(_, until)| *until == turn);
            if !protected.contains(&(link, turn)) {
                protected.push((link, turn));
            }
        }
        VintageOpV1::ParadoxicalOutcomeV1 => {
            let count = paradoxical_outcome_v1::return_targets(state, ctx)
                .arrivals
                .len();
            if count > 0 {
                crate::effect::execute(
                    &EffectOp::DrawCards {
                        player: PlayerRef::Controller,
                        count: u32::try_from(count).unwrap_or(u32::MAX),
                    },
                    ctx,
                    state,
                );
            }
        }
        VintageOpV1::ParadoxicalOutcomeDrawCompletedV1 { .. } => halt(state, ctx.source),
        VintageOpV1::KarnAnimateTargetV1 => {
            let Some(object) = legal_object_target(ctx, state) else {
                return;
            };
            let link = live_link(state, object);
            let controller = ctx.controller;
            let animated = &mut vintage_state(state).karn_animated;
            if !animated.contains(&(link, controller)) {
                animated.push((link, controller));
            }
        }
        VintageOpV1::TezzeretUntapTargetV1 => {
            let Some(object) = legal_object_target(ctx, state) else {
                return;
            };
            crate::engine::attempt_untap(state, object);
            if crate::engine::object_has_type(state, object, CardType::Artifact)
                && crate::engine::object_has_type(state, object, CardType::Creature)
                && event::add_plus_one_counters(state, object, ctx.controller, 1).is_err()
            {
                halt(state, ctx.source);
            }
        }
        VintageOpV1::TezzeretEmblemV1 => {
            let Some(source) = ctx.ability_source_contract else {
                halt(state, ctx.source);
                return;
            };
            let controller = ctx.controller;
            vintage_state(state)
                .tezzeret_emblems
                .push((controller, source));
        }
        VintageOpV1::TezzeretEmblemCountersV1 => {
            let Some(object) = legal_object_target(ctx, state) else {
                return;
            };
            if let Err(stop) = event::try_add_plus_one_counters(state, object, ctx.controller, 3) {
                if let Err(crossed) = stop.into_crossing_v1() {
                    crossed.settle_at(state, ctx.source);
                } else {
                    halt(state, ctx.source);
                }
                return;
            }
            if !crate::engine::object_has_type(state, object, CardType::Creature) {
                let link = live_link(state, object);
                let robot = crate::card_def::Subtype::Robot.stable_id();
                let ids = &mut state.objects.get_mut(object).v4.effective_subtype_ids;
                if let Err(position) = ids.binary_search(&robot) {
                    ids.insert(position, robot);
                }
                vintage_state(state).robots.push(link);
            }
        }
        VintageOpV1::SagaGainsAbilityV1 { level } => {
            let Some(saga) = live_ability_source(ctx, state) else {
                return;
            };
            let link = live_link(state, saga);
            let timestamp = crate::engine::next_timestamp(state);
            let vintage = vintage_state(state);
            let abilities = &mut vintage.saga_abilities;
            let grants = &mut vintage.saga_grant_timestamps.0;
            match abilities.iter_mut().find(|(host, _)| *host == link) {
                Some((_, gained)) => {
                    // Before adding the first timestamp to a legacy save,
                    // retain its earlier grants at the legacy timestamp.
                    if !grants.iter().any(|(host, _, _)| *host == link) {
                        for chapter in 1..=(*gained).min(2) {
                            grants.push((link, chapter, 0));
                        }
                    }
                    *gained = (*gained).max(*level);
                }
                None => abilities.push((link, *level)),
            }
            // The latest grant of a chapter's ability is the one that
            // applies last.
            match grants
                .iter_mut()
                .find(|(host, chapter, _)| *host == link && chapter == level)
            {
                Some((_, _, granted_at)) => *granted_at = timestamp,
                None => grants.push((link, *level, timestamp)),
            }
        }
        // A crossing entry stays latched; nothing follows it here.
        VintageOpV1::EnterIfStillOnStackV1 => {
            let _ = enter_battlefield(ctx, state);
        }
        VintageOpV1::LookAtOpponentHandV1 => {
            if look_at_peacekeeper_hand(state, ctx.controller).is_err() {
                halt(state, ctx.source);
            }
        }
        VintageOpV1::EnterNamingV1 { named } => {
            // A crossing entry ends the program: no naming record follows.
            if enter_battlefield(ctx, state).is_err() {
                return;
            }
            let Some(live) = state.objects.try_get(ctx.source) else {
                return;
            };
            if live.zone != Zone::Battlefield {
                return;
            }
            let link = live_link(state, ctx.source);
            vintage_state(state).chosen_names.push((link, *named));
        }
        VintageOpV1::RevealFromOpeningHandV1 => {
            let Some(contract) = ctx.ability_source_contract else {
                halt(state, ctx.source);
                return;
            };
            let in_hand = state.objects.try_get(contract.source).is_some_and(|live| {
                live.zone == Zone::Hand && live.zone_change_count == contract.zone_change_count
            });
            if !in_hand {
                return;
            }
            if reveal_chancellor_from_opening(state, contract).is_err() {
                halt(state, ctx.source);
            }
        }
        VintageOpV1::BindCounterUnlessPaysOneV1 => halt(state, ctx.source),
        VintageOpV1::PayOneOrCounterV1 { spell } => {
            let Some(player) = state
                .stack
                .iter()
                .find(|item| item.v4.stack_item_id == *spell)
                .map(|item| item.controller)
            else {
                return;
            };
            let one = crate::mana::Cost {
                pips: &[],
                generic: 1,
                x_count: 0,
            };
            match crate::mana::can_pay(&one, 0, player, state) {
                Some(plan) => {
                    crate::engine::pay_plan(state, player, &plan);
                }
                None => {
                    if let Err(crate::step_bound_v1::StopV1::Refused(_)) =
                        crate::engine::counter_stack_item_by_id(state, *spell)
                    {
                        halt(state, ctx.source);
                    }
                }
            }
        }
    }
}

/// Target 0, if it is an object still legal for the resolving ability.
fn legal_object_target(ctx: &ExecCtx, state: &GameState) -> Option<ObjectId> {
    let Some(Target::Object(object)) = ctx.targets.first().copied() else {
        return None;
    };
    (ctx.target_incarnation_matches(0, state)
        && state.objects.get(object).zone == Zone::Battlefield)
        .then_some(object)
}

fn live_link(state: &GameState, object: ObjectId) -> ObjectLinkV4 {
    ObjectLinkV4 {
        object,
        zone_change_count: state.objects.get(object).zone_change_count,
    }
}

/// The resolving permanent spell enters the battlefield, if it is still on
/// the stack.
fn enter_battlefield(ctx: &ExecCtx, state: &mut GameState) -> crate::step_bound_v1::ChargeV1 {
    if state
        .objects
        .try_get(ctx.source)
        .is_some_and(|live| live.zone == Zone::Stack)
    {
        crate::effect::try_execute_v1(
            &EffectOp::MoveObject {
                object: crate::effect::ObjectRef::ThisSource,
                to_zone: Zone::Battlefield,
            },
            ctx,
            state,
        )?;
    }
    Ok(())
}

/// This catalog key is neither the creature's name nor a concealment marker.
pub(crate) const ANONYMOUS_METAMORPH: &str = "Nameless Metamorph Copy";

/// The artifact exception belongs to Metamorph's copiable values. Carry it
/// on the form itself so subsequent ordinary token copies keep it too.
pub(crate) fn anonymous_metamorph_is_exact(card_def: u16) -> bool {
    CARD_DEFS[usize::from(card_def)].name == ANONYMOUS_METAMORPH
        && crate::self_reflection_v1::has_anonymous_creature_values(
            card_def,
            &[CardType::Artifact, CardType::Creature],
        )
}

/// What Metamorph copies of a face-down permanent (CR 707.2, 708.2a): the
/// form without a name, never the hidden card. Without that form in the
/// catalog, the game stops for the returned reason.
pub(crate) fn anonymous_metamorph_def() -> Result<u16, crate::engine::UnsupportedMechanic> {
    use crate::engine::UnsupportedMechanic;
    let def = crate::card_def::card_id_by_name(ANONYMOUS_METAMORPH)
        .ok_or(UnsupportedMechanic::AnonymousMetamorphOutsideCatalogV1)?;
    if !anonymous_metamorph_is_exact(def) {
        return Err(UnsupportedMechanic::InvalidEffectContinuation);
    }
    Ok(def)
}

/// Recover the base printing for Bargain's token consistency check. The
/// anonymous form can cover a permanent copy, Absorbing Man, or a temporary
/// Saheeli copy. Read the innermost layer for this incarnation first.
pub(crate) fn anonymous_copy_is_token(state: &GameState, object: ObjectId) -> bool {
    let Some(eternal) = &state.eternal_v1 else {
        return true;
    };
    let host = live_link(state, object);
    let original = eternal
        .vintage
        .copies
        .iter()
        .find(|copy| copy.host == host)
        .map(|copy| copy.card_def)
        .or_else(|| {
            eternal
                .c8b
                .permanent_copies
                .iter()
                .find(|copy| copy.host == host)
                .map(|copy| copy.card_def)
        })
        .or_else(|| crate::copy_order_v1::lowest_printing(state, host))
        .or_else(|| {
            eternal
                .c8c
                .absorbing_copies
                .iter()
                .find(|copy| copy.host == host)
                .map(|copy| copy.orig_card_def)
        })
        .or_else(|| {
            eternal
                .c8b
                .saheeli_copies
                .iter()
                .find(|copy| copy.host == host)
                .map(|copy| copy.card_def)
        });
    let Some(printing) = original else {
        // An ordinary token of the anonymous form has no copy overlay.
        return true;
    };
    if CARD_DEFS
        .get(usize::from(printing))
        .is_none_or(|def| def.is_token)
    {
        return true;
    }
    // A created token can itself have a nontoken printing, e.g. the
    // artifact copy left by Vaultborn Tyrant under Saheeli's -2.
    let owner = state.objects.get(object).owner;
    host.zone_change_count == 0 && state.engine.event_history.iter().any(|event| {
        matches!(event, CommittedEvent::CreateToken { object: created, token_def, controller, .. }
            if *created == object && *token_def == printing && *controller == owner)
    })
}

/// CR 707.2 and 708.2. Stage just the public copiable values so that entry
/// observers never see the hidden printing. The original stays face down.
fn enter_anonymous_metamorph(state: &mut GameState, ctx: &ExecCtx) {
    let def = match anonymous_metamorph_def() {
        Ok(def) => def,
        Err(mechanic) => {
            state.engine.halted = Some((mechanic, ctx.source));
            return;
        }
    };
    if state.objects.get(ctx.source).zone != Zone::Stack {
        halt(state, ctx.source);
        return;
    }
    // Keep the one-shot entry instruction and its move in one transaction.
    // An overrun carries its charge back without publishing a pending copy.
    let result = crate::step_bound_v1::staged_transaction_v1(state, |staged| {
        let pending = (live_link(staged, ctx.source), def);
        let c7a = &mut staged.eternal_v1.get_or_insert_with(Default::default).c7a;
        if c7a.pending_metamorph_copy.is_some() || c7a.pending_lifelink_entry.is_some() {
            return Err("another Metamorph entry is pending".into());
        }
        c7a.pending_metamorph_copy = Some(pending);
        enter_battlefield(ctx, staged)?;
        // A replacement can divert the entry before the hook runs.
        if let Some(eternal) = staged.eternal_v1.as_mut() {
            if eternal.c7a.pending_metamorph_copy == Some(pending) {
                eternal.c7a.pending_metamorph_copy = None;
            }
        }
        Ok(())
    });
    if let Err(crate::step_bound_v1::StopV1::Refused(_)) = result {
        halt(state, ctx.source);
    }
}

/// Phyrexian Metamorph: "You may have this creature enter as a copy of any
/// artifact or creature on the battlefield, except it's an artifact in
/// addition to its other types." The resolving spell enters, then takes
/// the copied definition, name, colors and subtypes until it leaves.
pub(crate) fn enter_as_copy(
    state: &mut GameState,
    ctx: &ExecCtx,
    copied: crate::effect::EffectObjectBinding,
) {
    let Some(original) = state.objects.try_get(copied.object) else {
        return;
    };
    if original.zone != copied.expected_zone
        || original.zone_change_count != copied.expected_zone_change_count
    {
        return;
    }
    if original.v4.face_down_v1.is_some() {
        enter_anonymous_metamorph(state, ctx);
        return;
    }
    let copied_def = original.card_def;
    #[cfg(feature = "popular-202612-fixtures")]
    let creature_grant = crate::copy_entry_v1::creature_grant(state, copied.object);
    let copied_prototyped =
        crate::eternal_pauper_pf2c_v1::is_prototyped_permanent(state, copied.object);
    let copied_haste = crate::copy_entry_v1::copiable_haste(state, copied.object);
    use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1;
    match MetamorphCopyV1::capture(state, ctx, copied) {
        Ok(Some(copy)) => {
            if crate::linked_aura_operation_v1::stage_metamorph_mage_copy(state, copy).is_err() {
                halt(state, ctx.source);
                return;
            }
            // A crossing entry stays latched; nothing follows it here.
            let _ = enter_battlefield(ctx, state);
            return;
        }
        Ok(None) => {}
        Err(_) => {
            halt(state, ctx.source);
            return;
        }
    }
    // The colors of mana spent to cast the Metamorph, read while it is still
    // the spell (0 when it was not cast), for a copied sunburst.
    let colors_spent = crate::eternal_lurrus_v1::colors_spent_on(state, ctx.source);
    // A crossing entry ends the program: no copy record follows.
    if enter_battlefield(ctx, state).is_err() {
        return;
    }
    let host = ctx.source;
    if state.objects.get(host).zone != Zone::Battlefield {
        return;
    }
    let link = live_link(state, host);
    let live = state.objects.get_mut(host);
    let record = CopyV1 {
        host: link,
        physical_face: PhysicalFaceV1::default(),
        card_def: live.card_def,
        name: std::mem::take(&mut live.name),
        color_mask: live.v4.effective_color_mask,
        subtype_ids: std::mem::take(&mut live.v4.effective_subtype_ids),
    };
    let base = crate::state::ObjectStateV4::from_card_def(copied_def);
    live.card_def = copied_def;
    live.name = CARD_DEFS[copied_def as usize].object_name.into();
    live.v4.effective_color_mask = base.effective_color_mask;
    live.v4.effective_subtype_ids = base.effective_subtype_ids;
    crate::eternal_cube_c8b_v1::show_copied_ward(live);
    let own_def = record.card_def;
    vintage_state(state).copies.push(record);
    #[cfg(feature = "popular-202612-fixtures")]
    creature_grant.install_on_copy(state, host);
    if copied_prototyped {
        crate::eternal_pauper_pf2c_v1::note_prototyped_entry(state, host);
    }
    if copied_haste {
        crate::eternal_cube_c8b_v1::note_copied_haste(state, host);
    }
    crate::standard_cards_v1::note_copied_definitions(
        state,
        host,
        link.zone_change_count,
        &[own_def, copied_def],
    );
    // A copy of a permanent that enters tapped enters tapped.
    if CARD_DEFS[copied_def as usize].enters_battlefield_tapped {
        state.objects.get_mut(host).tapped = true;
    }
    // A copy of a sunburst artifact has sunburst as it enters (702.44a), so it
    // gets a charge counter for each color of mana spent to cast it.
    match CARD_DEFS[copied_def as usize].name {
        "Engineered Explosives" => {
            crate::eternal_sideboard_s1b_v1::explosives_entered(state, link, colors_spent);
        }
        crate::eternal_cube_c2c_v1::PENTAD_PRISM => {
            state.objects.get_mut(host).counters.charge = i32::from(colors_spent);
        }
        _ => {}
    }
    // A copy of a Saga enters with its lore counter (715.3a), which the entry
    // could not give it while it still had the Metamorph's definition
    // (Summon: Bahamut, wave S1q).
    if CARD_DEFS[copied_def as usize].saga.is_some()
        && crate::trigger::saga_has_chapter_abilities(state, host)
        && crate::event::add_lore_counters(state, host, 1).is_err()
    {
        halt(state, ctx.source);
    }
}

pub(crate) fn paid_metamorph_copy_is_suppressed(state: &GameState, ctx: &ExecCtx) -> bool {
    cfg!(feature = "eternal-fixtures")
        && ctx.stack_item_id.is_some()
        && state.objects.try_get(ctx.source).is_some_and(|source| {
            source.zone == Zone::Stack
                && source.controller == ctx.controller
                && source.spell_copy_origin.is_none()
                && source.v4.face_down_v1.is_none()
                && source
                    .v4
                    .spell_cast_origin
                    .is_some_and(|origin| origin.finalized_method.is_some())
                && CARD_DEFS[usize::from(source.card_def)].name == "Phyrexian Metamorph"
        })
        && crate::eternal_legacy_e7a_v1::active_dress_down_timestamp(state, Some(ctx.source))
            .is_some()
}

/// Applies Phyrexian Metamorph's as-enters copy modification during entry
/// initialization (`apply_entry_counters`), before entry observers, copied
/// entry counters, and ETB triggers run. Used when an effect such as
/// Metamorphosis Fanatic returns Metamorph to the battlefield.
pub(crate) fn apply_metamorph_entry_copy(state: &mut GameState, host: ObjectId, copied_def: u16) {
    if state
        .objects
        .try_get(host)
        .is_none_or(|live| live.zone != Zone::Battlefield)
    {
        return;
    }
    let link = live_link(state, host);
    let live = state.objects.get_mut(host);
    let record = CopyV1 {
        host: link,
        physical_face: PhysicalFaceV1::default(),
        card_def: live.card_def,
        name: std::mem::take(&mut live.name),
        color_mask: live.v4.effective_color_mask,
        subtype_ids: std::mem::take(&mut live.v4.effective_subtype_ids),
    };
    let base = crate::state::ObjectStateV4::from_card_def(copied_def);
    live.card_def = copied_def;
    live.name = CARD_DEFS[copied_def as usize].object_name.into();
    live.v4.effective_color_mask = base.effective_color_mask;
    live.v4.effective_subtype_ids = base.effective_subtype_ids;
    crate::eternal_cube_c8b_v1::show_copied_ward(live);
    let own_def = record.card_def;
    vintage_state(state).copies.push(record);
    crate::standard_cards_v1::note_copied_definitions(
        state,
        host,
        link.zone_change_count,
        &[own_def, copied_def],
    );
    if CARD_DEFS[copied_def as usize].enters_battlefield_tapped {
        state.objects.get_mut(host).tapped = true;
    }
}

/// Retain Metamorph's physical printing before any entry observer sees the
/// copied Mage. The existing copy marker also supplies the artifact type.
pub(crate) fn retain_mage_copy_on_entry(
    state: &mut GameState,
    copy: &crate::eternal_sideboard_s1b_v1::meddling_mage_entry::MetamorphCopyV1,
    physical_face: u8,
) {
    let object = copy.physical.source;
    let host = live_link(state, object);
    let card_def = copy.physical.card_def;
    let physical = crate::state::ObjectStateV4::from_card_def(card_def);
    // Token status is not copiable (CR 707.2). Zone initialization ordinarily
    // sets it from the card definition, which may be a token blueprint here.
    state.objects.get_mut(object).v4.is_token = false;
    #[cfg(feature = "popular-202612-fixtures")]
    if copy.physical.zone == Zone::Stack {
        crate::copy_entry_v1::creature_grant(state, copy.copied.source)
            .install_on_copy(state, object);
    }
    if copy.physical.zone == Zone::Stack
        && crate::copy_entry_v1::copiable_haste(state, copy.copied.source)
    {
        crate::eternal_cube_c8b_v1::note_copied_haste(state, object);
    }
    if let Some(answer) = copy.entry_answer {
        crate::copy_entry_v1::install_answer(state, host, answer);
    }
    if let Some(values) = &copy.values {
        crate::eternal_cube_c8b_v1::apply_copied_characteristics(
            state,
            object,
            values.card_def,
            values.face_index,
            values.mods.clone(),
        );
        if values.prototyped {
            crate::eternal_pauper_pf2c_v1::note_prototyped_entry(state, object);
        }
        let live = state.objects.get_mut(object);
        live.v4.copied_end_step_sacrifices_v1 = values.copied_end_step_sacrifices_v1;
        live.v4.copied_nightmare_v1 = values.copied_nightmare_v1;
        if values.copied_nightmare_v1 {
            let types = &mut live.v4.effective_subtype_ids;
            types.push(crate::card_def::Subtype::Nightmare.stable_id());
            types.sort_unstable();
            types.dedup();
        }
    }
    vintage_state(state).copies.push(CopyV1 {
        host,
        physical_face: PhysicalFaceV1(physical_face),
        card_def,
        name: CARD_DEFS[usize::from(card_def)].object_name.into(),
        color_mask: physical.effective_color_mask,
        subtype_ids: physical.effective_subtype_ids,
    });
    crate::standard_cards_v1::note_copied_definitions(
        state,
        object,
        host.zone_change_count,
        &[card_def, copy.copied.card_def],
    );
}

fn active_copy_index(state: &GameState, object: ObjectId) -> Option<usize> {
    let live = state.objects.try_get(object)?;
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    state
        .eternal_v1
        .as_ref()?
        .vintage
        .copies
        .iter()
        .position(|copy| copy.host == link)
}

/// Whether `object` is a battlefield permanent that entered as a copy.
pub(crate) fn active_copy(state: &GameState, object: ObjectId) -> bool {
    active_copy_index(state, object).is_some()
}

/// Whether `object` is an artifact because it entered as Phyrexian
/// Metamorph's copy, and no newer copy covers that.
pub(crate) fn adds_artifact(state: &GameState, object: ObjectId) -> bool {
    active_copy(state, object) && !crate::copy_order_v1::covers_entry_copy(state, object)
}

/// A copy leaving the battlefield stops being a copy first, so it arrives
/// in its new zone as its own card.
pub(crate) fn end_copy_before_departure(state: &mut GameState, object: ObjectId) {
    let Some(index) = active_copy_index(state, object) else {
        return;
    };
    let record = vintage_state(state).copies.remove(index);
    let live = state.objects.get_mut(object);
    live.card_def = record.card_def;
    live.v4.face_index = record.physical_face.0;
    live.name = record.name;
    live.v4.effective_color_mask = record.color_mask;
    live.v4.effective_subtype_ids = record.subtype_ids;
}

/// Card-type changes from this module: Karn's and the Tezzeret emblem's
/// animated artifacts are creatures, and copies and Robots are artifacts.
pub(crate) fn has_type_override(
    state: &GameState,
    object: ObjectId,
    card_type: CardType,
) -> Option<bool> {
    // Oko's Elks and The Fantasticar (wave E5a).
    if let Some(answer) =
        crate::eternal_e5a_v1::statics::has_type_override(state, object, card_type)
    {
        return Some(answer);
    }
    // CR 613.4 / 613.7 / 702.151b: Karn and Tezzeret Robot animation effects
    // apply after Reconfigure's attached noncreature static ability so an
    // animated attached Lion Sash (or copy) becomes a creature and detaches
    // via CR 704.5n. Keep CardType::Artifact in the later match below so
    // later type-setting effects such as Lurking Skirge still override it.
    if card_type == CardType::Creature {
        if let Some(eternal) = state.eternal_v1.as_ref() {
            let vintage = &eternal.vintage;
            if (!vintage.karn_animated.is_empty() || !vintage.robots.is_empty())
                && state
                    .objects
                    .try_get(object)
                    .is_some_and(|live| live.zone == Zone::Battlefield)
            {
                let live = state.objects.get(object);
                let link = ObjectLinkV4 {
                    object,
                    zone_change_count: live.zone_change_count,
                };
                if vintage.karn_animated.iter().any(|(host, _)| *host == link)
                    || vintage.robots.contains(&link)
                {
                    return Some(true);
                }
            }
        }
    }
    // Lion Sash isn't a creature while attached (wave E8a).
    if let Some(answer) =
        crate::eternal_legacy_e8a_v1::statics::has_type_override(state, object, card_type)
    {
        return Some(answer);
    }
    // Opalescence's enchantment creatures (Premodern wave P1b).
    if let Some(answer) =
        crate::eternal_premodern_p1b_v1::statics::has_type_override(state, object, card_type)
    {
        return Some(answer);
    }
    // Lurking Skirge's Phyrexian Imp, no longer an enchantment (Premodern
    // wave P3f).
    if let Some(answer) =
        crate::eternal_premodern_p3f_v1::has_type_override(state, object, card_type)
    {
        return Some(answer);
    }
    let eternal = state.eternal_v1.as_ref()?;
    let vintage = &eternal.vintage;
    if vintage.karn_animated.is_empty() && vintage.robots.is_empty() && vintage.copies.is_empty() {
        return None;
    }
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield {
        return None;
    }
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    let animated = vintage.karn_animated.iter().any(|(host, _)| *host == link)
        || vintage.robots.contains(&link);
    match card_type {
        CardType::Creature if animated => Some(true),
        CardType::Artifact if animated || adds_artifact(state, object) => Some(true),
        _ => None,
    }
}

/// Base power and toughness from this module: Karn's animated artifacts
/// have their mana value, the Tezzeret emblem's Robots are 0/0.
pub(crate) fn characteristic_defining_power(state: &GameState, object: ObjectId) -> Option<i32> {
    let vintage = &state.eternal_v1.as_ref()?.vintage;
    let live = state.objects.try_get(object)?;
    if live.zone != Zone::Battlefield {
        return None;
    }
    let link = ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    if vintage.karn_animated.iter().any(|(host, _)| *host == link) {
        return Some(i32::from(crate::engine::object_mana_value(state, object)));
    }
    vintage.robots.contains(&link).then_some(0)
}

/// The beginning of `player`'s turn ends Karn's animations they created.
pub(crate) fn begin_turn(state: &mut GameState, player: PlayerId) {
    if let Some(eternal) = state.eternal_v1.as_mut() {
        eternal
            .vintage
            .karn_animated
            .retain(|(_, controller)| *controller != player);
        // Seasoned Dungeoneer's protection lasts until end of turn. Its
        // records carry the turn key, which both turns of a round share, so
        // a new turn ends them all.
        eternal.vintage.protected_from_creatures.clear();
    }
}

// Each chapter grants its own ability to this incarnation. A maximum of
// II alone says nothing about whether chapter I was countered. Only saves
// without any timestamps for this host used the old cumulative convention.
fn saga_grant_timestamp(state: &GameState, link: ObjectLinkV4, level: u8) -> Option<u64> {
    let vintage = &state.eternal_v1.as_ref()?.vintage;
    let mut has_records = false;
    for &(host, chapter, timestamp) in &vintage.saga_grant_timestamps.0 {
        if host == link {
            if chapter == level {
                return Some(timestamp);
            }
            has_records = true;
        }
    }
    (!has_records
        && vintage
            .saga_abilities
            .iter()
            .any(|&(host, max)| host == link && max >= level))
    .then_some(0)
}

/// A copy change or a basic land-type setter (305.7) leaves the grant
/// intact. A later removal of all abilities can still suppress it (613.7).
fn saga_grant_applies(state: &GameState, object: ObjectId, level: u8) -> bool {
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    live.zone == Zone::Battlefield
        && live.v4.face_down_v1.is_none()
        && saga_grant_timestamp(state, live_link(state, object), level).is_some_and(|timestamp| {
            crate::continuous_characteristics_v1::grant_survives_land_type_setters(
                state, object, timestamp,
            )
        })
}

pub(crate) fn has_saga_mana(state: &GameState, object: ObjectId) -> bool {
    saga_grant_applies(state, object, 1)
}

/// Saga's definition already supplies the ordinary tap when its text is
/// active. A renamed host, or a Saga under a setter, needs the grant itself.
pub(crate) fn saga_granted_mana_colors(state: &GameState, object: ObjectId) -> Vec<ManaColor> {
    if !has_saga_mana(state, object)
        || (CARD_DEFS[usize::from(state.objects.get(object).card_def)].name == URZAS_SAGA
            && crate::continuous_characteristics_v1::printed_abilities_active(state, object))
    {
        return Vec::new();
    }
    vec![ManaColor::C]
}

#[cfg(feature = "eternal-fixtures")]
pub(crate) const SAGA_MANA_INDEX: u8 = 251;
#[cfg(feature = "eternal-fixtures")]
pub(crate) const SAGA_CONSTRUCT_INDEX: u8 = 252;

pub(crate) fn has_saga_construct(state: &GameState, object: ObjectId) -> bool {
    saga_grant_applies(state, object, 2)
}

#[cfg(feature = "eternal-fixtures")]
fn construct_ability() -> Option<crate::card_def::ActivatedAbilityDef> {
    let saga = crate::card_def::card_id_by_name(URZAS_SAGA)?;
    CARD_DEFS
        .get(usize::from(saga))?
        .activated_abilities
        .first()
        .copied()
}

/// A renamed host has its own printed slots and can also have Stage's
/// retained copy action immediately after them.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn renamed_saga_construct(
    state: &GameState,
    object: ObjectId,
) -> Option<crate::card_def::ActivatedAbilityDef> {
    if !has_saga_construct(state, object)
        || CARD_DEFS[usize::from(state.objects.get(object).card_def)].name == URZAS_SAGA
    {
        return None;
    }
    construct_ability()
}

/// The source may have copied another land or left play after activation.
/// Use its frozen definition and the chapter record for that incarnation.
#[cfg(feature = "eternal-fixtures")]
pub(crate) fn saga_construct_on_stack(
    state: &GameState,
    host: AbilitySourceContractV4,
) -> Option<crate::card_def::ActivatedAbilityDef> {
    if host.zone != Zone::Battlefield
        || CARD_DEFS.get(usize::from(host.card_def))?.name == URZAS_SAGA
    {
        return None;
    }
    let link = ObjectLinkV4 {
        object: host.source,
        zone_change_count: host.zone_change_count,
    };
    saga_grant_timestamp(state, link, 2)?;
    construct_ability()
}

/// Whether printed activated ability `ability_index` of `source` is one an
/// Urza's Saga chapter granted and that still applies while its printed
/// abilities are removed: chapter II's Construct ability.
pub(crate) fn granted_activated_ability(
    state: &GameState,
    source: ObjectId,
    name: &str,
    ability_index: usize,
) -> bool {
    name == URZAS_SAGA && ability_index == 0 && has_saga_construct(state, source)
}

/// Mana abilities this module gates: Urza's Saga has "{T}: Add {C}" once
/// chapter I gave it, Witch Enchanter's {W} belongs to its land face.
pub(crate) fn mana_abilities_active(
    state: &GameState,
    object: ObjectId,
    name: &str,
) -> Option<bool> {
    match name {
        URZAS_SAGA => Some(has_saga_mana(state, object)),
        WITCH_ENCHANTER => Some(state.objects.get(object).v4.face_index == 1),
        _ => crate::eternal_lurrus_v1::mana_abilities_active(state, object, name),
    }
}

/// Activated abilities this module gates: Urza's Saga's Construct ability
/// exists once chapter II gave it.
pub(crate) fn activation_allowed(
    state: &GameState,
    source: ObjectId,
    name: &str,
    ability_index: usize,
) -> bool {
    (name != URZAS_SAGA || has_saga_construct(state, source))
        && crate::eternal_pauper_e6a_v1::activation_allowed(state, source, name, ability_index)
        && crate::eternal_e5a_v1::statics::activation_allowed(state, source, name)
        && crate::eternal_vintage_e7b_v1::statics::activation_allowed(state, source, name)
        && crate::eternal_pauper_e8b_v1::activation_allowed(state, name, ability_index)
        && crate::eternal_legacy_e8a_v1::statics::activation_allowed(
            state,
            source,
            name,
            ability_index,
        )
        && crate::eternal_legacy_e9a_v1::statics::activation_allowed(
            state,
            source,
            name,
            ability_index,
        )
        && crate::eternal_premodern_p1b_v1::statics::activation_allowed(
            state,
            source,
            name,
            ability_index,
        )
        && crate::eternal_premodern_p2a_v1::statics::activation_allowed(
            state,
            source,
            name,
            ability_index,
        )
        && crate::eternal_premodern_p2c_v1::statics::activation_allowed(
            state,
            source,
            name,
            ability_index,
        )
        && crate::eternal_cube_c2b_v1::activation_allowed(state, source, name, ability_index)
        && crate::eternal_sideboard_s1q_v1::activation_allowed(state, source, name, ability_index)
        && crate::eternal_cube_c5c_v1::activation_allowed(state, source, name, ability_index)
        && crate::eternal_cube_c7c_v1::activation_allowed(state, source, name)
        && crate::eternal_cube_c9a_v1::activation_allowed(state, source, name, ability_index)
}

/// Anointed Peacekeeper: definitions named by a Peacekeeper whose printed
/// abilities apply, with that Peacekeeper's controller.
fn chosen_names(state: &GameState) -> Vec<(u16, PlayerId)> {
    let Some(eternal) = state.eternal_v1.as_ref() else {
        return Vec::new();
    };
    eternal
        .vintage
        .chosen_names
        .iter()
        .filter(|(host, _)| {
            state.objects.try_get(host.object).is_some_and(|live| {
                live.zone_change_count == host.zone_change_count
                    && active_named(state, host.object, ANOINTED_PEACEKEEPER)
            })
        })
        .map(|(host, named)| (*named, state.objects.get(host.object).controller))
        .collect()
}

/// "Spells your opponents cast with the chosen name cost {2} more to cast."
/// The generic increase for `player` casting a spell named `name`.
pub(crate) fn spell_tax(state: &GameState, name: &str, player: PlayerId) -> u32 {
    chosen_names(state)
        .into_iter()
        .filter(|(named, controller)| {
            *controller != player && CARD_DEFS[usize::from(*named)].object_name == name
        })
        .map(|_| 2)
        .sum()
}

/// "Activated abilities of sources with the chosen name cost {2} more to
/// activate unless they're mana abilities."
pub(crate) fn activation_tax(state: &GameState, source: ObjectId) -> u8 {
    let names = chosen_names(state);
    if names.is_empty() {
        return 0;
    }
    let source_name = crate::engine::effective_name(state, source);
    let count = names
        .into_iter()
        .filter(|(named, _)| CARD_DEFS[usize::from(*named)].object_name == source_name)
        .count();
    u8::try_from(count.saturating_mul(2)).unwrap_or(u8::MAX)
}

/// Every name a player may choose: each executable nontoken definition's
/// name once, grouped by first letter for a two-step choice.
pub fn nameable_definitions() -> &'static [Vec<u16>] {
    static TABLE: std::sync::OnceLock<Vec<Vec<u16>>> = std::sync::OnceLock::new();
    TABLE.get_or_init(|| {
        let mut seen: Vec<&str> = Vec::new();
        let mut groups: Vec<(char, Vec<u16>)> = Vec::new();
        for (index, def) in CARD_DEFS.iter().enumerate() {
            if def.is_token || !def.is_executable() || seen.contains(&def.object_name) {
                continue;
            }
            let Ok(id) = u16::try_from(index) else {
                continue;
            };
            seen.push(def.object_name);
            let letter = def
                .object_name
                .chars()
                .next()
                .map_or(' ', |letter| letter.to_ascii_uppercase());
            match groups.iter_mut().find(|(group, _)| *group == letter) {
                Some((_, ids)) => ids.push(id),
                None => groups.push((letter, vec![id])),
            }
        }
        groups.sort_by_key(|(letter, _)| *letter);
        groups.into_iter().map(|(_, ids)| ids).collect()
    })
}

pub(crate) fn look_at_peacekeeper_hand(
    state: &mut GameState,
    viewer: PlayerId,
) -> Result<(), String> {
    let opponent = viewer.opponent();
    for card in state.players[opponent.index()].hand.clone() {
        // spellbench-reviewed-look: the card rules let a player look at the other hand.
        state.reveal_distinct_hand_card(viewer, opponent, card)?;
    }
    Ok(())
}

/// Anointed Peacekeeper: "As this creature enters, look at an opponent's
/// hand, then choose any card name." The name is chosen by first letter,
/// then from the names with that letter.
pub fn anointed_peacekeeper() -> EffectOp {
    EffectOp::Sequence(vec![
        vintage(VintageOpV1::LookAtOpponentHandV1),
        EffectOp::Choice {
            controller: PlayerRef::Controller,
            options: nameable_definitions()
                .iter()
                .map(|ids| EffectOp::Choice {
                    controller: PlayerRef::Controller,
                    options: ids
                        .iter()
                        .map(|&named| vintage(VintageOpV1::EnterNamingV1 { named }))
                        .collect(),
                })
                .collect(),
        },
    ])
}

/// Phyrexian Metamorph's resolution: choose up to one artifact or creature
/// on the battlefield to copy, then enter.
pub fn phyrexian_metamorph() -> EffectOp {
    EffectOp::Sequence(vec![
        EffectOp::SelectObjectsV1 {
            rule: metamorph_copy_rule(),
        },
        vintage(VintageOpV1::EnterIfStillOnStackV1),
    ])
}

pub(crate) fn metamorph_copy_rule() -> crate::effect::ObjectSelectionRuleV1 {
    crate::effect::ObjectSelectionRuleV1 {
        player: PlayerRef::Controller,
        zone: Zone::Battlefield,
        any_player: true,
        filter: crate::effect::ObjectSelectionFilterV1::ArtifactOrCreatureV1,
        min: 0,
        max: 1,
        action: crate::effect::ObjectSelectionActionV1::EnterAsCopyV1,
    }
}

/// Karn, the Great Creator's +1.
pub fn karn_plus_one() -> EffectOp {
    vintage(VintageOpV1::KarnAnimateTargetV1)
}

/// Karn, the Great Creator's -2: "You may reveal an artifact card you own
/// from outside the game or choose a face-up artifact card you own in
/// exile. Put that card into your hand." `eternal_outside_game_v1` offers
/// the exile choice and, in a best-of-three game, the artifact cards outside
/// the game.
pub fn karn_minus_two() -> EffectOp {
    crate::eternal_outside_game_v1::karn_wish()
}

/// Tezzeret, Cruel Captain's 0.
pub fn tezzeret_zero() -> EffectOp {
    vintage(VintageOpV1::TezzeretUntapTargetV1)
}

/// Tezzeret, Cruel Captain's -3: "Search your library for an artifact card
/// with mana value 1 or less, reveal it, put it into your hand, then
/// shuffle."
pub fn tezzeret_minus_three() -> EffectOp {
    EffectOp::SearchLibraryToHand {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::ArtifactManaValueAtMostV1(1),
    }
}

/// Tezzeret, Cruel Captain's -7.
pub fn tezzeret_minus_seven() -> EffectOp {
    vintage(VintageOpV1::TezzeretEmblemV1)
}

/// Urza's Saga, chapter I: 'This Saga gains "{T}: Add {C}."'
pub fn urzas_saga_one() -> EffectOp {
    vintage(VintageOpV1::SagaGainsAbilityV1 { level: 1 })
}

/// Urza's Saga, chapter II: the Saga gains its Construct ability.
pub fn urzas_saga_two() -> EffectOp {
    vintage(VintageOpV1::SagaGainsAbilityV1 { level: 2 })
}

/// Urza's Saga, chapter III: "Search your library for an artifact card with
/// mana cost {0} or {1}, put it onto the battlefield, then shuffle."
pub fn urzas_saga_three() -> EffectOp {
    EffectOp::SearchLibraryCardsToDestination {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::ArtifactManaCostZeroOrOneV1,
        max_targets: 1,
        destination: crate::effect::LibrarySearchDestinationV1::Battlefield { tapped: false },
    }
}

fn cast_mana(state: &GameState, spell: ObjectId) -> Option<CastManaV1> {
    let live = state.objects.try_get(spell)?;
    state.eternal_v1.as_ref().and_then(|eternal| {
        eternal.vintage.cast_mana.iter().copied().find(|record| {
            record.spell.object == spell && record.spell.zone_change_count == live.zone_change_count
        })
    })
}

pub(crate) fn trigger_matches(
    condition: VintageTriggerV1,
    events: &[CommittedEvent],
    index: usize,
    source: ObjectId,
    state: &GameState,
) -> bool {
    let controller = state.objects.get(source).controller;
    match condition {
        VintageTriggerV1::SpellCastWithoutManaV1
        | VintageTriggerV1::SpellCastWithoutColoredManaV1 => {
            let CommittedEvent::SpellCast { spell, .. } = events[index] else {
                return false;
            };
            let record = cast_mana(state, spell);
            if condition == VintageTriggerV1::SpellCastWithoutManaV1 {
                record.is_none_or(|record| record.total == 0)
            } else {
                record.is_none_or(|record| !record.colored)
            }
        }
        VintageTriggerV1::OpponentUpkeepV1 => {
            matches!(events[index], CommittedEvent::UpkeepBegan { player } if player != controller)
        }
        VintageTriggerV1::EndStepBeforeYourTurnWhileTappedV1 => false,
        VintageTriggerV1::ControlledArtifactEntersV1 => {
            let entered = match events[index] {
                CommittedEvent::ZoneChange {
                    object,
                    to: Zone::Battlefield,
                    ..
                }
                | CommittedEvent::CreateToken { object, .. } => object,
                _ => return false,
            };
            state.objects.try_get(entered).is_some_and(|live| {
                live.zone == Zone::Battlefield
                    && live.controller == controller
                    && crate::engine::object_has_type(state, entered, CardType::Artifact)
            })
        }
    }
}

/// Records the mana spent to cast `spell` (before its cast triggers).
pub(crate) fn note_cast_mana(state: &mut GameState, spell: ObjectId, total: u16, colored: bool) {
    let link = ObjectLinkV4 {
        object: spell,
        zone_change_count: state.objects.get(spell).zone_change_count,
    };
    let on_stack = state
        .stack
        .iter()
        .map(|item| item.source)
        .collect::<Vec<_>>();
    let records = &mut vintage_state(state).cast_mana;
    records
        .retain(|record| record.spell.object != spell && on_stack.contains(&record.spell.object));
    records.push(CastManaV1 {
        spell: link,
        total,
        colored,
    });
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

fn queue_trigger(state: &mut GameState, source: ObjectId, op: VintageOpV1) {
    let contract = AbilitySourceContractV4::capture(state, source);
    vintage_state(state).queued_triggers.push(QueuedTriggerV1 {
        source: contract,
        controller: contract.controller,
        op,
    });
}

/// Coveted Jewel: "Whenever one or more creatures an opponent controls
/// attack you and aren't blocked". Called once blockers are declared.
pub(crate) fn note_blockers_declared(state: &mut GameState) {
    let attacker_controller = state.active_player;
    let defender = attacker_controller.opponent();
    let unblocked_attack = state.engine.combat.attackers.iter().any(|&attacker| {
        state.objects.try_get(attacker).is_some_and(|live| {
            live.zone == Zone::Battlefield && live.controller == attacker_controller
        }) && crate::attack_target_v1::damage_recipient(state, attacker)
            == Some((Target::Player(defender), None))
            && !state
                .engine
                .combat
                .blocked_by
                .iter()
                .any(|(blocked, blockers)| *blocked == attacker && !blockers.is_empty())
    });
    if !unblocked_attack {
        return;
    }
    let jewels = active_permanents(state, COVETED_JEWEL, Some(defender)).collect::<Vec<_>>();
    for jewel in jewels {
        queue_trigger(state, jewel, VintageOpV1::CovetedJewelChangesHandsV1);
    }
}

/// Mana Vault: "At the beginning of your draw step, if this artifact is
/// tapped". Returns whether a trigger was queued.
pub(crate) fn begin_draw_step(state: &mut GameState, player: PlayerId) -> bool {
    let vaults = active_permanents(state, MANA_VAULT, Some(player))
        .filter(|&vault| state.objects.get(vault).tapped)
        .collect::<Vec<_>>();
    for &vault in &vaults {
        queue_trigger(
            state,
            vault,
            VintageOpV1::SourceDamagesControllerIfTappedV1 { damage: 1 },
        );
    }
    !vaults.is_empty()
}

/// The triggers this collection puts on the stack that no printed trigger
/// condition matches: queued ones, Chancellor of the Annex's opening-hand
/// reveal and first-spell tax, and Tezzeret emblems.
pub(crate) fn delayed_triggers(
    state: &mut GameState,
    events: &[CommittedEvent],
) -> Vec<PendingTrigger> {
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    let mut triggers = opening_hand_triggers(state, events);
    let first_spells = first_spell_triggers(state, events);
    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return Vec::new();
    }
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "Vintage cast observer tail");
    triggers.extend(first_spells);
    triggers.extend(emblem_triggers(state, events));
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return triggers;
    };
    triggers.extend(
        std::mem::take(&mut eternal.vintage.queued_triggers)
            .into_iter()
            .map(|queued| {
                crate::eternal_cards_v1::delayed_trigger(
                    queued.source,
                    queued.controller,
                    vintage(queued.op),
                )
            }),
    );
    triggers
}

/// "You may reveal this card from your opening hand": offered for each
/// Chancellor of the Annex in a hand as the game's first upkeep begins,
/// before anyone could have cast a spell.
pub(crate) fn reveal_chancellor_from_opening(
    state: &mut GameState,
    source: AbilitySourceContractV4,
) -> Result<(), String> {
    // spellbench-public-reveal: hand card revealed by the card rules.
    for observer in [PlayerId::P0, PlayerId::P1] {
        state.reveal_distinct_hand_card(observer, source.owner, source.source)?;
    }
    let vintage = vintage_state(state);
    vintage.opening_hand_offered = true;
    vintage.chancellor_reveals.push(source);
    Ok(())
}

fn opening_hand_triggers(state: &mut GameState, events: &[CommittedEvent]) -> Vec<PendingTrigger> {
    let first_upkeep = state.turn == 1
        && state.active_player == state.starting_player
        && state.extra_turn_v1.is_none()
        && events
            .iter()
            .any(|event| matches!(event, CommittedEvent::UpkeepBegan { .. }));
    if !first_upkeep
        || crate::eternal_opening_v1::enabled(state)
        || state
            .eternal_v1
            .as_ref()
            .is_some_and(|eternal| eternal.vintage.opening_hand_offered)
    {
        return Vec::new();
    }
    let chancellors = [PlayerId::P0, PlayerId::P1]
        .into_iter()
        .flat_map(|player| state.players[player.index()].hand.iter().copied())
        .filter(|&card| {
            CARD_DEFS
                .get(state.objects.get(card).card_def as usize)
                .is_some_and(|def| def.name == CHANCELLOR && def.is_executable())
        })
        .collect::<Vec<_>>();
    if chancellors.is_empty() {
        return Vec::new();
    }
    vintage_state(state).opening_hand_offered = true;
    chancellors
        .into_iter()
        .map(|card| {
            let source = AbilitySourceContractV4::capture(state, card);
            crate::eternal_cards_v1::delayed_trigger(
                source,
                source.owner,
                chancellor_reveal_choice(),
            )
        })
        .collect()
}

/// "When each opponent casts their first spell of the game, counter that
/// spell unless that player pays {1}."
fn first_spell_triggers(state: &mut GameState, events: &[CommittedEvent]) -> Vec<PendingTrigger> {
    if !state
        .eternal_v1
        .as_ref()
        .is_some_and(|eternal| eternal.vintage.opening_hand_offered)
    {
        return Vec::new();
    }
    let mut triggers = Vec::new();
    for event in events {
        let CommittedEvent::SpellCast { spell, controller } = event else {
            continue;
        };
        let caster = *controller;
        let stack_item = cast_stack_item(state, *spell);
        if vintage_state(state).cast_a_spell[caster.index()] {
            continue;
        }
        // Round 22: a crossing string arrives latched (the guard).
        if crate::step_bound_v1::is_err_latched_v1(
            crate::eternal_opening_v1::record_first_spell_processed(state, caster, *spell),
            state,
        ) {
            if !crate::step_bound_v1::work_exceeded_v1(state) {
                halt(state, *spell);
            }
            return Vec::new();
        }
        let vintage = vintage_state(state);
        vintage.cast_a_spell[caster.index()] = true;
        let (fired, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut vintage.chancellor_reveals)
            .into_iter()
            .partition(|reveal| reveal.owner == caster.opponent());
        vintage.chancellor_reveals = kept;
        let Some(stack_item) = stack_item else {
            continue;
        };
        triggers.extend(fired.into_iter().map(|reveal| {
            crate::eternal_cards_v1::delayed_trigger(
                reveal,
                reveal.owner,
                counter_unless_pays_one(stack_item),
            )
        }));
    }
    triggers
}

/// Tezzeret, Cruel Captain's emblem: "At the beginning of combat on your
/// turn, put three +1/+1 counters on target artifact you control."
fn emblem_triggers(state: &GameState, events: &[CommittedEvent]) -> Vec<PendingTrigger> {
    let Some(eternal) = state.eternal_v1.as_ref() else {
        return Vec::new();
    };
    if eternal.vintage.tezzeret_emblems.is_empty() {
        return Vec::new();
    }
    let mut triggers = Vec::new();
    for event in events {
        let CommittedEvent::BeginningOfCombat { active_player } = event else {
            continue;
        };
        for (owner, source) in &eternal.vintage.tezzeret_emblems {
            if owner == active_player {
                let mut pending = crate::eternal_cards_v1::delayed_trigger(
                    *source,
                    *owner,
                    tezzeret_emblem_counters(),
                );
                pending.target_spec = TargetSpec::StandardV1(StandardTargetV1::ControlledArtifact);
                triggers.push(pending);
            }
        }
    }
    triggers
}

/// Mana Vault and Time Vault: "This artifact doesn't untap during your
/// untap step."
pub(crate) fn prevents_untap_step(state: &GameState, object: ObjectId) -> bool {
    active_named(state, object, MANA_VAULT)
        || active_named(state, object, TIME_VAULT)
        || crate::eternal_e5a_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_legacy_e8a_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_premodern_p1b_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_premodern_p2a_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_premodern_p1a_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_sideboard_s1a_v1::statics::prevents_untap_step(state, object)
        || crate::eternal_cube_c2c_v1::prevents_untap_step(state, object)
}

/// What happens to a turn that would begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TurnStartV1 {
    Begins,
    /// Skipped with a Time Vault, which has untapped.
    Skipped,
    /// Its player is asked about a Time Vault first.
    Asked,
}

/// A turn of the active player would begin. If they have a tapped Time Vault,
/// they are asked now whether to skip it. `last_active` is the player whose
/// turn was the last one that wasn't skipped.
pub(crate) fn turn_would_begin(state: &mut GameState, last_active: PlayerId) -> TurnStartV1 {
    if skip_accepted_earlier(state) {
        return TurnStartV1::Skipped;
    }
    ask_about_the_turn(state, last_active, Vec::new())
}

/// In an older save the player may have chosen to skip this turn already, in
/// the end step before it. The first Vault that is still the same, theirs and
/// tapped then counts, once. Where extra turns are scheduled it isn't clear
/// which turn the answer was for, so it ends and the player is asked now.
fn skip_accepted_earlier(state: &mut GameState) -> bool {
    let player = state.active_player;
    let Some(eternal) = state.eternal_v1.as_mut() else {
        return false;
    };
    let accepted = std::mem::take(&mut eternal.vintage.turn_skips);
    if state.extra_turn_v1.is_some() {
        return false;
    }
    let Some(vault) = accepted.into_iter().find_map(|skip| {
        state
            .objects
            .try_get(skip.vault.object)
            .is_some_and(|live| {
                skip.player == player
                    && live.zone == Zone::Battlefield
                    && live.zone_change_count == skip.vault.zone_change_count
                    && live.controller == player
                    && live.tapped
            })
            .then_some(skip.vault.object)
    }) else {
        return false;
    };
    crate::engine::attempt_untap(state, vault);
    true
}

/// Asks the active player about the first of their tapped Time Vaults that
/// isn't among the `declined` ones. Without one, the turn begins.
fn ask_about_the_turn(
    state: &mut GameState,
    last_active: PlayerId,
    declined: Vec<ObjectLinkV4>,
) -> TurnStartV1 {
    let player = state.active_player;
    let vault = active_permanents(state, TIME_VAULT, Some(player))
        .filter(|&vault| state.objects.get(vault).tapped)
        .map(|vault| live_link(state, vault))
        .find(|vault| !declined.contains(vault));
    let Some(vault) = vault else {
        return TurnStartV1::Begins;
    };
    vintage_state(state).turn_question = TurnQuestionSlotV1(Some(TurnQuestionV1 {
        player,
        last_active,
        vault,
        declined,
    }));
    TurnStartV1::Asked
}

/// Time Vault's question about the turn that would begin, while it is open.
pub(crate) fn turn_question(state: &GameState) -> Option<&TurnQuestionV1> {
    state.eternal_v1.as_ref()?.vintage.turn_question.0.as_ref()
}

/// The open question. `None` if the game isn't where it was asked.
pub(crate) fn turn_question_decision(state: &GameState) -> Option<crate::engine::Decision> {
    let question = turn_question(state)?;
    let vault = state.objects.try_get(question.vault.object)?;
    (state.step == Step::Cleanup
        && state.stack.is_empty()
        && state.active_player == question.player
        && vault.zone == Zone::Battlefield
        && vault.zone_change_count == question.vault.zone_change_count
        && vault.controller == question.player
        && vault.tapped)
        .then_some(crate::engine::Decision::ChooseEffectOption {
            player: question.player,
            source: question.vault.object,
            option_count: 2,
        })
}

/// Closes the question. Option 0 skips the turn and untaps the Vault. Option 1
/// doesn't, and then the player is asked about their next tapped Vault. Also
/// returns the player whose turn was the last one that wasn't skipped.
pub(crate) fn answer_turn_question(
    state: &mut GameState,
    option: u16,
) -> Result<(TurnStartV1, PlayerId), String> {
    if option > 1 {
        return Err("Time Vault's question has two answers".into());
    }
    if turn_question_decision(state).is_none() {
        return Err("Time Vault's question isn't about this turn".into());
    }
    let TurnQuestionV1 {
        last_active,
        vault,
        mut declined,
        ..
    } = vintage_state(state)
        .turn_question
        .0
        .take()
        .ok_or("no turn is waiting for Time Vault")?;
    let start = if option == 0 {
        crate::engine::attempt_untap(state, vault.object);
        TurnStartV1::Skipped
    } else {
        declined.push(vault);
        ask_about_the_turn(state, last_active, declined)
    };
    Ok((start, last_active))
}

/// Whether these are the answers of the question Time Vault asked in the end
/// step before the turn. Only an older save has an ability with it.
pub(crate) fn is_early_turn_question(options: &[EffectOp]) -> bool {
    matches!(options, [skip, EffectOp::Sequence(take)]
        if take.is_empty() && *skip == vintage(VintageOpV1::ScheduleTurnSkipV1))
}

/// An older save that was made while Time Vault asked in the end step can't go
/// on: the question comes later now. It is refused before anybody answers.
pub(crate) fn refuse_early_turn_question(state: &GameState) -> Result<(), (ObjectId, String)> {
    let Some(pending) = &state.engine.pending_effect else {
        return Ok(());
    };
    match &pending.choice {
        Some(crate::effect::PendingEffectChoice::ChooseOption { options, .. })
            if is_early_turn_question(options) =>
        {
            Err((
                pending.resolving_item.source,
                "this game was saved at Time Vault's question in the end step, which is asked \
                 as the turn would begin now"
                    .into(),
            ))
        }
        _ => Ok(()),
    }
}

/// Trinisphere: "As long as this artifact is untapped, each spell that
/// would cost less than three mana to cast costs three mana to cast." The
/// generic increase for a spell whose total cost has `pips` mana symbols
/// and `generic` generic mana.
pub(crate) fn trinisphere_increase(state: &GameState, pips: usize, generic: u32) -> u32 {
    let active = active_permanents(state, TRINISPHERE, None)
        .any(|trinisphere| !state.objects.get(trinisphere).tapped);
    if !active {
        return 0;
    }
    let total = u32::try_from(pips)
        .unwrap_or(u32::MAX)
        .saturating_add(generic);
    3_u32.saturating_sub(total)
}

/// Archon of Emeria and Arcane Laboratory (Premodern wave P3g): "Each
/// player can't cast more than one spell each turn."
pub(crate) fn cast_prohibited(state: &GameState, player: PlayerId) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w03_v1::cast_prohibited(state, player) {
        return true;
    }
    (state.players[player.index()].spells_cast_this_turn >= 1
        && [
            ARCHON_OF_EMERIA,
            crate::eternal_premodern_p3g_v1::ARCANE_LABORATORY,
        ]
        .into_iter()
        .any(|name| active_permanents(state, name, None).next().is_some()))
        || crate::eternal_legacy_e5b_v1::cast_prohibited(state, player)
        || crate::eternal_legacy_e9a_v1::statics::cast_prohibited(state, player)
        || crate::eternal_cube_c8a_v1::cast_prohibited(state, player)
}

/// Archon of Emeria: "Nonbasic lands your opponents control enter tapped."
/// Called once `object` is on the battlefield under `controller`: its
/// current types and supertypes decide (614.12).
pub(crate) fn enters_tapped(state: &GameState, object: ObjectId, controller: PlayerId) -> bool {
    // Root Maze (Premodern wave P2a).
    if crate::eternal_premodern_p2a_v1::statics::enters_tapped(state, object, controller) {
        return true;
    }
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    let face = live.v4.face_index;
    let supertypes = crate::engine::effective_supertypes(state, object);
    crate::engine::object_has_type(state, object, CardType::Land)
        && !(face == 0 && supertypes.contains(&Supertype::Basic))
        && active_permanents(state, ARCHON_OF_EMERIA, Some(controller.opponent()))
            .next()
            .is_some()
}

/// Clarion Conqueror: "Activated abilities of artifacts, creatures, and
/// planeswalkers can't be activated." Karn, the Great Creator: "Activated
/// abilities of artifacts your opponents control can't be activated."
/// Cursed Totem: "Activated abilities of creatures can't be activated."
pub(crate) fn activations_prohibited(state: &GameState, object: ObjectId) -> bool {
    // Collector Ouphe and Phyrexian Revoker (wave E7b).
    if crate::eternal_vintage_e7b_v1::statics::activations_prohibited(state, object) {
        return true;
    }
    let Some(live) = state.objects.try_get(object) else {
        return false;
    };
    if live.zone != Zone::Battlefield {
        return false;
    }
    let has = |card_type| crate::engine::object_has_type(state, object, card_type);
    let artifact = has(CardType::Artifact);
    if (artifact || has(CardType::Creature) || has(CardType::Planeswalker))
        && active_permanents(state, CLARION_CONQUEROR, None)
            .next()
            .is_some()
    {
        return true;
    }
    // Cursed Totem (Premodern sideboard wave P3a).
    if crate::eternal_premodern_p3a_v1::statics::activations_prohibited(state, object) {
        return true;
    }
    (artifact
        && active_permanents(state, KARN, Some(live.controller.opponent()))
            .next()
            .is_some())
        || crate::eternal_lurrus_v1::activations_prohibited(state, object)
}

/// Whether `target` has protection from creatures (Seasoned Dungeoneer).
pub(crate) fn protected_from_creatures(state: &GameState, target: ObjectId) -> bool {
    let Some(live) = state.objects.try_get(target) else {
        return false;
    };
    let turn = state.turn_key_v1();
    // Beloved Chaplain's printed protection (Premodern wave P2d).
    if live.zone == Zone::Battlefield
        && crate::eternal_premodern_p2d_v1::statics::printed_protection_from_creatures(
            state, target,
        )
    {
        return true;
    }
    live.zone == Zone::Battlefield
        && state.eternal_v1.as_ref().is_some_and(|eternal| {
            eternal
                .vintage
                .protected_from_creatures
                .iter()
                .any(|(link, until)| {
                    *until == turn
                        && link.object == target
                        && link.zone_change_count == live.zone_change_count
                })
        })
}

/// Whether a source object is a creature for protection: a creature
/// permanent, or a creature spell.
pub(crate) fn source_is_creature(state: &GameState, source: ObjectId) -> bool {
    state
        .objects
        .try_get(source)
        .is_some_and(|live| match live.zone {
            Zone::Battlefield => crate::engine::object_has_type(state, source, CardType::Creature),
            Zone::Stack => CARD_DEFS
                .get(live.card_def as usize)
                .is_some_and(crate::eternal_cube_c9c_v1::is_nonbattlefield_creature_def),
            _ => false,
        })
}

/// Protection from creatures prevents damage from creature sources.
pub(crate) fn damage_prevented(state: &GameState, source: ObjectId, target: Target) -> bool {
    matches!(target, Target::Object(object) if protected_from_creatures(state, object))
        && source_is_creature(state, source)
}

/// Protection from creatures: it can't be blocked by creatures.
pub(crate) fn blocker_allowed(state: &GameState, attacker: ObjectId, blocker: ObjectId) -> bool {
    !(protected_from_creatures(state, attacker)
        && crate::engine::object_has_type(state, blocker, CardType::Creature))
}

/// Mishra's Workshop: "Spend this mana only to cast artifact spells." The
/// mana its ability just added becomes restricted.
pub(crate) fn restrict_produced_mana(
    state: &mut GameState,
    player: PlayerId,
    source: ObjectId,
    color: ManaColor,
) {
    let live = state.objects.get(source);
    if CARD_DEFS[live.card_def as usize].name != MISHRAS_WORKSHOP {
        return;
    }
    let unit = crate::mana::RestrictedManaUnitV1 {
        color,
        restriction: crate::card_def::ManaSpendRestrictionDef::ArtifactSpellV1,
        source: ObjectLinkV4 {
            object: source,
            zone_change_count: live.zone_change_count,
        },
        source_card_def: live.card_def,
    };
    // Replacements commit directly to the restricted pool. Only the
    // unchanged three-mana ability transfers units here.
    let seat = &mut state.players[player.index()];
    let produced = seat.mana_pool[color.pool_index()].min(3);
    seat.mana_pool[color.pool_index()] -= produced;
    for _ in 0..produced {
        seat.restricted_mana_pool.0.push(unit.clone());
    }
}

/// Tinker: "Search your library for an artifact card, put that card onto
/// the battlefield, then shuffle." Its sacrifice is the card's additional
/// cost.
pub fn tinker() -> EffectOp {
    EffectOp::SearchLibraryCardsToDestination {
        player: PlayerRef::Controller,
        filter: crate::effect::LibraryCardFilter::CardWithTypeV1(CardType::Artifact),
        max_targets: 1,
        destination: crate::effect::LibrarySearchDestinationV1::Battlefield { tapped: false },
    }
}

/// Paradoxical Outcome: "Return any number of target nonland, nontoken
/// permanents you control to their owners' hands. Draw a card for each card
/// returned to your hand this way."
pub fn paradoxical_outcome() -> EffectOp {
    vintage(VintageOpV1::ParadoxicalOutcomeV1)
}
