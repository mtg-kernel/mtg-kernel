//! Explicit V2 actor-relative typed policy input for the standalone fast actor.
//!
//! Unlike [`crate::rl_session::FlatActionDecisionSliceV2`], this module owns
//! the state side of the model-input contract: globals, all twenty ordered
//! object groups, all fourteen relation roles, and the variable-width typed
//! auxiliary tables.  The existing flat-action cache remains the sole source
//! of action rows and consume authority; this module neither reconstructs nor
//! reinterprets that cache.
//!
//! Raw arena ids, zone-incarnation counters, card names, display text, stable
//! ids, and observation hashes are deliberately absent from every public type
//! below.  They are used only inside the producer to resolve and validate
//! references before publication.

use crate::engine::CastMode;
use crate::flat_action_contract_v2::{
    FLAT_ACTION_CONTRACT_SEMANTIC_SHA256_V2, FLAT_ACTION_CONTRACT_SOURCE_SHA256_V2,
};
use crate::policy_observation_v6::ObservationV6;
use crate::policy_surface_v5::PolicySurfaceStageV5;
use crate::rl::{
    BooleanChoicePurposeV4, CardPrivateV1, CardPublicV2, CardStableRefV1, ContinuousEffectPublicV2,
    DiscardResumeSemanticV2, EffectDurationV2, EngineDecisionStageV2, ExilePlayPermissionPublicV2,
    KnownLibraryCardV4, ObjectRelationPublicV4, ObservationV5, PendingEffectChoiceSemanticV4,
    PendingTriggerKindV2, PlayOrCastV2, PlayPermissionExpiryV2, PlayerSeatV1,
    PublicObservationProjectionV5, SpellCopyStageV2, StackItemKindV2, SurfaceDecisionStageV2,
    TargetRefV1, TargetSelectionPurposeV4, ZoneIndependentStepV1,
};
use crate::rl_session::{
    FastActorDecisionV1, FastActorSessionV1, FlatActionCoreV1, FlatActionDecisionBindingV2,
    FlatActionDecisionSliceBuffersV2, FlatActionDecisionSliceErrorV1, FlatActionKindV1,
    FlatActionObjectGroupV1, FlatActionObjectV2, FlatActionRefRoleV1, FlatActionRefV2,
    FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1,
};
use crate::state::{AbilityKindV4, CastMethodV4};
use crate::{mana::ManaColor, state::Zone};

pub const FLAT_POLICY_TYPED_LAYOUT_VERSION_V2: u32 = 2;
pub const FLAT_POLICY_FEATURE_INVENTORY_VERSION_V2: u32 = 2;
pub const FLAT_POLICY_ENUM_MAPPING_VERSION_V2: u32 = 1;
pub const FLAT_POLICY_OBJECT_GROUP_MAPPING_VERSION_V2: u32 = 1;
pub const FLAT_POLICY_RELATION_ROLE_MAPPING_VERSION_V2: u32 = 1;
pub const FLAT_POLICY_CONTEXT_SUBROLE_MAPPING_VERSION_V2: u32 = 1;
pub const FLAT_SCORER_PACKET_VERSION_V2: u32 = 2;
pub const FLAT_SCORER_ACTION_REF_VERSION_V2: u32 = 2;
pub const FLAT_SCORER_VISIBLE_MANIFEST_VERSION_V2: u32 = 2;
pub const FLAT_SCORER_VISIBLE_MANIFEST_V2: &str = "globals,objects,relations,object_subtypes,ability_uses,goads,completed_dungeons,effect_subtype_changes,context_path_elements,actions,action_refs";

include!(concat!(env!("OUT_DIR"), "/flat_policy_contract_v2.rs"));

const HISTORICAL_STACK_TARGET_KIND_V1: u8 = 1;
const HISTORICAL_PAID_COST_KIND_V1: u8 = 2;
const DECISION_LOCAL_LIBRARY_KIND_V3: u8 = 3;
const HISTORICAL_PUBLIC_SOURCE_KIND_V3: u8 = 4;
const HISTORICAL_STACK_TARGET_KIND_V3: u8 = 5;

/// Borrowed common fields, without a schema identity or conversion between
/// observations. Each entry point validates its own version before using this.
struct FlatCommonObservationView<'a> {
    v3_source_authority: bool,
    acting_player: PlayerSeatV1,
    projection: &'a PublicObservationProjectionV5,
    own_hand: &'a [CardPrivateV1],
    known_library_cards: &'a [Vec<KnownLibraryCardV4>; 2],
    known_hand_cards: &'a [Vec<CardPrivateV1>; 2],
    known_face_down_cards: &'a [crate::rl::FaceDownCardKnowledgeV1],
}

trait FlatCommonObservation {
    fn flat_common(&self) -> FlatCommonObservationView<'_>;
}

macro_rules! common_observation_view {
    ($ty:ty, $v3:expr) => {
        impl FlatCommonObservation for $ty {
            fn flat_common(&self) -> FlatCommonObservationView<'_> {
                FlatCommonObservationView {
                    v3_source_authority: $v3,
                    acting_player: self.acting_player,
                    projection: &self.projection,
                    own_hand: &self.own_hand,
                    known_library_cards: &self.known_library_cards,
                    known_hand_cards: &self.known_hand_cards,
                    known_face_down_cards: &self.known_face_down_cards,
                }
            }
        }
    };
}
common_observation_view!(ObservationV5, false);
common_observation_view!(ObservationV6, true);
common_observation_view!(crate::policy_observation_v8::ObservationV8, true);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatRelativePlayerV2 {
    #[default]
    SelfPlayer = 0,
    Opponent = 1,
    None = 2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatZoneV2 {
    #[default]
    Library = 0,
    Hand = 1,
    Battlefield = 2,
    Graveyard = 3,
    Stack = 4,
    Exile = 5,
    Command = 6,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatPhaseV2 {
    #[default]
    Untap = 0,
    Upkeep = 1,
    Draw = 2,
    Main1 = 3,
    BeginCombat = 4,
    DeclareAttackers = 5,
    DeclareBlockers = 6,
    CombatDamage = 7,
    EndCombat = 8,
    Main2 = 9,
    End = 10,
    Cleanup = 11,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatManaColorV2 {
    #[default]
    White = 0,
    Blue = 1,
    Black = 2,
    Red = 3,
    Green = 4,
    Colorless = 5,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatTurnRelationV2 {
    #[default]
    Absent = 0,
    ThisTurn = 1,
    EarlierTurn = 2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatObjectGroupV2 {
    #[default]
    SelfHand = 0,
    SelfBattlefield = 1,
    OpponentBattlefield = 2,
    SelfGraveyard = 3,
    OpponentGraveyard = 4,
    Exile = 5,
    Stack = 6,
    Combat = 7,
    ContinuousEffect = 8,
    Permission = 9,
    Attachment = 10,
    HistoricalStackTarget = 11,
    CombatBlock = 12,
    PendingContext = 13,
    PrivateContext = 14,
    KnownSelfLibrary = 15,
    KnownOpponentLibrary = 16,
    KnownSelfHand = 17,
    KnownOpponentHand = 18,
    HistoricalPaidCost = 19,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatObjectSourceKindV2 {
    #[default]
    Card = 0,
    Stack = 1,
    Combat = 2,
    Effect = 3,
    Permission = 4,
    Attachment = 5,
    Target = 6,
    Pending = 7,
    Private = 8,
    KnownLibrary = 9,
    KnownHand = 10,
    PaidCost = 11,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatRelationRoleV2 {
    #[default]
    Attachment = 0,
    StackTarget = 1,
    CombatAttacker = 2,
    CombatBlocker = 3,
    EffectAffected = 4,
    EffectSource = 5,
    Permission = 6,
    PendingContext = 7,
    PrivateContext = 8,
    KnownLibrary = 9,
    KnownHand = 10,
    AttachedTo = 11,
    ExiledBy = 12,
    PaidCost = 13,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatTargetKindV2 {
    #[default]
    None = 0,
    Player = 1,
    Object = 2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatContextElementKindV2 {
    #[default]
    StructuralPath = 0,
    LegalColor = 1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatEffectSubtypeChangeKindV2 {
    #[default]
    Add = 0,
    Remove = 1,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatContextKindV2 {
    #[default]
    PendingCast = 0,
    PendingActivation = 1,
    PendingDiscard = 2,
    PendingOptionalCost = 3,
    PendingOptionalCostSacrifice = 4,
    PendingSpellCopy = 5,
    PendingEffect = 6,
    PendingTrigger = 7,
    MadnessCastReprompt = 8,
    PrivateBlockers = 9,
    PrivateDiscard = 10,
    PrivateOptionalCost = 11,
    PrivateCombatSelection = 12,
}

/// Fixed ids for every card-reference position in pending/private state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatContextSubroleV2 {
    #[default]
    PendingCastSource = 0,
    PendingCastChosenTarget = 1,
    PendingCastDiscarded = 2,
    PendingCastSacrificed = 3,
    PendingActivationSource = 4,
    PendingActivationChosenTarget = 5,
    PendingActivationDiscarded = 6,
    PendingDiscardResumeSource = 7,
    PendingOptionalCostSource = 8,
    PendingOptionalCostSpellResumeSource = 9,
    PendingOptionalSacrificeSource = 10,
    PendingOptionalSacrificeChosen = 11,
    PendingOptionalSacrificeSpellResumeSource = 12,
    PendingSpellCopyParent = 13,
    PendingSpellCopyInheritedTarget = 14,
    PendingSpellCopyCopy = 15,
    PendingEffectSource = 16,
    PendingEffectSelectedTarget = 17,
    PendingEffectLegalTarget = 18,
    PendingTriggerSource = 19,
    MadnessCastRepromptSource = 20,
    PrivateBlockersCurrentAttacker = 21,
    PrivateBlockersAccumulatedAttacker = 22,
    PrivateBlockersAccumulatedBlocker = 23,
    PrivateBlockersRemainingAttacker = 24,
    PrivateBlockersRemainingBlocker = 25,
    PrivateDiscardChosen = 26,
    PrivateDiscardRemainingChoice = 27,
    PrivateCombatAttacker = 28,
    PrivateCombatSelected = 29,
    PrivateCombatCurrentCandidate = 30,
    PrivateCombatRemainingCandidate = 31,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPlayerGlobalsV2 {
    pub life: i32,
    pub mana: [u8; 6],
    pub hand_count: u64,
    pub library_count: u64,
    pub has_lost: bool,
    pub lands_played_this_turn: u8,
    pub drew_from_empty: bool,
    pub draws_this_turn: u32,
    pub spells_cast_this_turn: u16,
    pub dungeon_id: Option<u16>,
    pub room_id: Option<u16>,
    pub completed_dungeon_start: u32,
    pub completed_dungeon_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingCastGlobalsV2 {
    pub source_present: bool,
    pub controller: FlatRelativePlayerV2,
    pub chosen_target_count: u32,
    pub is_flashback: bool,
    pub cast_mode: u8,
    pub discarded_present: bool,
    pub discarded_count: u32,
    pub mode_chosen: Option<u8>,
    pub origin_zone: FlatZoneV2,
    pub sacrificed_count: u32,
    pub kicked: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingActivationGlobalsV2 {
    pub source_present: bool,
    pub controller: FlatRelativePlayerV2,
    pub ability_index: u8,
    pub chosen_target_count: u32,
    pub discard_paid_present: bool,
    pub discard_paid_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingDiscardGlobalsV2 {
    pub player: FlatRelativePlayerV2,
    pub count: u32,
    pub resume_stage: u8,
    pub resume_source_present: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingOptionalCostGlobalsV2 {
    pub player: FlatRelativePlayerV2,
    pub source_present: bool,
    pub discard_cards: u8,
    pub sacrifice_lands: u8,
    pub discard_payable: bool,
    pub sacrifice_payable: bool,
    pub spell_resume_source_present: bool,
    pub spell_resume_zone: Option<FlatZoneV2>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingOptionalSacrificeGlobalsV2 {
    pub player: FlatRelativePlayerV2,
    pub source_present: bool,
    pub remaining: u8,
    pub chosen_count: u32,
    pub spell_resume_source_present: bool,
    pub spell_resume_zone: Option<FlatZoneV2>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingSpellCopyGlobalsV2 {
    pub parent_present: bool,
    pub player: FlatRelativePlayerV2,
    pub inherited_target_kind: FlatTargetKindV2,
    pub inherited_target_player: FlatRelativePlayerV2,
    pub stage: u8,
    pub copy_present: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FlatPendingEffectChoiceV2 {
    Options {
        player: FlatRelativePlayerV2,
        path_start: u32,
        path_count: u32,
        option_count: u16,
    },
    Targets {
        player: FlatRelativePlayerV2,
        path_start: u32,
        path_count: u32,
        selected_count: u32,
        legal_count: u32,
        min_targets: u16,
        max_targets: u16,
        can_finish: bool,
        ordered: bool,
        purpose: u8,
    },
    Color {
        player: FlatRelativePlayerV2,
        path_start: u32,
        path_count: u32,
        legal_color_start: u32,
        legal_color_count: u32,
    },
    Number {
        player: FlatRelativePlayerV2,
        path_start: u32,
        path_count: u32,
        minimum: i32,
        maximum: i32,
    },
    Boolean {
        player: FlatRelativePlayerV2,
        path_start: u32,
        path_count: u32,
        default: Option<bool>,
        purpose: u8,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPendingEffectGlobalsV2 {
    pub source_present: bool,
    pub controller: FlatRelativePlayerV2,
    pub choice: Option<FlatPendingEffectChoiceV2>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatEngineGlobalsV2 {
    pub priority_passes: [bool; 2],
    pub stack_nonempty: bool,
    pub stack_activity_since_priority_boundary: bool,
    pub mana_activity_since_priority_boundary: bool,
    pub last_mana_ability_activator: FlatRelativePlayerV2,
    pub current_stage: u8,
    pub pending_cast: Option<FlatPendingCastGlobalsV2>,
    pub pending_activation: Option<FlatPendingActivationGlobalsV2>,
    pub pending_discard: Option<FlatPendingDiscardGlobalsV2>,
    pub pending_optional_cost: Option<FlatPendingOptionalCostGlobalsV2>,
    pub pending_optional_sacrifice: Option<FlatPendingOptionalSacrificeGlobalsV2>,
    pub pending_spell_copy: Option<FlatPendingSpellCopyGlobalsV2>,
    pub pending_effect: Option<FlatPendingEffectGlobalsV2>,
    pub pending_trigger_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatSurfaceGlobalsV2 {
    pub current_stage: u8,
    pub combat_priority_spent: [bool; 2],
    pub combat_priority_rearmed_by_stack_activity: bool,
    pub combat_priority_rearmed_by_mana_activity: bool,
    pub stack_grew_since_round_open: bool,
    pub mana_activity_since_round_open: bool,
    pub stack_length_changed_since_observed: Option<bool>,
    pub mana_activity_since_last_stack_change: bool,
    pub madness_cast_reprompt_source_present: bool,
    pub private_blockers_present: bool,
    pub private_discard_remaining_needed: Option<u32>,
    pub private_discard_chosen_count: u32,
    pub private_discard_remaining_count: u32,
    pub private_optional_discard_payable: Option<bool>,
    pub private_optional_sacrifice_payable: Option<bool>,
    pub private_optional_stage: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPolicySurfaceGlobalsV2 {
    pub current_stage: u8,
    pub private_combat_present: bool,
    pub private_combat_attacker_present: bool,
    pub candidate_index: u32,
    pub candidate_count: u32,
    pub selected_count: u32,
    pub remaining_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatGlobalsV2 {
    pub acting_player: FlatRelativePlayerV2,
    pub phase: FlatPhaseV2,
    pub active_player: FlatRelativePlayerV2,
    pub priority_player: FlatRelativePlayerV2,
    pub initiative: FlatRelativePlayerV2,
    pub players: [FlatPlayerGlobalsV2; 2],
    pub attackers_declared: bool,
    pub blockers_declared: bool,
    pub engine: FlatEngineGlobalsV2,
    pub surface: FlatSurfaceGlobalsV2,
    pub policy_surface: FlatPolicySurfaceGlobalsV2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatObjectCoreV2 {
    pub card_token: u32,
    pub group: FlatObjectGroupV2,
    pub source_kind: FlatObjectSourceKindV2,
    pub visible_ordinal: u32,
    pub owner: FlatRelativePlayerV2,
    pub controller: FlatRelativePlayerV2,
    pub zone: Option<FlatZoneV2>,
    pub card_details_present: bool,
    pub tapped: bool,
    pub summoning_sick: bool,
    pub damage: u16,
    pub counters: [i16; 5],
    pub plotted_turn: FlatTurnRelationV2,
    pub is_token: bool,
    pub face_index: u8,
    pub chosen_color: Option<FlatManaColorV2>,
    pub entered_battlefield_turn: FlatTurnRelationV2,
    pub skip_next_untap: bool,
    pub type_flags: [bool; 6],
    pub base_power: Option<i32>,
    pub base_toughness: Option<i32>,
    pub effective_power: Option<i32>,
    pub effective_toughness: Option<i32>,
    pub effective_color_mask: u8,
    pub keyword_flags: [bool; 14],
    pub ward_generic: u16,
    pub minimum_blockers: u8,
    pub landwalk_mask: u8,
    pub subtype_start: u32,
    pub subtype_count: u32,
    pub ability_use_start: u32,
    pub ability_use_count: u32,
    pub goad_start: u32,
    pub goad_count: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatObjectSubtypeV2 {
    pub object_index: u32,
    pub order: u32,
    pub subtype_id: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatObjectAbilityUseV2 {
    pub object_index: u32,
    pub order: u32,
    pub ability_kind: u8,
    pub ability_index: u16,
    pub uses: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatObjectGoadV2 {
    pub object_index: u32,
    pub order: u32,
    pub player: FlatRelativePlayerV2,
    pub expires_after_turns: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatCompletedDungeonV2 {
    pub player: FlatRelativePlayerV2,
    pub order: u32,
    pub dungeon_id: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatEffectSubtypeChangeV2 {
    pub effect_order: u32,
    pub kind: FlatEffectSubtypeChangeKindV2,
    pub order: u32,
    pub subtype_id: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatContextPathElementV2 {
    pub context: FlatContextKindV2,
    pub context_order: u32,
    pub kind: FlatContextElementKindV2,
    pub order: u32,
    pub value: u16,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatStackRelationDataV2 {
    pub controller: FlatRelativePlayerV2,
    pub stack_item_kind: u8,
    pub is_copy: bool,
    pub is_flashback: bool,
    pub mode_chosen: u8,
    pub madness_offer: bool,
    pub kicked: bool,
    pub cast_method: u8,
    pub face_index: u8,
    pub x_value: u16,
    pub target_kind: FlatTargetKindV2,
    pub target_player: FlatRelativePlayerV2,
    /// Announcement-time controller provenance for an object target. This is
    /// intentionally independent of the current controller on the resolved
    /// live object row because control can change without a zone change.
    pub target_object_controller: FlatRelativePlayerV2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatEffectRelationDataV2 {
    pub controller: FlatRelativePlayerV2,
    pub affected_player: FlatRelativePlayerV2,
    pub global: bool,
    pub layers: u8,
    pub duration: u8,
    pub power_delta: i32,
    pub toughness_delta: i32,
    pub grants_haste: bool,
    pub set_power: Option<i32>,
    pub set_toughness: Option<i32>,
    pub add_color_mask: u8,
    pub remove_color_mask: u8,
    pub add_keyword_mask: u32,
    pub remove_keyword_mask: u32,
    pub ward_generic_delta: i16,
    pub minimum_blockers: Option<u8>,
    pub add_landwalk_mask: u8,
    pub remove_landwalk_mask: u8,
    pub prevent_damage_from_color_mask: u8,
    pub damage_cannot_be_prevented: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatPermissionRelationDataV2 {
    pub holder: FlatRelativePlayerV2,
    pub play_or_cast: u8,
    pub expiry: u8,
    pub holder_turn_started: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatContextRelationDataV2 {
    pub context: FlatContextKindV2,
    pub subrole: FlatContextSubroleV2,
    pub target_kind: FlatTargetKindV2,
    pub target_player: FlatRelativePlayerV2,
    pub controller: FlatRelativePlayerV2,
    pub trigger_kind: u8,
    pub kicked: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum FlatRelationPayloadV2 {
    #[default]
    None,
    Stack(FlatStackRelationDataV2),
    CombatAttacker {
        /// `None` means absent from `attacker_to_ordered_blockers`; `Some(i)`
        /// means present at exact mapping index `i`, including an empty list.
        blocked_order: Option<u32>,
    },
    Effect(FlatEffectRelationDataV2),
    Permission(FlatPermissionRelationDataV2),
    Context(FlatContextRelationDataV2),
    Known {
        owner: FlatRelativePlayerV2,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatRelationV2 {
    pub role: FlatRelationRoleV2,
    pub source_object: Option<u32>,
    pub target_object: Option<u32>,
    pub primary_order: u32,
    pub secondary_order: u32,
    pub associated_order: u32,
    pub payload: FlatRelationPayloadV2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlatPolicyContractDigestsV2 {
    /// Canonical SHA-256 over every generated enum map and the action-reference
    /// role crosswalk. This is semantic identity, not a source-control hash.
    pub mapping_sha256: [u8; 32],
    /// Canonical SHA-256 over the complete classified feature inventory. The
    /// inventory transitively binds the Python feature/encoding contracts and
    /// their authoritative source digest.
    pub feature_inventory_sha256: [u8; 32],
    /// Frozen V1 typed-layout source digest reused by the V2 producer.
    pub base_typed_layout_sha256: [u8; 32],
    /// Byte-for-byte SHA-256 over this explicit V2 typed-layout source file.
    pub overlay_typed_layout_sha256: [u8; 32],
    /// Domain-separated SHA-256 over base and overlay layout digests.
    pub typed_layout_sha256: [u8; 32],
    /// Raw-file SHA-256 over the dedicated narrow V2 action-contract source.
    pub action_contract_source_sha256: [u8; 32],
    /// Canonical-JSON SHA-256 over the V2 action-contract semantics.
    pub action_contract_sha256: [u8; 32],
}

pub const FLAT_POLICY_CONTRACT_DIGESTS_V2: FlatPolicyContractDigestsV2 =
    FlatPolicyContractDigestsV2 {
        mapping_sha256: FLAT_POLICY_MAPPING_SHA256_V2,
        feature_inventory_sha256: FLAT_POLICY_FEATURE_INVENTORY_SHA256_V2,
        base_typed_layout_sha256: FLAT_POLICY_BASE_TYPED_LAYOUT_SHA256_V2,
        overlay_typed_layout_sha256: FLAT_POLICY_OVERLAY_TYPED_LAYOUT_SHA256_V2,
        typed_layout_sha256: FLAT_POLICY_TYPED_LAYOUT_SHA256_V2,
        action_contract_source_sha256: FLAT_ACTION_CONTRACT_SOURCE_SHA256_V2,
        action_contract_sha256: FLAT_ACTION_CONTRACT_SEMANTIC_SHA256_V2,
    };

/// Converts the Rust action-slice's compact eight-role vocabulary into the
/// Python feature projection's ten-role vocabulary.
///
/// The internal map has no plural `attackers` or `blockers` rows. Those remain
/// projection-only ids 7 and 8, so internal `PendingSources` 7 maps to
/// projection `pending_sources` 9. The exhaustive match deliberately makes a
/// new Rust role a compile-time update point rather than silently reusing its
/// discriminant.
pub const fn flat_action_ref_projection_role_id_v2(role: FlatActionRefRoleV1) -> u8 {
    match role {
        FlatActionRefRoleV1::Source => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[0],
        FlatActionRefRoleV1::Candidate => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[1],
        FlatActionRefRoleV1::Card => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[2],
        FlatActionRefRoleV1::Attacker => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[3],
        FlatActionRefRoleV1::Blocker => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[4],
        FlatActionRefRoleV1::TargetObject => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[5],
        FlatActionRefRoleV1::Cards => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[6],
        FlatActionRefRoleV1::PendingSources => FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2[7],
    }
}

/// Model-visible action reference for the scored-policy boundary.
///
/// Unlike [`FlatActionRefV2`], `model_object_index` addresses the typed
/// [`FlatObjectCoreV2`] table. The operational action-object table and its
/// zone-incarnation counters never cross this boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatScorerActionRefV2 {
    pub action_index: u32,
    pub projection_role_id: u8,
    pub order_index: u16,
    pub associated_order: u16,
    pub card_token: u32,
    pub model_object_index: u32,
}

/// Digest-covered scorer vocabulary projected from the operational action
/// slice. The exhaustive conversion below makes every internal action-kind
/// addition a compile-time scorer-contract update point.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum FlatScorerActionKindV2 {
    #[default]
    Pass = 0,
    PlayLand = 1,
    CastSpell = 2,
    ActivateManaAbility = 3,
    ActivateAbility = 4,
    PlotSpell = 5,
    ChooseTarget = 6,
    ChooseCostTarget = 7,
    ChooseCastMode = 8,
    ChooseKicker = 9,
    ChooseSpellMode = 10,
    ChooseEffectOption = 11,
    ChooseEffectTarget = 12,
    FinishEffectSelection = 13,
    ChooseEffectColor = 14,
    ChooseEffectNumber = 15,
    ChooseEffectBoolean = 16,
    FinishTargetSelection = 17,
    ChooseOptionalCostUse = 18,
    ChooseOptionalCostWhich = 19,
    ChooseSpellCopyPayment = 20,
    ChooseSpellCopyRetarget = 21,
    ChooseMadnessCast = 22,
    Discard = 23,
    ChooseAttackerInclusion = 24,
    ChooseBlockerInclusion = 25,
    OrderTriggers = 26,
}

impl From<FlatActionKindV1> for FlatScorerActionKindV2 {
    fn from(kind: FlatActionKindV1) -> Self {
        match kind {
            FlatActionKindV1::Pass => Self::Pass,
            FlatActionKindV1::PlayLand => Self::PlayLand,
            FlatActionKindV1::CastSpell => Self::CastSpell,
            FlatActionKindV1::ActivateManaAbility => Self::ActivateManaAbility,
            FlatActionKindV1::ActivateAbility => Self::ActivateAbility,
            FlatActionKindV1::PlotSpell => Self::PlotSpell,
            FlatActionKindV1::ChooseTarget => Self::ChooseTarget,
            FlatActionKindV1::ChooseCostTarget => Self::ChooseCostTarget,
            FlatActionKindV1::ChooseCastMode => Self::ChooseCastMode,
            FlatActionKindV1::ChooseKicker => Self::ChooseKicker,
            FlatActionKindV1::ChooseSpellMode => Self::ChooseSpellMode,
            FlatActionKindV1::ChooseEffectOption => Self::ChooseEffectOption,
            FlatActionKindV1::ChooseEffectTarget => Self::ChooseEffectTarget,
            FlatActionKindV1::FinishEffectSelection => Self::FinishEffectSelection,
            FlatActionKindV1::ChooseEffectColor => Self::ChooseEffectColor,
            FlatActionKindV1::ChooseEffectNumber => Self::ChooseEffectNumber,
            FlatActionKindV1::ChooseEffectBoolean => Self::ChooseEffectBoolean,
            FlatActionKindV1::FinishTargetSelection => Self::FinishTargetSelection,
            FlatActionKindV1::ChooseOptionalCostUse => Self::ChooseOptionalCostUse,
            FlatActionKindV1::ChooseOptionalCostWhich => Self::ChooseOptionalCostWhich,
            FlatActionKindV1::ChooseSpellCopyPayment => Self::ChooseSpellCopyPayment,
            FlatActionKindV1::ChooseSpellCopyRetarget => Self::ChooseSpellCopyRetarget,
            FlatActionKindV1::ChooseMadnessCast => Self::ChooseMadnessCast,
            FlatActionKindV1::Discard => Self::Discard,
            FlatActionKindV1::ChooseAttackerInclusion => Self::ChooseAttackerInclusion,
            FlatActionKindV1::ChooseBlockerInclusion => Self::ChooseBlockerInclusion,
            FlatActionKindV1::OrderTriggers => Self::OrderTriggers,
        }
    }
}

/// Complete model-visible scalar action row. This deliberately mirrors rather
/// than aliases [`FlatActionCoreV1`], so the typed-layout digest closes every
/// field that can cross the scorer boundary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FlatScorerActionCoreV2 {
    pub kind: FlatScorerActionKindV2,
    pub flags: u16,
    pub ability_index: u8,
    pub remaining: u8,
    pub mode_index: u8,
    pub mode_count: u8,
    pub option_index: u16,
    pub option_count: u16,
    pub selected_count: u16,
    pub min_targets: u16,
    pub max_targets: u16,
    pub number: i32,
    pub minimum: i32,
    pub maximum: i32,
    pub mana_choice: u8,
    pub color: u8,
    pub cast_mode: u8,
    pub cost_kind: u8,
    pub optional_cost_choice: u8,
    pub target_kind: u8,
    pub target_player: u8,
    pub ref_start: u32,
    pub ref_len: u16,
}

impl From<FlatActionCoreV1> for FlatScorerActionCoreV2 {
    fn from(action: FlatActionCoreV1) -> Self {
        let FlatActionCoreV1 {
            kind,
            flags,
            ability_index,
            remaining,
            mode_index,
            mode_count,
            option_index,
            option_count,
            selected_count,
            min_targets,
            max_targets,
            number,
            minimum,
            maximum,
            mana_choice,
            color,
            cast_mode,
            cost_kind,
            optional_cost_choice,
            target_kind,
            target_player,
            ref_start,
            ref_len,
        } = action;
        Self {
            kind: kind.into(),
            flags,
            ability_index,
            remaining,
            mode_index,
            mode_count,
            option_index,
            option_count,
            selected_count,
            min_targets,
            max_targets,
            number,
            minimum,
            maximum,
            mana_choice,
            color,
            cast_mode,
            cost_kind,
            optional_cost_choice,
            target_kind,
            target_player,
            ref_start,
            ref_len,
        }
    }
}

/// Complete model-visible surface of one scored decision packet.
///
/// The private fields and explicit constructor make additions compile-time
/// review points. In particular this view cannot carry a decision binding,
/// authority-bearing action object, seed, zone-change counter, or candidate
/// commitment. [`FLAT_SCORER_VISIBLE_MANIFEST_V2`] names these accessors in
/// their canonical order, and the typed-layout source digest binds both the
/// manifest and this implementation.
#[derive(Clone, Copy)]
pub struct FlatScoringDecisionViewV2<'a> {
    globals: &'a FlatGlobalsV2,
    objects: &'a [FlatObjectCoreV2],
    relations: &'a [FlatRelationV2],
    object_subtypes: &'a [FlatObjectSubtypeV2],
    ability_uses: &'a [FlatObjectAbilityUseV2],
    goads: &'a [FlatObjectGoadV2],
    completed_dungeons: &'a [FlatCompletedDungeonV2],
    effect_subtype_changes: &'a [FlatEffectSubtypeChangeV2],
    context_path_elements: &'a [FlatContextPathElementV2],
    actions: &'a [FlatScorerActionCoreV2],
    action_refs: &'a [FlatScorerActionRefV2],
}

impl<'a> FlatScoringDecisionViewV2<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        globals: &'a FlatGlobalsV2,
        objects: &'a [FlatObjectCoreV2],
        relations: &'a [FlatRelationV2],
        object_subtypes: &'a [FlatObjectSubtypeV2],
        ability_uses: &'a [FlatObjectAbilityUseV2],
        goads: &'a [FlatObjectGoadV2],
        completed_dungeons: &'a [FlatCompletedDungeonV2],
        effect_subtype_changes: &'a [FlatEffectSubtypeChangeV2],
        context_path_elements: &'a [FlatContextPathElementV2],
        actions: &'a [FlatScorerActionCoreV2],
        action_refs: &'a [FlatScorerActionRefV2],
    ) -> Self {
        Self {
            globals,
            objects,
            relations,
            object_subtypes,
            ability_uses,
            goads,
            completed_dungeons,
            effect_subtype_changes,
            context_path_elements,
            actions,
            action_refs,
        }
    }

    pub fn globals(self) -> &'a FlatGlobalsV2 {
        self.globals
    }

    pub fn objects(self) -> &'a [FlatObjectCoreV2] {
        self.objects
    }

    pub fn relations(self) -> &'a [FlatRelationV2] {
        self.relations
    }

    pub fn object_subtypes(self) -> &'a [FlatObjectSubtypeV2] {
        self.object_subtypes
    }

    pub fn ability_uses(self) -> &'a [FlatObjectAbilityUseV2] {
        self.ability_uses
    }

    pub fn goads(self) -> &'a [FlatObjectGoadV2] {
        self.goads
    }

    pub fn completed_dungeons(self) -> &'a [FlatCompletedDungeonV2] {
        self.completed_dungeons
    }

    pub fn effect_subtype_changes(self) -> &'a [FlatEffectSubtypeChangeV2] {
        self.effect_subtype_changes
    }

    pub fn context_path_elements(self) -> &'a [FlatContextPathElementV2] {
        self.context_path_elements
    }

    pub fn actions(self) -> &'a [FlatScorerActionCoreV2] {
        self.actions
    }

    pub fn action_refs(self) -> &'a [FlatScorerActionRefV2] {
        self.action_refs
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlatDecisionBindingV2 {
    pub action_binding: FlatActionDecisionBindingV2,
    pub typed_layout_version: u32,
    pub feature_inventory_version: u32,
    pub enum_mapping_version: u32,
    pub object_group_mapping_version: u32,
    pub relation_role_mapping_version: u32,
    pub context_subrole_mapping_version: u32,
    pub action_ref_projection_role_mapping_version: u32,
    pub contract_digests: FlatPolicyContractDigestsV2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FlatDecisionV2 {
    pub binding: FlatDecisionBindingV2,
    pub globals: FlatGlobalsV2,
    pub active_object_count: u32,
    pub active_relation_count: u32,
    pub active_object_subtype_count: u32,
    pub active_ability_use_count: u32,
    pub active_goad_count: u32,
    pub active_completed_dungeon_count: u32,
    pub active_effect_subtype_change_count: u32,
    pub active_context_path_element_count: u32,
    pub active_action_count: u32,
    pub active_action_ref_count: u32,
    pub active_action_object_count: u32,
}

pub struct FlatDecisionBuffersV2<'a> {
    pub objects: &'a mut [FlatObjectCoreV2],
    pub relations: &'a mut [FlatRelationV2],
    pub object_subtypes: &'a mut [FlatObjectSubtypeV2],
    pub ability_uses: &'a mut [FlatObjectAbilityUseV2],
    pub goads: &'a mut [FlatObjectGoadV2],
    pub completed_dungeons: &'a mut [FlatCompletedDungeonV2],
    pub effect_subtype_changes: &'a mut [FlatEffectSubtypeChangeV2],
    pub context_path_elements: &'a mut [FlatContextPathElementV2],
    pub actions: &'a mut [FlatActionCoreV1],
    pub action_refs: &'a mut [FlatActionRefV2],
    /// Operational/binding-only PR27 table.  `FlatActionRefV2::object_index`
    /// indexes this table and never the model-visible `objects` table.
    pub action_objects: &'a mut [FlatActionObjectV2],
}

/// Crate-private ownership bridge for the scored rollout. Unlike
/// [`FlatDecisionBuffersV2`], these destinations are swapped with the
/// encoder's already-validated scorer-safe tables instead of copied.
pub(crate) struct FlatScoringOwnedBuffersV2<'a> {
    pub objects: &'a mut Vec<FlatObjectCoreV2>,
    pub relations: &'a mut Vec<FlatRelationV2>,
    pub object_subtypes: &'a mut Vec<FlatObjectSubtypeV2>,
    pub ability_uses: &'a mut Vec<FlatObjectAbilityUseV2>,
    pub goads: &'a mut Vec<FlatObjectGoadV2>,
    pub completed_dungeons: &'a mut Vec<FlatCompletedDungeonV2>,
    pub effect_subtype_changes: &'a mut Vec<FlatEffectSubtypeChangeV2>,
    pub context_path_elements: &'a mut Vec<FlatContextPathElementV2>,
    pub actions: &'a mut Vec<FlatScorerActionCoreV2>,
    pub action_refs: &'a mut Vec<FlatScorerActionRefV2>,
}

/// Test-only ownership bridge for declared synthetic full-tensor fixtures.
///
/// This deliberately reuses the production observation encoder instead of
/// hand-maintaining a second flat-table construction in the fixture emitter.
#[cfg(test)]
pub(crate) struct FlatObservationOwnedTablesV2 {
    pub globals: FlatGlobalsV2,
    pub objects: Vec<FlatObjectCoreV2>,
    pub relations: Vec<FlatRelationV2>,
    pub object_subtypes: Vec<FlatObjectSubtypeV2>,
    pub ability_uses: Vec<FlatObjectAbilityUseV2>,
    pub goads: Vec<FlatObjectGoadV2>,
    pub completed_dungeons: Vec<FlatCompletedDungeonV2>,
    pub effect_subtype_changes: Vec<FlatEffectSubtypeChangeV2>,
    pub context_path_elements: Vec<FlatContextPathElementV2>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlatDecisionErrorV2 {
    Action(FlatActionDecisionSliceErrorV1),
    ObservationContract,
    UnsupportedVisibleObservation,
    InvalidReference,
    InconsistentReference,
    ScorerBindingMismatch,
    FutureTurnRelation,
    CheckedIntegerRange,
    InsufficientObjectCapacity { required: usize, available: usize },
    InsufficientRelationCapacity { required: usize, available: usize },
    InsufficientObjectSubtypeCapacity { required: usize, available: usize },
    InsufficientAbilityUseCapacity { required: usize, available: usize },
    InsufficientGoadCapacity { required: usize, available: usize },
    InsufficientCompletedDungeonCapacity { required: usize, available: usize },
    InsufficientEffectSubtypeCapacity { required: usize, available: usize },
    InsufficientContextPathCapacity { required: usize, available: usize },
    InsufficientActionCapacity { required: usize, available: usize },
    InsufficientActionRefCapacity { required: usize, available: usize },
    InsufficientActionObjectCapacity { required: usize, available: usize },
}

impl From<FlatActionDecisionSliceErrorV1> for FlatDecisionErrorV2 {
    fn from(value: FlatActionDecisionSliceErrorV1) -> Self {
        Self::Action(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PrivateObjectKeyV2 {
    arena_id: u32,
    zone_change_count: u32,
    card_token: u32,
    owner: FlatRelativePlayerV2,
    controller: FlatRelativePlayerV2,
    zone: FlatZoneV2,
    historical_kind: u8,
}

#[derive(Default)]
pub struct FlatDecisionEncoderV2 {
    cached_binding: Option<FlatActionDecisionBindingV2>,
    hand_knowledge_by_name_v2: bool,
    unlinked_hand_stack_sources: Vec<(u32, u32)>,
    unlinked_pending_hand_source: Option<u32>,
    unlinked_hand_paid_costs: Vec<((u32, u32), u32)>,
    globals: FlatGlobalsV2,
    objects: Vec<FlatObjectCoreV2>,
    object_keys: Vec<Option<PrivateObjectKeyV2>>,
    face_down_identities: Vec<crate::rl::FaceDownCardKnowledgeV1>,
    relations: Vec<FlatRelationV2>,
    object_subtypes: Vec<FlatObjectSubtypeV2>,
    ability_uses: Vec<FlatObjectAbilityUseV2>,
    goads: Vec<FlatObjectGoadV2>,
    completed_dungeons: Vec<FlatCompletedDungeonV2>,
    effect_subtype_changes: Vec<FlatEffectSubtypeChangeV2>,
    context_path_elements: Vec<FlatContextPathElementV2>,
    actions: Vec<FlatActionCoreV1>,
    action_refs: Vec<FlatActionRefV2>,
    action_objects: Vec<FlatActionObjectV2>,
    action_object_to_model_object: Vec<u32>,
    claimed_model_objects: Vec<bool>,
    scorer_actions: Vec<FlatScorerActionCoreV2>,
    scorer_action_refs: Vec<FlatScorerActionRefV2>,
    /// Present only during the separately versioned V3 builder. V2 never
    /// obtains a mapping for its deliberately unsupported authority groups.
    v3_action_objects: Option<Vec<(FlatActionObjectV2, u32)>>,
}

fn relative_player(seat: PlayerSeatV1, actor: PlayerSeatV1) -> FlatRelativePlayerV2 {
    if seat == actor {
        FlatRelativePlayerV2::SelfPlayer
    } else {
        FlatRelativePlayerV2::Opponent
    }
}

fn optional_relative_player(
    seat: Option<PlayerSeatV1>,
    actor: PlayerSeatV1,
) -> FlatRelativePlayerV2 {
    seat.map_or(FlatRelativePlayerV2::None, |value| {
        relative_player(value, actor)
    })
}

fn seat_index(seat: PlayerSeatV1) -> usize {
    match seat {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}

fn opponent(seat: PlayerSeatV1) -> PlayerSeatV1 {
    match seat {
        PlayerSeatV1::P0 => PlayerSeatV1::P1,
        PlayerSeatV1::P1 => PlayerSeatV1::P0,
    }
}

fn flat_zone(zone: Zone) -> FlatZoneV2 {
    match zone {
        Zone::Library => FlatZoneV2::Library,
        Zone::Hand => FlatZoneV2::Hand,
        Zone::Battlefield => FlatZoneV2::Battlefield,
        Zone::Graveyard => FlatZoneV2::Graveyard,
        Zone::Stack => FlatZoneV2::Stack,
        Zone::Exile => FlatZoneV2::Exile,
        Zone::Command => FlatZoneV2::Command,
    }
}

fn flat_phase(phase: ZoneIndependentStepV1) -> FlatPhaseV2 {
    match phase {
        ZoneIndependentStepV1::Untap => FlatPhaseV2::Untap,
        ZoneIndependentStepV1::Upkeep => FlatPhaseV2::Upkeep,
        ZoneIndependentStepV1::Draw => FlatPhaseV2::Draw,
        ZoneIndependentStepV1::Main1 => FlatPhaseV2::Main1,
        ZoneIndependentStepV1::BeginCombat => FlatPhaseV2::BeginCombat,
        ZoneIndependentStepV1::DeclareAttackers => FlatPhaseV2::DeclareAttackers,
        ZoneIndependentStepV1::DeclareBlockers => FlatPhaseV2::DeclareBlockers,
        ZoneIndependentStepV1::CombatDamage => FlatPhaseV2::CombatDamage,
        ZoneIndependentStepV1::EndCombat => FlatPhaseV2::EndCombat,
        ZoneIndependentStepV1::Main2 => FlatPhaseV2::Main2,
        ZoneIndependentStepV1::End => FlatPhaseV2::End,
        ZoneIndependentStepV1::Cleanup => FlatPhaseV2::Cleanup,
    }
}

fn flat_color(color: ManaColor) -> FlatManaColorV2 {
    match color {
        ManaColor::W => FlatManaColorV2::White,
        ManaColor::U => FlatManaColorV2::Blue,
        ManaColor::B => FlatManaColorV2::Black,
        ManaColor::R => FlatManaColorV2::Red,
        ManaColor::G => FlatManaColorV2::Green,
        ManaColor::C => FlatManaColorV2::Colorless,
    }
}

fn turn_relation(
    value: Option<u32>,
    current_turn: u32,
) -> Result<FlatTurnRelationV2, FlatDecisionErrorV2> {
    match value {
        None => Ok(FlatTurnRelationV2::Absent),
        Some(value) if value == current_turn => Ok(FlatTurnRelationV2::ThisTurn),
        Some(value) if value < current_turn => Ok(FlatTurnRelationV2::EarlierTurn),
        Some(_) => Err(FlatDecisionErrorV2::FutureTurnRelation),
    }
}

fn card_token(card_db_id: u16) -> u32 {
    u32::from(card_db_id) + 1
}

fn canonical_json_u16_lexical_key(value: u16) -> [u8; 5] {
    let mut reversed = [0_u8; 5];
    let mut value = value;
    let mut length = 0;
    loop {
        reversed[length] = b'0' + u8::try_from(value % 10).expect("one decimal digit fits u8");
        length += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    let mut lexical = [0_u8; 5];
    for index in 0..length {
        lexical[index] = reversed[length - index - 1];
    }
    lexical
}

fn canonical_relative_player_string_order(seat: PlayerSeatV1, actor: PlayerSeatV1) -> u8 {
    match relative_player(seat, actor) {
        // Python sorts canonical JSON strings, where "opponent" precedes
        // "self". `None` cannot occur in a stable card reference.
        FlatRelativePlayerV2::Opponent => 0,
        FlatRelativePlayerV2::SelfPlayer => 1,
        FlatRelativePlayerV2::None => 2,
    }
}

fn canonical_zone_string_order(zone: Zone) -> u8 {
    match zone {
        Zone::Battlefield => 0,
        Zone::Command => 1,
        Zone::Exile => 2,
        Zone::Graveyard => 3,
        Zone::Hand => 4,
        Zone::Library => 5,
        Zone::Stack => 6,
    }
}

fn canonical_known_hand_cards(cards: &[CardPrivateV1], actor: PlayerSeatV1) -> Vec<&CardPrivateV1> {
    let mut canonical: Vec<_> = cards.iter().collect();
    canonical.sort_by_key(|card| {
        (
            canonical_json_u16_lexical_key(card.stable.card_db_id),
            canonical_relative_player_string_order(card.stable.controller, actor),
            canonical_relative_player_string_order(card.stable.owner, actor),
            canonical_zone_string_order(card.stable.zone),
        )
    });
    canonical
}

fn cast_mode_id(value: CastMode) -> u8 {
    match value {
        CastMode::Normal => 1,
        CastMode::Alternative => 2,
    }
}

fn cast_method_id(value: CastMethodV4) -> u8 {
    match value {
        CastMethodV4::Normal => 1,
        CastMethodV4::Alternative => 2,
        CastMethodV4::Flashback => 3,
        CastMethodV4::Madness => 4,
        CastMethodV4::Plotted => 5,
        CastMethodV4::Escape => 6,
        CastMethodV4::Bestow => 7,
        CastMethodV4::Omen => 8,
    }
}

fn engine_stage_id(value: EngineDecisionStageV2) -> u8 {
    match value {
        EngineDecisionStageV2::Priority => 0,
        EngineDecisionStageV2::PendingCast => 1,
        EngineDecisionStageV2::PendingActivation => 2,
        EngineDecisionStageV2::PendingDiscard => 3,
        EngineDecisionStageV2::PendingOptionalCost => 4,
        EngineDecisionStageV2::PendingOptionalCostSacrifice => 5,
        EngineDecisionStageV2::PendingSpellCopy => 6,
        EngineDecisionStageV2::PendingEffect => 7,
        EngineDecisionStageV2::PendingTriggers => 8,
        EngineDecisionStageV2::Halted => 9,
    }
}

fn surface_stage_id(value: SurfaceDecisionStageV2) -> u8 {
    match value {
        SurfaceDecisionStageV2::Priority => 0,
        SurfaceDecisionStageV2::DeclareBlockersForAttacker => 1,
        SurfaceDecisionStageV2::DiscardPick => 2,
        SurfaceDecisionStageV2::OptionalCostUse => 3,
        SurfaceDecisionStageV2::OptionalCostWhich => 4,
    }
}

fn policy_stage_id(value: PolicySurfaceStageV5) -> u8 {
    match value {
        PolicySurfaceStageV5::Surface => 0,
        PolicySurfaceStageV5::AttackerInclusion => 1,
        PolicySurfaceStageV5::BlockerInclusion => 2,
    }
}

fn discard_resume_id(value: DiscardResumeSemanticV2) -> Result<u8, FlatDecisionErrorV2> {
    Ok(match value {
        DiscardResumeSemanticV2::None => 0,
        DiscardResumeSemanticV2::FinishCast => 1,
        DiscardResumeSemanticV2::FinishActivation => 2,
        DiscardResumeSemanticV2::FinishSpellResolution => 3,
        DiscardResumeSemanticV2::FinishOptionalCost => 4,
        DiscardResumeSemanticV2::TimeStopCleanupV68 => {
            return Err(FlatDecisionErrorV2::ObservationContract)
        }
    })
}

fn spell_copy_stage_id(value: SpellCopyStageV2) -> u8 {
    match value {
        SpellCopyStageV2::Payment => 0,
        SpellCopyStageV2::Retarget => 1,
        SpellCopyStageV2::Target => 2,
    }
}

fn stack_kind_id(value: StackItemKindV2) -> u8 {
    match value {
        StackItemKindV2::Spell => 0,
        StackItemKindV2::ActivatedAbility => 1,
        StackItemKindV2::TriggeredAbility => 2,
        StackItemKindV2::MadnessOffer => 3,
    }
}

fn effect_duration_id(value: EffectDurationV2) -> u8 {
    match value {
        EffectDurationV2::EndOfTurn => 0,
        EffectDurationV2::UntilControllersNextTurn => 1,
        EffectDurationV2::WhileAttached => 2,
        EffectDurationV2::WhileSourcePresent => 3,
    }
}

fn target_purpose_id(value: TargetSelectionPurposeV4) -> u8 {
    match value {
        TargetSelectionPurposeV4::EffectTargets => 0,
        TargetSelectionPurposeV4::CardSelection => 1,
        TargetSelectionPurposeV4::PermanentSelection => 2,
        TargetSelectionPurposeV4::PlayerSelection => 3,
        TargetSelectionPurposeV4::DamageDivision => 4,
        TargetSelectionPurposeV4::CostPayment => 5,
        TargetSelectionPurposeV4::LibraryOrder => 6,
        TargetSelectionPurposeV4::SearchResult => 7,
    }
}

fn boolean_purpose_id(value: BooleanChoicePurposeV4) -> u8 {
    match value {
        BooleanChoicePurposeV4::OptionalEffect => 0,
        BooleanChoicePurposeV4::Shuffle => 1,
        BooleanChoicePurposeV4::PayCost => 2,
    }
}

fn ability_kind_id(value: AbilityKindV4) -> u8 {
    match value {
        AbilityKindV4::Mana => 0,
        AbilityKindV4::Activated => 1,
    }
}

fn target_parts(
    target: &TargetRefV1,
    actor: PlayerSeatV1,
) -> (FlatTargetKindV2, FlatRelativePlayerV2) {
    match target {
        TargetRefV1::StackItem { .. } => {
            unreachable!("fixed policy rejects stack item targets before encoding")
        }
        TargetRefV1::Player { player } => {
            (FlatTargetKindV2::Player, relative_player(*player, actor))
        }
        TargetRefV1::Object { .. } => (FlatTargetKindV2::Object, FlatRelativePlayerV2::None),
    }
}

fn usize_u32(value: usize) -> Result<u32, FlatDecisionErrorV2> {
    u32::try_from(value).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)
}

fn usize_u64(value: usize) -> Result<u64, FlatDecisionErrorV2> {
    u64::try_from(value).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)
}

fn context_object_ordinal(context: FlatContextKindV2, order: u32) -> u32 {
    0x8000_0000 | (u32::from(context as u8) << 16) | order
}

impl FlatDecisionEncoderV2 {
    fn clear_typed_cache(&mut self, state: &crate::state::GameState) {
        self.v3_action_objects = None;
        self.cached_binding = None;
        self.hand_knowledge_by_name_v2 = state.hand_knowledge_by_name_v2;
        self.unlinked_hand_stack_sources.clear();
        self.unlinked_pending_hand_source = None;
        self.unlinked_hand_paid_costs.clear();
        self.globals = FlatGlobalsV2::default();
        self.objects.clear();
        self.object_keys.clear();
        self.face_down_identities.clear();
        self.relations.clear();
        self.object_subtypes.clear();
        self.ability_uses.clear();
        self.goads.clear();
        self.completed_dungeons.clear();
        self.effect_subtype_changes.clear();
        self.context_path_elements.clear();
        self.actions.clear();
        self.action_refs.clear();
        self.action_objects.clear();
        self.action_object_to_model_object.clear();
        self.claimed_model_objects.clear();
        self.scorer_actions.clear();
        self.scorer_action_refs.clear();
    }

    fn private_key(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        historical_kind: u8,
    ) -> PrivateObjectKeyV2 {
        let definition = self
            .face_down_identities
            .iter()
            .find(|known| known.object == *stable)
            .map_or(stable.card_db_id, |known| known.card_db_id);
        PrivateObjectKeyV2 {
            arena_id: stable.arena_id,
            zone_change_count: stable.zone_change_count,
            card_token: card_token(definition),
            owner: relative_player(stable.owner, actor),
            controller: relative_player(stable.controller, actor),
            zone: flat_zone(stable.zone),
            historical_kind,
        }
    }

    fn resolve_live(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let wanted = self.private_key(stable, actor, 0);
        let mut same_incarnation = false;
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id == wanted.arena_id
                && key.zone_change_count == wanted.zone_change_count
                && key.historical_kind == 0
            {
                same_incarnation = true;
                if key.card_token == wanted.card_token
                    && key.owner == wanted.owner
                    && key.controller == wanted.controller
                    && key.zone == wanted.zone
                {
                    return usize_u32(index);
                }
            }
        }
        if same_incarnation {
            Err(FlatDecisionErrorV2::InconsistentReference)
        } else {
            Err(FlatDecisionErrorV2::InvalidReference)
        }
    }

    fn resolve_reference(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let wanted = self.private_key(stable, actor, 0);
        if self.v3_action_objects.is_some() {
            // A V3 historical source can capture an ability's controller
            // independently of the live permanent's controller. Resolve its
            // exact validated view before applying the frozen V2 rules.
            for (index, key) in self.object_keys.iter().enumerate() {
                if key.is_some_and(|key| {
                    key.arena_id == wanted.arena_id
                        && key.zone_change_count == wanted.zone_change_count
                        && key.card_token == wanted.card_token
                        && key.owner == wanted.owner
                        && key.controller == wanted.controller
                        && key.zone == wanted.zone
                }) {
                    return usize_u32(index);
                }
            }
        }
        if let Ok(index) = self.resolve_live(stable, actor) {
            return Ok(index);
        }
        let mut found = None;
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id == wanted.arena_id && key.zone_change_count == wanted.zone_change_count
            {
                if key.card_token != wanted.card_token
                    || key.owner != wanted.owner
                    || key.controller != wanted.controller
                    || key.zone != wanted.zone
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                if found.is_none() {
                    found = Some(usize_u32(index)?);
                }
            }
        }
        found.ok_or(FlatDecisionErrorV2::InvalidReference)
    }

    fn resolve_historical_stack_target(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
    ) -> Result<u32, FlatDecisionErrorV2> {
        self.resolve_historical_stack_target_common(stable, actor, false)
    }

    fn resolve_historical_stack_target_common(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        version3: bool,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let kind = if version3 {
            HISTORICAL_STACK_TARGET_KIND_V3
        } else {
            HISTORICAL_STACK_TARGET_KIND_V1
        };
        let wanted = self.private_key(stable, actor, kind);
        let mut found = None;
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id == wanted.arena_id
                && key.zone_change_count == wanted.zone_change_count
                && (key.historical_kind == 0 || key.historical_kind == kind)
            {
                if key.card_token != wanted.card_token
                    || key.owner != wanted.owner
                    || key.zone != wanted.zone
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                if found.is_none() {
                    found = Some(usize_u32(index)?);
                }
            }
        }
        if !(matches!(wanted.zone, FlatZoneV2::Battlefield | FlatZoneV2::Stack)
            || version3 && wanted.zone == FlatZoneV2::Graveyard)
        {
            return Err(FlatDecisionErrorV2::InvalidReference);
        }
        found.ok_or(FlatDecisionErrorV2::InvalidReference)
    }

    fn resolve_paid_cost_reference(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        stack_index: u32,
        paid_position: u32,
    ) -> Result<u32, FlatDecisionErrorV2> {
        if let Some(index) = self
            .unlinked_hand_paid_costs
            .iter()
            .find_map(|&(position, index)| {
                (position == (stack_index, paid_position)).then_some(index)
            })
        {
            return Ok(index);
        }
        let wanted = self.private_key(stable, actor, HISTORICAL_PAID_COST_KIND_V1);
        let mut found = None;
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id == wanted.arena_id
                && key.zone_change_count == wanted.zone_change_count
                && matches!(key.historical_kind, 0 | HISTORICAL_PAID_COST_KIND_V1)
            {
                if key.card_token != wanted.card_token
                    || key.owner != wanted.owner
                    || key.controller != wanted.controller
                    || key.zone != wanted.zone
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                if found.replace(usize_u32(index)?).is_some() {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
            }
        }
        found.ok_or(FlatDecisionErrorV2::InvalidReference)
    }

    fn resolve_finalized_chosen_cost(
        &self,
        cost: &crate::policy_observation_v6::FinalizedChosenCreatureCostV6,
        actor: PlayerSeatV1,
    ) -> Result<u32, FlatDecisionErrorV2> {
        if self.is_unlinked_hand_source(&cost.chosen, actor) {
            self.resolve_paid_cost_reference(&cost.chosen, actor, cost.stack_index, 0)
        } else {
            self.resolve_reference(&cost.chosen, actor)
        }
    }

    fn add_private_card(
        &mut self,
        card: &CardPrivateV1,
        actor: PlayerSeatV1,
        group: FlatObjectGroupV2,
        source_kind: FlatObjectSourceKindV2,
        ordinal: u32,
        historical_kind: u8,
    ) -> Result<u32, FlatDecisionErrorV2> {
        self.add_stable(
            &card.stable,
            actor,
            group,
            source_kind,
            ordinal,
            historical_kind,
        )
    }

    fn add_stable(
        &mut self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        group: FlatObjectGroupV2,
        source_kind: FlatObjectSourceKindV2,
        ordinal: u32,
        historical_kind: u8,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let wanted = self.private_key(stable, actor, historical_kind);
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id == wanted.arena_id && key.zone_change_count == wanted.zone_change_count
            {
                if key.card_token != wanted.card_token
                    || key.owner != wanted.owner
                    || key.zone != wanted.zone
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                if key.historical_kind != historical_kind
                    && key.historical_kind != 0
                    && historical_kind != 0
                {
                    continue;
                }
                if !matches!(
                    historical_kind,
                    HISTORICAL_STACK_TARGET_KIND_V1 | HISTORICAL_STACK_TARGET_KIND_V3
                ) && key.controller != wanted.controller
                {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                return usize_u32(index);
            }
        }
        if historical_kind == HISTORICAL_STACK_TARGET_KIND_V1
            && !matches!(wanted.zone, FlatZoneV2::Battlefield | FlatZoneV2::Stack)
        {
            return Err(FlatDecisionErrorV2::InvalidReference);
        }
        if historical_kind == HISTORICAL_STACK_TARGET_KIND_V3
            && !matches!(
                wanted.zone,
                FlatZoneV2::Battlefield | FlatZoneV2::Stack | FlatZoneV2::Graveyard
            )
        {
            return Err(FlatDecisionErrorV2::InvalidReference);
        }
        let index = usize_u32(self.objects.len())?;
        self.objects.push(FlatObjectCoreV2 {
            card_token: wanted.card_token,
            group,
            source_kind,
            visible_ordinal: ordinal,
            owner: wanted.owner,
            controller: wanted.controller,
            zone: Some(wanted.zone),
            ..FlatObjectCoreV2::default()
        });
        self.object_keys.push(Some(wanted));
        Ok(index)
    }

    fn add_public_card(
        &mut self,
        card: &CardPublicV2,
        actor: PlayerSeatV1,
        group: FlatObjectGroupV2,
        ordinal: u32,
        current_turn: u32,
    ) -> Result<u32, FlatDecisionErrorV2> {
        // Oil and net counters stay fatal, and are checked first so a card that
        // also carries charge counters is never retried.
        if card.counters.oil != 0 || card.counters.net != 0 {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        if card.counters.charge != 0 {
            return Err(FlatDecisionErrorV2::UnsupportedVisibleObservation);
        }
        let index = self.add_stable(
            &card.stable,
            actor,
            group,
            FlatObjectSourceKindV2::Card,
            ordinal,
            0,
        )?;
        let object = self
            .objects
            .get_mut(usize::try_from(index).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?)
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
        if object.card_details_present {
            return Ok(index);
        }
        let characteristics = &card.characteristics;
        let keywords = &characteristics.effective_keywords;
        let subtype_start = usize_u32(self.object_subtypes.len())?;
        for (order, &subtype_id) in characteristics.effective_subtype_ids.iter().enumerate() {
            self.object_subtypes.push(FlatObjectSubtypeV2 {
                object_index: index,
                order: usize_u32(order)?,
                subtype_id,
            });
        }
        let ability_use_start = usize_u32(self.ability_uses.len())?;
        for (order, ability) in card.ability_uses_this_turn.iter().enumerate() {
            self.ability_uses.push(FlatObjectAbilityUseV2 {
                object_index: index,
                order: usize_u32(order)?,
                ability_kind: ability_kind_id(ability.ability_kind),
                ability_index: ability.ability_index,
                uses: ability.uses,
            });
        }
        let goad_start = usize_u32(self.goads.len())?;
        let mut canonical_goads = card.goaded_by.clone();
        canonical_goads.sort_unstable_by_key(|goad| {
            (
                relative_player(goad.player, actor) as u8,
                goad.expires_at_turn,
            )
        });
        for (order, goad) in canonical_goads.iter().enumerate() {
            let expires_after_turns = goad
                .expires_at_turn
                .checked_sub(current_turn)
                .ok_or(FlatDecisionErrorV2::FutureTurnRelation)?;
            self.goads.push(FlatObjectGoadV2 {
                object_index: index,
                order: usize_u32(order)?,
                player: relative_player(goad.player, actor),
                expires_after_turns,
            });
        }
        *object = FlatObjectCoreV2 {
            card_details_present: true,
            tapped: card.tapped,
            summoning_sick: card.summoning_sick,
            damage: card.damage,
            counters: [
                card.counters.plus1_plus1,
                card.counters.minus1_minus1,
                card.counters.minus0_minus1,
                card.counters.stun,
                card.counters.lore,
            ],
            plotted_turn: turn_relation(card.plotted_turn, current_turn)?,
            is_token: card.is_token,
            face_index: card.face_index,
            chosen_color: card.chosen_color.map(flat_color),
            entered_battlefield_turn: turn_relation(card.entered_battlefield_turn, current_turn)?,
            skip_next_untap: card.skip_next_untap,
            type_flags: [
                characteristics.type_flags.land,
                characteristics.type_flags.creature,
                characteristics.type_flags.instant,
                characteristics.type_flags.sorcery,
                characteristics.type_flags.artifact,
                characteristics.type_flags.enchantment,
            ],
            base_power: characteristics.base_power,
            base_toughness: characteristics.base_toughness,
            effective_power: characteristics.effective_power,
            effective_toughness: characteristics.effective_toughness,
            effective_color_mask: characteristics.effective_color_mask,
            keyword_flags: [
                keywords.flying,
                keywords.reach,
                keywords.haste,
                keywords.vigilance,
                keywords.trample,
                keywords.first_strike,
                keywords.double_strike,
                keywords.deathtouch,
                keywords.menace,
                keywords.defender,
                keywords.lifelink,
                keywords.hexproof,
                keywords.indestructible,
                keywords.protection_from_monocolored,
            ],
            ward_generic: keywords.ward_generic,
            minimum_blockers: keywords.minimum_blockers,
            landwalk_mask: keywords.landwalk_mask,
            subtype_start,
            subtype_count: usize_u32(characteristics.effective_subtype_ids.len())?,
            ability_use_start,
            ability_use_count: usize_u32(card.ability_uses_this_turn.len())?,
            goad_start,
            goad_count: usize_u32(canonical_goads.len())?,
            ..*object
        };
        Ok(index)
    }

    fn add_context_object(
        &mut self,
        group: FlatObjectGroupV2,
        source_kind: FlatObjectSourceKindV2,
        ordinal: u32,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let index = usize_u32(self.objects.len())?;
        self.objects.push(FlatObjectCoreV2 {
            group,
            source_kind,
            visible_ordinal: ordinal,
            owner: FlatRelativePlayerV2::None,
            controller: FlatRelativePlayerV2::None,
            ..FlatObjectCoreV2::default()
        });
        self.object_keys.push(None);
        Ok(index)
    }

    fn append_context_elements(
        &mut self,
        context: FlatContextKindV2,
        context_order: u32,
        kind: FlatContextElementKindV2,
        values: impl IntoIterator<Item = u16>,
    ) -> Result<(u32, u32), FlatDecisionErrorV2> {
        let start = usize_u32(self.context_path_elements.len())?;
        let mut count = 0_u32;
        for value in values {
            self.context_path_elements.push(FlatContextPathElementV2 {
                context,
                context_order,
                kind,
                order: count,
                value,
            });
            count = count
                .checked_add(1)
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        }
        Ok((start, count))
    }

    fn build_globals(
        &mut self,
        observation: &impl FlatCommonObservation,
    ) -> Result<(), FlatDecisionErrorV2> {
        let observation = observation.flat_common();
        if observation
            .projection
            .creatures_attacked_this_turn
            .is_some()
            || observation.projection.poison_counters.is_some()
            || observation.projection.ninja_emblems.is_some()
            || observation.projection.poison_prevention.is_some()
            || observation
                .projection
                .surface
                .exile_play_permissions
                .iter()
                .any(|permission| {
                    permission.without_mana_cost.0
                        || matches!(
                            permission.expiry,
                            PlayPermissionExpiryV2::UntilHoldersNextEndStep
                        )
                })
            || observation.projection.restricted_mana.is_some()
            || observation.projection.surface.stack.iter().any(|item| {
                item.granted_ability.is_some()
                    || item.counter_distribution.is_some()
                    || item.counter_transfer.is_some()
            })
            || observation
                .projection
                .surface
                .battlefield
                .iter()
                .flatten()
                .chain(observation.projection.surface.graveyards.iter().flatten())
                .chain(observation.projection.surface.exile.iter())
                .any(|card| {
                    card.creature_upgrade.is_some()
                        || card.characteristics.effective_identity.is_some()
                        || card.characteristics.base_pt_until_end_of_turn.is_some()
                        || card.characteristics.legend_rules.is_some()
                        || card.characteristics.legend_return_sources.is_some()
                })
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        let actor = observation.acting_player;
        let p = &observation.projection.surface;
        let seats = [actor, opponent(actor)];
        let mut players = [FlatPlayerGlobalsV2::default(); 2];
        for (relative_index, seat) in seats.into_iter().enumerate() {
            let absolute_index = seat_index(seat);
            let status = &p.player_status[absolute_index];
            let completed_dungeon_start = usize_u32(self.completed_dungeons.len())?;
            for (order, &dungeon_id) in status.dungeon.completed_dungeons.iter().enumerate() {
                self.completed_dungeons.push(FlatCompletedDungeonV2 {
                    player: relative_player(seat, actor),
                    order: usize_u32(order)?,
                    dungeon_id,
                });
            }
            players[relative_index] = FlatPlayerGlobalsV2 {
                life: p.life_totals[absolute_index],
                mana: p.mana_pools[absolute_index],
                hand_count: usize_u64(p.hand_counts[absolute_index])?,
                library_count: usize_u64(p.library_counts[absolute_index])?,
                has_lost: status.has_lost,
                lands_played_this_turn: status.lands_played_this_turn,
                drew_from_empty: status.drew_from_empty,
                draws_this_turn: status.draws_this_turn,
                spells_cast_this_turn: status.spells_cast_this_turn,
                dungeon_id: status.dungeon.dungeon_id,
                room_id: status.dungeon.room_id,
                completed_dungeon_start,
                completed_dungeon_count: usize_u32(status.dungeon.completed_dungeons.len())?,
            };
        }

        let engine = &p.engine_context;
        if engine.pending_activation.as_ref().is_some_and(|pending| {
            pending.crew_finished
                || pending.loyalty_x.is_some()
                || pending.granted_ability.is_some()
        }) || engine.pending_triggers.iter().any(|pending| {
            pending.counter_distribution.is_some() || pending.counter_transfer.is_some()
        }) {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        let pending_cast = engine
            .pending_cast
            .as_ref()
            .map(
                |pending| -> Result<FlatPendingCastGlobalsV2, FlatDecisionErrorV2> {
                    Ok(FlatPendingCastGlobalsV2 {
                        source_present: pending.source.is_some(),
                        controller: relative_player(pending.controller, actor),
                        chosen_target_count: usize_u32(pending.chosen_targets.len())?,
                        is_flashback: pending.is_flashback,
                        cast_mode: pending.cast_mode.map_or(0, cast_mode_id),
                        discarded_present: pending.additional_cost_discarded.is_some(),
                        discarded_count: usize_u32(
                            pending
                                .additional_cost_discarded
                                .as_ref()
                                .map_or(0, Vec::len),
                        )?,
                        mode_chosen: pending.mode_chosen,
                        origin_zone: flat_zone(pending.origin_zone),
                        sacrificed_count: usize_u32(pending.sacrifice_chosen.len())?,
                        kicked: pending.kicked,
                    })
                },
            )
            .transpose()?;
        let pending_activation = engine
            .pending_activation
            .as_ref()
            .map(
                |pending| -> Result<FlatPendingActivationGlobalsV2, FlatDecisionErrorV2> {
                    Ok(FlatPendingActivationGlobalsV2 {
                        source_present: pending.source.is_some(),
                        controller: relative_player(pending.controller, actor),
                        ability_index: pending.ability_index,
                        chosen_target_count: usize_u32(pending.chosen_targets.len())?,
                        discard_paid_present: pending.cost_discard_paid.is_some(),
                        discard_paid_count: usize_u32(
                            pending.cost_discard_paid.as_ref().map_or(0, Vec::len),
                        )?,
                    })
                },
            )
            .transpose()?;
        let pending_discard = engine
            .pending_discard
            .as_ref()
            .map(|pending| {
                Ok::<_, FlatDecisionErrorV2>(FlatPendingDiscardGlobalsV2 {
                    player: relative_player(pending.player, actor),
                    count: pending.count,
                    resume_stage: discard_resume_id(pending.resume_stage)?,
                    resume_source_present: pending.resume_source.is_some(),
                })
            })
            .transpose()?;
        let pending_optional_cost =
            engine
                .pending_optional_cost
                .as_ref()
                .map(|pending| FlatPendingOptionalCostGlobalsV2 {
                    player: relative_player(pending.player, actor),
                    source_present: pending.source.is_some(),
                    discard_cards: pending.discard_cards,
                    sacrifice_lands: pending.sacrifice_lands,
                    discard_payable: pending.discard_payable,
                    sacrifice_payable: pending.sacrifice_payable,
                    spell_resume_source_present: pending.spell_resume_source.is_some(),
                    spell_resume_zone: pending.spell_resume_zone.map(flat_zone),
                });
        let pending_optional_sacrifice = engine
            .pending_optional_cost_sacrifice
            .as_ref()
            .map(
                |pending| -> Result<FlatPendingOptionalSacrificeGlobalsV2, FlatDecisionErrorV2> {
                    Ok(FlatPendingOptionalSacrificeGlobalsV2 {
                        player: relative_player(pending.player, actor),
                        source_present: pending.source.is_some(),
                        remaining: pending.remaining,
                        chosen_count: usize_u32(pending.chosen.len())?,
                        spell_resume_source_present: pending.spell_resume_source.is_some(),
                        spell_resume_zone: pending.spell_resume_zone.map(flat_zone),
                    })
                },
            )
            .transpose()?;
        if engine.pending_spell_copy.as_ref().is_some_and(|pending| {
            matches!(pending.inherited_target, TargetRefV1::StackItem { .. })
        }) {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        let pending_spell_copy = engine.pending_spell_copy.as_ref().map(|pending| {
            let (inherited_target_kind, inherited_target_player) =
                target_parts(&pending.inherited_target, actor);
            FlatPendingSpellCopyGlobalsV2 {
                parent_present: pending.parent.is_some(),
                player: relative_player(pending.player, actor),
                inherited_target_kind,
                inherited_target_player,
                stage: spell_copy_stage_id(pending.stage),
                copy_present: pending.copy.is_some(),
            }
        });
        let pending_effect = if let Some(pending) = &engine.pending_effect {
            let choice = match &pending.choice {
                None => None,
                Some(PendingEffectChoiceSemanticV4::Options {
                    player,
                    structural_path,
                    option_count,
                    creature_options,
                }) => {
                    if creature_options.is_some() {
                        return Err(FlatDecisionErrorV2::ObservationContract);
                    }
                    let (path_start, path_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::StructuralPath,
                        structural_path.iter().copied(),
                    )?;
                    Some(FlatPendingEffectChoiceV2::Options {
                        player: relative_player(*player, actor),
                        path_start,
                        path_count,
                        option_count: *option_count,
                    })
                }
                Some(PendingEffectChoiceSemanticV4::Targets {
                    player,
                    structural_path,
                    selected_targets,
                    legal_targets,
                    min_targets,
                    max_targets,
                    can_finish,
                    ordered,
                    purpose,
                }) => {
                    let (path_start, path_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::StructuralPath,
                        structural_path.iter().copied(),
                    )?;
                    Some(FlatPendingEffectChoiceV2::Targets {
                        player: relative_player(*player, actor),
                        path_start,
                        path_count,
                        selected_count: usize_u32(selected_targets.len())?,
                        legal_count: usize_u32(legal_targets.len())?,
                        min_targets: *min_targets,
                        max_targets: *max_targets,
                        can_finish: *can_finish,
                        ordered: *ordered,
                        purpose: target_purpose_id(*purpose),
                    })
                }
                Some(PendingEffectChoiceSemanticV4::Color {
                    player,
                    structural_path,
                    legal_colors,
                }) => {
                    let (path_start, path_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::StructuralPath,
                        structural_path.iter().copied(),
                    )?;
                    let (legal_color_start, legal_color_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::LegalColor,
                        legal_colors
                            .iter()
                            .map(|&color| u16::from(flat_color(color) as u8)),
                    )?;
                    Some(FlatPendingEffectChoiceV2::Color {
                        player: relative_player(*player, actor),
                        path_start,
                        path_count,
                        legal_color_start,
                        legal_color_count,
                    })
                }
                Some(PendingEffectChoiceSemanticV4::Number {
                    player,
                    structural_path,
                    minimum,
                    maximum,
                }) => {
                    let (path_start, path_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::StructuralPath,
                        structural_path.iter().copied(),
                    )?;
                    Some(FlatPendingEffectChoiceV2::Number {
                        player: relative_player(*player, actor),
                        path_start,
                        path_count,
                        minimum: *minimum,
                        maximum: *maximum,
                    })
                }
                Some(PendingEffectChoiceSemanticV4::Boolean {
                    player,
                    structural_path,
                    default,
                    purpose,
                }) => {
                    let (path_start, path_count) = self.append_context_elements(
                        FlatContextKindV2::PendingEffect,
                        0,
                        FlatContextElementKindV2::StructuralPath,
                        structural_path.iter().copied(),
                    )?;
                    Some(FlatPendingEffectChoiceV2::Boolean {
                        player: relative_player(*player, actor),
                        path_start,
                        path_count,
                        default: *default,
                        purpose: boolean_purpose_id(*purpose),
                    })
                }
            };
            Some(FlatPendingEffectGlobalsV2 {
                source_present: pending.source.is_some(),
                controller: relative_player(pending.controller, actor),
                choice,
            })
        } else {
            None
        };
        let actor_index = seat_index(actor);
        let opponent_index = seat_index(opponent(actor));
        let surface = &p.surface_context;
        let policy = &observation.projection.policy_surface_context;
        let private_combat = policy.private_combat_selection.as_ref();
        self.globals = FlatGlobalsV2 {
            acting_player: FlatRelativePlayerV2::SelfPlayer,
            phase: flat_phase(p.phase),
            active_player: relative_player(p.active_player, actor),
            priority_player: relative_player(p.priority_player, actor),
            initiative: optional_relative_player(p.initiative, actor),
            players,
            attackers_declared: p.combat.attackers_declared,
            blockers_declared: p.combat.blockers_declared,
            engine: FlatEngineGlobalsV2 {
                priority_passes: [
                    engine.priority_passes[actor_index],
                    engine.priority_passes[opponent_index],
                ],
                stack_nonempty: engine.stack_nonempty,
                stack_activity_since_priority_boundary: engine
                    .stack_activity_since_priority_boundary,
                mana_activity_since_priority_boundary: engine.mana_activity_since_priority_boundary,
                last_mana_ability_activator: optional_relative_player(
                    engine.last_mana_ability_activator_since_priority_boundary,
                    actor,
                ),
                current_stage: engine_stage_id(engine.current_stage),
                pending_cast,
                pending_activation,
                pending_discard,
                pending_optional_cost,
                pending_optional_sacrifice,
                pending_spell_copy,
                pending_effect,
                pending_trigger_count: usize_u32(engine.pending_triggers.len())?,
            },
            surface: FlatSurfaceGlobalsV2 {
                current_stage: surface_stage_id(surface.current_stage),
                combat_priority_spent: [
                    surface.combat_priority_spent[actor_index],
                    surface.combat_priority_spent[opponent_index],
                ],
                combat_priority_rearmed_by_stack_activity: surface
                    .combat_priority_rearmed_by_stack_activity,
                combat_priority_rearmed_by_mana_activity: surface
                    .combat_priority_rearmed_by_mana_activity,
                stack_grew_since_round_open: surface.stack_grew_since_round_open,
                mana_activity_since_round_open: surface.mana_activity_since_round_open,
                stack_length_changed_since_observed: surface.stack_length_changed_since_observed,
                mana_activity_since_last_stack_change: surface
                    .mana_activity_since_last_stack_change,
                madness_cast_reprompt_source_present: surface
                    .madness_cast_reprompt_source
                    .is_some(),
                private_blockers_present: surface.private_blockers.is_some(),
                private_discard_remaining_needed: surface
                    .private_discard
                    .as_ref()
                    .map(|private| private.remaining_needed),
                private_discard_chosen_count: usize_u32(
                    surface
                        .private_discard
                        .as_ref()
                        .map_or(0, |p| p.chosen.len()),
                )?,
                private_discard_remaining_count: usize_u32(
                    surface
                        .private_discard
                        .as_ref()
                        .map_or(0, |p| p.remaining_choices.len()),
                )?,
                private_optional_discard_payable: surface
                    .private_optional_cost
                    .as_ref()
                    .map(|private| private.discard_payable),
                private_optional_sacrifice_payable: surface
                    .private_optional_cost
                    .as_ref()
                    .map(|private| private.sacrifice_payable),
                private_optional_stage: surface
                    .private_optional_cost
                    .as_ref()
                    .map(|private| surface_stage_id(private.stage)),
            },
            policy_surface: FlatPolicySurfaceGlobalsV2 {
                current_stage: policy_stage_id(policy.current_stage),
                private_combat_present: private_combat.is_some(),
                private_combat_attacker_present: private_combat
                    .is_some_and(|private| private.attacker.is_some()),
                candidate_index: private_combat.map_or(0, |private| private.candidate_index),
                candidate_count: private_combat.map_or(0, |private| private.candidate_count),
                selected_count: usize_u32(
                    private_combat.map_or(0, |private| private.selected.len()),
                )?,
                remaining_count: usize_u32(
                    private_combat.map_or(0, |private| private.remaining_after_current.len()),
                )?,
            },
        };
        Ok(())
    }

    fn context_object_index(
        &self,
        group: FlatObjectGroupV2,
        ordinal: u32,
    ) -> Result<u32, FlatDecisionErrorV2> {
        self.objects
            .iter()
            .enumerate()
            .find(|(_, object)| object.group == group && object.visible_ordinal == ordinal)
            .map(|(index, _)| usize_u32(index))
            .transpose()?
            .ok_or(FlatDecisionErrorV2::InvalidReference)
    }

    fn resolve_arena(&self, arena_id: u32) -> Result<u32, FlatDecisionErrorV2> {
        let mut result = None;
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.historical_kind == 0 && key.arena_id == arena_id {
                if result.is_some() {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                result = Some(usize_u32(index)?);
            }
        }
        result.ok_or(FlatDecisionErrorV2::InvalidReference)
    }

    fn ensure_context_ref(
        &mut self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        group: FlatObjectGroupV2,
        source_kind: FlatObjectSourceKindV2,
        ordinal: u32,
        allow_detached: bool,
    ) -> Result<u32, FlatDecisionErrorV2> {
        match self.resolve_live(stable, actor) {
            Ok(index) => Ok(index),
            Err(FlatDecisionErrorV2::InvalidReference) if allow_detached => {
                self.add_stable(stable, actor, group, source_kind, ordinal, 0)
            }
            Err(error) => Err(error),
        }
    }

    fn register_objects(
        &mut self,
        observation: &impl FlatCommonObservation,
    ) -> Result<(), FlatDecisionErrorV2> {
        let observation = observation.flat_common();
        self.face_down_identities = observation.known_face_down_cards.to_vec();
        let actor = observation.acting_player;
        let opponent = opponent(actor);
        let p = &observation.projection.surface;
        let turn = p.turn;

        for (order, card) in observation.own_hand.iter().enumerate() {
            self.add_private_card(
                card,
                actor,
                FlatObjectGroupV2::SelfHand,
                FlatObjectSourceKindV2::Card,
                usize_u32(order)?,
                0,
            )?;
        }
        for (seat, group) in [
            (actor, FlatObjectGroupV2::SelfBattlefield),
            (opponent, FlatObjectGroupV2::OpponentBattlefield),
        ] {
            for (order, card) in p.battlefield[seat_index(seat)].iter().enumerate() {
                self.add_public_card(card, actor, group, usize_u32(order)?, turn)?;
            }
        }
        for (seat, group) in [
            (actor, FlatObjectGroupV2::SelfGraveyard),
            (opponent, FlatObjectGroupV2::OpponentGraveyard),
        ] {
            for (order, card) in p.graveyards[seat_index(seat)].iter().enumerate() {
                self.add_public_card(card, actor, group, usize_u32(order)?, turn)?;
            }
        }
        for (order, card) in p.exile.iter().enumerate() {
            self.add_public_card(
                card,
                actor,
                FlatObjectGroupV2::Exile,
                usize_u32(order)?,
                turn,
            )?;
        }
        for (order, item) in p.stack.iter().enumerate() {
            // V3 gives nonspell sources explicit public historical authority.
            // Existing physical rows are reused; absent sources are registered
            // from the validated V6 extension after the common object pass.
            if observation.v3_source_authority && item.stack_item_kind != StackItemKindV2::Spell {
                continue;
            }
            if item.stack_item_kind != StackItemKindV2::Spell
                && self.is_unlinked_hand_source(&item.source, actor)
            {
                let order = usize_u32(order)?;
                let index = self.add_unlinked_source_row(
                    &item.source,
                    actor,
                    order,
                    FlatObjectGroupV2::Stack,
                    FlatObjectSourceKindV2::Stack,
                )?;
                self.unlinked_hand_stack_sources.push((order, index));
                continue;
            }
            self.add_stable(
                &item.source,
                actor,
                FlatObjectGroupV2::Stack,
                FlatObjectSourceKindV2::Stack,
                usize_u32(order)?,
                0,
            )?;
        }

        for order in 0..p.combat.ordered_attackers.len() {
            self.add_context_object(
                FlatObjectGroupV2::Combat,
                FlatObjectSourceKindV2::Combat,
                usize_u32(order)?,
            )?;
        }
        for order in 0..p.continuous_effects.len() {
            self.add_context_object(
                FlatObjectGroupV2::ContinuousEffect,
                FlatObjectSourceKindV2::Effect,
                usize_u32(order)?,
            )?;
        }
        for order in 0..p.exile_play_permissions.len() {
            self.add_context_object(
                FlatObjectGroupV2::Permission,
                FlatObjectSourceKindV2::Permission,
                usize_u32(order)?,
            )?;
        }
        let public_cards = p.battlefield[seat_index(actor)]
            .iter()
            .chain(p.battlefield[seat_index(opponent)].iter())
            .chain(p.graveyards[seat_index(actor)].iter())
            .chain(p.graveyards[seat_index(opponent)].iter())
            .chain(p.exile.iter());
        let mut attachment_context_order = 0_u32;
        for card in public_cards {
            for _ in &card.attachments {
                self.add_context_object(
                    FlatObjectGroupV2::Attachment,
                    FlatObjectSourceKindV2::Attachment,
                    attachment_context_order,
                )?;
                attachment_context_order = attachment_context_order
                    .checked_add(1)
                    .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            }
        }
        for (stack_order, item) in p.stack.iter().enumerate() {
            for (target_order, target) in item.targets.iter().enumerate() {
                if let TargetRefV1::Object { object } = target {
                    let ordinal = usize_u32(
                        stack_order
                            .checked_mul(65_536)
                            .and_then(|v| v.checked_add(target_order))
                            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?,
                    )?;
                    self.add_stable(
                        object,
                        actor,
                        FlatObjectGroupV2::HistoricalStackTarget,
                        FlatObjectSourceKindV2::Target,
                        ordinal,
                        if observation.v3_source_authority {
                            HISTORICAL_STACK_TARGET_KIND_V3
                        } else {
                            HISTORICAL_STACK_TARGET_KIND_V1
                        },
                    )?;
                }
            }
        }
        let mut combat_block_order = 0_u32;
        for (_, blockers) in &p.combat.attacker_to_ordered_blockers {
            for _ in blockers {
                self.add_context_object(
                    FlatObjectGroupV2::CombatBlock,
                    FlatObjectSourceKindV2::Combat,
                    combat_block_order,
                )?;
                combat_block_order = combat_block_order
                    .checked_add(1)
                    .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            }
        }

        let mut pending_ordinal = 0_u32;
        let engine = &p.engine_context;
        let mut register_detached =
            |this: &mut Self, value: Option<&CardStableRefV1>| -> Result<(), FlatDecisionErrorV2> {
                if let Some(stable) = value {
                    this.ensure_context_ref(
                        stable,
                        actor,
                        FlatObjectGroupV2::PendingContext,
                        FlatObjectSourceKindV2::Pending,
                        pending_ordinal,
                        true,
                    )?;
                    pending_ordinal = pending_ordinal
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                }
                Ok(())
            };
        if let Some(pending) = &engine.pending_discard {
            register_detached(self, pending.resume_source.as_ref())?;
        }
        if let Some(pending) = &engine.pending_optional_cost {
            register_detached(self, pending.source.as_ref())?;
            register_detached(self, pending.spell_resume_source.as_ref())?;
        }
        if let Some(pending) = &engine.pending_optional_cost_sacrifice {
            register_detached(self, pending.source.as_ref())?;
            register_detached(self, pending.spell_resume_source.as_ref())?;
        }

        for context in [
            engine
                .pending_cast
                .as_ref()
                .map(|_| FlatContextKindV2::PendingCast),
            engine
                .pending_activation
                .as_ref()
                .map(|_| FlatContextKindV2::PendingActivation),
            engine
                .pending_discard
                .as_ref()
                .map(|_| FlatContextKindV2::PendingDiscard),
            engine
                .pending_optional_cost
                .as_ref()
                .map(|_| FlatContextKindV2::PendingOptionalCost),
            engine
                .pending_optional_cost_sacrifice
                .as_ref()
                .map(|_| FlatContextKindV2::PendingOptionalCostSacrifice),
            engine
                .pending_spell_copy
                .as_ref()
                .map(|_| FlatContextKindV2::PendingSpellCopy),
            engine
                .pending_effect
                .as_ref()
                .map(|_| FlatContextKindV2::PendingEffect),
        ]
        .into_iter()
        .flatten()
        {
            self.add_context_object(
                FlatObjectGroupV2::PendingContext,
                FlatObjectSourceKindV2::Pending,
                context_object_ordinal(context, 0),
            )?;
        }
        if !observation.v3_source_authority {
            if let Some(source) = engine
                .pending_effect
                .as_ref()
                .and_then(|pending| pending.source.as_ref())
                .filter(|source| self.is_unlinked_hand_source(source, actor))
            {
                self.unlinked_pending_hand_source = Some(self.add_unlinked_source_row(
                    source,
                    actor,
                    context_object_ordinal(FlatContextKindV2::PendingEffect, 1),
                    FlatObjectGroupV2::PendingContext,
                    FlatObjectSourceKindV2::Pending,
                )?);
            }
        }
        for (order, _) in engine.pending_triggers.iter().enumerate() {
            self.add_context_object(
                FlatObjectGroupV2::PendingContext,
                FlatObjectSourceKindV2::Pending,
                context_object_ordinal(FlatContextKindV2::PendingTrigger, usize_u32(order)?),
            )?;
        }
        let surface = &p.surface_context;
        for context in [
            surface
                .madness_cast_reprompt_source
                .as_ref()
                .map(|_| FlatContextKindV2::MadnessCastReprompt),
            surface
                .private_blockers
                .as_ref()
                .map(|_| FlatContextKindV2::PrivateBlockers),
            surface
                .private_discard
                .as_ref()
                .map(|_| FlatContextKindV2::PrivateDiscard),
            surface
                .private_optional_cost
                .as_ref()
                .map(|_| FlatContextKindV2::PrivateOptionalCost),
            observation
                .projection
                .policy_surface_context
                .private_combat_selection
                .as_ref()
                .map(|_| FlatContextKindV2::PrivateCombatSelection),
        ]
        .into_iter()
        .flatten()
        {
            self.add_context_object(
                FlatObjectGroupV2::PrivateContext,
                FlatObjectSourceKindV2::Private,
                context_object_ordinal(context, 0),
            )?;
        }

        for (relative_owner, seat) in [actor, opponent].into_iter().enumerate() {
            let group = if relative_owner == 0 {
                FlatObjectGroupV2::KnownSelfLibrary
            } else {
                FlatObjectGroupV2::KnownOpponentLibrary
            };
            for entry in &observation.known_library_cards[seat_index(seat)] {
                self.add_private_card(
                    &entry.card,
                    actor,
                    group,
                    FlatObjectSourceKindV2::KnownLibrary,
                    entry.position,
                    0,
                )?;
            }
        }
        for (relative_owner, seat) in [actor, opponent].into_iter().enumerate() {
            let group = if relative_owner == 0 {
                FlatObjectGroupV2::KnownSelfHand
            } else {
                FlatObjectGroupV2::KnownOpponentHand
            };
            for (order, card) in
                canonical_known_hand_cards(&observation.known_hand_cards[seat_index(seat)], actor)
                    .into_iter()
                    .enumerate()
            {
                self.add_private_card(
                    card,
                    actor,
                    group,
                    FlatObjectSourceKindV2::KnownHand,
                    usize_u32(order)?,
                    0,
                )?;
            }
        }
        let mut paid_order = 0_u32;
        for (stack_index, item) in p.stack.iter().enumerate() {
            for (paid_position, paid) in item.paid_cost_refs.iter().enumerate() {
                if self.is_unlinked_hand_source(paid, actor) {
                    let index = self.add_unlinked_source_row(
                        paid,
                        actor,
                        paid_order,
                        FlatObjectGroupV2::HistoricalPaidCost,
                        FlatObjectSourceKindV2::PaidCost,
                    )?;
                    self.unlinked_hand_paid_costs
                        .push(((usize_u32(stack_index)?, usize_u32(paid_position)?), index));
                } else {
                    self.add_stable(
                        paid,
                        actor,
                        FlatObjectGroupV2::HistoricalPaidCost,
                        FlatObjectSourceKindV2::PaidCost,
                        paid_order,
                        HISTORICAL_PAID_COST_KIND_V1,
                    )?;
                }
                paid_order = paid_order
                    .checked_add(1)
                    .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)] // Keeps the audited typed row fields explicit at each producer site.
    fn push_relation(
        &mut self,
        role: FlatRelationRoleV2,
        source_object: Option<u32>,
        target_object: Option<u32>,
        primary_order: u32,
        secondary_order: u32,
        associated_order: u32,
        payload: FlatRelationPayloadV2,
    ) {
        self.relations.push(FlatRelationV2 {
            role,
            source_object,
            target_object,
            primary_order,
            secondary_order,
            associated_order,
            payload,
        });
    }

    fn stack_payload(
        item: &crate::rl::StackItemPublicV2,
        actor: PlayerSeatV1,
        target: Option<&TargetRefV1>,
    ) -> FlatRelationPayloadV2 {
        let (target_kind, target_player) = target.map_or(
            (FlatTargetKindV2::None, FlatRelativePlayerV2::None),
            |target| target_parts(target, actor),
        );
        let target_object_controller = match target {
            Some(TargetRefV1::Object { object }) => relative_player(object.controller, actor),
            _ => FlatRelativePlayerV2::None,
        };
        FlatRelationPayloadV2::Stack(FlatStackRelationDataV2 {
            controller: relative_player(item.controller, actor),
            stack_item_kind: stack_kind_id(item.stack_item_kind),
            is_copy: item.is_copy,
            is_flashback: item.is_flashback,
            mode_chosen: item.mode_chosen,
            madness_offer: item.madness_offer,
            kicked: item.kicked,
            cast_method: item.cast_method.map_or(0, cast_method_id),
            face_index: item.face_index,
            x_value: item.x_value,
            target_kind,
            target_player,
            target_object_controller,
        })
    }

    fn effect_payload(
        effect: &ContinuousEffectPublicV2,
        actor: PlayerSeatV1,
        affected_player: Option<PlayerSeatV1>,
    ) -> FlatRelationPayloadV2 {
        FlatRelationPayloadV2::Effect(FlatEffectRelationDataV2 {
            controller: optional_relative_player(effect.controller, actor),
            affected_player: optional_relative_player(affected_player, actor),
            global: effect.global,
            layers: effect.layers,
            duration: effect_duration_id(effect.duration),
            power_delta: effect.power_delta,
            toughness_delta: effect.toughness_delta,
            grants_haste: effect.grants_haste,
            set_power: effect.set_power,
            set_toughness: effect.set_toughness,
            add_color_mask: effect.add_color_mask,
            remove_color_mask: effect.remove_color_mask,
            add_keyword_mask: effect.add_keyword_mask,
            remove_keyword_mask: effect.remove_keyword_mask,
            ward_generic_delta: effect.ward_generic_delta,
            minimum_blockers: effect.minimum_blockers,
            add_landwalk_mask: effect.add_landwalk_mask,
            remove_landwalk_mask: effect.remove_landwalk_mask,
            prevent_damage_from_color_mask: effect.prevent_damage_from_color_mask,
            damage_cannot_be_prevented: effect.damage_cannot_be_prevented,
        })
    }

    fn permission_payload(
        permission: &ExilePlayPermissionPublicV2,
        actor: PlayerSeatV1,
    ) -> FlatPermissionRelationDataV2 {
        let (expiry, holder_turn_started) = match permission.expiry {
            PlayPermissionExpiryV2::EndOfTurn => (0, false),
            PlayPermissionExpiryV2::UntilHoldersNextEndStep => (2, false),
            PlayPermissionExpiryV2::UntilHoldersNextTurn {
                holder_turn_started,
            } => (1, holder_turn_started),
        };
        FlatPermissionRelationDataV2 {
            holder: relative_player(permission.holder, actor),
            play_or_cast: match permission.play_or_cast {
                PlayOrCastV2::Play => 0,
                PlayOrCastV2::Cast => 1,
            },
            expiry,
            holder_turn_started,
        }
    }

    fn context_payload(
        context: FlatContextKindV2,
        subrole: FlatContextSubroleV2,
        actor: PlayerSeatV1,
        target: Option<&TargetRefV1>,
        controller: Option<PlayerSeatV1>,
        trigger_kind: Option<PendingTriggerKindV2>,
        kicked: bool,
    ) -> FlatRelationPayloadV2 {
        let (target_kind, target_player) = target.map_or(
            (FlatTargetKindV2::None, FlatRelativePlayerV2::None),
            |value| target_parts(value, actor),
        );
        FlatRelationPayloadV2::Context(FlatContextRelationDataV2 {
            context,
            subrole,
            target_kind,
            target_player,
            controller: optional_relative_player(controller, actor),
            trigger_kind: trigger_kind.map_or(0, |kind| match kind {
                PendingTriggerKindV2::TriggeredAbility => 1,
                PendingTriggerKindV2::MadnessOffer => 2,
            }),
            kicked,
        })
    }

    #[allow(clippy::too_many_arguments)] // Context union fields stay explicit instead of hiding meaning in tuples.
    fn push_context_ref(
        &mut self,
        actor: PlayerSeatV1,
        role: FlatRelationRoleV2,
        context: FlatContextKindV2,
        subrole: FlatContextSubroleV2,
        stable: Option<&CardStableRefV1>,
        primary_order: u32,
        secondary_order: u32,
        associated_order: u32,
        controller: Option<PlayerSeatV1>,
        trigger_kind: Option<PendingTriggerKindV2>,
        kicked: bool,
    ) -> Result<(), FlatDecisionErrorV2> {
        let Some(stable) = stable else { return Ok(()) };
        let object = match (subrole, self.unlinked_pending_hand_source) {
            (FlatContextSubroleV2::PendingEffectSource, Some(index)) => index,
            _ => self.resolve_reference(stable, actor)?,
        };
        let context_order = if context == FlatContextKindV2::PendingTrigger {
            primary_order
        } else {
            0
        };
        let context_object = self.context_object_index(
            if role == FlatRelationRoleV2::PendingContext {
                FlatObjectGroupV2::PendingContext
            } else {
                FlatObjectGroupV2::PrivateContext
            },
            context_object_ordinal(context, context_order),
        )?;
        self.push_relation(
            role,
            Some(context_object),
            Some(object),
            primary_order,
            secondary_order,
            associated_order,
            Self::context_payload(
                context,
                subrole,
                actor,
                None,
                controller,
                trigger_kind,
                kicked,
            ),
        );
        Ok(())
    }

    fn push_context_target(
        &mut self,
        actor: PlayerSeatV1,
        context: FlatContextKindV2,
        subrole: FlatContextSubroleV2,
        target: &TargetRefV1,
        primary_order: u32,
        controller: Option<PlayerSeatV1>,
    ) -> Result<(), FlatDecisionErrorV2> {
        let target_object = match target {
            TargetRefV1::Object { object } => Some(self.resolve_reference(object, actor)?),
            TargetRefV1::StackItem { .. } => return Err(FlatDecisionErrorV2::ObservationContract),
            TargetRefV1::Player { .. } => None,
        };
        let context_object = self.context_object_index(
            FlatObjectGroupV2::PendingContext,
            context_object_ordinal(context, 0),
        )?;
        self.push_relation(
            FlatRelationRoleV2::PendingContext,
            Some(context_object),
            target_object,
            primary_order,
            0,
            0,
            Self::context_payload(
                context,
                subrole,
                actor,
                Some(target),
                controller,
                None,
                false,
            ),
        );
        Ok(())
    }

    fn build_relations(
        &mut self,
        observation: &impl FlatCommonObservation,
    ) -> Result<(), FlatDecisionErrorV2> {
        let common = observation.flat_common();
        let actor = common.acting_player;
        let opponent = opponent(actor);
        let p = &common.projection.surface;

        let actor_relative_cards = p.battlefield[seat_index(actor)]
            .iter()
            .chain(p.battlefield[seat_index(opponent)].iter())
            .chain(p.graveyards[seat_index(actor)].iter())
            .chain(p.graveyards[seat_index(opponent)].iter())
            .chain(p.exile.iter());
        let mut attachment_pairs = Vec::new();
        for card in actor_relative_cards {
            let host = self.resolve_live(&card.stable, actor)?;
            for &attachment_arena in &card.attachments {
                let attachment = self.resolve_arena(attachment_arena)?;
                attachment_pairs.push((host, attachment));
            }
        }
        attachment_pairs.sort_unstable();
        for (attachment_order, (host, attachment)) in attachment_pairs.into_iter().enumerate() {
            let attachment_order = usize_u32(attachment_order)?;
            let context =
                self.context_object_index(FlatObjectGroupV2::Attachment, attachment_order)?;
            self.push_relation(
                FlatRelationRoleV2::Attachment,
                Some(context),
                Some(host),
                attachment_order,
                0,
                0,
                FlatRelationPayloadV2::None,
            );
            self.push_relation(
                FlatRelationRoleV2::Attachment,
                Some(context),
                Some(attachment),
                attachment_order,
                0,
                1,
                FlatRelationPayloadV2::None,
            );
        }
        let mut object_relations = Vec::with_capacity(p.object_relations.len());
        for relation in &p.object_relations {
            match relation {
                ObjectRelationPublicV4::AttachedTo {
                    object,
                    attached_to,
                } => {
                    let source = self.resolve_live(object, actor)?;
                    let target = self.resolve_live(attached_to, actor)?;
                    object_relations.push((FlatRelationRoleV2::AttachedTo, source, target));
                }
                ObjectRelationPublicV4::ExiledBy { object, exiled_by } => {
                    let source = self.resolve_live(object, actor)?;
                    // `exiled_by` can legitimately outlive the exiler's own
                    // live incarnation: a linked-exile source (for example
                    // Mesmeric Fiend) that has since itself been exiled by an
                    // unrelated effect still owes its own pending
                    // leaves-the-battlefield trigger the identity it had at
                    // the moment it performed the exile, and that identity is
                    // exactly what `register_extensions_v3`/`_v4` already
                    // registered (as a "historical", not live, entry) for the
                    // stack item's own `source` a few lines below in this
                    // same function. `resolve_live` requires
                    // `historical_kind == 0` and so can never see that
                    // registration; only the exiler's CURRENT live zone
                    // (which no longer matches this relation's frozen
                    // reference) would be visible to it. `resolve_reference`
                    // finds either one, exactly like the stack-source
                    // resolution below.
                    let target = if common.v3_source_authority {
                        self.resolve_reference(exiled_by, actor)?
                    } else {
                        self.resolve_live(exiled_by, actor)?
                    };
                    object_relations.push((FlatRelationRoleV2::ExiledBy, source, target));
                }
            }
        }
        object_relations
            .sort_unstable_by_key(|(role, source, target)| (*role as u8, *source, *target));
        for (order, (role, source, target)) in object_relations.into_iter().enumerate() {
            self.push_relation(
                role,
                Some(source),
                Some(target),
                usize_u32(order)?,
                0,
                0,
                FlatRelationPayloadV2::None,
            );
        }
        for (stack_order, item) in p.stack.iter().enumerate() {
            let stack_order = usize_u32(stack_order)?;
            let source = self.resolve_stack_source(
                &item.source,
                actor,
                stack_order,
                common.v3_source_authority,
            )?;
            self.push_relation(
                FlatRelationRoleV2::StackTarget,
                Some(source),
                Some(source),
                stack_order,
                0,
                0,
                Self::stack_payload(item, actor, None),
            );
            for (target_order, target) in item.targets.iter().enumerate() {
                let target_object = match target {
                    TargetRefV1::Object { object } => Some(if common.v3_source_authority {
                        self.resolve_historical_stack_target_common(object, actor, true)?
                    } else {
                        self.resolve_historical_stack_target(object, actor)?
                    }),
                    TargetRefV1::StackItem { .. } => {
                        return Err(FlatDecisionErrorV2::ObservationContract)
                    }
                    TargetRefV1::Player { .. } => None,
                };
                self.push_relation(
                    FlatRelationRoleV2::StackTarget,
                    Some(source),
                    target_object,
                    stack_order,
                    usize_u32(target_order)?
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?,
                    0,
                    Self::stack_payload(item, actor, Some(target)),
                );
            }
            for (paid_order, paid) in item.paid_cost_refs.iter().enumerate() {
                let paid_order = usize_u32(paid_order)?;
                let paid =
                    self.resolve_paid_cost_reference(paid, actor, stack_order, paid_order)?;
                self.push_relation(
                    FlatRelationRoleV2::PaidCost,
                    Some(source),
                    Some(paid),
                    stack_order,
                    paid_order,
                    0,
                    FlatRelationPayloadV2::None,
                );
            }
        }
        let blocked = &p.combat.attacker_to_ordered_blockers;
        for (mapping_order, (candidate, _)) in blocked.iter().enumerate() {
            self.resolve_live(candidate, actor)?;
            if blocked[..mapping_order].iter().any(|(prior, _)| {
                prior.arena_id == candidate.arena_id
                    && prior.zone_change_count == candidate.zone_change_count
            }) || !p.combat.ordered_attackers.iter().any(|attacker| {
                attacker.arena_id == candidate.arena_id
                    && attacker.zone_change_count == candidate.zone_change_count
            }) {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
        }
        for (attacker_order, attacker) in p.combat.ordered_attackers.iter().enumerate() {
            let attacker_order = usize_u32(attacker_order)?;
            let object = self.resolve_live(attacker, actor)?;
            let blocked_order = blocked
                .iter()
                .position(|(candidate, _)| {
                    candidate.arena_id == attacker.arena_id
                        && candidate.zone_change_count == attacker.zone_change_count
                })
                .map(usize_u32)
                .transpose()?;
            self.push_relation(
                FlatRelationRoleV2::CombatAttacker,
                Some(self.context_object_index(FlatObjectGroupV2::Combat, attacker_order)?),
                Some(object),
                attacker_order,
                0,
                0,
                FlatRelationPayloadV2::CombatAttacker { blocked_order },
            );
        }
        let mut combat_block_order = 0_u32;
        for (attacker_order, (attacker, blockers)) in blocked.iter().enumerate() {
            let attacker = self.resolve_live(attacker, actor)?;
            for (blocker_order, blocker) in blockers.iter().enumerate() {
                let blocker = self.resolve_live(blocker, actor)?;
                let context =
                    self.context_object_index(FlatObjectGroupV2::CombatBlock, combat_block_order)?;
                self.push_relation(
                    FlatRelationRoleV2::CombatBlocker,
                    Some(context),
                    Some(attacker),
                    usize_u32(attacker_order)?,
                    usize_u32(blocker_order)?,
                    0,
                    FlatRelationPayloadV2::None,
                );
                self.push_relation(
                    FlatRelationRoleV2::CombatBlocker,
                    Some(context),
                    Some(blocker),
                    usize_u32(attacker_order)?,
                    usize_u32(blocker_order)?,
                    1,
                    FlatRelationPayloadV2::None,
                );
                combat_block_order = combat_block_order
                    .checked_add(1)
                    .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            }
        }
        for (effect_order, effect) in p.continuous_effects.iter().enumerate() {
            let effect_order = usize_u32(effect_order)?;
            let context =
                self.context_object_index(FlatObjectGroupV2::ContinuousEffect, effect_order)?;
            let source = effect
                .source
                .as_ref()
                .map(|source| self.resolve_live(source, actor))
                .transpose()?;
            self.push_relation(
                FlatRelationRoleV2::EffectSource,
                Some(context),
                source,
                effect_order,
                0,
                0,
                Self::effect_payload(effect, actor, None),
            );
            let mut affected_objects = effect
                .affected_objects
                .iter()
                .map(|affected| self.resolve_live(affected, actor))
                .collect::<Result<Vec<_>, _>>()?;
            affected_objects.sort_unstable();
            for (affected_order, affected) in affected_objects.into_iter().enumerate() {
                self.push_relation(
                    FlatRelationRoleV2::EffectAffected,
                    Some(context),
                    Some(affected),
                    effect_order,
                    usize_u32(affected_order)?,
                    0,
                    Self::effect_payload(effect, actor, None),
                );
            }
            let mut affected_players = effect.affected_players.clone();
            affected_players.sort_unstable_by_key(|&player| relative_player(player, actor) as u8);
            for (affected_order, affected) in affected_players.into_iter().enumerate() {
                self.push_relation(
                    FlatRelationRoleV2::EffectAffected,
                    Some(context),
                    None,
                    effect_order,
                    usize_u32(affected_order)?,
                    1,
                    Self::effect_payload(effect, actor, Some(affected)),
                );
            }
            for (order, &subtype_id) in effect.add_subtype_ids.iter().enumerate() {
                self.effect_subtype_changes.push(FlatEffectSubtypeChangeV2 {
                    effect_order,
                    kind: FlatEffectSubtypeChangeKindV2::Add,
                    order: usize_u32(order)?,
                    subtype_id,
                });
            }
            for (order, &subtype_id) in effect.remove_subtype_ids.iter().enumerate() {
                self.effect_subtype_changes.push(FlatEffectSubtypeChangeV2 {
                    effect_order,
                    kind: FlatEffectSubtypeChangeKindV2::Remove,
                    order: usize_u32(order)?,
                    subtype_id,
                });
            }
        }
        let mut permissions = Vec::with_capacity(p.exile_play_permissions.len());
        for permission in &p.exile_play_permissions {
            if permission.zone_change_generation != permission.object.zone_change_count {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            let object = self.resolve_live(&permission.object, actor)?;
            permissions.push((object, Self::permission_payload(permission, actor)));
        }
        permissions.sort_unstable_by_key(|(object, payload)| {
            (
                *object,
                std::cmp::Reverse(payload.holder as u8),
                std::cmp::Reverse(payload.play_or_cast),
                std::cmp::Reverse(payload.expiry),
                payload.holder_turn_started,
            )
        });
        for (order, (object, payload)) in permissions.into_iter().enumerate() {
            let order = usize_u32(order)?;
            self.push_relation(
                FlatRelationRoleV2::Permission,
                Some(self.context_object_index(FlatObjectGroupV2::Permission, order)?),
                Some(object),
                order,
                0,
                0,
                FlatRelationPayloadV2::Permission(payload),
            );
        }
        for (relative_owner, seat) in [actor, opponent].into_iter().enumerate() {
            for entry in &common.known_library_cards[seat_index(seat)] {
                let object = self.resolve_reference(&entry.card.stable, actor)?;
                self.push_relation(
                    FlatRelationRoleV2::KnownLibrary,
                    Some(object),
                    Some(object),
                    usize_u32(relative_owner)?,
                    entry.position,
                    0,
                    FlatRelationPayloadV2::Known {
                        owner: relative_player(seat, actor),
                    },
                );
            }
            for (reveal_order, card) in
                canonical_known_hand_cards(&common.known_hand_cards[seat_index(seat)], actor)
                    .into_iter()
                    .enumerate()
            {
                let object = self.resolve_reference(&card.stable, actor)?;
                self.push_relation(
                    FlatRelationRoleV2::KnownHand,
                    Some(object),
                    Some(object),
                    usize_u32(relative_owner)?,
                    usize_u32(reveal_order)?,
                    0,
                    FlatRelationPayloadV2::Known {
                        owner: relative_player(seat, actor),
                    },
                );
            }
        }
        self.build_pending_relations(observation)?;
        self.build_private_relations(observation)?;
        Ok(())
    }

    fn build_pending_relations(
        &mut self,
        observation: &impl FlatCommonObservation,
    ) -> Result<(), FlatDecisionErrorV2> {
        let observation = observation.flat_common();
        let actor = observation.acting_player;
        let engine = &observation.projection.surface.engine_context;
        if let Some(pending) = &engine.pending_cast {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingCast,
                FlatContextSubroleV2::PendingCastSource,
                pending.source.as_ref(),
                0,
                0,
                0,
                Some(pending.controller),
                None,
                false,
            )?;
            for (order, target) in pending.chosen_targets.iter().enumerate() {
                self.push_context_target(
                    actor,
                    FlatContextKindV2::PendingCast,
                    FlatContextSubroleV2::PendingCastChosenTarget,
                    target,
                    usize_u32(order)?,
                    Some(pending.controller),
                )?;
            }
            if let Some(discarded) = &pending.additional_cost_discarded {
                for (order, stable) in discarded.iter().enumerate() {
                    self.push_context_ref(
                        actor,
                        FlatRelationRoleV2::PendingContext,
                        FlatContextKindV2::PendingCast,
                        FlatContextSubroleV2::PendingCastDiscarded,
                        Some(stable),
                        usize_u32(order)?,
                        0,
                        0,
                        Some(pending.controller),
                        None,
                        false,
                    )?;
                }
            }
            for (order, stable) in pending.sacrifice_chosen.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PendingContext,
                    FlatContextKindV2::PendingCast,
                    FlatContextSubroleV2::PendingCastSacrificed,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    Some(pending.controller),
                    None,
                    false,
                )?;
            }
        }
        if let Some(pending) = &engine.pending_activation {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingActivation,
                FlatContextSubroleV2::PendingActivationSource,
                pending.source.as_ref(),
                0,
                0,
                0,
                Some(pending.controller),
                None,
                false,
            )?;
            for (order, target) in pending.chosen_targets.iter().enumerate() {
                self.push_context_target(
                    actor,
                    FlatContextKindV2::PendingActivation,
                    FlatContextSubroleV2::PendingActivationChosenTarget,
                    target,
                    usize_u32(order)?,
                    Some(pending.controller),
                )?;
            }
            if let Some(discarded) = &pending.cost_discard_paid {
                for (order, stable) in discarded.iter().enumerate() {
                    self.push_context_ref(
                        actor,
                        FlatRelationRoleV2::PendingContext,
                        FlatContextKindV2::PendingActivation,
                        FlatContextSubroleV2::PendingActivationDiscarded,
                        Some(stable),
                        usize_u32(order)?,
                        0,
                        0,
                        Some(pending.controller),
                        None,
                        false,
                    )?;
                }
            }
        }
        if let Some(pending) = &engine.pending_discard {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingDiscard,
                FlatContextSubroleV2::PendingDiscardResumeSource,
                pending.resume_source.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
        }
        if let Some(pending) = &engine.pending_optional_cost {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingOptionalCost,
                FlatContextSubroleV2::PendingOptionalCostSource,
                pending.source.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingOptionalCost,
                FlatContextSubroleV2::PendingOptionalCostSpellResumeSource,
                pending.spell_resume_source.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
        }
        if let Some(pending) = &engine.pending_optional_cost_sacrifice {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingOptionalCostSacrifice,
                FlatContextSubroleV2::PendingOptionalSacrificeSource,
                pending.source.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
            for (order, stable) in pending.chosen.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PendingContext,
                    FlatContextKindV2::PendingOptionalCostSacrifice,
                    FlatContextSubroleV2::PendingOptionalSacrificeChosen,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    Some(pending.player),
                    None,
                    false,
                )?;
            }
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingOptionalCostSacrifice,
                FlatContextSubroleV2::PendingOptionalSacrificeSpellResumeSource,
                pending.spell_resume_source.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
        }
        if let Some(pending) = &engine.pending_spell_copy {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingSpellCopy,
                FlatContextSubroleV2::PendingSpellCopyParent,
                pending.parent.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
            self.push_context_target(
                actor,
                FlatContextKindV2::PendingSpellCopy,
                FlatContextSubroleV2::PendingSpellCopyInheritedTarget,
                &pending.inherited_target,
                0,
                Some(pending.player),
            )?;
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingSpellCopy,
                FlatContextSubroleV2::PendingSpellCopyCopy,
                pending.copy.as_ref(),
                0,
                0,
                0,
                Some(pending.player),
                None,
                false,
            )?;
        }
        if let Some(pending) = &engine.pending_effect {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PendingContext,
                FlatContextKindV2::PendingEffect,
                FlatContextSubroleV2::PendingEffectSource,
                pending.source.as_ref(),
                0,
                0,
                0,
                Some(pending.controller),
                None,
                false,
            )?;
            if let Some(PendingEffectChoiceSemanticV4::Targets {
                selected_targets,
                legal_targets,
                ..
            }) = &pending.choice
            {
                for (order, target) in selected_targets.iter().enumerate() {
                    self.push_context_target(
                        actor,
                        FlatContextKindV2::PendingEffect,
                        FlatContextSubroleV2::PendingEffectSelectedTarget,
                        target,
                        usize_u32(order)?,
                        Some(pending.controller),
                    )?;
                }
                for (order, target) in legal_targets.iter().enumerate() {
                    self.push_context_target(
                        actor,
                        FlatContextKindV2::PendingEffect,
                        FlatContextSubroleV2::PendingEffectLegalTarget,
                        target,
                        usize_u32(order)?,
                        Some(pending.controller),
                    )?;
                }
            }
        }
        for (order, trigger) in engine.pending_triggers.iter().enumerate() {
            let order = usize_u32(order)?;
            let object = trigger
                .source
                .as_ref()
                .map(|source| self.resolve_reference(source, actor))
                .transpose()?;
            let context_object = self.context_object_index(
                FlatObjectGroupV2::PendingContext,
                context_object_ordinal(FlatContextKindV2::PendingTrigger, order),
            )?;
            self.push_relation(
                FlatRelationRoleV2::PendingContext,
                Some(context_object),
                object,
                order,
                0,
                0,
                Self::context_payload(
                    FlatContextKindV2::PendingTrigger,
                    FlatContextSubroleV2::PendingTriggerSource,
                    actor,
                    None,
                    Some(trigger.controller),
                    Some(trigger.trigger_kind),
                    trigger.kicked,
                ),
            );
        }
        Ok(())
    }

    fn build_private_relations(
        &mut self,
        observation: &impl FlatCommonObservation,
    ) -> Result<(), FlatDecisionErrorV2> {
        let observation = observation.flat_common();
        let actor = observation.acting_player;
        let surface = &observation.projection.surface.surface_context;
        self.push_context_ref(
            actor,
            FlatRelationRoleV2::PrivateContext,
            FlatContextKindV2::MadnessCastReprompt,
            FlatContextSubroleV2::MadnessCastRepromptSource,
            surface.madness_cast_reprompt_source.as_ref(),
            0,
            0,
            0,
            None,
            None,
            false,
        )?;
        if let Some(private) = &surface.private_blockers {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PrivateContext,
                FlatContextKindV2::PrivateBlockers,
                FlatContextSubroleV2::PrivateBlockersCurrentAttacker,
                private.current_attacker.as_ref(),
                0,
                0,
                0,
                None,
                None,
                false,
            )?;
            for (pair_order, (attacker, blocker)) in private.accumulated.iter().enumerate() {
                for (subrole, stable, associated_order) in [
                    (
                        FlatContextSubroleV2::PrivateBlockersAccumulatedAttacker,
                        attacker,
                        0,
                    ),
                    (
                        FlatContextSubroleV2::PrivateBlockersAccumulatedBlocker,
                        blocker,
                        1,
                    ),
                ] {
                    self.push_context_ref(
                        actor,
                        FlatRelationRoleV2::PrivateContext,
                        FlatContextKindV2::PrivateBlockers,
                        subrole,
                        Some(stable),
                        usize_u32(pair_order)?,
                        0,
                        associated_order,
                        None,
                        None,
                        false,
                    )?;
                }
            }
            for (attacker_order, (attacker, blockers)) in private.remaining.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PrivateContext,
                    FlatContextKindV2::PrivateBlockers,
                    FlatContextSubroleV2::PrivateBlockersRemainingAttacker,
                    Some(attacker),
                    usize_u32(attacker_order)?,
                    0,
                    0,
                    None,
                    None,
                    false,
                )?;
                for (blocker_order, blocker) in blockers.iter().enumerate() {
                    self.push_context_ref(
                        actor,
                        FlatRelationRoleV2::PrivateContext,
                        FlatContextKindV2::PrivateBlockers,
                        FlatContextSubroleV2::PrivateBlockersRemainingBlocker,
                        Some(blocker),
                        usize_u32(attacker_order)?,
                        usize_u32(blocker_order)?,
                        0,
                        None,
                        None,
                        false,
                    )?;
                }
            }
        }
        if let Some(private) = &surface.private_discard {
            for (order, stable) in private.chosen.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PrivateContext,
                    FlatContextKindV2::PrivateDiscard,
                    FlatContextSubroleV2::PrivateDiscardChosen,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    None,
                    None,
                    false,
                )?;
            }
            for (order, stable) in private.remaining_choices.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PrivateContext,
                    FlatContextKindV2::PrivateDiscard,
                    FlatContextSubroleV2::PrivateDiscardRemainingChoice,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    None,
                    None,
                    false,
                )?;
            }
        }
        if let Some(private) = &observation
            .projection
            .policy_surface_context
            .private_combat_selection
        {
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PrivateContext,
                FlatContextKindV2::PrivateCombatSelection,
                FlatContextSubroleV2::PrivateCombatAttacker,
                private.attacker.as_ref(),
                0,
                0,
                0,
                None,
                None,
                false,
            )?;
            for (order, stable) in private.selected.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PrivateContext,
                    FlatContextKindV2::PrivateCombatSelection,
                    FlatContextSubroleV2::PrivateCombatSelected,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    None,
                    None,
                    false,
                )?;
            }
            self.push_context_ref(
                actor,
                FlatRelationRoleV2::PrivateContext,
                FlatContextKindV2::PrivateCombatSelection,
                FlatContextSubroleV2::PrivateCombatCurrentCandidate,
                Some(&private.current_candidate),
                private.candidate_index,
                0,
                0,
                None,
                None,
                false,
            )?;
            for (order, stable) in private.remaining_after_current.iter().enumerate() {
                self.push_context_ref(
                    actor,
                    FlatRelationRoleV2::PrivateContext,
                    FlatContextKindV2::PrivateCombatSelection,
                    FlatContextSubroleV2::PrivateCombatRemainingCandidate,
                    Some(stable),
                    usize_u32(order)?,
                    0,
                    0,
                    None,
                    None,
                    false,
                )?;
            }
        }
        Ok(())
    }

    fn extension_authority_v3(
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        group: FlatActionObjectGroupV1,
        ordinal: usize,
    ) -> Result<FlatActionObjectV2, FlatDecisionErrorV2> {
        Ok(FlatActionObjectV2 {
            card_token: card_token(stable.card_db_id),
            group,
            actor_visible_ordinal: u16::try_from(ordinal)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
            owner_relative: relative_player(stable.owner, actor) as u8,
            controller_relative: relative_player(stable.controller, actor) as u8,
            zone: flat_zone(stable.zone) as u8,
            zone_change_count: if group == FlatActionObjectGroupV1::DecisionLocalLibrary {
                0
            } else {
                stable.zone_change_count
            },
        })
    }

    fn is_unlinked_hand_source(&self, stable: &CardStableRefV1, actor: PlayerSeatV1) -> bool {
        self.hand_knowledge_by_name_v2 && stable.owner != actor && stable.zone == Zone::Hand
    }

    fn resolve_stack_source(
        &self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        stack_index: u32,
        historical_source_authority: bool,
    ) -> Result<u32, FlatDecisionErrorV2> {
        if let Some(index) = self
            .unlinked_hand_stack_sources
            .iter()
            .find_map(|&(order, index)| (order == stack_index).then_some(index))
        {
            Ok(index)
        } else if historical_source_authority {
            self.resolve_reference(stable, actor)
        } else {
            self.resolve_live(stable, actor)
        }
    }

    /// A revealed opponent hand source establishes a name, but its private
    /// copy cannot identify one of the known-hand rows. Register it once per
    /// public context even if several abilities came from the same copy.
    fn add_public_historical_source(
        &mut self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        ordinal: u32,
        pending_effect: bool,
    ) -> Result<(u32, bool), FlatDecisionErrorV2> {
        if !self.is_unlinked_hand_source(stable, actor) {
            return self.add_validated_historical_source_v3(stable, actor, ordinal);
        }
        let index = self.add_unlinked_source_row(
            stable,
            actor,
            ordinal,
            FlatObjectGroupV2::PendingContext,
            FlatObjectSourceKindV2::Pending,
        )?;
        if pending_effect {
            self.unlinked_pending_hand_source = Some(index);
        } else {
            self.unlinked_hand_stack_sources.push((ordinal, index));
        }
        Ok((index, true))
    }

    /// Called only after the V6 historical record matches its declared public
    /// stack or pending-effect context. Controller is the sole permitted
    /// same-incarnation distinction; card, owner, and zone remain immutable.
    fn add_validated_historical_source_v3(
        &mut self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        ordinal: u32,
    ) -> Result<(u32, bool), FlatDecisionErrorV2> {
        let wanted = self.private_key(stable, actor, HISTORICAL_PUBLIC_SOURCE_KIND_V3);
        for (index, key) in self.object_keys.iter().enumerate() {
            let Some(key) = key else { continue };
            if key.arena_id != wanted.arena_id || key.zone_change_count != wanted.zone_change_count
            {
                continue;
            }
            if key.card_token != wanted.card_token
                || key.owner != wanted.owner
                || key.zone != wanted.zone
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            if key.controller == wanted.controller {
                return Ok((usize_u32(index)?, false));
            }
        }
        let index = usize_u32(self.objects.len())?;
        self.objects.push(FlatObjectCoreV2 {
            card_token: wanted.card_token,
            group: FlatObjectGroupV2::PendingContext,
            source_kind: FlatObjectSourceKindV2::Pending,
            visible_ordinal: ordinal,
            owner: wanted.owner,
            controller: wanted.controller,
            zone: Some(wanted.zone),
            ..FlatObjectCoreV2::default()
        });
        self.object_keys.push(Some(wanted));
        Ok((index, true))
    }

    fn register_extensions_v3(
        &mut self,
        observation: &ObservationV6,
    ) -> Result<crate::flat_policy_v3::FlatScoringExtensionsV3, FlatDecisionErrorV2> {
        use crate::flat_policy_v3::{
            FlatDecisionLocalLibraryV3, FlatFinalizedChosenCreatureCostV3,
            FlatHistoricalPublicSourceV3, FlatPendingCastObjectCostV3,
            FlatPendingChosenCreatureCostV3, FlatQueuedWardPaymentV3, FlatScoringExtensionsV3,
            FlatWardPaymentV3,
        };
        use crate::policy_observation_v6::HistoricalSourceContextV6;

        let actor = observation.acting_player;
        let mut output = FlatScoringExtensionsV3::default();
        let mut authority_mapping = Vec::new();
        if let Some(search) = &observation.extensions.decision_local_library {
            if search.chooser != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let mut object_indices = Vec::with_capacity(search.cards.len());
            let mut public_class_ordinals = Vec::with_capacity(search.cards.len());
            let mut previous_class = None;
            let mut class_ordinal = 0_u32;
            for (index, card) in search.cards.iter().enumerate() {
                let stable = &card.stable;
                let class = (
                    stable.card_db_id,
                    seat_index(stable.owner),
                    seat_index(stable.controller),
                    flat_zone(stable.zone) as u8,
                );
                if stable.zone != Zone::Library
                    || stable.owner != search.library_owner
                    || previous_class.is_some_and(|previous| previous > class)
                    || search.cards[..index].iter().any(|prior| {
                        prior.stable.arena_id == stable.arena_id
                            && prior.stable.zone_change_count == stable.zone_change_count
                    })
                {
                    return Err(FlatDecisionErrorV2::ObservationContract);
                }
                if previous_class.is_some_and(|previous| previous != class) {
                    class_ordinal = class_ordinal
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                }
                previous_class = Some(class);
                let model_index = match self.resolve_reference(stable, actor) {
                    Ok(index) => index,
                    Err(FlatDecisionErrorV2::InvalidReference) => {
                        let index = self.add_private_card(
                            card,
                            actor,
                            FlatObjectGroupV2::PrivateContext,
                            FlatObjectSourceKindV2::Private,
                            class_ordinal,
                            DECISION_LOCAL_LIBRARY_KIND_V3,
                        )?;
                        output.appended_object_indices.push(index);
                        index
                    }
                    Err(error) => return Err(error),
                };
                authority_mapping.push((
                    Self::extension_authority_v3(
                        stable,
                        actor,
                        FlatActionObjectGroupV1::DecisionLocalLibrary,
                        index,
                    )?,
                    model_index,
                ));
                object_indices.push(model_index);
                public_class_ordinals.push(class_ordinal);
            }
            output.decision_local_library = Some(FlatDecisionLocalLibraryV3 {
                chooser: relative_player(search.chooser, actor),
                library_owner: relative_player(search.library_owner, actor),
                object_indices,
                public_class_ordinals,
            });
        }

        let public_stack = &observation.projection.surface.stack;
        for (index, historical) in observation
            .extensions
            .historical_public_sources
            .iter()
            .enumerate()
        {
            if observation.extensions.historical_public_sources[..index]
                .iter()
                .any(|prior| prior.context == historical.context)
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let (ordinal, pending_effect) = match historical.context {
                HistoricalSourceContextV6::Stack { stack_index } => {
                    let item = public_stack
                        .get(
                            usize::try_from(stack_index)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                    if historical.stack_item_kind == StackItemKindV2::Spell
                        || item.source != historical.source
                        || item.stack_item_kind != historical.stack_item_kind
                    {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    (stack_index, false)
                }
                HistoricalSourceContextV6::PendingEffect => {
                    let pending = observation
                        .projection
                        .surface
                        .engine_context
                        .pending_effect
                        .as_ref()
                        .ok_or(FlatDecisionErrorV2::ObservationContract)?;
                    if pending.source.as_ref() != Some(&historical.source) {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    (usize_u32(public_stack.len())?, true)
                }
            };
            let (model_index, appended) = self.add_public_historical_source(
                &historical.source,
                actor,
                ordinal,
                pending_effect,
            )?;
            if appended {
                output.appended_object_indices.push(model_index);
            }
            authority_mapping.push((
                Self::extension_authority_v3(
                    &historical.source,
                    actor,
                    FlatActionObjectGroupV1::HistoricalPublicSource,
                    index,
                )?,
                model_index,
            ));
            output
                .historical_public_sources
                .push(FlatHistoricalPublicSourceV3 {
                    context: historical.context,
                    stack_item_kind: historical.stack_item_kind,
                    model_object_index: model_index,
                });
        }

        if let Some(cost) = &observation.extensions.pending_cast_object_cost {
            let selected_count = usize_u32(cost.selected.len())?;
            if selected_count.checked_add(cost.remaining_count) != Some(cost.required_count)
                || cost.selected.iter().enumerate().any(|(index, selected)| {
                    cost.selected[..index].iter().any(|prior| prior == selected)
                })
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_cast_object_cost = Some(FlatPendingCastObjectCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                cast_method: cost.cast_method,
                cost_kind: cost.cost_kind,
                required_count: cost.required_count,
                selected_objects: cost
                    .selected
                    .iter()
                    .map(|stable| self.resolve_reference(stable, actor))
                    .collect::<Result<Vec<_>, _>>()?,
                remaining_count: cost.remaining_count,
            });
        }
        if let Some(cost) = &observation.extensions.pending_chosen_creature_cost {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_cast
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            if cost.controller != actor
                || pending.controller != cost.controller
                || pending.source.as_ref() != Some(&cost.source)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.pending_chosen_creature_cost = Some(FlatPendingChosenCreatureCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                selected_zone: cost.selected_zone,
            });
        }
        for (index, cost) in observation
            .extensions
            .finalized_chosen_creature_costs
            .iter()
            .enumerate()
        {
            let item = public_stack
                .get(cost.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if item.stack_item_kind != StackItemKindV2::Spell
                || item.source != cost.source
                || item.paid_cost_refs.as_slice() != [cost.chosen.clone()]
                || !matches!(cost.chosen.zone, Zone::Battlefield | Zone::Hand)
                || observation.extensions.finalized_chosen_creature_costs[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= cost.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output
                .finalized_chosen_creature_costs
                .push(FlatFinalizedChosenCreatureCostV3 {
                    stack_index: cost.stack_index,
                    source_object: self.resolve_reference(&cost.source, actor)?,
                    chosen_object: self.resolve_finalized_chosen_cost(cost, actor)?,
                    power_lki: cost.power_lki,
                });
        }
        let payment = |ward: &crate::policy_observation_v6::WardPaymentV6,
                       source: &CardStableRefV1|
         -> Result<FlatWardPaymentV3, FlatDecisionErrorV2> {
            let targeting = public_stack
                .get(ward.targeting_stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if targeting.controller != ward.payer {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            Ok(FlatWardPaymentV3 {
                targeting_stack_index: ward.targeting_stack_index,
                targeting_source_object: self.resolve_stack_source(
                    &targeting.source,
                    actor,
                    ward.targeting_stack_index,
                    true,
                )?,
                ward_source_object: self.resolve_reference(source, actor)?,
                payer: relative_player(ward.payer, actor),
                generic: ward.generic,
            })
        };
        if let Some(ward) = &observation.extensions.pending_ward_payment {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            let source = pending
                .source
                .as_ref()
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if ward.payer != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_ward_payment = Some(payment(ward, source)?);
        }
        for (index, ward) in observation
            .extensions
            .queued_ward_payments
            .iter()
            .enumerate()
        {
            let trigger = public_stack
                .get(ward.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if trigger.stack_item_kind != StackItemKindV2::TriggeredAbility
                || ward.payment.targeting_stack_index >= ward.stack_index
                || observation.extensions.queued_ward_payments[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= ward.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.queued_ward_payments.push(FlatQueuedWardPaymentV3 {
                stack_index: ward.stack_index,
                payment: payment(&ward.payment, &trigger.source)?,
            });
        }
        self.v3_action_objects = Some(authority_mapping);
        Ok(output)
    }

    /// Layer B of the pending-trigger-hidden-source reconciliation
    /// (`trigger::pending_trigger_choose_targets_gate_v1` is the shared
    /// gate; `rl_session.rs`'s `flat_visible_action_object_components_v1`
    /// is layer A). When the gate is open, registers the trigger's frozen
    /// source as an ordinary `HistoricalPublicSource` row via
    /// `add_validated_historical_source_v3` -- the exact same registration
    /// path `register_extensions_v3` already uses for a resolving effect's
    /// or a non-spell stack item's historical source, reusing its existing
    /// group instead of adding a new discriminant -- and appends the
    /// matching `v3_action_objects` authority entry so
    /// `validate_cached_tables` accepts layer A's action object.
    ///
    /// The gate closes for every decision except `Decision::ChooseTargets`
    /// on `pending_triggers[0]`, so no other decision (in particular
    /// `Decision::OrderTriggers`) ever gains a row here. Entries are only
    /// appended to whatever `register_extensions_v3` already produced,
    /// never replacing or reordering them, so no previously-succeeding
    /// decision's encoding can change.
    fn append_pending_trigger_frozen_source_authority_v3(
        &mut self,
        state: &crate::state::GameState,
        actor: PlayerSeatV1,
    ) -> Result<(), FlatDecisionErrorV2> {
        let Some((source, contract, ordinal)) =
            crate::trigger::pending_trigger_choose_targets_gate_v1(state)
        else {
            return Ok(());
        };
        let stable = CardStableRefV1 {
            arena_id: source.0,
            card_db_id: crate::rl::projected_card_def(state, source, contract.zone_change_count),
            owner: contract.owner.into(),
            controller: contract.controller.into(),
            zone: contract.zone,
            zone_change_count: contract.zone_change_count,
        };
        // Deliberately NOT `output.appended_object_indices.push(model_index)`
        // the way `register_extensions_v3`'s own historical-source loop does
        // for a newly appended row: the tensorizer
        // (`native_flat_tensorizer_v2.rs`'s `build_object_projection_v3`)
        // only accepts an appended `PendingContext` row when it also appears
        // in `extensions.historical_public_sources`, keyed by a
        // `HistoricalSourceContextV6` variant -- and this case has neither
        // `Stack{stack_index}` (the source is not on the stack) nor
        // `PendingEffect` (unrelated engine state) to legitimately use, and
        // must not gain a new variant (frozen contract). Leaving it out of
        // `appended_object_indices` instead lets the row fall into the
        // tensorizer's ordinary "common" object bucket, sorted by
        // `(group, visible_ordinal)` like any other registered object,
        // which the V3 scoring test below proves does not error. The
        // documented residual is a possible `visible_ordinal` collision
        // against a real historical-source row's raw stack-index ordinal
        // when non-spell stack items don't start at stack index 0 (this
        // decision's own ordinal is `historical row count + trigger
        // position`, which is not guaranteed to be free of every real
        // stack-index gap) -- the tensorizer's own `ObjectOrder` check
        // catches that case safely (`Err`, not silent corruption) rather
        // than mis-scoring it.
        let (model_index, _appended) =
            self.add_validated_historical_source_v3(&stable, actor, ordinal)?;
        let authority = Self::extension_authority_v3(
            &stable,
            actor,
            FlatActionObjectGroupV1::HistoricalPublicSource,
            usize::try_from(ordinal).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        )?;
        if let Some(mapping) = self.v3_action_objects.as_mut() {
            mapping.push((authority, model_index));
        }
        Ok(())
    }

    pub(crate) fn build_scoring_owned_v3(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
        repair_public_relations: bool,
    ) -> Result<crate::flat_policy_v3::FlatDecisionV3, FlatDecisionErrorV2> {
        self.clear_typed_cache(session.game_state());
        self.v3_action_objects = Some(Vec::new());
        let action_count = usize::try_from(expected.legal_action_count)
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        let max_refs = action_count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        self.actions
            .resize(action_count, FlatActionCoreV1::default());
        self.action_refs
            .resize(max_refs, FlatActionRefV2::default());
        self.action_objects
            .resize(max_refs, FlatActionObjectV2::default());
        let action_slice = session.encode_current_flat_action_slice_v3(
            expected,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut self.actions,
                refs: &mut self.action_refs,
                objects: &mut self.action_objects,
            },
        )?;
        self.actions.truncate(
            usize::try_from(action_slice.active_action_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_refs.truncate(
            usize::try_from(action_slice.active_ref_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_objects
            .truncate(usize::from(action_slice.active_object_count));
        let observation = session.flat_policy_observation_v3(expected)?;
        if observation.schema_version != 6
            || observation.acting_player != expected.acting_player
            || observation.step_index != expected.step
            || observation.physical_decision_id != expected.physical_decision_id
            || observation.substep_index != expected.substep_index
            || observation.substep_count != expected.substep_count
            || observation.card_db_hash != action_slice.binding.0.card_db_hash
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        self.build_globals(&observation)?;
        self.register_objects(&observation)?;
        let extensions = self.register_extensions_v3(&observation)?;
        self.append_pending_trigger_frozen_source_authority_v3(
            session.game_state(),
            observation.acting_player,
        )?;
        if repair_public_relations {
            self.register_exiled_by_sources_for_v3_evaluation(&observation)?;
        }
        self.build_relations(&observation)?;
        self.validate_cached_tables()?;
        if self.scorer_actions.len() != self.actions.len()
            || self.scorer_action_refs.len() != self.action_refs.len()
        {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        let decision = crate::flat_policy_v3::FlatDecisionV3 {
            binding: action_slice.binding,
            globals: self.globals,
            extensions,
        };
        // Publish all scorer-visible rows only after every authority and
        // relation has validated. No V2 binding is cached or exposed here.
        std::mem::swap(&mut self.objects, buffers.objects);
        std::mem::swap(&mut self.relations, buffers.relations);
        std::mem::swap(&mut self.object_subtypes, buffers.object_subtypes);
        std::mem::swap(&mut self.ability_uses, buffers.ability_uses);
        std::mem::swap(&mut self.goads, buffers.goads);
        std::mem::swap(&mut self.completed_dungeons, buffers.completed_dungeons);
        std::mem::swap(
            &mut self.effect_subtype_changes,
            buffers.effect_subtype_changes,
        );
        std::mem::swap(
            &mut self.context_path_elements,
            buffers.context_path_elements,
        );
        std::mem::swap(&mut self.scorer_actions, buffers.actions);
        std::mem::swap(&mut self.scorer_action_refs, buffers.action_refs);
        Ok(decision)
    }

    /// Evaluation adapter only. The V6 producer already authenticates each
    /// public ExiledBy relation against its live source or linked-exile record.
    /// Register only missing sources actually present in this actor projection,
    /// so hidden records cannot introduce model rows or affect row ordinals.
    fn register_exiled_by_sources_for_v3_evaluation(
        &mut self,
        observation: &ObservationV6,
    ) -> Result<(), FlatDecisionErrorV2> {
        let actor = observation.acting_player;
        let mut appended = 0_u32;
        for relation in &observation.projection.surface.object_relations {
            let ObjectRelationPublicV4::ExiledBy { exiled_by, .. } = relation else {
                continue;
            };
            match self.resolve_reference(exiled_by, actor) {
                Ok(_) => continue,
                Err(FlatDecisionErrorV2::InvalidReference) => {}
                Err(error) => return Err(error),
            }
            // The shared ceiling is 1 + stack length. Compute it from the
            // actor projection here, without any hidden state dependency.
            let ordinal = usize_u32(observation.projection.surface.stack.len())?
                .checked_add(1 + FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1 as u32)
                .and_then(|base| base.checked_add(appended))
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            self.add_validated_historical_source_v3(exiled_by, actor, ordinal)?;
            appended = appended
                .checked_add(1)
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        }
        Ok(())
    }

    fn build_cache(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
    ) -> Result<(), FlatDecisionErrorV2> {
        self.clear_typed_cache(session.game_state());
        let action_count = usize::try_from(expected.legal_action_count)
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        let max_refs = action_count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        self.actions
            .resize(action_count, FlatActionCoreV1::default());
        self.action_refs
            .resize(max_refs, FlatActionRefV2::default());
        self.action_objects
            .resize(max_refs, FlatActionObjectV2::default());
        let action_slice = session.encode_current_flat_action_slice_v2(
            expected,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut self.actions,
                refs: &mut self.action_refs,
                objects: &mut self.action_objects,
            },
        )?;
        self.actions.truncate(
            usize::try_from(action_slice.active_action_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_refs.truncate(
            usize::try_from(action_slice.active_ref_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_objects
            .truncate(usize::from(action_slice.active_object_count));

        let observation = session.flat_policy_observation_v2(expected)?;
        if observation.schema_version != 5
            || observation.acting_player != expected.acting_player
            || observation.step_index != expected.step
            || observation.physical_decision_id != expected.physical_decision_id
            || observation.substep_index != expected.substep_index
            || observation.substep_count != expected.substep_count
            || observation.card_db_hash != action_slice.binding.card_db_hash
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        self.build_globals(&observation)?;
        self.register_objects(&observation)?;
        self.build_relations(&observation)?;
        if let Some(index) = self.unlinked_pending_hand_source {
            let source = crate::rl::public_pending_opponent_hand_source_v2(
                session.game_state(),
                crate::kernel_native_search_opponent_v1::player_id_v1(observation.acting_player),
            )
            .map_err(|_| FlatDecisionErrorV2::InvalidReference)?
            .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            let projected = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .and_then(|pending| pending.source.as_ref());
            if projected != Some(&source) {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            let authority = crate::rl_session::flat_pending_hand_action_object_v2(
                &source,
                observation.acting_player,
            )?;
            self.v3_action_objects = Some(vec![(authority, index)]);
        }
        self.validate_cached_tables()?;
        self.cached_binding = Some(action_slice.binding);
        Ok(())
    }

    fn validate_cached_tables(&mut self) -> Result<(), FlatDecisionErrorV2> {
        let object_count = usize_u32(self.objects.len())?;
        if self.object_keys.len() != self.objects.len() {
            return Err(FlatDecisionErrorV2::InvalidReference);
        }
        let mut blocked_mapping_count = 0_u32;
        for (relation_index, relation) in self.relations.iter().enumerate() {
            if relation
                .source_object
                .is_some_and(|index| index >= object_count)
                || relation
                    .target_object
                    .is_some_and(|index| index >= object_count)
            {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
            match (relation.role, relation.payload) {
                (
                    FlatRelationRoleV2::CombatAttacker,
                    FlatRelationPayloadV2::CombatAttacker {
                        blocked_order: Some(order),
                    },
                ) => {
                    if self.relations[..relation_index].iter().any(|prior| {
                        matches!(
                            prior.payload,
                            FlatRelationPayloadV2::CombatAttacker {
                                blocked_order: Some(prior_order)
                            } if prior_order == order
                        )
                    }) {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    blocked_mapping_count = blocked_mapping_count
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                }
                (
                    FlatRelationRoleV2::CombatAttacker,
                    FlatRelationPayloadV2::CombatAttacker {
                        blocked_order: None,
                    },
                ) => {}
                (FlatRelationRoleV2::CombatAttacker, _)
                | (_, FlatRelationPayloadV2::CombatAttacker { .. }) => {
                    return Err(FlatDecisionErrorV2::InconsistentReference);
                }
                _ => {}
            }
        }
        if self
            .relations
            .iter()
            .any(|relation| match relation.payload {
                FlatRelationPayloadV2::CombatAttacker {
                    blocked_order: Some(order),
                } => order >= blocked_mapping_count,
                _ => false,
            })
        {
            return Err(FlatDecisionErrorV2::InconsistentReference);
        }
        for relation in self
            .relations
            .iter()
            .filter(|relation| relation.role == FlatRelationRoleV2::CombatBlocker)
        {
            if relation.primary_order >= blocked_mapping_count
                || relation.payload != FlatRelationPayloadV2::None
                || relation.associated_order > 1
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            let matching_pair_count = self
                .relations
                .iter()
                .filter(|candidate| {
                    candidate.role == FlatRelationRoleV2::CombatBlocker
                        && candidate.source_object == relation.source_object
                        && candidate.primary_order == relation.primary_order
                        && candidate.secondary_order == relation.secondary_order
                        && candidate.associated_order != relation.associated_order
                        && candidate.associated_order <= 1
                })
                .count();
            if matching_pair_count != 1 {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
        }
        for row in &self.object_subtypes {
            if row.object_index >= object_count {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
        }
        for row in &self.ability_uses {
            if row.object_index >= object_count {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
        }
        for row in &self.goads {
            if row.object_index >= object_count {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
        }
        for (index, object) in self.objects.iter().enumerate() {
            if self.object_keys[index].is_some_and(|key| {
                !(1..=65_536).contains(&key.card_token) || key.card_token != object.card_token
            }) {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
            let index = usize_u32(index)?;
            let subtype_end = object
                .subtype_start
                .checked_add(object.subtype_count)
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            let ability_end = object
                .ability_use_start
                .checked_add(object.ability_use_count)
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            let goad_end = object
                .goad_start
                .checked_add(object.goad_count)
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            if subtype_end > usize_u32(self.object_subtypes.len())?
                || ability_end > usize_u32(self.ability_uses.len())?
                || goad_end > usize_u32(self.goads.len())?
                || self.object_subtypes[usize::try_from(object.subtype_start)
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?
                    ..usize::try_from(subtype_end)
                        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?]
                    .iter()
                    .any(|row| row.object_index != index)
                || self.ability_uses[usize::try_from(object.ability_use_start)
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?
                    ..usize::try_from(ability_end)
                        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?]
                    .iter()
                    .any(|row| row.object_index != index)
                || self.goads[usize::try_from(object.goad_start)
                    .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?
                    ..usize::try_from(goad_end)
                        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?]
                    .iter()
                    .any(|row| row.object_index != index)
            {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
        }
        let mut action_object_to_model_object =
            std::mem::take(&mut self.action_object_to_model_object);
        action_object_to_model_object.clear();
        let mut claimed_model_objects = std::mem::take(&mut self.claimed_model_objects);
        claimed_model_objects.clear();
        let mut scorer_actions = std::mem::take(&mut self.scorer_actions);
        scorer_actions.clear();
        let mut scorer_action_refs = std::mem::take(&mut self.scorer_action_refs);
        scorer_action_refs.clear();
        let scorer_validation = (|| -> Result<(), FlatDecisionErrorV2> {
            if self
                .action_objects
                .iter()
                .any(|object| !(1..=65_536).contains(&object.card_token))
                || self
                    .action_refs
                    .iter()
                    .any(|reference| !(1..=65_536).contains(&reference.card_token))
            {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
            scorer_actions
                .try_reserve(self.actions.len())
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            scorer_actions.extend(
                self.actions
                    .iter()
                    .copied()
                    .map(FlatScorerActionCoreV2::from),
            );
            action_object_to_model_object
                .try_reserve(self.action_objects.len())
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            claimed_model_objects
                .try_reserve(self.objects.len())
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            claimed_model_objects.resize(self.objects.len(), false);
            for (action_object_index, action_object) in self.action_objects.iter().enumerate() {
                let v3_authority = matches!(
                    action_object.group,
                    FlatActionObjectGroupV1::DecisionLocalLibrary
                        | FlatActionObjectGroupV1::HistoricalPublicSource
                );
                let v3_model_index = self.v3_action_objects.as_ref().and_then(|mapping| {
                    mapping.iter().find_map(|(authority, index)| {
                        (authority == action_object).then_some(*index)
                    })
                });
                let mut matching_model_objects = self
                    .objects
                    .iter()
                    .zip(&self.object_keys)
                    .enumerate()
                    .filter_map(|(model_object_index, (object, key))| {
                        if v3_authority {
                            return (v3_model_index == u32::try_from(model_object_index).ok())
                                .then_some(model_object_index);
                        }
                        let Some(key) = key else { return None };
                        let group_matches = match action_object.group {
                            FlatActionObjectGroupV1::SelfHand => {
                                object.group == FlatObjectGroupV2::SelfHand
                            }
                            FlatActionObjectGroupV1::KnownOpponentHand => {
                                object.group == FlatObjectGroupV2::KnownOpponentHand
                            }
                            FlatActionObjectGroupV1::SelfBattlefield => {
                                object.group == FlatObjectGroupV2::SelfBattlefield
                            }
                            FlatActionObjectGroupV1::OpponentBattlefield => {
                                object.group == FlatObjectGroupV2::OpponentBattlefield
                            }
                            FlatActionObjectGroupV1::SelfGraveyard => {
                                object.group == FlatObjectGroupV2::SelfGraveyard
                            }
                            FlatActionObjectGroupV1::OpponentGraveyard => {
                                object.group == FlatObjectGroupV2::OpponentGraveyard
                            }
                            FlatActionObjectGroupV1::Exile => {
                                object.group == FlatObjectGroupV2::Exile
                            }
                            FlatActionObjectGroupV1::Stack => {
                                object.group == FlatObjectGroupV2::Stack
                                    || (object.group == FlatObjectGroupV2::PendingContext
                                        && object.source_kind == FlatObjectSourceKindV2::Pending)
                            }
                            FlatActionObjectGroupV1::Command => false,
                            FlatActionObjectGroupV1::KnownSelfLibrary => {
                                object.group == FlatObjectGroupV2::KnownSelfLibrary
                            }
                            FlatActionObjectGroupV1::KnownOpponentLibrary => {
                                object.group == FlatObjectGroupV2::KnownOpponentLibrary
                            }
                            FlatActionObjectGroupV1::DecisionLocalLibrary
                            | FlatActionObjectGroupV1::HistoricalPublicSource => false,
                        };
                        let ordinal_matches = object.group == FlatObjectGroupV2::PendingContext
                            || object.visible_ordinal
                                == u32::from(action_object.actor_visible_ordinal);
                        (group_matches
                            && ordinal_matches
                            && key.card_token == action_object.card_token
                            && key.owner as u8 == action_object.owner_relative
                            && key.controller as u8 == action_object.controller_relative
                            && key.zone as u8 == action_object.zone
                            && key.zone_change_count == action_object.zone_change_count)
                            .then_some(model_object_index)
                    });
                let Some(model_object_index) = matching_model_objects.next() else {
                    return Err(FlatDecisionErrorV2::InvalidReference);
                };
                if matching_model_objects.next().is_some()
                    || (claimed_model_objects[model_object_index] && !v3_authority)
                    || self.action_refs.iter().any(|reference| {
                        usize::from(reference.object_index) == action_object_index
                            && reference.card_token != action_object.card_token
                    })
                {
                    return Err(FlatDecisionErrorV2::InvalidReference);
                }
                claimed_model_objects[model_object_index] = true;
                action_object_to_model_object.push(usize_u32(model_object_index)?);
            }
            if self
                .action_refs
                .iter()
                .any(|reference| usize::from(reference.object_index) >= self.action_objects.len())
            {
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
            scorer_action_refs
                .try_reserve(self.action_refs.len())
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            for reference in &self.action_refs {
                let model_object_index = *action_object_to_model_object
                    .get(usize::from(reference.object_index))
                    .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                let model_object = self
                    .objects
                    .get(
                        usize::try_from(model_object_index)
                            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                    )
                    .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                if reference.action_index >= usize_u32(self.actions.len())?
                    || model_object.card_token != reference.card_token
                {
                    return Err(FlatDecisionErrorV2::InvalidReference);
                }
                scorer_action_refs.push(FlatScorerActionRefV2 {
                    action_index: reference.action_index,
                    projection_role_id: flat_action_ref_projection_role_id_v2(reference.role),
                    order_index: reference.order_index,
                    associated_order: reference.associated_order,
                    card_token: reference.card_token,
                    model_object_index,
                });
            }
            Ok(())
        })();
        self.action_object_to_model_object = action_object_to_model_object;
        self.claimed_model_objects = claimed_model_objects;
        self.scorer_actions = scorer_actions;
        self.scorer_action_refs = scorer_action_refs;
        scorer_validation
    }

    #[cfg(test)]
    fn cached_scorer_action_refs_v2(
        &self,
        binding: FlatActionDecisionBindingV2,
    ) -> Result<&[FlatScorerActionRefV2], FlatDecisionErrorV2> {
        if self.cached_binding != Some(binding) {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        Ok(&self.scorer_action_refs)
    }

    fn ensure_cache(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
    ) -> Result<FlatActionDecisionBindingV2, FlatDecisionErrorV2> {
        if let Some(binding) = self.cached_binding {
            let describes_expected = binding.episode_id == expected.episode_id
                && binding.environment_revision == expected.environment_revision
                && binding.bound_policy_step_count == expected.step
                && binding.physical_decision_id == expected.physical_decision_id
                && binding.substep_index == expected.substep_index
                && binding.substep_count == expected.substep_count
                && binding.acting_player
                    == match expected.acting_player {
                        PlayerSeatV1::P0 => 0,
                        PlayerSeatV1::P1 => 1,
                    }
                && binding.legal_action_count == expected.legal_action_count
                && self.hand_knowledge_by_name_v2 == session.game_state().hand_knowledge_by_name_v2;
            if describes_expected {
                session.flat_policy_validate_cached_binding_v2(expected, binding)?;
                return Ok(binding);
            }
        }
        self.build_cache(session, expected)?;
        self.cached_binding
            .ok_or(FlatDecisionErrorV2::ObservationContract)
    }

    fn cached_decision_v2(
        &self,
        action_binding: FlatActionDecisionBindingV2,
    ) -> Result<FlatDecisionV2, FlatDecisionErrorV2> {
        if self.cached_binding != Some(action_binding) {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        Ok(FlatDecisionV2 {
            binding: FlatDecisionBindingV2 {
                action_binding,
                typed_layout_version: FLAT_POLICY_TYPED_LAYOUT_VERSION_V2,
                feature_inventory_version: FLAT_POLICY_FEATURE_INVENTORY_VERSION_V2,
                enum_mapping_version: FLAT_POLICY_ENUM_MAPPING_VERSION_V2,
                object_group_mapping_version: FLAT_POLICY_OBJECT_GROUP_MAPPING_VERSION_V2,
                relation_role_mapping_version: FLAT_POLICY_RELATION_ROLE_MAPPING_VERSION_V2,
                context_subrole_mapping_version: FLAT_POLICY_CONTEXT_SUBROLE_MAPPING_VERSION_V2,
                action_ref_projection_role_mapping_version:
                    FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V2,
                contract_digests: FLAT_POLICY_CONTRACT_DIGESTS_V2,
            },
            globals: self.globals,
            active_object_count: usize_u32(self.objects.len())?,
            active_relation_count: usize_u32(self.relations.len())?,
            active_object_subtype_count: usize_u32(self.object_subtypes.len())?,
            active_ability_use_count: usize_u32(self.ability_uses.len())?,
            active_goad_count: usize_u32(self.goads.len())?,
            active_completed_dungeon_count: usize_u32(self.completed_dungeons.len())?,
            active_effect_subtype_change_count: usize_u32(self.effect_subtype_changes.len())?,
            active_context_path_element_count: usize_u32(self.context_path_elements.len())?,
            active_action_count: usize_u32(self.actions.len())?,
            active_action_ref_count: usize_u32(self.action_refs.len())?,
            active_action_object_count: usize_u32(self.action_objects.len())?,
        })
    }
}

/// Fresh-lineage (V4 contract) extension registration and scoring entry
/// point. Additive sibling of the block above: `register_extensions_v3` and
/// `build_scoring_owned_v3` are never called from here, are not modified by
/// this block, and stay byte-identical, per the plan's fork-not-mutate
/// discipline. Everything below is new code; nothing above this point in
/// the file was edited to add it (only mechanically-derived digest fields
/// in `data/flat_policy_v2/feature_inventory_v2.json` and `goldens_v2.json`
/// change, since `build.rs` byte-hashes this file whole regardless of
/// which lines changed).
impl FlatDecisionEncoderV2 {
    /// Always inserts a fresh model row for a decision-local source, bypassing
    /// `add_validated_historical_source_v3`'s shared-object dedup (which
    /// keys reuse on `(arena_id, zone_change_count, controller)` alone,
    /// ignoring which context produced the row). Two simultaneously hidden
    /// pending triggers that happen to share one physical source object
    /// (one permanent with two abilities triggering off the same event)
    /// must still receive two distinct registry rows, one per position,
    /// since each position needs its own distinct `visible_ordinal` and
    /// `rl_session::flat_action_v4` now resolves each position to a
    /// genuinely separate `HistoricalPublicSource`-group action object.
    /// Reusing one row for both positions would make two authority entries
    /// point at a single row carrying only one of the two ordinals, so the
    /// position whose ordinal lost could never be matched by
    /// `validate_cached_tables`. `object_keys` gets `None` for this row
    /// (never `Some(wanted)`): unlike `add_validated_historical_source_v3`'s
    /// rows, a `PendingTrigger` row must never be found by a LATER
    /// `Stack`/`PendingEffect`/`PendingTrigger` dedup search either, since
    /// every `PendingTrigger` row is already deliberately non-reusable by
    /// construction.
    fn add_unlinked_source_row(
        &mut self,
        stable: &CardStableRefV1,
        actor: PlayerSeatV1,
        ordinal: u32,
        group: FlatObjectGroupV2,
        source_kind: FlatObjectSourceKindV2,
    ) -> Result<u32, FlatDecisionErrorV2> {
        let wanted = self.private_key(stable, actor, HISTORICAL_PUBLIC_SOURCE_KIND_V3);
        let index = usize_u32(self.objects.len())?;
        self.objects.push(FlatObjectCoreV2 {
            card_token: wanted.card_token,
            group,
            source_kind,
            visible_ordinal: ordinal,
            owner: wanted.owner,
            controller: wanted.controller,
            zone: Some(wanted.zone),
            ..FlatObjectCoreV2::default()
        });
        self.object_keys.push(None);
        Ok(index)
    }

    /// Fork of `register_extensions_v3`'s exhaustive match, generalized with
    /// one new arm. Every extension kind except `historical_public_sources`
    /// is byte-for-byte identical logic to V3, reading from `extensions_v7`
    /// (the V7 producer's output, `policy_observation_v7::policy_observation_extensions_v7`)
    /// in place of `observation.extensions` -- those other fields are
    /// unchanged copies of the V6 producer's own output (see
    /// `PolicyObservationExtensionsV7`'s doc comment), so this is not a
    /// behavior change, only a different field path.
    ///
    /// The new `PendingTrigger { position }` arm validates against
    /// `observation.projection.surface.engine_context.pending_triggers.get(position)`:
    /// the entry must exist, its `source` must be `None` (hidden, exactly
    /// what `visible_card_ref` already reports for every `Zone::Library`
    /// trigger source regardless of `library_knowledge`), and its
    /// `controller` must be the acting player. The ordinal is
    /// `trigger::historical_public_source_ordinal_ceiling_v1(state) + position`
    /// -- the identical shared helper the V4 action-slice encoder
    /// (`rl_session::flat_action_v4::pending_trigger_frozen_source_components_v4`)
    /// also calls, so both layers cannot independently drift, mirroring the
    /// discipline the V3 mechanism already established for its single
    /// (always-0) position.
    ///
    /// # Collision-freedom argument (2+ simultaneously hidden triggers)
    ///
    /// `historical_public_source_ordinal_ceiling_v1(state) == 1 + state.stack.len()`
    /// is, by its own proof (trigger.rs doc comment), strictly greater than
    /// every ordinal a *real* historical row (`Stack{stack_index}`, which
    /// never exceeds `state.stack.len() - 1`, or the single `PendingEffect`
    /// row, exactly `state.stack.len()`) can ever carry, for any stack
    /// shape. Adding a non-negative `position` only widens that margin
    /// (`ceiling + position >= ceiling > every real ordinal`), so no
    /// `PendingTrigger` row can ever collide with a `Stack` or
    /// `PendingEffect` row. Two *different* `PendingTrigger` rows (positions
    /// `p1 != p2` in the same decision) cannot collide with each other
    /// either, since `ceiling + p1 == ceiling + p2` implies `p1 == p2` by
    /// injectivity of integer addition with a fixed, shared `ceiling` value
    /// (computed once, from the one live `state`, for every position in the
    /// same decision) -- this holds uniformly whether 2 or all 7
    /// (`FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1`) positions are
    /// simultaneously hidden, since the argument never depends on how many
    /// positions are hidden, only that each hidden position keeps its own
    /// distinct `position` index into `state.engine.pending_triggers`. The
    /// duplicate-context guard below (mirroring V3's) additionally refuses
    /// two rows with the identical `context` value outright, so even a
    /// hypothetical future bug that computed the same `position` twice
    /// would surface as `ObservationContract`, not a silent collision.
    ///
    /// # Shared physical source across two hidden positions
    ///
    /// Two simultaneously hidden pending triggers can share one live
    /// source object (one permanent with two abilities both triggering off
    /// the same event, then shuffled into the library together): the same
    /// `arena_id`/`zone_change_count`/`controller` names two different
    /// `PendingTrigger { position }` context values. Design choice: this
    /// registry always inserts one model row PER POSITION
    /// (`add_unlinked_source_row`, below, never
    /// `add_validated_historical_source_v3`'s shared-object dedup), so the
    /// two rows are distinct even though the physical card is not. This
    /// composes with `rl_session::flat_action_v4`'s action-side fix (which
    /// resolves a hidden reference by trigger position, never by scanning
    /// for the first pending trigger with a matching `arena_id`), so the
    /// two positions never collapse into one virtual identity. The
    /// alternative (fail loudly on the shared-source case in both layers)
    /// was rejected: it would make a common two-triggers-one-permanent
    /// card pattern permanently unencodable for the fresh lineage, where
    /// distinct rows cost only one extra `PendingContext` object per
    /// simultaneously-hidden duplicate and are already how `Stack`
    /// contexts (a different physical stack item per row) work.
    fn register_extensions_v4(
        &mut self,
        observation: &ObservationV6,
        extensions_v7: &crate::policy_observation_v7::PolicyObservationExtensionsV7,
        state: &crate::state::GameState,
    ) -> Result<crate::flat_policy_v4::FlatScoringExtensionsV4, FlatDecisionErrorV2> {
        use crate::flat_policy_v3::{
            FlatDecisionLocalLibraryV3, FlatFinalizedChosenCreatureCostV3,
            FlatPendingCastObjectCostV3, FlatPendingChosenCreatureCostV3, FlatQueuedWardPaymentV3,
            FlatWardPaymentV3,
        };
        use crate::flat_policy_v4::{FlatHistoricalPublicSourceV4, FlatScoringExtensionsV4};
        use crate::policy_observation_v7::HistoricalSourceContextV7;

        let actor = observation.acting_player;
        let mut output = FlatScoringExtensionsV4::default();
        let mut authority_mapping = Vec::new();
        if let Some(search) = &extensions_v7.decision_local_library {
            if search.chooser != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let mut object_indices = Vec::with_capacity(search.cards.len());
            let mut public_class_ordinals = Vec::with_capacity(search.cards.len());
            let mut previous_class = None;
            let mut class_ordinal = 0_u32;
            for (index, card) in search.cards.iter().enumerate() {
                let stable = &card.stable;
                let class = (
                    stable.card_db_id,
                    seat_index(stable.owner),
                    seat_index(stable.controller),
                    flat_zone(stable.zone) as u8,
                );
                if stable.zone != Zone::Library
                    || stable.owner != search.library_owner
                    || previous_class.is_some_and(|previous| previous > class)
                    || search.cards[..index].iter().any(|prior| {
                        prior.stable.arena_id == stable.arena_id
                            && prior.stable.zone_change_count == stable.zone_change_count
                    })
                {
                    return Err(FlatDecisionErrorV2::ObservationContract);
                }
                if previous_class.is_some_and(|previous| previous != class) {
                    class_ordinal = class_ordinal
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                }
                previous_class = Some(class);
                let model_index = match self.resolve_reference(stable, actor) {
                    Ok(index) => index,
                    Err(FlatDecisionErrorV2::InvalidReference) => {
                        let index = self.add_private_card(
                            card,
                            actor,
                            FlatObjectGroupV2::PrivateContext,
                            FlatObjectSourceKindV2::Private,
                            class_ordinal,
                            DECISION_LOCAL_LIBRARY_KIND_V3,
                        )?;
                        output.appended_object_indices.push(index);
                        index
                    }
                    Err(error) => return Err(error),
                };
                authority_mapping.push((
                    Self::extension_authority_v3(
                        stable,
                        actor,
                        FlatActionObjectGroupV1::DecisionLocalLibrary,
                        index,
                    )?,
                    model_index,
                ));
                object_indices.push(model_index);
                public_class_ordinals.push(class_ordinal);
            }
            output.decision_local_library = Some(FlatDecisionLocalLibraryV3 {
                chooser: relative_player(search.chooser, actor),
                library_owner: relative_player(search.library_owner, actor),
                object_indices,
                public_class_ordinals,
            });
        }

        // Per-arm insertion (not a shared post-match block): `PendingTrigger`
        // rows must never share a model row with anything else, even when
        // their live source object is identical to another hidden
        // position's (see `add_unlinked_source_row`'s doc comment for
        // the full collision-freedom argument), so that arm calls a
        // different, dedup-free insertion primitive than the `Stack`/
        // `PendingEffect` arms (which keep V3's exact
        // `add_validated_historical_source_v3` reuse behavior, including
        // its own `index` (loop position) authority-ordinal convention,
        // since those two contexts are never referenced through a
        // `HistoricalPublicSource`-group action object).
        let public_stack = &observation.projection.surface.stack;
        for (index, historical) in extensions_v7.historical_public_sources.iter().enumerate() {
            if extensions_v7.historical_public_sources[..index]
                .iter()
                .any(|prior| prior.context == historical.context)
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let model_index = match historical.context {
                HistoricalSourceContextV7::Stack { stack_index } => {
                    let item = public_stack
                        .get(
                            usize::try_from(stack_index)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                    if historical.stack_item_kind == StackItemKindV2::Spell
                        || item.source != historical.source
                        || item.stack_item_kind != historical.stack_item_kind
                    {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let (model_index, appended) = self.add_public_historical_source(
                        &historical.source,
                        actor,
                        stack_index,
                        false,
                    )?;
                    if appended {
                        output.appended_object_indices.push(model_index);
                    }
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            index,
                        )?,
                        model_index,
                    ));
                    model_index
                }
                HistoricalSourceContextV7::PendingEffect => {
                    let pending = observation
                        .projection
                        .surface
                        .engine_context
                        .pending_effect
                        .as_ref()
                        .ok_or(FlatDecisionErrorV2::ObservationContract)?;
                    if pending.source.as_ref() != Some(&historical.source) {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let ordinal = usize_u32(public_stack.len())?;
                    let (model_index, appended) = self.add_public_historical_source(
                        &historical.source,
                        actor,
                        ordinal,
                        true,
                    )?;
                    if appended {
                        output.appended_object_indices.push(model_index);
                    }
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            index,
                        )?,
                        model_index,
                    ));
                    model_index
                }
                HistoricalSourceContextV7::PendingTrigger { position } => {
                    let trigger_index = usize::try_from(position)
                        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
                    let entry = observation
                        .projection
                        .surface
                        .engine_context
                        .pending_triggers
                        .get(trigger_index)
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                    if entry.source.is_some() || entry.controller != actor {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let ordinal =
                        crate::trigger::historical_public_source_ordinal_ceiling_v1(state)
                            .and_then(|ceiling| ceiling.checked_add(position))
                            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                    let model_index = self.add_unlinked_source_row(
                        &historical.source,
                        actor,
                        ordinal,
                        FlatObjectGroupV2::PendingContext,
                        FlatObjectSourceKindV2::Pending,
                    )?;
                    output.appended_object_indices.push(model_index);
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            usize::try_from(ordinal)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )?,
                        model_index,
                    ));
                    model_index
                }
            };
            output
                .historical_public_sources
                .push(FlatHistoricalPublicSourceV4 {
                    context: historical.context,
                    stack_item_kind: historical.stack_item_kind,
                    model_object_index: model_index,
                });
        }

        // Root cause (campaign-002 b/block3-nine-attempt-1 iteration 5 slot
        // 8, Elves vs Spy, P1 Surface step 245): a linked-exile source
        // (Mesmeric Fiend) that has already exiled a card under
        // `object.v4.exiled_by` names itself, in `object_relations_public_v4`
        // (`rl.rs`), by the frozen `AbilitySourceContractV4` identity it
        // captured in `state.engine.linked_exile_records` at the moment it
        // performed the exile -- and keeps doing so, via `ExiledBy`'s
        // `exiled_by` field, for as long as that record is outstanding
        // (until its own leaves-the-battlefield trigger resolves
        // `EffectOp::ReturnObjectsExiledBySource`, which removes the
        // record). The historical-source loop above only ever registers a
        // source's frozen identity while it is independently visible to
        // this observation as a nonspell stack item
        // (`HistoricalSourceContextV7::Stack`/`PendingEffect`) or a hidden
        // pending trigger (`PendingTrigger`); once the source's own
        // leaves-the-battlefield trigger is no longer any of those three
        // things this observation's `extensions_v7.historical_public_sources`
        // can see -- for example because that trigger has already resolved
        // even though a *different*, still-outstanding record naming the
        // same frozen incarnation has not (a linked-exile source can record
        // more than one outstanding exile across its lifetime) -- nothing
        // registers it, and `build_relations`'s `ExiledBy` arm
        // (`resolve_reference`) fails with a bare `InvalidReference`:
        // `object_keys` has no live row (the source's live incarnation, if
        // it still exists at all, is a later, different `zone_change_count`)
        // and no historical one either.
        //
        // Registering every outstanding record's frozen source here,
        // unconditionally, closes that gap: `add_validated_historical_source_v3`
        // already dedups by-incarnation against any row the loop above just
        // added (or any ordinary live registration, if the source in fact
        // never left), so this is a pure safety net, never a duplicate. The
        // ordinal namespace is deliberately placed past every position a
        // `PendingTrigger` row could ever claim (`ceiling +
        // FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1 + index`, `ceiling` itself
        // already proven past every `Stack`/`PendingEffect` ordinal --
        // `historical_public_source_ordinal_ceiling_v1`'s own doc comment),
        // so it can never collide with the loop above under the tensorizer's
        // `(group, visible_ordinal)` uniqueness requirement
        // (`native_flat_tensorizer_v2.rs`'s `NativeFlatTensorErrorV2::ObjectOrder`).
        //
        // Hermetic coverage: `flat_policy_v4::tests::
        // v4_exiled_by_resolves_when_its_source_has_no_independent_historical_registration`.
        // V4-only: this function is never called from the frozen V3 path,
        // and `register_extensions_v3` is untouched.
        for (index, record) in state.engine.linked_exile_records.iter().enumerate() {
            let index =
                u32::try_from(index).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            let ordinal = crate::trigger::historical_public_source_ordinal_ceiling_v1(state)
                .and_then(|ceiling| {
                    ceiling.checked_add(u32::try_from(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1).ok()?)
                })
                .and_then(|base| base.checked_add(index))
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            let source = CardStableRefV1 {
                arena_id: record.source.source.0,
                card_db_id: crate::rl::projected_card_def(
                    state,
                    record.source.source,
                    record.source.zone_change_count,
                ),
                owner: record.source.owner.into(),
                controller: record.source.controller.into(),
                zone: record.source.zone,
                zone_change_count: record.source.zone_change_count,
            };
            self.add_validated_historical_source_v3(&source, actor, ordinal)?;
        }

        if let Some(cost) = &extensions_v7.pending_cast_object_cost {
            let selected_count = usize_u32(cost.selected.len())?;
            if selected_count.checked_add(cost.remaining_count) != Some(cost.required_count)
                || cost.selected.iter().enumerate().any(|(index, selected)| {
                    cost.selected[..index].iter().any(|prior| prior == selected)
                })
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_cast_object_cost = Some(FlatPendingCastObjectCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                cast_method: cost.cast_method,
                cost_kind: cost.cost_kind,
                required_count: cost.required_count,
                selected_objects: cost
                    .selected
                    .iter()
                    .map(|stable| self.resolve_reference(stable, actor))
                    .collect::<Result<Vec<_>, _>>()?,
                remaining_count: cost.remaining_count,
            });
        }
        if let Some(cost) = &extensions_v7.pending_chosen_creature_cost {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_cast
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            if cost.controller != actor
                || pending.controller != cost.controller
                || pending.source.as_ref() != Some(&cost.source)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.pending_chosen_creature_cost = Some(FlatPendingChosenCreatureCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                selected_zone: cost.selected_zone,
            });
        }
        for (index, cost) in extensions_v7
            .finalized_chosen_creature_costs
            .iter()
            .enumerate()
        {
            let item = public_stack
                .get(cost.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if item.stack_item_kind != StackItemKindV2::Spell
                || item.source != cost.source
                || item.paid_cost_refs.as_slice() != [cost.chosen.clone()]
                || !matches!(cost.chosen.zone, Zone::Battlefield | Zone::Hand)
                || extensions_v7.finalized_chosen_creature_costs[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= cost.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output
                .finalized_chosen_creature_costs
                .push(FlatFinalizedChosenCreatureCostV3 {
                    stack_index: cost.stack_index,
                    source_object: self.resolve_reference(&cost.source, actor)?,
                    chosen_object: self.resolve_finalized_chosen_cost(cost, actor)?,
                    power_lki: cost.power_lki,
                });
        }
        let payment = |ward: &crate::policy_observation_v6::WardPaymentV6,
                       source: &CardStableRefV1|
         -> Result<FlatWardPaymentV3, FlatDecisionErrorV2> {
            let targeting = public_stack
                .get(ward.targeting_stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if targeting.controller != ward.payer {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            Ok(FlatWardPaymentV3 {
                targeting_stack_index: ward.targeting_stack_index,
                targeting_source_object: self.resolve_stack_source(
                    &targeting.source,
                    actor,
                    ward.targeting_stack_index,
                    true,
                )?,
                ward_source_object: self.resolve_reference(source, actor)?,
                payer: relative_player(ward.payer, actor),
                generic: ward.generic,
            })
        };
        if let Some(ward) = &extensions_v7.pending_ward_payment {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            let source = pending
                .source
                .as_ref()
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if ward.payer != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_ward_payment = Some(payment(ward, source)?);
        }
        for (index, ward) in extensions_v7.queued_ward_payments.iter().enumerate() {
            let trigger = public_stack
                .get(ward.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if trigger.stack_item_kind != StackItemKindV2::TriggeredAbility
                || ward.payment.targeting_stack_index >= ward.stack_index
                || extensions_v7.queued_ward_payments[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= ward.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.queued_ward_payments.push(FlatQueuedWardPaymentV3 {
                stack_index: ward.stack_index,
                payment: payment(&ward.payment, &trigger.source)?,
            });
        }
        self.v3_action_objects = Some(authority_mapping);
        Ok(output)
    }

    /// V4 sibling of `build_scoring_owned_v3`. Item 15: this does not call
    /// `append_pending_trigger_frozen_source_authority_v3` or
    /// `pending_trigger_frozen_source_components_v1` -- the generalized
    /// `PendingTrigger` arm in [`Self::register_extensions_v4`] (paired
    /// with `rl_session::flat_action_v4`'s action-side resolver) already
    /// covers every position that single-slot workaround patched, so it is
    /// not needed on the V4 path. `register_objects`, `build_globals`, and
    /// `build_relations` are reused unmodified: none of the three reads
    /// `observation.extensions` at all (confirmed by inspection), so they
    /// are already generation-agnostic. `validate_cached_tables` is also
    /// reused unmodified: it cross-checks `self.action_objects` against
    /// `self.objects`/`self.v3_action_objects` generically, with no V3-only
    /// assumption baked in.
    ///
    /// `observation` is this decision's `flat_policy_observation_v4` if the
    /// caller already has it.
    pub(crate) fn build_scoring_owned_v4(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
        observation: Option<crate::policy_observation_v6::ObservationV6>,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<crate::flat_policy_v4::FlatDecisionV4, FlatDecisionErrorV2> {
        self.clear_typed_cache(session.game_state());
        let action_count = usize::try_from(expected.legal_action_count)
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        let max_refs = action_count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        self.actions
            .resize(action_count, FlatActionCoreV1::default());
        self.action_refs
            .resize(max_refs, FlatActionRefV2::default());
        self.action_objects
            .resize(max_refs, FlatActionObjectV2::default());
        let action_slice = session.encode_current_flat_action_slice_v4(
            expected,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut self.actions,
                refs: &mut self.action_refs,
                objects: &mut self.action_objects,
            },
        )?;
        self.actions.truncate(
            usize::try_from(action_slice.active_action_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_refs.truncate(
            usize::try_from(action_slice.active_ref_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_objects
            .truncate(usize::from(action_slice.active_object_count));
        // Not `flat_policy_observation_v3`: that helper validates the
        // eagerly built V3 action-slice cache first
        // (`validated_v3_cache`/`current.flat_action_cache_v2`), which the
        // session machinery builds for every V3-mode session regardless of
        // which generation consumes it, and which fails with
        // `HiddenActionReference` for exactly the hidden-`OrderTriggers`
        // states this function exists to handle (it is produced by the
        // V3-only layer this module never calls). See
        // `rl_session::flat_action_v4::flat_policy_observation_v4`'s doc
        // comment for the full explanation.
        let observation = session.scorer_observation_v4(expected, observation)?;
        if observation.schema_version != 6
            || observation.acting_player != expected.acting_player
            || observation.step_index != expected.step
            || observation.physical_decision_id != expected.physical_decision_id
            || observation.substep_index != expected.substep_index
            || observation.substep_count != expected.substep_count
            || observation.card_db_hash != action_slice.binding.0.card_db_hash
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        self.build_globals(&observation)?;
        self.register_objects(&observation)?;
        let extensions_actor =
            crate::kernel_native_search_opponent_v1::player_id_v1(observation.acting_player);
        // CubeV1 scores the rows its own action slice resolved against
        // (`flat_policy_v4.rs` proves they differ from the frozen ones only
        // by a CubeV1 decision-local library); every other mode keeps the
        // frozen producer.
        let extensions_v7 = if session.is_cube_v1() {
            crate::policy_observation_v7::policy_observation_extensions_v7_for_cube_v1(
                session.game_state(),
                extensions_actor,
            )
        } else {
            crate::policy_observation_v7::policy_observation_extensions_v7(
                session.game_state(),
                extensions_actor,
            )
        }
        .map_err(|_| FlatDecisionErrorV2::ObservationContract)?;
        let extensions =
            self.register_extensions_v4(&observation, &extensions_v7, session.game_state())?;
        self.build_relations(&observation)?;
        self.validate_cached_tables()?;
        if self.scorer_actions.len() != self.actions.len()
            || self.scorer_action_refs.len() != self.action_refs.len()
        {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        let decision = crate::flat_policy_v4::FlatDecisionV4 {
            binding: action_slice.binding,
            globals: self.globals,
            extensions,
        };
        // Publish all scorer-visible rows only after every authority and
        // relation has validated. No V2/V3 binding is cached or exposed here.
        std::mem::swap(&mut self.objects, buffers.objects);
        std::mem::swap(&mut self.relations, buffers.relations);
        std::mem::swap(&mut self.object_subtypes, buffers.object_subtypes);
        std::mem::swap(&mut self.ability_uses, buffers.ability_uses);
        std::mem::swap(&mut self.goads, buffers.goads);
        std::mem::swap(&mut self.completed_dungeons, buffers.completed_dungeons);
        std::mem::swap(
            &mut self.effect_subtype_changes,
            buffers.effect_subtype_changes,
        );
        std::mem::swap(
            &mut self.context_path_elements,
            buffers.context_path_elements,
        );
        std::mem::swap(&mut self.scorer_actions, buffers.actions);
        std::mem::swap(&mut self.scorer_action_refs, buffers.action_refs);
        Ok(decision)
    }

    fn register_extensions_v5(
        &mut self,
        observation: &crate::policy_observation_v8::ObservationV8,
        extensions_v8: &crate::policy_observation_v8::PolicyObservationExtensionsV8,
        state: &crate::state::GameState,
    ) -> Result<crate::flat_policy_v5::FlatScoringExtensionsV5, FlatDecisionErrorV2> {
        use crate::flat_policy_v3::{
            FlatDecisionLocalLibraryV3, FlatFinalizedChosenCreatureCostV3,
            FlatPendingCastObjectCostV3, FlatPendingChosenCreatureCostV3, FlatQueuedWardPaymentV3,
            FlatWardPaymentV3,
        };
        use crate::flat_policy_v4::FlatHistoricalPublicSourceV4;
        use crate::flat_policy_v5::FlatScoringExtensionsV5;
        use crate::policy_observation_v7::HistoricalSourceContextV7;

        let actor = observation.acting_player;
        let mut output = FlatScoringExtensionsV5::default();
        let mut authority_mapping = Vec::new();
        if let Some(search) = &extensions_v8.decision_local_library {
            if search.chooser != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let mut object_indices = Vec::with_capacity(search.cards.len());
            let mut public_class_ordinals = Vec::with_capacity(search.cards.len());
            let mut previous_class = None;
            let mut class_ordinal = 0_u32;
            for (index, card) in search.cards.iter().enumerate() {
                let stable = &card.stable;
                let class = (
                    stable.card_db_id,
                    seat_index(stable.owner),
                    seat_index(stable.controller),
                    flat_zone(stable.zone) as u8,
                );
                if stable.zone != Zone::Library
                    || stable.owner != search.library_owner
                    || previous_class.is_some_and(|previous| previous > class)
                    || search.cards[..index].iter().any(|prior| {
                        prior.stable.arena_id == stable.arena_id
                            && prior.stable.zone_change_count == stable.zone_change_count
                    })
                {
                    return Err(FlatDecisionErrorV2::ObservationContract);
                }
                if previous_class.is_some_and(|previous| previous != class) {
                    class_ordinal = class_ordinal
                        .checked_add(1)
                        .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                }
                previous_class = Some(class);
                let model_index = match self.resolve_reference(stable, actor) {
                    Ok(index) => index,
                    Err(FlatDecisionErrorV2::InvalidReference) => {
                        let index = self.add_private_card(
                            card,
                            actor,
                            FlatObjectGroupV2::PrivateContext,
                            FlatObjectSourceKindV2::Private,
                            class_ordinal,
                            DECISION_LOCAL_LIBRARY_KIND_V3,
                        )?;
                        output.appended_object_indices.push(index);
                        index
                    }
                    Err(error) => return Err(error),
                };
                authority_mapping.push((
                    Self::extension_authority_v3(
                        stable,
                        actor,
                        FlatActionObjectGroupV1::DecisionLocalLibrary,
                        index,
                    )?,
                    model_index,
                ));
                object_indices.push(model_index);
                public_class_ordinals.push(class_ordinal);
            }
            output.decision_local_library = Some(FlatDecisionLocalLibraryV3 {
                chooser: relative_player(search.chooser, actor),
                library_owner: relative_player(search.library_owner, actor),
                object_indices,
                public_class_ordinals,
            });
        }

        // Per-arm insertion (not a shared post-match block): `PendingTrigger`
        // rows must never share a model row with anything else, even when
        // their live source object is identical to another hidden
        // position's (see `add_unlinked_source_row`'s doc comment for
        // the full collision-freedom argument), so that arm calls a
        // different, dedup-free insertion primitive than the `Stack`/
        // `PendingEffect` arms (which keep V3's exact
        // `add_validated_historical_source_v3` reuse behavior, including
        // its own `index` (loop position) authority-ordinal convention,
        // since those two contexts are never referenced through a
        // `HistoricalPublicSource`-group action object).
        let public_stack = &observation.projection.surface.stack;
        for (index, historical) in extensions_v8.historical_public_sources.iter().enumerate() {
            if extensions_v8.historical_public_sources[..index]
                .iter()
                .any(|prior| prior.context == historical.context)
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            let model_index = match historical.context {
                HistoricalSourceContextV7::Stack { stack_index } => {
                    let item = public_stack
                        .get(
                            usize::try_from(stack_index)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                    if historical.stack_item_kind == StackItemKindV2::Spell
                        || item.source != historical.source
                        || item.stack_item_kind != historical.stack_item_kind
                    {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let (model_index, appended) = self.add_public_historical_source(
                        &historical.source,
                        actor,
                        stack_index,
                        false,
                    )?;
                    if appended {
                        output.appended_object_indices.push(model_index);
                    }
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            index,
                        )?,
                        model_index,
                    ));
                    model_index
                }
                HistoricalSourceContextV7::PendingEffect => {
                    let pending = observation
                        .projection
                        .surface
                        .engine_context
                        .pending_effect
                        .as_ref()
                        .ok_or(FlatDecisionErrorV2::ObservationContract)?;
                    if pending.source.as_ref() != Some(&historical.source) {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let ordinal = usize_u32(public_stack.len())?;
                    let (model_index, appended) = self.add_public_historical_source(
                        &historical.source,
                        actor,
                        ordinal,
                        true,
                    )?;
                    if appended {
                        output.appended_object_indices.push(model_index);
                    }
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            index,
                        )?,
                        model_index,
                    ));
                    model_index
                }
                HistoricalSourceContextV7::PendingTrigger { position } => {
                    let trigger_index = usize::try_from(position)
                        .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
                    let entry = observation
                        .projection
                        .surface
                        .engine_context
                        .pending_triggers
                        .get(trigger_index)
                        .ok_or(FlatDecisionErrorV2::InvalidReference)?;
                    if entry.source.is_some() || entry.controller != actor {
                        return Err(FlatDecisionErrorV2::InconsistentReference);
                    }
                    let ordinal =
                        crate::trigger::historical_public_source_ordinal_ceiling_v1(state)
                            .and_then(|ceiling| ceiling.checked_add(position))
                            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
                    let model_index = self.add_unlinked_source_row(
                        &historical.source,
                        actor,
                        ordinal,
                        FlatObjectGroupV2::PendingContext,
                        FlatObjectSourceKindV2::Pending,
                    )?;
                    output.appended_object_indices.push(model_index);
                    authority_mapping.push((
                        Self::extension_authority_v3(
                            &historical.source,
                            actor,
                            FlatActionObjectGroupV1::HistoricalPublicSource,
                            usize::try_from(ordinal)
                                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
                        )?,
                        model_index,
                    ));
                    model_index
                }
            };
            output
                .historical_public_sources
                .push(FlatHistoricalPublicSourceV4 {
                    context: historical.context,
                    stack_item_kind: historical.stack_item_kind,
                    model_object_index: model_index,
                });
        }

        // Root cause (campaign-002 b/block3-nine-attempt-1 iteration 5 slot
        // 8, Elves vs Spy, P1 Surface step 245): a linked-exile source
        // (Mesmeric Fiend) that has already exiled a card under
        // `object.v4.exiled_by` names itself, in `object_relations_public_v4`
        // (`rl.rs`), by the frozen `AbilitySourceContractV4` identity it
        // captured in `state.engine.linked_exile_records` at the moment it
        // performed the exile -- and keeps doing so, via `ExiledBy`'s
        // `exiled_by` field, for as long as that record is outstanding
        // (until its own leaves-the-battlefield trigger resolves
        // `EffectOp::ReturnObjectsExiledBySource`, which removes the
        // record). The historical-source loop above only ever registers a
        // source's frozen identity while it is independently visible to
        // this observation as a nonspell stack item
        // (`HistoricalSourceContextV7::Stack`/`PendingEffect`) or a hidden
        // pending trigger (`PendingTrigger`); once the source's own
        // leaves-the-battlefield trigger is no longer any of those three
        // things this observation's `extensions_v8.historical_public_sources`
        // can see -- for example because that trigger has already resolved
        // even though a *different*, still-outstanding record naming the
        // same frozen incarnation has not (a linked-exile source can record
        // more than one outstanding exile across its lifetime) -- nothing
        // registers it, and `build_relations`'s `ExiledBy` arm
        // (`resolve_reference`) fails with a bare `InvalidReference`:
        // `object_keys` has no live row (the source's live incarnation, if
        // it still exists at all, is a later, different `zone_change_count`)
        // and no historical one either.
        //
        // Registering every outstanding record's frozen source here,
        // unconditionally, closes that gap: `add_validated_historical_source_v3`
        // already dedups by-incarnation against any row the loop above just
        // added (or any ordinary live registration, if the source in fact
        // never left), so this is a pure safety net, never a duplicate. The
        // ordinal namespace is deliberately placed past every position a
        // `PendingTrigger` row could ever claim (`ceiling +
        // FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1 + index`, `ceiling` itself
        // already proven past every `Stack`/`PendingEffect` ordinal --
        // `historical_public_source_ordinal_ceiling_v1`'s own doc comment),
        // so it can never collide with the loop above under the tensorizer's
        // `(group, visible_ordinal)` uniqueness requirement
        // (`native_flat_tensorizer_v2.rs`'s `NativeFlatTensorErrorV2::ObjectOrder`).
        //
        // Hermetic coverage: `flat_policy_v4::tests::
        // v4_exiled_by_resolves_when_its_source_has_no_independent_historical_registration`.
        // The V5 sibling retains the V4 linked-exile authority rule.
        for (index, record) in state.engine.linked_exile_records.iter().enumerate() {
            let index =
                u32::try_from(index).map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
            let ordinal = crate::trigger::historical_public_source_ordinal_ceiling_v1(state)
                .and_then(|ceiling| {
                    ceiling.checked_add(u32::try_from(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1).ok()?)
                })
                .and_then(|base| base.checked_add(index))
                .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
            let source = CardStableRefV1 {
                arena_id: record.source.source.0,
                card_db_id: record.source.card_def,
                owner: record.source.owner.into(),
                controller: record.source.controller.into(),
                zone: record.source.zone,
                zone_change_count: record.source.zone_change_count,
            };
            self.add_validated_historical_source_v3(&source, actor, ordinal)?;
        }

        if let Some(cost) = &extensions_v8.pending_cast_object_cost {
            let selected_count = usize_u32(cost.selected.len())?;
            if selected_count.checked_add(cost.remaining_count) != Some(cost.required_count)
                || cost.selected.iter().enumerate().any(|(index, selected)| {
                    cost.selected[..index].iter().any(|prior| prior == selected)
                })
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_cast_object_cost = Some(FlatPendingCastObjectCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                cast_method: cost.cast_method,
                cost_kind: cost.cost_kind,
                required_count: cost.required_count,
                selected_objects: cost
                    .selected
                    .iter()
                    .map(|stable| self.resolve_reference(stable, actor))
                    .collect::<Result<Vec<_>, _>>()?,
                remaining_count: cost.remaining_count,
            });
        }
        if let Some(cost) = &extensions_v8.pending_chosen_creature_cost {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_cast
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            if cost.controller != actor
                || pending.controller != cost.controller
                || pending.source.as_ref() != Some(&cost.source)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.pending_chosen_creature_cost = Some(FlatPendingChosenCreatureCostV3 {
                source_object: self.resolve_reference(&cost.source, actor)?,
                controller: relative_player(cost.controller, actor),
                selected_zone: cost.selected_zone,
            });
        }
        for (index, cost) in extensions_v8
            .finalized_chosen_creature_costs
            .iter()
            .enumerate()
        {
            let item = public_stack
                .get(cost.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if item.stack_item_kind != StackItemKindV2::Spell
                || item.source != cost.source
                || item.paid_cost_refs.as_slice() != [cost.chosen.clone()]
                || !matches!(cost.chosen.zone, Zone::Battlefield | Zone::Hand)
                || extensions_v8.finalized_chosen_creature_costs[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= cost.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output
                .finalized_chosen_creature_costs
                .push(FlatFinalizedChosenCreatureCostV3 {
                    stack_index: cost.stack_index,
                    source_object: self.resolve_reference(&cost.source, actor)?,
                    chosen_object: self.resolve_finalized_chosen_cost(cost, actor)?,
                    power_lki: cost.power_lki,
                });
        }
        let payment = |ward: &crate::policy_observation_v6::WardPaymentV6,
                       source: &CardStableRefV1|
         -> Result<FlatWardPaymentV3, FlatDecisionErrorV2> {
            let targeting = public_stack
                .get(ward.targeting_stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if targeting.controller != ward.payer {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            Ok(FlatWardPaymentV3 {
                targeting_stack_index: ward.targeting_stack_index,
                targeting_source_object: self.resolve_stack_source(
                    &targeting.source,
                    actor,
                    ward.targeting_stack_index,
                    true,
                )?,
                ward_source_object: self.resolve_reference(source, actor)?,
                payer: relative_player(ward.payer, actor),
                generic: ward.generic,
            })
        };
        if let Some(ward) = &extensions_v8.pending_ward_payment {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            let source = pending
                .source
                .as_ref()
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if ward.payer != actor {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_ward_payment = Some(payment(ward, source)?);
        }
        for (index, ward) in extensions_v8.queued_ward_payments.iter().enumerate() {
            let trigger = public_stack
                .get(ward.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if trigger.stack_item_kind != StackItemKindV2::TriggeredAbility
                || ward.payment.targeting_stack_index >= ward.stack_index
                || extensions_v8.queued_ward_payments[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= ward.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.queued_ward_payments.push(FlatQueuedWardPaymentV3 {
                stack_index: ward.stack_index,
                payment: payment(&ward.payment, &trigger.source)?,
            });
        }
        let life_payment = |ward: &crate::policy_observation_v8::WardLifePaymentV8,
                            source: &CardStableRefV1|
         -> Result<
            crate::flat_policy_v5::FlatWardLifePaymentV5,
            FlatDecisionErrorV2,
        > {
            let targeting = public_stack
                .get(ward.targeting_stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if ward.life == 0
                || targeting.controller != ward.payer
                || !targeting.targets.iter().any(|target| {
                    matches!(target,
                    TargetRefV1::Object { object } if object.arena_id == source.arena_id
                        && object.zone_change_count == source.zone_change_count)
                })
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            Ok(crate::flat_policy_v5::FlatWardLifePaymentV5 {
                targeting_stack_index: ward.targeting_stack_index,
                targeting_source_object: self.resolve_stack_source(
                    &targeting.source,
                    actor,
                    ward.targeting_stack_index,
                    true,
                )?,
                ward_source_object: self.resolve_reference(source, actor)?,
                payer: relative_player(ward.payer, actor),
                life: ward.life,
            })
        };
        if let Some(ward) = &extensions_v8.pending_ward_life_payment {
            let pending = observation
                .projection
                .surface
                .engine_context
                .pending_effect
                .as_ref()
                .ok_or(FlatDecisionErrorV2::ObservationContract)?;
            let source = pending
                .source
                .as_ref()
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if output.pending_ward_payment.is_some()
                || ward.payer != actor
                || observation.projection.surface.life_totals[seat_index(actor)]
                    < i32::from(ward.life)
                || !matches!(pending.choice.as_ref(), Some(PendingEffectChoiceSemanticV4::Boolean {
                    player, purpose: BooleanChoicePurposeV4::PayCost, ..
                }) if *player == actor)
            {
                return Err(FlatDecisionErrorV2::ObservationContract);
            }
            output.pending_ward_life_payment = Some(life_payment(ward, source)?);
        }
        for (index, ward) in extensions_v8.queued_ward_life_payments.iter().enumerate() {
            let trigger = public_stack
                .get(ward.stack_index as usize)
                .ok_or(FlatDecisionErrorV2::InvalidReference)?;
            if trigger.stack_item_kind != StackItemKindV2::TriggeredAbility
                || ward.payment.targeting_stack_index >= ward.stack_index
                || extensions_v8.queued_ward_life_payments[..index]
                    .iter()
                    .any(|prior| prior.stack_index >= ward.stack_index)
                || extensions_v8
                    .queued_ward_payments
                    .iter()
                    .any(|prior| prior.stack_index == ward.stack_index)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            output.queued_ward_life_payments.push(
                crate::flat_policy_v5::FlatQueuedWardLifePaymentV5 {
                    stack_index: ward.stack_index,
                    payment: life_payment(&ward.payment, &trigger.source)?,
                },
            );
        }
        // Metadata adds no identities. Apply each captured source's trait
        // to all of its exact authorized aliases, including trigger rows.
        let mut unlinked_hand_traits = Vec::new();
        for (index, trait_row) in extensions_v8.ward_life_card_traits.iter().enumerate() {
            if extensions_v8.ward_life_card_traits[..index]
                .iter()
                .any(|prior| prior.source == trait_row.source)
            {
                return Err(FlatDecisionErrorV2::InconsistentReference);
            }
            let wanted = self.private_key(&trait_row.source, actor, 0);
            let mut model_object_indices = self
                .object_keys
                .iter()
                .enumerate()
                .filter_map(|(index, key)| {
                    key.filter(|key| {
                        key.arena_id == wanted.arena_id
                            && key.zone_change_count == wanted.zone_change_count
                            && key.card_token == wanted.card_token
                            && key.owner == wanted.owner
                            && key.controller == wanted.controller
                            && key.zone == wanted.zone
                    })
                    .map(|_| usize_u32(index))
                })
                .collect::<Result<Vec<_>, _>>()?;
            // Hidden trigger rows deliberately have no ordinary object key.
            // Match their authenticated captured sources by exact record,
            // retaining every position without changing V4 registration.
            let mut found_unlinked_hand_trait = false;
            for (historical, registered) in extensions_v8
                .historical_public_sources
                .iter()
                .zip(&output.historical_public_sources)
            {
                if historical.source != trait_row.source {
                    continue;
                }
                if self.is_unlinked_hand_source(&historical.source, actor) {
                    // A shared trait record must not join the public source
                    // position to the matching private hand row.
                    found_unlinked_hand_trait = true;
                    unlinked_hand_traits.push(crate::flat_policy_v5::FlatWardLifeCardTraitV5 {
                        model_object_indices: vec![registered.model_object_index],
                        life: trait_row.life,
                        printed_face: trait_row.printed_face,
                        effective: trait_row.effective,
                    });
                } else if !model_object_indices.contains(&registered.model_object_index) {
                    model_object_indices.push(registered.model_object_index);
                }
            }
            for (paid, registered) in extensions_v8
                .finalized_chosen_creature_costs
                .iter()
                .zip(&output.finalized_chosen_creature_costs)
            {
                if paid.chosen == trait_row.source
                    && self.is_unlinked_hand_source(&paid.chosen, actor)
                {
                    found_unlinked_hand_trait = true;
                    unlinked_hand_traits.push(crate::flat_policy_v5::FlatWardLifeCardTraitV5 {
                        model_object_indices: vec![registered.chosen_object],
                        life: trait_row.life,
                        printed_face: trait_row.printed_face,
                        effective: trait_row.effective,
                    });
                }
            }
            model_object_indices.sort_unstable();
            if model_object_indices.is_empty() {
                if found_unlinked_hand_trait {
                    continue;
                }
                return Err(FlatDecisionErrorV2::InvalidReference);
            }
            output
                .ward_life_card_traits
                .push(crate::flat_policy_v5::FlatWardLifeCardTraitV5 {
                    model_object_indices,
                    life: trait_row.life,
                    printed_face: trait_row.printed_face,
                    effective: trait_row.effective,
                });
        }
        unlinked_hand_traits.sort_by_key(|row| row.model_object_indices[0]);
        output.ward_life_card_traits.extend(unlinked_hand_traits);
        self.v3_action_objects = Some(authority_mapping);
        Ok(output)
    }

    pub(crate) fn build_scoring_owned_v5(
        &mut self,
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<crate::flat_policy_v5::FlatDecisionV5, FlatDecisionErrorV2> {
        self.clear_typed_cache(session.game_state());
        self.v3_action_objects = Some(Vec::new());
        let action_count = usize::try_from(expected.legal_action_count)
            .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?;
        let max_refs = action_count
            .checked_mul(FLAT_ACTION_MAX_TRIGGER_ORDER_REFS_V1)
            .ok_or(FlatDecisionErrorV2::CheckedIntegerRange)?;
        self.actions
            .resize(action_count, FlatActionCoreV1::default());
        self.action_refs
            .resize(max_refs, FlatActionRefV2::default());
        self.action_objects
            .resize(max_refs, FlatActionObjectV2::default());
        let action_slice = session.encode_current_flat_action_slice_v5(
            expected,
            &mut FlatActionDecisionSliceBuffersV2 {
                actions: &mut self.actions,
                refs: &mut self.action_refs,
                objects: &mut self.action_objects,
            },
        )?;
        self.actions.truncate(
            usize::try_from(action_slice.active_action_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_refs.truncate(
            usize::try_from(action_slice.active_ref_count)
                .map_err(|_| FlatDecisionErrorV2::CheckedIntegerRange)?,
        );
        self.action_objects
            .truncate(usize::from(action_slice.active_object_count));
        // Read the independently validated V5 observation. This path does
        // not consult a predecessor action cache or its hidden-source rules.
        let observation = session.flat_policy_observation_v5(expected)?;
        if observation.schema_version != 8
            // The frozen Python V8/V9 contracts do not classify this Standard
            // knowledge field. Refuse it before shared object registration.
            || !observation.known_face_down_cards.is_empty()
            || observation.acting_player != expected.acting_player
            || observation.step_index != expected.step
            || observation.physical_decision_id != expected.physical_decision_id
            || observation.substep_index != expected.substep_index
            || observation.substep_count != expected.substep_count
            || observation.card_db_hash != action_slice.binding.0.card_db_hash
        {
            return Err(FlatDecisionErrorV2::ObservationContract);
        }
        self.build_globals(&observation)?;
        self.register_objects(&observation)?;
        let extensions = self.register_extensions_v5(
            &observation,
            &observation.extensions,
            session.game_state(),
        )?;
        self.build_relations(&observation)?;
        self.validate_cached_tables()?;
        if self.scorer_actions.len() != self.actions.len()
            || self.scorer_action_refs.len() != self.action_refs.len()
        {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        let decision = crate::flat_policy_v5::FlatDecisionV5 {
            binding: action_slice.binding,
            globals: self.globals,
            extensions,
        };
        // Publish all scorer-visible rows only after every authority and
        // relation has validated. No V2/V3 binding is cached or exposed here.
        std::mem::swap(&mut self.objects, buffers.objects);
        std::mem::swap(&mut self.relations, buffers.relations);
        std::mem::swap(&mut self.object_subtypes, buffers.object_subtypes);
        std::mem::swap(&mut self.ability_uses, buffers.ability_uses);
        std::mem::swap(&mut self.goads, buffers.goads);
        std::mem::swap(&mut self.completed_dungeons, buffers.completed_dungeons);
        std::mem::swap(
            &mut self.effect_subtype_changes,
            buffers.effect_subtype_changes,
        );
        std::mem::swap(
            &mut self.context_path_elements,
            buffers.context_path_elements,
        );
        std::mem::swap(&mut self.scorer_actions, buffers.actions);
        std::mem::swap(&mut self.scorer_action_refs, buffers.action_refs);
        Ok(decision)
    }
}

#[cfg(test)]
pub(crate) fn encode_observation_owned_tables_for_fixture_v2(
    observation: &ObservationV5,
) -> Result<FlatObservationOwnedTablesV2, FlatDecisionErrorV2> {
    let mut encoder = FlatDecisionEncoderV2::default();
    encoder.build_globals(observation)?;
    encoder.register_objects(observation)?;
    encoder.build_relations(observation)?;
    encoder.validate_cached_tables()?;
    Ok(FlatObservationOwnedTablesV2 {
        globals: encoder.globals,
        objects: encoder.objects,
        relations: encoder.relations,
        object_subtypes: encoder.object_subtypes,
        ability_uses: encoder.ability_uses,
        goads: encoder.goads,
        completed_dungeons: encoder.completed_dungeons,
        effect_subtype_changes: encoder.effect_subtype_changes,
        context_path_elements: encoder.context_path_elements,
    })
}

#[cfg(test)]
pub(crate) fn encode_observation_owned_tables_for_fixture_v3(
    observation: &ObservationV6,
) -> Result<
    (
        FlatObservationOwnedTablesV2,
        crate::flat_policy_v3::FlatScoringExtensionsV3,
    ),
    FlatDecisionErrorV2,
> {
    if observation.schema_version != 6 {
        return Err(FlatDecisionErrorV2::ObservationContract);
    }
    let mut encoder = FlatDecisionEncoderV2::default();
    encoder.build_globals(observation)?;
    encoder.register_objects(observation)?;
    let extensions = encoder.register_extensions_v3(observation)?;
    encoder.build_relations(observation)?;
    encoder.validate_cached_tables()?;
    Ok((
        FlatObservationOwnedTablesV2 {
            globals: encoder.globals,
            objects: encoder.objects,
            relations: encoder.relations,
            object_subtypes: encoder.object_subtypes,
            ability_uses: encoder.ability_uses,
            goads: encoder.goads,
            completed_dungeons: encoder.completed_dungeons,
            effect_subtype_changes: encoder.effect_subtype_changes,
            context_path_elements: encoder.context_path_elements,
        },
        extensions,
    ))
}

macro_rules! require_capacity {
    ($buffer:expr, $source:expr, $variant:ident) => {
        if $buffer.len() < $source.len() {
            return Err(FlatDecisionErrorV2::$variant {
                required: $source.len(),
                available: $buffer.len(),
            });
        }
    };
}

impl FastActorSessionV1 {
    /// Produces the complete typed actor-relative model input for the exact
    /// current fast-actor decision.
    ///
    /// Pass one validates the session authority, builds or revalidates the
    /// encoder-owned immutable cache, and checks every destination capacity.
    /// Pass two copies active prefixes only.  Consequently every error leaves
    /// every caller-owned buffer byte-for-byte unchanged, and long-to-short
    /// reuse never clears or publishes stale tails.
    pub fn encode_current_flat_decision_v2(
        &self,
        expected: FastActorDecisionV1,
        encoder: &mut FlatDecisionEncoderV2,
        buffers: &mut FlatDecisionBuffersV2<'_>,
    ) -> Result<FlatDecisionV2, FlatDecisionErrorV2> {
        let action_binding = encoder.ensure_cache(self, expected)?;

        require_capacity!(buffers.objects, encoder.objects, InsufficientObjectCapacity);
        require_capacity!(
            buffers.relations,
            encoder.relations,
            InsufficientRelationCapacity
        );
        require_capacity!(
            buffers.object_subtypes,
            encoder.object_subtypes,
            InsufficientObjectSubtypeCapacity
        );
        require_capacity!(
            buffers.ability_uses,
            encoder.ability_uses,
            InsufficientAbilityUseCapacity
        );
        require_capacity!(buffers.goads, encoder.goads, InsufficientGoadCapacity);
        require_capacity!(
            buffers.completed_dungeons,
            encoder.completed_dungeons,
            InsufficientCompletedDungeonCapacity
        );
        require_capacity!(
            buffers.effect_subtype_changes,
            encoder.effect_subtype_changes,
            InsufficientEffectSubtypeCapacity
        );
        require_capacity!(
            buffers.context_path_elements,
            encoder.context_path_elements,
            InsufficientContextPathCapacity
        );
        require_capacity!(buffers.actions, encoder.actions, InsufficientActionCapacity);
        require_capacity!(
            buffers.action_refs,
            encoder.action_refs,
            InsufficientActionRefCapacity
        );
        require_capacity!(
            buffers.action_objects,
            encoder.action_objects,
            InsufficientActionObjectCapacity
        );

        let decision = encoder.cached_decision_v2(action_binding)?;

        buffers.objects[..encoder.objects.len()].copy_from_slice(&encoder.objects);
        buffers.relations[..encoder.relations.len()].copy_from_slice(&encoder.relations);
        buffers.object_subtypes[..encoder.object_subtypes.len()]
            .copy_from_slice(&encoder.object_subtypes);
        buffers.ability_uses[..encoder.ability_uses.len()].copy_from_slice(&encoder.ability_uses);
        buffers.goads[..encoder.goads.len()].copy_from_slice(&encoder.goads);
        buffers.completed_dungeons[..encoder.completed_dungeons.len()]
            .copy_from_slice(&encoder.completed_dungeons);
        buffers.effect_subtype_changes[..encoder.effect_subtype_changes.len()]
            .copy_from_slice(&encoder.effect_subtype_changes);
        buffers.context_path_elements[..encoder.context_path_elements.len()]
            .copy_from_slice(&encoder.context_path_elements);
        buffers.actions[..encoder.actions.len()].copy_from_slice(&encoder.actions);
        buffers.action_refs[..encoder.action_refs.len()].copy_from_slice(&encoder.action_refs);
        buffers.action_objects[..encoder.action_objects.len()]
            .copy_from_slice(&encoder.action_objects);
        Ok(decision)
    }

    /// Builds the exact same decision as [`Self::encode_current_flat_decision_v2`]
    /// but transfers only scorer-visible tables by ownership. All validation
    /// completes before the first swap, so an error leaves every destination
    /// untouched. The operational action authority tables stay encoder-local.
    pub(crate) fn encode_current_flat_scoring_decision_owned_v2(
        &self,
        expected: FastActorDecisionV1,
        encoder: &mut FlatDecisionEncoderV2,
        buffers: &mut FlatScoringOwnedBuffersV2<'_>,
    ) -> Result<FlatDecisionV2, FlatDecisionErrorV2> {
        let action_binding = encoder.ensure_cache(self, expected)?;
        if encoder.scorer_actions.len() != encoder.actions.len()
            || encoder.scorer_action_refs.len() != encoder.action_refs.len()
        {
            return Err(FlatDecisionErrorV2::ScorerBindingMismatch);
        }
        let decision = encoder.cached_decision_v2(action_binding)?;

        std::mem::swap(&mut encoder.objects, buffers.objects);
        std::mem::swap(&mut encoder.relations, buffers.relations);
        std::mem::swap(&mut encoder.object_subtypes, buffers.object_subtypes);
        std::mem::swap(&mut encoder.ability_uses, buffers.ability_uses);
        std::mem::swap(&mut encoder.goads, buffers.goads);
        std::mem::swap(&mut encoder.completed_dungeons, buffers.completed_dungeons);
        std::mem::swap(
            &mut encoder.effect_subtype_changes,
            buffers.effect_subtype_changes,
        );
        std::mem::swap(
            &mut encoder.context_path_elements,
            buffers.context_path_elements,
        );
        std::mem::swap(&mut encoder.scorer_actions, buffers.actions);
        std::mem::swap(&mut encoder.scorer_action_refs, buffers.action_refs);

        // The cached authority describes tables that are now packet-owned.
        // Force a full rebuild before any subsequent encode or cache read.
        encoder.cached_binding = None;
        Ok(decision)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rl::{
        CardCharacteristicsV2, CardTypeFlagsV2, CountersV1, GoadPublicV4, KeywordFlagsV2,
        StackItemPublicV2,
    };
    use crate::rl_session::{FastActorResponseV1, CANONICAL_BURN_DECK_ID};

    #[test]
    fn v3_spell_target_public_relation_registration_deduplicates_two_departed_sources() {
        let session = FastActorSessionV1::from_v3_fixture_state(
            crate::rl_session::linked_exile_target_fixture_v1(),
        );
        let mut observation = session
            .flat_policy_observation_v3(expected(&session))
            .unwrap();
        assert_eq!(observation.projection.surface.object_relations.len(), 2);
        let relations = observation.projection.surface.object_relations.clone();
        observation
            .projection
            .surface
            .object_relations
            .extend(relations.clone());
        let mut encoder = FlatDecisionEncoderV2::default();
        encoder.register_objects(&observation).unwrap();
        encoder.register_extensions_v3(&observation).unwrap();
        let before = encoder.objects.len();
        encoder
            .register_exiled_by_sources_for_v3_evaluation(&observation)
            .unwrap();
        assert_eq!(encoder.objects.len(), before + 2);
        let indices: Vec<_> = relations
            .iter()
            .map(|relation| {
                let ObjectRelationPublicV4::ExiledBy { exiled_by, .. } = relation else {
                    panic!()
                };
                encoder
                    .resolve_reference(exiled_by, observation.acting_player)
                    .unwrap()
            })
            .collect();
        assert_ne!(indices[0], indices[1]);
        assert_ne!(
            encoder.objects[indices[0] as usize].visible_ordinal,
            encoder.objects[indices[1] as usize].visible_ordinal
        );
        encoder
            .register_exiled_by_sources_for_v3_evaluation(&observation)
            .unwrap();
        assert_eq!(encoder.objects.len(), before + 2);
    }

    fn expected(session: &FastActorSessionV1) -> FastActorDecisionV1 {
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("expected live decision");
        };
        expected
    }

    fn v2_session(episode_id: u64, environment_seed: u64) -> FastActorSessionV1 {
        FastActorSessionV1::reset_with_decks_and_limits_flat_action_v2(
            episode_id,
            environment_seed,
            128,
            16_384,
            [
                CANONICAL_BURN_DECK_ID.to_string(),
                CANONICAL_BURN_DECK_ID.to_string(),
            ],
        )
        .unwrap()
    }

    fn one_row_encoder(
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
    ) -> FlatDecisionEncoderV2 {
        let mut actions = vec![FlatActionCoreV1::default(); 64];
        let mut refs = vec![FlatActionRefV2::default(); 256];
        let mut objects = vec![FlatActionObjectV2::default(); 128];
        let slice = session
            .encode_current_flat_action_slice_v2(
                expected,
                &mut FlatActionDecisionSliceBuffersV2 {
                    actions: &mut actions,
                    refs: &mut refs,
                    objects: &mut objects,
                },
            )
            .unwrap();
        FlatDecisionEncoderV2 {
            cached_binding: Some(slice.binding),
            v3_action_objects: None,
            globals: FlatGlobalsV2::default(),
            objects: vec![FlatObjectCoreV2::default()],
            object_keys: vec![None],
            face_down_identities: vec![],
            relations: vec![FlatRelationV2::default()],
            object_subtypes: vec![FlatObjectSubtypeV2::default()],
            ability_uses: vec![FlatObjectAbilityUseV2::default()],
            goads: vec![FlatObjectGoadV2::default()],
            completed_dungeons: vec![FlatCompletedDungeonV2::default()],
            effect_subtype_changes: vec![FlatEffectSubtypeChangeV2::default()],
            context_path_elements: vec![FlatContextPathElementV2::default()],
            actions: vec![FlatActionCoreV1::default()],
            action_refs: vec![FlatActionRefV2::default()],
            action_objects: vec![FlatActionObjectV2::default()],
            action_object_to_model_object: Vec::new(),
            claimed_model_objects: Vec::new(),
            scorer_actions: vec![FlatScorerActionCoreV2::default()],
            scorer_action_refs: Vec::new(),
            ..FlatDecisionEncoderV2::default()
        }
    }

    fn materialize_observation(
        observation: &ObservationV5,
    ) -> Result<FlatDecisionEncoderV2, FlatDecisionErrorV2> {
        let mut encoder = FlatDecisionEncoderV2::default();
        encoder.build_globals(observation)?;
        encoder.register_objects(observation)?;
        encoder.build_relations(observation)?;
        encoder.validate_cached_tables()?;
        Ok(encoder)
    }

    fn v3_observation_fixture() -> ObservationV6 {
        let session = v2_session(93_001, 101);
        let observation = session
            .flat_policy_observation_v2(expected(&session))
            .unwrap();
        // Test-only common fixture construction. Production accepts V6 only
        // from its own session entry point and never upgrades a V5 packet.
        ObservationV6 {
            schema_version: 6,
            kernel_version: observation.kernel_version,
            surface_version: observation.surface_version,
            policy_surface_version: observation.policy_surface_version,
            card_db_hash: observation.card_db_hash,
            acting_player: observation.acting_player,
            step_index: observation.step_index,
            physical_decision_id: observation.physical_decision_id,
            substep_index: observation.substep_index,
            substep_count: observation.substep_count,
            projection: observation.projection,
            own_hand: observation.own_hand,
            known_library_cards: observation.known_library_cards,
            known_hand_cards: observation.known_hand_cards,
            known_face_down_cards: observation.known_face_down_cards,
            extensions: Default::default(),
            visible_projection_hash: 0,
        }
    }

    fn materialize_v3(
        observation: &ObservationV6,
    ) -> Result<
        (
            FlatDecisionEncoderV2,
            crate::flat_policy_v3::FlatScoringExtensionsV3,
        ),
        FlatDecisionErrorV2,
    > {
        let mut encoder = FlatDecisionEncoderV2::default();
        encoder.build_globals(observation)?;
        encoder.register_objects(observation)?;
        let extensions = encoder.register_extensions_v3(observation)?;
        encoder.build_relations(observation)?;
        encoder.validate_cached_tables()?;
        Ok((encoder, extensions))
    }

    #[test]
    fn flat_v3_search_copies_preserve_physical_choices_without_opaque_features() {
        use crate::policy_observation_v6::DecisionLocalLibraryV6;
        let mut observation = v3_observation_fixture();
        let actor = observation.acting_player;
        let cards = [93_011, 93_012].map(|arena_id| CardPrivateV1 {
            stable: synthetic_stable(arena_id, 7, actor, actor, Zone::Library),
            card_name: "not a model feature".into(),
        });
        observation.extensions.decision_local_library = Some(DecisionLocalLibraryV6 {
            chooser: actor,
            library_owner: actor,
            cards: cards.to_vec(),
        });
        let (mut baseline, extensions) = materialize_v3(&observation).unwrap();
        let search = extensions.decision_local_library.as_ref().unwrap();
        assert_ne!(search.object_indices[0], search.object_indices[1]);
        assert_eq!(search.public_class_ordinals, vec![0, 0]);
        assert_eq!(
            baseline.objects[search.object_indices[0] as usize],
            baseline.objects[search.object_indices[1] as usize]
        );

        // Private incarnation and opaque-id permutations cannot change any
        // object feature or scorer reference, but each choice remains bound.
        let mut permuted = observation.clone();
        let permuted_cards = &mut permuted
            .extensions
            .decision_local_library
            .as_mut()
            .unwrap()
            .cards;
        permuted_cards.swap(0, 1);
        permuted_cards[0].stable.zone_change_count = 33;
        permuted_cards[1].stable.zone_change_count = 91;
        let (changed, changed_extensions) = materialize_v3(&permuted).unwrap();
        assert_eq!(baseline.objects, changed.objects);
        assert_eq!(baseline.relations, changed.relations);
        assert_eq!(extensions, changed_extensions);
        baseline.actions = vec![FlatActionCoreV1::default(); 2];
        baseline.action_objects = baseline
            .v3_action_objects
            .as_ref()
            .unwrap()
            .iter()
            .map(|(authority, _)| *authority)
            .collect();
        baseline.action_refs = (0..2)
            .map(|index| FlatActionRefV2 {
                action_index: index,
                role: FlatActionRefRoleV1::TargetObject,
                card_token: 8,
                object_index: index as u16,
                ..FlatActionRefV2::default()
            })
            .collect();
        baseline.validate_cached_tables().unwrap();
        assert_ne!(
            baseline.scorer_action_refs[0].model_object_index,
            baseline.scorer_action_refs[1].model_object_index
        );
        baseline.v3_action_objects = None;
        assert_eq!(
            baseline.validate_cached_tables(),
            Err(FlatDecisionErrorV2::InvalidReference)
        );
    }

    #[test]
    fn flat_v3_search_reuses_known_card_and_rejects_invalid_authority() {
        use crate::policy_observation_v6::DecisionLocalLibraryV6;
        let mut observation = v3_observation_fixture();
        let actor = observation.acting_player;
        let card = CardPrivateV1 {
            stable: synthetic_stable(93_021, 7, actor, actor, Zone::Library),
            card_name: String::new(),
        };
        observation.known_library_cards[seat_index(actor)] = vec![KnownLibraryCardV4 {
            position: 17,
            card: card.clone(),
        }];
        let (common, _) = materialize_v3(&observation).unwrap();
        observation.extensions.decision_local_library = Some(DecisionLocalLibraryV6 {
            chooser: actor,
            library_owner: actor,
            cards: vec![card],
        });
        let (encoded, extensions) = materialize_v3(&observation).unwrap();
        assert_eq!(common.objects, encoded.objects);
        let search = extensions.decision_local_library.unwrap();
        assert_eq!(search.public_class_ordinals, vec![0]);
        assert_eq!(
            encoded.objects[search.object_indices[0] as usize].visible_ordinal,
            17
        );
        observation
            .extensions
            .decision_local_library
            .as_mut()
            .unwrap()
            .chooser = opponent(actor);
        assert!(matches!(
            materialize_v3(&observation),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
        observation
            .extensions
            .decision_local_library
            .as_mut()
            .unwrap()
            .chooser = actor;
        let duplicate = observation
            .extensions
            .decision_local_library
            .as_ref()
            .unwrap()
            .cards[0]
            .clone();
        observation
            .extensions
            .decision_local_library
            .as_mut()
            .unwrap()
            .cards
            .push(duplicate);
        assert!(matches!(
            materialize_v3(&observation),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
    }

    #[test]
    fn flat_v3_public_historical_source_requires_context_and_preserves_incarnation() {
        use crate::policy_observation_v6::{HistoricalPublicSourceV6, HistoricalSourceContextV6};
        let mut observation = v3_observation_fixture();
        let actor = observation.acting_player;
        let frozen = synthetic_stable(93_031, 147, actor, actor, Zone::Battlefield);
        observation.projection.surface.engine_context.pending_effect =
            Some(crate::rl::PendingEffectSemanticV4 {
                source: Some(frozen.clone()),
                controller: actor,
                choice: None,
            });
        // An older public source is absent from all live zones. It is issued
        // only by the current resolving item's matching historical record.
        assert!(matches!(
            materialize_v3(&observation),
            Err(FlatDecisionErrorV2::InvalidReference)
        ));
        observation
            .extensions
            .historical_public_sources
            .push(HistoricalPublicSourceV6 {
                context: HistoricalSourceContextV6::PendingEffect,
                source: frozen.clone(),
                stack_item_kind: StackItemKindV2::ActivatedAbility,
            });
        let (mut encoded, extensions) = materialize_v3(&observation).unwrap();
        let index = extensions.historical_public_sources[0].model_object_index;
        assert_eq!(
            encoded.objects[index as usize].group,
            FlatObjectGroupV2::PendingContext
        );
        assert_eq!(
            encoded.objects[index as usize].zone,
            Some(FlatZoneV2::Battlefield)
        );
        encoded.actions = vec![FlatActionCoreV1::default()];
        encoded.action_objects = vec![encoded.v3_action_objects.as_ref().unwrap()[0].0];
        encoded.action_refs = vec![FlatActionRefV2 {
            card_token: 148,
            role: FlatActionRefRoleV1::Source,
            ..FlatActionRefV2::default()
        }];
        encoded.validate_cached_tables().unwrap();
        encoded.action_objects[0].zone_change_count += 1;
        assert_eq!(
            encoded.validate_cached_tables(),
            Err(FlatDecisionErrorV2::InvalidReference)
        );
        observation.extensions.historical_public_sources[0]
            .source
            .zone = Zone::Graveyard;
        assert!(matches!(
            materialize_v3(&observation),
            Err(FlatDecisionErrorV2::InconsistentReference)
        ));
    }

    #[test]
    fn flat_v3_escape_prefix_is_explicit_and_rejects_inconsistent_counts() {
        use crate::policy_observation_v6::PendingCastObjectCostV6;
        let mut observation = v3_observation_fixture();
        let actor = observation.acting_player;
        let source = synthetic_stable(93_041, 105, actor, actor, Zone::Graveyard);
        let selected = synthetic_stable(93_042, 7, actor, actor, Zone::Graveyard);
        observation.projection.surface.graveyards[seat_index(actor)] = vec![
            synthetic_public(source.clone()),
            synthetic_public(selected.clone()),
        ];
        observation.extensions.pending_cast_object_cost = Some(PendingCastObjectCostV6 {
            source,
            controller: actor,
            cast_method: CastMethodV4::Escape,
            cost_kind: crate::engine::CostKind::ExileFromGraveyard,
            required_count: 3,
            selected: vec![selected],
            remaining_count: 2,
        });
        let (encoded, extensions) = materialize_v3(&observation).unwrap();
        let cost = extensions.pending_cast_object_cost.unwrap();
        assert_eq!(cost.required_count, 3);
        assert_eq!(cost.remaining_count, 2);
        assert_eq!(encoded.objects[cost.source_object as usize].card_token, 106);
        assert_eq!(
            encoded.objects[cost.selected_objects[0] as usize].card_token,
            8
        );
        observation
            .extensions
            .pending_cast_object_cost
            .as_mut()
            .unwrap()
            .remaining_count = 1;
        assert!(matches!(
            materialize_v3(&observation),
            Err(FlatDecisionErrorV2::ObservationContract)
        ));
    }

    /// CawGates/Spy V4 Surface-encoding regression: the real crash was `V4
    /// actor-visible encoding: InvalidReference` at a real self-play
    /// decision (campaign-001 lineage a, nine-deck block 2, iteration 0,
    /// slot 2, physical decision 439; see
    /// `expanded_deck_training_v1::tests::
    /// campaign_001_a_block2_iteration_0_slot_2_cawgates_surface_encoding_completes_naturally`
    /// for the full real-game reproduction). Root cause, reproduced
    /// hermetically here with no real checkpoint: a linked-exile creature
    /// (Mesmeric Fiend) resolves its own ETB and exiles another card,
    /// recording an `ObjectRelationPublicV4::ExiledBy` relation that names
    /// the creature by its identity at that moment (Battlefield,
    /// zone_change_count 3). Before the creature's own leaves-the-
    /// battlefield trigger -- which still needs that exact identity to
    /// return the linked card -- resolves, an unrelated effect (Journey to
    /// Nowhere) exiles the creature itself, advancing its LIVE identity to
    /// Exile/zone_change_count 4. `register_objects`'s own stack loop
    /// deliberately gives a nonspell stack item no ordinary object row (see
    /// its `v3_source_authority` skip a few lines up in this file);
    /// `register_extensions_v3`/`_v4` registers the item's frozen source
    /// once instead, tagged "historical" via
    /// `add_validated_historical_source_v3`. `build_relations` already
    /// resolves a stack item's own `source` through the historical-aware
    /// `resolve_reference` for exactly this reason (a few lines below this
    /// test's target code) -- but its `ExiledBy` arm resolved `exiled_by`
    /// through the strict, historical-blind `resolve_live` (which requires
    /// `historical_kind == 0`), so the frozen Battlefield/3 registration
    /// was invisible to it, and the object's only *live* registration
    /// (Exile/4) does not match the relation's frozen reference either.
    /// `build_relations` is shared byte-for-byte between the V3 and V4
    /// scoring builders (no per-generation copy), so this is generation-
    /// agnostic; exercised here through the V3 entry point purely because
    /// its fixture helpers are simpler, exactly as the historical-source
    /// test above it does.
    #[test]
    fn build_relations_resolves_exiled_by_through_a_historical_stack_registration() {
        use crate::policy_observation_v6::{HistoricalPublicSourceV6, HistoricalSourceContextV6};
        let mut observation = v3_observation_fixture();
        let actor = observation.acting_player;
        let creature_when_it_left = CardStableRefV1 {
            arena_id: 93_051,
            card_db_id: 158,
            owner: actor,
            controller: actor,
            zone: Zone::Battlefield,
            zone_change_count: 3,
        };
        let creature_now = CardStableRefV1 {
            zone: Zone::Exile,
            zone_change_count: 4,
            ..creature_when_it_left.clone()
        };
        let linked_card = synthetic_stable(93_052, 109, actor, actor, Zone::Exile);
        observation.projection.surface.exile = vec![
            synthetic_public(creature_now),
            synthetic_public(linked_card.clone()),
        ];
        observation.projection.surface.object_relations = vec![ObjectRelationPublicV4::ExiledBy {
            object: linked_card,
            exiled_by: creature_when_it_left.clone(),
        }];
        observation.projection.surface.stack = vec![StackItemPublicV2 {
            counter_distribution: None,
            counter_transfer: None,
            granted_ability: None,
            thornscape_kickers_v1: None,
            stack_index: 0,
            source: creature_when_it_left.clone(),
            controller: actor,
            targets: Vec::new(),
            stack_item_kind: StackItemKindV2::TriggeredAbility,
            is_copy: false,
            is_flashback: false,
            mode_chosen: 0,
            madness_offer: false,
            kicked: false,
            cast_method: None,
            face_index: 0,
            x_value: 0,
            paid_cost_refs: Vec::new(),
        }];
        observation
            .extensions
            .historical_public_sources
            .push(HistoricalPublicSourceV6 {
                context: HistoricalSourceContextV6::Stack { stack_index: 0 },
                source: creature_when_it_left,
                stack_item_kind: StackItemKindV2::TriggeredAbility,
            });
        materialize_v3(&observation).unwrap_or_else(|error| {
            panic!(
                "ExiledBy must resolve through the historical stack registration, got: {error:?}"
            )
        });
    }

    #[test]
    fn frozen_encoder_rejects_creature_upgrades_in_every_public_zone() {
        let session = v2_session(90_120, 127);
        let base = session
            .flat_policy_observation_v2(expected(&session))
            .unwrap();
        for owner in [PlayerSeatV1::P0, PlayerSeatV1::P1] {
            for zone in [Zone::Battlefield, Zone::Graveyard, Zone::Exile] {
                let mut observation = base.clone();
                let card = synthetic_public(synthetic_stable(98_120, 1, owner, owner, zone));
                let cards = match zone {
                    Zone::Battlefield => {
                        &mut observation.projection.surface.battlefield[seat_index(owner)]
                    }
                    Zone::Graveyard => {
                        &mut observation.projection.surface.graveyards[seat_index(owner)]
                    }
                    Zone::Exile => &mut observation.projection.surface.exile,
                    _ => unreachable!(),
                };
                cards.push(card);
                assert_eq!(
                    FlatDecisionEncoderV2::default().build_globals(&observation),
                    Ok(())
                );
                let cards = match zone {
                    Zone::Battlefield => {
                        &mut observation.projection.surface.battlefield[seat_index(owner)]
                    }
                    Zone::Graveyard => {
                        &mut observation.projection.surface.graveyards[seat_index(owner)]
                    }
                    Zone::Exile => &mut observation.projection.surface.exile,
                    _ => unreachable!(),
                };
                cards.last_mut().unwrap().creature_upgrade =
                    Some(crate::standard_creatures_v1::CreatureUpgradeV1 {
                        // Mosswood's permission persists on its graveyard row.
                        graveyard_adventure: Some(
                            crate::standard_creatures_v1::GraveyardAdventurePermissionV1 {
                                holder: match owner {
                                    PlayerSeatV1::P0 => crate::ids::PlayerId::P0,
                                    PlayerSeatV1::P1 => crate::ids::PlayerId::P1,
                                },
                                holder_turn_started: false,
                            },
                        ),
                        ..Default::default()
                    });
                assert_eq!(
                    FlatDecisionEncoderV2::default().build_globals(&observation),
                    Err(FlatDecisionErrorV2::ObservationContract),
                    "{zone:?} {owner:?}"
                );
            }
        }
    }

    fn synthetic_stable(
        arena_id: u32,
        card_db_id: u16,
        owner: PlayerSeatV1,
        controller: PlayerSeatV1,
        zone: Zone,
    ) -> CardStableRefV1 {
        CardStableRefV1 {
            arena_id,
            card_db_id,
            owner,
            controller,
            zone,
            zone_change_count: 0,
        }
    }

    fn synthetic_public(stable: CardStableRefV1) -> CardPublicV2 {
        CardPublicV2 {
            stable,
            card_name: String::new(),
            tapped: false,
            summoning_sick: false,
            damage: 0,
            counters: CountersV1 {
                plus1_plus1: 0,
                minus1_minus1: 0,
                minus0_minus1: 0,
                stun: 0,
                lore: 0,
                oil: 0,
                charge: 0,
                net: 0,
            },
            attachments: Vec::new(),
            plotted_turn: None,
            is_token: false,
            face_index: 0,
            chosen_color: None,
            entered_battlefield_turn: None,
            ability_uses_this_turn: Vec::new(),
            skip_next_untap: false,
            goaded_by: Vec::new(),
            creature_upgrade: None,
            characteristics: CardCharacteristicsV2 {
                effective_identity: None,
                base_pt_until_end_of_turn: None,
                legend_rules: None,
                legend_return_sources: None,
                type_flags: CardTypeFlagsV2 {
                    land: false,
                    creature: true,
                    instant: false,
                    sorcery: false,
                    artifact: false,
                    enchantment: false,
                },
                base_power: Some(1),
                base_toughness: Some(1),
                effective_power: Some(1),
                effective_toughness: Some(1),
                effective_color_mask: 0,
                effective_subtype_ids: Vec::new(),
                effective_keywords: KeywordFlagsV2 {
                    flying: false,
                    reach: false,
                    haste: false,
                    vigilance: false,
                    trample: false,
                    first_strike: false,
                    double_strike: false,
                    deathtouch: false,
                    menace: false,
                    defender: false,
                    lifelink: false,
                    hexproof: false,
                    indestructible: false,
                    protection_from_monocolored: false,
                    ward_generic: 0,
                    minimum_blockers: 0,
                    landwalk_mask: 0,
                },
            },
        }
    }

    fn flip_stable_seats(stable: &mut CardStableRefV1) {
        stable.owner = opponent(stable.owner);
        stable.controller = opponent(stable.controller);
    }

    fn flip_target_seats(target: &mut TargetRefV1) {
        match target {
            TargetRefV1::StackItem {
                source, controller, ..
            } => {
                flip_stable_seats(source);
                *controller = opponent(*controller);
            }
            TargetRefV1::Player { player } => *player = opponent(*player),
            TargetRefV1::Object { object } => flip_stable_seats(object),
        }
    }

    /// Exact seat transform for the bounded initial-state fixtures in this
    /// module. Their pending/private contexts are empty; every populated
    /// absolute-seat field used by the semantic regression fixtures is
    /// transformed below.
    fn flip_bounded_observation_seats(observation: &mut ObservationV5) {
        let surface = &observation.projection.surface;
        assert!(surface.engine_context.pending_cast.is_none());
        assert!(surface.engine_context.pending_activation.is_none());
        assert!(surface.engine_context.pending_discard.is_none());
        assert!(surface.engine_context.pending_optional_cost.is_none());
        assert!(surface
            .engine_context
            .pending_optional_cost_sacrifice
            .is_none());
        assert!(surface.engine_context.pending_spell_copy.is_none());
        assert!(surface.engine_context.pending_effect.is_none());
        assert!(surface.engine_context.pending_triggers.is_empty());
        assert!(surface.surface_context.private_blockers.is_none());
        assert!(surface.surface_context.private_discard.is_none());
        assert!(surface.surface_context.private_optional_cost.is_none());
        assert!(observation
            .projection
            .policy_surface_context
            .private_combat_selection
            .is_none());

        observation.acting_player = opponent(observation.acting_player);
        let surface = &mut observation.projection.surface;
        surface.active_player = opponent(surface.active_player);
        surface.priority_player = opponent(surface.priority_player);
        surface.initiative = surface.initiative.map(opponent);
        surface.life_totals.swap(0, 1);
        surface.mana_pools.swap(0, 1);
        surface.hand_counts.swap(0, 1);
        surface.library_counts.swap(0, 1);
        surface.player_status.swap(0, 1);
        surface.battlefield.swap(0, 1);
        surface.graveyards.swap(0, 1);
        surface.engine_context.priority_passes.swap(0, 1);
        surface
            .engine_context
            .last_mana_ability_activator_since_priority_boundary = surface
            .engine_context
            .last_mana_ability_activator_since_priority_boundary
            .map(opponent);
        surface.surface_context.combat_priority_spent.swap(0, 1);

        for card in surface
            .battlefield
            .iter_mut()
            .chain(surface.graveyards.iter_mut())
            .flat_map(|zone| zone.iter_mut())
            .chain(surface.exile.iter_mut())
        {
            flip_stable_seats(&mut card.stable);
            for goad in &mut card.goaded_by {
                goad.player = opponent(goad.player);
            }
            card.goaded_by
                .sort_unstable_by_key(|goad| seat_index(goad.player));
        }
        for item in &mut surface.stack {
            flip_stable_seats(&mut item.source);
            item.controller = opponent(item.controller);
            for target in &mut item.targets {
                flip_target_seats(target);
            }
            for paid in &mut item.paid_cost_refs {
                flip_stable_seats(paid);
            }
        }
        for relation in &mut surface.object_relations {
            match relation {
                ObjectRelationPublicV4::AttachedTo {
                    object,
                    attached_to,
                } => {
                    flip_stable_seats(object);
                    flip_stable_seats(attached_to);
                }
                ObjectRelationPublicV4::ExiledBy { object, exiled_by } => {
                    flip_stable_seats(object);
                    flip_stable_seats(exiled_by);
                }
            }
        }
        for attacker in &mut surface.combat.ordered_attackers {
            flip_stable_seats(attacker);
        }
        for (attacker, blockers) in &mut surface.combat.attacker_to_ordered_blockers {
            flip_stable_seats(attacker);
            for blocker in blockers {
                flip_stable_seats(blocker);
            }
        }
        for effect in &mut surface.continuous_effects {
            if let Some(source) = &mut effect.source {
                flip_stable_seats(source);
            }
            effect.controller = effect.controller.map(opponent);
            for affected in &mut effect.affected_objects {
                flip_stable_seats(affected);
            }
            for affected in &mut effect.affected_players {
                *affected = opponent(*affected);
            }
            effect
                .affected_players
                .sort_unstable_by_key(|&player| seat_index(player));
        }
        for permission in &mut surface.exile_play_permissions {
            flip_stable_seats(&mut permission.object);
            permission.holder = opponent(permission.holder);
        }

        for card in &mut observation.own_hand {
            flip_stable_seats(&mut card.stable);
        }
        observation.known_library_cards.swap(0, 1);
        for entries in &mut observation.known_library_cards {
            for entry in entries {
                flip_stable_seats(&mut entry.card.stable);
            }
        }
        observation.known_hand_cards.swap(0, 1);
        for cards in &mut observation.known_hand_cards {
            for card in cards {
                flip_stable_seats(&mut card.stable);
            }
        }
    }

    fn assert_same_public_tables(a: &FlatDecisionEncoderV2, b: &FlatDecisionEncoderV2) {
        assert_eq!(a.globals, b.globals);
        assert_eq!(a.objects, b.objects);
        assert_eq!(a.relations, b.relations);
        assert_eq!(a.object_subtypes, b.object_subtypes);
        assert_eq!(a.ability_uses, b.ability_uses);
        assert_eq!(a.goads, b.goads);
        assert_eq!(a.completed_dungeons, b.completed_dungeons);
        assert_eq!(a.effect_subtype_changes, b.effect_subtype_changes);
        assert_eq!(a.context_path_elements, b.context_path_elements);
    }

    #[test]
    fn historical_stack_target_keeps_announcement_controller_after_live_control_change() {
        let actor = PlayerSeatV1::P0;
        let coalesced_stable = synthetic_stable(90_023, 1, actor, actor, Zone::Battlefield);
        let mut coalescing = FlatDecisionEncoderV2::default();
        let historical_index = coalescing
            .add_stable(
                &coalesced_stable,
                actor,
                FlatObjectGroupV2::HistoricalStackTarget,
                FlatObjectSourceKindV2::Target,
                0,
                HISTORICAL_STACK_TARGET_KIND_V1,
            )
            .unwrap();
        let later_live_index = coalescing
            .add_stable(
                &coalesced_stable,
                actor,
                FlatObjectGroupV2::PendingContext,
                FlatObjectSourceKindV2::Pending,
                1,
                0,
            )
            .unwrap();
        assert_eq!(historical_index, later_live_index);
        assert_eq!(coalescing.objects.len(), 1);

        let session = v2_session(90_024, 124);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let other = opponent(actor);
        let live_target = synthetic_stable(90_024, 1, actor, actor, Zone::Battlefield);
        let stack_source = synthetic_stable(90_025, 2, actor, actor, Zone::Stack);
        observation.projection.surface.battlefield[seat_index(actor)]
            .push(synthetic_public(live_target.clone()));
        let mut historical_target = live_target.clone();
        historical_target.controller = other;
        observation
            .projection
            .surface
            .stack
            .push(StackItemPublicV2 {
                counter_distribution: None,
                counter_transfer: None,
                granted_ability: None,
                thornscape_kickers_v1: None,
                stack_index: 0,
                source: stack_source,
                controller: actor,
                targets: vec![TargetRefV1::Object {
                    object: historical_target.clone(),
                }],
                stack_item_kind: StackItemKindV2::Spell,
                is_copy: false,
                is_flashback: false,
                mode_chosen: 0,
                madness_offer: false,
                kicked: false,
                cast_method: Some(CastMethodV4::Normal),
                face_index: 0,
                x_value: 0,
                paid_cost_refs: Vec::new(),
            });

        let changed_controller = materialize_observation(&observation).unwrap();
        let target_relation = changed_controller
            .relations
            .iter()
            .find(|relation| {
                relation.role == FlatRelationRoleV2::StackTarget && relation.secondary_order == 1
            })
            .unwrap();
        let target_object = target_relation.target_object.unwrap();
        assert_eq!(
            changed_controller.objects[usize::try_from(target_object).unwrap()].group,
            FlatObjectGroupV2::SelfBattlefield
        );
        assert!(matches!(
            target_relation.payload,
            FlatRelationPayloadV2::Stack(FlatStackRelationDataV2 {
                target_object_controller: FlatRelativePlayerV2::Opponent,
                ..
            })
        ));

        let mut seat_swapped = observation.clone();
        flip_bounded_observation_seats(&mut seat_swapped);
        let seat_swapped = materialize_observation(&seat_swapped).unwrap();
        assert_same_public_tables(&changed_controller, &seat_swapped);

        let mut live_controller = observation.clone();
        let TargetRefV1::Object { object } =
            &mut live_controller.projection.surface.stack[0].targets[0]
        else {
            unreachable!()
        };
        object.controller = actor;
        let live_controller = materialize_observation(&live_controller).unwrap();
        assert_eq!(changed_controller.objects, live_controller.objects);
        assert_ne!(changed_controller.relations, live_controller.relations);

        for conflict in 0..3 {
            let mut invalid = observation.clone();
            let TargetRefV1::Object { object } =
                &mut invalid.projection.surface.stack[0].targets[0]
            else {
                unreachable!()
            };
            match conflict {
                0 => object.card_db_id ^= 1,
                1 => object.owner = other,
                2 => object.zone = Zone::Graveyard,
                _ => unreachable!(),
            }
            let error = match materialize_observation(&invalid) {
                Ok(_) => panic!("historical target conflict {conflict} was accepted"),
                Err(error) => error,
            };
            assert_eq!(error, FlatDecisionErrorV2::InconsistentReference);
        }

        for detached_zone in [
            Zone::Library,
            Zone::Hand,
            Zone::Graveyard,
            Zone::Exile,
            Zone::Command,
        ] {
            let mut invalid = observation.clone();
            invalid.projection.surface.battlefield[seat_index(actor)].clear();
            let TargetRefV1::Object { object } =
                &mut invalid.projection.surface.stack[0].targets[0]
            else {
                unreachable!()
            };
            object.zone = detached_zone;
            let error = match materialize_observation(&invalid) {
                Ok(_) => panic!("detached historical target in {detached_zone:?} was accepted"),
                Err(error) => error,
            };
            assert_eq!(error, FlatDecisionErrorV2::InvalidReference);
        }
    }

    #[test]
    fn overlapping_stack_target_and_paid_cost_use_distinct_historical_rows() {
        let session = v2_session(90_026, 126);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let other = opponent(actor);
        let stack_source = synthetic_stable(90_026, 1, actor, actor, Zone::Stack);
        let historical_target = synthetic_stable(90_027, 2, actor, other, Zone::Battlefield);
        let mut paid_cost = historical_target.clone();
        paid_cost.controller = actor;
        observation
            .projection
            .surface
            .stack
            .push(StackItemPublicV2 {
                counter_distribution: None,
                counter_transfer: None,
                granted_ability: None,
                thornscape_kickers_v1: None,
                stack_index: 0,
                source: stack_source,
                controller: actor,
                targets: vec![TargetRefV1::Object {
                    object: historical_target,
                }],
                stack_item_kind: StackItemKindV2::Spell,
                is_copy: false,
                is_flashback: false,
                mode_chosen: 0,
                madness_offer: false,
                kicked: false,
                cast_method: Some(CastMethodV4::Normal),
                face_index: 0,
                x_value: 0,
                paid_cost_refs: vec![paid_cost],
            });

        let encoded = materialize_observation(&observation).unwrap();
        let target_index = encoded
            .relations
            .iter()
            .find(|relation| {
                relation.role == FlatRelationRoleV2::StackTarget && relation.secondary_order == 1
            })
            .and_then(|relation| relation.target_object)
            .unwrap();
        let paid_index = encoded
            .relations
            .iter()
            .find(|relation| relation.role == FlatRelationRoleV2::PaidCost)
            .and_then(|relation| relation.target_object)
            .unwrap();

        assert_ne!(target_index, paid_index);
        assert_eq!(
            encoded.objects[usize::try_from(target_index).unwrap()].group,
            FlatObjectGroupV2::HistoricalStackTarget
        );
        assert_eq!(
            encoded.objects[usize::try_from(paid_index).unwrap()].group,
            FlatObjectGroupV2::HistoricalPaidCost
        );
        assert_eq!(
            encoded.objects[usize::try_from(target_index).unwrap()].controller,
            FlatRelativePlayerV2::Opponent
        );
        assert_eq!(
            encoded.objects[usize::try_from(paid_index).unwrap()].controller,
            FlatRelativePlayerV2::SelfPlayer
        );

        for conflict in 0..3 {
            let mut invalid = observation.clone();
            let paid = &mut invalid.projection.surface.stack[0].paid_cost_refs[0];
            match conflict {
                0 => paid.card_db_id ^= 1,
                1 => paid.owner = other,
                2 => paid.zone = Zone::Stack,
                _ => unreachable!(),
            }
            let error = match materialize_observation(&invalid) {
                Ok(_) => panic!("cross-kind immutable conflict {conflict} was accepted"),
                Err(error) => error,
            };
            assert_eq!(error, FlatDecisionErrorV2::InconsistentReference);
        }
    }

    #[test]
    fn paid_cost_controller_conflict_with_live_object_fails_at_resolver() {
        let session = v2_session(90_027, 127);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let other = opponent(actor);
        let live = synthetic_stable(90_028, 2, actor, actor, Zone::Battlefield);
        observation.projection.surface.battlefield[seat_index(actor)]
            .push(synthetic_public(live.clone()));
        let mut conflicting_paid_cost = live;
        conflicting_paid_cost.controller = other;
        observation
            .projection
            .surface
            .stack
            .push(StackItemPublicV2 {
                counter_distribution: None,
                counter_transfer: None,
                granted_ability: None,
                thornscape_kickers_v1: None,
                stack_index: u32::try_from(observation.projection.surface.stack.len()).unwrap(),
                source: synthetic_stable(90_029, 3, actor, actor, Zone::Stack),
                controller: actor,
                targets: Vec::new(),
                stack_item_kind: StackItemKindV2::Spell,
                is_copy: false,
                is_flashback: false,
                mode_chosen: 0,
                madness_offer: false,
                kicked: false,
                cast_method: Some(CastMethodV4::Normal),
                face_index: 0,
                x_value: 0,
                paid_cost_refs: vec![conflicting_paid_cost],
            });

        let error = match materialize_observation(&observation) {
            Ok(_) => panic!("live-versus-paid-cost controller conflict was accepted"),
            Err(error) => error,
        };
        assert_eq!(error, FlatDecisionErrorV2::InconsistentReference);
    }

    #[test]
    fn set_like_relation_inputs_have_one_canonical_typed_order() {
        let session = v2_session(90_025, 125);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let other = opponent(actor);
        let turn = observation.projection.surface.turn;
        let self_host = synthetic_stable(91_000, 1, actor, actor, Zone::Battlefield);
        let self_attachment = synthetic_stable(91_001, 2, actor, actor, Zone::Battlefield);
        let other_host = synthetic_stable(91_002, 3, other, other, Zone::Battlefield);
        let other_attachment = synthetic_stable(91_003, 4, other, other, Zone::Battlefield);
        let exile_a = synthetic_stable(91_004, 5, actor, actor, Zone::Exile);
        let exile_b = synthetic_stable(91_005, 6, actor, actor, Zone::Exile);

        let mut self_host_card = synthetic_public(self_host.clone());
        self_host_card.attachments = vec![other_attachment.arena_id, self_attachment.arena_id];
        self_host_card.goaded_by = vec![
            GoadPublicV4 {
                player: PlayerSeatV1::P0,
                expires_at_turn: turn + 1,
            },
            GoadPublicV4 {
                player: PlayerSeatV1::P1,
                expires_at_turn: turn + 1,
            },
        ];
        observation.projection.surface.battlefield[seat_index(actor)] =
            vec![self_host_card, synthetic_public(self_attachment.clone())];
        observation.projection.surface.battlefield[seat_index(other)] = vec![
            synthetic_public(other_host.clone()),
            synthetic_public(other_attachment.clone()),
        ];
        observation.projection.surface.exile = vec![
            synthetic_public(exile_a.clone()),
            synthetic_public(exile_b.clone()),
        ];
        observation.projection.surface.object_relations = vec![
            ObjectRelationPublicV4::ExiledBy {
                object: self_attachment.clone(),
                exiled_by: other_host.clone(),
            },
            ObjectRelationPublicV4::AttachedTo {
                object: other_attachment.clone(),
                attached_to: self_host.clone(),
            },
        ];
        observation
            .projection
            .surface
            .continuous_effects
            .push(ContinuousEffectPublicV2 {
                source: Some(self_host.clone()),
                controller: Some(actor),
                affected_objects: vec![other_host.clone(), self_attachment.clone()],
                affected_players: vec![PlayerSeatV1::P0, PlayerSeatV1::P1],
                global: false,
                layers: 1,
                timestamp: 1,
                duration: EffectDurationV2::EndOfTurn,
                power_delta: 1,
                toughness_delta: 0,
                grants_haste: false,
                set_power: None,
                set_toughness: None,
                add_color_mask: 0,
                remove_color_mask: 0,
                add_subtype_ids: Vec::new(),
                remove_subtype_ids: Vec::new(),
                add_keyword_mask: 0,
                remove_keyword_mask: 0,
                ward_generic_delta: 0,
                minimum_blockers: None,
                add_landwalk_mask: 0,
                remove_landwalk_mask: 0,
                prevent_damage_from_color_mask: 0,
                damage_cannot_be_prevented: false,
            });
        observation.projection.surface.exile_play_permissions = vec![
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_b.clone(),
                holder: other,
                play_or_cast: PlayOrCastV2::Cast,
                zone_change_generation: exile_b.zone_change_count,
                expiry: PlayPermissionExpiryV2::UntilHoldersNextTurn {
                    holder_turn_started: true,
                },
            },
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_a.clone(),
                holder: actor,
                play_or_cast: PlayOrCastV2::Play,
                zone_change_generation: exile_a.zone_change_count,
                expiry: PlayPermissionExpiryV2::EndOfTurn,
            },
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_a.clone(),
                holder: actor,
                play_or_cast: PlayOrCastV2::Play,
                zone_change_generation: exile_a.zone_change_count,
                expiry: PlayPermissionExpiryV2::UntilHoldersNextTurn {
                    holder_turn_started: true,
                },
            },
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_a.clone(),
                holder: other,
                play_or_cast: PlayOrCastV2::Play,
                zone_change_generation: exile_a.zone_change_count,
                expiry: PlayPermissionExpiryV2::EndOfTurn,
            },
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_a.clone(),
                holder: actor,
                play_or_cast: PlayOrCastV2::Cast,
                zone_change_generation: exile_a.zone_change_count,
                expiry: PlayPermissionExpiryV2::EndOfTurn,
            },
            ExilePlayPermissionPublicV2 {
                without_mana_cost: crate::engine::FreeCastV1::default(),
                object: exile_a.clone(),
                holder: actor,
                play_or_cast: PlayOrCastV2::Play,
                zone_change_generation: exile_a.zone_change_count,
                expiry: PlayPermissionExpiryV2::UntilHoldersNextTurn {
                    holder_turn_started: false,
                },
            },
        ];
        let baseline = materialize_observation(&observation).unwrap();
        let exile_a_index = baseline
            .objects
            .iter()
            .position(|object| {
                object.group == FlatObjectGroupV2::Exile
                    && object.card_token == card_token(exile_a.card_db_id)
            })
            .map(|index| u32::try_from(index).unwrap())
            .unwrap();
        let permission_tie_breaks: Vec<_> = baseline
            .relations
            .iter()
            .filter(|relation| {
                relation.role == FlatRelationRoleV2::Permission
                    && relation.target_object == Some(exile_a_index)
            })
            .map(|relation| match relation.payload {
                FlatRelationPayloadV2::Permission(payload) => (
                    payload.holder,
                    payload.play_or_cast,
                    payload.expiry,
                    payload.holder_turn_started,
                ),
                _ => unreachable!(),
            })
            .collect();
        assert_eq!(
            permission_tie_breaks,
            vec![
                (FlatRelativePlayerV2::Opponent, 0, 0, false),
                (FlatRelativePlayerV2::SelfPlayer, 1, 0, false),
                (FlatRelativePlayerV2::SelfPlayer, 0, 1, false),
                (FlatRelativePlayerV2::SelfPlayer, 0, 1, true),
                (FlatRelativePlayerV2::SelfPlayer, 0, 0, false),
            ]
        );

        let mut seat_swapped = observation.clone();
        flip_bounded_observation_seats(&mut seat_swapped);
        let seat_swapped = materialize_observation(&seat_swapped).unwrap();
        assert_same_public_tables(&baseline, &seat_swapped);

        let mut reordered = observation;
        reordered.projection.surface.battlefield[seat_index(actor)][0]
            .attachments
            .reverse();
        reordered.projection.surface.object_relations.reverse();
        reordered.projection.surface.continuous_effects[0]
            .affected_objects
            .reverse();
        reordered
            .projection
            .surface
            .exile_play_permissions
            .reverse();
        let canonical = materialize_observation(&reordered).unwrap();
        assert_same_public_tables(&baseline, &canonical);
    }

    #[test]
    fn attachment_and_goad_rows_are_exact_under_valid_actor_seat_swap() {
        let session = v2_session(90_026, 126);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let other = opponent(actor);
        let turn = observation.projection.surface.turn;
        let self_host = synthetic_stable(92_000, 1, actor, actor, Zone::Battlefield);
        let self_attachment = synthetic_stable(92_001, 2, actor, actor, Zone::Battlefield);
        let other_host = synthetic_stable(92_002, 3, other, other, Zone::Battlefield);
        let other_attachment = synthetic_stable(92_003, 4, other, other, Zone::Battlefield);
        let goads = vec![
            GoadPublicV4 {
                player: PlayerSeatV1::P0,
                expires_at_turn: turn + 1,
            },
            GoadPublicV4 {
                player: PlayerSeatV1::P1,
                expires_at_turn: turn + 1,
            },
        ];
        let mut self_host_card = synthetic_public(self_host);
        self_host_card.attachments = vec![self_attachment.arena_id];
        self_host_card.goaded_by = goads.clone();
        let mut other_host_card = synthetic_public(other_host);
        other_host_card.attachments = vec![other_attachment.arena_id];
        other_host_card.goaded_by = goads;
        observation.projection.surface.battlefield[seat_index(actor)] =
            vec![self_host_card, synthetic_public(self_attachment)];
        observation.projection.surface.battlefield[seat_index(other)] =
            vec![other_host_card, synthetic_public(other_attachment)];
        let baseline = materialize_observation(&observation).unwrap();

        let mut swapped = observation;
        flip_bounded_observation_seats(&mut swapped);

        let transformed = materialize_observation(&swapped).unwrap();
        assert_same_public_tables(&baseline, &transformed);
    }

    #[test]
    fn forbidden_names_hashes_and_raw_reference_ids_never_reach_public_rows() {
        let session = v2_session(90_021, 121);
        let expected = expected(&session);
        let observation = session.flat_policy_observation_v2(expected).unwrap();
        let baseline = materialize_observation(&observation).unwrap();
        let mut mutated = observation;
        mutated.kernel_version = "forbidden-kernel-text-mutation".to_string();
        mutated.visible_projection_hash ^= u64::MAX;
        mutated.own_hand[0].card_name = "forbidden-card-name-mutation".to_string();
        mutated.own_hand[0].stable.arena_id ^= u32::MAX;
        mutated.own_hand[0].stable.zone_change_count ^= u32::MAX;
        let changed = materialize_observation(&mutated).unwrap();
        assert_same_public_tables(&baseline, &changed);

        mutated.own_hand[0].stable.card_db_id ^= 1;
        let model_identity_changed = materialize_observation(&mutated).unwrap();
        assert_ne!(baseline.objects, model_identity_changed.objects);
    }

    fn effect_signature(
        encoder: &FlatDecisionEncoderV2,
    ) -> (Vec<FlatRelationV2>, Vec<FlatEffectSubtypeChangeV2>) {
        (
            encoder
                .relations
                .iter()
                .copied()
                .filter(|row| {
                    matches!(
                        row.role,
                        FlatRelationRoleV2::EffectSource | FlatRelationRoleV2::EffectAffected
                    )
                })
                .collect(),
            encoder.effect_subtype_changes.clone(),
        )
    }

    #[test]
    fn every_model_effect_field_is_explicit_while_timestamp_is_operational_only() {
        let session = v2_session(90_022, 122);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let source = observation.own_hand[0].stable.clone();
        observation
            .projection
            .surface
            .continuous_effects
            .push(ContinuousEffectPublicV2 {
                source: Some(source.clone()),
                controller: Some(observation.acting_player),
                affected_objects: vec![source],
                affected_players: vec![opponent(observation.acting_player)],
                global: false,
                layers: 1,
                timestamp: 7,
                duration: EffectDurationV2::EndOfTurn,
                power_delta: 1,
                toughness_delta: 2,
                grants_haste: false,
                set_power: None,
                set_toughness: None,
                add_color_mask: 1,
                remove_color_mask: 2,
                add_subtype_ids: vec![3],
                remove_subtype_ids: vec![4],
                add_keyword_mask: 8,
                remove_keyword_mask: 16,
                ward_generic_delta: 1,
                minimum_blockers: None,
                add_landwalk_mask: 1,
                remove_landwalk_mask: 2,
                prevent_damage_from_color_mask: 4,
                damage_cannot_be_prevented: false,
            });
        let baseline = effect_signature(&materialize_observation(&observation).unwrap());
        for mutation in 0..22 {
            let mut changed = observation.clone();
            let effect = &mut changed.projection.surface.continuous_effects[0];
            match mutation {
                0 => effect.source = None,
                1 => effect.controller = None,
                2 => effect.affected_objects.clear(),
                3 => effect.affected_players.clear(),
                4 => effect.global = true,
                5 => effect.layers += 1,
                6 => effect.duration = EffectDurationV2::WhileSourcePresent,
                7 => effect.power_delta += 1,
                8 => effect.toughness_delta += 1,
                9 => effect.grants_haste = true,
                10 => effect.set_power = Some(3),
                11 => effect.set_toughness = Some(4),
                12 => effect.add_color_mask ^= 4,
                13 => effect.remove_color_mask ^= 4,
                14 => effect.add_subtype_ids.push(5),
                15 => effect.remove_subtype_ids.push(6),
                16 => effect.add_keyword_mask ^= 32,
                17 => effect.remove_keyword_mask ^= 64,
                18 => effect.ward_generic_delta += 1,
                19 => effect.minimum_blockers = Some(2),
                20 => effect.add_landwalk_mask ^= 4,
                21 => effect.remove_landwalk_mask ^= 4,
                _ => unreachable!(),
            }
            assert_ne!(
                baseline,
                effect_signature(&materialize_observation(&changed).unwrap()),
                "effect mutation {mutation}"
            );
        }
        for mutation in 0..2 {
            let mut changed = observation.clone();
            let effect = &mut changed.projection.surface.continuous_effects[0];
            if mutation == 0 {
                effect.prevent_damage_from_color_mask ^= 8;
            } else {
                effect.damage_cannot_be_prevented = true;
            }
            assert_ne!(
                baseline,
                effect_signature(&materialize_observation(&changed).unwrap())
            );
        }
        let mut timestamp_only = observation.clone();
        timestamp_only.projection.surface.continuous_effects[0].timestamp ^= u64::MAX;
        assert_eq!(
            baseline,
            effect_signature(&materialize_observation(&timestamp_only).unwrap())
        );

        let effect = &mut observation.projection.surface.continuous_effects[0];
        effect.source = None;
        effect.affected_objects.clear();
        effect.global = false;
        let player_only = materialize_observation(&observation).unwrap();
        assert!(player_only.relations.iter().any(|row| {
            row.role == FlatRelationRoleV2::EffectAffected
                && row.target_object.is_none()
                && matches!(
                    row.payload,
                    FlatRelationPayloadV2::Effect(FlatEffectRelationDataV2 {
                        affected_player: FlatRelativePlayerV2::Opponent,
                        ..
                    })
                )
        }));
    }

    #[test]
    fn actor_seat_swap_preserves_the_actor_relative_initial_state_and_effect_rows() {
        let session = v2_session(90_023, 123);
        let expected = expected(&session);
        let mut observation = session.flat_policy_observation_v2(expected).unwrap();
        let actor = observation.acting_player;
        let source = observation.own_hand[0].stable.clone();

        // Keep this transform deliberately bounded to an initial projection so
        // every absolute-seat field below is accounted for explicitly.
        let surface = &observation.projection.surface;
        assert!(surface.battlefield.iter().all(Vec::is_empty));
        assert!(surface.graveyards.iter().all(Vec::is_empty));
        assert!(surface.exile.is_empty());
        assert!(surface.stack.is_empty());
        assert!(surface.combat.ordered_attackers.is_empty());
        assert!(surface.combat.attacker_to_ordered_blockers.is_empty());
        assert!(surface.object_relations.is_empty());
        assert!(surface.exile_play_permissions.is_empty());
        assert!(surface.engine_context.pending_cast.is_none());
        assert!(surface.engine_context.pending_activation.is_none());
        assert!(surface.engine_context.pending_discard.is_none());
        assert!(surface.engine_context.pending_optional_cost.is_none());
        assert!(surface
            .engine_context
            .pending_optional_cost_sacrifice
            .is_none());
        assert!(surface.engine_context.pending_spell_copy.is_none());
        assert!(surface.engine_context.pending_effect.is_none());
        assert!(surface.engine_context.pending_triggers.is_empty());
        assert!(surface.surface_context.private_blockers.is_none());
        assert!(surface.surface_context.private_discard.is_none());
        assert!(surface.surface_context.private_optional_cost.is_none());
        assert!(observation
            .projection
            .policy_surface_context
            .private_combat_selection
            .is_none());
        assert!(observation.known_library_cards.iter().all(Vec::is_empty));
        assert!(observation.known_hand_cards.iter().all(Vec::is_empty));

        observation
            .projection
            .surface
            .continuous_effects
            .push(ContinuousEffectPublicV2 {
                source: Some(source.clone()),
                controller: Some(actor),
                affected_objects: vec![source],
                affected_players: vec![PlayerSeatV1::P0, PlayerSeatV1::P1],
                global: false,
                layers: 1,
                timestamp: 19,
                duration: EffectDurationV2::EndOfTurn,
                power_delta: 1,
                toughness_delta: 0,
                grants_haste: false,
                set_power: None,
                set_toughness: None,
                add_color_mask: 0,
                remove_color_mask: 0,
                add_subtype_ids: Vec::new(),
                remove_subtype_ids: Vec::new(),
                add_keyword_mask: 0,
                remove_keyword_mask: 0,
                ward_generic_delta: 0,
                minimum_blockers: None,
                add_landwalk_mask: 0,
                remove_landwalk_mask: 0,
                prevent_damage_from_color_mask: 0,
                damage_cannot_be_prevented: false,
            });
        let baseline = materialize_observation(&observation).unwrap();

        let mut swapped = observation;
        flip_bounded_observation_seats(&mut swapped);

        let transformed = materialize_observation(&swapped).unwrap();
        assert_same_public_tables(&baseline, &transformed);
        assert_eq!(
            baseline.globals.acting_player,
            FlatRelativePlayerV2::SelfPlayer
        );
        assert!(baseline
            .objects
            .iter()
            .filter(|object| object.group == FlatObjectGroupV2::SelfHand)
            .all(|object| {
                object.owner == FlatRelativePlayerV2::SelfPlayer
                    && object.controller == FlatRelativePlayerV2::SelfPlayer
            }));
        assert!(baseline.relations.iter().any(|relation| {
            matches!(
                relation.payload,
                FlatRelationPayloadV2::Effect(FlatEffectRelationDataV2 {
                    controller: FlatRelativePlayerV2::SelfPlayer,
                    affected_player: FlatRelativePlayerV2::Opponent,
                    ..
                })
            )
        }));
    }

    #[test]
    fn scorer_action_refs_are_exactly_remapped_and_binding_checked() {
        let session = v2_session(90_019, 119);
        let expected = expected(&session);
        let mut encoder = FlatDecisionEncoderV2::default();
        let mut objects = vec![FlatObjectCoreV2::default(); 512];
        let mut relations = vec![FlatRelationV2::default(); 2_048];
        let mut object_subtypes = vec![FlatObjectSubtypeV2::default(); 2_048];
        let mut ability_uses = vec![FlatObjectAbilityUseV2::default(); 512];
        let mut goads = vec![FlatObjectGoadV2::default(); 512];
        let mut completed_dungeons = vec![FlatCompletedDungeonV2::default(); 128];
        let mut effect_subtype_changes = vec![FlatEffectSubtypeChangeV2::default(); 512];
        let mut context_path_elements = vec![FlatContextPathElementV2::default(); 512];
        let mut actions = vec![FlatActionCoreV1::default(); 128];
        let mut action_refs = vec![FlatActionRefV2::default(); 1_024];
        let mut action_objects = vec![FlatActionObjectV2::default(); 1_024];
        let encoded = session
            .encode_current_flat_decision_v2(
                expected,
                &mut encoder,
                &mut FlatDecisionBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                    action_objects: &mut action_objects,
                },
            )
            .unwrap();
        let safe_refs = encoder
            .cached_scorer_action_refs_v2(encoded.binding.action_binding)
            .unwrap();
        assert_eq!(safe_refs.len(), encoded.active_action_ref_count as usize);
        assert!(!safe_refs.is_empty());
        for (operational, safe) in action_refs.iter().zip(safe_refs) {
            let model_object = objects[safe.model_object_index as usize];
            assert_eq!(safe.action_index, operational.action_index);
            assert_eq!(
                safe.projection_role_id,
                flat_action_ref_projection_role_id_v2(operational.role)
            );
            assert_eq!(safe.order_index, operational.order_index);
            assert_eq!(safe.associated_order, operational.associated_order);
            assert_eq!(safe.card_token, operational.card_token);
            assert_eq!(model_object.card_token, safe.card_token);
        }

        let mut stale = encoded.binding.action_binding;
        stale.bound_policy_step_count ^= 1;
        assert_eq!(
            encoder.cached_scorer_action_refs_v2(stale),
            Err(FlatDecisionErrorV2::ScorerBindingMismatch)
        );
    }

    #[test]
    fn scorer_action_projection_is_field_exact_and_kind_exhaustive() {
        let action = FlatActionCoreV1 {
            kind: FlatActionKindV1::OrderTriggers,
            flags: 0x1234,
            ability_index: 1,
            remaining: 2,
            mode_index: 3,
            mode_count: 4,
            option_index: 5,
            option_count: 6,
            selected_count: 7,
            min_targets: 8,
            max_targets: 9,
            number: -10,
            minimum: -11,
            maximum: 12,
            mana_choice: 13,
            color: 14,
            cast_mode: 15,
            cost_kind: 16,
            optional_cost_choice: 17,
            target_kind: 18,
            target_player: 19,
            ref_start: 20,
            ref_len: 21,
        };
        assert_eq!(
            FlatScorerActionCoreV2::from(action),
            FlatScorerActionCoreV2 {
                kind: FlatScorerActionKindV2::OrderTriggers,
                flags: 0x1234,
                ability_index: 1,
                remaining: 2,
                mode_index: 3,
                mode_count: 4,
                option_index: 5,
                option_count: 6,
                selected_count: 7,
                min_targets: 8,
                max_targets: 9,
                number: -10,
                minimum: -11,
                maximum: 12,
                mana_choice: 13,
                color: 14,
                cast_mode: 15,
                cost_kind: 16,
                optional_cost_choice: 17,
                target_kind: 18,
                target_player: 19,
                ref_start: 20,
                ref_len: 21,
            }
        );

        let kinds = [
            (FlatActionKindV1::Pass, FlatScorerActionKindV2::Pass),
            (FlatActionKindV1::PlayLand, FlatScorerActionKindV2::PlayLand),
            (
                FlatActionKindV1::CastSpell,
                FlatScorerActionKindV2::CastSpell,
            ),
            (
                FlatActionKindV1::ActivateManaAbility,
                FlatScorerActionKindV2::ActivateManaAbility,
            ),
            (
                FlatActionKindV1::ActivateAbility,
                FlatScorerActionKindV2::ActivateAbility,
            ),
            (
                FlatActionKindV1::PlotSpell,
                FlatScorerActionKindV2::PlotSpell,
            ),
            (
                FlatActionKindV1::ChooseTarget,
                FlatScorerActionKindV2::ChooseTarget,
            ),
            (
                FlatActionKindV1::ChooseCostTarget,
                FlatScorerActionKindV2::ChooseCostTarget,
            ),
            (
                FlatActionKindV1::ChooseCastMode,
                FlatScorerActionKindV2::ChooseCastMode,
            ),
            (
                FlatActionKindV1::ChooseKicker,
                FlatScorerActionKindV2::ChooseKicker,
            ),
            (
                FlatActionKindV1::ChooseSpellMode,
                FlatScorerActionKindV2::ChooseSpellMode,
            ),
            (
                FlatActionKindV1::ChooseEffectOption,
                FlatScorerActionKindV2::ChooseEffectOption,
            ),
            (
                FlatActionKindV1::ChooseEffectTarget,
                FlatScorerActionKindV2::ChooseEffectTarget,
            ),
            (
                FlatActionKindV1::FinishEffectSelection,
                FlatScorerActionKindV2::FinishEffectSelection,
            ),
            (
                FlatActionKindV1::ChooseEffectColor,
                FlatScorerActionKindV2::ChooseEffectColor,
            ),
            (
                FlatActionKindV1::ChooseEffectNumber,
                FlatScorerActionKindV2::ChooseEffectNumber,
            ),
            (
                FlatActionKindV1::ChooseEffectBoolean,
                FlatScorerActionKindV2::ChooseEffectBoolean,
            ),
            (
                FlatActionKindV1::FinishTargetSelection,
                FlatScorerActionKindV2::FinishTargetSelection,
            ),
            (
                FlatActionKindV1::ChooseOptionalCostUse,
                FlatScorerActionKindV2::ChooseOptionalCostUse,
            ),
            (
                FlatActionKindV1::ChooseOptionalCostWhich,
                FlatScorerActionKindV2::ChooseOptionalCostWhich,
            ),
            (
                FlatActionKindV1::ChooseSpellCopyPayment,
                FlatScorerActionKindV2::ChooseSpellCopyPayment,
            ),
            (
                FlatActionKindV1::ChooseSpellCopyRetarget,
                FlatScorerActionKindV2::ChooseSpellCopyRetarget,
            ),
            (
                FlatActionKindV1::ChooseMadnessCast,
                FlatScorerActionKindV2::ChooseMadnessCast,
            ),
            (FlatActionKindV1::Discard, FlatScorerActionKindV2::Discard),
            (
                FlatActionKindV1::ChooseAttackerInclusion,
                FlatScorerActionKindV2::ChooseAttackerInclusion,
            ),
            (
                FlatActionKindV1::ChooseBlockerInclusion,
                FlatScorerActionKindV2::ChooseBlockerInclusion,
            ),
            (
                FlatActionKindV1::OrderTriggers,
                FlatScorerActionKindV2::OrderTriggers,
            ),
        ];
        for (index, (operational, scorer)) in kinds.into_iter().enumerate() {
            assert_eq!(FlatScorerActionKindV2::from(operational), scorer);
            assert_eq!(scorer as usize, index);
        }
    }

    #[test]
    fn owned_scoring_encode_swaps_validated_tables_and_reuses_allocations() {
        let session = v2_session(90_030, 130);
        let expected = expected(&session);
        let mut encoder = FlatDecisionEncoderV2::default();
        let mut objects = Vec::new();
        let mut relations = Vec::new();
        let mut object_subtypes = Vec::new();
        let mut ability_uses = Vec::new();
        let mut goads = Vec::new();
        let mut completed_dungeons = Vec::new();
        let mut effect_subtype_changes = Vec::new();
        let mut context_path_elements = Vec::new();
        let mut actions = Vec::new();
        let mut action_refs = Vec::new();

        let first = session
            .encode_current_flat_scoring_decision_owned_v2(
                expected,
                &mut encoder,
                &mut FlatScoringOwnedBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                },
            )
            .unwrap();
        assert!(!objects.is_empty());
        assert!(!actions.is_empty());
        let first_object_allocation = objects.as_ptr();
        let first_action_allocation = actions.as_ptr();
        assert_eq!(
            encoder.cached_scorer_action_refs_v2(first.binding.action_binding),
            Err(FlatDecisionErrorV2::ScorerBindingMismatch)
        );

        let second = session
            .encode_current_flat_scoring_decision_owned_v2(
                expected,
                &mut encoder,
                &mut FlatScoringOwnedBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                },
            )
            .unwrap();
        assert_eq!(second, first);
        assert_eq!(encoder.objects.as_ptr(), first_object_allocation);
        assert_eq!(encoder.scorer_actions.as_ptr(), first_action_allocation);

        let third = session
            .encode_current_flat_scoring_decision_owned_v2(
                expected,
                &mut encoder,
                &mut FlatScoringOwnedBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                },
            )
            .unwrap();
        assert_eq!(third, first);
        assert_eq!(objects.as_ptr(), first_object_allocation);
        assert_eq!(actions.as_ptr(), first_action_allocation);
    }

    #[test]
    fn owned_scoring_encode_matches_copy_path_after_poisoned_reuse() {
        let session = v2_session(90_031, 131);
        let expected = expected(&session);
        let mut copy_encoder = FlatDecisionEncoderV2::default();
        let mut copy_objects = vec![FlatObjectCoreV2::default(); 512];
        let mut copy_relations = vec![FlatRelationV2::default(); 2_048];
        let mut copy_object_subtypes = vec![FlatObjectSubtypeV2::default(); 2_048];
        let mut copy_ability_uses = vec![FlatObjectAbilityUseV2::default(); 512];
        let mut copy_goads = vec![FlatObjectGoadV2::default(); 512];
        let mut copy_completed_dungeons = vec![FlatCompletedDungeonV2::default(); 128];
        let mut copy_effect_subtype_changes = vec![FlatEffectSubtypeChangeV2::default(); 512];
        let mut copy_context_path_elements = vec![FlatContextPathElementV2::default(); 512];
        let mut copy_actions = vec![FlatActionCoreV1::default(); 128];
        let mut copy_action_refs = vec![FlatActionRefV2::default(); 1_024];
        let mut copy_action_objects = vec![FlatActionObjectV2::default(); 1_024];
        let copy_decision = session
            .encode_current_flat_decision_v2(
                expected,
                &mut copy_encoder,
                &mut FlatDecisionBuffersV2 {
                    objects: &mut copy_objects,
                    relations: &mut copy_relations,
                    object_subtypes: &mut copy_object_subtypes,
                    ability_uses: &mut copy_ability_uses,
                    goads: &mut copy_goads,
                    completed_dungeons: &mut copy_completed_dungeons,
                    effect_subtype_changes: &mut copy_effect_subtype_changes,
                    context_path_elements: &mut copy_context_path_elements,
                    actions: &mut copy_actions,
                    action_refs: &mut copy_action_refs,
                    action_objects: &mut copy_action_objects,
                },
            )
            .unwrap();

        let expected_objects = copy_objects[..copy_decision.active_object_count as usize].to_vec();
        let expected_relations =
            copy_relations[..copy_decision.active_relation_count as usize].to_vec();
        let expected_object_subtypes =
            copy_object_subtypes[..copy_decision.active_object_subtype_count as usize].to_vec();
        let expected_ability_uses =
            copy_ability_uses[..copy_decision.active_ability_use_count as usize].to_vec();
        let expected_goads = copy_goads[..copy_decision.active_goad_count as usize].to_vec();
        let expected_completed_dungeons = copy_completed_dungeons
            [..copy_decision.active_completed_dungeon_count as usize]
            .to_vec();
        let expected_effect_subtype_changes = copy_effect_subtype_changes
            [..copy_decision.active_effect_subtype_change_count as usize]
            .to_vec();
        let expected_context_path_elements = copy_context_path_elements
            [..copy_decision.active_context_path_element_count as usize]
            .to_vec();
        let expected_actions = copy_actions[..copy_decision.active_action_count as usize]
            .iter()
            .copied()
            .map(FlatScorerActionCoreV2::from)
            .collect::<Vec<_>>();
        let expected_action_refs = copy_encoder
            .cached_scorer_action_refs_v2(copy_decision.binding.action_binding)
            .unwrap()
            .to_vec();

        let mut owned_encoder = FlatDecisionEncoderV2::default();
        let mut objects = vec![FlatObjectCoreV2::default()];
        let mut relations = vec![FlatRelationV2::default()];
        let mut object_subtypes = vec![FlatObjectSubtypeV2::default()];
        let mut ability_uses = vec![FlatObjectAbilityUseV2::default()];
        let mut goads = vec![FlatObjectGoadV2::default()];
        let mut completed_dungeons = vec![FlatCompletedDungeonV2::default()];
        let mut effect_subtype_changes = vec![FlatEffectSubtypeChangeV2::default()];
        let mut context_path_elements = vec![FlatContextPathElementV2::default()];
        let mut actions = vec![FlatScorerActionCoreV2::default()];
        let mut action_refs = vec![FlatScorerActionRefV2::default()];

        macro_rules! encode_owned {
            () => {
                session.encode_current_flat_scoring_decision_owned_v2(
                    expected,
                    &mut owned_encoder,
                    &mut FlatScoringOwnedBuffersV2 {
                        objects: &mut objects,
                        relations: &mut relations,
                        object_subtypes: &mut object_subtypes,
                        ability_uses: &mut ability_uses,
                        goads: &mut goads,
                        completed_dungeons: &mut completed_dungeons,
                        effect_subtype_changes: &mut effect_subtype_changes,
                        context_path_elements: &mut context_path_elements,
                        actions: &mut actions,
                        action_refs: &mut action_refs,
                    },
                )
            };
        }

        let owned_decision = encode_owned!().unwrap();
        assert_eq!(owned_decision, copy_decision);
        assert_eq!(
            (
                &objects,
                &relations,
                &object_subtypes,
                &ability_uses,
                &goads,
                &completed_dungeons,
                &effect_subtype_changes,
                &context_path_elements,
                &actions,
                &action_refs,
            ),
            (
                &expected_objects,
                &expected_relations,
                &expected_object_subtypes,
                &expected_ability_uses,
                &expected_goads,
                &expected_completed_dungeons,
                &expected_effect_subtype_changes,
                &expected_context_path_elements,
                &expected_actions,
                &expected_action_refs,
            )
        );

        objects.push(FlatObjectCoreV2::default());
        relations.push(FlatRelationV2::default());
        object_subtypes.push(FlatObjectSubtypeV2::default());
        ability_uses.push(FlatObjectAbilityUseV2::default());
        goads.push(FlatObjectGoadV2::default());
        completed_dungeons.push(FlatCompletedDungeonV2::default());
        effect_subtype_changes.push(FlatEffectSubtypeChangeV2::default());
        context_path_elements.push(FlatContextPathElementV2::default());
        actions.push(FlatScorerActionCoreV2::default());
        action_refs.push(FlatScorerActionRefV2::default());

        let reused_decision = encode_owned!().unwrap();
        assert_eq!(reused_decision, copy_decision);
        assert_eq!(
            (
                &objects,
                &relations,
                &object_subtypes,
                &ability_uses,
                &goads,
                &completed_dungeons,
                &effect_subtype_changes,
                &context_path_elements,
                &actions,
                &action_refs,
            ),
            (
                &expected_objects,
                &expected_relations,
                &expected_object_subtypes,
                &expected_ability_uses,
                &expected_goads,
                &expected_completed_dungeons,
                &expected_effect_subtype_changes,
                &expected_context_path_elements,
                &expected_actions,
                &expected_action_refs,
            )
        );
    }

    #[test]
    fn owned_scoring_encode_is_destination_atomic_on_late_binding_error() {
        let session = v2_session(90_032, 132);
        let expected = expected(&session);
        let mut encoder = FlatDecisionEncoderV2::default();
        encoder.ensure_cache(&session, expected).unwrap();
        assert!(encoder.scorer_actions.pop().is_some());

        let mut objects = vec![FlatObjectCoreV2::default()];
        let mut relations = vec![FlatRelationV2::default()];
        let mut object_subtypes = vec![FlatObjectSubtypeV2::default()];
        let mut ability_uses = vec![FlatObjectAbilityUseV2::default()];
        let mut goads = vec![FlatObjectGoadV2::default()];
        let mut completed_dungeons = vec![FlatCompletedDungeonV2::default()];
        let mut effect_subtype_changes = vec![FlatEffectSubtypeChangeV2::default()];
        let mut context_path_elements = vec![FlatContextPathElementV2::default()];
        let mut actions = vec![FlatScorerActionCoreV2::default()];
        let mut action_refs = vec![FlatScorerActionRefV2::default()];
        let before = (
            objects.clone(),
            relations.clone(),
            object_subtypes.clone(),
            ability_uses.clone(),
            goads.clone(),
            completed_dungeons.clone(),
            effect_subtype_changes.clone(),
            context_path_elements.clone(),
            actions.clone(),
            action_refs.clone(),
        );

        assert_eq!(
            session
                .encode_current_flat_scoring_decision_owned_v2(
                    expected,
                    &mut encoder,
                    &mut FlatScoringOwnedBuffersV2 {
                        objects: &mut objects,
                        relations: &mut relations,
                        object_subtypes: &mut object_subtypes,
                        ability_uses: &mut ability_uses,
                        goads: &mut goads,
                        completed_dungeons: &mut completed_dungeons,
                        effect_subtype_changes: &mut effect_subtype_changes,
                        context_path_elements: &mut context_path_elements,
                        actions: &mut actions,
                        action_refs: &mut action_refs,
                    },
                )
                .unwrap_err(),
            FlatDecisionErrorV2::ScorerBindingMismatch
        );
        assert_eq!(
            (
                objects,
                relations,
                object_subtypes,
                ability_uses,
                goads,
                completed_dungeons,
                effect_subtype_changes,
                context_path_elements,
                actions,
                action_refs,
            ),
            before
        );
    }

    #[test]
    fn every_table_reports_its_exact_capacity_before_any_publication() {
        let session = v2_session(90_020, 120);
        let expected = expected(&session);
        let mut encoder = one_row_encoder(&session, expected);

        macro_rules! assert_short {
            ($field:ident, $error:expr) => {{
                let poison_object = FlatObjectCoreV2 {
                    card_token: 65_536,
                    ..FlatObjectCoreV2::default()
                };
                let poison_relation = FlatRelationV2 {
                    primary_order: u32::MAX,
                    ..FlatRelationV2::default()
                };
                let mut objects = [poison_object];
                let mut relations = [poison_relation];
                let mut object_subtypes = [FlatObjectSubtypeV2 {
                    subtype_id: u16::MAX,
                    ..FlatObjectSubtypeV2::default()
                }];
                let mut ability_uses = [FlatObjectAbilityUseV2 {
                    uses: u16::MAX,
                    ..FlatObjectAbilityUseV2::default()
                }];
                let mut goads = [FlatObjectGoadV2 {
                    expires_after_turns: u32::MAX,
                    ..FlatObjectGoadV2::default()
                }];
                let mut completed_dungeons = [FlatCompletedDungeonV2 {
                    dungeon_id: u16::MAX,
                    ..FlatCompletedDungeonV2::default()
                }];
                let mut effect_subtype_changes = [FlatEffectSubtypeChangeV2 {
                    subtype_id: u16::MAX,
                    ..FlatEffectSubtypeChangeV2::default()
                }];
                let mut context_path_elements = [FlatContextPathElementV2 {
                    value: u16::MAX,
                    ..FlatContextPathElementV2::default()
                }];
                let mut actions = [FlatActionCoreV1 {
                    flags: u16::MAX,
                    ..FlatActionCoreV1::default()
                }];
                let mut action_refs = [FlatActionRefV2 {
                    action_index: u32::MAX,
                    ..FlatActionRefV2::default()
                }];
                let mut action_objects = [FlatActionObjectV2 {
                    card_token: u32::MAX,
                    ..FlatActionObjectV2::default()
                }];
                let before = (
                    objects,
                    relations,
                    object_subtypes,
                    ability_uses,
                    goads,
                    completed_dungeons,
                    effect_subtype_changes,
                    context_path_elements,
                    actions,
                    action_refs,
                    action_objects,
                );
                let mut buffers = FlatDecisionBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                    action_objects: &mut action_objects,
                };
                buffers.$field = &mut [];
                assert_eq!(
                    session
                        .encode_current_flat_decision_v2(expected, &mut encoder, &mut buffers,)
                        .unwrap_err(),
                    $error
                );
                assert_eq!(
                    (
                        objects,
                        relations,
                        object_subtypes,
                        ability_uses,
                        goads,
                        completed_dungeons,
                        effect_subtype_changes,
                        context_path_elements,
                        actions,
                        action_refs,
                        action_objects,
                    ),
                    before
                );
            }};
        }

        assert_short!(
            objects,
            FlatDecisionErrorV2::InsufficientObjectCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            relations,
            FlatDecisionErrorV2::InsufficientRelationCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            object_subtypes,
            FlatDecisionErrorV2::InsufficientObjectSubtypeCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            ability_uses,
            FlatDecisionErrorV2::InsufficientAbilityUseCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            goads,
            FlatDecisionErrorV2::InsufficientGoadCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            completed_dungeons,
            FlatDecisionErrorV2::InsufficientCompletedDungeonCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            effect_subtype_changes,
            FlatDecisionErrorV2::InsufficientEffectSubtypeCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            context_path_elements,
            FlatDecisionErrorV2::InsufficientContextPathCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            actions,
            FlatDecisionErrorV2::InsufficientActionCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            action_refs,
            FlatDecisionErrorV2::InsufficientActionRefCapacity {
                required: 1,
                available: 0
            }
        );
        assert_short!(
            action_objects,
            FlatDecisionErrorV2::InsufficientActionObjectCapacity {
                required: 1,
                available: 0
            }
        );
    }
}

#[cfg(test)]
mod v2_tests {
    use super::*;
    use crate::flat_policy_v1::{
        flat_action_ref_projection_role_id_v1, FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V1,
        FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V1,
    };
    use crate::rl_session::{
        FastActorResponseV1, FlatActionDecisionSliceErrorV1, CANONICAL_BURN_DECK_ID,
        FLAT_ACTION_CANDIDATE_COMMITMENT_VERSION_V2, FLAT_ACTION_CARD_TOKEN_MAPPING_VERSION_V2,
        FLAT_ACTION_DECISION_SLICE_VERSION_V2,
    };
    use sha2::{Digest, Sha512};

    fn expected(session: &FastActorSessionV1) -> FastActorDecisionV1 {
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("expected live V2 decision");
        };
        expected
    }

    fn v2_session(episode_id: u64) -> FastActorSessionV1 {
        FastActorSessionV1::reset_with_decks_and_limits_flat_action_v2(
            episode_id,
            0x5eed,
            128,
            16_384,
            [
                CANONICAL_BURN_DECK_ID.to_string(),
                CANONICAL_BURN_DECK_ID.to_string(),
            ],
        )
        .unwrap()
    }

    fn combat_encoder(
        observation: &ObservationV5,
    ) -> Result<FlatDecisionEncoderV2, FlatDecisionErrorV2> {
        let mut encoder = FlatDecisionEncoderV2::default();
        encoder.build_globals(observation)?;
        encoder.register_objects(observation)?;
        encoder.build_relations(observation)?;
        encoder.validate_cached_tables()?;
        Ok(encoder)
    }

    fn attacker_orders(encoder: &FlatDecisionEncoderV2) -> Vec<Option<u32>> {
        let view = FlatScoringDecisionViewV2::new(
            &encoder.globals,
            &encoder.objects,
            &encoder.relations,
            &encoder.object_subtypes,
            &encoder.ability_uses,
            &encoder.goads,
            &encoder.completed_dungeons,
            &encoder.effect_subtype_changes,
            &encoder.context_path_elements,
            &encoder.scorer_actions,
            &encoder.scorer_action_refs,
        );
        view.relations()
            .iter()
            .filter_map(|relation| match (relation.role, relation.payload) {
                (
                    FlatRelationRoleV2::CombatAttacker,
                    FlatRelationPayloadV2::CombatAttacker { blocked_order },
                ) => Some(blocked_order),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn action_ref_role_crosswalk_exactly_reuses_the_v1_authority() {
        const EXPECTED: [u8; 8] = [0, 1, 2, 3, 4, 5, 6, 9];
        const ROLES: [FlatActionRefRoleV1; 8] = [
            FlatActionRefRoleV1::Source,
            FlatActionRefRoleV1::Candidate,
            FlatActionRefRoleV1::Card,
            FlatActionRefRoleV1::Attacker,
            FlatActionRefRoleV1::Blocker,
            FlatActionRefRoleV1::TargetObject,
            FlatActionRefRoleV1::Cards,
            FlatActionRefRoleV1::PendingSources,
        ];

        assert_eq!(FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2, EXPECTED);
        assert_eq!(FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V1, EXPECTED);
        assert_eq!(
            FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V2,
            FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V1
        );
        for (index, role) in ROLES.into_iter().enumerate() {
            assert_eq!(flat_action_ref_projection_role_id_v2(role), EXPECTED[index]);
            assert_eq!(
                flat_action_ref_projection_role_id_v2(role),
                flat_action_ref_projection_role_id_v1(role)
            );
        }
    }

    #[test]
    fn blocked_order_distinguishes_absent_present_empty_and_mapping_permutations() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../../data/flat_policy_v2/goldens_v2.json"))
                .unwrap();
        let expected_orders = |name: &str| {
            golden["blocked_order_by_ordered_attacker"][name]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_u64().map(|order| u32::try_from(order).unwrap()))
                .collect::<Vec<_>>()
        };
        let session = v2_session(92_001);
        let mut observation = session
            .flat_policy_observation_v2(expected(&session))
            .unwrap();
        let first = observation.own_hand[0].stable.clone();
        let second = observation.own_hand[1].stable.clone();
        observation.projection.surface.combat.ordered_attackers =
            vec![first.clone(), second.clone()];

        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers = Vec::new();
        assert_eq!(
            attacker_orders(&combat_encoder(&observation).unwrap()),
            vec![None, None]
        );

        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers = vec![(first.clone(), Vec::new())];
        assert_eq!(
            attacker_orders(&combat_encoder(&observation).unwrap()),
            expected_orders("absent")
        );

        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers =
            vec![(first.clone(), Vec::new()), (second.clone(), Vec::new())];
        let forward = attacker_orders(&combat_encoder(&observation).unwrap());
        assert_eq!(forward, expected_orders("present_empty_forward"));

        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers =
            vec![(second.clone(), Vec::new()), (first.clone(), Vec::new())];
        let reverse = attacker_orders(&combat_encoder(&observation).unwrap());
        assert_eq!(reverse, expected_orders("present_empty_reverse"));
        assert_ne!(forward, reverse);

        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers =
            vec![(first.clone(), Vec::new()), (first.clone(), Vec::new())];
        assert!(matches!(
            combat_encoder(&observation),
            Err(FlatDecisionErrorV2::InconsistentReference)
        ));
    }

    #[test]
    fn blocked_order_validation_rejects_duplicate_and_gapped_orders() {
        let session = v2_session(92_002);
        let mut observation = session
            .flat_policy_observation_v2(expected(&session))
            .unwrap();
        let first = observation.own_hand[0].stable.clone();
        let second = observation.own_hand[1].stable.clone();
        observation.projection.surface.combat.ordered_attackers =
            vec![first.clone(), second.clone()];
        observation
            .projection
            .surface
            .combat
            .attacker_to_ordered_blockers = vec![(first, Vec::new()), (second, Vec::new())];

        let mut duplicate = combat_encoder(&observation).unwrap();
        for relation in &mut duplicate.relations {
            if let FlatRelationPayloadV2::CombatAttacker { blocked_order } = &mut relation.payload {
                *blocked_order = Some(0);
            }
        }
        assert_eq!(
            duplicate.validate_cached_tables(),
            Err(FlatDecisionErrorV2::InconsistentReference)
        );

        let mut gap = combat_encoder(&observation).unwrap();
        let mut seen = 0;
        for relation in &mut gap.relations {
            if let FlatRelationPayloadV2::CombatAttacker { blocked_order } = &mut relation.payload {
                *blocked_order = Some(if seen == 0 { 0 } else { 2 });
                seen += 1;
            }
        }
        assert_eq!(
            gap.validate_cached_tables(),
            Err(FlatDecisionErrorV2::InconsistentReference)
        );
    }

    #[test]
    fn known_hand_set_order_matches_python_canonical_json_order() {
        let session = v2_session(92_005);
        let mut observation = session
            .flat_policy_observation_v2(expected(&session))
            .unwrap();
        let actor = observation.acting_player;
        let owner = opponent(actor);
        let mut lexical_first = observation.own_hand[0].clone();
        lexical_first.stable.arena_id = 900_010;
        lexical_first.stable.card_db_id = 10;
        lexical_first.stable.owner = owner;
        lexical_first.stable.controller = owner;
        lexical_first.stable.zone = Zone::Hand;
        let mut lexical_second = observation.own_hand[1].clone();
        lexical_second.stable.arena_id = 900_002;
        lexical_second.stable.card_db_id = 2;
        lexical_second.stable.owner = owner;
        lexical_second.stable.controller = owner;
        lexical_second.stable.zone = Zone::Hand;
        observation.known_hand_cards[seat_index(owner)] =
            vec![lexical_second.clone(), lexical_first.clone()];

        let forward = combat_encoder(&observation).unwrap();
        let known_tokens: Vec<_> = forward
            .objects
            .iter()
            .filter(|object| object.group == FlatObjectGroupV2::KnownOpponentHand)
            .map(|object| object.card_token)
            .collect();
        // Python's set-like normalization sorts the compact JSON strings, so
        // decimal "10" precedes decimal "2" rather than sorting numerically.
        assert_eq!(known_tokens, vec![11, 3]);

        observation.known_hand_cards[seat_index(owner)] = vec![lexical_first, lexical_second];
        let reverse = combat_encoder(&observation).unwrap();
        assert_eq!(forward.objects, reverse.objects);
        assert_eq!(forward.relations, reverse.relations);
    }

    fn golden_string<'a>(value: &'a serde_json::Value, field: &str) -> &'a str {
        value
            .get(field)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_else(|| panic!("V2 golden field {field:?} must be a string"))
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn rust_recomputes_python_authority_red_pair_sha512_words_and_f32_bits() {
        let golden: serde_json::Value =
            serde_json::from_str(include_str!("../../data/flat_policy_v2/goldens_v2.json"))
                .unwrap();
        let full_cases = golden.get("full_observation_cases").unwrap();
        let model_cases = golden.get("model_canonical_cases").unwrap();
        let absent_full = golden_string(full_cases, "absent");
        let left_full = golden_string(full_cases, "present_empty_forward");
        let right_full = golden_string(full_cases, "present_empty_reverse");
        let absent = golden_string(model_cases, "absent");
        let left = golden_string(model_cases, "present_empty_forward");
        let right = golden_string(model_cases, "present_empty_reverse");
        assert_ne!(absent.as_bytes(), left.as_bytes());
        assert_ne!(left.as_bytes(), right.as_bytes());

        for payload in [absent_full, left_full, right_full, absent, left, right] {
            let parsed: serde_json::Value = serde_json::from_str(payload).unwrap();
            assert_eq!(serde_json::to_string(&parsed).unwrap(), payload);
        }
        let absent_mapping = serde_json::from_str::<serde_json::Value>(absent_full).unwrap();
        let mut left_observation = serde_json::from_str::<serde_json::Value>(left_full).unwrap();
        let mut right_observation = serde_json::from_str::<serde_json::Value>(right_full).unwrap();
        assert_eq!(left_observation["schema_version"].as_u64(), Some(5));
        assert!(left_observation["projection"].is_object());
        assert!(left_observation["own_hand"].is_array());
        assert!(left_observation["known_library_cards"].is_array());
        assert!(left_observation["known_hand_cards"].is_array());
        assert_eq!(
            absent_mapping["projection"]["combat"]["attacker_to_ordered_blockers"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            left_observation["projection"]["combat"]["attacker_to_ordered_blockers"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        left_observation["projection"]["combat"]["attacker_to_ordered_blockers"] =
            serde_json::Value::String("<red-pair-field>".to_string());
        right_observation["projection"]["combat"]["attacker_to_ordered_blockers"] =
            serde_json::Value::String("<red-pair-field>".to_string());
        assert_eq!(left_observation, right_observation);

        let red_pair = golden.get("red_pair").unwrap();
        for (side, payload) in [("left", left), ("right", right)] {
            let expected = red_pair.get(side).unwrap();
            let expected_blocks = expected["sha512_blocks_hex"].as_array().unwrap();
            let expected_words = expected["u32_words"].as_array().unwrap();
            let expected_f32_bits = expected["f32_bits_hex"].as_array().unwrap();
            assert_eq!(expected_blocks.len(), 6);
            assert_eq!(expected_words.len(), 96);
            assert_eq!(expected_f32_bits.len(), 96);

            let mut word_index = 0;
            for counter in 0_u32..6 {
                let mut hasher = Sha512::new();
                hasher.update(b"observation-state");
                hasher.update(counter.to_le_bytes());
                hasher.update(payload.as_bytes());
                let block = hasher.finalize();
                assert_eq!(
                    hex(&block),
                    expected_blocks[usize::try_from(counter).unwrap()]
                        .as_str()
                        .unwrap()
                );
                for chunk in block.chunks_exact(4) {
                    let word = u32::from_le_bytes(chunk.try_into().unwrap());
                    assert_eq!(expected_words[word_index].as_u64(), Some(u64::from(word)));
                    let feature = ((f64::from(word) / f64::from(u32::MAX)) * 2.0 - 1.0) as f32;
                    assert_eq!(
                        format!("{:08x}", feature.to_bits()),
                        expected_f32_bits[word_index].as_str().unwrap()
                    );
                    word_index += 1;
                }
            }
            assert_eq!(word_index, 96);
        }

        let boundary = golden.get("card_token_boundary").unwrap();
        assert_eq!(boundary["u16_minus_one_card_db_id"].as_u64(), Some(65_534));
        assert_eq!(boundary["u16_minus_one_v2_token"].as_u64(), Some(65_535));
        assert_eq!(boundary["u16_max_card_db_id"].as_u64(), Some(65_535));
        assert_eq!(boundary["u16_max_v2_token"].as_u64(), Some(65_536));
        assert_eq!(card_token(u16::MAX), 65_536);
    }

    fn one_action_encoder(card_token: u32) -> FlatDecisionEncoderV2 {
        FlatDecisionEncoderV2 {
            objects: vec![FlatObjectCoreV2 {
                card_token,
                group: FlatObjectGroupV2::SelfHand,
                source_kind: FlatObjectSourceKindV2::Card,
                visible_ordinal: 0,
                ..FlatObjectCoreV2::default()
            }],
            object_keys: vec![Some(PrivateObjectKeyV2 {
                arena_id: 1,
                zone_change_count: 0,
                card_token,
                owner: FlatRelativePlayerV2::SelfPlayer,
                controller: FlatRelativePlayerV2::SelfPlayer,
                zone: FlatZoneV2::Hand,
                historical_kind: 0,
            })],
            actions: vec![FlatActionCoreV1 {
                ref_len: 1,
                ..FlatActionCoreV1::default()
            }],
            action_refs: vec![FlatActionRefV2 {
                action_index: 0,
                role: FlatActionRefRoleV1::Source,
                order_index: 0,
                associated_order: 0,
                card_token,
                object_index: 0,
            }],
            action_objects: vec![FlatActionObjectV2 {
                card_token,
                group: FlatActionObjectGroupV1::SelfHand,
                actor_visible_ordinal: 0,
                owner_relative: FlatRelativePlayerV2::SelfPlayer as u8,
                controller_relative: FlatRelativePlayerV2::SelfPlayer as u8,
                zone: FlatZoneV2::Hand as u8,
                zone_change_count: 0,
            }],
            ..FlatDecisionEncoderV2::default()
        }
    }

    #[test]
    fn scorer_action_ref_preserves_token_65536_and_rejects_padding_or_overflow() {
        let mut max = one_action_encoder(65_536);
        max.validate_cached_tables().unwrap();
        assert_eq!(max.scorer_action_refs[0].card_token, 65_536);

        for invalid in [0, 65_537] {
            let mut encoder = one_action_encoder(invalid);
            assert_eq!(
                encoder.validate_cached_tables(),
                Err(FlatDecisionErrorV2::InvalidReference)
            );
            assert!(encoder.scorer_action_refs.is_empty());
        }
    }

    #[test]
    fn explicit_v2_decision_binding_and_owned_tables_are_complete() {
        let session = v2_session(92_003);
        let expected_decision = expected(&session);
        let mut encoder = FlatDecisionEncoderV2::default();
        let mut objects = Vec::new();
        let mut relations = Vec::new();
        let mut object_subtypes = Vec::new();
        let mut ability_uses = Vec::new();
        let mut goads = Vec::new();
        let mut completed_dungeons = Vec::new();
        let mut effect_subtype_changes = Vec::new();
        let mut context_path_elements = Vec::new();
        let mut actions = Vec::new();
        let mut action_refs = Vec::new();
        let decision = session
            .encode_current_flat_scoring_decision_owned_v2(
                expected_decision,
                &mut encoder,
                &mut FlatScoringOwnedBuffersV2 {
                    objects: &mut objects,
                    relations: &mut relations,
                    object_subtypes: &mut object_subtypes,
                    ability_uses: &mut ability_uses,
                    goads: &mut goads,
                    completed_dungeons: &mut completed_dungeons,
                    effect_subtype_changes: &mut effect_subtype_changes,
                    context_path_elements: &mut context_path_elements,
                    actions: &mut actions,
                    action_refs: &mut action_refs,
                },
            )
            .unwrap();
        assert_eq!(
            decision.binding.action_binding.slice_version,
            FLAT_ACTION_DECISION_SLICE_VERSION_V2
        );
        assert_eq!(
            decision.binding.action_binding.card_token_mapping_version,
            FLAT_ACTION_CARD_TOKEN_MAPPING_VERSION_V2
        );
        assert_eq!(
            decision.binding.action_binding.candidate_commitment_version,
            FLAT_ACTION_CANDIDATE_COMMITMENT_VERSION_V2
        );
        assert_eq!(decision.binding.typed_layout_version, 2);
        assert_eq!(decision.binding.feature_inventory_version, 2);
        assert_eq!(decision.active_object_count as usize, objects.len());
        assert_eq!(decision.active_relation_count as usize, relations.len());
        assert_eq!(decision.active_action_count as usize, actions.len());
        assert_eq!(decision.active_action_ref_count as usize, action_refs.len());
        assert!(action_refs
            .iter()
            .all(|reference| (1..=65_536).contains(&reference.card_token)));

        let view = FlatScoringDecisionViewV2::new(
            &decision.globals,
            &objects,
            &relations,
            &object_subtypes,
            &ability_uses,
            &goads,
            &completed_dungeons,
            &effect_subtype_changes,
            &context_path_elements,
            &actions,
            &action_refs,
        );
        assert_eq!(
            view.actions().len(),
            expected_decision.legal_action_count as usize
        );
        assert_eq!(view.action_refs(), action_refs);

        let v1_session = FastActorSessionV1::reset_with_limits(92_004, 0x5eed, 128, 16_384);
        let mut v2_encoder = FlatDecisionEncoderV2::default();
        let mut empty_actions = [];
        let mut empty_refs = [];
        let mut empty_objects = [];
        assert_eq!(
            v1_session.encode_current_flat_decision_v2(
                expected(&v1_session),
                &mut v2_encoder,
                &mut FlatDecisionBuffersV2 {
                    objects: &mut [],
                    relations: &mut [],
                    object_subtypes: &mut [],
                    ability_uses: &mut [],
                    goads: &mut [],
                    completed_dungeons: &mut [],
                    effect_subtype_changes: &mut [],
                    context_path_elements: &mut [],
                    actions: &mut empty_actions,
                    action_refs: &mut empty_refs,
                    action_objects: &mut empty_objects,
                },
            ),
            Err(FlatDecisionErrorV2::Action(
                FlatActionDecisionSliceErrorV1::CorruptCurrentBinding
            ))
        );
    }
}
