//! An immediate linked-Aura return borrows the genuine operation which caused
//! departure. Only the checkpoint at the owner choice is published. Resuming
//! deterministically reruns that operation with the already confirmed answers;
//! speculative tails are never installed in the game or its committed journal.
use crate::effect::EffectObjectBinding;
use crate::engine::{Action, Decision};
use crate::eternal_pauper_pf1c_v1::{HallowChoiceV1, HallowPreventionV1};
use crate::eternal_sideboard_s1b_v1::meddling_mage_entry::{self as mage_entry, show_and_tell};
use crate::event::{CommittedEvent, ProposedEvent};
use crate::ids::PlayerId;
use crate::linked_aura_return_v1::HostChoiceV1;
use crate::state::{GameState, Target, Zone};
#[allow(unused_imports)] // Some deferring sites are feature-gated.
use crate::step_bound_v1::DeferCrossingV1 as _;
use crate::step_bound_v1::StopV1;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::hash::{Hash, Hasher};

mod hallow_replay;
mod printed_mox;
pub(crate) use hallow_replay::{
    legacy_damage_order_v1, legacy_hallow_only_v1, legacy_sphere_order_v1,
    soul_scar_damage_order_v1,
};
pub(crate) use printed_mox::paid as printed_mox_paid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum OperationV1 {
    Step(Action),
    Advance,
    Event(ProposedEvent),
    Batch(Vec<ProposedEvent>),
    Commit(ProposedEvent),
    /// [`Self::Commit`] of a permanent that leaves in a simultaneous group, when
    /// an earlier member has changed whether it has its printed abilities. The
    /// answer from before the group moved counts (603.10a).
    CommitLookingBackV1 {
        event: ProposedEvent,
        abilities_removed_before: bool,
    },
    Effect {
        op: crate::effect::EffectOp,
        ctx: Box<crate::effect::ExecCtx>,
    },
    CopyTokenV36 {
        source: crate::state::AbilitySourceContractV4,
        controller: crate::ids::PlayerId,
    },
    DrakeCombatBatchV1 {
        events: Vec<ProposedEvent>,
        legacy_normal_after: bool,
    },
    DrakeCounterStackV1 {
        stack_item_id: crate::ids::StackItemId,
    },
    CopyTokenKinshipV1 {
        source: crate::state::AbilitySourceContractV4,
        controller: crate::ids::PlayerId,
    },
}

impl Hash for OperationV1 {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        serde_json::to_vec(self)
            .expect("typed linked operation serializes")
            .hash(hasher);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerV1 {
    pub choice: HostChoiceV1,
    pub host: EffectObjectBinding,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckpointV1 {
    pub original: Box<GameState>,
    pub operation: OperationV1,
    pub answers: Vec<AnswerV1>,
    pub choice: HostChoiceV1,
    pub capture_history_index: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GeneralAnswerV36 {
    Host(AnswerV1),
    Color {
        choice: Box<crate::heraldic_banner_v1::ChoiceV1>,
        color: crate::mana::ManaColor,
    },
    TokenEquipmentV48 {
        choice: Box<crate::season_token_attachment_v48::ChoiceV48>,
        selected: EffectObjectBinding,
    },
    FakeAuraV50 {
        choice: Box<crate::fake_your_own_death_v50::return_aura::ChoiceV50>,
        selected: EffectObjectBinding,
    },
    KinshipV1 {
        choice: Box<crate::banner_of_kinship_v1::entry::ChoiceV1>,
        chosen: crate::creature_types_v60::CreatureTypeV60,
    },
    MeddlingMageV1 {
        choice: Box<mage_entry::ChoiceV1>,
        group: Option<u16>,
        index: u16,
    },
    ReanimateMetamorphV1 {
        choice: Box<mage_entry::NoncastCopyChoiceV1>,
        copied: Option<crate::state::AbilitySourceContractV4>,
    },
    VialMetamorphV1 {
        choice: Box<mage_entry::NoncastCopyChoiceV1>,
        copied: Option<crate::state::AbilitySourceContractV4>,
    },
    ShowAndTellV1 {
        choice: Box<show_and_tell::ChoiceV1>,
        selected: Option<crate::state::AbilitySourceContractV4>,
    },
    HallowV1 {
        choice: Box<HallowChoiceV1>,
        prevention: HallowPreventionV1,
    },
    CopyEntryOptionV1 {
        choice: Box<crate::copy_entry_v1::Requirement>,
        index: u16,
    },
    #[cfg(feature = "popular-202612-fixtures")]
    ExileOrderV1 {
        choice: Box<crate::event::popular_exile_v1::ChoiceV1>,
        index: u16,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum GeneralChoiceV36 {
    Host {
        choice: HostChoiceV1,
        capture: u64,
    },
    Color {
        choice: Box<crate::heraldic_banner_v1::ChoiceV1>,
        capture: u32,
    },
    TokenEquipmentV48 {
        choice: Box<crate::season_token_attachment_v48::ChoiceV48>,
        input: u64,
    },
    FakeAuraV50 {
        choice: Box<crate::fake_your_own_death_v50::return_aura::ChoiceV50>,
        input: u64,
    },
    KinshipV1 {
        choice: Box<crate::banner_of_kinship_v1::entry::ChoiceV1>,
        capture: u32,
    },
    MeddlingMageV1 {
        choice: Box<mage_entry::ChoiceV1>,
        group: Option<u16>,
    },
    ReanimateMetamorphV1 {
        choice: Box<mage_entry::NoncastCopyChoiceV1>,
        original_sha256: String,
    },
    VialMetamorphV1 {
        choice: Box<mage_entry::NoncastCopyChoiceV1>,
        original_sha256: String,
    },
    ShowAndTellV1 {
        choice: Box<show_and_tell::ChoiceV1>,
        original_sha256: String,
    },
    HallowV1 {
        choice: Box<crate::eternal_pauper_pf1c_v1::HallowChoiceV1>,
    },
    CopyEntryOptionV1 {
        choice: Box<crate::copy_entry_v1::Requirement>,
        original_sha256: String,
    },
    #[cfg(feature = "popular-202612-fixtures")]
    ExileOrderV1 {
        choice: Box<crate::event::popular_exile_v1::ChoiceV1>,
        original_sha256: Option<String>,
    },
}

impl GeneralChoiceV36 {
    // These decisions borrow the operation checkpoint directly, before
    // any entry journal is required. The digest binds the complete origin.
    fn replay_origin(&self) -> Option<&str> {
        match self {
            Self::ReanimateMetamorphV1 {
                original_sha256, ..
            }
            | Self::CopyEntryOptionV1 {
                original_sha256, ..
            }
            | Self::VialMetamorphV1 {
                original_sha256, ..
            }
            | Self::ShowAndTellV1 {
                original_sha256, ..
            } => Some(original_sha256),
            #[cfg(feature = "popular-202612-fixtures")]
            Self::ExileOrderV1 {
                original_sha256, ..
            } => original_sha256.as_deref(),
            _ => None,
        }
    }
}

/// Hallow borrows the existing operation replay without opting into any
/// entry-card consumer or changing the public target-selection vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HallowCheckpointV1 {
    /// Keep #866's Circle/global frontier through every answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub circle_global_order: bool,
    /// New operations retain their replacement rules across every answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub expanded_damage_order: bool,
    pub original: Box<GameState>,
    pub operation: OperationV1,
    pub answers: Vec<GeneralAnswerV36>,
    pub choice: Box<crate::eternal_pauper_pf1c_v1::HallowChoiceV1>,
    pub used_banner: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeneralCheckpointV36 {
    pub original: Box<GameState>,
    pub operation: OperationV1,
    pub answers: Vec<GeneralAnswerV36>,
    pub choice: GeneralChoiceV36,
    pub operation_history_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) genesis_current_slots_v69: Option<genesis_current_slots_v69::InputV69>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ColorPlanV36 {
    choice: crate::heraldic_banner_v1::ChoiceV1,
    capture: u32,
    color: Option<crate::mana::ManaColor>,
    answer: Option<u32>,
    committed: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KinshipPlanV1 {
    choice: crate::banner_of_kinship_v1::entry::ChoiceV1,
    capture: u32,
    chosen: Option<crate::creature_types_v60::CreatureTypeV60>,
    count: Option<i32>,
    answer: Option<u32>,
    entered: Option<crate::state::ObjectLinkV4>,
    committed: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct MagePlanV1 {
    choice: mage_entry::ChoiceV1,
    named: Option<(u32, mage_entry::NameV1)>,
    committed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CopyResolutionV1 {
    ctx: crate::effect::ExecCtx,
    item: crate::state::StackItem,
    from: Zone,
}

/// GameState never restores runtime ownership, and other modules cannot
/// construct it. Opaque input borrowing is confined to local family verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct RunnerV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    hallow_batch: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kinship_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    kinship_plans: Vec<KinshipPlanV1>,
    original_stack: Vec<crate::state::StackItem>,
    original_history_len: usize,
    batch_depth: usize,
    deferred_departures: Vec<(crate::ids::ObjectId, u32)>,
    answers: Vec<GeneralAnswerV36>,
    cursor: usize,
    checkpoint: Option<(Box<GameState>, GeneralChoiceV36)>,
    operation: OperationV1,
    original_sha256: String,
    banner_start: Option<u32>,
    color_plans: Vec<ColorPlanV36>,
    used_banner: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_world_v48: Option<Box<GameState>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attachment_input_v48: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original_world_v50: Option<Box<GameState>>,
    #[serde(skip)]
    active_fake_aura_entry_v50: Option<crate::fake_your_own_death_v50::return_aura::EntryLoanV50>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mage_start: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mage_plans: Vec<MagePlanV1>,
    // Panda and end-turn replay borrows serialize this runner, so these
    // fields round-trip. Their defaults write no bytes, which keeps every
    // earlier borrow's bytes and hash unchanged.
    #[serde(
        default = "printed_mage_names_v2",
        skip_serializing_if = "is_printed_mage_names_v2"
    )]
    mage_names_v2: bool,
    /// [`owned_only_for_a_held_mage`]: Mox Diamond asks after entry, as it does
    /// without an owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mox_after_entry: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    metamorph_mage_copies: Vec<mage_entry::MetamorphCopyV1>,
    #[cfg(feature = "popular-202612-fixtures")]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    creature_entries: Vec<crate::copy_entry_v1::CreatureEntryPlanV1>,
    #[serde(skip)]
    copy_resolution: Option<Box<CopyResolutionV1>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    show_and_tell_entries: Vec<(
        crate::state::AbilitySourceContractV4,
        crate::event::ZoneChangeProposed,
    )>,
    /// Payments made in this operation whose records say that a permanent was
    /// face down. The world gets those marks once, when the operation is over
    /// ([`hold_face_down_payments`]). Never saved, and empty in every borrowed
    /// copy of the runner.
    #[serde(skip)]
    held_face_down_payments: Vec<crate::engine::HeldFaceDownPaymentsV1>,
}

/// New runners name printed faces unless an answer keeps the legacy list.
fn printed_mage_names_v2() -> bool {
    true
}

fn is_printed_mage_names_v2(names_v2: &bool) -> bool {
    *names_v2
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StateV1 {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_hallow_v1: Option<Box<HallowCheckpointV1>>,
    pub pending: Option<Box<CheckpointV1>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_kinship_v1: Option<Box<crate::banner_of_kinship_v1::entry::CheckpointV1>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_general_v36: Option<Box<GeneralCheckpointV36>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_token_attachment_v48:
        Option<Box<crate::season_token_attachment_v48::CheckpointV48>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_fake_aura_v50:
        Option<Box<crate::fake_your_own_death_v50::return_aura::CheckpointV50>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_meddling_mage_v1: Option<Box<mage_entry::CheckpointV1>>,
    /// The damage frontier remains the same if an operation suspends under a different owner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    damage_order: Option<hallow_replay::Order>,
    #[serde(skip)]
    runtime: Option<Box<RunnerV1>>,
}
impl StateV1 {
    pub fn is_empty(&self) -> bool {
        self.damage_order.is_none()
            && self.pending_hallow_v1.is_none()
            && self.pending_kinship_v1.is_none()
            && self.pending.is_none()
            && self.pending_general_v36.is_none()
            && self.pending_token_attachment_v48.is_none()
            && self.pending_fake_aura_v50.is_none()
            && self.pending_meddling_mage_v1.is_none()
    }
}
impl Hash for StateV1 {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        if let Some(pending) = &self.pending_hallow_v1 {
            "hallow-prevention-operation/v1".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned Hallow checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending_fake_aura_v50 {
            "fake-aura-return/v50".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned Fake Aura checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending_token_attachment_v48 {
            "season-token-attachment/v48".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned token checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending {
            "linked-aura-operation/v1".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending_general_v36 {
            "banner-entry-operation/v36".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned Banner checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending_kinship_v1 {
            "kinship-entry-operation/v1".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned Kinship checkpoint serializes")
                .hash(hasher);
        }
        if let Some(pending) = &self.pending_meddling_mage_v1 {
            "meddling-mage-entry/v1".hash(hasher);
            serde_json::to_vec(pending)
                .expect("owned Mage checkpoint serializes")
                .hash(hasher);
        }
        if let Some(order) = self.damage_order {
            "linked-aura-damage-order/v1".hash(hasher);
            order.hash(hasher);
        }
    }
}

pub(crate) fn locally_owned(state: &GameState) -> bool {
    state.engine.linked_aura_operation_v1.runtime.is_some()
}

pub(crate) fn clear_runtime_for_graveyard_checkpoint(state: &mut GameState) {
    state.engine.linked_aura_operation_v1.runtime = None;
}

/// Keeps `held` until the operation that runs `state` is over.
///
/// Such an operation can stop at a question. Its save then has the world of
/// that moment, and loading it runs the operation again and compares the two
/// worlds. So a mark that an earlier version didn't write must not be in the
/// world before the operation is over (#1622).
pub(crate) fn hold_face_down_payments(
    state: &mut GameState,
    held: crate::engine::HeldFaceDownPaymentsV1,
) {
    if let Some(runner) = &mut state.engine.linked_aura_operation_v1.runtime {
        runner.held_face_down_payments.push(held);
    }
}

/// The running operation as a journal keeps it. What it still holds back is no
/// part of that: it isn't saved, so the journal would differ from itself after
/// saving and loading.
fn borrowed_runner(state: &GameState) -> Option<Box<RunnerV1>> {
    let mut runner = state.engine.linked_aura_operation_v1.runtime.clone();
    if let Some(runner) = &mut runner {
        runner.held_face_down_payments.clear();
    }
    runner
}

/// Borrow the existing enclosing operation of a published entry checkpoint.
pub(crate) fn pending_original_operation(state: &GameState) -> Option<(&GameState, &OperationV1)> {
    if let Some(pending) = &state.engine.linked_aura_operation_v1.pending_hallow_v1 {
        return Some((&pending.original, &pending.operation));
    }
    if let Some(pending) = &state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
    {
        return Some((&pending.original, &pending.operation));
    }
    if let Some(p) = &state.engine.linked_aura_operation_v1.pending_kinship_v1 {
        return Some((&p.original, &p.operation));
    }
    if let Some(pending) = crate::fake_your_own_death_v50::return_aura::pending(state) {
        return Some((&pending.original, &pending.operation));
    }
    if let Some(pending) = crate::season_token_attachment_v48::pending(state) {
        return Some((&pending.original, &pending.operation));
    }
    if let Some(pending) = &state.engine.linked_aura_operation_v1.pending_general_v36 {
        return Some((&pending.original, &pending.operation));
    }
    state
        .engine
        .linked_aura_operation_v1
        .pending
        .as_ref()
        .map(|pending| (pending.original.as_ref(), &pending.operation))
}

/// Only the new end-turn borrow compares the same original-world framing.
pub(crate) fn origin_digest_matches_for_end_turn_v1(recorded: &str, state: &GameState) -> bool {
    origin_digest_matches(recorded, state)
}

/// An opaque input for speculative Panda verification. It cannot install a
/// runtime in a restored game; the only installer below borrows a local replay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PandaReplayBorrowV1 {
    runner: Option<Box<RunnerV1>>,
}
impl Hash for PandaReplayBorrowV1 {
    fn hash<H: Hasher>(&self, hasher: &mut H) {
        serde_json::to_vec(self)
            .expect("Panda replay input serializes")
            .hash(hasher);
    }
}
pub(crate) fn capture_panda_replay_borrow_v1(state: &GameState) -> PandaReplayBorrowV1 {
    PandaReplayBorrowV1 {
        runner: borrowed_runner(state),
    }
}

/// Opaque data from the actual enclosing operation, usable only in a
/// disposable end-turn journal replay. It never restores a world's runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EndTurnReplayBorrowV1 {
    runner: Option<Box<RunnerV1>>,
}
impl Hash for EndTurnReplayBorrowV1 {
    fn hash<H: Hasher>(&self, h: &mut H) {
        serde_json::to_vec(self)
            .expect("native end-turn replay input serializes")
            .hash(h);
    }
}
pub(crate) fn capture_end_turn_replay_borrow_v1(state: &GameState) -> EndTurnReplayBorrowV1 {
    EndTurnReplayBorrowV1 {
        runner: borrowed_runner(state),
    }
}
pub(crate) fn with_end_turn_replay_borrow_v1<T>(
    replay: &mut GameState,
    input: &EndTurnReplayBorrowV1,
    expected_operation: &OperationV1,
    run: impl FnOnce(&mut GameState) -> Result<T, String>,
) -> Result<T, String> {
    if locally_owned(replay) || has_pending(replay) {
        return Err("end-turn verification cannot acquire an actual public checkpoint".into());
    }
    if let Some(runner) = &input.runner {
        if &runner.operation != expected_operation
            || runner.checkpoint.is_some()
            || runner.batch_depth != 0
            || !runner.deferred_departures.is_empty()
            || runner.active_fake_aura_entry_v50.is_some()
        {
            return Err("end-turn replay changed its enclosing native operation".into());
        }
        crate::engine::time_stop_v1::validate_enclosing_input(
            replay,
            &runner.original_stack,
            runner.original_history_len,
            &runner.original_sha256,
        )?;
    }
    replay.engine.linked_aura_operation_v1.runtime = input.runner.clone();
    let result = run(replay);
    // Even an error cannot export the replay's synchronous owner.
    replay.engine.linked_aura_operation_v1.runtime = None;
    result
}
/// Ordinary V49 keeps its frozen world payload and old non-Drake bytes.
/// Only an actual synchronous Drake-owning operation needs this sidecar data.
/// The opaque value can be borrowed only by the existing local replay helper.
pub(crate) fn capture_conqueror_drake_replay_borrow_v49(
    state: &GameState,
) -> Option<PandaReplayBorrowV1> {
    (crate::drake_hatcher_v1::custody::relevant(state) && locally_owned(state))
        .then(|| capture_panda_replay_borrow_v1(state))
}
/// The actual enclosing Runner of a V49 gain outside Drake custody. Custody
/// records it only where a Runner-less replay of the gain differs from the
/// real gain, so every other gain keeps its old bytes.
pub(crate) fn capture_conqueror_runner_borrow_v49(
    state: &GameState,
) -> Option<PandaReplayBorrowV1> {
    locally_owned(state).then(|| capture_panda_replay_borrow_v1(state))
}
/// Borrows a recorded non-Drake V49 Runner for a disposable gain replay.
/// Unlike the Panda helper it requires a Runner and binds it to the genuine
/// enclosing Advance of the Conqueror resolution: an Advance without a
/// checkpoint whose saved stack holds the resolving row exactly once, and
/// which began after the row's publication (`published`) and no later than
/// the saved resolution input (`resolution`). The Advance's own start world
/// is not saved in the V49 journals (it runs its checks, refresh and
/// state-based actions before the resolution), so its origin digest can be
/// checked only for form.
pub(crate) fn with_conqueror_runner_borrow_v49(
    replay: &mut GameState,
    original_item: &crate::state::StackItem,
    published: u64,
    resolution: u64,
    input: &PandaReplayBorrowV1,
    run: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<(), String> {
    if locally_owned(replay) || has_pending(replay) {
        return Err("Conqueror verification cannot acquire a public operation checkpoint".into());
    }
    let runner = input
        .runner
        .as_ref()
        .ok_or("Conqueror gain replay borrow lost its Runner")?;
    if runner.operation != OperationV1::Advance || runner.checkpoint.is_some() {
        return Err("Conqueror gain replay Runner is not a plain Advance".into());
    }
    if runner
        .original_stack
        .iter()
        .filter(|item| item.v4.stack_item_id == original_item.v4.stack_item_id)
        .count()
        != 1
        || !runner
            .original_stack
            .iter()
            .any(|item| item == original_item)
    {
        return Err("Conqueror gain replay Runner lost the resolving row".into());
    }
    let start = u64::try_from(runner.original_history_len)
        .map_err(|_| "Conqueror gain replay Runner start exceeds u64")?;
    if start <= published || start > resolution {
        return Err("Conqueror gain replay Runner began outside its resolution".into());
    }
    if !origin_digest_well_formed(&runner.original_sha256) {
        return Err("Conqueror gain replay Runner lost its origin digest".into());
    }
    replay.engine.linked_aura_operation_v1.runtime = input.runner.clone();
    let result = run(replay);
    // The borrowed runner never escapes into an actual/restored game.
    replay.engine.linked_aura_operation_v1.runtime = None;
    result
}

pub(crate) fn with_panda_replay_borrow_v1(
    replay: &mut GameState,
    original_item: &crate::state::StackItem,
    input: &PandaReplayBorrowV1,
    run: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<(), String> {
    if locally_owned(replay) || has_pending(replay) {
        return Err("Panda verification cannot acquire a public operation checkpoint".into());
    }
    if let Some(runner) = input.runner.as_ref() {
        if runner.operation != OperationV1::Advance
            || runner.checkpoint.is_some()
            || runner.original_history_len > replay.engine.event_history.len()
            || runner
                .original_stack
                .iter()
                .filter(|item| item.v4.stack_item_id == original_item.v4.stack_item_id)
                .count()
                != 1
            || !runner
                .original_stack
                .iter()
                .any(|item| item == original_item)
        {
            return Err("Panda replay lost its genuine enclosing Advance/stack input".into());
        }
    }
    replay.engine.linked_aura_operation_v1.runtime = input.runner.clone();
    let result = run(replay);
    // The borrowed runner never escapes into an actual/restored game.
    replay.engine.linked_aura_operation_v1.runtime = None;
    result
}
/// Captured scope for the two exact atomic Amulet programs. No original worlds,
/// answers or executable entry loans are nested in this input.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RavenousReplayBorrowV51 {
    enclosing: Option<RavenousEnclosingV51>,
}
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RavenousEnclosingV51 {
    original_stack: Vec<crate::state::StackItem>,
    original_history_len: usize,
    operation: OperationV1,
    original_sha256: String,
    had_checkpoint: bool,
}
pub(crate) fn capture_ravenous_replay_borrow_v51(state: &GameState) -> RavenousReplayBorrowV51 {
    RavenousReplayBorrowV51 {
        enclosing: state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .map(|runner| RavenousEnclosingV51 {
                original_stack: runner.original_stack.clone(),
                original_history_len: runner.original_history_len,
                operation: runner.operation.clone(),
                original_sha256: runner.original_sha256.clone(),
                had_checkpoint: runner.checkpoint.is_some(),
            }),
    }
}
pub(crate) fn with_ravenous_replay_borrow_v51(
    replay: &mut GameState,
    original_item: &crate::state::StackItem,
    input: &RavenousReplayBorrowV51,
    run: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<(), String> {
    if locally_owned(replay) || has_pending(replay) {
        return Err("Amulet verification cannot acquire a public checkpoint".into());
    }
    let expected = match original_item.v4.activated_ability_index {
        Some(0) => crate::ravenous_amulet_v1::draw_program(),
        Some(1) => crate::ravenous_amulet_v1::loss_program(),
        _ => return Err("Amulet verification lost its exact atomic program".into()),
    };
    let Some(CommittedEvent::RavenousRemovedV1 { removed }) = replay.engine.event_history.last()
    else {
        return Err("Amulet verification lost its original removal".into());
    };
    if original_item.inline_effect.as_ref() != Some(&expected)
        || !original_item
            .v4
            .ability_source_contract
            .is_some_and(|source| crate::ravenous_amulet_v1::definition(source.card_def))
        || removed.item.as_ref() != original_item
        || removed.kind != crate::ravenous_amulet_v1::RemovalKindV1::Resolving
        || removed.replay_borrow.as_ref() != Some(input)
    {
        return Err("Amulet verification lacks its original removed atomic input".into());
    }
    let Some(enclosing) = &input.enclosing else {
        return run(replay);
    };
    if enclosing.operation != OperationV1::Advance
        || enclosing.had_checkpoint
        || enclosing.original_history_len > removed.index as usize
        || !origin_digest_well_formed(&enclosing.original_sha256)
        || enclosing
            .original_stack
            .iter()
            .filter(|item| item.v4.stack_item_id == original_item.v4.stack_item_id)
            .collect::<Vec<_>>()
            .as_slice()
            != [original_item]
    {
        return Err("Amulet replay changed its enclosing Advance/stack input".into());
    }
    // The installer is limited to this disposable atomic replay. It never
    // returns a Runner or installs one in an actual/restored game.
    replay.engine.linked_aura_operation_v1.runtime = Some(Box::new(RunnerV1 {
        hallow_batch: None,

        kinship_start: None,
        kinship_plans: Vec::new(),
        mage_start: None,
        mage_plans: Vec::new(),
        mage_names_v2: true,
        mox_after_entry: false,
        metamorph_mage_copies: Vec::new(),
        #[cfg(feature = "popular-202612-fixtures")]
        creature_entries: Vec::new(),
        copy_resolution: None,
        held_face_down_payments: Vec::new(),
        show_and_tell_entries: Vec::new(),
        original_stack: enclosing.original_stack.clone(),
        original_history_len: enclosing.original_history_len,
        batch_depth: 0,
        deferred_departures: Vec::new(),
        answers: Vec::new(),
        cursor: 0,
        checkpoint: None,
        operation: enclosing.operation.clone(),
        original_sha256: enclosing.original_sha256.clone(),
        banner_start: None,
        color_plans: Vec::new(),
        used_banner: false,
        original_world_v48: None,
        attachment_input_v48: None,
        original_world_v50: None,
        active_fake_aura_entry_v50: None,
    }));
    let result = run(replay);
    let runner = replay
        .engine
        .linked_aura_operation_v1
        .runtime
        .take()
        .ok_or("Amulet verification lost its local borrowed scope")?;
    if runner.checkpoint.is_some()
        || runner.cursor != 0
        || runner.batch_depth != 0
        || !runner.answers.is_empty()
        || !runner.deferred_departures.is_empty()
        || runner.kinship_start.is_some()
        || !runner.kinship_plans.is_empty()
        || runner.mage_start.is_some()
        || !runner.mage_plans.is_empty()
        || !runner.metamorph_mage_copies.is_empty()
        || !runner.show_and_tell_entries.is_empty()
        || runner.banner_start.is_some()
        || !runner.color_plans.is_empty()
        || runner.attachment_input_v48.is_some()
        || runner.original_world_v48.is_some()
        || runner.original_world_v50.is_some()
        || runner.active_fake_aura_entry_v50.is_some()
    {
        return Err("Amulet atomic replay attempted a choice or departure".into());
    }
    result
}

/// A selected spell's erased local pending row is valid only inside its own
/// exact enclosing entry operation. This query grants no execution authority;
/// the existing complete checkpoint replay/validation remains mandatory.
pub(crate) fn owns_entry_row_checkpoint_v1(
    state: &GameState,
    item: &crate::state::StackItem,
) -> bool {
    let scope = &state.engine.linked_aura_operation_v1;
    let original = |world: &GameState, operation: &OperationV1| {
        matches!(operation, OperationV1::Advance | OperationV1::Step(_))
            && world
                .engine
                .pending_effect
                .as_ref()
                .is_some_and(|p| p.resolving_item == *item)
            && world
                .stack
                .iter()
                .filter(|row| row.v4.stack_item_id == item.v4.stack_item_id)
                .eq(std::iter::once(item))
    };
    scope.runtime.as_ref().is_some_and(|r| {
        r.checkpoint.is_some()
            && matches!(r.operation, OperationV1::Advance | OperationV1::Step(_))
            && r.original_stack
                .iter()
                .filter(|row| row.v4.stack_item_id == item.v4.stack_item_id)
                .eq(std::iter::once(item))
    }) || scope
        .pending_general_v36
        .as_ref()
        .is_some_and(|p| original(&p.original, &p.operation))
        || scope
            .pending_kinship_v1
            .as_ref()
            .is_some_and(|p| original(&p.original, &p.operation))
}
pub(crate) fn entry_checkpoint_in_flight_v1(state: &GameState) -> bool {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .is_some_and(|r| r.checkpoint.is_some())
}
pub fn has_pending(state: &GameState) -> bool {
    state
        .engine
        .linked_aura_operation_v1
        .pending_hallow_v1
        .is_some()
        || state
            .engine
            .linked_aura_operation_v1
            .pending_kinship_v1
            .is_some()
        || state.engine.linked_aura_operation_v1.pending.is_some()
        || has_banner_pending(state)
        || crate::season_token_attachment_v48::pending(state).is_some()
        || crate::fake_your_own_death_v50::return_aura::pending(state).is_some()
        || state
            .engine
            .linked_aura_operation_v1
            .pending_meddling_mage_v1
            .is_some()
}
/// A closed-list world can replay this exact land play from its sampled
/// pre-operation state. Other suspended operations still require their own
/// sampling proof before their original worlds can be replaced.
#[cfg(feature = "limited-fdn-fixtures")]
pub(crate) struct CourtyardSampleV1<'a>(&'a crate::banner_of_kinship_v1::entry::CheckpointV1);

#[cfg(feature = "limited-fdn-fixtures")]
impl<'a> CourtyardSampleV1<'a> {
    pub(crate) fn from_live(
        state: &'a GameState,
        actor: crate::ids::PlayerId,
    ) -> Result<Option<Self>, String> {
        if !has_pending(state) {
            return Ok(None);
        }
        const REFUSAL: &str = "linked operation checkpoint requires sampled replay";
        let pending = state
            .engine
            .linked_aura_operation_v1
            .pending_kinship_v1
            .as_deref()
            .ok_or(REFUSAL)?;
        let (
            OperationV1::Step(Action::PlayLand(object)),
            GeneralChoiceV36::KinshipV1 { choice, .. },
        ) = (&pending.operation, &pending.choice)
        else {
            return Err(REFUSAL.into());
        };
        if !pending.answers.is_empty()
            || pending.used_banner
            || choice.controller != actor
            || !crate::banner_of_kinship_v1::entry::owns_courtyard(choice.card_def)
            || !matches!(&choice.proposal, ProposedEvent::ZoneChange(change)
                if change.object == *object && change.to_zone == Zone::Battlefield)
            || !pending
                .original
                .objects
                .try_get(*object)
                .is_some_and(|source| {
                    source.zone == Zone::Hand
                        && source.owner == actor
                        && source.card_def == choice.card_def
                })
        {
            return Err(REFUSAL.into());
        }
        validate(state)?;
        Ok(Some(Self(pending)))
    }

    pub(crate) fn original(&self, live: &GameState) -> Result<&'a GameState, String> {
        if !live
            .engine
            .linked_aura_operation_v1
            .pending_kinship_v1
            .as_deref()
            .is_some_and(|pending| std::ptr::eq(pending, self.0))
        {
            return Err("sampled Courtyard checkpoint is not the live root".into());
        }
        Ok(self.0.original.as_ref())
    }

    pub(crate) fn replay(&self, sampled: &GameState) -> Result<GameState, String> {
        let (mut next, _) =
            replay_general(sampled, &self.0.operation, &[], false).map_err(StopV1::into_refusal)?;
        let pending = next
            .engine
            .linked_aura_operation_v1
            .pending_kinship_v1
            .as_deref()
            .ok_or("sampled Courtyard did not reach its native checkpoint")?;
        if pending.choice != self.0.choice
            || pending.operation_history_index != self.0.operation_history_index
        {
            return Err("sampled Courtyard checkpoint binding changed".into());
        }
        // The sampled world answers its own rebuilt checkpoint, not the
        // priority window its saved origin was issued: that replay's exact
        // menu is the offer on record for the sampled world.
        let rebuilt = decision(&next)?;
        crate::step_bound_v1::record_issued_v1(
            &mut next,
            rebuilt,
            crate::step_bound_v1::IssuerV1::Replayed,
        );
        Ok(next)
    }
}

pub(crate) fn has_banner_pending(state: &GameState) -> bool {
    state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .is_some()
}
fn potentially_returns_aura(state: &GameState) -> bool {
    state
        .engine
        .linked_exile_records
        .iter()
        .any(|link| crate::banishing_light_v1::original_token(state, *link).is_ok())
}
/// Separate simultaneous departures complete before their immediate linked
/// returns ask for attachment legality on the resulting battlefield.
pub(crate) fn begin_batch(state: &mut GameState) {
    if let Some(runtime) = state.engine.linked_aura_operation_v1.runtime.as_mut() {
        runtime.batch_depth += 1;
    }
}
pub(crate) fn batched_return_source(card_def: u16) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w08_v1::starcage_definition(card_def) {
        return true;
    }
    crate::banishing_light_v1::owns_definition(card_def)
}

pub(crate) fn defer_departure(
    state: &mut GameState,
    source: crate::ids::ObjectId,
    generation: u32,
) -> bool {
    let scoped = state.engine.linked_exile_records.iter().any(|link| {
        link.source.source == source
            && link.source.zone_change_count == generation
            && batched_return_source(link.source.card_def)
    });
    let Some(runtime) = state.engine.linked_aura_operation_v1.runtime.as_mut() else {
        return false;
    };
    if !scoped || runtime.batch_depth == 0 {
        return false;
    }
    if !runtime.deferred_departures.contains(&(source, generation)) {
        runtime.deferred_departures.push((source, generation));
    }
    true
}
pub(crate) fn end_batch(state: &mut GameState) -> crate::step_bound_v1::ChargeV1 {
    crate::step_bound_v1::crossed_v1(state)?;
    let Some(runtime) = state.engine.linked_aura_operation_v1.runtime.as_mut() else {
        return Ok(());
    };
    runtime.batch_depth = runtime
        .batch_depth
        .checked_sub(1)
        .expect("paired actual batch owner");
    if runtime.batch_depth != 0 {
        return Ok(());
    }
    let departures = std::mem::take(&mut runtime.deferred_departures);
    return_departures(state, &departures)
}

fn invoke(state: &mut GameState, operation: &OperationV1) -> Result<Option<Decision>, String> {
    match operation {
        OperationV1::DrakeCombatBatchV1 {
            events,
            legacy_normal_after,
        } => {
            crate::engine::commit_combat_damage_events_inner(
                state,
                events.clone(),
                *legacy_normal_after,
            );
            hook_crossed(state)?;
            if state.engine.halted.is_some() {
                return Err("Drake combat operation halted".into());
            }
            Ok(None)
        }
        OperationV1::DrakeCounterStackV1 { stack_item_id } => {
            crate::engine::counter_stack_item_by_id(state, *stack_item_id)
                .map_err(crate::step_bound_v1::StopV1::into_native_v1)?;
            Ok(None)
        }
        OperationV1::Step(action) => {
            if crate::drake_hatcher_v1::custody::relevant(state)
                && crate::twinflame_tyrant_v1::combat::has_pending(state)
            {
                let Action::ChooseEffectOption(index) = action else {
                    return Err("only the actual combat menu may be answered".into());
                };
                crate::twinflame_tyrant_v1::combat::answer(state, *index)?;
                return Ok(None);
            }
            crate::engine::step_without_linked_aura_v1(state, action.clone())?;
            Ok(None)
        }
        OperationV1::Advance => Ok(Some(crate::engine::advance_without_linked_aura_v1(state))),
        OperationV1::Event(event) => {
            crate::event::propose_without_linked_aura_v1(state, event.clone());
            // A direct public Event has no enclosing Advance/Effect tail to
            // finish prevention after its last saved answer is resumed.
            #[cfg(feature = "eternal-fixtures")]
            crate::eternal_pauper_pf1c_v1::gain_hallow_life(state)
                .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
            Ok(None)
        }
        OperationV1::Batch(events) => {
            crate::event::batch_without_linked_aura_v1(state, events.clone())
                .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
            #[cfg(feature = "eternal-fixtures")]
            crate::eternal_pauper_pf1c_v1::gain_hallow_life(state)
                .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
            Ok(None)
        }
        OperationV1::Effect { op, ctx } => {
            crate::effect::execute_without_linked_aura_v1(op, ctx, state);
            Ok(None)
        }
        OperationV1::CopyTokenV36 { source, controller } => {
            let live = state
                .objects
                .try_get(source.source)
                .ok_or("Banner copy template missing")?;
            if live.zone != crate::state::Zone::Battlefield
                || live.zone_change_count != source.zone_change_count
                || live.owner != source.owner
                || live.card_def != source.card_def
                || live.v4.face_down_v1.is_some()
                || !crate::heraldic_banner_v1::owns_definition(source.card_def)
            {
                return Err("Banner copy lost actual original template incarnation".into());
            }
            crate::standard_cards_v1::create_token_copy_without_banner_owner(
                state,
                source.source,
                *controller,
            );
            Ok(None)
        }
        OperationV1::CopyTokenKinshipV1 { source, controller } => {
            let live = state
                .objects
                .try_get(source.source)
                .ok_or("Banner copy template missing")?;
            if live.zone != crate::state::Zone::Battlefield
                || live.zone_change_count != source.zone_change_count
                || live.owner != source.owner
                || live.card_def != source.card_def
                || live.v4.face_down_v1.is_some()
                || !crate::banner_of_kinship_v1::entry::owns_entry_definition(source.card_def)
            {
                return Err("Banner copy lost actual original template incarnation".into());
            }
            crate::standard_cards_v1::create_token_copy_without_banner_owner(
                state,
                source.source,
                *controller,
            );
            Ok(None)
        }
        OperationV1::Commit(event) => {
            crate::event::commit_without_linked_aura_v1(state, event.clone(), None);
            Ok(None)
        }
        OperationV1::CommitLookingBackV1 {
            event,
            abilities_removed_before,
        } => {
            crate::event::commit_without_linked_aura_v1(
                state,
                event.clone(),
                Some(*abilities_removed_before),
            );
            Ok(None)
        }
    }
}
fn hallow_option_count(choice: &HallowChoiceV1) -> u16 {
    let count = choice.count();
    // Native prevention never offers a menu wider than the action encoding.
    if count <= usize::from(u16::MAX) {
        count as u16
    } else {
        0
    }
}

fn hallow_decision(choice: &HallowChoiceV1) -> Decision {
    if let Some(redirect) = &choice.redirect_sources {
        return Decision::ChooseEffectTargets {
            player: choice.chooser,
            source: redirect.receiver.object,
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
            can_finish: false,
            legal_targets: redirect
                .sources
                .iter()
                .map(|source| Target::Object(source.object))
                .collect(),
        };
    }
    if choice.mixed() {
        return Decision::ChooseEffectOption {
            player: choice.chooser,
            source: choice.damage.source,
            option_count: hallow_option_count(choice),
        };
    }
    Decision::ChooseEffectTargets {
        player: choice.chooser,
        source: choice.damage.source,
        selected_count: 0,
        min_targets: 1,
        max_targets: 1,
        can_finish: false,
        legal_targets: choice
            .beneficiaries
            .iter()
            .copied()
            .map(Target::Player)
            .collect(),
    }
}

/// Recognize a stack zone change, virtual spell copy cease, or Prepare copy cease.
/// No current card reaches the copy forms; defensive.
fn row_left_stack_since_v1(state: &GameState, row: &crate::state::StackItem, from: usize) -> bool {
    state
        .engine
        .event_history
        .range_v2(from..)
        .iter()
        .any(|event| match event {
            CommittedEvent::ZoneChange {
                object,
                from: Zone::Stack,
                ..
            } => *object == row.source,
            CommittedEvent::SpellCopyCeasedV1 {
                copy,
                stack_item_id,
            } => *copy == row.source && *stack_item_id == row.v4.stack_item_id,
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id } => {
                *stack_item_id == row.v4.stack_item_id
            }
            _ => false,
        })
}

/// Borrow the genuine enclosing operation at the actual effective damage
/// checkpoint. Completed answers are replayed, never inferred from a slot.
pub(crate) fn choose_hallow(
    state: &mut GameState,
    choice: HallowChoiceV1,
) -> Result<Option<HallowPreventionV1>, String> {
    request_hallow(state, choice)
}

fn request_hallow(
    state: &mut GameState,
    choice: HallowChoiceV1,
) -> Result<Option<HallowPreventionV1>, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Hallow checkpoint lacks its original operation")?;
    if runner.checkpoint.is_some() {
        return Ok(None);
    }
    if let Some(answer) = runner.answers.get(runner.cursor).cloned() {
        let GeneralAnswerV36::HallowV1 {
            choice: expected,
            prevention,
        } = answer
        else {
            return Err("Hallow replay changed an already confirmed choice kind".into());
        };
        if *expected != choice || !choice.allows(prevention) {
            return Err("Hallow replay changed an already confirmed prevention effect".into());
        }
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        return Ok(Some(prevention));
    }
    let mut snapshot = checkpoint_snapshot(state)?;
    // Retain a real resolving row for public source/stack identity, using
    // the same pre-pop ownership rule as the existing Aura checkpoint.
    if let Some(original) = runner.original_stack.last() {
        let absent = !snapshot
            .stack
            .iter()
            .any(|item| item.v4.stack_item_id == original.v4.stack_item_id);
        let departed = row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
        if absent && !departed {
            snapshot.stack.insert(
                runner
                    .original_stack
                    .len()
                    .saturating_sub(1)
                    .min(snapshot.stack.len()),
                original.clone(),
            );
        }
    }
    snapshot.engine.linked_aura_operation_v1 = StateV1::default();
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .checkpoint = Some((
        Box::new(snapshot),
        GeneralChoiceV36::HallowV1 {
            choice: Box::new(choice),
        },
    ));
    Ok(None)
}

/// Hallow-covered packets apply replacement choices in actual APNAP order.
/// The enclosing operation owns suspension, so confirmed mutations are visible
/// to every later frontier, including newly redirected portions.
#[cfg_attr(not(feature = "eternal-fixtures"), allow(dead_code))]
pub(crate) fn prepare_hallow_batch(
    state: &mut GameState,
    events: &mut Vec<ProposedEvent>,
) -> Result<crate::eternal_prevention_order_v1::BatchDamageResultV1, StopV1> {
    if !(crate::eternal_pauper_pf1c_v1::may_need_hallow_choice(state)
        || crate::eternal_prevention_order_v1::may_need_choice(state))
        || !events
            .iter()
            .any(|event| matches!(event, ProposedEvent::Damage(_)))
    {
        return Ok(
            crate::eternal_prevention_order_v1::BatchDamageResultV1::Complete(Default::default()),
        );
    }
    if !locally_owned(state)
        && crate::eternal_prevention_order_v1::soul_scar_may_need_choice(state)
        && !crate::eternal_pauper_pf1c_v1::batch_has_covered_damage(state, events)
    {
        return Ok(
            crate::eternal_prevention_order_v1::BatchDamageResultV1::Complete(Default::default()),
        );
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .ok_or("Hallow damage batch lacks its enclosing operation")?;
    if runner.checkpoint.is_some() {
        return Ok(crate::eternal_prevention_order_v1::BatchDamageResultV1::Suspended);
    }
    let batch = match runner.hallow_batch {
        None => 0,
        Some(batch) => batch
            .checked_add(1)
            .ok_or("Hallow batch ordinal overflow")?,
    };
    runner.hallow_batch = Some(batch);
    crate::eternal_pauper_pf1c_v1::prevent_hallow_batch(state, events, batch)
}

fn potential_operation(state: &GameState) -> bool {
    potential_operation_without_a_held_mage(state) || mage_entry::held_in_exile(state)
}

/// Whether `operation` has an owner only because a permanent holds a Meddling Mage
/// (#1945). That owner is there for the Mage's question and changes no other one.
fn owned_only_for_a_held_mage(original: &GameState, operation: &OperationV1) -> bool {
    mage_entry::held_in_exile(original)
        && !potential_operation_without_a_held_mage(original)
        && !operation_has_color_entry(original, operation)
}

fn potential_operation_without_a_held_mage(state: &GameState) -> bool {
    #[cfg(feature = "popular-202612-fixtures")]
    if crate::popular_w08_v1::starcage_links(state)
        || crate::copy_entry_v1::creature_observer_waiting(state)
        || crate::event::popular_exile_v1::may_need_choice(state)
    {
        return true;
    }
    if crate::eternal_prevention_order_v1::may_need_choice(state) {
        return true;
    }
    if crate::eternal_pauper_pf1c_v1::may_need_hallow_choice(state) {
        return true;
    }
    if state
        .stack
        .iter()
        .any(|row| crate::effect::genesis_wave_v1::selected(state, row))
    {
        return true;
    }
    if state
        .stack
        .iter()
        .any(|row| crate::effect::curator_v1::selected(state, row))
    {
        return true;
    }
    mage_entry::vial::waiting(state)
        || crate::effect::needs_electroduplicate_entry_owner_v1(state)
        || state
            .engine
            .pending_effect
            .as_ref()
            .is_some_and(|p| mage_entry::resolving_copy_waiting(state, &p.resolving_item))
        || state.stack.last().is_some_and(|item| {
            show_and_tell::printed(item) || mage_entry::resolving_copy_waiting(state, item)
        })
        || ((!state.stack.is_empty() || state.engine.pending_effect.is_some())
            && mage_entry::potentially_enters(state))
        || printed_mox::waiting(state)
        || crate::drake_hatcher_v1::custody::relevant(state)
        || potentially_returns_aura(state)
        || crate::fake_your_own_death_v50::death_custody::has_unowned_roots(state)
        || state
            .objects
            .iter()
            .any(|(_, o)| crate::banner_of_kinship_v1::entry::owns_entry_definition(o.card_def))
        || crate::heraldic_banner_v1::potentially_enters(state)
        || !crate::doubling_season_v48::sources(state, state.active_player).is_empty()
        || !crate::doubling_season_v48::sources(state, state.active_player.opponent()).is_empty()
}

fn operation_has_color_entry(state: &GameState, operation: &OperationV1) -> bool {
    let selected = |event: &ProposedEvent| {
        #[cfg(feature = "popular-202612-fixtures")]
        if crate::copy_entry_v1::precommit_creature_menu(state, event).is_some() {
            return true;
        }
        crate::heraldic_banner_v1::choice(state, event, 0).is_ok_and(|choice| choice.is_some())
            || crate::banner_of_kinship_v1::entry::choice(state, event, 0)
                .is_ok_and(|choice| choice.is_some())
            || mage_entry::choice(state, event, 0, true).is_some()
    };
    match operation {
        OperationV1::Event(event)
        | OperationV1::Commit(event)
        | OperationV1::CommitLookingBackV1 { event, .. } => selected(event),
        OperationV1::Batch(events) => events.iter().any(selected),
        _ => false,
    }
}

thread_local! {
    /// Set while an operation recorded before origin digest v2 is replayed.
    static ORIGIN_V1: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether new origin digests are v1 here ([`as_recorded_v1`]).
pub(crate) fn origin_v1_active() -> bool {
    ORIGIN_V1.with(std::cell::Cell::get)
}

/// The digest an operation records for its original world: v2, or v1 while
/// replaying an operation recorded before v2 ([`as_recorded_v1`]).
fn original_sha256(state: &GameState) -> String {
    if ORIGIN_V1.with(std::cell::Cell::get) {
        origin_digest_v1(state)
    } else {
        origin_digest_v2(state)
    }
}

/// Streams canonical JSON into a digest instead of materializing it: a
/// history holding saved worlds can serialize to tens of megabytes.
fn stream_json(digest: &mut Sha256, value: &impl Serialize) {
    struct DigestWriter<'a>(&'a mut Sha256);
    impl std::io::Write for DigestWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = std::io::BufWriter::with_capacity(1 << 16, DigestWriter(digest));
    serde_json::to_writer(&mut writer, value).expect("genuine origin serializes");
    std::io::Write::flush(&mut writer).expect("digest writes never fail");
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// v1: SHA-256 of the whole state's canonical JSON, history included, so
/// every operation rehashed the whole history.
fn origin_digest_v1(state: &GameState) -> String {
    let mut digest = Sha256::new();
    stream_json(&mut digest, state);
    hex(&digest.finalize())
}

/// v2: SHA-256 of a domain tag, the history length (u64, little-endian), the
/// history's v2 chain and the canonical JSON of the state with its own
/// history written as `[]`. The chain hashes each event once per history
/// lineage, so an operation's digest no longer grows with the game.
fn origin_digest_v2(state: &GameState) -> String {
    let history = &state.engine.event_history;
    let mut digest = Sha256::new();
    digest.update(b"mtg-kernel/linked-aura-origin/v2");
    digest.update(
        u64::try_from(history.len())
            .expect("history length")
            .to_le_bytes(),
    );
    digest.update(history.chain_digest_v2());
    history.omitted_v2(|| stream_json(&mut digest, state));
    format!("v2:{}", hex(&digest.finalize()))
}

/// A recorded origin digest of either version: 64 hex digits (v1), or `v2:`
/// and 64 hex digits.
pub(crate) fn origin_digest_well_formed(digest: &str) -> bool {
    let hex = digest.strip_prefix("v2:").unwrap_or(digest);
    hex.len() == 64 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether `state` is the original world of a recorded digest, checked in
/// the recorded digest's own version.
pub(crate) fn origin_digest_matches(recorded: &str, state: &GameState) -> bool {
    if recorded.starts_with("v2:") {
        recorded == origin_digest_v2(state)
    } else {
        recorded == origin_digest_v1(state)
    }
}

/// Runs `run` as code before origin digest v2 did: every new digest is v1.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn with_origin_v1_for_test<T>(run: impl FnOnce() -> T) -> T {
    let previous = ORIGIN_V1.with(|v1| v1.replace(true));
    let result = run();
    ORIGIN_V1.with(|v1| v1.set(previous));
    result
}

/// The v1 and v2 origin digests of `state`.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn origin_digests_for_test(state: &GameState) -> (String, String) {
    (origin_digest_v1(state), origin_digest_v2(state))
}

/// The refusal of a checkpoint reconstruction whose driver budget crossed.
/// It is final: no caller retries it under another digest or order.
pub(crate) const VALIDATION_EXHAUSTED_V1: &str =
    "entry checkpoint validation exhausted the driver budget";

/// Checks a replay of a recorded operation as it was recorded: under v2, and
/// only when that fails, once more with v1 digests, so an operation recorded
/// before v2 still replays to its recorded bytes. A v1 failure reports the
/// v2 error.
///
/// Round 24 (the round-23 review's finding 3): each attempt runs against
/// `context`, which holds the budget that produces its refusals
/// (`producing_budget`, read after the attempt). Each attempt's error is
/// checked against that budget (the structural guard) before any fallback.
fn as_recorded_v1<T, C: ?Sized>(
    context: &mut C,
    producing_budget: impl Fn(&C) -> Option<crate::event_history_v1::StepBudgetV1>,
    mut check: impl FnMut(&mut C) -> Result<T, String>,
) -> Result<T, String> {
    let mut attempt = |context: &mut C| {
        let result = check(context);
        if let Err(refusal) = &result {
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(
                producing_budget(context),
                refusal,
            );
        }
        result
    };
    let current = attempt(context);
    // Round 23: every reserved crossing string is final, not only the
    // reconstruction's.
    if current.is_ok()
        || ORIGIN_V1.with(std::cell::Cell::get)
        || matches!(&current, Err(refusal) if crate::step_bound_v1::is_crossing_refusal_v1(refusal))
    {
        return current;
    }
    struct Restore;
    impl Drop for Restore {
        fn drop(&mut self) {
            ORIGIN_V1.with(|v1| v1.set(false));
        }
    }
    ORIGIN_V1.with(|v1| v1.set(true));
    let restore = Restore;
    let v1 = attempt(context);
    drop(restore);
    // Round 23 (audit finding 7): a crossing in the v1 attempt is final too.
    // It was replaced by the v2 attempt's digest refusal, which lost the
    // crossing and its source.
    match v1 {
        Err(refusal) if crate::step_bound_v1::is_crossing_refusal_v1(&refusal) => Err(refusal),
        v1 => v1.or(current),
    }
}

/// [`as_recorded_v1`] for a check that replays through `replay`: the
/// replay's own budget produces its refusals.
fn as_recorded_in_replay<T>(
    replay: &mut ValidationReplayV1,
    check: impl FnMut(&mut ValidationReplayV1) -> Result<T, String>,
) -> Result<T, String> {
    as_recorded_v1(replay, |replay| replay.0, check)
}

/// [`as_recorded_v1`] for a check whose replays report to the validation
/// frame open for `state` (Drake custody): that frame's meter produces its
/// refusals. With no frame open the replays are unmetered, and the guard
/// does not check them (`step_bound_v1::debug_assert_crossing_latched_in_budget_v1`).
pub(crate) fn as_recorded_in_frame<T>(
    state: &GameState,
    mut check: impl FnMut() -> Result<T, String>,
) -> Result<T, String> {
    as_recorded_v1(
        &mut (),
        |_| crate::step_bound_v1::frame_meter_v1(state),
        |_| check(),
    )
}

#[cfg(feature = "limited-fdn-fixtures")]
fn replay_general(
    original: &GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
) -> Result<(GameState, Option<Decision>), StopV1> {
    replay_general_current_slots_v69(original, operation, answers, used_banner, None, None)
}
fn replay_general_current_slots_v69(
    original: &GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
    current_slots: Option<&genesis_current_slots_v69::InputV69>,
    mage_names_v2: Option<bool>,
) -> Result<(GameState, Option<Decision>), StopV1> {
    replay_general_input_v1(
        ReplayInputV1::Borrowed {
            original,
            validation_budget: None,
            driver: false,
        },
        operation,
        answers,
        used_banner,
        current_slots,
        None,
        mage_names_v2,
    )
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static UNMETERED_REBUILDS_V1: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Checkpoint reconstructions run without a driver budget since the last call.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn take_unmetered_rebuilds_v1() -> u64 {
    UNMETERED_REBUILDS_V1.with(|count| count.replace(0))
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static BOUND_WORK_COUNTS_V1: std::cell::Cell<BoundWorkCountsV1> =
        const { std::cell::Cell::new(BoundWorkCountsV1 {
            entry_crossings: 0,
            banner_charges: 0,
            first_banner_charge: None,
            stages: 0,
            crossed_stages: 0,
            snapshots: 0,
            crossed_snapshots: 0,
        }) };
}

/// Linked replay work since the last take (tests only). `crossed_*` count
/// a world staged or copied for a checkpoint while its interval was already
/// past the bound: the work this module must never do.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct BoundWorkCountsV1 {
    pub(crate) entry_crossings: u64,
    pub(crate) banner_charges: u64,
    /// Step and crossing status of the first Banner receipt, including a
    /// receipt in a discarded characteristic preview.
    pub(crate) first_banner_charge: Option<(u64, bool)>,
    pub(crate) stages: u64,
    pub(crate) crossed_stages: u64,
    pub(crate) snapshots: u64,
    pub(crate) crossed_snapshots: u64,
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
fn note_bound_work_v1(note: impl FnOnce(&mut BoundWorkCountsV1)) {
    BOUND_WORK_COUNTS_V1.with(|cell| {
        let mut counts = cell.get();
        note(&mut counts);
        cell.set(counts);
    });
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn take_bound_work_counts_v1() -> BoundWorkCountsV1 {
    BOUND_WORK_COUNTS_V1.with(|cell| cell.replace(BoundWorkCountsV1::default()))
}

/// Read-only consumers authenticate saved state without charging a decision.
/// The driver supplies its live budget when this replay gates a menu or answer.
#[derive(Default)]
struct ValidationReplayV1(Option<crate::event_history_v1::StepBudgetV1>);

impl ValidationReplayV1 {
    fn rebuild(
        &mut self,
        original: &GameState,
        operation: &OperationV1,
        answers: &[GeneralAnswerV36],
        used_banner: bool,
        current_slots: Option<&genesis_current_slots_v69::InputV69>,
        mage_names_v2: Option<bool>,
    ) -> Result<GameState, String> {
        if self.exhausted() {
            return Err(VALIDATION_EXHAUSTED_V1.into());
        }
        #[cfg(all(
            test,
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        if self.0.is_none() {
            UNMETERED_REBUILDS_V1.with(|count| count.set(count.get() + 1));
        }
        let replayed = replay_general_input_v1(
            ReplayInputV1::Borrowed {
                original,
                validation_budget: self.0.as_mut(),
                driver: false,
            },
            operation,
            answers,
            used_banner,
            current_slots,
            None,
            mage_names_v2,
        );
        let (expected, _) = match replayed {
            Ok(replayed) => replayed,
            // Crossed before staging: settle the validation budget exactly
            // as a staged copy of `original` would, without the copy.
            Err(StopV1::Crossed(crossed)) => {
                let mut budget = self.0.unwrap_or_default();
                crossed.settle_unstaged(original, &mut budget);
                if let Some(live) = self.0.as_mut() {
                    *live = budget;
                }
                return Err(VALIDATION_EXHAUSTED_V1.into());
            }
            Err(StopV1::Refused(refusal)) => return Err(refusal),
        };
        if self.exhausted() {
            return Err(VALIDATION_EXHAUSTED_V1.into());
        }
        Ok(expected)
    }

    /// Any crossing of the metered interval, whether it recorded the bound
    /// halt or kept an earlier halt's or natural result's precedence: the
    /// reconstruction is over, with no comparison and no retry.
    fn exhausted(&self) -> bool {
        self.0
            .is_some_and(|budget| crate::step_bound_v1::budget_crossed_v1(budget).is_err())
    }
}

/// A replay of a live answer or operation and the interval's meter after
/// its work, reported on every outcome (a refusal after work ran included).
struct ReplayedV1 {
    replayed: Result<(GameState, Option<Decision>), StopV1>,
    meter: crate::event_history_v1::StepBudgetV1,
}

fn replay_pending_step_v1(
    state: &GameState,
    original: &GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
    current_slots: Option<&genesis_current_slots_v69::InputV69>,
) -> ReplayedV1 {
    // The answer belongs to the live interval. The saved origin must not
    // import work done before this checkpoint was exposed.
    let mut meter = state.engine.event_history.step_budget_v1();
    // Before the seeded copy: an interval already past the bound replays
    // nothing (the live caller settles it). Validation settles first, so a
    // driver answer does not reach this with a crossed interval.
    if let Err(crossed) = crate::step_bound_v1::budget_crossed_v1(meter) {
        return ReplayedV1 {
            replayed: Err(crossed.into()),
            meter,
        };
    }
    let mut seeded = original.clone();
    crate::graveyard_order_v1::copy_runner_for_entry_replay(state, &mut seeded);
    let replayed = replay_general_input_v1(
        ReplayInputV1::Borrowed {
            original: &seeded,
            validation_budget: Some(&mut meter),
            driver: crate::step_bound_v1::is_driver_world_v1(state),
        },
        operation,
        answers,
        used_banner,
        current_slots,
        None,
        None,
    );
    ReplayedV1 { replayed, meter }
}

/// A fresh operation of the live world, metered on its interval.
fn replay_live_v1(state: &GameState, operation: &OperationV1) -> ReplayedV1 {
    let mut meter = state.engine.event_history.step_budget_v1();
    let replayed = replay_general_input_v1(
        ReplayInputV1::Borrowed {
            original: state,
            validation_budget: Some(&mut meter),
            driver: crate::step_bound_v1::is_driver_world_v1(state),
        },
        operation,
        &[],
        false,
        None,
        None,
        None,
    );
    ReplayedV1 { replayed, meter }
}

enum ReplayInputV1<'a> {
    /// `driver`: the replay runs a driver world's own operation or answer,
    /// its world adopted by that driver world or its budget carried back to
    /// it, so the staged world is a driver world while the operation runs
    /// (#1093). A validation replay's is not.
    Borrowed {
        original: &'a GameState,
        validation_budget: Option<&'a mut crate::event_history_v1::StepBudgetV1>,
        driver: bool,
    },
    /// An owned restored input of a Drake custody validation, with the
    /// meter of the interval that validation is charged to, if any.
    DrakeValidation {
        original: Box<GameState>,
        validation_budget: Option<&'a mut crate::event_history_v1::StepBudgetV1>,
    },
}

fn settle_replayed_overrun(
    state: &mut GameState,
    validation_budget: Option<&mut crate::event_history_v1::StepBudgetV1>,
    held_source: Option<crate::ids::ObjectId>,
) -> Option<Decision> {
    // Every terminal kind ends the replay: the bound halt, or an earlier
    // halt or natural result that keeps precedence over the crossing.
    let terminal = crate::step_bound_v1::crossed_terminal_at_v1(state, held_source);
    if let Some(budget) = validation_budget {
        *budget = state.engine.event_history.step_budget_v1();
    }
    terminal
}

/// A crossing inside this replay always ends it, with the bound halt or with
/// the terminal an earlier halt or natural result keeps. Nothing after the
/// crossing runs: no invoke, checkpoint, sort, journal append or enclosure.
fn settle_replayed_crossing(
    crossed: crate::step_bound_v1::BoundCrossedV1,
    state: &mut GameState,
    validation_budget: Option<&mut crate::event_history_v1::StepBudgetV1>,
    held_source: Option<crate::ids::ObjectId>,
) -> Decision {
    let decision = crossed.settle_decision_at(state, held_source);
    if let Some(budget) = validation_budget {
        *budget = state.engine.event_history.step_budget_v1();
    }
    decision
}

fn bound_halt(source: crate::ids::ObjectId) -> Decision {
    Decision::Halted {
        mechanic: crate::engine::UnsupportedMechanic::StepBoundExceeded,
        source,
    }
}

fn replay_general_input_v1(
    input: ReplayInputV1<'_>,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
    current_slots: Option<&genesis_current_slots_v69::InputV69>,
    restore_original: Option<&dyn Fn() -> Result<GameState, String>>,
    mage_names_v2: Option<bool>,
) -> Result<(GameState, Option<Decision>), StopV1> {
    // Entry: a budget an enclosing operation already carried past the bound
    // stops before any validation, hash, clone or stage. A borrowed input
    // returns the crossing to its caller, which settles it on the world it
    // owns (or, for a validation budget, settles that budget unstaged). An
    // owned Drake input is moved, not copied, so it settles here.
    let entry_budget = match &input {
        ReplayInputV1::Borrowed {
            original,
            validation_budget,
            ..
        } => validation_budget
            .as_deref()
            .copied()
            .unwrap_or_else(|| original.engine.event_history.step_budget_v1()),
        ReplayInputV1::DrakeValidation {
            original,
            validation_budget,
        } => validation_budget
            .as_deref()
            .copied()
            .unwrap_or_else(|| original.engine.event_history.step_budget_v1()),
    };
    if let Err(crossed) = crate::step_bound_v1::budget_crossed_v1(entry_budget) {
        #[cfg(all(
            test,
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        ))]
        note_bound_work_v1(|counts| counts.entry_crossings += 1);
        return match input {
            ReplayInputV1::Borrowed { .. } => Err(StopV1::Crossed(crossed)),
            ReplayInputV1::DrakeValidation {
                original,
                validation_budget,
            } => {
                let mut staged = *original;
                staged.engine.event_history.set_step_budget_v1(entry_budget);
                let source = crossed.settle(&mut staged);
                if let Some(meter) = validation_budget {
                    *meter = staged.engine.event_history.step_budget_v1();
                }
                Ok((staged, source.map(bound_halt)))
            }
        };
    }
    let original: &GameState = match &input {
        ReplayInputV1::Borrowed { original, .. } => original,
        ReplayInputV1::DrakeValidation { original, .. } => original,
    };
    if has_pending(original) || locally_owned(original) {
        return Err("entry operation cannot recursively own another public checkpoint".into());
    }
    // A Step or Advance replays its original world through the engine's own
    // step or advance without their restore checks. That world was a game at
    // an engine boundary, so a nested world restored from a save passes the
    // checks a restored game passes there before it is replayed (#1135). A
    // world the engine captured skips them (`check_restored_world_v1`).
    if matches!(operation, OperationV1::Step(_) | OperationV1::Advance) {
        crate::engine::check_restored_world_v1(original)
            .map_err(|(_, error)| format!("entry operation's original world: {error}"))?;
        // The top-level entries check Storm bindings apart from the cast
        // receipts: so does a nested world restored from a save, after its
        // range check and before its replay (review of PR #1165, finding 5).
        if original.restored_cast_receipts_v1.0 {
            crate::engine::validate_storm_cast_receipts_v1(original)
                .map_err(|error| format!("entry operation's original world: {error}"))?;
        }
    }
    crate::effect::validate_pending_effect_choice(original)?;
    // Before staging, so the staged world inherits the history's chain.
    let origin = original_sha256(original);
    let returns_aura = potentially_returns_aura(original);
    let held_source = match operation {
        OperationV1::Batch(_) => crate::step_bound_v1::batch_effect_source_v1(original),
        _ => None,
    };
    let runner = RunnerV1 {
        hallow_batch: None,

        kinship_start: None,
        kinship_plans: Vec::new(),
        original_stack: original.stack.clone(),
        original_history_len: original.engine.event_history.len(),
        batch_depth: 0,
        deferred_departures: Vec::new(),
        answers: answers.to_vec(),
        cursor: 0,
        checkpoint: None,
        operation: operation.clone(),
        original_sha256: origin.clone(),
        banner_start: None,
        color_plans: Vec::new(),
        used_banner,
        original_world_v48: crate::doubling_season_v48::requires_successor(original).then(|| {
            let mut clean = original.clone();
            crate::graveyard_order_v1::clear_runner_for_entry_checkpoint(&mut clean);
            Box::new(clean)
        }),
        attachment_input_v48: None,
        original_world_v50: crate::fake_your_own_death_v50::death_custody::has_unowned_roots(
            original,
        )
        .then(|| {
            let mut clean = original.clone();
            crate::graveyard_order_v1::clear_runner_for_entry_checkpoint(&mut clean);
            Box::new(clean)
        }),
        active_fake_aura_entry_v50: None,
        mage_start: None,
        mage_plans: Vec::new(),
        metamorph_mage_copies: Vec::new(),
        #[cfg(feature = "popular-202612-fixtures")]
        creature_entries: Vec::new(),
        copy_resolution: None,
        held_face_down_payments: Vec::new(),
        show_and_tell_entries: Vec::new(),
        mox_after_entry: owned_only_for_a_held_mage(original, operation),
        mage_names_v2: mage_names_v2
            .or_else(|| {
                answers.iter().find_map(|answer| match answer {
                    GeneralAnswerV36::MeddlingMageV1 { choice, .. } => Some(choice.names_v2),
                    _ => None,
                })
            })
            .unwrap_or(true),
    };
    let (mut staged, original, mut validation_budget, driver) = match input {
        ReplayInputV1::Borrowed {
            original,
            validation_budget,
            driver,
        } => {
            let staged = match current_slots {
                Some(input) => genesis_current_slots_v69::materialize(original, operation, input)?,
                None => original.clone(),
            };
            (staged, Some(original), validation_budget, driver)
        }
        ReplayInputV1::DrakeValidation {
            original,
            validation_budget,
        } => {
            if current_slots.is_some()
                || !crate::drake_hatcher_v1::custody::enclosing_replay_active_v1()
            {
                return Err("owned Drake replay requires its validation scope".into());
            }
            (*original, None, validation_budget, false)
        }
    };
    if let Some(budget) = validation_budget.as_deref() {
        staged.engine.event_history.set_step_budget_v1(*budget);
    }
    // The origin's issued offer belongs to the world that was answered, not
    // to this replay: a replayed world records only what its own driver
    // issues.
    staged
        .engine
        .event_history
        .set_issuance_v1(crate::step_bound_v1::IssuanceV1::Unissued);
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    note_bound_work_v1(|counts| {
        counts.stages += 1;
        counts.crossed_stages +=
            u64::from(crate::step_bound_v1::budget_crossed_v1(entry_budget).is_err());
    });
    // From here on every return reports the staged work to the interval's
    // meter, including a refusal after work ran (the work is counted once,
    // whatever the replay's outcome).
    macro_rules! refuse_after {
        ($world:expr, $refusal:expr) => {{
            if let Some(meter) = validation_budget.as_deref_mut() {
                *meter = $world.engine.event_history.step_budget_v1();
            }
            return Err(StopV1::from($refusal));
        }};
    }
    staged.engine.linked_aura_operation_v1.runtime = Some(Box::new(runner));
    if returns_aura {
        // The start append can itself be the first charge past the bound.
        // Settle that crossing before the operation does any further work.
        if let Err(crossed) = crate::step_bound_v1::append_v1(
            &mut staged,
            CommittedEvent::BanishingAuraOperationStartedV1 {
                operation: Box::new(operation.clone()),
                original_sha256: origin,
            },
        ) {
            let halt = settle_replayed_crossing(
                crossed,
                &mut staged,
                validation_budget.as_deref_mut(),
                held_source,
            );
            return Ok((staged, Some(halt)));
        }
    }
    let dry_run_graveyard = crate::graveyard_order_v1::begin_dry_run_runner(&mut staged);
    // A driver's own operation runs on its staged world as on the driver
    // world it replaces (#1093).
    let result = {
        let mut staged = crate::step_bound_v1::DriverWorldV1::marked_if(driver, &mut staged);
        invoke(&mut staged, operation)
    };
    // Taken before anything can return: a game that the step limit ends keeps
    // its runner, and must not keep this list with it.
    let held_face_down_payments = staged
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .map(|runner| std::mem::take(&mut runner.held_face_down_payments))
        .unwrap_or_default();
    // Round 23 (audit finding 8): a crossing string from the invocation is
    // classified against the staged world before its settlement or any
    // checkpoint handling can stand in for it.
    if let Err(refusal) = &result {
        let _ = crate::step_bound_v1::crossing_from_error_v1(refusal, &staged);
    }
    if let Some(halt) =
        settle_replayed_overrun(&mut staged, validation_budget.as_deref_mut(), held_source)
    {
        return Ok((staged, Some(halt)));
    }
    let Some(runner) = staged.engine.linked_aura_operation_v1.runtime.take() else {
        refuse_after!(staged, "entry operation lost synchronous owner");
    };
    if runner.cursor != answers.len() {
        refuse_after!(
            staged,
            "entry replay did not consume every confirmed answer"
        );
    }
    if let Some((mut checkpoint, choice)) = runner.checkpoint {
        // A suspended operation must retain its exact original world. Only
        // this uncommon path reconstructs the owned validation input again;
        // a completed Drake replay consumes its input without a second copy.
        let restored = if original.is_none() {
            let Some(restore) = restore_original else {
                refuse_after!(staged, "owned Drake replay lost its original factory");
            };
            match restore() {
                Ok(restored) => Some(restored),
                Err(refusal) => refuse_after!(staged, refusal),
            }
        } else {
            None
        };
        let original = original.or(restored.as_ref()).expect("replay original");
        let mut clean_original = original.clone();
        crate::graveyard_order_v1::clear_runner_for_entry_checkpoint(&mut clean_original);
        clean_original.engine.event_history.take_step_budget_v1();
        clean_original
            .engine
            .event_history
            .set_issuance_v1(crate::step_bound_v1::IssuanceV1::Unissued);
        checkpoint.engine.departure_cause_v1 =
            std::mem::take(&mut staged.engine.departure_cause_v1);
        checkpoint
            .engine
            .event_history
            .set_step_budget_v1(staged.engine.event_history.step_budget_v1());
        if current_slots.is_some()
            && (!runner.used_banner
                || !matches!(choice, GeneralChoiceV36::Color { .. })
                || runner.kinship_start.is_some()
                || runner.attachment_input_v48.is_some())
        {
            refuse_after!(
                checkpoint,
                "Genesis current-slot replay changed its exact color-entry owner"
            );
        }
        checkpoint.engine.linked_aura_operation_v1.damage_order =
            hallow_replay::checkpoint_marker(original, &checkpoint);
        if let GeneralChoiceV36::HallowV1 { choice } = choice {
            checkpoint.engine.linked_aura_operation_v1.pending_hallow_v1 =
                Some(Box::new(HallowCheckpointV1 {
                    circle_global_order: hallow_replay::stamp_circle_global(),
                    expanded_damage_order: hallow_replay::stamp_checkpoint(),
                    original: Box::new(clean_original),
                    operation: operation.clone(),
                    answers: answers.to_vec(),
                    choice,
                    used_banner: runner.used_banner,
                }));
        } else if let GeneralChoiceV36::FakeAuraV50 { input, .. } = &choice {
            checkpoint
                .engine
                .linked_aura_operation_v1
                .pending_fake_aura_v50 = Some(Box::new(
                crate::fake_your_own_death_v50::return_aura::CheckpointV50 {
                    original: Box::new(clean_original),
                    operation: operation.clone(),
                    answers: answers.to_vec(),
                    input: *input,
                    choice,
                    used_banner: runner.used_banner,
                },
            ));
        } else if let Some(input) = runner.attachment_input_v48 {
            checkpoint
                .engine
                .linked_aura_operation_v1
                .pending_token_attachment_v48 = Some(Box::new(
                crate::season_token_attachment_v48::CheckpointV48 {
                    original: Box::new(clean_original),
                    operation: operation.clone(),
                    answers: answers.to_vec(),
                    choice,
                    input,
                    used_banner: runner.used_banner,
                },
            ));
        } else if let Some(operation_history_index) = runner.kinship_start {
            checkpoint
                .engine
                .linked_aura_operation_v1
                .pending_kinship_v1 =
                Some(Box::new(crate::banner_of_kinship_v1::entry::CheckpointV1 {
                    original: Box::new(clean_original),
                    operation: operation.clone(),
                    answers: answers.to_vec(),
                    choice,
                    operation_history_index,
                    used_banner: runner.used_banner,
                }));
        } else if runner.mage_start.is_some() || choice.replay_origin().is_some() {
            let confirmed_show_answers_sha256 = (!answers.is_empty()
                && matches!(&choice, GeneralChoiceV36::ShowAndTellV1 { choice, .. } if choice.physical.is_none()))
                .then(|| {
                    let mut digest = Sha256::new();
                    digest.update(b"mtg-kernel/show-and-tell-private-answers/v1");
                    digest.update(runner.original_sha256.as_bytes());
                    stream_json(&mut digest, &answers);
                    hex(&digest.finalize())
                });
            checkpoint
                .engine
                .linked_aura_operation_v1
                .pending_meddling_mage_v1 = Some(Box::new(mage_entry::CheckpointV1 {
                original: Box::new(clean_original),
                operation: operation.clone(),
                answers: answers.to_vec(),
                confirmed_show_answers_sha256,
                choice,
                operation_history_index: runner.mage_start,
                used_banner: runner.used_banner,
            }));
        } else if runner.used_banner {
            checkpoint
                .engine
                .linked_aura_operation_v1
                .pending_general_v36 = Some(Box::new(GeneralCheckpointV36 {
                original: Box::new(clean_original),
                operation: operation.clone(),
                answers: answers.to_vec(),
                choice,
                operation_history_index: match runner.banner_start {
                    Some(start) => start,
                    None => refuse_after!(checkpoint, "Banner checkpoint lost actual operation"),
                },
                genesis_current_slots_v69: current_slots.cloned(),
            }));
        } else {
            let GeneralChoiceV36::Host { choice, capture } = choice else {
                refuse_after!(checkpoint, "legacy host checkpoint changed kind");
            };
            let answers = match answers
                .iter()
                .map(|answer| match answer {
                    GeneralAnswerV36::Host(host) => Ok(host.clone()),
                    _ => Err("legacy host checkpoint contains color answer"),
                })
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(answers) => answers,
                Err(refusal) => refuse_after!(checkpoint, refusal),
            };
            checkpoint.engine.linked_aura_operation_v1.pending = Some(Box::new(CheckpointV1 {
                original: Box::new(clean_original),
                operation: operation.clone(),
                answers,
                choice,
                capture_history_index: capture,
            }));
        }
        let enclosed = crate::drake_hatcher_v1::custody::enclose(
            original,
            operation,
            answers,
            runner.used_banner,
            &mut checkpoint,
        );
        if let Some(halt) = settle_replayed_overrun(
            &mut checkpoint,
            validation_budget.as_deref_mut(),
            held_source,
        ) {
            return Ok((*checkpoint, Some(halt)));
        }
        if let Err(refusal) = enclosed {
            refuse_after!(checkpoint, refusal);
        }
        if dry_run_graveyard {
            if let Err(refusal) = crate::graveyard_order_v1::finish_dry_run_runner(&mut checkpoint)
            {
                refuse_after!(checkpoint, refusal);
            }
        }
        return Ok((*checkpoint, None));
    }
    let mut result = match result {
        Ok(result) => result,
        Err(refusal) => refuse_after!(staged, refusal),
    };
    // The operation is over: no crossing, no question and no refusal. A game
    // that halted can still come here, because the operation reports a halt as
    // its decision or only leaves it in the world. It keeps the world it halted
    // in. Before the journals, so nothing is written after a crossing in them.
    if staged.engine.halted.is_none() && !matches!(result, Some(Decision::Halted { .. })) {
        crate::engine::mark_held_payments(&mut staged, &held_face_down_payments, result.as_mut());
    }
    // Completion journals: each append propagates its crossing, so a
    // crossing at one stops before the next sort or append.
    if let Err(crossed) = complete_entry_journals(&mut staged, &runner) {
        match crossed {
            StopV1::Crossed(crossed) => {
                let halt = settle_replayed_crossing(
                    crossed,
                    &mut staged,
                    validation_budget.as_deref_mut(),
                    held_source,
                );
                return Ok((staged, Some(halt)));
            }
            StopV1::Refused(refusal) => refuse_after!(staged, refusal),
        }
    }
    let enclosed = if let Some(original) = original {
        crate::drake_hatcher_v1::custody::enclose(
            original,
            operation,
            answers,
            runner.used_banner,
            &mut staged,
        )
    } else {
        Ok(())
    };
    if let Some(halt) =
        settle_replayed_overrun(&mut staged, validation_budget.as_deref_mut(), held_source)
    {
        return Ok((staged, Some(halt)));
    }
    if let Err(refusal) = enclosed {
        refuse_after!(staged, refusal);
    }
    if dry_run_graveyard {
        if let Err(refusal) = crate::graveyard_order_v1::finish_dry_run_runner(&mut staged) {
            refuse_after!(staged, refusal);
        }
    }
    Ok((staged, result))
}

/// The completion journals of a finished entry operation, in order. Each
/// append returns its crossing to the replay, which settles it at once.
fn complete_entry_journals(staged: &mut GameState, runner: &RunnerV1) -> Result<(), StopV1> {
    use crate::step_bound_v1::append_v1;
    if runner.mage_plans.iter().any(|plan| !plan.committed) {
        return Err("Meddling Mage operation ended before its actual entry".into());
    }
    if let Some(operation) = runner.mage_start {
        mage_entry::record_metered(staged, mage_entry::JournalV1::Completed { operation })?;
    }
    if let Some(operation) = runner.kinship_start {
        if runner.kinship_plans.is_empty()
            || runner.kinship_plans.iter().any(|p| p.committed.is_none())
        {
            return Err("Kinship operation lost actual entries".into());
        }
        let mut entries: Vec<u32> = runner
            .kinship_plans
            .iter()
            .map(|p| p.committed.unwrap())
            .collect();
        entries.sort_unstable();
        append_v1(
            staged,
            CommittedEvent::KinshipEntryV1 {
                journal: Box::new(crate::banner_of_kinship_v1::entry::JournalV1::Completed {
                    operation,
                    entries,
                }),
            },
        )?;
    }
    if let Some(operation) = runner.banner_start {
        if runner.color_plans.is_empty()
            || runner
                .color_plans
                .iter()
                .any(|plan| plan.committed.is_none())
        {
            return Err("Banner operation ended without all actual entries".into());
        }
        let mut entries: Vec<u32> = runner
            .color_plans
            .iter()
            .map(|plan| plan.committed.unwrap())
            .collect();
        entries.sort_unstable();
        append_v1(
            staged,
            CommittedEvent::BannerEntryOperationCompletedV1 { operation, entries },
        )?;
    }
    Ok(())
}

/// The first unanswered return snapshots the exact departure point. Later
/// work may run only in the disposable candidate, never the published state.
pub(crate) fn request(state: &mut GameState, choice: HostChoiceV1) -> Result<bool, String> {
    hook_crossed(state)?;
    let at = crate::linked_aura_return_v1::record_capture(state, choice.clone())?;
    hook_crossed(state)?;
    let Some(host) = choose(state, choice.clone(), at)? else {
        return Ok(false);
    };
    let start = state.engine.event_history.len();
    crate::linked_aura_return_v1::answer(state, &choice, host)?;
    hook_crossed(state)?;
    record_answer(state, &choice, at, host, start)?;
    Ok(true)
}

fn record_answer(
    state: &mut GameState,
    choice: &HostChoiceV1,
    at: u64,
    host: EffectObjectBinding,
    start: usize,
) -> Result<(), String> {
    let returned = state
        .engine
        .event_history
        .range_v2(start..)
        .iter()
        .position(|event| {
            matches!(event,
        CommittedEvent::ZoneChange { object, from: crate::state::Zone::Exile,
            to: crate::state::Zone::Battlefield, .. } if *object == choice.aura.object)
        })
        .map(|offset| start + offset)
        .ok_or("linked Aura selected return did not actually occur")?;
    hook_append(
        state,
        CommittedEvent::BanishingAuraHostChosenV1 {
            capture_history_index: at,
            host,
            return_history_index: u64::try_from(returned).map_err(|_| "Aura return exceeds u64")?,
        },
    )?;
    Ok(())
}

/// Choosing does not move any returning member. In a simultaneous return all
/// menus are captured first, then owners answer in APNAP order (CR 610.3d).
fn choose(
    state: &mut GameState,
    choice: HostChoiceV1,
    at: u64,
) -> Result<Option<EffectObjectBinding>, String> {
    hook_crossed(state)?;
    crate::linked_aura_return_v1::validate(state, &choice)?;
    if choice.original_candidates.is_empty() {
        return Err("empty host menu must use the no-return path".into());
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("nonempty linked Aura return has no genuine operation owner")?;
    if runner.checkpoint.is_some() {
        return Ok(None);
    }
    if let Some(answer) = runner.answers.get(runner.cursor).cloned() {
        let GeneralAnswerV36::Host(answer) = answer else {
            return Err("entry replay changed its confirmed choice kind".into());
        };
        if answer.choice != choice || !choice.original_candidates.contains(&answer.host) {
            return Err("linked Aura replay changed an already committed owner answer".into());
        }
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        Ok(Some(answer.host))
    } else {
        let mut snapshot = checkpoint_snapshot(state)?;
        // The genuine resolving row was removed by the ordinary engine before
        // its effects. Borrow that original row for visible stack membership
        // during the owner choice; never reconstruct a fabricated definition.
        let runner = state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .unwrap();
        if let Some(original) = runner.original_stack.last() {
            let absent = !snapshot
                .stack
                .iter()
                .any(|item| item.v4.stack_item_id == original.v4.stack_item_id);
            let departed =
                row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
            if absent && !departed {
                snapshot.stack.insert(
                    runner
                        .original_stack
                        .len()
                        .saturating_sub(1)
                        .min(snapshot.stack.len()),
                    original.clone(),
                );
            }
        }
        snapshot.engine.linked_aura_operation_v1 = StateV1::default();
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .checkpoint = Some((
            Box::new(snapshot),
            GeneralChoiceV36::Host {
                choice,
                capture: at,
            },
        ));
        Ok(None)
    }
}

/// All selected until-event effects triggered by the same event return in one
/// entry batch. A creature entering in that batch cannot be a chosen Aura host
/// because host legality is determined before any member enters (303.4f).
///
/// A crossing inside returns at once as the typed signal: no further
/// capture, owner choice, checkpoint copy, batch, answer receipt or expiry
/// runs, and the caller stops too.
pub(crate) fn return_departures(
    state: &mut GameState,
    departures: &[(crate::ids::ObjectId, u32)],
) -> crate::step_bound_v1::ChargeV1 {
    use crate::banishing_light_v1::NoReturnV1;
    use crate::state::Zone;
    crate::step_bound_v1::crossed_v1(state)?;
    let mut records = Vec::new();
    state.engine.linked_exile_records.retain(|record| {
        let selected = batched_return_source(record.source.card_def)
            && departures.contains(&(record.source.source, record.source.zone_change_count));
        if selected {
            records.push(*record);
        }
        !selected
    });
    if records.is_empty() {
        return Ok(());
    }
    let result = (|| -> Result<(), String> {
        let mut reasons = vec![None; records.len()];
        let mut choices = Vec::new();
        for (index, record) in records.iter().copied().enumerate() {
            // Starcage links only nontokens. Banishing Light records tokens
            // and owns the additional history used for Aura choices.
            let banishing = crate::banishing_light_v1::owns_definition(record.source.card_def);
            if banishing && crate::banishing_light_v1::original_token(state, record)? {
                reasons[index] = Some(NoReturnV1::TokenCannotReturn);
            } else if !state.objects.try_get(record.exiled).is_some_and(|live| {
                live.zone == Zone::Exile
                    && live.zone_change_count == record.exiled_zone_change_count
                    && state.exile.contains(&record.exiled)
            }) {
                reasons[index] = Some(NoReturnV1::RecipientDeparted);
            } else if banishing
                && crate::card_def::CARD_DEFS[state.objects.get(record.exiled).card_def as usize]
                    .attachment
                    .is_some()
            {
                let choice = crate::linked_aura_return_v1::prepare(state, record)?;
                choices.push((index, choice));
            }
        }
        // Preserve same-owner source order; opposite owners follow APNAP,
        // independently of the order in which source departures were listed.
        choices.sort_by_key(|(_, choice)| choice.owner != state.active_player);
        let mut captured = Vec::new();
        for (index, choice) in choices {
            let at = crate::linked_aura_return_v1::record_capture(state, choice.clone())?;
            // A capture append may be the crossing: refuse before the next
            // capture, any owner choice or its checkpoint copy.
            hook_crossed(state)?;
            if choice.original_candidates.is_empty() {
                reasons[index] = Some(NoReturnV1::AuraNoLegalHost {
                    capture_history_index: at,
                });
            } else {
                captured.push((index, choice, at));
            }
        }
        let mut selected = Vec::new();
        for (index, choice, at) in captured {
            let Some(host) = choose(state, choice.clone(), at)? else {
                return Ok(());
            };
            selected.push((index, choice, at, host));
        }
        let start = state.engine.event_history.len();
        let events = records
            .iter()
            .enumerate()
            .filter(|(index, _)| reasons[*index].is_none())
            .map(|(_, record)| {
                ProposedEvent::zone_change_preserving_known_identity(
                    record.exiled,
                    Zone::Battlefield,
                )
            })
            .collect();
        let attachments = selected
            .iter()
            .map(|(_, choice, _, host)| (choice.aura, *host))
            .collect();
        crate::event::batch_with_linked_aura_attachments_v1(state, events, attachments)
            .map_err(crate::step_bound_v1::BoundCrossedV1::defer_to_replay)?;
        for (_, choice, at, host) in selected {
            record_answer(state, &choice, at, host, start)?;
        }
        for (record, reason) in records.into_iter().zip(reasons) {
            hook_crossed(state)?;
            crate::banishing_light_v1::record_expiry(state, record, start, reason);
        }
        hook_crossed(state)
    })();
    match result.map_err(|refusal| crate::step_bound_v1::classify_refusal_v1(state, refusal)) {
        Ok(()) => Ok(()),
        // The latched crossing returns to the caller, which stops.
        Err(StopV1::Crossed(crossed)) => Err(crossed),
        Err(StopV1::Refused(_)) => {
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                departures[0].0,
            ));
            Ok(())
        }
    }
}

fn validate_checkpoint_owners(state: &GameState) -> Result<(), String> {
    let owners = usize::from(
        state
            .engine
            .linked_aura_operation_v1
            .pending_hallow_v1
            .is_some(),
    ) + usize::from(
        state
            .engine
            .linked_aura_operation_v1
            .pending_kinship_v1
            .is_some(),
    ) + usize::from(state.engine.linked_aura_operation_v1.pending.is_some())
        + usize::from(
            state
                .engine
                .linked_aura_operation_v1
                .pending_general_v36
                .is_some(),
        )
        + usize::from(crate::season_token_attachment_v48::pending(state).is_some())
        + usize::from(crate::fake_your_own_death_v50::return_aura::pending(state).is_some())
        + usize::from(
            state
                .engine
                .linked_aura_operation_v1
                .pending_meddling_mage_v1
                .is_some(),
        );
    if owners > 1 || (owners != 0 && locally_owned(state)) {
        return Err("entry checkpoint has multiple or synchronous owners".into());
    }
    if owners == 0 && state.engine.linked_aura_operation_v1.damage_order.is_some() {
        return Err("entry checkpoint damage order has no owner".into());
    }
    Ok(())
}

thread_local! {
    static PREFLIGHT_CHECKPOINT: std::cell::Cell<Option<*const GameState>> =
        const { std::cell::Cell::new(None) };
}

struct PreflightCheckpoint(Option<*const GameState>);

impl Drop for PreflightCheckpoint {
    fn drop(&mut self) {
        PREFLIGHT_CHECKPOINT.with(|current| current.set(self.0));
    }
}

/// Borrow an already authenticated checkpoint for one preflight. Only the
/// same world can reuse it. Nested checks of original or staged worlds still
/// authenticate those worlds, and the caller ends the scope before applying
/// an answer.
pub(crate) fn preflight_with_validated_checkpoint<T>(
    state: &mut GameState,
    check: impl FnOnce(&mut GameState) -> T,
) -> T {
    let _scope = PreflightCheckpoint(
        PREFLIGHT_CHECKPOINT.with(|current| current.replace(Some(std::ptr::from_ref(&*state)))),
    );
    check(state)
}

/// Complete checkpoint reconstruction authenticates source incarnation,
/// owner, menu, already committed choices, actual journal and operation tail.
pub fn validate(state: &GameState) -> Result<(), String> {
    // Round 23 (audit finding 3): an interval that already crossed refuses
    // before the checkpoint lookup or any detached replay (a fresh replay
    // budget would otherwise scan the journals and rebuild the origin).
    // Round 24: before the preflight's cached success too.
    crate::step_bound_v1::refuse_crossed_unsettled_v1(state)?;
    if PREFLIGHT_CHECKPOINT.with(|current| current.get() == Some(std::ptr::from_ref(state))) {
        return Ok(());
    }
    let mut replay = ValidationReplayV1::default();
    if !has_pending(state) {
        return validate_in_order(state, &mut replay).map(|_| ());
    }
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    marker
        .unwrap_or(hallow_replay::Order::Expanded)
        .with(marker, || validate_in_order(state, &mut replay))
        .map(|_| ())
}

/// [`validate`] on a budget of its own that is kept, so that a replay that
/// reached the step limit is told apart from one that ends in another game
/// (#1837). [`validate`] refuses both alike.
pub(crate) fn check_question_v1(state: &GameState) -> crate::graveyard_order_v1::QuestionCheckV1 {
    use crate::graveyard_order_v1::QuestionCheckV1;

    if crate::step_bound_v1::crossed_v1(state).is_err() {
        return QuestionCheckV1::StepLimit;
    }
    if !has_pending(state) {
        return QuestionCheckV1::Different;
    }
    if PREFLIGHT_CHECKPOINT.with(|current| current.get() == Some(std::ptr::from_ref(state))) {
        return QuestionCheckV1::Genuine;
    }
    let mut replay = ValidationReplayV1(Some(Default::default()));
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    let validation = marker
        .unwrap_or(hallow_replay::Order::Expanded)
        .with(marker, || validate_in_order(state, &mut replay));
    if replay.exhausted() {
        QuestionCheckV1::StepLimit
    } else if validation.is_ok() {
        QuestionCheckV1::Genuine
    } else {
        QuestionCheckV1::Different
    }
}

fn validate_for_driver(state: &mut GameState) -> Result<Option<hallow_replay::Order>, String> {
    let mut replay = ValidationReplayV1(Some(state.engine.event_history.step_budget_v1()));
    let result = validate_in_order(state, &mut replay);
    // Round 24 (the round-23 review's finding 3): the error is checked against
    // the replay's own budget, which produced it, before the carry settles
    // that budget into the world.
    if let Err(refusal) = &result {
        crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(replay.0, refusal);
    }
    crate::step_bound_v1::carry_replay_budget_v1(state, replay.0.unwrap());
    // Round 23 (audit finding 9): then classified against the carried meter,
    // before either driver caller branches.
    if let Err(refusal) = &result {
        let _ = crate::step_bound_v1::crossing_from_error_v1(refusal, state);
    }
    result
}

fn validate_in_order(
    state: &GameState,
    replay: &mut ValidationReplayV1,
) -> Result<Option<hallow_replay::Order>, String> {
    validate_checkpoint_owners(state)?;
    if let Some(pending) = &state.engine.linked_aura_operation_v1.pending_hallow_v1 {
        return hallow_replay::recorded_order(state, pending, replay).map(Some);
    }
    validate_entry_checkpoint(state, replay)?;
    Ok(None)
}

fn validate_entry_checkpoint(
    state: &GameState,
    replay: &mut ValidationReplayV1,
) -> Result<(), String> {
    if let Some(pending) = &state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
    {
        let names_v2 = if let Some(original_sha256) = pending.choice.replay_origin() {
            if pending.operation_history_index.is_some()
                || !origin_digest_matches(original_sha256, &pending.original)
            {
                return Err("Metamorph copy checkpoint changed its original operation".into());
            }
            true
        } else {
            let started = pending
                .operation_history_index
                .and_then(|at| mage_entry::journal(state, at));
            let names_v2 = matches!(
                started,
                Some(mage_entry::JournalV1::StartedWithNamesV2 { .. })
            );
            match started {
                Some(
                    mage_entry::JournalV1::Started {
                        operation,
                        original_sha256,
                    }
                    | mage_entry::JournalV1::StartedWithNamesV2 {
                        operation,
                        original_sha256,
                    },
                ) if **operation == pending.operation
                    && origin_digest_matches(original_sha256, &pending.original) => {}
                _ => return Err("Meddling Mage checkpoint lost its original operation".into()),
            }
            names_v2
        };
        return as_recorded_in_replay(replay, |replay| {
            let expected = replay.rebuild(
                &pending.original,
                &pending.operation,
                &pending.answers,
                pending.used_banner,
                None,
                Some(names_v2),
            )?;
            if expected != *state {
                return Err("Meddling Mage checkpoint, entrant or original choice changed".into());
            }
            Ok(())
        });
    }
    if let Some(p) = &state.engine.linked_aura_operation_v1.pending_kinship_v1 {
        if !matches!(crate::banner_of_kinship_v1::entry::journal(state,p.operation_history_index),Some(crate::banner_of_kinship_v1::entry::JournalV1::Started{operation,original_sha256:digest}) if **operation==p.operation && origin_digest_matches(digest, &p.original))
        {
            return Err("Kinship checkpoint lost independently committed operation".into());
        }
        return as_recorded_in_replay(replay, |replay| {
            let expected = replay.rebuild(
                &p.original,
                &p.operation,
                &p.answers,
                p.used_banner,
                None,
                None,
            )?;
            if expected != *state
                || expected
                    .engine
                    .linked_aura_operation_v1
                    .pending_kinship_v1
                    .is_none()
            {
                return Err(
                    "Kinship checkpoint/source/proposal/scene/stack/answers changed".into(),
                );
            }
            Ok(())
        });
    }
    if let Some(pending) = crate::fake_your_own_death_v50::return_aura::pending(state) {
        if !matches!(state.engine.event_history.get(pending.input as usize),
            Some(CommittedEvent::FakeJournalV50 { journal }) if matches!(journal.as_ref(),
                crate::fake_your_own_death_v50::spell_custody::JournalV50::AuraReturnInput { input }
                    if input.original == pending.original && input.operation == pending.operation
                        && input.prior_answers == pending.answers
                        && pending.choice == (GeneralChoiceV36::FakeAuraV50 {
                            choice: Box::new(input.choice.clone()), input: pending.input })))
        {
            return Err("Fake Aura checkpoint lost independently committed original input".into());
        }
        return as_recorded_in_replay(replay, |replay| {
            let expected = replay.rebuild(
                &pending.original,
                &pending.operation,
                &pending.answers,
                pending.used_banner,
                None,
                None,
            )?;
            if expected != *state
                || crate::fake_your_own_death_v50::return_aura::pending(&expected).is_none()
            {
                return Err(
                    "Fake Aura checkpoint changed original operation, source, menu or prior answers"
                        .into(),
                );
            }
            Ok(())
        });
    }
    if let Some(pending) = crate::season_token_attachment_v48::pending(state) {
        if locally_owned(state)
            || state.engine.linked_aura_operation_v1.pending.is_some()
            || state
                .engine
                .linked_aura_operation_v1
                .pending_general_v36
                .is_some()
        {
            return Err("token attachment checkpoint has another owner".into());
        }
        if !matches!(state.engine.event_history.get(pending.input as usize), Some(CommittedEvent::TokenAttachmentJournalV48 { journal }) if matches!(journal.as_ref(), crate::season_token_attachment_v48::JournalV48::Input { input } if input.original==pending.original && input.operation==pending.operation))
        {
            return Err("token attachment checkpoint lost independent original input".into());
        }
        as_recorded_in_replay(replay, |replay| {
            let expected = replay.rebuild(
                &pending.original,
                &pending.operation,
                &pending.answers,
                pending.used_banner,
                None,
                None,
            )?;
            if expected != *state
                || crate::season_token_attachment_v48::pending(&expected).is_none()
            {
                return Err(
                    "token attachment checkpoint changed original operation or confirmed answers"
                        .into(),
                );
            }
            Ok(())
        })?;
        return Ok(());
    }
    if let Some(pending) = state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
    {
        if locally_owned(state) || state.engine.linked_aura_operation_v1.pending.is_some() {
            return Err("Banner checkpoint has foreign runtime/second owner".into());
        }
        if !matches!(state.engine.event_history.get(pending.operation_history_index as usize), Some(CommittedEvent::BannerEntryOperationStartedV1 { operation, original_sha256: digest }) if **operation == pending.operation && origin_digest_matches(digest, &pending.original))
        {
            return Err("Banner checkpoint lost independently committed operation".into());
        }
        return as_recorded_in_replay(replay, |replay| {
            let expected = replay.rebuild(
                &pending.original,
                &pending.operation,
                &pending.answers,
                true,
                pending.genesis_current_slots_v69.as_ref(),
                None,
            )?;
            if expected != *state || !has_banner_pending(&expected) {
                return Err("Banner checkpoint/original operation changed".into());
            }
            Ok(())
        });
    }
    let Some(pending) = state.engine.linked_aura_operation_v1.pending.as_ref() else {
        return Ok(());
    };
    if locally_owned(state) || pending.choice.original_candidates.is_empty() {
        return Err("linked Aura public checkpoint has invalid ownership".into());
    }
    let start = pending.original.engine.event_history.len();
    if !matches!(state.engine.event_history.get(start),Some(CommittedEvent::BanishingAuraOperationStartedV1 {operation,original_sha256:digest})
        if **operation==pending.operation && origin_digest_matches(digest, &pending.original))
    {
        return Err(
            "linked Aura checkpoint lost its independently committed original operation".into(),
        );
    }
    as_recorded_in_replay(replay, |replay| {
        let answers: Vec<_> = pending
            .answers
            .iter()
            .cloned()
            .map(GeneralAnswerV36::Host)
            .collect();
        let expected = replay.rebuild(
            &pending.original,
            &pending.operation,
            &answers,
            false,
            None,
            None,
        )?;
        if expected != *state || !has_pending(&expected) {
            return Err("linked Aura checkpoint or genuine operation binding changed".into());
        }
        Ok(())
    })
}
fn hallow_decision_source(choice: &HallowChoiceV1) -> crate::ids::ObjectId {
    choice
        .redirect_sources
        .as_ref()
        .map_or(choice.damage.source, |redirect| redirect.receiver.object)
}

fn general_choice_source(choice: &GeneralChoiceV36) -> Option<crate::ids::ObjectId> {
    let entering = |proposal: &ProposedEvent| match proposal {
        ProposedEvent::ZoneChange(change) => Some(change.object),
        // A token's as-enters choice can precede its object allocation.
        _ => None,
    };
    match choice {
        GeneralChoiceV36::Host { choice, .. } => Some(choice.aura.object),
        GeneralChoiceV36::Color { choice, .. } => entering(&choice.proposal),
        GeneralChoiceV36::TokenEquipmentV48 { choice, .. } => Some(choice.source.source),
        GeneralChoiceV36::FakeAuraV50 { choice, .. } => Some(choice.aura.object),
        GeneralChoiceV36::KinshipV1 { choice, .. } => entering(&choice.proposal),
        GeneralChoiceV36::MeddlingMageV1 { choice, .. } => entering(&choice.proposal),
        GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. }
        | GeneralChoiceV36::VialMetamorphV1 { choice, .. } => Some(choice.decision_source()),
        GeneralChoiceV36::ShowAndTellV1 { choice, .. } => {
            Some(choice.physical.unwrap_or(choice.producer).source)
        }
        GeneralChoiceV36::HallowV1 { choice } => Some(hallow_decision_source(choice)),
        GeneralChoiceV36::CopyEntryOptionV1 { choice, .. } => Some(choice.physical.source),
        #[cfg(feature = "popular-202612-fixtures")]
        GeneralChoiceV36::ExileOrderV1 { choice, .. } => Some(choice.source),
    }
}

pub(crate) fn pending_decision_source_v1(state: &GameState) -> Option<crate::ids::ObjectId> {
    let linked = &state.engine.linked_aura_operation_v1;
    if let Some(pending) = &linked.pending_hallow_v1 {
        return Some(hallow_decision_source(&pending.choice));
    }
    let choice = linked
        .pending_meddling_mage_v1
        .as_ref()
        .map(|pending| &pending.choice)
        .or_else(|| {
            linked
                .pending_kinship_v1
                .as_ref()
                .map(|pending| &pending.choice)
        })
        .or_else(|| {
            linked
                .pending_fake_aura_v50
                .as_ref()
                .map(|pending| &pending.choice)
        })
        .or_else(|| {
            linked
                .pending_token_attachment_v48
                .as_ref()
                .map(|pending| &pending.choice)
        })
        .or_else(|| {
            linked
                .pending_general_v36
                .as_ref()
                .map(|pending| &pending.choice)
        });
    match choice {
        Some(choice) => general_choice_source(choice),
        None => linked
            .pending
            .as_ref()
            .map(|pending| pending.choice.aura.object),
    }
}

fn decision(state: &GameState) -> Result<Decision, String> {
    if let Some(pending) = &state.engine.linked_aura_operation_v1.pending_hallow_v1 {
        return Ok(hallow_decision(&pending.choice));
    }
    if let Some(pending) = &state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
    {
        return equipment_decision_v48(&pending.choice);
    }
    if let Some(p) = &state.engine.linked_aura_operation_v1.pending_kinship_v1 {
        return equipment_decision_v48(&p.choice);
    }
    if let Some(pending) = crate::fake_your_own_death_v50::return_aura::pending(state) {
        let GeneralChoiceV36::FakeAuraV50 { choice, .. } = &pending.choice else {
            return Err("Fake Aura checkpoint changed choice kind".into());
        };
        return Ok(Decision::ChooseEffectTargets {
            player: choice.owner,
            source: choice.aura.object,
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
            can_finish: false,
            legal_targets: choice
                .candidates
                .iter()
                .map(|host| Target::Object(host.object))
                .collect(),
        });
    }
    if let Some(pending) = crate::season_token_attachment_v48::pending(state) {
        return equipment_decision_v48(&pending.choice);
    }
    if let Some(pending) = state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
    {
        return Ok(match &pending.choice {
            #[cfg(feature = "popular-202612-fixtures")]
            GeneralChoiceV36::ExileOrderV1 { .. } => {
                return Err("exile order cannot use a Banner checkpoint".into())
            }
            GeneralChoiceV36::TokenEquipmentV48 { .. }
            | GeneralChoiceV36::FakeAuraV50 { .. }
            | GeneralChoiceV36::KinshipV1 { .. }
            | GeneralChoiceV36::MeddlingMageV1 { .. }
            | GeneralChoiceV36::ReanimateMetamorphV1 { .. }
            | GeneralChoiceV36::VialMetamorphV1 { .. }
            | GeneralChoiceV36::ShowAndTellV1 { .. }
            | GeneralChoiceV36::CopyEntryOptionV1 { .. }
            | GeneralChoiceV36::HallowV1 { .. } => {
                return Err("successor choice cannot use frozen Banner checkpoint".into())
            }
            GeneralChoiceV36::Color { choice, .. } => Decision::ChooseEntryColorV36 {
                player: choice.controller,
                entry_ordinal: choice.ordinal,
                colors: crate::heraldic_banner_v1::COLORS,
            },
            GeneralChoiceV36::Host { choice, .. } => Decision::ChooseEffectTargets {
                player: choice.owner,
                source: choice.aura.object,
                selected_count: 0,
                min_targets: 1,
                max_targets: 1,
                can_finish: false,
                legal_targets: choice
                    .original_candidates
                    .iter()
                    .map(|binding| Target::Object(binding.object))
                    .collect(),
            },
        });
    }

    let pending = state
        .engine
        .linked_aura_operation_v1
        .pending
        .as_ref()
        .ok_or("linked Aura choice is absent")?;
    Ok(Decision::ChooseEffectTargets {
        player: pending.choice.owner,
        source: pending.choice.aura.object,
        selected_count: 0,
        min_targets: 1,
        max_targets: 1,
        can_finish: false,
        legal_targets: pending
            .choice
            .original_candidates
            .iter()
            .map(|binding| Target::Object(binding.object))
            .collect(),
    })
}
/// Read the saved choice without building a decision or narrowing a menu length.
fn saved_choice_offers(state: &GameState, action: &Action) -> bool {
    let owner = &state.engine.linked_aura_operation_v1;
    if let Some(pending) = &owner.pending_hallow_v1 {
        return hallow_choice_offers(&pending.choice, action);
    }
    if let Some(pending) = &owner.pending_meddling_mage_v1 {
        return general_choice_offers(&pending.choice, action);
    }
    if let Some(pending) = &owner.pending_kinship_v1 {
        return general_choice_offers(&pending.choice, action);
    }
    if let Some(pending) = crate::fake_your_own_death_v50::return_aura::pending(state) {
        return matches!(pending.choice, GeneralChoiceV36::FakeAuraV50 { .. })
            && general_choice_offers(&pending.choice, action);
    }
    if let Some(pending) = crate::season_token_attachment_v48::pending(state) {
        return general_choice_offers(&pending.choice, action);
    }
    if let Some(pending) = &owner.pending_general_v36 {
        return matches!(
            pending.choice,
            GeneralChoiceV36::Color { .. } | GeneralChoiceV36::Host { .. }
        ) && general_choice_offers(&pending.choice, action);
    }
    matches!((&owner.pending, action),
        (Some(pending), Action::ChooseEffectTarget(Target::Object(id)))
            if pending.choice.original_candidates.iter().any(|binding| binding.object == *id))
}

fn hallow_choice_offers(choice: &HallowChoiceV1, action: &Action) -> bool {
    if let Some(redirect) = &choice.redirect_sources {
        return matches!(action, Action::ChooseEffectTarget(Target::Object(id))
            if redirect.sources.iter().any(|source| source.object == *id));
    }
    if choice.mixed() {
        return matches!(action, Action::ChooseEffectOption(index) if *index < hallow_option_count(choice));
    }
    matches!(action, Action::ChooseEffectTarget(Target::Player(player))
        if choice.beneficiaries.contains(player))
}

fn general_choice_offers(choice: &GeneralChoiceV36, action: &Action) -> bool {
    match (choice, action) {
        #[cfg(feature = "popular-202612-fixtures")]
        (GeneralChoiceV36::ExileOrderV1 { choice, .. }, Action::ChooseEffectOption(index)) => {
            choice.outcomes.get(usize::from(*index)).is_some()
        }
        (GeneralChoiceV36::CopyEntryOptionV1 { choice, .. }, Action::ChooseEffectOption(index)) => {
            choice.options.get(usize::from(*index)).is_some()
        }
        (GeneralChoiceV36::HallowV1 { choice }, action) => hallow_choice_offers(choice, action),
        (GeneralChoiceV36::MeddlingMageV1 { choice, group }, Action::ChooseEffectOption(index)) => {
            mage_entry::valid_index(choice, *group, *index)
        }
        (
            GeneralChoiceV36::ShowAndTellV1 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => choice.candidates.iter().any(|source| source.source == *id),
        (
            GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. }
            | GeneralChoiceV36::VialMetamorphV1 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => choice.candidates.iter().any(|source| source.source == *id),
        (
            GeneralChoiceV36::ShowAndTellV1 { .. }
            | GeneralChoiceV36::ReanimateMetamorphV1 { .. }
            | GeneralChoiceV36::VialMetamorphV1 { .. },
            Action::FinishEffectSelection,
        ) => true,
        (GeneralChoiceV36::KinshipV1 { .. }, Action::ChooseEffectOption(index)) => {
            crate::creature_types_v60::CreatureTypeV60::engine_choice(*index).is_some()
        }
        (
            GeneralChoiceV36::FakeAuraV50 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => choice.candidates.iter().any(|host| host.object == *id),
        (
            GeneralChoiceV36::TokenEquipmentV48 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => choice
            .candidates
            .iter()
            .any(|candidate| candidate.object == *id),
        (GeneralChoiceV36::Host { choice, .. }, Action::ChooseEffectTarget(Target::Object(id))) => {
            choice
                .original_candidates
                .iter()
                .any(|binding| binding.object == *id)
        }
        (GeneralChoiceV36::Color { .. }, Action::ChooseEffectOption(index)) => {
            crate::heraldic_banner_v1::COLORS
                .get(usize::from(*index))
                .is_some()
        }
        _ => false,
    }
}

pub(crate) struct ValidatedAnswer(Option<hallow_replay::Order>);

pub(crate) fn step_with_validation(
    state: &mut GameState,
    action: Action,
    apply: impl FnOnce(&mut GameState, Action, Option<ValidatedAnswer>) -> Result<(), String>,
) -> Result<(), String> {
    if !has_pending(state) {
        return apply(state, action, None);
    }
    // An unoffered action cannot consume the interval, even if authenticating
    // the checkpoint would cross the limit before replay sees the answer.
    // The driver exposes a native combat menu before this owner's menu, so
    // that route reads its own saved menu, and the checkpoint is still
    // authenticated under the meter before the combat answer applies.
    if crate::twinflame_tyrant_v1::combat::native_route(state) {
        if !crate::twinflame_tyrant_v1::combat::saved_menu_offers(state, &action) {
            return Err("answer is outside the current combat menu".into());
        }
    } else if !saved_choice_offers(state, &action) {
        return Err("answer is outside the current linked operation menu".into());
    }
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    let order = marker
        .unwrap_or(hallow_replay::Order::Expanded)
        .with(marker, || validate_for_driver(state));
    if pending_bound_halt(state).is_some() {
        return Ok(());
    }
    // An issued answer this owner then refuses keeps the same decision open,
    // and the validation it ran still counts against the interval.
    order.and_then(|order| apply(state, action, Some(ValidatedAnswer(order))))
}

pub(crate) fn apply_step(
    state: &mut GameState,
    action: Action,
    validated: Option<ValidatedAnswer>,
) -> Result<(), String> {
    let Some(ValidatedAnswer(order)) = validated else {
        return step_in_order(state, action, None, false);
    };
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    marker
        .unwrap_or(hallow_replay::Order::Expanded)
        .with(marker, || {
            // The read-only checks before the answer may authenticate this
            // same checkpoint again. Reuse the metered authentication for
            // them, then leave its scope before the answer replaces the world.
            preflight_with_validated_checkpoint(state, |state| answer_checks(state))?;
            step_in_order(state, action, order, true)
        })
}

/// The read-only checks `step_in_order` applies before the branch it selects.
fn answer_checks(state: &GameState) -> Result<(), String> {
    let owner = &state.engine.linked_aura_operation_v1;
    if owner.pending_hallow_v1.is_some() {
        return Ok(());
    }
    crate::event::validate_copied_token_abilities_v1(state)?;
    mage_entry::validate_retained(state)?;
    if owner.pending_meddling_mage_v1.is_some()
        || owner.pending_kinship_v1.is_some()
        || crate::fake_your_own_death_v50::return_aura::pending(state).is_some()
        || crate::season_token_attachment_v48::pending(state).is_some()
        || owner.pending_general_v36.is_some()
    {
        return Ok(());
    }
    crate::heraldic_banner_v1::validate_state(state)?;
    crate::banner_of_kinship_v1::entry::validate_state(state)
}

fn step_in_order(
    state: &mut GameState,
    action: Action,
    hallow_order: Option<hallow_replay::Order>,
    checked: bool,
) -> Result<(), String> {
    if !checked {
        answer_checks(state)?;
    }
    if let Some(pending) = &state.engine.linked_aura_operation_v1.pending_hallow_v1 {
        let order = hallow_order.expect("validated Hallow order");
        let prevention = match action {
            Action::ChooseEffectTarget(Target::Object(id))
                if pending.choice.redirect_sources.is_some() =>
            {
                let source = pending
                    .choice
                    .redirect_sources
                    .as_ref()
                    .unwrap()
                    .sources
                    .iter()
                    .find(|source| source.object == id)
                    .ok_or("damage source is outside the redirect menu")?;
                HallowPreventionV1::RedirectSource(*source)
            }
            Action::ChooseEffectTarget(Target::Player(beneficiary)) if !pending.choice.mixed() => {
                HallowPreventionV1::Hallow(beneficiary)
            }
            Action::ChooseEffectOption(option) if pending.choice.mixed() => pending
                .choice
                .option(option)
                .ok_or("Hallow prevention effect is outside its captured menu")?,
            _ => return Err("Hallow requires one of its offered prevention effects".into()),
        };
        if !pending.choice.allows(prevention) {
            return Err("Hallow prevention effect is outside its captured menu".into());
        }
        let mut answers = pending.answers.clone();
        answers.push(GeneralAnswerV36::HallowV1 {
            choice: pending.choice.clone(),
            prevention,
        });
        let marker = state.engine.linked_aura_operation_v1.damage_order;
        let replayed = order.with(marker, || {
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &answers,
                pending.used_banner,
                None,
            )
        });
        let ReplayedV1 { replayed, meter } = replayed;
        let (mut next, _) = match replayed {
            Ok(replayed) => replayed,
            Err(stop) => {
                return install_replayed(
                    state,
                    ReplayedV1 {
                        replayed: Err(stop),
                        meter,
                    },
                )
            }
        };
        if marker.is_none()
            && order != hallow_replay::Order::Expanded
            && has_pending(&next)
            && next
                .engine
                .linked_aura_operation_v1
                .pending_hallow_v1
                .is_none()
        {
            next.engine.linked_aura_operation_v1.damage_order = Some(order);
        }
        *state = next;
        return Ok(());
    }
    if let Some(pending) = &state
        .engine
        .linked_aura_operation_v1
        .pending_meddling_mage_v1
    {
        let answer = answer_equipment_checkpoint_v48(&pending.choice, action)?;
        let mut answers = pending.answers.clone();
        answers.push(answer);
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &answers,
                pending.used_banner,
                None,
            ),
        );
    }
    if let Some(p) = &state.engine.linked_aura_operation_v1.pending_kinship_v1 {
        let answer = answer_equipment_checkpoint_v48(&p.choice, action)?;
        let mut answers = p.answers.clone();
        answers.push(answer);
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &p.original,
                &p.operation,
                &answers,
                p.used_banner,
                None,
            ),
        );
    }
    if let Some(pending) = crate::fake_your_own_death_v50::return_aura::pending(state) {
        let answer = answer_equipment_checkpoint_v48(&pending.choice, action)?;
        let mut answers = pending.answers.clone();
        answers.push(answer);
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &answers,
                pending.used_banner,
                None,
            ),
        );
    }
    if let Some(pending) = crate::season_token_attachment_v48::pending(state) {
        let answer = answer_equipment_checkpoint_v48(&pending.choice, action)?;
        let mut answers = pending.answers.clone();
        answers.push(answer);
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &answers,
                pending.used_banner,
                None,
            ),
        );
    }
    if let Some(pending) = state
        .engine
        .linked_aura_operation_v1
        .pending_general_v36
        .as_ref()
    {
        let answer = match (&pending.choice, action) {
            (GeneralChoiceV36::Color { choice, .. }, Action::ChooseEffectOption(index)) => {
                GeneralAnswerV36::Color {
                    choice: choice.clone(),
                    color: *crate::heraldic_banner_v1::COLORS
                        .get(index as usize)
                        .ok_or("color index outside WUBRG")?,
                }
            }
            (
                GeneralChoiceV36::Host { choice, .. },
                Action::ChooseEffectTarget(Target::Object(id)),
            ) => GeneralAnswerV36::Host(AnswerV1 {
                choice: choice.clone(),
                host: *choice
                    .original_candidates
                    .iter()
                    .find(|binding| binding.object == id)
                    .ok_or("host outside original entry menu")?,
            }),
            _ => {
                return Err(
                    "only the exact pre-entry owner choice may advance this operation".into(),
                )
            }
        };
        let mut answers = pending.answers.clone();
        answers.push(answer);
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &answers,
                true,
                pending.genesis_current_slots_v69.as_ref(),
            ),
        );
    }
    if locally_owned(state) || (!has_pending(state) && !potential_operation(state)) {
        return crate::engine::step_without_linked_aura_v1(state, action);
    }
    if let Some(pending) = state.engine.linked_aura_operation_v1.pending.as_ref() {
        let Action::ChooseEffectTarget(Target::Object(host)) = action else {
            return Err("only the Aura owner may choose its untargeted legal attachment".into());
        };
        let binding = pending
            .choice
            .original_candidates
            .iter()
            .find(|binding| binding.object == host)
            .copied()
            .ok_or("linked Aura attachment is outside the current exact menu")?;
        let mut answers = pending.answers.clone();
        answers.push(AnswerV1 {
            choice: pending.choice.clone(),
            host: binding,
        });
        let general_answers: Vec<GeneralAnswerV36> =
            answers.into_iter().map(GeneralAnswerV36::Host).collect();
        return install_replayed(
            state,
            replay_pending_step_v1(
                state,
                &pending.original,
                &pending.operation,
                &general_answers,
                false,
                None,
            ),
        );
    }
    // A fresh Step's start append can be its first charge: `engine::step`
    // admitted the action against the issued decision before any charge.
    let replayed = replay_live_v1(state, &OperationV1::Step(action));
    install_replayed(state, replayed)
}

/// The live boundary of a replayed driver answer. A crossing settles on the
/// live world (the replay staged nothing); a replayed world replaces it.
fn install_replayed(state: &mut GameState, answer: ReplayedV1) -> Result<(), String> {
    match answer.replayed {
        Ok((next, _)) => {
            *state = next;
            Ok(())
        }
        Err(StopV1::Crossed(crossed)) => {
            crossed.settle(state);
            Ok(())
        }
        Err(StopV1::Refused(refusal)) => {
            // Round 24: checked against the replay's meter, which produced the
            // refusal, before the carry settles it.
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(
                Some(answer.meter),
                &refusal,
            );
            // The replayed world is discarded; the work it ran still counts
            // against this interval (`step_bound_v1`).
            crate::step_bound_v1::carry_replay_budget_v1(state, answer.meter);
            Err(refusal)
        }
    }
}

fn pending_bound_halt(state: &GameState) -> Option<Decision> {
    let (mechanic @ crate::engine::UnsupportedMechanic::StepBoundExceeded, source) =
        state.engine.halted?
    else {
        return None;
    };
    Some(Decision::Halted { mechanic, source })
}

fn decision_for_driver(state: &mut GameState) -> Result<Decision, String> {
    let marker = state.engine.linked_aura_operation_v1.damage_order;
    let validation = marker
        .unwrap_or(hallow_replay::Order::Expanded)
        .with(marker, || validate_for_driver(state));
    if let Some(halt) = pending_bound_halt(state) {
        return Ok(halt);
    }
    validation?;
    decision(state)
}

/// Round 23 (audit finding 9): the driver's decision, with a crossing from
/// its validation settled as the bound halt, so no fallback or `expect`
/// stands in for it.
fn settled_decision_for_driver(state: &mut GameState) -> Result<Decision, String> {
    match decision_for_driver(state) {
        Ok(decision) => Ok(decision),
        Err(refusal) => match crate::step_bound_v1::crossing_from_error_v1(&refusal, state) {
            Some(crossed) => Ok(crossed.settle_decision(state)),
            None => Err(refusal),
        },
    }
}

pub(crate) fn advance(state: &mut GameState) -> Decision {
    if crate::event::validate_copied_token_abilities_v1(state).is_err()
        || mage_entry::validate_retained(state).is_err()
    {
        return Decision::Halted {
            mechanic: crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            source: crate::ids::ObjectId(0),
        };
    }
    if has_pending(state) {
        return settled_decision_for_driver(state).unwrap_or(Decision::Halted {
            mechanic: crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            source: state
                .engine
                .linked_aura_operation_v1
                .pending
                .as_ref()
                .map(|pending| pending.choice.aura.object)
                .unwrap_or(crate::ids::ObjectId(0)),
        });
    }
    if crate::heraldic_banner_v1::validate_state(state).is_err()
        || crate::banner_of_kinship_v1::entry::validate_state(state).is_err()
    {
        return Decision::Halted {
            mechanic: crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
            source: crate::ids::ObjectId(0),
        };
    }
    if locally_owned(state) || !potential_operation(state) {
        return crate::engine::advance_without_linked_aura_v1(state);
    }
    let ReplayedV1 { replayed, meter } = replay_live_v1(state, &OperationV1::Advance);
    match replayed {
        Ok((next, result)) => {
            *state = next;
            result.unwrap_or_else(|| {
                settled_decision_for_driver(state).expect("new exact owner checkpoint")
            })
        }
        Err(StopV1::Crossed(crossed)) => crossed.settle_decision(state),
        Err(StopV1::Refused(error)) => {
            #[cfg(test)]
            eprintln!("Linked operation advance rejected the checkpoint");
            // Round 24: checked against the replay's meter, which produced the
            // refusal, before the carry settles it (and can return).
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(Some(meter), &error);
            // The discarded advance's work still counts against this call.
            if let Some(source) = crate::step_bound_v1::carry_replay_budget_v1(state, meter) {
                return bound_halt(source);
            }
            // Round 23: a crossing string arrives latched with the carried
            // meter (the classifier) and settles as the bound halt.
            if let Some(crossed) = crate::step_bound_v1::crossing_from_error_v1(&error, state) {
                return crossed.settle_decision(state);
            }
            Decision::Halted {
                mechanic: crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                source: crate::ids::ObjectId(0),
            }
        }
    }
}
pub(crate) fn needs_event_owner(state: &GameState) -> bool {
    // Only the catalog fallback is independent of the current game.
    static CATALOG_OWNER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    !locally_owned(state)
        && (has_pending(state)
            || potential_operation(state)
            || *CATALOG_OWNER.get_or_init(|| {
                crate::card_def::CARD_DEFS
                    .iter()
                    .enumerate()
                    .any(|(id, _)| {
                        crate::heraldic_banner_v1::owns_definition(id as u16)
                            || crate::banner_of_kinship_v1::entry::owns_entry_definition(id as u16)
                            || mage_entry::owns_definition(id as u16)
                    })
            }))
}

/// Whole-resolution ownership follows the same actual selection as outer
/// Advance/Step. Catalog-aware event dispatch additionally probes new entries,
/// but an unrelated catalog definition does not create a surrounding Runner.
pub(crate) fn needs_surrounding_operation_owner(state: &GameState) -> bool {
    !locally_owned(state) && (has_pending(state) || potential_operation(state))
}

pub(crate) fn event(state: &mut GameState, operation: OperationV1) -> bool {
    if crate::event::validate_copied_token_abilities_v1(state).is_err() {
        return true;
    }
    if locally_owned(state) {
        return false;
    }
    if crate::heraldic_banner_v1::validate_state(state).is_err()
        || crate::banner_of_kinship_v1::entry::validate_state(state).is_err()
    {
        return true;
    }
    if !has_pending(state)
        && !potential_operation(state)
        && !operation_has_color_entry(state, &operation)
    {
        return false;
    }
    if has_pending(state) {
        return true; // No event may mutate an externally suspended owner.
    }
    // A draw moves no permanent, so it starts no linked operation. Its replay
    // would validate a resolving ability without the removed row and drop it.
    if matches!(
        &operation,
        OperationV1::Event(ProposedEvent::Draw(_)) | OperationV1::Commit(ProposedEvent::Draw(_))
    ) {
        return false;
    }
    let ReplayedV1 { replayed, meter } = replay_live_v1(state, &operation);
    match replayed {
        Ok((next, _)) => *state = next,
        // Crossed before staging (an enclosing append, such as a sacrifice
        // logged before its batch): settle on this world, stage nothing.
        Err(StopV1::Crossed(crossed)) => {
            crossed.settle(state);
        }
        // The discarded operation's work still counts against the interval.
        // Round 23: a crossing string arrives latched with the carried meter
        // (the classifier); it stays latched for the driver.
        // Round 24: checked against the replay's meter, which produced the
        // refusal, before the carry settles it.
        Err(StopV1::Refused(refusal)) => {
            crate::step_bound_v1::debug_assert_crossing_latched_in_budget_v1(Some(meter), &refusal);
            crate::step_bound_v1::carry_replay_budget_v1(state, meter);
            let _ = crate::step_bound_v1::crossing_from_error_v1(&refusal, state);
        }
    }
    true
}

/// Capture the complete actual entry roster before any member is committed.
/// Answers run in APNAP order; proposal ordinals retain the original roster.
fn capture_color_plans(
    state: &mut GameState,
    events: &[ProposedEvent],
) -> Result<Vec<usize>, String> {
    let mut choices = Vec::new();
    for event in events {
        if let Some(choice) = crate::heraldic_banner_v1::choice(state, event, 0)? {
            choices.push(choice);
        }
    }
    if choices.is_empty() {
        return Ok(Vec::new());
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Banner as-enters choice has no actual operation owner")?;
    if runner.checkpoint.is_some() {
        return Err("entry capture after suspended operation".into());
    }
    // A batch pre-captures these proposals. Its per-member commit consumes
    // an existing plan, never asks a second choice for the same occurrence.
    if choices.len() == 1
        && runner.color_plans.iter().any(|p| {
            p.committed.is_none() && p.color.is_some() && p.choice.proposal == choices[0].proposal
        })
    {
        return Ok(Vec::new());
    }
    let first = runner.color_plans.len();
    let mut additions = Vec::new();
    for (offset, mut choice) in choices.into_iter().enumerate() {
        choice.ordinal =
            u32::try_from(first + offset).map_err(|_| "Banner entry ordinal overflow")?;
        additions.push(choice);
    }
    if state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap()
        .banner_start
        .is_none()
    {
        let index = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Banner operation index overflow")?;
        let runtime = state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap();
        runtime.banner_start = Some(index);
        runtime.used_banner = true;
        let started = CommittedEvent::BannerEntryOperationStartedV1 {
            operation: Box::new(runtime.operation.clone()),
            original_sha256: runtime.original_sha256.clone(),
        };
        hook_append(state, started)?;
    }
    let operation = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap()
        .banner_start
        .unwrap();
    for choice in additions {
        let capture = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Banner capture index overflow")?;
        hook_append(
            state,
            CommittedEvent::BannerEntryColorCapturedV1 {
                operation,
                choice: Box::new(choice.clone()),
            },
        )?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .color_plans
            .push(ColorPlanV36 {
                choice,
                capture,
                color: None,
                answer: None,
                committed: None,
            });
    }
    Ok((first
        ..state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .unwrap()
            .color_plans
            .len())
        .collect())
}

fn answer_color_plan(state: &mut GameState, index: usize) -> Result<bool, String> {
    let runtime = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap();
    let plan = runtime.color_plans[index].clone();
    if let Some(answer) = runtime.answers.get(runtime.cursor).cloned() {
        let GeneralAnswerV36::Color { choice, color } = answer else {
            return Err("Banner replay changed its confirmed choice kind".into());
        };
        if choice.as_ref() != &plan.choice || !crate::heraldic_banner_v1::COLORS.contains(&color) {
            return Err("Banner replay changed an actual entry/color answer".into());
        }
        let at = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Banner answer index overflow")?;
        hook_append(
            state,
            CommittedEvent::BannerEntryColorChosenV1 {
                capture: plan.capture,
                color,
            },
        )?;
        let runtime = state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap();
        runtime.cursor += 1;
        runtime.color_plans[index].color = Some(color);
        runtime.color_plans[index].answer = Some(at);
    } else {
        let mut snapshot = checkpoint_snapshot(state)?;
        let runner = state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .unwrap();
        if let Some(original) = runner.original_stack.last() {
            let absent = !snapshot
                .stack
                .iter()
                .any(|i| i.v4.stack_item_id == original.v4.stack_item_id);
            let departed =
                row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
            if absent && !departed {
                snapshot.stack.insert(
                    runner
                        .original_stack
                        .len()
                        .saturating_sub(1)
                        .min(snapshot.stack.len()),
                    original.clone(),
                );
            }
        }
        snapshot.engine.linked_aura_operation_v1 = StateV1::default();
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .checkpoint = Some((
            Box::new(snapshot),
            GeneralChoiceV36::Color {
                choice: Box::new(plan.choice),
                capture: plan.capture,
            },
        ));
        return Ok(false);
    }
    Ok(true)
}

fn capture_mage_plans(
    state: &mut GameState,
    events: &[ProposedEvent],
) -> Result<Vec<usize>, String> {
    let names_v2 = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .is_none_or(|runner| runner.mage_names_v2);
    let mut plans = Vec::new();
    for (ordinal, event) in events.iter().enumerate() {
        let ordinal = u32::try_from(ordinal).map_err(|_| "entry ordinal overflow")?;
        if let Some(choice) = mage_entry::choice(state, event, ordinal, names_v2) {
            plans.push(MagePlanV1 {
                choice,
                named: None,
                committed: false,
            });
        }
    }
    if plans.is_empty() {
        return Ok(Vec::new());
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .ok_or("Meddling Mage entry lost its actual operation owner")?;
    let start = if runner.mage_start.is_none() && plans.iter().any(|plan| !plan.choice.suppressed) {
        let at = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Meddling Mage operation index overflow")?;
        runner.mage_start = Some(at);
        let operation = Box::new(runner.operation.clone());
        let original_sha256 = runner.original_sha256.clone();
        Some(if names_v2 {
            mage_entry::JournalV1::StartedWithNamesV2 {
                operation,
                original_sha256,
            }
        } else {
            mage_entry::JournalV1::Started {
                operation,
                original_sha256,
            }
        })
    } else {
        None
    };
    let first = runner.mage_plans.len();
    runner.mage_plans.extend(plans);
    let range = first..runner.mage_plans.len();
    if let Some(start) = start {
        hook_record_mage(state, start)?;
    }
    Ok(range.collect())
}

pub(crate) fn stage_metamorph_mage_copy(
    state: &mut GameState,
    copy: mage_entry::MetamorphCopyV1,
) -> Result<(), String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .ok_or("Metamorph copy has no native entry replay owner")?;
    if runner
        .metamorph_mage_copies
        .iter()
        .any(|owned| owned.physical.source == copy.physical.source)
    {
        return Err("Metamorph copy already owns a prospective entry".into());
    }
    runner.metamorph_mage_copies.push(copy);
    Ok(())
}

fn update_staged_metamorph_mage_copy(
    state: &mut GameState,
    copy: mage_entry::MetamorphCopyV1,
) -> Result<(), String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .ok_or("Metamorph copy has no native entry replay owner")?;
    let slot = runner
        .metamorph_mage_copies
        .iter_mut()
        .find(|owned| owned.physical.source == copy.physical.source)
        .ok_or("Metamorph copy lost its staged entry")?;
    *slot = copy;
    Ok(())
}

pub(crate) fn metamorph_mage_copy(
    state: &GameState,
    object: crate::ids::ObjectId,
) -> Option<mage_entry::MetamorphCopyV1> {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()?
        .metamorph_mage_copies
        .iter()
        .find(|copy| {
            copy.physical.source == object
                && copy.physical == crate::state::AbilitySourceContractV4::capture(state, object)
        })
        .cloned()
}

fn mage_checkpoint_world(state: &GameState, runner: &RunnerV1) -> Result<GameState, String> {
    let mut snapshot = checkpoint_snapshot(state)?;
    if let Some(original) = runner.original_stack.last() {
        let absent = !snapshot
            .stack
            .iter()
            .any(|item| item.v4.stack_item_id == original.v4.stack_item_id);
        let departed = row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
        if absent && !departed {
            snapshot.stack.insert(
                runner
                    .original_stack
                    .len()
                    .saturating_sub(1)
                    .min(snapshot.stack.len()),
                original.clone(),
            );
        }
    }
    snapshot.engine.linked_aura_operation_v1 = StateV1::default();
    Ok(snapshot)
}

/// A history append inside a linked replay hook. A crossing refuses at once:
/// the hook does no further work, the native caller's error path stops, and
/// the enclosing replay settles the bound before it reads anything.
fn hook_append(state: &mut GameState, event: CommittedEvent) -> Result<(), String> {
    crate::step_bound_v1::append_v1(state, event)
        .map_err(crate::step_bound_v1::BoundCrossedV1::defer_to_replay)
}

/// A Meddling Mage journal append inside a linked replay hook.
fn hook_record_mage(state: &mut GameState, journal: mage_entry::JournalV1) -> Result<(), String> {
    mage_entry::record_metered(state, journal)
        .map_err(crate::step_bound_v1::BoundCrossedV1::defer_to_replay)
}

/// A crossing by native work a hook invoked (a capture, a return batch).
/// The hook stops with a refusal its native caller classifies as the
/// latched crossing (`step_bound_v1::classify_refusal_v1`), so that caller
/// stops too; inside a linked replay the replay settles it.
fn hook_crossed(state: &GameState) -> Result<(), String> {
    crate::step_bound_v1::crossed_v1(state)
        .map_err(crate::step_bound_v1::BoundCrossedV1::defer_to_replay)
}

/// The only way the linked runtime copies a world to suspend at an owner
/// choice. A world whose interval already crossed the bound is not copied:
/// the hook refuses instead (see `BoundCrossedV1::defer_to_replay`), and the
/// enclosing replay settles the crossing before it reads any checkpoint.
fn checkpoint_snapshot(state: &GameState) -> Result<GameState, String> {
    crate::step_bound_v1::crossed_v1(state)
        .map_err(crate::step_bound_v1::BoundCrossedV1::defer_to_replay)?;
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    note_bound_work_v1(|counts| {
        counts.snapshots += 1;
        counts.crossed_snapshots += u64::from(crate::step_bound_v1::work_exceeded_v1(state));
    });
    Ok(state.clone())
}

pub(crate) fn resolve_show_and_tell(
    state: &mut GameState,
    pending: &crate::effect::EffectContinuation,
) -> Result<bool, String> {
    use crate::state::AbilitySourceContractV4;

    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Show and Tell has no native resolution owner")?;
    if !matches!(
        runner.operation,
        OperationV1::Advance | OperationV1::Step(_)
    ) {
        return Err("Show and Tell requires an actual resolution operation".into());
    }
    let original = runner
        .original_stack
        .last()
        .ok_or("Show and Tell lost its original stack row")?;
    let (producer, cast_at) = show_and_tell::capture_paid(state, pending, original)?;
    let item = pending.resolving_item.v4.stack_item_id;
    let mut entrants = Vec::new();
    for player in [state.active_player, state.active_player.opponent()] {
        let candidates = crate::eternal_cards_v1::e3::show_and_tell_cards(state, player)
            .iter()
            .map(|binding| AbilitySourceContractV4::capture(state, binding.object))
            .collect::<Vec<_>>();
        if candidates.is_empty() {
            continue;
        }
        let Some(answer) = show_and_tell_answer(
            state,
            show_and_tell::ChoiceV1 {
                producer,
                player,
                physical: None,
                candidates,
                values: Default::default(),
            },
        )?
        else {
            return Ok(true);
        };
        entrants.extend(answer);
    }
    for entrant in &entrants {
        // spellbench-public-reveal: reveal selected cards only after both hand answers.
        state.reveal_hand_card(entrant.owner.opponent(), entrant.owner, entrant.source)?;
    }
    // CR 614.12: resolve all simultaneous pre-entry copy and replacement
    // choices before paying discard costs or committing any Show and Tell
    // choice receipts.
    for &physical in &entrants {
        hook_crossed(state)?;
        if !prepare_registered_entry(
            state,
            physical.source,
            CopyProducer::ShowAndTell {
                producer,
                cast_at,
                item,
            },
        )? {
            return Ok(true);
        }
    }
    // Ask the printed cards too, before a copy can discard a land.
    for &physical in &entrants {
        if printed_mox::definition(physical.card_def)
            && !printed_mox::ask(state, physical, physical.owner)?
        {
            return Ok(true);
        }
    }
    let mut proposals = Vec::new();
    for physical in entrants {
        // A payment or replacement before may be the crossing: no copy clone,
        // choice journal or batch follows it.
        hook_crossed(state)?;
        let mut copy = metamorph_mage_copy(state, physical.source);
        let ProposedEvent::ZoneChange(mut proposal) =
            ProposedEvent::zone_change(physical.source, Zone::Battlefield)
        else {
            unreachable!("Show and Tell moves selected hand cards");
        };
        if copy_declined_discard(state, physical.source) {
            proposal.to_zone = Zone::Graveyard;
        }
        crate::eternal_sideboard_s1a_v1::statics::replace_zone_change(state, &mut proposal);
        if proposal.to_zone == Zone::Battlefield {
            if let Some(copy) = copy.as_mut() {
                pay_copy_entry_cost(state, copy)?;
                copy.refresh_show_origin(state);
                if crate::copy_entry_v1::donor_contract(state, copy.copied.source) != copy.copied {
                    return Err("chosen copy source changed before its entry batch".into());
                }
                update_staged_metamorph_mage_copy(state, copy.clone())?;
                hook_record_mage(
                    state,
                    mage_entry::JournalV1::ShowAndTellMetamorphChosen { copy: copy.clone() },
                )?;
            }
        }
        proposals.push((physical, proposal));
    }
    if !proposals.is_empty() {
        let events = proposals
            .iter()
            .map(|(_, proposal)| ProposedEvent::ZoneChange(proposal.clone()))
            .collect();
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .show_and_tell_entries = proposals;
        // A crossing in the entry batch ends the resolution there: the
        // entries record is not cleared after it.
        crate::event::try_propose_and_commit_batch(state, events)
            .map_err(crate::step_bound_v1::BoundCrossedV1::into_native_v1)?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .show_and_tell_entries
            .clear();
    }
    Ok(entry_checkpoint_in_flight_v1(state))
}

/// A Priest in the same batch cannot change the destination already
/// determined from the common pre-entry battlefield.
pub(crate) fn show_and_tell_entry_prepared(
    state: &GameState,
    change: &crate::event::ZoneChangeProposed,
) -> bool {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .is_some_and(|runner| {
            runner
                .show_and_tell_entries
                .iter()
                .any(|(physical, prepared)| {
                    prepared == change
                        && *physical
                            == crate::state::AbilitySourceContractV4::capture(state, change.object)
                })
        })
}

fn show_and_tell_answer(
    state: &mut GameState,
    choice: show_and_tell::ChoiceV1,
) -> Result<Option<Option<crate::state::AbilitySourceContractV4>>, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Show and Tell answer lost its native owner")?;
    if let Some(answer) = runner.answers.get(runner.cursor) {
        let GeneralAnswerV36::ShowAndTellV1 {
            choice: captured,
            selected,
        } = answer
        else {
            return Err("Show and Tell replay changed its answer kind".into());
        };
        if **captured != choice
            || selected.is_some_and(|source| !choice.candidates.contains(&source))
        {
            return Err("Show and Tell replay changed its actual answer".into());
        }
        let selected = *selected;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        return Ok(Some(selected));
    }
    let snapshot = mage_checkpoint_world(state, runner)?;
    let original_sha256 = runner.original_sha256.clone();
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .checkpoint = Some((
        Box::new(snapshot),
        GeneralChoiceV36::ShowAndTellV1 {
            choice: Box::new(choice),
            original_sha256,
        },
    ));
    Ok(None)
}

/// Install the actual native resolving spell for the duration of its program.
/// A direct event or a synthetic effect context cannot acquire this authority.
pub(crate) fn with_copy_resolution<T>(
    state: &mut GameState,
    item: &crate::state::StackItem,
    ctx: Option<&crate::effect::ExecCtx>,
    execute: impl FnOnce(&mut GameState) -> T,
) -> T {
    let Some((from, _)) = mage_entry::resolving_copy_route(item) else {
        return execute(state);
    };
    let context = ctx
        .or_else(|| {
            state
                .engine
                .pending_effect
                .as_ref()
                .map(|pending| &pending.ctx)
        })
        .filter(|ctx| {
            ctx.stack_item_id == Some(item.v4.stack_item_id)
                && ctx.source == item.source
                && ctx.controller == item.controller
        })
        .cloned();
    let Some(runner) = state.engine.linked_aura_operation_v1.runtime.as_mut() else {
        return execute(state);
    };
    let previous = std::mem::replace(
        &mut runner.copy_resolution,
        context.map(|ctx| {
            Box::new(CopyResolutionV1 {
                ctx,
                item: item.clone(),
                from,
            })
        }),
    );
    let result = execute(state);
    // A crossed replay discards its runner when it returns to settlement.
    if crate::step_bound_v1::work_exceeded_v1(state) {
        return result;
    }
    #[cfg(test)]
    crate::step_bound_v1::late_writes_v1::note_if_crossed(state, "copy resolution restore");
    if let Some(runner) = state.engine.linked_aura_operation_v1.runtime.as_mut() {
        runner.copy_resolution = previous;
    }
    result
}

/// Whether the resolution of `ctx` asks what an entering Metamorph copies. A copy of a spell
/// doesn't, because it has no paid cast that the saved answer could name.
pub(crate) fn asks_copy_questions(state: &GameState, ctx: &crate::effect::ExecCtx) -> bool {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .and_then(|runner| runner.copy_resolution.as_ref())
        .is_some_and(|scope| scope.ctx.stack_item_id == ctx.stack_item_id)
}

/// Keep the legacy refusal for a synthetic invocation of the paid Reanimate
/// effect. Only the native resolving stack row authorizes its copy entrant.
pub(crate) fn paid_return_authorized(
    state: &GameState,
    ctx: &crate::effect::ExecCtx,
    card: crate::ids::ObjectId,
) -> bool {
    if ctx.stack_item_id.is_none()
        || !mage_entry::physical_copy_entrant(state, card, Zone::Graveyard)
    {
        return true;
    }
    let ProposedEvent::ZoneChange(change) =
        ProposedEvent::zone_change_to_battlefield_under_controller(card, ctx.controller)
    else {
        unreachable!()
    };
    crate::eternal_legacy_e7a_v1::prevents_zone_change(state, &change)
        || state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .and_then(|r| r.copy_resolution.as_ref())
            .is_some_and(|scope| &scope.ctx == ctx)
}

/// Prepare the whole roster before replacement effects inspect any member (CR 614.12).
/// Returning false suspends the enclosing replay without committing the proposal.
pub(crate) fn prepare_copy_batch(state: &mut GameState, events: &mut [ProposedEvent]) -> bool {
    ask_copy_batch(state, events)
        && printed_mox::prepare(state, events)
        && pay_copy_batch(state, events)
}

/// The questions of `prepare_copy_batch`: what each entrant copies, and that permanent's own
/// entry choice. A caller that decides the destinations itself does it after this.
pub(crate) fn ask_copy_batch(state: &mut GameState, events: &mut [ProposedEvent]) -> bool {
    use crate::state::Zone;
    if !cfg!(feature = "eternal-fixtures") || !events.iter().any(|event|
        matches!(event, ProposedEvent::ZoneChange(change) if change.to_zone == Zone::Battlefield)) {
        return true;
    }
    let Some(scope) = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .and_then(|runner| runner.copy_resolution.clone())
    else {
        return true;
    };
    for event in events.iter_mut() {
        let ProposedEvent::ZoneChange(change) = event else {
            continue;
        };
        if change.to_zone != Zone::Battlefield
            || !mage_entry::physical_copy_entrant(state, change.object, scope.from)
            || crate::eternal_legacy_e7a_v1::prevents_zone_change(state, change)
        {
            continue;
        }
        let prepared = prepare_registered_entry(
            state,
            change.object,
            CopyProducer::Resolution {
                ctx: &scope.ctx,
                item: &scope.item,
            },
        );
        // Round 23 (audit finding 10): a crossing string from the copy menu
        // (a linked replay's, through `defer_to_replay`) is classified
        // against this world before the meter branch.
        if let Err(refusal) = &prepared {
            let _ = crate::step_bound_v1::crossing_from_error_v1(refusal, state);
        }
        if crate::step_bound_v1::work_exceeded_v1(state) {
            return false;
        }
        match prepared {
            Ok(false) => return false,
            Err(_) => {
                state.engine.halted = Some((
                    crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                    scope.ctx.source,
                ));
                return false;
            }
            Ok(true) if copy_declined_discard(state, change.object) => {
                change.to_zone = Zone::Graveyard;
            }
            Ok(true) => {}
        }
    }
    true
}

/// The payments of `prepare_copy_batch`: the land that a copy of Mox Diamond discards. It is due
/// after the copy choices of every simultaneous entrant, and only for a card that enters.
/// Containment Priest exiles a copy that would be a creature. It never enters (CR 614.6, 614.12),
/// so its owner keeps the land.
pub(crate) fn pay_copy_batch(state: &mut GameState, events: &mut [ProposedEvent]) -> bool {
    use crate::{copy_entry_v1::EntryAnswer, state::Zone};
    for event in events {
        let ProposedEvent::ZoneChange(change) = event else {
            continue;
        };
        if change.to_zone != Zone::Battlefield {
            continue;
        }
        let Some(mut copy) = metamorph_mage_copy(state, change.object) else {
            continue;
        };
        if copy.discarded_at.is_some()
            || !matches!(copy.entry_answer, Some(EntryAnswer::Discard(Some(_))))
        {
            continue;
        }
        crate::eternal_sideboard_s1a_v1::statics::replace_zone_change(state, change);
        if change.to_zone != Zone::Battlefield {
            continue;
        }
        let copied = copy.copied;
        // Round 22: a crossing string arrives latched (the guard).
        if crate::step_bound_v1::is_err_latched_v1(pay_copy_entry_cost(state, &mut copy), state)
            || crate::copy_entry_v1::donor_contract(state, copied.source) != copied
            || crate::step_bound_v1::is_err_latched_v1(
                update_staged_metamorph_mage_copy(state, copy),
                state,
            )
        {
            // A crossing in the copy's discard or its payment receipt
            // (Mox Diamond) ends the batch at the latch, which the batch
            // adapter returns: no invalid-continuation halt after it.
            if crate::step_bound_v1::work_exceeded_v1(state) {
                return false;
            }
            state.engine.halted = Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                copied.source,
            ));
            return false;
        }
    }
    true
}

/// A declined Mox replacement leaves an entrant already in its graveyard
/// in place (CR 614.6). Keep the other members of a simultaneous batch.
pub(crate) fn kept_in_graveyard(state: &GameState, event: &ProposedEvent) -> bool {
    matches!(event, ProposedEvent::ZoneChange(change) if change.to_zone == Zone::Graveyard
        && state.objects.try_get(change.object).is_some_and(|card| card.zone == Zone::Graveyard)
        && copy_declined_discard(state,change.object))
}

/// Hand selections pass their native proof at the point where the chosen
/// physical card becomes known. Generic effects use their resolving scope.
pub(crate) enum CopyProducer<'a> {
    Resolution {
        ctx: &'a crate::effect::ExecCtx,
        item: &'a crate::state::StackItem,
    },
    PaidHand {
        continuation: &'a crate::effect::EffectContinuation,
        paid_at: usize,
    },
    ShowAndTell {
        producer: crate::state::AbilitySourceContractV4,
        cast_at: usize,
        item: crate::ids::StackItemId,
    },
}

pub(crate) fn prepare_registered_entry(
    state: &mut GameState,
    object: crate::ids::ObjectId,
    producer: CopyProducer<'_>,
) -> Result<bool, String> {
    if metamorph_mage_copy(state, object).is_some() {
        return Ok(true);
    }
    match producer {
        CopyProducer::Resolution { ctx, item } => prepare_resolving_copy(state, ctx, object, item),
        CopyProducer::PaidHand {
            continuation,
            paid_at,
        } => prepare_vial_metamorph(state, continuation, paid_at, object),
        CopyProducer::ShowAndTell {
            producer,
            cast_at,
            item,
        } => {
            if !mage_entry::vial::is_physical_metamorph_in_hand(state, object) {
                return Ok(true);
            }
            let physical = crate::state::AbilitySourceContractV4::capture(state, object);
            let Some(choice) = show_and_tell::copy_choice(state, producer, physical)? else {
                return Ok(true);
            };
            let original_sha256 = state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_ref()
                .ok_or("Show and Tell copy lost its resolving operation")?
                .original_sha256
                .clone();
            prepare_copy_entry(
                state,
                physical.owner,
                GeneralChoiceV36::ShowAndTellV1 {
                    choice: Box::new(choice),
                    original_sha256,
                },
                Some((cast_at, item)),
            )
        }
    }
}

fn prepare_resolving_copy(
    state: &mut GameState,
    ctx: &crate::effect::ExecCtx,
    object: crate::ids::ObjectId,
    parent: &crate::state::StackItem,
) -> Result<bool, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("noncast Metamorph has no actual Reanimate replay owner")?;
    if !matches!(
        runner.operation,
        OperationV1::Advance | OperationV1::Step(_)
    ) || state
        .stack
        .iter()
        .any(|row| Some(row.v4.stack_item_id) == ctx.stack_item_id)
    {
        return Err("noncast Metamorph requires the actual resolving Reanimate".into());
    }
    let Some(choice) = mage_entry::NoncastCopyChoiceV1::capture(state, ctx, object, parent)? else {
        return Ok(true);
    };
    prepare_noncast_metamorph(state, choice)
}

fn prepare_vial_metamorph(
    state: &mut GameState,
    pending: &crate::effect::EffectContinuation,
    paid_at: usize,
    object: crate::ids::ObjectId,
) -> Result<bool, String> {
    if !mage_entry::vial::is_physical_metamorph_in_hand(state, object) {
        return Ok(true);
    }
    let Some(choice) = mage_entry::vial::capture(state, pending, paid_at, object)? else {
        return Ok(true);
    };
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Vial Metamorph has no native hand-answer owner")?;
    // The hand answer advances through a native answered-choice frame.
    if !matches!(&runner.operation, OperationV1::Advance) {
        return Err("Vial Metamorph lost its actual private hand answer".into());
    }
    prepare_noncast_metamorph(state, choice)
}

fn prepare_noncast_metamorph(
    state: &mut GameState,
    choice: mage_entry::NoncastCopyChoiceV1,
) -> Result<bool, String> {
    let original_sha256 = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("noncast copy has no operation owner")?
        .original_sha256
        .clone();
    let player = choice.chooser();
    let checkpoint = if crate::copy_entry_v1::registered_route(choice.producer.card_def)
        == Some(crate::copy_entry_v1::Route::PaidHandAbility)
    {
        GeneralChoiceV36::VialMetamorphV1 {
            choice: Box::new(choice),
            original_sha256,
        }
    } else {
        GeneralChoiceV36::ReanimateMetamorphV1 {
            choice: Box::new(choice),
            original_sha256,
        }
    };
    prepare_copy_entry(state, player, checkpoint, None)
}

/// Open or resume a noncast copy menu before the producer proposes entry.
/// The wire variants retain their historical shapes and authenticate the actual producer.
fn prepare_copy_entry(
    state: &mut GameState,
    player: PlayerId,
    checkpoint: GeneralChoiceV36,
    show_origin: Option<(usize, crate::ids::StackItemId)>,
) -> Result<bool, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("copy entry has no replay owner")?;
    let Some(answer) = runner.answers.get(runner.cursor) else {
        let snapshot = mage_checkpoint_world(state, runner)?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .checkpoint = Some((Box::new(snapshot), checkpoint));
        return Ok(false);
    };
    let copy = match (&checkpoint, answer) {
        (
            GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. },
            GeneralAnswerV36::ReanimateMetamorphV1 {
                choice: expected,
                copied,
            },
        )
        | (
            GeneralChoiceV36::VialMetamorphV1 { choice, .. },
            GeneralAnswerV36::VialMetamorphV1 {
                choice: expected,
                copied,
            },
        ) if expected == choice
            && copied.is_none_or(|source| choice.candidates.contains(&source)) =>
        {
            copied.map(|source| choice.copy(source))
        }
        (
            GeneralChoiceV36::ShowAndTellV1 { choice, .. },
            GeneralAnswerV36::ShowAndTellV1 {
                choice: expected,
                selected,
            },
        ) if expected == choice
            && selected.is_none_or(|source| choice.candidates.contains(&source)) =>
        {
            let (cast_at, item) = show_origin.ok_or("missing paid Show and Tell origin")?;
            let physical = choice
                .physical
                .ok_or("missing physical Show and Tell entrant")?;
            selected.map(|copied| {
                show_and_tell::prospective_copy(
                    state,
                    choice.producer,
                    cast_at,
                    item,
                    physical,
                    copied,
                    choice.values.get(&copied.source).cloned(),
                )
            })
        }
        _ => return Err("noncast copy answer disagrees with its original menu".into()),
    };
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .cursor += 1;
    if let Some(mut copy) = copy {
        if !prepare_copy_requirement(state, &mut copy, player)? {
            return Ok(false);
        }
        if matches!(checkpoint, GeneralChoiceV36::VialMetamorphV1 { .. }) {
            mage_entry::vial::record_hand_answer(state, &copy)?;
            hook_crossed(state)?;
        }
        // Validate against the unmodified battlefield before any simultaneous move.
        if crate::copy_entry_v1::donor_contract(state, copy.copied.source) != copy.copied {
            return Err("chosen copy source changed before its entry batch".into());
        }
        stage_metamorph_mage_copy(state, copy)?;
    }
    Ok(true)
}

/// Resolve the copied permanent's own replacement before proposing any entry
/// (CR 614.12, 616.1). All producers share this replay cursor.
fn prepare_copy_requirement(
    state: &mut GameState,
    copy: &mut mage_entry::MetamorphCopyV1,
    player: PlayerId,
) -> Result<bool, String> {
    let Some(choice) = crate::copy_entry_v1::requirement(state, player, copy)? else {
        return Ok(true);
    };
    copy.entry_answer = request_copy_option(state, choice)?;
    Ok(copy.entry_answer.is_some())
}

/// Public replacements have no hidden targets. Keep the outcome descriptions
/// adjacent to the driver's option indices, including the trigger source.
#[cfg(feature = "popular-202612-fixtures")]
pub(crate) fn pending_exile_order(
    state: &GameState,
) -> Option<&crate::event::popular_exile_v1::ChoiceV1> {
    let owner = &state.engine.linked_aura_operation_v1;
    let choice = owner
        .pending_meddling_mage_v1
        .as_ref()
        .map(|p| &p.choice)
        .or_else(|| owner.pending_kinship_v1.as_ref().map(|p| &p.choice))
        .or_else(|| {
            owner
                .pending_token_attachment_v48
                .as_ref()
                .map(|p| &p.choice)
        })?;
    let GeneralChoiceV36::ExileOrderV1 { choice, .. } = choice else {
        return None;
    };
    Some(choice)
}

#[cfg(feature = "popular-202612-fixtures")]
pub(crate) fn choose_exile(
    state: &mut GameState,
    choice: crate::event::popular_exile_v1::ChoiceV1,
) -> Result<Option<crate::event::popular_exile_v1::OutcomeV1>, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("exile order lacks an enclosing operation")?;
    if runner.checkpoint.is_some() {
        return Ok(None);
    }
    if let Some(answer) = runner.answers.get(runner.cursor) {
        let GeneralAnswerV36::ExileOrderV1 {
            choice: expected,
            index,
        } = answer
        else {
            return Err("replayed exile answer changed kind".into());
        };
        if **expected != choice {
            return Err("replayed exile choice changed victim or outcomes".into());
        }
        let selected = *choice
            .outcomes
            .get(usize::from(*index))
            .ok_or("invalid exile replacement")?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        return Ok(Some(selected));
    }
    let snapshot = mage_checkpoint_world(state, runner)?;
    let choice = GeneralChoiceV36::ExileOrderV1 {
        choice: Box::new(choice),
        // If a name journal is already open, the enclosing operation
        // authenticates against that same journal through all later answers.
        original_sha256: runner
            .mage_start
            .is_none()
            .then(|| runner.original_sha256.clone()),
    };
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .checkpoint = Some((Box::new(snapshot), choice));
    Ok(None)
}

pub(crate) fn request_copy_option(
    state: &mut GameState,
    choice: crate::copy_entry_v1::Requirement,
) -> Result<Option<crate::copy_entry_v1::EntryAnswer>, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("copy entry has no replay owner")?;
    if let Some(answer) = runner.answers.get(runner.cursor) {
        let GeneralAnswerV36::CopyEntryOptionV1 {
            choice: expected,
            index,
        } = answer
        else {
            return Err("unexpected chained copy answer".into());
        };
        if **expected != choice {
            return Err("chained copy menu changed".into());
        }
        let answer = *choice
            .options
            .get(usize::from(*index))
            .ok_or("invalid chained copy answer")?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        return Ok(Some(answer));
    }
    let snapshot = mage_checkpoint_world(state, runner)?;
    let original_sha256 = runner.original_sha256.clone();
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .checkpoint = Some((
        Box::new(snapshot),
        GeneralChoiceV36::CopyEntryOptionV1 {
            choice: Box::new(choice),
            original_sha256,
        },
    ));
    Ok(None)
}

#[cfg(feature = "popular-202612-fixtures")]
pub(crate) fn creature_entry_plan(
    state: &GameState,
    host: crate::state::ObjectLinkV4,
) -> Option<&crate::copy_entry_v1::CreatureEntryPlanV1> {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()?
        .creature_entries
        .iter()
        .find(|plan| plan.host == host)
}

#[cfg(feature = "popular-202612-fixtures")]
fn prepare_creature_entries(
    state: &mut GameState,
    events: &[ProposedEvent],
) -> Result<bool, String> {
    let mut menus: Vec<_> = events
        .iter()
        .filter_map(|event| crate::copy_entry_v1::precommit_creature_menu(state, event))
        .collect();
    menus.sort_by_key(|menu| menu.player != state.active_player);
    for menu in menus {
        let physical = menu.physical;
        let player = menu.player;
        let host = crate::state::ObjectLinkV4 {
            object: physical.source,
            zone_change_count: physical
                .zone_change_count
                .checked_add(1)
                .ok_or("entry generation overflow")?,
        };
        if creature_entry_plan(state, host).is_some() {
            continue;
        }
        let Some(answer) = request_copy_option(state, menu)? else {
            return Ok(false);
        };
        let mut plan = crate::copy_entry_v1::CreatureEntryPlanV1::capture(state, physical, answer)?;
        if !plan.prepare_name(state, physical, player)? {
            return Ok(false);
        }
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .ok_or("creature copy lost its replay owner")?
            .creature_entries
            .push(plan);
    }
    Ok(true)
}

fn pay_copy_entry_cost(
    state: &mut GameState,
    copy: &mut mage_entry::MetamorphCopyV1,
) -> Result<(), String> {
    if let Some(crate::copy_entry_v1::EntryAnswer::Discard(Some(land))) = copy.entry_answer {
        let before = state.engine.event_history.len();
        crate::engine::commit_discarded_card_for_copy_entry(state, land.source);
        // The discard may be the crossing: no history scan or payment
        // receipt follows it, and the caller stops at the same latch.
        hook_crossed(state)?;
        let offset = state.engine.event_history[before..].iter().position(|e| matches!(e, CommittedEvent::ZoneChange {object, from:Zone::Hand, to, ..} if *object == land.source && *to != Zone::Hand)).ok_or("Mox Diamond copy lost its discarded land")?;
        let discard_at = before + offset;
        copy.discarded_at = Some(discard_at);
        crate::copy_entry_v1::record_copy_discard_paid(
            state,
            copy.stack_item,
            copy.physical,
            land,
            discard_at,
        );
        hook_crossed(state)?;
    }
    Ok(())
}

pub(crate) fn copy_declined_discard(state: &GameState, entrant: crate::ids::ObjectId) -> bool {
    printed_mox::declined(state, entrant)
        || metamorph_mage_copy(state, entrant).is_some_and(|copy| {
            matches!(
                copy.entry_answer,
                Some(crate::copy_entry_v1::EntryAnswer::Discard(None))
            )
        })
}

fn mage_answer(
    state: &mut GameState,
    choice: &mage_entry::ChoiceV1,
    group: Option<u16>,
) -> Result<Option<u16>, String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Meddling Mage answer lost its actual operation owner")?;
    if let Some(answer) = runner.answers.get(runner.cursor) {
        let GeneralAnswerV36::MeddlingMageV1 {
            choice: captured,
            group: prior_group,
            index,
        } = answer
        else {
            return Err("Meddling Mage replay changed its confirmed choice kind".into());
        };
        if captured.as_ref() != choice
            || *prior_group != group
            || !mage_entry::valid_index(choice, group, *index)
        {
            return Err("Meddling Mage replay changed its confirmed name choice".into());
        }
        let index = *index;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .cursor += 1;
        return Ok(Some(index));
    }
    let snapshot = mage_checkpoint_world(state, runner)?;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .checkpoint = Some((
        Box::new(snapshot),
        GeneralChoiceV36::MeddlingMageV1 {
            choice: Box::new(choice.clone()),
            group,
        },
    ));
    Ok(None)
}

fn answer_mage_plan(state: &mut GameState, index: usize) -> Result<bool, String> {
    let choice = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap()
        .mage_plans[index]
        .choice
        .clone();
    if choice.suppressed {
        return Ok(true);
    }
    let Some(group) = mage_answer(state, &choice, None)? else {
        return Ok(false);
    };
    let Some(name_index) = mage_answer(state, &choice, Some(group))? else {
        return Ok(false);
    };
    let named =
        mage_entry::name(&choice, group, name_index).ok_or("Meddling Mage name index absent")?;
    let operation = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .and_then(|runner| runner.mage_start)
        .ok_or("Meddling Mage choice operation absent")?;
    let chosen = u32::try_from(state.engine.event_history.len())
        .map_err(|_| "Meddling Mage choice index overflow")?;
    hook_record_mage(
        state,
        mage_entry::JournalV1::Chosen {
            operation,
            choice: Box::new(choice),
            group,
            index: name_index,
        },
    )?;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .mage_plans[index]
        .named = Some((chosen, named));
    Ok(true)
}

/// Whether a Meddling Mage would ask for a name although a player has lost. The
/// game is over then (104.2a), so nobody is asked, and the Mage stays where it is.
fn mage_asks_after_a_loss(state: &GameState, events: &[ProposedEvent]) -> bool {
    state.players.iter().any(|player| player.has_lost)
        && events.iter().any(|event| {
            mage_entry::choice(state, event, 0, true).is_some_and(|choice| !choice.suppressed)
        })
}

/// Capture the complete simultaneous roster before asking any owner.
/// All choices share APNAP ordering and no entry commits mid-menu.
pub(crate) fn prepare_entry_colors(
    state: &mut GameState,
    events: &[ProposedEvent],
) -> Result<bool, String> {
    if let Some(r) = state.engine.linked_aura_operation_v1.runtime.as_ref() {
        if r.checkpoint.is_some() {
            return Ok(false);
        }
        if let [event] = events {
            if r.color_plans
                .iter()
                .any(|p| p.committed.is_none() && p.color.is_some() && p.choice.proposal == *event)
                || r.kinship_plans.iter().any(|p| {
                    p.committed.is_none() && p.chosen.is_some() && p.choice.proposal == *event
                })
                || r.mage_plans.iter().any(|p| {
                    !p.committed
                        && (p.choice.suppressed || p.named.is_some())
                        && p.choice.proposal == *event
                })
            {
                return Ok(true);
            }
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if !prepare_creature_entries(state, events)? {
        return Ok(false);
    }
    if mage_asks_after_a_loss(state, events) {
        return Ok(false);
    }
    let colors = capture_color_plans(state, events)?;
    let kinship = capture_kinship_plans(state, events)?;
    let mages = capture_mage_plans(state, events)?;
    if colors.is_empty() && kinship.is_empty() && mages.is_empty() {
        return Ok(true);
    }
    let r = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("entry roster lost actual operation owner")?;
    let mut color_cursor = 0;
    let mut kinship_cursor = 0;
    let mut order = Vec::new();
    for (ordinal, event) in events.iter().enumerate() {
        if let Some(&index) = colors.get(color_cursor) {
            if r.color_plans[index].choice.proposal == *event {
                order.push((
                    r.color_plans[index].choice.controller != state.active_player,
                    ordinal,
                    0,
                    index,
                ));
                color_cursor += 1;
                continue;
            }
        }
        if let Some(&index) = kinship.get(kinship_cursor) {
            if r.kinship_plans[index].choice.proposal == *event {
                order.push((
                    r.kinship_plans[index].choice.controller != state.active_player,
                    ordinal,
                    1,
                    index,
                ));
                kinship_cursor += 1;
                continue;
            }
        }
    }
    for index in mages {
        let choice = &r.mage_plans[index].choice;
        order.push((
            choice.controller != state.active_player,
            choice.ordinal as usize,
            2,
            index,
        ));
    }
    if color_cursor != colors.len() || kinship_cursor != kinship.len() {
        return Err("entry roster lost original proposal ordering".into());
    }
    order.sort_unstable();
    for (_, _, kind, index) in order {
        let complete = match kind {
            0 => answer_color_plan(state, index)?,
            1 => answer_kinship_plan(state, index)?,
            _ => answer_mage_plan(state, index)?,
        };
        if !complete {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(crate) fn commit_mage_entry(
    state: &mut GameState,
    proposal: &ProposedEvent,
    object: crate::ids::ObjectId,
    entry: usize,
) -> Result<(), String> {
    hook_crossed(state)?;
    let live = state.objects.get(object);
    if !mage_entry::owns_definition(live.card_def)
        || live.v4.face_down_v1.is_some()
        || live.v4.face_index != 0
    {
        return Ok(());
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Meddling Mage entry has no genuine replay owner")?;
    let index = runner
        .mage_plans
        .iter()
        .position(|p| !p.committed && p.choice.proposal == *proposal)
        .ok_or("Meddling Mage committed before capturing its actual entry")?;
    let plan = runner.mage_plans[index].clone();
    if !plan.choice.suppressed {
        let (chosen, named) = plan.named.ok_or("Meddling Mage entry was not named")?;
        mage_entry::commit(
            state,
            &plan.choice,
            runner
                .mage_start
                .ok_or("Meddling Mage operation marker absent")?,
            chosen,
            entry,
            object,
            named,
        )?;
    }
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .mage_plans[index]
        .committed = true;
    Ok(())
}

fn capture_kinship_plans(
    state: &mut GameState,
    events: &[ProposedEvent],
) -> Result<Vec<usize>, String> {
    use crate::banner_of_kinship_v1::entry::{self, JournalV1};
    let mut choices = Vec::new();
    for event in events {
        if let Some(c) = entry::choice(state, event, 0)? {
            choices.push(c);
        }
    }
    if choices.is_empty() {
        return Ok(Vec::new());
    }
    let r = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Kinship entry has no actual operation owner")?;
    if r.checkpoint.is_some() {
        return Err("Kinship capture after suspended operation".into());
    }
    let first = r.kinship_plans.len();
    if r.kinship_start.is_none() {
        let at = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Kinship operation index overflow")?;
        let operation = r.operation.clone();
        let digest = r.original_sha256.clone();
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .kinship_start = Some(at);
        hook_append(
            state,
            CommittedEvent::KinshipEntryV1 {
                journal: Box::new(JournalV1::Started {
                    operation: Box::new(operation),
                    original_sha256: digest,
                }),
            },
        )?;
    }
    let operation = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap()
        .kinship_start
        .unwrap();
    for (offset, mut choice) in choices.into_iter().enumerate() {
        choice.ordinal =
            u32::try_from(first + offset).map_err(|_| "Kinship entry ordinal overflow")?;
        let capture = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Kinship capture index overflow")?;
        hook_append(
            state,
            CommittedEvent::KinshipEntryV1 {
                journal: Box::new(JournalV1::Captured {
                    operation,
                    choice: Box::new(choice.clone()),
                }),
            },
        )?;
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .kinship_plans
            .push(KinshipPlanV1 {
                choice,
                capture,
                chosen: None,
                count: None,
                answer: None,
                entered: None,
                committed: None,
            });
    }
    Ok((first
        ..state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_ref()
            .unwrap()
            .kinship_plans
            .len())
        .collect())
}

fn answer_kinship_plan(state: &mut GameState, index: usize) -> Result<bool, String> {
    use crate::banner_of_kinship_v1::entry::{self, JournalV1};
    let r = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .unwrap();
    let plan = r.kinship_plans[index].clone();
    if let Some(answer) = r.answers.get(r.cursor).cloned() {
        let GeneralAnswerV36::KinshipV1 { choice, chosen } = answer else {
            return Err("Kinship replay changed actual choice kind".into());
        };
        if *choice != plan.choice {
            return Err("Kinship replay changed actual proposal/controller/source/scene".into());
        }
        let count = entry::amount(&choice, chosen)?;
        let at = u32::try_from(state.engine.event_history.len())
            .map_err(|_| "Kinship answer index overflow")?;
        hook_append(
            state,
            CommittedEvent::KinshipEntryV1 {
                journal: Box::new(JournalV1::Chosen {
                    capture: plan.capture,
                    chosen,
                    count,
                }),
            },
        )?;
        let r = state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap();
        r.cursor += 1;
        r.kinship_plans[index].chosen = Some(chosen);
        r.kinship_plans[index].count = Some(count);
        r.kinship_plans[index].answer = Some(at);
        Ok(true)
    } else {
        let mut snapshot = checkpoint_snapshot(state)?;
        if let Some(original) = r.original_stack.last() {
            let absent = !snapshot
                .stack
                .iter()
                .any(|i| i.v4.stack_item_id == original.v4.stack_item_id);
            let departed = row_left_stack_since_v1(&snapshot, original, r.original_history_len);
            if absent && !departed {
                snapshot.stack.insert(
                    r.original_stack
                        .len()
                        .saturating_sub(1)
                        .min(snapshot.stack.len()),
                    original.clone(),
                );
            }
        }
        snapshot.engine.linked_aura_operation_v1 = StateV1::default();
        state
            .engine
            .linked_aura_operation_v1
            .runtime
            .as_mut()
            .unwrap()
            .checkpoint = Some((
            Box::new(snapshot),
            GeneralChoiceV36::KinshipV1 {
                choice: Box::new(plan.choice),
                capture: plan.capture,
            },
        ));
        Ok(false)
    }
}

/// Actual allocator/move already reset this incarnation. Install the chosen
/// type and all fellowship counters before any entry observer reads the scene.
pub(crate) fn initialize_kinship_entry(
    state: &mut GameState,
    proposal: &ProposedEvent,
    object: crate::ids::ObjectId,
) -> Result<(), String> {
    if !crate::banner_of_kinship_v1::entry::owns_entry_definition(
        state.objects.get(object).card_def,
    ) {
        return Ok(());
    }
    let r = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Kinship entry lacks native operation owner")?;
    let index = r
        .kinship_plans
        .iter()
        .position(|p| p.entered.is_none() && p.choice.proposal == *proposal)
        .ok_or("Kinship entry absent from original roster")?;
    let p = &r.kinship_plans[index];
    let chosen = p.chosen.ok_or("Kinship entry has no type answer")?;
    let count = p.count.ok_or("Kinship entry has no checked amount")?;
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield
        || live.controller != p.choice.controller
        || live.card_def != p.choice.card_def
        || live.v4.kinship_type_v1.is_some()
        || live.counters.fellowship != 0
    {
        return Err("Kinship actual allocated entry changed".into());
    }
    let link = crate::state::ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    state.objects.get_mut(object).v4.kinship_type_v1 = Some(chosen);
    state.objects.get_mut(object).counters.fellowship = count;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .kinship_plans[index]
        .entered = Some(link);
    Ok(())
}

pub(crate) fn local_kinship_type(
    state: &GameState,
    object: crate::ids::ObjectId,
) -> Option<crate::creature_types_v60::CreatureTypeV60> {
    let r = state.engine.linked_aura_operation_v1.runtime.as_ref()?;
    let live = state.objects.try_get(object)?;
    let link = crate::state::ObjectLinkV4 {
        object,
        zone_change_count: live.zone_change_count,
    };
    let mut plans = r.kinship_plans.iter().filter(|p| p.entered == Some(link));
    let p = plans.next()?;
    if plans.next().is_some()
        || live.v4.kinship_type_v1 != p.chosen
        || live.owner
            != p.choice
                .original
                .as_ref()
                .map_or(p.choice.controller, |o| o.owner)
    {
        return None;
    }
    p.chosen
}

pub(crate) fn commit_kinship_entry(
    state: &mut GameState,
    proposal: &ProposedEvent,
    object: crate::ids::ObjectId,
    entry: usize,
) -> Result<(), String> {
    use crate::banner_of_kinship_v1::entry::{EnteredV1, JournalV1};
    hook_crossed(state)?;
    if !crate::banner_of_kinship_v1::entry::owns_entry_definition(
        state.objects.get(object).card_def,
    ) {
        return Ok(());
    }
    let r = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Kinship entry lost native owner")?;
    let index = r
        .kinship_plans
        .iter()
        .position(|p| {
            p.committed.is_none()
                && p.choice.proposal == *proposal
                && p.entered.is_some_and(|l| l.object == object)
        })
        .ok_or("Kinship entry lost exact allocated roster member")?;
    let p = &r.kinship_plans[index];
    let entered = EnteredV1 {
        operation: r.kinship_start.ok_or("Kinship operation absent")?,
        capture: p.capture,
        answer: p.answer.ok_or("Kinship chosen receipt absent")?,
        entry: u32::try_from(entry).map_err(|_| "Kinship physical entry index overflow")?,
        source: crate::state::AbilitySourceContractV4::capture(state, object),
        chosen: p.chosen.ok_or("Kinship type absent")?,
        count: p.count.ok_or("Kinship amount absent")?,
    };
    let marker = u32::try_from(state.engine.event_history.len())
        .map_err(|_| "Kinship committed index overflow")?;
    hook_append(
        state,
        CommittedEvent::KinshipEntryV1 {
            journal: Box::new(JournalV1::Committed { entered }),
        },
    )?;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .kinship_plans[index]
        .committed = Some(marker);
    Ok(())
}

/// Called after the actual allocator/move and before entry observers.
pub(crate) fn commit_entry_color(
    state: &mut GameState,
    proposal: &ProposedEvent,
    object: crate::ids::ObjectId,
    entry: usize,
) -> Result<(), String> {
    hook_crossed(state)?;
    if !crate::heraldic_banner_v1::owns_definition(state.objects.get(object).card_def) {
        return Ok(());
    }
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Banner committed entry lost its operation owner")?;
    let index = runner
        .color_plans
        .iter()
        .position(|p| p.committed.is_none() && p.choice.proposal == *proposal)
        .ok_or("Banner committed entry was not in its actual pre-entry roster")?;
    let plan = runner.color_plans[index].clone();
    let color = plan
        .color
        .ok_or("Banner entry committed before its choice")?;
    let entered = crate::heraldic_banner_v1::EnteredV1 {
        operation: runner
            .banner_start
            .ok_or("Banner entry lost operation occurrence")?,
        capture: plan.capture,
        answer: plan.answer.ok_or("Banner entry lost chosen occurrence")?,
        entry: u32::try_from(entry).map_err(|_| "Banner entry index overflow")?,
        object: crate::state::AbilitySourceContractV4::capture(state, object),
        color,
    };
    state.objects.get_mut(object).v4.chosen_color = Some(color);
    let marker =
        u32::try_from(state.engine.event_history.len()).map_err(|_| "Banner marker overflow")?;
    let result = hook_append(
        state,
        CommittedEvent::BannerEntryColorCommittedV1 {
            entered: Box::new(entered),
        },
    );
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    note_bound_work_v1(|counts| {
        counts.banner_charges += 1;
        counts.first_banner_charge.get_or_insert((
            crate::step_bound_v1::steps_since_decision_v1(state),
            result.is_err(),
        ));
    });
    result?;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .color_plans[index]
        .committed = Some(marker);
    Ok(())
}

fn equipment_decision_v48(choice: &GeneralChoiceV36) -> Result<Decision, String> {
    match choice {
        #[cfg(feature = "popular-202612-fixtures")]
        GeneralChoiceV36::ExileOrderV1 { choice, .. } => Ok(Decision::ChooseEffectOption {
            player: choice.chooser(),
            source: choice.source,
            option_count: u16::try_from(choice.outcomes.len())
                .map_err(|_| "too many exile replacements")?,
        }),
        GeneralChoiceV36::CopyEntryOptionV1 { choice, .. } => Ok(Decision::ChooseEffectOption {
            player: choice.player,
            source: choice.physical.source,
            option_count: u16::try_from(choice.options.len())
                .map_err(|_| "too many copy entry options")?,
        }),
        GeneralChoiceV36::HallowV1 { choice } => Ok(hallow_decision(choice)),
        GeneralChoiceV36::MeddlingMageV1 { choice, group } => mage_entry::decision(choice, *group),
        GeneralChoiceV36::ShowAndTellV1 { choice, .. } => Ok(Decision::ChooseEffectTargets {
            player: choice.player,
            source: choice.physical.unwrap_or(choice.producer).source,
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            legal_targets: choice
                .candidates
                .iter()
                .map(|source| Target::Object(source.source))
                .collect(),
        }),
        GeneralChoiceV36::ReanimateMetamorphV1 { choice, .. }
        | GeneralChoiceV36::VialMetamorphV1 { choice, .. } => Ok(Decision::ChooseEffectTargets {
            player: choice.chooser(),
            source: choice.decision_source(),
            selected_count: 0,
            min_targets: 0,
            max_targets: 1,
            can_finish: true,
            legal_targets: choice
                .candidates
                .iter()
                .map(|source| Target::Object(source.source))
                .collect(),
        }),
        GeneralChoiceV36::KinshipV1 { choice, .. } => Ok(Decision::ChooseEntryCreatureTypeV1 {
            player: choice.controller,
            entry_ordinal: choice.ordinal,
            types: crate::creature_types_v60::CreatureTypeV60::ENGINE_CHOICES.to_vec(),
        }),
        GeneralChoiceV36::FakeAuraV50 { choice, .. } => Ok(Decision::ChooseEffectTargets {
            player: choice.owner,
            source: choice.aura.object,
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
            can_finish: false,
            legal_targets: choice
                .candidates
                .iter()
                .map(|host| Target::Object(host.object))
                .collect(),
        }),
        GeneralChoiceV36::TokenEquipmentV48 { choice, .. } => Ok(Decision::ChooseEffectTargets {
            player: choice.controller,
            source: choice.source.source,
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
            can_finish: false,
            legal_targets: choice
                .candidates
                .iter()
                .map(|c| Target::Object(c.object))
                .collect(),
        }),
        GeneralChoiceV36::Host { choice, .. } => Ok(Decision::ChooseEffectTargets {
            player: choice.owner,
            source: choice.aura.object,
            selected_count: 0,
            min_targets: 1,
            max_targets: 1,
            can_finish: false,
            legal_targets: choice
                .original_candidates
                .iter()
                .map(|c| Target::Object(c.object))
                .collect(),
        }),
        GeneralChoiceV36::Color { choice, .. } => Ok(Decision::ChooseEntryColorV36 {
            player: choice.controller,
            entry_ordinal: choice.ordinal,
            colors: crate::heraldic_banner_v1::COLORS,
        }),
    }
}
fn answer_equipment_checkpoint_v48(
    choice: &GeneralChoiceV36,
    action: Action,
) -> Result<GeneralAnswerV36, String> {
    match (choice, action) {
        #[cfg(feature = "popular-202612-fixtures")]
        (GeneralChoiceV36::ExileOrderV1 { choice, .. }, Action::ChooseEffectOption(index))
            if choice.outcomes.get(usize::from(index)).is_some() =>
        {
            Ok(GeneralAnswerV36::ExileOrderV1 {
                choice: choice.clone(),
                index,
            })
        }
        (GeneralChoiceV36::CopyEntryOptionV1 { choice, .. }, Action::ChooseEffectOption(index))
            if choice.options.get(usize::from(index)).is_some() =>
        {
            Ok(GeneralAnswerV36::CopyEntryOptionV1 {
                choice: choice.clone(),
                index,
            })
        }
        (GeneralChoiceV36::ShowAndTellV1 { choice, .. }, action) => {
            let selected = match action {
                Action::FinishEffectSelection => None,
                Action::ChooseEffectTarget(Target::Object(object)) => Some(
                    choice
                        .candidates
                        .iter()
                        .find(|source| source.source == object)
                        .copied()
                        .ok_or("Show and Tell answer is outside its actual menu")?,
                ),
                _ => return Err("Show and Tell needs its actual choice answer".into()),
            };
            Ok(GeneralAnswerV36::ShowAndTellV1 {
                choice: choice.clone(),
                selected,
            })
        }
        (
            GeneralChoiceV36::ReanimateMetamorphV1 { choice: copy, .. }
            | GeneralChoiceV36::VialMetamorphV1 { choice: copy, .. },
            action,
        ) => {
            let copied = match action {
                Action::FinishEffectSelection => None,
                Action::ChooseEffectTarget(Target::Object(object)) => Some(
                    copy.candidates
                        .iter()
                        .find(|source| source.source == object)
                        .copied()
                        .ok_or("Metamorph copy answer is outside its original menu")?,
                ),
                _ => return Err("Metamorph copy needs a native choice answer".into()),
            };
            Ok(
                if matches!(choice, GeneralChoiceV36::VialMetamorphV1 { .. }) {
                    GeneralAnswerV36::VialMetamorphV1 {
                        choice: copy.clone(),
                        copied,
                    }
                } else {
                    GeneralAnswerV36::ReanimateMetamorphV1 {
                        choice: copy.clone(),
                        copied,
                    }
                },
            )
        }
        (GeneralChoiceV36::MeddlingMageV1 { choice, group }, Action::ChooseEffectOption(index))
            if mage_entry::valid_index(choice, *group, index) =>
        {
            Ok(GeneralAnswerV36::MeddlingMageV1 {
                choice: choice.clone(),
                group: *group,
                index,
            })
        }
        (GeneralChoiceV36::KinshipV1 { choice, .. }, Action::ChooseEffectOption(index)) => {
            Ok(GeneralAnswerV36::KinshipV1 {
                choice: choice.clone(),
                chosen: crate::creature_types_v60::CreatureTypeV60::engine_choice(index)
                    .ok_or("Kinship type index outside full legal domain")?,
            })
        }
        (
            GeneralChoiceV36::FakeAuraV50 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => Ok(GeneralAnswerV36::FakeAuraV50 {
            choice: choice.clone(),
            selected: *choice
                .candidates
                .iter()
                .find(|host| host.object == id)
                .ok_or("host outside original untargeted Fake Aura menu")?,
        }),
        (
            GeneralChoiceV36::TokenEquipmentV48 { choice, .. },
            Action::ChooseEffectTarget(Target::Object(id)),
        ) => Ok(GeneralAnswerV36::TokenEquipmentV48 {
            choice: choice.clone(),
            selected: *choice
                .candidates
                .iter()
                .find(|c| c.object == id)
                .ok_or("selected token outside complete original roster")?,
        }),
        (GeneralChoiceV36::Host { choice, .. }, Action::ChooseEffectTarget(Target::Object(id))) => {
            Ok(GeneralAnswerV36::Host(AnswerV1 {
                choice: choice.clone(),
                host: *choice
                    .original_candidates
                    .iter()
                    .find(|c| c.object == id)
                    .ok_or("host outside original menu")?,
            }))
        }
        (GeneralChoiceV36::Color { choice, .. }, Action::ChooseEffectOption(index)) => {
            Ok(GeneralAnswerV36::Color {
                choice: choice.clone(),
                color: *crate::heraldic_banner_v1::COLORS
                    .get(index as usize)
                    .ok_or("color outside WUBRG")?,
            })
        }
        _ => Err("only the exact current operation owner may answer".into()),
    }
}

pub(crate) fn choose_created_token_v48(
    state: &mut GameState,
    choice: crate::season_token_attachment_v48::ChoiceV48,
) -> Result<Option<EffectObjectBinding>, String> {
    hook_crossed(state)?;
    crate::season_token_attachment_v48::validate_choice(state, &choice)?;
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("expanded token attachment has no genuine enclosing operation")?;
    if runner.checkpoint.is_some() {
        return Ok(None);
    }
    let input = crate::season_token_attachment_v48::InputV48 {
        original: runner
            .original_world_v48
            .clone()
            .ok_or("token attachment lost actual preoperation Season input")?,
        operation: runner.operation.clone(),
        prior_answers: runner.answers[..runner.cursor].to_vec(),
        choice: choice.clone(),
    };
    let answer = runner.answers.get(runner.cursor).cloned();
    let at = crate::season_token_attachment_v48::record(
        state,
        crate::season_token_attachment_v48::JournalV48::Input {
            input: Box::new(input),
        },
    );
    hook_crossed(state)?;
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .unwrap()
        .attachment_input_v48 = Some(at);
    match answer {
        Some(GeneralAnswerV36::TokenEquipmentV48 {
            choice: original,
            selected,
        }) => {
            if *original != choice || !choice.candidates.contains(&selected) {
                return Err("confirmed token attachment changed original roster".into());
            }
            state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_mut()
                .unwrap()
                .cursor += 1;
            Ok(Some(selected))
        }
        Some(_) => Err("token attachment replay changed confirmed answer kind".into()),
        None => {
            let mut snapshot = checkpoint_snapshot(state)?;
            let runner = state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_ref()
                .unwrap();
            if let Some(original) = runner.original_stack.last() {
                let absent = !snapshot
                    .stack
                    .iter()
                    .any(|row| row.v4.stack_item_id == original.v4.stack_item_id);
                let departed =
                    row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
                if absent && !departed {
                    snapshot.stack.insert(
                        runner
                            .original_stack
                            .len()
                            .saturating_sub(1)
                            .min(snapshot.stack.len()),
                        original.clone(),
                    );
                }
            }
            snapshot.engine.linked_aura_operation_v1 = StateV1::default();
            state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_mut()
                .unwrap()
                .checkpoint = Some((
                Box::new(snapshot),
                GeneralChoiceV36::TokenEquipmentV48 {
                    choice: Box::new(choice),
                    input: at,
                },
            ));
            Ok(None)
        }
    }
}

/// The opaque loan is created only by the authenticated gained-death return.
pub(crate) fn install_fake_aura_entry_v50(
    state: &mut GameState,
    loan: crate::fake_your_own_death_v50::return_aura::EntryLoanV50,
) -> Result<(), String> {
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_mut()
        .ok_or("Fake Aura entry lacks actual enclosing operation")?;
    if runner.active_fake_aura_entry_v50.is_some() {
        return Err("Fake Aura entry already has a private loan".into());
    }
    runner.active_fake_aura_entry_v50 = Some(loan);
    Ok(())
}
pub(crate) fn clear_fake_aura_entry_v50(state: &mut GameState) {
    if let Some(runner) = state.engine.linked_aura_operation_v1.runtime.as_mut() {
        runner.active_fake_aura_entry_v50 = None;
    }
}
pub(crate) fn fake_aura_entry_v50(
    state: &GameState,
) -> Option<&crate::fake_your_own_death_v50::return_aura::EntryLoanV50> {
    state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()?
        .active_fake_aura_entry_v50
        .as_ref()
}

/// Keep suspension distinct from the independently captured no-host result.
pub(crate) fn choose_fake_aura_v50(
    state: &mut GameState,
    choice: crate::fake_your_own_death_v50::return_aura::ChoiceV50,
) -> Result<
    (
        u64,
        crate::fake_your_own_death_v50::return_aura::SelectionV50,
    ),
    String,
> {
    use crate::fake_your_own_death_v50::return_aura::SelectionV50;
    hook_crossed(state)?;
    crate::fake_your_own_death_v50::return_aura::validate_choice(state, &choice)?;
    let runner = state
        .engine
        .linked_aura_operation_v1
        .runtime
        .as_ref()
        .ok_or("Fake Aura return has no genuine enclosing operation")?;
    if runner.checkpoint.is_some() {
        return Ok((0, SelectionV50::Suspended));
    }
    let input = crate::fake_your_own_death_v50::return_aura::InputV50 {
        original: runner
            .original_world_v50
            .clone()
            .ok_or("Fake Aura lost actual original operation input")?,
        operation: runner.operation.clone(),
        prior_answers: runner.answers[..runner.cursor].to_vec(),
        choice: choice.clone(),
    };
    let answer = runner.answers.get(runner.cursor).cloned();
    let at = crate::fake_your_own_death_v50::spell_custody::emit(
        state,
        crate::fake_your_own_death_v50::spell_custody::JournalV50::AuraReturnInput {
            input: Box::new(input),
        },
    );
    hook_crossed(state)?;
    match choice.candidates.as_slice() {
        [] => return Ok((at, SelectionV50::NoHost)),
        [host] => return Ok((at, SelectionV50::Host(*host))),
        _ => {}
    }
    match answer {
        Some(GeneralAnswerV36::FakeAuraV50 {
            choice: original,
            selected,
        }) => {
            if *original != choice || !choice.candidates.contains(&selected) {
                return Err(
                    "Fake Aura replay changed its original complete menu or owner answer".into(),
                );
            }
            state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_mut()
                .unwrap()
                .cursor += 1;
            Ok((at, SelectionV50::Host(selected)))
        }
        Some(_) => Err("Fake Aura replay changed its confirmed answer kind".into()),
        None => {
            let mut snapshot = checkpoint_snapshot(state)?;
            let runner = state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_ref()
                .unwrap();
            let original = runner
                .original_stack
                .last()
                .ok_or("Fake Aura choice lost original stack top")?;
            if snapshot
                .stack
                .iter()
                .any(|row| row.v4.stack_item_id == original.v4.stack_item_id)
            {
                return Err(
                    "Fake Aura choice did not borrow the actually removed original row".into(),
                );
            }
            let departed =
                row_left_stack_since_v1(&snapshot, original, runner.original_history_len);
            if !departed {
                snapshot.stack.insert(
                    runner
                        .original_stack
                        .len()
                        .saturating_sub(1)
                        .min(snapshot.stack.len()),
                    original.clone(),
                );
            }
            snapshot.engine.linked_aura_operation_v1 = StateV1::default();
            state
                .engine
                .linked_aura_operation_v1
                .runtime
                .as_mut()
                .unwrap()
                .checkpoint = Some((
                Box::new(snapshot),
                GeneralChoiceV36::FakeAuraV50 {
                    choice: Box::new(choice),
                    input: at,
                },
            ));
            Ok((at, SelectionV50::Suspended))
        }
    }
}

/// Genuine direct combat/counter operations use the same private whole-input owner.
pub(crate) fn run_drake_operation_v1(
    state: &mut GameState,
    operation: &OperationV1,
) -> Result<(), String> {
    // Its enclosing replays are work of this interval.
    crate::step_bound_v1::validate_metered_v1(state, crate::drake_hatcher_v1::custody::validate)
        .map_err(StopV1::into_native_v1)?;
    let replayed = replay_live_v1(state, operation);
    install_replayed(state, replayed)
}
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn replay_drake_enclosing_v1(
    original: &GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
) -> Result<GameState, String> {
    replay_general(original, operation, answers, used_banner)
        .map(|(world, _)| world)
        .map_err(StopV1::into_refusal)
}

#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
thread_local! {
    static BORROWED_DRAKE_REPLAY_FOR_TEST: std::cell::Cell<bool> = const {
        std::cell::Cell::new(false)
    };
}

/// Run an entire recorded game with the former staging path, including
/// reentrant validation, for receipt and timing comparisons in one binary.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn with_borrowed_drake_replays_for_test<T>(run: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            BORROWED_DRAKE_REPLAY_FOR_TEST.with(|mode| mode.set(self.0));
        }
    }
    let _restore = Restore(BORROWED_DRAKE_REPLAY_FOR_TEST.with(|mode| mode.replace(true)));
    run()
}

/// Consume the restored input of a custody validation. The original is
/// reconstructed only if the operation must retain a suspended checkpoint.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn replay_drake_enclosing_owned_v1(
    original: GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
    restore_original: &dyn Fn() -> Result<GameState, String>,
) -> Result<GameState, String> {
    replay_drake_enclosing_metered_v1(
        original,
        operation,
        answers,
        used_banner,
        restore_original,
        None,
    )
    .map(|(world, _)| world)
    .map_err(StopV1::into_refusal)
}

/// [`replay_drake_enclosing_owned_v1`] charged to the meter of the interval
/// its validation runs in, when it runs in one (`step_bound_v1`'s saved-state
/// validation frames): the replay starts from that meter and reports to it
/// on every outcome. Returns the replayed world with the decision it reached;
/// a crossing is settled on that world (its halt is the decision, unless an
/// earlier halt keeps precedence), and the caller reads it from the meter.
pub(crate) fn replay_drake_enclosing_metered_v1(
    original: GameState,
    operation: &OperationV1,
    answers: &[GeneralAnswerV36],
    used_banner: bool,
    restore_original: &dyn Fn() -> Result<GameState, String>,
    validation_budget: Option<&mut crate::event_history_v1::StepBudgetV1>,
) -> Result<(GameState, Option<Decision>), StopV1> {
    #[cfg(all(
        test,
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    ))]
    if BORROWED_DRAKE_REPLAY_FOR_TEST.with(std::cell::Cell::get) {
        return replay_general_input_v1(
            ReplayInputV1::Borrowed {
                original: &original,
                validation_budget,
                driver: false,
            },
            operation,
            answers,
            used_banner,
            None,
            None,
            None,
        );
    }
    replay_general_input_v1(
        ReplayInputV1::DrakeValidation {
            original: Box::new(original),
            validation_budget,
        },
        operation,
        answers,
        used_banner,
        None,
        Some(restore_original),
        None,
    )
}

/// Deliberately invalid saved-output mutation for the Drake memoization test.
/// This is not an operation owner or a production constructor. The runtime is
/// absent from serde but present in typed equality, so eligibility must fail.
#[cfg(all(
    test,
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
pub(crate) fn tamper_drake_saved_output_runtime_for_test(state: &mut GameState) {
    assert!(!locally_owned(state));
    let runner = RunnerV1 {
        hallow_batch: None,

        kinship_start: None,
        kinship_plans: Vec::new(),
        mage_start: None,
        mage_plans: Vec::new(),
        mage_names_v2: true,
        mox_after_entry: false,
        original_stack: state.stack.clone(),
        original_history_len: state.engine.event_history.len(),
        batch_depth: 0,
        deferred_departures: Vec::new(),
        answers: Vec::new(),
        cursor: 0,
        checkpoint: None,
        operation: OperationV1::Advance,
        original_sha256: original_sha256(state),
        banner_start: None,
        color_plans: Vec::new(),
        used_banner: false,
        original_world_v48: None,
        attachment_input_v48: None,
        original_world_v50: None,
        active_fake_aura_entry_v50: None,
        metamorph_mage_copies: Vec::new(),
        #[cfg(feature = "popular-202612-fixtures")]
        creature_entries: Vec::new(),
        copy_resolution: None,
        held_face_down_payments: Vec::new(),
        show_and_tell_entries: Vec::new(),
    };
    state.engine.linked_aura_operation_v1.runtime = Some(Box::new(runner));
}

#[cfg(all(test, feature = "popular-202612-fixtures"))]
mod popular_payment_receipt_tests;

mod genesis_current_slots_v69;
pub(crate) use genesis_current_slots_v69::sample_genesis_checkpoint_v69;

#[cfg(all(test, feature = "popular-202612-fixtures"))]
mod popular_held_face_down_tests;

#[cfg(all(test, feature = "eternal-fixtures"))]
mod held_mage_tests;

#[cfg(test)]
mod runner_serde_tests {
    use super::*;

    #[test]
    fn catalog_check_owner_matches_plain_walk_across_threads() {
        let state = GameState::new_from_libraries(&[], &[], |_| String::new(), 1);
        assert!(!locally_owned(&state) && !has_pending(&state) && !potential_operation(&state));
        let start = std::sync::Barrier::new(4);
        let results = std::thread::scope(|scope| {
            let handles = [(); 4].map(|_| {
                scope.spawn(|| {
                    start.wait();
                    needs_event_owner(&state)
                })
            });
            handles.map(|handle| handle.join().unwrap())
        });
        let expected = crate::card_def::CARD_DEFS
            .iter()
            .enumerate()
            .any(|(id, _)| {
                crate::heraldic_banner_v1::owns_definition(id as u16)
                    || crate::banner_of_kinship_v1::entry::owns_entry_definition(id as u16)
                    || mage_entry::owns_definition(id as u16)
            });
        assert_eq!(results, [expected; 4]);
        assert_eq!(needs_event_owner(&state), expected);
        #[cfg(not(feature = "limited-fdn-fixtures"))]
        assert!(!expected);
    }

    #[test]
    fn row_departure_binds_to_the_row_and_history_range() {
        use crate::ids::{ObjectId, StackItemId};
        use crate::state::{CastMethodV4, StackItem, StackItemKind, StackStateV4};

        let mut state = GameState::new_from_libraries(&[], &[], |_| String::new(), 1);
        let row = StackItem {
            kind: StackItemKind::Spell,
            source: ObjectId(1),
            controller: PlayerId::P0,
            targets: Vec::new(),
            is_copy: false,
            inline_effect: None,
            discarded: Vec::new(),
            is_flashback: false,
            mode_chosen: 0,
            madness_offer: false,
            kicked: false,
            v4: StackStateV4 {
                stack_item_id: StackItemId(1),
                ..StackStateV4::spell(CastMethodV4::Normal)
            },
        };
        let stack_item_id = row.v4.stack_item_id;
        let other_object = ObjectId(2);
        let other_stack_item = StackItemId(2);

        assert!(!row_left_stack_since_v1(&state, &row, 0));
        for event in [
            CommittedEvent::ZoneChange {
                object: other_object,
                from: Zone::Stack,
                to: Zone::Graveyard,
                controller_before: row.controller,
            },
            CommittedEvent::ZoneChange {
                object: row.source,
                from: Zone::Hand,
                to: Zone::Graveyard,
                controller_before: row.controller,
            },
            CommittedEvent::SpellCopyCeasedV1 {
                copy: other_object,
                stack_item_id,
            },
            CommittedEvent::SpellCopyCeasedV1 {
                copy: row.source,
                stack_item_id: other_stack_item,
            },
            CommittedEvent::PrepareCopyCeasedV1 {
                stack_item_id: other_stack_item,
            },
        ] {
            state.engine.event_history.push(event).unwrap();
        }
        assert!(!row_left_stack_since_v1(&state, &row, 0));

        let from = state.engine.event_history.len();
        for event in [
            CommittedEvent::ZoneChange {
                object: row.source,
                from: Zone::Stack,
                to: Zone::Graveyard,
                controller_before: row.controller,
            },
            CommittedEvent::SpellCopyCeasedV1 {
                copy: row.source,
                stack_item_id,
            },
            CommittedEvent::PrepareCopyCeasedV1 { stack_item_id },
        ] {
            let mut state = state.clone();
            state.engine.event_history.push(event).unwrap();
            assert!(row_left_stack_since_v1(&state, &row, from));
            assert!(!row_left_stack_since_v1(&state, &row, from + 1));
        }
    }

    pub(super) fn runner(mage_names_v2: bool) -> RunnerV1 {
        RunnerV1 {
            hallow_batch: None,

            kinship_start: None,
            kinship_plans: Vec::new(),
            original_stack: Vec::new(),
            original_history_len: 0,
            batch_depth: 0,
            deferred_departures: Vec::new(),
            answers: Vec::new(),
            cursor: 0,
            checkpoint: None,
            operation: OperationV1::Advance,
            original_sha256: String::new(),
            banner_start: None,
            color_plans: Vec::new(),
            used_banner: false,
            original_world_v48: None,
            attachment_input_v48: None,
            original_world_v50: None,
            active_fake_aura_entry_v50: None,
            mage_start: None,
            mage_plans: Vec::new(),
            mage_names_v2,
            mox_after_entry: false,
            metamorph_mage_copies: Vec::new(),
            #[cfg(feature = "popular-202612-fixtures")]
            creature_entries: Vec::new(),
            copy_resolution: None,
            held_face_down_payments: Vec::new(),
            show_and_tell_entries: Vec::new(),
        }
    }

    /// Rows 7 and 18: a crossing that kept an earlier halt's precedence
    /// records no bound source, yet it ends a reconstruction all the same:
    /// no whole-world comparison or retry follows it.
    #[test]
    fn step_bound_a_crossing_behind_an_earlier_halt_exhausts_the_reconstruction() {
        use crate::step_bound_v1::STEP_BOUND_V1;

        let crossed = crate::event_history_v1::StepBudgetV1 {
            steps: STEP_BOUND_V1 + 1,
            halt_before_overrun: Some((
                crate::engine::UnsupportedMechanic::InvalidEffectContinuation,
                crate::ids::ObjectId(3),
            )),
            ..Default::default()
        };
        assert!(crossed.halt_source.is_none());
        assert!(ValidationReplayV1(Some(crossed)).exhausted());
        let mut at_bound = crossed;
        at_bound.steps = STEP_BOUND_V1;
        at_bound.halt_before_overrun = None;
        assert!(!ValidationReplayV1(Some(at_bound)).exhausted());
        assert!(!ValidationReplayV1(None).exhausted());
    }

    #[test]
    fn step_bound_padded_hallow_menu_refuses_unoffered_index_without_metering() {
        use crate::eternal_pauper_pf1c_v1::ordinary_damage::OrdinaryV1;
        use crate::ids::ObjectId;
        use crate::state::ObjectLinkV4;
        use crate::step_bound_v1::{steps_since_decision_v1, STEP_BOUND_V1};

        let mut state = GameState::new_from_libraries(&[], &[], |_| String::new(), 1);
        let source = ObjectId(0);
        let event = ProposedEvent::damage(source, Target::Player(PlayerId::P0), 3);
        let ProposedEvent::Damage(damage) = event.clone() else {
            unreachable!();
        };
        let mut choice = HallowChoiceV1 {
            cohort: None,
            damage,
            source: ObjectLinkV4 {
                object: source,
                zone_change_count: 0,
            },
            source_zone: Zone::Stack,
            chooser: PlayerId::P0,
            beneficiaries: vec![PlayerId::P1],
            circle: None,
            ordinary: vec![OrdinaryV1::PreventAll],
            redirect_sources: None,
        };
        let answer = Action::ChooseEffectOption(0);
        assert!(hallow_choice_offers(&choice, &answer));
        choice
            .ordinary
            .resize(STEP_BOUND_V1 as usize - 1, OrdinaryV1::PreventAll);
        assert!(matches!(
            hallow_decision(&choice),
            Decision::ChooseEffectOption {
                option_count: 0,
                ..
            }
        ));

        state.engine.linked_aura_operation_v1.pending_hallow_v1 =
            Some(Box::new(HallowCheckpointV1 {
                circle_global_order: false,
                expanded_damage_order: true,
                original: Box::new(state.clone()),
                operation: OperationV1::Event(event),
                answers: Vec::new(),
                choice: Box::new(choice),
                used_banner: false,
            }));
        assert!(needs_event_owner(&state));
        state.engine.linked_aura_operation_v1.runtime = Some(Box::new(runner(true)));
        assert!(!needs_event_owner(&state));
        state.engine.linked_aura_operation_v1.runtime = None;
        let restored: GameState =
            serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
        // Restored, the padded checkpoint is a legacy checkpoint: the answer
        // first reissues the decision through the metered driver. Below the
        // bound that reissue (charged once) exposes no option, so nothing is
        // admitted and repeated answers charge nothing more; the world is
        // never changed.
        let mut below = restored.clone();
        assert!(crate::engine::step(&mut below, answer.clone()).is_err());
        let reissued = steps_since_decision_v1(&below);
        assert!(reissued >= 1);
        assert_eq!(below, restored);
        assert!(below.engine.halted.is_none());
        for _ in 0..3 {
            assert!(crate::engine::step(&mut below, answer.clone()).is_err());
            assert_eq!(steps_since_decision_v1(&below), reissued);
            assert_eq!(below, restored);
        }
        // At the bound the reissue's first charge is the crossing: it
        // settles with its own source, before any answer is admitted.
        let mut at_bound = restored.clone();
        for _ in 0..STEP_BOUND_V1 {
            at_bound
                .engine
                .event_history
                .note_step_v1()
                .defer_crossing_v1();
        }
        crate::engine::step(&mut at_bound, answer).unwrap();
        assert_eq!(steps_since_decision_v1(&at_bound), STEP_BOUND_V1 + 1);
        assert!(matches!(
            at_bound.engine.halted,
            Some((crate::engine::UnsupportedMechanic::StepBoundExceeded, _))
        ));
        assert_eq!(at_bound, {
            let mut expected = restored.clone();
            expected.engine.halted = at_bound.engine.halted;
            expected
        });
    }

    #[test]
    fn replay_borrow_runner_keeps_mage_name_profile_and_default_bytes() {
        for mage_names_v2 in [true, false] {
            let borrow = EndTurnReplayBorrowV1 {
                runner: Some(Box::new(runner(mage_names_v2))),
            };
            let bytes = serde_json::to_string(&borrow).unwrap();
            for key in [
                "mage_names_v2",
                "metamorph_mage_copies",
                "show_and_tell_entries",
            ] {
                assert_eq!(
                    bytes.contains(key),
                    key == "mage_names_v2" && !mage_names_v2
                );
            }
            let restored: EndTurnReplayBorrowV1 = serde_json::from_str(&bytes).unwrap();
            assert_eq!(restored, borrow);
            let panda = PandaReplayBorrowV1 {
                runner: borrow.runner,
            };
            let restored: PandaReplayBorrowV1 =
                serde_json::from_slice(&serde_json::to_vec(&panda).unwrap()).unwrap();
            assert_eq!(restored, panda);
        }
    }

    /// Round 23 (audit finding 7) and round 24 (the round-23 review's
    /// finding 3): a crossing in either digest attempt is final, and each
    /// attempt's error is checked against the budget that produced it. With
    /// the replay's budget latched, the v1 attempt's crossing is not replaced
    /// by the v2 attempt's digest refusal, and a crossing in the v2 attempt
    /// (any reserved crossing string) is not retried. The same string from a
    /// metered replay whose budget holds no crossing trips the guard (a debug
    /// assertion; a release build compiles it out). An unmetered replay's
    /// string came from its own budget, which went with it (the crossed arm
    /// of `ValidationReplayV1::rebuild`): an ordinary refusal, final too.
    #[test]
    fn a_crossing_in_either_digest_attempt_is_final() {
        use crate::event_history_v1::StepBudgetV1;
        use crate::step_bound_v1::{
            INTERVAL_CROSSED_V1, LINKED_REPLAY_CROSSED_V1, RECONSTRUCTION_CROSSED_V1, STEP_BOUND_V1,
        };
        let latched = || {
            ValidationReplayV1(Some(StepBudgetV1 {
                steps: STEP_BOUND_V1 + 1,
                ..Default::default()
            }))
        };
        let mut replay = latched();
        let mut attempts = 0;
        let result: Result<(), String> = as_recorded_in_replay(&mut replay, |_| {
            attempts += 1;
            if attempts == 1 {
                Err("Meddling Mage checkpoint, entrant or original choice changed".into())
            } else {
                Err(RECONSTRUCTION_CROSSED_V1.into())
            }
        });
        assert_eq!(attempts, 2);
        assert_eq!(result, Err(RECONSTRUCTION_CROSSED_V1.to_string()));
        for crossing in [
            RECONSTRUCTION_CROSSED_V1,
            LINKED_REPLAY_CROSSED_V1,
            INTERVAL_CROSSED_V1,
        ] {
            let mut replay = latched();
            let mut attempts = 0;
            let result: Result<(), String> = as_recorded_in_replay(&mut replay, |_| {
                attempts += 1;
                Err(crossing.into())
            });
            assert_eq!(
                (attempts, result),
                (1, Err(crossing.to_string())),
                "{crossing}"
            );
            let mut uncrossed = ValidationReplayV1(Some(StepBudgetV1::default()));
            let tripped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _: Result<(), String> =
                    as_recorded_in_replay(&mut uncrossed, |_| Err(crossing.into()));
            }))
            .is_err();
            assert_eq!(tripped, cfg!(debug_assertions), "{crossing}");
            let mut unmetered = ValidationReplayV1(None);
            let mut attempts = 0;
            let result: Result<(), String> = as_recorded_in_replay(&mut unmetered, |_| {
                attempts += 1;
                Err(crossing.into())
            });
            assert_eq!(
                (attempts, result),
                (1, Err(crossing.to_string())),
                "unmetered {crossing}"
            );
        }
    }

    /// Round 23 (audit finding 3): public validation on an interval that
    /// already crossed refuses before the checkpoint lookup or any detached
    /// replay. The crossing stays latched for the driver to settle.
    #[test]
    fn public_validation_refuses_a_crossed_interval_first() {
        let mut state = GameState::new_from_libraries(&[], &[], |_| String::new(), 1);
        assert_eq!(validate(&state), Ok(()));
        let mut budget = state.engine.event_history.step_budget_v1();
        budget.steps = crate::step_bound_v1::STEP_BOUND_V1 + 1;
        state.engine.event_history.set_step_budget_v1(budget);
        assert_eq!(
            validate(&state),
            Err(crate::step_bound_v1::INTERVAL_CROSSED_V1.to_string())
        );
        assert!(
            state.engine.halted.is_none(),
            "the crossing stays latched, unsettled"
        );
    }

    /// Round 24 (the round-23 review's finding 2): a preflight that already
    /// validated this world does not hand its cached success to an interval
    /// that crossed since; the meter is read first.
    #[test]
    fn preflight_validation_refuses_a_crossed_interval_first() {
        let mut state = GameState::new_from_libraries(&[], &[], |_| String::new(), 1);
        assert_eq!(
            preflight_with_validated_checkpoint(&mut state, |state| validate(state)),
            Ok(())
        );
        let crossed = preflight_with_validated_checkpoint(&mut state, |state| {
            let mut budget = state.engine.event_history.step_budget_v1();
            budget.steps = crate::step_bound_v1::STEP_BOUND_V1 + 1;
            state.engine.event_history.set_step_budget_v1(budget);
            validate(state)
        });
        assert_eq!(
            crossed,
            Err(crate::step_bound_v1::INTERVAL_CROSSED_V1.to_string())
        );
        assert!(
            state.engine.halted.is_none(),
            "the crossing stays latched, unsettled"
        );
    }
}
