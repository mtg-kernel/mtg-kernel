//! Real in-memory native trainer integration.
//!
//! The scorer tensorizes each production V2 learner decision exactly once,
//! evaluates the live native model, and atomically stages both its canonical
//! encoded tensor and private packed forward tape beside the exact packet
//! binding and output bits. Before packed activations may reach backward,
//! training independently reevaluates the retained tensor under its immutable
//! parameter snapshot and requires full output-bit identity. A complete
//! configurable even batch of alternating-seat episodes and one grouped Adam
//! step are prepared on private candidates; the live trainer changes only
//! after every cross-check passes.
//!
//! This module deliberately owns no persisted schema, checkpoint writer, CLI,
//! sampler identity, seed identity, schedule identity, loss identity, or gauge
//! identity.  Those frozen contracts are consumed unchanged.

use crate::async_flat_scored_rollout_v2::{
    expected_scorer_contract, run_async_flat_scored_rollout_native_environment_randomization_v2,
    run_async_flat_scored_rollout_native_environment_randomization_with_population_v1,
    run_async_flat_scored_rollout_native_observed_v2,
    run_async_flat_scored_rollout_native_observed_with_population_v1,
    AsyncFlatScoredObservedRunErrorV2, AsyncFlatScoredRolloutErrorV2,
    AsyncFlatScoredRolloutMetricsV2, FlatBatchScorerErrorV2, FlatBatchScorerV2,
    FlatScoredObserverPhaseV2, FlatScoredSelectedEventV2, FlatScoredTerminalEventV2,
    FlatScoredTrajectoryObserverV2, FlatScoringBatchViewV2, ValidatedOwnedFlatScoringDecisionV2,
};
use crate::async_rollout_v2::{
    AsyncRolloutConfigV2, ASYNC_ROLLOUT_MAX_SESSIONS_PER_WORKER_V2, ASYNC_ROLLOUT_MAX_WORKERS_V2,
};
use crate::common_model_snapshot_v1::{
    load_common_model_snapshot_v1, CommonModelSnapshotErrorV1, CommonModelSnapshotRecordV1,
};
use crate::flat_policy_v2::FlatDecisionBindingV2;
use crate::native_flat_tensorizer_v2::{
    NativeFlatDecisionTensorV2, NativeFlatTensorErrorV2, NativeFlatTensorizerV2,
};
use crate::native_full_episode_trajectory_v2::{
    preflight_native_environment_window_v2, NativeEnvironmentWindowPreflightAuthorityV2,
    NativeFullEpisodeTrajectoryErrorV2, NativeTrainingTrajectoryReceiptV2,
};
use crate::native_ladder_opponent_v1::LadderOpponentEngineV1;
#[cfg(test)]
use crate::native_policy_anchor_v1::native_policy_anchor_probabilities_v1;
use crate::native_policy_baseline_state_v4::{
    BaselineCellKeyV4, BaselineObservationV4, BaselineRoleV4, NativeBaselineStateV4,
};
#[cfg(test)]
use crate::native_policy_train_step_v1::{
    packed_actual_recompute_call_count_for_test_v1, FIXED_BACKWARD_PARTITION_COUNT_V1,
};
use crate::native_policy_train_step_v1::{
    NativePolicyForwardInputV1,
    NativePolicyPackedForwardBuilderV1,
    NativePolicyPackedForwardTapeV1,
    NativePolicyPhysicalDecisionV1,
    NativePolicySubstepV1,
    NativePolicyTrainErrorV1,
    NativePolicyTrainStepResultV1,
    NativePolicyValueTrainStateV1,
    // Capacity-experiment wide-net (kernel-policy-value-net-8w128) sibling
    // (CAPACITY-EXPERIMENT-CONTRACT-DRAFT.md Section 3, task item 3).
    NativePolicyValueTrainStateWideV1,
    NativeScorerBiasGaugeRecordV1,
    NativeTrainingNumericalBackendV1,
};
use crate::native_policy_value_net_v1::{
    NativeEncodedDecisionSchemaV1, NativeEncodedDecisionViewV1, NativeNamedParameterV1,
    NativePolicyValueErrorV1, NativePolicyValueModelConfigV1, NativePolicyValueNetV1,
    NativePolicyValueNetWideV1, NativePolicyValueOutputV1,
};
use crate::native_population_opponent_v1::PopulationOpponentEngineV1;
use crate::native_trainer_schedule_v1::{
    native_trainer_episode_schedule_v1, NativeTrainerScheduleErrorV1,
};
use crate::native_training_phase_diagnostic_v1::{
    NativeTrainingPhaseProfileV1, NativeTrainingPhaseRecorderV1, NativeTrainingPhaseV1,
};
use crate::native_training_store_digest_v1::lower_hex_raw32_v1;
use crate::native_training_store_run_v2::NativeRunEnvironmentTrajectoryContractV1;
use crate::private_physical_trajectory_core::{
    FlatGroupedTrajectoryBatchCore, FlatPhysicalLearnerSeatRuleCore,
    FlatPhysicalTrajectoryObserverCore, FlatPhysicalUpdateStagingCore, FlatSelectedSampleCore,
    FlatTerminalSampleCore,
};
use crate::private_physical_trajectory_v2::{
    selected_binding_matches, FlatPhysicalTrajectoryErrorV2,
};
use crate::rl::{PlayerSeatV1, TerminalOutcomeV1};
use crate::rl_session::{SessionDeckHashesV1, SessionDeckIdsV1};
use crate::runtime_decks::runtime_deck_by_id;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::rc::Rc;
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const NATIVE_POLICY_SCORER_CONTRACT_CODE_V1: u32 = 1;
const NATIVE_POLICY_SCORER_OUTPUT_SHAPE_CODE_V1: u32 = 2;
const NATIVE_POLICY_SCORER_DECISION_CODE_V1: u32 = 3;
const NATIVE_POLICY_SCORER_TENSOR_CODE_V1: u32 = 4;
const NATIVE_POLICY_SCORER_MODEL_CODE_V1: u32 = 5;
const NATIVE_POLICY_SCORER_ASSOCIATION_CODE_V1: u32 = 6;
const NATIVE_POLICY_SCORER_COUNTER_CODE_V1: u32 = 7;
pub(crate) const NATIVE_TRAINER_CONTRACT_IDENTITY_V2: &str =
    "mtg-kernel-native-even-batch-trainer-v2";
pub(crate) const NATIVE_TRAINER_MIN_BATCH_EPISODES_V2: u64 = 2;
pub(crate) const NATIVE_TRAINER_MAX_BATCH_EPISODES_V2: u64 = 10_000;
const NATIVE_TRAINER_U63_MAX_V2: u64 = (1_u64 << 63) - 1;

// Zero-side-effect ordering instrumentation: caller-thread counters proving
// which construction stages ran before a rejection. Test-only; production
// builds compile these away entirely.
#[cfg(test)]
thread_local! {
    static TRAINER_ASSOCIATION_CHANNEL_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    static TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
    static TRAINER_SCORER_CONSTRUCTION_COUNT_V2: std::cell::Cell<u64> =
        const { std::cell::Cell::new(0) };
}

/// Run-local RAII counting scope: entry zeroes the calling thread's counters
/// after saving them; drop restores the saved values on every exit path,
/// including panics, so stale evidence can never leak into a later test on a
/// reused harness thread and nested scopes stay isolated.
#[cfg(test)]
pub(crate) struct TrainerConstructionCountScopeV2 {
    saved: (u64, u64, u64),
    thread_bound: std::marker::PhantomData<std::rc::Rc<()>>,
}

#[cfg(test)]
impl TrainerConstructionCountScopeV2 {
    /// `(association_channels, observer_constructions, scorer_constructions)`
    /// observed on the calling thread inside this scope.
    pub(crate) fn counts(&self) -> (u64, u64, u64) {
        (
            TRAINER_ASSOCIATION_CHANNEL_COUNT_V2.with(std::cell::Cell::get),
            TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2.with(std::cell::Cell::get),
            TRAINER_SCORER_CONSTRUCTION_COUNT_V2.with(std::cell::Cell::get),
        )
    }
}

#[cfg(test)]
impl Drop for TrainerConstructionCountScopeV2 {
    fn drop(&mut self) {
        TRAINER_ASSOCIATION_CHANNEL_COUNT_V2.with(|count| count.set(self.saved.0));
        TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2.with(|count| count.set(self.saved.1));
        TRAINER_SCORER_CONSTRUCTION_COUNT_V2.with(|count| count.set(self.saved.2));
    }
}

#[cfg(test)]
pub(crate) fn trainer_construction_count_scope_v2() -> TrainerConstructionCountScopeV2 {
    let saved = (
        TRAINER_ASSOCIATION_CHANNEL_COUNT_V2.with(|count| count.replace(0)),
        TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2.with(|count| count.replace(0)),
        TRAINER_SCORER_CONSTRUCTION_COUNT_V2.with(|count| count.replace(0)),
    );
    TrainerConstructionCountScopeV2 {
        saved,
        thread_bound: std::marker::PhantomData,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativePolicyAssociationErrorV1 {
    BorrowConflict,
    AllocationFailed,
    ProducerPoisoned,
    MissingScoredDecision,
    BindingMismatch,
    LogitCountMismatch,
    LogitBitsMismatch,
    ValueBitsMismatch,
    SelectedIndexOutOfRange,
    ResidualScoredDecisions,
}

#[derive(Debug)]
struct NativePolicyScoredTrainingInputV1 {
    tensor: NativeFlatDecisionTensorV2,
    tape: NativePolicyPackedForwardTapeV1,
}

#[cfg(test)]
impl NativePolicyScoredTrainingInputV1 {
    fn corrupt_canonical_tensor_for_test_v1(&mut self) -> Result<(), ()> {
        if self.tensor.action_features.is_empty() {
            return Err(());
        }
        for value in &mut self.tensor.action_features {
            *value += 1.0;
            if !value.is_finite() {
                return Err(());
            }
        }
        Ok(())
    }
}

#[derive(Debug)]
struct NativeScoredDecisionAssociationV1 {
    binding: FlatDecisionBindingV2,
    training_input: NativePolicyScoredTrainingInputV1,
}

#[derive(Debug, Default)]
struct NativePolicyAssociationStateV1 {
    queue: VecDeque<NativeScoredDecisionAssociationV1>,
    poisoned: Option<NativePolicyAssociationErrorV1>,
    #[cfg(test)]
    pending_test_mutation: Option<NativePolicyAssociationTestMutationV1>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativePolicyAssociationTestMutationV1 {
    Binding,
    SelectedLogit,
    Value,
    ModelGeneration,
    CanonicalTensor,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativePolicyTrainRevalidationTestMutationV1 {
    ExpectedLogitCount { episode_offset: usize },
    Logit { episode_offset: usize },
    Value { episode_offset: usize },
}

#[derive(Clone, Debug)]
struct NativePolicyAssociationProducerV1 {
    shared: Rc<RefCell<NativePolicyAssociationStateV1>>,
}

#[derive(Clone, Debug)]
struct NativePolicyAssociationConsumerV1 {
    shared: Rc<RefCell<NativePolicyAssociationStateV1>>,
}

fn native_policy_association_channel_v1() -> (
    NativePolicyAssociationProducerV1,
    NativePolicyAssociationConsumerV1,
) {
    #[cfg(test)]
    TRAINER_ASSOCIATION_CHANNEL_COUNT_V2.with(|count| count.set(count.get() + 1));
    let shared = Rc::new(RefCell::new(NativePolicyAssociationStateV1::default()));
    (
        NativePolicyAssociationProducerV1 {
            shared: Rc::clone(&shared),
        },
        NativePolicyAssociationConsumerV1 { shared },
    )
}

impl NativePolicyAssociationProducerV1 {
    fn stage_chunk_v1(
        &self,
        chunk: Vec<NativeScoredDecisionAssociationV1>,
    ) -> Result<(), NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if shared.poisoned.is_some() {
            return Err(NativePolicyAssociationErrorV1::ProducerPoisoned);
        }

        // Reserve the complete chunk before the first queue mutation. Once
        // this succeeds, VecDeque::extend cannot expose a partial accepted
        // chunk through an allocation failure.
        shared
            .queue
            .try_reserve(chunk.len())
            .map_err(|_| NativePolicyAssociationErrorV1::AllocationFailed)?;
        shared.queue.extend(chunk);
        Ok(())
    }

    #[cfg(test)]
    fn set_test_mutation_v1(
        &self,
        mutation: NativePolicyAssociationTestMutationV1,
    ) -> Result<(), NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        shared.pending_test_mutation = Some(mutation);
        Ok(())
    }
}

impl NativePolicyAssociationConsumerV1 {
    fn pop_verified_v1(
        &self,
        event: &FlatScoredSelectedEventV2<'_>,
    ) -> Result<NativePolicyScoredTrainingInputV1, NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if let Some(error) = shared.poisoned {
            return Err(error);
        }
        let staged = match shared.queue.pop_front() {
            Some(staged) => staged,
            None => {
                shared.poisoned = Some(NativePolicyAssociationErrorV1::MissingScoredDecision);
                return Err(NativePolicyAssociationErrorV1::MissingScoredDecision);
            }
        };
        #[cfg(test)]
        let mut staged = staged;

        let selected_index = match usize::try_from(event.selected_index) {
            Ok(index) if index < event.raw_action_logits.len() => index,
            _ => {
                shared.poisoned = Some(NativePolicyAssociationErrorV1::SelectedIndexOutOfRange);
                return Err(NativePolicyAssociationErrorV1::SelectedIndexOutOfRange);
            }
        };
        #[cfg(test)]
        // The corruption hook is private to this module's rollback tests and
        // fires only after an entire scorer chunk has been accepted. Mutating
        // the sampled row here lets the test distinguish the selected-row
        // association check from the full-vector check.
        if let Some(mutation) = shared.pending_test_mutation.take() {
            match mutation {
                NativePolicyAssociationTestMutationV1::Binding => {
                    staged.binding.action_binding.episode_id ^= 1;
                }
                NativePolicyAssociationTestMutationV1::SelectedLogit => {
                    staged
                        .training_input
                        .tape
                        .corrupt_logit_for_test_v1(selected_index)
                        .map_err(|_| NativePolicyAssociationErrorV1::LogitCountMismatch)?;
                }
                NativePolicyAssociationTestMutationV1::Value => {
                    staged.training_input.tape.corrupt_value_for_test_v1();
                }
                NativePolicyAssociationTestMutationV1::ModelGeneration => {
                    staged
                        .training_input
                        .tape
                        .corrupt_model_generation_for_test_v1();
                }
                NativePolicyAssociationTestMutationV1::CanonicalTensor => {
                    staged
                        .training_input
                        .corrupt_canonical_tensor_for_test_v1()
                        .map_err(|_| NativePolicyAssociationErrorV1::LogitCountMismatch)?;
                }
            }
        }
        let tape_logits = staged.training_input.tape.logits_v1();
        let error = if staged.binding != event.binding {
            Some(NativePolicyAssociationErrorV1::BindingMismatch)
        } else if tape_logits.len() != event.raw_action_logits.len() {
            Some(NativePolicyAssociationErrorV1::LogitCountMismatch)
        } else if tape_logits[selected_index].to_bits()
            != event.raw_action_logits[selected_index].to_bits()
            || tape_logits
                .iter()
                .zip(event.raw_action_logits)
                .any(|(expected, actual)| expected.to_bits() != actual.to_bits())
        {
            Some(NativePolicyAssociationErrorV1::LogitBitsMismatch)
        } else if staged.training_input.tape.value_v1().to_bits() != event.predicted_value_bits {
            Some(NativePolicyAssociationErrorV1::ValueBitsMismatch)
        } else {
            None
        };
        if let Some(error) = error {
            shared.poisoned = Some(error);
            return Err(error);
        }
        Ok(staged.training_input)
    }

    fn finish_v1(&self) -> Result<(), NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if let Some(error) = shared.poisoned {
            return Err(error);
        }
        if !shared.queue.is_empty() {
            shared.poisoned = Some(NativePolicyAssociationErrorV1::ResidualScoredDecisions);
            return Err(NativePolicyAssociationErrorV1::ResidualScoredDecisions);
        }
        Ok(())
    }
}

// =============================================================================
// Capacity-experiment wide-net (kernel-policy-value-net-8w128) rollout-scoring
// sibling (CAPACITY-EXPERIMENT-CONTRACT-DRAFT.md Section 3). CudaBurnDense (the
// only backend the wide protocol trains under, see `train_grouped_candidate_wide_v1`)
// recomputes forward entirely device-side from the retained encoded tensor, so
// unlike the frozen path this scorer retains no backward-capable packed tape --
// only the forward OUTPUT bits (as the "transported" ground truth the CUDA
// bridge tolerance-checks against) alongside the canonical tensor. Sequential
// only (no forward-worker pool): mirrors the established
// `NativeCheckpointBatchScorerWideV1` (native_checkpoint_inference_v1.rs)
// evaluation-side precedent rather than the frozen pooled path, since wide
// training runs (K=64, single-digit updates) do not need the pooled path's
// throughput and the simpler shape is lower risk. `NativePolicyAssociationErrorV1`
// and `NativePolicyScorerFailureV1` are reused unchanged: both are already
// scoring-input-shape-agnostic. Purely additive; every frozen type/method above
// this marker is untouched.
// =============================================================================

#[derive(Debug)]
struct NativePolicyScoredTrainingInputWideV1 {
    tensor: NativeFlatDecisionTensorV2,
    output: NativePolicyValueOutputV1,
    model_generation_sha256: Arc<str>,
}

#[derive(Debug)]
struct NativeScoredDecisionAssociationWideV1 {
    binding: FlatDecisionBindingV2,
    training_input: NativePolicyScoredTrainingInputWideV1,
}

#[derive(Debug, Default)]
struct NativePolicyAssociationStateWideV1 {
    queue: VecDeque<NativeScoredDecisionAssociationWideV1>,
    poisoned: Option<NativePolicyAssociationErrorV1>,
}

#[derive(Clone, Debug)]
struct NativePolicyAssociationProducerWideV1 {
    shared: Rc<RefCell<NativePolicyAssociationStateWideV1>>,
}

#[derive(Clone, Debug)]
struct NativePolicyAssociationConsumerWideV1 {
    shared: Rc<RefCell<NativePolicyAssociationStateWideV1>>,
}

fn native_policy_association_channel_wide_v1() -> (
    NativePolicyAssociationProducerWideV1,
    NativePolicyAssociationConsumerWideV1,
) {
    #[cfg(test)]
    TRAINER_ASSOCIATION_CHANNEL_COUNT_V2.with(|count| count.set(count.get() + 1));
    let shared = Rc::new(RefCell::new(NativePolicyAssociationStateWideV1::default()));
    (
        NativePolicyAssociationProducerWideV1 {
            shared: Rc::clone(&shared),
        },
        NativePolicyAssociationConsumerWideV1 { shared },
    )
}

impl NativePolicyAssociationProducerWideV1 {
    fn stage_chunk_v1(
        &self,
        chunk: Vec<NativeScoredDecisionAssociationWideV1>,
    ) -> Result<(), NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if shared.poisoned.is_some() {
            return Err(NativePolicyAssociationErrorV1::ProducerPoisoned);
        }
        shared
            .queue
            .try_reserve(chunk.len())
            .map_err(|_| NativePolicyAssociationErrorV1::AllocationFailed)?;
        shared.queue.extend(chunk);
        Ok(())
    }
}

impl NativePolicyAssociationConsumerWideV1 {
    fn pop_verified_v1(
        &self,
        event: &FlatScoredSelectedEventV2<'_>,
    ) -> Result<NativePolicyScoredTrainingInputWideV1, NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if let Some(error) = shared.poisoned {
            return Err(error);
        }
        let staged = match shared.queue.pop_front() {
            Some(staged) => staged,
            None => {
                shared.poisoned = Some(NativePolicyAssociationErrorV1::MissingScoredDecision);
                return Err(NativePolicyAssociationErrorV1::MissingScoredDecision);
            }
        };
        let selected_index = match usize::try_from(event.selected_index) {
            Ok(index) if index < event.raw_action_logits.len() => index,
            _ => {
                shared.poisoned = Some(NativePolicyAssociationErrorV1::SelectedIndexOutOfRange);
                return Err(NativePolicyAssociationErrorV1::SelectedIndexOutOfRange);
            }
        };
        let tape_logits = &staged.training_input.output.logits;
        let error = if staged.binding != event.binding {
            Some(NativePolicyAssociationErrorV1::BindingMismatch)
        } else if tape_logits.len() != event.raw_action_logits.len() {
            Some(NativePolicyAssociationErrorV1::LogitCountMismatch)
        } else if tape_logits[selected_index].to_bits()
            != event.raw_action_logits[selected_index].to_bits()
            || tape_logits
                .iter()
                .zip(event.raw_action_logits)
                .any(|(expected, actual)| expected.to_bits() != actual.to_bits())
        {
            Some(NativePolicyAssociationErrorV1::LogitBitsMismatch)
        } else if staged.training_input.output.value.to_bits() != event.predicted_value_bits {
            Some(NativePolicyAssociationErrorV1::ValueBitsMismatch)
        } else {
            None
        };
        if let Some(error) = error {
            shared.poisoned = Some(error);
            return Err(error);
        }
        Ok(staged.training_input)
    }

    fn finish_v1(&self) -> Result<(), NativePolicyAssociationErrorV1> {
        let mut shared = self
            .shared
            .try_borrow_mut()
            .map_err(|_| NativePolicyAssociationErrorV1::BorrowConflict)?;
        if let Some(error) = shared.poisoned {
            return Err(error);
        }
        if !shared.queue.is_empty() {
            shared.poisoned = Some(NativePolicyAssociationErrorV1::ResidualScoredDecisions);
            return Err(NativePolicyAssociationErrorV1::ResidualScoredDecisions);
        }
        Ok(())
    }
}

struct NativePolicyBatchScorerWideV2 {
    model: NativePolicyValueNetWideV1,
    model_generation_sha256: Arc<str>,
    tensorizer: NativeFlatTensorizerV2,
    associations: NativePolicyAssociationProducerWideV1,
    last_failure: Option<NativePolicyScorerFailureV1>,
    accepted_batch_count: u64,
    accepted_decision_count: u64,
}

impl NativePolicyBatchScorerWideV2 {
    fn new_v1(
        model: &NativePolicyValueNetWideV1,
        associations: NativePolicyAssociationProducerWideV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        #[cfg(test)]
        TRAINER_SCORER_CONSTRUCTION_COUNT_V2.with(|count| count.set(count.get() + 1));
        model
            .validate_parameters_wide_v1()
            .map_err(NativePolicyTrainErrorV1::Model)?;
        Ok(Self {
            model: model.clone(),
            model_generation_sha256: Arc::from(model.parameter_manifest_sha256_wide_v1()),
            tensorizer: NativeFlatTensorizerV2::new(),
            associations,
            last_failure: None,
            accepted_batch_count: 0,
            accepted_decision_count: 0,
        })
    }

    fn score_decisions_scalar_v1(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logit_count: usize,
        candidate_logits: &mut Vec<f32>,
        candidate_values: &mut Vec<f32>,
        candidate_associations: &mut Vec<NativeScoredDecisionAssociationWideV1>,
    ) -> Result<(), NativePolicyScorerFailureV1> {
        for decision_index in 0..batch.decision_count() {
            let decision = batch
                .decision(decision_index)
                .ok_or(NativePolicyScorerFailureV1::MissingDecision)?;
            let binding = batch
                .binding(decision_index)
                .ok_or(NativePolicyScorerFailureV1::MissingDecision)?;
            let begin = batch.action_offsets()[decision_index];
            let end = batch.action_offsets()[decision_index + 1];
            if end < begin || end > action_logit_count || end - begin != decision.actions().len() {
                return Err(NativePolicyScorerFailureV1::OutputShape);
            }

            let mut tensor = NativeFlatDecisionTensorV2::default();
            self.tensorizer
                .fill(decision, &mut tensor)
                .map_err(NativePolicyScorerFailureV1::Tensor)?;
            let output = self
                .model
                .forward_wide_v1(native_encoded_decision_view_v1(&tensor))
                .map_err(NativePolicyTrainErrorV1::Model)
                .map_err(NativePolicyScorerFailureV1::PackedForward)?;
            if output.logits.len() != end - begin || !output.value.is_finite() {
                return Err(NativePolicyScorerFailureV1::OutputShape);
            }
            candidate_logits.extend_from_slice(&output.logits);
            candidate_values.push(output.value);
            candidate_associations.push(NativeScoredDecisionAssociationWideV1 {
                binding,
                training_input: NativePolicyScoredTrainingInputWideV1 {
                    tensor,
                    output,
                    model_generation_sha256: self.model_generation_sha256.clone(),
                },
            });
        }
        Ok(())
    }

    fn score_chunk_v1(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), NativePolicyScorerFailureV1> {
        let contract = batch.contract();
        if contract != expected_scorer_contract(contract.card_db_hash) {
            return Err(NativePolicyScorerFailureV1::Contract);
        }
        if batch.decision_count() == 0
            || values.len() != batch.decision_count()
            || action_logits.len() != batch.total_action_count()
            || action_logits.is_empty()
            || batch.action_offsets().len() != batch.decision_count() + 1
        {
            return Err(NativePolicyScorerFailureV1::OutputShape);
        }
        let next_batch_count = self
            .accepted_batch_count
            .checked_add(1)
            .ok_or(NativePolicyScorerFailureV1::CounterOverflow)?;
        let next_decision_count = self
            .accepted_decision_count
            .checked_add(
                u64::try_from(batch.decision_count())
                    .map_err(|_| NativePolicyScorerFailureV1::CounterOverflow)?,
            )
            .ok_or(NativePolicyScorerFailureV1::CounterOverflow)?;

        let mut candidate_logits = Vec::new();
        candidate_logits
            .try_reserve_exact(action_logits.len())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut candidate_values = Vec::new();
        candidate_values
            .try_reserve_exact(values.len())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut candidate_associations = Vec::new();
        candidate_associations
            .try_reserve_exact(batch.decision_count())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;

        self.score_decisions_scalar_v1(
            batch,
            action_logits.len(),
            &mut candidate_logits,
            &mut candidate_values,
            &mut candidate_associations,
        )?;
        if candidate_logits.len() != action_logits.len() || candidate_values.len() != values.len() {
            return Err(NativePolicyScorerFailureV1::OutputShape);
        }

        self.associations
            .stage_chunk_v1(candidate_associations)
            .map_err(NativePolicyScorerFailureV1::Association)?;
        action_logits.copy_from_slice(&candidate_logits);
        values.copy_from_slice(&candidate_values);
        self.accepted_batch_count = next_batch_count;
        self.accepted_decision_count = next_decision_count;
        Ok(())
    }
}

impl FlatBatchScorerV2 for NativePolicyBatchScorerWideV2 {
    fn score_batch_v2(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV2> {
        match self.score_chunk_v1(batch, action_logits, values) {
            Ok(()) => Ok(()),
            Err(error) => {
                let code = error.code_v1();
                if self.last_failure.is_none() {
                    self.last_failure = Some(error);
                }
                Err(FlatBatchScorerErrorV2::new(code))
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NativePolicyScorerFailureV1 {
    Contract,
    OutputShape,
    MissingDecision,
    Tensor(NativeFlatTensorErrorV2),
    PackedForward(NativePolicyTrainErrorV1),
    ForwardWorker,
    Association(NativePolicyAssociationErrorV1),
    CounterOverflow,
}

impl NativePolicyScorerFailureV1 {
    const fn code_v1(&self) -> u32 {
        match self {
            Self::Contract => NATIVE_POLICY_SCORER_CONTRACT_CODE_V1,
            Self::OutputShape => NATIVE_POLICY_SCORER_OUTPUT_SHAPE_CODE_V1,
            Self::MissingDecision => NATIVE_POLICY_SCORER_DECISION_CODE_V1,
            Self::Tensor(_) => NATIVE_POLICY_SCORER_TENSOR_CODE_V1,
            Self::PackedForward(_) => NATIVE_POLICY_SCORER_MODEL_CODE_V1,
            Self::ForwardWorker => NATIVE_POLICY_SCORER_MODEL_CODE_V1,
            Self::Association(_) => NATIVE_POLICY_SCORER_ASSOCIATION_CODE_V1,
            Self::CounterOverflow => NATIVE_POLICY_SCORER_COUNTER_CODE_V1,
        }
    }
}

/// The batch is split into at most this many chunk tasks. Chunking bounds the
/// number of parked worker threads woken per scored batch: at the observed
/// mean batch widths (~16-32 decisions) per-decision tasks spend more broker
/// wall on wakeup cascades than on scoring work.
const NATIVE_POLICY_FORWARD_CHUNK_TARGET_V1: usize = 8;

struct NativePolicyForwardTaskDecisionV1 {
    ordinal: usize,
    packet: ValidatedOwnedFlatScoringDecisionV2,
    #[cfg(test)]
    force_panic: bool,
}

struct NativePolicyForwardTaskV1 {
    decisions: Vec<NativePolicyForwardTaskDecisionV1>,
}

struct NativePolicyForwardResultV1 {
    ordinal: usize,
    tensor: NativeFlatDecisionTensorV2,
    tape: Option<NativePolicyPackedForwardTapeV1>,
    tensor_error: Option<NativeFlatTensorErrorV2>,
    error: Option<NativePolicyTrainErrorV1>,
    panicked: bool,
}

enum NativePolicyForwardTaskErrorV1 {
    Tensor(NativeFlatTensorErrorV2),
    Forward(NativePolicyTrainErrorV1),
}

/// Per-update bounded workers for independent CPU tensorize+forward. Each
/// worker owns its tensorizer and sees only an owned validated packet clone
/// and one immutable parameter snapshot; encoding is decision-pure, so
/// worker-local tensorizers reproduce the broker's bytes bit-exactly (the
/// trainer's recompute revalidation depends on and proves the same property).
/// Result publication stays on the broker thread, reassembled by input
/// ordinal before any caller-visible slice or association is changed.
struct NativePolicyForwardPoolV1 {
    task_sender: Option<mpsc::SyncSender<NativePolicyForwardTaskV1>>,
    result_receiver: mpsc::Receiver<NativePolicyForwardResultV1>,
    workers: Vec<JoinHandle<()>>,
}

impl NativePolicyForwardPoolV1 {
    fn try_new_v1(
        builder: Arc<NativePolicyPackedForwardBuilderV1>,
        worker_count: usize,
    ) -> Option<Self> {
        if worker_count < 2 {
            return None;
        }
        let (task_sender, task_receiver) =
            mpsc::sync_channel::<NativePolicyForwardTaskV1>(worker_count);
        let task_receiver = Arc::new(Mutex::new(task_receiver));
        let (result_sender, result_receiver) = mpsc::channel();
        let mut workers = Vec::<JoinHandle<()>>::with_capacity(worker_count);
        for worker_index in 0..worker_count {
            let worker_builder = Arc::clone(&builder);
            let worker_tasks = Arc::clone(&task_receiver);
            let worker_results = result_sender.clone();
            let handle = match thread::Builder::new()
                .name(format!("native-policy-forward-{worker_index}"))
                .spawn(move || {
                    let mut worker_tensorizer = NativeFlatTensorizerV2::new();
                    'tasks: loop {
                        let task = {
                            let receiver = match worker_tasks.lock() {
                                Ok(receiver) => receiver,
                                Err(_) => break,
                            };
                            match receiver.recv() {
                                Ok(task) => task,
                                Err(_) => break,
                            }
                        };
                        for decision in task.decisions {
                            let ordinal = decision.ordinal;
                            let mut tensor = NativeFlatDecisionTensorV2::default();
                            let completed = catch_unwind(AssertUnwindSafe(|| {
                                #[cfg(test)]
                                if decision.force_panic {
                                    panic!("injected native policy forward worker panic");
                                }
                                match worker_tensorizer
                                    .fill(decision.packet.scorer_view_v1(), &mut tensor)
                                {
                                    Ok(()) => {
                                        #[cfg(feature = "tensorize-cost-profile-v1")]
                                        let _profile = crate::native_flat_tensorizer_v2::cost_profile_v1::Span::new(
                                            &crate::native_flat_tensorizer_v2::cost_profile_v1::FORWARD,
                                        );
                                        worker_builder
                                            .forward_v1(native_encoded_decision_view_v1(&tensor))
                                            .map_err(NativePolicyForwardTaskErrorV1::Forward)
                                    }
                                    Err(error) => {
                                        Err(NativePolicyForwardTaskErrorV1::Tensor(error))
                                    }
                                }
                            }));
                            let (tape, tensor_error, error, panicked) = match completed {
                                Ok(Ok(tape)) => (Some(tape), None, None, false),
                                Ok(Err(NativePolicyForwardTaskErrorV1::Forward(error))) => {
                                    (None, None, Some(error), false)
                                }
                                Ok(Err(NativePolicyForwardTaskErrorV1::Tensor(error))) => {
                                    (None, Some(error), None, false)
                                }
                                Err(_) => (None, None, None, true),
                            };
                            if worker_results
                                .send(NativePolicyForwardResultV1 {
                                    ordinal,
                                    tensor,
                                    tape,
                                    tensor_error,
                                    error,
                                    panicked,
                                })
                                .is_err()
                            {
                                break 'tasks;
                            }
                        }
                    }
                }) {
                Ok(handle) => handle,
                Err(_) => {
                    drop(task_sender);
                    drop(result_sender);
                    for worker in workers {
                        let _ = worker.join();
                    }
                    return None;
                }
            };
            workers.push(handle);
        }
        drop(result_sender);
        Some(Self {
            task_sender: Some(task_sender),
            result_receiver,
            workers,
        })
    }

    fn submit_v1(&self, task: NativePolicyForwardTaskV1) -> Result<(), ()> {
        self.task_sender
            .as_ref()
            .ok_or(())?
            .send(task)
            .map_err(|_| ())
    }

    fn receive_v1(&self) -> Result<NativePolicyForwardResultV1, ()> {
        self.result_receiver.recv().map_err(|_| ())
    }
}

impl Drop for NativePolicyForwardPoolV1 {
    fn drop(&mut self) {
        drop(self.task_sender.take());
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// Production V2 scorer backed by the exact native thirteen-tensor encoder and
/// native policy/value network. It owns one immutable parameter snapshot for
/// the update so every scored decision can retain the exact backward tape.
struct NativePolicyBatchScorerV2 {
    forward_builder: Arc<NativePolicyPackedForwardBuilderV1>,
    forward_pool: Option<NativePolicyForwardPoolV1>,
    tensorizer: NativeFlatTensorizerV2,
    associations: NativePolicyAssociationProducerV1,
    last_failure: Option<NativePolicyScorerFailureV1>,
    accepted_batch_count: u64,
    accepted_decision_count: u64,
    #[cfg(test)]
    force_next_parallel_worker_panic: bool,
}

impl NativePolicyBatchScorerV2 {
    fn new_v1(
        model: &NativePolicyValueNetV1,
        associations: NativePolicyAssociationProducerV1,
        forward_worker_limit: usize,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        // The scorer constructor can spawn forward workers, so its
        // construction is itself a counted side effect for ordering proofs.
        #[cfg(test)]
        TRAINER_SCORER_CONSTRUCTION_COUNT_V2.with(|count| count.set(count.get() + 1));
        let forward_builder = Arc::new(NativePolicyPackedForwardBuilderV1::from_model_v1(model)?);
        let available_workers = thread::available_parallelism()
            .map(|parallelism| parallelism.get())
            .unwrap_or(1);
        let forward_pool = NativePolicyForwardPoolV1::try_new_v1(
            Arc::clone(&forward_builder),
            forward_worker_limit.min(available_workers),
        );
        Ok(Self {
            forward_builder,
            forward_pool,
            tensorizer: NativeFlatTensorizerV2::new(),
            associations,
            last_failure: None,
            accepted_batch_count: 0,
            accepted_decision_count: 0,
            #[cfg(test)]
            force_next_parallel_worker_panic: false,
        })
    }

    fn score_decisions_scalar_v1(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logit_count: usize,
        candidate_logits: &mut Vec<f32>,
        candidate_values: &mut Vec<f32>,
        candidate_associations: &mut Vec<NativeScoredDecisionAssociationV1>,
    ) -> Result<(), NativePolicyScorerFailureV1> {
        for decision_index in 0..batch.decision_count() {
            let decision = batch
                .decision(decision_index)
                .ok_or(NativePolicyScorerFailureV1::MissingDecision)?;
            let binding = batch
                .binding(decision_index)
                .ok_or(NativePolicyScorerFailureV1::MissingDecision)?;
            let begin = batch.action_offsets()[decision_index];
            let end = batch.action_offsets()[decision_index + 1];
            if end < begin || end > action_logit_count || end - begin != decision.actions().len() {
                return Err(NativePolicyScorerFailureV1::OutputShape);
            }

            let mut tensor = NativeFlatDecisionTensorV2::default();
            self.tensorizer
                .fill(decision, &mut tensor)
                .map_err(NativePolicyScorerFailureV1::Tensor)?;
            let tape = self
                .forward_builder
                .forward_v1(native_encoded_decision_view_v1(&tensor))
                .map_err(NativePolicyScorerFailureV1::PackedForward)?;
            if tape.logits_v1().len() != end - begin || !tape.value_v1().is_finite() {
                return Err(NativePolicyScorerFailureV1::OutputShape);
            }
            candidate_logits.extend_from_slice(tape.logits_v1());
            candidate_values.push(tape.value_v1());
            candidate_associations.push(NativeScoredDecisionAssociationV1 {
                binding,
                training_input: NativePolicyScoredTrainingInputV1 { tensor, tape },
            });
        }
        Ok(())
    }

    fn score_decisions_parallel_v1(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logit_count: usize,
        candidate_logits: &mut Vec<f32>,
        candidate_values: &mut Vec<f32>,
        candidate_associations: &mut Vec<NativeScoredDecisionAssociationV1>,
    ) -> Result<(), NativePolicyScorerFailureV1> {
        let pool = self
            .forward_pool
            .as_ref()
            .ok_or(NativePolicyScorerFailureV1::ForwardWorker)?;
        #[cfg(test)]
        let force_worker_panic = std::mem::take(&mut self.force_next_parallel_worker_panic);
        let mut bindings = Vec::new();
        bindings
            .try_reserve_exact(batch.decision_count())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut expected_logit_counts = Vec::new();
        expected_logit_counts
            .try_reserve_exact(batch.decision_count())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut submitted = 0usize;
        let mut synchronous_failure = None;

        // Submitting one chunk instead of one task per decision bounds the
        // parked-worker wakeups per batch. A flush commits its whole chunk:
        // bindings and the submitted count advance only after the pool accepts
        // the task, so collection never waits on decisions that never ran, and
        // every decision validated before a broker-side failure is still
        // scored, exactly as per-decision submission behaved.
        fn flush_chunk_v1(
            pool: &NativePolicyForwardPoolV1,
            pending_decisions: &mut Vec<NativePolicyForwardTaskDecisionV1>,
            pending_metadata: &mut Vec<(FlatDecisionBindingV2, usize)>,
            bindings: &mut Vec<FlatDecisionBindingV2>,
            expected_logit_counts: &mut Vec<usize>,
            submitted: &mut usize,
        ) -> Result<(), ()> {
            if pending_decisions.is_empty() {
                return Ok(());
            }
            let count = pending_decisions.len();
            pool.submit_v1(NativePolicyForwardTaskV1 {
                decisions: std::mem::take(pending_decisions),
            })?;
            for (binding, expected) in pending_metadata.drain(..) {
                bindings.push(binding);
                expected_logit_counts.push(expected);
            }
            *submitted += count;
            Ok(())
        }
        let chunk_capacity = batch
            .decision_count()
            .div_ceil(NATIVE_POLICY_FORWARD_CHUNK_TARGET_V1)
            .max(1);
        let mut pending_decisions =
            Vec::<NativePolicyForwardTaskDecisionV1>::with_capacity(chunk_capacity);
        let mut pending_metadata =
            Vec::<(FlatDecisionBindingV2, usize)>::with_capacity(chunk_capacity);
        macro_rules! flush_pending_v1 {
            () => {
                flush_chunk_v1(
                    pool,
                    &mut pending_decisions,
                    &mut pending_metadata,
                    &mut bindings,
                    &mut expected_logit_counts,
                    &mut submitted,
                )
            };
        }

        for decision_index in 0..batch.decision_count() {
            #[cfg(test)]
            // Pair the injected ordinal-zero worker panic with a later
            // broker-thread failure. The failure witness then proves that
            // parallel collection retains the scalar path's first-ordinal
            // precedence instead of returning the failure observed first in
            // wall-clock order.
            if force_worker_panic && decision_index == 1 {
                synchronous_failure = Some(if flush_pending_v1!().is_err() {
                    NativePolicyScorerFailureV1::ForwardWorker
                } else {
                    NativePolicyScorerFailureV1::OutputShape
                });
                break;
            }
            let decision = match batch.decision(decision_index) {
                Some(decision) => decision,
                None => {
                    synchronous_failure = Some(if flush_pending_v1!().is_err() {
                        NativePolicyScorerFailureV1::ForwardWorker
                    } else {
                        NativePolicyScorerFailureV1::MissingDecision
                    });
                    break;
                }
            };
            let binding = match batch.binding(decision_index) {
                Some(binding) => binding,
                None => {
                    synchronous_failure = Some(if flush_pending_v1!().is_err() {
                        NativePolicyScorerFailureV1::ForwardWorker
                    } else {
                        NativePolicyScorerFailureV1::MissingDecision
                    });
                    break;
                }
            };
            let begin = batch.action_offsets()[decision_index];
            let end = batch.action_offsets()[decision_index + 1];
            if end < begin || end > action_logit_count || end - begin != decision.actions().len() {
                synchronous_failure = Some(if flush_pending_v1!().is_err() {
                    NativePolicyScorerFailureV1::ForwardWorker
                } else {
                    NativePolicyScorerFailureV1::OutputShape
                });
                break;
            }
            let packet = match batch.cloned_validated_packet(decision_index) {
                Some(packet) => packet,
                None => {
                    synchronous_failure = Some(if flush_pending_v1!().is_err() {
                        NativePolicyScorerFailureV1::ForwardWorker
                    } else {
                        NativePolicyScorerFailureV1::MissingDecision
                    });
                    break;
                }
            };
            pending_decisions.push(NativePolicyForwardTaskDecisionV1 {
                ordinal: decision_index,
                packet,
                #[cfg(test)]
                force_panic: force_worker_panic && decision_index == 0,
            });
            pending_metadata.push((binding, end - begin));
            if pending_decisions.len() == chunk_capacity && flush_pending_v1!().is_err() {
                synchronous_failure = Some(NativePolicyScorerFailureV1::ForwardWorker);
                break;
            }
        }
        if synchronous_failure.is_none() && flush_pending_v1!().is_err() {
            synchronous_failure = Some(NativePolicyScorerFailureV1::ForwardWorker);
        }

        let mut result_slots = (0..submitted)
            .map(|_| None)
            .collect::<Vec<Option<NativePolicyForwardResultV1>>>();
        let mut pool_protocol_failed = false;
        for _ in 0..submitted {
            match pool.receive_v1() {
                Ok(result)
                    if result.ordinal < submitted && result_slots[result.ordinal].is_none() =>
                {
                    let ordinal = result.ordinal;
                    result_slots[ordinal] = Some(result);
                }
                Ok(_) => pool_protocol_failed = true,
                Err(()) => {
                    pool_protocol_failed = true;
                    break;
                }
            }
        }

        for ((binding, expected_logit_count), slot) in bindings
            .into_iter()
            .zip(expected_logit_counts)
            .zip(result_slots)
        {
            let (tensor, tape) = match slot {
                Some(result) if result.panicked => {
                    return Err(NativePolicyScorerFailureV1::ForwardWorker);
                }
                Some(mut result) => {
                    if let Some(error) = result.tensor_error.take() {
                        if result.tape.is_some() || result.error.is_some() {
                            return Err(NativePolicyScorerFailureV1::ForwardWorker);
                        }
                        return Err(NativePolicyScorerFailureV1::Tensor(error));
                    }
                    let tape = match (result.tape.take(), result.error.take()) {
                        (Some(tape), None) => tape,
                        (None, Some(error)) => {
                            return Err(NativePolicyScorerFailureV1::PackedForward(error));
                        }
                        _ => return Err(NativePolicyScorerFailureV1::ForwardWorker),
                    };
                    (result.tensor, tape)
                }
                None => return Err(NativePolicyScorerFailureV1::ForwardWorker),
            };
            if tape.logits_v1().len() != expected_logit_count || !tape.value_v1().is_finite() {
                return Err(NativePolicyScorerFailureV1::OutputShape);
            }
            candidate_logits.extend_from_slice(tape.logits_v1());
            candidate_values.push(tape.value_v1());
            candidate_associations.push(NativeScoredDecisionAssociationV1 {
                binding,
                training_input: NativePolicyScoredTrainingInputV1 { tensor, tape },
            });
        }
        if pool_protocol_failed {
            return Err(NativePolicyScorerFailureV1::ForwardWorker);
        }
        if let Some(error) = synchronous_failure {
            return Err(error);
        }
        if submitted != batch.decision_count() {
            return Err(NativePolicyScorerFailureV1::ForwardWorker);
        }
        Ok(())
    }

    fn score_chunk_v1(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), NativePolicyScorerFailureV1> {
        let contract = batch.contract();
        if contract != expected_scorer_contract(contract.card_db_hash) {
            return Err(NativePolicyScorerFailureV1::Contract);
        }
        if batch.decision_count() == 0
            || values.len() != batch.decision_count()
            || action_logits.len() != batch.total_action_count()
            || action_logits.is_empty()
            || batch.action_offsets().len() != batch.decision_count() + 1
        {
            return Err(NativePolicyScorerFailureV1::OutputShape);
        }
        let next_batch_count = self
            .accepted_batch_count
            .checked_add(1)
            .ok_or(NativePolicyScorerFailureV1::CounterOverflow)?;
        let next_decision_count = self
            .accepted_decision_count
            .checked_add(
                u64::try_from(batch.decision_count())
                    .map_err(|_| NativePolicyScorerFailureV1::CounterOverflow)?,
            )
            .ok_or(NativePolicyScorerFailureV1::CounterOverflow)?;

        let mut candidate_logits = Vec::new();
        candidate_logits
            .try_reserve_exact(action_logits.len())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut candidate_values = Vec::new();
        candidate_values
            .try_reserve_exact(values.len())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;
        let mut candidate_associations = Vec::new();
        candidate_associations
            .try_reserve_exact(batch.decision_count())
            .map_err(|_| NativePolicyScorerFailureV1::OutputShape)?;

        if self.forward_pool.is_some() && batch.decision_count() > 1 {
            self.score_decisions_parallel_v1(
                batch,
                action_logits.len(),
                &mut candidate_logits,
                &mut candidate_values,
                &mut candidate_associations,
            )?;
        } else {
            self.score_decisions_scalar_v1(
                batch,
                action_logits.len(),
                &mut candidate_logits,
                &mut candidate_values,
                &mut candidate_associations,
            )?;
        }
        if candidate_logits.len() != action_logits.len() || candidate_values.len() != values.len() {
            return Err(NativePolicyScorerFailureV1::OutputShape);
        }

        // Queue publication is the only fallible operation after all model
        // outputs exist. It reserves and commits the whole chunk before the
        // infallible caller-slice copies and scorer counters become visible.
        self.associations
            .stage_chunk_v1(candidate_associations)
            .map_err(NativePolicyScorerFailureV1::Association)?;
        action_logits.copy_from_slice(&candidate_logits);
        values.copy_from_slice(&candidate_values);
        self.accepted_batch_count = next_batch_count;
        self.accepted_decision_count = next_decision_count;
        Ok(())
    }
}

impl FlatBatchScorerV2 for NativePolicyBatchScorerV2 {
    fn score_batch_v2(
        &mut self,
        batch: &FlatScoringBatchViewV2<'_>,
        action_logits: &mut [f32],
        values: &mut [f32],
    ) -> Result<(), FlatBatchScorerErrorV2> {
        match self.score_chunk_v1(batch, action_logits, values) {
            Ok(()) => Ok(()),
            Err(error) => {
                let code = error.code_v1();
                if self.last_failure.is_none() {
                    self.last_failure = Some(error);
                }
                Err(FlatBatchScorerErrorV2::new(code))
            }
        }
    }
}

fn native_encoded_decision_view_v1(
    tensor: &NativeFlatDecisionTensorV2,
) -> NativeEncodedDecisionViewV1<'_> {
    NativeEncodedDecisionViewV1::from_slices_unvalidated(
        NativeEncodedDecisionSchemaV1::contract_v1(),
        &tensor.state,
        &tensor.object_features,
        &tensor.object_card_ids,
        &tensor.object_groups,
        &tensor.object_node_ids,
        &tensor.edge_features,
        &tensor.edge_source_indices,
        &tensor.edge_target_indices,
        &tensor.action_features,
        &tensor.action_ref_features,
        &tensor.action_ref_card_ids,
        &tensor.action_ref_action_indices,
        &tensor.action_ref_node_indices,
    )
}

type NativePolicyGroupedTrajectoryV1 =
    FlatGroupedTrajectoryBatchCore<FlatDecisionBindingV2, NativePolicyScoredTrainingInputV1>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativePolicyTrajectoryErrorV1 {
    Association(NativePolicyAssociationErrorV1),
    Grouping(FlatPhysicalTrajectoryErrorV2),
    FullTrajectoryReceiptInvariant(&'static str),
}

/// The one production receipt-only terminal validation both trainer
/// observers apply before any core grouping or association work: exhaustive
/// variant diagonal, V2-only fact validation, and the schedule/common-fact
/// binding, in that frozen order.
fn validate_native_terminal_trajectory_receipt_v1(
    receipt: &NativeTrainingTrajectoryReceiptV2,
    expected_environment: NativeRunEnvironmentTrajectoryContractV1,
    expected_deck_ids: &SessionDeckIdsV1,
    expected_deck_hashes: SessionDeckHashesV1,
    base_seed: u64,
    event: &FlatScoredTerminalEventV2,
    prior_receipts: &[NativeTrainingTrajectoryReceiptV2],
) -> Result<(), NativePolicyTrajectoryErrorV1> {
    // The receipt variant must match the expected sealed contract before
    // any common accessor is trusted; a mixed receipt vector cannot pass.
    // Exhaustive on purpose: a future third mode variant must fail
    // compilation here rather than silently map to Legacy.
    let expected_v2 = match expected_environment {
        NativeRunEnvironmentTrajectoryContractV1::LegacyV1 => false,
        NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2 => true,
    };
    if receipt.is_environment_randomization_v2() != expected_v2 {
        return Err(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "native terminal trajectory receipt variant does not match the sealed contract",
            ),
        );
    }
    // V2-only facts are validated, not merely present: the pair index must
    // be the episode's own pair and the catalog-resolved physical bindings
    // must equal the ordered configured deck IDs, while a legacy receipt
    // must project no V2-only fact at all.
    if expected_v2 {
        if receipt.pair_index_v2() != Some(event.terminal.episode_id / 2) {
            return Err(
                NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                    "native terminal trajectory receipt pair index is not its own pair",
                ),
            );
        }
        match receipt.deck_ids_v2() {
            Some(receipt_deck_ids) => {
                if receipt_deck_ids[0] != expected_deck_ids[0]
                    || receipt_deck_ids[1] != expected_deck_ids[1]
                {
                    return Err(
                        NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                            "native terminal trajectory receipt deck bindings drifted",
                        ),
                    );
                }
            }
            None => {
                return Err(
                    NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                        "native terminal trajectory receipt deck bindings drifted",
                    ),
                );
            }
        }
    } else if receipt.pair_index_v2().is_some() || receipt.deck_ids_v2().is_some() {
        return Err(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "a legacy trajectory receipt must project no V2-only fact",
            ),
        );
    }
    let expected_schedule =
        native_trainer_episode_schedule_v1(base_seed, event.terminal.episode_id).map_err(|_| {
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "native terminal schedule provenance cannot be reconstructed",
            )
        })?;
    if receipt.episode_index() != event.terminal.episode_id
        || receipt.environment_seed() != expected_schedule.environment_seed
        || receipt.learner_seat() != expected_schedule.learner_seat
        || receipt.deck_hashes() != expected_deck_hashes
        || receipt.policy_step_count() != event.terminal.policy_step_count
        || receipt.physical_decision_count() != event.terminal.physical_decision_count
        || receipt.learner_policy_step_count() != event.learner_action_count
        || prior_receipts
            .iter()
            .any(|prior| prior.episode_index() == receipt.episode_index())
    {
        return Err(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "native terminal trajectory receipt does not match its terminal",
            ),
        );
    }
    Ok(())
}

#[derive(Debug)]
struct NativePolicyObservedTrajectoryV1 {
    grouped: NativePolicyGroupedTrajectoryV1,
    full_trajectory_receipts: Vec<NativeTrainingTrajectoryReceiptV2>,
}

#[derive(Debug)]
struct NativePolicyTrajectoryObserverV1 {
    core: FlatPhysicalTrajectoryObserverCore<
        FlatDecisionBindingV2,
        NativePolicyScoredTrainingInputV1,
    >,
    associations: NativePolicyAssociationConsumerV1,
    base_seed: u64,
    expected_deck_ids: SessionDeckIdsV1,
    expected_deck_hashes: SessionDeckHashesV1,
    expected_environment: NativeRunEnvironmentTrajectoryContractV1,
    full_trajectory_receipts: Vec<NativeTrainingTrajectoryReceiptV2>,
}

impl NativePolicyTrajectoryObserverV1 {
    fn new_v1(
        first_episode_id: u64,
        episode_count: u64,
        base_seed: u64,
        expected_deck_ids: SessionDeckIdsV1,
        expected_deck_hashes: SessionDeckHashesV1,
        expected_environment: NativeRunEnvironmentTrajectoryContractV1,
        associations: NativePolicyAssociationConsumerV1,
    ) -> Result<Self, NativePolicyTrajectoryErrorV1> {
        #[cfg(test)]
        TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2.with(|count| count.set(count.get() + 1));
        let core =
            FlatPhysicalTrajectoryObserverCore::new_episode_parity(first_episode_id, episode_count)
                .map_err(|error| {
                    NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(
                        error,
                    ))
                })?;
        let receipt_capacity = usize::try_from(episode_count).map_err(|_| {
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "episode count does not fit receipt storage",
            )
        })?;
        Ok(Self {
            core,
            associations,
            base_seed,
            expected_deck_ids,
            expected_deck_hashes,
            expected_environment,
            full_trajectory_receipts: Vec::with_capacity(receipt_capacity),
        })
    }
}

impl FlatScoredTrajectoryObserverV2 for NativePolicyTrajectoryObserverV1 {
    type Error = NativePolicyTrajectoryErrorV1;
    type Output = NativePolicyObservedTrajectoryV1;

    fn observe_selected_v2(
        &mut self,
        event: FlatScoredSelectedEventV2<'_>,
    ) -> Result<(), Self::Error> {
        let binding_matches = selected_binding_matches(&event);
        let training_input = self
            .associations
            .pop_verified_v1(&event)
            .map_err(NativePolicyTrajectoryErrorV1::Association)?;
        let scorer_action_count = training_input.tape.logits_v1().len();
        self.core
            .observe_selected(
                FlatSelectedSampleCore {
                    expected: event.expected,
                    binding: event.binding,
                    binding_matches,
                    learner_ordinal: event.learner_ordinal,
                    action_seed: event.action_seed,
                    selected_index: event.selected_index,
                    raw_action_logits: event.raw_action_logits,
                    scorer_action_count,
                    predicted_value_bits: event.predicted_value_bits,
                },
                || training_input,
            )
            .map_err(|error| {
                NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
            })
    }

    fn observe_terminal_v2(&mut self, event: FlatScoredTerminalEventV2) -> Result<(), Self::Error> {
        let receipt = event.native_full_trajectory_receipt.ok_or(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "native terminal is missing its full trajectory receipt",
            ),
        )?;
        validate_native_terminal_trajectory_receipt_v1(
            &receipt,
            self.expected_environment,
            &self.expected_deck_ids,
            self.expected_deck_hashes,
            self.base_seed,
            &event,
            &self.full_trajectory_receipts,
        )?;
        self.core
            .observe_terminal(FlatTerminalSampleCore {
                terminal: event.terminal,
                learner_action_count: event.learner_action_count,
                learner_trace_hash: event.learner_trace_hash,
            })
            .map_err(|error| {
                NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
            })?;
        self.full_trajectory_receipts.push(receipt);
        Ok(())
    }

    fn finish_v2(self) -> Result<Self::Output, Self::Error> {
        let Self {
            core,
            associations,
            base_seed: _,
            expected_deck_ids: _,
            expected_deck_hashes: _,
            expected_environment: _,
            full_trajectory_receipts,
        } = self;
        associations
            .finish_v1()
            .map_err(NativePolicyTrajectoryErrorV1::Association)?;
        let grouped = core.finish().map_err(|error| {
            NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
        })?;
        validate_full_trajectory_receipts_v1(&grouped, &full_trajectory_receipts)?;
        Ok(NativePolicyObservedTrajectoryV1 {
            grouped,
            full_trajectory_receipts,
        })
    }
}

// Generic over the scoring-input type: every field this function touches
// comes from the shape-neutral `FlatGroupedTrajectoryBatchCore`/
// `FlatGroupedEpisodeCore` core (episode/terminal bookkeeping), never from
// the scoring-input payload itself, so this one definition serves both the
// frozen and the capacity-experiment wide-net trajectory (task item 3's
// wide observer, below). Monomorphizes to byte-identical code at the
// existing frozen call site; behavior there is unchanged.
fn validate_full_trajectory_receipts_v1<Input>(
    grouped: &FlatGroupedTrajectoryBatchCore<FlatDecisionBindingV2, Input>,
    receipts: &[NativeTrainingTrajectoryReceiptV2],
) -> Result<(), NativePolicyTrajectoryErrorV1> {
    if receipts.len() != grouped.episodes.len() {
        return Err(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "trajectory receipt count does not match grouped episodes",
            ),
        );
    }
    for episode in &grouped.episodes {
        let mut matches = receipts
            .iter()
            .filter(|receipt| receipt.episode_index() == episode.episode_id);
        let receipt = matches.next().ok_or(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "grouped episode has no trajectory receipt",
            ),
        )?;
        if matches.next().is_some()
            || receipt.learner_seat() != episode.learner_seat
            || receipt.policy_step_count() != episode.terminal.policy_step_count
            || receipt.physical_decision_count() != episode.terminal.physical_decision_count
            || receipt.learner_policy_step_count() != episode.learner_policy_step_count
            || receipt.opponent_policy_step_count() != episode.opponent_policy_step_count
            || receipt.learner_physical_decision_count() != episode.learner_physical_decision_count
            || receipt.opponent_physical_decision_count()
                != episode.opponent_physical_decision_count
        {
            return Err(
                NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                    "trajectory receipt counts do not match grouped episode",
                ),
            );
        }
    }
    Ok(())
}

// =============================================================================
// Capacity-experiment wide-net (kernel-policy-value-net-8w128) observer/grouping
// sibling (task item 3). `FlatGroupedTrajectoryBatchCore`/
// `FlatPhysicalTrajectoryObserverCore` are already generic over the scoring-input
// type, so this mirrors `NativePolicyTrajectoryObserverV1`/
// `NativePolicyObservedTrajectoryV1` exactly, substituting
// `NativePolicyScoredTrainingInputWideV1` and the wide association consumer.
// `NativePolicyTrajectoryErrorV1` is reused unchanged (already scoring-input
// shape-agnostic). Purely additive.
// =============================================================================

type NativePolicyGroupedTrajectoryWideV1 =
    FlatGroupedTrajectoryBatchCore<FlatDecisionBindingV2, NativePolicyScoredTrainingInputWideV1>;

#[derive(Debug)]
struct NativePolicyObservedTrajectoryWideV1 {
    grouped: NativePolicyGroupedTrajectoryWideV1,
    full_trajectory_receipts: Vec<NativeTrainingTrajectoryReceiptV2>,
}

#[derive(Debug)]
struct NativePolicyTrajectoryObserverWideV1 {
    core: FlatPhysicalTrajectoryObserverCore<
        FlatDecisionBindingV2,
        NativePolicyScoredTrainingInputWideV1,
    >,
    associations: NativePolicyAssociationConsumerWideV1,
    base_seed: u64,
    expected_deck_ids: SessionDeckIdsV1,
    expected_deck_hashes: SessionDeckHashesV1,
    expected_environment: NativeRunEnvironmentTrajectoryContractV1,
    full_trajectory_receipts: Vec<NativeTrainingTrajectoryReceiptV2>,
}

impl NativePolicyTrajectoryObserverWideV1 {
    fn new_v1(
        first_episode_id: u64,
        episode_count: u64,
        base_seed: u64,
        expected_deck_ids: SessionDeckIdsV1,
        expected_deck_hashes: SessionDeckHashesV1,
        expected_environment: NativeRunEnvironmentTrajectoryContractV1,
        associations: NativePolicyAssociationConsumerWideV1,
    ) -> Result<Self, NativePolicyTrajectoryErrorV1> {
        #[cfg(test)]
        TRAINER_OBSERVER_CONSTRUCTION_COUNT_V2.with(|count| count.set(count.get() + 1));
        let core =
            FlatPhysicalTrajectoryObserverCore::new_episode_parity(first_episode_id, episode_count)
                .map_err(|error| {
                    NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(
                        error,
                    ))
                })?;
        let receipt_capacity = usize::try_from(episode_count).map_err(|_| {
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "episode count does not fit receipt storage",
            )
        })?;
        Ok(Self {
            core,
            associations,
            base_seed,
            expected_deck_ids,
            expected_deck_hashes,
            expected_environment,
            full_trajectory_receipts: Vec::with_capacity(receipt_capacity),
        })
    }
}

impl FlatScoredTrajectoryObserverV2 for NativePolicyTrajectoryObserverWideV1 {
    type Error = NativePolicyTrajectoryErrorV1;
    type Output = NativePolicyObservedTrajectoryWideV1;

    fn observe_selected_v2(
        &mut self,
        event: FlatScoredSelectedEventV2<'_>,
    ) -> Result<(), Self::Error> {
        let binding_matches = selected_binding_matches(&event);
        let training_input = self
            .associations
            .pop_verified_v1(&event)
            .map_err(NativePolicyTrajectoryErrorV1::Association)?;
        let scorer_action_count = training_input.output.logits.len();
        self.core
            .observe_selected(
                FlatSelectedSampleCore {
                    expected: event.expected,
                    binding: event.binding,
                    binding_matches,
                    learner_ordinal: event.learner_ordinal,
                    action_seed: event.action_seed,
                    selected_index: event.selected_index,
                    raw_action_logits: event.raw_action_logits,
                    scorer_action_count,
                    predicted_value_bits: event.predicted_value_bits,
                },
                || training_input,
            )
            .map_err(|error| {
                NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
            })
    }

    fn observe_terminal_v2(&mut self, event: FlatScoredTerminalEventV2) -> Result<(), Self::Error> {
        let receipt = event.native_full_trajectory_receipt.ok_or(
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(
                "native terminal is missing its full trajectory receipt",
            ),
        )?;
        validate_native_terminal_trajectory_receipt_v1(
            &receipt,
            self.expected_environment,
            &self.expected_deck_ids,
            self.expected_deck_hashes,
            self.base_seed,
            &event,
            &self.full_trajectory_receipts,
        )?;
        self.core
            .observe_terminal(FlatTerminalSampleCore {
                terminal: event.terminal,
                learner_action_count: event.learner_action_count,
                learner_trace_hash: event.learner_trace_hash,
            })
            .map_err(|error| {
                NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
            })?;
        self.full_trajectory_receipts.push(receipt);
        Ok(())
    }

    fn finish_v2(self) -> Result<Self::Output, Self::Error> {
        let Self {
            core,
            associations,
            base_seed: _,
            expected_deck_ids: _,
            expected_deck_hashes: _,
            expected_environment: _,
            full_trajectory_receipts,
        } = self;
        associations
            .finish_v1()
            .map_err(NativePolicyTrajectoryErrorV1::Association)?;
        let grouped = core.finish().map_err(|error| {
            NativePolicyTrajectoryErrorV1::Grouping(FlatPhysicalTrajectoryErrorV2::from(error))
        })?;
        validate_full_trajectory_receipts_v1(&grouped, &full_trajectory_receipts)?;
        Ok(NativePolicyObservedTrajectoryWideV1 {
            grouped,
            full_trajectory_receipts,
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct NativeTrainerUpdateConfigV2 {
    pub(crate) deck_ids: SessionDeckIdsV1,
    pub(crate) batch_episodes: u64,
    pub(crate) max_physical_decisions: u64,
    pub(crate) max_policy_steps: u64,
    pub(crate) worker_count: usize,
    pub(crate) sessions_per_worker: usize,
    pub(crate) broker_batch_target: usize,
    pub(crate) scheduler_timeout: Duration,
    pub(crate) measure_broker_service_time: bool,
    pub(crate) value_coefficient_bits: u32,
    pub(crate) learning_rate_bits: u32,
    pub(crate) numerical_backend: NativeTrainingNumericalBackendV1,
    pub(crate) backward_worker_limit: usize,
}

/// Test-harness-only authority for the regularized continuation retest. The
/// beta-zero variant is an explicit dispatch value so callers can prove that
/// it bypasses the anchor path and reaches the production CUDA function
/// unchanged. Positive variants are exact f32 literals from the reviewed
/// bounded screen.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativePolicyAnchorCoefficientV1 {
    Zero,
    Beta0p01,
    Beta0p03,
    Beta0p1,
    Beta0p3,
}

#[cfg(test)]
impl NativePolicyAnchorCoefficientV1 {
    pub(crate) const fn bits_v1(self) -> u32 {
        match self {
            Self::Zero => 0x0000_0000,
            Self::Beta0p01 => 0x3c23_d70a,
            Self::Beta0p03 => 0x3cf5_c28f,
            Self::Beta0p1 => 0x3dcc_cccd,
            Self::Beta0p3 => 0x3e99_999a,
        }
    }

    pub(crate) fn value_v1(self) -> f32 {
        f32::from_bits(self.bits_v1())
    }

    pub(crate) fn from_bits_v1(bits: u32) -> Option<Self> {
        match bits {
            0x0000_0000 => Some(Self::Zero),
            0x3c23_d70a => Some(Self::Beta0p01),
            0x3cf5_c28f => Some(Self::Beta0p03),
            0x3dcc_cccd => Some(Self::Beta0p1),
            0x3e99_999a => Some(Self::Beta0p3),
            _ => None,
        }
    }

    pub(crate) const fn is_enabled_v1(self) -> bool {
        !matches!(self, Self::Zero)
    }
}

/// One immutable promoted(2) policy shared across reconstructed update
/// executors in the test-only macro harness. The candidate and anchor are
/// deliberately distinct objects; only the candidate owns optimizer state.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct NativePolicyAnchorRuntimeV1 {
    pub(crate) coefficient: NativePolicyAnchorCoefficientV1,
    pub(crate) model: Arc<NativePolicyValueNetV1>,
}

#[derive(Clone, Copy)]
struct NativeTrainerGroupedTrainConfigV1 {
    value_coefficient: f32,
    learning_rate: f32,
    recompute_worker_limit: usize,
    numerical_backend: NativeTrainingNumericalBackendV1,
    backward_worker_limit: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeTrainerProgressV2 {
    pub(crate) next_episode_index: u64,
    pub(crate) successful_update_count: u64,
    pub(crate) completed_episode_count: u64,
    pub(crate) learner_physical_decision_count: u64,
    pub(crate) learner_policy_step_count: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTrainerEpisodeEvidenceV1 {
    pub episode_index: u64,
    pub learner_seat: PlayerSeatV1,
    pub learner_return: i8,
    pub learner_group_count: u64,
    pub learner_policy_step_count: u64,
    pub learner_trace_hash: u64,
    pub terminal_outcome: TerminalOutcomeV1,
    /// Full both-actor accepted-action commitment as the opaque run-bound
    /// receipt. The legacy learner-only trace remains diagnostic and is not a
    /// persisted trajectory identity.
    pub full_trajectory_receipt: NativeTrainingTrajectoryReceiptV2,
    /// Population-opponent slot this episode's opponent seat used, recorded
    /// only: `attach_population_opponent_identity_v1` fills it in after
    /// rollout by recomputing the same deterministic
    /// `(base_seed, episode_index)` selection the rollout already made.
    /// `None` when no population opponent is installed (ladder opponent or
    /// plain self-play).
    pub opponent_population_slot: Option<u8>,
    /// The occupant_class string for `opponent_population_slot` ("policy" or
    /// `KERNEL_NATIVE_SEARCH_AUTHORITY_KIND_V1`), the same identity string
    /// the population manifest schema uses. `Some` exactly when
    /// `opponent_population_slot` is `Some`. Added alongside the wire-schema
    /// extension (coordinator ruling on the Section 6 item 5 Store-persistence
    /// gap; commit 1d817d7 precedent).
    pub opponent_occupant_class: Option<&'static str>,
    pub opponent_run_sha256: Option<[u8; 32]>,
    pub opponent_checkpoint_manifest_sha256: Option<[u8; 32]>,
    /// The search-occupied-slot analog of the two fields above (commit
    /// `1d817d7` precedent, extended by
    /// CLAUDE-SEARCHER-POOL-AUTHORITY-SHEET-V1.md Section 6 item 5): tier
    /// and canonical authority digest, recorded the way a Store-backed slot
    /// records `run_sha256`. `Some` only when `opponent_population_slot`
    /// names a search-occupied slot; `None` whenever the two Store-identity
    /// fields above are `Some`, and whenever no population opponent (or no
    /// search-occupied slot) is installed.
    pub opponent_search_tier:
        Option<crate::kernel_native_search_opponent_v1::KernelNativeSearchTierV1>,
    pub opponent_search_authority_sha256: Option<[u8; 32]>,
    /// Bounded-staleness async-inference provenance, stamped only by the
    /// opt-in async production integration
    /// (`bounded_staleness_async_production_v1`) after this evidence is
    /// returned from `run_even_batch_update_v2`/`_wide_v2`: which trainer
    /// weight version scored this episode's rollout
    /// (`scoring_weight_version`) and which trainer update its data trains
    /// (`consuming_update_version`). Both always `None` on the synchronous
    /// path (the structural default): nothing in this module's own update
    /// call sets them, matching `opponent_population_slot`'s own
    /// None-unless-attached discipline above.
    pub scoring_weight_version: Option<u64>,
    pub consuming_update_version: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTrainerSelectedOutputEvidenceV1 {
    pub group_index: usize,
    pub substep_index: usize,
    pub selected_action_index: usize,
    pub selected_logit_bits: u32,
    pub value_bits: u32,
    pub selected_log_probability_bits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeTrainerPhysicalTermEvidenceV1 {
    pub joint_log_probability_bits: u32,
    pub value_bits: u32,
    pub terminal_return: i8,
    pub substep_count: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeTrainerUpdateEvidenceV2 {
    pub trainer_contract_identity: &'static str,
    /// End-to-end successful-update wall time, including rollout, inference,
    /// grouping, training, evidence construction, and pre-commit validation.
    pub update_elapsed_ns: u64,
    pub first_episode_index: u64,
    pub episode_count: u64,
    pub physical_decision_count: u64,
    pub policy_step_count: u64,
    pub worker_count: usize,
    pub sessions_per_worker: usize,
    pub logical_actor_count: usize,
    pub broker_batch_target: usize,
    pub episodes: Vec<NativeTrainerEpisodeEvidenceV1>,
    pub learner_group_count: u64,
    pub learner_policy_step_count: u64,
    pub scorer_accepted_batch_count: u64,
    pub scorer_accepted_decision_count: u64,
    pub rollout_metrics: AsyncFlatScoredRolloutMetricsV2,
    pub model_digest_before: String,
    pub model_digest_after: String,
    pub changed_non_gauge_parameter_count: usize,
    pub policy_sum_bits: u32,
    pub value_sum_bits: u32,
    pub loss_bits: u32,
    pub adam_step_before: u64,
    pub adam_step_after: u64,
    pub selected_outputs: Vec<NativeTrainerSelectedOutputEvidenceV1>,
    pub physical_terms: Vec<NativeTrainerPhysicalTermEvidenceV1>,
    pub scorer_bias_gauge: NativeScorerBiasGaugeRecordV1,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NativeTrainerErrorV1 {
    Schedule(NativeTrainerScheduleErrorV1),
    InvalidUpdateConfig(&'static str),
    ResumeInvariant(&'static str),
    ProgressOutsideU63 {
        field: &'static str,
        value: u64,
    },
    ObserverConstruction(NativePolicyTrajectoryErrorV1),
    Scorer(NativePolicyScorerFailureV1),
    Rollout(AsyncFlatScoredRolloutErrorV2),
    ObserverFailed {
        phase: FlatScoredObserverPhaseV2,
        error: NativePolicyTrajectoryErrorV1,
    },
    ObserverPanicked {
        phase: FlatScoredObserverPhaseV2,
    },
    GroupingInvariant(&'static str),
    TerminalReturnRange {
        episode_index: u64,
        value: i32,
    },
    Train(NativePolicyTrainErrorV1),
    RecomputedOutputMismatch {
        field: &'static str,
        group_index: usize,
        substep_index: usize,
    },
    CounterOverflow,
    /// The whole-window environment randomization V2 pair preflight rejected
    /// the batch before any rollout construction.
    EnvironmentWindowPreflight(NativeFullEpisodeTrajectoryErrorV2),
}

/// Exhaustive by sealed contract: the legacy arm never constructs an
/// authority, and the V2 arm validates every pair of the whole K-episode
/// window before returning the move-only consumed authority.
fn preflight_environment_window_authority_v2(
    environment: NativeRunEnvironmentTrajectoryContractV1,
    base_seed: u64,
    first_episode_index: u64,
    batch_episodes: u64,
    deck_ids: &SessionDeckIdsV1,
    deck_hashes: SessionDeckHashesV1,
) -> Result<Option<NativeEnvironmentWindowPreflightAuthorityV2>, NativeTrainerErrorV1> {
    match environment {
        NativeRunEnvironmentTrajectoryContractV1::LegacyV1 => Ok(None),
        NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2 => {
            preflight_native_environment_window_v2(
                base_seed,
                first_episode_index,
                batch_episodes,
                deck_ids,
                deck_hashes,
            )
            .map(Some)
            .map_err(NativeTrainerErrorV1::EnvironmentWindowPreflight)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NativeTrainerBootstrapErrorV1 {
    PlaceholderModel(NativePolicyValueErrorV1),
    OptimizerBootstrap(NativePolicyTrainErrorV1),
    Trainer(NativeTrainerErrorV1),
    Snapshot(CommonModelSnapshotErrorV1),
    RunSeedMatchesSnapshotAuthority {
        run_base_seed: u64,
        snapshot_base_seed: u64,
    },
}

/// Capacity-experiment wide-net (kernel-policy-value-net-8w128) sibling slot
/// (CAPACITY-EXPERIMENT-CONTRACT-DRAFT.md Section 3, task item 3):
/// [`NativeTrainerStateV2`]'s model/train-state slot for either architecture.
/// The frozen `NativePolicyValueTrainStateV1` field this replaces was never a
/// public type, so every frozen call site below either already matched
/// through the `train_state_v1`/`train_state_wide_v1` accessors (unchanged
/// behavior for `Frozen`, added below) or is new wide-only code.
#[derive(Clone, Debug)]
pub(crate) enum NativeTrainerModelStateV2 {
    Frozen(NativePolicyValueTrainStateV1),
    Wide(NativePolicyValueTrainStateWideV1),
}

#[derive(Clone, Debug)]
pub(crate) struct NativeTrainerStateV2 {
    base_seed: u64,
    batch_episodes: u64,
    train_state: NativeTrainerModelStateV2,
    progress: NativeTrainerProgressV2,
    /// Self-Play Ladder Design Contract S2, Section 5. `None` reproduces
    /// today's uniform-opponent native trainer behavior exactly; wired
    /// through unchanged to `run_async_flat_scored_rollout_native_observed_v2`.
    /// Every existing constructor below defaults this to `None`; only the
    /// pilot runner integration (`native_science_loop_v1`) sets it via
    /// [`Self::set_ladder_opponent_v1`].
    ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    /// Optional immutable eight-slot opponent population. Every constructor
    /// defaults to `None`; rollout entry rejects if this and K4 are both set.
    population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
    /// v4-candidate cell-centered advantage baseline
    /// (`docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`).
    /// Every constructor defaults to `None`, which reproduces v3 behavior
    /// exactly (every trained group's `baseline_bits` stays zero). Set only
    /// via [`Self::set_baseline_state_v4`]; this task computes and returns
    /// each update's successor observations but never applies them here, so
    /// this field's value never advances on its own.
    baseline_state: Option<NativeBaselineStateV4>,
    #[cfg(test)]
    policy_anchor: Option<NativePolicyAnchorRuntimeV1>,
    #[cfg(test)]
    pending_test_association_mutation: Option<NativePolicyAssociationTestMutationV1>,
    #[cfg(test)]
    pending_test_train_non_selected_logit_mutation: bool,
    #[cfg(test)]
    pending_test_train_revalidation_mutation: Option<NativePolicyTrainRevalidationTestMutationV1>,
    #[cfg(test)]
    pending_test_forward_worker_panic: bool,
    #[cfg(test)]
    pending_test_physical_substep_count_mutation: bool,
}

impl NativeTrainerStateV2 {
    /// Builds a new trainer around the validated Python-authoritative common
    /// model snapshot. The runner-fixed model and zeroed optimizer are only a
    /// function-local loader target: no trainer is returned unless snapshot
    /// validation, private candidate replacement, optimizer bootstrap, and
    /// run-seed provenance separation all succeed.
    pub(crate) fn from_common_model_snapshot_v2(
        run_base_seed: u64,
        batch_episodes: u64,
        manifest_path: &Path,
        payload_path: &Path,
    ) -> Result<(Self, CommonModelSnapshotRecordV1), NativeTrainerBootstrapErrorV1> {
        let placeholder_model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .map_err(NativeTrainerBootstrapErrorV1::PlaceholderModel)?;
        let placeholder_train_state = NativePolicyValueTrainStateV1::new_v1(placeholder_model)
            .map_err(NativeTrainerBootstrapErrorV1::OptimizerBootstrap)?;
        let mut candidate = Self::new_v2(run_base_seed, batch_episodes, placeholder_train_state)
            .map_err(NativeTrainerBootstrapErrorV1::Trainer)?;
        let NativeTrainerModelStateV2::Frozen(ref mut placeholder_train_state) =
            candidate.train_state
        else {
            unreachable!("Self::new_v2 always constructs a Frozen trainer")
        };
        let record =
            load_common_model_snapshot_v1(manifest_path, payload_path, placeholder_train_state)
                .map_err(NativeTrainerBootstrapErrorV1::Snapshot)?;
        if run_base_seed == record.base_seed {
            return Err(
                NativeTrainerBootstrapErrorV1::RunSeedMatchesSnapshotAuthority {
                    run_base_seed,
                    snapshot_base_seed: record.base_seed,
                },
            );
        }
        Ok((candidate, record))
    }

    /// Capacity-experiment wide-net sibling of
    /// [`Self::from_common_model_snapshot_v2`] (CAPACITY-EXPERIMENT-CONTRACT-DRAFT.md
    /// Section 3, task item 3): builds the wide candidate directly from the
    /// wide production snapshot via [`crate::common_model_snapshot_v1::build_wide_model_candidate_v1`]
    /// (the wide sibling of `load_common_model_snapshot_v1`'s decode/construct/
    /// re-export discipline) instead of mutating a placeholder in place, since
    /// the wide net has no live-state mutation entry point of its own. The
    /// frozen constructor above is untouched.
    pub(crate) fn from_common_model_snapshot_wide_v2(
        run_base_seed: u64,
        batch_episodes: u64,
        manifest_path: &Path,
        payload_path: &Path,
    ) -> Result<(Self, CommonModelSnapshotRecordV1), NativeTrainerBootstrapErrorV1> {
        let (candidate_model, record) =
            crate::common_model_snapshot_v1::build_wide_model_candidate_v1(
                manifest_path,
                payload_path,
            )
            .map_err(NativeTrainerBootstrapErrorV1::Snapshot)?;
        let candidate_train_state = NativePolicyValueTrainStateWideV1::new_wide_v1(candidate_model)
            .map_err(NativeTrainerBootstrapErrorV1::OptimizerBootstrap)?;
        let candidate = Self::new_wide_v2(run_base_seed, batch_episodes, candidate_train_state)
            .map_err(NativeTrainerBootstrapErrorV1::Trainer)?;
        if run_base_seed == record.base_seed {
            return Err(
                NativeTrainerBootstrapErrorV1::RunSeedMatchesSnapshotAuthority {
                    run_base_seed,
                    snapshot_base_seed: record.base_seed,
                },
            );
        }
        Ok((candidate, record))
    }

    pub(crate) fn new_v2(
        base_seed: u64,
        batch_episodes: u64,
        train_state: NativePolicyValueTrainStateV1,
    ) -> Result<Self, NativeTrainerErrorV1> {
        let progress = NativeTrainerProgressV2 {
            next_episode_index: 0,
            successful_update_count: 0,
            completed_episode_count: 0,
            learner_physical_decision_count: 0,
            learner_policy_step_count: 0,
        };
        validate_resumed_parts_v2(base_seed, batch_episodes, &train_state, progress)?;
        Ok(Self {
            base_seed,
            batch_episodes,
            train_state: NativeTrainerModelStateV2::Frozen(train_state),
            progress,
            ladder_opponent: None,
            population_opponent: None,
            baseline_state: None,
            #[cfg(test)]
            policy_anchor: None,
            #[cfg(test)]
            pending_test_association_mutation: None,
            #[cfg(test)]
            pending_test_train_non_selected_logit_mutation: false,
            #[cfg(test)]
            pending_test_train_revalidation_mutation: None,
            #[cfg(test)]
            pending_test_forward_worker_panic: false,
            #[cfg(test)]
            pending_test_physical_substep_count_mutation: false,
        })
    }

    /// Capacity-experiment wide-net sibling of [`Self::new_v2`].
    pub(crate) fn new_wide_v2(
        base_seed: u64,
        batch_episodes: u64,
        train_state: NativePolicyValueTrainStateWideV1,
    ) -> Result<Self, NativeTrainerErrorV1> {
        let progress = NativeTrainerProgressV2 {
            next_episode_index: 0,
            successful_update_count: 0,
            completed_episode_count: 0,
            learner_physical_decision_count: 0,
            learner_policy_step_count: 0,
        };
        validate_resumed_parts_wide_v2(base_seed, batch_episodes, &train_state, progress)?;
        Ok(Self {
            base_seed,
            batch_episodes,
            train_state: NativeTrainerModelStateV2::Wide(train_state),
            progress,
            ladder_opponent: None,
            population_opponent: None,
            baseline_state: None,
            #[cfg(test)]
            policy_anchor: None,
            #[cfg(test)]
            pending_test_association_mutation: None,
            #[cfg(test)]
            pending_test_train_non_selected_logit_mutation: false,
            #[cfg(test)]
            pending_test_train_revalidation_mutation: None,
            #[cfg(test)]
            pending_test_forward_worker_panic: false,
            #[cfg(test)]
            pending_test_physical_substep_count_mutation: false,
        })
    }

    /// Reconstructs a trainer only after validating the persisted batch binding,
    /// complete decoded train state, progress arithmetic, and next full schedule.
    /// The caller retains the borrowed candidate unchanged on every rejection.
    pub(crate) fn from_resumed_parts_v2(
        base_seed: u64,
        batch_episodes: u64,
        train_state: &NativePolicyValueTrainStateV1,
        progress: NativeTrainerProgressV2,
    ) -> Result<Self, NativeTrainerErrorV1> {
        validate_resumed_parts_v2(base_seed, batch_episodes, train_state, progress)?;
        Ok(Self {
            base_seed,
            batch_episodes,
            // The only ownership acquisition in the resume path. Every
            // fallible validation above has already completed.
            train_state: NativeTrainerModelStateV2::Frozen(train_state.clone()),
            progress,
            ladder_opponent: None,
            population_opponent: None,
            baseline_state: None,
            #[cfg(test)]
            policy_anchor: None,
            #[cfg(test)]
            pending_test_association_mutation: None,
            #[cfg(test)]
            pending_test_train_non_selected_logit_mutation: false,
            #[cfg(test)]
            pending_test_train_revalidation_mutation: None,
            #[cfg(test)]
            pending_test_forward_worker_panic: false,
            #[cfg(test)]
            pending_test_physical_substep_count_mutation: false,
        })
    }

    /// Capacity-experiment wide-net sibling of [`Self::from_resumed_parts_v2`].
    pub(crate) fn from_resumed_parts_wide_v2(
        base_seed: u64,
        batch_episodes: u64,
        train_state: &NativePolicyValueTrainStateWideV1,
        progress: NativeTrainerProgressV2,
    ) -> Result<Self, NativeTrainerErrorV1> {
        validate_resumed_parts_wide_v2(base_seed, batch_episodes, train_state, progress)?;
        Ok(Self {
            base_seed,
            batch_episodes,
            train_state: NativeTrainerModelStateV2::Wide(train_state.clone()),
            progress,
            ladder_opponent: None,
            population_opponent: None,
            baseline_state: None,
            #[cfg(test)]
            policy_anchor: None,
            #[cfg(test)]
            pending_test_association_mutation: None,
            #[cfg(test)]
            pending_test_train_non_selected_logit_mutation: false,
            #[cfg(test)]
            pending_test_train_revalidation_mutation: None,
            #[cfg(test)]
            pending_test_forward_worker_panic: false,
            #[cfg(test)]
            pending_test_physical_substep_count_mutation: false,
        })
    }

    pub(crate) fn base_seed_v2(&self) -> u64 {
        self.base_seed
    }

    pub(crate) fn progress_v2(&self) -> NativeTrainerProgressV2 {
        self.progress
    }

    pub(crate) fn is_wide_v1(&self) -> bool {
        matches!(self.train_state, NativeTrainerModelStateV2::Wide(_))
    }

    pub(crate) fn train_state_v1(&self) -> &NativePolicyValueTrainStateV1 {
        match &self.train_state {
            NativeTrainerModelStateV2::Frozen(state) => state,
            NativeTrainerModelStateV2::Wide(_) => {
                panic!("train_state_v1 called on a wide-architecture trainer")
            }
        }
    }

    /// Capacity-experiment wide-net sibling of [`Self::train_state_v1`].
    pub(crate) fn train_state_wide_v1(&self) -> &NativePolicyValueTrainStateWideV1 {
        match &self.train_state {
            NativeTrainerModelStateV2::Wide(state) => state,
            NativeTrainerModelStateV2::Frozen(_) => {
                panic!("train_state_wide_v1 called on a frozen-architecture trainer")
            }
        }
    }

    /// Self-Play Ladder Design Contract S2, Section 5. Sets (or clears) the
    /// ladder opponent engine this trainer's rollout uses. `None` (the
    /// default on every constructor) reproduces today's uniform-opponent
    /// behavior exactly. Set once per run by the pilot runner integration
    /// before any update; this is the only production write path for the
    /// field.
    pub(crate) fn set_ladder_opponent_v1(
        &mut self,
        ladder_opponent: Option<Arc<LadderOpponentEngineV1>>,
    ) {
        self.ladder_opponent = ladder_opponent;
    }

    pub(crate) fn set_population_opponent_v1(
        &mut self,
        population_opponent: Option<Arc<PopulationOpponentEngineV1>>,
    ) {
        self.population_opponent = population_opponent;
    }

    /// Installs (or clears) the v4-candidate cell baseline state. `None`
    /// (the default on every constructor) reproduces v3 behavior exactly.
    /// Not persisted by this task (contract section 5's checkpoint-manifest
    /// v4 sibling schema is a separate deliverable); the installed state
    /// lives only for the process lifetime of this trainer instance.
    pub(crate) fn set_baseline_state_v4(&mut self, baseline_state: Option<NativeBaselineStateV4>) {
        self.baseline_state = baseline_state;
    }

    /// Installs the immutable experiment-only parent policy on one
    /// reconstructed executor. Positive zero is represented by `None`, so it
    /// cannot accidentally enter a numerically equivalent but byte-different
    /// training path.
    #[cfg(test)]
    pub(crate) fn set_policy_anchor_v1(
        &mut self,
        policy_anchor: Option<NativePolicyAnchorRuntimeV1>,
    ) -> Result<(), NativeTrainerErrorV1> {
        if let Some(anchor) = &policy_anchor {
            if !anchor.coefficient.is_enabled_v1() {
                return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                    "policy_anchor_positive_beta",
                ));
            }
            if self.is_wide_v1() {
                return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                    "policy_anchor_narrow_model_only",
                ));
            }
            if anchor.model.config_v1() != self.train_state_v1().model_v1().config_v1() {
                return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                    "policy_anchor_model_config",
                ));
            }
        }
        self.policy_anchor = policy_anchor;
        Ok(())
    }

    #[cfg(test)]
    fn frozen_train_state_mut_for_test_v2(&mut self) -> &mut NativePolicyValueTrainStateV1 {
        match &mut self.train_state {
            NativeTrainerModelStateV2::Frozen(state) => state,
            NativeTrainerModelStateV2::Wide(_) => {
                panic!("frozen-only preclone test hook called on a wide-architecture trainer")
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn mutate_optimizer_moment_for_preclone_test_v2(&mut self) {
        self.frozen_train_state_mut_for_test_v2()
            .mutate_optimizer_moment_for_preclone_test_v2();
    }

    #[cfg(test)]
    pub(crate) fn mutate_model_parameter_for_preclone_test_v2(&mut self) {
        self.frozen_train_state_mut_for_test_v2()
            .mutate_model_parameter_for_preclone_test_v2();
    }

    #[cfg(test)]
    pub(crate) fn mutate_progress_for_preclone_test_v2(&mut self) {
        self.progress.learner_policy_step_count = self
            .progress
            .learner_policy_step_count
            .checked_add(1)
            .expect("test-only progress mutation must remain representable");
        assert!(validate_resumed_parts_v2(
            self.base_seed,
            self.batch_episodes,
            self.train_state_v1(),
            self.progress,
        )
        .is_ok());
    }

    #[cfg(test)]
    pub(crate) fn mutate_scorer_anchor_for_preclone_test_v2(&mut self) {
        self.frozen_train_state_mut_for_test_v2()
            .mutate_scorer_anchor_for_preclone_test_v2();
    }

    pub(crate) fn run_even_batch_update_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        environment: NativeRunEnvironmentTrajectoryContractV1,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        let mut phase_recorder = NativeTrainingPhaseRecorderV1::disabled_v1();
        self.run_even_batch_update_dispatch_v2(config, environment, &mut phase_recorder)
    }

    pub(crate) fn run_even_batch_update_profiled_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        environment: NativeRunEnvironmentTrajectoryContractV1,
    ) -> Result<(NativeTrainerUpdateEvidenceV2, NativeTrainingPhaseProfileV1), NativeTrainerErrorV1>
    {
        let mut profile = NativeTrainingPhaseProfileV1::default();
        let evidence = {
            let mut phase_recorder = NativeTrainingPhaseRecorderV1::enabled_v1(&mut profile);
            self.run_even_batch_update_dispatch_v2(config, environment, &mut phase_recorder)?
        };
        Ok((evidence, profile))
    }

    /// Capacity-experiment wide-net dispatch chokepoint (task item 3): every
    /// external update entry point routes through here, and the enum
    /// discriminant (set once at construction, either genesis or resume;
    /// see `NativeTrainerModelStateV2`) is the single dispatch signal. The
    /// frozen inner update below is reached exactly as before when `Frozen`;
    /// its behavior is unchanged.
    fn run_even_batch_update_dispatch_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        environment: NativeRunEnvironmentTrajectoryContractV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        match &self.train_state {
            NativeTrainerModelStateV2::Frozen(_) => {
                // v4 post-step observations are computed and returned by the
                // inner update (see its doc comment) but not yet threaded
                // past this boundary: applying/consuming them is a later
                // task, and this task's own scope is the loss-change
                // plumbing, not the public update-result contract.
                let (evidence, _baseline_observations) =
                    self.run_even_batch_update_inner_v2(config, environment, phase_recorder)?;
                Ok(evidence)
            }
            NativeTrainerModelStateV2::Wide(_) => {
                // v4 fail-closed gate (review finding P1): the contract
                // excludes the wide model, and the wide grouping path forces
                // every baseline_bits to zero, so silently proceeding would
                // train the v3 objective while a baseline is installed.
                if self.baseline_state.is_some() {
                    return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                        "baseline_v4_unsupported_on_wide_model",
                    ));
                }
                self.run_even_batch_update_wide_inner_v2(config, environment, phase_recorder)
            }
        }
    }

    // v4 note (contract section 3 step 4): the second tuple element is this
    // update's `BaselineObservationV4`s (empty unless `self.baseline_state`
    // is `Some`), computed and returned here but not yet applied anywhere;
    // `run_even_batch_update_dispatch_v2` below currently discards them, so
    // the public `run_even_batch_update_v2`/`_profiled_v2` surface and every
    // existing caller stay byte-for-byte unchanged.
    fn run_even_batch_update_inner_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        environment: NativeRunEnvironmentTrajectoryContractV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<(NativeTrainerUpdateEvidenceV2, Vec<BaselineObservationV4>), NativeTrainerErrorV1>
    {
        let update_started = Instant::now();
        let setup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::SetupValidation);
        #[cfg(test)]
        let test_mutation = self.pending_test_association_mutation.take();
        #[cfg(test)]
        let test_train_non_selected_logit_mutation =
            std::mem::take(&mut self.pending_test_train_non_selected_logit_mutation);
        #[cfg(test)]
        let test_train_revalidation_mutation = self.pending_test_train_revalidation_mutation.take();
        #[cfg(test)]
        let test_forward_worker_panic = std::mem::take(&mut self.pending_test_forward_worker_panic);
        #[cfg(test)]
        let test_physical_substep_count_mutation =
            std::mem::take(&mut self.pending_test_physical_substep_count_mutation);
        validate_update_config_v2(config)?;
        // v4 fail-closed gate (review finding P1): the v4 RUN MODE itself is
        // CUDA-only, regardless of the current numerical baseline values. A
        // v4 run whose baseline happens to be all-zero (genesis, or only
        // new/positive-zero cells) must not silently execute on a CPU
        // backend; the kernel-level nonzero-bits gate stays as defense in
        // depth. Mirrors the policy-anchor gate below.
        if self.baseline_state.is_some()
            && config.numerical_backend != NativeTrainingNumericalBackendV1::CudaBurnDense
        {
            return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                "baseline_v4_requires_cuda_burn_dense",
            ));
        }
        #[cfg(test)]
        if self.policy_anchor.is_some()
            && config.numerical_backend != NativeTrainingNumericalBackendV1::CudaBurnDense
        {
            return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                "policy_anchor_requires_cuda_burn_dense",
            ));
        }
        if config.batch_episodes != self.batch_episodes {
            return Err(NativeTrainerErrorV1::InvalidUpdateConfig("batch_episodes"));
        }
        let expected_deck_hashes = [
            runtime_deck_by_id(&config.deck_ids[0])
                .ok_or(NativeTrainerErrorV1::InvalidUpdateConfig("deck_ids"))?
                .runtime_deck_hash,
            runtime_deck_by_id(&config.deck_ids[1])
                .ok_or(NativeTrainerErrorV1::InvalidUpdateConfig("deck_ids"))?
                .runtime_deck_hash,
        ];
        let logical_actor_count = config
            .worker_count
            .checked_mul(config.sessions_per_worker)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        if self.progress.next_episode_index & 1 != 0 {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "next episode must begin an even/odd parity pair",
            ));
        }
        let first_episode_index = self.progress.next_episode_index;
        let end_episode_index = first_episode_index
            .checked_add(config.batch_episodes)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        native_trainer_episode_schedule_v1(self.base_seed, first_episode_index)
            .map_err(NativeTrainerErrorV1::Schedule)?;
        native_trainer_episode_schedule_v1(self.base_seed, end_episode_index - 1)
            .map_err(NativeTrainerErrorV1::Schedule)?;
        // Whole-window environment pair preflight, exhaustively by the sealed
        // contract, before rollout-config deck cloning, association-channel,
        // observer, or scorer construction. The V2 arm mints the move-only
        // consumed authority the rollout requires before it will reserve
        // results, open channels, spawn workers, or reset a session.
        let environment_authority = preflight_environment_window_authority_v2(
            environment,
            self.base_seed,
            first_episode_index,
            config.batch_episodes,
            &config.deck_ids,
            expected_deck_hashes,
        )?;

        let rollout_config = AsyncRolloutConfigV2 {
            deck_ids: config.deck_ids.clone(),
            learner_seat: PlayerSeatV1::P0,
            environment_seed: self.base_seed,
            opponent_policy_seed: self.base_seed,
            learner_policy_seed: self.base_seed,
            max_physical_decisions: config.max_physical_decisions,
            max_policy_steps: config.max_policy_steps,
            worker_count: config.worker_count,
            sessions_per_worker: config.sessions_per_worker,
            broker_batch_target: config.broker_batch_target,
            first_episode_id: first_episode_index,
            episode_count: config.batch_episodes,
            scheduler_timeout: config.scheduler_timeout,
            measure_broker_service_time: config.measure_broker_service_time,
            starting_player: None,
        };
        let (producer, consumer) = native_policy_association_channel_v1();
        #[cfg(test)]
        if let Some(mutation) = test_mutation {
            producer.set_test_mutation_v1(mutation).map_err(|error| {
                NativeTrainerErrorV1::ObserverConstruction(
                    NativePolicyTrajectoryErrorV1::Association(error),
                )
            })?;
        }
        let observer = NativePolicyTrajectoryObserverV1::new_v1(
            first_episode_index,
            config.batch_episodes,
            self.base_seed,
            config.deck_ids.clone(),
            expected_deck_hashes,
            environment,
            consumer,
        )
        .map_err(NativeTrainerErrorV1::ObserverConstruction)?;
        let mut scorer = NativePolicyBatchScorerV2::new_v1(
            self.train_state_v1().model_v1(),
            producer,
            config.broker_batch_target.min(logical_actor_count),
        )
        .map_err(NativeTrainerErrorV1::Train)?;
        #[cfg(test)]
        if test_forward_worker_panic {
            scorer.force_next_parallel_worker_panic = true;
        }
        phase_recorder.finish_v1(setup_timer);
        let rollout_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::Rollout);
        let rollout_result = match (environment_authority, self.population_opponent.clone()) {
            (None, None) => run_async_flat_scored_rollout_native_observed_v2(
                rollout_config,
                self.base_seed,
                self.ladder_opponent.clone(),
                &mut scorer,
                observer,
            ),
            (Some(authority), None) => {
                run_async_flat_scored_rollout_native_environment_randomization_v2(
                    rollout_config,
                    self.base_seed,
                    authority,
                    self.ladder_opponent.clone(),
                    &mut scorer,
                    observer,
                )
            }
            (None, Some(population_opponent)) => {
                run_async_flat_scored_rollout_native_observed_with_population_v1(
                    rollout_config,
                    self.base_seed,
                    self.ladder_opponent.clone(),
                    Some(population_opponent),
                    None,
                    &mut scorer,
                    observer,
                )
            }
            (Some(authority), Some(population_opponent)) => {
                run_async_flat_scored_rollout_native_environment_randomization_with_population_v1(
                    rollout_config,
                    self.base_seed,
                    authority,
                    self.ladder_opponent.clone(),
                    Some(population_opponent),
                    None,
                    &mut scorer,
                    observer,
                )
            }
        };
        phase_recorder.finish_v1(rollout_timer);
        let scorer_accepted_batch_count = scorer.accepted_batch_count;
        let scorer_accepted_decision_count = scorer.accepted_decision_count;
        #[cfg(test)]
        let scorer_forward_call_count = scorer.forward_builder.forward_call_count_for_test_v1();
        let scorer_failure = scorer.last_failure.clone();
        if phase_recorder.is_enabled_v1() {
            let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
            drop(scorer);
            phase_recorder.finish_v1(cleanup_timer);
        } else {
            drop(scorer);
        }
        let grouping_timer =
            phase_recorder.start_v1(NativeTrainingPhaseV1::GroupingMaterialization);
        let (rollout, observed_trajectory) = match rollout_result {
            Ok(output) => output,
            Err(AsyncFlatScoredObservedRunErrorV2::Rollout(
                error @ AsyncFlatScoredRolloutErrorV2::ScorerFailed { .. },
            )) => {
                return Err(match scorer_failure {
                    Some(failure) => NativeTrainerErrorV1::Scorer(failure),
                    None => NativeTrainerErrorV1::Rollout(error),
                });
            }
            Err(AsyncFlatScoredObservedRunErrorV2::Rollout(error)) => {
                return Err(NativeTrainerErrorV1::Rollout(error));
            }
            Err(AsyncFlatScoredObservedRunErrorV2::ObserverFailed { phase, error }) => {
                return Err(NativeTrainerErrorV1::ObserverFailed { phase, error });
            }
            Err(AsyncFlatScoredObservedRunErrorV2::ObserverPanicked { phase }) => {
                return Err(NativeTrainerErrorV1::ObserverPanicked { phase });
            }
        };
        validate_scorer_rollout_counters_v2(
            scorer_accepted_batch_count,
            scorer_accepted_decision_count,
            &rollout.metrics,
        )?;
        #[cfg(test)]
        assert_eq!(
            scorer_forward_call_count, scorer_accepted_decision_count,
            "the shared scorer builder must run exactly once per accepted decision"
        );
        let NativePolicyObservedTrajectoryV1 {
            grouped,
            full_trajectory_receipts,
        } = observed_trajectory;
        validate_grouped_batch_v2(&grouped, first_episode_index, config.batch_episodes)?;
        let expected_episode_count = usize::try_from(config.batch_episodes)
            .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
        if !rollout.all_natural() || rollout.episodes.len() != expected_episode_count {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "rollout must contain exactly the configured natural episodes",
            ));
        }
        #[cfg(test)]
        let mut grouped = grouped;
        #[cfg(test)]
        if test_train_non_selected_logit_mutation {
            mutate_grouped_non_selected_logit_for_test_v1(&mut grouped)?;
        }
        #[cfg(test)]
        if let Some(mutation) = test_train_revalidation_mutation {
            mutate_grouped_train_revalidation_for_test_v1(&mut grouped, mutation)?;
        }

        let model_digest_before = self
            .train_state_v1()
            .model_v1()
            .parameter_manifest_sha256_v1();
        let parameters_before = self.train_state_v1().model_v1().parameter_snapshot_v1();
        let adam_step_before = self.train_state_v1().adam_step_v1();
        let mut candidate_train_state = self.train_state_v1().clone();
        phase_recorder.finish_v1(grouping_timer);
        // v4 cell labeling happens BEFORE the step (contract section 5): the
        // same side-effect-free identity recomputation
        // `attach_population_opponent_identity_v1` performs after the step
        // below, run early enough to label the batch's physical groups with
        // the strict-lag baseline `c_t` already committed on `self`.
        let baseline_bits_per_episode: Option<Vec<u32>> = match self.baseline_state.as_ref() {
            Some(baseline_state) => Some(resolve_baseline_bits_per_episode_v4(
                baseline_state,
                self.population_opponent.as_deref(),
                self.base_seed,
                grouped
                    .episodes
                    .iter()
                    .map(|episode| (episode.episode_id, episode.learner_seat)),
            )?),
            None => None,
        };
        let (train_result, mut episode_evidence, learner_group_count) = train_grouped_candidate_v1(
            &mut candidate_train_state,
            &grouped,
            &full_trajectory_receipts,
            NativeTrainerGroupedTrainConfigV1 {
                value_coefficient: f32::from_bits(config.value_coefficient_bits),
                learning_rate: f32::from_bits(config.learning_rate_bits),
                recompute_worker_limit: config.worker_count,
                numerical_backend: config.numerical_backend,
                backward_worker_limit: config.backward_worker_limit,
            },
            baseline_bits_per_episode.as_deref(),
            #[cfg(test)]
            self.policy_anchor.as_ref(),
            #[cfg(test)]
            test_physical_substep_count_mutation,
            phase_recorder,
        )?;
        attach_population_opponent_identity_v1(
            self.population_opponent.as_deref(),
            self.base_seed,
            &mut episode_evidence,
        )?;
        let finalization_timer =
            phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        let parameters_after = candidate_train_state.model_v1().parameter_snapshot_v1();
        let model_digest_after = candidate_train_state
            .model_v1()
            .parameter_manifest_sha256_v1();
        let changed_non_gauge_parameter_count =
            changed_non_gauge_parameters_v1(&parameters_before, &parameters_after)?;

        let next_progress = progress_after_successful_update_v2(
            self.progress,
            self.batch_episodes,
            learner_group_count,
            grouped.learner_policy_step_count,
        )?;
        if next_progress.next_episode_index != end_episode_index {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "progress helper must advance the configured batch exactly once",
            ));
        }
        let expected_adam_step = adam_step_before
            .checked_add(1)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        if train_result.adam_step != expected_adam_step {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "one grouped batch must advance Adam exactly once",
            ));
        }
        phase_recorder.finish_v1(finalization_timer);

        let NativePolicyTrainStepResultV1 {
            policy_sum,
            value_sum,
            loss,
            adam_step,
            selected_outputs: source_selected_outputs,
            physical_terms: source_physical_terms,
            gradients,
            scorer_bias_gauge,
        } = train_result;
        let evidence_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::EvidenceConstruction);
        let selected_outputs = source_selected_outputs
            .iter()
            .map(|output| NativeTrainerSelectedOutputEvidenceV1 {
                group_index: output.group_index,
                substep_index: output.substep_index,
                selected_action_index: output.selected_action_index,
                selected_logit_bits: output.selected_logit.to_bits(),
                value_bits: output.value.to_bits(),
                selected_log_probability_bits: output.selected_log_probability.to_bits(),
            })
            .collect();
        let physical_terms: Vec<NativeTrainerPhysicalTermEvidenceV1> = source_physical_terms
            .iter()
            .map(|term| NativeTrainerPhysicalTermEvidenceV1 {
                joint_log_probability_bits: term.joint_log_probability.to_bits(),
                value_bits: term.value.to_bits(),
                terminal_return: term.terminal_return,
                substep_count: term.substep_count,
            })
            .collect();
        // v4 post-step observations (contract section 3 step 4): computed
        // from the just-built evidence-shaped physical terms and episodes
        // (target = terminal_return, value = the term's evidence value
        // bits), and returned to the caller, but never applied to `self` in
        // this task -- deriving and committing `c_{t+1}` is a later
        // deliverable.
        let baseline_observations: Vec<BaselineObservationV4> = if self.baseline_state.is_some() {
            build_baseline_observations_v4(&episode_evidence, &physical_terms)?
        } else {
            Vec::new()
        };
        let mut evidence = NativeTrainerUpdateEvidenceV2 {
            trainer_contract_identity: NATIVE_TRAINER_CONTRACT_IDENTITY_V2,
            update_elapsed_ns: 0,
            first_episode_index,
            episode_count: config.batch_episodes,
            physical_decision_count: rollout.physical_decision_count,
            policy_step_count: rollout.policy_step_count,
            worker_count: config.worker_count,
            sessions_per_worker: config.sessions_per_worker,
            logical_actor_count,
            broker_batch_target: config.broker_batch_target,
            episodes: episode_evidence,
            learner_group_count,
            learner_policy_step_count: grouped.learner_policy_step_count,
            scorer_accepted_batch_count,
            scorer_accepted_decision_count,
            rollout_metrics: rollout.metrics,
            model_digest_before,
            model_digest_after,
            changed_non_gauge_parameter_count,
            policy_sum_bits: policy_sum.to_bits(),
            value_sum_bits: value_sum.to_bits(),
            loss_bits: loss.to_bits(),
            adam_step_before,
            adam_step_after: adam_step,
            selected_outputs,
            physical_terms,
            scorer_bias_gauge,
        };
        phase_recorder.finish_v1(evidence_timer);

        if phase_recorder.is_enabled_v1() {
            let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
            drop(source_selected_outputs);
            drop(source_physical_terms);
            drop(gradients);
            drop(parameters_before);
            drop(parameters_after);
            drop(grouped);
            drop(full_trajectory_receipts);
            drop(rollout);
            phase_recorder.finish_v1(cleanup_timer);
        }

        // The only live-state commit in the update path. Every rollout,
        // association, grouping, recomputation, train, parameter, optimizer,
        // evidence, and counter check above completed on owned candidates.
        let commit_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        self.train_state = NativeTrainerModelStateV2::Frozen(candidate_train_state);
        self.progress = next_progress;
        phase_recorder.finish_v1(commit_timer);
        evidence.update_elapsed_ns =
            u64::try_from(update_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        phase_recorder.finish_update_v1(evidence.update_elapsed_ns);
        Ok((evidence, baseline_observations))
    }

    /// Capacity-experiment wide-net sibling of [`Self::run_even_batch_update_inner_v2`]
    /// (task item 3: this is what makes `MULTIRUN_WIDE=1` actually train --
    /// the fail-closed genesis this contract slice closes was the last thing
    /// standing between this method existing and a real end-to-end wide
    /// update). Identical shape to the frozen inner update; every test-only
    /// mutation hook is dropped (the wide protocol is diagnostic/record-only
    /// and does not need the frozen path's regression-mutation surface), and
    /// the rollout scorer/observer/grouped-trajectory/train-candidate types
    /// are each the wide sibling introduced above. The frozen inner update
    /// above is untouched.
    fn run_even_batch_update_wide_inner_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        environment: NativeRunEnvironmentTrajectoryContractV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        let update_started = Instant::now();
        let setup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::SetupValidation);
        validate_update_config_v2(config)?;
        if config.batch_episodes != self.batch_episodes {
            return Err(NativeTrainerErrorV1::InvalidUpdateConfig("batch_episodes"));
        }
        let expected_deck_hashes = [
            runtime_deck_by_id(&config.deck_ids[0])
                .ok_or(NativeTrainerErrorV1::InvalidUpdateConfig("deck_ids"))?
                .runtime_deck_hash,
            runtime_deck_by_id(&config.deck_ids[1])
                .ok_or(NativeTrainerErrorV1::InvalidUpdateConfig("deck_ids"))?
                .runtime_deck_hash,
        ];
        let logical_actor_count = config
            .worker_count
            .checked_mul(config.sessions_per_worker)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        if self.progress.next_episode_index & 1 != 0 {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "next episode must begin an even/odd parity pair",
            ));
        }
        let first_episode_index = self.progress.next_episode_index;
        let end_episode_index = first_episode_index
            .checked_add(config.batch_episodes)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        native_trainer_episode_schedule_v1(self.base_seed, first_episode_index)
            .map_err(NativeTrainerErrorV1::Schedule)?;
        native_trainer_episode_schedule_v1(self.base_seed, end_episode_index - 1)
            .map_err(NativeTrainerErrorV1::Schedule)?;
        // Whole-window environment pair preflight; see the narrow inner
        // update for the ordering contract. Both branches pass the same
        // sealed mode.
        let environment_authority = preflight_environment_window_authority_v2(
            environment,
            self.base_seed,
            first_episode_index,
            config.batch_episodes,
            &config.deck_ids,
            expected_deck_hashes,
        )?;

        let rollout_config = AsyncRolloutConfigV2 {
            deck_ids: config.deck_ids.clone(),
            learner_seat: PlayerSeatV1::P0,
            environment_seed: self.base_seed,
            opponent_policy_seed: self.base_seed,
            learner_policy_seed: self.base_seed,
            max_physical_decisions: config.max_physical_decisions,
            max_policy_steps: config.max_policy_steps,
            worker_count: config.worker_count,
            sessions_per_worker: config.sessions_per_worker,
            broker_batch_target: config.broker_batch_target,
            first_episode_id: first_episode_index,
            episode_count: config.batch_episodes,
            scheduler_timeout: config.scheduler_timeout,
            measure_broker_service_time: config.measure_broker_service_time,
            starting_player: None,
        };
        let (producer, consumer) = native_policy_association_channel_wide_v1();
        let observer = NativePolicyTrajectoryObserverWideV1::new_v1(
            first_episode_index,
            config.batch_episodes,
            self.base_seed,
            config.deck_ids.clone(),
            expected_deck_hashes,
            environment,
            consumer,
        )
        .map_err(NativeTrainerErrorV1::ObserverConstruction)?;
        let mut scorer =
            NativePolicyBatchScorerWideV2::new_v1(self.train_state_wide_v1().model_v1(), producer)
                .map_err(NativeTrainerErrorV1::Train)?;
        phase_recorder.finish_v1(setup_timer);
        let rollout_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::Rollout);
        let rollout_result = match (environment_authority, self.population_opponent.clone()) {
            (None, None) => run_async_flat_scored_rollout_native_observed_v2(
                rollout_config,
                self.base_seed,
                self.ladder_opponent.clone(),
                &mut scorer,
                observer,
            ),
            (Some(authority), None) => {
                run_async_flat_scored_rollout_native_environment_randomization_v2(
                    rollout_config,
                    self.base_seed,
                    authority,
                    self.ladder_opponent.clone(),
                    &mut scorer,
                    observer,
                )
            }
            (None, Some(population_opponent)) => {
                run_async_flat_scored_rollout_native_observed_with_population_v1(
                    rollout_config,
                    self.base_seed,
                    self.ladder_opponent.clone(),
                    Some(population_opponent),
                    None,
                    &mut scorer,
                    observer,
                )
            }
            (Some(authority), Some(population_opponent)) => {
                run_async_flat_scored_rollout_native_environment_randomization_with_population_v1(
                    rollout_config,
                    self.base_seed,
                    authority,
                    self.ladder_opponent.clone(),
                    Some(population_opponent),
                    None,
                    &mut scorer,
                    observer,
                )
            }
        };
        phase_recorder.finish_v1(rollout_timer);
        let scorer_accepted_batch_count = scorer.accepted_batch_count;
        let scorer_accepted_decision_count = scorer.accepted_decision_count;
        let scorer_failure = scorer.last_failure.clone();
        if phase_recorder.is_enabled_v1() {
            let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
            drop(scorer);
            phase_recorder.finish_v1(cleanup_timer);
        } else {
            drop(scorer);
        }
        let grouping_timer =
            phase_recorder.start_v1(NativeTrainingPhaseV1::GroupingMaterialization);
        let (rollout, observed_trajectory) = match rollout_result {
            Ok(output) => output,
            Err(AsyncFlatScoredObservedRunErrorV2::Rollout(
                error @ AsyncFlatScoredRolloutErrorV2::ScorerFailed { .. },
            )) => {
                return Err(match scorer_failure {
                    Some(failure) => NativeTrainerErrorV1::Scorer(failure),
                    None => NativeTrainerErrorV1::Rollout(error),
                });
            }
            Err(AsyncFlatScoredObservedRunErrorV2::Rollout(error)) => {
                return Err(NativeTrainerErrorV1::Rollout(error));
            }
            Err(AsyncFlatScoredObservedRunErrorV2::ObserverFailed { phase, error }) => {
                return Err(NativeTrainerErrorV1::ObserverFailed { phase, error });
            }
            Err(AsyncFlatScoredObservedRunErrorV2::ObserverPanicked { phase }) => {
                return Err(NativeTrainerErrorV1::ObserverPanicked { phase });
            }
        };
        validate_scorer_rollout_counters_v2(
            scorer_accepted_batch_count,
            scorer_accepted_decision_count,
            &rollout.metrics,
        )?;
        let NativePolicyObservedTrajectoryWideV1 {
            grouped,
            full_trajectory_receipts,
        } = observed_trajectory;
        validate_grouped_batch_v2(&grouped, first_episode_index, config.batch_episodes)?;
        let expected_episode_count = usize::try_from(config.batch_episodes)
            .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
        if !rollout.all_natural() || rollout.episodes.len() != expected_episode_count {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "rollout must contain exactly the configured natural episodes",
            ));
        }

        let model_digest_before = self
            .train_state_wide_v1()
            .model_v1()
            .parameter_manifest_sha256_wide_v1();
        let parameters_before = self
            .train_state_wide_v1()
            .model_v1()
            .parameter_snapshot_wide_v1();
        let adam_step_before = self.train_state_wide_v1().adam_step_v1();
        let mut candidate_train_state = self.train_state_wide_v1().clone();
        phase_recorder.finish_v1(grouping_timer);
        let (train_result, mut episode_evidence, learner_group_count) =
            train_grouped_candidate_wide_v1(
                &mut candidate_train_state,
                &grouped,
                &full_trajectory_receipts,
                NativeTrainerGroupedTrainConfigV1 {
                    value_coefficient: f32::from_bits(config.value_coefficient_bits),
                    learning_rate: f32::from_bits(config.learning_rate_bits),
                    recompute_worker_limit: config.worker_count,
                    numerical_backend: config.numerical_backend,
                    backward_worker_limit: config.backward_worker_limit,
                },
                phase_recorder,
            )?;
        attach_population_opponent_identity_v1(
            self.population_opponent.as_deref(),
            self.base_seed,
            &mut episode_evidence,
        )?;
        let finalization_timer =
            phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        let parameters_after = candidate_train_state
            .model_v1()
            .parameter_snapshot_wide_v1();
        let model_digest_after = candidate_train_state
            .model_v1()
            .parameter_manifest_sha256_wide_v1();
        let changed_non_gauge_parameter_count =
            changed_non_gauge_parameters_v1(&parameters_before, &parameters_after)?;

        let next_progress = progress_after_successful_update_v2(
            self.progress,
            self.batch_episodes,
            learner_group_count,
            grouped.learner_policy_step_count,
        )?;
        if next_progress.next_episode_index != end_episode_index {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "progress helper must advance the configured batch exactly once",
            ));
        }
        let expected_adam_step = adam_step_before
            .checked_add(1)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        if train_result.adam_step != expected_adam_step {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "one grouped batch must advance Adam exactly once",
            ));
        }
        phase_recorder.finish_v1(finalization_timer);

        let NativePolicyTrainStepResultV1 {
            policy_sum,
            value_sum,
            loss,
            adam_step,
            selected_outputs: source_selected_outputs,
            physical_terms: source_physical_terms,
            gradients,
            scorer_bias_gauge,
        } = train_result;
        let evidence_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::EvidenceConstruction);
        let selected_outputs = source_selected_outputs
            .iter()
            .map(|output| NativeTrainerSelectedOutputEvidenceV1 {
                group_index: output.group_index,
                substep_index: output.substep_index,
                selected_action_index: output.selected_action_index,
                selected_logit_bits: output.selected_logit.to_bits(),
                value_bits: output.value.to_bits(),
                selected_log_probability_bits: output.selected_log_probability.to_bits(),
            })
            .collect();
        let physical_terms = source_physical_terms
            .iter()
            .map(|term| NativeTrainerPhysicalTermEvidenceV1 {
                joint_log_probability_bits: term.joint_log_probability.to_bits(),
                value_bits: term.value.to_bits(),
                terminal_return: term.terminal_return,
                substep_count: term.substep_count,
            })
            .collect();
        let mut evidence = NativeTrainerUpdateEvidenceV2 {
            trainer_contract_identity: NATIVE_TRAINER_CONTRACT_IDENTITY_V2,
            update_elapsed_ns: 0,
            first_episode_index,
            episode_count: config.batch_episodes,
            physical_decision_count: rollout.physical_decision_count,
            policy_step_count: rollout.policy_step_count,
            worker_count: config.worker_count,
            sessions_per_worker: config.sessions_per_worker,
            logical_actor_count,
            broker_batch_target: config.broker_batch_target,
            episodes: episode_evidence,
            learner_group_count,
            learner_policy_step_count: grouped.learner_policy_step_count,
            scorer_accepted_batch_count,
            scorer_accepted_decision_count,
            rollout_metrics: rollout.metrics,
            model_digest_before,
            model_digest_after,
            changed_non_gauge_parameter_count,
            policy_sum_bits: policy_sum.to_bits(),
            value_sum_bits: value_sum.to_bits(),
            loss_bits: loss.to_bits(),
            adam_step_before,
            adam_step_after: adam_step,
            selected_outputs,
            physical_terms,
            scorer_bias_gauge,
        };
        phase_recorder.finish_v1(evidence_timer);

        if phase_recorder.is_enabled_v1() {
            let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
            drop(source_selected_outputs);
            drop(source_physical_terms);
            drop(gradients);
            drop(parameters_before);
            drop(parameters_after);
            drop(grouped);
            drop(full_trajectory_receipts);
            drop(rollout);
            phase_recorder.finish_v1(cleanup_timer);
        }

        let commit_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        self.train_state = NativeTrainerModelStateV2::Wide(candidate_train_state);
        self.progress = next_progress;
        phase_recorder.finish_v1(commit_timer);
        evidence.update_elapsed_ns =
            u64::try_from(update_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        phase_recorder.finish_update_v1(evidence.update_elapsed_ns);
        Ok(evidence)
    }

    #[cfg(test)]
    fn run_even_batch_update_with_mutation_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        mutation: NativePolicyAssociationTestMutationV1,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        assert!(self.pending_test_association_mutation.is_none());
        self.pending_test_association_mutation = Some(mutation);
        self.run_even_batch_update_v2(config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
    }

    #[cfg(test)]
    fn run_even_batch_update_with_train_non_selected_logit_mutation_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        assert!(!self.pending_test_train_non_selected_logit_mutation);
        self.pending_test_train_non_selected_logit_mutation = true;
        self.run_even_batch_update_v2(config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
    }

    #[cfg(test)]
    fn run_even_batch_update_with_train_revalidation_mutation_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
        mutation: NativePolicyTrainRevalidationTestMutationV1,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        assert!(self.pending_test_train_revalidation_mutation.is_none());
        self.pending_test_train_revalidation_mutation = Some(mutation);
        self.run_even_batch_update_v2(config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
    }

    #[cfg(test)]
    fn run_even_batch_update_with_forward_worker_panic_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        assert!(!self.pending_test_forward_worker_panic);
        self.pending_test_forward_worker_panic = true;
        self.run_even_batch_update_v2(config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
    }

    #[cfg(test)]
    fn run_even_batch_update_with_physical_substep_count_mutation_v2(
        &mut self,
        config: &NativeTrainerUpdateConfigV2,
    ) -> Result<NativeTrainerUpdateEvidenceV2, NativeTrainerErrorV1> {
        assert!(!self.pending_test_physical_substep_count_mutation);
        self.pending_test_physical_substep_count_mutation = true;
        self.run_even_batch_update_v2(config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
    }
}

fn validate_progress_u63_v2(progress: NativeTrainerProgressV2) -> Result<(), NativeTrainerErrorV1> {
    for (field, value) in [
        ("next_episode_index", progress.next_episode_index),
        ("successful_update_count", progress.successful_update_count),
        ("completed_episode_count", progress.completed_episode_count),
        (
            "learner_physical_decision_count",
            progress.learner_physical_decision_count,
        ),
        (
            "learner_policy_step_count",
            progress.learner_policy_step_count,
        ),
    ] {
        if value > NATIVE_TRAINER_U63_MAX_V2 {
            return Err(NativeTrainerErrorV1::ProgressOutsideU63 { field, value });
        }
    }
    Ok(())
}

fn progress_after_successful_update_v2(
    progress: NativeTrainerProgressV2,
    batch_episodes: u64,
    learner_physical_decision_count: u64,
    learner_policy_step_count: u64,
) -> Result<NativeTrainerProgressV2, NativeTrainerErrorV1> {
    let next_progress = NativeTrainerProgressV2 {
        next_episode_index: progress
            .next_episode_index
            .checked_add(batch_episodes)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?,
        successful_update_count: progress
            .successful_update_count
            .checked_add(1)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?,
        completed_episode_count: progress
            .completed_episode_count
            .checked_add(batch_episodes)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?,
        learner_physical_decision_count: progress
            .learner_physical_decision_count
            .checked_add(learner_physical_decision_count)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?,
        learner_policy_step_count: progress
            .learner_policy_step_count
            .checked_add(learner_policy_step_count)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?,
    };
    validate_progress_u63_v2(next_progress)?;
    Ok(next_progress)
}

pub(crate) fn validate_resumed_parts_v2(
    base_seed: u64,
    batch_episodes: u64,
    train_state: &NativePolicyValueTrainStateV1,
    progress: NativeTrainerProgressV2,
) -> Result<(), NativeTrainerErrorV1> {
    validate_batch_episodes_v2(batch_episodes)?;
    train_state
        .validate_state_v1()
        .map_err(NativeTrainerErrorV1::Train)?;
    validate_progress_u63_v2(progress)?;

    if progress.next_episode_index & 1 != 0 {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "next episode must begin an even/odd parity pair",
        ));
    }
    if progress.next_episode_index != progress.completed_episode_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "next episode must equal completed episode count",
        ));
    }
    let expected_completed_episode_count = progress
        .successful_update_count
        .checked_mul(batch_episodes)
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    if progress.completed_episode_count != expected_completed_episode_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "completed episode count must equal successful updates times persisted batch episodes",
        ));
    }
    if train_state.adam_step_v1() != progress.successful_update_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "Adam step must equal successful update count",
        ));
    }

    let final_episode_index = progress
        .next_episode_index
        .checked_add(batch_episodes - 1)
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    native_trainer_episode_schedule_v1(base_seed, progress.next_episode_index)
        .map_err(NativeTrainerErrorV1::Schedule)?;
    native_trainer_episode_schedule_v1(base_seed, final_episode_index)
        .map_err(NativeTrainerErrorV1::Schedule)?;
    Ok(())
}

/// Capacity-experiment wide-net sibling of [`validate_resumed_parts_v2`].
pub(crate) fn validate_resumed_parts_wide_v2(
    base_seed: u64,
    batch_episodes: u64,
    train_state: &NativePolicyValueTrainStateWideV1,
    progress: NativeTrainerProgressV2,
) -> Result<(), NativeTrainerErrorV1> {
    validate_batch_episodes_v2(batch_episodes)?;
    train_state
        .validate_state_v1()
        .map_err(NativeTrainerErrorV1::Train)?;
    validate_progress_u63_v2(progress)?;

    if progress.next_episode_index & 1 != 0 {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "next episode must begin an even/odd parity pair",
        ));
    }
    if progress.next_episode_index != progress.completed_episode_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "next episode must equal completed episode count",
        ));
    }
    let expected_completed_episode_count = progress
        .successful_update_count
        .checked_mul(batch_episodes)
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    if progress.completed_episode_count != expected_completed_episode_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "completed episode count must equal successful updates times persisted batch episodes",
        ));
    }
    if train_state.adam_step_v1() != progress.successful_update_count {
        return Err(NativeTrainerErrorV1::ResumeInvariant(
            "Adam step must equal successful update count",
        ));
    }

    let final_episode_index = progress
        .next_episode_index
        .checked_add(batch_episodes - 1)
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    native_trainer_episode_schedule_v1(base_seed, progress.next_episode_index)
        .map_err(NativeTrainerErrorV1::Schedule)?;
    native_trainer_episode_schedule_v1(base_seed, final_episode_index)
        .map_err(NativeTrainerErrorV1::Schedule)?;
    Ok(())
}

#[cfg(test)]
fn mutate_grouped_non_selected_logit_for_test_v1(
    grouped: &mut NativePolicyGroupedTrajectoryV1,
) -> Result<(), NativeTrainerErrorV1> {
    let mut group_index = 0usize;
    for episode in &mut grouped.episodes {
        for group in &mut episode.groups {
            for (substep_index, substep) in group.substeps.iter_mut().enumerate() {
                let selected_action_index =
                    usize::try_from(substep.selected_index).map_err(|_| {
                        NativeTrainerErrorV1::RecomputedOutputMismatch {
                            field: "selected_action_index",
                            group_index,
                            substep_index,
                        }
                    })?;
                if substep.raw_action_logit_bits.len() > 1 {
                    let action_index = if selected_action_index == 0 { 1 } else { 0 };
                    substep.raw_action_logit_bits[action_index] ^= 1;
                    return Ok(());
                }
            }
            group_index = group_index
                .checked_add(1)
                .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        }
    }
    Err(NativeTrainerErrorV1::GroupingInvariant(
        "test requires a non-selected action row",
    ))
}

#[cfg(test)]
fn mutate_grouped_train_revalidation_for_test_v1(
    grouped: &mut NativePolicyGroupedTrajectoryV1,
    mutation: NativePolicyTrainRevalidationTestMutationV1,
) -> Result<(), NativeTrainerErrorV1> {
    let episode_offset = match mutation {
        NativePolicyTrainRevalidationTestMutationV1::ExpectedLogitCount { episode_offset }
        | NativePolicyTrainRevalidationTestMutationV1::Logit { episode_offset }
        | NativePolicyTrainRevalidationTestMutationV1::Value { episode_offset } => episode_offset,
    };
    let episode =
        grouped
            .episodes
            .get_mut(episode_offset)
            .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                "test mutation episode offset is out of range",
            ))?;
    if matches!(
        mutation,
        NativePolicyTrainRevalidationTestMutationV1::Logit { .. }
    ) {
        for group in &mut episode.groups {
            for substep in &mut group.substeps {
                let selected = usize::try_from(substep.selected_index).map_err(|_| {
                    NativeTrainerErrorV1::GroupingInvariant(
                        "test mutation selected index is out of range",
                    )
                })?;
                if substep.raw_action_logit_bits.len() > 1 {
                    let action_index = if selected == 0 { 1 } else { 0 };
                    substep.raw_action_logit_bits[action_index] ^= 1;
                    return Ok(());
                }
            }
        }
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "test requires a non-selected action row in the requested episode",
        ));
    }
    for group in &mut episode.groups {
        if let Some(substep) = group.substeps.first_mut() {
            match mutation {
                NativePolicyTrainRevalidationTestMutationV1::ExpectedLogitCount { .. } => {
                    substep.raw_action_logit_bits.pop().ok_or(
                        NativeTrainerErrorV1::GroupingInvariant(
                            "test requires a nonempty expected-logit vector",
                        ),
                    )?;
                }
                NativePolicyTrainRevalidationTestMutationV1::Logit { .. } => {
                    unreachable!("logit mutation returns before the first-substep mutation path")
                }
                NativePolicyTrainRevalidationTestMutationV1::Value { .. } => {
                    substep.predicted_value_bits ^= 1;
                }
            }
            return Ok(());
        }
    }
    Err(NativeTrainerErrorV1::GroupingInvariant(
        "test requires a learner substep",
    ))
}

fn validate_batch_episodes_v2(batch_episodes: u64) -> Result<(), NativeTrainerErrorV1> {
    if !(NATIVE_TRAINER_MIN_BATCH_EPISODES_V2..=NATIVE_TRAINER_MAX_BATCH_EPISODES_V2)
        .contains(&batch_episodes)
        || batch_episodes & 1 != 0
    {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig("batch_episodes"));
    }
    Ok(())
}

pub(crate) fn validate_update_config_v2(
    config: &NativeTrainerUpdateConfigV2,
) -> Result<(), NativeTrainerErrorV1> {
    validate_batch_episodes_v2(config.batch_episodes)?;
    if config.deck_ids.iter().any(String::is_empty) {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig("deck_ids"));
    }
    if !(1..=ASYNC_ROLLOUT_MAX_WORKERS_V2).contains(&config.worker_count) {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig("worker_count"));
    }
    if !(1..=ASYNC_ROLLOUT_MAX_SESSIONS_PER_WORKER_V2).contains(&config.sessions_per_worker) {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "sessions_per_worker",
        ));
    }
    let logical_actor_count = config
        .worker_count
        .checked_mul(config.sessions_per_worker)
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    if !(1..=logical_actor_count).contains(&config.broker_batch_target) {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "broker_batch_target",
        ));
    }
    if config.max_physical_decisions == 0 {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "max_physical_decisions",
        ));
    }
    if config.max_policy_steps == 0 {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "max_policy_steps",
        ));
    }
    if config.scheduler_timeout.is_zero() {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "scheduler_timeout",
        ));
    }
    let value_coefficient = f32::from_bits(config.value_coefficient_bits);
    if !value_coefficient.is_finite() || value_coefficient <= 0.0 {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "value_coefficient",
        ));
    }
    let learning_rate = f32::from_bits(config.learning_rate_bits);
    if !learning_rate.is_finite() || learning_rate <= 0.0 {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig("learning_rate"));
    }
    if !config
        .numerical_backend
        .accepts_backward_worker_limit_v1(config.backward_worker_limit)
    {
        return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
            "backward_worker_limit",
        ));
    }
    Ok(())
}

fn validate_scorer_rollout_counters_v2(
    scorer_accepted_batch_count: u64,
    scorer_accepted_decision_count: u64,
    rollout_metrics: &AsyncFlatScoredRolloutMetricsV2,
) -> Result<(), NativeTrainerErrorV1> {
    if scorer_accepted_batch_count != rollout_metrics.scorer_batch_count
        || scorer_accepted_decision_count != rollout_metrics.scored_decision_count
        || scorer_accepted_decision_count != rollout_metrics.sampled_action_count
        || scorer_accepted_decision_count != rollout_metrics.batch_width_sum
    {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "scorer accepted counters must exactly match rollout counters",
        ));
    }
    Ok(())
}

// Generic over the scoring-input type for the same reason
// `validate_full_trajectory_receipts_v1` is: every field touched here comes
// from the shape-neutral grouping core. Serves both the frozen and the
// capacity-experiment wide-net path (task item 3); monomorphizes to
// byte-identical code at the existing frozen call site.
fn validate_grouped_batch_v2<Input>(
    grouped: &FlatGroupedTrajectoryBatchCore<FlatDecisionBindingV2, Input>,
    first_episode_index: u64,
    batch_episodes: u64,
) -> Result<(), NativeTrainerErrorV1> {
    let expected_episode_count =
        usize::try_from(batch_episodes).map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if grouped.learner_seat_rule != FlatPhysicalLearnerSeatRuleCore::EpisodeParity
        || grouped.first_episode_id != first_episode_index
        || grouped.episode_count != batch_episodes
        || grouped.episodes.len() != expected_episode_count
    {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "alternating-seat batch envelope",
        ));
    }
    for (offset, episode) in grouped.episodes.iter().enumerate() {
        let expected_episode = first_episode_index
            .checked_add(u64::try_from(offset).map_err(|_| NativeTrainerErrorV1::CounterOverflow)?)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        let expected_seat = if expected_episode & 1 == 0 {
            PlayerSeatV1::P0
        } else {
            PlayerSeatV1::P1
        };
        if episode.episode_id != expected_episode || episode.learner_seat != expected_seat {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "alternating-seat episode order",
            ));
        }
    }
    match grouped.update_staging {
        FlatPhysicalUpdateStagingCore::Ready {
            learner_group_count,
        } if learner_group_count > 0
            && learner_group_count == grouped.learner_physical_decision_count =>
        {
            Ok(())
        }
        _ => Err(NativeTrainerErrorV1::GroupingInvariant(
            "nonzero canonical learner groups",
        )),
    }
}

/// Records each episode's population-opponent identity without touching
/// gameplay, seeding, or learning math: it recomputes the same deterministic
/// `(base_seed, episode_index)` slot selection
/// [`PopulationOpponentEngineV1::slot_for_episode_v1`] already made during
/// the rollout that just produced these episodes, then reads off the
/// selected slot's immutable checkpoint identity. Pure post-processing, run
/// once per update after grouping; no new inference and no shared state.
/// Leaves every field `None` when no population opponent is installed
/// (ladder opponent or plain self-play).
fn attach_population_opponent_identity_v1(
    population_opponent: Option<&PopulationOpponentEngineV1>,
    base_seed: u64,
    episodes: &mut [NativeTrainerEpisodeEvidenceV1],
) -> Result<(), NativeTrainerErrorV1> {
    let Some(population_opponent) = population_opponent else {
        return Ok(());
    };
    for episode in episodes {
        let slot = population_opponent
            .slot_for_episode_v1(base_seed, episode.episode_index)
            .map_err(|_| {
                NativeTrainerErrorV1::GroupingInvariant(
                    "population opponent slot recomputation failed",
                )
            })?;
        episode.opponent_population_slot = Some(slot.index_v1() as u8);
        episode.opponent_occupant_class =
            Some(population_opponent.occupant_class_for_slot_v1(slot));
        // CLAUDE-SEARCHER-POOL-AUTHORITY-SHEET-V1.md Section 6 item 5
        // (commit `1d817d7` precedent): exactly one of the two identity
        // pairs is populated, matching `slot_kind_v1`. Pure recomputation
        // after the episode already exists; no new inference, no shared
        // state, cannot influence gameplay or learning.
        match (
            population_opponent.checkpoint_identity_for_slot_v1(slot),
            population_opponent.search_authority_identity_for_slot_v1(slot),
        ) {
            (Some((run_sha256, checkpoint_manifest_sha256)), None) => {
                episode.opponent_run_sha256 = Some(run_sha256);
                episode.opponent_checkpoint_manifest_sha256 = Some(checkpoint_manifest_sha256);
                episode.opponent_search_tier = None;
                episode.opponent_search_authority_sha256 = None;
            }
            (None, Some((tier, authority_sha256))) => {
                episode.opponent_run_sha256 = None;
                episode.opponent_checkpoint_manifest_sha256 = None;
                episode.opponent_search_tier = Some(tier);
                episode.opponent_search_authority_sha256 = Some(authority_sha256);
            }
            (None, None) | (Some(_), Some(_)) => {
                return Err(NativeTrainerErrorV1::GroupingInvariant(
                    "population slot occupant identity is neither exactly checkpoint nor exactly search",
                ));
            }
        }
    }
    Ok(())
}

/// v4 cell key role: the learner's physical seat under the unchanged
/// P0-first production start
/// (`docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`
/// section 2).
fn baseline_role_for_seat_v4(learner_seat: PlayerSeatV1) -> BaselineRoleV4 {
    match learner_seat {
        PlayerSeatV1::P0 => BaselineRoleV4::P0,
        PlayerSeatV1::P1 => BaselineRoleV4::P1,
    }
}

/// v4 pre-step cell lookup (contract section 5): recomputes the same
/// side-effect-free `(base_seed, episode_index)` opponent-identity
/// resolution [`attach_population_opponent_identity_v1`] performs AFTER the
/// step, but BEFORE training, so the strict-lag committed baseline `c_t` can
/// label each episode's physical groups before any forward/backward work
/// runs. Returns, in `episodes` order, the f32 bit pattern the trainer
/// subtracts for that episode (zero for a cell the baseline state has never
/// observed). Fails closed when no population opponent is installed, or
/// when an episode's resolved occupant is not a checkpoint-manifest
/// identity: v4 cells are keyed on checkpoint manifest SHA-256 only, and
/// contract section 5 requires the 8-slot manifest engine for any v4 run.
fn resolve_baseline_bits_per_episode_v4(
    baseline_state: &NativeBaselineStateV4,
    population_opponent: Option<&PopulationOpponentEngineV1>,
    base_seed: u64,
    episodes: impl Iterator<Item = (u64, PlayerSeatV1)>,
) -> Result<Vec<u32>, NativeTrainerErrorV1> {
    let population_opponent =
        population_opponent.ok_or(NativeTrainerErrorV1::GroupingInvariant(
            "v4 baseline state requires a population opponent engine",
        ))?;
    episodes
        .map(|(episode_id, learner_seat)| {
            let slot = population_opponent
                .slot_for_episode_v1(base_seed, episode_id)
                .map_err(|_| {
                    NativeTrainerErrorV1::GroupingInvariant(
                        "population opponent slot recomputation failed",
                    )
                })?;
            let (_, checkpoint_manifest_sha256) = population_opponent
                .checkpoint_identity_for_slot_v1(slot)
                .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                    "v4 baseline cell requires a checkpoint-manifest opponent identity",
                ))?;
            let key = BaselineCellKeyV4::new_v4(
                lower_hex_raw32_v1(checkpoint_manifest_sha256),
                baseline_role_for_seat_v4(learner_seat),
            )
            .map_err(|_| {
                NativeTrainerErrorV1::GroupingInvariant("v4 baseline cell key is invalid")
            })?;
            Ok(baseline_state.c_for_cell_v4(&key).to_bits())
        })
        .collect()
}

/// v4 post-step observation builder (contract section 3 step 4): folds the
/// completed update's learner physical terms into per-cell decision-weighted
/// residual sums. `episodes` and `physical_terms` must already be in the
/// trainer's own batch order, with `episodes`' `learner_group_count`s
/// exactly partitioning `physical_terms`; every consumed episode must carry
/// a resolved checkpoint-manifest opponent identity (contract section 5).
/// Pure and side-effect-free: it neither reads nor writes any
/// [`NativeBaselineStateV4`]; applying the result via
/// [`NativeBaselineStateV4::apply_update_v4`] is a later task's job.
fn build_baseline_observations_v4(
    episodes: &[NativeTrainerEpisodeEvidenceV1],
    physical_terms: &[NativeTrainerPhysicalTermEvidenceV1],
) -> Result<Vec<BaselineObservationV4>, NativeTrainerErrorV1> {
    let mut sums: std::collections::BTreeMap<BaselineCellKeyV4, (f64, u64, u64)> =
        std::collections::BTreeMap::new();
    let mut term_offset = 0_usize;
    for episode in episodes {
        let checkpoint_manifest_sha256 = episode.opponent_checkpoint_manifest_sha256.ok_or(
            NativeTrainerErrorV1::GroupingInvariant(
                "v4 baseline observation requires a checkpoint-manifest opponent identity",
            ),
        )?;
        let key = BaselineCellKeyV4::new_v4(
            lower_hex_raw32_v1(checkpoint_manifest_sha256),
            baseline_role_for_seat_v4(episode.learner_seat),
        )
        .map_err(|_| NativeTrainerErrorV1::GroupingInvariant("v4 baseline cell key is invalid"))?;
        let group_count = usize::try_from(episode.learner_group_count)
            .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
        let terms = physical_terms
            .get(term_offset..term_offset + group_count)
            .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                "v4 baseline observation physical term count",
            ))?;
        term_offset += group_count;
        let entry = sums.entry(key).or_insert((0.0_f64, 0_u64, 0_u64));
        for term in terms {
            // Contract-pinned f32 residual form (review finding P1): the
            // per-term residual is computed as an f32 subtraction, then
            // widened for the f64 accumulation, matching the v4 evidence
            // validator's arithmetic bit for bit.
            let residual = f32::from(term.terminal_return) - f32::from_bits(term.value_bits);
            entry.0 += f64::from(residual);
            entry.1 = entry
                .1
                .checked_add(1)
                .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        }
        entry.2 = entry
            .2
            .checked_add(1)
            .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    }
    if term_offset != physical_terms.len() {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "v4 baseline observation physical term count",
        ));
    }
    Ok(sums
        .into_iter()
        .map(
            |(key, (residual_sum_f64, decision_count, episode_count))| BaselineObservationV4 {
                key,
                residual_sum_f64,
                decision_count,
                episode_count,
            },
        )
        .collect())
}

#[allow(clippy::too_many_arguments)]
fn train_grouped_candidate_v1(
    candidate: &mut NativePolicyValueTrainStateV1,
    grouped: &NativePolicyGroupedTrajectoryV1,
    full_trajectory_receipts: &[NativeTrainingTrajectoryReceiptV2],
    execution: NativeTrainerGroupedTrainConfigV1,
    // v4 cell labeling (contract section 5): resolved per-episode baseline
    // `c_t` bits, in `grouped.episodes` order. `None` reproduces v3
    // (every group's `baseline_bits` is zero); `Some` must have exactly
    // `grouped.episodes.len()` entries.
    baseline_bits_per_episode: Option<&[u32]>,
    #[cfg(test)] policy_anchor: Option<&NativePolicyAnchorRuntimeV1>,
    #[cfg(test)] test_physical_substep_count_mutation: bool,
    phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
) -> Result<
    (
        NativePolicyTrainStepResultV1,
        Vec<NativeTrainerEpisodeEvidenceV1>,
        u64,
    ),
    NativeTrainerErrorV1,
> {
    let grouping_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::GroupingMaterialization);
    let mut source_groups = Vec::new();
    let mut terminal_returns = Vec::new();
    let mut baseline_bits_list = Vec::new();
    let episode_capacity = usize::try_from(grouped.episode_count)
        .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if full_trajectory_receipts.len() != episode_capacity {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "full trajectory receipt count",
        ));
    }
    if let Some(per_episode) = baseline_bits_per_episode {
        if per_episode.len() != episode_capacity {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "baseline_bits_per_episode count",
            ));
        }
    }
    let mut episode_evidence = Vec::with_capacity(episode_capacity);
    for (episode_offset, episode) in grouped.episodes.iter().enumerate() {
        let episode_baseline_bits =
            baseline_bits_per_episode.map_or(0_u32, |per_episode| per_episode[episode_offset]);
        let mut matching_receipts = full_trajectory_receipts
            .iter()
            .filter(|receipt| receipt.episode_index() == episode.episode_id);
        let full_trajectory_receipt =
            matching_receipts
                .next()
                .copied()
                .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                    "episode evidence is missing its full trajectory receipt",
                ))?;
        if matching_receipts.next().is_some() {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "episode evidence has duplicate full trajectory receipts",
            ));
        }
        let terminal_return = i8::try_from(episode.learner_return).map_err(|_| {
            NativeTrainerErrorV1::TerminalReturnRange {
                episode_index: episode.episode_id,
                value: episode.learner_return,
            }
        })?;
        if !matches!(terminal_return, -1..=1) {
            return Err(NativeTrainerErrorV1::TerminalReturnRange {
                episode_index: episode.episode_id,
                value: episode.learner_return,
            });
        }
        episode_evidence.push(NativeTrainerEpisodeEvidenceV1 {
            episode_index: episode.episode_id,
            learner_seat: episode.learner_seat,
            learner_return: terminal_return,
            learner_group_count: u64::try_from(episode.groups.len())
                .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?,
            learner_policy_step_count: episode.learner_policy_step_count,
            learner_trace_hash: episode.learner_trace_hash,
            terminal_outcome: episode.terminal.terminal_outcome,
            full_trajectory_receipt,
            opponent_population_slot: None,
            opponent_occupant_class: None,
            opponent_run_sha256: None,
            opponent_checkpoint_manifest_sha256: None,
            opponent_search_tier: None,
            opponent_search_authority_sha256: None,
            scoring_weight_version: None,
            consuming_update_version: None,
        });
        for group in &episode.groups {
            source_groups.push(group);
            terminal_returns.push(terminal_return);
            baseline_bits_list.push(episode_baseline_bits);
        }
    }
    let learner_group_count =
        u64::try_from(source_groups.len()).map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if learner_group_count == 0 || learner_group_count != grouped.learner_physical_decision_count {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "group count does not match grouped staging",
        ));
    }

    let borrowed_substeps = source_groups
        .iter()
        .enumerate()
        .map(|(group_index, group)| {
            group
                .substeps
                .iter()
                .enumerate()
                .map(|(substep_index, substep)| {
                    Ok(NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Packed {
                            encoded: Box::new(native_encoded_decision_view_v1(
                                &substep.scoring_inputs.tensor,
                            )),
                            tape: &substep.scoring_inputs.tape,
                        },
                        selected_action_index: usize::try_from(substep.selected_index).map_err(
                            |_| NativeTrainerErrorV1::RecomputedOutputMismatch {
                                field: "selected_action_index",
                                group_index,
                                substep_index,
                            },
                        )?,
                        expected_raw_action_logit_bits: &substep.raw_action_logit_bits,
                        expected_value_bits: substep.predicted_value_bits,
                    })
                })
                .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()
        })
        .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()?;
    let borrowed_groups = borrowed_substeps
        .iter()
        .zip(&terminal_returns)
        .zip(&baseline_bits_list)
        .map(
            |((substeps, terminal_return), baseline_bits)| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: *terminal_return,
                baseline_bits: *baseline_bits,
            },
        )
        .collect::<Vec<_>>();
    #[cfg(test)]
    let _policy_anchor_target_probabilities = policy_anchor
        .map(|anchor| {
            source_groups
                .iter()
                .enumerate()
                .map(|(group_index, group)| {
                    group
                        .substeps
                        .iter()
                        .enumerate()
                        .map(|(substep_index, substep)| {
                            let encoded =
                                native_encoded_decision_view_v1(&substep.scoring_inputs.tensor);
                            let output = anchor
                                .model
                                .forward_v1(encoded)
                                .map_err(NativePolicyTrainErrorV1::from)
                                .map_err(NativeTrainerErrorV1::Train)?;
                            if output.logits.len() != substep.raw_action_logit_bits.len() {
                                return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                                    field: "policy_anchor_action_count",
                                    group_index,
                                    substep_index,
                                });
                            }
                            native_policy_anchor_probabilities_v1(&output.logits).map_err(|_| {
                                NativeTrainerErrorV1::Train(NativePolicyTrainErrorV1::CudaBackend {
                                    code: "policy-anchor-target-softmax",
                                })
                            })
                        })
                        .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()
                })
                .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()
        })
        .transpose()?;
    phase_recorder.finish_v1(grouping_timer);
    let result = match execution.numerical_backend {
        NativeTrainingNumericalBackendV1::Sequential => candidate
            .train_step_with_recompute_workers_profiled_v1(
                &borrowed_groups,
                execution.value_coefficient,
                execution.learning_rate,
                execution.recompute_worker_limit,
                phase_recorder,
            ),
        NativeTrainingNumericalBackendV1::FixedFourPartitions => candidate
            .train_step_with_fixed_partition_parallel_backward_profiled_v1(
                &borrowed_groups,
                execution.value_coefficient,
                execution.learning_rate,
                execution.recompute_worker_limit,
                execution.backward_worker_limit,
                phase_recorder,
            ),
        // The device-resident bridge: dense group loss on the GPU, evidence
        // recomputed host-side from the CUDA outputs, CPU state replaced
        // through the validating snapshot constructor.
        #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
        NativeTrainingNumericalBackendV1::CudaBurnDense => {
            #[cfg(test)]
            if let (Some(anchor), Some(targets)) =
                (policy_anchor, _policy_anchor_target_probabilities.as_ref())
            {
                crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_policy_anchor_v1(
                    candidate,
                    &borrowed_groups,
                    targets,
                    anchor.coefficient.value_v1(),
                    execution.value_coefficient,
                    execution.learning_rate,
                )
            } else {
                crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_v1(
                    candidate,
                    &borrowed_groups,
                    execution.value_coefficient,
                    execution.learning_rate,
                )
            }
            #[cfg(not(test))]
            {
                crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_v1(
                    candidate,
                    &borrowed_groups,
                    execution.value_coefficient,
                    execution.learning_rate,
                )
            }
        }
        #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
        NativeTrainingNumericalBackendV1::CudaBurnDense => {
            return Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                "cuda-burn-dense-backend-not-compiled",
            ));
        }
    }
    .map_err(NativeTrainerErrorV1::Train)?;
    #[cfg(test)]
    let mut result = result;
    #[cfg(test)]
    if test_physical_substep_count_mutation {
        let term =
            result
                .physical_terms
                .first_mut()
                .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                    "test requires one physical loss term",
                ))?;
        term.substep_count ^= 1;
    }
    let finalization_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
    verify_recomputed_outputs_v1(&source_groups, &terminal_returns, &result)?;
    if episode_evidence.len() != episode_capacity {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "episode evidence count",
        ));
    }
    phase_recorder.finish_v1(finalization_timer);
    if phase_recorder.is_enabled_v1() {
        let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
        drop(borrowed_groups);
        drop(borrowed_substeps);
        drop(source_groups);
        drop(terminal_returns);
        drop(baseline_bits_list);
        phase_recorder.finish_v1(cleanup_timer);
    }
    Ok((result, episode_evidence, learner_group_count))
}

/// Capacity-experiment wide-net sibling of [`train_grouped_candidate_v1`]
/// (task item 3). Identical grouping/evidence shape; two differences:
/// (1) each substep's forward input is the `Encoded` variant (no packed
/// backward tape -- the wide rollout scorer retains none, and the only
/// backend below reads solely the encoded tensor, discarding any tape); (2)
/// the only admitted numerical backend is `CudaBurnDense`
/// (`train_step_cuda_burn_dense_wide_v1`), matching the capacity contract's
/// CUDA-only, record-only wide protocol -- every other backend fails closed
/// rather than silently picking a CPU backward path that has no wide
/// implementation. The frozen function above is untouched.
#[cfg_attr(
    not(feature = "experimental-burn-net8-packed-cuda-v1"),
    allow(unused_variables)
)]
fn train_grouped_candidate_wide_v1(
    candidate: &mut NativePolicyValueTrainStateWideV1,
    grouped: &NativePolicyGroupedTrajectoryWideV1,
    full_trajectory_receipts: &[NativeTrainingTrajectoryReceiptV2],
    execution: NativeTrainerGroupedTrainConfigV1,
    phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
) -> Result<
    (
        NativePolicyTrainStepResultV1,
        Vec<NativeTrainerEpisodeEvidenceV1>,
        u64,
    ),
    NativeTrainerErrorV1,
> {
    let grouping_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::GroupingMaterialization);
    let mut source_groups = Vec::new();
    let mut terminal_returns = Vec::new();
    let episode_capacity = usize::try_from(grouped.episode_count)
        .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if full_trajectory_receipts.len() != episode_capacity {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "full trajectory receipt count",
        ));
    }
    let mut episode_evidence = Vec::with_capacity(episode_capacity);
    for episode in &grouped.episodes {
        let mut matching_receipts = full_trajectory_receipts
            .iter()
            .filter(|receipt| receipt.episode_index() == episode.episode_id);
        let full_trajectory_receipt =
            matching_receipts
                .next()
                .copied()
                .ok_or(NativeTrainerErrorV1::GroupingInvariant(
                    "episode evidence is missing its full trajectory receipt",
                ))?;
        if matching_receipts.next().is_some() {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "episode evidence has duplicate full trajectory receipts",
            ));
        }
        let terminal_return = i8::try_from(episode.learner_return).map_err(|_| {
            NativeTrainerErrorV1::TerminalReturnRange {
                episode_index: episode.episode_id,
                value: episode.learner_return,
            }
        })?;
        if !matches!(terminal_return, -1..=1) {
            return Err(NativeTrainerErrorV1::TerminalReturnRange {
                episode_index: episode.episode_id,
                value: episode.learner_return,
            });
        }
        episode_evidence.push(NativeTrainerEpisodeEvidenceV1 {
            episode_index: episode.episode_id,
            learner_seat: episode.learner_seat,
            learner_return: terminal_return,
            learner_group_count: u64::try_from(episode.groups.len())
                .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?,
            learner_policy_step_count: episode.learner_policy_step_count,
            learner_trace_hash: episode.learner_trace_hash,
            terminal_outcome: episode.terminal.terminal_outcome,
            full_trajectory_receipt,
            opponent_population_slot: None,
            opponent_occupant_class: None,
            opponent_run_sha256: None,
            opponent_checkpoint_manifest_sha256: None,
            opponent_search_tier: None,
            opponent_search_authority_sha256: None,
            scoring_weight_version: None,
            consuming_update_version: None,
        });
        for group in &episode.groups {
            source_groups.push(group);
            terminal_returns.push(terminal_return);
        }
    }
    let learner_group_count =
        u64::try_from(source_groups.len()).map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if learner_group_count == 0 || learner_group_count != grouped.learner_physical_decision_count {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "group count does not match grouped staging",
        ));
    }

    let borrowed_substeps = source_groups
        .iter()
        .enumerate()
        .map(|(group_index, group)| {
            group
                .substeps
                .iter()
                .enumerate()
                .map(|(substep_index, substep)| {
                    Ok(NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Encoded(Box::new(
                            native_encoded_decision_view_v1(&substep.scoring_inputs.tensor),
                        )),
                        selected_action_index: usize::try_from(substep.selected_index).map_err(
                            |_| NativeTrainerErrorV1::RecomputedOutputMismatch {
                                field: "selected_action_index",
                                group_index,
                                substep_index,
                            },
                        )?,
                        expected_raw_action_logit_bits: &substep.raw_action_logit_bits,
                        expected_value_bits: substep.predicted_value_bits,
                    })
                })
                .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()
        })
        .collect::<Result<Vec<_>, NativeTrainerErrorV1>>()?;
    let borrowed_groups = borrowed_substeps
        .iter()
        .zip(&terminal_returns)
        .map(
            |(substeps, terminal_return)| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: *terminal_return,
                // The wide-net capacity-experiment path is out of scope for
                // v4 (contract: "The wide model path is out of scope.").
                baseline_bits: 0,
            },
        )
        .collect::<Vec<_>>();
    phase_recorder.finish_v1(grouping_timer);
    let result = match execution.numerical_backend {
        #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
        NativeTrainingNumericalBackendV1::CudaBurnDense => {
            crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_wide_v1(
                candidate,
                &borrowed_groups,
                execution.value_coefficient,
                execution.learning_rate,
            )
            .map_err(NativeTrainerErrorV1::Train)
        }
        #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
        NativeTrainingNumericalBackendV1::CudaBurnDense => Err(
            NativeTrainerErrorV1::InvalidUpdateConfig("cuda-burn-dense-backend-not-compiled"),
        ),
        NativeTrainingNumericalBackendV1::Sequential
        | NativeTrainingNumericalBackendV1::FixedFourPartitions => {
            Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                "wide-architecture protocol requires the CudaBurnDense numerical backend",
            ))
        }
    }?;
    let finalization_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
    verify_recomputed_outputs_v1(&source_groups, &terminal_returns, &result)?;
    if episode_evidence.len() != episode_capacity {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "episode evidence count",
        ));
    }
    phase_recorder.finish_v1(finalization_timer);
    if phase_recorder.is_enabled_v1() {
        let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
        drop(borrowed_groups);
        drop(borrowed_substeps);
        drop(source_groups);
        drop(terminal_returns);
        phase_recorder.finish_v1(cleanup_timer);
    }
    Ok((result, episode_evidence, learner_group_count))
}

// Generic over the scoring-input type for the same reason
// `validate_full_trajectory_receipts_v1` is: every field touched here is
// either a plain group/substep-level scalar (`raw_action_logit_bits`,
// `selected_index`, `predicted_value_bits`, ...) or an already-recomputed
// `result` field, never `scoring_inputs` itself. Serves both the frozen and
// the capacity-experiment wide-net path (task item 3); monomorphizes to
// byte-identical code at the existing frozen call site.
fn verify_recomputed_outputs_v1<Input>(
    source_groups: &[&crate::private_physical_trajectory_core::FlatPhysicalDecisionSampleCore<
        FlatDecisionBindingV2,
        Input,
    >],
    terminal_returns: &[i8],
    result: &crate::native_policy_train_step_v1::NativePolicyTrainStepResultV1,
) -> Result<(), NativeTrainerErrorV1> {
    let expected_substep_count = source_groups
        .iter()
        .try_fold(0usize, |sum, group| sum.checked_add(group.substeps.len()))
        .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
    if terminal_returns.len() != source_groups.len()
        || result.selected_outputs.len() != expected_substep_count
        || result.physical_terms.len() != source_groups.len()
    {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "train result cardinality",
        ));
    }
    let mut output_index = 0usize;
    let mut selected_output_group_counts = vec![0_u32; source_groups.len()];
    for (group_index, group) in source_groups.iter().enumerate() {
        for (substep_index, substep) in group.substeps.iter().enumerate() {
            let output = &result.selected_outputs[output_index];
            let selected = usize::try_from(substep.selected_index).map_err(|_| {
                NativeTrainerErrorV1::RecomputedOutputMismatch {
                    field: "selected_action_index",
                    group_index,
                    substep_index,
                }
            })?;
            let expected_logit_bits = substep.raw_action_logit_bits.get(selected).copied().ok_or(
                NativeTrainerErrorV1::RecomputedOutputMismatch {
                    field: "selected_logit",
                    group_index,
                    substep_index,
                },
            )?;
            let mismatch = if output.group_index != group_index
                || output.substep_index != substep_index
                || output.selected_action_index != selected
            {
                Some("selected_action_index")
            } else if output.selected_logit.to_bits() != expected_logit_bits {
                Some("selected_logit")
            } else if output.value.to_bits() != substep.predicted_value_bits {
                Some("value")
            } else if output.selected_log_probability.to_bits()
                != substep.selected_log_probability_bits
            {
                Some("selected_log_probability")
            } else {
                None
            };
            if let Some(field) = mismatch {
                return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                    field,
                    group_index,
                    substep_index,
                });
            }
            selected_output_group_counts[output.group_index] = selected_output_group_counts
                [output.group_index]
                .checked_add(1)
                .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
            output_index += 1;
        }
        let term = &result.physical_terms[group_index];
        if term.joint_log_probability.to_bits() != group.joint_selected_log_probability_bits {
            return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                field: "joint_log_probability",
                group_index,
                substep_index: 0,
            });
        }
        if term.value.to_bits() != group.value_bits {
            return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                field: "first_value",
                group_index,
                substep_index: 0,
            });
        }
        if term.terminal_return != terminal_returns[group_index] {
            return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                field: "terminal_return",
                group_index,
                substep_index: 0,
            });
        }
        verify_physical_term_substep_count_v1(
            group_index,
            group.substeps.len(),
            selected_output_group_counts[group_index],
            term.substep_count,
        )?;
    }
    Ok(())
}

fn verify_physical_term_substep_count_v1(
    group_index: usize,
    direct_group_substep_count: usize,
    selected_output_substep_count: u32,
    recorded_substep_count: u32,
) -> Result<(), NativeTrainerErrorV1> {
    let direct_group_substep_count = u32::try_from(direct_group_substep_count)
        .map_err(|_| NativeTrainerErrorV1::CounterOverflow)?;
    if direct_group_substep_count == 0
        || direct_group_substep_count != selected_output_substep_count
        || direct_group_substep_count != recorded_substep_count
    {
        return Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
            field: "substep_count",
            group_index,
            substep_index: 0,
        });
    }
    Ok(())
}

fn changed_non_gauge_parameters_v1(
    before: &[NativeNamedParameterV1],
    after: &[NativeNamedParameterV1],
) -> Result<usize, NativeTrainerErrorV1> {
    if before.len() != after.len() {
        return Err(NativeTrainerErrorV1::GroupingInvariant(
            "parameter manifest length",
        ));
    }
    let mut changed = 0usize;
    for (before, after) in before.iter().zip(after) {
        if before.name != after.name
            || before.shape != after.shape
            || before.values.len() != after.values.len()
            || !after.values.iter().all(|value| value.is_finite())
        {
            return Err(NativeTrainerErrorV1::GroupingInvariant(
                "candidate parameter manifest",
            ));
        }
        let differs = before
            .values
            .iter()
            .zip(&after.values)
            .any(|(left, right)| left.to_bits() != right.to_bits());
        if before.name == "scorer.2.bias" {
            if differs {
                return Err(NativeTrainerErrorV1::GroupingInvariant(
                    "scorer bias gauge anchor",
                ));
            }
        } else if differs {
            changed = changed
                .checked_add(1)
                .ok_or(NativeTrainerErrorV1::CounterOverflow)?;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::async_flat_scored_rollout_v1::acquire_async_flat_scored_test_lock_v1;
    use crate::common_model_snapshot_v1::{
        common_model_snapshot_paths_v1, BASE_SEED_V1 as SNAPSHOT_AUTHORITY_BASE_SEED_V1,
        MODEL_INIT_SEED_V1 as SNAPSHOT_MODEL_INIT_SEED_V1, SNAPSHOT_IDENTITY_V1,
    };
    use crate::kernel_native_search_opponent_v1::{
        KernelNativeSearchAuthorityV1, KernelNativeSearchOpponentV1, KernelNativeSearchTierV1,
        KERNEL_NATIVE_SEARCH_AUTHORITY_KIND_V1, KERNEL_NATIVE_SEARCH_AUTHORIZED_POOL_SEEDS_V1,
    };
    use crate::native_policy_train_step_v1::NativePolicyValueTrainStateV1;
    use crate::native_policy_value_net_v1::{
        NativePolicyValueModelConfigV1, NativePolicyValueNetV1,
    };
    use crate::native_train_state_payload_v1::{
        decode_native_train_state_payload_verified_v1, encode_native_train_state_payload_v1,
    };
    use crate::native_trainer_schedule_v1::derive_native_trainer_model_init_seed_v1;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SNAPSHOT_CORRUPTION_ORDINAL_V1: AtomicU64 = AtomicU64::new(0);

    struct CorruptedSnapshotPayloadV1 {
        path: PathBuf,
    }

    impl CorruptedSnapshotPayloadV1 {
        fn new_v1() -> Self {
            let ordinal = SNAPSHOT_CORRUPTION_ORDINAL_V1.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "mtg-kernel-native-trainer-corrupt-snapshot-v1-{}-{ordinal}.f32le",
                std::process::id()
            ));
            let mut payload =
                include_bytes!("../../data/common_model_snapshot_v1/parameters.f32le").to_vec();
            payload[0] ^= 1;
            fs::write(&path, payload).expect("write isolated corrupted snapshot payload");
            Self { path }
        }
    }

    impl Drop for CorruptedSnapshotPayloadV1 {
        fn drop(&mut self) {
            fs::remove_file(&self.path).expect("remove isolated corrupted snapshot payload");
        }
    }

    fn burn_pair_config_v2(
        worker_count: usize,
        sessions_per_worker: usize,
        broker_batch_target: usize,
    ) -> NativeTrainerUpdateConfigV2 {
        NativeTrainerUpdateConfigV2 {
            deck_ids: ["Burn".to_owned(), "Burn".to_owned()],
            batch_episodes: 2,
            max_physical_decisions: 5_000,
            max_policy_steps: 640_000,
            worker_count,
            sessions_per_worker,
            broker_batch_target,
            scheduler_timeout: Duration::from_secs(600),
            measure_broker_service_time: false,
            value_coefficient_bits: 0.5f32.to_bits(),
            learning_rate_bits: 0.001f32.to_bits(),
            numerical_backend: NativeTrainingNumericalBackendV1::Sequential,
            backward_worker_limit: 1,
        }
    }

    fn burn_even_batch_config_v2(
        batch_episodes: u64,
        worker_count: usize,
        sessions_per_worker: usize,
        broker_batch_target: usize,
    ) -> NativeTrainerUpdateConfigV2 {
        let mut config =
            burn_pair_config_v2(worker_count, sessions_per_worker, broker_batch_target);
        config.batch_episodes = batch_episodes;
        config
    }

    fn trainer_v2(batch_episodes: u64) -> NativeTrainerStateV2 {
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let train_state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        NativeTrainerStateV2::new_v2(71_501, batch_episodes, train_state).unwrap()
    }

    fn exact_state_snapshot_v1(
        trainer: &NativeTrainerStateV2,
    ) -> (
        NativeTrainerProgressV2,
        u64,
        u32,
        Vec<NativeNamedParameterV1>,
        Vec<NativeNamedParameterV1>,
        Vec<NativeNamedParameterV1>,
    ) {
        (
            trainer.progress_v2(),
            trainer.train_state_v1().adam_step_v1(),
            trainer.train_state_v1().scorer_bias_anchor_f32_bits_v1(),
            trainer.train_state_v1().model_v1().parameter_snapshot_v1(),
            trainer.train_state_v1().first_moment_snapshot_v1(),
            trainer.train_state_v1().second_moment_snapshot_v1(),
        )
    }

    fn gauge_value_bits_v1(parameters: &[NativeNamedParameterV1]) -> u32 {
        parameters
            .iter()
            .find(|parameter| parameter.name == "scorer.2.bias")
            .unwrap()
            .values[0]
            .to_bits()
    }

    #[test]
    fn physical_term_substep_count_requires_direct_positive_histogram_match() {
        assert_eq!(verify_physical_term_substep_count_v1(7, 2, 2, 2), Ok(()));
        for (direct, selected, recorded) in [(0, 0, 0), (2, 1, 2), (2, 2, 1)] {
            assert_eq!(
                verify_physical_term_substep_count_v1(7, direct, selected, recorded),
                Err(NativeTrainerErrorV1::RecomputedOutputMismatch {
                    field: "substep_count",
                    group_index: 7,
                    substep_index: 0,
                })
            );
        }
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            verify_physical_term_substep_count_v1(7, u32::MAX as usize + 1, 1, 1),
            Err(NativeTrainerErrorV1::CounterOverflow)
        );
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct BurnPairNumericalWitnessV1<'a> {
        train_state_sha256: [u8; 32],
        model_digest_after: &'a str,
        policy_sum_bits: u32,
        value_sum_bits: u32,
        loss_bits: u32,
    }

    fn recorded_burn_pair_numerical_witness_v1(
    ) -> (&'static str, BurnPairNumericalWitnessV1<'static>) {
        // The trainer intentionally uses the target's f32 transcendental
        // implementations. Their last-bit differences are immaterial to the
        // declared numerical tolerances but become visible in an exact
        // optimizer-state digest. These witnesses are scoped to the repository-
        // pinned Rust toolchain and named target tuple. Keep each tuple exact
        // and fail closed instead of silently applying one target's witness to
        // another.
        #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
        {
            // Re-baselined once per the owner ruling on record (collab
            // CLAUDE #236, 2026-08-14): this witness is over real training
            // on real observations, so it moves with the two accepted
            // 603.10-family observation fixes and the nine-deck catalog
            // landing, same as PR #44's original capture moved this value
            // once before. The three scheduler-topology-invariance checks
            // immediately above this witness comparison (train state, model
            // digest, loss tuple, narrow vs wide) are UNCHANGED and still
            // pass, so topology invariance itself -- the property this test
            // exists to guard -- is intact; only the absolute PR #44
            // reference values moved. Values are this test's own
            // live-computed witness, read directly from a failing run
            // (never hand-typed). This is the one re-baselined literal in
            // this round most worth extra scrutiny under the full replay
            // verification gate (rally_mirror_v2 + burn_mirror_v6) that
            // runs after this round, since it is a genuine numerical
            // (not just structural) result.
            //
            // Re-baselined a second time for PR #111's CR 608.2 / 511.3
            // rules fixes (a resolving spell stays on the stack during its
            // choices; the combat record clears as the end of combat step
            // ends): same observation-derived rationale, values read from
            // this test's failing run on this target.
            (
                "x86_64-pc-windows-msvc",
                BurnPairNumericalWitnessV1 {
                    train_state_sha256: [
                        75, 76, 94, 82, 199, 76, 132, 26, 214, 217, 190, 86, 137, 208, 249, 45,
                        167, 36, 95, 135, 107, 8, 204, 25, 210, 1, 106, 193, 17, 172, 99, 203,
                    ],
                    model_digest_after:
                        "f7f0b6c48de0df54a3bff46e61642f1501128b5565e5b4b0f08be3e3ff1634a0",
                    policy_sum_bits: 1_111_590_204,
                    value_sum_bits: 1_121_796_090,
                    loss_bits: 1_064_108_794,
                },
            )
        }
        #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
        {
            // Linux pin re-based at the merge epoch under the accepted Rally
            // ruling; witnessed by the 40/40 replay gate. Re-baselined again
            // for PR #111's CR 608.2 / 511.3 rules fixes (same observation-
            // derived rationale as the windows-msvc arm above): values read
            // from this test's failing run on x86_64-unknown-linux-gnu
            // (WSL2 Ubuntu 22.04, glibc 2.35, pinned toolchain 1.94.1). The
            // policy/value/loss sum bits match the windows-msvc arm exactly;
            // only the libm-sensitive state sha and model digest differ.
            (
                "x86_64-unknown-linux-gnu",
                BurnPairNumericalWitnessV1 {
                    train_state_sha256: [
                        24, 45, 176, 162, 176, 218, 137, 119, 207, 97, 95, 38, 221, 26, 163, 165,
                        84, 17, 146, 152, 149, 67, 214, 181, 250, 181, 131, 138, 214, 217, 75, 212,
                    ],
                    model_digest_after:
                        "dd94d0429deaaa9145cd01409bfa4e2933df61ef9502a010c5c06765e4c41804",
                    policy_sum_bits: 1_111_590_204,
                    value_sum_bits: 1_121_796_090,
                    loss_bits: 1_064_108_794,
                },
            )
        }
        #[cfg(not(any(
            all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"),
            all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")
        )))]
        panic!("no reviewed exact Burn-pair numerical witness for this Rust target");
    }

    fn without_observed_timing_v2(
        mut evidence: NativeTrainerUpdateEvidenceV2,
    ) -> NativeTrainerUpdateEvidenceV2 {
        evidence.update_elapsed_ns = 0;
        evidence.rollout_metrics.total_elapsed_ns = 0;
        evidence.rollout_metrics.broker_service_ns = 0;
        evidence
    }

    #[test]
    fn scorer_acceptance_counters_must_match_rollout_counters() {
        let expected_error = NativeTrainerErrorV1::GroupingInvariant(
            "scorer accepted counters must exactly match rollout counters",
        );
        let valid = AsyncFlatScoredRolloutMetricsV2 {
            scorer_batch_count: 2,
            scored_decision_count: 3,
            sampled_action_count: 3,
            batch_width_sum: 3,
            ..AsyncFlatScoredRolloutMetricsV2::default()
        };
        assert_eq!(validate_scorer_rollout_counters_v2(2, 3, &valid), Ok(()));

        let mut wrong_batch_count = valid;
        wrong_batch_count.scorer_batch_count = 1;
        assert_eq!(
            validate_scorer_rollout_counters_v2(2, 3, &wrong_batch_count),
            Err(expected_error.clone())
        );

        let mut wrong_scored_count = valid;
        wrong_scored_count.scored_decision_count = 2;
        assert_eq!(
            validate_scorer_rollout_counters_v2(2, 3, &wrong_scored_count),
            Err(expected_error.clone())
        );

        let mut wrong_sampled_count = valid;
        wrong_sampled_count.sampled_action_count = 2;
        assert_eq!(
            validate_scorer_rollout_counters_v2(2, 3, &wrong_sampled_count),
            Err(expected_error.clone())
        );

        let mut wrong_width_sum = valid;
        wrong_width_sum.batch_width_sum = 2;
        assert_eq!(
            validate_scorer_rollout_counters_v2(2, 3, &wrong_width_sum),
            Err(expected_error)
        );
    }

    #[test]
    fn phase_profile_is_ordered_accounted_and_training_semantics_neutral() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let initial = trainer_v2(2);
        let mut ordinary = initial.clone();
        let mut profiled = initial;
        let config = burn_pair_config_v2(1, 1, 1);

        let ordinary_evidence = ordinary
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        let (profiled_evidence, profile) = profiled
            .run_even_batch_update_profiled_v2(
                &config,
                NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
            )
            .unwrap();

        assert_eq!(
            without_observed_timing_v2(ordinary_evidence),
            without_observed_timing_v2(profiled_evidence.clone())
        );
        assert_eq!(
            exact_state_snapshot_v1(&ordinary),
            exact_state_snapshot_v1(&profiled)
        );
        assert_eq!(
            profile.update_elapsed_ns_v1(),
            profiled_evidence.update_elapsed_ns
        );
        assert!(profile.update_elapsed_ns_v1() > 0);
        assert!(profile.accounted_elapsed_ns_v1() <= profile.update_elapsed_ns_v1());
        for phase in NativeTrainingPhaseV1::ALL {
            assert!(
                profile.phase_record_count_v1(phase) > 0,
                "missing diagnostic phase {}",
                phase.label_v1()
            );
        }

        let timeline = profile
            .records_v1()
            .iter()
            .map(|record| record.phase)
            .collect::<Vec<_>>();
        let required_order = [
            NativeTrainingPhaseV1::SetupValidation,
            NativeTrainingPhaseV1::Rollout,
            NativeTrainingPhaseV1::GroupingMaterialization,
            NativeTrainingPhaseV1::ForwardLoss,
            NativeTrainingPhaseV1::BackwardGauge,
            NativeTrainingPhaseV1::AdamMath,
            NativeTrainingPhaseV1::FinalizationCloning,
            NativeTrainingPhaseV1::EvidenceConstruction,
        ];
        let mut cursor = 0usize;
        for required in required_order {
            let relative = timeline[cursor..]
                .iter()
                .position(|phase| *phase == required)
                .unwrap_or_else(|| panic!("phase {} is out of order", required.label_v1()));
            cursor += relative + 1;
        }
    }

    #[test]
    fn common_snapshot_bootstrap_keeps_authority_seed_separate_and_trains_rally_pair() {
        const RUN_BASE_SEED_V1: u64 = 71_501;

        let _lock = acquire_async_flat_scored_test_lock_v1();
        let (manifest_path, payload_path) = common_model_snapshot_paths_v1();
        let (mut trainer, record) = NativeTrainerStateV2::from_common_model_snapshot_v2(
            RUN_BASE_SEED_V1,
            2,
            &manifest_path,
            &payload_path,
        )
        .unwrap();

        assert_eq!(trainer.base_seed, RUN_BASE_SEED_V1);
        assert_eq!(trainer.batch_episodes, 2);
        assert_eq!(record.identity, SNAPSHOT_IDENTITY_V1);
        assert_eq!(record.base_seed, SNAPSHOT_AUTHORITY_BASE_SEED_V1);
        assert_eq!(record.model_init_seed, SNAPSHOT_MODEL_INIT_SEED_V1);
        assert_eq!(
            record.model_init_seed,
            derive_native_trainer_model_init_seed_v1(record.base_seed).unwrap()
        );
        assert_ne!(trainer.base_seed, record.base_seed);
        assert_ne!(
            derive_native_trainer_model_init_seed_v1(trainer.base_seed).unwrap(),
            record.model_init_seed
        );
        assert_eq!(record.adam_step_initial, 0);
        assert_eq!(trainer.train_state_v1().adam_step_v1(), 0);
        assert!(record.snapshot_load_completed_before_trial_start);
        assert!(!record.snapshot_load_timed);
        assert!(!record.rust_seeded_initializer_reproduced);
        assert_eq!(
            record.loaded_named_parameter_stream_sha256,
            record.named_parameter_stream_sha256
        );

        let progress_before = trainer.progress_v2();
        let parameters_before = trainer.train_state_v1().model_v1().parameter_snapshot_v1();
        let first_moments_before = trainer.train_state_v1().first_moment_snapshot_v1();
        let second_moments_before = trainer.train_state_v1().second_moment_snapshot_v1();
        let model_digest_before = trainer
            .train_state_v1()
            .model_v1()
            .parameter_manifest_sha256_v1();
        assert_eq!(progress_before.next_episode_index, 0);
        assert_eq!(progress_before.successful_update_count, 0);
        assert!(first_moments_before
            .iter()
            .chain(&second_moments_before)
            .flat_map(|parameter| &parameter.values)
            .all(|value| value.to_bits() == 0));

        let mut config = burn_even_batch_config_v2(2, 1, 1, 1);
        config.deck_ids = ["Rally".to_owned(), "Rally".to_owned()];
        let evidence = trainer
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();

        assert_eq!(evidence.first_episode_index, 0);
        assert_eq!(evidence.episode_count, 2);
        assert_eq!(evidence.adam_step_before, 0);
        assert_eq!(evidence.adam_step_after, 1);
        assert_eq!(evidence.model_digest_before, model_digest_before);
        assert_ne!(evidence.model_digest_after, evidence.model_digest_before);
        assert!(evidence.changed_non_gauge_parameter_count > 0);
        for episode in &evidence.episodes {
            let schedule =
                native_trainer_episode_schedule_v1(RUN_BASE_SEED_V1, episode.episode_index)
                    .unwrap();
            assert_eq!(episode.learner_seat, schedule.learner_seat);
            assert_eq!(
                episode.full_trajectory_receipt.environment_seed(),
                schedule.environment_seed
            );
        }

        let progress_after = trainer.progress_v2();
        assert_eq!(progress_after.next_episode_index, 2);
        assert_eq!(progress_after.successful_update_count, 1);
        assert_eq!(progress_after.completed_episode_count, 2);
        assert_eq!(
            progress_after.learner_physical_decision_count,
            evidence.learner_group_count
        );
        assert_eq!(
            progress_after.learner_policy_step_count,
            evidence.learner_policy_step_count
        );
        assert_eq!(trainer.train_state_v1().adam_step_v1(), 1);
        assert_eq!(
            trainer
                .train_state_v1()
                .model_v1()
                .parameter_manifest_sha256_v1(),
            evidence.model_digest_after
        );
        assert_ne!(
            trainer.train_state_v1().model_v1().parameter_snapshot_v1(),
            parameters_before
        );
        assert_ne!(
            trainer.train_state_v1().first_moment_snapshot_v1(),
            first_moments_before
        );
        assert_ne!(
            trainer.train_state_v1().second_moment_snapshot_v1(),
            second_moments_before
        );
    }

    #[test]
    fn common_snapshot_bootstrap_rejects_corruption_and_seed_collision_without_live_drift() {
        const RUN_BASE_SEED_V1: u64 = 71_501;

        let _lock = acquire_async_flat_scored_test_lock_v1();
        let (manifest_path, payload_path) = common_model_snapshot_paths_v1();
        let (trainer, _) = NativeTrainerStateV2::from_common_model_snapshot_v2(
            RUN_BASE_SEED_V1,
            2,
            &manifest_path,
            &payload_path,
        )
        .unwrap();
        let before = exact_state_snapshot_v1(&trainer);
        let corrupted = CorruptedSnapshotPayloadV1::new_v1();
        let error = NativeTrainerStateV2::from_common_model_snapshot_v2(
            RUN_BASE_SEED_V1,
            2,
            &manifest_path,
            &corrupted.path,
        )
        .unwrap_err();
        assert!(matches!(error, NativeTrainerBootstrapErrorV1::Snapshot(_)));
        assert_eq!(exact_state_snapshot_v1(&trainer), before);

        let error = NativeTrainerStateV2::from_common_model_snapshot_v2(
            SNAPSHOT_AUTHORITY_BASE_SEED_V1,
            2,
            &manifest_path,
            &payload_path,
        )
        .unwrap_err();
        assert_eq!(
            error,
            NativeTrainerBootstrapErrorV1::RunSeedMatchesSnapshotAuthority {
                run_base_seed: SNAPSHOT_AUTHORITY_BASE_SEED_V1,
                snapshot_base_seed: SNAPSHOT_AUTHORITY_BASE_SEED_V1,
            }
        );
        assert_eq!(exact_state_snapshot_v1(&trainer), before);
    }

    #[test]
    fn real_burn_pair_updates_once_and_is_topology_invariant() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let initial = trainer_v2(2);
        let initial_parameters = initial.train_state_v1().model_v1().parameter_snapshot_v1();
        let initial_bias_bits = gauge_value_bits_v1(&initial_parameters);
        let mut narrow = initial.clone();
        let mut wide = initial;

        let narrow_recompute_count_before = packed_actual_recompute_call_count_for_test_v1();
        let narrow_evidence = narrow
            .run_even_batch_update_v2(
                &burn_pair_config_v2(1, 1, 1),
                NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
            )
            .unwrap();
        let narrow_recompute_count_after = packed_actual_recompute_call_count_for_test_v1();
        let wide_recompute_count_before = narrow_recompute_count_after;
        let wide_evidence = wide
            .run_even_batch_update_v2(
                &burn_pair_config_v2(2, 2, 3),
                NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
            )
            .unwrap();
        let wide_recompute_count_after = packed_actual_recompute_call_count_for_test_v1();

        for (before, after, evidence) in [
            (
                narrow_recompute_count_before,
                narrow_recompute_count_after,
                &narrow_evidence,
            ),
            (
                wide_recompute_count_before,
                wide_recompute_count_after,
                &wide_evidence,
            ),
        ] {
            assert_eq!(
                after - before,
                evidence.scorer_accepted_decision_count,
                "training must independently recompute each accepted decision exactly once"
            );
        }

        let narrow_state_sha256 = narrow.train_state_v1().state_sha256_v1().unwrap();
        let wide_state_sha256 = wide.train_state_v1().state_sha256_v1().unwrap();
        assert_eq!(
            narrow_state_sha256, wide_state_sha256,
            "the exact K=2 train state must be scheduler-topology invariant"
        );
        assert_eq!(
            narrow_evidence.model_digest_after, wide_evidence.model_digest_after,
            "the exact K=2 model must be scheduler-topology invariant"
        );
        assert_eq!(
            (
                narrow_evidence.policy_sum_bits,
                narrow_evidence.value_sum_bits,
                narrow_evidence.loss_bits,
            ),
            (
                wide_evidence.policy_sum_bits,
                wide_evidence.value_sum_bits,
                wide_evidence.loss_bits,
            ),
            "the exact K=2 loss tuple must be scheduler-topology invariant"
        );

        // The Windows witness remains frozen to the exact reviewed PR #44
        // two-episode behavior. The independently repeated Linux witness pins
        // the same test program on its GNU target tuple; it is deliberately not
        // a cross-OS PR #44 bit-parity claim. Timing and scheduler topology are
        // excluded. Runtime and trajectory facts below stay target-independent;
        // platform libm last bits flow into the exact numerical/Adam digest.
        let (reviewed_target, expected_numerical) = recorded_burn_pair_numerical_witness_v1();
        let actual_numerical = BurnPairNumericalWitnessV1 {
            train_state_sha256: narrow_state_sha256,
            model_digest_after: narrow_evidence.model_digest_after.as_str(),
            policy_sum_bits: narrow_evidence.policy_sum_bits,
            value_sum_bits: narrow_evidence.value_sum_bits,
            loss_bits: narrow_evidence.loss_bits,
        };
        assert_eq!(
            actual_numerical, expected_numerical,
            "exact K=2 numerical witness drifted on {reviewed_target}"
        );
        assert_eq!(narrow_evidence.learner_group_count, 112);
        assert_eq!(narrow_evidence.learner_policy_step_count, 113);
        assert_eq!(narrow_evidence.scorer_accepted_batch_count, 113);
        assert_eq!(narrow_evidence.scorer_accepted_decision_count, 113);
        assert_eq!(
            narrow_evidence.model_digest_before,
            "cc8205d35f68b9d961a4115b7029b2c394f9ee9a981887284e46410b5a90991c"
        );
        assert_eq!(narrow_evidence.changed_non_gauge_parameter_count, 32);
        // Re-baselined once per the owner ruling on record (collab CLAUDE
        // #236, 2026-08-14): observation-derived, same rationale as the
        // numerical witness above.
        //
        // Re-baselined again for the pauper-meta-cards-v1 card lane's wave 1
        // (Task 13, identity finalisation): the wave's 21 new cards moved
        // KERNEL_CARDDB_HASH, which the observation (and so the trajectory
        // digest) embeds. Old bytes: [206, 204, 202, 83, 211, 229, 60, 79,
        // 178, 67, 28, 33, 251, 247, 221, 162, 116, 116, 169, 215, 228, 160,
        // 65, 144, 30, 135, 83, 123, 92, 60, 227, 185].
        //
        // Re-baselined again for the Phase 1 card lane merge (2026-09):
        // merging lead/pauper-meta-cards-v1 (wave 1 + wave 2/Urzatron) into
        // the Phase 1 branch moved KERNEL_CARDDB_HASH again (from
        // 0xde59_c501_e943_f3fd to 0x064a_..._ab3c (catalog v34)), same root cause.
        // Old (wave-1) bytes: [146, 96, 71, 19, 161, 67, 106, 182, 228, 70,
        // 255, 159, 173, 185, 114, 122, 177, 100, 70, 139, 150, 215, 245,
        // 17, 209, 229, 50, 14, 103, 162, 8, 48]. model_digest_before,
        // changed_non_gauge_parameter_count, and the numerical witness
        // above are confirmed unaffected. New value is this test's own
        // live-computed digest, read directly from a failing run (never
        // hand-typed).
        assert_eq!(
            narrow_evidence.episodes[0]
                .full_trajectory_receipt
                .trajectory_sha256(),
            [
                250, 65, 91, 174, 116, 190, 144, 186, 179, 104, 99, 28, 88, 18, 34, 109, 243, 48,
                235, 83, 216, 158, 86, 138, 19, 213, 69, 85, 125, 236, 212, 81,
            ]
        );
        // Re-baselined once per the owner ruling on record (collab CLAUDE
        // #236, 2026-08-14): observation-derived, same rationale as above.
        //
        // Re-pinned for the pauper-meta-cards-v1 card lane's wave 1 (Task
        // 13, identity finalisation): the wave's 21 new cards moved
        // KERNEL_CARDDB_HASH, which the observation embeds. Old bytes:
        // [162, 131, 253, 244, 77, 73, 235, 205, 77, 158, 173, 180, 1, 20,
        // 164, 57, 130, 181, 15, 208, 117, 142, 3, 104, 207, 50, 221, 194,
        // 231, 238, 51, 94].
        //
        // Re-pinned again for the Phase 1 card lane merge (2026-09): merging
        // lead/pauper-meta-cards-v1 (wave 1 + wave 2/Urzatron) into the
        // Phase 1 branch moved KERNEL_CARDDB_HASH again (from
        // 0xde59_c501_e943_f3fd to 0x064a_..._ab3c (catalog v34)), same root cause.
        // Old (wave-1) bytes: [98, 192, 36, 61, 165, 126, 250, 1, 161, 202,
        // 78, 70, 100, 50, 198, 91, 242, 42, 198, 17, 126, 28, 170, 1, 127,
        // 206, 41, 245, 145, 161, 230, 14]. New value is this test's own
        // live-computed digest, read directly from a failing run (never
        // hand-typed).
        assert_eq!(
            narrow_evidence.episodes[1]
                .full_trajectory_receipt
                .trajectory_sha256(),
            [
                25, 223, 92, 235, 14, 41, 74, 96, 84, 185, 140, 149, 60, 178, 117, 6, 138, 51, 162,
                28, 141, 247, 45, 161, 238, 165, 86, 14, 155, 90, 67, 198,
            ]
        );

        for evidence in [&narrow_evidence, &wide_evidence] {
            // The update timer starts before validation and is captured only
            // after the live model/progress commit. Rollout is a strict inner
            // span, so every successful update must record both a nonzero
            // duration and at least the rollout's own elapsed duration.
            assert!(evidence.update_elapsed_ns > 0);
            assert!(evidence.update_elapsed_ns >= evidence.rollout_metrics.total_elapsed_ns);
            assert_eq!(evidence.first_episode_index, 0);
            assert_eq!(evidence.episode_count, 2);
            assert_eq!(evidence.episodes[0].learner_seat, PlayerSeatV1::P0);
            assert_eq!(evidence.episodes[1].learner_seat, PlayerSeatV1::P1);
            assert!(evidence
                .episodes
                .iter()
                .all(|episode| episode.learner_group_count > 0));
            for episode in &evidence.episodes {
                let receipt = episode.full_trajectory_receipt;
                let expected_schedule =
                    native_trainer_episode_schedule_v1(71_501, episode.episode_index).unwrap();
                assert_eq!(receipt.episode_index(), episode.episode_index);
                assert_eq!(
                    receipt.environment_seed(),
                    expected_schedule.environment_seed
                );
                assert_eq!(receipt.learner_seat(), episode.learner_seat);
                assert_eq!(receipt.deck_hashes(), [0x5fdb_7b92_986b_6fc1; 2]);
                assert_ne!(receipt.trajectory_sha256(), [0; 32]);
                assert_eq!(
                    receipt.learner_policy_step_count(),
                    episode.learner_policy_step_count
                );
                assert_eq!(
                    receipt.learner_physical_decision_count(),
                    episode.learner_group_count
                );
                assert!(receipt.opponent_policy_step_count() > 0);
                assert!(receipt.opponent_physical_decision_count() > 0);
                assert_eq!(
                    receipt.policy_step_count(),
                    receipt.learner_policy_step_count() + receipt.opponent_policy_step_count()
                );
                assert_eq!(
                    receipt.physical_decision_count(),
                    receipt.learner_physical_decision_count()
                        + receipt.opponent_physical_decision_count()
                );
            }
            assert!(evidence.learner_group_count > 0);
            assert!(evidence.learner_policy_step_count > 0);
            assert!(evidence.scorer_accepted_batch_count > 0);
            assert_eq!(evidence.adam_step_before, 0);
            assert_eq!(evidence.adam_step_after, 1);
            assert!(evidence.changed_non_gauge_parameter_count > 0);
            assert_ne!(evidence.model_digest_before, evidence.model_digest_after);
            assert_eq!(
                evidence.scorer_bias_gauge.parameter_before_bits,
                initial_bias_bits
            );
            assert_eq!(
                evidence.scorer_bias_gauge.parameter_after_bits,
                initial_bias_bits
            );
            assert_eq!(evidence.scorer_bias_gauge.canonical_gradient.to_bits(), 0);
            assert_eq!(
                evidence.scorer_accepted_decision_count,
                evidence.learner_policy_step_count
            );
            assert_eq!(
                u64::try_from(evidence.selected_outputs.len()).unwrap(),
                evidence.learner_policy_step_count
            );
            assert!(evidence
                .selected_outputs
                .iter()
                .any(|output| output.substep_index > 0));
            assert!(evidence
                .physical_terms
                .iter()
                .all(|term| term.substep_count > 0));
            assert_eq!(
                evidence
                    .physical_terms
                    .iter()
                    .map(|term| u64::from(term.substep_count))
                    .sum::<u64>(),
                evidence.learner_policy_step_count
            );
            let mut selected_output_group_counts = vec![0_u32; evidence.physical_terms.len()];
            for output in &evidence.selected_outputs {
                selected_output_group_counts[output.group_index] += 1;
            }
            assert!(evidence
                .physical_terms
                .iter()
                .zip(selected_output_group_counts)
                .all(|(term, selected_count)| term.substep_count == selected_count));
            assert_eq!(
                evidence.rollout_metrics.scored_decision_count,
                evidence.scorer_accepted_decision_count
            );
        }

        assert_eq!(narrow.progress_v2().successful_update_count, 1);
        assert_eq!(narrow.progress_v2().completed_episode_count, 2);
        assert_eq!(narrow.progress_v2().next_episode_index, 2);
        assert_eq!(narrow.train_state_v1().adam_step_v1(), 1);
        let narrow_parameters = narrow.train_state_v1().model_v1().parameter_snapshot_v1();
        assert!(narrow_parameters
            .iter()
            .flat_map(|parameter| &parameter.values)
            .all(|value| value.is_finite()));
        assert_eq!(gauge_value_bits_v1(&narrow_parameters), initial_bias_bits);
        let scorer_first = narrow
            .train_state_v1()
            .first_moment_snapshot_v1()
            .into_iter()
            .find(|parameter| parameter.name == "scorer.2.bias")
            .unwrap();
        let scorer_second = narrow
            .train_state_v1()
            .second_moment_snapshot_v1()
            .into_iter()
            .find(|parameter| parameter.name == "scorer.2.bias")
            .unwrap();
        assert!(scorer_first.values.iter().all(|value| value.to_bits() == 0));
        assert!(scorer_second
            .values
            .iter()
            .all(|value| value.to_bits() == 0));

        assert_eq!(narrow_evidence.episodes, wide_evidence.episodes);
        assert_eq!(
            narrow_evidence.learner_group_count,
            wide_evidence.learner_group_count
        );
        assert_eq!(
            narrow_evidence.learner_policy_step_count,
            wide_evidence.learner_policy_step_count
        );
        assert_eq!(
            narrow_evidence.selected_outputs,
            wide_evidence.selected_outputs
        );
        assert_eq!(narrow_evidence.physical_terms, wide_evidence.physical_terms);
        assert_eq!(
            narrow_evidence.policy_sum_bits,
            wide_evidence.policy_sum_bits
        );
        assert_eq!(narrow_evidence.value_sum_bits, wide_evidence.value_sum_bits);
        assert_eq!(narrow_evidence.loss_bits, wide_evidence.loss_bits);
        assert_eq!(
            narrow.train_state_v1().model_v1().parameter_snapshot_v1(),
            wide.train_state_v1().model_v1().parameter_snapshot_v1()
        );
        assert_eq!(
            narrow.train_state_v1().first_moment_snapshot_v1(),
            wide.train_state_v1().first_moment_snapshot_v1()
        );
        assert_eq!(
            narrow.train_state_v1().second_moment_snapshot_v1(),
            wide.train_state_v1().second_moment_snapshot_v1()
        );

        let second_evidence = narrow
            .run_even_batch_update_v2(
                &burn_pair_config_v2(1, 1, 1),
                NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
            )
            .unwrap();
        assert_eq!(second_evidence.first_episode_index, 2);
        assert_eq!(
            second_evidence
                .episodes
                .iter()
                .map(|episode| episode.episode_index)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert_eq!(second_evidence.episodes[0].learner_seat, PlayerSeatV1::P0);
        assert_eq!(second_evidence.episodes[1].learner_seat, PlayerSeatV1::P1);
        assert_eq!(second_evidence.adam_step_before, 1);
        assert_eq!(second_evidence.adam_step_after, 2);
        assert_eq!(narrow.progress_v2().successful_update_count, 2);
        assert_eq!(narrow.progress_v2().completed_episode_count, 4);
        assert_eq!(narrow.progress_v2().next_episode_index, 4);
        assert_eq!(narrow.train_state_v1().adam_step_v1(), 2);
    }

    #[test]
    fn even_batch_v2_accepts_python_range_and_rejects_non_even_cardinality() {
        assert_eq!(
            NATIVE_TRAINER_CONTRACT_IDENTITY_V2,
            "mtg-kernel-native-even-batch-trainer-v2"
        );
        assert_eq!(NATIVE_TRAINER_MAX_BATCH_EPISODES_V2, 10_000);
        for batch_episodes in [0, 1, 3, 10_001, NATIVE_TRAINER_MAX_BATCH_EPISODES_V2 + 2] {
            let config = burn_even_batch_config_v2(batch_episodes, 1, 1, 1);
            assert_eq!(
                validate_update_config_v2(&config),
                Err(NativeTrainerErrorV1::InvalidUpdateConfig("batch_episodes"))
            );
        }
        for batch_episodes in [2, 4, 16, NATIVE_TRAINER_MAX_BATCH_EPISODES_V2] {
            validate_update_config_v2(&burn_even_batch_config_v2(batch_episodes, 1, 1, 1)).unwrap();
        }

        let mut trainer = trainer_v2(4);
        let before = exact_state_snapshot_v1(&trainer);
        assert_eq!(trainer.batch_episodes, 4);
        assert_eq!(
            trainer.run_even_batch_update_v2(
                &burn_even_batch_config_v2(2, 1, 1, 1),
                NativeRunEnvironmentTrajectoryContractV1::LegacyV1
            ),
            Err(NativeTrainerErrorV1::InvalidUpdateConfig("batch_episodes"))
        );
        assert_eq!(trainer.batch_episodes, 4);
        assert_eq!(exact_state_snapshot_v1(&trainer), before);
    }

    #[test]
    fn numerical_backend_and_backward_worker_topology_are_validated_explicitly() {
        assert_ne!(
            NativeTrainingNumericalBackendV1::Sequential.identity_v1(),
            NativeTrainingNumericalBackendV1::FixedFourPartitions.identity_v1()
        );

        let mut config = burn_pair_config_v2(1, 1, 1);
        config.backward_worker_limit = 2;
        assert_eq!(
            validate_update_config_v2(&config),
            Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                "backward_worker_limit"
            ))
        );

        config.numerical_backend = NativeTrainingNumericalBackendV1::FixedFourPartitions;
        for worker_limit in 1..=FIXED_BACKWARD_PARTITION_COUNT_V1 {
            config.backward_worker_limit = worker_limit;
            validate_update_config_v2(&config).unwrap();
        }
        for worker_limit in [0, FIXED_BACKWARD_PARTITION_COUNT_V1 + 1] {
            config.backward_worker_limit = worker_limit;
            assert_eq!(
                validate_update_config_v2(&config),
                Err(NativeTrainerErrorV1::InvalidUpdateConfig(
                    "backward_worker_limit"
                ))
            );
        }
    }

    #[test]
    fn fixed_four_backend_runs_a_real_update_and_is_worker_topology_invariant() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let initial = trainer_v2(2);
        let mut single_worker = initial.clone();
        let mut four_workers = initial;
        let mut config = burn_pair_config_v2(1, 1, 1);
        config.numerical_backend = NativeTrainingNumericalBackendV1::FixedFourPartitions;
        config.backward_worker_limit = 1;
        let single_evidence = single_worker
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        config.backward_worker_limit = FIXED_BACKWARD_PARTITION_COUNT_V1;
        let four_evidence = four_workers
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();

        assert_eq!(
            without_observed_timing_v2(single_evidence),
            without_observed_timing_v2(four_evidence)
        );
        assert_eq!(
            exact_state_snapshot_v1(&single_worker),
            exact_state_snapshot_v1(&four_workers)
        );
    }

    #[test]
    fn real_burn_even_batches_update_once_and_are_topology_invariant() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        for batch_episodes in [4, 16] {
            let initial = trainer_v2(batch_episodes);
            let mut narrow = initial.clone();
            let mut wide = initial;
            let narrow_evidence = narrow
                .run_even_batch_update_v2(
                    &burn_even_batch_config_v2(batch_episodes, 1, 1, 1),
                    NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
                )
                .unwrap();
            let wide_evidence = wide
                .run_even_batch_update_v2(
                    &burn_even_batch_config_v2(batch_episodes, 4, 4, 16),
                    NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
                )
                .unwrap();

            assert_eq!(narrow_evidence.episode_count, batch_episodes);
            assert_eq!(
                narrow_evidence.trainer_contract_identity,
                NATIVE_TRAINER_CONTRACT_IDENTITY_V2
            );
            assert_eq!(narrow_evidence.worker_count, 1);
            assert_eq!(narrow_evidence.sessions_per_worker, 1);
            assert_eq!(narrow_evidence.logical_actor_count, 1);
            assert_eq!(narrow_evidence.broker_batch_target, 1);
            assert_eq!(wide_evidence.worker_count, 4);
            assert_eq!(wide_evidence.sessions_per_worker, 4);
            assert_eq!(wide_evidence.logical_actor_count, 16);
            assert_eq!(wide_evidence.broker_batch_target, 16);
            assert_eq!(
                narrow_evidence.episodes.len(),
                usize::try_from(batch_episodes).unwrap()
            );
            for (offset, episode) in narrow_evidence.episodes.iter().enumerate() {
                let expected_index = u64::try_from(offset).unwrap();
                assert_eq!(episode.episode_index, expected_index);
                assert_eq!(
                    episode.learner_seat,
                    if expected_index & 1 == 0 {
                        PlayerSeatV1::P0
                    } else {
                        PlayerSeatV1::P1
                    }
                );
                assert_eq!(
                    episode.full_trajectory_receipt.environment_seed(),
                    native_trainer_episode_schedule_v1(71_501, expected_index)
                        .unwrap()
                        .environment_seed
                );
            }
            for pair in narrow_evidence.episodes.chunks_exact(2) {
                assert_eq!(
                    pair[0].full_trajectory_receipt.environment_seed(),
                    pair[1].full_trajectory_receipt.environment_seed()
                );
            }
            assert_eq!(narrow_evidence.adam_step_before, 0);
            assert_eq!(narrow_evidence.adam_step_after, 1);
            assert_eq!(narrow.progress_v2().successful_update_count, 1);
            assert_eq!(narrow.progress_v2().completed_episode_count, batch_episodes);
            assert_eq!(narrow.progress_v2().next_episode_index, batch_episodes);
            assert_eq!(narrow.train_state_v1().adam_step_v1(), 1);

            assert_eq!(narrow_evidence.episodes, wide_evidence.episodes);
            assert_eq!(
                narrow_evidence.scorer_accepted_decision_count,
                wide_evidence.scorer_accepted_decision_count
            );
            assert_eq!(
                narrow_evidence.learner_group_count,
                wide_evidence.learner_group_count
            );
            assert_eq!(
                narrow_evidence.learner_policy_step_count,
                wide_evidence.learner_policy_step_count
            );
            assert_eq!(
                narrow_evidence.selected_outputs,
                wide_evidence.selected_outputs
            );
            assert_eq!(narrow_evidence.physical_terms, wide_evidence.physical_terms);
            assert_eq!(
                narrow_evidence.policy_sum_bits,
                wide_evidence.policy_sum_bits
            );
            assert_eq!(narrow_evidence.value_sum_bits, wide_evidence.value_sum_bits);
            assert_eq!(narrow_evidence.loss_bits, wide_evidence.loss_bits);
            assert_eq!(
                narrow_evidence.model_digest_before,
                wide_evidence.model_digest_before
            );
            assert_eq!(
                narrow_evidence.model_digest_after,
                wide_evidence.model_digest_after
            );
            assert_eq!(
                exact_state_snapshot_v1(&narrow),
                exact_state_snapshot_v1(&wide)
            );
        }
    }

    #[test]
    fn even_batch_v2_resume_binds_persisted_k_and_continues_exactly() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let config = burn_even_batch_config_v2(4, 2, 2, 4);
        let mut uninterrupted = trainer_v2(4);
        uninterrupted
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();

        let persisted_progress = uninterrupted.progress_v2();
        let persisted_snapshot = uninterrupted.train_state_v1().snapshot_v1().unwrap();
        let encoded = encode_native_train_state_payload_v1(&persisted_snapshot).unwrap();
        let decoded = decode_native_train_state_payload_verified_v1(
            &encoded.bytes,
            persisted_snapshot.adam_step,
            persisted_snapshot.scorer_bias_anchor_bits,
            &encoded.digests,
        )
        .unwrap();
        assert_eq!(decoded.snapshot, persisted_snapshot);
        assert_eq!(decoded.digests, encoded.digests);

        // Reconstruct from only the frozen model contract plus decoded payload
        // state. This deliberately does not clone the live trainer model.
        let mut template =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        template
            .replace_parameter_snapshot_v1(&decoded.snapshot.parameters)
            .unwrap();
        let persisted_train_state =
            NativePolicyValueTrainStateV1::from_snapshot_v1(template, &decoded.snapshot).unwrap();
        let persisted_state_sha = persisted_train_state.state_sha256_v1().unwrap();
        let mut resumed = NativeTrainerStateV2::from_resumed_parts_v2(
            uninterrupted.base_seed_v2(),
            4,
            &persisted_train_state,
            persisted_progress,
        )
        .unwrap();
        assert_eq!(resumed.base_seed_v2(), 71_501);
        assert_eq!(resumed.batch_episodes, 4);
        assert_eq!(
            persisted_train_state.state_sha256_v1().unwrap(),
            persisted_state_sha
        );
        assert_eq!(
            resumed.train_state_v1().state_sha256_v1().unwrap(),
            persisted_state_sha
        );

        let uninterrupted_evidence = uninterrupted
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        let resumed_evidence = resumed
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        assert_eq!(
            without_observed_timing_v2(uninterrupted_evidence),
            without_observed_timing_v2(resumed_evidence)
        );
        assert_eq!(
            exact_state_snapshot_v1(&uninterrupted),
            exact_state_snapshot_v1(&resumed)
        );
        assert_eq!(resumed.progress_v2().successful_update_count, 2);
        assert_eq!(resumed.progress_v2().completed_episode_count, 8);
        assert_eq!(resumed.progress_v2().next_episode_index, 8);

        let source_before = persisted_train_state.state_sha256_v1().unwrap();
        let error = NativeTrainerStateV2::from_resumed_parts_v2(
            71_501,
            2,
            &persisted_train_state,
            persisted_progress,
        )
        .unwrap_err();
        assert!(matches!(
            error,
            NativeTrainerErrorV1::ResumeInvariant(
                "completed episode count must equal successful updates times persisted batch episodes"
            )
        ));
        assert_eq!(
            persisted_train_state.state_sha256_v1().unwrap(),
            source_before
        );
    }

    #[test]
    fn even_batch_v2_resume_progress_corruption_is_transactional() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let train_state = trainer_v2(4).train_state_v1().clone();
        let source_sha = train_state.state_sha256_v1().unwrap();
        let valid = NativeTrainerProgressV2 {
            next_episode_index: 0,
            successful_update_count: 0,
            completed_episode_count: 0,
            learner_physical_decision_count: 0,
            learner_policy_step_count: 0,
        };

        for (progress, expected) in [
            (
                NativeTrainerProgressV2 {
                    next_episode_index: 1,
                    ..valid
                },
                NativeTrainerErrorV1::ResumeInvariant(
                    "next episode must begin an even/odd parity pair",
                ),
            ),
            (
                NativeTrainerProgressV2 {
                    next_episode_index: 4,
                    completed_episode_count: 2,
                    successful_update_count: 1,
                    ..valid
                },
                NativeTrainerErrorV1::ResumeInvariant(
                    "next episode must equal completed episode count",
                ),
            ),
            (
                NativeTrainerProgressV2 {
                    next_episode_index: 4,
                    completed_episode_count: 4,
                    successful_update_count: 2,
                    ..valid
                },
                NativeTrainerErrorV1::ResumeInvariant(
                    "completed episode count must equal successful updates times persisted batch episodes",
                ),
            ),
            (
                NativeTrainerProgressV2 {
                    next_episode_index: 4,
                    completed_episode_count: 4,
                    successful_update_count: 1,
                    ..valid
                },
                NativeTrainerErrorV1::ResumeInvariant(
                    "Adam step must equal successful update count",
                ),
            ),
            (
                NativeTrainerProgressV2 {
                    learner_policy_step_count: NATIVE_TRAINER_U63_MAX_V2 + 1,
                    ..valid
                },
                NativeTrainerErrorV1::ProgressOutsideU63 {
                    field: "learner_policy_step_count",
                    value: NATIVE_TRAINER_U63_MAX_V2 + 1,
                },
            ),
        ] {
            let error = NativeTrainerStateV2::from_resumed_parts_v2(
                71_501,
                4,
                &train_state,
                progress,
            )
            .unwrap_err();
            assert_eq!(error, expected);
            assert_eq!(train_state.state_sha256_v1().unwrap(), source_sha);
        }
    }

    #[test]
    fn association_mutations_leave_model_optimizer_and_counters_exact() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let mut trainer = trainer_v2(2);
        let config = burn_pair_config_v2(1, 1, 1);
        let before = exact_state_snapshot_v1(&trainer);
        for (mutation, expected) in [
            (
                NativePolicyAssociationTestMutationV1::Binding,
                NativePolicyAssociationErrorV1::BindingMismatch,
            ),
            (
                NativePolicyAssociationTestMutationV1::SelectedLogit,
                NativePolicyAssociationErrorV1::LogitBitsMismatch,
            ),
            (
                NativePolicyAssociationTestMutationV1::Value,
                NativePolicyAssociationErrorV1::ValueBitsMismatch,
            ),
        ] {
            let error = trainer
                .run_even_batch_update_with_mutation_v2(&config, mutation)
                .unwrap_err();
            assert!(matches!(
                error,
                NativeTrainerErrorV1::ObserverFailed {
                    phase: FlatScoredObserverPhaseV2::Selected,
                    error: NativePolicyTrajectoryErrorV1::Association(actual),
                } if actual == expected
            ));
            assert_eq!(exact_state_snapshot_v1(&trainer), before);
        }

        let error = trainer
            .run_even_batch_update_with_mutation_v2(
                &config,
                NativePolicyAssociationTestMutationV1::ModelGeneration,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            NativeTrainerErrorV1::Train(
                NativePolicyTrainErrorV1::PackedForwardModelGenerationMismatch { .. }
            )
        ));
        assert_eq!(exact_state_snapshot_v1(&trainer), before);

        let error = trainer
            .run_even_batch_update_with_mutation_v2(
                &config,
                NativePolicyAssociationTestMutationV1::CanonicalTensor,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            NativeTrainerErrorV1::Train(
                NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                    expected_bits,
                    actual_bits,
                    ..
                }
            ) if expected_bits != actual_bits
        ));
        assert_eq!(exact_state_snapshot_v1(&trainer), before);
    }

    #[test]
    fn parallel_scorer_preserves_failure_order_and_is_transactional_and_retryable() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<NativePolicyPackedForwardBuilderV1>();
        assert_send_sync::<NativePolicyPackedForwardTapeV1>();

        let _lock = acquire_async_flat_scored_test_lock_v1();
        let initial = trainer_v2(2);
        let before = exact_state_snapshot_v1(&initial);
        let mut faulted = initial.clone();
        let mut reference = initial;
        let config = burn_even_batch_config_v2(2, 2, 2, 3);
        assert_eq!(
            faulted
                .run_even_batch_update_with_forward_worker_panic_v2(&config)
                .unwrap_err(),
            NativeTrainerErrorV1::Scorer(NativePolicyScorerFailureV1::ForwardWorker)
        );
        assert_eq!(exact_state_snapshot_v1(&faulted), before);

        let faulted_evidence = faulted
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        let reference_evidence = reference
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        assert_eq!(
            without_observed_timing_v2(faulted_evidence),
            without_observed_timing_v2(reference_evidence)
        );
        assert_eq!(
            exact_state_snapshot_v1(&faulted),
            exact_state_snapshot_v1(&reference)
        );
    }

    #[test]
    fn non_selected_logit_mutation_reaches_full_vector_gate_transactionally() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let mut trainer = trainer_v2(2);
        let config = burn_pair_config_v2(1, 1, 1);
        let before = exact_state_snapshot_v1(&trainer);
        let error = trainer
            .run_even_batch_update_with_train_non_selected_logit_mutation_v2(&config)
            .unwrap_err();
        assert!(matches!(
            error,
            NativeTrainerErrorV1::Train(
                NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                    action_index,
                    selected_action_index,
                    expected_bits,
                    actual_bits,
                    ..
                }
            ) if action_index != selected_action_index && expected_bits != actual_bits
        ));
        assert_eq!(exact_state_snapshot_v1(&trainer), before);
    }

    #[test]
    fn physical_substep_count_corruption_is_transactional_before_live_commit() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let mut trainer = trainer_v2(2);
        let config = burn_pair_config_v2(1, 1, 1);
        let before = exact_state_snapshot_v1(&trainer);
        assert_eq!(
            trainer
                .run_even_batch_update_with_physical_substep_count_mutation_v2(&config)
                .unwrap_err(),
            NativeTrainerErrorV1::RecomputedOutputMismatch {
                field: "substep_count",
                group_index: 0,
                substep_index: 0,
            }
        );
        assert_eq!(exact_state_snapshot_v1(&trainer), before);
    }

    #[test]
    fn even_batch_v2_recomputed_logit_corruption_is_transactional_at_each_batch_region() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let config = burn_even_batch_config_v2(4, 2, 2, 4);
        for episode_offset in [0, 2, 3] {
            let mut trainer = trainer_v2(4);
            let before = exact_state_snapshot_v1(&trainer);
            let error = trainer
                .run_even_batch_update_with_train_revalidation_mutation_v2(
                    &config,
                    NativePolicyTrainRevalidationTestMutationV1::Logit { episode_offset },
                )
                .unwrap_err();
            assert!(matches!(
                error,
                NativeTrainerErrorV1::Train(
                    NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                        action_index,
                        selected_action_index,
                        expected_bits,
                        actual_bits,
                        ..
                    }
                ) if action_index != selected_action_index && expected_bits != actual_bits
            ));
            assert_eq!(exact_state_snapshot_v1(&trainer), before);
        }
    }

    #[test]
    fn even_batch_v2_recomputed_value_corruption_is_transactional_at_each_batch_region() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let config = burn_even_batch_config_v2(4, 2, 2, 4);
        for episode_offset in [0, 2, 3] {
            let mut trainer = trainer_v2(4);
            let before = exact_state_snapshot_v1(&trainer);
            let error = trainer
                .run_even_batch_update_with_train_revalidation_mutation_v2(
                    &config,
                    NativePolicyTrainRevalidationTestMutationV1::Value { episode_offset },
                )
                .unwrap_err();
            assert!(matches!(
                error,
                NativeTrainerErrorV1::Train(
                    NativePolicyTrainErrorV1::RecomputedValueBitsMismatch {
                        expected_bits,
                        actual_bits,
                        ..
                    }
                ) if expected_bits != actual_bits
            ));
            assert_eq!(exact_state_snapshot_v1(&trainer), before);
        }
    }

    #[test]
    fn even_batch_v2_expected_logit_count_corruption_is_transactional_at_each_batch_region() {
        let _lock = acquire_async_flat_scored_test_lock_v1();
        let config = burn_even_batch_config_v2(4, 2, 2, 4);
        for episode_offset in [0, 2, 3] {
            let mut trainer = trainer_v2(4);
            let before = exact_state_snapshot_v1(&trainer);
            let error = trainer
                .run_even_batch_update_with_train_revalidation_mutation_v2(
                    &config,
                    NativePolicyTrainRevalidationTestMutationV1::ExpectedLogitCount {
                        episode_offset,
                    },
                )
                .unwrap_err();
            assert!(matches!(
                error,
                NativeTrainerErrorV1::Train(
                    NativePolicyTrainErrorV1::ExpectedLogitCountMismatch {
                        expected,
                        actual,
                        ..
                    }
                ) if expected < actual
            ));
            assert_eq!(exact_state_snapshot_v1(&trainer), before);
        }
    }

    /// Live C2 genuine environment randomization V2 even/odd pair on CPU,
    /// with genuinely distinct physical P0/P1 decks so seat-swap-stable
    /// bindings cannot pass vacuously.
    ///
    /// Mode-specific reset tracing is the witness for the actual V2 reset:
    /// `Some(outer)` on a receipt is never accepted as that evidence. The
    /// outer digest of every receipt is independently reconstructed through
    /// the frozen 34-atom envelope from the receipt's own start facts plus
    /// its inner digest, and inner never equals outer.
    #[test]
    fn genuine_environment_v2_pair_executes_with_distinct_decks_and_reconstructible_outer() {
        use crate::native_full_episode_trajectory_v2::{
            independent_envelope_sha256_for_test_v2, validate_start_v2,
            NativeFullEpisodeTrajectoryStartV2,
        };

        let _lock = acquire_async_flat_scored_test_lock_v1();
        let guard = crate::async_flat_scored_rollout_v1::acquire_async_flat_scored_test_guard_v1();
        let construction_scope = trainer_construction_count_scope_v2();
        const RUN_BASE_SEED_V1: u64 = 71_501;
        let (manifest_path, payload_path) = common_model_snapshot_paths_v1();
        let (mut trainer, _) = NativeTrainerStateV2::from_common_model_snapshot_v2(
            RUN_BASE_SEED_V1,
            2,
            &manifest_path,
            &payload_path,
        )
        .unwrap();
        let mut config = burn_pair_config_v2(1, 1, 1);
        config.deck_ids = ["Rally".to_owned(), "Burn".to_owned()];
        let rally_hash = runtime_deck_by_id("Rally").unwrap().runtime_deck_hash;
        let burn_hash = runtime_deck_by_id("Burn").unwrap().runtime_deck_hash;
        assert_ne!(rally_hash, burn_hash, "the two physical decks must differ");

        let evidence = trainer
            .run_even_batch_update_v2(
                &config,
                NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
            )
            .unwrap();

        // Actual environment-V2 resets, exactly one per episode, and zero
        // legacy resets anywhere in the run.
        assert_eq!(guard.environment_v2_session_reset_count(), 2);
        assert_eq!(guard.legacy_session_reset_count(), 0);
        assert_eq!(
            construction_scope.counts(),
            (1, 1, 1),
            "one association channel, one observer, one scorer"
        );

        assert_eq!(evidence.episodes.len(), 2);
        let expected_root = native_trainer_episode_schedule_v1(RUN_BASE_SEED_V1, 0)
            .unwrap()
            .environment_seed;
        for episode in &evidence.episodes {
            let receipt = episode.full_trajectory_receipt;
            let outer = receipt
                .outer_trajectory_sha256_v2()
                .expect("a V2 receipt carries the outer digest");
            let inner = receipt.trajectory_sha256();
            assert_ne!(inner, outer, "inner and outer digests must differ");
            assert_eq!(
                receipt.environment_seed(),
                expected_root,
                "both episodes share the exact schedule pair root"
            );
            assert_eq!(receipt.deck_hashes(), [rally_hash, burn_hash]);
            // Independent reconstruction: the from-scratch 34-atom framing
            // helper over the receipt's own start facts plus its inner
            // digest, never the production envelope checking itself.
            let start = validate_start_v2(&NativeFullEpisodeTrajectoryStartV2 {
                episode_index: receipt.episode_index(),
                pair_environment_seed: receipt.environment_seed(),
                deck_ids: [config.deck_ids[0].clone(), config.deck_ids[1].clone()],
                deck_hashes: receipt.deck_hashes(),
                learner_seat: receipt.learner_seat(),
            })
            .unwrap();
            assert_eq!(
                independent_envelope_sha256_for_test_v2(&start, inner),
                outer,
                "the outer digest must reconstruct from start facts plus inner"
            );
        }
        assert_eq!(
            (
                evidence.episodes[0].full_trajectory_receipt.learner_seat(),
                evidence.episodes[1].full_trajectory_receipt.learner_seat(),
            ),
            (PlayerSeatV1::P0, PlayerSeatV1::P1),
            "the even/odd pair alternates learner seats"
        );
        assert_ne!(
            evidence.episodes[0]
                .full_trajectory_receipt
                .trajectory_sha256(),
            evidence.episodes[1]
                .full_trajectory_receipt
                .trajectory_sha256(),
            "the two episodes are distinct executions"
        );
        // Frozen V2 outer goldens: the deterministic distinct-deck pair's
        // exact inner and outer digests, pinned as literals so outer-envelope
        // drift is a fail-closed rejection rather than a silent re-freeze.
        //
        // Re-baselined once per the owner ruling on record (collab CLAUDE
        // #236, 2026-08-14): this is a live Rally+Burn replay, so its
        // digests move with the two accepted 603.10-family observation
        // fixes and the nine-deck catalog landing.
        let digest_hexes: Vec<(String, String)> = evidence
            .episodes
            .iter()
            .map(|episode| {
                let receipt = episode.full_trajectory_receipt;
                (
                    crate::native_training_store_digest_v1::lower_hex_raw32_v1(
                        receipt.trajectory_sha256(),
                    ),
                    crate::native_training_store_digest_v1::lower_hex_raw32_v1(
                        receipt.outer_trajectory_sha256_v2().unwrap(),
                    ),
                )
            })
            .collect();
        // Re-pinned for the pauper-meta-cards-v1 card lane's wave 1 (Task
        // 13, identity finalisation): the wave's 21 new cards moved
        // KERNEL_CARDDB_HASH, which this live Rally+Burn replay's
        // observation (and so both digests) embeds. Old value:
        // [("03cbfef4e13926e27cdbcb0ec0864d9d830d50f235522224943b222b5fa6101d",
        // "2218bdf0e39836dbaca0d6c08d2b82aacc237534bd32430472edb9a6d5ad6f66"),
        // ("0462ea3dfdad0787f2eac9be68ea38e29a58510b0167148489806b02bb6d94ed",
        // "0c4f922282ddd153fd722a7c98130e2679543d47124c4f994a3d809587e2ad7b")].
        //
        // Re-pinned again for the Phase 1 card lane merge (2026-09): merging
        // lead/pauper-meta-cards-v1 (wave 1 + wave 2/Urzatron) into the
        // Phase 1 branch moved KERNEL_CARDDB_HASH again (from
        // 0xde59_c501_e943_f3fd to 0x064a_..._ab3c (catalog v34)), same root cause.
        // Old (wave-1) value:
        // [("7076afcbed3e4901263986cf49dec2aef0fc524298035a1303d9ee5c18ac391c",
        // "99d5adb203cee530600150364f452a38312d0b1e3ec1a452484be04a892083af"),
        // ("fb36f8a7c6c81938f6f93a47bd097da4b784ca42470082ce3376319dbb51ec68",
        // "42e736f84023f82d3c193d7baca5ac2d4247c2a13365fb05ead5b9c2362341d1")].
        // New value is this test's own live-computed digests, read directly
        // from a failing run (never hand-typed).
        assert_eq!(
            digest_hexes,
            [
                (
                    "b0e48953baea9b368752d93a8eac93669742b894b106c3b25ad64be2ffeee20d".to_owned(),
                    "94899fc5889cb48e6973c8fe595f190202ee2ae98eaef6e83613136400000602".to_owned(),
                ),
                (
                    "01e2372bbd521843f317b6c82cb74be8857da2b77c975cb981a06a5680db0f6a".to_owned(),
                    "e57b071ca28ca659b41c374652e25442c36ca8e363026569dd1c3b0072250c2d".to_owned(),
                ),
            ],
            "the distinct-deck V2 pair goldens drifted"
        );
        assert_eq!(evidence.adam_step_before, 0);
        assert_eq!(evidence.adam_step_after, 1);
        assert_eq!(trainer.progress_v2().next_episode_index, 2);
    }

    /// Live C2 ordering: an armed window-pair corruption makes the V2 whole
    /// window preflight reject before rollout-config deck cloning,
    /// association channels, observer construction, scorer construction,
    /// result reservation, message/control channels, worker spawn, or any
    /// session reset, and the trainer state does not move.
    #[test]
    fn v2_window_preflight_rejects_before_any_construction_with_zero_side_effects() {
        use crate::async_flat_scored_rollout_v1::rollout_construction_count_scope_v2;
        use crate::native_full_episode_trajectory_v2::{
            arm_window_pair_corruption_for_test_v2, NativeWindowPairCorruptionForTestV2,
        };

        let _lock = acquire_async_flat_scored_test_lock_v1();
        let guard = crate::async_flat_scored_rollout_v1::acquire_async_flat_scored_test_guard_v1();
        let construction_scope = trainer_construction_count_scope_v2();
        let rollout_scope = rollout_construction_count_scope_v2();
        const RUN_BASE_SEED_V1: u64 = 71_501;
        let (manifest_path, payload_path) = common_model_snapshot_paths_v1();
        let (mut trainer, _) = NativeTrainerStateV2::from_common_model_snapshot_v2(
            RUN_BASE_SEED_V1,
            2,
            &manifest_path,
            &payload_path,
        )
        .unwrap();
        let progress_before = trainer.progress_v2();
        let state_before = trainer.train_state_v1().state_sha256_v1().unwrap();

        let _corruption = arm_window_pair_corruption_for_test_v2(
            0,
            NativeWindowPairCorruptionForTestV2::PairRootDrift,
        );
        let error = trainer
            .run_even_batch_update_v2(
                &burn_pair_config_v2(1, 1, 1),
                NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            NativeTrainerErrorV1::EnvironmentWindowPreflight(_)
        ));
        assert_eq!(
            construction_scope.counts(),
            (0, 0, 0),
            "zero association channels, observers, and scorers"
        );
        assert_eq!(
            rollout_scope.counts(),
            (0, 0, 0, 0),
            "zero reservations, message channels, control channels, spawns"
        );
        assert_eq!(guard.legacy_session_reset_count(), 0);
        assert_eq!(guard.environment_v2_session_reset_count(), 0);
        assert_eq!(trainer.progress_v2(), progress_before);
        assert_eq!(
            trainer.train_state_v1().state_sha256_v1().unwrap(),
            state_before,
            "a rejected preflight must leave the trainer state untouched"
        );
    }

    /// Live C2 direct-drive observer battery: both private trainer observers
    /// are fed the same crafted terminal pattern the runner battery uses, so
    /// deleting either thin observer callsite or any individual receipt
    /// check in the shared production helper fails here without a rollout.
    #[test]
    fn both_trainer_observers_reject_each_receipt_fact_through_the_shared_helper() {
        use crate::async_flat_scored_rollout_v2::FlatScoredTerminalEventV2;
        use crate::async_rollout::AsyncRolloutTerminalV1;
        use crate::native_full_episode_trajectory_v2::{
            envelope_probe_receipt_for_test_v2, zero_learner_envelope_probe_receipt_for_test_v2,
            NativeTrainingTrajectoryReceiptV2, NativeV2ReceiptFactMutationForTestV2,
        };
        use crate::rl::{TerminalClassificationV1, TerminalOutcomeV1, TerminalSafeCodeV2};

        const BASE_SEED_V1: u64 = 71_501;
        let rally = runtime_deck_by_id("Rally").unwrap();
        let burn = runtime_deck_by_id("Burn").unwrap();
        let deck_ids: SessionDeckIdsV1 = ["Rally".to_owned(), "Burn".to_owned()];
        let deck_hashes = [rally.runtime_deck_hash, burn.runtime_deck_hash];
        let schedule = native_trainer_episode_schedule_v1(BASE_SEED_V1, 0).unwrap();
        let genuine = envelope_probe_receipt_for_test_v2(
            0,
            schedule.environment_seed,
            &deck_ids,
            deck_hashes,
        );
        // Fresh private observers have seen zero selected events, so the
        // thin-callsite cases use the zero-learner probe; the count-2 probe
        // stays for the shared-helper battery below.
        let zero_learner = zero_learner_envelope_probe_receipt_for_test_v2(
            0,
            schedule.environment_seed,
            &deck_ids,
            deck_hashes,
        );
        let event_with = |receipt: NativeTrainingTrajectoryReceiptV2| FlatScoredTerminalEventV2 {
            terminal: AsyncRolloutTerminalV1 {
                episode_id: receipt.episode_index(),
                terminal_outcome: TerminalOutcomeV1::P0Win,
                terminal_classification: TerminalClassificationV1::Natural,
                terminal_code: TerminalSafeCodeV2::NaturalGameOver,
                winner: Some(PlayerSeatV1::P0),
                terminal_reward: [1, -1],
                policy_step_count: receipt.policy_step_count(),
                physical_decision_count: receipt.physical_decision_count(),
            },
            learner_action_count: receipt.learner_policy_step_count(),
            learner_trace_hash: crate::async_flat_scored_rollout_v1::initial_learner_trace_hash_v1(
                receipt.episode_index(),
            ),
            native_full_trajectory_receipt: Some(receipt),
        };
        let invariant_of = |error: NativePolicyTrajectoryErrorV1| match error {
            NativePolicyTrajectoryErrorV1::FullTrajectoryReceiptInvariant(message) => message,
            other => panic!("expected a receipt invariant, got {other:?}"),
        };

        // Thin-callsite battery, narrow observer: positive control, then
        // wrong variant plus the observer-pinned V2-only facts.
        let narrow_case = |receipt: NativeTrainingTrajectoryReceiptV2| {
            let (_producer, consumer) = native_policy_association_channel_v1();
            let mut observer = NativePolicyTrajectoryObserverV1::new_v1(
                0,
                2,
                BASE_SEED_V1,
                deck_ids.clone(),
                deck_hashes,
                NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
                consumer,
            )
            .unwrap();
            observer.observe_terminal_v2(event_with(receipt))
        };
        // Thin-callsite battery, wide observer: identical pattern.
        let wide_case = |receipt: NativeTrainingTrajectoryReceiptV2| {
            let (_producer, consumer) = native_policy_association_channel_wide_v1();
            let mut observer = NativePolicyTrajectoryObserverWideV1::new_v1(
                0,
                2,
                BASE_SEED_V1,
                deck_ids.clone(),
                deck_hashes,
                NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
                consumer,
            )
            .unwrap();
            observer.observe_terminal_v2(event_with(receipt))
        };

        for (label, case) in [
            ("narrow", &narrow_case as &dyn Fn(_) -> _),
            ("wide", &wide_case),
        ] {
            case(zero_learner).unwrap_or_else(|error| {
                panic!("{label}: the coherent crafted terminal must be admitted: {error:?}")
            });
            let flipped =
                zero_learner.variant_flipped_preserving_commons_for_test_v2([rally.id, burn.id]);
            assert_eq!(
                invariant_of(case(flipped).unwrap_err()),
                "native terminal trajectory receipt variant does not match the sealed contract",
                "{label}: wrong variant"
            );
            for (mutation, expected_invariant) in [
                (
                    NativeV2ReceiptFactMutationForTestV2::PairIndex,
                    "native terminal trajectory receipt pair index is not its own pair",
                ),
                (
                    NativeV2ReceiptFactMutationForTestV2::DeckId0,
                    "native terminal trajectory receipt deck bindings drifted",
                ),
                (
                    NativeV2ReceiptFactMutationForTestV2::DeckId1,
                    "native terminal trajectory receipt deck bindings drifted",
                ),
            ] {
                let mut corrupted = zero_learner;
                corrupted.mutate_environment_fact_for_test_v2(mutation);
                assert_eq!(
                    invariant_of(case(corrupted).unwrap_err()),
                    expected_invariant,
                    "{label}: {mutation:?}"
                );
            }
        }

        // Wrong variant in the opposite direction: a Legacy-expected helper
        // call sees a V2 receipt.
        let legacy_receipt =
            genuine.variant_flipped_preserving_commons_for_test_v2([rally.id, burn.id]);
        assert!(!legacy_receipt.is_environment_randomization_v2());
        assert_eq!(
            invariant_of(
                validate_native_terminal_trajectory_receipt_v1(
                    &genuine,
                    NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
                    &deck_ids,
                    deck_hashes,
                    BASE_SEED_V1,
                    &event_with(genuine),
                    &[],
                )
                .unwrap_err()
            ),
            "native terminal trajectory receipt variant does not match the sealed contract",
            "legacy-expected helper must reject a V2 receipt"
        );

        // Remaining receipt fields, directly against the shared production
        // helper, with the coherent positive control first.
        validate_native_terminal_trajectory_receipt_v1(
            &genuine,
            NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
            &deck_ids,
            deck_hashes,
            BASE_SEED_V1,
            &event_with(genuine),
            &[],
        )
        .expect("the coherent receipt must pass the shared helper");
        for (mutation, expected_invariant) in [
            (
                NativeV2ReceiptFactMutationForTestV2::EpisodeIndex,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::PairRoot,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::DeckHash0,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::DeckHash1,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::LearnerSeat,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::PolicyStepCount,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::PhysicalDecisionCount,
                "native terminal trajectory receipt does not match its terminal",
            ),
            (
                NativeV2ReceiptFactMutationForTestV2::LearnerPolicyStepCount,
                "native terminal trajectory receipt does not match its terminal",
            ),
        ] {
            let mut corrupted = genuine;
            corrupted.mutate_environment_fact_for_test_v2(mutation);
            // The event stays the fixed genuine baseline, so only the
            // receipt drifts.
            assert_eq!(
                invariant_of(
                    validate_native_terminal_trajectory_receipt_v1(
                        &corrupted,
                        NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
                        &deck_ids,
                        deck_hashes,
                        BASE_SEED_V1,
                        &event_with(genuine),
                        &[],
                    )
                    .unwrap_err()
                ),
                expected_invariant,
                "shared helper: {mutation:?}"
            );
        }
        // Duplicate-episode scan through prior receipts.
        assert_eq!(
            invariant_of(
                validate_native_terminal_trajectory_receipt_v1(
                    &genuine,
                    NativeRunEnvironmentTrajectoryContractV1::EnvironmentRandomizationV2,
                    &deck_ids,
                    deck_hashes,
                    BASE_SEED_V1,
                    &event_with(genuine),
                    &[genuine],
                )
                .unwrap_err()
            ),
            "native terminal trajectory receipt does not match its terminal",
            "a duplicate episode receipt must reject"
        );
    }

    // CLAUDE-SEARCHER-POOL-AUTHORITY-SHEET-V1.md acceptance gates (countersigned
    // 6a0db07d). These two tests exercise the pool-registration mechanism
    // through the real in-memory training path
    // (`NativeTrainerStateV2::run_even_batch_update_v2`, real rollout, real
    // terminal resolution -- this path has no synthetic-terminal code path,
    // so "terminals natural" is inherent, not separately asserted). They
    // deliberately stop short of `build_update_group_v1`/Store persistence,
    // which is covered separately: the wire schema (`EpisodeWireV1`,
    // `native_training_store_update_group_v1.rs`) carries the searcher
    // opponent-identity fields as of the reviewed wire-schema extension on
    // this branch, with its own round-trip, tamper, and frozen-shape
    // re-baseline tests in that module.

    fn search_pool_test_authority_v1() -> KernelNativeSearchAuthorityV1 {
        KernelNativeSearchAuthorityV1::current(
            KernelNativeSearchTierV1::T2048,
            KERNEL_NATIVE_SEARCH_AUTHORIZED_POOL_SEEDS_V1[0],
            crate::state::DIAGNOSTIC_STATE_HASH_ALGORITHM,
        )
        .expect("the pool-registration placeholder seed and T2048 tier must construct a valid authority")
    }

    /// Registration smoke (Section 10 gate 1): a search-occupied population
    /// slot's episode is deterministic on repeat (bit-identical evidence,
    /// full derived struct equality modulo timing), and its recorded
    /// opponent identity is the search tier and authority digest, never
    /// Store identity (Section 6 item 5, commit `1d817d7` precedent).
    #[test]
    fn population_pool_search_slot_is_deterministic_and_records_identity_v1() {
        use crate::native_population_opponent_v1::{
            checkpoint_inference_handles_for_test_v1, PopulationOpponentEngineV1,
            PopulationSlotOccupantV1, PopulationWeightVectorV1,
        };

        let _lock = acquire_async_flat_scored_test_lock_v1();

        fn build_population_v1() -> Arc<PopulationOpponentEngineV1> {
            let searcher = Arc::new(
                KernelNativeSearchOpponentV1::new(search_pool_test_authority_v1()).unwrap(),
            );
            // All weight on slot 6 (the search-occupied exploiter slot,
            // Section 7): every episode this run trains draws the search
            // slot deterministically, isolating the mechanism under test.
            // The engine layer enforces no manifest-shaped weight cap (that
            // is the schema validator's own job, tested separately in
            // `native_population_refresh_manifest_v1.rs`); this skewed
            // vector is test-only, never a production configuration.
            let weights = PopulationWeightVectorV1::new_v1([0, 0, 0, 0, 0, 0, 1, 0], 1).unwrap();
            let mut checkpoint_handles =
                checkpoint_inference_handles_for_test_v1::<7>().into_iter();
            let handles: [PopulationSlotOccupantV1; 8] = std::array::from_fn(|index| {
                if index == 6 {
                    PopulationSlotOccupantV1::Search(Arc::clone(&searcher))
                } else {
                    PopulationSlotOccupantV1::Checkpoint(checkpoint_handles.next().unwrap())
                }
            });
            Arc::new(PopulationOpponentEngineV1::new_v1(weights, handles))
        }

        let expected_digest = search_pool_test_authority_v1().digest().unwrap();
        // batch_episodes must be even (`validate_batch_episodes_v2`, seat-
        // swapped pairing); 2 is the smallest legal value. All weight is on
        // slot 6, so both episodes in the pair draw the search slot.
        // Real T2048 search is compute-heavy (2,048 simulations/decision);
        // widen the scheduler timeout well past the 600s default so this
        // stays robust under a slow (e.g. debug-profile) build, matching
        // this crate's own `--release` recommendation for search-bearing
        // work.
        let mut config = burn_even_batch_config_v2(2, 1, 1, 1);
        config.scheduler_timeout = Duration::from_secs(1800);

        let run = || {
            let mut trainer = trainer_v2(2);
            trainer.set_population_opponent_v1(Some(build_population_v1()));
            trainer
                .run_even_batch_update_v2(
                    &config,
                    NativeRunEnvironmentTrajectoryContractV1::LegacyV1,
                )
                .unwrap()
        };
        // Each run takes minutes on one thread, so both go at the same time.
        let (first, second) = std::thread::scope(|scope| {
            let second = scope.spawn(run);
            (run(), second.join().unwrap())
        });

        // Deterministic repeat, bit-identical (Section 8): two fresh,
        // independently constructed population engines and trainers,
        // identical seeds, must reproduce byte-identical evidence.
        assert_eq!(
            without_observed_timing_v2(first.clone()),
            without_observed_timing_v2(second)
        );

        assert_eq!(first.episodes.len(), 2);
        for episode in &first.episodes {
            assert_eq!(
                episode.opponent_population_slot,
                Some(6),
                "the all-weight-on-slot-6 vector must always draw the search slot"
            );
            assert_eq!(
                episode.opponent_occupant_class,
                Some(KERNEL_NATIVE_SEARCH_AUTHORITY_KIND_V1)
            );
            assert_eq!(
                episode.opponent_run_sha256, None,
                "a search-occupied slot must not record Store identity"
            );
            assert_eq!(episode.opponent_checkpoint_manifest_sha256, None);
            assert_eq!(
                episode.opponent_search_tier,
                Some(KernelNativeSearchTierV1::T2048)
            );
            assert_eq!(
                episode.opponent_search_authority_sha256,
                Some(expected_digest)
            );
        }
    }

    /// Full-mixture rollout smoke (Section 10 gate 4): a real eight-slot
    /// mixture with the searcher live at T2048 alongside seven checkpoint
    /// slots. Every episode's recorded identity is independently
    /// recomputed and checked exactly (mirroring
    /// `native_training_store_update_group_v1::tests::
    /// population_opponent_identity_round_trips_through_the_written_record`'s
    /// per-episode verification style), and the run is required to actually
    /// exercise both occupant kinds within its episode window, not just the
    /// search slot in isolation.
    #[test]
    fn population_pool_full_mixture_rollout_exercises_both_occupant_kinds_v1() {
        use crate::native_population_opponent_v1::{
            checkpoint_inference_handles_for_test_v1, population_slot_for_episode_v1,
            PopulationOpponentEngineV1, PopulationSlotOccupantV1, PopulationWeightVectorV1,
        };

        let _lock = acquire_async_flat_scored_test_lock_v1();

        let searcher =
            Arc::new(KernelNativeSearchOpponentV1::new(search_pool_test_authority_v1()).unwrap());
        // Test-only weights, roughly half on the search slot (index 6) and
        // half spread across the seven checkpoint slots, chosen so a small
        // episode batch exercises both occupant kinds with overwhelming
        // probability (not a production weight: Section 7's real cap is
        // 20,000/1,000,000 at T2048, enforced at the manifest-schema layer,
        // tested separately).
        let weights = PopulationWeightVectorV1::new_v1(
            [
                71_429, 71_429, 71_429, 71_429, 71_429, 71_429, 499_997, 71_429,
            ],
            1_000_000,
        )
        .unwrap();
        let mut checkpoint_handles = checkpoint_inference_handles_for_test_v1::<7>().into_iter();
        let handles: [PopulationSlotOccupantV1; 8] = std::array::from_fn(|index| {
            if index == 6 {
                PopulationSlotOccupantV1::Search(Arc::clone(&searcher))
            } else {
                PopulationSlotOccupantV1::Checkpoint(checkpoint_handles.next().unwrap())
            }
        });
        let population = Arc::new(PopulationOpponentEngineV1::new_v1(weights, handles));

        // Base seed 71,501 (`trainer_v2`'s fixed seed) with this weight
        // vector deterministically draws slot 6 (search) at episodes 0, 1,
        // 3 and slot 0 (checkpoint) at episode 2 (independently confirmed
        // via `population_slot_for_episode_v1` before choosing this episode
        // count, and batch_episodes must be even per
        // `validate_batch_episodes_v2`'s seat-swapped pairing): 4 is the
        // smallest even window that exercises both occupant kinds for this
        // exact seed.
        let mut trainer = trainer_v2(4);
        trainer.set_population_opponent_v1(Some(population.clone()));
        // See the sibling test's comment: widened past the 600s default for
        // slow-build robustness with three real T2048 search episodes.
        let mut config = burn_even_batch_config_v2(4, 1, 1, 1);
        config.scheduler_timeout = Duration::from_secs(1800);
        let evidence = trainer
            .run_even_batch_update_v2(&config, NativeRunEnvironmentTrajectoryContractV1::LegacyV1)
            .unwrap();
        assert_eq!(evidence.episodes.len(), 4);

        let mut observed_checkpoint = false;
        let mut observed_search = false;
        for episode in &evidence.episodes {
            let expected_slot =
                population_slot_for_episode_v1(71_501, episode.episode_index, &weights).unwrap();
            assert_eq!(
                episode.opponent_population_slot,
                Some(expected_slot.index_v1() as u8),
                "recorded slot must match the deterministic selection the rollout used"
            );
            match (
                population.checkpoint_identity_for_slot_v1(expected_slot),
                population.search_authority_identity_for_slot_v1(expected_slot),
            ) {
                (Some((run_sha256, checkpoint_manifest_sha256)), None) => {
                    assert_eq!(episode.opponent_occupant_class, Some("policy"));
                    assert_eq!(episode.opponent_run_sha256, Some(run_sha256));
                    assert_eq!(
                        episode.opponent_checkpoint_manifest_sha256,
                        Some(checkpoint_manifest_sha256)
                    );
                    assert_eq!(episode.opponent_search_tier, None);
                    assert_eq!(episode.opponent_search_authority_sha256, None);
                    observed_checkpoint = true;
                }
                (None, Some((tier, authority_sha256))) => {
                    assert_eq!(
                        episode.opponent_occupant_class,
                        Some(KERNEL_NATIVE_SEARCH_AUTHORITY_KIND_V1)
                    );
                    assert_eq!(episode.opponent_run_sha256, None);
                    assert_eq!(episode.opponent_checkpoint_manifest_sha256, None);
                    assert_eq!(episode.opponent_search_tier, Some(tier));
                    assert_eq!(
                        episode.opponent_search_authority_sha256,
                        Some(authority_sha256)
                    );
                    observed_search = true;
                }
                other => panic!(
                    "slot {} must resolve to exactly one occupant kind, got {other:?}",
                    expected_slot.index_v1()
                ),
            }
        }
        assert!(
            observed_checkpoint && observed_search,
            "this mixture smoke test must exercise both occupant kinds within 16 episodes; \
             checkpoint={observed_checkpoint} search={observed_search}"
        );
    }

    // -- v4 baseline observation builder
    // (`docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`
    // section 3 step 4) --

    fn synthetic_receipt_for_baseline_test_v4(
        episode_index: u64,
        learner_seat: PlayerSeatV1,
    ) -> NativeTrainingTrajectoryReceiptV2 {
        NativeTrainingTrajectoryReceiptV2::from_legacy_v1(
            crate::native_full_episode_trajectory_v1::NativeFullEpisodeTrajectoryReceiptV1 {
                episode_index,
                environment_seed: 0,
                deck_hashes: [0, 0],
                learner_seat,
                trajectory_sha256: [0; 32],
                policy_step_count: 1,
                physical_decision_count: 1,
                learner_policy_step_count: 1,
                opponent_policy_step_count: 0,
                learner_physical_decision_count: 1,
                opponent_physical_decision_count: 0,
            },
        )
    }

    fn synthetic_episode_evidence_for_baseline_test_v4(
        episode_index: u64,
        learner_seat: PlayerSeatV1,
        learner_group_count: u64,
        opponent_checkpoint_manifest_sha256: [u8; 32],
    ) -> NativeTrainerEpisodeEvidenceV1 {
        NativeTrainerEpisodeEvidenceV1 {
            episode_index,
            learner_seat,
            learner_return: 1,
            learner_group_count,
            learner_policy_step_count: learner_group_count,
            learner_trace_hash: 0,
            terminal_outcome: TerminalOutcomeV1::P0Win,
            full_trajectory_receipt: synthetic_receipt_for_baseline_test_v4(
                episode_index,
                learner_seat,
            ),
            opponent_population_slot: Some(0),
            opponent_occupant_class: Some("policy"),
            opponent_run_sha256: Some([0; 32]),
            opponent_checkpoint_manifest_sha256: Some(opponent_checkpoint_manifest_sha256),
            opponent_search_tier: None,
            opponent_search_authority_sha256: None,
            scoring_weight_version: None,
            consuming_update_version: None,
        }
    }

    fn synthetic_physical_term_for_baseline_test_v4(
        terminal_return: i8,
        value: f32,
    ) -> NativeTrainerPhysicalTermEvidenceV1 {
        NativeTrainerPhysicalTermEvidenceV1 {
            joint_log_probability_bits: 0.0_f32.to_bits(),
            value_bits: value.to_bits(),
            terminal_return,
            substep_count: 1,
        }
    }

    /// Item 7(c): two cells, exact `f64` residual sums and counts. Every
    /// chosen `terminal_return`/`value` pair is a small binary fraction so
    /// the expected sums below are exact in `f64` with no rounding
    /// ambiguity, matching the contract's "accumulated in batch order into
    /// an f64 sum" arithmetic.
    #[test]
    fn build_baseline_observations_v4_reproduces_exact_sums_and_counts() {
        let cell_a_identity = [0xAA_u8; 32];
        let cell_b_identity = [0xBB_u8; 32];

        // Cell (cell_a_identity, P0): episode 0 has two physical terms,
        // episode 1 has one -- three decisions across two episodes.
        let episodes = vec![
            synthetic_episode_evidence_for_baseline_test_v4(
                0,
                PlayerSeatV1::P0,
                2,
                cell_a_identity,
            ),
            synthetic_episode_evidence_for_baseline_test_v4(
                1,
                PlayerSeatV1::P0,
                1,
                cell_a_identity,
            ),
            // Cell (cell_b_identity, P1): one episode, one decision.
            synthetic_episode_evidence_for_baseline_test_v4(
                2,
                PlayerSeatV1::P1,
                1,
                cell_b_identity,
            ),
        ];
        let physical_terms = vec![
            synthetic_physical_term_for_baseline_test_v4(1, 0.25), // residual  0.75
            synthetic_physical_term_for_baseline_test_v4(-1, 0.5), // residual -1.5
            synthetic_physical_term_for_baseline_test_v4(1, -0.25), // residual  1.25
            synthetic_physical_term_for_baseline_test_v4(-1, 0.125), // residual -1.125
        ];

        let observations =
            build_baseline_observations_v4(&episodes, &physical_terms).expect("observations");
        assert_eq!(observations.len(), 2);

        // BTreeMap order: identity hex "aaaa..." sorts before "bbbb...".
        let cell_a = &observations[0];
        assert_eq!(
            cell_a.key.opponent_checkpoint_manifest_sha256,
            lower_hex_raw32_v1(cell_a_identity)
        );
        assert_eq!(cell_a.key.role, BaselineRoleV4::P0);
        assert_eq!(
            cell_a.residual_sum_f64.to_bits(),
            (0.75_f64 - 1.5_f64 + 1.25_f64).to_bits()
        );
        assert_eq!(cell_a.decision_count, 3);
        assert_eq!(cell_a.episode_count, 2);

        let cell_b = &observations[1];
        assert_eq!(
            cell_b.key.opponent_checkpoint_manifest_sha256,
            lower_hex_raw32_v1(cell_b_identity)
        );
        assert_eq!(cell_b.key.role, BaselineRoleV4::P1);
        assert_eq!(cell_b.residual_sum_f64.to_bits(), (-1.125_f64).to_bits());
        assert_eq!(cell_b.decision_count, 1);
        assert_eq!(cell_b.episode_count, 1);
    }

    /// Review finding P1 regression: the per-term residual is the F32
    /// subtraction widened to f64, never an f64 subtraction of widened
    /// operands. The vector value 0.2f32 discriminates the two forms.
    #[test]
    fn build_baseline_observations_v4_uses_f32_residual_form() {
        let f32_form = f64::from(1.0_f32 - 0.2_f32);
        let f64_form = f64::from(1.0_f32) - f64::from(0.2_f32);
        assert_ne!(f32_form.to_bits(), f64_form.to_bits());

        let episodes = vec![synthetic_episode_evidence_for_baseline_test_v4(
            0,
            PlayerSeatV1::P0,
            1,
            [0xAA_u8; 32],
        )];
        let physical_terms = vec![synthetic_physical_term_for_baseline_test_v4(1, 0.2)];
        let observations =
            build_baseline_observations_v4(&episodes, &physical_terms).expect("observations");
        assert_eq!(
            observations[0].residual_sum_f64.to_bits(),
            f32_form.to_bits()
        );
    }

    #[test]
    fn build_baseline_observations_v4_fails_closed_without_checkpoint_identity() {
        let mut episode =
            synthetic_episode_evidence_for_baseline_test_v4(0, PlayerSeatV1::P0, 1, [0xAA; 32]);
        episode.opponent_checkpoint_manifest_sha256 = None;
        let physical_terms = vec![synthetic_physical_term_for_baseline_test_v4(1, 0.0)];
        assert!(matches!(
            build_baseline_observations_v4(&[episode], &physical_terms),
            Err(NativeTrainerErrorV1::GroupingInvariant(_))
        ));
    }

    #[test]
    fn build_baseline_observations_v4_fails_closed_on_term_count_mismatch() {
        let episode =
            synthetic_episode_evidence_for_baseline_test_v4(0, PlayerSeatV1::P0, 2, [0xAA; 32]);
        // Only one term supplied for an episode declaring two groups.
        let physical_terms = vec![synthetic_physical_term_for_baseline_test_v4(1, 0.0)];
        assert!(matches!(
            build_baseline_observations_v4(&[episode], &physical_terms),
            Err(NativeTrainerErrorV1::GroupingInvariant(_))
        ));
    }
}
