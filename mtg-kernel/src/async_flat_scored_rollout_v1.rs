//! Deterministic asynchronous rollout with worker-side typed encoding and
//! synchronous broker-side batch scoring.
//!
//! This module is deliberately additive to [`crate::async_rollout_v2`]. The
//! legacy seeded-uniform scheduler keeps its sampler, mailbox, digest, and
//! public behavior unchanged. Here workers advance fixed-stride logical lanes
//! to global quiescent rounds, retain all consume authority and operational
//! action-object rows, and send only active typed model prefixes to the broker.
//! The broker stable-sorts a complete round, scores every deterministic chunk,
//! validates every output, samples with a versioned per-episode seed schedule,
//! and only then replies to any worker.
//!
//! A cooperative deadline bounds scheduler waits. As with async rollout v2,
//! Rust cannot safely kill a worker stuck inside a non-returning engine call or
//! a scorer that never returns; hard enforcement requires process isolation.

use crate::async_rollout::{AsyncRolloutEpisodeV1, AsyncRolloutTerminalV1};
use crate::async_rollout_v2::{
    wall_limit_v2, AsyncRolloutConfigV2, ASYNC_ROLLOUT_MAX_SESSIONS_PER_WORKER_V2,
    ASYNC_ROLLOUT_MAX_WORKERS_V2,
};
use crate::fast_sampler::{
    FastCategoricalError, FastCategoricalScratch, FAST_CATEGORICAL_MAX_ACTIONS,
};
use crate::flat_policy_v1::{
    FlatCompletedDungeonV1, FlatContextElementKindV1, FlatContextKindV1, FlatContextPathElementV1,
    FlatDecisionBindingV1, FlatDecisionEncoderV1, FlatDecisionErrorV1, FlatDecisionV1,
    FlatEffectSubtypeChangeKindV1, FlatEffectSubtypeChangeV1, FlatGlobalsV1,
    FlatObjectAbilityUseV1, FlatObjectCoreV1, FlatObjectGoadV1, FlatObjectGroupV1,
    FlatObjectSourceKindV1, FlatObjectSubtypeV1, FlatPendingEffectChoiceV1,
    FlatPolicyContractDigestsV1, FlatRelationV1, FlatRelativePlayerV1, FlatScorerActionCoreV1,
    FlatScorerActionRefV1, FlatScoringDecisionViewV1, FlatScoringOwnedBuffersV1,
    FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V1, FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V1,
    FLAT_POLICY_CONTEXT_SUBROLE_MAPPING_VERSION_V1, FLAT_POLICY_CONTRACT_DIGESTS_V1,
    FLAT_POLICY_ENUM_MAPPING_VERSION_V1, FLAT_POLICY_FEATURE_INVENTORY_VERSION_V1,
    FLAT_POLICY_OBJECT_GROUP_MAPPING_VERSION_V1, FLAT_POLICY_RELATION_ROLE_MAPPING_VERSION_V1,
    FLAT_POLICY_TYPED_LAYOUT_VERSION_V1, FLAT_SCORER_ACTION_REF_VERSION_V1,
    FLAT_SCORER_PACKET_VERSION_V1, FLAT_SCORER_VISIBLE_MANIFEST_V1,
    FLAT_SCORER_VISIBLE_MANIFEST_VERSION_V1,
};
use crate::flat_policy_v2::FlatScoringDecisionViewV2;
use crate::kernel_native_search_opponent_v1::KernelNativeSearchOpponentV1;
use crate::native_full_episode_trajectory_v1::NativeTrajectoryActorRoleV1;
use crate::native_full_episode_trajectory_v2::{
    NativeEnvironmentWindowPreflightAuthorityV2, NativeFullEpisodeTrajectoryStartV2,
    NativeRunBoundFullEpisodeAccumulatorV2,
};
use crate::native_ladder_opponent_v1::LadderOpponentEngineV1;
use crate::native_opponent_sampler_v1::select_native_trainer_opponent_action_v1;
use crate::native_population_opponent_v1::{
    PopulationOpponentEngineV1, PopulationSlotKindV1, PopulationSlotV1,
};
use crate::native_search_trajectory_v3::{
    NativeLaneTrajectoryAccumulatorV3, NativeLaneTrajectoryReceiptV3, NativeLaneTrajectoryRowV3,
    NativeSearchTrajectoryAccumulatorV3,
};
use crate::native_trainer_schedule_v1::{
    derive_native_trainer_learner_action_seed_v1, derive_native_trainer_opponent_group_seed_v1,
    native_trainer_episode_schedule_v1,
};
use crate::native_trainer_schedule_v2::{
    derive_native_trainer_opponent_policy_substep_seed_v2, OpponentLadderPoolMemberV2,
};
use crate::rl::{
    derive_env_seed, derive_policy_seed, PlayerSeatV1, TerminalClassificationV1, TerminalOutcomeV1,
    TerminalSafeCodeV2,
};
use crate::rl_session::{
    FastActorDecisionKindV1, FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1,
    RlSessionTerminalV1, FLAT_ACTION_CANDIDATE_COMMITMENT_VERSION_V1,
    FLAT_ACTION_CARD_TOKEN_MAPPING_VERSION_V1, FLAT_ACTION_DECISION_SLICE_VERSION_V1,
    FLAT_ACTION_REF_ROLE_MAPPING_VERSION_V1,
};
use crate::state::SplitMix64;
use std::fmt;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::thread::{self, JoinHandle};
use std::time::Instant;

pub const ASYNC_FLAT_SCORED_ROLLOUT_VERSION_V1: u32 = 1;
pub const ASYNC_FLAT_SCORED_SAMPLER_VERSION_V1: u32 = 1;
pub const ASYNC_FLAT_SCORED_SPLITMIX_GAMMA_V1: u64 = 0x9E37_79B9_7F4A_7C15;
pub const ASYNC_FLAT_SCORED_SAMPLER_ID_V1: &str =
    "derive-policy-seed-plus-decision-ordinal-splitmix-gamma-fast-categorical-v1";

const FNV1A64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A64_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Crate-private execution schedule selected before worker construction.
/// Public V1/V2 entry points always select `Legacy`; only the native trainer
/// integration path may select the frozen Python-compatible schedule, and
/// only the environment randomization V2 trainer path, which must also
/// surrender a consumed window-preflight authority, may select the
/// environment V2 variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum FlatScoredExecutionScheduleV1 {
    Legacy,
    NativeTrainerV1 { base_seed: u64 },
    NativeTrainerEnvironmentRandomizationV2 { base_seed: u64 },
}

/// Private worker projection of the sealed run environment, derived once from
/// the execution schedule after the consumed window-preflight authority has
/// been validated. This is the only environment fact a worker or session
/// reset ever sees; the authority itself never crosses into a worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlatScoredSessionEnvironmentV1 {
    Legacy,
    EnvironmentRandomizationV2,
}

impl FlatScoredExecutionScheduleV1 {
    /// Exhaustive: every schedule maps to exactly one session environment.
    pub(crate) const fn session_environment_v1(self) -> FlatScoredSessionEnvironmentV1 {
        match self {
            Self::Legacy | Self::NativeTrainerV1 { .. } => FlatScoredSessionEnvironmentV1::Legacy,
            Self::NativeTrainerEnvironmentRandomizationV2 { .. } => {
                FlatScoredSessionEnvironmentV1::EnvironmentRandomizationV2
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct NativeOpenPhysicalGroupV1 {
    physical_decision_id: u64,
    acting_player: PlayerSeatV1,
    substep_count: u32,
    next_substep_index: u32,
    next_policy_step: u64,
    actor_group_ordinal: u64,
    opponent_group_seed: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeActionPreflightV1 {
    pub(crate) action_seed: u64,
    pub(crate) actor_physical_decision_ordinal: u64,
    opponent_selected_index: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeLaneScheduleStateV1 {
    base_seed: u64,
    episode_index: u64,
    learner_seat: PlayerSeatV1,
    learner_completed_group_count: u64,
    opponent_completed_group_count: u64,
    learner_policy_step_count: u64,
    opponent_policy_step_count: u64,
    open_group: Option<NativeOpenPhysicalGroupV1>,
    /// The episode's resolved ladder pool member (Self-Play Ladder Design
    /// Contract S2, Section 3), or `None` when no ladder engine is
    /// configured for this lane. `None` reproduces today's opponent branch
    /// exactly (bit-identical uniform sampling); `Some(UniformFloor)` also
    /// reproduces it exactly (Section 3's floor slot reuses the frozen
    /// uniform sampler verbatim); `Some(policy_member)` defers opponent
    /// action selection to the caller, which must encode the decision and
    /// consult the ladder engine.
    ladder_member: Option<OpponentLadderPoolMemberV2>,
    /// The one immutable population slot selected for this episode, or
    /// `None` when the population runtime is not installed.
    population_slot: Option<PopulationSlotV1>,
}

impl NativeLaneScheduleStateV1 {
    pub(crate) fn new(
        base_seed: u64,
        episode_index: u64,
        learner_seat: PlayerSeatV1,
        ladder_member: Option<OpponentLadderPoolMemberV2>,
    ) -> Self {
        Self::new_with_population_v1(base_seed, episode_index, learner_seat, ladder_member, None)
            .expect("the legacy constructor never installs both opponent engines")
    }

    fn new_with_population_v1(
        base_seed: u64,
        episode_index: u64,
        learner_seat: PlayerSeatV1,
        ladder_member: Option<OpponentLadderPoolMemberV2>,
        population_slot: Option<PopulationSlotV1>,
    ) -> Result<Self, ()> {
        if ladder_member.is_some() && population_slot.is_some() {
            return Err(());
        }
        Ok(Self {
            base_seed,
            episode_index,
            learner_seat,
            learner_completed_group_count: 0,
            opponent_completed_group_count: 0,
            learner_policy_step_count: 0,
            opponent_policy_step_count: 0,
            open_group: None,
            ladder_member,
            population_slot,
        })
    }

    fn actor_group_ordinal(self, actor: PlayerSeatV1) -> u64 {
        if actor == self.learner_seat {
            self.learner_completed_group_count
        } else {
            self.opponent_completed_group_count
        }
    }

    fn completed_group_count(self) -> Option<u64> {
        self.learner_completed_group_count
            .checked_add(self.opponent_completed_group_count)
    }

    fn committed_policy_step_count(self) -> Option<u64> {
        self.learner_policy_step_count
            .checked_add(self.opponent_policy_step_count)
    }

    /// Validate the entire declared group at substep zero before deriving or
    /// releasing its first action. The checks depend only on episode-local
    /// state and frozen trainer caps, never worker/lane/batch topology.
    pub(crate) fn preflight_action_seed(
        &mut self,
        decision: FastActorDecisionV1,
        max_physical_decisions: u64,
        max_policy_steps: u64,
    ) -> Result<NativeActionPreflightV1, ()> {
        if decision.episode_id != self.episode_index
            || decision.legal_action_count == 0
            || decision.substep_count == 0
            || decision.substep_index >= decision.substep_count
            || self.committed_policy_step_count() != Some(decision.step)
        {
            return Err(());
        }
        let (open, begins_group) = match self.open_group {
            None => {
                if decision.substep_index != 0
                    || self.completed_group_count() != Some(decision.physical_decision_id)
                    || decision
                        .physical_decision_id
                        .checked_add(1)
                        .is_none_or(|count| count > max_physical_decisions)
                    || decision
                        .step
                        .checked_add(u64::from(decision.substep_count))
                        .is_none_or(|count| count > max_policy_steps)
                {
                    return Err(());
                }
                let actor_group_ordinal = self.actor_group_ordinal(decision.acting_player);
                // A completed group must be representable before its first
                // action. This keeps ordinal overflow on the preflight side of
                // the engine-mutation boundary.
                actor_group_ordinal.checked_add(1).ok_or(())?;
                let opponent_group_seed = if decision.acting_player == self.learner_seat {
                    None
                } else {
                    Some(
                        derive_native_trainer_opponent_group_seed_v1(
                            self.base_seed,
                            self.episode_index,
                            actor_group_ordinal,
                        )
                        .map_err(|_| ())?,
                    )
                };
                (
                    NativeOpenPhysicalGroupV1 {
                        physical_decision_id: decision.physical_decision_id,
                        acting_player: decision.acting_player,
                        substep_count: decision.substep_count,
                        next_substep_index: 0,
                        next_policy_step: decision.step,
                        actor_group_ordinal,
                        opponent_group_seed,
                    },
                    true,
                )
            }
            Some(open)
                if open.physical_decision_id == decision.physical_decision_id
                    && open.acting_player == decision.acting_player
                    && open.substep_count == decision.substep_count
                    && open.next_substep_index == decision.substep_index
                    && open.next_policy_step == decision.step =>
            {
                (open, false)
            }
            Some(_) => return Err(()),
        };
        let (action_seed, opponent_selected_index) = if decision.acting_player == self.learner_seat
        {
            if open.opponent_group_seed.is_some() {
                return Err(());
            }
            (
                derive_native_trainer_learner_action_seed_v1(
                    self.base_seed,
                    self.episode_index,
                    open.actor_group_ordinal,
                    decision.substep_index,
                )
                .map_err(|_| ())?,
                None,
            )
        } else {
            // The group seed is derived exactly when the physical group
            // opens. Every declared substep then enters either the frozen
            // native opponent sampler (no ladder engine, or this episode's
            // resolved member is the uniform floor: bit-identical to a
            // uniform run either way) or is deferred to the caller for
            // ladder-policy scoring (Self-Play Ladder Design Contract S2,
            // Section 5): the caller has `session`/`F::encode_packet`,
            // which this schedule-only state does not.
            open.opponent_group_seed.ok_or(())?;
            match (self.ladder_member, self.population_slot) {
                (None, None) | (Some(OpponentLadderPoolMemberV2::UniformFloor), None) => {
                    let selected = select_native_trainer_opponent_action_v1(
                        self.base_seed,
                        self.episode_index,
                        open.actor_group_ordinal,
                        decision.substep_index,
                        decision.legal_action_count,
                    )
                    .map_err(|_| ())?;
                    (selected.action_seed, Some(selected.selected_index))
                }
                (Some(_), None) | (None, Some(_)) => {
                    // Deferred: `action_seed` here is the
                    // `train-opponent-policy-substep` seed the caller must
                    // pass to the ladder engine's softmax sampling, derived
                    // here (pure schedule math, no session needed) so the
                    // caller does not duplicate this derivation.
                    let seed = derive_native_trainer_opponent_policy_substep_seed_v2(
                        self.base_seed,
                        self.episode_index,
                        open.actor_group_ordinal,
                        decision.substep_index,
                    )
                    .map_err(|_| ())?;
                    (seed, None)
                }
                (Some(_), Some(_)) => return Err(()),
            }
        };
        // Opening a group is transactional with seed derivation and opponent
        // selection. A failed preflight cannot leave a partial open group.
        if begins_group {
            self.open_group = Some(open);
        }
        Ok(NativeActionPreflightV1 {
            action_seed,
            actor_physical_decision_ordinal: open.actor_group_ordinal,
            opponent_selected_index,
        })
    }

    /// Commit only after the selected action has been accepted by the engine.
    /// Actor-local physical ordinals advance on the declared final substep,
    /// never on policy substeps or scheduler rounds.
    pub(crate) fn commit_action(&mut self, decision: FastActorDecisionV1) -> Result<(), ()> {
        let open = self.open_group.as_mut().ok_or(())?;
        if open.physical_decision_id != decision.physical_decision_id
            || open.acting_player != decision.acting_player
            || open.substep_count != decision.substep_count
            || open.next_substep_index != decision.substep_index
            || open.next_policy_step != decision.step
        {
            return Err(());
        }
        if decision.acting_player == self.learner_seat {
            self.learner_policy_step_count =
                self.learner_policy_step_count.checked_add(1).ok_or(())?;
        } else {
            self.opponent_policy_step_count =
                self.opponent_policy_step_count.checked_add(1).ok_or(())?;
        }
        let group_complete = decision
            .substep_index
            .checked_add(1)
            .is_some_and(|next| next == decision.substep_count);
        if group_complete {
            if decision.acting_player == self.learner_seat {
                self.learner_completed_group_count = self
                    .learner_completed_group_count
                    .checked_add(1)
                    .ok_or(())?;
            } else {
                self.opponent_completed_group_count = self
                    .opponent_completed_group_count
                    .checked_add(1)
                    .ok_or(())?;
            }
            self.open_group = None;
        } else {
            open.next_substep_index = open.next_substep_index.checked_add(1).ok_or(())?;
            open.next_policy_step = open.next_policy_step.checked_add(1).ok_or(())?;
        }
        Ok(())
    }

    pub(crate) fn validate_terminal(self, terminal: &RlSessionTerminalV1) -> Result<(), ()> {
        if self.open_group.is_some()
            || terminal.episode_id != self.episode_index
            || terminal.terminal_classification != TerminalClassificationV1::Natural
            || terminal.terminal_code != TerminalSafeCodeV2::NaturalGameOver
            || matches!(
                terminal.terminal_outcome,
                TerminalOutcomeV1::Truncated | TerminalOutcomeV1::Halted
            )
            || self
                .learner_policy_step_count
                .checked_add(self.opponent_policy_step_count)
                != Some(terminal.policy_step_count)
            || self
                .learner_completed_group_count
                .checked_add(self.opponent_completed_group_count)
                != Some(terminal.physical_decision_count)
        {
            Err(())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct TestScoredActionEventV1 {
    expected: FastActorDecisionV1,
    learner_ordinal: u64,
    safe_packet_payload: String,
    scorer_value_bits: u32,
    selected_index: u32,
}

#[cfg(test)]
struct TestRunInstrumentationV1 {
    delay_worker_id: std::sync::atomic::AtomicUsize,
    delay_worker_ms: AtomicU64,
    delay_final_reduction_ms: AtomicU64,
    entered_final_reduction: AtomicBool,
    fail_reply_send_worker_id: std::sync::atomic::AtomicUsize,
    consumed_action_count: AtomicU64,
    terminal_ack_count: AtomicU64,
    legacy_session_reset_count: AtomicU64,
    environment_v2_session_reset_count: AtomicU64,
    capture_action_events: AtomicBool,
    action_events: std::sync::Mutex<Vec<TestScoredActionEventV1>>,
}

#[cfg(test)]
impl Default for TestRunInstrumentationV1 {
    fn default() -> Self {
        Self {
            delay_worker_id: std::sync::atomic::AtomicUsize::new(usize::MAX),
            delay_worker_ms: AtomicU64::new(0),
            delay_final_reduction_ms: AtomicU64::new(0),
            entered_final_reduction: AtomicBool::new(false),
            fail_reply_send_worker_id: std::sync::atomic::AtomicUsize::new(usize::MAX),
            consumed_action_count: AtomicU64::new(0),
            terminal_ack_count: AtomicU64::new(0),
            legacy_session_reset_count: AtomicU64::new(0),
            environment_v2_session_reset_count: AtomicU64::new(0),
            capture_action_events: AtomicBool::new(false),
            action_events: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[cfg(test)]
std::thread_local! {
    static ACTIVE_TEST_RUN_INSTRUMENTATION_V1:
        std::cell::RefCell<Option<Arc<TestRunInstrumentationV1>>> = const {
            std::cell::RefCell::new(None)
        };
}

// Zero-side-effect ordering instrumentation: caller-thread counters proving
// which rollout construction stages ran before a rejection. Test-only.
#[cfg(test)]
std::thread_local! {
    static ROLLOUT_RESULT_RESERVATION_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    static ROLLOUT_MESSAGE_CHANNEL_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    static ROLLOUT_CONTROL_CHANNEL_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    static ROLLOUT_WORKER_SPAWN_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// Run-local RAII counting scope: entry zeroes the calling thread's counters
/// after saving them; drop restores the saved values on every exit path,
/// including panics, so stale evidence can never leak into a later test on a
/// reused harness thread and nested scopes stay isolated.
#[cfg(test)]
pub(crate) struct RolloutConstructionCountScopeV2 {
    saved: (u64, u64, u64, u64),
    thread_bound: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl RolloutConstructionCountScopeV2 {
    /// `(result_reservations, message_channels, control_channels,
    /// worker_spawns)` observed on the calling thread inside this scope.
    pub(crate) fn counts(&self) -> (u64, u64, u64, u64) {
        (
            ROLLOUT_RESULT_RESERVATION_COUNT_V2.with(std::cell::Cell::get),
            ROLLOUT_MESSAGE_CHANNEL_COUNT_V2.with(std::cell::Cell::get),
            ROLLOUT_CONTROL_CHANNEL_COUNT_V2.with(std::cell::Cell::get),
            ROLLOUT_WORKER_SPAWN_COUNT_V2.with(std::cell::Cell::get),
        )
    }
}

#[cfg(test)]
impl Drop for RolloutConstructionCountScopeV2 {
    fn drop(&mut self) {
        ROLLOUT_RESULT_RESERVATION_COUNT_V2.with(|count| count.set(self.saved.0));
        ROLLOUT_MESSAGE_CHANNEL_COUNT_V2.with(|count| count.set(self.saved.1));
        ROLLOUT_CONTROL_CHANNEL_COUNT_V2.with(|count| count.set(self.saved.2));
        ROLLOUT_WORKER_SPAWN_COUNT_V2.with(|count| count.set(self.saved.3));
    }
}

#[cfg(test)]
pub(crate) fn rollout_construction_count_scope_v2() -> RolloutConstructionCountScopeV2 {
    let saved = (
        ROLLOUT_RESULT_RESERVATION_COUNT_V2.with(|count| count.replace(0)),
        ROLLOUT_MESSAGE_CHANNEL_COUNT_V2.with(|count| count.replace(0)),
        ROLLOUT_CONTROL_CHANNEL_COUNT_V2.with(|count| count.replace(0)),
        ROLLOUT_WORKER_SPAWN_COUNT_V2.with(|count| count.replace(0)),
    );
    RolloutConstructionCountScopeV2 {
        saved,
        thread_bound: std::marker::PhantomData,
    }
}

// Retained for downstream tests that coordinate their own expensive rollout
// calls. Fault and capture state no longer depends on this process-global lock.
#[cfg(test)]
static ASYNC_FLAT_SCORED_TEST_LOCK_V1: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
fn acquire_data_free_coordination_lock_v1(
    lock: &std::sync::Mutex<()>,
) -> std::sync::MutexGuard<'_, ()> {
    let guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // This mutex protects no data. A prior test panic must not turn one
    // diagnostic failure into unrelated follow-on failures, so recovering the
    // unit guard also restores the coordination primitive for later callers.
    lock.clear_poison();
    guard
}

#[cfg(test)]
pub(crate) fn acquire_async_flat_scored_test_lock_v1() -> std::sync::MutexGuard<'static, ()> {
    acquire_data_free_coordination_lock_v1(&ASYNC_FLAT_SCORED_TEST_LOCK_V1)
}

/// Installs fault/capture instrumentation for runs started by this test
/// thread. Each run clones the `Arc` into its broker and workers, so unrelated
/// parallel tests receive neutral state and an unwinding test cannot reset
/// hooks while its worker threads still hold them.
#[cfg(test)]
pub(crate) struct AsyncFlatScoredTestGuardV1 {
    instrumentation: Arc<TestRunInstrumentationV1>,
    thread_bound: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl AsyncFlatScoredTestGuardV1 {
    fn delay_worker(&self, worker_id: usize, milliseconds: u64) {
        self.instrumentation
            .delay_worker_id
            .store(worker_id, Ordering::SeqCst);
        self.instrumentation
            .delay_worker_ms
            .store(milliseconds, Ordering::SeqCst);
    }

    fn delay_final_reduction(&self, milliseconds: u64) {
        self.instrumentation
            .delay_final_reduction_ms
            .store(milliseconds, Ordering::SeqCst);
    }

    fn fail_reply_send(&self, worker_id: usize) {
        self.instrumentation
            .fail_reply_send_worker_id
            .store(worker_id, Ordering::SeqCst);
    }

    fn consumed_action_count(&self) -> u64 {
        self.instrumentation
            .consumed_action_count
            .load(Ordering::SeqCst)
    }

    fn terminal_ack_count(&self) -> u64 {
        self.instrumentation
            .terminal_ack_count
            .load(Ordering::SeqCst)
    }

    fn entered_final_reduction(&self) -> bool {
        self.instrumentation
            .entered_final_reduction
            .load(Ordering::SeqCst)
    }

    /// Successful legacy session resets observed by runs this guard
    /// instruments.
    pub(crate) fn legacy_session_reset_count(&self) -> u64 {
        self.instrumentation
            .legacy_session_reset_count
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Successful environment randomization V2 session resets observed by
    /// runs this guard instruments. Mode-specific on purpose: `Some(outer)`
    /// on a receipt is never accepted as evidence that a V2 reset actually
    /// ran; only the family-specific reset succeeding counts here.
    pub(crate) fn environment_v2_session_reset_count(&self) -> u64 {
        self.instrumentation
            .environment_v2_session_reset_count
            .load(std::sync::atomic::Ordering::SeqCst)
    }

    fn instrumentation_arc(&self) -> Arc<TestRunInstrumentationV1> {
        Arc::clone(&self.instrumentation)
    }
}

#[cfg(test)]
pub(crate) fn acquire_async_flat_scored_test_guard_v1() -> AsyncFlatScoredTestGuardV1 {
    let instrumentation = Arc::new(TestRunInstrumentationV1::default());
    ACTIVE_TEST_RUN_INSTRUMENTATION_V1.with(|active| {
        let mut active = active.borrow_mut();
        // Occupancy is checked before installation so a rejected nested
        // acquisition leaves the prior state untouched instead of installing
        // an orphan inner instrumentation before the panic.
        assert!(
            active.is_none(),
            "nested async-flat-scored test instrumentation is unsupported"
        );
        *active = Some(Arc::clone(&instrumentation));
    });
    AsyncFlatScoredTestGuardV1 {
        instrumentation,
        thread_bound: std::marker::PhantomData,
    }
}

#[cfg(test)]
fn current_test_run_instrumentation_v1() -> Arc<TestRunInstrumentationV1> {
    ACTIVE_TEST_RUN_INSTRUMENTATION_V1
        .with(|active| active.borrow().clone())
        .unwrap_or_else(|| Arc::new(TestRunInstrumentationV1::default()))
}

#[cfg(test)]
impl Drop for AsyncFlatScoredTestGuardV1 {
    fn drop(&mut self) {
        ACTIVE_TEST_RUN_INSTRUMENTATION_V1.with(|active| {
            let installed = active.replace(None);
            debug_assert!(installed
                .as_ref()
                .is_some_and(|installed| Arc::ptr_eq(installed, &self.instrumentation)));
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatScorerContractV1 {
    pub scorer_packet_version: u32,
    pub scorer_action_ref_version: u32,
    pub scorer_visible_manifest_version: u32,
    pub scorer_visible_manifest: &'static str,
    pub typed_layout_version: u32,
    pub feature_inventory_version: u32,
    pub enum_mapping_version: u32,
    pub object_group_mapping_version: u32,
    pub relation_role_mapping_version: u32,
    pub context_subrole_mapping_version: u32,
    pub action_ref_projection_role_mapping_version: u32,
    pub action_slice_version: u32,
    pub action_ref_role_mapping_version: u32,
    pub card_token_mapping_version: u32,
    pub candidate_commitment_version: u32,
    pub card_db_hash: u64,
    pub contract_digests: FlatPolicyContractDigestsV1,
}

pub struct FlatScoringBatchViewV1<'a> {
    contract: FlatScorerContractV1,
    decisions: &'a [RoundDecisionV1],
    action_offsets: &'a [usize],
}

impl<'a> FlatScoringBatchViewV1<'a> {
    pub fn contract(&self) -> FlatScorerContractV1 {
        self.contract
    }

    pub fn decision_count(&self) -> usize {
        self.decisions.len()
    }

    pub fn decision(&self, index: usize) -> Option<FlatScoringDecisionViewV1<'_>> {
        self.decisions
            .get(index)
            .map(|decision| decision.packet.scorer_view())
    }

    /// Prefix offsets into the caller-owned flattened logit output. The slice
    /// has `decision_count + 1` entries, starts at zero, and ends at the exact
    /// active action count for this batch.
    pub fn action_offsets(&self) -> &[usize] {
        self.action_offsets
    }

    pub fn total_action_count(&self) -> usize {
        self.action_offsets.last().copied().unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlatBatchScorerErrorV1 {
    pub code: u32,
}

impl FlatBatchScorerErrorV1 {
    pub const fn new(code: u32) -> Self {
        Self { code }
    }
}

impl fmt::Display for FlatBatchScorerErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "flat batch scorer rejected input with code {}",
            self.code
        )
    }
}

impl std::error::Error for FlatBatchScorerErrorV1 {}

/// Synchronous scorer boundary. The caller pre-fills both output slices with
/// NaNs and rejects an error, an untouched element, or any non-finite result.
/// Logits are flattened by the immutable broker-supplied action offsets; one
/// value is required per decision.
pub trait FlatBatchScorerV1 {
    fn score_batch_v1(
        &mut self,
        batch: &FlatScoringBatchViewV1<'_>,
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV1>;
}

/// Borrowed, fully validated scorer output for one selected learner action.
/// The observer must copy only the fields it elects to stage; none of these
/// buffers are transferred out of the broker.
pub(crate) struct FlatScoredSelectedEventV1<'a> {
    pub(crate) expected: FastActorDecisionV1,
    pub(crate) binding: FlatDecisionBindingV1,
    pub(crate) learner_ordinal: u64,
    pub(crate) action_seed: u64,
    pub(crate) selected_index: u32,
    pub(crate) raw_action_logits: &'a [f32],
    pub(crate) predicted_value_bits: u32,
    pub(crate) decision: FlatScoringDecisionViewV1<'a>,
}

/// Compact terminal notification paired with the selected-action stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FlatScoredTerminalEventV1 {
    pub(crate) terminal: AsyncRolloutTerminalV1,
    pub(crate) learner_action_count: u64,
    pub(crate) learner_trace_hash: u64,
    /// Present only on the crate-private native schedules. The public legacy
    /// observer path always supplies `None`. The opaque run-bound wrapper
    /// carries either the legacy V1 receipt or the environment randomization
    /// V2 receipt, matching the schedule that produced the episode.
    pub(crate) native_full_trajectory_receipt: Option<NativeLaneTrajectoryReceiptV3>,
}

/// Crate-private staging boundary for a future native learner. Implementations
/// may only mutate inert owned staging: neither observation callback nor
/// `finish_v1` may publish through shared state, I/O, or another side effect.
/// The core can still reject after `finish_v1`, so that method must only return
/// an inert owned value whose publication waits for this run function to return
/// it successfully.
pub(crate) trait FlatScoredTrajectoryObserverV1: Sized {
    type Error;
    type Output;

    /// Compile-time capability used to preserve the original public no-op hot
    /// path. Real observers retain complete-round prevalidation semantics.
    const OBSERVES_TRAJECTORY: bool = true;

    fn observe_selected_v1(
        &mut self,
        event: FlatScoredSelectedEventV1<'_>,
    ) -> Result<(), Self::Error>;

    fn observe_terminal_v1(&mut self, event: FlatScoredTerminalEventV1) -> Result<(), Self::Error>;

    /// Converts private staging into an inert canonical owned value only after
    /// the rollout has joined workers and validated the aggregate result. The
    /// core retains authority to discard that value at its final deadline gate.
    fn finish_v1(self) -> Result<Self::Output, Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FlatScoredObserverPhaseV1 {
    Selected,
    Terminal,
    Finish,
}

#[derive(Debug)]
pub(crate) enum AsyncFlatScoredObservedRunErrorV1<E> {
    Rollout(AsyncFlatScoredRolloutErrorV1),
    ObserverFailed {
        phase: FlatScoredObserverPhaseV1,
        error: E,
    },
    ObserverPanicked {
        phase: FlatScoredObserverPhaseV1,
    },
}

impl<E> From<AsyncFlatScoredRolloutErrorV1> for AsyncFlatScoredObservedRunErrorV1<E> {
    fn from(error: AsyncFlatScoredRolloutErrorV1) -> Self {
        Self::Rollout(error)
    }
}

enum FlatScoredObserverInterruptionV1<E> {
    Failed {
        phase: FlatScoredObserverPhaseV1,
        error: E,
    },
    Panicked {
        phase: FlatScoredObserverPhaseV1,
    },
}

impl<E> FlatScoredObserverInterruptionV1<E> {
    fn into_run_error(self) -> AsyncFlatScoredObservedRunErrorV1<E> {
        match self {
            Self::Failed { phase, error } => {
                AsyncFlatScoredObservedRunErrorV1::ObserverFailed { phase, error }
            }
            Self::Panicked { phase } => {
                AsyncFlatScoredObservedRunErrorV1::ObserverPanicked { phase }
            }
        }
    }
}

#[cfg(any())]
fn observe_selected_v1<O: FlatScoredTrajectoryObserverV1>(
    observer: &mut O,
    event: FlatScoredSelectedEventV1<'_>,
) -> Result<(), FlatScoredObserverInterruptionV1<O::Error>> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observer.observe_selected_v1(event)
    })) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FlatScoredObserverInterruptionV1::Failed {
            phase: FlatScoredObserverPhaseV1::Selected,
            error,
        }),
        Err(_) => Err(FlatScoredObserverInterruptionV1::Panicked {
            phase: FlatScoredObserverPhaseV1::Selected,
        }),
    }
}

#[cfg(any())]
fn observe_terminal_v1<O: FlatScoredTrajectoryObserverV1>(
    observer: &mut O,
    event: FlatScoredTerminalEventV1,
) -> Result<(), FlatScoredObserverInterruptionV1<O::Error>> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observer.observe_terminal_v1(event)
    })) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FlatScoredObserverInterruptionV1::Failed {
            phase: FlatScoredObserverPhaseV1::Terminal,
            error,
        }),
        Err(_) => Err(FlatScoredObserverInterruptionV1::Panicked {
            phase: FlatScoredObserverPhaseV1::Terminal,
        }),
    }
}

struct NoopFlatScoredTrajectoryObserverV1;

impl FlatScoredTrajectoryObserverV1 for NoopFlatScoredTrajectoryObserverV1 {
    type Error = std::convert::Infallible;
    type Output = ();

    const OBSERVES_TRAJECTORY: bool = false;

    fn observe_selected_v1(
        &mut self,
        event: FlatScoredSelectedEventV1<'_>,
    ) -> Result<(), Self::Error> {
        let FlatScoredSelectedEventV1 {
            expected,
            binding,
            learner_ordinal,
            action_seed,
            selected_index,
            raw_action_logits,
            predicted_value_bits,
            decision,
        } = event;
        let _ = (
            expected,
            binding,
            learner_ordinal,
            action_seed,
            selected_index,
            raw_action_logits,
            predicted_value_bits,
            decision,
        );
        Ok(())
    }

    fn observe_terminal_v1(
        &mut self,
        _event: FlatScoredTerminalEventV1,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn finish_v1(self) -> Result<Self::Output, Self::Error> {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AsyncFlatScoredRolloutMetricsV1 {
    pub total_elapsed_ns: u64,
    pub complete_round_count: u64,
    pub scorer_batch_count: u64,
    pub scored_decision_count: u64,
    pub scored_action_logit_count: u64,
    pub sampled_action_count: u64,
    pub terminal_notification_count: u64,
    pub batch_width_sum: u64,
    pub max_batch_width: u32,
    pub full_target_batch_count: u64,
    pub short_batch_count: u64,
    pub broker_service_ns: u64,
    /// Schedule/topology binding over complete rounds, stable decision order,
    /// sampler seeds, and selected indices. It is not an authenticity digest.
    pub batch_membership_digest: [u8; 32],
}

impl AsyncFlatScoredRolloutMetricsV1 {
    pub fn mean_batch_width(self) -> f64 {
        if self.scorer_batch_count == 0 {
            0.0
        } else {
            self.batch_width_sum as f64 / self.scorer_batch_count as f64
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncFlatScoredRolloutResultV1 {
    pub episodes: Vec<AsyncRolloutEpisodeV1>,
    pub policy_step_count: u64,
    pub physical_decision_count: u64,
    pub metrics: AsyncFlatScoredRolloutMetricsV1,
}

impl AsyncFlatScoredRolloutResultV1 {
    pub fn all_natural(&self) -> bool {
        self.episodes.iter().all(|episode| {
            episode.terminal.terminal_classification == TerminalClassificationV1::Natural
                && episode.terminal.terminal_code == TerminalSafeCodeV2::NaturalGameOver
        })
    }

    pub fn games_per_second(&self) -> f64 {
        let seconds = self.metrics.total_elapsed_ns as f64 / 1_000_000_000.0;
        if seconds > 0.0 {
            self.episodes.len() as f64 / seconds
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsyncFlatScoredWorkerPhaseV1 {
    Reset,
    Encode,
    LearnerActionBinding,
    LearnerConsume,
    OpponentStep,
    Protocol,
    Panic,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AsyncFlatScoredRolloutErrorV1 {
    InvalidWorkerCount {
        requested: usize,
    },
    InvalidSessionsPerWorker {
        requested: usize,
    },
    InvalidBrokerBatchTarget {
        requested: usize,
        logical_lanes: usize,
    },
    InvalidSchedulerTimeout,
    EmptyEpisodeRange,
    EpisodeRangeOverflow,
    EpisodeCountExceedsAddressSpace {
        requested: u64,
    },
    ResultAllocationFailed {
        requested: u64,
    },
    WorkerSpawnFailed {
        worker_id: usize,
    },
    WorkerFailed {
        worker_id: usize,
        logical_lane_id: usize,
        episode_id: u64,
        phase: AsyncFlatScoredWorkerPhaseV1,
    },
    ScorerFailed {
        batch_index: u64,
        code: u32,
    },
    ScorerPanicked {
        batch_index: u64,
    },
    ScorerOutputNonFinite {
        batch_index: u64,
        output_index: usize,
        is_value: bool,
        bits: u32,
    },
    SamplingFailed {
        logical_lane_id: usize,
        episode_id: u64,
        decision_ordinal: u64,
        error: FastCategoricalError,
    },
    SchedulerDeadlineExceeded,
    UnsupportedSearchTrajectoryContract,
    BrokerProtocolViolation,
    WorkerPanicked {
        worker_id: usize,
    },
}

impl fmt::Display for AsyncFlatScoredRolloutErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidWorkerCount { requested } => write!(
                formatter,
                "worker_count {requested} is outside 1..={ASYNC_ROLLOUT_MAX_WORKERS_V2}"
            ),
            Self::InvalidSessionsPerWorker { requested } => write!(
                formatter,
                "sessions_per_worker {requested} is outside 1..={ASYNC_ROLLOUT_MAX_SESSIONS_PER_WORKER_V2}"
            ),
            Self::InvalidBrokerBatchTarget {
                requested,
                logical_lanes,
            } => write!(
                formatter,
                "broker_batch_target {requested} is outside 1..={logical_lanes}"
            ),
            Self::UnsupportedSearchTrajectoryContract => write!(formatter, "search v3 requires a fresh trajectory contract; native rollout receipts bind Flat Action V2"),
            Self::InvalidSchedulerTimeout => write!(formatter, "scheduler timeout is invalid"),
            Self::EmptyEpisodeRange => write!(formatter, "episode_count must be positive"),
            Self::EpisodeRangeOverflow => write!(formatter, "episode id range overflows u64"),
            Self::EpisodeCountExceedsAddressSpace { requested } => write!(
                formatter,
                "episode_count {requested} cannot be represented by this process"
            ),
            Self::ResultAllocationFailed { requested } => write!(
                formatter,
                "could not reserve result storage for {requested} episodes"
            ),
            Self::WorkerSpawnFailed { worker_id } => {
                write!(formatter, "failed to spawn scored rollout worker {worker_id}")
            }
            Self::WorkerFailed {
                worker_id,
                logical_lane_id,
                episode_id,
                phase,
            } => write!(
                formatter,
                "scored rollout worker {worker_id} failed on lane {logical_lane_id} in {phase:?} for episode {episode_id}"
            ),
            Self::ScorerFailed { batch_index, code } => write!(
                formatter,
                "flat scorer batch {batch_index} failed with code {code}"
            ),
            Self::ScorerPanicked { batch_index } => {
                write!(formatter, "flat scorer batch {batch_index} panicked")
            }
            Self::ScorerOutputNonFinite {
                batch_index,
                output_index,
                is_value,
                bits,
            } => write!(
                formatter,
                "flat scorer batch {batch_index} left non-finite {} output {output_index} (bits=0x{bits:08x})",
                if *is_value { "value" } else { "logit" }
            ),
            Self::SamplingFailed {
                logical_lane_id,
                episode_id,
                decision_ordinal,
                error,
            } => write!(
                formatter,
                "sampling failed on lane {logical_lane_id}, episode {episode_id}, learner decision {decision_ordinal}: {error}"
            ),
            Self::SchedulerDeadlineExceeded => {
                write!(formatter, "cooperative scored rollout deadline exceeded")
            }
            Self::BrokerProtocolViolation => write!(formatter, "scored rollout protocol violation"),
            Self::WorkerPanicked { worker_id } => {
                write!(formatter, "scored rollout worker {worker_id} panicked")
            }
        }
    }
}

impl std::error::Error for AsyncFlatScoredRolloutErrorV1 {}

#[derive(Default)]
pub(crate) struct OwnedFlatScoringDecisionV1 {
    decision: FlatDecisionV1,
    objects: Vec<FlatObjectCoreV1>,
    relations: Vec<FlatRelationV1>,
    object_subtypes: Vec<FlatObjectSubtypeV1>,
    ability_uses: Vec<FlatObjectAbilityUseV1>,
    goads: Vec<FlatObjectGoadV1>,
    completed_dungeons: Vec<FlatCompletedDungeonV1>,
    effect_subtype_changes: Vec<FlatEffectSubtypeChangeV1>,
    context_path_elements: Vec<FlatContextPathElementV1>,
    actions: Vec<FlatScorerActionCoreV1>,
    scorer_action_refs: Vec<FlatScorerActionRefV1>,
}

impl OwnedFlatScoringDecisionV1 {
    fn scorer_contract(&self) -> FlatScorerContractV1 {
        let binding = self.decision.binding;
        let action = binding.action_binding;
        FlatScorerContractV1 {
            scorer_packet_version: FLAT_SCORER_PACKET_VERSION_V1,
            scorer_action_ref_version: FLAT_SCORER_ACTION_REF_VERSION_V1,
            scorer_visible_manifest_version: FLAT_SCORER_VISIBLE_MANIFEST_VERSION_V1,
            scorer_visible_manifest: FLAT_SCORER_VISIBLE_MANIFEST_V1,
            typed_layout_version: binding.typed_layout_version,
            feature_inventory_version: binding.feature_inventory_version,
            enum_mapping_version: binding.enum_mapping_version,
            object_group_mapping_version: binding.object_group_mapping_version,
            relation_role_mapping_version: binding.relation_role_mapping_version,
            context_subrole_mapping_version: binding.context_subrole_mapping_version,
            action_ref_projection_role_mapping_version: binding
                .action_ref_projection_role_mapping_version,
            action_slice_version: action.slice_version,
            action_ref_role_mapping_version: action.ref_role_mapping_version,
            card_token_mapping_version: action.card_token_mapping_version,
            candidate_commitment_version: action.candidate_commitment_version,
            card_db_hash: action.card_db_hash,
            contract_digests: binding.contract_digests,
        }
    }

    fn scorer_view(&self) -> FlatScoringDecisionViewV1<'_> {
        FlatScoringDecisionViewV1::new(
            &self.decision.globals,
            active_prefix(&self.objects, self.decision.active_object_count),
            active_prefix(&self.relations, self.decision.active_relation_count),
            active_prefix(
                &self.object_subtypes,
                self.decision.active_object_subtype_count,
            ),
            active_prefix(&self.ability_uses, self.decision.active_ability_use_count),
            active_prefix(&self.goads, self.decision.active_goad_count),
            active_prefix(
                &self.completed_dungeons,
                self.decision.active_completed_dungeon_count,
            ),
            active_prefix(
                &self.effect_subtype_changes,
                self.decision.active_effect_subtype_change_count,
            ),
            active_prefix(
                &self.context_path_elements,
                self.decision.active_context_path_element_count,
            ),
            active_prefix(&self.actions, self.decision.active_action_count),
            active_prefix(
                &self.scorer_action_refs,
                self.decision.active_action_ref_count,
            ),
        )
    }
}

pub(crate) struct ValidatedOwnedFlatScoringDecisionV1(OwnedFlatScoringDecisionV1);

impl ValidatedOwnedFlatScoringDecisionV1 {
    fn decision(&self) -> &FlatDecisionV1 {
        &self.0.decision
    }

    fn scorer_contract(&self) -> FlatScorerContractV1 {
        self.0.scorer_contract()
    }

    fn scorer_view(&self) -> FlatScoringDecisionViewV1<'_> {
        self.0.scorer_view()
    }

    fn into_inner(self) -> OwnedFlatScoringDecisionV1 {
        self.0
    }
}

fn active_prefix<T>(buffer: &[T], count: u32) -> &[T] {
    let end = usize::try_from(count).expect("u32 active count must fit usize");
    debug_assert!(end <= buffer.len());
    &buffer[..end]
}

#[cfg(test)]
fn test_safe_packet_payload(decision: FlatScoringDecisionViewV1<'_>) -> String {
    format!(
        "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
        decision.globals(),
        decision.objects(),
        decision.relations(),
        decision.object_subtypes(),
        decision.ability_uses(),
        decision.goads(),
        decision.completed_dungeons(),
        decision.effect_subtype_changes(),
        decision.context_path_elements(),
        decision.actions(),
        decision.action_refs(),
    )
}

#[cfg(test)]
fn test_content_sensitive_logits(
    decision: FlatScoringDecisionViewV1<'_>,
    output: &mut [f32],
) -> String {
    assert_eq!(output.len(), decision.actions().len());
    let payload = test_safe_packet_payload(decision);
    let base = hash_bytes(FNV1A64_OFFSET, payload.as_bytes());
    for (action_index, logit) in output.iter_mut().enumerate() {
        let action_index = u64::try_from(action_index).expect("test action index fits u64");
        let mixed = hash_bytes(base, &action_index.to_le_bytes());
        let q8 = i32::try_from(mixed & 0x7ff).expect("masked test logit fits i32") - 1024;
        *logit = q8 as f32 / 256.0;
    }
    payload
}

#[cfg(test)]
fn test_content_sensitive_value(payload: &str) -> f32 {
    let payload_hash = hash_bytes(FNV1A64_OFFSET, payload.as_bytes());
    let value_q8 =
        i32::try_from((payload_hash >> 11) & 0x7ff).expect("masked test value fits i32") - 1024;
    value_q8 as f32 / 256.0
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct FlatScoredFamilyV1;

pub(crate) trait FlatScoredFamilyCore: Copy + Send + Sync + 'static {
    type Encoder: Default + Send + 'static;
    type OwnedPacket: Default + Send + 'static;
    type ValidatedPacket: Send + 'static;
    type Binding: Copy + Eq + Send + 'static;
    type Contract: Copy + Eq + Send + 'static;
    type Decision: Copy + Send + 'static;
    type DecisionView<'a>: Copy
    where
        Self: 'a;

    const WORKER_NAME: &'static str;
    const SEARCH_TRAJECTORY_V3: bool = false;
    const MEMBERSHIP_DIGEST_DOMAIN: &'static [u8];

    fn reset_session(
        config: &AsyncRolloutConfigV2,
        episode_id: u64,
        environment_seed: u64,
        environment: FlatScoredSessionEnvironmentV1,
    ) -> Result<FastActorSessionV1, ()>;

    fn encode_packet(
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
        encoder: &mut Self::Encoder,
        packet: Self::OwnedPacket,
    ) -> Result<Self::ValidatedPacket, ()>;

    fn packet_contract(packet: &Self::ValidatedPacket) -> Self::Contract;
    fn packet_binding(packet: &Self::ValidatedPacket) -> Self::Binding;
    fn packet_decision(packet: &Self::ValidatedPacket) -> Self::Decision;
    fn packet_view(packet: &Self::ValidatedPacket) -> Self::DecisionView<'_>;
    fn packet_action_count(packet: &Self::ValidatedPacket) -> u32;
    fn into_owned_packet(packet: Self::ValidatedPacket) -> Self::OwnedPacket;
    fn expected_matches_binding(expected: FastActorDecisionV1, decision: Self::Decision) -> bool;

    #[cfg(test)]
    fn test_safe_packet_payload(packet: &Self::ValidatedPacket) -> String;

    fn consume(
        session: &mut FastActorSessionV1,
        binding: Self::Binding,
        selected_index: u32,
    ) -> Result<FastActorResponseV1, ()>;

    /// Native full-trajectory hook for a broker-scored learner binding. V1
    /// deliberately keeps the default rejection: the frozen receipt commits
    /// only explicit Flat Action V2 candidate orderings.
    fn native_full_trajectory_commitment(_binding: Self::Binding) -> Result<[u8; 16], ()> {
        Err(())
    }

    /// Native full-trajectory hook for the worker-local uniform opponent. A
    /// supporting family must revalidate its private current V2 cache before
    /// exposing the exact commitment which the immediately following engine
    /// action will consume.
    fn native_full_trajectory_opponent_commitment(
        _session: &FastActorSessionV1,
        _expected: FastActorDecisionV1,
    ) -> Result<[u8; 16], ()> {
        Err(())
    }

    /// Narrows this family's decision view to a `FlatScoringDecisionViewV2`
    /// for the ladder opponent engine (Self-Play Ladder Design Contract S2,
    /// Section 5). The default rejects: only a family whose `DecisionView`
    /// really is `FlatScoringDecisionViewV2` (currently `FlatScoredFamilyV2`)
    /// can support a ladder-configured opponent. Configuring a ladder engine
    /// for an unsupported family is a caller error, fails closed at the
    /// opponent branch's decision loop rather than silently falling back to
    /// uniform sampling.
    fn ladder_scoring_view<'a>(
        _view: Self::DecisionView<'a>,
    ) -> Option<FlatScoringDecisionViewV2<'a>> {
        None
    }
}

pub(crate) trait FlatBatchScorerCore<F: FlatScoredFamilyCore> {
    fn score_batch_core(
        &mut self,
        contract: F::Contract,
        decisions: &[RoundDecisionCore<F>],
        action_offsets: &[usize],
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV1>;
}

pub(crate) struct FlatScoredSelectedEventCore<'a, F: FlatScoredFamilyCore> {
    pub(crate) expected: FastActorDecisionV1,
    pub(crate) binding: F::Binding,
    pub(crate) learner_ordinal: u64,
    pub(crate) action_seed: u64,
    pub(crate) selected_index: u32,
    pub(crate) raw_action_logits: &'a [f32],
    pub(crate) predicted_value_bits: u32,
    pub(crate) decision: F::DecisionView<'a>,
}

pub(crate) trait FlatScoredTrajectoryObserverCore<F: FlatScoredFamilyCore>: Sized {
    type Error;
    type Output;

    const OBSERVES_TRAJECTORY: bool = true;

    fn observe_selected_core(
        &mut self,
        event: FlatScoredSelectedEventCore<'_, F>,
    ) -> Result<(), Self::Error>;

    fn observe_terminal_core(
        &mut self,
        event: FlatScoredTerminalEventV1,
    ) -> Result<(), Self::Error>;

    fn finish_core(self) -> Result<Self::Output, Self::Error>;
}

fn observe_selected_core<F, O>(
    observer: &mut O,
    event: FlatScoredSelectedEventCore<'_, F>,
) -> Result<(), FlatScoredObserverInterruptionV1<O::Error>>
where
    F: FlatScoredFamilyCore,
    O: FlatScoredTrajectoryObserverCore<F>,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observer.observe_selected_core(event)
    })) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FlatScoredObserverInterruptionV1::Failed {
            phase: FlatScoredObserverPhaseV1::Selected,
            error,
        }),
        Err(_) => Err(FlatScoredObserverInterruptionV1::Panicked {
            phase: FlatScoredObserverPhaseV1::Selected,
        }),
    }
}

fn observe_terminal_core<F, O>(
    observer: &mut O,
    event: FlatScoredTerminalEventV1,
) -> Result<(), FlatScoredObserverInterruptionV1<O::Error>>
where
    F: FlatScoredFamilyCore,
    O: FlatScoredTrajectoryObserverCore<F>,
{
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observer.observe_terminal_core(event)
    })) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(error)) => Err(FlatScoredObserverInterruptionV1::Failed {
            phase: FlatScoredObserverPhaseV1::Terminal,
            error,
        }),
        Err(_) => Err(FlatScoredObserverInterruptionV1::Panicked {
            phase: FlatScoredObserverPhaseV1::Terminal,
        }),
    }
}

pub(crate) struct RoundDecisionCore<F: FlatScoredFamilyCore> {
    worker_id: usize,
    logical_lane_id: usize,
    expected: FastActorDecisionV1,
    native_preflight: Option<NativeActionPreflightV1>,
    pub(crate) packet: F::ValidatedPacket,
}

type RoundDecisionV1 = RoundDecisionCore<FlatScoredFamilyV1>;

struct FlatBatchScorerAdapterV1<'a, S: FlatBatchScorerV1>(&'a mut S);

impl<S: FlatBatchScorerV1> FlatBatchScorerCore<FlatScoredFamilyV1>
    for FlatBatchScorerAdapterV1<'_, S>
{
    fn score_batch_core(
        &mut self,
        contract: FlatScorerContractV1,
        decisions: &[RoundDecisionV1],
        action_offsets: &[usize],
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV1> {
        self.0.score_batch_v1(
            &FlatScoringBatchViewV1 {
                contract,
                decisions,
                action_offsets,
            },
            action_logits,
            values,
        )
    }
}

struct FlatScoredTrajectoryObserverAdapterV1<O: FlatScoredTrajectoryObserverV1>(O);

impl<O: FlatScoredTrajectoryObserverV1> FlatScoredTrajectoryObserverCore<FlatScoredFamilyV1>
    for FlatScoredTrajectoryObserverAdapterV1<O>
{
    type Error = O::Error;
    type Output = O::Output;

    const OBSERVES_TRAJECTORY: bool = O::OBSERVES_TRAJECTORY;

    fn observe_selected_core(
        &mut self,
        event: FlatScoredSelectedEventCore<'_, FlatScoredFamilyV1>,
    ) -> Result<(), Self::Error> {
        self.0.observe_selected_v1(FlatScoredSelectedEventV1 {
            expected: event.expected,
            binding: event.binding,
            learner_ordinal: event.learner_ordinal,
            action_seed: event.action_seed,
            selected_index: event.selected_index,
            raw_action_logits: event.raw_action_logits,
            predicted_value_bits: event.predicted_value_bits,
            decision: event.decision,
        })
    }

    fn observe_terminal_core(
        &mut self,
        event: FlatScoredTerminalEventV1,
    ) -> Result<(), Self::Error> {
        self.0.observe_terminal_v1(event)
    }

    fn finish_core(self) -> Result<Self::Output, Self::Error> {
        self.0.finish_v1()
    }
}

#[derive(Debug, Clone, Copy)]
struct RoundTerminalV1 {
    worker_id: usize,
    logical_lane_id: usize,
    terminal: AsyncRolloutTerminalV1,
    learner_action_count: u64,
    learner_trace_hash: u64,
    native_full_trajectory_receipt: Option<NativeLaneTrajectoryReceiptV3>,
}

struct WorkerRoundCore<F: FlatScoredFamilyCore> {
    worker_id: usize,
    decisions: Vec<RoundDecisionCore<F>>,
    terminals: Vec<RoundTerminalV1>,
    reply: WorkerReplyCore<F>,
}

impl<F: FlatScoredFamilyCore> WorkerRoundCore<F> {
    fn with_capacity(worker_id: usize, capacity: usize) -> Self {
        Self {
            worker_id,
            decisions: Vec::with_capacity(capacity),
            terminals: Vec::with_capacity(capacity),
            reply: WorkerReplyCore {
                actions: Vec::with_capacity(capacity),
                terminal_acks: Vec::with_capacity(capacity),
            },
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct WorkerFailureV1 {
    worker_id: usize,
    logical_lane_id: usize,
    episode_id: u64,
    phase: AsyncFlatScoredWorkerPhaseV1,
}

enum WorkerMessageCore<F: FlatScoredFamilyCore> {
    Round(WorkerRoundCore<F>),
    Done { worker_id: usize },
    Failed(WorkerFailureV1),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FiniteScorerValueV1(u32);

impl FiniteScorerValueV1 {
    fn new(value: f32) -> Option<Self> {
        value.is_finite().then_some(Self(value.to_bits()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BoundScoredActionCore<F: FlatScoredFamilyCore> {
    binding: F::Binding,
    learner_ordinal: u64,
    action_seed: u64,
    selected_index: u32,
    predicted_value: FiniteScorerValueV1,
}

#[cfg(test)]
type BoundScoredActionV1 = BoundScoredActionCore<FlatScoredFamilyV1>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ValidatedRoundSampleV1 {
    learner_ordinal: u64,
    action_seed: u64,
    selected_index: u32,
    predicted_value: FiniteScorerValueV1,
}

struct ActionReplyCore<F: FlatScoredFamilyCore> {
    logical_lane_id: usize,
    scored: BoundScoredActionCore<F>,
    packet: F::ValidatedPacket,
}

#[cfg(test)]
type ActionReplyV1 = ActionReplyCore<FlatScoredFamilyV1>;

struct WorkerReplyCore<F: FlatScoredFamilyCore> {
    actions: Vec<ActionReplyCore<F>>,
    terminal_acks: Vec<usize>,
}

impl<F: FlatScoredFamilyCore> Default for WorkerReplyCore<F> {
    fn default() -> Self {
        Self {
            actions: Vec::new(),
            terminal_acks: Vec::new(),
        }
    }
}

#[cfg(test)]
type WorkerReplyV1 = WorkerReplyCore<FlatScoredFamilyV1>;

enum WorkerControlCore<F: FlatScoredFamilyCore> {
    Continue {
        release_epoch: u64,
        round: WorkerRoundCore<F>,
    },
    Cancel,
}

#[derive(Debug, Clone, Copy)]
struct WaitingDecisionCore<F: FlatScoredFamilyCore> {
    expected: FastActorDecisionV1,
    binding: F::Binding,
    native_preflight: Option<NativeActionPreflightV1>,
}

struct LocalLaneCore<F: FlatScoredFamilyCore> {
    worker_id: usize,
    logical_lane_id: usize,
    next_episode_id: Option<u64>,
    episode_id: u64,
    session: Option<FastActorSessionV1>,
    response: Option<FastActorResponseV1>,
    encoder: F::Encoder,
    packet: Option<F::OwnedPacket>,
    waiting_decision: Option<WaitingDecisionCore<F>>,
    waiting_terminal: bool,
    opponent_policy: SplitMix64,
    learner_seat: PlayerSeatV1,
    native_schedule: Option<NativeLaneScheduleStateV1>,
    native_full_trajectory: Option<NativeLaneTrajectoryAccumulatorV3>,
    learner_action_count: u64,
    learner_trace_hash: u64,
    /// Set once per lane at construction; absence reproduces today's
    /// opponent branch exactly (Self-Play Ladder Design Contract S2,
    /// Section 5). See `FlatScoredFamilyCore::ladder_scoring_view`.
    ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    /// Set once per lane at construction. The handle array remains immutable;
    /// only the episode-selected slot is retained in `native_schedule`.
    population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
    /// Set once per lane at construction. Non-Store, non-checkpoint authority
    /// (`kernel-native-search-opponent-v1`); unlike `ladder_opponent` and
    /// `population_opponent` there is no per-episode member/slot draw to
    /// retain in `native_schedule` -- when installed, every opponent decision
    /// in this lane is resolved by this one authority. Mutually exclusive
    /// with both fields above; enforced once at the run's construction
    /// boundary (`run_async_flat_scored_rollout_core_with_population_v1`),
    /// not re-checked per decision here.
    search_opponent: Option<Arc<KernelNativeSearchOpponentV1>>,
    #[cfg(test)]
    test_instrumentation: Arc<TestRunInstrumentationV1>,
}

#[cfg(test)]
type LocalLaneV1 = LocalLaneCore<FlatScoredFamilyV1>;

impl<F: FlatScoredFamilyCore> LocalLaneCore<F> {
    fn vacant(
        worker_id: usize,
        logical_lane_id: usize,
        first_episode_id: u64,
        end_episode_id: u64,
        ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
        population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
        search_opponent: Option<Arc<KernelNativeSearchOpponentV1>>,
    ) -> Self {
        let next_episode_id = first_episode_id
            .checked_add(logical_lane_id as u64)
            .filter(|episode_id| *episode_id < end_episode_id);
        Self {
            worker_id,
            logical_lane_id,
            next_episode_id,
            episode_id: u64::MAX,
            session: None,
            response: None,
            encoder: F::Encoder::default(),
            packet: Some(F::OwnedPacket::default()),
            waiting_decision: None,
            waiting_terminal: false,
            opponent_policy: SplitMix64::seed(0),
            learner_seat: PlayerSeatV1::P0,
            native_schedule: None,
            native_full_trajectory: None,
            learner_action_count: 0,
            learner_trace_hash: FNV1A64_OFFSET,
            ladder_opponent,
            population_opponent,
            search_opponent,
            #[cfg(test)]
            test_instrumentation: Arc::new(TestRunInstrumentationV1::default()),
        }
    }

    fn is_active(&self) -> bool {
        self.session.is_some() || self.waiting_terminal
    }

    fn has_future_episode(&self) -> bool {
        self.next_episode_id.is_some()
    }

    fn failure(&self, phase: AsyncFlatScoredWorkerPhaseV1) -> WorkerFailureV1 {
        WorkerFailureV1 {
            worker_id: self.worker_id,
            logical_lane_id: self.logical_lane_id,
            episode_id: self.episode_id,
            phase,
        }
    }

    fn apply_reply(&mut self, reply: &mut WorkerReplyCore<F>) -> Result<(), WorkerFailureV1> {
        if let Some(waiting) = self.waiting_decision {
            let index = reply
                .actions
                .iter()
                .position(|action| action.logical_lane_id == self.logical_lane_id)
                .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
            let action = reply.actions.swap_remove(index);
            if action.scored.binding != waiting.binding
                || F::packet_binding(&action.packet) != waiting.binding
                || action.scored.learner_ordinal != self.learner_action_count
                || waiting
                    .native_preflight
                    .is_some_and(|preflight| preflight.action_seed != action.scored.action_seed)
                || action.scored.selected_index >= waiting.expected.legal_action_count
            {
                return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding));
            }

            let native_trajectory_row = match (
                self.native_full_trajectory.as_ref(),
                waiting.native_preflight,
            ) {
                (Some(trajectory), Some(preflight)) => {
                    let commitment = F::native_full_trajectory_commitment(action.scored.binding)
                        .map_err(|_| {
                            self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding)
                        })?;
                    let row = NativeLaneTrajectoryRowV3::new(
                        trajectory.is_search(),
                        waiting.expected,
                        NativeTrajectoryActorRoleV1::Learner,
                        preflight.actor_physical_decision_ordinal,
                        preflight.action_seed,
                        action.scored.selected_index,
                        commitment,
                        false,
                    );
                    trajectory.preflight_candidate(row).map_err(|_| {
                        self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding)
                    })?;
                    Some(row)
                }
                (None, None) => None,
                _ => {
                    return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding));
                }
            };
            let missing_session = self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol);
            let session = self.session.as_mut().ok_or(missing_session)?;
            let response = F::consume(session, action.scored.binding, action.scored.selected_index)
                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerConsume))?;
            #[cfg(test)]
            if self
                .test_instrumentation
                .capture_action_events
                .load(Ordering::SeqCst)
            {
                self.test_instrumentation
                    .action_events
                    .lock()
                    .expect("test action-event sink mutex poisoned")
                    .push(TestScoredActionEventV1 {
                        expected: waiting.expected,
                        learner_ordinal: action.scored.learner_ordinal,
                        safe_packet_payload: F::test_safe_packet_payload(&action.packet),
                        scorer_value_bits: action.scored.predicted_value.0,
                        selected_index: action.scored.selected_index,
                    });
            }
            self.packet = Some(F::into_owned_packet(action.packet));
            self.response = Some(response);
            self.waiting_decision = None;
            if let Some(schedule) = self.native_schedule.as_mut() {
                schedule.commit_action(waiting.expected).map_err(|_| {
                    self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding)
                })?;
            }
            if let Some(row) = native_trajectory_row {
                let Some(trajectory) = self.native_full_trajectory.as_mut() else {
                    return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding));
                };
                if trajectory.record_accepted(row).is_err() {
                    return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding));
                }
            }
            #[cfg(test)]
            self.test_instrumentation
                .consumed_action_count
                .fetch_add(1, Ordering::SeqCst);
            self.learner_action_count = self
                .learner_action_count
                .checked_add(1)
                .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
            self.learner_trace_hash = record_learner_trace_v1(
                self.learner_trace_hash,
                waiting.expected,
                action.scored.selected_index,
            );
        } else if reply
            .actions
            .iter()
            .any(|action| action.logical_lane_id == self.logical_lane_id)
        {
            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
        }

        if self.waiting_terminal {
            let index = reply
                .terminal_acks
                .iter()
                .position(|lane| *lane == self.logical_lane_id)
                .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
            reply.terminal_acks.swap_remove(index);
            #[cfg(test)]
            self.test_instrumentation
                .terminal_ack_count
                .fetch_add(1, Ordering::SeqCst);
            self.session = None;
            self.response = None;
            self.waiting_terminal = false;
            self.native_schedule = None;
            self.native_full_trajectory = None;
            self.episode_id = u64::MAX;
        } else if reply.terminal_acks.contains(&self.logical_lane_id) {
            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
        }
        Ok(())
    }

    fn fill(
        &mut self,
        config: &AsyncRolloutConfigV2,
        execution_schedule: FlatScoredExecutionScheduleV1,
        end_episode_id: u64,
        logical_lane_count: usize,
    ) -> Result<(), WorkerFailureV1> {
        if self.is_active() {
            return Ok(());
        }
        let Some(episode_id) = self.next_episode_id else {
            return Ok(());
        };
        self.next_episode_id = episode_id
            .checked_add(logical_lane_count as u64)
            .filter(|next| *next < end_episode_id);
        let (environment_seed, learner_seat, native_schedule) = match execution_schedule {
            FlatScoredExecutionScheduleV1::Legacy => (
                derive_env_seed(config.environment_seed, episode_id),
                config.learner_seat,
                None,
            ),
            FlatScoredExecutionScheduleV1::NativeTrainerV1 { base_seed }
            | FlatScoredExecutionScheduleV1::NativeTrainerEnvironmentRandomizationV2 {
                base_seed,
            } => {
                let episode =
                    native_trainer_episode_schedule_v1(base_seed, episode_id).map_err(|_| {
                        self.episode_id = episode_id;
                        self.failure(AsyncFlatScoredWorkerPhaseV1::Reset)
                    })?;
                let ladder_member = self
                    .ladder_opponent
                    .as_ref()
                    .map(|engine| engine.pool_member_for_episode_v1(base_seed, episode_id))
                    .transpose()
                    .map_err(|_| {
                        self.episode_id = episode_id;
                        self.failure(AsyncFlatScoredWorkerPhaseV1::Reset)
                    })?;
                let population_slot = self
                    .population_opponent
                    .as_ref()
                    .map(|engine| engine.slot_for_episode_v1(base_seed, episode_id))
                    .transpose()
                    .map_err(|_| {
                        self.episode_id = episode_id;
                        self.failure(AsyncFlatScoredWorkerPhaseV1::Reset)
                    })?;
                (
                    episode.environment_seed,
                    episode.learner_seat,
                    Some(
                        NativeLaneScheduleStateV1::new_with_population_v1(
                            base_seed,
                            episode_id,
                            episode.learner_seat,
                            ladder_member,
                            population_slot,
                        )
                        .map_err(|_| {
                            self.episode_id = episode_id;
                            self.failure(AsyncFlatScoredWorkerPhaseV1::Reset)
                        })?,
                    ),
                )
            }
        };
        let session_environment = execution_schedule.session_environment_v1();
        let session = F::reset_session(config, episode_id, environment_seed, session_environment)
            .map_err(|_| {
            self.episode_id = episode_id;
            self.failure(AsyncFlatScoredWorkerPhaseV1::Reset)
        })?;
        // Counted only after the family-specific reset succeeded: a V1-family
        // rejection of the V2 projection must never register as a V2 reset,
        // so this trace is a genuine mode-specific reset witness.
        #[cfg(test)]
        {
            let counter = match session_environment {
                FlatScoredSessionEnvironmentV1::Legacy => {
                    &self.test_instrumentation.legacy_session_reset_count
                }
                FlatScoredSessionEnvironmentV1::EnvironmentRandomizationV2 => {
                    &self.test_instrumentation.environment_v2_session_reset_count
                }
            };
            counter.fetch_add(1, Ordering::SeqCst);
        }
        // The run-bound accumulator variant is decided exhaustively by the
        // same schedule that selected the session reset, so a legacy lane can
        // never envelope and a V2 lane can never skip the envelope.
        let native_full_trajectory = if native_schedule.is_some() {
            let accumulator = match session_environment {
                FlatScoredSessionEnvironmentV1::Legacy => {
                    NativeRunBoundFullEpisodeAccumulatorV2::new_legacy_v1(
                        episode_id,
                        environment_seed,
                        &config.deck_ids,
                        session.native_full_trajectory_deck_hashes_v1(),
                        learner_seat,
                    )
                }
                FlatScoredSessionEnvironmentV1::EnvironmentRandomizationV2 => {
                    NativeRunBoundFullEpisodeAccumulatorV2::new_environment_randomization_v2(
                        &NativeFullEpisodeTrajectoryStartV2 {
                            episode_index: episode_id,
                            pair_environment_seed: environment_seed,
                            deck_ids: config.deck_ids.clone(),
                            deck_hashes: session.native_full_trajectory_deck_hashes_v1(),
                            learner_seat,
                        },
                    )
                }
            };
            match accumulator {
                Ok(trajectory) => Some(NativeLaneTrajectoryAccumulatorV3::Legacy(trajectory)),
                Err(_) => {
                    self.episode_id = episode_id;
                    return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Reset));
                }
            }
        } else {
            None
        };
        let native_full_trajectory = if F::SEARCH_TRAJECTORY_V3 {
            let schedule =
                native_schedule.ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Reset))?;
            let search = if let Some(slot) = schedule.population_slot {
                self.population_opponent
                    .as_ref()
                    .and_then(|population| population.search_authority_for_slot_v1(slot))
                    .map(Arc::as_ref)
            } else {
                self.search_opponent.as_deref()
            }
            .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Reset))?;
            let digest = search
                .authority()
                .digest()
                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Reset))?;
            Some(NativeLaneTrajectoryAccumulatorV3::Search(
                NativeSearchTrajectoryAccumulatorV3::new(
                    episode_id,
                    environment_seed,
                    &config.deck_ids,
                    session.native_full_trajectory_deck_hashes_v1(),
                    learner_seat,
                    digest,
                )
                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Reset))?,
            ))
        } else {
            native_full_trajectory
        };
        self.response = Some(session.current_response());
        self.session = Some(session);
        self.episode_id = episode_id;
        self.waiting_decision = None;
        self.waiting_terminal = false;
        self.opponent_policy =
            SplitMix64::seed(derive_policy_seed(config.opponent_policy_seed, episode_id));
        self.learner_seat = learner_seat;
        self.native_schedule = native_schedule;
        self.native_full_trajectory = native_full_trajectory;
        self.learner_action_count = 0;
        self.learner_trace_hash = initial_learner_trace_hash_v1(episode_id);
        Ok(())
    }

    fn advance_to_event(
        &mut self,
        config: &AsyncRolloutConfigV2,
        deadline: Instant,
        cancel: &AtomicBool,
        decisions: &mut Vec<RoundDecisionCore<F>>,
        terminals: &mut Vec<RoundTerminalV1>,
    ) -> Result<(), WorkerFailureV1> {
        if self.session.is_none() {
            return Ok(());
        }
        loop {
            if cancel.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Ok(());
            }
            let response = self
                .response
                .take()
                .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
            match response {
                FastActorResponseV1::Terminal(terminal) => {
                    if let Some(schedule) = self.native_schedule {
                        if terminal.deck_ids != config.deck_ids {
                            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                        }
                        schedule
                            .validate_terminal(&terminal)
                            .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                    }
                    let terminal_deck_hashes = terminal.deck_hashes;
                    let compact_terminal = compact_terminal(&terminal);
                    let native_full_trajectory_receipt =
                        match (self.native_schedule, self.native_full_trajectory.take()) {
                            (Some(_), Some(trajectory)) => Some(
                                trajectory
                                    .finish_natural(compact_terminal, terminal_deck_hashes)
                                    .map_err(|_| {
                                        self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                    })?,
                            ),
                            (None, None) => None,
                            _ => {
                                return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                            }
                        };
                    terminals.push(RoundTerminalV1 {
                        worker_id: self.worker_id,
                        logical_lane_id: self.logical_lane_id,
                        terminal: compact_terminal,
                        learner_action_count: self.learner_action_count,
                        learner_trace_hash: self.learner_trace_hash,
                        native_full_trajectory_receipt,
                    });
                    self.waiting_terminal = true;
                    return Ok(());
                }
                FastActorResponseV1::Decision(expected)
                    if expected.acting_player == self.learner_seat =>
                {
                    if expected.legal_action_count == 0
                        || usize::try_from(expected.legal_action_count)
                            .map_or(true, |width| width > FAST_CATEGORICAL_MAX_ACTIONS)
                    {
                        return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Encode));
                    }
                    let native_preflight = self
                        .native_schedule
                        .as_mut()
                        .map(|schedule| {
                            schedule.preflight_action_seed(
                                expected,
                                config.max_physical_decisions,
                                config.max_policy_steps,
                            )
                        })
                        .transpose()
                        .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                    let packet = self
                        .packet
                        .take()
                        .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                    let packet = F::encode_packet(
                        self.session
                            .as_ref()
                            .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?,
                        expected,
                        &mut self.encoder,
                        packet,
                    )
                    .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Encode))?;
                    let binding = F::packet_binding(&packet);
                    self.waiting_decision = Some(WaitingDecisionCore {
                        expected,
                        binding,
                        native_preflight,
                    });
                    decisions.push(RoundDecisionCore {
                        worker_id: self.worker_id,
                        logical_lane_id: self.logical_lane_id,
                        expected,
                        native_preflight,
                        packet,
                    });
                    return Ok(());
                }
                FastActorResponseV1::Decision(decision) => {
                    let native_preflight = if let Some(schedule) = self.native_schedule.as_mut() {
                        Some(
                            schedule
                                .preflight_action_seed(
                                    decision,
                                    config.max_physical_decisions,
                                    config.max_policy_steps,
                                )
                                .map_err(|_| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?,
                        )
                    } else {
                        None
                    };
                    let mut rejected_determinization = false;
                    let selected_index = if let Some(preflight) = native_preflight {
                        let ladder_member = self
                            .native_schedule
                            .and_then(|schedule| schedule.ladder_member);
                        let population_slot = self
                            .native_schedule
                            .and_then(|schedule| schedule.population_slot);
                        let search_authority_active = self.search_opponent.is_some();
                        match (ladder_member, population_slot, search_authority_active) {
                            (None, None, false)
                            | (Some(OpponentLadderPoolMemberV2::UniformFloor), None, false) => {
                                preflight.opponent_selected_index.ok_or_else(|| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?
                            }
                            // The kernel-native search authority never
                            // consults the broker/scorer scoring view: it
                            // takes the live session and the exact decision
                            // binding directly (`select_action`) and derives
                            // its own internal simulation seeds from the
                            // decision identity plus its authority digest.
                            // `preflight.action_seed` is not consulted here,
                            // matching the standard opponent dispatch
                            // contract (KERNEL-NATIVE-SEARCH-OPPONENT-V1-
                            // DESIGN.md, "Runtime and authority
                            // integration"): checkpoint opponents use the
                            // scoring view unchanged, the search authority
                            // uses the cloned session and binding instead.
                            (None, None, true) => {
                                let searcher = self.search_opponent.as_ref().ok_or_else(|| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?;
                                let session = self.session.as_ref().ok_or_else(|| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?;
                                select_search_root_for_collection_v3(
                                    searcher,
                                    session,
                                    decision,
                                    F::SEARCH_TRAJECTORY_V3,
                                )
                                .map(|(index, rejected)| {
                                    rejected_determinization = rejected;
                                    index
                                })
                                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?
                            }
                            // Fail closed: more than one opponent authority
                            // installed at once (ladder+population,
                            // ladder+search, population+search) is a
                            // construction-time contract violation that
                            // should already be rejected before a worker is
                            // ever spawned (see the pairwise-exclusivity
                            // check in
                            // `run_async_flat_scored_rollout_core_with_population_v1`).
                            // This arm is a per-decision backstop, not the
                            // primary enforcement point.
                            (Some(_), Some(_), _)
                            | (Some(_), None, true)
                            | (None, Some(_), true) => {
                                return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                            }
                            // A population slot that resolves to a
                            // search-occupied slot is dispatched exactly
                            // like the bare run-level search-opponent arm
                            // above: the cloned session and exact decision
                            // binding directly, never through the
                            // checkpoint scoring-view path below
                            // (CLAUDE-SEARCHER-POOL-AUTHORITY-SHEET-V1.md
                            // Section 6 item 4). Guarded so a
                            // Checkpoint-occupied population slot still
                            // falls through to the unchanged arm below.
                            (None, Some(population_slot), false)
                                if self.population_opponent.as_ref().is_some_and(|engine| {
                                    engine.slot_kind_v1(population_slot)
                                        == PopulationSlotKindV1::Search
                                }) =>
                            {
                                let searcher = self
                                    .population_opponent
                                    .as_ref()
                                    .and_then(|engine| {
                                        engine.search_authority_for_slot_v1(population_slot)
                                    })
                                    .ok_or_else(|| {
                                        self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                    })?;
                                let session = self.session.as_ref().ok_or_else(|| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?;
                                select_search_root_for_collection_v3(
                                    searcher,
                                    session,
                                    decision,
                                    F::SEARCH_TRAJECTORY_V3,
                                )
                                .map(|(index, rejected)| {
                                    rejected_determinization = rejected;
                                    index
                                })
                                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?
                            }
                            (Some(_), None, false) | (None, Some(_), false) => {
                                // Deferred from preflight for either immutable
                                // policy runtime: build the
                                // decision's flat encoding the same way the
                                // learner branch does (F::encode_packet,
                                // self.encoder, self.packet), then narrow it
                                // to a FlatScoringDecisionViewV2 for the
                                // selected engine. Safe to reuse self.packet
                                // here: whenever this opponent arm runs,
                                // self.packet is not borrowed by any
                                // outstanding learner decision (the learner
                                // branch above always returns immediately
                                // after taking it, ending this round's loop
                                // for this lane).
                                let owned_packet = self.packet.take().ok_or_else(|| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?;
                                let validated_packet = F::encode_packet(
                                    self.session.as_ref().ok_or_else(|| {
                                        self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                    })?,
                                    decision,
                                    &mut self.encoder,
                                    owned_packet,
                                )
                                .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Encode))?;
                                let view =
                                    F::ladder_scoring_view(F::packet_view(&validated_packet))
                                        .ok_or_else(|| {
                                            self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                        });
                                let index =
                                    view.and_then(|view| match (ladder_member, population_slot) {
                                        (Some(policy_member), None) => self
                                            .ladder_opponent
                                            .as_ref()
                                            .ok_or_else(|| {
                                                self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                            })?
                                            .select_policy_action_v1(
                                                policy_member,
                                                view,
                                                preflight.action_seed,
                                            )
                                            .map_err(|_| {
                                                self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                            }),
                                        (None, Some(population_slot)) => self
                                            .population_opponent
                                            .as_ref()
                                            .ok_or_else(|| {
                                                self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                            })?
                                            .select_policy_action_v1(
                                                population_slot,
                                                view,
                                                preflight.action_seed,
                                            )
                                            .map_err(|_| {
                                                self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                            }),
                                        _ => {
                                            Err(self
                                                .failure(AsyncFlatScoredWorkerPhaseV1::Protocol))
                                        }
                                    });
                                self.packet = Some(F::into_owned_packet(validated_packet));
                                index?
                            }
                        }
                    } else {
                        uniform_index(&mut self.opponent_policy, decision.legal_action_count)
                    };
                    let native_trajectory_row = if let Some(preflight) = native_preflight {
                        let session = self
                            .session
                            .as_ref()
                            .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                        let commitment =
                            F::native_full_trajectory_opponent_commitment(session, decision)
                                .map_err(|_| {
                                    self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol)
                                })?;
                        let trajectory = self
                            .native_full_trajectory
                            .as_ref()
                            .ok_or_else(|| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                        let row = NativeLaneTrajectoryRowV3::new(
                            trajectory.is_search(),
                            decision,
                            NativeTrajectoryActorRoleV1::Opponent,
                            preflight.actor_physical_decision_ordinal,
                            preflight.action_seed,
                            selected_index,
                            commitment,
                            rejected_determinization,
                        );
                        trajectory
                            .preflight_candidate(row)
                            .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                        Some(row)
                    } else {
                        if self.native_full_trajectory.is_some() {
                            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                        }
                        None
                    };
                    let missing_session = self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol);
                    let response = self
                        .session
                        .as_mut()
                        .ok_or(missing_session)?
                        .step(decision.episode_id, decision.step, selected_index)
                        .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::OpponentStep))?;
                    if let Some(schedule) = self.native_schedule.as_mut() {
                        schedule
                            .commit_action(decision)
                            .map_err(|_| self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol))?;
                    }
                    if let Some(row) = native_trajectory_row {
                        let Some(trajectory) = self.native_full_trajectory.as_mut() else {
                            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                        };
                        if trajectory.record_accepted(row).is_err() {
                            return Err(self.failure(AsyncFlatScoredWorkerPhaseV1::Protocol));
                        }
                    }
                    self.response = Some(response);
                }
            }
        }
    }
}

fn encode_packet(
    session: &FastActorSessionV1,
    expected: FastActorDecisionV1,
    encoder: &mut FlatDecisionEncoderV1,
    mut packet: OwnedFlatScoringDecisionV1,
) -> Result<ValidatedOwnedFlatScoringDecisionV1, FlatDecisionErrorV1> {
    let decision = session.encode_current_flat_scoring_decision_owned_v1(
        expected,
        encoder,
        &mut FlatScoringOwnedBuffersV1 {
            objects: &mut packet.objects,
            relations: &mut packet.relations,
            object_subtypes: &mut packet.object_subtypes,
            ability_uses: &mut packet.ability_uses,
            goads: &mut packet.goads,
            completed_dungeons: &mut packet.completed_dungeons,
            effect_subtype_changes: &mut packet.effect_subtype_changes,
            context_path_elements: &mut packet.context_path_elements,
            actions: &mut packet.actions,
            action_refs: &mut packet.scorer_action_refs,
        },
    )?;
    packet.decision = decision;
    validate_packet(&packet).map_err(|_| FlatDecisionErrorV1::InvalidReference)?;
    Ok(ValidatedOwnedFlatScoringDecisionV1(packet))
}

fn expected_scorer_contract(card_db_hash: u64) -> FlatScorerContractV1 {
    FlatScorerContractV1 {
        scorer_packet_version: FLAT_SCORER_PACKET_VERSION_V1,
        scorer_action_ref_version: FLAT_SCORER_ACTION_REF_VERSION_V1,
        scorer_visible_manifest_version: FLAT_SCORER_VISIBLE_MANIFEST_VERSION_V1,
        scorer_visible_manifest: FLAT_SCORER_VISIBLE_MANIFEST_V1,
        typed_layout_version: FLAT_POLICY_TYPED_LAYOUT_VERSION_V1,
        feature_inventory_version: FLAT_POLICY_FEATURE_INVENTORY_VERSION_V1,
        enum_mapping_version: FLAT_POLICY_ENUM_MAPPING_VERSION_V1,
        object_group_mapping_version: FLAT_POLICY_OBJECT_GROUP_MAPPING_VERSION_V1,
        relation_role_mapping_version: FLAT_POLICY_RELATION_ROLE_MAPPING_VERSION_V1,
        context_subrole_mapping_version: FLAT_POLICY_CONTEXT_SUBROLE_MAPPING_VERSION_V1,
        action_ref_projection_role_mapping_version:
            FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V1,
        action_slice_version: FLAT_ACTION_DECISION_SLICE_VERSION_V1,
        action_ref_role_mapping_version: FLAT_ACTION_REF_ROLE_MAPPING_VERSION_V1,
        card_token_mapping_version: FLAT_ACTION_CARD_TOKEN_MAPPING_VERSION_V1,
        candidate_commitment_version: FLAT_ACTION_CANDIDATE_COMMITMENT_VERSION_V1,
        card_db_hash,
        contract_digests: FLAT_POLICY_CONTRACT_DIGESTS_V1,
    }
}

fn checked_row_range(start: u32, count: u32, len: usize) -> Result<(usize, usize), ()> {
    let start = usize::try_from(start).map_err(|_| ())?;
    let count = usize::try_from(count).map_err(|_| ())?;
    let end = start.checked_add(count).ok_or(())?;
    if end > len {
        return Err(());
    }
    Ok((start, end))
}

fn validate_completed_dungeons(
    globals: &FlatGlobalsV1,
    rows: &[FlatCompletedDungeonV1],
) -> Result<(), ()> {
    let mut cursor = 0usize;
    for (player_index, expected_player) in [
        FlatRelativePlayerV1::SelfPlayer,
        FlatRelativePlayerV1::Opponent,
    ]
    .into_iter()
    .enumerate()
    {
        let player = globals.players[player_index];
        let (start, end) = checked_row_range(
            player.completed_dungeon_start,
            player.completed_dungeon_count,
            rows.len(),
        )?;
        if start != cursor
            || rows[start..end].iter().enumerate().any(|(order, row)| {
                row.player != expected_player || u32::try_from(order).ok() != Some(row.order)
            })
        {
            return Err(());
        }
        cursor = end;
    }
    (cursor == rows.len()).then_some(()).ok_or(())
}

fn validate_pending_effect_context_segment(
    rows: &[FlatContextPathElementV1],
    start: u32,
    count: u32,
    expected_start: usize,
    kind: FlatContextElementKindV1,
) -> Result<usize, ()> {
    let (start, end) = checked_row_range(start, count, rows.len())?;
    if start != expected_start
        || rows[start..end].iter().enumerate().any(|(order, row)| {
            row.context != FlatContextKindV1::PendingEffect
                || row.context_order != 0
                || row.kind != kind
                || u32::try_from(order).ok() != Some(row.order)
                || (kind == FlatContextElementKindV1::LegalColor && row.value > 5)
        })
    {
        return Err(());
    }
    Ok(end)
}

fn validate_pending_effect_context(
    globals: &FlatGlobalsV1,
    rows: &[FlatContextPathElementV1],
) -> Result<(), ()> {
    let Some(choice) = globals
        .engine
        .pending_effect
        .and_then(|pending| pending.choice)
    else {
        return rows.is_empty().then_some(()).ok_or(());
    };
    let (player, path_start, path_count, color_range) = match choice {
        FlatPendingEffectChoiceV1::Options {
            player,
            path_start,
            path_count,
            ..
        }
        | FlatPendingEffectChoiceV1::Targets {
            player,
            path_start,
            path_count,
            ..
        }
        | FlatPendingEffectChoiceV1::Number {
            player,
            path_start,
            path_count,
            ..
        }
        | FlatPendingEffectChoiceV1::Boolean {
            player,
            path_start,
            path_count,
            ..
        } => (player, path_start, path_count, None),
        FlatPendingEffectChoiceV1::Color {
            player,
            path_start,
            path_count,
            legal_color_start,
            legal_color_count,
        } => (
            player,
            path_start,
            path_count,
            Some((legal_color_start, legal_color_count)),
        ),
    };
    if player == FlatRelativePlayerV1::None {
        return Err(());
    }
    let path_end = validate_pending_effect_context_segment(
        rows,
        path_start,
        path_count,
        0,
        FlatContextElementKindV1::StructuralPath,
    )?;
    let final_end = if let Some((color_start, color_count)) = color_range {
        validate_pending_effect_context_segment(
            rows,
            color_start,
            color_count,
            path_end,
            FlatContextElementKindV1::LegalColor,
        )?
    } else {
        path_end
    };
    (final_end == rows.len()).then_some(()).ok_or(())
}

fn validate_effect_subtype_changes(
    objects: &[FlatObjectCoreV1],
    rows: &[FlatEffectSubtypeChangeV1],
) -> Result<(), ()> {
    let mut effect_count = 0usize;
    for object in objects
        .iter()
        .filter(|object| object.group == FlatObjectGroupV1::ContinuousEffect)
    {
        if object.source_kind != FlatObjectSourceKindV1::Effect
            || usize::try_from(object.visible_ordinal).ok() != Some(effect_count)
        {
            return Err(());
        }
        effect_count = effect_count.checked_add(1).ok_or(())?;
    }

    let mut prior_effect = None;
    let mut next_add_order = 0u32;
    let mut next_remove_order = 0u32;
    let mut saw_remove = false;
    for row in rows {
        if usize::try_from(row.effect_order).map_err(|_| ())? >= effect_count {
            return Err(());
        }
        if prior_effect != Some(row.effect_order) {
            if prior_effect.is_some_and(|prior| row.effect_order <= prior) {
                return Err(());
            }
            prior_effect = Some(row.effect_order);
            next_add_order = 0;
            next_remove_order = 0;
            saw_remove = false;
        }
        match row.kind {
            FlatEffectSubtypeChangeKindV1::Add => {
                if saw_remove || row.order != next_add_order {
                    return Err(());
                }
                next_add_order = next_add_order.checked_add(1).ok_or(())?;
            }
            FlatEffectSubtypeChangeKindV1::Remove => {
                if row.order != next_remove_order {
                    return Err(());
                }
                saw_remove = true;
                next_remove_order = next_remove_order.checked_add(1).ok_or(())?;
            }
        }
    }
    Ok(())
}

fn validate_packet(packet: &OwnedFlatScoringDecisionV1) -> Result<(), ()> {
    let decision = packet.decision;
    let action_binding = decision.binding.action_binding;
    let active_object_count = usize::try_from(decision.active_object_count).map_err(|_| ())?;
    let active_relation_count = usize::try_from(decision.active_relation_count).map_err(|_| ())?;
    let active_object_subtype_count =
        usize::try_from(decision.active_object_subtype_count).map_err(|_| ())?;
    let active_ability_use_count =
        usize::try_from(decision.active_ability_use_count).map_err(|_| ())?;
    let active_goad_count = usize::try_from(decision.active_goad_count).map_err(|_| ())?;
    let active_completed_dungeon_count =
        usize::try_from(decision.active_completed_dungeon_count).map_err(|_| ())?;
    let active_effect_subtype_change_count =
        usize::try_from(decision.active_effect_subtype_change_count).map_err(|_| ())?;
    let active_context_path_element_count =
        usize::try_from(decision.active_context_path_element_count).map_err(|_| ())?;
    let active_action_count = usize::try_from(decision.active_action_count).map_err(|_| ())?;
    let active_action_ref_count =
        usize::try_from(decision.active_action_ref_count).map_err(|_| ())?;
    if packet.scorer_contract() != expected_scorer_contract(action_binding.card_db_hash)
        || active_object_count > packet.objects.len()
        || active_relation_count > packet.relations.len()
        || active_object_subtype_count > packet.object_subtypes.len()
        || active_ability_use_count > packet.ability_uses.len()
        || active_goad_count > packet.goads.len()
        || active_completed_dungeon_count > packet.completed_dungeons.len()
        || active_effect_subtype_change_count > packet.effect_subtype_changes.len()
        || active_context_path_element_count > packet.context_path_elements.len()
        || active_action_count > packet.actions.len()
        || active_action_ref_count > packet.scorer_action_refs.len()
        || action_binding.legal_action_count != decision.active_action_count
        || active_action_count == 0
        || active_action_count > FAST_CATEGORICAL_MAX_ACTIONS
    {
        return Err(());
    }
    let objects = &packet.objects[..active_object_count];
    let relations = &packet.relations[..active_relation_count];
    let object_subtypes = &packet.object_subtypes[..active_object_subtype_count];
    let ability_uses = &packet.ability_uses[..active_ability_use_count];
    let goads = &packet.goads[..active_goad_count];
    let completed_dungeons = &packet.completed_dungeons[..active_completed_dungeon_count];
    let effect_subtype_changes =
        &packet.effect_subtype_changes[..active_effect_subtype_change_count];
    let context_path_elements = &packet.context_path_elements[..active_context_path_element_count];
    let actions = &packet.actions[..active_action_count];
    let scorer_action_refs = &packet.scorer_action_refs[..active_action_ref_count];
    validate_completed_dungeons(&decision.globals, completed_dungeons)?;
    validate_pending_effect_context(&decision.globals, context_path_elements)?;
    validate_effect_subtype_changes(objects, effect_subtype_changes)?;
    let object_count = u32::try_from(objects.len()).map_err(|_| ())?;
    if relations.iter().any(|row| {
        row.source_object.is_some_and(|index| index >= object_count)
            || row.target_object.is_some_and(|index| index >= object_count)
    }) || object_subtypes
        .iter()
        .any(|row| row.object_index >= object_count)
        || ability_uses
            .iter()
            .any(|row| row.object_index >= object_count)
        || goads.iter().any(|row| row.object_index >= object_count)
    {
        return Err(());
    }
    let mut subtype_cursor = 0usize;
    let mut ability_cursor = 0usize;
    let mut goad_cursor = 0usize;
    for (index, object) in objects.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| ())?;
        let (subtype_start, subtype_end) = checked_row_range(
            object.subtype_start,
            object.subtype_count,
            object_subtypes.len(),
        )?;
        let (ability_start, ability_end) = checked_row_range(
            object.ability_use_start,
            object.ability_use_count,
            ability_uses.len(),
        )?;
        let (goad_start, goad_end) =
            checked_row_range(object.goad_start, object.goad_count, goads.len())?;
        if (object.subtype_count != 0 && subtype_start != subtype_cursor)
            || (object.ability_use_count != 0 && ability_start != ability_cursor)
            || (object.goad_count != 0 && goad_start != goad_cursor)
            || object_subtypes[subtype_start..subtype_end]
                .iter()
                .enumerate()
                .any(|(order, row)| {
                    row.object_index != index || u32::try_from(order).ok() != Some(row.order)
                })
            || ability_uses[ability_start..ability_end]
                .iter()
                .enumerate()
                .any(|(order, row)| {
                    row.object_index != index || u32::try_from(order).ok() != Some(row.order)
                })
            || goads[goad_start..goad_end]
                .iter()
                .enumerate()
                .any(|(order, row)| {
                    row.object_index != index || u32::try_from(order).ok() != Some(row.order)
                })
        {
            return Err(());
        }
        if object.subtype_count != 0 {
            subtype_cursor = subtype_end;
        }
        if object.ability_use_count != 0 {
            ability_cursor = ability_end;
        }
        if object.goad_count != 0 {
            goad_cursor = goad_end;
        }
    }
    if subtype_cursor != object_subtypes.len()
        || ability_cursor != ability_uses.len()
        || goad_cursor != goads.len()
    {
        return Err(());
    }
    let mut ref_cursor = 0usize;
    for (action_index, action) in actions.iter().enumerate() {
        let start = usize::try_from(action.ref_start).map_err(|_| ())?;
        let end = start.checked_add(usize::from(action.ref_len)).ok_or(())?;
        if start != ref_cursor
            || end > scorer_action_refs.len()
            || scorer_action_refs[start..end].iter().any(|reference| {
                usize::try_from(reference.action_index).ok() != Some(action_index)
                    || !FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V1
                        .contains(&reference.projection_role_id)
                    || usize::try_from(reference.model_object_index)
                        .ok()
                        .and_then(|index| objects.get(index))
                        .is_none_or(|object| object.card_token != u32::from(reference.card_token))
            })
        {
            return Err(());
        }
        ref_cursor = end;
    }
    if ref_cursor != scorer_action_refs.len() {
        return Err(());
    }
    Ok(())
}

impl FlatScoredFamilyCore for FlatScoredFamilyV1 {
    type Encoder = FlatDecisionEncoderV1;
    type OwnedPacket = OwnedFlatScoringDecisionV1;
    type ValidatedPacket = ValidatedOwnedFlatScoringDecisionV1;
    type Binding = FlatDecisionBindingV1;
    type Contract = FlatScorerContractV1;
    type Decision = FlatDecisionV1;
    type DecisionView<'a> = FlatScoringDecisionViewV1<'a>;

    const WORKER_NAME: &'static str = "mtg-async-flat-scored-v1";
    const MEMBERSHIP_DIGEST_DOMAIN: &'static [u8] =
        b"mtg-kernel/async-flat-scored-rollout-v1/membership/v1";

    fn reset_session(
        config: &AsyncRolloutConfigV2,
        episode_id: u64,
        environment_seed: u64,
        environment: FlatScoredSessionEnvironmentV1,
    ) -> Result<FastActorSessionV1, ()> {
        // The V1 family explicitly rejects the environment randomization V2
        // projection before any session allocation: it has no V2 reset and
        // must never silently fall back to the legacy one.
        match environment {
            FlatScoredSessionEnvironmentV1::Legacy => {}
            FlatScoredSessionEnvironmentV1::EnvironmentRandomizationV2 => return Err(()),
        }
        FastActorSessionV1::reset_with_decks_and_limits(
            episode_id,
            environment_seed,
            config.max_physical_decisions,
            config.max_policy_steps,
            config.deck_ids.clone(),
        )
        .map_err(|_| ())
    }

    fn encode_packet(
        session: &FastActorSessionV1,
        expected: FastActorDecisionV1,
        encoder: &mut Self::Encoder,
        packet: Self::OwnedPacket,
    ) -> Result<Self::ValidatedPacket, ()> {
        encode_packet(session, expected, encoder, packet).map_err(|_| ())
    }

    fn packet_contract(packet: &Self::ValidatedPacket) -> Self::Contract {
        packet.scorer_contract()
    }

    fn packet_binding(packet: &Self::ValidatedPacket) -> Self::Binding {
        packet.decision().binding
    }

    fn packet_decision(packet: &Self::ValidatedPacket) -> Self::Decision {
        *packet.decision()
    }

    fn packet_view(packet: &Self::ValidatedPacket) -> Self::DecisionView<'_> {
        packet.scorer_view()
    }

    fn packet_action_count(packet: &Self::ValidatedPacket) -> u32 {
        packet.decision().active_action_count
    }

    fn into_owned_packet(packet: Self::ValidatedPacket) -> Self::OwnedPacket {
        packet.into_inner()
    }

    fn expected_matches_binding(expected: FastActorDecisionV1, decision: Self::Decision) -> bool {
        expected_matches_binding(expected, decision)
    }

    #[cfg(test)]
    fn test_safe_packet_payload(packet: &Self::ValidatedPacket) -> String {
        test_safe_packet_payload(packet.scorer_view())
    }

    fn consume(
        session: &mut FastActorSessionV1,
        binding: Self::Binding,
        selected_index: u32,
    ) -> Result<FastActorResponseV1, ()> {
        session
            .consume_current_flat_action_slice_v1(binding.action_binding, selected_index)
            .map_err(|_| ())
    }
}

#[derive(Clone)]
struct WorkerRuntimeV1 {
    end_episode_id: u64,
    logical_lane_count: usize,
    execution_schedule: FlatScoredExecutionScheduleV1,
    deadline: Instant,
    cancel: Arc<AtomicBool>,
    released_epoch: Arc<AtomicU64>,
    /// Set once per rollout run; absence reproduces today's opponent branch
    /// exactly (Self-Play Ladder Design Contract S2, Section 5).
    ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    /// Optional immutable eight-slot population runtime for the full run.
    population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
    /// Optional kernel-native search authority for the full run. Mutually
    /// exclusive with both fields above (checked once in
    /// `run_async_flat_scored_rollout_core_with_population_v1`, before any
    /// worker is spawned).
    search_opponent: Option<Arc<KernelNativeSearchOpponentV1>>,
    #[cfg(test)]
    test_instrumentation: Arc<TestRunInstrumentationV1>,
}

fn worker_loop<F: FlatScoredFamilyCore>(
    worker_id: usize,
    config: &AsyncRolloutConfigV2,
    runtime: &WorkerRuntimeV1,
    message_tx: &SyncSender<WorkerMessageCore<F>>,
    control_rx: &Receiver<WorkerControlCore<F>>,
) -> Result<(), WorkerFailureV1> {
    #[cfg(test)]
    if runtime
        .test_instrumentation
        .delay_worker_id
        .load(Ordering::SeqCst)
        == worker_id
    {
        thread::sleep(std::time::Duration::from_millis(
            runtime
                .test_instrumentation
                .delay_worker_ms
                .load(Ordering::SeqCst),
        ));
    }
    let first_lane = worker_id
        .checked_mul(config.sessions_per_worker)
        .ok_or(WorkerFailureV1 {
            worker_id,
            logical_lane_id: usize::MAX,
            episode_id: u64::MAX,
            phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
        })?;
    let mut lanes: Vec<LocalLaneCore<F>> = (0..config.sessions_per_worker)
        .map(|slot| {
            let lane = LocalLaneCore::vacant(
                worker_id,
                first_lane + slot,
                config.first_episode_id,
                runtime.end_episode_id,
                runtime.ladder_opponent.clone(),
                runtime.population_opponent.clone(),
                runtime.search_opponent.clone(),
            );
            #[cfg(test)]
            let lane = LocalLaneCore {
                test_instrumentation: Arc::clone(&runtime.test_instrumentation),
                ..lane
            };
            lane
        })
        .collect();
    let mut round = WorkerRoundCore::with_capacity(worker_id, config.sessions_per_worker);
    loop {
        if runtime.cancel.load(Ordering::Acquire) || Instant::now() >= runtime.deadline {
            return Ok(());
        }
        for lane in &mut lanes {
            lane.apply_reply(&mut round.reply)?;
        }
        if !round.reply.actions.is_empty() || !round.reply.terminal_acks.is_empty() {
            return Err(WorkerFailureV1 {
                worker_id,
                logical_lane_id: first_lane,
                episode_id: u64::MAX,
                phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
            });
        }
        if !round.decisions.is_empty() || !round.terminals.is_empty() {
            return Err(WorkerFailureV1 {
                worker_id,
                logical_lane_id: first_lane,
                episode_id: u64::MAX,
                phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
            });
        }

        for lane in &mut lanes {
            lane.fill(
                config,
                runtime.execution_schedule,
                runtime.end_episode_id,
                runtime.logical_lane_count,
            )?;
            lane.advance_to_event(
                config,
                runtime.deadline,
                &runtime.cancel,
                &mut round.decisions,
                &mut round.terminals,
            )?;
            if runtime.cancel.load(Ordering::Acquire) || Instant::now() >= runtime.deadline {
                return Ok(());
            }
        }
        let any_active = lanes.iter().any(LocalLaneCore::is_active);
        let has_future = lanes.iter().any(LocalLaneCore::has_future_episode);
        if !any_active && !has_future {
            message_tx
                .send(WorkerMessageCore::Done { worker_id })
                .map_err(|_| WorkerFailureV1 {
                    worker_id,
                    logical_lane_id: first_lane,
                    episode_id: u64::MAX,
                    phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
                })?;
            return Ok(());
        }
        if round.decisions.is_empty() && round.terminals.is_empty() {
            return Err(WorkerFailureV1 {
                worker_id,
                logical_lane_id: first_lane,
                episode_id: u64::MAX,
                phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
            });
        }
        message_tx
            .send(WorkerMessageCore::Round(round))
            .map_err(|_| WorkerFailureV1 {
                worker_id,
                logical_lane_id: first_lane,
                episode_id: u64::MAX,
                phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
            })?;
        let remaining = runtime.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        match control_rx.recv_timeout(remaining) {
            Ok(WorkerControlCore::Continue {
                release_epoch,
                round: returned_round,
            }) => {
                while runtime.released_epoch.load(Ordering::Acquire) < release_epoch {
                    if runtime.cancel.load(Ordering::Acquire) || Instant::now() >= runtime.deadline
                    {
                        return Ok(());
                    }
                    thread::yield_now();
                }
                if returned_round.worker_id != worker_id {
                    return Err(WorkerFailureV1 {
                        worker_id,
                        logical_lane_id: first_lane,
                        episode_id: u64::MAX,
                        phase: AsyncFlatScoredWorkerPhaseV1::Protocol,
                    });
                }
                round = returned_round;
            }
            Ok(WorkerControlCore::Cancel) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => return Ok(()),
        }
    }
}

fn worker_entry<F: FlatScoredFamilyCore>(
    worker_id: usize,
    config: AsyncRolloutConfigV2,
    runtime: WorkerRuntimeV1,
    message_tx: SyncSender<WorkerMessageCore<F>>,
    control_rx: Receiver<WorkerControlCore<F>>,
) {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let run_worker = || worker_loop(worker_id, &config, &runtime, &message_tx, &control_rx);
        // Native V1 collection and checkpoint evaluation share the archived decision stream.
        if matches!(
            runtime.execution_schedule,
            FlatScoredExecutionScheduleV1::NativeTrainerV1 { .. }
        ) {
            crate::engine::with_legacy_rollout_spell_copy_v1(run_worker)
        } else {
            run_worker()
        }
    }));
    match result {
        Ok(Ok(())) => {}
        Ok(Err(failure)) => {
            let _ = message_tx.send(WorkerMessageCore::Failed(failure));
        }
        Err(_) => {
            let _ = message_tx.send(WorkerMessageCore::Failed(WorkerFailureV1 {
                worker_id,
                logical_lane_id: worker_id.saturating_mul(config.sessions_per_worker),
                episode_id: u64::MAX,
                phase: AsyncFlatScoredWorkerPhaseV1::Panic,
            }));
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct BrokerEpisodeV1 {
    active: bool,
    episode_id: u64,
    learner_decision_ordinal: u64,
}

impl BrokerEpisodeV1 {
    const fn empty() -> Self {
        Self {
            active: false,
            episode_id: 0,
            learner_decision_ordinal: 0,
        }
    }

    fn bind(&mut self, episode_id: u64) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
        if !self.active {
            self.active = true;
            self.episode_id = episode_id;
            self.learner_decision_ordinal = 0;
        }
        if self.episode_id != episode_id {
            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
        }
        Ok(())
    }

    fn sample_seed(
        &mut self,
        execution_schedule: FlatScoredExecutionScheduleV1,
        learner_policy_seed: u64,
        episode_id: u64,
        native_preflight: Option<NativeActionPreflightV1>,
    ) -> Result<(u64, u64), AsyncFlatScoredRolloutErrorV1> {
        self.bind(episode_id)?;
        let ordinal = self.learner_decision_ordinal;
        let seed = match (execution_schedule, native_preflight) {
            (FlatScoredExecutionScheduleV1::Legacy, None) => {
                derive_async_flat_scored_action_seed_v1(learner_policy_seed, episode_id, ordinal)
            }
            (
                FlatScoredExecutionScheduleV1::NativeTrainerV1 { .. }
                | FlatScoredExecutionScheduleV1::NativeTrainerEnvironmentRandomizationV2 { .. },
                Some(preflight),
            ) if preflight.opponent_selected_index.is_none() => preflight.action_seed,
            _ => return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation),
        };
        Ok((ordinal, seed))
    }

    fn commit_sample(&mut self) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
        self.learner_decision_ordinal = self
            .learner_decision_ordinal
            .checked_add(1)
            .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
        Ok(())
    }

    fn finish(
        &mut self,
        terminal: AsyncRolloutTerminalV1,
        learner_action_count: u64,
        learner_trace_hash: u64,
    ) -> Result<AsyncRolloutEpisodeV1, AsyncFlatScoredRolloutErrorV1> {
        self.bind(terminal.episode_id)?;
        if learner_action_count != self.learner_decision_ordinal {
            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
        }
        let episode = AsyncRolloutEpisodeV1 {
            terminal,
            learner_action_count,
            learner_trace_hash,
        };
        *self = Self::empty();
        Ok(episode)
    }
}

/// Derives the scored learner action seed independently of worker, lane,
/// round, batch, chunk, and timing. `decision_ordinal` is zero based and is
/// consumed even when the legal width is one.
pub fn derive_async_flat_scored_action_seed_v1(
    learner_policy_seed: u64,
    episode_id: u64,
    decision_ordinal: u64,
) -> u64 {
    derive_policy_seed(learner_policy_seed, episode_id)
        .wrapping_add(decision_ordinal.wrapping_mul(ASYNC_FLAT_SCORED_SPLITMIX_GAMMA_V1))
}

#[derive(Clone)]
struct MembershipDigestV1 {
    states: [u64; 4],
}

impl MembershipDigestV1 {
    fn new(domain: &[u8]) -> Self {
        let mut digest = Self {
            states: [
                FNV1A64_OFFSET,
                FNV1A64_OFFSET ^ 0x9e37_79b9_7f4a_7c15,
                FNV1A64_OFFSET ^ 0xd1b5_4a32_d192_ed03,
                FNV1A64_OFFSET ^ 0x94d0_49bb_1331_11eb,
            ],
        };
        digest.update(domain);
        digest
    }

    fn update(&mut self, bytes: impl AsRef<[u8]>) {
        for &byte in bytes.as_ref() {
            for (lane, state) in self.states.iter_mut().enumerate() {
                *state ^= u64::from(byte).wrapping_add((lane as u64) << 8);
                *state = state.wrapping_mul(FNV1A64_PRIME.wrapping_add(2 * lane as u64));
                *state ^= state.rotate_right(11 + lane as u32);
            }
        }
    }

    fn finalize(self) -> [u8; 32] {
        let mut encoded = [0u8; 32];
        for (lane, state) in self.states.into_iter().enumerate() {
            encoded[lane * 8..(lane + 1) * 8].copy_from_slice(&state.to_le_bytes());
        }
        encoded
    }
}

fn sample_validated_round_decision_v1<F: FlatScoredFamilyCore>(
    broker_episodes: &mut [BrokerEpisodeV1],
    sampler: &mut FastCategoricalScratch,
    execution_schedule: FlatScoredExecutionScheduleV1,
    learner_policy_seed: u64,
    decision: &RoundDecisionCore<F>,
    action_logits: &[f32],
    predicted_value: f32,
) -> Result<ValidatedRoundSampleV1, AsyncFlatScoredRolloutErrorV1> {
    let broker_episode = broker_episodes
        .get_mut(decision.logical_lane_id)
        .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
    let (learner_ordinal, action_seed) = broker_episode.sample_seed(
        execution_schedule,
        learner_policy_seed,
        decision.expected.episode_id,
        decision.native_preflight,
    )?;
    let selected_index = sampler
        .sample(action_logits, action_seed)
        .map_err(|error| AsyncFlatScoredRolloutErrorV1::SamplingFailed {
            logical_lane_id: decision.logical_lane_id,
            episode_id: decision.expected.episode_id,
            decision_ordinal: learner_ordinal,
            error,
        })?;
    broker_episode.commit_sample()?;
    Ok(ValidatedRoundSampleV1 {
        learner_ordinal,
        action_seed,
        selected_index: u32::try_from(selected_index)
            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
        predicted_value: FiniteScorerValueV1::new(predicted_value)
            .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
    })
}

fn record_validated_round_sample_v1<F: FlatScoredFamilyCore>(
    digest: &mut MembershipDigestV1,
    decision: &RoundDecisionCore<F>,
    sample: ValidatedRoundSampleV1,
) {
    digest.update((decision.logical_lane_id as u64).to_le_bytes());
    digest.update(decision.expected.episode_id.to_le_bytes());
    digest.update(decision.expected.step.to_le_bytes());
    digest.update(sample.learner_ordinal.to_le_bytes());
    digest.update(sample.action_seed.to_le_bytes());
    digest.update(sample.selected_index.to_le_bytes());
}

fn stage_validated_action_reply_v1<F: FlatScoredFamilyCore>(
    worker_rounds: &mut [Option<WorkerRoundCore<F>>],
    decision: RoundDecisionCore<F>,
    sample: ValidatedRoundSampleV1,
) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
    let binding = F::packet_binding(&decision.packet);
    worker_rounds
        .get_mut(decision.worker_id)
        .and_then(Option::as_mut)
        .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?
        .reply
        .actions
        .push(ActionReplyCore {
            logical_lane_id: decision.logical_lane_id,
            scored: BoundScoredActionCore {
                binding,
                learner_ordinal: sample.learner_ordinal,
                action_seed: sample.action_seed,
                selected_index: sample.selected_index,
                predicted_value: sample.predicted_value,
            },
            packet: decision.packet,
        });
    Ok(())
}

fn ensure_before_deadline_v1(deadline: Instant) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
    if Instant::now() >= deadline {
        Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded)
    } else {
        Ok(())
    }
}

fn protocol_or_deadline_error_v1(deadline: Instant) -> AsyncFlatScoredRolloutErrorV1 {
    if Instant::now() >= deadline {
        AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
    } else {
        AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation
    }
}

#[cfg(test)]
fn send_worker_control_v1<F: FlatScoredFamilyCore>(
    sender: &mpsc::Sender<WorkerControlCore<F>>,
    worker_id: usize,
    control: WorkerControlCore<F>,
    test_instrumentation: &TestRunInstrumentationV1,
) -> Result<(), mpsc::SendError<WorkerControlCore<F>>> {
    if test_instrumentation
        .fail_reply_send_worker_id
        .load(Ordering::SeqCst)
        == worker_id
    {
        return Err(mpsc::SendError(control));
    }
    sender.send(control)
}

/// Runs the finite multi-session scored rollout. The scorer remains on the
/// calling thread; worker threads own every game session, private action
/// cache, consume binding, and operational action-object buffer.
pub fn run_async_flat_scored_rollout_v1(
    config: AsyncRolloutConfigV2,
    scorer: &mut impl FlatBatchScorerV1,
) -> Result<AsyncFlatScoredRolloutResultV1, AsyncFlatScoredRolloutErrorV1> {
    match run_async_flat_scored_rollout_observed_v1(
        config,
        scorer,
        NoopFlatScoredTrajectoryObserverV1,
    ) {
        Ok((result, ())) => Ok(result),
        Err(AsyncFlatScoredObservedRunErrorV1::Rollout(error)) => Err(error),
        Err(AsyncFlatScoredObservedRunErrorV1::ObserverFailed { phase, error }) => {
            let _ = phase;
            match error {}
        }
        Err(AsyncFlatScoredObservedRunErrorV1::ObserverPanicked { phase }) => {
            let _ = phase;
            Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)
        }
    }
}

pub(crate) fn run_async_flat_scored_rollout_observed_v1<O: FlatScoredTrajectoryObserverV1>(
    config: AsyncRolloutConfigV2,
    scorer: &mut impl FlatBatchScorerV1,
    observer: O,
) -> Result<(AsyncFlatScoredRolloutResultV1, O::Output), AsyncFlatScoredObservedRunErrorV1<O::Error>>
{
    let mut scorer = FlatBatchScorerAdapterV1(scorer);
    let observer = FlatScoredTrajectoryObserverAdapterV1(observer);
    run_async_flat_scored_rollout_core::<FlatScoredFamilyV1, _, _>(
        config,
        FlatScoredExecutionScheduleV1::Legacy,
        None,
        None,
        &mut scorer,
        observer,
    )
}

pub(crate) fn run_async_flat_scored_rollout_core<
    F: FlatScoredFamilyCore,
    S: FlatBatchScorerCore<F>,
    O: FlatScoredTrajectoryObserverCore<F>,
>(
    config: AsyncRolloutConfigV2,
    execution_schedule: FlatScoredExecutionScheduleV1,
    environment_authority: Option<NativeEnvironmentWindowPreflightAuthorityV2>,
    ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    scorer: &mut S,
    observer: O,
) -> Result<(AsyncFlatScoredRolloutResultV1, O::Output), AsyncFlatScoredObservedRunErrorV1<O::Error>>
{
    run_async_flat_scored_rollout_core_with_population_v1(
        config,
        execution_schedule,
        environment_authority,
        ladder_opponent,
        None,
        None,
        scorer,
        observer,
    )
}

/// At most one of the three mutually exclusive opponent authorities
/// (ladder, population, kernel-native search) may be installed for a run.
/// Pure and independent of any real engine so it can be constructed-tested
/// and mutation-verified with plain booleans.
pub(crate) const fn opponent_authority_installation_is_valid_v1(
    ladder_installed: bool,
    population_installed: bool,
    search_installed: bool,
) -> bool {
    (ladder_installed as u8 + population_installed as u8 + search_installed as u8) <= 1
}

pub(crate) fn select_search_root_for_collection_v3(
    searcher: &KernelNativeSearchOpponentV1,
    session: &FastActorSessionV1,
    decision: FastActorDecisionV1,
    fresh: bool,
) -> Result<(u32, bool), crate::kernel_native_search_opponent_v1::KernelNativeSearchErrorV1> {
    use crate::kernel_native_search_opponent_v1::KernelNativeSearchErrorV1;
    match searcher.select_action(session, decision) {
        Ok(result) => Ok((result.selected_index, false)),
        Err(KernelNativeSearchErrorV1::DeterminizationReferenceConflict) if fresh => {
            let (adapted, mapping) = session.kernel_search_v4_root_clone_v3(decision)?;
            let index = adapted.kernel_search_canonical_visible_first_v4(decision)?;
            Ok((mapping[index as usize], true))
        }
        Err(error) => Err(error),
    }
}

// The kernel-native search authority parameter pushes this from 7 to 8
// arguments. A bundling struct would only paper over the real complexity
// (three mutually exclusive optional opponent authorities plus the
// pre-existing five), so this stays a flat argument list like its siblings.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_async_flat_scored_rollout_core_with_population_v1<
    F: FlatScoredFamilyCore,
    S: FlatBatchScorerCore<F>,
    O: FlatScoredTrajectoryObserverCore<F>,
>(
    config: AsyncRolloutConfigV2,
    execution_schedule: FlatScoredExecutionScheduleV1,
    environment_authority: Option<NativeEnvironmentWindowPreflightAuthorityV2>,
    ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
    search_opponent: Option<Arc<KernelNativeSearchOpponentV1>>,
    scorer: &mut S,
    mut observer: O,
) -> Result<(AsyncFlatScoredRolloutResultV1, O::Output), AsyncFlatScoredObservedRunErrorV1<O::Error>>
{
    let api_started = Instant::now();
    if F::SEARCH_TRAJECTORY_V3
        && (!matches!(
            execution_schedule,
            FlatScoredExecutionScheduleV1::NativeTrainerV1 { .. }
        ) || ladder_opponent.is_some()
            || search_opponent
                .as_ref()
                .is_some_and(|search| !search.authority().uses_v4_contract_v3())
            || population_opponent
                .as_ref()
                .is_some_and(|population| !population.supports_search_collection_v3())
            || (search_opponent.is_none() && population_opponent.is_none()))
    {
        return Err(AsyncFlatScoredRolloutErrorV1::UnsupportedSearchTrajectoryContract.into());
    }
    // The fresh search API can bind library candidates that V2 receipts
    // cannot encode. Reject at admission instead of launching a worker that
    // would fail later or laundering V4 authority into a frozen V2 receipt.
    if !F::SEARCH_TRAJECTORY_V3
        && (search_opponent
            .as_ref()
            .is_some_and(|search| search.authority().uses_v4_contract_v3())
            || population_opponent.as_ref().is_some_and(|population| {
                (0..crate::native_population_opponent_v1::POPULATION_OPPONENT_SLOT_COUNT_V1)
                    .filter_map(PopulationSlotV1::from_index_v1)
                    .filter_map(|slot| population.search_authority_for_slot_v1(slot))
                    .any(|search| search.authority().uses_v4_contract_v3())
            }))
    {
        return Err(AsyncFlatScoredRolloutErrorV1::UnsupportedSearchTrajectoryContract.into());
    }
    // Fail closed: at most one opponent authority may be installed for a
    // run. Pairwise, not just ladder/population -- the kernel-native search
    // authority (`kernel-native-search-opponent-v1`) is a third mutually
    // exclusive alternative, never combined with the other two. Extracted as
    // a pure, directly unit-testable predicate so this construction-time
    // gate can be exercised (and mutation-verified) without spawning a
    // worker or supplying a real engine.
    if !opponent_authority_installation_is_valid_v1(
        ladder_opponent.is_some(),
        population_opponent.is_some(),
        search_opponent.is_some(),
    ) {
        return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
    }
    if !(1..=ASYNC_ROLLOUT_MAX_WORKERS_V2).contains(&config.worker_count) {
        return Err(AsyncFlatScoredRolloutErrorV1::InvalidWorkerCount {
            requested: config.worker_count,
        }
        .into());
    }
    if !(1..=ASYNC_ROLLOUT_MAX_SESSIONS_PER_WORKER_V2).contains(&config.sessions_per_worker) {
        return Err(AsyncFlatScoredRolloutErrorV1::InvalidSessionsPerWorker {
            requested: config.sessions_per_worker,
        }
        .into());
    }
    let logical_lane_count = config
        .worker_count
        .checked_mul(config.sessions_per_worker)
        .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
    if !(1..=logical_lane_count).contains(&config.broker_batch_target) {
        return Err(AsyncFlatScoredRolloutErrorV1::InvalidBrokerBatchTarget {
            requested: config.broker_batch_target,
            logical_lanes: logical_lane_count,
        }
        .into());
    }
    if config.scheduler_timeout.is_zero() {
        return Err(AsyncFlatScoredRolloutErrorV1::InvalidSchedulerTimeout.into());
    }
    let deadline = api_started
        .checked_add(wall_limit_v2(config.scheduler_timeout))
        .ok_or(AsyncFlatScoredRolloutErrorV1::InvalidSchedulerTimeout)?;
    if config.episode_count == 0 {
        return Err(AsyncFlatScoredRolloutErrorV1::EmptyEpisodeRange.into());
    }
    let end_episode_id = config
        .first_episode_id
        .checked_add(config.episode_count)
        .ok_or(AsyncFlatScoredRolloutErrorV1::EpisodeRangeOverflow)?;
    match execution_schedule {
        FlatScoredExecutionScheduleV1::Legacy => {}
        FlatScoredExecutionScheduleV1::NativeTrainerV1 { base_seed }
        | FlatScoredExecutionScheduleV1::NativeTrainerEnvironmentRandomizationV2 { base_seed } => {
            native_trainer_episode_schedule_v1(base_seed, config.first_episode_id)
                .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
            native_trainer_episode_schedule_v1(base_seed, end_episode_id - 1)
                .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
        }
    }
    // Exhaustive schedule/authority diagonal, after the basic range and
    // topology checks and before result reservation, channel creation,
    // worker spawn, or any session reset. The move-only authority is
    // consumed here, exactly once; workers only ever see the private
    // session-environment projection derived from the schedule.
    match (execution_schedule, environment_authority) {
        (
            FlatScoredExecutionScheduleV1::Legacy
            | FlatScoredExecutionScheduleV1::NativeTrainerV1 { .. },
            None,
        ) => {}
        (
            FlatScoredExecutionScheduleV1::Legacy
            | FlatScoredExecutionScheduleV1::NativeTrainerV1 { .. },
            Some(_),
        ) => {
            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
        }
        (FlatScoredExecutionScheduleV1::NativeTrainerEnvironmentRandomizationV2 { .. }, None) => {
            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
        }
        (
            FlatScoredExecutionScheduleV1::NativeTrainerEnvironmentRandomizationV2 { base_seed },
            Some(authority),
        ) => {
            if !authority.matches_window_v2(
                base_seed,
                config.first_episode_id,
                config.episode_count,
                &config.deck_ids,
            ) {
                return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
            }
        }
    }
    #[cfg(test)]
    let test_instrumentation = current_test_run_instrumentation_v1();
    let episode_count_usize = usize::try_from(config.episode_count).map_err(|_| {
        AsyncFlatScoredRolloutErrorV1::EpisodeCountExceedsAddressSpace {
            requested: config.episode_count,
        }
    })?;
    #[cfg(test)]
    ROLLOUT_RESULT_RESERVATION_COUNT_V2.with(|count| count.set(count.get() + 1));
    let mut episodes = Vec::new();
    episodes
        .try_reserve_exact(episode_count_usize)
        .map_err(|_| AsyncFlatScoredRolloutErrorV1::ResultAllocationFailed {
            requested: config.episode_count,
        })?;

    #[cfg(test)]
    ROLLOUT_MESSAGE_CHANNEL_COUNT_V2.with(|count| count.set(count.get() + 1));
    let (message_tx, message_rx) = mpsc::sync_channel(config.worker_count);
    let cancel = Arc::new(AtomicBool::new(false));
    let released_epoch = Arc::new(AtomicU64::new(0));
    let worker_runtime = WorkerRuntimeV1 {
        end_episode_id,
        logical_lane_count,
        execution_schedule,
        deadline,
        cancel: Arc::clone(&cancel),
        released_epoch: Arc::clone(&released_epoch),
        ladder_opponent,
        population_opponent,
        search_opponent,
        #[cfg(test)]
        test_instrumentation: Arc::clone(&test_instrumentation),
    };
    let mut control_txs = Vec::with_capacity(config.worker_count);
    let mut handles: Vec<Option<JoinHandle<()>>> = Vec::with_capacity(config.worker_count);
    for worker_id in 0..config.worker_count {
        #[cfg(test)]
        ROLLOUT_CONTROL_CHANNEL_COUNT_V2.with(|count| count.set(count.get() + 1));
        let (control_tx, control_rx) = mpsc::channel();
        let worker_message_tx = message_tx.clone();
        let worker_runtime = worker_runtime.clone();
        let worker_config = config.clone();
        #[cfg(test)]
        ROLLOUT_WORKER_SPAWN_COUNT_V2.with(|count| count.set(count.get() + 1));
        let spawn = thread::Builder::new()
            .name(format!("{}-{worker_id}", F::WORKER_NAME))
            .spawn(move || {
                worker_entry::<F>(
                    worker_id,
                    worker_config,
                    worker_runtime,
                    worker_message_tx,
                    control_rx,
                )
            });
        match spawn {
            Ok(handle) => {
                control_txs.push(control_tx);
                handles.push(Some(handle));
            }
            Err(_) => {
                cancel.store(true, Ordering::Release);
                for control in &control_txs {
                    let _ = control.send(WorkerControlCore::Cancel);
                }
                let _ = join_every_worker(&mut handles);
                return Err(AsyncFlatScoredRolloutErrorV1::WorkerSpawnFailed { worker_id }.into());
            }
        }
    }
    drop(message_tx);

    let mut active_workers = vec![true; config.worker_count];
    let mut broker_episodes = vec![BrokerEpisodeV1::empty(); logical_lane_count];
    let mut metrics = AsyncFlatScoredRolloutMetricsV1::default();
    let mut digest = MembershipDigestV1::new(F::MEMBERSHIP_DIGEST_DOMAIN);
    digest.update(config.first_episode_id.to_le_bytes());
    digest.update(config.episode_count.to_le_bytes());
    digest.update((logical_lane_count as u64).to_le_bytes());
    digest.update((config.broker_batch_target as u64).to_le_bytes());
    digest.update(config.learner_policy_seed.to_le_bytes());
    let mut sampler = FastCategoricalScratch::default();
    let mut round_logits = Vec::<f32>::new();
    let mut round_values = Vec::<f32>::new();
    let mut round_action_offsets = Vec::<usize>::new();
    let mut chunk_action_offsets = Vec::<usize>::new();
    let mut seen = vec![false; config.worker_count];
    let mut done_this_round = vec![false; config.worker_count];
    let mut round_decisions = Vec::with_capacity(logical_lane_count);
    let mut round_terminals = Vec::with_capacity(logical_lane_count);
    let mut round_samples = O::OBSERVES_TRAJECTORY.then(|| Vec::with_capacity(logical_lane_count));
    let mut worker_rounds: Vec<Option<WorkerRoundCore<F>>> =
        (0..config.worker_count).map(|_| None).collect();
    let mut observer_interruption = None;

    let broker_result = (|| -> Result<(), AsyncFlatScoredRolloutErrorV1> {
        while active_workers.iter().any(|active| *active) {
            if Instant::now() >= deadline {
                return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded);
            }
            let round_index = metrics.complete_round_count;
            checked_add(&mut metrics.complete_round_count, 1)?;
            seen.fill(false);
            done_this_round.fill(false);
            round_decisions.clear();
            round_terminals.clear();
            debug_assert!(worker_rounds.iter().all(Option::is_none));
            let active_count = active_workers.iter().filter(|active| **active).count();
            for _ in 0..active_count {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded);
                }
                let message = match message_rx.recv_timeout(remaining) {
                    Ok(message) => message,
                    Err(RecvTimeoutError::Timeout) => {
                        return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(if Instant::now() >= deadline {
                            AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
                        } else {
                            AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation
                        });
                    }
                };
                let worker_id = match &message {
                    WorkerMessageCore::Round(round) => round.worker_id,
                    WorkerMessageCore::Done { worker_id } => *worker_id,
                    WorkerMessageCore::Failed(failure) => failure.worker_id,
                };
                if worker_id >= config.worker_count || !active_workers[worker_id] || seen[worker_id]
                {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
                seen[worker_id] = true;
                match message {
                    WorkerMessageCore::Failed(failure) => {
                        return Err(AsyncFlatScoredRolloutErrorV1::WorkerFailed {
                            worker_id: failure.worker_id,
                            logical_lane_id: failure.logical_lane_id,
                            episode_id: failure.episode_id,
                            phase: failure.phase,
                        });
                    }
                    WorkerMessageCore::Done { worker_id } => {
                        done_this_round[worker_id] = true;
                    }
                    WorkerMessageCore::Round(mut round) => {
                        if (round.decisions.is_empty() && round.terminals.is_empty())
                            || !round.reply.actions.is_empty()
                            || !round.reply.terminal_acks.is_empty()
                            || worker_rounds[worker_id].is_some()
                        {
                            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                        }
                        if round.decisions.iter().any(|decision| {
                            decision.worker_id != worker_id
                                || decision.logical_lane_id >= logical_lane_count
                                || decision.logical_lane_id / config.sessions_per_worker
                                    != worker_id
                        }) || round.terminals.iter().any(|terminal| {
                            terminal.worker_id != worker_id
                                || terminal.logical_lane_id >= logical_lane_count
                                || terminal.logical_lane_id / config.sessions_per_worker
                                    != worker_id
                        }) {
                            return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                        }
                        round_decisions.append(&mut round.decisions);
                        round_terminals.append(&mut round.terminals);
                        worker_rounds[worker_id] = Some(round);
                    }
                }
            }
            if active_workers
                .iter()
                .enumerate()
                .any(|(worker_id, active)| *active && !seen[worker_id])
            {
                return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
            }
            let service_started = config.measure_broker_service_time.then(Instant::now);

            round_decisions.sort_unstable_by_key(stable_decision_key);
            round_terminals.sort_unstable_by_key(|terminal| {
                (terminal.terminal.episode_id, terminal.logical_lane_id)
            });
            let round_contract = round_decisions
                .first()
                .map(|decision| F::packet_contract(&decision.packet));
            for decision in &round_decisions {
                if F::packet_contract(&decision.packet) != round_contract.expect("nonempty round")
                    || !F::expected_matches_binding(
                        decision.expected,
                        F::packet_decision(&decision.packet),
                    )
                {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
            }

            round_action_offsets.clear();
            round_action_offsets.push(0);
            for decision in &round_decisions {
                let next = round_action_offsets
                    .last()
                    .copied()
                    .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?
                    .checked_add(
                        usize::try_from(F::packet_action_count(&decision.packet))
                            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
                    )
                    .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
                round_action_offsets.push(next);
            }
            let total_actions = round_action_offsets.last().copied().unwrap_or(0);
            round_logits.clear();
            round_logits.resize(total_actions, f32::from_bits(0x7fc0_dead));
            round_values.clear();
            round_values.resize(round_decisions.len(), f32::from_bits(0x7fc0_dead));

            if let Some(contract) = round_contract {
                for (chunk_index, chunk_start) in (0..round_decisions.len())
                    .step_by(config.broker_batch_target)
                    .enumerate()
                {
                    if Instant::now() >= deadline {
                        return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded);
                    }
                    let chunk_end =
                        (chunk_start + config.broker_batch_target).min(round_decisions.len());
                    let logit_start = round_action_offsets[chunk_start];
                    let logit_end = round_action_offsets[chunk_end];
                    chunk_action_offsets.clear();
                    chunk_action_offsets.extend(
                        round_action_offsets[chunk_start..=chunk_end]
                            .iter()
                            .map(|offset| offset - logit_start),
                    );
                    let batch_index = metrics.scorer_batch_count;
                    let score_result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            scorer.score_batch_core(
                                contract,
                                &round_decisions[chunk_start..chunk_end],
                                &chunk_action_offsets,
                                &mut round_logits[logit_start..logit_end],
                                &mut round_values[chunk_start..chunk_end],
                            )
                        }));
                    match score_result {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => {
                            return Err(AsyncFlatScoredRolloutErrorV1::ScorerFailed {
                                batch_index,
                                code: error.code,
                            });
                        }
                        Err(_) => {
                            return Err(AsyncFlatScoredRolloutErrorV1::ScorerPanicked {
                                batch_index,
                            });
                        }
                    }
                    for (index, value) in round_logits[logit_start..logit_end].iter().enumerate() {
                        if !value.is_finite() {
                            return Err(AsyncFlatScoredRolloutErrorV1::ScorerOutputNonFinite {
                                batch_index,
                                output_index: index,
                                is_value: false,
                                bits: value.to_bits(),
                            });
                        }
                    }
                    for (index, value) in round_values[chunk_start..chunk_end].iter().enumerate() {
                        if !value.is_finite() {
                            return Err(AsyncFlatScoredRolloutErrorV1::ScorerOutputNonFinite {
                                batch_index,
                                output_index: index,
                                is_value: true,
                                bits: value.to_bits(),
                            });
                        }
                    }
                    let width = chunk_end - chunk_start;
                    checked_add(&mut metrics.scorer_batch_count, 1)?;
                    checked_add(
                        &mut metrics.scored_decision_count,
                        u64::try_from(width)
                            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
                    )?;
                    checked_add(
                        &mut metrics.scored_action_logit_count,
                        u64::try_from(logit_end - logit_start)
                            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
                    )?;
                    checked_add(
                        &mut metrics.batch_width_sum,
                        u64::try_from(width)
                            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
                    )?;
                    metrics.max_batch_width = metrics.max_batch_width.max(
                        u32::try_from(width)
                            .map_err(|_| AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?,
                    );
                    if width == config.broker_batch_target {
                        checked_add(&mut metrics.full_target_batch_count, 1)?;
                    } else {
                        checked_add(&mut metrics.short_batch_count, 1)?;
                    }
                    digest.update([0x42]);
                    digest.update((chunk_index as u64).to_le_bytes());
                    digest.update((width as u64).to_le_bytes());
                }
            }
            if Instant::now() >= deadline {
                return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded);
            }

            digest.update([0x52]);
            digest.update(round_index.to_le_bytes());
            digest.update((round_decisions.len() as u64).to_le_bytes());
            if O::OBSERVES_TRAJECTORY {
                let samples = round_samples
                    .as_mut()
                    .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
                samples.clear();
                for (decision_index, decision) in round_decisions.iter().enumerate() {
                    let logit_start = round_action_offsets[decision_index];
                    let logit_end = round_action_offsets[decision_index + 1];
                    let sample = sample_validated_round_decision_v1(
                        &mut broker_episodes,
                        &mut sampler,
                        execution_schedule,
                        config.learner_policy_seed,
                        decision,
                        &round_logits[logit_start..logit_end],
                        round_values[decision_index],
                    )?;
                    record_validated_round_sample_v1(&mut digest, decision, sample);
                    samples.push(sample);
                }
                if samples.len() != round_decisions.len() {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
                for (decision_index, (decision, sample)) in
                    round_decisions.drain(..).zip(samples.drain(..)).enumerate()
                {
                    let logit_start = round_action_offsets[decision_index];
                    let logit_end = round_action_offsets[decision_index + 1];
                    if let Err(interruption) = observe_selected_core::<F, O>(
                        &mut observer,
                        FlatScoredSelectedEventCore {
                            expected: decision.expected,
                            binding: F::packet_binding(&decision.packet),
                            learner_ordinal: sample.learner_ordinal,
                            action_seed: sample.action_seed,
                            selected_index: sample.selected_index,
                            raw_action_logits: &round_logits[logit_start..logit_end],
                            predicted_value_bits: sample.predicted_value.0,
                            decision: F::packet_view(&decision.packet),
                        },
                    ) {
                        observer_interruption = Some(interruption);
                        return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                    }
                    ensure_before_deadline_v1(deadline)?;
                    stage_validated_action_reply_v1(&mut worker_rounds, decision, sample)?;
                    checked_add(&mut metrics.sampled_action_count, 1)?;
                }
            } else {
                if round_samples.is_some() {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
                for (decision_index, decision) in round_decisions.drain(..).enumerate() {
                    let logit_start = round_action_offsets[decision_index];
                    let logit_end = round_action_offsets[decision_index + 1];
                    let sample = sample_validated_round_decision_v1(
                        &mut broker_episodes,
                        &mut sampler,
                        execution_schedule,
                        config.learner_policy_seed,
                        &decision,
                        &round_logits[logit_start..logit_end],
                        round_values[decision_index],
                    )?;
                    record_validated_round_sample_v1(&mut digest, &decision, sample);
                    stage_validated_action_reply_v1(&mut worker_rounds, decision, sample)?;
                    checked_add(&mut metrics.sampled_action_count, 1)?;
                }
            }

            digest.update((round_terminals.len() as u64).to_le_bytes());
            for terminal in round_terminals.drain(..) {
                if episodes.len() == episode_count_usize {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
                digest.update((terminal.logical_lane_id as u64).to_le_bytes());
                digest.update(terminal.terminal.episode_id.to_le_bytes());
                let episode = broker_episodes[terminal.logical_lane_id].finish(
                    terminal.terminal,
                    terminal.learner_action_count,
                    terminal.learner_trace_hash,
                )?;
                if O::OBSERVES_TRAJECTORY {
                    if let Err(interruption) = observe_terminal_core::<F, O>(
                        &mut observer,
                        FlatScoredTerminalEventV1 {
                            terminal: episode.terminal,
                            learner_action_count: episode.learner_action_count,
                            learner_trace_hash: episode.learner_trace_hash,
                            native_full_trajectory_receipt: terminal.native_full_trajectory_receipt,
                        },
                    ) {
                        observer_interruption = Some(interruption);
                        return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                    }
                    ensure_before_deadline_v1(deadline)?;
                }
                episodes.push(episode);
                worker_rounds[terminal.worker_id]
                    .as_mut()
                    .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?
                    .reply
                    .terminal_acks
                    .push(terminal.logical_lane_id);
                checked_add(&mut metrics.terminal_notification_count, 1)?;
            }

            // No worker receives an action until every scorer chunk, output,
            // sampler call, terminal binding, and reply has validated. Workers
            // then wait on one shared release epoch, so a later send failure
            // cannot let an earlier recipient consume a partial round.
            let release_epoch = round_index
                .checked_add(1)
                .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
            for worker_id in 0..config.worker_count {
                if !active_workers[worker_id] || done_this_round[worker_id] {
                    continue;
                }
                let round = worker_rounds[worker_id]
                    .take()
                    .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
                if round.reply.actions.is_empty() && round.reply.terminal_acks.is_empty() {
                    return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation);
                }
                ensure_before_deadline_v1(deadline)?;
                let control = WorkerControlCore::Continue {
                    release_epoch,
                    round,
                };
                #[cfg(test)]
                let send_result = send_worker_control_v1(
                    &control_txs[worker_id],
                    worker_id,
                    control,
                    &test_instrumentation,
                );
                #[cfg(not(test))]
                let send_result = control_txs[worker_id].send(control);
                send_result.map_err(|_| protocol_or_deadline_error_v1(deadline))?;
                ensure_before_deadline_v1(deadline)?;
            }
            ensure_before_deadline_v1(deadline)?;
            released_epoch.store(release_epoch, Ordering::Release);
            for worker_id in 0..config.worker_count {
                if done_this_round[worker_id] {
                    active_workers[worker_id] = false;
                }
            }
            if let Some(service_started) = service_started {
                metrics.broker_service_ns = metrics.broker_service_ns.saturating_add(
                    u64::try_from(service_started.elapsed().as_nanos()).unwrap_or(u64::MAX),
                );
            }
        }
        Ok(())
    })();

    // Disconnect the request side before joining. Every worker has at most one
    // outstanding request, so this also releases any sender if the broker
    // stopped draining on an error or deadline.
    drop(message_rx);
    if broker_result.is_err() {
        cancel.store(true, Ordering::Release);
        for control in &control_txs {
            let _ = control.send(WorkerControlCore::Cancel);
        }
    }
    let join_result = join_every_worker(&mut handles);
    if let Some(interruption) = observer_interruption {
        return Err(interruption.into_run_error());
    }
    broker_result.map_err(AsyncFlatScoredObservedRunErrorV1::Rollout)?;
    join_result.map_err(AsyncFlatScoredObservedRunErrorV1::Rollout)?;
    if Instant::now() >= deadline {
        return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded.into());
    }
    #[cfg(test)]
    {
        test_instrumentation
            .entered_final_reduction
            .store(true, Ordering::SeqCst);
        thread::sleep(std::time::Duration::from_millis(
            test_instrumentation
                .delay_final_reduction_ms
                .load(Ordering::SeqCst),
        ));
    }

    episodes.sort_unstable_by_key(|episode| episode.terminal.episode_id);
    if episodes.len() != episode_count_usize
        || episodes.iter().enumerate().any(|(index, episode)| {
            episode.terminal.episode_id != config.first_episode_id + index as u64
        })
    {
        return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
    }
    let policy_step_count =
        checked_episode_sum(&episodes, |episode| episode.terminal.policy_step_count)?;
    let physical_decision_count = checked_episode_sum(&episodes, |episode| {
        episode.terminal.physical_decision_count
    })?;
    let episode_learner_actions =
        checked_episode_sum(&episodes, |episode| episode.learner_action_count)?;
    if metrics.scored_decision_count != metrics.sampled_action_count
        || metrics.scored_decision_count != episode_learner_actions
        || metrics.batch_width_sum != metrics.scored_decision_count
        || metrics.terminal_notification_count != config.episode_count
        || metrics.max_batch_width as usize > config.broker_batch_target
        || metrics.scorer_batch_count
            != metrics
                .full_target_batch_count
                .checked_add(metrics.short_batch_count)
                .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?
    {
        return Err(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation.into());
    }
    metrics.batch_membership_digest = digest.finalize();
    if Instant::now() >= deadline {
        return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded.into());
    }
    let observed_output =
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| observer.finish_core())) {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => {
                return Err(AsyncFlatScoredObservedRunErrorV1::ObserverFailed {
                    phase: FlatScoredObserverPhaseV1::Finish,
                    error,
                });
            }
            Err(_) => {
                return Err(AsyncFlatScoredObservedRunErrorV1::ObserverPanicked {
                    phase: FlatScoredObserverPhaseV1::Finish,
                });
            }
        };
    if Instant::now() >= deadline {
        return Err(AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded.into());
    }
    metrics.total_elapsed_ns = u64::try_from(api_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
    let result = AsyncFlatScoredRolloutResultV1 {
        episodes,
        policy_step_count,
        physical_decision_count,
        metrics,
    };
    Ok((result, observed_output))
}

fn join_every_worker(
    handles: &mut [Option<JoinHandle<()>>],
) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
    let mut first_panicked = None;
    for (worker_id, handle) in handles.iter_mut().enumerate() {
        if handle.take().is_some_and(|handle| handle.join().is_err()) && first_panicked.is_none() {
            first_panicked = Some(worker_id);
        }
    }
    match first_panicked {
        Some(worker_id) => Err(AsyncFlatScoredRolloutErrorV1::WorkerPanicked { worker_id }),
        None => Ok(()),
    }
}

fn stable_decision_key<F: FlatScoredFamilyCore>(
    decision: &RoundDecisionCore<F>,
) -> (u64, u64, u64, u64, u32, u32, u8, u8, u32, usize) {
    let expected = decision.expected;
    (
        expected.episode_id,
        expected.step,
        expected.environment_revision,
        expected.physical_decision_id,
        expected.substep_index,
        expected.substep_count,
        player_seat_code(expected.acting_player),
        decision_kind_code(expected.decision_kind),
        expected.legal_action_count,
        decision.logical_lane_id,
    )
}

fn expected_matches_binding(expected: FastActorDecisionV1, decision: FlatDecisionV1) -> bool {
    let binding = decision.binding.action_binding;
    binding.episode_id == expected.episode_id
        && binding.environment_revision == expected.environment_revision
        && binding.bound_policy_step_count == expected.step
        && binding.physical_decision_id == expected.physical_decision_id
        && binding.substep_index == expected.substep_index
        && binding.substep_count == expected.substep_count
        && binding.legal_action_count == expected.legal_action_count
        && binding.acting_player == player_seat_code(expected.acting_player)
        && binding.decision_kind == decision_kind_code(expected.decision_kind)
}

fn checked_add(target: &mut u64, value: u64) -> Result<(), AsyncFlatScoredRolloutErrorV1> {
    *target = target
        .checked_add(value)
        .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)?;
    Ok(())
}

fn checked_episode_sum(
    episodes: &[AsyncRolloutEpisodeV1],
    value: impl Fn(&AsyncRolloutEpisodeV1) -> u64,
) -> Result<u64, AsyncFlatScoredRolloutErrorV1> {
    episodes.iter().try_fold(0u64, |total, episode| {
        total
            .checked_add(value(episode))
            .ok_or(AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation)
    })
}

fn compact_terminal(terminal: &RlSessionTerminalV1) -> AsyncRolloutTerminalV1 {
    AsyncRolloutTerminalV1 {
        episode_id: terminal.episode_id,
        terminal_outcome: terminal.terminal_outcome,
        terminal_classification: terminal.terminal_classification,
        terminal_code: terminal.terminal_code,
        winner: terminal.winner,
        terminal_reward: terminal.terminal_reward,
        policy_step_count: terminal.policy_step_count,
        physical_decision_count: terminal.physical_decision_count,
    }
}

fn uniform_index(rng: &mut SplitMix64, legal_action_count: u32) -> u32 {
    debug_assert!(legal_action_count > 0);
    let bound = u64::from(legal_action_count);
    let threshold = bound.wrapping_neg() % bound;
    loop {
        let sample = rng.next_u64();
        if sample >= threshold {
            return (sample % bound) as u32;
        }
    }
}

fn decision_kind_code(kind: FastActorDecisionKindV1) -> u8 {
    match kind {
        FastActorDecisionKindV1::Surface => 0,
        FastActorDecisionKindV1::AttackerInclusion => 1,
        FastActorDecisionKindV1::BlockerInclusion => 2,
    }
}

fn player_seat_code(seat: PlayerSeatV1) -> u8 {
    match seat {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}

pub(crate) fn initial_learner_trace_hash_v1(episode_id: u64) -> u64 {
    hash_bytes(FNV1A64_OFFSET, &episode_id.to_le_bytes())
}

pub(crate) fn record_learner_trace_v1(
    mut trace_hash: u64,
    decision: FastActorDecisionV1,
    selected_index: u32,
) -> u64 {
    trace_hash = hash_bytes(trace_hash, &decision.step.to_le_bytes());
    trace_hash = hash_bytes(trace_hash, &decision.physical_decision_id.to_le_bytes());
    trace_hash = hash_bytes(trace_hash, &decision.substep_index.to_le_bytes());
    trace_hash = hash_bytes(trace_hash, &decision.substep_count.to_le_bytes());
    trace_hash = hash_bytes(trace_hash, &[decision_kind_code(decision.decision_kind)]);
    trace_hash = hash_bytes(trace_hash, &decision.legal_action_count.to_le_bytes());
    hash_bytes(trace_hash, &selected_index.to_le_bytes())
}

fn hash_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(FNV1A64_PRIME);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fast_sampler::splitmix64_first;
    use crate::native_opponent_sampler_v1::UNIFORM_INDEX_MODULO_U64_IDENTITY_V1;
    use crate::native_trainer_schedule_v1::{
        derive_native_trainer_opponent_action_seed_v1, NATIVE_TRAINER_SCHEDULE_CONTRACT_V1,
        NATIVE_TRAINER_SCHEDULE_VERSION_V1, PYTHON_REFERENCE_SEED_VERSION_V1,
    };
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    use sha2::{Digest, Sha256};
    use std::collections::BTreeSet;
    use std::time::Duration;

    use super::acquire_async_flat_scored_test_guard_v1;
    const TEST_LEARNER_POLICY_SEED: u64 = 83_501;

    #[test]
    fn data_free_coordination_lock_recovers_after_a_panicking_holder() {
        let lock = Arc::new(std::sync::Mutex::new(()));
        let panicking_lock = Arc::clone(&lock);
        let panicked = std::thread::spawn(move || {
            let _guard = panicking_lock.lock().unwrap();
            panic!("intentional coordination-lock poison");
        })
        .join();
        assert!(panicked.is_err());
        assert!(lock.is_poisoned());

        let guard = acquire_data_free_coordination_lock_v1(&lock);
        assert!(!lock.is_poisoned());
        drop(guard);
        assert!(lock.try_lock().is_ok());
    }

    #[derive(Default)]
    struct ZeroScorer {
        calls: u64,
        decisions: u64,
        logits: u64,
    }

    #[test]
    fn v3_search_is_rejected_before_frozen_trajectory_workers_spawn() {
        use crate::kernel_native_search_opponent_v1::{
            KernelNativeSearchAuthorityV1, KernelNativeSearchTierV1,
            KERNEL_NATIVE_SEARCH_AUTHORIZED_SEEDS_V1,
        };
        let authority = KernelNativeSearchAuthorityV1::current_v3(
            KernelNativeSearchTierV1::T512,
            KERNEL_NATIVE_SEARCH_AUTHORIZED_SEEDS_V1[0],
            crate::state::DIAGNOSTIC_STATE_HASH_ALGORITHM,
        )
        .unwrap();
        let search = Arc::new(KernelNativeSearchOpponentV1::new(authority).unwrap());
        let mut scorer = ZeroScorer::default();
        let result =
            run_async_flat_scored_rollout_core_with_population_v1::<FlatScoredFamilyV1, _, _>(
                config(1, 1, 1, 1),
                FlatScoredExecutionScheduleV1::Legacy,
                None,
                None,
                None,
                Some(search),
                &mut FlatBatchScorerAdapterV1(&mut scorer),
                FlatScoredTrajectoryObserverAdapterV1(NoopFlatScoredTrajectoryObserverV1),
            );
        assert!(matches!(
            result,
            Err(AsyncFlatScoredObservedRunErrorV1::Rollout(
                AsyncFlatScoredRolloutErrorV1::UnsupportedSearchTrajectoryContract
            ))
        ));
        assert_eq!(scorer.calls, 0);
    }

    impl FlatBatchScorerV1 for ZeroScorer {
        fn score_batch_v1(
            &mut self,
            batch: &FlatScoringBatchViewV1<'_>,
            action_logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            assert_eq!(values.len(), batch.decision_count());
            assert_eq!(action_logits.len(), batch.total_action_count());
            assert_eq!(batch.action_offsets().first(), Some(&0));
            assert_eq!(batch.action_offsets().last(), Some(&action_logits.len()));
            for decision_index in 0..batch.decision_count() {
                let decision = batch.decision(decision_index).unwrap();
                let start = batch.action_offsets()[decision_index];
                let end = batch.action_offsets()[decision_index + 1];
                assert_eq!(end - start, decision.actions().len());
                for reference in decision.action_refs() {
                    let object = &decision.objects()[reference.model_object_index as usize];
                    assert_eq!(object.card_token, u32::from(reference.card_token));
                }
            }
            action_logits.fill(0.0);
            values.fill(0.0);
            self.calls += 1;
            self.decisions += batch.decision_count() as u64;
            self.logits += action_logits.len() as u64;
            Ok(())
        }
    }

    #[derive(Default)]
    struct ContentSensitiveScorer {
        distinct_payloads: BTreeSet<String>,
        saw_nonuniform_multi_action: bool,
    }

    impl FlatBatchScorerV1 for ContentSensitiveScorer {
        fn score_batch_v1(
            &mut self,
            batch: &FlatScoringBatchViewV1<'_>,
            action_logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            assert_eq!(values.len(), batch.decision_count());
            assert_eq!(action_logits.len(), batch.total_action_count());
            for (decision_index, value) in values.iter_mut().enumerate() {
                let decision = batch.decision(decision_index).unwrap();
                let start = batch.action_offsets()[decision_index];
                let end = batch.action_offsets()[decision_index + 1];
                assert_eq!(end - start, decision.actions().len());
                let payload =
                    test_content_sensitive_logits(decision, &mut action_logits[start..end]);
                *value = test_content_sensitive_value(&payload);
                self.saw_nonuniform_multi_action |= action_logits[start..end]
                    .first()
                    .is_some_and(|first| action_logits[start + 1..end].iter().any(|x| x != first));
                self.distinct_payloads.insert(payload);
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct ValueSwappingScorer {
        inner: ContentSensitiveScorer,
        swapped: bool,
    }

    impl FlatBatchScorerV1 for ValueSwappingScorer {
        fn score_batch_v1(
            &mut self,
            batch: &FlatScoringBatchViewV1<'_>,
            action_logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            self.inner.score_batch_v1(batch, action_logits, values)?;
            if !self.swapped {
                'pairs: for left in 0..values.len() {
                    for right in left + 1..values.len() {
                        if values[left].to_bits() != values[right].to_bits() {
                            values.swap(left, right);
                            self.swapped = true;
                            break 'pairs;
                        }
                    }
                }
            }
            Ok(())
        }
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestObservedSelectedEventV1 {
        expected: FastActorDecisionV1,
        binding: FlatDecisionBindingV1,
        learner_ordinal: u64,
        action_seed: u64,
        selected_index: u32,
        raw_action_logit_bits: Vec<u32>,
        predicted_value_bits: u32,
        safe_packet_payload: String,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    // Boxing would change construction sites in determinism-adjacent code; accepted.
    #[allow(clippy::large_enum_variant)]
    enum TestObservedTrajectoryEventV1 {
        Selected(Box<TestObservedSelectedEventV1>),
        Terminal(FlatScoredTerminalEventV1),
    }

    impl TestObservedTrajectoryEventV1 {
        fn canonical_key(&self) -> (u64, u8, u64) {
            match self {
                Self::Selected(event) => (event.expected.episode_id, 0, event.learner_ordinal),
                Self::Terminal(event) => (event.terminal.episode_id, 1, event.learner_action_count),
            }
        }
    }

    #[derive(Default)]
    struct CanonicalTestTrajectoryObserverV1 {
        staged: Vec<TestObservedTrajectoryEventV1>,
    }

    impl FlatScoredTrajectoryObserverV1 for CanonicalTestTrajectoryObserverV1 {
        type Error = std::convert::Infallible;
        type Output = Vec<TestObservedTrajectoryEventV1>;

        fn observe_selected_v1(
            &mut self,
            event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            assert!(expected_matches_binding(
                event.expected,
                FlatDecisionV1 {
                    binding: event.binding,
                    ..FlatDecisionV1::default()
                }
            ));
            assert_eq!(
                event.action_seed,
                derive_async_flat_scored_action_seed_v1(
                    TEST_LEARNER_POLICY_SEED,
                    event.expected.episode_id,
                    event.learner_ordinal,
                )
            );
            assert!(event.selected_index < event.expected.legal_action_count);
            assert_eq!(
                event.raw_action_logits.len(),
                usize::try_from(event.expected.legal_action_count).unwrap()
            );
            let mut expected_logits = vec![0.0; event.raw_action_logits.len()];
            let safe_packet_payload =
                test_content_sensitive_logits(event.decision, &mut expected_logits);
            let raw_action_logit_bits = event
                .raw_action_logits
                .iter()
                .copied()
                .map(f32::to_bits)
                .collect::<Vec<_>>();
            assert_eq!(
                raw_action_logit_bits,
                expected_logits
                    .iter()
                    .copied()
                    .map(f32::to_bits)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                event.predicted_value_bits,
                test_content_sensitive_value(&safe_packet_payload).to_bits()
            );
            self.staged
                .push(TestObservedTrajectoryEventV1::Selected(Box::new(
                    TestObservedSelectedEventV1 {
                        expected: event.expected,
                        binding: event.binding,
                        learner_ordinal: event.learner_ordinal,
                        action_seed: event.action_seed,
                        selected_index: event.selected_index,
                        raw_action_logit_bits,
                        predicted_value_bits: event.predicted_value_bits,
                        safe_packet_payload,
                    },
                )));
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            self.staged
                .push(TestObservedTrajectoryEventV1::Terminal(event));
            Ok(())
        }

        fn finish_v1(mut self) -> Result<Self::Output, Self::Error> {
            self.staged
                .sort_unstable_by_key(TestObservedTrajectoryEventV1::canonical_key);
            Ok(self.staged)
        }
    }

    struct FailingFirstSelectedObserverV1 {
        callback_count: Arc<AtomicU64>,
        finished: Arc<AtomicBool>,
    }

    impl FlatScoredTrajectoryObserverV1 for FailingFirstSelectedObserverV1 {
        type Error = u32;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            self.callback_count.fetch_add(1, Ordering::SeqCst);
            Err(91)
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            panic!("terminal must not precede the first selected event")
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            self.finished.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct PanickingFirstSelectedObserverV1 {
        callback_count: Arc<AtomicU64>,
        finished: Arc<AtomicBool>,
    }

    impl FlatScoredTrajectoryObserverV1 for PanickingFirstSelectedObserverV1 {
        type Error = std::convert::Infallible;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            self.callback_count.fetch_add(1, Ordering::SeqCst);
            panic!("intentional trajectory observer panic")
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            panic!("terminal must not precede the first selected event")
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            self.finished.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct SlowFirstSelectedObserverV1 {
        callback_count: Arc<AtomicU64>,
        finished: Arc<AtomicBool>,
        delay: Duration,
    }

    impl FlatScoredTrajectoryObserverV1 for SlowFirstSelectedObserverV1 {
        type Error = std::convert::Infallible;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            self.callback_count.fetch_add(1, Ordering::SeqCst);
            thread::sleep(self.delay);
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            panic!("terminal must not precede the first selected event")
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            self.finished.store(true, Ordering::SeqCst);
            Ok(())
        }
    }

    struct ErroringTerminalObserverV1;

    impl FlatScoredTrajectoryObserverV1 for ErroringTerminalObserverV1 {
        type Error = u32;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            Err(92)
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            Ok(())
        }
    }

    struct PanickingTerminalObserverV1;

    impl FlatScoredTrajectoryObserverV1 for PanickingTerminalObserverV1 {
        type Error = std::convert::Infallible;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            panic!("intentional terminal observer panic")
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            Ok(())
        }
    }

    struct ErroringFinishObserverV1;

    impl FlatScoredTrajectoryObserverV1 for ErroringFinishObserverV1 {
        type Error = u32;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            Err(93)
        }
    }

    struct PanickingFinishObserverV1;

    impl FlatScoredTrajectoryObserverV1 for PanickingFinishObserverV1 {
        type Error = std::convert::Infallible;
        type Output = ();

        fn observe_selected_v1(
            &mut self,
            _event: FlatScoredSelectedEventV1<'_>,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn observe_terminal_v1(
            &mut self,
            _event: FlatScoredTerminalEventV1,
        ) -> Result<(), Self::Error> {
            Ok(())
        }

        fn finish_v1(self) -> Result<Self::Output, Self::Error> {
            panic!("intentional trajectory observer finish panic")
        }
    }

    fn capture_async_action_events<T>(
        run: impl FnOnce() -> T,
    ) -> (T, Vec<TestScoredActionEventV1>) {
        let instrumentation = current_test_run_instrumentation_v1();
        instrumentation
            .action_events
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clear();
        instrumentation
            .capture_action_events
            .store(true, Ordering::SeqCst);
        let result = run();
        instrumentation
            .capture_action_events
            .store(false, Ordering::SeqCst);
        let mut events = std::mem::take(
            &mut *instrumentation
                .action_events
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        );
        events.sort_unstable_by_key(|event| (event.expected.episode_id, event.learner_ordinal));
        (result, events)
    }

    fn first_action_event_mismatch(
        expected: &[TestScoredActionEventV1],
        actual: &[TestScoredActionEventV1],
    ) -> Option<usize> {
        expected
            .iter()
            .zip(actual)
            .position(|(expected, actual)| expected != actual)
            .or_else(|| (expected.len() != actual.len()).then(|| expected.len().min(actual.len())))
    }

    struct SynchronousReferenceV1 {
        episodes: Vec<AsyncRolloutEpisodeV1>,
        events: Vec<TestScoredActionEventV1>,
        policy_step_count: u64,
        physical_decision_count: u64,
        scored_action_logit_count: u64,
    }

    fn synchronous_content_sensitive_reference(
        config: &AsyncRolloutConfigV2,
    ) -> SynchronousReferenceV1 {
        let end_episode_id = config
            .first_episode_id
            .checked_add(config.episode_count)
            .unwrap();
        let mut episodes = Vec::new();
        let mut events = Vec::new();
        let mut encoder = FlatDecisionEncoderV1::default();
        let mut packet = OwnedFlatScoringDecisionV1::default();
        let mut sampler = FastCategoricalScratch::default();
        let mut logits = Vec::new();
        let mut scored_action_logit_count = 0u64;

        for episode_id in config.first_episode_id..end_episode_id {
            let mut session = FastActorSessionV1::reset_with_decks_and_limits(
                episode_id,
                derive_env_seed(config.environment_seed, episode_id),
                config.max_physical_decisions,
                config.max_policy_steps,
                config.deck_ids.clone(),
            )
            .unwrap();
            let mut response = session.current_response();
            let mut opponent_policy =
                SplitMix64::seed(derive_policy_seed(config.opponent_policy_seed, episode_id));
            let mut learner_ordinal = 0u64;
            let mut learner_trace_hash = initial_learner_trace_hash_v1(episode_id);

            loop {
                match response {
                    FastActorResponseV1::Terminal(terminal) => {
                        episodes.push(AsyncRolloutEpisodeV1 {
                            terminal: compact_terminal(&terminal),
                            learner_action_count: learner_ordinal,
                            learner_trace_hash,
                        });
                        break;
                    }
                    FastActorResponseV1::Decision(expected)
                        if expected.acting_player == config.learner_seat =>
                    {
                        let validated_packet =
                            encode_packet(&session, expected, &mut encoder, packet).unwrap();
                        let width = usize::try_from(expected.legal_action_count).unwrap();
                        logits.resize(width, 0.0);
                        let payload = test_content_sensitive_logits(
                            validated_packet.scorer_view(),
                            &mut logits,
                        );
                        let action_seed = derive_async_flat_scored_action_seed_v1(
                            config.learner_policy_seed,
                            episode_id,
                            learner_ordinal,
                        );
                        let selected_index =
                            u32::try_from(sampler.sample(&logits, action_seed).unwrap()).unwrap();
                        events.push(TestScoredActionEventV1 {
                            expected,
                            learner_ordinal,
                            scorer_value_bits: test_content_sensitive_value(&payload).to_bits(),
                            safe_packet_payload: payload,
                            selected_index,
                        });
                        learner_trace_hash =
                            record_learner_trace_v1(learner_trace_hash, expected, selected_index);
                        learner_ordinal = learner_ordinal.checked_add(1).unwrap();
                        scored_action_logit_count = scored_action_logit_count
                            .checked_add(u64::from(expected.legal_action_count))
                            .unwrap();
                        response = session
                            .consume_current_flat_action_slice_v1(
                                validated_packet.decision().binding.action_binding,
                                selected_index,
                            )
                            .unwrap();
                        packet = validated_packet.into_inner();
                    }
                    FastActorResponseV1::Decision(decision) => {
                        let selected_index =
                            uniform_index(&mut opponent_policy, decision.legal_action_count);
                        response = session
                            .step(decision.episode_id, decision.step, selected_index)
                            .unwrap();
                    }
                }
            }
        }
        let policy_step_count = episodes
            .iter()
            .map(|episode| episode.terminal.policy_step_count)
            .sum();
        let physical_decision_count = episodes
            .iter()
            .map(|episode| episode.terminal.physical_decision_count)
            .sum();
        SynchronousReferenceV1 {
            episodes,
            events,
            policy_step_count,
            physical_decision_count,
            scored_action_logit_count,
        }
    }

    fn config(
        worker_count: usize,
        sessions_per_worker: usize,
        broker_batch_target: usize,
        episode_count: u64,
    ) -> AsyncRolloutConfigV2 {
        AsyncRolloutConfigV2 {
            deck_ids: ["Rally".to_string(), "Rally".to_string()],
            learner_seat: PlayerSeatV1::P0,
            environment_seed: 81_501,
            opponent_policy_seed: 82_501,
            learner_policy_seed: TEST_LEARNER_POLICY_SEED,
            max_physical_decisions: 5_000,
            max_policy_steps: 640_000,
            worker_count,
            sessions_per_worker,
            broker_batch_target,
            first_episode_id: 0,
            episode_count,
            scheduler_timeout: Duration::from_secs(60),
            measure_broker_service_time: false,
            starting_player: None,
        }
    }

    fn minimal_valid_packet() -> OwnedFlatScoringDecisionV1 {
        let card_db_hash = 0x5ca1_ab1e_u64;
        let contract = expected_scorer_contract(card_db_hash);
        let action_binding = crate::rl_session::FlatActionDecisionBindingV1 {
            slice_version: contract.action_slice_version,
            ref_role_mapping_version: contract.action_ref_role_mapping_version,
            card_token_mapping_version: contract.card_token_mapping_version,
            candidate_commitment_version: contract.candidate_commitment_version,
            card_db_hash,
            legal_action_count: 1,
            ..Default::default()
        };
        OwnedFlatScoringDecisionV1 {
            decision: FlatDecisionV1 {
                binding: crate::flat_policy_v1::FlatDecisionBindingV1 {
                    action_binding,
                    typed_layout_version: contract.typed_layout_version,
                    feature_inventory_version: contract.feature_inventory_version,
                    enum_mapping_version: contract.enum_mapping_version,
                    object_group_mapping_version: contract.object_group_mapping_version,
                    relation_role_mapping_version: contract.relation_role_mapping_version,
                    context_subrole_mapping_version: contract.context_subrole_mapping_version,
                    action_ref_projection_role_mapping_version: contract
                        .action_ref_projection_role_mapping_version,
                    contract_digests: contract.contract_digests,
                },
                active_object_count: 1,
                active_action_count: 1,
                active_action_ref_count: 1,
                ..Default::default()
            },
            objects: vec![FlatObjectCoreV1 {
                card_token: 1,
                ..Default::default()
            }],
            actions: vec![FlatScorerActionCoreV1 {
                ref_start: 0,
                ref_len: 1,
                ..Default::default()
            }],
            scorer_action_refs: vec![FlatScorerActionRefV1 {
                action_index: 0,
                projection_role_id: 0,
                card_token: 1,
                model_object_index: 0,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    #[test]
    fn scorer_manifest_and_nested_packet_validation_are_fail_closed() {
        assert_eq!(
            FLAT_SCORER_VISIBLE_MANIFEST_V1
                .split(',')
                .collect::<Vec<_>>(),
            [
                "globals",
                "objects",
                "relations",
                "object_subtypes",
                "ability_uses",
                "goads",
                "completed_dungeons",
                "effect_subtype_changes",
                "context_path_elements",
                "actions",
                "action_refs",
            ]
        );
        let packet = minimal_valid_packet();
        assert_eq!(
            packet.scorer_contract().scorer_visible_manifest,
            FLAT_SCORER_VISIBLE_MANIFEST_V1
        );
        validate_packet(&packet).unwrap();

        let mut bad_role = minimal_valid_packet();
        bad_role.scorer_action_refs[0].projection_role_id = 7;
        assert!(validate_packet(&bad_role).is_err());
        bad_role.scorer_action_refs[0].projection_role_id = u8::MAX;
        assert!(validate_packet(&bad_role).is_err());

        let mut child = minimal_valid_packet();
        child.objects[0].subtype_count = 1;
        child.object_subtypes.push(FlatObjectSubtypeV1 {
            object_index: 0,
            order: 0,
            subtype_id: 7,
        });
        child.decision.active_object_subtype_count = 1;
        validate_packet(&child).unwrap();
        child.object_subtypes[0].order = 1;
        assert!(validate_packet(&child).is_err());
        child.object_subtypes[0].order = 0;
        child.objects[0].subtype_count = 0;
        assert!(validate_packet(&child).is_err());

        let mut dungeons = minimal_valid_packet();
        dungeons.decision.globals.players[0].completed_dungeon_count = 1;
        dungeons.decision.globals.players[1].completed_dungeon_start = 1;
        dungeons.decision.globals.players[1].completed_dungeon_count = 1;
        dungeons.completed_dungeons = vec![
            FlatCompletedDungeonV1 {
                player: FlatRelativePlayerV1::SelfPlayer,
                order: 0,
                dungeon_id: 1,
            },
            FlatCompletedDungeonV1 {
                player: FlatRelativePlayerV1::Opponent,
                order: 0,
                dungeon_id: 2,
            },
        ];
        dungeons.decision.active_completed_dungeon_count = 2;
        validate_packet(&dungeons).unwrap();
        dungeons.completed_dungeons[1].player = FlatRelativePlayerV1::SelfPlayer;
        assert!(validate_packet(&dungeons).is_err());
        dungeons.completed_dungeons[1].player = FlatRelativePlayerV1::Opponent;
        dungeons.decision.globals.players[1].completed_dungeon_start = 0;
        assert!(validate_packet(&dungeons).is_err());

        let mut context = minimal_valid_packet();
        context.decision.globals.engine.pending_effect =
            Some(crate::flat_policy_v1::FlatPendingEffectGlobalsV1 {
                choice: Some(FlatPendingEffectChoiceV1::Color {
                    player: FlatRelativePlayerV1::SelfPlayer,
                    path_start: 0,
                    path_count: 1,
                    legal_color_start: 1,
                    legal_color_count: 2,
                }),
                ..Default::default()
            });
        context.context_path_elements = vec![
            FlatContextPathElementV1 {
                context: FlatContextKindV1::PendingEffect,
                context_order: 0,
                kind: FlatContextElementKindV1::StructuralPath,
                order: 0,
                value: 9,
            },
            FlatContextPathElementV1 {
                context: FlatContextKindV1::PendingEffect,
                context_order: 0,
                kind: FlatContextElementKindV1::LegalColor,
                order: 0,
                value: 1,
            },
            FlatContextPathElementV1 {
                context: FlatContextKindV1::PendingEffect,
                context_order: 0,
                kind: FlatContextElementKindV1::LegalColor,
                order: 1,
                value: 5,
            },
        ];
        context.decision.active_context_path_element_count = 3;
        validate_packet(&context).unwrap();
        context.context_path_elements[2].value = 6;
        assert!(validate_packet(&context).is_err());
        context.context_path_elements[2].value = 5;
        context.context_path_elements[2].order = 0;
        assert!(validate_packet(&context).is_err());

        let mut effects = minimal_valid_packet();
        effects.objects.push(FlatObjectCoreV1 {
            group: FlatObjectGroupV1::ContinuousEffect,
            source_kind: FlatObjectSourceKindV1::Effect,
            visible_ordinal: 0,
            ..Default::default()
        });
        effects.decision.active_object_count = 2;
        effects.effect_subtype_changes = vec![
            FlatEffectSubtypeChangeV1 {
                effect_order: 0,
                kind: FlatEffectSubtypeChangeKindV1::Add,
                order: 0,
                subtype_id: 3,
            },
            FlatEffectSubtypeChangeV1 {
                effect_order: 0,
                kind: FlatEffectSubtypeChangeKindV1::Remove,
                order: 0,
                subtype_id: 4,
            },
        ];
        effects.decision.active_effect_subtype_change_count = 2;
        validate_packet(&effects).unwrap();
        effects.effect_subtype_changes.swap(0, 1);
        assert!(validate_packet(&effects).is_err());
        effects.effect_subtype_changes.swap(0, 1);
        effects.objects[1].visible_ordinal = 1;
        assert!(validate_packet(&effects).is_err());
    }

    #[test]
    fn scored_action_seed_and_sampler_vectors_are_exact() {
        let vectors = [
            (73_501, 0, 0, 0xa96f_fdca_56cf_c747, 0x5af1_3aee_af71_1a0e),
            (73_501, 0, 1, 0x47a7_7783_d61a_435c, 0xfd95_5c18_0fe0_f81b),
            (73_501, 0, 2, 0xe5de_f13d_5564_bf71, 0xb947_44e7_cf64_3f46),
            (
                73_501,
                u64::MAX,
                3,
                0xd60b_95d7_e5b0_f552,
                0x35db_b796_86e4_8b08,
            ),
            (
                73_501,
                7,
                u64::MAX,
                0x1082_4916_bfdf_0a81,
                0x14e1_6127_1043_3f2e,
            ),
            (
                u64::MAX,
                u64::MAX,
                u64::MAX,
                0xb88c_39e6_8c06_6acc,
                0xa6ca_9e95_ff29_277e,
            ),
        ];
        for (base, episode, ordinal, expected_seed, expected_draw) in vectors {
            let seed = derive_async_flat_scored_action_seed_v1(base, episode, ordinal);
            assert_eq!(seed, expected_seed);
            assert_eq!(splitmix64_first(seed), expected_draw);
        }
        assert_eq!(derive_policy_seed(73_501, 0), 0xa96f_fdca_56cf_c747);
        assert_eq!(derive_policy_seed(73_501, u64::MAX), 0xfb65_28ab_67d1_8113);
        assert_eq!(derive_policy_seed(73_501, 7), 0xaeb9_c2d0_3f29_8696);
        assert_eq!(
            derive_policy_seed(u64::MAX, u64::MAX),
            0x56c3_b3a0_0b50_e6e1
        );

        let mut sampler = FastCategoricalScratch::default();
        assert_eq!(
            sampler
                .sample(
                    &[0.0],
                    derive_async_flat_scored_action_seed_v1(73_501, 0, 0)
                )
                .unwrap(),
            0
        );
        assert_eq!(
            sampler
                .sample(
                    &[0.0, 0.0],
                    derive_async_flat_scored_action_seed_v1(73_501, 0, 1),
                )
                .unwrap(),
            1
        );
        assert_eq!(
            sampler
                .sample(
                    &[0.0, 1.0, 2.0],
                    derive_async_flat_scored_action_seed_v1(73_501, 0, 2),
                )
                .unwrap(),
            2
        );
        let pattern = |width: usize| {
            (0..width)
                .map(|index| -(((index * 37) % 4097) as f32 / 256.0))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            sampler
                .sample(
                    &pattern(13),
                    derive_async_flat_scored_action_seed_v1(73_501, u64::MAX, 3),
                )
                .unwrap(),
            1
        );
        assert_eq!(
            sampler
                .sample(
                    &pattern(64),
                    derive_async_flat_scored_action_seed_v1(73_501, 7, u64::MAX),
                )
                .unwrap(),
            0
        );
        assert_eq!(
            sampler
                .sample(
                    &[-1.0, 1.0],
                    derive_async_flat_scored_action_seed_v1(u64::MAX, u64::MAX, u64::MAX,),
                )
                .unwrap(),
            1
        );
    }

    #[test]
    fn scored_rollout_is_natural_exact_and_repeatable() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut first_scorer = ZeroScorer::default();
        let first =
            run_async_flat_scored_rollout_v1(config(2, 2, 4, 16), &mut first_scorer).unwrap();
        assert!(first.all_natural());
        assert_eq!(first.episodes.len(), 16);
        assert_eq!(
            first.metrics.scored_decision_count,
            first.metrics.sampled_action_count
        );
        assert_eq!(first_scorer.decisions, first.metrics.scored_decision_count);
        assert_eq!(first_scorer.logits, first.metrics.scored_action_logit_count);
        assert_eq!(first_scorer.calls, first.metrics.scorer_batch_count);
        assert_ne!(first.metrics.batch_membership_digest, [0; 32]);

        let mut second_scorer = ZeroScorer::default();
        let second =
            run_async_flat_scored_rollout_v1(config(2, 2, 4, 16), &mut second_scorer).unwrap();
        assert_eq!(second.episodes, first.episodes);
        assert_eq!(second.policy_step_count, first.policy_step_count);
        assert_eq!(
            second.physical_decision_count,
            first.physical_decision_count
        );
        assert_eq!(
            second.metrics.batch_membership_digest,
            first.metrics.batch_membership_digest
        );
        assert_eq!(
            (
                second.metrics.complete_round_count,
                second.metrics.scorer_batch_count,
                second.metrics.scored_decision_count,
                second.metrics.scored_action_logit_count,
                second.metrics.max_batch_width,
            ),
            (
                first.metrics.complete_round_count,
                first.metrics.scorer_batch_count,
                first.metrics.scored_decision_count,
                first.metrics.scored_action_logit_count,
                first.metrics.max_batch_width,
            )
        );
    }

    #[test]
    fn public_noop_path_matches_private_noop_core() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let shaped = config(2, 2, 3, 8);
        let mut public_scorer = ZeroScorer::default();
        let public = run_async_flat_scored_rollout_v1(shaped.clone(), &mut public_scorer).unwrap();
        let mut observed_scorer = ZeroScorer::default();
        let (observed, output) = run_async_flat_scored_rollout_observed_v1(
            shaped,
            &mut observed_scorer,
            NoopFlatScoredTrajectoryObserverV1,
        )
        .unwrap();

        assert_eq!(output, ());
        assert_eq!(observed.episodes, public.episodes);
        assert_eq!(observed.policy_step_count, public.policy_step_count);
        assert_eq!(
            observed.physical_decision_count,
            public.physical_decision_count
        );
        let mut public_metrics = public.metrics;
        let mut observed_metrics = observed.metrics;
        public_metrics.total_elapsed_ns = 0;
        observed_metrics.total_elapsed_ns = 0;
        assert_eq!(observed_metrics, public_metrics);
        assert_eq!(
            (
                observed_scorer.calls,
                observed_scorer.decisions,
                observed_scorer.logits
            ),
            (
                public_scorer.calls,
                public_scorer.decisions,
                public_scorer.logits
            )
        );
    }

    #[test]
    fn logical_transcript_is_schedule_invariant() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut base = config(1, 1, 1, 9);
        base.first_episode_id = 37;
        let reference = synchronous_content_sensitive_reference(&base);
        assert!(reference
            .episodes
            .iter()
            .all(|episode| episode.terminal.terminal_classification
                == TerminalClassificationV1::Natural));
        assert!(
            reference
                .events
                .iter()
                .map(|event| event.scorer_value_bits)
                .collect::<BTreeSet<_>>()
                .len()
                > 1,
            "schedule oracle must exercise distinct scorer value bits"
        );
        let shapes = [(1, 1, 1), (1, 4, 3), (4, 1, 3), (4, 2, 5)];
        for (workers, sessions, target) in shapes {
            let mut shaped = base.clone();
            shaped.worker_count = workers;
            shaped.sessions_per_worker = sessions;
            shaped.broker_batch_target = target;
            let mut scorer = ContentSensitiveScorer::default();
            let (result, events) = capture_async_action_events(|| {
                run_async_flat_scored_rollout_v1(shaped, &mut scorer).unwrap()
            });
            assert!(result.all_natural());
            assert!(scorer.saw_nonuniform_multi_action);
            assert!(scorer.distinct_payloads.len() > 1);
            assert_eq!(result.episodes, reference.episodes);
            assert_eq!(
                first_action_event_mismatch(&reference.events, &events),
                None
            );
            assert_eq!(result.policy_step_count, reference.policy_step_count);
            assert_eq!(
                result.physical_decision_count,
                reference.physical_decision_count
            );
            assert_eq!(
                result.metrics.scored_decision_count,
                u64::try_from(reference.events.len()).unwrap()
            );
            assert_eq!(
                result.metrics.scored_action_logit_count,
                reference.scored_action_logit_count
            );
        }
    }

    #[test]
    fn observed_selected_and_terminal_stream_is_canonical_and_schedule_invariant() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut base = config(1, 1, 1, 9);
        base.first_episode_id = 37;
        let shapes = [(1, 1, 1), (1, 4, 3), (4, 1, 3), (4, 2, 5)];
        let mut reference_stream = None;

        for (workers, sessions, target) in shapes {
            let mut shaped = base.clone();
            shaped.worker_count = workers;
            shaped.sessions_per_worker = sessions;
            shaped.broker_batch_target = target;
            let mut scorer = ContentSensitiveScorer::default();
            let (result, stream) = run_async_flat_scored_rollout_observed_v1(
                shaped,
                &mut scorer,
                CanonicalTestTrajectoryObserverV1::default(),
            )
            .unwrap();

            assert!(result.all_natural());
            assert_eq!(
                stream
                    .iter()
                    .filter(|event| matches!(event, TestObservedTrajectoryEventV1::Selected(_)))
                    .count(),
                usize::try_from(result.metrics.sampled_action_count).unwrap()
            );
            let observed_terminals = stream
                .iter()
                .filter_map(|event| match event {
                    TestObservedTrajectoryEventV1::Terminal(event) => Some(*event),
                    TestObservedTrajectoryEventV1::Selected(_) => None,
                })
                .collect::<Vec<_>>();
            let expected_terminals = result
                .episodes
                .iter()
                .map(|episode| FlatScoredTerminalEventV1 {
                    terminal: episode.terminal,
                    learner_action_count: episode.learner_action_count,
                    learner_trace_hash: episode.learner_trace_hash,
                    native_full_trajectory_receipt: None,
                })
                .collect::<Vec<_>>();
            assert_eq!(observed_terminals, expected_terminals);
            assert!(stream
                .windows(2)
                .all(|events| events[0].canonical_key() < events[1].canonical_key()));
            match &reference_stream {
                Some(reference) => assert_eq!(&stream, reference),
                None => reference_stream = Some(stream),
            }
        }
    }

    #[test]
    fn synchronous_reference_oracle_rejects_packet_misassociation() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut config = config(1, 1, 1, 9);
        config.first_episode_id = 37;
        let reference = synchronous_content_sensitive_reference(&config);
        let mut misassociated = reference.events.clone();
        let first_payload = misassociated
            .first()
            .expect("reference must contain scored events")
            .safe_packet_payload
            .clone();
        let source_index = misassociated
            .iter()
            .position(|event| event.safe_packet_payload != first_payload)
            .expect("reference must contain distinct scored packet payloads");
        misassociated[0].safe_packet_payload =
            misassociated[source_index].safe_packet_payload.clone();

        assert_eq!(
            first_action_event_mismatch(&reference.events, &misassociated),
            Some(0)
        );
    }

    #[test]
    fn synchronous_reference_oracle_rejects_value_misassociation() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut config = config(1, 1, 1, 9);
        config.first_episode_id = 37;
        let reference = synchronous_content_sensitive_reference(&config);
        let mut misassociated = reference.events.clone();
        let first_value_bits = misassociated
            .first()
            .expect("reference must contain scored events")
            .scorer_value_bits;
        let source_index = misassociated
            .iter()
            .position(|event| event.scorer_value_bits != first_value_bits)
            .expect("reference must contain distinct scorer values");
        let source_value_bits = misassociated[source_index].scorer_value_bits;
        misassociated[0].scorer_value_bits = source_value_bits;
        misassociated[source_index].scorer_value_bits = first_value_bits;

        assert_eq!(
            first_action_event_mismatch(&reference.events, &misassociated),
            Some(0)
        );
    }

    #[test]
    fn asynchronous_oracle_rejects_scorer_value_row_swap() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut config = config(1, 4, 4, 9);
        config.first_episode_id = 37;
        let reference = synchronous_content_sensitive_reference(&config);
        let mut scorer = ValueSwappingScorer::default();
        let (result, events) = capture_async_action_events(|| {
            run_async_flat_scored_rollout_v1(config, &mut scorer).unwrap()
        });

        assert!(result.all_natural());
        assert!(scorer.swapped);
        assert_eq!(result.episodes, reference.episodes);
        assert!(first_action_event_mismatch(&reference.events, &events).is_some());
    }

    struct FailingScorer {
        calls: u64,
        fail_on: u64,
    }

    impl FlatBatchScorerV1 for FailingScorer {
        fn score_batch_v1(
            &mut self,
            _batch: &FlatScoringBatchViewV1<'_>,
            logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            self.calls += 1;
            logits.fill(0.0);
            values.fill(0.0);
            if self.calls == self.fail_on {
                Err(FlatBatchScorerErrorV1::new(77))
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn later_chunk_scorer_failure_cancels_without_hanging() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = FailingScorer {
            calls: 0,
            fail_on: 2,
        };
        let error = run_async_flat_scored_rollout_v1(config(1, 4, 1, 4), &mut scorer).unwrap_err();
        assert_eq!(
            error,
            AsyncFlatScoredRolloutErrorV1::ScorerFailed {
                batch_index: 1,
                code: 77,
            }
        );
    }

    #[test]
    fn first_selected_observer_error_releases_no_multi_lane_action_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let callback_count = Arc::new(AtomicU64::new(0));
        let finished = Arc::new(AtomicBool::new(false));
        let observer = FailingFirstSelectedObserverV1 {
            callback_count: Arc::clone(&callback_count),
            finished: Arc::clone(&finished),
        };
        let mut scorer = ZeroScorer::default();

        let error =
            run_async_flat_scored_rollout_observed_v1(config(1, 4, 4, 4), &mut scorer, observer)
                .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverFailed {
                phase: FlatScoredObserverPhaseV1::Selected,
                error: 91,
            }
        ));
        assert_eq!(scorer.calls, 1);
        assert_eq!(scorer.decisions, 4);
        assert_eq!(callback_count.load(Ordering::SeqCst), 1);
        assert!(!finished.load(Ordering::SeqCst));
        assert_eq!(_test_state.consumed_action_count(), 0);
    }

    #[test]
    fn first_selected_observer_panic_releases_no_multi_lane_action_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let callback_count = Arc::new(AtomicU64::new(0));
        let finished = Arc::new(AtomicBool::new(false));
        let observer = PanickingFirstSelectedObserverV1 {
            callback_count: Arc::clone(&callback_count),
            finished: Arc::clone(&finished),
        };
        let mut scorer = ZeroScorer::default();

        let error =
            run_async_flat_scored_rollout_observed_v1(config(1, 4, 4, 4), &mut scorer, observer)
                .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverPanicked {
                phase: FlatScoredObserverPhaseV1::Selected,
            }
        ));
        assert_eq!(scorer.calls, 1);
        assert_eq!(scorer.decisions, 4);
        assert_eq!(callback_count.load(Ordering::SeqCst), 1);
        assert!(!finished.load(Ordering::SeqCst));
        assert_eq!(_test_state.consumed_action_count(), 0);
    }

    #[test]
    fn slow_first_selected_observer_deadline_releases_no_action_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let callback_count = Arc::new(AtomicU64::new(0));
        let finished = Arc::new(AtomicBool::new(false));
        let observer = SlowFirstSelectedObserverV1 {
            callback_count: Arc::clone(&callback_count),
            finished: Arc::clone(&finished),
            delay: Duration::from_millis(1_100),
        };
        let mut scorer = ZeroScorer::default();
        let mut shaped = config(1, 4, 4, 4);
        shaped.scheduler_timeout = Duration::from_secs(1);

        let error =
            run_async_flat_scored_rollout_observed_v1(shaped, &mut scorer, observer).unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::Rollout(
                AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
            )
        ));
        assert_eq!(scorer.calls, 1);
        assert_eq!(scorer.decisions, 4);
        assert_eq!(callback_count.load(Ordering::SeqCst), 1);
        assert!(!finished.load(Ordering::SeqCst));
        assert_eq!(_test_state.consumed_action_count(), 0);
    }

    #[test]
    fn terminal_observer_error_maps_phase_and_releases_no_terminal_ack_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = ZeroScorer::default();

        let error = run_async_flat_scored_rollout_observed_v1(
            config(1, 1, 1, 1),
            &mut scorer,
            ErroringTerminalObserverV1,
        )
        .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverFailed {
                phase: FlatScoredObserverPhaseV1::Terminal,
                error: 92,
            }
        ));
        assert!(_test_state.consumed_action_count() > 0);
        assert_eq!(_test_state.terminal_ack_count(), 0);
    }

    #[test]
    fn terminal_observer_panic_maps_phase_and_releases_no_terminal_ack_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = ZeroScorer::default();

        let error = run_async_flat_scored_rollout_observed_v1(
            config(1, 1, 1, 1),
            &mut scorer,
            PanickingTerminalObserverV1,
        )
        .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverPanicked {
                phase: FlatScoredObserverPhaseV1::Terminal,
            }
        ));
        assert!(_test_state.consumed_action_count() > 0);
        assert_eq!(_test_state.terminal_ack_count(), 0);
    }

    #[test]
    fn finish_observer_error_maps_phase_and_returns_no_result_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = ZeroScorer::default();

        let error = run_async_flat_scored_rollout_observed_v1(
            config(1, 1, 1, 1),
            &mut scorer,
            ErroringFinishObserverV1,
        )
        .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverFailed {
                phase: FlatScoredObserverPhaseV1::Finish,
                error: 93,
            }
        ));
        assert_eq!(_test_state.terminal_ack_count(), 1);
    }

    #[test]
    fn finish_observer_panic_maps_phase_and_returns_no_result_or_output() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = ZeroScorer::default();

        let error = run_async_flat_scored_rollout_observed_v1(
            config(1, 1, 1, 1),
            &mut scorer,
            PanickingFinishObserverV1,
        )
        .unwrap_err();

        assert!(matches!(
            error,
            AsyncFlatScoredObservedRunErrorV1::ObserverPanicked {
                phase: FlatScoredObserverPhaseV1::Finish,
            }
        ));
        assert_eq!(_test_state.terminal_ack_count(), 1);
    }

    struct UnwrittenScorer;

    impl FlatBatchScorerV1 for UnwrittenScorer {
        fn score_batch_v1(
            &mut self,
            _batch: &FlatScoringBatchViewV1<'_>,
            _logits: &mut [f32],
            _values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            Ok(())
        }
    }

    #[test]
    fn unwritten_scorer_output_fails_closed() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let error =
            run_async_flat_scored_rollout_v1(config(1, 1, 1, 1), &mut UnwrittenScorer).unwrap_err();
        assert!(matches!(
            error,
            AsyncFlatScoredRolloutErrorV1::ScorerOutputNonFinite {
                batch_index: 0,
                is_value: false,
                ..
            }
        ));
    }

    struct NonFiniteValueScorer {
        value_bits: u32,
    }

    impl FlatBatchScorerV1 for NonFiniteValueScorer {
        fn score_batch_v1(
            &mut self,
            _batch: &FlatScoringBatchViewV1<'_>,
            logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            logits.fill(0.0);
            values.fill(0.0);
            values[0] = f32::from_bits(self.value_bits);
            Ok(())
        }
    }

    #[test]
    fn non_finite_scorer_value_fails_closed_with_exact_bits() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        for value_bits in [0x7fc0_1234, f32::INFINITY.to_bits()] {
            let error = run_async_flat_scored_rollout_v1(
                config(1, 1, 1, 1),
                &mut NonFiniteValueScorer { value_bits },
            )
            .unwrap_err();
            assert_eq!(
                error,
                AsyncFlatScoredRolloutErrorV1::ScorerOutputNonFinite {
                    batch_index: 0,
                    output_index: 0,
                    is_value: true,
                    bits: value_bits,
                }
            );
        }
    }

    #[test]
    fn finite_scorer_value_wrapper_rejects_every_non_finite_class() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        assert_eq!(
            FiniteScorerValueV1::new(-0.0),
            Some(FiniteScorerValueV1(0x8000_0000))
        );
        for value in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
            assert_eq!(FiniteScorerValueV1::new(value), None);
        }
    }

    #[test]
    fn apply_reply_rejects_corrupted_learner_ordinal_before_consume() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let shaped = config(1, 1, 1, 1);
        let end_episode_id = shaped.first_episode_id + shaped.episode_count;
        let mut lane = LocalLaneV1::vacant(
            0,
            0,
            shaped.first_episode_id,
            end_episode_id,
            None,
            None,
            None,
        );
        lane.test_instrumentation = _test_state.instrumentation_arc();
        lane.fill(
            &shaped,
            FlatScoredExecutionScheduleV1::Legacy,
            end_episode_id,
            1,
        )
        .unwrap();
        let mut decisions = Vec::new();
        let mut terminals = Vec::new();
        lane.advance_to_event(
            &shaped,
            Instant::now() + Duration::from_secs(600),
            &AtomicBool::new(false),
            &mut decisions,
            &mut terminals,
        )
        .unwrap();
        assert!(terminals.is_empty());
        let decision = decisions.pop().expect("lane must reach a learner decision");
        assert!(decisions.is_empty());
        let binding = decision.packet.decision().binding;
        let mut reply = WorkerReplyV1 {
            actions: vec![ActionReplyV1 {
                logical_lane_id: 0,
                scored: BoundScoredActionV1 {
                    binding,
                    learner_ordinal: 1,
                    action_seed: 0,
                    selected_index: 0,
                    predicted_value: FiniteScorerValueV1::new(0.0).unwrap(),
                },
                packet: decision.packet,
            }],
            terminal_acks: Vec::new(),
        };

        let error = lane.apply_reply(&mut reply).unwrap_err();
        assert_eq!(
            error.phase,
            AsyncFlatScoredWorkerPhaseV1::LearnerActionBinding
        );
        assert_eq!(lane.learner_action_count, 0);
        assert_eq!(_test_state.consumed_action_count(), 0);
    }

    #[test]
    fn partial_round_deadline_disconnects_senders_and_joins() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        _test_state.delay_worker(1, 100);
        let mut delayed = config(2, 1, 2, 2);
        delayed.scheduler_timeout = Duration::from_millis(20);
        let started = Instant::now();
        let error =
            run_async_flat_scored_rollout_v1(delayed, &mut ZeroScorer::default()).unwrap_err();
        assert_eq!(
            error,
            AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn worker_disconnect_at_deadline_has_stable_deadline_error() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        _test_state.delay_worker(0, 50);
        let mut delayed = config(1, 1, 1, 1);
        delayed.scheduler_timeout = Duration::from_millis(10);
        let error =
            run_async_flat_scored_rollout_v1(delayed, &mut ZeroScorer::default()).unwrap_err();
        assert_eq!(
            error,
            AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
        );
    }

    #[test]
    fn final_reduction_cannot_return_success_after_public_deadline() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        _test_state.delay_final_reduction(1_100);
        let mut delayed = config(1, 1, 1, 1);
        delayed.scheduler_timeout = Duration::from_secs(1);
        let error =
            run_async_flat_scored_rollout_v1(delayed, &mut ZeroScorer::default()).unwrap_err();
        assert!(_test_state.entered_final_reduction());
        assert_eq!(
            error,
            AsyncFlatScoredRolloutErrorV1::SchedulerDeadlineExceeded
        );
    }

    #[test]
    fn late_reply_send_failure_releases_no_partial_round() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        _test_state.fail_reply_send(1);
        let error =
            run_async_flat_scored_rollout_v1(config(2, 1, 2, 2), &mut ZeroScorer::default())
                .unwrap_err();
        assert_eq!(
            error,
            AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation
        );
        assert_eq!(_test_state.consumed_action_count(), 0);
    }

    #[test]
    fn fault_instrumentation_is_run_local_across_parallel_callers() {
        let start = Arc::new(std::sync::Barrier::new(2));
        let finish = Arc::new(std::sync::Barrier::new(2));

        let fault_start = Arc::clone(&start);
        let fault_finish = Arc::clone(&finish);
        let faulted = std::thread::spawn(move || {
            let test_state = acquire_async_flat_scored_test_guard_v1();
            test_state.fail_reply_send(0);
            fault_start.wait();
            let error =
                run_async_flat_scored_rollout_v1(config(1, 1, 1, 1), &mut ZeroScorer::default())
                    .unwrap_err();
            fault_finish.wait();
            (error, test_state.consumed_action_count())
        });

        let clean_start = Arc::clone(&start);
        let clean_finish = Arc::clone(&finish);
        let clean = std::thread::spawn(move || {
            // Deliberately no test guard: this models V2/native-trainer callers
            // that enter the same generic core while another test faults a run.
            clean_start.wait();
            let result =
                run_async_flat_scored_rollout_v1(config(1, 1, 1, 1), &mut ZeroScorer::default());
            clean_finish.wait();
            result
        });

        let (fault_error, fault_consumed) = faulted.join().unwrap();
        let clean_result = clean.join().unwrap().unwrap();
        assert_eq!(
            fault_error,
            AsyncFlatScoredRolloutErrorV1::BrokerProtocolViolation
        );
        assert_eq!(fault_consumed, 0);
        assert!(clean_result.all_natural());
        assert!(clean_result.metrics.sampled_action_count > 0);
    }

    #[test]
    fn worker_owned_instrumentation_survives_caller_context_drop() {
        let worker_owned = {
            let test_state = acquire_async_flat_scored_test_guard_v1();
            test_state.delay_worker(7, 123);
            test_state.instrumentation_arc()
        };
        assert_eq!(worker_owned.delay_worker_id.load(Ordering::SeqCst), 7);
        assert_eq!(worker_owned.delay_worker_ms.load(Ordering::SeqCst), 123);
    }

    #[cfg(not(feature = "standard-magezero-fixtures"))]
    #[derive(Default)]
    struct PacketGoldenScorer {
        counts: Vec<[usize; 11]>,
        payloads: Vec<String>,
    }

    #[cfg(not(feature = "standard-magezero-fixtures"))]
    impl FlatBatchScorerV1 for PacketGoldenScorer {
        fn score_batch_v1(
            &mut self,
            batch: &FlatScoringBatchViewV1<'_>,
            logits: &mut [f32],
            values: &mut [f32],
        ) -> Result<(), FlatBatchScorerErrorV1> {
            for decision_index in 0..batch.decision_count() {
                if self.payloads.len() == 5 {
                    break;
                }
                let decision = batch.decision(decision_index).unwrap();
                self.counts.push([
                    decision.objects().len(),
                    decision.relations().len(),
                    decision.object_subtypes().len(),
                    decision.ability_uses().len(),
                    decision.goads().len(),
                    decision.completed_dungeons().len(),
                    decision.effect_subtype_changes().len(),
                    decision.context_path_elements().len(),
                    decision.actions().len(),
                    decision.action_refs().len(),
                    batch.action_offsets()[decision_index + 1]
                        - batch.action_offsets()[decision_index],
                ]);
                let mut contract = batch.contract();
                assert_eq!(contract.contract_digests, FLAT_POLICY_CONTRACT_DIGESTS_V1);
                // Preserve the original scorer bytes under their f7d115fa
                // source identities. Source-only unsupported-mechanic guards
                // do not change these five packets' model-visible contents.
                #[cfg(all(
                    feature = "limited-fdn-fixtures",
                    not(feature = "standard-magezero-fixtures")
                ))]
                {
                    // Only the test copy gets the original Pauper catalog identity.
                    assert_eq!(contract.card_db_hash, 0x748d_36e2_5484_c9f3);
                    contract.card_db_hash = 0x0777_a480_28de_38d7;
                }
                let digest = |hex: &str| {
                    std::array::from_fn(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap())
                };
                contract.contract_digests.feature_inventory_sha256 =
                    digest("fc3df2927fd6430e38fb65d879d3a77deef78ef4757f904d5dca780ec4d46a47");
                contract.contract_digests.typed_layout_sha256 =
                    digest("bcde548e60dcf415fcbedbabeb0b4a73157908738c033d203290901488c2e4ed");
                self.payloads.push(format!(
                    "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}",
                    contract,
                    decision.globals(),
                    decision.objects(),
                    decision.relations(),
                    decision.object_subtypes(),
                    decision.ability_uses(),
                    decision.goads(),
                    decision.completed_dungeons(),
                    decision.effect_subtype_changes(),
                    decision.context_path_elements(),
                    decision.actions(),
                    decision.action_refs(),
                ));
            }
            logits.fill(0.0);
            values.fill(0.0);
            Ok(())
        }
    }

    // The frozen packet digest includes the Pauper card_db_hash in each scorer contract.
    #[cfg(not(feature = "standard-magezero-fixtures"))]
    #[test]
    fn first_five_scorer_packets_have_exact_safe_golden() {
        let _test_state = acquire_async_flat_scored_test_guard_v1();
        let mut scorer = PacketGoldenScorer::default();
        let result = run_async_flat_scored_rollout_v1(config(1, 1, 1, 1), &mut scorer).unwrap();
        assert!(result.all_natural());
        assert_eq!(scorer.payloads.len(), 5);
        let mut hash = Sha256::new();
        for payload in &scorer.payloads {
            hash.update((payload.len() as u64).to_le_bytes());
            hash.update(payload.as_bytes());
        }
        let digest = format!("{:x}", hash.finalize());
        assert_eq!(
            scorer.counts,
            [
                [10, 0, 3, 0, 0, 0, 0, 0, 2, 1, 2],
                [10, 0, 3, 0, 0, 0, 0, 0, 2, 1, 2],
                [12, 8, 3, 0, 0, 0, 0, 0, 8, 8, 8],
                [14, 4, 5, 1, 0, 0, 0, 0, 2, 2, 2],
                // Re-baselined for the end-of-combat clear (CR 511.3): the
                // fifth decision (the next turn's first main phase) no
                // longer carries the previous combat's stale attacker
                // object and its CombatAttacker relation.
                [14, 0, 5, 0, 0, 0, 0, 0, 2, 1, 2],
            ]
        );
        // Re-baselined once per the owner ruling on record (collab CLAUDE
        // #236, 2026-08-14): this digest is over the actual observation
        // bytes of a live deterministic replay (config(1,1,1,1)), so it
        // moves with the two accepted 603.10-family observation fixes and
        // the nine-deck catalog landing exactly like every other
        // determinism literal. scorer.counts above is unaffected (same
        // structural shape), confirming this is a byte-content shift, not a
        // behavioral regression. Value is this test's own live-computed
        // digest, read directly from a failing run before this update
        // (never hand-typed). Re-baselined again for the end-of-combat
        // clear (CR 511.3): all five packets drop the stale
        // attackers_declared/blockers_declared flags, and the fifth its
        // stale combat attacker (see the counts above).
        assert_eq!(
            digest,
            "300236f8eea7970d9515506f6fb06199321769f5df9bd6879e5bbdfd7b112f88",
            "first five scorer-visible packets under the preserved source identities:\n{}",
            scorer.payloads.join("\n")
        );
    }

    fn native_schedule_decision(
        episode_id: u64,
        step: u64,
        physical_decision_id: u64,
        substep_index: u32,
        substep_count: u32,
        acting_player: PlayerSeatV1,
    ) -> FastActorDecisionV1 {
        FastActorDecisionV1 {
            episode_id,
            step,
            environment_revision: step,
            physical_decision_id,
            substep_index,
            substep_count,
            acting_player,
            decision_kind: FastActorDecisionKindV1::Surface,
            legal_action_count: 3,
        }
    }

    fn native_schedule_decision_with_width(
        episode_id: u64,
        step: u64,
        physical_decision_id: u64,
        substep_index: u32,
        substep_count: u32,
        acting_player: PlayerSeatV1,
        legal_action_count: u32,
    ) -> FastActorDecisionV1 {
        FastActorDecisionV1 {
            legal_action_count,
            ..native_schedule_decision(
                episode_id,
                step,
                physical_decision_id,
                substep_index,
                substep_count,
                acting_player,
            )
        }
    }

    #[test]
    fn native_opponent_preflight_calls_frozen_sampler_for_practical_widths() {
        assert_eq!(
            NATIVE_TRAINER_SCHEDULE_CONTRACT_V1.trainer_schedule_version,
            NATIVE_TRAINER_SCHEDULE_VERSION_V1
        );
        assert_eq!(
            NATIVE_TRAINER_SCHEDULE_VERSION_V1,
            "mtg-kernel-native-trainer-schedule-sha256-v1"
        );
        assert_eq!(
            PYTHON_REFERENCE_SEED_VERSION_V1,
            "kernel-python-rl-trainer-sha256-v2"
        );
        assert_eq!(
            UNIFORM_INDEX_MODULO_U64_IDENTITY_V1,
            "mtg-kernel-uniform-index-modulo-u64-v1"
        );

        let base_seed = 71_501;
        let episode_index = 1;
        let opponent = PlayerSeatV1::P0;
        for legal_action_count in [1, 2, 64] {
            let decision = native_schedule_decision_with_width(
                episode_index,
                0,
                0,
                0,
                1,
                opponent,
                legal_action_count,
            );
            let mut schedule =
                NativeLaneScheduleStateV1::new(base_seed, episode_index, PlayerSeatV1::P1, None);
            let actual = schedule
                .preflight_action_seed(decision, 4, 8)
                .expect("valid opponent preflight");
            let expected = select_native_trainer_opponent_action_v1(
                base_seed,
                episode_index,
                0,
                0,
                legal_action_count,
            )
            .expect("frozen opponent sampler accepts nonzero width");
            assert_eq!(actual.action_seed, expected.action_seed);
            assert_eq!(
                actual.opponent_selected_index,
                Some(expected.selected_index)
            );
            assert!(expected.selected_index < legal_action_count);
            assert_eq!(
                schedule
                    .open_group
                    .expect("preflight opens the physical group")
                    .opponent_group_seed,
                Some(
                    derive_native_trainer_opponent_group_seed_v1(base_seed, episode_index, 0)
                        .unwrap()
                )
            );

            let state_after_first = schedule;
            assert_eq!(
                schedule.preflight_action_seed(decision, 4, 8),
                Ok(actual),
                "repeat preflight must be deterministic"
            );
            assert_eq!(
                schedule, state_after_first,
                "repeat preflight must be inert"
            );
        }
    }

    /// Self-Play Ladder Design Contract S2, Section 5: `ladder_member =
    /// None` and `ladder_member = Some(UniformFloor)` must both preflight
    /// bit-identically to today's frozen sampler (proving the pool's floor
    /// slot is truly a no-op relative to a non-ladder run at this layer),
    /// while a policy member defers `opponent_selected_index` to the
    /// caller and reports the `train-opponent-policy-substep` seed as
    /// `action_seed` instead of a resolved uniform action seed.
    #[test]
    fn native_opponent_preflight_ladder_member_selects_floor_bit_identity_or_defers_policy() {
        let base_seed = 71_501_u64;
        let episode_index = 1_u64;
        let opponent = PlayerSeatV1::P0;
        let decision = native_schedule_decision_with_width(episode_index, 0, 0, 0, 1, opponent, 5);

        let baseline =
            NativeLaneScheduleStateV1::new(base_seed, episode_index, PlayerSeatV1::P1, None)
                .preflight_action_seed(decision, 4, 8)
                .unwrap();

        for ladder_member in [None, Some(OpponentLadderPoolMemberV2::UniformFloor)] {
            let actual = NativeLaneScheduleStateV1::new(
                base_seed,
                episode_index,
                PlayerSeatV1::P1,
                ladder_member,
            )
            .preflight_action_seed(decision, 4, 8)
            .unwrap();
            assert_eq!(actual, baseline, "ladder_member={ladder_member:?}");
        }

        for policy_member in [
            OpponentLadderPoolMemberV2::Primary,
            OpponentLadderPoolMemberV2::PredecessorA,
            OpponentLadderPoolMemberV2::PredecessorB,
        ] {
            let actual = NativeLaneScheduleStateV1::new(
                base_seed,
                episode_index,
                PlayerSeatV1::P1,
                Some(policy_member),
            )
            .preflight_action_seed(decision, 4, 8)
            .unwrap();
            assert_eq!(actual.opponent_selected_index, None);
            assert_eq!(actual.actor_physical_decision_ordinal, 0);
            assert_eq!(
                actual.action_seed,
                derive_native_trainer_opponent_policy_substep_seed_v2(
                    base_seed,
                    episode_index,
                    0,
                    0
                )
                .unwrap()
            );
            assert_ne!(
                actual.action_seed, baseline.action_seed,
                "policy substep seed must not collide with the uniform action seed"
            );
        }
    }

    #[test]
    fn population_extension_preserves_uniform_and_k4_preflight_and_rejects_dual_state() {
        let base_seed = 71_501_u64;
        let episode_index = 1_u64;
        let decision =
            native_schedule_decision_with_width(episode_index, 0, 0, 0, 1, PlayerSeatV1::P0, 5);
        let legacy =
            NativeLaneScheduleStateV1::new(base_seed, episode_index, PlayerSeatV1::P1, None)
                .preflight_action_seed(decision, 4, 8)
                .unwrap();
        let population_absent = NativeLaneScheduleStateV1::new_with_population_v1(
            base_seed,
            episode_index,
            PlayerSeatV1::P1,
            None,
            None,
        )
        .unwrap()
        .preflight_action_seed(decision, 4, 8)
        .unwrap();
        assert_eq!(population_absent, legacy);

        let population_slot = PopulationSlotV1::from_index_v1(6).unwrap();
        let population = NativeLaneScheduleStateV1::new_with_population_v1(
            base_seed,
            episode_index,
            PlayerSeatV1::P1,
            None,
            Some(population_slot),
        )
        .unwrap()
        .preflight_action_seed(decision, 4, 8)
        .unwrap();
        assert_eq!(population.opponent_selected_index, None);
        assert_eq!(
            population.action_seed,
            derive_native_trainer_opponent_policy_substep_seed_v2(base_seed, episode_index, 0, 0,)
                .unwrap()
        );

        assert!(NativeLaneScheduleStateV1::new_with_population_v1(
            base_seed,
            episode_index,
            PlayerSeatV1::P1,
            Some(OpponentLadderPoolMemberV2::Primary),
            Some(population_slot),
        )
        .is_err());
    }

    /// The kernel-native search authority is a third opponent-authority
    /// alternative alongside ladder and population (KERNEL-NATIVE-SEARCH-
    /// OPPONENT-V1-DESIGN.md "Runtime and authority integration"),
    /// exclusive with both, and with itself never more than once. Pure and
    /// fixture-free: exercises the exact predicate
    /// `run_async_flat_scored_rollout_core_with_population_v1` consults
    /// before spawning any worker.
    #[test]
    fn opponent_authority_installation_accepts_at_most_one_of_three() {
        assert!(opponent_authority_installation_is_valid_v1(
            false, false, false
        ));
        assert!(opponent_authority_installation_is_valid_v1(
            true, false, false
        ));
        assert!(opponent_authority_installation_is_valid_v1(
            false, true, false
        ));
        assert!(opponent_authority_installation_is_valid_v1(
            false, false, true
        ));
        assert!(!opponent_authority_installation_is_valid_v1(
            true, true, false
        ));
        assert!(!opponent_authority_installation_is_valid_v1(
            true, false, true
        ));
        assert!(!opponent_authority_installation_is_valid_v1(
            false, true, true
        ));
        assert!(!opponent_authority_installation_is_valid_v1(
            true, true, true
        ));
    }

    #[test]
    fn native_opponent_width_one_consumes_leaf_without_shifting_later_group() {
        fn run_prefix(
            first_width: u32,
            second_width: u32,
        ) -> (
            NativeActionPreflightV1,
            NativeActionPreflightV1,
            NativeActionPreflightV1,
            u64,
            u64,
        ) {
            let base_seed = 71_501;
            let episode_index = 1;
            let opponent = PlayerSeatV1::P0;
            let mut schedule =
                NativeLaneScheduleStateV1::new(base_seed, episode_index, PlayerSeatV1::P1, None);

            let first = native_schedule_decision_with_width(
                episode_index,
                0,
                0,
                0,
                2,
                opponent,
                first_width,
            );
            let first_preflight = schedule.preflight_action_seed(first, 8, 16).unwrap();
            let first_group_seed = schedule
                .open_group
                .expect("first group is open")
                .opponent_group_seed
                .expect("opponent group carries its seed");
            schedule.commit_action(first).unwrap();
            assert_eq!(
                schedule
                    .open_group
                    .expect("non-final substep retains the group")
                    .opponent_group_seed,
                Some(first_group_seed)
            );

            let second = native_schedule_decision_with_width(
                episode_index,
                1,
                0,
                1,
                2,
                opponent,
                second_width,
            );
            let second_preflight = schedule.preflight_action_seed(second, 8, 16).unwrap();
            schedule.commit_action(second).unwrap();
            assert!(schedule.open_group.is_none());

            let later =
                native_schedule_decision_with_width(episode_index, 2, 1, 0, 1, opponent, 64);
            let later_preflight = schedule.preflight_action_seed(later, 8, 16).unwrap();
            let later_group_seed = schedule
                .open_group
                .expect("later group is open")
                .opponent_group_seed
                .expect("later opponent group carries its seed");
            (
                first_preflight,
                second_preflight,
                later_preflight,
                first_group_seed,
                later_group_seed,
            )
        }

        let (width_one, successor, later, first_group_seed, later_group_seed) = run_prefix(1, 2);
        assert_eq!(width_one.opponent_selected_index, Some(0));
        assert_eq!(
            width_one.action_seed,
            derive_native_trainer_opponent_action_seed_v1(71_501, 1, 0, 0).unwrap()
        );
        assert_eq!(
            successor.action_seed,
            derive_native_trainer_opponent_action_seed_v1(71_501, 1, 0, 1).unwrap()
        );
        assert_ne!(
            width_one.action_seed, successor.action_seed,
            "a width-one substep must not reuse its leaf seed at the successor"
        );
        assert_eq!(
            first_group_seed,
            derive_native_trainer_opponent_group_seed_v1(71_501, 1, 0).unwrap()
        );
        assert_eq!(
            later_group_seed,
            derive_native_trainer_opponent_group_seed_v1(71_501, 1, 1).unwrap()
        );
        assert_ne!(first_group_seed, later_group_seed);

        let (counterfactual_first, counterfactual_second, counterfactual_later, _, cf_later_seed) =
            run_prefix(64, 1);
        assert_eq!(width_one.action_seed, counterfactual_first.action_seed);
        assert_eq!(successor.action_seed, counterfactual_second.action_seed);
        assert_eq!(later.action_seed, counterfactual_later.action_seed);
        assert_eq!(later_group_seed, cf_later_seed);
        assert!(later
            .opponent_selected_index
            .is_some_and(|index| index < 64));
    }

    #[test]
    fn native_opponent_zero_width_is_transactional_and_positions_are_distinct() {
        let base_seed = 71_501;
        let mut zero = NativeLaneScheduleStateV1::new(base_seed, 1, PlayerSeatV1::P1, None);
        let before = zero;
        let empty = native_schedule_decision_with_width(1, 0, 0, 0, 1, PlayerSeatV1::P0, 0);
        assert_eq!(zero.preflight_action_seed(empty, 4, 8), Err(()));
        assert_eq!(zero, before);

        let episode_one = select_native_trainer_opponent_action_v1(base_seed, 1, 0, 0, 2)
            .expect("episode-one selection");
        let episode_three = select_native_trainer_opponent_action_v1(base_seed, 3, 0, 0, 2)
            .expect("episode-three selection");
        let later_decision = select_native_trainer_opponent_action_v1(base_seed, 1, 1, 0, 2)
            .expect("later physical-decision selection");
        assert_ne!(episode_one.action_seed, episode_three.action_seed);
        assert_ne!(episode_one.action_seed, later_decision.action_seed);
        assert_ne!(episode_three.action_seed, later_decision.action_seed);
        for selected in [episode_one, episode_three, later_decision] {
            assert!(selected.selected_index < 2);
        }
    }

    #[test]
    fn native_schedule_preflights_caps_and_never_commits_partial_groups() {
        let mut schedule = NativeLaneScheduleStateV1::new(71_501, 0, PlayerSeatV1::P0, None);
        let first = native_schedule_decision(0, 0, 0, 0, 2, PlayerSeatV1::P0);
        assert_eq!(
            schedule
                .preflight_action_seed(first, 2, 8)
                .unwrap()
                .action_seed,
            derive_native_trainer_learner_action_seed_v1(71_501, 0, 0, 0).unwrap()
        );
        assert_eq!(
            schedule
                .preflight_action_seed(first, 2, 8)
                .unwrap()
                .actor_physical_decision_ordinal,
            0
        );
        schedule.commit_action(first).unwrap();
        assert_eq!(schedule.learner_completed_group_count, 0);
        assert!(schedule.open_group.is_some());

        let shifted_policy_step = native_schedule_decision(0, 2, 0, 1, 2, PlayerSeatV1::P0);
        assert_eq!(
            schedule.preflight_action_seed(shifted_policy_step, 2, 8),
            Err(())
        );
        assert_eq!(schedule.learner_completed_group_count, 0);
        assert!(schedule.open_group.is_some());

        let malformed = native_schedule_decision(0, 1, 1, 0, 1, PlayerSeatV1::P0);
        assert_eq!(schedule.preflight_action_seed(malformed, 2, 8), Err(()));
        assert_eq!(schedule.learner_completed_group_count, 0);
        assert!(schedule.open_group.is_some());

        let synthetic_terminal = RlSessionTerminalV1 {
            schema_version: 0,
            deck_ids: Default::default(),
            deck_hashes: Default::default(),
            episode_id: 0,
            terminal_outcome: TerminalOutcomeV1::Draw,
            terminal_classification: TerminalClassificationV1::Natural,
            terminal_code: TerminalSafeCodeV2::NaturalGameOver,
            winner: None,
            terminal_reward: [0, 0],
            terminal_reason: String::new(),
            policy_step_count: 1,
            physical_decision_count: 0,
        };
        assert_eq!(schedule.validate_terminal(&synthetic_terminal), Err(()));

        let mut capped = NativeLaneScheduleStateV1::new(71_501, 0, PlayerSeatV1::P0, None);
        let exceeds_policy_cap = native_schedule_decision(0, 7, 1, 0, 2, PlayerSeatV1::P0);
        assert_eq!(
            capped.preflight_action_seed(exceeds_policy_cap, 2, 8),
            Err(())
        );
        assert!(capped.open_group.is_none());
        let exceeds_physical_cap = native_schedule_decision(0, 0, 2, 0, 1, PlayerSeatV1::P0);
        assert_eq!(
            capped.preflight_action_seed(exceeds_physical_cap, 2, 8),
            Err(())
        );
        assert!(capped.open_group.is_none());
    }

    #[test]
    fn native_actor_ordinals_advance_only_on_final_substep_and_are_role_local() {
        let mut schedule = NativeLaneScheduleStateV1::new(71_501, 1, PlayerSeatV1::P1, None);
        let opponent_first = native_schedule_decision(1, 0, 0, 0, 2, PlayerSeatV1::P0);
        let opponent_last = native_schedule_decision(1, 1, 0, 1, 2, PlayerSeatV1::P0);
        assert_eq!(
            schedule
                .preflight_action_seed(opponent_first, 10, 10)
                .unwrap()
                .action_seed,
            derive_native_trainer_opponent_action_seed_v1(71_501, 1, 0, 0).unwrap()
        );
        schedule.commit_action(opponent_first).unwrap();
        assert_eq!(schedule.opponent_completed_group_count, 0);
        assert_eq!(
            schedule
                .preflight_action_seed(opponent_last, 10, 10)
                .unwrap()
                .action_seed,
            derive_native_trainer_opponent_action_seed_v1(71_501, 1, 0, 1).unwrap()
        );
        schedule.commit_action(opponent_last).unwrap();
        assert_eq!(schedule.opponent_completed_group_count, 1);
        assert_eq!(schedule.learner_completed_group_count, 0);

        let learner = native_schedule_decision(1, 2, 1, 0, 1, PlayerSeatV1::P1);
        assert_eq!(
            schedule
                .preflight_action_seed(learner, 10, 10)
                .unwrap()
                .action_seed,
            derive_native_trainer_learner_action_seed_v1(71_501, 1, 0, 0).unwrap()
        );
        schedule.commit_action(learner).unwrap();
        assert_eq!(schedule.learner_completed_group_count, 1);
        assert_eq!(schedule.opponent_completed_group_count, 1);

        let skipped_physical_id = native_schedule_decision(1, 3, 3, 0, 1, PlayerSeatV1::P1);
        assert_eq!(
            schedule.preflight_action_seed(skipped_physical_id, 10, 10),
            Err(())
        );
        let reused_physical_id = native_schedule_decision(1, 3, 1, 0, 1, PlayerSeatV1::P1);
        assert_eq!(
            schedule.preflight_action_seed(reused_physical_id, 10, 10),
            Err(())
        );
        let shifted_new_group_step = native_schedule_decision(1, 4, 2, 0, 1, PlayerSeatV1::P1);
        assert_eq!(
            schedule.preflight_action_seed(shifted_new_group_step, 10, 10),
            Err(())
        );
        assert!(schedule.open_group.is_none());

        let natural_terminal = RlSessionTerminalV1 {
            schema_version: 0,
            deck_ids: Default::default(),
            deck_hashes: Default::default(),
            episode_id: 1,
            terminal_outcome: TerminalOutcomeV1::Draw,
            terminal_classification: TerminalClassificationV1::Natural,
            terminal_code: TerminalSafeCodeV2::NaturalGameOver,
            winner: None,
            terminal_reward: [0, 0],
            terminal_reason: String::new(),
            policy_step_count: 3,
            physical_decision_count: 2,
        };
        assert_eq!(schedule.validate_terminal(&natural_terminal), Ok(()));
        let truncated = RlSessionTerminalV1 {
            terminal_outcome: TerminalOutcomeV1::Truncated,
            terminal_classification: TerminalClassificationV1::Truncated,
            terminal_code: TerminalSafeCodeV2::DecisionCap,
            ..natural_terminal.clone()
        };
        assert_eq!(schedule.validate_terminal(&truncated), Err(()));
        let halted = RlSessionTerminalV1 {
            terminal_outcome: TerminalOutcomeV1::Halted,
            terminal_classification: TerminalClassificationV1::Halted,
            terminal_code: TerminalSafeCodeV2::FailClosed,
            ..natural_terminal
        };
        assert_eq!(schedule.validate_terminal(&halted), Err(()));
    }
}
