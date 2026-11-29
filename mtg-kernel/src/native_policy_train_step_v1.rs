//! Auditable CPU backward and Adam reference for `KernelPolicyValueNet`.
//!
//! This is the numerical reference for the frozen
//! `terminal_reinforce_value/v3` loss. It provides only bounded internal
//! packed-recompute scheduling; it does not provide a general runtime
//! scheduler, checkpoint format, seeded initializer, CUDA backend, or
//! performance claim.
//!
//! The scorer's final scalar bias is an exact gauge: adding it to every legal
//! action logit leaves log-softmax unchanged, so in exact arithmetic
//! `dL/db = c * (1 - sum(softmax)) = 0` for every policy substep. CPU f32
//! reduction residuals are retained, bounded, and recorded before the native
//! optimizer canonicalizes exactly this one gauge. The value-head bias is not
//! shift-invariant and is explicitly outside the gauge set.
//!
//! The sequential reverse pass remains the default and the only backend admitted
//! by the frozen Store V2 preparation contract. An explicitly selected
//! production backend may instead evaluate four fixed logical reverse
//! partitions with private gradient state and reduce them in partition order.
//! Worker topology never changes those logical partitions. Because the extra
//! reduction changes binary32 association, the fixed backend owns a distinct
//! numerical-backend identity, is bound into checkpoint candidates, and fails
//! closed before Store V2 preparation pending a future versioned run contract.
//!
//! The fail-closed bound is scale-derived, not an observed-residual literal.
//! With binary32 unit roundoff `u = EPSILON/2` and
//! `gamma(k) = k*u/(1-k*u)`, substep `j` with `n_j` actions and absolute
//! policy coefficient `|c_j|` contributes `|c_j|*gamma(8*n_j+8)`. For `m`
//! substeps, the shared-bias accumulation contributes another
//! `gamma(m-1)*2*sum_j(|c_j|)`. Their sum is recorded beside the raw residual;
//! exceeding it aborts before model or optimizer mutation.

use crate::native_policy_value_net_v1::v8_inclusion_v1::{
    add_nonzero_message_v1, add_nonzero_products_v1, include_guard_v1, V8_ACTION_ENCODER_INPUT_V1,
    V8_MODEL_ARCHITECTURE_VERSION_V1, V8_PAIRING_PARAMETER_NAMES_V1,
    V8_PAIRING_PARAMETER_SHAPES_V1, V8_PARAMETER_COUNT_V1,
};
use crate::native_policy_value_net_v1::v9_cube_v1::{
    V9_MODEL_ARCHITECTURE_VERSION_V1, V9_OBJECT_ENCODER_INPUT_V1, V9_PARAMETER_COUNT_V1,
    V9_STATE_ENCODER_INPUT_V1,
};
use crate::native_policy_value_net_v1::{
    accumulate_input_major_row_v1,
    accumulate_input_major_rows_v1,
    all_finite_and_not_negative_v1,
    all_finite_v1,
    no_negative_zero_or_nan_v1,
    rounds_to_nearest_v1,
    NamedTensorV1,
    NativeEncodedDecisionViewV1,
    NativeNamedParameterV1,
    NativeNamedTensorRefV1,
    NativePolicyValueErrorV1,
    NativePolicyValueModelConfigV1,
    NativePolicyValueNetV1,
    // Capacity-experiment wide-net (kernel-policy-value-net-8w128) siblings;
    // see the W_EXPECTED_PARAMETER_SHAPES table below.
    NativePolicyValueNetWideV1,
    ValidatedCountsV1,
    ACTION_FEATURE_DIM_V1,
    ACTION_REF_FEATURE_DIM_V1,
    CARD_EMBEDDING_DIM_V1,
    CARD_VOCAB_SIZE_V1,
    EDGE_FEATURE_DIM_V1,
    HIDDEN_DIM_V1,
    MODEL_ARCHITECTURE_VERSION_V1,
    OBJECT_FEATURE_DIM_V1,
    OBJECT_GROUP_COUNT_V1,
    PARAMETER_COUNT_V1,
    STATE_DIM_V1,
    W_CARD_EMBEDDING_DIM_V1,
    W_HIDDEN_DIM_V1,
    W_MODEL_ARCHITECTURE_VERSION_V1,
    W_PARAMETER_COUNT_V1,
};
use crate::native_training_phase_diagnostic_v1::{
    NativeTrainingPhaseRecorderV1, NativeTrainingPhaseV1,
};
use crate::training_math_v1::TrainingMathV1;
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::fmt::{Display, Formatter};
use std::ops::Deref;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
#[cfg(test)]
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

mod accumulate_transposed_v1;
mod archive_distillation_v1;
pub mod card_projection_e1;
mod carryover_probe_v1;
mod e_supported_policy_v1;
mod exact_parallel_backward_v1;
pub(crate) mod exploration_v1;
mod gae_v1;
#[cfg(feature = "gpu-exact-v1")]
mod gpu_exact_backward_v1;
mod head_only_mask_v1;
mod line_b_auxiliary_v1;
pub(crate) use archive_distillation_v1::rules_pathway_v1::{
    RulesPathwayStateBitsV1, RulesPathwayV1,
};
pub use archive_distillation_v1::ArchiveDistillationUpdateScopeV1;
pub(crate) use archive_distillation_v1::{
    input_major_weights_v1, training_forward_input_major_v1, training_forward_v1,
};
pub(crate) use archive_distillation_v1::{
    one_hot_target_v1, ExternalAuxiliaryInputV1, ExternalAuxiliaryRowV1,
};
pub(crate) use e_supported_policy_v1::{
    ESupportedPolicyInputV1, ESupportedPolicyRowV1, SoftTargetPolicyInputV1, SoftTargetPolicyRowV1,
};
pub(crate) use head_only_mask_v1::{
    HeadOnlyMaskV1, HEAD_ONLY_MASK_VERSION_V1, HEAD_ONLY_TRAINABLE_TENSORS_V1,
};
#[cfg(test)]
use line_b_auxiliary_v1::LineBPermutationKindV1;
pub(crate) use line_b_auxiliary_v1::{
    line_b_permuted_input_v1, LineBAuxiliaryInputV1, LineBAuxiliaryResultV1, LineBAuxiliaryRootV1,
};
#[cfg(test)]
mod no_state_digest_tests;
pub(crate) mod retention_v1;
pub(crate) mod screen_fit_v1;
mod state_digest_memo_v1;
pub(crate) mod v8_inclusion_v1;
pub(crate) mod v9_cube_v1;
mod weighted_v3;
pub(crate) mod widening_v1;

#[cfg(test)]
thread_local! {
    static FORWARD_WITH_TAPE_CALL_COUNT_V1: Cell<u64> = const { Cell::new(0) };
    static TRAIN_STATE_SNAPSHOT_CALL_COUNT_V1: Cell<u64> = const { Cell::new(0) };
    static LIVE_STATE_HASH_COMPUTE_COUNT_V1: Cell<u64> = const { Cell::new(0) };
    static PACKED_ACTUAL_RECOMPUTE_CALL_COUNT_V1: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    static ACTIVE_PACKED_RECOMPUTE_TEST_CONTROL_V1: RefCell<Option<Arc<PackedRecomputeTestControlV1>>> = const { RefCell::new(None) };
    static ACTIVE_FIXED_PARTITION_BACKWARD_TEST_CONTROL_V1: RefCell<Option<Arc<FixedPartitionBackwardTestControlV1>>> = const { RefCell::new(None) };
    static EFFECTIVE_UPDATE_WORKERS_FOR_TEST_V1: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static TRAIN_STEP_CAPTURE_V1: RefCell<Option<TrainStepCaptureV1>> = const { RefCell::new(None) };
}

/// Test-only (amendment 5.1-A1 section 3.2): what one train step on this
/// thread computed, read at the capture points c1 to c5. Capturing only
/// copies values; it writes no arithmetic state.
#[cfg(test)]
#[derive(Default)]
struct TrainStepCaptureV1 {
    /// c1: every forward linear application, its input and its output (the
    /// pre-activation), the scorer and value affine layers included.
    forward: Vec<ForwardLinearCaptureV1>,
    /// c1t: every tanh site's activation after the in-place tanh.
    tanh: Vec<ForwardTanhCaptureV1>,
    /// c2: each tanh-gradient step's incoming activation gradient.
    upstream: Vec<TanhUpstreamCaptureV1>,
    /// c3: each group's loss inputs, in group order.
    group_roots: Vec<GroupRootCaptureV1>,
    /// c3: the loss roots of each substep, in backward visiting order.
    roots: Vec<LossRootCaptureV1>,
    /// c4: every `linear_backward_into` call.
    backward: Vec<LinearBackwardCaptureV1>,
    /// c5: the gradient before the gauge projection.
    projection: Vec<ProjectionCaptureV1>,
}

/// c1: one `linear_forward_into_arena_v1` application.
#[cfg(test)]
struct ForwardLinearCaptureV1 {
    weight_index: usize,
    bias_index: usize,
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    input: Vec<f32>,
    output: Vec<f32>,
}

/// c1t: one `tanh_span_in_place_v1` call's activation.
#[cfg(test)]
struct ForwardTanhCaptureV1 {
    post: Vec<f32>,
}

/// c3: one group's loss inputs as the driver constructs them.
#[cfg(test)]
struct GroupRootCaptureV1 {
    advantage: f32,
    target: f32,
    value_error: f32,
}

/// c2: the activation gradient a tanh-gradient step receives, tagged with
/// the layer whose pre-activation gradient it becomes.
#[cfg(test)]
struct TanhUpstreamCaptureV1 {
    weight_index: usize,
    d_activation: Vec<f32>,
}

/// c3: one substep's loss roots as the sequential backward builds them.
#[cfg(test)]
struct LossRootCaptureV1 {
    substep_index: usize,
    selected_action_index: usize,
    log_probabilities: Vec<f32>,
    d_joint_log_probability: f32,
    d_value: f32,
    grad_output_sum: f32,
    d_logits: Vec<f32>,
}

/// c4: one `linear_backward_into` call's operands and results, the weight
/// and bias gradients before and after its accumulation.
#[cfg(test)]
struct LinearBackwardCaptureV1 {
    weight_index: usize,
    bias_index: usize,
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    weight: Vec<f32>,
    input: Vec<f32>,
    d_output: Vec<f32>,
    d_input: Vec<f32>,
    d_weight_before: Vec<f32>,
    d_weight_after: Vec<f32>,
    d_bias_before: Vec<f32>,
    d_bias_after: Vec<f32>,
}

/// c5: the gradient vector before the gauge's projection, and the gauge
/// record's raw residual bits.
#[cfg(test)]
struct ProjectionCaptureV1 {
    gradients: Vec<Vec<f32>>,
    residual_bits: u32,
}

/// Test-only: whether a train-step capture is installed on this thread.
#[cfg(test)]
fn train_step_capture_active_v1() -> bool {
    TRAIN_STEP_CAPTURE_V1.with(|capture| capture.borrow().is_some())
}

/// Test-only: hands the installed capture, if any, to `record`.
#[cfg(test)]
fn record_train_step_v1(record: impl FnOnce(&mut TrainStepCaptureV1)) {
    TRAIN_STEP_CAPTURE_V1.with(|capture| {
        if let Some(capture) = capture.borrow_mut().as_mut() {
            record(capture);
        }
    });
}

/// Test-only: runs `work` with a train-step capture installed on this
/// thread and returns what it captured.
#[cfg(test)]
fn capture_train_step_for_test_v1<R>(work: impl FnOnce() -> R) -> (R, TrainStepCaptureV1) {
    struct ResetV1;
    impl Drop for ResetV1 {
        fn drop(&mut self) {
            TRAIN_STEP_CAPTURE_V1.with(|capture| *capture.borrow_mut() = None);
        }
    }
    TRAIN_STEP_CAPTURE_V1
        .with(|capture| *capture.borrow_mut() = Some(TrainStepCaptureV1::default()));
    let reset = ResetV1;
    let result = work();
    let captured = TRAIN_STEP_CAPTURE_V1
        .with(|capture| capture.borrow_mut().take())
        .expect("the capture stays installed while work runs");
    drop(reset);
    (result, captured)
}

/// Test-only: the effective GAE forward and exact-backward worker counts the
/// updates on this thread recorded since the last call, then cleared. Zero
/// means that stage was not consulted.
#[cfg(test)]
pub(crate) fn take_effective_update_workers_for_test_v1() -> (usize, usize) {
    EFFECTIVE_UPDATE_WORKERS_FOR_TEST_V1.with(|workers| workers.replace((0, 0)))
}

#[cfg(test)]
fn record_effective_forward_workers_for_test_v1(count: usize) {
    EFFECTIVE_UPDATE_WORKERS_FOR_TEST_V1.with(|workers| workers.set((count, workers.get().1)));
}

#[cfg(test)]
fn record_effective_backward_workers_for_test_v1(count: usize) {
    EFFECTIVE_UPDATE_WORKERS_FOR_TEST_V1.with(|workers| workers.set((workers.get().0, count)));
}

#[cfg(test)]
pub(crate) fn forward_with_tape_call_count_for_test_v1() -> u64 {
    FORWARD_WITH_TAPE_CALL_COUNT_V1.with(Cell::get)
}

#[cfg(test)]
pub(crate) fn packed_actual_recompute_call_count_for_test_v1() -> u64 {
    PACKED_ACTUAL_RECOMPUTE_CALL_COUNT_V1.with(|count| count.load(Ordering::SeqCst))
}

#[cfg(test)]
pub(crate) fn reset_train_state_snapshot_call_count_for_test_v1() {
    TRAIN_STATE_SNAPSHOT_CALL_COUNT_V1.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn train_state_snapshot_call_count_for_test_v1() -> u64 {
    TRAIN_STATE_SNAPSHOT_CALL_COUNT_V1.with(Cell::get)
}

#[cfg(test)]
pub(crate) fn reset_live_state_hash_compute_count_for_test_v1() {
    LIVE_STATE_HASH_COMPUTE_COUNT_V1.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn live_state_hash_compute_count_for_test_v1() -> u64 {
    LIVE_STATE_HASH_COMPUTE_COUNT_V1.with(Cell::get)
}

#[cfg(test)]
struct PackedRecomputeTestControlV1 {
    force_spawn_failure_worker_index: Option<usize>,
    panic_ordinals: Vec<usize>,
    spawn_attempt_count: AtomicUsize,
    spawn_success_count: AtomicUsize,
    inline_fallback_chunk_count: AtomicUsize,
    reconstructed_outcome_count: AtomicUsize,
}

#[cfg(test)]
impl PackedRecomputeTestControlV1 {
    fn new_v1(
        force_spawn_failure_worker_index: Option<usize>,
        panic_ordinals: Vec<usize>,
    ) -> Arc<Self> {
        Arc::new(Self {
            force_spawn_failure_worker_index,
            panic_ordinals,
            spawn_attempt_count: AtomicUsize::new(0),
            spawn_success_count: AtomicUsize::new(0),
            inline_fallback_chunk_count: AtomicUsize::new(0),
            reconstructed_outcome_count: AtomicUsize::new(0),
        })
    }

    fn spawn_counts_v1(&self) -> (usize, usize, usize) {
        (
            self.spawn_attempt_count.load(Ordering::SeqCst),
            self.spawn_success_count.load(Ordering::SeqCst),
            self.inline_fallback_chunk_count.load(Ordering::SeqCst),
        )
    }

    fn reconstructed_outcome_count_v1(&self) -> usize {
        self.reconstructed_outcome_count.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
struct PackedRecomputeTestControlGuardV1 {
    previous: Option<Arc<PackedRecomputeTestControlV1>>,
}

#[cfg(test)]
impl Drop for PackedRecomputeTestControlGuardV1 {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ACTIVE_PACKED_RECOMPUTE_TEST_CONTROL_V1.with(|active| active.replace(previous));
    }
}

#[cfg(test)]
fn install_packed_recompute_test_control_v1(
    control: Arc<PackedRecomputeTestControlV1>,
) -> PackedRecomputeTestControlGuardV1 {
    let previous =
        ACTIVE_PACKED_RECOMPUTE_TEST_CONTROL_V1.with(|active| active.replace(Some(control)));
    PackedRecomputeTestControlGuardV1 { previous }
}

#[cfg(test)]
#[derive(Clone)]
struct PackedRecomputeExecutionContextV1 {
    actual_recompute_count: Arc<AtomicU64>,
    test_control: Option<Arc<PackedRecomputeTestControlV1>>,
}

#[cfg(not(test))]
#[derive(Clone, Copy, Default)]
struct PackedRecomputeExecutionContextV1;

impl PackedRecomputeExecutionContextV1 {
    fn current_v1() -> Self {
        #[cfg(test)]
        {
            Self {
                actual_recompute_count: PACKED_ACTUAL_RECOMPUTE_CALL_COUNT_V1.with(Arc::clone),
                test_control: ACTIVE_PACKED_RECOMPUTE_TEST_CONTROL_V1
                    .with(|active| active.borrow().clone()),
            }
        }
        #[cfg(not(test))]
        {
            Self
        }
    }

    fn record_actual_recompute_v1(&self) {
        #[cfg(test)]
        self.actual_recompute_count.fetch_add(1, Ordering::SeqCst);
    }

    fn record_spawn_attempt_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control.spawn_attempt_count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn record_spawn_success_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control.spawn_success_count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn record_inline_fallback_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control
                .inline_fallback_chunk_count
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    fn record_reconstructed_outcome_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control
                .reconstructed_outcome_count
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    fn force_spawn_failure_v1(&self, worker_index: usize) -> bool {
        #[cfg(test)]
        {
            self.test_control.as_ref().is_some_and(|control| {
                control.force_spawn_failure_worker_index == Some(worker_index)
            })
        }
        #[cfg(not(test))]
        {
            let _ = worker_index;
            false
        }
    }

    fn force_panic_v1(&self, ordinal: usize) -> bool {
        #[cfg(test)]
        {
            self.test_control
                .as_ref()
                .is_some_and(|control| control.panic_ordinals.contains(&ordinal))
        }
        #[cfg(not(test))]
        {
            let _ = ordinal;
            false
        }
    }
}

#[cfg(test)]
struct FixedPartitionBackwardTestControlV1 {
    force_spawn_failure_worker_index: Option<usize>,
    fail_partition_ordinal: Option<usize>,
    panic_partition_ordinal: Option<usize>,
    attempted_partition_count: AtomicUsize,
    spawn_attempt_count: AtomicUsize,
    spawn_success_count: AtomicUsize,
    inline_fallback_chunk_count: AtomicUsize,
}

#[cfg(test)]
impl FixedPartitionBackwardTestControlV1 {
    fn new_v1(
        force_spawn_failure_worker_index: Option<usize>,
        fail_partition_ordinal: Option<usize>,
        panic_partition_ordinal: Option<usize>,
    ) -> Arc<Self> {
        Arc::new(Self {
            force_spawn_failure_worker_index,
            fail_partition_ordinal,
            panic_partition_ordinal,
            attempted_partition_count: AtomicUsize::new(0),
            spawn_attempt_count: AtomicUsize::new(0),
            spawn_success_count: AtomicUsize::new(0),
            inline_fallback_chunk_count: AtomicUsize::new(0),
        })
    }

    fn attempted_partition_count_v1(&self) -> usize {
        self.attempted_partition_count.load(Ordering::SeqCst)
    }

    fn spawn_counts_v1(&self) -> (usize, usize, usize) {
        (
            self.spawn_attempt_count.load(Ordering::SeqCst),
            self.spawn_success_count.load(Ordering::SeqCst),
            self.inline_fallback_chunk_count.load(Ordering::SeqCst),
        )
    }
}

#[cfg(test)]
struct FixedPartitionBackwardTestControlGuardV1 {
    previous: Option<Arc<FixedPartitionBackwardTestControlV1>>,
}

#[cfg(test)]
impl Drop for FixedPartitionBackwardTestControlGuardV1 {
    fn drop(&mut self) {
        let previous = self.previous.take();
        ACTIVE_FIXED_PARTITION_BACKWARD_TEST_CONTROL_V1.with(|active| active.replace(previous));
    }
}

#[cfg(test)]
fn install_fixed_partition_backward_test_control_v1(
    control: Arc<FixedPartitionBackwardTestControlV1>,
) -> FixedPartitionBackwardTestControlGuardV1 {
    let previous = ACTIVE_FIXED_PARTITION_BACKWARD_TEST_CONTROL_V1
        .with(|active| active.replace(Some(control)));
    FixedPartitionBackwardTestControlGuardV1 { previous }
}

#[cfg(test)]
#[derive(Clone)]
struct FixedPartitionBackwardExecutionContextV1 {
    test_control: Option<Arc<FixedPartitionBackwardTestControlV1>>,
}

#[cfg(not(test))]
#[derive(Clone, Copy, Default)]
struct FixedPartitionBackwardExecutionContextV1;

impl FixedPartitionBackwardExecutionContextV1 {
    fn current_v1() -> Self {
        #[cfg(test)]
        {
            Self {
                test_control: ACTIVE_FIXED_PARTITION_BACKWARD_TEST_CONTROL_V1
                    .with(|active| active.borrow().clone()),
            }
        }
        #[cfg(not(test))]
        {
            Self
        }
    }

    fn begin_partition_v1(&self, partition_ordinal: usize) -> bool {
        #[cfg(test)]
        {
            if let Some(control) = self.test_control.as_ref() {
                control
                    .attempted_partition_count
                    .fetch_add(1, Ordering::SeqCst);
                return control.fail_partition_ordinal == Some(partition_ordinal);
            }
        }
        #[cfg(not(test))]
        let _ = partition_ordinal;
        false
    }

    fn record_spawn_attempt_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control.spawn_attempt_count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn record_spawn_success_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control.spawn_success_count.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn record_inline_fallback_v1(&self) {
        #[cfg(test)]
        if let Some(control) = self.test_control.as_ref() {
            control
                .inline_fallback_chunk_count
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    fn force_spawn_failure_v1(&self, worker_index: usize) -> bool {
        #[cfg(test)]
        {
            self.test_control.as_ref().is_some_and(|control| {
                control.force_spawn_failure_worker_index == Some(worker_index)
            })
        }
        #[cfg(not(test))]
        {
            let _ = worker_index;
            false
        }
    }

    fn force_partition_panic_v1(&self, partition_ordinal: usize) -> bool {
        #[cfg(test)]
        {
            self.test_control
                .as_ref()
                .is_some_and(|control| control.panic_partition_ordinal == Some(partition_ordinal))
        }
        #[cfg(not(test))]
        {
            let _ = partition_ordinal;
            false
        }
    }
}

pub(crate) const TRAINER_ALGORITHM_V1: &str = "terminal_reinforce_value/v3";
pub(crate) const TRAIN_STEP_IDENTITY_V1: &str = "native-policy-value-cpu-train-step-v1";
pub const NATIVE_POLICY_TRAIN_STEP_NUMERICAL_BACKEND_IDENTITY_V1: &str =
    "rust-production-native-policy-train-step-v1-cpu-ieee754-binary32-sequential";
pub const FIXED_PARTITION_PARALLEL_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1: &str =
    "rust-production-native-policy-train-step-v1-cpu-ieee754-binary32-fixed-reverse-partitions-4-v1";
/// Separately versioned CUDA backend identity: dense-padded loss on the
/// burn/cubecl device path. Tolerance-bounded against the CPU reference and
/// run-to-run bit-deterministic on one device; never bit-identical to the
/// CPU identities.
pub const CUDA_BURN_DENSE_NUMERICAL_BACKEND_IDENTITY_V1: &str =
    "rust-experimental-native-policy-train-step-v1-cuda-burn-dense-padded-v1";

/// Explicit numerical backend for one native training update.
///
/// `FixedFourPartitions` freezes four logical reverse partitions. Its physical
/// worker limit is configured separately and does not change reduction order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NativeTrainingNumericalBackendV1 {
    #[default]
    Sequential,
    FixedFourPartitions,
    /// Device-resident burn/cubecl backend with the dense-padded loss. One
    /// CUDA stream; the backward worker limit is fixed at one.
    CudaBurnDense,
}

impl NativeTrainingNumericalBackendV1 {
    pub const fn identity_v1(self) -> &'static str {
        match self {
            Self::Sequential => NATIVE_POLICY_TRAIN_STEP_NUMERICAL_BACKEND_IDENTITY_V1,
            Self::FixedFourPartitions => {
                FIXED_PARTITION_PARALLEL_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1
            }
            Self::CudaBurnDense => CUDA_BURN_DENSE_NUMERICAL_BACKEND_IDENTITY_V1,
        }
    }

    pub const fn accepts_backward_worker_limit_v1(self, worker_limit: usize) -> bool {
        match self {
            Self::Sequential => worker_limit == 1,
            Self::FixedFourPartitions => worker_limit >= 1 && worker_limit <= 4,
            Self::CudaBurnDense => worker_limit == 1,
        }
    }
}
pub(crate) const NATIVE_OPTIMIZER_IDENTITY_V1: &str = "native-adam-canonical-scorer-bias-gauge-v1";
pub(crate) const NATIVE_SCORER_BIAS_GAUGE_EVIDENCE_IDENTITY_V1: &str =
    "mtg-kernel-native-scorer-bias-gauge-evidence-v1";
pub(crate) const NATIVE_TRAIN_STATE_SHA256_IDENTITY_V1: &str =
    "mtg-kernel-native-policy-value-train-state-sha256-v1";
pub(crate) const LEGACY_GAUGE_NONCLAIM_V1: &str =
    "no exact optimizer-state parity claim for legacy terminal_reinforce_value/v3 scorer.2.bias f32 gauge drift";
pub(crate) const CANONICAL_GAUGE_PARAMETERS_V1: [&str; 1] = ["scorer.2.bias"];
pub(crate) const ADAM_BETA1_V1: f32 = 0.9;
pub(crate) const ADAM_BETA2_V1: f32 = 0.999;
pub(crate) const ADAM_EPSILON_V1: f32 = 1.0e-8;
pub(crate) const ADAM_WEIGHT_DECAY_V1: f32 = 0.0;

const OBJECT_ENCODER_INPUT: usize = OBJECT_FEATURE_DIM_V1 + CARD_EMBEDDING_DIM_V1;
const EDGE_ENCODER_INPUT: usize = EDGE_FEATURE_DIM_V1 + HIDDEN_DIM_V1 * 2;
const NODE_UPDATE_INPUT: usize = HIDDEN_DIM_V1 * 2;
const STATE_ENCODER_INPUT: usize = STATE_DIM_V1 + HIDDEN_DIM_V1 * OBJECT_GROUP_COUNT_V1;
const ACTION_REF_ENCODER_INPUT: usize = ACTION_REF_FEATURE_DIM_V1 + HIDDEN_DIM_V1;
const ACTION_ENCODER_INPUT: usize = ACTION_FEATURE_DIM_V1 + HIDDEN_DIM_V1;
const SCORER_INPUT: usize = HIDDEN_DIM_V1 * 2;
const PACKED_RECOMPUTE_MAX_WORKERS_V1: usize = 4;
const PACKED_RECOMPUTE_MIN_SUBSTEPS_V1: usize = 64;
pub(crate) const FIXED_BACKWARD_PARTITION_COUNT_V1: usize = 4;

const CARD_EMBEDDING: usize = 0;
const OBJECT_FIRST_WEIGHT: usize = 1;
const OBJECT_FIRST_BIAS: usize = 2;
const OBJECT_SECOND_WEIGHT: usize = 3;
const OBJECT_SECOND_BIAS: usize = 4;
const EDGE_FIRST_WEIGHT: usize = 5;
const EDGE_FIRST_BIAS: usize = 6;
const EDGE_SECOND_WEIGHT: usize = 7;
const EDGE_SECOND_BIAS: usize = 8;
const NODE_FIRST_WEIGHT: usize = 9;
const NODE_FIRST_BIAS: usize = 10;
const NODE_SECOND_WEIGHT: usize = 11;
const NODE_SECOND_BIAS: usize = 12;
const STATE_FIRST_WEIGHT: usize = 13;
const STATE_FIRST_BIAS: usize = 14;
const STATE_SECOND_WEIGHT: usize = 15;
const STATE_SECOND_BIAS: usize = 16;
const ACTION_REF_FIRST_WEIGHT: usize = 17;
const ACTION_REF_FIRST_BIAS: usize = 18;
const ACTION_REF_SECOND_WEIGHT: usize = 19;
const ACTION_REF_SECOND_BIAS: usize = 20;
const ACTION_FIRST_WEIGHT: usize = 21;
const ACTION_FIRST_BIAS: usize = 22;
const ACTION_SECOND_WEIGHT: usize = 23;
const ACTION_SECOND_BIAS: usize = 24;
const SCORER_FIRST_WEIGHT: usize = 25;
const SCORER_FIRST_BIAS: usize = 26;
const SCORER_SECOND_WEIGHT: usize = 27;
const SCORER_SECOND_BIAS: usize = 28;
const VALUE_FIRST_WEIGHT: usize = 29;
const VALUE_FIRST_BIAS: usize = 30;
const VALUE_SECOND_WEIGHT: usize = 31;
const VALUE_SECOND_BIAS: usize = 32;
const PARAMETER_TENSOR_COUNT: usize = 33;

const EXPECTED_PARAMETER_NAMES: [&str; PARAMETER_TENSOR_COUNT] = [
    "card_embedding.weight",
    "object_encoder.0.weight",
    "object_encoder.0.bias",
    "object_encoder.2.weight",
    "object_encoder.2.bias",
    "edge_encoder.0.weight",
    "edge_encoder.0.bias",
    "edge_encoder.2.weight",
    "edge_encoder.2.bias",
    "node_update.0.weight",
    "node_update.0.bias",
    "node_update.2.weight",
    "node_update.2.bias",
    "state_encoder.0.weight",
    "state_encoder.0.bias",
    "state_encoder.2.weight",
    "state_encoder.2.bias",
    "action_ref_encoder.0.weight",
    "action_ref_encoder.0.bias",
    "action_ref_encoder.2.weight",
    "action_ref_encoder.2.bias",
    "action_encoder.0.weight",
    "action_encoder.0.bias",
    "action_encoder.2.weight",
    "action_encoder.2.bias",
    "scorer.0.weight",
    "scorer.0.bias",
    "scorer.2.weight",
    "scorer.2.bias",
    "value_head.0.weight",
    "value_head.0.bias",
    "value_head.2.weight",
    "value_head.2.bias",
];

const EXPECTED_PARAMETER_SHAPES: [&[usize]; PARAMETER_TENSOR_COUNT] = [
    &[CARD_VOCAB_SIZE_V1, CARD_EMBEDDING_DIM_V1],
    &[HIDDEN_DIM_V1, OBJECT_ENCODER_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, EDGE_ENCODER_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, NODE_UPDATE_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, STATE_ENCODER_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, ACTION_REF_ENCODER_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, ACTION_ENCODER_INPUT],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1, SCORER_INPUT],
    &[HIDDEN_DIM_V1],
    &[1, HIDDEN_DIM_V1],
    &[1],
    &[HIDDEN_DIM_V1, HIDDEN_DIM_V1],
    &[HIDDEN_DIM_V1],
    &[1, HIDDEN_DIM_V1],
    &[1],
];

/// Frozen named-parameter order and shapes used by both the in-memory train
/// state validator and the headerless persisted payload codec.
pub(crate) fn native_train_state_parameter_layout_v1(
) -> impl ExactSizeIterator<Item = (&'static str, &'static [usize])> {
    EXPECTED_PARAMETER_NAMES
        .into_iter()
        .zip(EXPECTED_PARAMETER_SHAPES)
}

// Capacity-experiment wide-net (kernel-policy-value-net-8w128) sibling of the
// frozen layout table above. Parameter NAMES are identical (the topology is
// unchanged, only hidden_dim/card_embedding_dim differ), so only the shapes
// table changes. The frozen EXPECTED_PARAMETER_SHAPES and
// native_train_state_parameter_layout_v1 are untouched.
/// The V8 inclusion net (`v8_inclusion_v1`): net-8's 33 tensors, then the
/// pairing path's four at these ordinals.
pub(crate) const V8_PARAMETER_TENSOR_COUNT_V1: usize = PARAMETER_TENSOR_COUNT + 4;
const PAIRING_FIRST_WEIGHT_V1: usize = PARAMETER_TENSOR_COUNT;
const PAIRING_FIRST_BIAS_V1: usize = PARAMETER_TENSOR_COUNT + 1;
const PAIRING_SECOND_WEIGHT_V1: usize = PARAMETER_TENSOR_COUNT + 2;
const PAIRING_SECOND_BIAS_V1: usize = PARAMETER_TENSOR_COUNT + 3;
const V8_ACTION_FIRST_WEIGHT_SHAPE_V1: &[usize] = &[HIDDEN_DIM_V1, V8_ACTION_ENCODER_INPUT_V1];
const V9_OBJECT_FIRST_WEIGHT_SHAPE_V1: &[usize] = &[HIDDEN_DIM_V1, V9_OBJECT_ENCODER_INPUT_V1];
const V9_STATE_FIRST_WEIGHT_SHAPE_V1: &[usize] = &[HIDDEN_DIM_V1, V9_STATE_ENCODER_INPUT_V1];

/// Which net of the net-8 family a manifest is: net-8, the V8 inclusion net
/// (`v8_inclusion_v1`), or the FlatV9 net on it (`v9_cube_v1`), which also
/// widens `object_encoder.0` and `state_encoder.0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NetVariantV1 {
    Net8,
    V8Inclusion,
    V9Cube,
}

impl NetVariantV1 {
    pub(crate) fn of_architecture_v1(architecture: &str) -> Self {
        if architecture == V9_MODEL_ARCHITECTURE_VERSION_V1 {
            Self::V9Cube
        } else if architecture == V8_MODEL_ARCHITECTURE_VERSION_V1 {
            Self::V8Inclusion
        } else {
            Self::Net8
        }
    }

    /// The variant of a manifest by its tensors: the V8 count, then the
    /// FlatV9 object first-layer shape.
    fn of_manifest_v1(parameters: &[impl NamedTensorV1]) -> Self {
        if parameters.len() != V8_PARAMETER_TENSOR_COUNT_V1 {
            Self::Net8
        } else if parameters[OBJECT_FIRST_WEIGHT].tensor_shape_v1()
            == V9_OBJECT_FIRST_WEIGHT_SHAPE_V1
        {
            Self::V9Cube
        } else {
            Self::V8Inclusion
        }
    }

    /// Whether the net has the V8 inputs (include column, pairing path).
    pub(crate) fn has_v8_inputs_v1(self) -> bool {
        self != Self::Net8
    }
}

/// The expected `(name, shape)` of every tensor of an architecture: `D`'s
/// table, or under `D = Net8DimsV1` with `v8` the V8 inclusion net's (net-8's
/// table with `action_encoder.0.weight` one column wider, then the pairing
/// path).
fn parameter_layout_dims_v1<D: NetDimsV1>(
    variant: NetVariantV1,
) -> Vec<(&'static str, &'static [usize])> {
    let v8 = variant.has_v8_inputs_v1();
    let mut layout: Vec<(&'static str, &'static [usize])> = EXPECTED_PARAMETER_NAMES
        .iter()
        .copied()
        .zip(D::PARAMETER_SHAPES)
        .collect();
    if v8 && is_net8_dims_v1::<D>() {
        layout[ACTION_FIRST_WEIGHT].1 = V8_ACTION_FIRST_WEIGHT_SHAPE_V1;
        layout.extend(
            V8_PAIRING_PARAMETER_NAMES_V1
                .iter()
                .copied()
                .zip(V8_PAIRING_PARAMETER_SHAPES_V1),
        );
        if variant == NetVariantV1::V9Cube {
            layout[OBJECT_FIRST_WEIGHT].1 = V9_OBJECT_FIRST_WEIGHT_SHAPE_V1;
            layout[STATE_FIRST_WEIGHT].1 = V9_STATE_FIRST_WEIGHT_SHAPE_V1;
        }
    }
    layout
}

/// The parameter count of [`parameter_layout_dims_v1`]'s architecture.
fn parameter_count_dims_v1<D: NetDimsV1>(variant: NetVariantV1) -> usize {
    if variant == NetVariantV1::V9Cube && is_net8_dims_v1::<D>() {
        V9_PARAMETER_COUNT_V1
    } else if variant.has_v8_inputs_v1() && is_net8_dims_v1::<D>() {
        V8_PARAMETER_COUNT_V1
    } else {
        D::PARAMETER_COUNT
    }
}

/// The two-layer spec of `action_encoder` for an action width (net-8's, or
/// the V8 inclusion net's one wider).
fn action_spec_v1<D: NetDimsV1>(action_feature_dim: usize) -> TwoLayerSpecV1 {
    TwoLayerSpecV1 {
        input_dim: action_feature_dim + D::HIDDEN,
        ..D::ACTION_SPEC
    }
}

/// The two-layer spec of `object_encoder` for an object width (net-8's, or
/// the FlatV9 net's).
fn object_spec_v1<D: NetDimsV1>(object_feature_dim: usize) -> TwoLayerSpecV1 {
    TwoLayerSpecV1 {
        input_dim: object_feature_dim + D::CARD_EMBEDDING,
        ..D::OBJECT_SPEC
    }
}

/// The two-layer spec of `state_encoder` for a state width (net-8's, or the
/// FlatV9 net's).
fn state_spec_v1<D: NetDimsV1>(state_dim: usize) -> TwoLayerSpecV1 {
    TwoLayerSpecV1 {
        input_dim: state_dim + D::HIDDEN * OBJECT_GROUP_COUNT_V1,
        ..D::STATE_SPEC
    }
}

const W_OBJECT_ENCODER_INPUT: usize = OBJECT_FEATURE_DIM_V1 + W_CARD_EMBEDDING_DIM_V1;
const W_EDGE_ENCODER_INPUT: usize = EDGE_FEATURE_DIM_V1 + W_HIDDEN_DIM_V1 * 2;
const W_NODE_UPDATE_INPUT: usize = W_HIDDEN_DIM_V1 * 2;
const W_STATE_ENCODER_INPUT: usize = STATE_DIM_V1 + W_HIDDEN_DIM_V1 * OBJECT_GROUP_COUNT_V1;
const W_ACTION_REF_ENCODER_INPUT: usize = ACTION_REF_FEATURE_DIM_V1 + W_HIDDEN_DIM_V1;
const W_ACTION_ENCODER_INPUT: usize = ACTION_FEATURE_DIM_V1 + W_HIDDEN_DIM_V1;
const W_SCORER_INPUT: usize = W_HIDDEN_DIM_V1 * 2;

const W_EXPECTED_PARAMETER_SHAPES: [&[usize]; PARAMETER_TENSOR_COUNT] = [
    &[CARD_VOCAB_SIZE_V1, W_CARD_EMBEDDING_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_OBJECT_ENCODER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_EDGE_ENCODER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_NODE_UPDATE_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_STATE_ENCODER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_ACTION_REF_ENCODER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_ACTION_ENCODER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1, W_SCORER_INPUT],
    &[W_HIDDEN_DIM_V1],
    &[1, W_HIDDEN_DIM_V1],
    &[1],
    &[W_HIDDEN_DIM_V1, W_HIDDEN_DIM_V1],
    &[W_HIDDEN_DIM_V1],
    &[1, W_HIDDEN_DIM_V1],
    &[1],
];

/// Wide-net sibling of [`native_train_state_parameter_layout_v1`]. Same
/// EXPECTED_PARAMETER_NAMES (names are topology-derived, not dimension-derived).
pub(crate) fn native_train_state_parameter_layout_wide_v1(
) -> impl ExactSizeIterator<Item = (&'static str, &'static [usize])> {
    EXPECTED_PARAMETER_NAMES
        .into_iter()
        .zip(W_EXPECTED_PARAMETER_SHAPES)
}

#[cfg(test)]
mod wide_layout_tests {
    use super::*;

    #[test]
    fn wide_layout_element_count_matches_pinned_parameter_count() {
        let total: usize = native_train_state_parameter_layout_wide_v1()
            .map(|(_, shape)| shape.iter().product::<usize>())
            .sum();
        assert_eq!(total, W_PARAMETER_COUNT_V1);
        assert_eq!(total, 2_750_754);
    }

    #[test]
    fn wide_layout_names_match_frozen_layout_names_exactly() {
        let wide_names: Vec<&str> = native_train_state_parameter_layout_wide_v1()
            .map(|(name, _)| name)
            .collect();
        let frozen_names: Vec<&str> = native_train_state_parameter_layout_v1()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(wide_names, frozen_names);
    }
}

/// The dimensions of one trainable architecture (collab
/// LANES/throughput-architecture-20261020/WIDE-BACKWARD-DESIGN.md section
/// 2.1). Every width-dependent CPU training function is generic over it and
/// monomorphized once per architecture. At [`Net8DimsV1`] every derived width
/// and two-layer spec equals the narrow constant of today (checked at compile
/// time below), so the narrow monomorphization makes the same kernel calls
/// with the same arguments in the same order.
pub(crate) trait NetDimsV1: Copy + std::fmt::Debug + Send + Sync + 'static {
    type Net: TrainableNetV1;
    const ARCHITECTURE: &'static str;
    const HIDDEN: usize;
    const CARD_EMBEDDING: usize;
    const PARAMETER_COUNT: usize;
    const PARAMETER_SHAPES: [&'static [usize]; PARAMETER_TENSOR_COUNT];
    const OBJECT_ENCODER_INPUT: usize = OBJECT_FEATURE_DIM_V1 + Self::CARD_EMBEDDING;
    const EDGE_ENCODER_INPUT: usize = EDGE_FEATURE_DIM_V1 + Self::HIDDEN * 2;
    const NODE_UPDATE_INPUT: usize = Self::HIDDEN * 2;
    const STATE_ENCODER_INPUT: usize = STATE_DIM_V1 + Self::HIDDEN * OBJECT_GROUP_COUNT_V1;
    const ACTION_REF_ENCODER_INPUT: usize = ACTION_REF_FEATURE_DIM_V1 + Self::HIDDEN;
    const ACTION_ENCODER_INPUT: usize = ACTION_FEATURE_DIM_V1 + Self::HIDDEN;
    const SCORER_INPUT: usize = Self::HIDDEN * 2;
    const OBJECT_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: OBJECT_FIRST_WEIGHT,
        first_bias: OBJECT_FIRST_BIAS,
        second_weight: OBJECT_SECOND_WEIGHT,
        second_bias: OBJECT_SECOND_BIAS,
        input_dim: Self::OBJECT_ENCODER_INPUT,
    };
    const EDGE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: EDGE_FIRST_WEIGHT,
        first_bias: EDGE_FIRST_BIAS,
        second_weight: EDGE_SECOND_WEIGHT,
        second_bias: EDGE_SECOND_BIAS,
        input_dim: Self::EDGE_ENCODER_INPUT,
    };
    const NODE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: NODE_FIRST_WEIGHT,
        first_bias: NODE_FIRST_BIAS,
        second_weight: NODE_SECOND_WEIGHT,
        second_bias: NODE_SECOND_BIAS,
        input_dim: Self::NODE_UPDATE_INPUT,
    };
    const STATE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: STATE_FIRST_WEIGHT,
        first_bias: STATE_FIRST_BIAS,
        second_weight: STATE_SECOND_WEIGHT,
        second_bias: STATE_SECOND_BIAS,
        input_dim: Self::STATE_ENCODER_INPUT,
    };
    const ACTION_REF_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: ACTION_REF_FIRST_WEIGHT,
        first_bias: ACTION_REF_FIRST_BIAS,
        second_weight: ACTION_REF_SECOND_WEIGHT,
        second_bias: ACTION_REF_SECOND_BIAS,
        input_dim: Self::ACTION_REF_ENCODER_INPUT,
    };
    const ACTION_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
        first_weight: ACTION_FIRST_WEIGHT,
        first_bias: ACTION_FIRST_BIAS,
        second_weight: ACTION_SECOND_WEIGHT,
        second_bias: ACTION_SECOND_BIAS,
        input_dim: Self::ACTION_ENCODER_INPUT,
    };
}

/// `kernel-policy-value-net-8`, the frozen narrow architecture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Net8DimsV1;

impl NetDimsV1 for Net8DimsV1 {
    type Net = NativePolicyValueNetV1;
    const ARCHITECTURE: &'static str = MODEL_ARCHITECTURE_VERSION_V1;
    const HIDDEN: usize = HIDDEN_DIM_V1;
    const CARD_EMBEDDING: usize = CARD_EMBEDDING_DIM_V1;
    const PARAMETER_COUNT: usize = PARAMETER_COUNT_V1;
    const PARAMETER_SHAPES: [&'static [usize]; PARAMETER_TENSOR_COUNT] = EXPECTED_PARAMETER_SHAPES;
}

/// `kernel-policy-value-net-8w128`, the wide capacity architecture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Net8W128DimsV1;

impl NetDimsV1 for Net8W128DimsV1 {
    type Net = NativePolicyValueNetWideV1;
    const ARCHITECTURE: &'static str = W_MODEL_ARCHITECTURE_VERSION_V1;
    const HIDDEN: usize = W_HIDDEN_DIM_V1;
    const CARD_EMBEDDING: usize = W_CARD_EMBEDDING_DIM_V1;
    const PARAMETER_COUNT: usize = W_PARAMETER_COUNT_V1;
    const PARAMETER_SHAPES: [&'static [usize]; PARAMETER_TENSOR_COUNT] =
        W_EXPECTED_PARAMETER_SHAPES;
}

const fn same_two_layer_spec_v1(left: TwoLayerSpecV1, right: TwoLayerSpecV1) -> bool {
    left.first_weight == right.first_weight
        && left.first_bias == right.first_bias
        && left.second_weight == right.second_weight
        && left.second_bias == right.second_bias
        && left.input_dim == right.input_dim
}

// The narrow monomorphization keeps every width of today, and the wide one
// every width of its own layout table.
const _: () = assert!(
    Net8DimsV1::OBJECT_ENCODER_INPUT == OBJECT_ENCODER_INPUT
        && Net8DimsV1::EDGE_ENCODER_INPUT == EDGE_ENCODER_INPUT
        && Net8DimsV1::NODE_UPDATE_INPUT == NODE_UPDATE_INPUT
        && Net8DimsV1::STATE_ENCODER_INPUT == STATE_ENCODER_INPUT
        && Net8DimsV1::ACTION_REF_ENCODER_INPUT == ACTION_REF_ENCODER_INPUT
        && Net8DimsV1::ACTION_ENCODER_INPUT == ACTION_ENCODER_INPUT
        && Net8DimsV1::SCORER_INPUT == SCORER_INPUT
        && same_two_layer_spec_v1(Net8DimsV1::OBJECT_SPEC, OBJECT_SPEC)
        && same_two_layer_spec_v1(Net8DimsV1::EDGE_SPEC, EDGE_SPEC)
        && same_two_layer_spec_v1(Net8DimsV1::NODE_SPEC, NODE_SPEC)
        && same_two_layer_spec_v1(Net8DimsV1::STATE_SPEC, STATE_SPEC)
        && same_two_layer_spec_v1(Net8DimsV1::ACTION_REF_SPEC, ACTION_REF_SPEC)
        && same_two_layer_spec_v1(Net8DimsV1::ACTION_SPEC, ACTION_SPEC)
);
const _: () = assert!(
    Net8W128DimsV1::OBJECT_ENCODER_INPUT == W_OBJECT_ENCODER_INPUT
        && Net8W128DimsV1::EDGE_ENCODER_INPUT == W_EDGE_ENCODER_INPUT
        && Net8W128DimsV1::NODE_UPDATE_INPUT == W_NODE_UPDATE_INPUT
        && Net8W128DimsV1::STATE_ENCODER_INPUT == W_STATE_ENCODER_INPUT
        && Net8W128DimsV1::ACTION_REF_ENCODER_INPUT == W_ACTION_REF_ENCODER_INPUT
        && Net8W128DimsV1::ACTION_ENCODER_INPUT == W_ACTION_ENCODER_INPUT
        && Net8W128DimsV1::SCORER_INPUT == W_SCORER_INPUT
        && Net8W128DimsV1::OBJECT_SPEC.input_dim == W_OBJECT_ENCODER_INPUT
        && Net8W128DimsV1::EDGE_SPEC.input_dim == W_EDGE_ENCODER_INPUT
        && Net8W128DimsV1::NODE_SPEC.input_dim == W_NODE_UPDATE_INPUT
        && Net8W128DimsV1::STATE_SPEC.input_dim == W_STATE_ENCODER_INPUT
        && Net8W128DimsV1::ACTION_REF_SPEC.input_dim == W_ACTION_REF_ENCODER_INPUT
        && Net8W128DimsV1::ACTION_SPEC.input_dim == W_ACTION_ENCODER_INPUT
);

/// Whether `D` is the frozen narrow architecture.
fn is_net8_dims_v1<D: NetDimsV1>() -> bool {
    D::ARCHITECTURE == Net8DimsV1::ARCHITECTURE
}

/// The single wide refusal (design section 2.1): every path outside the
/// generic core is narrow only, so any other architecture refuses it before
/// any forward work.
fn refuse_for_architecture_v1<D: NetDimsV1>(
    path: &'static str,
) -> Result<(), NativePolicyTrainErrorV1> {
    if is_net8_dims_v1::<D>() {
        Ok(())
    } else {
        Err(NativePolicyTrainErrorV1::UnsupportedForArchitecture {
            architecture: D::ARCHITECTURE,
            path,
        })
    }
}

/// The trainable model types behind one interface. Each impl delegates to the
/// type's own inherent methods, whose bodies are unchanged.
pub(crate) trait TrainableNetV1: Clone + std::fmt::Debug + Send + Sync {
    fn parameter_snapshot_v1(&self) -> Vec<NativeNamedParameterV1>;
    fn replace_parameter_snapshot_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
    ) -> Result<(), NativePolicyValueErrorV1>;
    fn validate_parameters_v1(&self) -> Result<(), NativePolicyValueErrorV1>;
    /// Visits the model's own stored tensors, borrowed for as long as it is.
    fn visit_parameters_v1<'a>(&'a self, visitor: impl FnMut(&'static str, &[usize], &'a [f32]));
    fn config_v1(&self) -> NativePolicyValueModelConfigV1;
    fn feature_transfer_config_v3(&self) -> NativePolicyValueModelConfigV1;
    fn feature_transfer_config_v4(&self) -> NativePolicyValueModelConfigV1;
    fn parameter_manifest_sha256_v1(&self) -> String;
}

impl TrainableNetV1 for NativePolicyValueNetV1 {
    fn parameter_snapshot_v1(&self) -> Vec<NativeNamedParameterV1> {
        NativePolicyValueNetV1::parameter_snapshot_v1(self)
    }

    fn replace_parameter_snapshot_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
    ) -> Result<(), NativePolicyValueErrorV1> {
        NativePolicyValueNetV1::replace_parameter_snapshot_v1(self, parameters)
    }

    fn validate_parameters_v1(&self) -> Result<(), NativePolicyValueErrorV1> {
        NativePolicyValueNetV1::validate_parameters_v1(self)
    }

    fn visit_parameters_v1<'a>(&'a self, visitor: impl FnMut(&'static str, &[usize], &'a [f32])) {
        NativePolicyValueNetV1::visit_parameters_v1(self, visitor)
    }

    fn config_v1(&self) -> NativePolicyValueModelConfigV1 {
        NativePolicyValueNetV1::config_v1(self)
    }

    fn feature_transfer_config_v3(&self) -> NativePolicyValueModelConfigV1 {
        NativePolicyValueNetV1::feature_transfer_config_v3(self)
    }

    fn feature_transfer_config_v4(&self) -> NativePolicyValueModelConfigV1 {
        NativePolicyValueNetV1::feature_transfer_config_v4(self)
    }

    fn parameter_manifest_sha256_v1(&self) -> String {
        NativePolicyValueNetV1::parameter_manifest_sha256_v1(self)
    }
}

impl TrainableNetV1 for NativePolicyValueNetWideV1 {
    fn parameter_snapshot_v1(&self) -> Vec<NativeNamedParameterV1> {
        self.parameter_snapshot_wide_v1()
    }

    fn replace_parameter_snapshot_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
    ) -> Result<(), NativePolicyValueErrorV1> {
        self.replace_parameter_snapshot_wide_v1(parameters)
    }

    fn validate_parameters_v1(&self) -> Result<(), NativePolicyValueErrorV1> {
        self.validate_parameters_wide_v1()
    }

    fn visit_parameters_v1<'a>(&'a self, visitor: impl FnMut(&'static str, &[usize], &'a [f32])) {
        self.visit_parameters_wide_v1(visitor)
    }

    fn config_v1(&self) -> NativePolicyValueModelConfigV1 {
        self.config_wide_v1()
    }

    fn feature_transfer_config_v3(&self) -> NativePolicyValueModelConfigV1 {
        self.feature_transfer_config_v3_wide_v1()
    }

    fn feature_transfer_config_v4(&self) -> NativePolicyValueModelConfigV1 {
        self.feature_transfer_config_v4_wide_v1()
    }

    fn parameter_manifest_sha256_v1(&self) -> String {
        self.parameter_manifest_sha256_wide_v1()
    }
}

#[derive(Clone, Debug)]
pub(crate) enum NativePolicyForwardInputV1<'a> {
    Encoded(Box<NativeEncodedDecisionViewV1<'a>>),
    Packed {
        encoded: Box<NativeEncodedDecisionViewV1<'a>>,
        tape: &'a NativePolicyPackedForwardTapeV1,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct NativePolicySubstepV1<'a> {
    pub(crate) forward: NativePolicyForwardInputV1<'a>,
    pub(crate) selected_action_index: usize,
    /// Complete scorer output captured when this exact encoded decision was
    /// sampled. The train-time forward must independently reproduce every row
    /// bit-exactly. A packed backward tape, when present, must separately match
    /// the same transported bits before backward or optimizer work.
    pub(crate) expected_raw_action_logit_bits: &'a [u32],
    pub(crate) expected_value_bits: u32,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct NativePolicyPhysicalDecisionV1<'a> {
    pub(crate) substeps: &'a [NativePolicySubstepV1<'a>],
    pub(crate) terminal_return: i8,
    /// v4-candidate cell baseline `c_t`, as an f32 bit pattern (0 means no
    /// baseline: v3 behavior). `docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`
    /// section 1. CPU backends fail closed whenever any group's value is
    /// nonzero; only the CudaBurnDense bridge subtracts it.
    pub(crate) baseline_bits: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativeSelectedOutputV1 {
    pub(crate) group_index: usize,
    pub(crate) substep_index: usize,
    pub(crate) selected_action_index: usize,
    pub(crate) selected_logit: f32,
    pub(crate) value: f32,
    pub(crate) selected_log_probability: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativePhysicalLossTermV1 {
    pub(crate) joint_log_probability: f32,
    pub(crate) value: f32,
    pub(crate) terminal_return: i8,
    pub(crate) substep_count: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativePolicyTrainStepResultV1 {
    pub(crate) policy_sum: f32,
    pub(crate) value_sum: f32,
    pub(crate) loss: f32,
    pub(crate) adam_step: u64,
    pub(crate) selected_outputs: Vec<NativeSelectedOutputV1>,
    pub(crate) physical_terms: Vec<NativePhysicalLossTermV1>,
    pub(crate) gradients: Vec<NativeNamedParameterV1>,
    pub(crate) scorer_bias_gauge: NativeScorerBiasGaugeRecordV1,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeScorerBiasGaugeRecordV1 {
    pub parameter_name: &'static str,
    pub substep_count: usize,
    pub total_action_count: usize,
    pub max_action_count: usize,
    pub sum_abs_policy_coefficients: f64,
    pub substep_bounds: Vec<NativeGaugeSubstepBoundV1>,
    pub per_substep_bound_sum: f64,
    pub cross_substep_bound: f64,
    pub raw_gradient_residual: f32,
    pub derived_absolute_bound: f64,
    pub high_precision_residual: f64,
    pub canonical_gradient: f32,
    pub parameter_before_bits: u32,
    pub parameter_after_bits: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NativeGaugeSubstepBoundV1 {
    pub action_count: usize,
    pub abs_policy_coefficient: f64,
    pub gamma_operation_count: usize,
    pub gamma: f64,
    pub bound_component: f64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NativePolicyTrainErrorV1 {
    Model(NativePolicyValueErrorV1),
    FeatureTransferRequiresCanonicalInput {
        group_index: usize,
        substep_index: usize,
    },
    /// Stable CudaBurnDense bridge failure classification.
    CudaBackend {
        code: &'static str,
    },
    /// Line (b) auxiliary-term input or combination failure.
    LineBAuxiliary {
        code: &'static str,
    },
    /// London keep offset (`london_keep_offset_v1`) refusal: a set offset on
    /// a loss other than the CPU GAE loss, or a malformed pregame decision.
    LondonKeepOffset {
        code: &'static str,
    },
    EmptyBatch,
    EmptyPhysicalDecision {
        group_index: usize,
    },
    PhysicalSubstepCountOverflow {
        group_index: usize,
        substep_count: usize,
    },
    InvalidTerminalReturn {
        group_index: usize,
        value: i8,
    },
    /// v4-candidate cell baseline present on a CPU backend
    /// (`docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`
    /// section 5: only the CudaBurnDense backend admits v4). Any group with a
    /// nonzero `baseline_bits` fails the whole batch closed before any
    /// forward or backward work runs, so v3 CPU arithmetic stays untouched.
    BaselineUnsupportedBackend {
        group_index: usize,
    },
    SelectedActionOutOfRange {
        group_index: usize,
        substep_index: usize,
        selected: usize,
        action_count: usize,
    },
    ExpectedLogitCountMismatch {
        group_index: usize,
        substep_index: usize,
        expected: usize,
        actual: usize,
    },
    RecomputedLogitBitsMismatch {
        group_index: usize,
        substep_index: usize,
        action_index: usize,
        selected_action_index: usize,
        expected_bits: u32,
        actual_bits: u32,
    },
    RecomputedValueBitsMismatch {
        group_index: usize,
        substep_index: usize,
        expected_bits: u32,
        actual_bits: u32,
    },
    PackedForwardModelGenerationMismatch {
        group_index: usize,
        substep_index: usize,
    },
    PackedForwardLogitCountMismatch {
        group_index: usize,
        substep_index: usize,
        expected: usize,
        actual: usize,
    },
    PackedForwardLogitBitsMismatch {
        group_index: usize,
        substep_index: usize,
        action_index: usize,
        selected_action_index: usize,
        expected_bits: u32,
        actual_bits: u32,
    },
    PackedForwardValueBitsMismatch {
        group_index: usize,
        substep_index: usize,
        expected_bits: u32,
        actual_bits: u32,
    },
    InvalidValueCoefficient,
    InvalidLearningRate,
    WeightedGroupCountMismatch {
        groups: usize,
        weights: usize,
    },
    InvalidPhysicalGroupWeight {
        group_index: usize,
        weight_bits: u32,
    },
    WeightedBatchLimit {
        groups: usize,
        substeps: usize,
    },
    ParameterManifest,
    OptimizerState,
    GaugeAnchor,
    AdamStepOverflow,
    GaugeBoundOverflow,
    GaugeResidualExceeded {
        residual_bits: u32,
        bound_bits: u64,
    },
    GaugeHighPrecisionResidualExceeded {
        residual_bits: u64,
        bound_bits: u64,
    },
    GroupCountNotExactlyRepresentable {
        group_count: usize,
    },
    FixedPartitionBackwardWorkerLimitZero,
    FixedPartitionBackwardWorkerPanicked {
        partition_ordinal: usize,
    },
    NonFinite {
        stage: &'static str,
        index: usize,
    },
    /// `gae_v1`'s `groups`/`value_targets`/`advantages` cardinality differs;
    /// mirrors `WeightedGroupCountMismatch`'s shape for the new loss.
    GaeGroupCountMismatch {
        groups: usize,
        value_targets: usize,
        advantages: usize,
    },
    /// The portable training math (`training_math_v1`) covers only the
    /// ordinary CPU learner: the terminal and GAE losses on canonical inputs,
    /// with sequential or fixed-partition backward. Every other learner path
    /// refuses a state that trains under it.
    PortableMathUnsupported {
        path: &'static str,
    },
    /// The exact GPU learner (`gpu_exact_v1`) failed: a device error, or a
    /// GPU forward whose bits differ from the CPU tape's.
    #[cfg(feature = "gpu-exact-v1")]
    GpuExactBackend {
        message: String,
    },
    /// The no-state-digest input contract (`no_state_digest_v1`) covers only
    /// the ordinary CPU learner: the terminal and GAE losses on canonical
    /// inputs, with sequential or fixed-partition backward. Every other
    /// learner path refuses a state that trains under it.
    NoStateDigestUnsupported {
        path: &'static str,
    },
    /// A learner path outside the generic-dims core (WIDE-BACKWARD-DESIGN.md
    /// section 2.1) was requested for an architecture other than net-8.
    /// Refused before any forward work; the state is unchanged.
    UnsupportedForArchitecture {
        architecture: &'static str,
        path: &'static str,
    },
    /// A no-state-digest invariant failed: a state-digest column of
    /// `state_encoder.0.weight` or of either Adam moment is not +0.0 (bits
    /// 0), or the state encoder bias holds -0.0. Never repaired.
    NoStateDigestInvariant {
        code: &'static str,
    },
    /// A thread of a no-state-digest train step is not in the pinned MXCSR
    /// state (`deterministic_math_v1`); carries the observed register.
    MxcsrPinnedState {
        observed: u32,
    },
}

impl Display for NativePolicyTrainErrorV1 {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "native policy train step v1 error: {self:?}")
    }
}

impl Error for NativePolicyTrainErrorV1 {}

impl From<NativePolicyValueErrorV1> for NativePolicyTrainErrorV1 {
    fn from(value: NativePolicyValueErrorV1) -> Self {
        Self::Model(value)
    }
}

/// Complete owned in-memory state of the native model and Adam optimizer.
///
/// This is deliberately not a persisted checkpoint or record schema.  Its
/// ordered named tensors make the otherwise-private optimizer state movable
/// without weakening the model manifest, padding-row, or gauge invariants.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct NativePolicyValueTrainSnapshotV1 {
    pub(crate) adam_step: u64,
    pub(crate) scorer_bias_anchor_bits: u32,
    pub(crate) parameters: Vec<NativeNamedParameterV1>,
    pub(crate) first_moments: Vec<NativeNamedParameterV1>,
    pub(crate) second_moments: Vec<NativeNamedParameterV1>,
}

impl NativePolicyValueTrainSnapshotV1 {
    pub(crate) fn state_sha256_v1(&self) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
        validate_owned_train_snapshot_v1(self, None)?;
        Ok(hash_owned_train_snapshot_v1(self))
    }
}

/// A train snapshot's tensors, borrowed: what
/// [`NativePolicyValueTrainSnapshotV1`] holds, in the same order and under
/// the same names and shapes, with the values left where they are. The live
/// state lends its own (`tensors_v1()`), whose digest is the state's
/// `state_sha256_v1()`; a decoded checkpoint lends its sections for a
/// restore (`from_tensors_v1`), and [`Self::state_sha256_v1`] is then the
/// digest of the snapshot they are. A shared borrow, so what it borrows
/// cannot change while it lives.
#[derive(Clone, Debug)]
pub(crate) struct TrainTensorsV1<'a> {
    pub(crate) adam_step: u64,
    pub(crate) scorer_bias_anchor_bits: u32,
    pub(crate) parameters: Vec<NativeNamedTensorRefV1<'a>>,
    pub(crate) first_moments: Vec<NativeNamedTensorRefV1<'a>>,
    pub(crate) second_moments: Vec<NativeNamedTensorRefV1<'a>>,
}

impl<'a> TrainTensorsV1<'a> {
    /// The parameters, first moments and second moments, in that order.
    fn sections_v1(&self) -> [&[NativeNamedTensorRefV1<'a>]; 3] {
        [&self.parameters, &self.first_moments, &self.second_moments]
    }

    /// [`NativePolicyValueTrainSnapshotV1::state_sha256_v1`] of the snapshot
    /// these tensors are, without one: the same validation, then the digest
    /// streamed straight from the borrowed slices without copying them into a
    /// process memo. A view built from a live state (`tensors_v1()`) has its
    /// state's own memoized digest; this is for tensors held elsewhere, such
    /// as a decoded checkpoint's.
    pub(crate) fn state_sha256_v1(&self) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
        validate_train_tensors_dims_v1::<Net8DimsV1>(
            self.adam_step,
            self.scorer_bias_anchor_bits,
            self.sections_v1(),
            None,
        )?;
        Ok(compute_train_tensors_sha256_v1(
            self.adam_step,
            self.scorer_bias_anchor_bits,
            self.sections_v1(),
        ))
    }
}

/// The net-8 train state; every narrow method keeps its name and meaning.
pub(crate) type NativePolicyValueTrainStateV1 = NativePolicyValueTrainStateDimsV1<Net8DimsV1>;

/// The net-8w128 train state (capacity experiment): the generic state at the
/// wide dims. Its constructors train under the platform libm and no input
/// contract only.
pub(crate) type NativePolicyValueTrainStateWideV1 =
    NativePolicyValueTrainStateDimsV1<Net8W128DimsV1>;

/// A lazily computed, clone-preserving state digest (`OnceLock<T>`) whose
/// presence or absence never affects `PartialEq` or `Debug` formatting.
pub(crate) struct MemoizedDigestV1<T>(std::sync::OnceLock<T>);

impl<T> MemoizedDigestV1<T> {
    pub(crate) const fn new_v1() -> Self {
        Self(std::sync::OnceLock::new())
    }

    pub(crate) fn from_verified_v1(value: T) -> Self {
        let lock = std::sync::OnceLock::new();
        let _ = lock.set(value);
        Self(lock)
    }

    pub(crate) fn get_v1(&self) -> Option<&T> {
        self.0.get()
    }

    pub(crate) fn get_or_init_v1(&self, f: impl FnOnce() -> T) -> &T {
        self.0.get_or_init(f)
    }

    pub(crate) fn set_verified_v1(&mut self, value: T) {
        self.0 = std::sync::OnceLock::new();
        let _ = self.0.set(value);
    }

    pub(crate) fn clear_v1(&mut self) {
        self.0 = std::sync::OnceLock::new();
    }
}

impl<T> Default for MemoizedDigestV1<T> {
    fn default() -> Self {
        Self::new_v1()
    }
}

impl<T: Clone> Clone for MemoizedDigestV1<T> {
    fn clone(&self) -> Self {
        match self.0.get() {
            Some(value) => Self::from_verified_v1(value.clone()),
            None => Self::new_v1(),
        }
    }
}

impl<T> PartialEq for MemoizedDigestV1<T> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<T> Eq for MemoizedDigestV1<T> {}

impl<T> std::fmt::Debug for MemoizedDigestV1<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MemoizedDigestV1")
    }
}

mod live_train_state_v1 {
    use super::{MemoizedDigestV1, NetDimsV1, TrainingMathV1};

    /// Complete live model and Adam optimizer fields of one architecture.
    /// Wrapped inside [`NativePolicyValueTrainStateDimsV1`] without `DerefMut`
    /// so every mutation of digest-covered fields clears the memoized digest.
    #[derive(Clone, Debug)]
    pub(crate) struct LiveTrainStateFieldsV1<D: NetDimsV1> {
        pub(super) model: D::Net,
        pub(super) adam_step: u64,
        pub(super) first_moments: Vec<Vec<f32>>,
        pub(super) second_moments: Vec<Vec<f32>>,
        pub(super) scorer_bias_anchor_bits: u32,
        /// Which tanh, exp and ln this state's train steps compute with. Not part
        /// of the state digest or snapshot: records carry it beside them.
        pub(super) training_math: TrainingMathV1,
        /// The no-state-digest input contract (`no_state_digest_v1`): the
        /// state-digest columns of `state_encoder.0.weight`, or None. Not part of
        /// the state digest or snapshot: records carry the contract beside them.
        /// Under it every committed step keeps those columns of the parameters
        /// and both moments at +0.0 and the state encoder bias free of -0.0, and
        /// every thread of the step's arithmetic verifies the pinned MXCSR.
        pub(super) no_state_digest_columns: Option<std::ops::Range<usize>>,
        /// The London keep offset of the next GAE step's batch
        /// (`expanded_deck_training_v1::london_keep_offset_v1`): subtracted from
        /// each announcement's mulligan logit (the entry for the acting seat's own
        /// mulligan count) inside the log-softmax, never from a parameter. Set by the update for one step and cleared after it; not
        /// part of the state digest, snapshot or checkpoint. None (the default)
        /// is every existing step, bit for bit.
        pub(super) london_keep_offset:
            Option<crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1>,
        /// Optional action-digest columns of `action_encoder.0.weight` under
        /// `no-digests-v1`, kept at +0.0 across weights and Adam moments.
        pub(super) no_action_digest_columns: Option<std::ops::Range<usize>>,
        /// Test-only: workers dirty their own MXCSR before verifying it.
        #[cfg(test)]
        pub(super) dirty_worker_mxcsr_for_test: bool,
    }

    /// Complete live model and Adam optimizer state of one architecture,
    /// carrying a memoized `state_sha256` cleared on every state mutation.
    #[derive(Clone, Debug)]
    pub(crate) struct NativePolicyValueTrainStateDimsV1<D: NetDimsV1> {
        fields: LiveTrainStateFieldsV1<D>,
        cached_state_sha256: MemoizedDigestV1<[u8; 32]>,
        /// Admission metadata from the checkpoint load, retained by source-cache
        /// clones. Not optimizer state and never used for projection arithmetic.
        pub(crate) loaded_card_semantics: Option<super::card_projection_e1::CardSemanticsSectionV1>,
    }

    impl<D: NetDimsV1> std::ops::Deref for NativePolicyValueTrainStateDimsV1<D> {
        type Target = LiveTrainStateFieldsV1<D>;

        fn deref(&self) -> &Self::Target {
            &self.fields
        }
    }

    impl<D: NetDimsV1> NativePolicyValueTrainStateDimsV1<D> {
        pub(super) fn from_fields_v1(fields: LiveTrainStateFieldsV1<D>) -> Self {
            Self {
                fields,
                cached_state_sha256: MemoizedDigestV1::new_v1(),
                loaded_card_semantics: None,
            }
        }

        pub(super) fn commit_step_dims_v1(
            &mut self,
            model: D::Net,
            adam_step: u64,
            first_moments: Vec<Vec<f32>>,
            second_moments: Vec<Vec<f32>>,
        ) {
            self.cached_state_sha256.clear_v1();
            self.fields.model = model;
            self.fields.adam_step = adam_step;
            self.fields.first_moments = first_moments;
            self.fields.second_moments = second_moments;
        }

        pub(crate) fn set_training_math_dims_v1(&mut self, math: TrainingMathV1) {
            // `training_math` is outside the state digest and snapshot.
            self.fields.training_math = math;
        }

        pub(super) fn set_no_state_digest_columns_dims_v1(
            &mut self,
            columns: std::ops::Range<usize>,
            action_columns: Option<std::ops::Range<usize>>,
        ) {
            // Input contract columns are outside the state digest and snapshot.
            self.fields.no_state_digest_columns = Some(columns);
            self.fields.no_action_digest_columns = action_columns;
        }

        pub(super) fn set_london_keep_offset_dims_v1(
            &mut self,
            offset: Option<crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1>,
        ) {
            // `london_keep_offset` is outside the state digest and snapshot.
            self.fields.london_keep_offset = offset;
        }

        /// Takes the London keep offset out, leaving none set.
        pub(super) fn take_london_keep_offset_dims_v1(
            &mut self,
        ) -> Option<crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1>
        {
            // `london_keep_offset` is outside the state digest and snapshot.
            self.fields.london_keep_offset.take()
        }

        #[cfg(test)]
        pub(super) fn set_dirty_worker_mxcsr_dims_for_test_v1(&mut self, dirty: bool) {
            self.fields.dirty_worker_mxcsr_for_test = dirty;
        }

        pub(super) fn cached_state_sha256_dims_v1(&self) -> Option<[u8; 32]> {
            self.cached_state_sha256.get_v1().copied()
        }

        pub(super) fn get_or_init_state_sha256_dims_v1(
            &self,
            f: impl FnOnce() -> [u8; 32],
        ) -> [u8; 32] {
            *self.cached_state_sha256.get_or_init_v1(f)
        }

        /// Clears any memoized `state_sha256` so the next query hashes cold.
        #[cfg(any(test, feature = "checkpoint-codec-bench-v1"))]
        pub(crate) fn clear_cached_state_sha256_v1(&mut self) {
            self.cached_state_sha256.clear_v1();
        }

        /// Records an already-verified `state_sha256` on a newly restored
        /// valid state so immediate readback queries reuse it without
        /// re-hashing the unchanged tensors.
        pub(crate) fn record_verified_state_sha256_v1(&mut self, digest: [u8; 32]) {
            debug_assert_eq!(
                self.validate_state_dims_v1()
                    .map(|()| super::compute_live_train_state_sha256_dims_v1(self)),
                Ok(digest),
            );
            self.cached_state_sha256.set_verified_v1(digest);
        }

        #[cfg(test)]
        pub(super) fn with_fields_mut_for_test_v1(
            &mut self,
            mutate: impl FnOnce(&mut LiveTrainStateFieldsV1<D>),
        ) {
            self.cached_state_sha256.clear_v1();
            mutate(&mut self.fields);
        }
    }
}

use live_train_state_v1::LiveTrainStateFieldsV1;
pub(crate) use live_train_state_v1::NativePolicyValueTrainStateDimsV1;

/// Which threads of a train step verify the pinned MXCSR state
/// (`deterministic_math_v1`): none for an ordinary state, or the
/// coordinating thread and every spawned worker under the no-state-digest
/// contract, whose zeroed and removed columns agree only in that state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ThreadMxcsrCheckV1 {
    Off,
    Verify,
    /// Test-only: a spawned worker sets its own flush-to-zero bit first.
    #[cfg(test)]
    DirtyWorkersForTest,
}

impl ThreadMxcsrCheckV1 {
    /// Verifies the calling thread; never repairs it.
    pub(crate) fn verify_v1(self) -> Result<(), NativePolicyTrainErrorV1> {
        if self == Self::Off {
            return Ok(());
        }
        crate::deterministic_math_v1::verify_pinned_mxcsr_state_v1().map_err(|error| {
            NativePolicyTrainErrorV1::MxcsrPinnedState {
                observed: error.observed_v1(),
            }
        })
    }

    /// [`Self::verify_v1`] on entry to a spawned worker thread.
    pub(crate) fn verify_worker_v1(self) -> Result<(), NativePolicyTrainErrorV1> {
        #[cfg(all(test, target_arch = "x86_64"))]
        if self == Self::DirtyWorkersForTest {
            // The worker exits after its job, so the dirty register dies
            // with it.
            crate::deterministic_math_v1::write_mxcsr_v1(
                crate::deterministic_math_v1::read_mxcsr_v1() | (1 << 15),
            );
        }
        self.verify_v1()
    }
}

/// Whether every value of the `columns` of a `[rows, width]` matrix is +0.0
/// (bits 0; -0.0 fails).
pub(crate) fn columns_are_positive_zero_v1(
    values: &[f32],
    width: usize,
    columns: std::ops::Range<usize>,
) -> bool {
    width != 0
        && columns.end <= width
        && values.len().is_multiple_of(width)
        && values.chunks_exact(width).all(|row| {
            row[columns.clone()]
                .iter()
                .all(|value| value.to_bits() == 0)
        })
}

/// The no-state-digest invariants of one state: the `columns` of
/// `state_encoder.0.weight` and of both of its moments are +0.0 (bits 0),
/// and the state encoder bias holds no -0.0, whose first-layer sums the
/// zeroed columns would turn into +0.0 where removed ones would not.
fn check_no_state_digest_state_v1(
    columns: &std::ops::Range<usize>,
    parameters: &[NativeNamedParameterV1],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
) -> Result<(), NativePolicyTrainErrorV1> {
    check_no_state_digest_state_dims_v1::<Net8DimsV1>(
        columns,
        None,
        parameters,
        first_moments,
        second_moments,
    )
}

/// [`check_no_state_digest_state_v1`] at the dims `D`, optionally checking
/// action-digest columns of `action_encoder.0.weight` (`no-digests-v1`).
fn check_no_state_digest_state_dims_v1<D: NetDimsV1>(
    columns: &std::ops::Range<usize>,
    action_columns: Option<&std::ops::Range<usize>>,
    parameters: &[NativeNamedParameterV1],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
) -> Result<(), NativePolicyTrainErrorV1> {
    let (Some(weight), Some(bias)) = (
        parameters.get(STATE_FIRST_WEIGHT),
        parameters.get(STATE_FIRST_BIAS),
    ) else {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    };
    if weight.name != EXPECTED_PARAMETER_NAMES[STATE_FIRST_WEIGHT]
        || bias.name != EXPECTED_PARAMETER_NAMES[STATE_FIRST_BIAS]
    {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let clear = |values: Option<&Vec<f32>>, width: usize, range: &std::ops::Range<usize>| {
        values.is_some_and(|values| columns_are_positive_zero_v1(values, width, range.clone()))
    };
    let state_code =
        if !columns_are_positive_zero_v1(&weight.values, D::STATE_ENCODER_INPUT, columns.clone()) {
            Some("no-state-digest-weight-column-not-positive-zero")
        } else if !clear(
            first_moments.get(STATE_FIRST_WEIGHT),
            D::STATE_ENCODER_INPUT,
            columns,
        ) {
            Some("no-state-digest-first-moment-column-not-positive-zero")
        } else if !clear(
            second_moments.get(STATE_FIRST_WEIGHT),
            D::STATE_ENCODER_INPUT,
            columns,
        ) {
            Some("no-state-digest-second-moment-column-not-positive-zero")
        } else if bias
            .values
            .iter()
            .any(|value| value.to_bits() == 0x8000_0000)
        {
            Some("no-state-digest-negative-zero-state-encoder-bias")
        } else {
            None
        };
    if let Some(code) = state_code {
        return Err(NativePolicyTrainErrorV1::NoStateDigestInvariant { code });
    }
    if let Some(action_cols) = action_columns {
        let (Some(a_weight), Some(a_bias)) = (
            parameters.get(ACTION_FIRST_WEIGHT),
            parameters.get(ACTION_FIRST_BIAS),
        ) else {
            return Err(NativePolicyTrainErrorV1::ParameterManifest);
        };
        if a_weight.name != EXPECTED_PARAMETER_NAMES[ACTION_FIRST_WEIGHT]
            || a_bias.name != EXPECTED_PARAMETER_NAMES[ACTION_FIRST_BIAS]
        {
            return Err(NativePolicyTrainErrorV1::ParameterManifest);
        }
        let action_code = if !columns_are_positive_zero_v1(
            &a_weight.values,
            D::ACTION_ENCODER_INPUT,
            action_cols.clone(),
        ) {
            Some("no-digests-action-weight-column-not-positive-zero")
        } else if !clear(
            first_moments.get(ACTION_FIRST_WEIGHT),
            D::ACTION_ENCODER_INPUT,
            action_cols,
        ) {
            Some("no-digests-action-first-moment-column-not-positive-zero")
        } else if !clear(
            second_moments.get(ACTION_FIRST_WEIGHT),
            D::ACTION_ENCODER_INPUT,
            action_cols,
        ) {
            Some("no-digests-action-second-moment-column-not-positive-zero")
        } else if a_bias
            .values
            .iter()
            .any(|value| value.to_bits() == 0x8000_0000)
        {
            Some("no-digests-negative-zero-action-encoder-bias")
        } else {
            None
        };
        if let Some(code) = action_code {
            return Err(NativePolicyTrainErrorV1::NoStateDigestInvariant { code });
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum BackwardExecutionV1 {
    Sequential,
    FixedPartitions { worker_limit: usize },
}

/// The state methods every architecture shares; the narrow names below are
/// these at `Net8DimsV1`.
impl<D: NetDimsV1> NativePolicyValueTrainStateDimsV1<D> {
    pub(crate) fn new_dims_v1(model: D::Net) -> Result<Self, NativePolicyTrainErrorV1> {
        let parameters = model.parameter_snapshot_v1();
        validate_parameter_manifest_dims_v1::<D>(&parameters)?;
        let scorer_bias_anchor_bits = parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        let first_moments = parameters
            .iter()
            .map(|parameter| vec![0.0; parameter.values.len()])
            .collect();
        let second_moments = parameters
            .iter()
            .map(|parameter| vec![0.0; parameter.values.len()])
            .collect();
        let state = Self::from_fields_v1(LiveTrainStateFieldsV1 {
            model,
            adam_step: 0,
            first_moments,
            second_moments,
            scorer_bias_anchor_bits,
            training_math: TrainingMathV1::PlatformLibm,
            no_state_digest_columns: None,
            london_keep_offset: None,
            no_action_digest_columns: None,
            #[cfg(test)]
            dirty_worker_mxcsr_for_test: false,
        });
        state.validate_state_dims_v1()?;
        Ok(state)
    }

    pub(crate) fn from_snapshot_dims_v1(
        model: D::Net,
        snapshot: &NativePolicyValueTrainSnapshotV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        let template_parameters = model.parameter_snapshot_v1();
        validate_parameter_manifest_dims_v1::<D>(&template_parameters)?;
        let scorer_bias_anchor_bits = template_parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        validate_owned_train_snapshot_dims_v1::<D>(snapshot, Some(scorer_bias_anchor_bits))?;

        let mut candidate_model = model;
        candidate_model.replace_parameter_snapshot_v1(&snapshot.parameters)?;
        let candidate = Self::from_fields_v1(LiveTrainStateFieldsV1 {
            model: candidate_model,
            adam_step: snapshot.adam_step,
            first_moments: snapshot
                .first_moments
                .iter()
                .map(|parameter| parameter.values.clone())
                .collect(),
            second_moments: snapshot
                .second_moments
                .iter()
                .map(|parameter| parameter.values.clone())
                .collect(),
            scorer_bias_anchor_bits,
            training_math: TrainingMathV1::PlatformLibm,
            no_state_digest_columns: None,
            london_keep_offset: None,
            no_action_digest_columns: None,
            #[cfg(test)]
            dirty_worker_mxcsr_for_test: false,
        });
        candidate.validate_state_dims_v1()?;
        Ok(candidate)
    }

    pub(crate) fn model_dims_v1(&self) -> &D::Net {
        &self.model
    }

    /// Sets (or clears) the London keep offset of the next GAE step. Only the
    /// CPU GAE loss reads it; every other loss refuses a set offset.
    pub(crate) fn set_london_keep_offset_v1(
        &mut self,
        offset: Option<crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1>,
    ) {
        self.set_london_keep_offset_dims_v1(offset);
    }

    pub(crate) fn london_keep_offset_v1(
        &self,
    ) -> Option<crate::expanded_deck_training_v1::london_keep_offset_v1::OffsetVectorV1> {
        self.london_keep_offset
    }

    /// Refuses a learner path that is not the plain CPU GAE step while a London
    /// keep offset is set, and clears the setting either way: the offset lives
    /// for one plain GAE step only (`london_keep_offset_v1`).
    pub(crate) fn require_no_london_keep_offset_v1(
        &mut self,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        if self.take_london_keep_offset_dims_v1().is_some() {
            Err(NativePolicyTrainErrorV1::LondonKeepOffset {
                code: "london-keep-offset-requires-plain-gae",
            })
        } else {
            Ok(())
        }
    }

    pub(crate) fn adam_step_dims_v1(&self) -> u64 {
        self.adam_step
    }

    pub(crate) fn scorer_bias_anchor_f32_bits_dims_v1(&self) -> u32 {
        self.scorer_bias_anchor_bits
    }

    pub(crate) fn training_math_dims_v1(&self) -> TrainingMathV1 {
        self.training_math
    }

    /// Only net-8 trains under the no-state-digest / no-digests contract
    /// (design section 2.1); any other architecture refuses it unchanged.
    pub(crate) fn install_no_state_digest_dims_v1(
        &mut self,
        columns: std::ops::Range<usize>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.install_input_contract_dims_v1(columns, None)
    }

    pub(crate) fn install_no_digests_dims_v1(
        &mut self,
        state_columns: std::ops::Range<usize>,
        action_columns: std::ops::Range<usize>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.install_input_contract_dims_v1(state_columns, Some(action_columns))
    }

    fn install_input_contract_dims_v1(
        &mut self,
        columns: std::ops::Range<usize>,
        action_columns: Option<std::ops::Range<usize>>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        refuse_for_architecture_v1::<D>("no-state-digest install")?;
        if self.no_state_digest_columns.is_some() {
            return Err(NativePolicyTrainErrorV1::NoStateDigestInvariant {
                code: "no-state-digest-contract-already-installed",
            });
        }
        if columns.is_empty() || columns.end > D::STATE_ENCODER_INPUT {
            return Err(NativePolicyTrainErrorV1::NoStateDigestInvariant {
                code: "no-state-digest-columns-out-of-range",
            });
        }
        if let Some(ref action_cols) = action_columns {
            if action_cols.is_empty() || action_cols.end > ACTION_FEATURE_DIM_V1 {
                return Err(NativePolicyTrainErrorV1::NoStateDigestInvariant {
                    code: "no-digests-action-columns-out-of-range",
                });
            }
        }
        let parameters = self.model.parameter_snapshot_v1();
        check_no_state_digest_state_dims_v1::<D>(
            &columns,
            action_columns.as_ref(),
            &parameters,
            &self.first_moments,
            &self.second_moments,
        )?;
        self.set_no_state_digest_columns_dims_v1(columns, action_columns);
        Ok(())
    }

    pub(crate) fn thread_mxcsr_check_dims_v1(&self) -> ThreadMxcsrCheckV1 {
        #[cfg(test)]
        if self.dirty_worker_mxcsr_for_test {
            return ThreadMxcsrCheckV1::DirtyWorkersForTest;
        }
        if self.no_state_digest_columns.is_some() {
            ThreadMxcsrCheckV1::Verify
        } else {
            ThreadMxcsrCheckV1::Off
        }
    }

    fn check_no_state_digest_candidate_dims_v1(
        &self,
        parameters: &[NativeNamedParameterV1],
        first_moments: &[Vec<f32>],
        second_moments: &[Vec<f32>],
    ) -> Result<(), NativePolicyTrainErrorV1> {
        match &self.no_state_digest_columns {
            None => Ok(()),
            Some(columns) => check_no_state_digest_state_dims_v1::<D>(
                columns,
                self.no_action_digest_columns.as_ref(),
                parameters,
                first_moments,
                second_moments,
            ),
        }
    }

    pub(crate) fn snapshot_dims_v1(
        &self,
    ) -> Result<NativePolicyValueTrainSnapshotV1, NativePolicyTrainErrorV1> {
        #[cfg(test)]
        TRAIN_STATE_SNAPSHOT_CALL_COUNT_V1.with(|count| count.set(count.get() + 1));
        self.validate_state_dims_v1()?;
        let parameters = self.model.parameter_snapshot_v1();
        Ok(NativePolicyValueTrainSnapshotV1 {
            adam_step: self.adam_step,
            scorer_bias_anchor_bits: self.scorer_bias_anchor_bits,
            first_moments: named_state_snapshot(&parameters, &self.first_moments),
            second_moments: named_state_snapshot(&parameters, &self.second_moments),
            parameters,
        })
    }

    /// [`Self::snapshot_dims_v1`] without the copy: the same validation, then
    /// the same tensors in the same order, borrowed from the live state.
    pub(crate) fn tensors_dims_v1(&self) -> Result<TrainTensorsV1<'_>, NativePolicyTrainErrorV1> {
        self.validate_state_dims_v1()?;
        let mut parameters = Vec::with_capacity(self.first_moments.len());
        self.model.visit_parameters_v1(|name, shape, values| {
            parameters.push(NativeNamedTensorRefV1 {
                name,
                shape: shape.to_vec(),
                values,
            });
        });
        Ok(TrainTensorsV1 {
            adam_step: self.adam_step,
            scorer_bias_anchor_bits: self.scorer_bias_anchor_bits,
            first_moments: named_state_tensors_v1(&parameters, &self.first_moments),
            second_moments: named_state_tensors_v1(&parameters, &self.second_moments),
            parameters,
        })
    }

    pub(crate) fn state_sha256_dims_v1(&self) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
        if let Some(digest) = self.cached_state_sha256_dims_v1() {
            return Ok(digest);
        }
        self.validate_state_dims_v1()?;
        Ok(self.get_or_init_state_sha256_dims_v1(|| {
            #[cfg(test)]
            LIVE_STATE_HASH_COMPUTE_COUNT_V1.with(|count| count.set(count.get() + 1));
            compute_live_train_state_sha256_dims_v1(self)
        }))
    }

    pub(crate) fn replace_snapshot_dims_v1(
        &mut self,
        snapshot: &NativePolicyValueTrainSnapshotV1,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.validate_state_dims_v1()?;
        let mut candidate = Self::from_snapshot_dims_v1(self.model.clone(), snapshot)?;
        candidate.set_training_math_dims_v1(self.training_math);
        if let Some(columns) = &self.no_state_digest_columns {
            candidate.install_input_contract_dims_v1(
                columns.clone(),
                self.no_action_digest_columns.clone(),
            )?;
        }
        #[cfg(test)]
        {
            candidate.set_dirty_worker_mxcsr_dims_for_test_v1(self.dirty_worker_mxcsr_for_test);
        }
        *self = candidate;
        Ok(())
    }

    pub(crate) fn validate_state_dims_v1(&self) -> Result<(), NativePolicyTrainErrorV1> {
        i32::try_from(self.adam_step)
            .map(|_| ())
            .map_err(|_| NativePolicyTrainErrorV1::AdamStepOverflow)?;
        self.model
            .validate_parameters_v1()
            .map_err(|_| NativePolicyTrainErrorV1::ParameterManifest)?;

        let mut parameter_manifest_invalid = false;
        let mut parameter_tensor_count = 0usize;
        let mut parameter_element_count = 0usize;
        let mut scorer_bias_anchor_bits = None;
        let variant =
            NetVariantV1::of_architecture_v1(self.model.config_v1().model_architecture_version);
        let layout = parameter_layout_dims_v1::<D>(variant);
        self.model.visit_parameters_v1(|name, shape, values| {
            let ordinal = parameter_tensor_count;
            parameter_tensor_count += 1;
            parameter_element_count = parameter_element_count.saturating_add(values.len());
            let Some((expected_name, expected_shape)) = layout.get(ordinal) else {
                parameter_manifest_invalid = true;
                return;
            };
            if name != *expected_name
                || shape != *expected_shape
                || expected_shape.iter().product::<usize>() != values.len()
                || !all_finite_v1(values)
                || (ordinal == CARD_EMBEDDING
                    && values[..D::CARD_EMBEDDING]
                        .iter()
                        .any(|value| value.to_bits() != 0))
            {
                parameter_manifest_invalid = true;
            }
            if ordinal == SCORER_SECOND_BIAS {
                scorer_bias_anchor_bits = values.first().map(|value| value.to_bits());
            }
        });
        if parameter_manifest_invalid
            || parameter_tensor_count != layout.len()
            || parameter_element_count != parameter_count_dims_v1::<D>(variant)
        {
            return Err(NativePolicyTrainErrorV1::ParameterManifest);
        }

        if self.first_moments.len() != layout.len() || self.second_moments.len() != layout.len() {
            return Err(NativePolicyTrainErrorV1::OptimizerState);
        }
        let mut optimizer_state_invalid = false;
        let mut ordinal = 0usize;
        self.model.visit_parameters_v1(|_, _, values| {
            let first = &self.first_moments[ordinal];
            let second = &self.second_moments[ordinal];
            if first.len() != values.len()
                || second.len() != values.len()
                || !all_finite_v1(first)
                || !all_finite_and_not_negative_v1(second)
                || (ordinal == CARD_EMBEDDING
                    && (first[..D::CARD_EMBEDDING]
                        .iter()
                        .any(|value| value.to_bits() != 0)
                        || second[..D::CARD_EMBEDDING]
                            .iter()
                            .any(|value| value.to_bits() != 0)))
                || (ordinal == SCORER_SECOND_BIAS
                    && (first[0].to_bits() != 0 || second[0].to_bits() != 0))
            {
                optimizer_state_invalid = true;
            }
            ordinal += 1;
        });
        if optimizer_state_invalid {
            return Err(NativePolicyTrainErrorV1::OptimizerState);
        }
        if scorer_bias_anchor_bits != Some(self.scorer_bias_anchor_bits) {
            return Err(NativePolicyTrainErrorV1::GaugeAnchor);
        }
        Ok(())
    }
}

/// The wide state's names (the former wide sibling's interface), all at the
/// generic methods above. Wide trains under the platform libm only and with
/// no input contract (design section 2.1); the constructors set both.
impl NativePolicyValueTrainStateWideV1 {
    pub(crate) fn new_wide_v1(
        model: NativePolicyValueNetWideV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::new_dims_v1(model)
    }

    /// Reconstructs a complete wide train state against a caller-provided
    /// model template, as [`NativePolicyValueTrainStateV1::from_snapshot_v1`].
    pub(crate) fn from_snapshot_wide_v1(
        model: NativePolicyValueNetWideV1,
        snapshot: &NativePolicyValueTrainSnapshotV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::from_snapshot_dims_v1(model, snapshot)
    }

    pub(crate) fn model_v1(&self) -> &NativePolicyValueNetWideV1 {
        self.model_dims_v1()
    }

    pub(crate) fn adam_step_v1(&self) -> u64 {
        self.adam_step_dims_v1()
    }

    pub(crate) fn scorer_bias_anchor_f32_bits_v1(&self) -> u32 {
        self.scorer_bias_anchor_f32_bits_dims_v1()
    }

    pub(crate) fn snapshot_v1(
        &self,
    ) -> Result<NativePolicyValueTrainSnapshotV1, NativePolicyTrainErrorV1> {
        self.snapshot_dims_v1()
    }

    pub(crate) fn state_sha256_v1(&self) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
        self.state_sha256_dims_v1()
    }

    pub(crate) fn validate_state_v1(&self) -> Result<(), NativePolicyTrainErrorV1> {
        self.validate_state_dims_v1()
    }
}

impl NativePolicyValueTrainStateV1 {
    pub(crate) fn new_v1(model: NativePolicyValueNetV1) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::new_dims_v1(model)
    }

    /// Reconstructs a complete train state against a caller-provided model
    /// template. The template supplies the frozen model contract and gauge
    /// anchor; all snapshot data is validated before a candidate is returned.
    pub(crate) fn from_snapshot_v1(
        model: NativePolicyValueNetV1,
        snapshot: &NativePolicyValueTrainSnapshotV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::from_snapshot_dims_v1(model, snapshot)
    }

    /// [`Self::from_snapshot_v1`] of the snapshot `tensors` borrow, without
    /// one: the same validation in the same order, with the same refusals,
    /// and each value written once, straight into the model's or the
    /// moments' storage. The template's own tensors are read in place, so
    /// neither the template nor the tensors are copied first. For the same
    /// tensors it builds the snapshot path's state, with the same
    /// `state_sha256_v1()`. The borrow ends when it returns.
    pub(crate) fn from_tensors_v1(
        model: NativePolicyValueNetV1,
        tensors: &TrainTensorsV1<'_>,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        let scorer_bias_anchor_bits = {
            let mut template = Vec::new();
            model.visit_parameters_v1(|name, shape, values| {
                template.push(NativeNamedTensorRefV1 {
                    name,
                    shape: shape.to_vec(),
                    values,
                });
            });
            validate_parameter_manifest_dims_v1::<Net8DimsV1>(&template)?;
            template[SCORER_SECOND_BIAS].values[0].to_bits()
        };
        validate_train_tensors_dims_v1::<Net8DimsV1>(
            tensors.adam_step,
            tensors.scorer_bias_anchor_bits,
            tensors.sections_v1(),
            Some(scorer_bias_anchor_bits),
        )?;

        let candidate_model = model.with_parameters_v1(&tensors.parameters)?;
        let moments = |section: &[NativeNamedTensorRefV1<'_>]| {
            section
                .iter()
                .map(|tensor| tensor.values.to_vec())
                .collect()
        };
        let candidate = Self::from_fields_v1(LiveTrainStateFieldsV1 {
            model: candidate_model,
            adam_step: tensors.adam_step,
            first_moments: moments(&tensors.first_moments),
            second_moments: moments(&tensors.second_moments),
            scorer_bias_anchor_bits,
            training_math: TrainingMathV1::PlatformLibm,
            no_state_digest_columns: None,
            london_keep_offset: None,
            no_action_digest_columns: None,
            #[cfg(test)]
            dirty_worker_mxcsr_for_test: false,
        });
        candidate.validate_state_dims_v1()?;
        Ok(candidate)
    }

    pub(crate) fn model_v1(&self) -> &NativePolicyValueNetV1 {
        self.model_dims_v1()
    }

    pub(crate) fn adam_step_v1(&self) -> u64 {
        self.adam_step_dims_v1()
    }

    pub(crate) fn scorer_bias_anchor_f32_bits_v1(&self) -> u32 {
        self.scorer_bias_anchor_f32_bits_dims_v1()
    }

    pub(crate) fn training_math_v1(&self) -> TrainingMathV1 {
        self.training_math_dims_v1()
    }

    /// Train with `math` from now on. A new or restored state trains with
    /// the platform's libm until its owner records otherwise.
    pub(crate) fn set_training_math_v1(&mut self, math: TrainingMathV1) {
        self.set_training_math_dims_v1(math);
    }

    /// Refuses a learner path the portable math does not cover.
    pub(crate) fn require_platform_math_v1(
        &self,
        path: &'static str,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        if self.training_math.is_platform_libm() {
            Ok(())
        } else {
            Err(NativePolicyTrainErrorV1::PortableMathUnsupported { path })
        }
    }

    /// Trains under the no-state-digest input contract from now on: the
    /// state-digest `columns` of `state_encoder.0.weight` stay +0.0 in the
    /// parameters and both moments. The live state must already hold them
    /// there, and its state encoder bias no -0.0; nothing is zeroed here.
    pub(crate) fn install_no_state_digest_v1(
        &mut self,
        columns: std::ops::Range<usize>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.install_no_state_digest_dims_v1(columns)
    }

    /// Trains under `no-digests-v1`: keeps both state-digest columns of
    /// `state_encoder.0.weight` and action-digest columns of
    /// `action_encoder.0.weight` at +0.0 across weights and Adam moments.
    pub(crate) fn install_no_digests_v1(
        &mut self,
        state_columns: std::ops::Range<usize>,
        action_columns: std::ops::Range<usize>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.install_no_digests_dims_v1(state_columns, action_columns)
    }

    /// The installed contract's state-digest columns, if any.
    pub(crate) fn no_state_digest_columns_v1(&self) -> Option<std::ops::Range<usize>> {
        self.no_state_digest_columns.clone()
    }

    /// The installed contract's action-digest columns, if any (`no-digests-v1`).
    pub(crate) fn no_action_digest_columns_v1(&self) -> Option<std::ops::Range<usize>> {
        self.no_action_digest_columns.clone()
    }

    /// Refuses a learner path the no-state-digest contract does not cover.
    pub(crate) fn require_no_input_contract_v1(
        &self,
        path: &'static str,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        if self.no_state_digest_columns.is_none() {
            Ok(())
        } else {
            Err(NativePolicyTrainErrorV1::NoStateDigestUnsupported { path })
        }
    }

    /// Which threads of this state's train steps verify the pinned MXCSR.
    pub(crate) fn thread_mxcsr_check_v1(&self) -> ThreadMxcsrCheckV1 {
        self.thread_mxcsr_check_dims_v1()
    }

    /// Test-only: every worker of this state's later train steps dirties its
    /// own MXCSR before verifying it.
    #[cfg(test)]
    pub(crate) fn dirty_worker_mxcsr_for_test_v1(&mut self) {
        self.set_dirty_worker_mxcsr_dims_for_test_v1(true);
    }

    /// The candidate of a step about to commit must keep the contract's
    /// invariants; a refusal leaves the live state unchanged.
    fn check_no_state_digest_candidate_v1(
        &self,
        parameters: &[NativeNamedParameterV1],
        first_moments: &[Vec<f32>],
        second_moments: &[Vec<f32>],
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.check_no_state_digest_candidate_dims_v1(parameters, first_moments, second_moments)
    }

    /// The `f32` values a clone of this state copies: its model's
    /// (`NativePolicyValueNetV1::owned_f32_len_v1`) and both Adam moments
    /// (`loaded_source_profile_v1`).
    pub(crate) fn owned_f32_len_v1(&self) -> usize {
        self.model.owned_f32_len_v1()
            + self
                .first_moments
                .iter()
                .chain(&self.second_moments)
                .map(Vec::len)
                .sum::<usize>()
    }

    pub(crate) fn first_moment_snapshot_v1(&self) -> Vec<NativeNamedParameterV1> {
        named_state_snapshot(&self.model.parameter_snapshot_v1(), &self.first_moments)
    }

    pub(crate) fn second_moment_snapshot_v1(&self) -> Vec<NativeNamedParameterV1> {
        named_state_snapshot(&self.model.parameter_snapshot_v1(), &self.second_moments)
    }

    #[cfg(test)]
    pub(crate) fn mutate_optimizer_moment_for_preclone_test_v2(&mut self) {
        self.with_fields_mut_for_test_v1(|fields| {
            let value = &mut fields.first_moments[VALUE_SECOND_BIAS][0];
            *value = different_finite_value_for_test_v1(*value);
        });
        assert!(self.validate_state_v1().is_ok());
    }

    #[cfg(test)]
    pub(crate) fn mutate_model_parameter_for_preclone_test_v2(&mut self) {
        self.with_fields_mut_for_test_v1(|fields| {
            let mut parameters = fields.model.parameter_snapshot_v1();
            let value = &mut parameters[VALUE_SECOND_BIAS].values[0];
            *value = different_finite_value_for_test_v1(*value);
            fields
                .model
                .replace_parameter_snapshot_v1(&parameters)
                .expect("test-only model mutation must preserve the manifest");
        });
        assert!(self.validate_state_v1().is_ok());
    }

    #[cfg(test)]
    pub(crate) fn mutate_scorer_anchor_for_preclone_test_v2(&mut self) {
        self.with_fields_mut_for_test_v1(|fields| {
            let mut parameters = fields.model.parameter_snapshot_v1();
            let value = &mut parameters[SCORER_SECOND_BIAS].values[0];
            *value = different_finite_value_for_test_v1(*value);
            fields.scorer_bias_anchor_bits = value.to_bits();
            fields
                .model
                .replace_parameter_snapshot_v1(&parameters)
                .expect("test-only anchor mutation must preserve the manifest");
        });
        assert!(self.validate_state_v1().is_ok());
    }

    /// Returns a complete owned snapshot only after validating the live state.
    pub(crate) fn snapshot_v1(
        &self,
    ) -> Result<NativePolicyValueTrainSnapshotV1, NativePolicyTrainErrorV1> {
        self.snapshot_dims_v1()
    }

    /// The snapshot's tensors borrowed from the live state, after the same
    /// validation (`tensors_dims_v1`).
    pub(crate) fn tensors_v1(&self) -> Result<TrainTensorsV1<'_>, NativePolicyTrainErrorV1> {
        self.tensors_dims_v1()
    }

    /// Domain-separated digest of every ordered parameter and moment bit plus
    /// the Adam step. Invalid live state never receives a digest.
    pub(crate) fn state_sha256_v1(&self) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
        self.state_sha256_dims_v1()
    }

    /// Atomically replaces model parameters, moments, and Adam step. The
    /// existing state's separately remembered gauge anchor is authoritative.
    pub(crate) fn replace_snapshot_v1(
        &mut self,
        snapshot: &NativePolicyValueTrainSnapshotV1,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.replace_snapshot_dims_v1(snapshot)
    }

    pub(crate) fn validate_state_v1(&self) -> Result<(), NativePolicyTrainErrorV1> {
        self.validate_state_dims_v1()
    }

    pub(crate) fn train_step_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_dims_v1(groups, value_coefficient, learning_rate)
    }

    pub(crate) fn train_step_feature_transfer_v3(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_feature_transfer_v3_dims_v1(groups, value_coefficient, learning_rate)
    }

    pub(crate) fn train_step_feature_transfer_v4(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_feature_transfer_v4_dims_v1(groups, value_coefficient, learning_rate)
    }

    pub(crate) fn train_step_feature_transfer_v4_fixed_partition_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        backward_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_feature_transfer_v4_fixed_partition_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            backward_worker_limit,
        )
    }

    /// Host-only validation for the explicit V3 CUDA successor. This must
    /// finish before creating a device or inspecting the resident GPU cache.
    #[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
    pub(crate) fn validate_cuda_feature_transfer_update_v3(
        &self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        // CUDA's driver device ordinal is signed 32-bit. Never allow a
        // narrowing cast to turn an explicit request into another device.
        if i32::try_from(device_ordinal).is_err() {
            return Err(NativePolicyTrainErrorV1::CudaBackend {
                code: "cuda-v3-device-ordinal-out-of-range",
            });
        }
        if groups.is_empty() {
            return Err(NativePolicyTrainErrorV1::EmptyBatch);
        }
        if !value_coefficient.is_finite() || value_coefficient <= 0.0 {
            return Err(NativePolicyTrainErrorV1::InvalidValueCoefficient);
        }
        if !learning_rate.is_finite() || learning_rate <= 0.0 {
            return Err(NativePolicyTrainErrorV1::InvalidLearningRate);
        }
        self.validate_state_v1()?;
        self.adam_step
            .checked_add(1)
            .ok_or(NativePolicyTrainErrorV1::AdamStepOverflow)?;
        exact_group_count_f32(groups.len())?;
        let input_config = self.model.feature_transfer_config_v3();
        for (group_index, group) in groups.iter().enumerate() {
            if group.substeps.is_empty() {
                return Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index });
            }
            physical_substep_count_u32_v1(group_index, group.substeps.len())?;
            if !matches!(group.terminal_return, -1..=1) {
                return Err(NativePolicyTrainErrorV1::InvalidTerminalReturn {
                    group_index,
                    value: group.terminal_return,
                });
            }
            if group.baseline_bits != 0 {
                return Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index });
            }
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                let NativePolicyForwardInputV1::Encoded(encoded) = &substep.forward else {
                    return Err(
                        NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                            group_index,
                            substep_index,
                        },
                    );
                };
                let counts = encoded.validate(input_config)?;
                if substep.expected_raw_action_logit_bits.len() != counts.action_count {
                    return Err(NativePolicyTrainErrorV1::ExpectedLogitCountMismatch {
                        group_index,
                        substep_index,
                        expected: counts.action_count,
                        actual: substep.expected_raw_action_logit_bits.len(),
                    });
                }
                if substep.selected_action_index >= counts.action_count {
                    return Err(NativePolicyTrainErrorV1::SelectedActionOutOfRange {
                        group_index,
                        substep_index,
                        selected: substep.selected_action_index,
                        action_count: counts.action_count,
                    });
                }
                for (index, bits) in substep.expected_raw_action_logit_bits.iter().enumerate() {
                    finite_scalar("V3 CUDA transported logit", index, f32::from_bits(*bits))?;
                }
                finite_scalar(
                    "V3 CUDA transported value",
                    substep_index,
                    f32::from_bits(substep.expected_value_bits),
                )?;
            }
        }
        Ok(())
    }

    /// V4 sibling of `validate_cuda_feature_transfer_update_v3`, for the
    /// fresh-lineage successor contract. Identical shape and ordering;
    /// only the input-config identity (`feature_transfer_config_v4` in
    /// place of `_v3`) differs, so a V3-encoded view is rejected here just
    /// as a V4-encoded view is rejected by the V3 validator.
    #[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
    pub(crate) fn validate_cuda_feature_transfer_update_v4(
        &self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        self.validate_cuda_feature_transfer_coefficients_v4(
            groups,
            value_coefficient,
            learning_rate,
            device_ordinal,
            false,
        )
    }

    #[cfg(any(test, feature = "experimental-burn-net8-packed-cuda-v1"))]
    pub(crate) fn validate_cuda_feature_transfer_coefficients_v4(
        &self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
        imitation: bool,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        // CUDA's driver device ordinal is signed 32-bit. Never allow a
        // narrowing cast to turn an explicit request into another device.
        if i32::try_from(device_ordinal).is_err() {
            return Err(NativePolicyTrainErrorV1::CudaBackend {
                code: "cuda-v4-device-ordinal-out-of-range",
            });
        }
        if groups.is_empty() {
            return Err(NativePolicyTrainErrorV1::EmptyBatch);
        }
        if !value_coefficient.is_finite()
            || (value_coefficient <= 0.0 && !(imitation && value_coefficient == 0.0))
        {
            return Err(NativePolicyTrainErrorV1::InvalidValueCoefficient);
        }
        if !learning_rate.is_finite() || learning_rate <= 0.0 {
            return Err(NativePolicyTrainErrorV1::InvalidLearningRate);
        }
        self.validate_state_v1()?;
        self.adam_step
            .checked_add(1)
            .ok_or(NativePolicyTrainErrorV1::AdamStepOverflow)?;
        exact_group_count_f32(groups.len())?;
        let input_config = self.model.feature_transfer_config_v4();
        for (group_index, group) in groups.iter().enumerate() {
            if group.substeps.is_empty() {
                return Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index });
            }
            physical_substep_count_u32_v1(group_index, group.substeps.len())?;
            if !matches!(group.terminal_return, -1..=1) {
                return Err(NativePolicyTrainErrorV1::InvalidTerminalReturn {
                    group_index,
                    value: group.terminal_return,
                });
            }
            if group.baseline_bits != 0 {
                return Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index });
            }
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                let NativePolicyForwardInputV1::Encoded(encoded) = &substep.forward else {
                    return Err(
                        NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                            group_index,
                            substep_index,
                        },
                    );
                };
                let counts = encoded.validate(input_config)?;
                if substep.expected_raw_action_logit_bits.len() != counts.action_count {
                    return Err(NativePolicyTrainErrorV1::ExpectedLogitCountMismatch {
                        group_index,
                        substep_index,
                        expected: counts.action_count,
                        actual: substep.expected_raw_action_logit_bits.len(),
                    });
                }
                if substep.selected_action_index >= counts.action_count {
                    return Err(NativePolicyTrainErrorV1::SelectedActionOutOfRange {
                        group_index,
                        substep_index,
                        selected: substep.selected_action_index,
                        action_count: counts.action_count,
                    });
                }
                for (index, bits) in substep.expected_raw_action_logit_bits.iter().enumerate() {
                    finite_scalar("V4 CUDA transported logit", index, f32::from_bits(*bits))?;
                }
                finite_scalar(
                    "V4 CUDA transported value",
                    substep_index,
                    f32::from_bits(substep.expected_value_bits),
                )?;
            }
        }
        Ok(())
    }

    /// One guarded current-feature CUDA update. The caller explicitly owns
    /// device placement and the successor backend receipt. CPU/V2 entry
    /// points and checkpoint feature identities are not reinterpreted.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    pub(crate) fn train_step_cuda_feature_transfer_v3(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.require_platform_math_v1("cuda")?;
        self.require_no_input_contract_v1("cuda")?;
        self.require_no_london_keep_offset_v1()?;
        crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_feature_transfer_v3(
            self,
            groups,
            value_coefficient,
            learning_rate,
            device_ordinal,
        )
    }

    /// V4 sibling of `train_step_cuda_feature_transfer_v3`. Validates the
    /// V4 identity (`validate_cuda_feature_transfer_update_v4`) and then
    /// shares the exact same device kernel path
    /// (`train_step_cuda_burn_dense_inner_v1`, via the bridge's
    /// `train_step_cuda_burn_dense_feature_transfer_v4`): the CUDA forward/
    /// backward arithmetic is dims-oblivious and never branches on
    /// generation, only the upstream identity/schema check does. Device
    /// placement uses the same mechanism as V3: the caller-supplied
    /// `device_ordinal` is the sole placement authority, with no implicit
    /// fallback and no default; see `ExpandedUpdateBackendV1::Cuda`.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    pub(crate) fn train_step_cuda_feature_transfer_v4(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.require_platform_math_v1("cuda")?;
        self.require_no_input_contract_v1("cuda")?;
        self.require_no_london_keep_offset_v1()?;
        crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_feature_transfer_v4(
            self,
            groups,
            value_coefficient,
            learning_rate,
            device_ordinal,
        )
    }

    /// V3 CUDA GAE update (`TRAINING-SIGNAL-DESIGN-001.md` section 2), the
    /// CUDA sibling of `train_step_gae_feature_transfer_v3`.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    pub(crate) fn train_step_cuda_gae_feature_transfer_v3(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.require_platform_math_v1("cuda")?;
        self.require_no_input_contract_v1("cuda")?;
        self.require_no_london_keep_offset_v1()?;
        crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_gae_feature_transfer_v3(
            self,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            device_ordinal,
        )
    }

    /// V4 sibling of `train_step_cuda_gae_feature_transfer_v3`.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    pub(crate) fn train_step_cuda_gae_feature_transfer_v4(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.require_platform_math_v1("cuda")?;
        self.require_no_input_contract_v1("cuda")?;
        self.require_no_london_keep_offset_v1()?;
        crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_gae_feature_transfer_v4(
            self,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            device_ordinal,
        )
    }

    /// Line (b) CUDA GAE update for either fresh-lineage generation: the
    /// auxiliary term on the device, its telemetry and envelope receipt.
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn train_step_cuda_gae_feature_transfer_line_b_v1(
        &mut self,
        generation: crate::sideboard_play_policy_v1::FreshLineageGenerationV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        device_ordinal: usize,
        line_b: &LineBAuxiliaryInputV1,
    ) -> Result<
        (
            NativePolicyTrainStepResultV1,
            crate::experimental_burn_net8_packed_v1::bridge::line_b_cuda::LineBCudaAuxiliaryV1,
        ),
        NativePolicyTrainErrorV1,
    > {
        self.require_platform_math_v1("cuda")?;
        self.require_no_input_contract_v1("cuda")?;
        self.require_no_london_keep_offset_v1()?;
        crate::experimental_burn_net8_packed_v1::bridge::train_step_cuda_burn_dense_gae_feature_transfer_line_b_v1(
            self,
            matches!(
                generation,
                crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V4
            ),
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            device_ordinal,
            line_b,
        )
    }

    pub(crate) fn train_step_with_recompute_workers_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
        )
    }

    pub(crate) fn train_step_with_recompute_workers_profiled_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_profiled_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            phase_recorder,
        )
    }

    pub(crate) fn train_step_with_fixed_partition_parallel_backward_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_fixed_partition_parallel_backward_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_worker_limit,
        )
    }

    pub(crate) fn train_step_with_fixed_partition_parallel_backward_profiled_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_worker_limit: usize,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_fixed_partition_parallel_backward_profiled_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_worker_limit,
            phase_recorder,
        )
    }

    fn train_step_with_recompute_workers_inner_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_execution: BackwardExecutionV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_inner_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_execution,
            phase_recorder,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn train_step_with_input_config_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_execution: BackwardExecutionV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
        input_config: NativePolicyValueModelConfigV1,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_input_config_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_execution,
            phase_recorder,
            input_config,
        )
    }
}

/// The terminal `terminal_reinforce_value/v3` CPU update at the dims `D`; the
/// narrow names above are these at `Net8DimsV1`.
impl<D: NetDimsV1> NativePolicyValueTrainStateDimsV1<D> {
    /// Applies one complete grouped loss/backward/Adam update.  Every input,
    /// gradient, moment, and candidate parameter is validated before the live
    /// model or optimizer state changes.
    pub(crate) fn train_step_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_dims_v1(groups, value_coefficient, learning_rate, 1)
    }

    /// Canonical CPU update under the explicit rich-V6 / flat-V3 input
    /// contract. Recomputes all captured output bits before backward and
    /// reuses the existing grouped loss and Adam arithmetic. A successor
    /// manifest, owned by the caller, must bind these inputs and parameters;
    /// this is neither admission to nor continuation of a legacy Store V2.
    pub(crate) fn train_step_feature_transfer_v3_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        for (group_index, group) in groups.iter().enumerate() {
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                if !matches!(substep.forward, NativePolicyForwardInputV1::Encoded(_)) {
                    return Err(
                        NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                            group_index,
                            substep_index,
                        },
                    );
                }
            }
        }
        let input_config = self.model.feature_transfer_config_v3();
        self.train_step_with_input_config_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            1,
            BackwardExecutionV1::Sequential,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
            input_config,
        )
    }

    /// V4 sibling of `train_step_feature_transfer_v3`, for the fresh-lineage
    /// (V7 observation-schema) successor contract. `NativePolicyPhysicalDecisionV1`
    /// carries an already-encoded, schema-tagged `NativeEncodedDecisionViewV1`
    /// regardless of generation, so the grouped loss/backward/Adam arithmetic
    /// (`train_step_with_input_config_v1`) is fully shared unchanged; only the
    /// input-config schema this validates every encoded view against differs.
    /// The CUDA successor is `train_step_cuda_feature_transfer_v4`, which
    /// validates the V4 identity and shares the same device kernel path as
    /// `train_step_cuda_feature_transfer_v3` (`train_step_cuda_burn_dense_inner_v1`
    /// is dims-oblivious and generation-agnostic; only the identity check
    /// upstream of it differs).
    pub(crate) fn train_step_feature_transfer_v4_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        for (group_index, group) in groups.iter().enumerate() {
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                if !matches!(substep.forward, NativePolicyForwardInputV1::Encoded(_)) {
                    return Err(
                        NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                            group_index,
                            substep_index,
                        },
                    );
                }
            }
        }
        let input_config = self.model.feature_transfer_config_v4();
        self.train_step_with_input_config_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            1,
            BackwardExecutionV1::Sequential,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
            input_config,
        )
    }

    /// Config-driven fixed-partition sibling of `train_step_feature_transfer_v4`,
    /// for the fresh-lineage `update_backward_execution=fixed_partition_4`
    /// option (`expanded_deck_training_v1::execute_update_v1`,
    /// `phase1_bo3_learning_v1::continuation::apply_prepared`'s weighted V4
    /// arm has its own sibling in `weighted_v3`). Validation, forward
    /// arithmetic and Adam are fully shared with `train_step_feature_transfer_v4`
    /// via `train_step_with_input_config_v1`; only `backward_execution` differs.
    /// There is no V3 sibling: callers must reject any non-sequential value for
    /// a V3-generation policy before reaching this function, so the V3/imported
    /// path never changes.
    pub(crate) fn train_step_feature_transfer_v4_fixed_partition_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        backward_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        for (group_index, group) in groups.iter().enumerate() {
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                if !matches!(substep.forward, NativePolicyForwardInputV1::Encoded(_)) {
                    return Err(
                        NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                            group_index,
                            substep_index,
                        },
                    );
                }
            }
        }
        let input_config = self.model.feature_transfer_config_v4();
        self.train_step_with_input_config_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            1,
            BackwardExecutionV1::FixedPartitions {
                worker_limit: backward_worker_limit,
            },
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
            input_config,
        )
    }

    /// Production entry point for bounded independent packed-tape
    /// recomputation. The scalar entry point above remains the numerical
    /// reference. Every worker result is consumed at its original ordinal
    /// before that substep's packed-tape validation and loss work; backward
    /// begins only after the complete ordered pass succeeds.
    pub(crate) fn train_step_with_recompute_workers_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        let mut phase_recorder = NativeTrainingPhaseRecorderV1::disabled_v1();
        self.train_step_with_recompute_workers_inner_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            BackwardExecutionV1::Sequential,
            &mut phase_recorder,
        )
    }

    pub(crate) fn train_step_with_recompute_workers_profiled_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_inner_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            BackwardExecutionV1::Sequential,
            phase_recorder,
        )
    }

    /// Production entry point for deterministic fixed-partition reverse
    /// evaluation.
    ///
    /// Logical partitioning is independent of `backward_worker_limit`; that
    /// value controls only how many scoped workers evaluate the four frozen
    /// partitions. The sequential production entry points above remain
    /// byte-unchanged in arithmetic and retain their existing backend identity.
    pub(crate) fn train_step_with_fixed_partition_parallel_backward_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_worker_limit: usize,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        let mut phase_recorder = NativeTrainingPhaseRecorderV1::disabled_v1();
        self.train_step_with_fixed_partition_parallel_backward_profiled_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_worker_limit,
            &mut phase_recorder,
        )
    }

    pub(crate) fn train_step_with_fixed_partition_parallel_backward_profiled_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_worker_limit: usize,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_recompute_workers_inner_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            BackwardExecutionV1::FixedPartitions {
                worker_limit: backward_worker_limit,
            },
            phase_recorder,
        )
    }

    fn train_step_with_recompute_workers_inner_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_execution: BackwardExecutionV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        self.train_step_with_input_config_dims_v1(
            groups,
            value_coefficient,
            learning_rate,
            recompute_worker_limit,
            backward_execution,
            phase_recorder,
            self.model.config_v1(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn train_step_with_input_config_dims_v1(
        &mut self,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        learning_rate: f32,
        recompute_worker_limit: usize,
        backward_execution: BackwardExecutionV1,
        phase_recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
        input_config: NativePolicyValueModelConfigV1,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        // The terminal-reinforce loss never takes a London keep offset.
        self.require_no_london_keep_offset_v1()?;
        // The wide refusal list (design section 2.1), before any forward work.
        if !is_net8_dims_v1::<D>() {
            if groups
                .iter()
                .flat_map(|group| group.substeps)
                .any(|substep| {
                    matches!(&substep.forward, NativePolicyForwardInputV1::Packed { .. })
                })
            {
                refuse_for_architecture_v1::<D>("packed forward input")?;
            }
            if self.no_state_digest_columns.is_some() {
                refuse_for_architecture_v1::<D>("no-state-digest install")?;
            }
            if !self.training_math.is_platform_libm() {
                refuse_for_architecture_v1::<D>("portable math")?;
            }
        }
        let forward_loss_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::ForwardLoss);
        if matches!(
            backward_execution,
            BackwardExecutionV1::FixedPartitions { worker_limit: 0 }
        ) {
            return Err(NativePolicyTrainErrorV1::FixedPartitionBackwardWorkerLimitZero);
        }
        if groups.is_empty() {
            return Err(NativePolicyTrainErrorV1::EmptyBatch);
        }
        // v4 fail-closed gate (contract section 5): CPU backends (Sequential,
        // FixedFourPartitions) admit only v3 batches. Checked before any
        // forward/backward work so a nonzero baseline never reaches the CPU
        // advantage arithmetic below, which stays byte-identical to v3.
        if let Some(group_index) = groups.iter().position(|group| group.baseline_bits != 0) {
            return Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index });
        }
        if !value_coefficient.is_finite() || value_coefficient <= 0.0 {
            return Err(NativePolicyTrainErrorV1::InvalidValueCoefficient);
        }
        if !learning_rate.is_finite() || learning_rate <= 0.0 {
            return Err(NativePolicyTrainErrorV1::InvalidLearningRate);
        }

        let math = self.training_math;
        // Packed tapes come from the rollout's platform-libm forward.
        if !math.is_platform_libm()
            && groups
                .iter()
                .flat_map(|group| group.substeps)
                .any(|substep| {
                    matches!(&substep.forward, NativePolicyForwardInputV1::Packed { .. })
                })
        {
            return Err(NativePolicyTrainErrorV1::PortableMathUnsupported {
                path: "packed forward input",
            });
        }
        // The no-state-digest contract covers canonical inputs only, and
        // every thread below must run in the pinned MXCSR state.
        let mxcsr = self.thread_mxcsr_check_dims_v1();
        if self.no_state_digest_columns.is_some()
            && groups
                .iter()
                .flat_map(|group| group.substeps)
                .any(|substep| {
                    matches!(&substep.forward, NativePolicyForwardInputV1::Packed { .. })
                })
        {
            return Err(NativePolicyTrainErrorV1::NoStateDigestUnsupported {
                path: "packed forward input",
            });
        }
        mxcsr.verify_v1()?;

        let parameters = self.model.parameter_snapshot_v1();
        validate_parameter_manifest_dims_v1::<D>(&parameters)?;
        validate_optimizer_state_dims_v1::<D>(
            &parameters,
            &self.first_moments,
            &self.second_moments,
        )?;
        validate_canonical_gauge_state(
            &parameters,
            &self.first_moments,
            &self.second_moments,
            self.scorer_bias_anchor_bits,
        )?;
        let packed_model_generation_sha256 = groups
            .iter()
            .flat_map(|group| group.substeps)
            .any(|substep| matches!(&substep.forward, NativePolicyForwardInputV1::Packed { .. }))
            .then(|| self.model.parameter_manifest_sha256_v1());
        if let Some(expected_generation) = packed_model_generation_sha256.as_deref() {
            for (group_index, group) in groups.iter().enumerate() {
                for (substep_index, substep) in group.substeps.iter().enumerate() {
                    if let NativePolicyForwardInputV1::Packed { tape, .. } = &substep.forward {
                        if tape.model_generation_sha256.as_ref() != expected_generation {
                            return Err(
                                NativePolicyTrainErrorV1::PackedForwardModelGenerationMismatch {
                                    group_index,
                                    substep_index,
                                },
                            );
                        }
                    }
                }
            }
        }

        let mut gradients = parameters
            .iter()
            .map(|parameter| vec![0.0; parameter.values.len()])
            .collect::<Vec<_>>();
        let mut selected_outputs = Vec::new();
        let mut physical_terms = Vec::with_capacity(groups.len());
        let mut group_tapes = Vec::with_capacity(groups.len());
        let mut policy_sum = 0.0f32;
        let mut value_sum = 0.0f32;
        let recompute_execution_context = PackedRecomputeExecutionContextV1::current_v1();
        let mut parallel_packed_recomputes = collect_parallel_packed_recomputes_v1(
            &parameters,
            input_config,
            groups,
            recompute_worker_limit,
            &recompute_execution_context,
        )
        .map(Vec::into_iter);

        for (group_index, group) in groups.iter().enumerate() {
            if group.substeps.is_empty() {
                return Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index });
            }
            let substep_count = physical_substep_count_u32_v1(group_index, group.substeps.len())?;
            if !matches!(group.terminal_return, -1..=1) {
                return Err(NativePolicyTrainErrorV1::InvalidTerminalReturn {
                    group_index,
                    value: group.terminal_return,
                });
            }

            let mut tapes = Vec::with_capacity(group.substeps.len());
            let mut joint_log_probability = None;
            for (substep_index, substep) in group.substeps.iter().enumerate() {
                let tape = match &substep.forward {
                    NativePolicyForwardInputV1::Encoded(encoded) => {
                        let recomputed = Box::new(forward_with_tape_dims_v1::<D>(
                            &parameters,
                            input_config,
                            **encoded,
                            math,
                        )?);
                        validate_forward_output_bits_v1(
                            &recomputed,
                            substep,
                            group_index,
                            substep_index,
                            ForwardOutputSourceV1::IndependentRecompute,
                        )?;
                        DecisionTapeSourceV1::Owned(recomputed)
                    }
                    NativePolicyForwardInputV1::Packed { encoded, tape } => {
                        if let Some(recomputes) = parallel_packed_recomputes.as_mut() {
                            match recomputes
                                .next()
                                .expect("parallel packed recompute cardinality checked")
                            {
                                PackedIndependentRecomputeOutcomeV1::Completed(result) => result?,
                                PackedIndependentRecomputeOutcomeV1::Panicked(payload) => {
                                    resume_unwind(payload)
                                }
                            }
                        } else {
                            recompute_execution_context.record_actual_recompute_v1();
                            let independently_recomputed = forward_with_tape(
                                &parameters,
                                input_config,
                                **encoded,
                                TrainingMathV1::PlatformLibm,
                            )?;
                            validate_forward_output_bits_v1(
                                &independently_recomputed,
                                substep,
                                group_index,
                                substep_index,
                                ForwardOutputSourceV1::IndependentRecompute,
                            )?;
                            // The independent tape is intentionally dropped at
                            // this branch boundary. Only the rollout-time packed
                            // tape can reach the backward work staged below.
                            drop(independently_recomputed);
                        }
                        validate_forward_output_bits_v1(
                            &tape.tape,
                            substep,
                            group_index,
                            substep_index,
                            ForwardOutputSourceV1::PackedBackwardTape,
                        )?;
                        DecisionTapeSourceV1::Packed(&tape.tape)
                    }
                };
                if substep.selected_action_index >= tape.logits_v1().len() {
                    return Err(NativePolicyTrainErrorV1::SelectedActionOutOfRange {
                        group_index,
                        substep_index,
                        selected: substep.selected_action_index,
                        action_count: tape.logits_v1().len(),
                    });
                }
                let (selected_log_probability, log_probabilities) = selected_log_softmax_math_v1(
                    tape.logits_v1(),
                    substep.selected_action_index,
                    math,
                )?;
                joint_log_probability = Some(match joint_log_probability {
                    None => selected_log_probability,
                    Some(active) => active + selected_log_probability,
                });
                selected_outputs.push(NativeSelectedOutputV1 {
                    group_index,
                    substep_index,
                    selected_action_index: substep.selected_action_index,
                    selected_logit: tape.logits_v1()[substep.selected_action_index],
                    value: tape.value_v1(),
                    selected_log_probability,
                });
                tapes.push(SelectedDecisionTapeV1 {
                    tape,
                    selected_action_index: substep.selected_action_index,
                    log_probabilities,
                });
            }

            let joint_log_probability = joint_log_probability.expect("nonempty group checked");
            let value = tapes[0].tape.value_v1();
            let target = f32::from(group.terminal_return);
            let advantage = target - value;
            let policy_term = -joint_log_probability * advantage;
            let value_error = value - target;
            #[cfg(test)]
            record_train_step_v1(|capture| {
                capture.group_roots.push(GroupRootCaptureV1 {
                    advantage,
                    target,
                    value_error,
                });
            });
            let value_term = value_error * value_error;
            policy_sum += policy_term;
            value_sum += value_term;
            physical_terms.push(NativePhysicalLossTermV1 {
                joint_log_probability,
                value,
                terminal_return: group.terminal_return,
                substep_count,
            });
            group_tapes.push(GroupTapeV1 {
                tapes,
                advantage,
                value_error,
                policy_mask: None,
            });
        }
        if let Some(recomputes) = parallel_packed_recomputes.as_mut() {
            debug_assert!(recomputes.next().is_none());
        }

        let group_count = exact_group_count_f32(groups.len())?;
        let loss = (policy_sum + value_coefficient * value_sum) / group_count;
        finite_scalar("loss", 0, policy_sum)?;
        finite_scalar("loss", 1, value_sum)?;
        finite_scalar("loss", 2, loss)?;
        phase_recorder.finish_v1(forward_loss_timer);

        let backward_gauge_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::BackwardGauge);
        let (mut gradients, gauge_accumulator, reverse_workspace) = match backward_execution {
            BackwardExecutionV1::Sequential => {
                let mut gauge_accumulator = ScorerBiasGaugeAccumulatorV1::for_math_v1(math);
                let mut reverse_workspace = ReverseWorkspaceV1::default();
                // Torch autograd walks the independently constructed
                // physical-decision and substep graphs in reverse construction
                // order. Preserve that accumulation order for shared parameter
                // gradients. The scorer's final scalar-bias reduction also uses
                // Torch's reverse action-row order; all other row traversals
                // retain their established order.
                for group in group_tapes.into_iter().rev() {
                    let d_joint_log_probability = -group.advantage / group_count;
                    let d_value = (value_coefficient / group_count) * (2.0 * group.value_error);
                    for (substep_index, selected) in group.tapes.iter().enumerate().rev() {
                        // Keep the production reference arithmetic inline and
                        // byte-for-byte ordered. The fixed-backend helper below is
                        // deliberately not on this default path.
                        resize_zeroed_v1(
                            &mut reverse_workspace.grad_output,
                            selected.log_probabilities.len(),
                        );
                        reverse_workspace.grad_output[selected.selected_action_index] =
                            d_joint_log_probability;
                        let grad_output_sum = reverse_workspace
                            .grad_output
                            .iter()
                            .copied()
                            .fold(0.0f32, |sum, value| sum + value);
                        reverse_workspace.d_logits.clear();
                        reverse_workspace
                            .d_logits
                            .reserve(selected.log_probabilities.len());
                        for (gradient, log_probability) in reverse_workspace
                            .grad_output
                            .iter()
                            .zip(&selected.log_probabilities)
                        {
                            reverse_workspace.d_logits.push(
                                *gradient - math.exp_f32_v1(*log_probability) * grad_output_sum,
                            );
                        }
                        #[cfg(test)]
                        record_train_step_v1(|capture| {
                            capture.roots.push(LossRootCaptureV1 {
                                substep_index,
                                selected_action_index: selected.selected_action_index,
                                log_probabilities: selected.log_probabilities.clone(),
                                d_joint_log_probability,
                                d_value: if substep_index == 0 { d_value } else { 0.0 },
                                grad_output_sum,
                                d_logits: reverse_workspace.d_logits.clone(),
                            });
                        });
                        gauge_accumulator.observe(
                            selected.tape.logits_v1(),
                            selected.selected_action_index,
                            d_joint_log_probability,
                        )?;
                        reverse_decision_dims_v1::<D>(
                            &parameters,
                            &mut gradients,
                            &selected.tape,
                            &reverse_workspace.d_logits,
                            if substep_index == 0 { d_value } else { 0.0 },
                            &mut reverse_workspace.decision,
                        )?;
                    }
                }
                (gradients, gauge_accumulator, reverse_workspace)
            }
            BackwardExecutionV1::FixedPartitions { worker_limit } => {
                // Gauge evidence keeps the reference's exact global reverse
                // observation order. Only dense gradient accumulation is
                // partitioned, so the proof record does not acquire a second
                // reduction convention.
                let coefficients: Vec<(f32, f32)> = group_tapes
                    .iter()
                    .map(|group| {
                        (
                            -group.advantage / group_count,
                            (value_coefficient / group_count) * (2.0 * group.value_error),
                        )
                    })
                    .collect();
                let gauge_accumulator =
                    observe_scorer_bias_gauge_v1(&group_tapes, &coefficients, math)?;
                let execution_context = FixedPartitionBackwardExecutionContextV1::current_v1();
                gradients = fixed_partition_backward_gradients_dims_v1::<D>(
                    &parameters,
                    &group_tapes,
                    &coefficients,
                    worker_limit,
                    gradients,
                    &execution_context,
                    math,
                    mxcsr,
                )?;
                drop(group_tapes);
                (gradients, gauge_accumulator, ReverseWorkspaceV1::default())
            }
        };
        validate_finite_nested("gradient", &gradients)?;
        let raw_scorer_bias_residual = gradients[SCORER_SECOND_BIAS][0];
        let scorer_bias_before_bits = parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        let mut scorer_bias_gauge =
            gauge_accumulator.finish(raw_scorer_bias_residual, scorer_bias_before_bits)?;
        #[cfg(test)]
        record_train_step_v1(|capture| {
            capture.projection.push(ProjectionCaptureV1 {
                gradients: gradients.clone(),
                residual_bits: scorer_bias_gauge.raw_gradient_residual.to_bits(),
            });
        });
        gradients[SCORER_SECOND_BIAS][0] = 0.0;
        phase_recorder.finish_v1(backward_gauge_timer);

        let adam_math_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::AdamMath);
        let next_step = self
            .adam_step
            .checked_add(1)
            .ok_or(NativePolicyTrainErrorV1::AdamStepOverflow)?;
        let (mut next_parameters, mut next_first_moments, mut next_second_moments) = adam_update(
            &parameters,
            &gradients,
            &self.first_moments,
            &self.second_moments,
            next_step,
            learning_rate,
            math,
        )?;
        next_parameters[SCORER_SECOND_BIAS].values[0] =
            f32::from_bits(self.scorer_bias_anchor_bits);
        next_first_moments[SCORER_SECOND_BIAS][0] = 0.0;
        next_second_moments[SCORER_SECOND_BIAS][0] = 0.0;
        scorer_bias_gauge.parameter_after_bits =
            next_parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        phase_recorder.finish_v1(adam_math_timer);

        let finalization_timer =
            phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        let mut candidate_model = self.model.clone();
        candidate_model.replace_parameter_snapshot_v1(&next_parameters)?;
        validate_optimizer_state_dims_v1::<D>(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
        )?;
        validate_canonical_gauge_state(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
            self.scorer_bias_anchor_bits,
        )?;
        self.check_no_state_digest_candidate_dims_v1(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
        )?;

        let gradient_snapshot = named_state_snapshot(&parameters, &gradients);
        phase_recorder.finish_v1(finalization_timer);

        // These are the largest train-step temporaries not retained by the
        // returned observation. Make their deallocation an explicit diagnostic
        // boundary without changing any arithmetic or owned result bytes.
        if phase_recorder.is_enabled_v1() {
            let cleanup_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::CleanupDrop);
            drop(reverse_workspace);
            drop(parallel_packed_recomputes);
            drop(gradients);
            drop(parameters);
            phase_recorder.finish_v1(cleanup_timer);
        }

        let commit_timer = phase_recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        self.commit_step_dims_v1(
            candidate_model,
            next_step,
            next_first_moments,
            next_second_moments,
        );
        let result = NativePolicyTrainStepResultV1 {
            policy_sum,
            value_sum,
            loss,
            adam_step: next_step,
            selected_outputs,
            physical_terms,
            gradients: gradient_snapshot,
            scorer_bias_gauge,
        };
        phase_recorder.finish_v1(commit_timer);
        Ok(result)
    }
}

#[cfg(test)]
fn different_finite_value_for_test_v1(value: f32) -> f32 {
    if value == 0.0 {
        f32::EPSILON
    } else {
        -value
    }
}

fn prepare_reverse_logits_v1(
    selected: &SelectedDecisionTapeV1<'_>,
    d_joint_log_probability: f32,
    workspace: &mut ReverseWorkspaceV1,
    math: TrainingMathV1,
) {
    // Torch LogSoftmaxBackward: retain the complete forward log-softmax
    // output, then evaluate grad_output - exp(output) * sum(grad_output).
    resize_zeroed_v1(&mut workspace.grad_output, selected.log_probabilities.len());
    workspace.grad_output[selected.selected_action_index] = d_joint_log_probability;
    let grad_output_sum = workspace
        .grad_output
        .iter()
        .copied()
        .fold(0.0f32, |sum, value| sum + value);
    workspace.d_logits.clear();
    workspace.d_logits.reserve(selected.log_probabilities.len());
    for (gradient, log_probability) in workspace
        .grad_output
        .iter()
        .zip(&selected.log_probabilities)
    {
        workspace
            .d_logits
            .push(*gradient - math.exp_f32_v1(*log_probability) * grad_output_sum);
    }
}

/// `coefficients[i]` is `(d_joint_log_probability, d_value)` for `groups[i]`,
/// precomputed by the caller (unweighted: `-advantage / group_count`;
/// weighted: `-advantage * weight`; see `weighted_v3`'s fixed-partition arm).
/// Only `.0` is read here; the gauge's own global reverse observation order
/// is unaffected by whether gradient accumulation itself is later partitioned.
fn observe_scorer_bias_gauge_v1(
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    math: TrainingMathV1,
) -> Result<ScorerBiasGaugeAccumulatorV1, NativePolicyTrainErrorV1> {
    debug_assert_eq!(groups.len(), coefficients.len());
    let mut gauge_accumulator = ScorerBiasGaugeAccumulatorV1::for_math_v1(math);
    for index in (0..groups.len()).rev() {
        let group = &groups[index];
        let (d_joint_log_probability, _) = coefficients[index];
        for selected in group.tapes.iter().rev() {
            gauge_accumulator.observe(
                selected.tape.logits_v1(),
                selected.selected_action_index,
                d_joint_log_probability,
            )?;
        }
    }
    Ok(gauge_accumulator)
}

struct FixedPartitionBackwardResultV1 {
    partition_ordinal: usize,
    gradients: Vec<Vec<f32>>,
}

enum FixedPartitionBackwardOutcomeV1 {
    Completed(Result<FixedPartitionBackwardResultV1, NativePolicyTrainErrorV1>),
    Panicked { partition_ordinal: usize },
}

/// `coefficients[i]` is `(d_joint_log_probability, d_value)` for `groups[i]`
/// (see `observe_scorer_bias_gauge_v1`). Shared by the unweighted and
/// `weighted_v3` fixed-partition arms; only the caller's coefficient formula
/// differs, never this orchestration.
#[allow(clippy::too_many_arguments)]
fn fixed_partition_backward_gradients_v1(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    worker_limit: usize,
    reduced_gradients: Vec<Vec<f32>>,
    execution_context: &FixedPartitionBackwardExecutionContextV1,
    math: TrainingMathV1,
    mxcsr: ThreadMxcsrCheckV1,
) -> Result<Vec<Vec<f32>>, NativePolicyTrainErrorV1> {
    fixed_partition_backward_gradients_dims_v1::<Net8DimsV1>(
        parameters,
        groups,
        coefficients,
        worker_limit,
        reduced_gradients,
        execution_context,
        math,
        mxcsr,
    )
}

fn fixed_partition_backward_outcomes_v1(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    partition_count: usize,
    partition_ordinals: &[usize],
    execution_context: &FixedPartitionBackwardExecutionContextV1,
    math: TrainingMathV1,
) -> Vec<FixedPartitionBackwardOutcomeV1> {
    fixed_partition_backward_outcomes_dims_v1::<Net8DimsV1>(
        parameters,
        groups,
        coefficients,
        partition_count,
        partition_ordinals,
        execution_context,
        math,
    )
}

fn fixed_partition_backward_v1(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    partition_count: usize,
    partition_ordinal: usize,
    math: TrainingMathV1,
) -> Result<FixedPartitionBackwardResultV1, NativePolicyTrainErrorV1> {
    fixed_partition_backward_dims_v1::<Net8DimsV1>(
        parameters,
        groups,
        coefficients,
        partition_count,
        partition_ordinal,
        math,
    )
}

#[allow(clippy::too_many_arguments)]
fn fixed_partition_backward_gradients_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    worker_limit: usize,
    mut reduced_gradients: Vec<Vec<f32>>,
    execution_context: &FixedPartitionBackwardExecutionContextV1,
    math: TrainingMathV1,
    mxcsr: ThreadMxcsrCheckV1,
) -> Result<Vec<Vec<f32>>, NativePolicyTrainErrorV1> {
    if worker_limit == 0 {
        return Err(NativePolicyTrainErrorV1::FixedPartitionBackwardWorkerLimitZero);
    }
    debug_assert_eq!(groups.len(), coefficients.len());
    let partition_count = FIXED_BACKWARD_PARTITION_COUNT_V1;
    let partition_ordinals = (0..partition_count).collect::<Vec<_>>();
    let worker_count = worker_limit.min(partition_count);
    let outcomes = if worker_count == 1 {
        fixed_partition_backward_outcomes_dims_v1::<D>(
            parameters,
            groups,
            coefficients,
            partition_count,
            &partition_ordinals,
            execution_context,
            math,
        )
    } else {
        let partitions_per_worker = partition_count.div_ceil(worker_count);
        thread::scope(|scope| {
            let mut jobs = Vec::with_capacity(worker_count);
            for (worker_index, chunk) in
                partition_ordinals.chunks(partitions_per_worker).enumerate()
            {
                execution_context.record_spawn_attempt_v1();
                let spawned = if execution_context.force_spawn_failure_v1(worker_index) {
                    Err(std::io::Error::other(
                        "injected fixed-partition backward worker spawn failure",
                    ))
                } else {
                    thread::Builder::new()
                        .name(format!("native-fixed-backward-{worker_index}"))
                        .spawn_scoped(scope, move || {
                            // A worker outside the pinned MXCSR state fails
                            // each of its partitions without computing them.
                            if let Err(error) = mxcsr.verify_worker_v1() {
                                return chunk
                                    .iter()
                                    .map(|_| {
                                        FixedPartitionBackwardOutcomeV1::Completed(Err(
                                            error.clone()
                                        ))
                                    })
                                    .collect();
                            }
                            fixed_partition_backward_outcomes_dims_v1::<D>(
                                parameters,
                                groups,
                                coefficients,
                                partition_count,
                                chunk,
                                execution_context,
                                math,
                            )
                        })
                };
                if spawned.is_ok() {
                    execution_context.record_spawn_success_v1();
                }
                jobs.push((spawned, chunk));
            }

            let mut outcomes = Vec::with_capacity(partition_count);
            for (spawned, chunk) in jobs {
                match spawned {
                    Ok(worker) => match worker.join() {
                        Ok(mut worker_outcomes) => outcomes.append(&mut worker_outcomes),
                        Err(_) => outcomes.push(FixedPartitionBackwardOutcomeV1::Panicked {
                            partition_ordinal: chunk[0],
                        }),
                    },
                    Err(_) => {
                        execution_context.record_inline_fallback_v1();
                        outcomes.extend(fixed_partition_backward_outcomes_dims_v1::<D>(
                            parameters,
                            groups,
                            coefficients,
                            partition_count,
                            chunk,
                            execution_context,
                            math,
                        ));
                    }
                }
            }
            outcomes
        })
    };

    if outcomes.len() != partition_count {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    for (expected_ordinal, outcome) in outcomes.into_iter().enumerate() {
        let partition = match outcome {
            FixedPartitionBackwardOutcomeV1::Completed(result) => result?,
            FixedPartitionBackwardOutcomeV1::Panicked { partition_ordinal } => {
                return Err(
                    NativePolicyTrainErrorV1::FixedPartitionBackwardWorkerPanicked {
                        partition_ordinal,
                    },
                );
            }
        };
        if partition.partition_ordinal != expected_ordinal
            || partition.gradients.len() != reduced_gradients.len()
        {
            return Err(NativePolicyTrainErrorV1::ParameterManifest);
        }
        for (destination, source) in reduced_gradients.iter_mut().zip(partition.gradients) {
            if destination.len() != source.len() {
                return Err(NativePolicyTrainErrorV1::ParameterManifest);
            }
            // This exact nested order is part of the fixed backend: logical
            // partition ordinal, parameter ordinal, then flat tensor ordinal.
            for (destination, source) in destination.iter_mut().zip(source) {
                *destination += source;
            }
        }
    }
    Ok(reduced_gradients)
}

fn fixed_partition_backward_outcomes_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    partition_count: usize,
    partition_ordinals: &[usize],
    execution_context: &FixedPartitionBackwardExecutionContextV1,
    math: TrainingMathV1,
) -> Vec<FixedPartitionBackwardOutcomeV1> {
    partition_ordinals
        .iter()
        .copied()
        .map(|partition_ordinal| {
            let completed = catch_unwind(AssertUnwindSafe(|| {
                if execution_context.begin_partition_v1(partition_ordinal) {
                    return Err(NativePolicyTrainErrorV1::ParameterManifest);
                }
                if execution_context.force_partition_panic_v1(partition_ordinal) {
                    panic!(
                        "injected fixed-partition backward panic at partition {partition_ordinal}"
                    );
                }
                fixed_partition_backward_dims_v1::<D>(
                    parameters,
                    groups,
                    coefficients,
                    partition_count,
                    partition_ordinal,
                    math,
                )
            }));
            match completed {
                Ok(result) => FixedPartitionBackwardOutcomeV1::Completed(result),
                Err(_) => FixedPartitionBackwardOutcomeV1::Panicked { partition_ordinal },
            }
        })
        .collect()
}

fn fixed_partition_reverse_bounds_v1(
    group_count: usize,
    partition_count: usize,
    partition_ordinal: usize,
) -> (usize, usize) {
    debug_assert!(partition_count != 0);
    debug_assert!(partition_ordinal < partition_count);
    let base = group_count / partition_count;
    let longer_partition_count = group_count % partition_count;
    let start = partition_ordinal * base + partition_ordinal.min(longer_partition_count);
    let len = base + usize::from(partition_ordinal < longer_partition_count);
    (start, start + len)
}

fn fixed_partition_backward_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    coefficients: &[(f32, f32)],
    partition_count: usize,
    partition_ordinal: usize,
    math: TrainingMathV1,
) -> Result<FixedPartitionBackwardResultV1, NativePolicyTrainErrorV1> {
    let mut gradients = parameters
        .iter()
        .map(|parameter| vec![0.0; parameter.values.len()])
        .collect::<Vec<_>>();
    let mut reverse_workspace = ReverseWorkspaceV1::default();
    let (start, end) =
        fixed_partition_reverse_bounds_v1(groups.len(), partition_count, partition_ordinal);
    for reverse_group_ordinal in start..end {
        let index = groups.len() - 1 - reverse_group_ordinal;
        let group = &groups[index];
        let (d_joint_log_probability, d_value) = coefficients[index];
        for (substep_index, selected) in group.tapes.iter().enumerate().rev() {
            prepare_reverse_logits_v1(
                selected,
                d_joint_log_probability,
                &mut reverse_workspace,
                math,
            );
            reverse_decision_dims_v1::<D>(
                parameters,
                &mut gradients,
                &selected.tape,
                &reverse_workspace.d_logits,
                if substep_index == 0 { d_value } else { 0.0 },
                &mut reverse_workspace.decision,
            )?;
        }
    }
    Ok(FixedPartitionBackwardResultV1 {
        partition_ordinal,
        gradients,
    })
}

enum PackedIndependentRecomputeOutcomeV1 {
    Completed(Result<(), NativePolicyTrainErrorV1>),
    Panicked(Box<dyn std::any::Any + Send + 'static>),
}

fn collect_parallel_packed_recomputes_v1(
    parameters: &[NativeNamedParameterV1],
    config: NativePolicyValueModelConfigV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    recompute_worker_limit: usize,
    execution_context: &PackedRecomputeExecutionContextV1,
) -> Option<Vec<PackedIndependentRecomputeOutcomeV1>> {
    let worker_count = recompute_worker_limit.min(PACKED_RECOMPUTE_MAX_WORKERS_V1);
    if worker_count < 2
        || groups.iter().any(|group| {
            group.substeps.is_empty()
                || group.substeps.len() > u32::MAX as usize
                || !matches!(group.terminal_return, -1..=1)
                || group.substeps.iter().any(|substep| {
                    !matches!(&substep.forward, NativePolicyForwardInputV1::Packed { .. })
                })
        })
    {
        return None;
    }
    let task_count = groups.iter().try_fold(0usize, |count, group| {
        count.checked_add(group.substeps.len())
    })?;
    if task_count < PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 {
        return None;
    }

    let mut tasks = Vec::with_capacity(task_count);
    for (group_index, group) in groups.iter().enumerate() {
        for substep_index in 0..group.substeps.len() {
            tasks.push((tasks.len(), group_index, substep_index));
        }
    }
    let chunk_size = tasks.len().div_ceil(worker_count);
    Some(thread::scope(|scope| {
        let mut jobs = Vec::with_capacity(worker_count);
        for (worker_index, chunk) in tasks.chunks(chunk_size).enumerate() {
            execution_context.record_spawn_attempt_v1();
            let spawned = if execution_context.force_spawn_failure_v1(worker_index) {
                Err(std::io::Error::other(
                    "injected packed recompute worker spawn failure",
                ))
            } else {
                thread::Builder::new()
                    .name(format!("native-packed-recompute-{worker_index}"))
                    .spawn_scoped(scope, move || {
                        recompute_packed_chunk_v1(
                            parameters,
                            config,
                            groups,
                            chunk,
                            execution_context,
                        )
                    })
            };
            if spawned.is_ok() {
                execution_context.record_spawn_success_v1();
            }
            jobs.push((spawned, chunk));
        }

        let mut outcomes = Vec::with_capacity(tasks.len());
        for (spawned, chunk) in jobs {
            match spawned {
                Ok(worker) => match worker.join() {
                    Ok(mut worker_outcomes) => outcomes.append(&mut worker_outcomes),
                    Err(payload) => resume_unwind(payload),
                },
                Err(_) => {
                    execution_context.record_inline_fallback_v1();
                    outcomes.extend(recompute_packed_chunk_v1(
                        parameters,
                        config,
                        groups,
                        chunk,
                        execution_context,
                    ));
                }
            }
        }
        outcomes
    }))
}

fn recompute_packed_chunk_v1(
    parameters: &[NativeNamedParameterV1],
    config: NativePolicyValueModelConfigV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    tasks: &[(usize, usize, usize)],
    execution_context: &PackedRecomputeExecutionContextV1,
) -> Vec<PackedIndependentRecomputeOutcomeV1> {
    tasks
        .iter()
        .map(|&(ordinal, group_index, substep_index)| {
            let substep = &groups[group_index].substeps[substep_index];
            let completed = catch_unwind(AssertUnwindSafe(|| {
                let NativePolicyForwardInputV1::Packed { encoded, .. } = &substep.forward else {
                    unreachable!("parallel packed recompute eligibility checked")
                };
                execution_context.record_actual_recompute_v1();
                // Packed input is refused under the portable math.
                let independently_recomputed =
                    forward_with_tape(parameters, config, **encoded, TrainingMathV1::PlatformLibm)?;
                if execution_context.force_panic_v1(ordinal) {
                    panic!("injected packed recompute panic at ordinal {ordinal}");
                }
                validate_forward_output_bits_v1(
                    &independently_recomputed,
                    substep,
                    group_index,
                    substep_index,
                    ForwardOutputSourceV1::IndependentRecompute,
                )?;
                // Retain only the validation outcome. The duplicate tape must
                // not survive into loss or backward staging.
                drop(independently_recomputed);
                Ok(())
            }));
            let outcome = match completed {
                Ok(result) => PackedIndependentRecomputeOutcomeV1::Completed(result),
                Err(payload) => PackedIndependentRecomputeOutcomeV1::Panicked(payload),
            };
            execution_context.record_reconstructed_outcome_v1();
            outcome
        })
        .collect()
}

#[derive(Clone, Copy)]
enum ForwardOutputSourceV1 {
    IndependentRecompute,
    PackedBackwardTape,
}

fn validate_forward_output_bits_v1(
    tape: &DecisionTapeV1,
    substep: &NativePolicySubstepV1<'_>,
    group_index: usize,
    substep_index: usize,
    source: ForwardOutputSourceV1,
) -> Result<(), NativePolicyTrainErrorV1> {
    let expected_count = substep.expected_raw_action_logit_bits.len();
    if expected_count != tape.logits_v1().len() {
        return Err(match source {
            ForwardOutputSourceV1::IndependentRecompute => {
                NativePolicyTrainErrorV1::ExpectedLogitCountMismatch {
                    group_index,
                    substep_index,
                    expected: expected_count,
                    actual: tape.logits_v1().len(),
                }
            }
            ForwardOutputSourceV1::PackedBackwardTape => {
                NativePolicyTrainErrorV1::PackedForwardLogitCountMismatch {
                    group_index,
                    substep_index,
                    expected: expected_count,
                    actual: tape.logits_v1().len(),
                }
            }
        });
    }
    for (action_index, (&expected_bits, actual)) in substep
        .expected_raw_action_logit_bits
        .iter()
        .zip(tape.logits_v1())
        .enumerate()
    {
        let actual_bits = actual.to_bits();
        if actual_bits != expected_bits {
            return Err(match source {
                ForwardOutputSourceV1::IndependentRecompute => {
                    NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                        group_index,
                        substep_index,
                        action_index,
                        selected_action_index: substep.selected_action_index,
                        expected_bits,
                        actual_bits,
                    }
                }
                ForwardOutputSourceV1::PackedBackwardTape => {
                    NativePolicyTrainErrorV1::PackedForwardLogitBitsMismatch {
                        group_index,
                        substep_index,
                        action_index,
                        selected_action_index: substep.selected_action_index,
                        expected_bits,
                        actual_bits,
                    }
                }
            });
        }
    }
    let actual_value_bits = tape.value_v1().to_bits();
    if actual_value_bits != substep.expected_value_bits {
        return Err(match source {
            ForwardOutputSourceV1::IndependentRecompute => {
                NativePolicyTrainErrorV1::RecomputedValueBitsMismatch {
                    group_index,
                    substep_index,
                    expected_bits: substep.expected_value_bits,
                    actual_bits: actual_value_bits,
                }
            }
            ForwardOutputSourceV1::PackedBackwardTape => {
                NativePolicyTrainErrorV1::PackedForwardValueBitsMismatch {
                    group_index,
                    substep_index,
                    expected_bits: substep.expected_value_bits,
                    actual_bits: actual_value_bits,
                }
            }
        });
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct ScorerBiasGaugeAccumulatorV1 {
    /// The `exp` and `ln` of the high-precision residual.
    math: TrainingMathV1,
    substep_count: usize,
    total_action_count: usize,
    max_action_count: usize,
    sum_abs_policy_coefficients: f64,
    per_substep_bound_sum: f64,
    high_precision_residual: f64,
    substep_bounds: Vec<NativeGaugeSubstepBoundV1>,
}

impl ScorerBiasGaugeAccumulatorV1 {
    pub(crate) fn for_math_v1(math: TrainingMathV1) -> Self {
        Self {
            math,
            ..Self::default()
        }
    }

    pub(crate) fn observe(
        &mut self,
        logits: &[f32],
        selected_action_index: usize,
        policy_coefficient: f32,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        let operation_count = logits
            .len()
            .checked_mul(8)
            .and_then(|value| value.checked_add(8))
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        let coefficient = f64::from(policy_coefficient);
        let abs_policy_coefficient = coefficient.abs();
        let gamma = f32_gamma(operation_count)?;
        let bound_component = abs_policy_coefficient * gamma;
        self.per_substep_bound_sum += bound_component;
        self.sum_abs_policy_coefficients += abs_policy_coefficient;
        self.substep_count = self
            .substep_count
            .checked_add(1)
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.total_action_count = self
            .total_action_count
            .checked_add(logits.len())
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.max_action_count = self.max_action_count.max(logits.len());
        self.substep_bounds.push(NativeGaugeSubstepBoundV1 {
            action_count: logits.len(),
            abs_policy_coefficient,
            gamma_operation_count: operation_count,
            gamma,
            bound_component,
        });

        let maximum = logits
            .iter()
            .copied()
            .map(f64::from)
            .fold(f64::NEG_INFINITY, f64::max);
        let exponential_sum = logits
            .iter()
            .copied()
            .map(f64::from)
            .map(|logit| self.math.exp_f64_v1(logit - maximum))
            .sum::<f64>();
        let log_sum = self.math.ln_f64_v1(exponential_sum);
        // Match the full reverse scorer-bias reduction while recomputing the
        // normalization and backward in f64 from the same stored f32 logits.
        for action in (0..logits.len()).rev() {
            let log_probability = (f64::from(logits[action]) - maximum) - log_sum;
            let grad_output = if action == selected_action_index {
                coefficient
            } else {
                0.0
            };
            self.high_precision_residual +=
                grad_output - self.math.exp_f64_v1(log_probability) * coefficient;
        }
        Ok(())
    }

    /// Line (b) auxiliary logit gradients `d_logits`, each rounded once to
    /// binary32 from `exact` (binary64): the exact sum is zero up to binary64
    /// rounding, so their scorer-bias residual is bounded by one binary32
    /// rounding per term plus the reverse pass's binary32 accumulation.
    pub(crate) fn observe_line_b_auxiliary_v1(
        &mut self,
        d_logits: &[f32],
        exact: &[f64],
    ) -> Result<(), NativePolicyTrainErrorV1> {
        let operation_count = d_logits
            .len()
            .checked_mul(2)
            .and_then(|value| value.checked_add(8))
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.observe_line_b_auxiliary_operations_v1(d_logits, exact, operation_count)
    }

    /// Device sibling: the CUDA term forms its logit gradients in binary32
    /// through the log-softmax chain, so its per-term error allows more
    /// operations (8n + 32) than one rounding plus the accumulation. `d_logits`
    /// and `exact` are the host's model of those gradients from the device
    /// root-row logits.
    pub(crate) fn observe_line_b_auxiliary_device_v1(
        &mut self,
        d_logits: &[f32],
        exact: &[f64],
    ) -> Result<(), NativePolicyTrainErrorV1> {
        let operation_count = d_logits
            .len()
            .checked_mul(8)
            .and_then(|value| value.checked_add(32))
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.observe_line_b_auxiliary_operations_v1(d_logits, exact, operation_count)
    }

    fn observe_line_b_auxiliary_operations_v1(
        &mut self,
        d_logits: &[f32],
        exact: &[f64],
        operation_count: usize,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        let mut magnitude = 0.0_f64;
        for value in d_logits {
            magnitude += f64::from(*value).abs();
        }
        let gamma = f32_gamma(operation_count)?;
        let bound_component = magnitude * gamma;
        self.per_substep_bound_sum += bound_component;
        self.sum_abs_policy_coefficients += magnitude;
        self.substep_count = self
            .substep_count
            .checked_add(1)
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.total_action_count = self
            .total_action_count
            .checked_add(d_logits.len())
            .ok_or(NativePolicyTrainErrorV1::GaugeBoundOverflow)?;
        self.max_action_count = self.max_action_count.max(d_logits.len());
        self.substep_bounds.push(NativeGaugeSubstepBoundV1 {
            action_count: d_logits.len(),
            abs_policy_coefficient: magnitude,
            gamma_operation_count: operation_count,
            gamma,
            bound_component,
        });
        for value in exact {
            self.high_precision_residual += value;
        }
        Ok(())
    }

    pub(crate) fn finish(
        self,
        raw_gradient_residual: f32,
        parameter_before_bits: u32,
    ) -> Result<NativeScorerBiasGaugeRecordV1, NativePolicyTrainErrorV1> {
        let cross_substep_bound = f32_gamma(self.substep_count.saturating_sub(1))?
            * 2.0
            * self.sum_abs_policy_coefficients;
        let derived_absolute_bound = self.per_substep_bound_sum + cross_substep_bound;
        // A nonfinite raw residual must fail closed: NaN compares false
        // against every bound, so without this check a NaN residual would
        // silently pass the exceedance test.
        if !raw_gradient_residual.is_finite()
            || !derived_absolute_bound.is_finite()
            || f64::from(raw_gradient_residual).abs() > derived_absolute_bound
        {
            return Err(NativePolicyTrainErrorV1::GaugeResidualExceeded {
                residual_bits: raw_gradient_residual.to_bits(),
                bound_bits: derived_absolute_bound.to_bits(),
            });
        }
        if !self.high_precision_residual.is_finite()
            || self.high_precision_residual.abs() > derived_absolute_bound
        {
            return Err(
                NativePolicyTrainErrorV1::GaugeHighPrecisionResidualExceeded {
                    residual_bits: self.high_precision_residual.to_bits(),
                    bound_bits: derived_absolute_bound.to_bits(),
                },
            );
        }
        Ok(NativeScorerBiasGaugeRecordV1 {
            parameter_name: CANONICAL_GAUGE_PARAMETERS_V1[0],
            substep_count: self.substep_count,
            total_action_count: self.total_action_count,
            max_action_count: self.max_action_count,
            sum_abs_policy_coefficients: self.sum_abs_policy_coefficients,
            substep_bounds: self.substep_bounds,
            per_substep_bound_sum: self.per_substep_bound_sum,
            cross_substep_bound,
            raw_gradient_residual,
            derived_absolute_bound,
            high_precision_residual: self.high_precision_residual,
            canonical_gradient: 0.0,
            parameter_before_bits,
            parameter_after_bits: parameter_before_bits,
        })
    }
}

fn physical_substep_count_u32_v1(
    group_index: usize,
    substep_count: usize,
) -> Result<u32, NativePolicyTrainErrorV1> {
    u32::try_from(substep_count).map_err(|_| {
        NativePolicyTrainErrorV1::PhysicalSubstepCountOverflow {
            group_index,
            substep_count,
        }
    })
}

fn exact_group_count_f32(group_count: usize) -> Result<f32, NativePolicyTrainErrorV1> {
    let widened = u64::try_from(group_count)
        .map_err(|_| NativePolicyTrainErrorV1::GroupCountNotExactlyRepresentable { group_count })?;
    let represented = widened as f32;
    if !represented.is_finite() || represented as u128 != u128::from(widened) {
        return Err(NativePolicyTrainErrorV1::GroupCountNotExactlyRepresentable { group_count });
    }
    Ok(represented)
}

fn f32_gamma(operation_count: usize) -> Result<f64, NativePolicyTrainErrorV1> {
    let unit_roundoff = f64::from(f32::EPSILON) / 2.0;
    let scaled = operation_count as f64 * unit_roundoff;
    if !scaled.is_finite() || scaled >= 1.0 {
        return Err(NativePolicyTrainErrorV1::GaugeBoundOverflow);
    }
    Ok(scaled / (1.0 - scaled))
}

#[derive(Clone, Copy)]
pub(crate) struct TwoLayerSpecV1 {
    first_weight: usize,
    first_bias: usize,
    second_weight: usize,
    second_bias: usize,
    input_dim: usize,
}

const OBJECT_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: OBJECT_FIRST_WEIGHT,
    first_bias: OBJECT_FIRST_BIAS,
    second_weight: OBJECT_SECOND_WEIGHT,
    second_bias: OBJECT_SECOND_BIAS,
    input_dim: OBJECT_ENCODER_INPUT,
};
const EDGE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: EDGE_FIRST_WEIGHT,
    first_bias: EDGE_FIRST_BIAS,
    second_weight: EDGE_SECOND_WEIGHT,
    second_bias: EDGE_SECOND_BIAS,
    input_dim: EDGE_ENCODER_INPUT,
};
const NODE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: NODE_FIRST_WEIGHT,
    first_bias: NODE_FIRST_BIAS,
    second_weight: NODE_SECOND_WEIGHT,
    second_bias: NODE_SECOND_BIAS,
    input_dim: NODE_UPDATE_INPUT,
};
const STATE_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: STATE_FIRST_WEIGHT,
    first_bias: STATE_FIRST_BIAS,
    second_weight: STATE_SECOND_WEIGHT,
    second_bias: STATE_SECOND_BIAS,
    input_dim: STATE_ENCODER_INPUT,
};
const ACTION_REF_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: ACTION_REF_FIRST_WEIGHT,
    first_bias: ACTION_REF_FIRST_BIAS,
    second_weight: ACTION_REF_SECOND_WEIGHT,
    second_bias: ACTION_REF_SECOND_BIAS,
    input_dim: ACTION_REF_ENCODER_INPUT,
};
const ACTION_SPEC: TwoLayerSpecV1 = TwoLayerSpecV1 {
    first_weight: ACTION_FIRST_WEIGHT,
    first_bias: ACTION_FIRST_BIAS,
    second_weight: ACTION_SECOND_WEIGHT,
    second_bias: ACTION_SECOND_BIAS,
    input_dim: ACTION_ENCODER_INPUT,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TapeSpanV1 {
    start: usize,
    len: usize,
}

impl TapeSpanV1 {
    fn checked_v1(start: usize, len: usize) -> Result<Self, NativePolicyTrainErrorV1> {
        start
            .checked_add(len)
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        Ok(Self { start, len })
    }

    fn end_v1(self) -> usize {
        self.start + self.len
    }

    fn values_v1<T>(self, arena: &[T]) -> &[T] {
        &arena[self.start..self.end_v1()]
    }

    fn values_mut_v1<T>(self, arena: &mut [T]) -> &mut [T] {
        &mut arena[self.start..self.end_v1()]
    }

    fn checked_subspan_v1(
        self,
        offset: usize,
        len: usize,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        let end = offset
            .checked_add(len)
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        if end > self.len {
            return Err(NativePolicyTrainErrorV1::ParameterManifest);
        }
        Self::checked_v1(
            self.start
                .checked_add(offset)
                .ok_or_else(decision_tape_arena_overflow_v1)?,
            len,
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DecisionTapeArenaCapacityV1 {
    f32_count: usize,
    usize_count: usize,
    scratch_f32_count: usize,
}

impl DecisionTapeArenaCapacityV1 {
    fn checked_v1(counts: ValidatedCountsV1) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::checked_dims_v1::<Net8DimsV1>(counts)
    }

    fn checked_dims_v1<D: NetDimsV1>(
        counts: ValidatedCountsV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        Self::checked_layout_dims_v1::<D>(
            counts,
            ACTION_FEATURE_DIM_V1,
            0,
            OBJECT_FEATURE_DIM_V1,
            STATE_DIM_V1,
        )
    }

    /// [`Self::checked_dims_v1`] for an action width `action_feature_dim`
    /// and `pairing_rows` pairing rows (`v8_inclusion_v1`).
    fn checked_layout_dims_v1<D: NetDimsV1>(
        counts: ValidatedCountsV1,
        action_feature_dim: usize,
        pairing_rows: usize,
        object_feature_dim: usize,
        state_dim: usize,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        let mut f32_count = 0usize;
        checked_add_tape_rows_v1(
            &mut f32_count,
            counts.object_count,
            object_spec_v1::<D>(object_feature_dim).input_dim + 2 * D::HIDDEN,
        )?;
        checked_add_tape_rows_v1(
            &mut f32_count,
            counts.edge_count,
            D::EDGE_ENCODER_INPUT + 2 * D::HIDDEN,
        )?;
        checked_add_tape_rows_v1(
            &mut f32_count,
            counts.object_count,
            D::NODE_UPDATE_INPUT + 2 * D::HIDDEN,
        )?;
        checked_add_tape_rows_v1(
            &mut f32_count,
            1,
            state_spec_v1::<D>(state_dim).input_dim + 2 * D::HIDDEN,
        )?;
        checked_add_tape_rows_v1(
            &mut f32_count,
            counts.action_ref_count,
            D::ACTION_REF_ENCODER_INPUT + 2 * D::HIDDEN,
        )?;
        checked_add_tape_rows_v1(
            &mut f32_count,
            counts.action_count,
            action_feature_dim + D::HIDDEN + 2 * D::HIDDEN,
        )?;
        // The pairing path: each row's input, hidden and message.
        checked_add_tape_rows_v1(&mut f32_count, pairing_rows, 2 * D::HIDDEN + 2 * D::HIDDEN)?;
        checked_add_tape_rows_v1(&mut f32_count, counts.action_count, D::SCORER_INPUT)?;
        checked_add_tape_rows_v1(&mut f32_count, counts.action_count, D::HIDDEN)?;
        checked_add_tape_rows_v1(&mut f32_count, counts.action_count, 1)?;
        checked_add_tape_rows_v1(&mut f32_count, 1, D::HIDDEN)?;
        checked_add_tape_rows_v1(&mut f32_count, 1, 1)?;

        let usize_count = counts
            .object_count
            .checked_add(counts.edge_count)
            .and_then(|count| count.checked_add(counts.action_ref_count))
            .and_then(|count| count.checked_add(pairing_rows))
            .and_then(|count| count.checked_mul(2))
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        let object_pool_count = counts
            .object_count
            .checked_mul(D::HIDDEN)
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        let group_pool_count = OBJECT_GROUP_COUNT_V1
            .checked_mul(D::HIDDEN)
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        let action_pool_count = counts
            .action_count
            .checked_mul(D::HIDDEN)
            .ok_or_else(decision_tape_arena_overflow_v1)?;
        let capacity = Self {
            f32_count,
            usize_count,
            scratch_f32_count: object_pool_count
                .max(group_pool_count)
                .max(action_pool_count),
        };
        checked_tape_vec_capacity_v1::<f32>(capacity.f32_count)?;
        checked_tape_vec_capacity_v1::<usize>(capacity.usize_count)?;
        checked_tape_vec_capacity_v1::<f32>(capacity.scratch_f32_count)?;
        Ok(capacity)
    }
}

fn decision_tape_arena_overflow_v1() -> NativePolicyTrainErrorV1 {
    NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena").into()
}

fn checked_tape_vec_capacity_v1<T>(count: usize) -> Result<(), NativePolicyTrainErrorV1> {
    let byte_count = count
        .checked_mul(std::mem::size_of::<T>())
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    if byte_count > isize::MAX as usize {
        return Err(decision_tape_arena_overflow_v1());
    }
    Ok(())
}

fn checked_add_tape_rows_v1(
    total: &mut usize,
    rows: usize,
    width: usize,
) -> Result<(), NativePolicyTrainErrorV1> {
    let count = rows
        .checked_mul(width)
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    *total = total
        .checked_add(count)
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    Ok(())
}

fn append_external_f32_v1(
    arena: &mut Vec<f32>,
    values: &[f32],
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    let span = TapeSpanV1::checked_v1(arena.len(), values.len())?;
    if span.end_v1() > arena.capacity() {
        return Err(decision_tape_arena_overflow_v1());
    }
    arena.extend_from_slice(values);
    Ok(span)
}

fn append_arena_f32_v1(
    arena: &mut Vec<f32>,
    source: TapeSpanV1,
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    if source.end_v1() > arena.len() {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let destination = TapeSpanV1::checked_v1(arena.len(), source.len)?;
    if destination.end_v1() > arena.capacity() {
        return Err(decision_tape_arena_overflow_v1());
    }
    for offset in 0..source.len {
        let value = arena[source.start + offset];
        arena.push(value);
    }
    Ok(destination)
}

fn append_zeroed_f32_v1(
    arena: &mut Vec<f32>,
    len: usize,
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    let span = TapeSpanV1::checked_v1(arena.len(), len)?;
    if span.end_v1() > arena.capacity() {
        return Err(decision_tape_arena_overflow_v1());
    }
    arena.resize(span.end_v1(), 0.0);
    Ok(span)
}

fn append_usize_casts_v1(
    arena: &mut Vec<usize>,
    values: &[i64],
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    let span = TapeSpanV1::checked_v1(arena.len(), values.len())?;
    if span.end_v1() > arena.capacity() {
        return Err(decision_tape_arena_overflow_v1());
    }
    arena.extend(values.iter().map(|value| *value as usize));
    Ok(span)
}

/// One decision's pairing path (`v8_inclusion_v1`): the flattened
/// `(blocker, attacker)` node pairs, each row's input (the two object-encoder
/// outputs), its hidden layer after tanh and its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PairingTapeV1 {
    pairs: TapeSpanV1,
    input: TapeSpanV1,
    hidden: TapeSpanV1,
    message: TapeSpanV1,
    rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TwoLayerTapeV1 {
    input: TapeSpanV1,
    first_output: TapeSpanV1,
    second_output: TapeSpanV1,
    rows: usize,
}

/// One decision's retained reverse activations in two checked contiguous
/// arenas. Spans preserve every logical tensor and index slice while avoiding
/// an independent heap allocation for each layer output. The layout is private
/// update-local state and does not participate in a persisted schema.
struct DecisionTapeV1 {
    /// The hidden width of the architecture that recorded it; the reverse
    /// pass refuses a tape of another width before any arithmetic.
    hidden_dim: usize,
    /// The input contract's action width: 195, or 196 for the V8 inclusion
    /// net (`v8_inclusion_v1`).
    action_feature_dim: usize,
    /// The input contract's object and state widths: net-8's, or the FlatV9
    /// net's (`v9_cube_v1`).
    object_feature_dim: usize,
    state_dim: usize,
    /// The V8 inclusion net's pairing path, when the decision has a pending
    /// block; None for every other tape.
    pairing: Option<PairingTapeV1>,
    f32_arena: Vec<f32>,
    usize_arena: Vec<usize>,
    object_card_ids: TapeSpanV1,
    object_groups: TapeSpanV1,
    edge_source_indices: TapeSpanV1,
    edge_target_indices: TapeSpanV1,
    action_ref_action_indices: TapeSpanV1,
    action_ref_node_indices: TapeSpanV1,
    object_encoder: TwoLayerTapeV1,
    edge_encoder: Option<TwoLayerTapeV1>,
    node_update: TwoLayerTapeV1,
    state_encoder: TwoLayerTapeV1,
    action_ref_encoder: Option<TwoLayerTapeV1>,
    action_encoder: TwoLayerTapeV1,
    scorer_input: TapeSpanV1,
    scorer_hidden: TapeSpanV1,
    value_hidden: TapeSpanV1,
    logits: TapeSpanV1,
    value: TapeSpanV1,
}

impl DecisionTapeV1 {
    fn f32_values_v1(&self, span: TapeSpanV1) -> &[f32] {
        span.values_v1(&self.f32_arena)
    }

    #[cfg(test)]
    fn f32_values_mut_v1(&mut self, span: TapeSpanV1) -> &mut [f32] {
        span.values_mut_v1(&mut self.f32_arena)
    }

    fn usize_values_v1(&self, span: TapeSpanV1) -> &[usize] {
        span.values_v1(&self.usize_arena)
    }

    fn object_card_ids_v1(&self) -> &[usize] {
        self.usize_values_v1(self.object_card_ids)
    }

    fn object_groups_v1(&self) -> &[usize] {
        self.usize_values_v1(self.object_groups)
    }

    fn edge_source_indices_v1(&self) -> &[usize] {
        self.usize_values_v1(self.edge_source_indices)
    }

    fn edge_target_indices_v1(&self) -> &[usize] {
        self.usize_values_v1(self.edge_target_indices)
    }

    fn action_ref_action_indices_v1(&self) -> &[usize] {
        self.usize_values_v1(self.action_ref_action_indices)
    }

    fn action_ref_node_indices_v1(&self) -> &[usize] {
        self.usize_values_v1(self.action_ref_node_indices)
    }

    fn logits_v1(&self) -> &[f32] {
        self.f32_values_v1(self.logits)
    }

    #[cfg(test)]
    fn logits_mut_v1(&mut self) -> &mut [f32] {
        let logits = self.logits;
        self.f32_values_mut_v1(logits)
    }

    fn value_v1(&self) -> f32 {
        self.f32_values_v1(self.value)[0]
    }
}

/// Scorer-owned, update-local forward state.  The type is deliberately
/// opaque outside this module: callers may move and borrow it, but cannot
/// rewrite activations or detach it from the model generation that created it.
pub(crate) struct NativePolicyPackedForwardTapeV1 {
    model_generation_sha256: Arc<str>,
    tape: DecisionTapeV1,
    #[cfg(test)]
    lifetime_probe: Option<Arc<()>>,
}

impl std::fmt::Debug for NativePolicyPackedForwardTapeV1 {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativePolicyPackedForwardTapeV1")
            .field("model_generation_sha256", &self.model_generation_sha256)
            .field("action_count", &self.tape.logits_v1().len())
            .finish_non_exhaustive()
    }
}

impl NativePolicyPackedForwardTapeV1 {
    pub(crate) fn logits_v1(&self) -> &[f32] {
        self.tape.logits_v1()
    }

    pub(crate) fn value_v1(&self) -> f32 {
        self.tape.value_v1()
    }

    #[cfg(test)]
    pub(crate) fn corrupt_model_generation_for_test_v1(&mut self) {
        let mut corrupted = self.model_generation_sha256.to_string();
        let replacement = if corrupted.starts_with('0') { "1" } else { "0" };
        corrupted.replace_range(0..1, replacement);
        self.model_generation_sha256 = Arc::from(corrupted);
    }

    #[cfg(test)]
    pub(crate) fn corrupt_logit_for_test_v1(&mut self, index: usize) -> Result<(), ()> {
        let logit = self.tape.logits_mut_v1().get_mut(index).ok_or(())?;
        *logit = f32::from_bits(logit.to_bits() ^ 1);
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn corrupt_non_selected_logit_for_test_v1(&mut self, selected: usize) -> bool {
        let index = match (0..self.tape.logits_v1().len()).find(|index| *index != selected) {
            Some(index) => index,
            None => return false,
        };
        self.corrupt_logit_for_test_v1(index).is_ok()
    }

    #[cfg(test)]
    pub(crate) fn corrupt_value_for_test_v1(&mut self) {
        let value_span = self.tape.value;
        let value = self.tape.f32_values_mut_v1(value_span);
        value[0] = f32::from_bits(value[0].to_bits() ^ 1);
    }
}

/// One immutable parameter snapshot is shared by every scorer forward in an
/// update. This avoids a parameter clone per scored decision and retains the
/// exact rollout-time activations for backward. Learning still performs its
/// separately owned output-validation forward from canonical encoded input.
pub(crate) struct NativePolicyPackedForwardBuilderV1 {
    parameters: Arc<[NativeNamedParameterV1]>,
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    model_generation_sha256: Arc<str>,
    #[cfg(test)]
    lifetime_probe: Option<Arc<()>>,
    #[cfg(test)]
    forward_call_count: Arc<AtomicU64>,
}

impl NativePolicyPackedForwardBuilderV1 {
    pub(crate) fn from_model_v1(
        model: &NativePolicyValueNetV1,
    ) -> Result<Self, NativePolicyTrainErrorV1> {
        let parameters = model.parameter_snapshot_v1();
        validate_parameter_manifest(&parameters)?;
        Ok(Self {
            parameters: Arc::from(parameters),
            config: model.config_v1(),
            model_generation_sha256: Arc::from(model.parameter_manifest_sha256_v1()),
            #[cfg(test)]
            lifetime_probe: None,
            #[cfg(test)]
            forward_call_count: Arc::new(AtomicU64::new(0)),
        })
    }

    pub(crate) fn forward_v1(
        &self,
        encoded: NativeEncodedDecisionViewV1<'_>,
    ) -> Result<NativePolicyPackedForwardTapeV1, NativePolicyTrainErrorV1> {
        let tape = forward_with_tape(
            self.parameters.as_ref(),
            self.config,
            encoded,
            TrainingMathV1::PlatformLibm,
        )?;
        #[cfg(test)]
        self.forward_call_count.fetch_add(1, Ordering::SeqCst);
        Ok(NativePolicyPackedForwardTapeV1 {
            model_generation_sha256: self.model_generation_sha256.clone(),
            tape,
            #[cfg(test)]
            lifetime_probe: self.lifetime_probe.clone(),
        })
    }

    #[cfg(test)]
    fn with_lifetime_probe_for_test_v1(mut self, probe: Arc<()>) -> Self {
        self.lifetime_probe = Some(probe);
        self
    }

    #[cfg(test)]
    pub(crate) fn forward_call_count_for_test_v1(&self) -> u64 {
        self.forward_call_count.load(Ordering::SeqCst)
    }
}

enum DecisionTapeSourceV1<'a> {
    Owned(Box<DecisionTapeV1>),
    Packed(&'a DecisionTapeV1),
}

impl Deref for DecisionTapeSourceV1<'_> {
    type Target = DecisionTapeV1;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Owned(tape) => tape,
            Self::Packed(tape) => tape,
        }
    }
}

struct SelectedDecisionTapeV1<'a> {
    tape: DecisionTapeSourceV1<'a>,
    selected_action_index: usize,
    log_probabilities: Vec<f32>,
}

struct GroupTapeV1<'a> {
    tapes: Vec<SelectedDecisionTapeV1<'a>>,
    advantage: f32,
    value_error: f32,
    /// W5's policy-gradient mask (`w5-xact-v1`); `None` on every other path.
    policy_mask: Option<GroupPolicyMaskV1>,
}

/// W5 (`w5-xact-v1`): which substeps of a group take no policy gradient
/// (the search played them), and the policy-gradient denominator, the number
/// of groups with at least one unmasked substep. The value term keeps the
/// group count.
struct GroupPolicyMaskV1 {
    masked: Vec<bool>,
    denominator: f32,
}

impl GroupTapeV1<'_> {
    /// The gradient of the policy loss at substep `substep`'s selected
    /// log-probability. Without a mask this is `-advantage / group_count`,
    /// exactly as every path computes it.
    fn d_joint_log_probability_v1(&self, substep: usize, group_count: f32) -> f32 {
        match &self.policy_mask {
            None => -self.advantage / group_count,
            Some(mask) if mask.masked[substep] => 0.0,
            Some(mask) => -self.advantage / mask.denominator,
        }
    }
}

/// Update-local scratch only. Buffers are zeroed or overwritten before every
/// use; no activation, gradient contribution, or optimizer state crosses a
/// decision. Reuse removes allocator traffic without changing any arithmetic
/// loop or the pinned reverse group/substep/action accumulation order.
#[derive(Default)]
struct ReverseWorkspaceV1 {
    grad_output: Vec<f32>,
    d_logits: Vec<f32>,
    decision: ReverseDecisionWorkspaceV1,
}

#[derive(Default)]
struct ReverseDecisionWorkspaceV1 {
    d_scorer_hidden: Vec<f32>,
    d_scorer_input: Vec<f32>,
    d_state_hidden: Vec<f32>,
    d_action_hidden: Vec<f32>,
    d_value_hidden: Vec<f32>,
    d_state_value: Vec<f32>,
    d_action_input: Vec<f32>,
    d_action_ref_pooled: Vec<f32>,
    d_object_hidden: Vec<f32>,
    d_action_ref_hidden: Vec<f32>,
    d_action_ref_input: Vec<f32>,
    d_state_input: Vec<f32>,
    d_node_input: Vec<f32>,
    d_object_base: Vec<f32>,
    d_edge_pooled: Vec<f32>,
    d_edge_hidden: Vec<f32>,
    d_edge_input: Vec<f32>,
    d_object_input: Vec<f32>,
    two_layer_second_pre: Vec<f32>,
    two_layer_first_output: Vec<f32>,
    d_pairing_message: Vec<f32>,
    d_pairing_hidden: Vec<f32>,
    d_pairing_input: Vec<f32>,
}

fn forward_with_tape(
    parameters: &[NativeNamedParameterV1],
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    encoded: NativeEncodedDecisionViewV1<'_>,
    math: TrainingMathV1,
) -> Result<DecisionTapeV1, NativePolicyTrainErrorV1> {
    forward_with_tape_dims_v1::<Net8DimsV1>(parameters, config, encoded, math)
}

/// [`forward_with_tape`] at the dims `D`.
fn forward_with_tape_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    encoded: NativeEncodedDecisionViewV1<'_>,
    math: TrainingMathV1,
) -> Result<DecisionTapeV1, NativePolicyTrainErrorV1> {
    forward_with_tape_input_major_dims_v1::<D>(parameters, None, config, encoded, math)
}

/// Tests only: the wide train step's tape forward of `encoded` under the
/// platform libm, as (logits, value). The update's replay demands that the
/// wide play policy's forward equals it bit for bit.
#[cfg(test)]
pub(crate) fn wide_tape_scores_for_test_v1(
    model: &NativePolicyValueNetWideV1,
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    encoded: NativeEncodedDecisionViewV1<'_>,
) -> (Vec<f32>, f32) {
    let parameters = model.parameter_snapshot_wide_v1();
    let tape = forward_with_tape_dims_v1::<Net8W128DimsV1>(
        &parameters,
        config,
        encoded,
        TrainingMathV1::PlatformLibm,
    )
    .unwrap();
    (tape.logits_v1().to_vec(), tape.value_v1())
}

/// `forward_with_tape`, with the hidden-width layers' rows on the vectorized
/// kernel when `input_major` holds the parameters' input-major weights. The
/// tape's bits are the same either way.
fn forward_with_tape_input_major_v1(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    encoded: NativeEncodedDecisionViewV1<'_>,
    math: TrainingMathV1,
) -> Result<DecisionTapeV1, NativePolicyTrainErrorV1> {
    forward_with_tape_input_major_dims_v1::<Net8DimsV1>(
        parameters,
        input_major,
        config,
        encoded,
        math,
    )
}

/// [`forward_with_tape_input_major_v1`] at the dims `D`.
fn forward_with_tape_input_major_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    config: crate::native_policy_value_net_v1::NativePolicyValueModelConfigV1,
    encoded: NativeEncodedDecisionViewV1<'_>,
    math: TrainingMathV1,
) -> Result<DecisionTapeV1, NativePolicyTrainErrorV1> {
    #[cfg(test)]
    FORWARD_WITH_TAPE_CALL_COUNT_V1.with(|count| count.set(count.get() + 1));
    let counts = encoded.validate(config)?;
    // The V8 inclusion net (`v8_inclusion_v1`) widens the action rows and adds
    // the pairing path, whose four tensors follow net-8's 33.
    let action_feature_dim = config.action_feature_dim;
    let pairing_rows = encoded.pairing_node_indices.len() / 2;
    // The FlatV9 net (`v9_cube_v1`) also widens the object and state rows.
    let (object_feature_dim, state_dim) = (config.object_feature_dim, config.state_dim);
    let variant = NetVariantV1::of_architecture_v1(config.model_architecture_version);
    let v8 = variant.has_v8_inputs_v1();
    if v8 != (parameters.len() == V8_PARAMETER_TENSOR_COUNT_V1)
        || (!v8 && pairing_rows != 0)
        || variant != NetVariantV1::of_manifest_v1(parameters)
    {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let capacities = DecisionTapeArenaCapacityV1::checked_layout_dims_v1::<D>(
        counts,
        action_feature_dim,
        pairing_rows,
        object_feature_dim,
        state_dim,
    )?;
    let mut f32_arena = Vec::with_capacity(capacities.f32_count);
    let mut usize_arena = Vec::with_capacity(capacities.usize_count);
    let object_card_ids = append_usize_casts_v1(&mut usize_arena, encoded.object_card_ids)?;
    let object_groups = append_usize_casts_v1(&mut usize_arena, encoded.object_groups)?;
    let edge_source_indices = append_usize_casts_v1(&mut usize_arena, encoded.edge_source_indices)?;
    let edge_target_indices = append_usize_casts_v1(&mut usize_arena, encoded.edge_target_indices)?;
    let action_ref_action_indices =
        append_usize_casts_v1(&mut usize_arena, encoded.action_ref_action_indices)?;
    let action_ref_node_indices =
        append_usize_casts_v1(&mut usize_arena, encoded.action_ref_node_indices)?;

    let embedding = &parameters[CARD_EMBEDDING].values;
    let object_input_start = f32_arena.len();
    for (object, token) in object_card_ids
        .values_v1(&usize_arena)
        .iter()
        .copied()
        .enumerate()
    {
        let feature_begin = object * object_feature_dim;
        append_external_f32_v1(
            &mut f32_arena,
            &encoded.object_features[feature_begin..feature_begin + object_feature_dim],
        )?;
        let embedding_begin = token * D::CARD_EMBEDDING;
        append_external_f32_v1(
            &mut f32_arena,
            &embedding[embedding_begin..embedding_begin + D::CARD_EMBEDDING],
        )?;
    }
    let object_input =
        TapeSpanV1::checked_v1(object_input_start, f32_arena.len() - object_input_start)?;
    let object_encoder = two_layer_forward_into_arena_dims_v1::<D>(
        parameters,
        input_major,
        object_spec_v1::<D>(object_feature_dim),
        object_input,
        counts.object_count,
        &mut f32_arena,
        math,
    )?;

    let mut pooling_scratch = Vec::with_capacity(capacities.scratch_f32_count);
    resize_tape_scratch_v1(
        &mut pooling_scratch,
        counts.object_count * D::HIDDEN,
        capacities.scratch_f32_count,
    )?;
    let edge_encoder = if counts.edge_count == 0 {
        None
    } else {
        let edge_input_start = f32_arena.len();
        for edge in 0..counts.edge_count {
            let feature_begin = edge * EDGE_FEATURE_DIM_V1;
            append_external_f32_v1(
                &mut f32_arena,
                &encoded.edge_features[feature_begin..feature_begin + EDGE_FEATURE_DIM_V1],
            )?;
            let source_begin = edge_source_indices.values_v1(&usize_arena)[edge] * D::HIDDEN;
            append_arena_f32_v1(
                &mut f32_arena,
                object_encoder
                    .second_output
                    .checked_subspan_v1(source_begin, D::HIDDEN)?,
            )?;
            let target_begin = edge_target_indices.values_v1(&usize_arena)[edge] * D::HIDDEN;
            append_arena_f32_v1(
                &mut f32_arena,
                object_encoder
                    .second_output
                    .checked_subspan_v1(target_begin, D::HIDDEN)?,
            )?;
        }
        let edge_input =
            TapeSpanV1::checked_v1(edge_input_start, f32_arena.len() - edge_input_start)?;
        let tape = two_layer_forward_into_arena_dims_v1::<D>(
            parameters,
            input_major,
            D::EDGE_SPEC,
            edge_input,
            counts.edge_count,
            &mut f32_arena,
            math,
        )?;
        add_indexed_rows_dims_v1::<D>(
            &mut pooling_scratch,
            tape.second_output.values_v1(&f32_arena),
            edge_source_indices.values_v1(&usize_arena),
        );
        add_indexed_rows_dims_v1::<D>(
            &mut pooling_scratch,
            tape.second_output.values_v1(&f32_arena),
            edge_target_indices.values_v1(&usize_arena),
        );
        Some(tape)
    };
    let pairing = if pairing_rows == 0 {
        None
    } else {
        let pairs = append_usize_casts_v1(&mut usize_arena, encoded.pairing_node_indices)?;
        let input_start = f32_arena.len();
        for &node in pairs.values_v1(&usize_arena) {
            append_arena_f32_v1(
                &mut f32_arena,
                object_encoder
                    .second_output
                    .checked_subspan_v1(node * D::HIDDEN, D::HIDDEN)?,
            )?;
        }
        let input = TapeSpanV1::checked_v1(input_start, f32_arena.len() - input_start)?;
        let hidden = linear_forward_into_arena_v1(
            parameters,
            input_major,
            PAIRING_FIRST_WEIGHT_V1,
            PAIRING_FIRST_BIAS_V1,
            input,
            pairing_rows,
            2 * D::HIDDEN,
            D::HIDDEN,
            &mut f32_arena,
        )?;
        tanh_span_in_place_v1(&mut f32_arena, hidden, math);
        let message = linear_forward_into_arena_v1(
            parameters,
            input_major,
            PAIRING_SECOND_WEIGHT_V1,
            PAIRING_SECOND_BIAS_V1,
            hidden,
            pairing_rows,
            D::HIDDEN,
            D::HIDDEN,
            &mut f32_arena,
        )?;
        // The inference forward's guarded adds, in its order: each row's
        // blocker, then its attacker.
        for (pair, row) in pairs
            .values_v1(&usize_arena)
            .chunks_exact(2)
            .zip(message.values_v1(&f32_arena).chunks_exact(D::HIDDEN))
        {
            for &node in pair {
                add_nonzero_message_v1(
                    &mut pooling_scratch[node * D::HIDDEN..(node + 1) * D::HIDDEN],
                    row,
                );
            }
        }
        Some(PairingTapeV1 {
            pairs,
            input,
            hidden,
            message,
            rows: pairing_rows,
        })
    };

    let node_input_start = f32_arena.len();
    for object in 0..counts.object_count {
        let begin = object * D::HIDDEN;
        append_arena_f32_v1(
            &mut f32_arena,
            object_encoder
                .second_output
                .checked_subspan_v1(begin, D::HIDDEN)?,
        )?;
        append_external_f32_v1(&mut f32_arena, &pooling_scratch[begin..begin + D::HIDDEN])?;
    }
    let node_input = TapeSpanV1::checked_v1(node_input_start, f32_arena.len() - node_input_start)?;
    let node_update = two_layer_forward_into_arena_dims_v1::<D>(
        parameters,
        input_major,
        D::NODE_SPEC,
        node_input,
        counts.object_count,
        &mut f32_arena,
        math,
    )?;

    resize_tape_scratch_v1(
        &mut pooling_scratch,
        OBJECT_GROUP_COUNT_V1 * D::HIDDEN,
        capacities.scratch_f32_count,
    )?;
    add_indexed_rows_dims_v1::<D>(
        &mut pooling_scratch,
        node_update.second_output.values_v1(&f32_arena),
        object_groups.values_v1(&usize_arena),
    );
    let state_input_start = f32_arena.len();
    append_external_f32_v1(&mut f32_arena, encoded.state)?;
    append_external_f32_v1(&mut f32_arena, &pooling_scratch)?;
    let state_input =
        TapeSpanV1::checked_v1(state_input_start, f32_arena.len() - state_input_start)?;
    let state_encoder = two_layer_forward_into_arena_dims_v1::<D>(
        parameters,
        input_major,
        state_spec_v1::<D>(state_dim),
        state_input,
        1,
        &mut f32_arena,
        math,
    )?;

    resize_tape_scratch_v1(
        &mut pooling_scratch,
        counts.action_count * D::HIDDEN,
        capacities.scratch_f32_count,
    )?;
    let action_ref_encoder = if counts.action_ref_count == 0 {
        None
    } else {
        let action_ref_input_start = f32_arena.len();
        for (action_ref, node_index) in action_ref_node_indices
            .values_v1(&usize_arena)
            .iter()
            .copied()
            .enumerate()
        {
            let feature_begin = action_ref * ACTION_REF_FEATURE_DIM_V1;
            append_external_f32_v1(
                &mut f32_arena,
                &encoded.action_ref_features
                    [feature_begin..feature_begin + ACTION_REF_FEATURE_DIM_V1],
            )?;
            let node_begin = node_index * D::HIDDEN;
            append_arena_f32_v1(
                &mut f32_arena,
                node_update
                    .second_output
                    .checked_subspan_v1(node_begin, D::HIDDEN)?,
            )?;
        }
        let action_ref_input = TapeSpanV1::checked_v1(
            action_ref_input_start,
            f32_arena.len() - action_ref_input_start,
        )?;
        let tape = two_layer_forward_into_arena_dims_v1::<D>(
            parameters,
            input_major,
            D::ACTION_REF_SPEC,
            action_ref_input,
            counts.action_ref_count,
            &mut f32_arena,
            math,
        )?;
        add_indexed_rows_dims_v1::<D>(
            &mut pooling_scratch,
            tape.second_output.values_v1(&f32_arena),
            action_ref_action_indices.values_v1(&usize_arena),
        );
        Some(tape)
    };

    let action_input_start = f32_arena.len();
    for action in 0..counts.action_count {
        let feature_begin = action * action_feature_dim;
        append_external_f32_v1(
            &mut f32_arena,
            &encoded.action_features[feature_begin..feature_begin + action_feature_dim],
        )?;
        let pooled_begin = action * D::HIDDEN;
        append_external_f32_v1(
            &mut f32_arena,
            &pooling_scratch[pooled_begin..pooled_begin + D::HIDDEN],
        )?;
    }
    let action_input =
        TapeSpanV1::checked_v1(action_input_start, f32_arena.len() - action_input_start)?;
    // The V8 include column adds only nonzero products
    // (`v8_inclusion_v1::add_nonzero_products_v1`); the backward takes its
    // full derivative.
    let action_encoder = two_layer_forward_into_arena_guarded_dims_v1::<D>(
        parameters,
        input_major,
        action_spec_v1::<D>(action_feature_dim),
        action_input,
        counts.action_count,
        &mut f32_arena,
        math,
        include_guard_v1(action_feature_dim),
    )?;

    let scorer_input_start = f32_arena.len();
    for action in 0..counts.action_count {
        append_arena_f32_v1(&mut f32_arena, state_encoder.second_output)?;
        let action_begin = action * D::HIDDEN;
        append_arena_f32_v1(
            &mut f32_arena,
            action_encoder
                .second_output
                .checked_subspan_v1(action_begin, D::HIDDEN)?,
        )?;
    }
    let scorer_input =
        TapeSpanV1::checked_v1(scorer_input_start, f32_arena.len() - scorer_input_start)?;
    let scorer_hidden = linear_forward_into_arena_v1(
        parameters,
        input_major,
        SCORER_FIRST_WEIGHT,
        SCORER_FIRST_BIAS,
        scorer_input,
        counts.action_count,
        D::SCORER_INPUT,
        D::HIDDEN,
        &mut f32_arena,
    )?;
    tanh_span_in_place_v1(&mut f32_arena, scorer_hidden, math);
    let logits = linear_forward_into_arena_v1(
        parameters,
        input_major,
        SCORER_SECOND_WEIGHT,
        SCORER_SECOND_BIAS,
        scorer_hidden,
        counts.action_count,
        D::HIDDEN,
        1,
        &mut f32_arena,
    )?;

    let value_hidden = linear_forward_into_arena_v1(
        parameters,
        input_major,
        VALUE_FIRST_WEIGHT,
        VALUE_FIRST_BIAS,
        state_encoder.second_output,
        1,
        D::HIDDEN,
        D::HIDDEN,
        &mut f32_arena,
    )?;
    tanh_span_in_place_v1(&mut f32_arena, value_hidden, math);
    let value = linear_forward_into_arena_v1(
        parameters,
        input_major,
        VALUE_SECOND_WEIGHT,
        VALUE_SECOND_BIAS,
        value_hidden,
        1,
        D::HIDDEN,
        1,
        &mut f32_arena,
    )?;
    validate_finite_slice("forward_logits", logits.values_v1(&f32_arena))?;
    finite_scalar("forward_value", 0, value.values_v1(&f32_arena)[0])?;
    if f32_arena.len() != capacities.f32_count || usize_arena.len() != capacities.usize_count {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }

    Ok(DecisionTapeV1 {
        hidden_dim: D::HIDDEN,
        action_feature_dim,
        object_feature_dim,
        state_dim,
        pairing,
        f32_arena,
        usize_arena,
        object_card_ids,
        object_groups,
        edge_source_indices,
        edge_target_indices,
        action_ref_action_indices,
        action_ref_node_indices,
        object_encoder,
        edge_encoder,
        node_update,
        state_encoder,
        action_ref_encoder,
        action_encoder,
        scorer_input,
        scorer_hidden,
        value_hidden,
        logits,
        value,
    })
}

/// Receives each layer of `reverse_decision_into_v1`. `linear_v1` must leave
/// `d_input` exactly as `linear_backward_into` does; the parameter-gradient
/// terms are either added at once or kept for an exact later replay
/// (`exact_parallel_backward_v1`).
trait ReverseGradientSinkV1<'t> {
    #[allow(clippy::too_many_arguments)]
    fn linear_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
        weight_index: usize,
        bias_index: usize,
        input: &'t [f32],
        rows: usize,
        input_dim: usize,
        output_dim: usize,
        d_output: &[f32],
        d_input: &mut Vec<f32>,
    ) -> Result<(), NativePolicyTrainErrorV1>;

    /// [`Self::linear_v1`] for a caller that reads every `d_input` row only
    /// from column `first_read` on. A sink may leave the columns before it
    /// at zero instead of computing them.
    #[allow(clippy::too_many_arguments)]
    fn linear_read_from_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
        weight_index: usize,
        bias_index: usize,
        input: &'t [f32],
        rows: usize,
        input_dim: usize,
        output_dim: usize,
        d_output: &[f32],
        first_read: usize,
        d_input: &mut Vec<f32>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        let _ = first_read;
        self.linear_v1(
            parameters,
            weight_index,
            bias_index,
            input,
            rows,
            input_dim,
            output_dim,
            d_output,
            d_input,
        )
    }

    /// Each object's card-embedding row receives the embedding part of that
    /// object's `d_object_input` row; padding token 0 receives nothing.
    /// `object_feature_dim` is the tape's object width: each object row of
    /// `d_object_input` is its features, then its embedding.
    fn card_embedding_dims_v1<D: NetDimsV1>(
        &mut self,
        object_card_ids: &'t [usize],
        d_object_input: &[f32],
        object_feature_dim: usize,
    );

    /// [`Self::card_embedding_dims_v1`] at `Net8DimsV1`.
    fn card_embedding_v1(&mut self, object_card_ids: &'t [usize], d_object_input: &[f32]) {
        self.card_embedding_dims_v1::<Net8DimsV1>(
            object_card_ids,
            d_object_input,
            OBJECT_FEATURE_DIM_V1,
        );
    }
}

/// The sequential backward: each term is added to `gradients` when computed.
struct AccumulateGradientsV1<'g>(&'g mut [Vec<f32>]);

impl<'t> ReverseGradientSinkV1<'t> for AccumulateGradientsV1<'_> {
    fn linear_v1(
        &mut self,
        parameters: &[NativeNamedParameterV1],
        weight_index: usize,
        bias_index: usize,
        input: &'t [f32],
        rows: usize,
        input_dim: usize,
        output_dim: usize,
        d_output: &[f32],
        d_input: &mut Vec<f32>,
    ) -> Result<(), NativePolicyTrainErrorV1> {
        linear_backward_into(
            parameters,
            self.0,
            weight_index,
            bias_index,
            input,
            rows,
            input_dim,
            output_dim,
            d_output,
            d_input,
        )
    }

    fn card_embedding_dims_v1<D: NetDimsV1>(
        &mut self,
        object_card_ids: &'t [usize],
        d_object_input: &[f32],
        object_feature_dim: usize,
    ) {
        let stride = object_spec_v1::<D>(object_feature_dim).input_dim;
        for (object, token) in object_card_ids.iter().copied().enumerate() {
            if token == 0 {
                continue;
            }
            let source = object * stride + object_feature_dim;
            let destination = token * D::CARD_EMBEDDING;
            for embedding in 0..D::CARD_EMBEDDING {
                self.0[CARD_EMBEDDING][destination + embedding] +=
                    d_object_input[source + embedding];
            }
        }
    }
}

fn reverse_decision(
    parameters: &[NativeNamedParameterV1],
    gradients: &mut [Vec<f32>],
    tape: &DecisionTapeV1,
    d_logits: &[f32],
    d_value: f32,
    workspace: &mut ReverseDecisionWorkspaceV1,
) -> Result<(), NativePolicyTrainErrorV1> {
    reverse_decision_dims_v1::<Net8DimsV1>(
        parameters, gradients, tape, d_logits, d_value, workspace,
    )
}

/// [`reverse_decision`] at the dims `D`.
fn reverse_decision_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    gradients: &mut [Vec<f32>],
    tape: &DecisionTapeV1,
    d_logits: &[f32],
    d_value: f32,
    workspace: &mut ReverseDecisionWorkspaceV1,
) -> Result<(), NativePolicyTrainErrorV1> {
    reverse_decision_into_dims_v1::<D>(
        parameters,
        &mut AccumulateGradientsV1(gradients),
        tape,
        d_logits,
        d_value,
        workspace,
    )
}

fn reverse_decision_into_v1<'t>(
    parameters: &[NativeNamedParameterV1],
    sink: &mut impl ReverseGradientSinkV1<'t>,
    tape: &'t DecisionTapeV1,
    d_logits: &[f32],
    d_value: f32,
    workspace: &mut ReverseDecisionWorkspaceV1,
) -> Result<(), NativePolicyTrainErrorV1> {
    reverse_decision_into_dims_v1::<Net8DimsV1>(
        parameters, sink, tape, d_logits, d_value, workspace,
    )
}

/// [`reverse_decision_into_v1`] at the dims `D`. A tape another width
/// recorded is refused before any arithmetic.
fn reverse_decision_into_dims_v1<'t, D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    sink: &mut impl ReverseGradientSinkV1<'t>,
    tape: &'t DecisionTapeV1,
    d_logits: &[f32],
    d_value: f32,
    workspace: &mut ReverseDecisionWorkspaceV1,
) -> Result<(), NativePolicyTrainErrorV1> {
    if tape.hidden_dim != D::HIDDEN {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let logits = tape.logits_v1();
    let object_card_ids = tape.object_card_ids_v1();
    let object_groups = tape.object_groups_v1();
    let edge_source_indices = tape.edge_source_indices_v1();
    let edge_target_indices = tape.edge_target_indices_v1();
    let action_ref_action_indices = tape.action_ref_action_indices_v1();
    let action_ref_node_indices = tape.action_ref_node_indices_v1();
    let action_count = logits.len();
    if d_logits.len() != action_count {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let object_count = object_card_ids.len();
    let ReverseDecisionWorkspaceV1 {
        d_scorer_hidden,
        d_scorer_input,
        d_state_hidden,
        d_action_hidden,
        d_value_hidden,
        d_state_value,
        d_action_input,
        d_action_ref_pooled,
        d_object_hidden,
        d_action_ref_hidden,
        d_action_ref_input,
        d_state_input,
        d_node_input,
        d_object_base,
        d_edge_pooled,
        d_edge_hidden,
        d_edge_input,
        d_object_input,
        two_layer_second_pre,
        two_layer_first_output,
        d_pairing_message,
        d_pairing_hidden,
        d_pairing_input,
    } = workspace;
    let action_encoder_input = tape.action_feature_dim + D::HIDDEN;

    sink.linear_v1(
        parameters,
        SCORER_SECOND_WEIGHT,
        SCORER_SECOND_BIAS,
        tape.f32_values_v1(tape.scorer_hidden),
        action_count,
        D::HIDDEN,
        1,
        d_logits,
        d_scorer_hidden,
    )?;
    #[cfg(test)]
    record_train_step_v1(|capture| {
        capture.upstream.push(TanhUpstreamCaptureV1 {
            weight_index: SCORER_FIRST_WEIGHT,
            d_activation: d_scorer_hidden.to_vec(),
        });
    });
    apply_tanh_gradient(tape.f32_values_v1(tape.scorer_hidden), d_scorer_hidden)?;
    sink.linear_v1(
        parameters,
        SCORER_FIRST_WEIGHT,
        SCORER_FIRST_BIAS,
        tape.f32_values_v1(tape.scorer_input),
        action_count,
        D::SCORER_INPUT,
        D::HIDDEN,
        d_scorer_hidden,
        d_scorer_input,
    )?;
    resize_zeroed_v1(d_state_hidden, D::HIDDEN);
    resize_zeroed_v1(d_action_hidden, action_count * D::HIDDEN);
    for action in 0..action_count {
        let source = action * D::SCORER_INPUT;
        for hidden in 0..D::HIDDEN {
            d_state_hidden[hidden] += d_scorer_input[source + hidden];
            d_action_hidden[action * D::HIDDEN + hidden] =
                d_scorer_input[source + D::HIDDEN + hidden];
        }
    }

    let d_value_output = [d_value];
    sink.linear_v1(
        parameters,
        VALUE_SECOND_WEIGHT,
        VALUE_SECOND_BIAS,
        tape.f32_values_v1(tape.value_hidden),
        1,
        D::HIDDEN,
        1,
        &d_value_output,
        d_value_hidden,
    )?;
    #[cfg(test)]
    record_train_step_v1(|capture| {
        capture.upstream.push(TanhUpstreamCaptureV1 {
            weight_index: VALUE_FIRST_WEIGHT,
            d_activation: d_value_hidden.to_vec(),
        });
    });
    apply_tanh_gradient(tape.f32_values_v1(tape.value_hidden), d_value_hidden)?;
    sink.linear_v1(
        parameters,
        VALUE_FIRST_WEIGHT,
        VALUE_FIRST_BIAS,
        tape.f32_values_v1(tape.state_encoder.second_output),
        1,
        D::HIDDEN,
        D::HIDDEN,
        d_value_hidden,
        d_state_value,
    )?;
    add_slices(d_state_hidden, d_state_value)?;

    two_layer_backward_into_dims_v1::<D>(
        parameters,
        sink,
        action_spec_v1::<D>(tape.action_feature_dim),
        &tape.f32_arena,
        &tape.action_encoder,
        d_action_hidden,
        two_layer_second_pre,
        two_layer_first_output,
        // Read below from the pooled action references on.
        tape.action_feature_dim,
        d_action_input,
    )?;
    resize_zeroed_v1(d_action_ref_pooled, action_count * D::HIDDEN);
    for action in 0..action_count {
        let source = action * action_encoder_input + tape.action_feature_dim;
        let destination = action * D::HIDDEN;
        d_action_ref_pooled[destination..destination + D::HIDDEN]
            .copy_from_slice(&d_action_input[source..source + D::HIDDEN]);
    }

    resize_zeroed_v1(d_object_hidden, object_count * D::HIDDEN);
    if let Some(action_ref_tape) = &tape.action_ref_encoder {
        let action_ref_count = action_ref_action_indices.len();
        resize_zeroed_v1(d_action_ref_hidden, action_ref_count * D::HIDDEN);
        for (action_ref, &action_index) in action_ref_action_indices.iter().enumerate() {
            let source = action_index * D::HIDDEN;
            let destination = action_ref * D::HIDDEN;
            d_action_ref_hidden[destination..destination + D::HIDDEN]
                .copy_from_slice(&d_action_ref_pooled[source..source + D::HIDDEN]);
        }
        two_layer_backward_into_dims_v1::<D>(
            parameters,
            sink,
            D::ACTION_REF_SPEC,
            &tape.f32_arena,
            action_ref_tape,
            d_action_ref_hidden,
            two_layer_second_pre,
            two_layer_first_output,
            // Read below from the referenced node on.
            ACTION_REF_FEATURE_DIM_V1,
            d_action_ref_input,
        )?;
        for (action_ref, &node_index) in action_ref_node_indices.iter().enumerate() {
            let source = action_ref * D::ACTION_REF_ENCODER_INPUT + ACTION_REF_FEATURE_DIM_V1;
            let destination = node_index * D::HIDDEN;
            for hidden in 0..D::HIDDEN {
                d_object_hidden[destination + hidden] += d_action_ref_input[source + hidden];
            }
        }
    }

    two_layer_backward_into_dims_v1::<D>(
        parameters,
        sink,
        state_spec_v1::<D>(tape.state_dim),
        &tape.f32_arena,
        &tape.state_encoder,
        d_state_hidden,
        two_layer_second_pre,
        two_layer_first_output,
        // Read below from the pooled object groups on.
        tape.state_dim,
        d_state_input,
    )?;
    for (object, group) in object_groups.iter().copied().enumerate() {
        let source = tape.state_dim + group * D::HIDDEN;
        let destination = object * D::HIDDEN;
        for hidden in 0..D::HIDDEN {
            d_object_hidden[destination + hidden] += d_state_input[source + hidden];
        }
    }

    two_layer_backward_into_dims_v1::<D>(
        parameters,
        sink,
        D::NODE_SPEC,
        &tape.f32_arena,
        &tape.node_update,
        d_object_hidden,
        two_layer_second_pre,
        two_layer_first_output,
        // Every column is read below.
        0,
        d_node_input,
    )?;
    resize_zeroed_v1(d_object_base, object_count * D::HIDDEN);
    resize_zeroed_v1(d_edge_pooled, object_count * D::HIDDEN);
    for object in 0..object_count {
        let source = object * D::NODE_UPDATE_INPUT;
        let destination = object * D::HIDDEN;
        d_object_base[destination..destination + D::HIDDEN]
            .copy_from_slice(&d_node_input[source..source + D::HIDDEN]);
        d_edge_pooled[destination..destination + D::HIDDEN]
            .copy_from_slice(&d_node_input[source + D::HIDDEN..source + D::NODE_UPDATE_INPUT]);
    }

    if let Some(edge_tape) = &tape.edge_encoder {
        let edge_count = edge_source_indices.len();
        resize_zeroed_v1(d_edge_hidden, edge_count * D::HIDDEN);
        for edge in 0..edge_count {
            let destination = edge * D::HIDDEN;
            let source_row = edge_source_indices[edge] * D::HIDDEN;
            let target_row = edge_target_indices[edge] * D::HIDDEN;
            for hidden in 0..D::HIDDEN {
                d_edge_hidden[destination + hidden] =
                    d_edge_pooled[source_row + hidden] + d_edge_pooled[target_row + hidden];
            }
        }
        two_layer_backward_into_dims_v1::<D>(
            parameters,
            sink,
            D::EDGE_SPEC,
            &tape.f32_arena,
            edge_tape,
            d_edge_hidden,
            two_layer_second_pre,
            two_layer_first_output,
            // Read below from the source node on.
            EDGE_FEATURE_DIM_V1,
            d_edge_input,
        )?;
        for edge in 0..edge_count {
            let source = edge * D::EDGE_ENCODER_INPUT + EDGE_FEATURE_DIM_V1;
            let source_destination = edge_source_indices[edge] * D::HIDDEN;
            let target_destination = edge_target_indices[edge] * D::HIDDEN;
            for hidden in 0..D::HIDDEN {
                d_object_base[source_destination + hidden] += d_edge_input[source + hidden];
                d_object_base[target_destination + hidden] +=
                    d_edge_input[source + D::HIDDEN + hidden];
            }
        }
    }

    // The pairing path (`v8_inclusion_v1`). Each message was added into both
    // nodes' pooled messages; its gradient is the sum of theirs, as if every
    // value were added: the forward's zero guard only keeps legacy signed
    // zeros and never suppresses a gradient.
    if let Some(pairing) = &tape.pairing {
        let pairs = tape.usize_values_v1(pairing.pairs);
        resize_zeroed_v1(d_pairing_message, pairing.rows * D::HIDDEN);
        for (row, pair) in pairs.chunks_exact(2).enumerate() {
            let (blocker, attacker) = (pair[0] * D::HIDDEN, pair[1] * D::HIDDEN);
            for hidden in 0..D::HIDDEN {
                d_pairing_message[row * D::HIDDEN + hidden] =
                    d_edge_pooled[blocker + hidden] + d_edge_pooled[attacker + hidden];
            }
        }
        sink.linear_v1(
            parameters,
            PAIRING_SECOND_WEIGHT_V1,
            PAIRING_SECOND_BIAS_V1,
            tape.f32_values_v1(pairing.hidden),
            pairing.rows,
            D::HIDDEN,
            D::HIDDEN,
            d_pairing_message,
            d_pairing_hidden,
        )?;
        apply_tanh_gradient(tape.f32_values_v1(pairing.hidden), d_pairing_hidden)?;
        sink.linear_v1(
            parameters,
            PAIRING_FIRST_WEIGHT_V1,
            PAIRING_FIRST_BIAS_V1,
            tape.f32_values_v1(pairing.input),
            pairing.rows,
            2 * D::HIDDEN,
            D::HIDDEN,
            d_pairing_hidden,
            d_pairing_input,
        )?;
        for (row, pair) in pairs.chunks_exact(2).enumerate() {
            for (half, &node) in pair.iter().enumerate() {
                let source = row * 2 * D::HIDDEN + half * D::HIDDEN;
                let destination = node * D::HIDDEN;
                for hidden in 0..D::HIDDEN {
                    d_object_base[destination + hidden] += d_pairing_input[source + hidden];
                }
            }
        }
    }

    two_layer_backward_into_dims_v1::<D>(
        parameters,
        sink,
        object_spec_v1::<D>(tape.object_feature_dim),
        &tape.f32_arena,
        &tape.object_encoder,
        d_object_base,
        two_layer_second_pre,
        two_layer_first_output,
        // The card embedding's sinks read from the embedding on.
        tape.object_feature_dim,
        d_object_input,
    )?;
    sink.card_embedding_dims_v1::<D>(object_card_ids, d_object_input, tape.object_feature_dim);
    Ok(())
}

fn resize_tape_scratch_v1(
    scratch: &mut Vec<f32>,
    len: usize,
    capacity: usize,
) -> Result<(), NativePolicyTrainErrorV1> {
    if len > capacity || len > scratch.capacity() {
        return Err(decision_tape_arena_overflow_v1());
    }
    resize_zeroed_v1(scratch, len);
    Ok(())
}

fn tanh_span_in_place_v1(arena: &mut [f32], span: TapeSpanV1, math: TrainingMathV1) {
    math.tanh_in_place_v1(span.values_mut_v1(arena));
    #[cfg(test)]
    if train_step_capture_active_v1() {
        let capture = ForwardTanhCaptureV1 {
            post: span.values_v1(arena).to_vec(),
        };
        record_train_step_v1(|captures| captures.tanh.push(capture));
    }
}

fn two_layer_forward_into_arena_v1(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    spec: TwoLayerSpecV1,
    input: TapeSpanV1,
    rows: usize,
    arena: &mut Vec<f32>,
    math: TrainingMathV1,
) -> Result<TwoLayerTapeV1, NativePolicyTrainErrorV1> {
    two_layer_forward_into_arena_dims_v1::<Net8DimsV1>(
        parameters,
        input_major,
        spec,
        input,
        rows,
        arena,
        math,
    )
}

fn two_layer_forward_into_arena_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    spec: TwoLayerSpecV1,
    input: TapeSpanV1,
    rows: usize,
    arena: &mut Vec<f32>,
    math: TrainingMathV1,
) -> Result<TwoLayerTapeV1, NativePolicyTrainErrorV1> {
    two_layer_forward_into_arena_guarded_dims_v1::<D>(
        parameters,
        input_major,
        spec,
        input,
        rows,
        arena,
        math,
        None,
    )
}

/// [`two_layer_forward_into_arena_dims_v1`] with the first layer's column
/// `guard` added only where its product is nonzero.
#[allow(clippy::too_many_arguments)]
fn two_layer_forward_into_arena_guarded_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    spec: TwoLayerSpecV1,
    input: TapeSpanV1,
    rows: usize,
    arena: &mut Vec<f32>,
    math: TrainingMathV1,
    guard: Option<usize>,
) -> Result<TwoLayerTapeV1, NativePolicyTrainErrorV1> {
    let first_output = linear_forward_into_arena_guarded_v1(
        parameters,
        input_major,
        spec.first_weight,
        spec.first_bias,
        input,
        rows,
        spec.input_dim,
        D::HIDDEN,
        arena,
        guard,
    )?;
    tanh_span_in_place_v1(arena, first_output, math);
    let second_output = linear_forward_into_arena_v1(
        parameters,
        input_major,
        spec.second_weight,
        spec.second_bias,
        first_output,
        rows,
        D::HIDDEN,
        D::HIDDEN,
        arena,
    )?;
    tanh_span_in_place_v1(arena, second_output, math);
    Ok(TwoLayerTapeV1 {
        input,
        first_output,
        second_output,
        rows,
    })
}

#[allow(clippy::too_many_arguments)]
fn two_layer_backward_into<'t>(
    parameters: &[NativeNamedParameterV1],
    sink: &mut impl ReverseGradientSinkV1<'t>,
    spec: TwoLayerSpecV1,
    arena: &'t [f32],
    tape: &TwoLayerTapeV1,
    d_output: &[f32],
    d_second_pre: &mut Vec<f32>,
    d_first_output: &mut Vec<f32>,
    first_read: usize,
    d_input: &mut Vec<f32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    two_layer_backward_into_dims_v1::<Net8DimsV1>(
        parameters,
        sink,
        spec,
        arena,
        tape,
        d_output,
        d_second_pre,
        d_first_output,
        first_read,
        d_input,
    )
}

/// The backward of a two-layer encoder. The caller reads every `d_input`
/// row only from column `first_read` on (`linear_read_from_v1`).
#[allow(clippy::too_many_arguments)]
fn two_layer_backward_into_dims_v1<'t, D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    sink: &mut impl ReverseGradientSinkV1<'t>,
    spec: TwoLayerSpecV1,
    arena: &'t [f32],
    tape: &TwoLayerTapeV1,
    d_output: &[f32],
    d_second_pre: &mut Vec<f32>,
    d_first_output: &mut Vec<f32>,
    first_read: usize,
    d_input: &mut Vec<f32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    #[cfg(test)]
    record_train_step_v1(|capture| {
        capture.upstream.push(TanhUpstreamCaptureV1 {
            weight_index: spec.second_weight,
            d_activation: d_output.to_vec(),
        });
    });
    d_second_pre.clear();
    d_second_pre.extend_from_slice(d_output);
    apply_tanh_gradient(tape.second_output.values_v1(arena), d_second_pre)?;
    sink.linear_v1(
        parameters,
        spec.second_weight,
        spec.second_bias,
        tape.first_output.values_v1(arena),
        tape.rows,
        D::HIDDEN,
        D::HIDDEN,
        d_second_pre,
        d_first_output,
    )?;
    apply_tanh_gradient(tape.first_output.values_v1(arena), d_first_output)?;
    sink.linear_read_from_v1(
        parameters,
        spec.first_weight,
        spec.first_bias,
        tape.input.values_v1(arena),
        tape.rows,
        spec.input_dim,
        D::HIDDEN,
        d_first_output,
        first_read,
        d_input,
    )
}

/// Input-major copies of the learner's hidden-width weights, made once per
/// step so the forward can run their rows on the inference kernel
/// (`accumulate_input_major_row_v1`). Each output is still its bias plus the
/// products in input order, so the forward's bits are unchanged.
pub(super) struct InputMajorWeightsV1 {
    /// The architecture's hidden width (`NetDimsV1::HIDDEN`).
    hidden: usize,
    /// By parameter index, for a `[hidden, input]` weight.
    weights: Vec<Option<InputMajorWeightV1>>,
}

struct InputMajorWeightV1 {
    input_dim: usize,
    /// `weight_t[input * hidden + output]`.
    weight_t: Vec<f32>,
    /// Whether every weight is finite, which lets the row kernel pass over
    /// zero inputs (`accumulate_input_major_row_v1`).
    finite: bool,
}

impl InputMajorWeightsV1 {
    pub(super) fn of_v1(parameters: &[NativeNamedParameterV1]) -> Self {
        Self::of_dims_v1::<Net8DimsV1>(parameters)
    }

    /// [`Self::of_v1`] at the dims `D`.
    pub(super) fn of_dims_v1<D: NetDimsV1>(parameters: &[NativeNamedParameterV1]) -> Self {
        let hidden = D::HIDDEN;
        let weights = parameters
            .iter()
            .enumerate()
            .map(|(index, parameter)| match *parameter.shape.as_slice() {
                [output_dim, input_dim]
                    if output_dim == hidden
                        && index != CARD_EMBEDDING
                        && input_dim > 0
                        && parameter.values.len() == hidden * input_dim =>
                {
                    let mut weight_t = vec![0.0; parameter.values.len()];
                    for (output, row) in parameter.values.chunks_exact(input_dim).enumerate() {
                        for (input, &value) in row.iter().enumerate() {
                            weight_t[input * hidden + output] = value;
                        }
                    }
                    let finite = parameter.values.iter().all(|value| value.is_finite());
                    Some(InputMajorWeightV1 {
                        input_dim,
                        weight_t,
                        finite,
                    })
                }
                _ => None,
            })
            .collect();
        Self { hidden, weights }
    }

    /// The input-major weight for a layer with these dimensions, if held,
    /// and whether all of it is finite.
    fn get_v1(
        &self,
        weight_index: usize,
        input_dim: usize,
        output_dim: usize,
    ) -> Option<(&[f32], bool)> {
        match self.weights.get(weight_index)? {
            Some(held) if held.input_dim == input_dim && output_dim == self.hidden => {
                Some((&held.weight_t, held.finite))
            }
            _ => None,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn linear_forward_into_arena_v1(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    weight_index: usize,
    bias_index: usize,
    input: TapeSpanV1,
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    arena: &mut Vec<f32>,
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    linear_forward_into_arena_guarded_v1(
        parameters,
        input_major,
        weight_index,
        bias_index,
        input,
        rows,
        input_dim,
        output_dim,
        arena,
        None,
    )
}

/// [`linear_forward_into_arena_v1`] with input column `guard` added through
/// `add_nonzero_products_v1`. Every output keeps one sequential sum in input
/// order, so the other columns' bits are unchanged.
#[allow(clippy::too_many_arguments)]
fn linear_forward_into_arena_guarded_v1(
    parameters: &[NativeNamedParameterV1],
    input_major: Option<&InputMajorWeightsV1>,
    weight_index: usize,
    bias_index: usize,
    input: TapeSpanV1,
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    arena: &mut Vec<f32>,
    guard: Option<usize>,
) -> Result<TapeSpanV1, NativePolicyTrainErrorV1> {
    if guard.is_some_and(|column| column >= input_dim) {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let weight = &parameters[weight_index].values;
    let bias = &parameters[bias_index].values;
    let input_len = rows
        .checked_mul(input_dim)
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    let weight_len = output_dim
        .checked_mul(input_dim)
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    let output_len = rows
        .checked_mul(output_dim)
        .ok_or_else(decision_tape_arena_overflow_v1)?;
    if input.len != input_len || weight.len() != weight_len || bias.len() != output_dim {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    if input.end_v1() > arena.len() {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    let input_major =
        input_major.and_then(|weights| weights.get_v1(weight_index, input_dim, output_dim));
    let output = append_zeroed_f32_v1(arena, output_len)?;
    {
        let (input_arena, output_arena) = arena.split_at_mut(output.start);
        let input = input.values_v1(input_arena);
        let output_values = &mut output_arena[..output.len];
        match (input_major, guard) {
            (Some((weight_t, finite)), None) => {
                accumulate_input_major_rows_v1(
                    weight_t,
                    finite,
                    input_dim,
                    output_dim,
                    bias,
                    input,
                    output_values,
                );
            }
            _ => {
                for row in 0..rows {
                    let input_row = &input[row * input_dim..(row + 1) * input_dim];
                    let output_row = &mut output_values[row * output_dim..(row + 1) * output_dim];
                    match (input_major, guard) {
                        (Some((weight_t, finite)), Some(column)) => {
                            output_row.copy_from_slice(bias);
                            let (before, rest) = weight_t.split_at(column * output_dim);
                            let (guarded, after) = rest.split_at(output_dim);
                            accumulate_input_major_row_v1(
                                before,
                                finite,
                                &input_row[..column],
                                output_row,
                            );
                            add_nonzero_products_v1(output_row, input_row[column], guarded);
                            accumulate_input_major_row_v1(
                                after,
                                finite,
                                &input_row[column + 1..],
                                output_row,
                            );
                        }
                        (None, None) => {
                            linear_forward_ordered_v1(weight, bias, input_row, output_row)
                        }
                        (None, Some(column)) => {
                            linear_forward_guarded_v1(weight, bias, input_row, column, output_row)
                        }
                        (Some(_), None) => unreachable!(),
                    }
                }
            }
        }
    }
    validate_finite_slice("linear_forward", output.values_v1(arena))?;
    #[cfg(test)]
    if train_step_capture_active_v1() {
        let capture = ForwardLinearCaptureV1 {
            weight_index,
            bias_index,
            rows,
            input_dim,
            output_dim,
            input: input.values_v1(arena).to_vec(),
            output: output.values_v1(arena).to_vec(),
        };
        record_train_step_v1(|captures| captures.forward.push(capture));
    }
    Ok(output)
}

/// One sequential sum per output in input order, bias first, with the
/// products of input column `guard` added only when nonzero.
fn linear_forward_guarded_v1(
    weight: &[f32],
    bias: &[f32],
    input: &[f32],
    guard: usize,
    output: &mut [f32],
) {
    let width = input.len();
    for ((sum, &start), row) in output.iter_mut().zip(bias).zip(weight.chunks_exact(width)) {
        let mut value = start;
        for (column, (x, w)) in input.iter().zip(row).enumerate() {
            let product = *x * *w;
            if column != guard || product != 0.0 {
                value += product;
            }
        }
        *sum = value;
    }
}

// Four independent dot products expose instruction-level parallelism while
// retaining the exact input order of every accumulator, including its bias.
fn linear_forward_ordered_v1(weight: &[f32], bias: &[f32], input: &[f32], output: &mut [f32]) {
    let width = input.len();
    let tiled = bias.len() / 4 * 4;
    for first in (0..tiled).step_by(4) {
        let w0 = &weight[first * width..(first + 1) * width];
        let w1 = &weight[(first + 1) * width..(first + 2) * width];
        let w2 = &weight[(first + 2) * width..(first + 3) * width];
        let w3 = &weight[(first + 3) * width..(first + 4) * width];
        let mut a = [
            bias[first],
            bias[first + 1],
            bias[first + 2],
            bias[first + 3],
        ];
        for ((((x, w0), w1), w2), w3) in input.iter().zip(w0).zip(w1).zip(w2).zip(w3) {
            a[0] += *x * *w0;
            a[1] += *x * *w1;
            a[2] += *x * *w2;
            a[3] += *x * *w3;
        }
        output[first..first + 4].copy_from_slice(&a);
    }
    for index in tiled..bias.len() {
        let mut value = bias[index];
        for (x, w) in input
            .iter()
            .zip(&weight[index * width..(index + 1) * width])
        {
            value += *x * *w;
        }
        output[index] = value;
    }
}

#[allow(clippy::too_many_arguments)]
fn linear_backward_into(
    parameters: &[NativeNamedParameterV1],
    gradients: &mut [Vec<f32>],
    weight_index: usize,
    bias_index: usize,
    input: &[f32],
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    d_output: &[f32],
    d_input: &mut Vec<f32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    let weight = &parameters[weight_index].values;
    if input.len() != rows * input_dim
        || d_output.len() != rows * output_dim
        || weight.len() != output_dim * input_dim
        || gradients[weight_index].len() != weight.len()
        || gradients[bias_index].len() != output_dim
    {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    resize_zeroed_v1(d_input, rows * input_dim);
    #[cfg(test)]
    let captured_before = train_step_capture_active_v1().then(|| {
        (
            gradients[weight_index].clone(),
            gradients[bias_index].clone(),
        )
    });
    linear_backward_rows_v1(
        &LinearBackwardRowsV1 {
            weight,
            weight_index,
            bias_index,
            input,
            rows,
            input_dim,
            output_dim,
            d_output,
        },
        gradients,
        d_input,
    );
    if weight_index == SCORER_SECOND_WEIGHT {
        // Torch's pinned Windows CPU reduction visits the scorer's legal-action
        // rows in reverse storage order for this final scalar bias sum.
        // Combined with reverse autograd graph traversal above, this is full
        // reverse group/substep/action order and retains the observed residual
        // that becomes material under Adam eps=1e-8.  Other linear biases keep
        // their established accumulation path.
        for output_index in 0..output_dim {
            for row in (0..rows).rev() {
                gradients[bias_index][output_index] += d_output[row * output_dim + output_index];
            }
        }
    }
    #[cfg(test)]
    if let Some((d_weight_before, d_bias_before)) = captured_before {
        let capture = LinearBackwardCaptureV1 {
            weight_index,
            bias_index,
            rows,
            input_dim,
            output_dim,
            weight: weight.to_vec(),
            input: input.to_vec(),
            d_output: d_output.to_vec(),
            d_input: d_input.clone(),
            d_weight_before,
            d_weight_after: gradients[weight_index].clone(),
            d_bias_before,
            d_bias_after: gradients[bias_index].clone(),
        };
        record_train_step_v1(|captures| captures.backward.push(capture));
    }
    Ok(())
}

/// One `linear_backward_into` call's inputs, after its shape checks.
struct LinearBackwardRowsV1<'a> {
    weight: &'a [f32],
    weight_index: usize,
    bias_index: usize,
    input: &'a [f32],
    rows: usize,
    input_dim: usize,
    output_dim: usize,
    d_output: &'a [f32],
}

/// `linear_backward_into`'s row loop: each weight gradient element and each
/// input gradient element receives its terms in the original order.
fn linear_backward_rows_v1(
    rows: &LinearBackwardRowsV1<'_>,
    gradients: &mut [Vec<f32>],
    d_input: &mut [f32],
) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 support was detected at run time just above.
        unsafe { linear_backward_rows_avx2_v1(rows, gradients, d_input) };
        return;
    }
    linear_backward_rows_body_v1(rows, gradients, d_input);
}

/// `linear_backward_rows_body_v1` with 8-wide vectors. AVX2 does not enable
/// FMA, so every product is still rounded before its add; each element's
/// sequence of operations, and so its bits, is unchanged.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn linear_backward_rows_avx2_v1(
    rows: &LinearBackwardRowsV1<'_>,
    gradients: &mut [Vec<f32>],
    d_input: &mut [f32],
) {
    linear_backward_rows_body_v1(rows, gradients, d_input);
}

#[inline(always)]
fn linear_backward_rows_body_v1(
    rows: &LinearBackwardRowsV1<'_>,
    gradients: &mut [Vec<f32>],
    d_input: &mut [f32],
) {
    let &LinearBackwardRowsV1 {
        weight,
        weight_index,
        bias_index,
        input,
        rows,
        input_dim,
        output_dim,
        d_output,
    } = rows;
    for row in 0..rows {
        let input_begin = row * input_dim;
        let output_begin = row * output_dim;
        for output_index in 0..output_dim {
            let d_value = d_output[output_begin + output_index];
            if weight_index != SCORER_SECOND_WEIGHT {
                gradients[bias_index][output_index] += d_value;
            }
            let weight_begin = output_index * input_dim;
            // Independent input lanes may vectorize; each lane still visits rows
            // and outputs in the original order. No floating-point reduction
            // is reassociated and no fused multiply-add is requested.
            let weight_row = &weight[weight_begin..weight_begin + input_dim];
            let gradient_row = &mut gradients[weight_index][weight_begin..weight_begin + input_dim];
            let input_row = &input[input_begin..input_begin + input_dim];
            let d_input_row = &mut d_input[input_begin..input_begin + input_dim];
            for (((gradient, d_input), input), weight) in gradient_row
                .iter_mut()
                .zip(d_input_row)
                .zip(input_row)
                .zip(weight_row)
            {
                *gradient += d_value * *input;
                *d_input += d_value * *weight;
            }
        }
    }
}

fn resize_zeroed_v1(values: &mut Vec<f32>, len: usize) {
    values.clear();
    values.resize(len, 0.0);
}

pub(crate) fn selected_log_softmax(
    logits: &[f32],
    selected: usize,
) -> Result<(f32, Vec<f32>), NativePolicyTrainErrorV1> {
    selected_log_softmax_math_v1(logits, selected, TrainingMathV1::PlatformLibm)
}

/// `selected_log_softmax` with `math`'s `exp` and `ln`.
pub(crate) fn selected_log_softmax_math_v1(
    logits: &[f32],
    selected: usize,
    math: TrainingMathV1,
) -> Result<(f32, Vec<f32>), NativePolicyTrainErrorV1> {
    let maximum = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut exponential_sum = 0.0f32;
    for logit in logits {
        let exponential = math.exp_f32_v1(*logit - maximum);
        exponential_sum += exponential;
    }
    let log_sum = math.ln_f32_v1(exponential_sum);
    let log_probabilities = logits
        .iter()
        .map(|logit| (*logit - maximum) - log_sum)
        .collect::<Vec<_>>();
    let log_probability = log_probabilities[selected];
    finite_scalar("selected_log_probability", selected, log_probability)?;
    validate_finite_slice("log_probabilities", &log_probabilities)?;
    Ok((log_probability, log_probabilities))
}

type AdamUpdateV1 = (Vec<NativeNamedParameterV1>, Vec<Vec<f32>>, Vec<Vec<f32>>);

fn adam_update(
    parameters: &[NativeNamedParameterV1],
    gradients: &[Vec<f32>],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
    step: u64,
    learning_rate: f32,
    math: TrainingMathV1,
) -> Result<AdamUpdateV1, NativePolicyTrainErrorV1> {
    adam_update_impl(
        parameters,
        gradients,
        first_moments,
        second_moments,
        step,
        learning_rate,
        true,
        math,
    )
}

#[allow(clippy::too_many_arguments)]
fn adam_update_impl(
    parameters: &[NativeNamedParameterV1],
    gradients: &[Vec<f32>],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
    step: u64,
    learning_rate: f32,
    skip_exact_zero_state: bool,
    math: TrainingMathV1,
) -> Result<AdamUpdateV1, NativePolicyTrainErrorV1> {
    let exponent = i32::try_from(step).map_err(|_| NativePolicyTrainErrorV1::AdamStepOverflow)?;
    let bias_correction1 = 1.0f64 - math.powi_f64_v1(f64::from(ADAM_BETA1_V1), exponent);
    let bias_correction2 = 1.0f64 - math.powi_f64_v1(f64::from(ADAM_BETA2_V1), exponent);
    let step_size = (f64::from(learning_rate) / bias_correction1) as f32;
    let bias_correction2_sqrt = bias_correction2.sqrt() as f32;
    finite_scalar("adam_scalar", 0, step_size)?;
    finite_scalar("adam_scalar", 1, bias_correction2_sqrt)?;

    let mut next_parameters = parameters.to_vec();
    let mut next_first = first_moments.to_vec();
    let mut next_second = second_moments.to_vec();
    for parameter_index in 0..parameters.len() {
        for value_index in 0..parameters[parameter_index].values.len() {
            let gradient = gradients[parameter_index][value_index];
            let previous_first = first_moments[parameter_index][value_index];
            let previous_second = second_moments[parameter_index][value_index];
            // The dense Adam equations map this exact (+0,+0,+0) triple back
            // to the already-cloned parameter and moment bits. This dominates
            // untouched embedding rows; signed zero and every active state
            // deliberately retain the dense arithmetic path.
            if skip_exact_zero_state
                && gradient.to_bits() == 0
                && previous_first.to_bits() == 0
                && previous_second.to_bits() == 0
            {
                continue;
            }
            let first = previous_first + (gradient - previous_first) * (1.0 - ADAM_BETA1_V1);
            let second =
                previous_second * ADAM_BETA2_V1 + gradient * gradient * (1.0 - ADAM_BETA2_V1);
            let denominator = second.sqrt() / bias_correction2_sqrt + ADAM_EPSILON_V1;
            let parameter = parameters[parameter_index].values[value_index]
                + (-step_size) * first / denominator;
            if !first.is_finite() || !second.is_finite() || !parameter.is_finite() || second < 0.0 {
                return Err(NativePolicyTrainErrorV1::NonFinite {
                    stage: "adam_update",
                    index: value_index,
                });
            }
            next_first[parameter_index][value_index] = first;
            next_second[parameter_index][value_index] = second;
            next_parameters[parameter_index].values[value_index] = parameter;
        }
    }
    Ok((next_parameters, next_first, next_second))
}

fn validate_parameter_manifest(
    parameters: &[NativeNamedParameterV1],
) -> Result<(), NativePolicyTrainErrorV1> {
    validate_parameter_manifest_dims_v1::<Net8DimsV1>(parameters)
}

fn validate_optimizer_state(
    parameters: &[NativeNamedParameterV1],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
) -> Result<(), NativePolicyTrainErrorV1> {
    validate_optimizer_state_dims_v1::<Net8DimsV1>(parameters, first_moments, second_moments)
}

/// [`validate_parameter_manifest`] at the dims `D`, of tensors held
/// anywhere.
fn validate_parameter_manifest_dims_v1<D: NetDimsV1>(
    parameters: &[impl NamedTensorV1],
) -> Result<(), NativePolicyTrainErrorV1> {
    // The V8 inclusion net's manifest is net-8's widened by exactly one
    // column and four appended tensors (`parameter_layout_dims_v1`).
    let variant = NetVariantV1::of_manifest_v1(parameters);
    let layout = parameter_layout_dims_v1::<D>(variant);
    if parameters.len() != layout.len()
        || parameters
            .iter()
            .zip(&layout)
            .any(|(parameter, (expected_name, expected_shape))| {
                parameter.tensor_name_v1() != *expected_name
                    || parameter.tensor_shape_v1() != *expected_shape
                    || expected_shape.iter().product::<usize>()
                        != parameter.tensor_values_v1().len()
                    || !all_finite_v1(parameter.tensor_values_v1())
            })
        || parameters
            .iter()
            .map(|parameter| parameter.tensor_values_v1().len())
            .sum::<usize>()
            != parameter_count_dims_v1::<D>(variant)
        || parameters[CARD_EMBEDDING].tensor_values_v1()[..D::CARD_EMBEDDING]
            .iter()
            .any(|value| value.to_bits() != 0)
    {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    Ok(())
}

/// [`validate_optimizer_state`] at the dims `D`.
fn validate_optimizer_state_dims_v1<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
) -> Result<(), NativePolicyTrainErrorV1> {
    if first_moments.len() != parameters.len()
        || second_moments.len() != parameters.len()
        || parameters
            .iter()
            .zip(first_moments)
            .zip(second_moments)
            .any(|((parameter, first), second)| {
                first.len() != parameter.values.len()
                    || second.len() != parameter.values.len()
                    || !all_finite_v1(first)
                    || !all_finite_and_not_negative_v1(second)
            })
        || first_moments[CARD_EMBEDDING][..D::CARD_EMBEDDING]
            .iter()
            .any(|value| value.to_bits() != 0)
        || second_moments[CARD_EMBEDDING][..D::CARD_EMBEDDING]
            .iter()
            .any(|value| value.to_bits() != 0)
    {
        return Err(NativePolicyTrainErrorV1::OptimizerState);
    }
    Ok(())
}

fn validate_canonical_gauge_state(
    parameters: &[NativeNamedParameterV1],
    first_moments: &[Vec<f32>],
    second_moments: &[Vec<f32>],
    scorer_bias_anchor_bits: u32,
) -> Result<(), NativePolicyTrainErrorV1> {
    if parameters[SCORER_SECOND_BIAS].values[0].to_bits() != scorer_bias_anchor_bits {
        return Err(NativePolicyTrainErrorV1::GaugeAnchor);
    }
    if parameters[SCORER_SECOND_BIAS].name != CANONICAL_GAUGE_PARAMETERS_V1[0]
        || parameters[SCORER_SECOND_BIAS].shape.as_slice() != [1]
        || parameters[SCORER_SECOND_BIAS].values.len() != 1
        || first_moments[SCORER_SECOND_BIAS].len() != 1
        || second_moments[SCORER_SECOND_BIAS].len() != 1
        || first_moments[SCORER_SECOND_BIAS][0].to_bits() != 0
        || second_moments[SCORER_SECOND_BIAS][0].to_bits() != 0
    {
        return Err(NativePolicyTrainErrorV1::OptimizerState);
    }
    Ok(())
}

fn validate_owned_train_snapshot_v1(
    snapshot: &NativePolicyValueTrainSnapshotV1,
    expected_scorer_bias_anchor_bits: Option<u32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    validate_owned_train_snapshot_dims_v1::<Net8DimsV1>(snapshot, expected_scorer_bias_anchor_bits)
}

/// [`validate_owned_train_snapshot_v1`] at the dims `D`.
fn validate_owned_train_snapshot_dims_v1<D: NetDimsV1>(
    snapshot: &NativePolicyValueTrainSnapshotV1,
    expected_scorer_bias_anchor_bits: Option<u32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    validate_train_tensors_dims_v1::<D>(
        snapshot.adam_step,
        snapshot.scorer_bias_anchor_bits,
        [
            snapshot.parameters.as_slice(),
            snapshot.first_moments.as_slice(),
            snapshot.second_moments.as_slice(),
        ],
        expected_scorer_bias_anchor_bits,
    )
}

/// [`validate_owned_train_snapshot_dims_v1`] of a snapshot's Adam step,
/// anchor and sections (parameters, first moments, second moments), held
/// anywhere.
fn validate_train_tensors_dims_v1<D: NetDimsV1>(
    adam_step: u64,
    scorer_bias_anchor_bits: u32,
    [parameters, first_moments, second_moments]: [&[impl NamedTensorV1]; 3],
    expected_scorer_bias_anchor_bits: Option<u32>,
) -> Result<(), NativePolicyTrainErrorV1> {
    i32::try_from(adam_step)
        .map(|_| ())
        .map_err(|_| NativePolicyTrainErrorV1::AdamStepOverflow)?;
    validate_parameter_manifest_dims_v1::<D>(parameters)?;

    if first_moments.len() != parameters.len()
        || second_moments.len() != parameters.len()
        || parameters
            .iter()
            .zip(first_moments)
            .zip(second_moments)
            .any(|((parameter, first), second)| {
                first.tensor_name_v1() != parameter.tensor_name_v1()
                    || second.tensor_name_v1() != parameter.tensor_name_v1()
                    || first.tensor_shape_v1() != parameter.tensor_shape_v1()
                    || second.tensor_shape_v1() != parameter.tensor_shape_v1()
                    || first.tensor_values_v1().len() != parameter.tensor_values_v1().len()
                    || second.tensor_values_v1().len() != parameter.tensor_values_v1().len()
                    || !all_finite_v1(first.tensor_values_v1())
                    || !all_finite_and_not_negative_v1(second.tensor_values_v1())
            })
        || first_moments[CARD_EMBEDDING].tensor_values_v1()[..D::CARD_EMBEDDING]
            .iter()
            .any(|value| value.to_bits() != 0)
        || second_moments[CARD_EMBEDDING].tensor_values_v1()[..D::CARD_EMBEDDING]
            .iter()
            .any(|value| value.to_bits() != 0)
        || first_moments[SCORER_SECOND_BIAS].tensor_values_v1()[0].to_bits() != 0
        || second_moments[SCORER_SECOND_BIAS].tensor_values_v1()[0].to_bits() != 0
    {
        return Err(NativePolicyTrainErrorV1::OptimizerState);
    }

    let parameter_anchor_bits = parameters[SCORER_SECOND_BIAS].tensor_values_v1()[0].to_bits();
    if parameter_anchor_bits != scorer_bias_anchor_bits
        || expected_scorer_bias_anchor_bits
            .is_some_and(|expected| scorer_bias_anchor_bits != expected)
    {
        return Err(NativePolicyTrainErrorV1::GaugeAnchor);
    }
    Ok(())
}

fn train_state_hash_atom_prefix_v1(hasher: &mut Sha256, tag: &[u8], payload_len: usize) {
    hasher.update((tag.len() as u32).to_be_bytes());
    hasher.update(tag);
    hasher.update((payload_len as u64).to_be_bytes());
}

fn train_state_hash_atom_v1(hasher: &mut Sha256, tag: &[u8], payload: &[u8]) {
    train_state_hash_atom_prefix_v1(hasher, tag, payload.len());
    hasher.update(payload);
}

fn begin_train_state_hash_v1(adam_step: u64, scorer_bias_anchor_bits: u32) -> Sha256 {
    let mut hasher = Sha256::new();
    train_state_hash_atom_v1(
        &mut hasher,
        b"domain",
        NATIVE_TRAIN_STATE_SHA256_IDENTITY_V1.as_bytes(),
    );
    train_state_hash_atom_v1(&mut hasher, b"adam_step_u64be", &adam_step.to_be_bytes());
    train_state_hash_atom_v1(
        &mut hasher,
        b"scorer_bias_anchor_f32le",
        &scorer_bias_anchor_bits.to_le_bytes(),
    );
    hasher
}

fn begin_train_state_tensor_section_v1(
    hasher: &mut Sha256,
    section: &'static [u8],
    tensor_count: usize,
) {
    train_state_hash_atom_v1(hasher, b"section", section);
    train_state_hash_atom_v1(
        hasher,
        b"tensor_count",
        &(tensor_count as u64).to_be_bytes(),
    );
}

fn hash_train_state_tensor_v1(
    hasher: &mut Sha256,
    ordinal: usize,
    name: &'static str,
    shape: &[usize],
    values: &[f32],
) {
    train_state_hash_atom_v1(hasher, b"tensor_ordinal", &(ordinal as u64).to_be_bytes());
    train_state_hash_atom_v1(hasher, b"tensor_name", name.as_bytes());
    train_state_hash_atom_v1(hasher, b"tensor_rank", &(shape.len() as u64).to_be_bytes());
    train_state_hash_atom_prefix_v1(hasher, b"tensor_shape_u64be", shape.len() * 8);
    for dimension in shape {
        hasher.update((*dimension as u64).to_be_bytes());
    }
    train_state_hash_atom_v1(
        hasher,
        b"tensor_element_count",
        &(values.len() as u64).to_be_bytes(),
    );
    train_state_hash_atom_prefix_v1(hasher, b"tensor_f32le", values.len() * 4);
    crate::native_policy_value_net_v1::sha256_update_f32_le_v1(hasher, values);
}

fn finish_train_state_hash_v1(hasher: Sha256) -> [u8; 32] {
    let digest = hasher.finalize();
    let mut output = [0u8; 32];
    output.copy_from_slice(&digest);
    output
}

/// The owned snapshot's digest, through the process memo
/// (`state_digest_memo_v1`), which hashes only a stream it does not hold.
fn hash_owned_train_snapshot_v1(snapshot: &NativePolicyValueTrainSnapshotV1) -> [u8; 32] {
    state_digest_memo_v1::digest_v1(snapshot, || {
        compute_owned_train_snapshot_sha256_v1(snapshot)
    })
}

impl state_digest_memo_v1::DigestStreamV1 for NativePolicyValueTrainSnapshotV1 {
    fn adam_step_v1(&self) -> u64 {
        self.adam_step
    }

    fn scorer_bias_anchor_bits_v1(&self) -> u32 {
        self.scorer_bias_anchor_bits
    }

    /// Exactly what [`compute_owned_train_snapshot_sha256_v1`] hashes.
    fn visit_stream_v1(&self, visitor: &mut dyn FnMut(state_digest_memo_v1::StreamItemV1<'_>)) {
        use state_digest_memo_v1::StreamItemV1;
        for tensors in [&self.parameters, &self.first_moments, &self.second_moments] {
            visitor(StreamItemV1::Section {
                count: tensors.len(),
            });
            for tensor in tensors {
                visitor(StreamItemV1::Tensor {
                    name: tensor.name,
                    shape: &tensor.shape,
                    values: &tensor.values,
                });
            }
        }
    }
}

/// The owned snapshot's digest, computed: the hash itself, unchanged.
pub(crate) fn compute_owned_train_snapshot_sha256_v1(
    snapshot: &NativePolicyValueTrainSnapshotV1,
) -> [u8; 32] {
    compute_train_tensors_sha256_v1(
        snapshot.adam_step,
        snapshot.scorer_bias_anchor_bits,
        [
            snapshot.parameters.as_slice(),
            snapshot.first_moments.as_slice(),
            snapshot.second_moments.as_slice(),
        ],
    )
}

/// The digest of a snapshot's Adam step, anchor and sections, held
/// anywhere, computed: the owned snapshot's hash, unchanged.
fn compute_train_tensors_sha256_v1(
    adam_step: u64,
    scorer_bias_anchor_bits: u32,
    sections: [&[impl NamedTensorV1]; 3],
) -> [u8; 32] {
    let mut hasher = begin_train_state_hash_v1(adam_step, scorer_bias_anchor_bits);
    let names = [
        b"parameters".as_slice(),
        b"first_moments".as_slice(),
        b"second_moments".as_slice(),
    ];
    for (section, tensors) in names.into_iter().zip(sections) {
        begin_train_state_tensor_section_v1(&mut hasher, section, tensors.len());
        for (ordinal, tensor) in tensors.iter().enumerate() {
            hash_train_state_tensor_v1(
                &mut hasher,
                ordinal,
                tensor.tensor_name_v1(),
                tensor.tensor_shape_v1(),
                tensor.tensor_values_v1(),
            );
        }
    }
    finish_train_state_hash_v1(hasher)
}

/// Wide-net sibling of [`NativePolicyValueTrainSnapshotV1::state_sha256_v1`].
/// The owned snapshot type is width-free; the caller supplies which
/// architecture validates it. The digest's byte stream is the one
/// [`hash_owned_train_snapshot_v1`] writes for every architecture.
pub(crate) fn wide_owned_train_snapshot_state_sha256_v1(
    snapshot: &NativePolicyValueTrainSnapshotV1,
) -> Result<[u8; 32], NativePolicyTrainErrorV1> {
    validate_owned_train_snapshot_dims_v1::<Net8W128DimsV1>(snapshot, None)?;
    Ok(hash_owned_train_snapshot_v1(snapshot))
}

#[cfg(test)]
impl<D: NetDimsV1> state_digest_memo_v1::DigestStreamV1 for NativePolicyValueTrainStateDimsV1<D> {
    fn adam_step_v1(&self) -> u64 {
        self.adam_step
    }

    fn scorer_bias_anchor_bits_v1(&self) -> u32 {
        self.scorer_bias_anchor_bits
    }

    /// Exactly what [`compute_live_train_state_sha256_dims_v1`] hashes: the
    /// parameter section's count is the first moments' tensor count, each
    /// moment section's count is its own tensor count, and each moment
    /// section takes the parameters' names and shapes. A moment tensor missing for a
    /// visited parameter (which that hash would index out of bounds) yields
    /// a section count no held stream has, so that hash runs and fails as
    /// before.
    fn visit_stream_v1(&self, visitor: &mut dyn FnMut(state_digest_memo_v1::StreamItemV1<'_>)) {
        use state_digest_memo_v1::StreamItemV1;
        let tensor_count = self.first_moments.len();
        visitor(StreamItemV1::Section {
            count: tensor_count,
        });
        self.model.visit_parameters_v1(|name, shape, values| {
            visitor(StreamItemV1::Tensor {
                name,
                shape,
                values,
            });
        });
        for moments in [&self.first_moments, &self.second_moments] {
            visitor(StreamItemV1::Section {
                count: moments.len(),
            });
            let mut ordinal = 0usize;
            self.model.visit_parameters_v1(|name, shape, _| {
                match moments.get(ordinal) {
                    Some(values) => visitor(StreamItemV1::Tensor {
                        name,
                        shape,
                        values,
                    }),
                    None => visitor(StreamItemV1::Section { count: usize::MAX }),
                }
                ordinal += 1;
            });
        }
    }
}

/// The live state's digest, computed: the hash itself, unchanged.
fn compute_live_train_state_sha256_dims_v1<D: NetDimsV1>(
    state: &NativePolicyValueTrainStateDimsV1<D>,
) -> [u8; 32] {
    let mut hasher = begin_train_state_hash_v1(state.adam_step, state.scorer_bias_anchor_bits);
    // One moment per tensor (validated): 33 for net-8, 37 for the V8
    // inclusion net, as the owned snapshot's hash counts them.
    let tensor_count = state.first_moments.len();
    begin_train_state_tensor_section_v1(&mut hasher, b"parameters", tensor_count);
    let mut ordinal = 0usize;
    state.model.visit_parameters_v1(|name, shape, values| {
        hash_train_state_tensor_v1(&mut hasher, ordinal, name, shape, values);
        ordinal += 1;
    });
    debug_assert_eq!(ordinal, tensor_count);

    for (section, moments) in [
        (b"first_moments".as_slice(), state.first_moments.as_slice()),
        (
            b"second_moments".as_slice(),
            state.second_moments.as_slice(),
        ),
    ] {
        begin_train_state_tensor_section_v1(&mut hasher, section, moments.len());
        let mut ordinal = 0usize;
        state.model.visit_parameters_v1(|name, shape, _| {
            hash_train_state_tensor_v1(&mut hasher, ordinal, name, shape, &moments[ordinal]);
            ordinal += 1;
        });
        debug_assert_eq!(ordinal, tensor_count);
    }
    finish_train_state_hash_v1(hasher)
}

fn named_state_snapshot(
    parameters: &[NativeNamedParameterV1],
    values: &[Vec<f32>],
) -> Vec<NativeNamedParameterV1> {
    parameters
        .iter()
        .zip(values)
        .map(|(parameter, values)| NativeNamedParameterV1 {
            name: parameter.name,
            shape: parameter.shape.clone(),
            values: values.clone(),
        })
        .collect()
}

/// [`named_state_snapshot`] borrowed: each moment under its parameter's name
/// and shape, its values left in place.
fn named_state_tensors_v1<'a>(
    parameters: &[NativeNamedTensorRefV1<'a>],
    values: &'a [Vec<f32>],
) -> Vec<NativeNamedTensorRefV1<'a>> {
    parameters
        .iter()
        .zip(values)
        .map(|(parameter, values)| NativeNamedTensorRefV1 {
            name: parameter.name,
            shape: parameter.shape.clone(),
            values,
        })
        .collect()
}

fn add_indexed_rows(destination: &mut [f32], source: &[f32], indices: &[usize]) {
    add_indexed_rows_dims_v1::<Net8DimsV1>(destination, source, indices)
}

fn add_indexed_rows_dims_v1<D: NetDimsV1>(
    destination: &mut [f32],
    source: &[f32],
    indices: &[usize],
) {
    for (row, index) in indices.iter().copied().enumerate() {
        let source_begin = row * D::HIDDEN;
        let destination_begin = index * D::HIDDEN;
        for hidden in 0..D::HIDDEN {
            destination[destination_begin + hidden] += source[source_begin + hidden];
        }
    }
}

fn apply_tanh_gradient(
    activation: &[f32],
    gradient: &mut [f32],
) -> Result<(), NativePolicyTrainErrorV1> {
    if activation.len() != gradient.len() {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    for (activation, gradient) in activation.iter().zip(gradient) {
        *gradient *= 1.0 - activation * activation;
    }
    Ok(())
}

fn add_slices(destination: &mut [f32], source: &[f32]) -> Result<(), NativePolicyTrainErrorV1> {
    if destination.len() != source.len() {
        return Err(NativePolicyTrainErrorV1::ParameterManifest);
    }
    for (destination, source) in destination.iter_mut().zip(source) {
        *destination += source;
    }
    Ok(())
}

fn validate_finite_slice(
    stage: &'static str,
    values: &[f32],
) -> Result<(), NativePolicyTrainErrorV1> {
    if let Some((index, _)) = values
        .iter()
        .enumerate()
        .find(|(_, value)| !value.is_finite())
    {
        return Err(NativePolicyTrainErrorV1::NonFinite { stage, index });
    }
    Ok(())
}

fn validate_finite_nested(
    stage: &'static str,
    values: &[Vec<f32>],
) -> Result<(), NativePolicyTrainErrorV1> {
    let mut offset = 0usize;
    for value in values {
        if let Some((index, _)) = value
            .iter()
            .enumerate()
            .find(|(_, value)| !value.is_finite())
        {
            return Err(NativePolicyTrainErrorV1::NonFinite {
                stage,
                index: offset + index,
            });
        }
        offset += value.len();
    }
    Ok(())
}

pub(crate) fn finite_scalar(
    stage: &'static str,
    index: usize,
    value: f32,
) -> Result<(), NativePolicyTrainErrorV1> {
    if !value.is_finite() {
        return Err(NativePolicyTrainErrorV1::NonFinite { stage, index });
    }
    Ok(())
}

#[cfg(test)]
mod tests {

    #[test]
    fn ordered_linear_forward_matches_scalar_bits_across_shapes() {
        for input_dim in [0, 1, 3, 16, 47, 64, 97] {
            for output_dim in [0, 1, 3, 4, 5, 16, 63, 64] {
                let values = |len: usize, offset: usize| -> Vec<f32> {
                    (0..len)
                        .map(|i| {
                            let sign = if (i + offset).is_multiple_of(3) {
                                -1.0
                            } else {
                                1.0
                            };
                            sign * (((i * 31 + offset * 13) % 127) as f32 - 63.0) / 37.0
                        })
                        .collect()
                };
                let input = values(input_dim, 1);
                let weight = values(input_dim * output_dim, 2);
                let bias = values(output_dim, 3);
                let mut actual = vec![0.0; output_dim];
                linear_forward_ordered_v1(&weight, &bias, &input, &mut actual);
                let expected: Vec<u32> = (0..output_dim)
                    .map(|out| {
                        let mut value = bias[out];
                        for index in 0..input_dim {
                            value += input[index] * weight[out * input_dim + index];
                        }
                        value.to_bits()
                    })
                    .collect();
                assert_eq!(
                    actual.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    expected,
                    "shape {input_dim} x {output_dim}"
                );
            }
        }
    }

    #[test]
    fn ordered_linear_backward_matches_scalar_bits() {
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let parameters = model.parameter_snapshot_v1();
        for (weight_index, bias_index, input_dim, output_dim) in [
            (
                SCORER_FIRST_WEIGHT,
                SCORER_FIRST_BIAS,
                SCORER_INPUT,
                HIDDEN_DIM_V1,
            ),
            (SCORER_SECOND_WEIGHT, SCORER_SECOND_BIAS, HIDDEN_DIM_V1, 1),
        ] {
            for rows in [0, 1, 3, 7] {
                let input: Vec<f32> = (0..rows * input_dim)
                    .map(|i| (i % 19) as f32 / 13.0 - 0.7)
                    .collect();
                let d_output: Vec<f32> = (0..rows * output_dim)
                    .map(|i| (i % 7) as f32 / 11.0 - 0.2)
                    .collect();
                let mut actual: Vec<Vec<f32>> = parameters
                    .iter()
                    .map(|p| vec![0.125; p.values.len()])
                    .collect();
                let mut expected = actual.clone();
                let mut d_input = Vec::new();
                linear_backward_into(
                    &parameters,
                    &mut actual,
                    weight_index,
                    bias_index,
                    &input,
                    rows,
                    input_dim,
                    output_dim,
                    &d_output,
                    &mut d_input,
                )
                .unwrap();
                let mut expected_input = vec![0.0; rows * input_dim];
                for row in 0..rows {
                    for out in 0..output_dim {
                        let d = d_output[row * output_dim + out];
                        if weight_index != SCORER_SECOND_WEIGHT {
                            expected[bias_index][out] += d;
                        }
                        for index in 0..input_dim {
                            expected[weight_index][out * input_dim + index] +=
                                d * input[row * input_dim + index];
                            expected_input[row * input_dim + index] +=
                                d * parameters[weight_index].values[out * input_dim + index];
                        }
                    }
                }
                if weight_index == SCORER_SECOND_WEIGHT {
                    for out in 0..output_dim {
                        for row in (0..rows).rev() {
                            expected[bias_index][out] += d_output[row * output_dim + out];
                        }
                    }
                }
                let bits = |v: &[f32]| v.iter().map(|x| x.to_bits()).collect::<Vec<_>>();
                assert_eq!(bits(&d_input), bits(&expected_input));
                for (a, b) in actual.iter().zip(&expected) {
                    assert_eq!(bits(a), bits(b));
                }
            }
        }
    }
    use super::*;
    use crate::native_policy_value_net_v1::{
        NativeEncodedDecisionSchemaV1, NativePolicyValueModelConfigV1,
    };
    use serde::Deserialize;
    use sha2::{Digest, Sha256};

    mod narrow_dims_refactor_bit_pins_v1;
    mod wide_train_step_v1;

    const FORWARD_JSON: &str =
        include_str!("../../data/native_policy_value_net_v1/runner_fixed_forward_goldens_v1.json");
    const TRAIN_JSON: &str = include_str!(
        "../../data/native_policy_train_step_v1/runner_fixed_train_step_goldens_v1.json"
    );
    const TRAIN_FIXTURE_SHA256: &str =
        "7672c87912b6015f393d66921a3e78cb5623dd76582a9513f2d87c560c0f4aa7";
    const LOSS_REDUCTION_JSON: &str = include_str!(
        "../../data/native_policy_train_step_v1/loss_reduction_intermediate_rung_v1.json"
    );
    const LOSS_REDUCTION_FIXTURE_SHA256: &str =
        "537f86c8f09b3529fb985efc46306dc139b9ce1cfee1fb32515886d6a7fe2cd7";
    const LOSS_REDUCTION_GENERATOR: &[u8] =
        include_bytes!("../../python/tools/generate_native_policy_loss_reduction_rung_v1.py");
    const LOSS_REDUCTION_GENERATOR_SHA256: &str =
        "ad73d06792605703a071dda5fb6366fbc0f4f866841faec12480dc9f7a4a787b";
    const TRAIN_FIXTURE_GENERATOR_AUTHORITY: &[u8] =
        include_bytes!("../../python/tools/generate_native_policy_train_step_v1_goldens.py");
    const FORWARD_FIXTURE_GENERATOR_AUTHORITY: &[u8] =
        include_bytes!("../../python/tools/generate_native_policy_value_net_v1_goldens.py");
    const MODEL_AUTHORITY: &[u8] = include_bytes!("../../python/mtg_kernel_rl/model.py");
    const TRAINER_AUTHORITY: &[u8] = include_bytes!("../../python/mtg_kernel_rl/trainer.py");
    const FORWARD_AUTHORITY: &[u8] = include_bytes!(
        "../../data/native_policy_value_net_v1/runner_fixed_forward_goldens_v1.json"
    );

    fn recorded_fixed_partition_train_state_sha256_v1() -> (&'static str, &'static str) {
        // Exact post-update state witnesses are scoped to the repository-pinned
        // Rust toolchain and target tuple because f32 transcendental results may
        // differ in their last bits across platform runtimes. Unknown targets
        // fail closed instead of borrowing another target's numerical identity.
        #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
        {
            (
                "x86_64-pc-windows-msvc",
                "5bc4d2c93443c57172f432165c65fb6e098a044a2f5a5fe043b9d28b4481fb2d",
            )
        }
        #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
        {
            (
                "x86_64-unknown-linux-gnu",
                "a93cf2fadf7d73515de931a3043f1e4fc7e836dd467a989a3cc006430f5f4129",
            )
        }
        #[cfg(not(any(
            all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"),
            all(target_arch = "x86_64", target_os = "linux", target_env = "gnu")
        )))]
        panic!("no reviewed exact fixed-partition numerical witness for this Rust target");
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionFixture {
        schema: String,
        identity: String,
        authority: LossReductionAuthority,
        provenance: LossReductionProvenance,
        model_state: LossReductionModelState,
        term_stream: LossReductionTermStream,
        reduction: LossReductionRecord,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionAuthority {
        generator_path: String,
        generator_sha256: String,
        train_fixture_generator_path: String,
        train_fixture_generator_sha256: String,
        forward_fixture_generator_path: String,
        forward_fixture_generator_sha256: String,
        base_artifact_path: String,
        base_artifact_sha256: String,
        model_path: String,
        model_sha256: String,
        trainer_path: String,
        trainer_sha256: String,
        forward_fixture_path: String,
        forward_fixture_sha256: String,
        platform_system: String,
        platform_machine: String,
        python_version: String,
        torch_version: String,
        torch_num_threads: usize,
        torch_num_interop_threads: usize,
        torch_deterministic_algorithms: bool,
        torch_default_dtype: String,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionProvenance {
        base_program_json_pointer: String,
        cycle_rule: String,
        base_group_count: usize,
        base_substep_count: usize,
        cycle_count: usize,
        learner_physical_decision_group_count: usize,
        policy_substep_count: usize,
        terminal_return_counts: std::collections::BTreeMap<String, usize>,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionModelState {
        trainer_algorithm: String,
        initializer: String,
        adam_step_before: u64,
        reconstruction: String,
        parameters_sha256: String,
        first_moments_sha256: String,
        second_moments_sha256: String,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionTermStream {
        framing: String,
        sha256: String,
        base_cycle_terms: Vec<LossReductionBaseTerm>,
        policy_nonzero_count: usize,
        value_nonzero_count: usize,
        policy_positive_count: usize,
        policy_negative_count: usize,
        value_positive_count: usize,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionBaseTerm {
        base_group_index: usize,
        policy_term_f32_bits: String,
        value_term_f32_bits: String,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionRecord {
        torch_operation: String,
        rust_operation: String,
        torch_stack: LossReductionScalars,
        sequential_f32_over_same_torch_term_bits: LossReductionScalars,
        frozen_tolerance: LossReductionTolerance,
        same_term_sequential_vs_torch_stack:
            std::collections::BTreeMap<String, LossReductionComparison>,
        all_same_term_comparisons_hold: bool,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionScalars {
        policy_sum: LossReductionScalar,
        value_sum: LossReductionScalar,
        loss: LossReductionScalar,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionScalar {
        value: f32,
        f32_bits: String,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionTolerance {
        absolute: f64,
        relative: f64,
        comparison_rule: String,
    }

    #[derive(Debug, Deserialize)]
    struct LossReductionComparison {
        absolute_delta_f64: f64,
        allowed_delta_f64: f64,
        holds: bool,
    }

    #[derive(Debug, Deserialize)]
    struct ForwardFixture {
        cases: Vec<ForwardCase>,
    }

    #[derive(Debug, Deserialize)]
    struct ForwardCase {
        name: String,
        state: Vec<f32>,
        object_features: Vec<f32>,
        object_card_ids: Vec<i64>,
        object_groups: Vec<i64>,
        object_node_ids: Vec<i64>,
        edge_features: Vec<f32>,
        edge_source_indices: Vec<i64>,
        edge_target_indices: Vec<i64>,
        action_features: Vec<f32>,
        action_ref_features: Vec<f32>,
        action_ref_card_ids: Vec<i64>,
        action_ref_action_indices: Vec<i64>,
        action_ref_node_indices: Vec<i64>,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenFixture {
        schema: String,
        identity: String,
        authority: GoldenAuthority,
        optimizer: GoldenOptimizer,
        value_coefficient: f32,
        initial_parameters: GoldenTensorState,
        steps: Vec<GoldenStep>,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenAuthority {
        model_sha256: String,
        trainer_sha256: String,
        forward_fixture_sha256: String,
        numerical_claim: String,
        exact_authority_scope: String,
        portable_check_scope: String,
        authority_platform_system: String,
        authority_platform_machine: String,
        authority_python_version: String,
        selected_output_absolute_tolerance: f32,
        selected_output_relative_tolerance: f32,
        loss_absolute_tolerance: f32,
        loss_relative_tolerance: f32,
        gradient_absolute_tolerance: f32,
        gradient_relative_tolerance: f32,
        optimizer_absolute_tolerance: f32,
        optimizer_relative_tolerance: f32,
        torch_num_threads: usize,
        torch_num_interop_threads: usize,
        torch_deterministic_algorithms: bool,
        torch_default_dtype: String,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenOptimizer {
        name: String,
        identity: String,
        trainer_algorithm: String,
        canonical_gauge_parameters: Vec<String>,
        legacy_gauge_nonclaim: String,
        exact_arithmetic_proof: String,
        value_head_gauge: String,
        learning_rate: f32,
        betas: [f32; 2],
        epsilon: f32,
        weight_decay: f32,
        amsgrad: bool,
        foreach: bool,
        maximize: bool,
        capturable: bool,
        differentiable: bool,
        fused: bool,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenStep {
        step: u64,
        groups: Vec<GoldenGroup>,
        selected_outputs: Vec<GoldenSelectedOutput>,
        loss: GoldenLoss,
        scorer_bias_gauge: GoldenScorerBiasGauge,
        gradients_before_adam: GoldenTensorState,
        first_moments_after_adam: GoldenTensorState,
        second_moments_after_adam: GoldenTensorState,
        parameters_after_adam: GoldenTensorState,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenGroup {
        terminal_return: i8,
        substeps: Vec<GoldenSubstep>,
        joint_log_probability: GoldenScalar,
        value_from_substep_zero: GoldenScalar,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenSubstep {
        case: String,
        selected_action_index: usize,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenSelectedOutput {
        group_index: usize,
        substep_index: usize,
        selected_action_index: usize,
        selected_logit: GoldenScalar,
        value: GoldenScalar,
        selected_log_probability: GoldenScalar,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenLoss {
        policy_sum: GoldenScalar,
        value_sum: GoldenScalar,
        loss: GoldenScalar,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenScalar {
        value: f32,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenTensorState {
        sha256: String,
        tensor_count: usize,
        element_count: usize,
        ordered: Vec<GoldenTensor>,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenTensor {
        name: String,
        shape: Vec<usize>,
        count: usize,
        sha256_f32_le: String,
        statistics: GoldenStatistics,
        probes: Vec<GoldenProbe>,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenStatistics {
        sum_f64: f64,
        sum_abs_f64: f64,
        sum_squares_f64: f64,
        minimum_f32: f32,
        maximum_f32: f32,
        nonzero_count: usize,
        nonzero_witness_floor: f32,
        nonzero_witness_count: usize,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenProbe {
        index: usize,
        value: f32,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenScorerBiasGauge {
        parameter_name: String,
        substep_count: usize,
        total_action_count: usize,
        max_action_count: usize,
        sum_abs_policy_coefficients_f64: f64,
        substep_bounds: Vec<GoldenGaugeSubstepBound>,
        per_substep_bound_sum_f64: f64,
        cross_substep_bound_f64: f64,
        derived_absolute_bound_f64: f64,
        raw_gradient_residual: GoldenScalar,
        high_precision_residual_f64: f64,
        canonical_gradient: GoldenScalar,
        parameter_before_bits: String,
        parameter_after_bits: String,
    }

    #[derive(Debug, Deserialize)]
    struct GoldenGaugeSubstepBound {
        action_count: usize,
        abs_policy_coefficient_f64: f64,
        gamma_operation_count: usize,
        gamma_f64: f64,
        bound_component_f64: f64,
    }

    fn fixtures() -> (ForwardFixture, GoldenFixture) {
        (
            serde_json::from_str(FORWARD_JSON).expect("forward fixture parses"),
            serde_json::from_str(TRAIN_JSON).expect("training fixture parses"),
        )
    }

    fn encoded(case: &ForwardCase) -> NativeEncodedDecisionViewV1<'_> {
        NativeEncodedDecisionViewV1::from_slices_unvalidated(
            NativeEncodedDecisionSchemaV1::contract_v1(),
            &case.state,
            &case.object_features,
            &case.object_card_ids,
            &case.object_groups,
            &case.object_node_ids,
            &case.edge_features,
            &case.edge_source_indices,
            &case.edge_target_indices,
            &case.action_features,
            &case.action_ref_features,
            &case.action_ref_card_ids,
            &case.action_ref_action_indices,
            &case.action_ref_node_indices,
        )
    }

    fn case_by_name<'a>(fixture: &'a ForwardFixture, name: &str) -> &'a ForwardCase {
        fixture
            .cases
            .iter()
            .find(|case| case.name == name)
            .expect("golden case exists")
    }

    struct ExpectedOutputBits {
        raw_action_logit_bits: Vec<u32>,
        value_bits: u32,
    }

    fn expected_outputs_for_step(
        model: &NativePolicyValueNetV1,
        forward: &ForwardFixture,
        step: &GoldenStep,
    ) -> Vec<Vec<ExpectedOutputBits>> {
        step.groups
            .iter()
            .map(|group| {
                group
                    .substeps
                    .iter()
                    .map(|substep| {
                        let output = model
                            .forward_v1(encoded(case_by_name(forward, &substep.case)))
                            .expect("authority-test scorer forward succeeds");
                        ExpectedOutputBits {
                            raw_action_logit_bits: output
                                .logits
                                .iter()
                                .map(|value| value.to_bits())
                                .collect(),
                            value_bits: output.value.to_bits(),
                        }
                    })
                    .collect()
            })
            .collect()
    }

    fn substeps_for_step<'a>(
        forward: &'a ForwardFixture,
        step: &GoldenStep,
        expected_outputs: &'a [Vec<ExpectedOutputBits>],
    ) -> Vec<Vec<NativePolicySubstepV1<'a>>> {
        assert_eq!(step.groups.len(), expected_outputs.len());
        step.groups
            .iter()
            .zip(expected_outputs)
            .map(|(group, expected_group)| {
                assert_eq!(group.substeps.len(), expected_group.len());
                group
                    .substeps
                    .iter()
                    .zip(expected_group)
                    .map(|(substep, expected)| NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded(
                            case_by_name(forward, &substep.case),
                        ))),
                        selected_action_index: substep.selected_action_index,
                        expected_raw_action_logit_bits: &expected.raw_action_logit_bits,
                        expected_value_bits: expected.value_bits,
                    })
                    .collect()
            })
            .collect()
    }

    fn packed_tapes_for_step(
        builder: &NativePolicyPackedForwardBuilderV1,
        forward: &ForwardFixture,
        step: &GoldenStep,
    ) -> Vec<Vec<NativePolicyPackedForwardTapeV1>> {
        step.groups
            .iter()
            .map(|group| {
                group
                    .substeps
                    .iter()
                    .map(|substep| {
                        builder
                            .forward_v1(encoded(case_by_name(forward, &substep.case)))
                            .expect("packed scorer forward succeeds")
                    })
                    .collect()
            })
            .collect()
    }

    fn packed_substeps_for_step<'a>(
        forward: &'a ForwardFixture,
        step: &GoldenStep,
        expected_outputs: &'a [Vec<ExpectedOutputBits>],
        packed_tapes: &'a [Vec<NativePolicyPackedForwardTapeV1>],
    ) -> Vec<Vec<NativePolicySubstepV1<'a>>> {
        assert_eq!(step.groups.len(), expected_outputs.len());
        assert_eq!(step.groups.len(), packed_tapes.len());
        step.groups
            .iter()
            .zip(expected_outputs)
            .zip(packed_tapes)
            .map(|((group, expected_group), packed_group)| {
                assert_eq!(group.substeps.len(), expected_group.len());
                assert_eq!(group.substeps.len(), packed_group.len());
                group
                    .substeps
                    .iter()
                    .zip(expected_group)
                    .zip(packed_group)
                    .map(|((substep, expected), packed)| NativePolicySubstepV1 {
                        forward: NativePolicyForwardInputV1::Packed {
                            encoded: Box::new(encoded(case_by_name(forward, &substep.case))),
                            tape: packed,
                        },
                        selected_action_index: substep.selected_action_index,
                        expected_raw_action_logit_bits: &expected.raw_action_logit_bits,
                        expected_value_bits: expected.value_bits,
                    })
                    .collect()
            })
            .collect()
    }

    fn groups_for_step<'a>(
        step: &'a GoldenStep,
        substeps: &'a [Vec<NativePolicySubstepV1<'a>>],
    ) -> Vec<NativePolicyPhysicalDecisionV1<'a>> {
        step.groups
            .iter()
            .zip(substeps)
            .map(|(group, substeps)| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: group.terminal_return,
                baseline_bits: 0,
            })
            .collect()
    }

    fn assert_close(actual: f32, expected: f32, absolute: f32, relative: f32) {
        let tolerance = absolute + relative * expected.abs();
        assert!(
            (actual - expected).abs() <= tolerance,
            "actual={actual:?} expected={expected:?} delta={:?} tolerance={tolerance:?}",
            (actual - expected).abs()
        );
    }

    fn assert_close_f64(actual: f64, expected: f64, absolute: f64, relative: f64) {
        let tolerance = absolute + relative * expected.abs();
        assert!(
            (actual - expected).abs() <= tolerance,
            "actual={actual:?} expected={expected:?} delta={:?} tolerance={tolerance:?}",
            (actual - expected).abs()
        );
    }

    fn assert_named_tensors_within_strict_bounds_v1(
        actual: &[NativeNamedParameterV1],
        reference: &[NativeNamedParameterV1],
        absolute: f32,
        relative: f32,
    ) {
        assert_eq!(actual.len(), reference.len());
        for (actual_tensor, reference_tensor) in actual.iter().zip(reference) {
            assert_eq!(actual_tensor.name, reference_tensor.name);
            assert_eq!(actual_tensor.shape, reference_tensor.shape);
            assert_eq!(actual_tensor.values.len(), reference_tensor.values.len());
            for (flat_index, (&actual_value, &reference_value)) in actual_tensor
                .values
                .iter()
                .zip(&reference_tensor.values)
                .enumerate()
            {
                let tolerance = absolute + relative * reference_value.abs();
                let delta = (actual_value - reference_value).abs();
                assert!(
                    delta <= tolerance,
                    "{}[{flat_index}] delta {delta:?} exceeds strict bound {tolerance:?}: parallel={actual_value:?} sequential={reference_value:?}",
                    actual_tensor.name,
                );
            }
        }
    }

    fn is_sha256(value: &str) -> bool {
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }

    fn assert_tensor_state(
        actual: &[NativeNamedParameterV1],
        expected: &GoldenTensorState,
        absolute: f32,
        relative: f32,
    ) {
        assert!(is_sha256(&expected.sha256));
        assert_eq!(actual.len(), expected.tensor_count);
        assert_eq!(
            actual
                .iter()
                .map(|tensor| tensor.values.len())
                .sum::<usize>(),
            expected.element_count
        );
        assert_eq!(actual.len(), expected.ordered.len());
        for (actual, expected) in actual.iter().zip(&expected.ordered) {
            assert_eq!(actual.name, expected.name);
            assert_eq!(actual.shape, expected.shape);
            assert_eq!(actual.values.len(), expected.count);
            assert!(is_sha256(&expected.sha256_f32_le));
            let nonzero_count = actual
                .values
                .iter()
                .filter(|value| value.to_bits() & 0x7fff_ffff != 0)
                .count();
            assert!(expected.statistics.nonzero_count <= expected.count);
            let witness_nonzero_count = actual
                .values
                .iter()
                .filter(|value| value.abs() > expected.statistics.nonzero_witness_floor)
                .count();
            assert!(witness_nonzero_count <= nonzero_count);
            assert!(expected.statistics.nonzero_witness_count <= expected.statistics.nonzero_count);
            assert_eq!(
                nonzero_count,
                expected.statistics.nonzero_count,
                "raw nonzero-count mismatch for {}: Rust first={:?}, Torch min={:?} max={:?}",
                actual.name,
                actual.values.first(),
                expected.statistics.minimum_f32,
                expected.statistics.maximum_f32,
            );
            let minimum = actual.values.iter().copied().fold(f32::INFINITY, f32::min);
            let maximum = actual
                .values
                .iter()
                .copied()
                .fold(f32::NEG_INFINITY, f32::max);
            assert_close(minimum, expected.statistics.minimum_f32, absolute, relative);
            assert_close(maximum, expected.statistics.maximum_f32, absolute, relative);
            let sum = actual
                .values
                .iter()
                .map(|value| f64::from(*value))
                .sum::<f64>();
            let sum_abs = actual
                .values
                .iter()
                .map(|value| f64::from(*value).abs())
                .sum::<f64>();
            let sum_squares = actual
                .values
                .iter()
                .map(|value| f64::from(*value) * f64::from(*value))
                .sum::<f64>();
            let count = actual.values.len() as f64;
            assert_close_f64(
                sum / count,
                expected.statistics.sum_f64 / count,
                f64::from(absolute),
                f64::from(relative),
            );
            assert_close_f64(
                sum_abs / count,
                expected.statistics.sum_abs_f64 / count,
                f64::from(absolute),
                f64::from(relative),
            );
            assert_close_f64(
                sum_squares / count,
                expected.statistics.sum_squares_f64 / count,
                f64::from(absolute),
                f64::from(relative),
            );
            for probe in &expected.probes {
                assert!(probe.index < actual.values.len());
                assert_close(actual.values[probe.index], probe.value, absolute, relative);
            }
        }
    }

    fn digest_bytes(bytes: &[u8]) -> String {
        format!("{:x}", Sha256::digest(bytes))
    }

    fn reduction_f32_bits(value: &str) -> u32 {
        let digits = value
            .strip_prefix("0x")
            .filter(|digits| digits.len() == 8)
            .expect("loss-reduction f32 bits use exact 0x plus eight-hex framing");
        u32::from_str_radix(digits, 16).expect("loss-reduction f32 bits parse")
    }

    fn reduction_scalar_bits(scalar: &LossReductionScalar) -> u32 {
        let bits = reduction_f32_bits(&scalar.f32_bits);
        assert_eq!(scalar.value.to_bits(), bits);
        bits
    }

    fn assert_gauge_record(
        actual: &NativeScorerBiasGaugeRecordV1,
        expected: &GoldenScorerBiasGauge,
    ) -> bool {
        assert_eq!(actual.parameter_name, expected.parameter_name);
        assert_eq!(actual.parameter_name, CANONICAL_GAUGE_PARAMETERS_V1[0]);
        assert_eq!(actual.substep_count, expected.substep_count);
        assert_eq!(actual.substep_bounds.len(), actual.substep_count);
        assert_eq!(expected.substep_bounds.len(), expected.substep_count);

        let mut reconstructed_total_action_count = 0usize;
        let mut reconstructed_max_action_count = 0usize;
        let mut reconstructed_sum_abs_coefficients = 0.0f64;
        let mut reconstructed_per_substep_bound = 0.0f64;
        for (actual_bound, expected_bound) in
            actual.substep_bounds.iter().zip(&expected.substep_bounds)
        {
            assert_eq!(actual_bound.action_count, expected_bound.action_count);
            let expected_operation_count = actual_bound
                .action_count
                .checked_mul(8)
                .and_then(|value| value.checked_add(8))
                .unwrap();
            assert_eq!(actual_bound.gamma_operation_count, expected_operation_count);
            assert_eq!(
                expected_bound.gamma_operation_count,
                expected_operation_count
            );
            let reconstructed_gamma = f32_gamma(expected_operation_count).unwrap();
            assert_eq!(actual_bound.gamma.to_bits(), reconstructed_gamma.to_bits());
            assert_close_f64(
                expected_bound.gamma_f64,
                reconstructed_gamma,
                1.0e-18,
                1.0e-15,
            );
            assert_close_f64(
                actual_bound.abs_policy_coefficient,
                expected_bound.abs_policy_coefficient_f64,
                5.0e-5,
                5.0e-5,
            );
            assert_eq!(
                actual_bound.bound_component.to_bits(),
                (actual_bound.abs_policy_coefficient * reconstructed_gamma).to_bits()
            );
            assert_close_f64(
                expected_bound.bound_component_f64,
                expected_bound.abs_policy_coefficient_f64 * expected_bound.gamma_f64,
                1.0e-18,
                1.0e-15,
            );

            reconstructed_total_action_count = reconstructed_total_action_count
                .checked_add(actual_bound.action_count)
                .unwrap();
            reconstructed_max_action_count =
                reconstructed_max_action_count.max(actual_bound.action_count);
            reconstructed_sum_abs_coefficients += actual_bound.abs_policy_coefficient;
            reconstructed_per_substep_bound += actual_bound.bound_component;
        }
        assert_eq!(actual.total_action_count, reconstructed_total_action_count);
        assert_eq!(actual.total_action_count, expected.total_action_count);
        assert_eq!(actual.max_action_count, reconstructed_max_action_count);
        assert_eq!(actual.max_action_count, expected.max_action_count);
        assert_eq!(
            actual.sum_abs_policy_coefficients.to_bits(),
            reconstructed_sum_abs_coefficients.to_bits()
        );
        assert_close_f64(
            actual.sum_abs_policy_coefficients,
            expected.sum_abs_policy_coefficients_f64,
            5.0e-5,
            5.0e-5,
        );
        assert_eq!(
            actual.per_substep_bound_sum.to_bits(),
            reconstructed_per_substep_bound.to_bits()
        );
        assert_close_f64(
            expected.per_substep_bound_sum_f64,
            expected
                .substep_bounds
                .iter()
                .map(|bound| bound.bound_component_f64)
                .sum::<f64>(),
            1.0e-18,
            1.0e-15,
        );

        let cross_gamma = f32_gamma(actual.substep_count.saturating_sub(1)).unwrap();
        let reconstructed_cross_bound = cross_gamma * 2.0 * actual.sum_abs_policy_coefficients;
        assert_eq!(
            actual.cross_substep_bound.to_bits(),
            reconstructed_cross_bound.to_bits()
        );
        let expected_cross_bound = cross_gamma * 2.0 * expected.sum_abs_policy_coefficients_f64;
        assert_close_f64(
            expected.cross_substep_bound_f64,
            expected_cross_bound,
            1.0e-18,
            1.0e-15,
        );
        assert_eq!(
            actual.derived_absolute_bound.to_bits(),
            (actual.per_substep_bound_sum + actual.cross_substep_bound).to_bits()
        );
        assert_close_f64(
            expected.derived_absolute_bound_f64,
            expected.per_substep_bound_sum_f64 + expected.cross_substep_bound_f64,
            1.0e-18,
            1.0e-15,
        );
        assert!(f64::from(actual.raw_gradient_residual).abs() <= actual.derived_absolute_bound);
        assert!(
            f64::from(expected.raw_gradient_residual.value).abs()
                <= expected.derived_absolute_bound_f64
        );
        assert!(
            f64::from(actual.raw_gradient_residual - expected.raw_gradient_residual.value).abs()
                <= actual.derived_absolute_bound + expected.derived_absolute_bound_f64,
            "cross-lane scorer-bias residuals exceed the sum of their independently derived bounds"
        );
        assert_eq!(actual.canonical_gradient.to_bits(), 0);
        assert_eq!(expected.canonical_gradient.value.to_bits(), 0);
        assert_eq!(actual.parameter_before_bits, actual.parameter_after_bits);
        assert_eq!(
            expected.parameter_before_bits,
            expected.parameter_after_bits
        );
        assert_eq!(
            format!("0x{:08x}", actual.parameter_before_bits),
            expected.parameter_before_bits
        );
        assert!(actual.high_precision_residual.is_finite());
        assert!(expected.high_precision_residual_f64.is_finite());
        let actual_shrinks = actual.raw_gradient_residual.to_bits() & 0x7fff_ffff != 0
            && actual.high_precision_residual.abs() < f64::from(actual.raw_gradient_residual).abs();
        if actual.raw_gradient_residual.to_bits() & 0x7fff_ffff != 0 {
            assert!(actual_shrinks);
        }
        if expected.raw_gradient_residual.value.to_bits() & 0x7fff_ffff != 0 {
            assert!(
                expected.high_precision_residual_f64.abs()
                    < f64::from(expected.raw_gradient_residual.value).abs()
            );
        }
        actual_shrinks
    }

    fn assert_tape_span_v1(cursor: &mut usize, span: TapeSpanV1, expected_len: usize) {
        assert_eq!(span.start, *cursor);
        assert_eq!(span.len, expected_len);
        *cursor += expected_len;
    }

    fn assert_two_layer_tape_spans_v1(
        cursor: &mut usize,
        tape: TwoLayerTapeV1,
        rows: usize,
        input_dim: usize,
    ) {
        assert_eq!(tape.rows, rows);
        assert_tape_span_v1(cursor, tape.input, rows * input_dim);
        assert_tape_span_v1(cursor, tape.first_output, rows * HIDDEN_DIM_V1);
        assert_tape_span_v1(cursor, tape.second_output, rows * HIDDEN_DIM_V1);
    }

    #[test]
    fn decision_tape_arenas_are_checked_contiguous_and_cover_optional_topologies() {
        let (forward, _) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let builder = NativePolicyPackedForwardBuilderV1::from_model_v1(&model).unwrap();
        for (name, expected_capacity) in [
            (
                "zero_edges_zero_action_refs",
                DecisionTapeArenaCapacityV1 {
                    f32_count: 3_848,
                    usize_count: 4,
                    scratch_f32_count: 1_280,
                },
            ),
            (
                "ordered_edges_and_action_refs",
                DecisionTapeArenaCapacityV1 {
                    f32_count: 6_685,
                    usize_count: 20,
                    scratch_f32_count: 1_280,
                },
            ),
        ] {
            let case = case_by_name(&forward, name);
            let counts = encoded(case)
                .validate(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
            assert_eq!(
                DecisionTapeArenaCapacityV1::checked_v1(counts).unwrap(),
                expected_capacity
            );
            let expected = model.forward_v1(encoded(case)).unwrap();
            let packed = builder.forward_v1(encoded(case)).unwrap();
            let tape = &packed.tape;
            assert_eq!(tape.f32_arena.len(), expected_capacity.f32_count);
            assert_eq!(tape.usize_arena.len(), expected_capacity.usize_count);
            assert!(tape.f32_arena.capacity() >= tape.f32_arena.len());
            assert!(tape.usize_arena.capacity() >= tape.usize_arena.len());
            assert_eq!(tape.logits_v1(), expected.logits);
            assert_eq!(tape.value_v1().to_bits(), expected.value.to_bits());
            assert_eq!(
                tape.object_card_ids_v1(),
                case.object_card_ids
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                tape.object_groups_v1(),
                case.object_groups
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                tape.edge_source_indices_v1(),
                case.edge_source_indices
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                tape.edge_target_indices_v1(),
                case.edge_target_indices
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                tape.action_ref_action_indices_v1(),
                case.action_ref_action_indices
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                tape.action_ref_node_indices_v1(),
                case.action_ref_node_indices
                    .iter()
                    .map(|value| *value as usize)
                    .collect::<Vec<_>>()
            );

            let mut usize_cursor = 0usize;
            assert_tape_span_v1(&mut usize_cursor, tape.object_card_ids, counts.object_count);
            assert_tape_span_v1(&mut usize_cursor, tape.object_groups, counts.object_count);
            assert_tape_span_v1(
                &mut usize_cursor,
                tape.edge_source_indices,
                counts.edge_count,
            );
            assert_tape_span_v1(
                &mut usize_cursor,
                tape.edge_target_indices,
                counts.edge_count,
            );
            assert_tape_span_v1(
                &mut usize_cursor,
                tape.action_ref_action_indices,
                counts.action_ref_count,
            );
            assert_tape_span_v1(
                &mut usize_cursor,
                tape.action_ref_node_indices,
                counts.action_ref_count,
            );
            assert_eq!(usize_cursor, tape.usize_arena.len());

            let mut f32_cursor = 0usize;
            assert_two_layer_tape_spans_v1(
                &mut f32_cursor,
                tape.object_encoder,
                counts.object_count,
                OBJECT_ENCODER_INPUT,
            );
            match tape.edge_encoder {
                Some(edge_encoder) => assert_two_layer_tape_spans_v1(
                    &mut f32_cursor,
                    edge_encoder,
                    counts.edge_count,
                    EDGE_ENCODER_INPUT,
                ),
                None => assert_eq!(counts.edge_count, 0),
            }
            assert_two_layer_tape_spans_v1(
                &mut f32_cursor,
                tape.node_update,
                counts.object_count,
                NODE_UPDATE_INPUT,
            );
            assert_two_layer_tape_spans_v1(
                &mut f32_cursor,
                tape.state_encoder,
                1,
                STATE_ENCODER_INPUT,
            );
            match tape.action_ref_encoder {
                Some(action_ref_encoder) => assert_two_layer_tape_spans_v1(
                    &mut f32_cursor,
                    action_ref_encoder,
                    counts.action_ref_count,
                    ACTION_REF_ENCODER_INPUT,
                ),
                None => assert_eq!(counts.action_ref_count, 0),
            }
            assert_two_layer_tape_spans_v1(
                &mut f32_cursor,
                tape.action_encoder,
                counts.action_count,
                ACTION_ENCODER_INPUT,
            );
            assert_tape_span_v1(
                &mut f32_cursor,
                tape.scorer_input,
                counts.action_count * SCORER_INPUT,
            );
            assert_tape_span_v1(
                &mut f32_cursor,
                tape.scorer_hidden,
                counts.action_count * HIDDEN_DIM_V1,
            );
            assert_tape_span_v1(&mut f32_cursor, tape.logits, counts.action_count);
            assert_tape_span_v1(&mut f32_cursor, tape.value_hidden, HIDDEN_DIM_V1);
            assert_tape_span_v1(&mut f32_cursor, tape.value, 1);
            assert_eq!(f32_cursor, tape.f32_arena.len());
        }

        assert_eq!(
            DecisionTapeArenaCapacityV1::checked_v1(ValidatedCountsV1 {
                object_count: usize::MAX,
                edge_count: 0,
                action_count: 1,
                action_ref_count: 0,
            }),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert_eq!(
            TapeSpanV1::checked_v1(usize::MAX, 1),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        let oversized_f32_capacity = isize::MAX as usize / std::mem::size_of::<f32>() + 1;
        assert_eq!(
            checked_tape_vec_capacity_v1::<f32>(oversized_f32_capacity),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        let mut too_small_f32 = Vec::with_capacity(1);
        assert_eq!(
            append_external_f32_v1(&mut too_small_f32, &[1.0, 2.0]),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert!(too_small_f32.is_empty());
        let mut too_small_usize = Vec::new();
        assert_eq!(
            append_usize_casts_v1(&mut too_small_usize, &[0]),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert!(too_small_usize.is_empty());

        let mut invalid_source_f32 = Vec::with_capacity(2);
        invalid_source_f32.push(7.0);
        let invalid_source_before = invalid_source_f32.clone();
        assert_eq!(
            append_arena_f32_v1(
                &mut invalid_source_f32,
                TapeSpanV1::checked_v1(1, 1).unwrap()
            ),
            Err(NativePolicyTrainErrorV1::ParameterManifest)
        );
        assert_eq!(invalid_source_f32, invalid_source_before);

        let mut too_small_copy = Vec::with_capacity(1);
        while too_small_copy.len() < too_small_copy.capacity() {
            too_small_copy.push(11.0);
        }
        let too_small_copy_before = too_small_copy.clone();
        assert_eq!(
            append_arena_f32_v1(&mut too_small_copy, TapeSpanV1::checked_v1(0, 1).unwrap()),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert_eq!(too_small_copy, too_small_copy_before);

        let mut too_small_zero = Vec::with_capacity(1);
        while too_small_zero.len() < too_small_zero.capacity() {
            too_small_zero.push(13.0);
        }
        let too_small_zero_before = too_small_zero.clone();
        assert_eq!(
            append_zeroed_f32_v1(&mut too_small_zero, 1),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert_eq!(too_small_zero, too_small_zero_before);

        let mut logical_scratch = Vec::with_capacity(2);
        logical_scratch.push(17.0);
        let logical_scratch_before = logical_scratch.clone();
        assert_eq!(
            resize_tape_scratch_v1(&mut logical_scratch, 2, 1),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert_eq!(logical_scratch, logical_scratch_before);

        let mut physical_scratch = Vec::with_capacity(1);
        physical_scratch.push(19.0);
        let physical_scratch_before = physical_scratch.clone();
        let beyond_physical_capacity = physical_scratch.capacity() + 1;
        assert_eq!(
            resize_tape_scratch_v1(
                &mut physical_scratch,
                beyond_physical_capacity,
                beyond_physical_capacity
            ),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SizeOverflow("decision_tape_arena")
            ))
        );
        assert_eq!(physical_scratch, physical_scratch_before);
    }

    fn assert_fixed_partition_bounds_v1(group_count: usize, expected_bounds: &[(usize, usize)]) {
        let bounds = (0..FIXED_BACKWARD_PARTITION_COUNT_V1)
            .map(|partition_ordinal| {
                fixed_partition_reverse_bounds_v1(
                    group_count,
                    FIXED_BACKWARD_PARTITION_COUNT_V1,
                    partition_ordinal,
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(bounds, expected_bounds);
        assert_eq!(bounds.len(), FIXED_BACKWARD_PARTITION_COUNT_V1);

        let mut cursor = 0;
        let mut lengths = Vec::with_capacity(bounds.len());
        for &(start, end) in &bounds {
            assert_eq!(start, cursor);
            assert!(start <= end);
            assert!(end <= group_count);
            lengths.push(end - start);
            cursor = end;
        }
        assert_eq!(cursor, group_count);
        assert!(lengths.iter().max().unwrap() - lengths.iter().min().unwrap() <= 1);
        assert_eq!(
            bounds
                .iter()
                .flat_map(|&(start, end)| start..end)
                .collect::<Vec<_>>(),
            (0..group_count).collect::<Vec<_>>()
        );
    }

    #[test]
    fn fixed_partition_parallel_backward_is_deterministic_topology_invariant_and_bounded() {
        const GRADIENT_ABSOLUTE_BOUND: f32 = 1.0e-5;
        const GRADIENT_RELATIVE_BOUND: f32 = 1.0e-5;
        const TRAIN_STATE_ABSOLUTE_BOUND: f32 = 1.0e-6;
        const TRAIN_STATE_RELATIVE_BOUND: f32 = 1.0e-6;

        assert_ne!(
            FIXED_PARTITION_PARALLEL_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1,
            NATIVE_POLICY_TRAIN_STEP_NUMERICAL_BACKEND_IDENTITY_V1
        );
        assert_eq!(FIXED_BACKWARD_PARTITION_COUNT_V1, 4);
        for (group_count, expected_bounds) in [
            (1, &[(0, 1), (1, 1), (1, 1), (1, 1)][..]),
            (2, &[(0, 1), (1, 2), (2, 2), (2, 2)][..]),
            (3, &[(0, 1), (1, 2), (2, 3), (3, 3)][..]),
            (4, &[(0, 1), (1, 2), (2, 3), (3, 4)][..]),
            (5, &[(0, 2), (2, 3), (3, 4), (4, 5)][..]),
            (10, &[(0, 3), (3, 6), (6, 8), (8, 10)][..]),
        ] {
            assert_fixed_partition_bounds_v1(group_count, expected_bounds);
        }

        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let step = &golden.steps[2];
        let expected_outputs = expected_outputs_for_step(&model, &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let all_groups = groups_for_step(step, &substeps);
        assert!(all_groups.len() >= 10);
        for group_count in [1, 2, 3, 4, 5, 10] {
            let selected_groups = &all_groups[..group_count];
            let single_worker_control =
                FixedPartitionBackwardTestControlV1::new_v1(None, None, None);
            let mut single_worker_state =
                NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
            let single_worker_result = {
                let _guard = install_fixed_partition_backward_test_control_v1(Arc::clone(
                    &single_worker_control,
                ));
                single_worker_state
                    .train_step_with_fixed_partition_parallel_backward_v1(
                        selected_groups,
                        golden.value_coefficient,
                        golden.optimizer.learning_rate,
                        1,
                        1,
                    )
                    .unwrap()
            };
            let single_worker_snapshot = single_worker_state.snapshot_v1().unwrap();
            assert_eq!(
                single_worker_control.attempted_partition_count_v1(),
                FIXED_BACKWARD_PARTITION_COUNT_V1
            );
            assert_eq!(single_worker_control.spawn_counts_v1(), (0, 0, 0));

            let four_worker_control = FixedPartitionBackwardTestControlV1::new_v1(None, None, None);
            let mut four_worker_state =
                NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
            let four_worker_result = {
                let _guard = install_fixed_partition_backward_test_control_v1(Arc::clone(
                    &four_worker_control,
                ));
                four_worker_state
                    .train_step_with_fixed_partition_parallel_backward_v1(
                        selected_groups,
                        golden.value_coefficient,
                        golden.optimizer.learning_rate,
                        1,
                        4,
                    )
                    .unwrap()
            };
            assert_eq!(
                four_worker_control.attempted_partition_count_v1(),
                FIXED_BACKWARD_PARTITION_COUNT_V1
            );
            assert_eq!(four_worker_control.spawn_counts_v1(), (4, 4, 0));
            assert_eq!(four_worker_result, single_worker_result);
            assert_eq!(
                four_worker_state.snapshot_v1().unwrap(),
                single_worker_snapshot
            );
        }
        let groups = &all_groups[..8];

        let mut sequential_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let sequential_result = sequential_state
            .train_step_v1(
                groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let sequential_snapshot = sequential_state.snapshot_v1().unwrap();

        let mut topology_reference = None;
        for worker_limit in [1, 2, 3, 4] {
            let mut parallel_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
            let parallel_result = parallel_state
                .train_step_with_fixed_partition_parallel_backward_v1(
                    groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    1,
                    worker_limit,
                )
                .unwrap();
            let parallel_snapshot = parallel_state.snapshot_v1().unwrap();
            if let Some((reference_result, reference_snapshot)) = topology_reference.as_ref() {
                assert_eq!(&parallel_result, reference_result);
                assert_eq!(&parallel_snapshot, reference_snapshot);
            } else {
                topology_reference = Some((parallel_result.clone(), parallel_snapshot.clone()));
            }
        }
        let (parallel_result, parallel_snapshot) = topology_reference.unwrap();

        let parallel_state_sha256 = hash_owned_train_snapshot_v1(&parallel_snapshot);
        let sequential_state_sha256 = hash_owned_train_snapshot_v1(&sequential_snapshot);
        assert_ne!(parallel_state_sha256, sequential_state_sha256);
        let (witness_target, expected_parallel_state_sha256) =
            recorded_fixed_partition_train_state_sha256_v1();
        assert_eq!(
            hex_sha256(parallel_state_sha256),
            expected_parallel_state_sha256,
            "fixed-partition exact state witness drifted on {witness_target}"
        );

        assert_eq!(
            parallel_result.policy_sum.to_bits(),
            sequential_result.policy_sum.to_bits()
        );
        assert_eq!(
            parallel_result.value_sum.to_bits(),
            sequential_result.value_sum.to_bits()
        );
        assert_eq!(
            parallel_result.loss.to_bits(),
            sequential_result.loss.to_bits()
        );
        assert_eq!(parallel_result.adam_step, sequential_result.adam_step);
        assert_eq!(
            parallel_result.selected_outputs,
            sequential_result.selected_outputs
        );
        assert_eq!(
            parallel_result.physical_terms,
            sequential_result.physical_terms
        );
        assert_named_tensors_within_strict_bounds_v1(
            &parallel_result.gradients,
            &sequential_result.gradients,
            GRADIENT_ABSOLUTE_BOUND,
            GRADIENT_RELATIVE_BOUND,
        );

        let mut parallel_gauge = parallel_result.scorer_bias_gauge.clone();
        let mut sequential_gauge = sequential_result.scorer_bias_gauge.clone();
        let parallel_raw = parallel_gauge.raw_gradient_residual;
        let sequential_raw = sequential_gauge.raw_gradient_residual;
        parallel_gauge.raw_gradient_residual = 0.0;
        sequential_gauge.raw_gradient_residual = 0.0;
        assert_eq!(parallel_gauge, sequential_gauge);
        assert!(
            f64::from(parallel_raw - sequential_raw).abs()
                <= parallel_result.scorer_bias_gauge.derived_absolute_bound
                    + sequential_result.scorer_bias_gauge.derived_absolute_bound
        );

        assert_eq!(parallel_snapshot.adam_step, sequential_snapshot.adam_step);
        assert_eq!(
            parallel_snapshot.scorer_bias_anchor_bits,
            sequential_snapshot.scorer_bias_anchor_bits
        );
        assert_named_tensors_within_strict_bounds_v1(
            &parallel_snapshot.parameters,
            &sequential_snapshot.parameters,
            TRAIN_STATE_ABSOLUTE_BOUND,
            TRAIN_STATE_RELATIVE_BOUND,
        );
        assert_named_tensors_within_strict_bounds_v1(
            &parallel_snapshot.first_moments,
            &sequential_snapshot.first_moments,
            TRAIN_STATE_ABSOLUTE_BOUND,
            TRAIN_STATE_RELATIVE_BOUND,
        );
        assert_named_tensors_within_strict_bounds_v1(
            &parallel_snapshot.second_moments,
            &sequential_snapshot.second_moments,
            TRAIN_STATE_ABSOLUTE_BOUND,
            TRAIN_STATE_RELATIVE_BOUND,
        );

        let fallback_control = FixedPartitionBackwardTestControlV1::new_v1(Some(1), None, None);
        let mut fallback_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let fallback_result = {
            let _guard =
                install_fixed_partition_backward_test_control_v1(Arc::clone(&fallback_control));
            fallback_state
                .train_step_with_fixed_partition_parallel_backward_v1(
                    groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    1,
                    3,
                )
                .unwrap()
        };
        assert_eq!(fallback_control.attempted_partition_count_v1(), 4);
        assert_eq!(fallback_control.spawn_counts_v1(), (2, 1, 1));
        assert_eq!(fallback_result, parallel_result);
        assert_eq!(fallback_state.snapshot_v1().unwrap(), parallel_snapshot);

        let mut failed_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let before_failure = failed_state.snapshot_v1().unwrap();
        let control = FixedPartitionBackwardTestControlV1::new_v1(None, Some(2), None);
        let error = {
            let _guard = install_fixed_partition_backward_test_control_v1(Arc::clone(&control));
            failed_state
                .train_step_with_fixed_partition_parallel_backward_v1(
                    groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    1,
                    3,
                )
                .unwrap_err()
        };
        assert_eq!(error, NativePolicyTrainErrorV1::ParameterManifest);
        assert_eq!(
            control.attempted_partition_count_v1(),
            FIXED_BACKWARD_PARTITION_COUNT_V1
        );
        assert_eq!(control.spawn_counts_v1(), (2, 2, 0));
        assert_eq!(failed_state.snapshot_v1().unwrap(), before_failure);

        let mut panicked_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let before_panic = panicked_state.snapshot_v1().unwrap();
        let panic_control = FixedPartitionBackwardTestControlV1::new_v1(None, None, Some(2));
        let panic_error = {
            let _guard =
                install_fixed_partition_backward_test_control_v1(Arc::clone(&panic_control));
            panicked_state
                .train_step_with_fixed_partition_parallel_backward_v1(
                    groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    1,
                    3,
                )
                .unwrap_err()
        };
        assert_eq!(
            panic_error,
            NativePolicyTrainErrorV1::FixedPartitionBackwardWorkerPanicked {
                partition_ordinal: 2
            }
        );
        assert_eq!(
            panic_control.attempted_partition_count_v1(),
            FIXED_BACKWARD_PARTITION_COUNT_V1
        );
        assert_eq!(panic_control.spawn_counts_v1(), (2, 2, 0));
        assert_eq!(panicked_state.snapshot_v1().unwrap(), before_panic);

        let mut zero_worker_state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before_zero_worker = zero_worker_state.snapshot_v1().unwrap();
        let zero_worker_control = FixedPartitionBackwardTestControlV1::new_v1(None, None, None);
        let zero_worker_error = {
            let _guard =
                install_fixed_partition_backward_test_control_v1(Arc::clone(&zero_worker_control));
            zero_worker_state
                .train_step_with_fixed_partition_parallel_backward_v1(
                    groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    1,
                    0,
                )
                .unwrap_err()
        };
        assert_eq!(
            zero_worker_error,
            NativePolicyTrainErrorV1::FixedPartitionBackwardWorkerLimitZero
        );
        assert_eq!(zero_worker_control.attempted_partition_count_v1(), 0);
        assert_eq!(zero_worker_control.spawn_counts_v1(), (0, 0, 0));
        assert_eq!(zero_worker_state.snapshot_v1().unwrap(), before_zero_worker);
    }

    /// Packed tapes come from the rollout's platform-math forward, so the
    /// portable math (B5) refuses them before any change.
    #[test]
    fn portable_math_refuses_packed_tapes_before_any_change() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        state.set_training_math_v1(TrainingMathV1::PortableV1);
        let before = state.snapshot_v1().unwrap();
        let builder = NativePolicyPackedForwardBuilderV1::from_model_v1(state.model_v1()).unwrap();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let tape = builder.forward_v1(encoded(case)).unwrap();
        let logit_bits = tape
            .logits_v1()
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>();
        let substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Packed {
                encoded: Box::new(encoded(case)),
                tape: &tape,
            },
            selected_action_index: 0,
            expected_raw_action_logit_bits: &logit_bits,
            expected_value_bits: tape.value_v1().to_bits(),
        }];
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        assert_eq!(
            state
                .train_step_v1(
                    &groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                )
                .unwrap_err(),
            NativePolicyTrainErrorV1::PortableMathUnsupported {
                path: "packed forward input"
            }
        );
        assert_eq!(state.snapshot_v1().unwrap(), before);
    }

    #[test]
    fn packed_parallel_recompute_is_bit_identical_to_scalar_reference() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut scalar_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let mut parallel_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let mut spawn_fallback_state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let builder =
            NativePolicyPackedForwardBuilderV1::from_model_v1(scalar_state.model_v1()).unwrap();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let packed_tape = builder.forward_v1(encoded(case)).unwrap();
        let expected_logit_bits = packed_tape
            .logits_v1()
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>();
        let expected_value_bits = packed_tape.value_v1().to_bits();
        let substeps = (0..PACKED_RECOMPUTE_MIN_SUBSTEPS_V1)
            .map(|_| NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Packed {
                    encoded: Box::new(encoded(case)),
                    tape: &packed_tape,
                },
                selected_action_index: 0,
                expected_raw_action_logit_bits: &expected_logit_bits,
                expected_value_bits,
            })
            .collect::<Vec<_>>();
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];

        let scalar_count_before = packed_actual_recompute_call_count_for_test_v1();
        let scalar_result = scalar_state
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - scalar_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        let parallel_count_before = packed_actual_recompute_call_count_for_test_v1();
        let parallel_result = parallel_state
            .train_step_with_recompute_workers_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
            )
            .unwrap();
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - parallel_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        assert_eq!(parallel_result, scalar_result);
        assert_eq!(
            parallel_state.snapshot_v1().unwrap(),
            scalar_state.snapshot_v1().unwrap()
        );

        let spawn_failure_control = PackedRecomputeTestControlV1::new_v1(Some(1), Vec::new());
        let fallback_count_before = packed_actual_recompute_call_count_for_test_v1();
        let spawn_fallback_result = {
            let _guard =
                install_packed_recompute_test_control_v1(Arc::clone(&spawn_failure_control));
            spawn_fallback_state
                .train_step_with_recompute_workers_v1(
                    &groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    PACKED_RECOMPUTE_MAX_WORKERS_V1,
                )
                .unwrap()
        };
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - fallback_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64,
            "actual forwards include the inline fallback chunk"
        );
        assert_eq!(
            spawn_failure_control.spawn_counts_v1(),
            (PACKED_RECOMPUTE_MAX_WORKERS_V1, 3, 1),
            "exactly one of four bounded worker chunks falls back inline"
        );
        assert_eq!(
            spawn_failure_control.reconstructed_outcome_count_v1(),
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1
        );
        assert_eq!(spawn_fallback_result, scalar_result);
        assert_eq!(
            spawn_fallback_state.snapshot_v1().unwrap(),
            scalar_state.snapshot_v1().unwrap()
        );
    }

    #[test]
    fn packed_parallel_recompute_preserves_validation_precedence_and_invalid_shape_fallback() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let baseline = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = baseline.snapshot_v1().unwrap();
        let builder =
            NativePolicyPackedForwardBuilderV1::from_model_v1(baseline.model_v1()).unwrap();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let valid_tape = builder.forward_v1(encoded(case)).unwrap();
        let expected_logit_bits = valid_tape
            .logits_v1()
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>();
        let mut later_bad_expected_logit_bits = expected_logit_bits.clone();
        later_bad_expected_logit_bits[0] ^= 1;
        let expected_value_bits = valid_tape.value_v1().to_bits();
        let substeps = (0..PACKED_RECOMPUTE_MIN_SUBSTEPS_V1)
            .map(|substep_index| NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Packed {
                    encoded: Box::new(encoded(case)),
                    tape: &valid_tape,
                },
                selected_action_index: 0,
                expected_raw_action_logit_bits: if substep_index == 1 {
                    &later_bad_expected_logit_bits
                } else {
                    &expected_logit_bits
                },
                expected_value_bits,
            })
            .collect::<Vec<_>>();
        let valid_shape_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];

        let mut first_error_state = baseline.clone();
        let later_panic_control =
            PackedRecomputeTestControlV1::new_v1(None, vec![PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 - 1]);
        let count_before = packed_actual_recompute_call_count_for_test_v1();
        let error = {
            let _guard = install_packed_recompute_test_control_v1(Arc::clone(&later_panic_control));
            first_error_state
                .train_step_with_recompute_workers_v1(
                    &valid_shape_groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    PACKED_RECOMPUTE_MAX_WORKERS_V1,
                )
                .unwrap_err()
        };
        assert!(matches!(
            error,
            NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                group_index: 0,
                substep_index: 1,
                action_index: 0,
                selected_action_index: 0,
                expected_bits,
                actual_bits,
            } if expected_bits != actual_bits
        ));
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64,
            "the counter records actual worker forwards, not consumed outcomes"
        );
        assert_eq!(
            later_panic_control.reconstructed_outcome_count_v1(),
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1,
            "all worker outcomes are reconstructed before ordinal consumption"
        );
        assert_eq!(
            later_panic_control.spawn_counts_v1(),
            (
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                0
            )
        );
        assert_eq!(first_error_state.snapshot_v1().unwrap(), before);

        let mut panic_first_state = baseline.clone();
        let earlier_panic_control = PackedRecomputeTestControlV1::new_v1(None, vec![0]);
        let panic_count_before = packed_actual_recompute_call_count_for_test_v1();
        let panic_payload = {
            let _guard =
                install_packed_recompute_test_control_v1(Arc::clone(&earlier_panic_control));
            match catch_unwind(AssertUnwindSafe(|| {
                panic_first_state.train_step_with_recompute_workers_v1(
                    &valid_shape_groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    PACKED_RECOMPUTE_MAX_WORKERS_V1,
                )
            })) {
                Ok(result) => panic!("expected injected worker panic, got {result:?}"),
                Err(payload) => payload,
            }
        };
        let panic_message = if let Some(message) = panic_payload.downcast_ref::<String>() {
            message.as_str()
        } else if let Some(message) = panic_payload.downcast_ref::<&'static str>() {
            message
        } else {
            panic!("injected worker panic payload must be a string")
        };
        assert_eq!(
            panic_message, "injected packed recompute panic at ordinal 0",
            "an earlier worker panic must outrank a later ordinary validation error"
        );
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - panic_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        assert_eq!(
            earlier_panic_control.reconstructed_outcome_count_v1(),
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1,
            "all worker outcomes are reconstructed before ordinal precedence is applied"
        );
        assert_eq!(
            earlier_panic_control.spawn_counts_v1(),
            (
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                0
            )
        );
        assert_eq!(panic_first_state.snapshot_v1().unwrap(), before);

        let fallback_order_substeps = (0..PACKED_RECOMPUTE_MIN_SUBSTEPS_V1)
            .map(|ordinal| NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Packed {
                    encoded: Box::new(encoded(case)),
                    tape: &valid_tape,
                },
                selected_action_index: 0,
                expected_raw_action_logit_bits: if matches!(ordinal, 17 | 32) {
                    &later_bad_expected_logit_bits
                } else {
                    &expected_logit_bits
                },
                expected_value_bits,
            })
            .collect::<Vec<_>>();
        let fallback_order_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &fallback_order_substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        let fallback_order_control = PackedRecomputeTestControlV1::new_v1(Some(1), Vec::new());
        let mut fallback_order_state = baseline.clone();
        let fallback_order_count_before = packed_actual_recompute_call_count_for_test_v1();
        let fallback_order_error = {
            let _guard =
                install_packed_recompute_test_control_v1(Arc::clone(&fallback_order_control));
            fallback_order_state
                .train_step_with_recompute_workers_v1(
                    &fallback_order_groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    PACKED_RECOMPUTE_MAX_WORKERS_V1 + 3,
                )
                .unwrap_err()
        };
        assert!(matches!(
            fallback_order_error,
            NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                group_index: 0,
                substep_index: 17,
                action_index: 0,
                selected_action_index: 0,
                expected_bits,
                actual_bits,
            } if expected_bits != actual_bits
        ));
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - fallback_order_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        assert_eq!(
            fallback_order_control.reconstructed_outcome_count_v1(),
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1,
            "inline and spawned chunks must both reconstruct before ordered consumption"
        );
        assert_eq!(
            fallback_order_control.spawn_counts_v1(),
            (PACKED_RECOMPUTE_MAX_WORKERS_V1, 3, 1),
            "a worker request above the cap must attempt only four chunks, with worker 1 inline"
        );
        assert_eq!(fallback_order_state.snapshot_v1().unwrap(), before);

        let invalid_shape_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 2,
            baseline_bits: 0,
        }];
        let mut invalid_shape_state = baseline;
        let fallback_count_before = packed_actual_recompute_call_count_for_test_v1();
        assert_eq!(
            invalid_shape_state.train_step_with_recompute_workers_v1(
                &invalid_shape_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
            ),
            Err(NativePolicyTrainErrorV1::InvalidTerminalReturn {
                group_index: 0,
                value: 2,
            })
        );
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - fallback_count_before,
            0,
            "invalid structural inputs must stay on the scalar first-error path"
        );
        assert_eq!(invalid_shape_state.snapshot_v1().unwrap(), before);

        let empty_substeps = [];
        let empty_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &empty_substeps,
            terminal_return: 0,
            baseline_bits: 0,
        }];
        assert_eq!(
            invalid_shape_state.train_step_with_recompute_workers_v1(
                &empty_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
            ),
            Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index: 0 })
        );
        assert_eq!(invalid_shape_state.snapshot_v1().unwrap(), before);
    }

    #[test]
    fn physical_substep_count_capture_is_exact_and_overflow_checked() {
        assert_eq!(physical_substep_count_u32_v1(3, 1), Ok(1));
        assert_eq!(
            physical_substep_count_u32_v1(3, u32::MAX as usize),
            Ok(u32::MAX)
        );
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            physical_substep_count_u32_v1(3, u32::MAX as usize + 1),
            Err(NativePolicyTrainErrorV1::PhysicalSubstepCountOverflow {
                group_index: 3,
                substep_count: u32::MAX as usize + 1,
            })
        );
    }

    #[test]
    fn packed_parallel_recompute_rethrows_earliest_worker_panic_and_retries_cleanly() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let baseline = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = baseline.snapshot_v1().unwrap();
        let mut scalar_state = baseline.clone();
        let mut panicking_state = baseline;
        let builder =
            NativePolicyPackedForwardBuilderV1::from_model_v1(scalar_state.model_v1()).unwrap();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let packed_tape = builder.forward_v1(encoded(case)).unwrap();
        let expected_logit_bits = packed_tape
            .logits_v1()
            .iter()
            .map(|value| value.to_bits())
            .collect::<Vec<_>>();
        let expected_value_bits = packed_tape.value_v1().to_bits();
        let substeps = (0..PACKED_RECOMPUTE_MIN_SUBSTEPS_V1)
            .map(|_| NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Packed {
                    encoded: Box::new(encoded(case)),
                    tape: &packed_tape,
                },
                selected_action_index: 0,
                expected_raw_action_logit_bits: &expected_logit_bits,
                expected_value_bits,
            })
            .collect::<Vec<_>>();
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        let scalar_result = scalar_state
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();

        let panic_control = PackedRecomputeTestControlV1::new_v1(None, vec![63, 17, 3]);
        let panic_count_before = packed_actual_recompute_call_count_for_test_v1();
        let panic_payload = {
            let _guard = install_packed_recompute_test_control_v1(Arc::clone(&panic_control));
            match catch_unwind(AssertUnwindSafe(|| {
                panicking_state.train_step_with_recompute_workers_v1(
                    &groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                    PACKED_RECOMPUTE_MAX_WORKERS_V1,
                )
            })) {
                Ok(result) => panic!("expected injected worker panic, got {result:?}"),
                Err(payload) => payload,
            }
        };
        let panic_message = if let Some(message) = panic_payload.downcast_ref::<String>() {
            message.as_str()
        } else if let Some(message) = panic_payload.downcast_ref::<&'static str>() {
            message
        } else {
            panic!("injected worker panic payload must be a string")
        };
        assert_eq!(
            panic_message, "injected packed recompute panic at ordinal 3",
            "ordered reconstruction must rethrow the earliest input ordinal"
        );
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - panic_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        assert_eq!(
            panic_control.reconstructed_outcome_count_v1(),
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1,
            "every worker outcome is reconstructed before the earliest panic is resumed"
        );
        assert_eq!(
            panic_control.spawn_counts_v1(),
            (
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
                0
            )
        );
        assert_eq!(panicking_state.snapshot_v1().unwrap(), before);

        let retry_count_before = packed_actual_recompute_call_count_for_test_v1();
        let retry_result = panicking_state
            .train_step_with_recompute_workers_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
                PACKED_RECOMPUTE_MAX_WORKERS_V1,
            )
            .unwrap();
        assert_eq!(
            packed_actual_recompute_call_count_for_test_v1() - retry_count_before,
            PACKED_RECOMPUTE_MIN_SUBSTEPS_V1 as u64
        );
        assert_eq!(retry_result, scalar_result);
        assert_eq!(
            panicking_state.snapshot_v1().unwrap(),
            scalar_state.snapshot_v1().unwrap()
        );
    }

    #[test]
    fn scorer_packed_tapes_are_exact_with_independent_recompute_and_drop_with_the_update() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut reference_state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let mut packed_state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();

        for step in &golden.steps {
            let expected_outputs =
                expected_outputs_for_step(reference_state.model_v1(), &forward, step);
            let reference_substeps = substeps_for_step(&forward, step, &expected_outputs);
            let reference_groups = groups_for_step(step, &reference_substeps);
            let lifetime_probe = Arc::new(());
            let packed_before = packed_state.snapshot_v1().unwrap();

            let packed_result = {
                let builder =
                    NativePolicyPackedForwardBuilderV1::from_model_v1(packed_state.model_v1())
                        .unwrap()
                        .with_lifetime_probe_for_test_v1(Arc::clone(&lifetime_probe));
                let calls_before_scorer = builder.forward_call_count_for_test_v1();
                let recompute_calls_before = packed_actual_recompute_call_count_for_test_v1();
                let packed_tapes = packed_tapes_for_step(&builder, &forward, step);
                let expected_forward_count = step
                    .groups
                    .iter()
                    .map(|group| group.substeps.len() as u64)
                    .sum::<u64>();
                let calls_after_scorer = builder.forward_call_count_for_test_v1();
                assert_eq!(
                    calls_after_scorer - calls_before_scorer,
                    expected_forward_count
                );
                let recompute_calls_before_train = packed_actual_recompute_call_count_for_test_v1();
                assert_eq!(recompute_calls_before_train, recompute_calls_before);
                assert_eq!(
                    Arc::strong_count(&lifetime_probe),
                    2 + expected_forward_count as usize,
                    "one builder and one owner per packed tape"
                );
                let packed_substeps =
                    packed_substeps_for_step(&forward, step, &expected_outputs, &packed_tapes);
                let packed_groups = groups_for_step(step, &packed_substeps);
                let result = packed_state
                    .train_step_v1(
                        &packed_groups,
                        golden.value_coefficient,
                        golden.optimizer.learning_rate,
                    )
                    .unwrap();
                assert_eq!(
                    builder.forward_call_count_for_test_v1(),
                    calls_after_scorer,
                    "learning must not use the scorer-owned forward builder"
                );
                assert_eq!(
                    packed_actual_recompute_call_count_for_test_v1() - recompute_calls_before_train,
                    expected_forward_count,
                    "packed learning must independently recompute every substep exactly once"
                );
                result
            };
            assert_eq!(
                Arc::strong_count(&lifetime_probe),
                1,
                "packed tapes must not escape their update"
            );
            let dense_gradients = packed_result
                .gradients
                .iter()
                .map(|parameter| parameter.values.clone())
                .collect::<Vec<_>>();
            let dense_first_before = packed_before
                .first_moments
                .iter()
                .map(|parameter| parameter.values.clone())
                .collect::<Vec<_>>();
            let dense_second_before = packed_before
                .second_moments
                .iter()
                .map(|parameter| parameter.values.clone())
                .collect::<Vec<_>>();
            let (mut dense_parameters, mut dense_first, mut dense_second) = adam_update_impl(
                &packed_before.parameters,
                &dense_gradients,
                &dense_first_before,
                &dense_second_before,
                packed_result.adam_step,
                golden.optimizer.learning_rate,
                false,
                TrainingMathV1::PlatformLibm,
            )
            .unwrap();
            dense_parameters[SCORER_SECOND_BIAS].values[0] =
                packed_before.parameters[SCORER_SECOND_BIAS].values[0];
            dense_first[SCORER_SECOND_BIAS][0] = 0.0;
            dense_second[SCORER_SECOND_BIAS][0] = 0.0;
            let dense_expected = NativePolicyValueTrainSnapshotV1 {
                adam_step: packed_result.adam_step,
                scorer_bias_anchor_bits: packed_before.scorer_bias_anchor_bits,
                first_moments: named_state_snapshot(&dense_parameters, &dense_first),
                second_moments: named_state_snapshot(&dense_parameters, &dense_second),
                parameters: dense_parameters,
            };
            assert_eq!(packed_state.snapshot_v1().unwrap(), dense_expected);

            let calls_before_reference = forward_with_tape_call_count_for_test_v1();
            let reference_result = reference_state
                .train_step_v1(
                    &reference_groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                )
                .unwrap();
            let expected_reference_forwards = step
                .groups
                .iter()
                .map(|group| group.substeps.len() as u64)
                .sum::<u64>();
            assert_eq!(
                forward_with_tape_call_count_for_test_v1() - calls_before_reference,
                expected_reference_forwards
            );
            assert_eq!(packed_result, reference_result);
            assert_eq!(
                packed_state.snapshot_v1().unwrap(),
                reference_state.snapshot_v1().unwrap()
            );
        }
    }

    #[test]
    fn corrupt_packed_tape_and_model_generation_fail_before_state_mutation() {
        let (forward, golden) = fixtures();
        let step = &golden.steps[0];
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let baseline = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = baseline.snapshot_v1().unwrap();
        let expected_outputs = expected_outputs_for_step(baseline.model_v1(), &forward, step);

        let mut corrupt_tape_state = baseline.clone();
        let builder =
            NativePolicyPackedForwardBuilderV1::from_model_v1(baseline.model_v1()).unwrap();
        let mut corrupt_tapes = packed_tapes_for_step(&builder, &forward, step);
        let mut corruption = None;
        for (group_index, (golden_group, tape_group)) in
            step.groups.iter().zip(&mut corrupt_tapes).enumerate()
        {
            for (substep_index, (golden_substep, tape)) in
                golden_group.substeps.iter().zip(tape_group).enumerate()
            {
                if tape.corrupt_non_selected_logit_for_test_v1(golden_substep.selected_action_index)
                {
                    corruption = Some((
                        group_index,
                        substep_index,
                        golden_substep.selected_action_index,
                    ));
                    break;
                }
            }
            if corruption.is_some() {
                break;
            }
        }
        let (corrupt_group, corrupt_substep, selected_action_index) =
            corruption.expect("fixture contains a multi-action packed tape");
        let corrupt_substeps =
            packed_substeps_for_step(&forward, step, &expected_outputs, &corrupt_tapes);
        let corrupt_groups = groups_for_step(step, &corrupt_substeps);
        let error = corrupt_tape_state
            .train_step_v1(
                &corrupt_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap_err();
        assert!(matches!(
            error,
            NativePolicyTrainErrorV1::PackedForwardLogitBitsMismatch {
                group_index,
                substep_index,
                action_index,
                selected_action_index: actual_selected,
                expected_bits,
                actual_bits,
            } if group_index == corrupt_group
                && substep_index == corrupt_substep
                && action_index != selected_action_index
                && actual_selected == selected_action_index
                && expected_bits != actual_bits
        ));
        assert_eq!(corrupt_tape_state.snapshot_v1().unwrap(), before);

        let mut stale_generation_state = baseline;
        let mut stale_tapes = packed_tapes_for_step(&builder, &forward, step);
        stale_tapes[0][0].corrupt_model_generation_for_test_v1();
        let stale_substeps =
            packed_substeps_for_step(&forward, step, &expected_outputs, &stale_tapes);
        let stale_groups = groups_for_step(step, &stale_substeps);
        assert_eq!(
            stale_generation_state.train_step_v1(
                &stale_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            ),
            Err(
                NativePolicyTrainErrorV1::PackedForwardModelGenerationMismatch {
                    group_index: 0,
                    substep_index: 0,
                }
            )
        );
        assert_eq!(stale_generation_state.snapshot_v1().unwrap(), before);
    }

    #[test]
    fn exact_zero_adam_shortcut_matches_dense_bits_and_excludes_signed_zero() {
        let parameters = vec![NativeNamedParameterV1 {
            name: "shortcut.test",
            shape: vec![8],
            values: vec![1.0, -2.0, 3.0, 4.0, 5.0, 6.0, 0.0, -0.0],
        }];
        let gradients = vec![vec![0.0, -0.0, 0.0, 0.0, 0.25, 0.0, 0.0, 0.0]];
        let first = vec![vec![0.0, 0.0, -0.0, 0.0, 0.0, 0.5, 0.0, 0.0]];
        let second = vec![vec![0.0, 0.0, 0.0, -0.0, 0.0, 0.0, 0.5, 0.0]];
        for step in [1, 2, 4_096] {
            let math = TrainingMathV1::PlatformLibm;
            let dense = adam_update_impl(
                &parameters,
                &gradients,
                &first,
                &second,
                step,
                0.001,
                false,
                math,
            )
            .unwrap();
            let shortcut = adam_update_impl(
                &parameters,
                &gradients,
                &first,
                &second,
                step,
                0.001,
                true,
                math,
            )
            .unwrap();
            for (dense_values, shortcut_values) in [
                (&dense.0[0].values, &shortcut.0[0].values),
                (&dense.1[0], &shortcut.1[0]),
                (&dense.2[0], &shortcut.2[0]),
            ] {
                assert_eq!(
                    shortcut_values
                        .iter()
                        .map(|value| value.to_bits())
                        .collect::<Vec<_>>(),
                    dense_values
                        .iter()
                        .map(|value| value.to_bits())
                        .collect::<Vec<_>>()
                );
            }
        }
    }

    #[test]
    fn intermediate_torch_stack_vs_production_sequential_loss_reduction_holds() {
        let (forward, golden) = fixtures();
        let rung: LossReductionFixture =
            serde_json::from_str(LOSS_REDUCTION_JSON).expect("loss-reduction rung parses");

        assert_eq!(
            rung.schema,
            "native-policy-loss-reduction-intermediate-rung-v1"
        );
        assert_eq!(
            rung.identity,
            "torch-stack-vs-rust-sequential-loss-reduction-v1"
        );
        assert_eq!(
            digest_bytes(LOSS_REDUCTION_JSON.as_bytes()),
            LOSS_REDUCTION_FIXTURE_SHA256
        );
        assert_eq!(
            digest_bytes(LOSS_REDUCTION_GENERATOR),
            LOSS_REDUCTION_GENERATOR_SHA256
        );
        assert_eq!(
            rung.authority.generator_path,
            "python/tools/generate_native_policy_loss_reduction_rung_v1.py"
        );
        assert_eq!(
            rung.authority.generator_sha256,
            LOSS_REDUCTION_GENERATOR_SHA256
        );
        assert_eq!(
            rung.authority.train_fixture_generator_path,
            "python/tools/generate_native_policy_train_step_v1_goldens.py"
        );
        assert_eq!(
            rung.authority.train_fixture_generator_sha256,
            digest_bytes(TRAIN_FIXTURE_GENERATOR_AUTHORITY)
        );
        assert_eq!(
            rung.authority.forward_fixture_generator_path,
            "python/tools/generate_native_policy_value_net_v1_goldens.py"
        );
        assert_eq!(
            rung.authority.forward_fixture_generator_sha256,
            digest_bytes(FORWARD_FIXTURE_GENERATOR_AUTHORITY)
        );
        assert_eq!(
            rung.authority.base_artifact_path,
            "data/native_policy_train_step_v1/runner_fixed_train_step_goldens_v1.json"
        );
        assert_eq!(rung.authority.base_artifact_sha256, TRAIN_FIXTURE_SHA256);
        assert_eq!(rung.authority.model_path, "python/mtg_kernel_rl/model.py");
        assert_eq!(rung.authority.model_sha256, golden.authority.model_sha256);
        assert_eq!(
            rung.authority.trainer_path,
            "python/mtg_kernel_rl/trainer.py"
        );
        assert_eq!(
            rung.authority.trainer_sha256,
            golden.authority.trainer_sha256
        );
        assert_eq!(
            rung.authority.forward_fixture_path,
            "data/native_policy_value_net_v1/runner_fixed_forward_goldens_v1.json"
        );
        assert_eq!(
            rung.authority.forward_fixture_sha256,
            golden.authority.forward_fixture_sha256
        );
        assert_eq!(rung.authority.platform_system, "Windows");
        assert_eq!(rung.authority.platform_machine, "AMD64");
        assert_eq!(rung.authority.python_version, "3.13.14");
        assert_eq!(rung.authority.torch_version, "2.13.0+cpu");
        assert_eq!(rung.authority.torch_num_threads, 1);
        assert_eq!(rung.authority.torch_num_interop_threads, 1);
        assert!(rung.authority.torch_deterministic_algorithms);
        assert_eq!(rung.authority.torch_default_dtype, "torch.float32");

        assert_eq!(rung.provenance.base_program_json_pointer, "/steps/2/groups");
        assert_eq!(
            rung.provenance.cycle_rule,
            "rung_group[i] = base_group[i % 32] for i in 0..1024"
        );
        assert_eq!(rung.provenance.base_group_count, 32);
        assert_eq!(rung.provenance.base_substep_count, 40);
        assert_eq!(rung.provenance.cycle_count, 32);
        assert_eq!(rung.provenance.learner_physical_decision_group_count, 1_024);
        assert_eq!(rung.provenance.policy_substep_count, 1_280);
        assert_eq!(golden.steps.len(), 3);
        let base_step = &golden.steps[2];
        assert_eq!(base_step.step, 3);
        assert_eq!(base_step.groups.len(), rung.provenance.base_group_count);
        assert_eq!(
            base_step
                .groups
                .iter()
                .map(|group| group.substeps.len())
                .sum::<usize>(),
            rung.provenance.base_substep_count
        );
        let mut terminal_counts = std::collections::BTreeMap::new();
        for terminal_return in [-1i8, 0, 1] {
            terminal_counts.insert(
                terminal_return.to_string(),
                base_step
                    .groups
                    .iter()
                    .filter(|group| group.terminal_return == terminal_return)
                    .count()
                    * rung.provenance.cycle_count,
            );
        }
        assert_eq!(terminal_counts, rung.provenance.terminal_return_counts);

        assert_eq!(rung.model_state.trainer_algorithm, TRAINER_ALGORITHM_V1);
        assert_eq!(rung.model_state.initializer, "runner-fixed-v1");
        assert_eq!(rung.model_state.adam_step_before, 2);
        assert!(rung
            .model_state
            .reconstruction
            .contains("execute base artifact steps 1 and 2"));
        let authority_state = &golden.steps[1];
        assert_eq!(
            rung.model_state.parameters_sha256,
            authority_state.parameters_after_adam.sha256
        );
        assert_eq!(
            rung.model_state.first_moments_sha256,
            authority_state.first_moments_after_adam.sha256
        );
        assert_eq!(
            rung.model_state.second_moments_sha256,
            authority_state.second_moments_after_adam.sha256
        );

        assert_eq!(
            rung.term_stream.framing,
            "for group_index in 0..1024: u32_le(group_index)||u32_le(policy_term_f32_bits)||u32_le(value_term_f32_bits)"
        );
        assert_eq!(rung.term_stream.base_cycle_terms.len(), 32);
        let mut stream_hasher = Sha256::new();
        let mut sequential_policy_sum = 0.0f32;
        let mut sequential_value_sum = 0.0f32;
        let mut policy_nonzero_count = 0usize;
        let mut value_nonzero_count = 0usize;
        let mut policy_positive_count = 0usize;
        let mut policy_negative_count = 0usize;
        let mut value_positive_count = 0usize;
        for group_index in 0..rung.provenance.learner_physical_decision_group_count {
            let base_group_index = group_index % rung.provenance.base_group_count;
            let term = &rung.term_stream.base_cycle_terms[base_group_index];
            assert_eq!(term.base_group_index, base_group_index);
            let policy_bits = reduction_f32_bits(&term.policy_term_f32_bits);
            let value_bits = reduction_f32_bits(&term.value_term_f32_bits);
            stream_hasher.update((group_index as u32).to_le_bytes());
            stream_hasher.update(policy_bits.to_le_bytes());
            stream_hasher.update(value_bits.to_le_bytes());
            let policy_term = f32::from_bits(policy_bits);
            let value_term = f32::from_bits(value_bits);
            sequential_policy_sum += policy_term;
            sequential_value_sum += value_term;
            policy_nonzero_count += usize::from(policy_bits & 0x7fff_ffff != 0);
            value_nonzero_count += usize::from(value_bits & 0x7fff_ffff != 0);
            policy_positive_count += usize::from(policy_term > 0.0);
            policy_negative_count += usize::from(policy_term < 0.0);
            value_positive_count += usize::from(value_term > 0.0);
        }
        assert_eq!(
            format!("{:x}", stream_hasher.finalize()),
            rung.term_stream.sha256
        );
        assert_eq!(policy_nonzero_count, rung.term_stream.policy_nonzero_count);
        assert_eq!(value_nonzero_count, rung.term_stream.value_nonzero_count);
        assert_eq!(
            policy_positive_count,
            rung.term_stream.policy_positive_count
        );
        assert_eq!(
            policy_negative_count,
            rung.term_stream.policy_negative_count
        );
        assert_eq!(value_positive_count, rung.term_stream.value_positive_count);
        assert!(policy_positive_count > 0 && policy_negative_count > 0);
        assert_eq!(value_nonzero_count, 1_024);

        let sequential_loss = (sequential_policy_sum
            + golden.value_coefficient * sequential_value_sum)
            / rung.provenance.learner_physical_decision_group_count as f32;
        assert_eq!(
            sequential_policy_sum.to_bits(),
            reduction_scalar_bits(
                &rung
                    .reduction
                    .sequential_f32_over_same_torch_term_bits
                    .policy_sum
            )
        );
        assert_eq!(
            sequential_value_sum.to_bits(),
            reduction_scalar_bits(
                &rung
                    .reduction
                    .sequential_f32_over_same_torch_term_bits
                    .value_sum
            )
        );
        assert_eq!(
            sequential_loss.to_bits(),
            reduction_scalar_bits(&rung.reduction.sequential_f32_over_same_torch_term_bits.loss)
        );
        assert!(rung.reduction.torch_operation.contains("torch.stack"));
        assert!(rung.reduction.rust_operation.contains("policy_sum +="));
        assert_eq!(rung.reduction.frozen_tolerance.absolute, 5.0e-5f64);
        assert_eq!(rung.reduction.frozen_tolerance.relative, 5.0e-5f64);
        assert_eq!(
            rung.reduction.frozen_tolerance.comparison_rule,
            "abs(actual-expected) <= absolute + relative*abs(expected)"
        );
        assert!(rung.reduction.all_same_term_comparisons_hold);
        for (name, expected, actual) in [
            (
                "policy_sum",
                rung.reduction.torch_stack.policy_sum.value,
                sequential_policy_sum,
            ),
            (
                "value_sum",
                rung.reduction.torch_stack.value_sum.value,
                sequential_value_sum,
            ),
            (
                "loss",
                rung.reduction.torch_stack.loss.value,
                sequential_loss,
            ),
        ] {
            let comparison = &rung.reduction.same_term_sequential_vs_torch_stack[name];
            let delta = (f64::from(actual) - f64::from(expected)).abs();
            let allowed = rung.reduction.frozen_tolerance.absolute
                + rung.reduction.frozen_tolerance.relative * f64::from(expected).abs();
            assert_eq!(comparison.absolute_delta_f64, delta);
            assert_eq!(comparison.allowed_delta_f64, allowed);
            assert_eq!(comparison.holds, delta <= allowed);
            assert!(
                comparison.holds,
                "same-term reduction exceeds tolerance for {name}"
            );
        }
        reduction_scalar_bits(&rung.reduction.torch_stack.policy_sum);
        reduction_scalar_bits(&rung.reduction.torch_stack.value_sum);
        reduction_scalar_bits(&rung.reduction.torch_stack.loss);

        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        for step in golden
            .steps
            .iter()
            .take(rung.model_state.adam_step_before as usize)
        {
            let expected_outputs = expected_outputs_for_step(state.model_v1(), &forward, step);
            let substeps = substeps_for_step(&forward, step, &expected_outputs);
            let groups = groups_for_step(step, &substeps);
            let result = state
                .train_step_v1(
                    &groups,
                    golden.value_coefficient,
                    golden.optimizer.learning_rate,
                )
                .unwrap();
            assert_eq!(result.adam_step, step.step);
            assert_close(
                result.policy_sum,
                step.loss.policy_sum.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_close(
                result.value_sum,
                step.loss.value_sum.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_close(
                result.loss,
                step.loss.loss.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_tensor_state(
                &state.model_v1().parameter_snapshot_v1(),
                &step.parameters_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );
            assert_tensor_state(
                &state.first_moment_snapshot_v1(),
                &step.first_moments_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );
            assert_tensor_state(
                &state.second_moment_snapshot_v1(),
                &step.second_moments_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );
        }
        assert_eq!(state.adam_step_v1(), rung.model_state.adam_step_before);

        let expected_outputs = expected_outputs_for_step(state.model_v1(), &forward, base_step);
        let base_substeps = substeps_for_step(&forward, base_step, &expected_outputs);
        let expanded_substeps = (0..rung.provenance.learner_physical_decision_group_count)
            .map(|group_index| {
                base_substeps[group_index % rung.provenance.base_group_count].clone()
            })
            .collect::<Vec<_>>();
        let expanded_groups = expanded_substeps
            .iter()
            .enumerate()
            .map(|(group_index, substeps)| NativePolicyPhysicalDecisionV1 {
                substeps,
                terminal_return: base_step.groups[group_index % rung.provenance.base_group_count]
                    .terminal_return,
                baseline_bits: 0,
            })
            .collect::<Vec<_>>();
        let result = state
            .train_step_v1(
                &expanded_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        assert_eq!(result.adam_step, rung.model_state.adam_step_before + 1);
        assert_eq!(state.adam_step_v1(), result.adam_step);
        assert_eq!(
            result.physical_terms.len(),
            rung.provenance.learner_physical_decision_group_count
        );
        assert_eq!(
            result.selected_outputs.len(),
            rung.provenance.policy_substep_count
        );
        assert!(result
            .physical_terms
            .iter()
            .zip(&expanded_groups)
            .all(
                |(term, group)| term.substep_count == u32::try_from(group.substeps.len()).unwrap()
            ));

        let mut reproduced_policy_sum = 0.0f32;
        let mut reproduced_value_sum = 0.0f32;
        let mut actual_policy_positive = 0usize;
        let mut actual_policy_negative = 0usize;
        let mut actual_value_nonzero = 0usize;
        for term in &result.physical_terms {
            let target = f32::from(term.terminal_return);
            let advantage = target - term.value;
            let policy_term = -term.joint_log_probability * advantage;
            let value_error = term.value - target;
            let value_term = value_error * value_error;
            reproduced_policy_sum += policy_term;
            reproduced_value_sum += value_term;
            actual_policy_positive += usize::from(policy_term > 0.0);
            actual_policy_negative += usize::from(policy_term < 0.0);
            actual_value_nonzero += usize::from(value_term.to_bits() & 0x7fff_ffff != 0);
        }
        let reproduced_loss = (reproduced_policy_sum
            + golden.value_coefficient * reproduced_value_sum)
            / result.physical_terms.len() as f32;
        assert_eq!(result.policy_sum.to_bits(), reproduced_policy_sum.to_bits());
        assert_eq!(result.value_sum.to_bits(), reproduced_value_sum.to_bits());
        assert_eq!(result.loss.to_bits(), reproduced_loss.to_bits());
        assert!(actual_policy_positive > 0 && actual_policy_negative > 0);
        assert_eq!(actual_value_nonzero, result.physical_terms.len());

        assert_close(
            result.policy_sum,
            rung.reduction.torch_stack.policy_sum.value,
            rung.reduction.frozen_tolerance.absolute as f32,
            rung.reduction.frozen_tolerance.relative as f32,
        );
        assert_close(
            result.value_sum,
            rung.reduction.torch_stack.value_sum.value,
            rung.reduction.frozen_tolerance.absolute as f32,
            rung.reduction.frozen_tolerance.relative as f32,
        );
        assert_close(
            result.loss,
            rung.reduction.torch_stack.loss.value,
            rung.reduction.frozen_tolerance.absolute as f32,
            rung.reduction.frozen_tolerance.relative as f32,
        );
    }

    #[test]
    fn torch_authority_grouped_loss_backward_and_multistep_adam_match_declared_witnesses() {
        let (forward, golden) = fixtures();
        assert_eq!(
            golden.schema,
            "native-policy-value-cpu-train-step-v1-torch-goldens-v1"
        );
        assert_eq!(digest_bytes(TRAIN_JSON.as_bytes()), TRAIN_FIXTURE_SHA256);
        assert_eq!(golden.identity, TRAIN_STEP_IDENTITY_V1);
        assert_eq!(TRAINER_ALGORITHM_V1, "terminal_reinforce_value/v3");
        assert_eq!(digest_bytes(MODEL_AUTHORITY), golden.authority.model_sha256);
        assert_eq!(
            digest_bytes(TRAINER_AUTHORITY),
            golden.authority.trainer_sha256
        );
        assert_eq!(
            digest_bytes(FORWARD_AUTHORITY),
            golden.authority.forward_fixture_sha256
        );
        assert!(golden
            .authority
            .numerical_claim
            .contains("no every-Rust-element"));
        assert!(golden.authority.numerical_claim.contains("SHA-256 bound"));
        assert!(golden
            .authority
            .numerical_claim
            .contains("canonical scorer-bias gauge"));
        assert!(golden
            .authority
            .exact_authority_scope
            .starts_with("--authority-check"));
        assert!(golden
            .authority
            .portable_check_scope
            .contains("without regenerating host-sensitive numerical bytes"));
        assert_eq!(golden.authority.authority_platform_system, "Windows");
        assert_eq!(golden.authority.authority_platform_machine, "AMD64");
        assert_eq!(golden.authority.authority_python_version, "3.13.14");
        assert_eq!(golden.authority.torch_num_threads, 1);
        assert_eq!(golden.authority.torch_num_interop_threads, 1);
        assert!(golden.authority.torch_deterministic_algorithms);
        assert_eq!(golden.authority.torch_default_dtype, "torch.float32");

        let optimizer = &golden.optimizer;
        assert_eq!(optimizer.name, "Adam");
        assert_eq!(optimizer.identity, NATIVE_OPTIMIZER_IDENTITY_V1);
        assert_eq!(optimizer.trainer_algorithm, TRAINER_ALGORITHM_V1);
        assert_eq!(
            optimizer.canonical_gauge_parameters,
            CANONICAL_GAUGE_PARAMETERS_V1
        );
        assert_eq!(optimizer.legacy_gauge_nonclaim, LEGACY_GAUGE_NONCLAIM_V1);
        assert!(optimizer
            .exact_arithmetic_proof
            .contains("translation-invariant"));
        assert!(optimizer.value_head_gauge.starts_with("none;"));
        assert!(!optimizer
            .canonical_gauge_parameters
            .iter()
            .any(|name| name.contains("value_head")));
        assert_eq!(optimizer.betas[0].to_bits(), ADAM_BETA1_V1.to_bits());
        assert_eq!(optimizer.betas[1].to_bits(), ADAM_BETA2_V1.to_bits());
        assert_eq!(optimizer.epsilon.to_bits(), ADAM_EPSILON_V1.to_bits());
        assert_eq!(
            optimizer.weight_decay.to_bits(),
            ADAM_WEIGHT_DECAY_V1.to_bits()
        );
        assert!(!optimizer.amsgrad);
        assert!(!optimizer.foreach);
        assert!(!optimizer.maximize);
        assert!(!optimizer.capturable);
        assert!(!optimizer.differentiable);
        assert!(!optimizer.fused);

        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        assert_eq!(
            model.parameter_manifest_sha256_v1(),
            golden.initial_parameters.sha256
        );
        assert_tensor_state(
            &model.parameter_snapshot_v1(),
            &golden.initial_parameters,
            f32::EPSILON,
            f32::EPSILON,
        );
        let initial_parameter_snapshot = model.parameter_snapshot_v1();
        let initial_scorer_bias_bits =
            initial_parameter_snapshot[SCORER_SECOND_BIAS].values[0].to_bits();
        let initial_value_bias_bits =
            initial_parameter_snapshot[VALUE_SECOND_BIAS].values[0].to_bits();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let mut high_precision_shrink_witness = false;
        let mut ordinary_value_head_update_witness = false;

        let selected_indices = golden
            .steps
            .iter()
            .flat_map(|step| &step.selected_outputs)
            .map(|selected| selected.selected_action_index)
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(selected_indices, [0, 1, 2].into_iter().collect());
        assert!(golden
            .steps
            .iter()
            .flat_map(|step| &step.groups)
            .any(|group| group.substeps.len() > 1));
        assert!(golden.steps.iter().any(|step| step.groups.len() == 32));

        for step in &golden.steps {
            let expected_outputs = expected_outputs_for_step(state.model_v1(), &forward, step);
            let substeps = substeps_for_step(&forward, step, &expected_outputs);
            let groups = groups_for_step(step, &substeps);
            let result = state
                .train_step_v1(&groups, golden.value_coefficient, optimizer.learning_rate)
                .unwrap();
            assert_eq!(result.adam_step, step.step);
            assert_eq!(state.adam_step_v1(), step.step);
            assert_eq!(result.selected_outputs.len(), step.selected_outputs.len());
            for (actual, expected) in result.selected_outputs.iter().zip(&step.selected_outputs) {
                assert_eq!(actual.group_index, expected.group_index);
                assert_eq!(actual.substep_index, expected.substep_index);
                assert_eq!(actual.selected_action_index, expected.selected_action_index);
                assert_close(
                    actual.selected_logit,
                    expected.selected_logit.value,
                    golden.authority.selected_output_absolute_tolerance,
                    golden.authority.selected_output_relative_tolerance,
                );
                assert_close(
                    actual.value,
                    expected.value.value,
                    golden.authority.selected_output_absolute_tolerance,
                    golden.authority.selected_output_relative_tolerance,
                );
                assert_close(
                    actual.selected_log_probability,
                    expected.selected_log_probability.value,
                    golden.authority.selected_output_absolute_tolerance,
                    golden.authority.selected_output_relative_tolerance,
                );
            }
            assert_eq!(result.physical_terms.len(), step.groups.len());
            for (actual, expected) in result.physical_terms.iter().zip(&step.groups) {
                assert_eq!(actual.terminal_return, expected.terminal_return);
                assert_eq!(
                    actual.substep_count,
                    u32::try_from(expected.substeps.len()).unwrap()
                );
                assert_close(
                    actual.joint_log_probability,
                    expected.joint_log_probability.value,
                    golden.authority.loss_absolute_tolerance,
                    golden.authority.loss_relative_tolerance,
                );
                assert_close(
                    actual.value,
                    expected.value_from_substep_zero.value,
                    golden.authority.selected_output_absolute_tolerance,
                    golden.authority.selected_output_relative_tolerance,
                );
            }
            assert_close(
                result.policy_sum,
                step.loss.policy_sum.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_close(
                result.value_sum,
                step.loss.value_sum.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_close(
                result.loss,
                step.loss.loss.value,
                golden.authority.loss_absolute_tolerance,
                golden.authority.loss_relative_tolerance,
            );
            assert_tensor_state(
                &result.gradients,
                &step.gradients_before_adam,
                golden.authority.gradient_absolute_tolerance,
                golden.authority.gradient_relative_tolerance,
            );
            high_precision_shrink_witness |=
                assert_gauge_record(&result.scorer_bias_gauge, &step.scorer_bias_gauge);
            assert_tensor_state(
                &state.first_moment_snapshot_v1(),
                &step.first_moments_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );
            assert_tensor_state(
                &state.second_moment_snapshot_v1(),
                &step.second_moments_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );
            assert_tensor_state(
                &state.model_v1().parameter_snapshot_v1(),
                &step.parameters_after_adam,
                golden.authority.optimizer_absolute_tolerance,
                golden.authority.optimizer_relative_tolerance,
            );

            assert_eq!(result.gradients[SCORER_SECOND_BIAS].values[0].to_bits(), 0);
            assert_eq!(state.first_moments[SCORER_SECOND_BIAS][0].to_bits(), 0);
            assert_eq!(state.second_moments[SCORER_SECOND_BIAS][0].to_bits(), 0);
            assert_eq!(
                state.model_v1().parameter_snapshot_v1()[SCORER_SECOND_BIAS].values[0].to_bits(),
                initial_scorer_bias_bits
            );
            ordinary_value_head_update_witness |=
                result.gradients[VALUE_SECOND_BIAS].values[0].to_bits() & 0x7fff_ffff != 0
                    && state.first_moments[VALUE_SECOND_BIAS][0].to_bits() & 0x7fff_ffff != 0
                    && state.model_v1().parameter_snapshot_v1()[VALUE_SECOND_BIAS].values[0]
                        .to_bits()
                        != initial_value_bias_bits;

            assert!(
                result.gradients[CARD_EMBEDDING].values[..CARD_EMBEDDING_DIM_V1]
                    .iter()
                    .all(|value| value.to_bits() == 0)
            );
            assert!(state.first_moments[CARD_EMBEDDING][..CARD_EMBEDDING_DIM_V1]
                .iter()
                .all(|value| value.to_bits() == 0));
            assert!(
                state.second_moments[CARD_EMBEDDING][..CARD_EMBEDDING_DIM_V1]
                    .iter()
                    .all(|value| value.to_bits() == 0)
            );
            assert!(
                state.model_v1().parameter_snapshot_v1()[CARD_EMBEDDING].values
                    [..CARD_EMBEDDING_DIM_V1]
                    .iter()
                    .all(|value| value.to_bits() == 0)
            );
        }
        assert!(high_precision_shrink_witness);
        assert!(ordinary_value_head_update_witness);
    }

    fn loss_only_with_frozen_advantages(
        model: &NativePolicyValueNetV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_coefficient: f32,
        frozen_advantages: &[f32],
    ) -> f32 {
        assert_eq!(groups.len(), frozen_advantages.len());
        let mut policy_sum = 0.0f32;
        let mut value_sum = 0.0f32;
        for (group, frozen_advantage) in groups.iter().zip(frozen_advantages) {
            let mut joint = None;
            let mut first_value = None;
            for substep in group.substeps {
                let NativePolicyForwardInputV1::Encoded(encoded) = &substep.forward else {
                    panic!("finite-difference oracle requires encoded reference input");
                };
                let output = model.forward_v1(**encoded).unwrap();
                let (log_probability, _) =
                    selected_log_softmax(&output.logits, substep.selected_action_index).unwrap();
                joint = Some(match joint {
                    None => log_probability,
                    Some(active) => active + log_probability,
                });
                first_value.get_or_insert(output.value);
            }
            let value = first_value.unwrap();
            let target = f32::from(group.terminal_return);
            policy_sum += -joint.unwrap() * frozen_advantage;
            let error = value - target;
            value_sum += error * error;
        }
        (policy_sum + value_coefficient * value_sum) / groups.len() as f32
    }

    pub(super) fn perturbed_model(
        model: &NativePolicyValueNetV1,
        parameter_name: &str,
        value_index: usize,
        delta: f32,
    ) -> NativePolicyValueNetV1 {
        let mut candidate = model.clone();
        let mut parameters = candidate.parameter_snapshot_v1();
        let parameter = parameters
            .iter_mut()
            .find(|parameter| parameter.name == parameter_name)
            .unwrap();
        parameter.values[value_index] += delta;
        candidate
            .replace_parameter_snapshot_v1(&parameters)
            .unwrap();
        candidate
    }

    #[test]
    fn sampled_central_differences_cover_embedding_scatter_and_both_heads() {
        let (forward, golden) = fixtures();
        let step = &golden.steps[0];
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let expected_outputs = expected_outputs_for_step(&model, &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let groups = groups_for_step(step, &substeps);
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let result = state
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let frozen_advantages = groups
            .iter()
            .map(|group| {
                let NativePolicyForwardInputV1::Encoded(encoded) = &group.substeps[0].forward
                else {
                    panic!("finite-difference oracle requires encoded reference input");
                };
                let output = model.forward_v1(**encoded).unwrap();
                f32::from(group.terminal_return) - output.value
            })
            .collect::<Vec<_>>();
        let targets = [
            "card_embedding.weight",
            "edge_encoder.0.weight",
            "action_ref_encoder.0.weight",
            "scorer.2.weight",
            "value_head.2.weight",
        ];
        let epsilon = 2.0e-3f32;
        for target in targets {
            let gradient = result
                .gradients
                .iter()
                .find(|parameter| parameter.name == target)
                .unwrap();
            let (index, analytic) = gradient
                .values
                .iter()
                .copied()
                .enumerate()
                .max_by(|left, right| left.1.abs().total_cmp(&right.1.abs()))
                .unwrap();
            assert!(analytic.abs() > 1.0e-7, "{target} witness gradient is zero");
            let positive = perturbed_model(&model, target, index, epsilon);
            let negative = perturbed_model(&model, target, index, -epsilon);
            let numerical = (loss_only_with_frozen_advantages(
                &positive,
                &groups,
                golden.value_coefficient,
                &frozen_advantages,
            ) - loss_only_with_frozen_advantages(
                &negative,
                &groups,
                golden.value_coefficient,
                &frozen_advantages,
            )) / (2.0 * epsilon);
            let tolerance = 8.0e-3 + 6.0e-2 * analytic.abs();
            assert!(
                (numerical - analytic).abs() <= tolerance,
                "central difference mismatch for {target}[{index}]: numerical={numerical:?} analytic={analytic:?} tolerance={tolerance:?}"
            );
        }
    }

    fn assert_state_unchanged(
        state: &NativePolicyValueTrainStateV1,
        parameters: &[NativeNamedParameterV1],
        first: &[NativeNamedParameterV1],
        second: &[NativeNamedParameterV1],
        step: u64,
    ) {
        assert_eq!(state.model_v1().parameter_snapshot_v1(), parameters);
        assert_eq!(state.first_moment_snapshot_v1(), first);
        assert_eq!(state.second_moment_snapshot_v1(), second);
        assert_eq!(state.adam_step_v1(), step);
    }

    fn trained_state_after_first_golden_step() -> NativePolicyValueTrainStateV1 {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let step = &golden.steps[0];
        let expected_outputs = expected_outputs_for_step(state.model_v1(), &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let groups = groups_for_step(step, &substeps);
        state
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        state
    }

    fn assert_snapshot_rejected_without_drift(
        state: &mut NativePolicyValueTrainStateV1,
        baseline: &NativePolicyValueTrainSnapshotV1,
        standalone_validation_must_reject: bool,
        corrupt: impl FnOnce(&mut NativePolicyValueTrainSnapshotV1),
    ) {
        let before_hash = state.state_sha256_v1().unwrap();
        let mut candidate = baseline.clone();
        corrupt(&mut candidate);
        if standalone_validation_must_reject {
            assert!(candidate.state_sha256_v1().is_err());
        }
        assert!(state.replace_snapshot_v1(&candidate).is_err());
        assert_eq!(state.state_sha256_v1().unwrap(), before_hash);
        assert_eq!(state.snapshot_v1().unwrap(), *baseline);
    }

    fn hex_sha256(digest: [u8; 32]) -> String {
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    #[test]
    fn borrowed_train_state_hash_is_snapshot_free_and_byte_identical() {
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let genesis = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let trained = trained_state_after_first_golden_step();

        for state in [&genesis, &trained] {
            let snapshot = state.snapshot_v1().unwrap();
            let expected = snapshot.state_sha256_v1().unwrap();
            reset_train_state_snapshot_call_count_for_test_v1();
            assert_eq!(state.state_sha256_v1().unwrap(), expected);
            assert_eq!(train_state_snapshot_call_count_for_test_v1(), 0);
        }

        let baseline_train_sha256 = genesis.state_sha256_v1().unwrap();
        let baseline_model_sha256 = genesis.model_v1().parameter_manifest_sha256_raw_v1();
        let mut moment_only_snapshot = genesis.snapshot_v1().unwrap();
        moment_only_snapshot.first_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.25;
        let template =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let moment_only =
            NativePolicyValueTrainStateV1::from_snapshot_v1(template, &moment_only_snapshot)
                .unwrap();
        assert_eq!(
            moment_only.model_v1().parameter_manifest_sha256_raw_v1(),
            baseline_model_sha256
        );
        assert_ne!(
            moment_only.state_sha256_v1().unwrap(),
            baseline_train_sha256
        );
    }

    #[test]
    fn complete_train_snapshot_roundtrips_and_continues_bit_exactly() {
        let mut original = trained_state_after_first_golden_step();
        let snapshot = original.snapshot_v1().unwrap();
        let original_hash = original.state_sha256_v1().unwrap();
        assert_eq!(snapshot.state_sha256_v1().unwrap(), original_hash);
        assert_eq!(snapshot.adam_step, 1);
        assert_eq!(snapshot.parameters.len(), PARAMETER_TENSOR_COUNT);
        assert_eq!(snapshot.first_moments.len(), PARAMETER_TENSOR_COUNT);
        assert_eq!(snapshot.second_moments.len(), PARAMETER_TENSOR_COUNT);
        assert_eq!(
            snapshot.scorer_bias_anchor_bits,
            original.scorer_bias_anchor_bits
        );
        assert_eq!(
            snapshot.parameters[SCORER_SECOND_BIAS].values[0].to_bits(),
            snapshot.scorer_bias_anchor_bits
        );
        assert_eq!(
            snapshot.first_moments[SCORER_SECOND_BIAS].values[0].to_bits(),
            0
        );
        assert_eq!(
            snapshot.second_moments[SCORER_SECOND_BIAS].values[0].to_bits(),
            0
        );

        let template =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut restored =
            NativePolicyValueTrainStateV1::from_snapshot_v1(template, &snapshot).unwrap();
        assert_eq!(restored.snapshot_v1().unwrap(), snapshot);
        assert_eq!(restored.state_sha256_v1().unwrap(), original_hash);

        let replacement_model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut replaced = NativePolicyValueTrainStateV1::new_v1(replacement_model).unwrap();
        replaced.replace_snapshot_v1(&snapshot).unwrap();
        assert_eq!(replaced.snapshot_v1().unwrap(), snapshot);
        assert_eq!(replaced.state_sha256_v1().unwrap(), original_hash);

        let (forward, golden) = fixtures();
        let step = &golden.steps[1];
        let expected_outputs = expected_outputs_for_step(original.model_v1(), &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let groups = groups_for_step(step, &substeps);
        let original_result = original
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let restored_result = restored
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let replaced_result = replaced
            .train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        assert_eq!(restored_result, original_result);
        assert_eq!(replaced_result, original_result);
        assert_eq!(
            restored.snapshot_v1().unwrap(),
            original.snapshot_v1().unwrap()
        );
        assert_eq!(
            replaced.snapshot_v1().unwrap(),
            original.snapshot_v1().unwrap()
        );
        assert_eq!(
            restored.state_sha256_v1().unwrap(),
            original.state_sha256_v1().unwrap()
        );
        assert_eq!(
            replaced.state_sha256_v1().unwrap(),
            original.state_sha256_v1().unwrap()
        );
    }

    #[test]
    fn train_state_hash_is_frozen_complete_and_domain_separated() {
        assert_eq!(
            NATIVE_TRAIN_STATE_SHA256_IDENTITY_V1,
            "mtg-kernel-native-policy-value-train-state-sha256-v1"
        );
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let baseline = state.snapshot_v1().unwrap();
        let baseline_hash = baseline.state_sha256_v1().unwrap();
        assert_eq!(
            hex_sha256(baseline_hash),
            "02450f0bbfc223c3f3dc925da11ff20190fc86bc9c6ac3f0519aace7706cdf31"
        );

        let mut step = baseline.clone();
        step.adam_step = 1;
        assert_ne!(step.state_sha256_v1().unwrap(), baseline_hash);

        let mut parameter = baseline.clone();
        parameter.parameters[OBJECT_FIRST_WEIGHT].values[0] += f32::EPSILON;
        assert_ne!(parameter.state_sha256_v1().unwrap(), baseline_hash);

        let mut first = baseline.clone();
        first.first_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.25;
        assert_ne!(first.state_sha256_v1().unwrap(), baseline_hash);

        let mut second = baseline.clone();
        second.second_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.5;
        assert_ne!(second.state_sha256_v1().unwrap(), baseline_hash);

        let mut section_a = baseline.clone();
        section_a.first_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.25;
        section_a.second_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.5;
        let mut section_b = baseline;
        section_b.first_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.5;
        section_b.second_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.25;
        assert_ne!(
            section_a.state_sha256_v1().unwrap(),
            section_b.state_sha256_v1().unwrap()
        );
    }

    #[test]
    fn snapshot_corruption_classes_fail_closed_without_state_or_hash_drift() {
        let mut state = trained_state_after_first_golden_step();
        let baseline = state.snapshot_v1().unwrap();

        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters.swap(1, 2);
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[1].name = "wrong.weight";
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[1].shape[0] += 1;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[1].values.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[1].values[0] = f32::NAN;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[CARD_EMBEDDING].values[0] = -0.0;
        });

        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments.swap(1, 2);
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[1].name = "wrong.weight";
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[1].shape[0] += 1;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[1].values.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[1].values[0] = f32::INFINITY;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[CARD_EMBEDDING].values[0] = -0.0;
        });

        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments.swap(1, 2);
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[1].name = "wrong.weight";
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[1].shape[0] += 1;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[1].values.pop();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[1].values[0] = f32::NEG_INFINITY;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[1].values[0] = -f32::EPSILON;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[CARD_EMBEDDING].values[0] = -0.0;
        });

        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.first_moments[SCORER_SECOND_BIAS].values[0] = -0.0;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.second_moments[SCORER_SECOND_BIAS].values[0] = f32::EPSILON;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.parameters[SCORER_SECOND_BIAS].values[0] += 0.25;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.scorer_bias_anchor_bits ^= 1;
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, false, |snapshot| {
            snapshot.parameters[SCORER_SECOND_BIAS].values[0] += 0.25;
            snapshot.scorer_bias_anchor_bits =
                snapshot.parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        });
        assert_snapshot_rejected_without_drift(&mut state, &baseline, true, |snapshot| {
            snapshot.adam_step = i32::MAX as u64 + 1;
        });

        let template =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut moved_anchor = baseline.clone();
        moved_anchor.parameters[SCORER_SECOND_BIAS].values[0] += 0.25;
        moved_anchor.scorer_bias_anchor_bits =
            moved_anchor.parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        assert_eq!(
            NativePolicyValueTrainStateV1::from_snapshot_v1(template, &moved_anchor).unwrap_err(),
            NativePolicyTrainErrorV1::GaugeAnchor
        );
    }

    /// A named change to a snapshot.
    type SnapshotChangeV1 = (&'static str, fn(&mut NativePolicyValueTrainSnapshotV1));

    /// One section of `snapshot`, borrowed.
    fn borrowed_section_v1(tensors: &[NativeNamedParameterV1]) -> Vec<NativeNamedTensorRefV1<'_>> {
        tensors
            .iter()
            .map(|tensor| NativeNamedTensorRefV1 {
                name: tensor.name,
                shape: tensor.shape.clone(),
                values: &tensor.values,
            })
            .collect()
    }

    /// `snapshot`'s tensors, borrowed, as a restore borrows a decoded
    /// checkpoint's.
    fn borrowed_tensors_v1(snapshot: &NativePolicyValueTrainSnapshotV1) -> TrainTensorsV1<'_> {
        TrainTensorsV1 {
            adam_step: snapshot.adam_step,
            scorer_bias_anchor_bits: snapshot.scorer_bias_anchor_bits,
            parameters: borrowed_section_v1(&snapshot.parameters),
            first_moments: borrowed_section_v1(&snapshot.first_moments),
            second_moments: borrowed_section_v1(&snapshot.second_moments),
        }
    }

    /// Builds `snapshot`'s state on `template` both ways and asserts the same
    /// outcome: states with the same digest and every field the same, or the
    /// same refusal. The borrowed tensors' own digest, or refusal, is the
    /// snapshot's either way. Returns whether it was built.
    fn assert_from_tensors_is_from_snapshot_v1(
        template: &NativePolicyValueNetV1,
        snapshot: &NativePolicyValueTrainSnapshotV1,
        what: &str,
    ) -> bool {
        let tensors = borrowed_tensors_v1(snapshot);
        assert_eq!(
            tensors.state_sha256_v1(),
            snapshot.state_sha256_v1(),
            "{what}"
        );
        let built = NativePolicyValueTrainStateV1::from_tensors_v1(template.clone(), &tensors);
        let reference = NativePolicyValueTrainStateV1::from_snapshot_v1(template.clone(), snapshot);
        match (built, reference) {
            (Ok(built), Ok(reference)) => {
                assert_eq!(
                    built.state_sha256_v1().unwrap(),
                    reference.state_sha256_v1().unwrap(),
                    "{what}"
                );
                assert_eq!(format!("{built:?}"), format!("{reference:?}"), "{what}");
                true
            }
            (built, reference) => {
                assert_eq!(built.err(), reference.err(), "{what}");
                false
            }
        }
    }

    /// T1's condition for `from_tensors_v1` (milestone 3 of #596): all of
    /// `from_snapshot_v1`'s validation, with the same refusal first, and for
    /// the same tensors the same state with the same `state_sha256_v1()`.
    #[test]
    fn a_state_from_borrowed_tensors_is_the_snapshots_with_the_same_refusals() {
        let baseline = trained_state_after_first_golden_step()
            .snapshot_v1()
            .unwrap();
        let template =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        assert!(assert_from_tensors_is_from_snapshot_v1(
            &template,
            &baseline,
            "the snapshot itself"
        ));
        // Unmemoized, the borrowed tensors hash as the snapshot does.
        let tensors = borrowed_tensors_v1(&baseline);
        assert_eq!(
            compute_train_tensors_sha256_v1(
                tensors.adam_step,
                tensors.scorer_bias_anchor_bits,
                tensors.sections_v1(),
            ),
            compute_owned_train_snapshot_sha256_v1(&baseline)
        );
        let v8_template = NativePolicyValueNetV1::v8_inclusion_template_v1().unwrap();
        assert!(!assert_from_tensors_is_from_snapshot_v1(
            &v8_template,
            &baseline,
            "a V8 inclusion template"
        ));

        let changes: [SnapshotChangeV1; 32] = [
            ("parameters swapped", |snapshot| {
                snapshot.parameters.swap(1, 2)
            }),
            ("a parameter fewer", |snapshot| {
                snapshot.parameters.pop();
            }),
            ("a parameter renamed", |snapshot| {
                snapshot.parameters[1].name = "wrong.weight"
            }),
            ("a parameter reshaped", |snapshot| {
                snapshot.parameters[1].shape[0] += 1
            }),
            ("a parameter value fewer", |snapshot| {
                snapshot.parameters[1].values.pop();
            }),
            ("a NaN parameter", |snapshot| {
                snapshot.parameters[1].values[0] = f32::NAN
            }),
            ("a padding-row -0.0 parameter", |snapshot| {
                snapshot.parameters[CARD_EMBEDDING].values[0] = -0.0
            }),
            ("first moments swapped", |snapshot| {
                snapshot.first_moments.swap(1, 2)
            }),
            ("a first moment fewer", |snapshot| {
                snapshot.first_moments.pop();
            }),
            ("a first moment renamed", |snapshot| {
                snapshot.first_moments[1].name = "wrong.weight"
            }),
            ("a first moment reshaped", |snapshot| {
                snapshot.first_moments[1].shape[0] += 1
            }),
            ("a first moment value fewer", |snapshot| {
                snapshot.first_moments[1].values.pop();
            }),
            ("an infinite first moment", |snapshot| {
                snapshot.first_moments[1].values[0] = f32::INFINITY
            }),
            ("a padding-row -0.0 first moment", |snapshot| {
                snapshot.first_moments[CARD_EMBEDDING].values[0] = -0.0
            }),
            ("second moments swapped", |snapshot| {
                snapshot.second_moments.swap(1, 2)
            }),
            ("a second moment fewer", |snapshot| {
                snapshot.second_moments.pop();
            }),
            ("a second moment renamed", |snapshot| {
                snapshot.second_moments[1].name = "wrong.weight"
            }),
            ("a second moment reshaped", |snapshot| {
                snapshot.second_moments[1].shape[0] += 1
            }),
            ("a second moment value fewer", |snapshot| {
                snapshot.second_moments[1].values.pop();
            }),
            ("an infinite second moment", |snapshot| {
                snapshot.second_moments[1].values[0] = f32::NEG_INFINITY
            }),
            ("a negative second moment", |snapshot| {
                snapshot.second_moments[1].values[0] = -f32::EPSILON
            }),
            ("a padding-row -0.0 second moment", |snapshot| {
                snapshot.second_moments[CARD_EMBEDDING].values[0] = -0.0
            }),
            ("a gauge first moment", |snapshot| {
                snapshot.first_moments[SCORER_SECOND_BIAS].values[0] = -0.0
            }),
            ("a gauge second moment", |snapshot| {
                snapshot.second_moments[SCORER_SECOND_BIAS].values[0] = f32::EPSILON
            }),
            ("the anchor parameter moved", |snapshot| {
                snapshot.parameters[SCORER_SECOND_BIAS].values[0] += 0.25
            }),
            ("the anchor bits changed", |snapshot| {
                snapshot.scorer_bias_anchor_bits ^= 1
            }),
            ("the anchor moved off the template's", |snapshot| {
                snapshot.parameters[SCORER_SECOND_BIAS].values[0] += 0.25;
                snapshot.scorer_bias_anchor_bits =
                    snapshot.parameters[SCORER_SECOND_BIAS].values[0].to_bits();
            }),
            ("an Adam step past i32", |snapshot| {
                snapshot.adam_step = i32::MAX as u64 + 1
            }),
            ("an Adam step past i32 and a NaN parameter", |snapshot| {
                snapshot.adam_step = i32::MAX as u64 + 1;
                snapshot.parameters[1].values[0] = f32::NAN;
            }),
            ("a NaN parameter and an infinite first moment", |snapshot| {
                snapshot.parameters[1].values[0] = f32::NAN;
                snapshot.first_moments[1].values[0] = f32::INFINITY;
            }),
            ("a parameter and a first moment changed", |snapshot| {
                snapshot.parameters[1].values[0] += 0.5;
                snapshot.first_moments[OBJECT_FIRST_WEIGHT].values[0] = 0.25;
            }),
            ("an Adam step changed", |snapshot| snapshot.adam_step += 1),
        ];
        let accepted: Vec<&str> = changes
            .into_iter()
            .filter(|(what, change)| {
                let mut candidate = baseline.clone();
                change(&mut candidate);
                assert_from_tensors_is_from_snapshot_v1(&template, &candidate, what)
            })
            .map(|(what, _)| what)
            .collect();
        assert_eq!(
            accepted,
            [
                "a parameter and a first moment changed",
                "an Adam step changed"
            ]
        );
    }

    #[test]
    fn invalid_live_gauge_anchor_or_padding_state_receives_no_snapshot_or_hash() {
        let state = trained_state_after_first_golden_step();

        let mut moved_anchor = state.clone();
        moved_anchor.with_fields_mut_for_test_v1(|moved_anchor| {
            let mut parameters = moved_anchor.model.parameter_snapshot_v1();
            parameters[SCORER_SECOND_BIAS].values[0] += 0.25;
            moved_anchor
                .model
                .replace_parameter_snapshot_v1(&parameters)
                .unwrap();
        });
        assert_eq!(
            moved_anchor.snapshot_v1().unwrap_err(),
            NativePolicyTrainErrorV1::GaugeAnchor
        );
        assert_eq!(
            moved_anchor.state_sha256_v1().unwrap_err(),
            NativePolicyTrainErrorV1::GaugeAnchor
        );

        let mut bad_padding_moment = state;
        bad_padding_moment.with_fields_mut_for_test_v1(|bad_padding_moment| {
            bad_padding_moment.first_moments[CARD_EMBEDDING][0] = -0.0;
        });
        assert_eq!(
            bad_padding_moment.snapshot_v1().unwrap_err(),
            NativePolicyTrainErrorV1::OptimizerState
        );
        assert_eq!(
            bad_padding_moment.state_sha256_v1().unwrap_err(),
            NativePolicyTrainErrorV1::OptimizerState
        );
    }

    #[test]
    fn scorer_bias_gauge_bound_is_derived_and_fail_closed() {
        let logits = [0.25f32, -0.5, 1.0];
        let mut valid = ScorerBiasGaugeAccumulatorV1::default();
        valid.observe(&logits, 2, -0.75).unwrap();
        let record = valid.finish(0.0, (-0.05f32).to_bits()).unwrap();
        assert_eq!(record.substep_count, 1);
        assert_eq!(record.total_action_count, logits.len());
        assert_eq!(record.max_action_count, logits.len());
        assert_eq!(record.substep_bounds.len(), 1);
        let component = &record.substep_bounds[0];
        assert_eq!(component.gamma_operation_count, 8 * logits.len() + 8);
        assert_eq!(
            component.gamma.to_bits(),
            f32_gamma(component.gamma_operation_count)
                .unwrap()
                .to_bits()
        );
        assert_eq!(
            component.bound_component.to_bits(),
            (component.abs_policy_coefficient * component.gamma).to_bits()
        );
        assert_eq!(record.cross_substep_bound.to_bits(), 0);
        assert_eq!(
            record.derived_absolute_bound.to_bits(),
            record.per_substep_bound_sum.to_bits()
        );

        let mut exceeded = ScorerBiasGaugeAccumulatorV1::default();
        exceeded.observe(&logits, 2, -0.75).unwrap();
        assert!(matches!(
            exceeded.finish(1.0, (-0.05f32).to_bits()),
            Err(NativePolicyTrainErrorV1::GaugeResidualExceeded { .. })
        ));

        // A nonfinite raw residual must fail closed rather than slipping
        // through the exceedance comparison, which NaN answers false.
        for nonfinite in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let mut poisoned = ScorerBiasGaugeAccumulatorV1::default();
            poisoned.observe(&logits, 2, -0.75).unwrap();
            assert!(matches!(
                poisoned.finish(nonfinite, (-0.05f32).to_bits()),
                Err(NativePolicyTrainErrorV1::GaugeResidualExceeded { residual_bits, .. })
                    if residual_bits == nonfinite.to_bits()
            ));
        }
        assert_eq!(
            f32_gamma(1usize << f32::MANTISSA_DIGITS),
            Err(NativePolicyTrainErrorV1::GaugeBoundOverflow)
        );

        let mut high_precision_exceeded = ScorerBiasGaugeAccumulatorV1::default();
        high_precision_exceeded.observe(&logits, 2, -0.75).unwrap();
        high_precision_exceeded.high_precision_residual = 1.0;
        assert!(matches!(
            high_precision_exceeded.finish(0.0, (-0.05f32).to_bits()),
            Err(NativePolicyTrainErrorV1::GaugeHighPrecisionResidualExceeded { .. })
        ));

        let mut high_precision_nonfinite = ScorerBiasGaugeAccumulatorV1::default();
        high_precision_nonfinite.observe(&logits, 2, -0.75).unwrap();
        high_precision_nonfinite.high_precision_residual = f64::NAN;
        assert!(matches!(
            high_precision_nonfinite.finish(0.0, (-0.05f32).to_bits()),
            Err(NativePolicyTrainErrorV1::GaugeHighPrecisionResidualExceeded { .. })
        ));
    }

    #[test]
    fn group_count_conversion_is_exact_or_rejected() {
        assert_eq!(
            exact_group_count_f32(1).unwrap().to_bits(),
            1.0f32.to_bits()
        );
        let largest_exact = 1usize << f32::MANTISSA_DIGITS;
        assert_eq!(
            exact_group_count_f32(largest_exact).unwrap().to_bits(),
            (largest_exact as f32).to_bits()
        );
        let first_inexact = largest_exact + 1;
        assert_eq!(
            exact_group_count_f32(first_inexact),
            Err(
                NativePolicyTrainErrorV1::GroupCountNotExactlyRepresentable {
                    group_count: first_inexact,
                }
            )
        );
        let larger_exact = largest_exact << 1;
        assert_eq!(
            exact_group_count_f32(larger_exact).unwrap().to_bits(),
            (larger_exact as f32).to_bits()
        );
        let saturating_roundtrip_trap = u32::MAX as usize;
        assert_eq!(
            exact_group_count_f32(saturating_roundtrip_trap),
            Err(
                NativePolicyTrainErrorV1::GroupCountNotExactlyRepresentable {
                    group_count: saturating_roundtrip_trap,
                }
            )
        );
    }

    pub(super) fn real_map_training_tensor_v3(
    ) -> crate::native_flat_tensorizer_v3::NativeFlatDecisionTensorV3 {
        use crate::flat_policy_v2::{FlatScoringDecisionViewV2, FlatScoringOwnedBuffersV2};
        use crate::flat_policy_v3::{FlatDecisionEncoderV3, FlatScoringDecisionViewV3};
        use crate::native_flat_tensorizer_v3::{
            NativeFlatDecisionTensorV3, NativeFlatTensorizerV3,
        };
        use crate::rl_session::{FastActorResponseV1, FastActorSessionV1};
        let session = FastActorSessionV1::from_v3_fixture_state(
            crate::policy_observation_v6::tests::map_choice_state().0,
        );
        let FastActorResponseV1::Decision(expected) = session.current_response() else {
            panic!("real Map fixture requires a policy choice");
        };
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
        let encoded = session
            .encode_current_flat_scoring_decision_owned_v3(
                expected,
                &mut FlatDecisionEncoderV3::default(),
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
        let common = FlatScoringDecisionViewV2::new(
            &encoded.globals,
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
        let mut tensor = NativeFlatDecisionTensorV3::default();
        NativeFlatTensorizerV3::default()
            .fill(
                FlatScoringDecisionViewV3::new(common, &encoded.extensions),
                &mut tensor,
            )
            .unwrap();
        tensor
    }

    #[test]
    fn v3_cpu_training_real_map_updates_and_legacy_entrypoint_rejects() {
        use crate::native_flat_tensorizer_v3::encoded_decision_view_v3;
        let tensor = real_map_training_tensor_v3();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let output = model
            .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
            .unwrap();
        let bits = output
            .logits
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>();
        let substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded_decision_view_v3(
                &tensor,
            ))),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &bits,
            expected_value_bits: output.value.to_bits(),
        }];
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = state.state_sha256_v1().unwrap();
        assert!(matches!(
            state.train_step_v1(&groups, 0.5, 0.0001),
            Err(NativePolicyTrainErrorV1::Model(
                NativePolicyValueErrorV1::SchemaMismatch(_)
            ))
        ));
        assert_eq!(state.state_sha256_v1().unwrap(), before);
        let result = state
            .train_step_feature_transfer_v3(&groups, 0.5, 0.0001)
            .unwrap();
        assert_eq!(result.adam_step, 1);
        assert_eq!(state.adam_step_v1(), 1);
        assert!(result.loss.is_finite());
        assert_eq!(result.selected_outputs.len(), 1);
        assert_eq!(
            result.selected_outputs[0].value.to_bits(),
            output.value.to_bits()
        );
        assert!(result
            .gradients
            .iter()
            .flat_map(|p| &p.values)
            .any(|v| *v != 0.0));
        assert_ne!(state.state_sha256_v1().unwrap(), before);
        state.validate_state_v1().unwrap();
        // Parameters retain their storage contract; input identity is explicit.
        assert_eq!(
            state.model_v1().config_v1(),
            NativePolicyValueModelConfigV1::contract_v1()
        );
    }

    #[test]
    fn v3_cpu_training_rejects_wrong_contract_shape_and_captured_output_bits_atomically() {
        use crate::native_flat_tensorizer_v3::encoded_decision_view_v3;
        let tensor = real_map_training_tensor_v3();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let output = model
            .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
            .unwrap();
        assert!(output.logits.len() >= 2);
        let bits = output
            .logits
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = state.state_sha256_v1().unwrap();
        for case in 0..6 {
            let mut view = encoded_decision_view_v3(&tensor);
            let mut expected_bits = bits.clone();
            let mut expected_value_bits = output.value.to_bits();
            let mut baseline_bits = 0;
            let mut selected_action_index = 0;
            match case {
                0 => view.schema = NativeEncodedDecisionSchemaV1::contract_v1(),
                1 => view.state = &view.state[..view.state.len() - 1],
                2 => expected_bits[1] ^= 1, // Includes a non-selected logit.
                3 => expected_value_bits ^= 1,
                4 => baseline_bits = 1.0f32.to_bits(),
                5 => selected_action_index = output.logits.len(),
                _ => unreachable!(),
            }
            let substeps = [NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Encoded(Box::new(view)),
                selected_action_index,
                expected_raw_action_logit_bits: &expected_bits,
                expected_value_bits,
            }];
            let groups = [NativePolicyPhysicalDecisionV1 {
                substeps: &substeps,
                terminal_return: -1,
                baseline_bits,
            }];
            let error = state
                .train_step_feature_transfer_v3(&groups, 0.5, 0.0001)
                .unwrap_err();
            assert!(
                match case {
                    0 => matches!(
                        error,
                        NativePolicyTrainErrorV1::Model(NativePolicyValueErrorV1::SchemaMismatch(
                            _
                        ))
                    ),
                    1 => matches!(error, NativePolicyTrainErrorV1::Model(_)),
                    2 => matches!(
                        error,
                        NativePolicyTrainErrorV1::RecomputedLogitBitsMismatch {
                            action_index: 1,
                            ..
                        }
                    ),
                    3 => matches!(
                        error,
                        NativePolicyTrainErrorV1::RecomputedValueBitsMismatch { .. }
                    ),
                    4 => matches!(
                        error,
                        NativePolicyTrainErrorV1::BaselineUnsupportedBackend { .. }
                    ),
                    5 => matches!(
                        error,
                        NativePolicyTrainErrorV1::SelectedActionOutOfRange { .. }
                    ),
                    _ => false,
                },
                "case {case}: {error:?}"
            );
            assert_eq!(state.state_sha256_v1().unwrap(), before, "case {case}");
        }
    }

    #[test]
    fn v3_cpu_training_rejects_packed_tapes_without_mutation() {
        let (forward, _) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let builder = NativePolicyPackedForwardBuilderV1::from_model_v1(&model).unwrap();
        let tape = builder.forward_v1(encoded(case)).unwrap();
        let bits = tape
            .logits_v1()
            .iter()
            .map(|v| v.to_bits())
            .collect::<Vec<_>>();
        let substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Packed {
                encoded: Box::new(encoded(case)),
                tape: &tape,
            },
            selected_action_index: 0,
            expected_raw_action_logit_bits: &bits,
            expected_value_bits: tape.value_v1().to_bits(),
        }];
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = state.state_sha256_v1().unwrap();
        assert_eq!(
            state.train_step_feature_transfer_v3(&groups, 0.5, 0.0001),
            Err(
                NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                    group_index: 0,
                    substep_index: 0,
                }
            )
        );
        assert_eq!(state.state_sha256_v1().unwrap(), before);
    }

    #[test]
    fn v3_cuda_preflight_rejects_invalid_inputs_without_device_or_state_mutation() {
        use crate::native_flat_tensorizer_v3::encoded_decision_view_v3;
        let tensor = real_map_training_tensor_v3();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let output = model
            .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
            .unwrap();
        let expected: Vec<_> = output.logits.iter().map(|v| v.to_bits()).collect();
        let state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let before = state.state_sha256_v1().unwrap();
        for case in 0..14 {
            let mut view = encoded_decision_view_v3(&tensor);
            let mut logits = expected.clone();
            let mut value = output.value.to_bits();
            let mut selected = 0;
            let mut baseline = 0;
            let mut reward = 1;
            let mut coefficient = 0.5;
            let mut learning_rate = 0.0001;
            let mut ordinal = 1;
            match case {
                0 => view.schema = NativeEncodedDecisionSchemaV1::contract_v1(),
                1 => view.state = &view.state[..view.state.len() - 1],
                2 => {
                    logits.pop();
                }
                3 => logits[0] = f32::NAN.to_bits(),
                4 => value = f32::INFINITY.to_bits(),
                5 => selected = output.logits.len(),
                6 => baseline = 1.0_f32.to_bits(),
                7 => reward = 2,
                8 => coefficient = 0.0,
                9 => coefficient = f32::NAN,
                10 => learning_rate = -0.001,
                11 => learning_rate = f32::INFINITY,
                12 => ordinal = usize::MAX,
                13 => baseline = (-0.0_f32).to_bits(),
                _ => unreachable!(),
            }
            let steps = [NativePolicySubstepV1 {
                forward: NativePolicyForwardInputV1::Encoded(Box::new(view)),
                selected_action_index: selected,
                expected_raw_action_logit_bits: &logits,
                expected_value_bits: value,
            }];
            let groups = [NativePolicyPhysicalDecisionV1 {
                substeps: &steps,
                terminal_return: reward,
                baseline_bits: baseline,
            }];
            assert!(
                state
                    .validate_cuda_feature_transfer_update_v3(
                        &groups,
                        coefficient,
                        learning_rate,
                        ordinal,
                    )
                    .is_err(),
                "case {case}"
            );
            assert_eq!(state.state_sha256_v1().unwrap(), before, "case {case}");
        }
        assert_eq!(
            state.validate_cuda_feature_transfer_update_v3(&[], 0.5, 0.001, 1),
            Err(NativePolicyTrainErrorV1::EmptyBatch)
        );
        let empty = [NativePolicyPhysicalDecisionV1 {
            substeps: &[],
            terminal_return: 0,
            baseline_bits: 0,
        }];
        assert_eq!(
            state.validate_cuda_feature_transfer_update_v3(&empty, 0.5, 0.001, 1),
            Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index: 0 })
        );
    }

    #[test]
    fn v3_cuda_preflight_accepts_empty_reductions_and_rejects_packed_tapes() {
        use crate::native_flat_tensorizer_v3::encoded_decision_view_v3;
        let mut tensor = real_map_training_tensor_v3();
        tensor.common.edge_features.clear();
        tensor.common.edge_source_indices.clear();
        tensor.common.edge_target_indices.clear();
        tensor.common.action_ref_features.clear();
        tensor.common.action_ref_card_ids.clear();
        tensor.common.action_ref_action_indices.clear();
        tensor.common.action_ref_node_indices.clear();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let output = model
            .forward_feature_transfer_v3(encoded_decision_view_v3(&tensor))
            .unwrap();
        let expected: Vec<_> = output.logits.iter().map(|v| v.to_bits()).collect();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let before = state.state_sha256_v1().unwrap();
        let steps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded_decision_view_v3(
                &tensor,
            ))),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &expected,
            expected_value_bits: output.value.to_bits(),
        }];
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &steps,
            terminal_return: -1,
            baseline_bits: 0,
        }];
        state
            .validate_cuda_feature_transfer_update_v3(&groups, 0.5, 0.001, 1)
            .unwrap();
        assert_eq!(state.state_sha256_v1().unwrap(), before);
        // CPU oracle confirms absent layers have exactly zero gradients.
        let cpu = state
            .train_step_feature_transfer_v3(&groups, 0.5, 0.001)
            .unwrap();
        for gradient in &cpu.gradients {
            if gradient.name.starts_with("edge_encoder.")
                || gradient.name.starts_with("action_ref_encoder.")
            {
                assert!(
                    gradient.values.iter().all(|v| *v == 0.0),
                    "{}",
                    gradient.name
                );
            }
        }
        let (forward, _) = fixtures();
        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let builder = NativePolicyPackedForwardBuilderV1::from_model_v1(&model).unwrap();
        let tape = builder.forward_v1(encoded(case)).unwrap();
        let logits: Vec<_> = tape.logits_v1().iter().map(|v| v.to_bits()).collect();
        let packed = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Packed {
                encoded: Box::new(encoded(case)),
                tape: &tape,
            },
            selected_action_index: 0,
            expected_raw_action_logit_bits: &logits,
            expected_value_bits: tape.value_v1().to_bits(),
        }];
        let groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &packed,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        assert_eq!(
            state.validate_cuda_feature_transfer_update_v3(&groups, 0.5, 0.001, 1),
            Err(
                NativePolicyTrainErrorV1::FeatureTransferRequiresCanonicalInput {
                    group_index: 0,
                    substep_index: 0
                }
            )
        );
    }

    #[test]
    fn malformed_groups_shapes_and_nonfinite_updates_are_transactional() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let parameters = state.model_v1().parameter_snapshot_v1();
        let first = state.first_moment_snapshot_v1();
        let second = state.second_moment_snapshot_v1();

        assert_eq!(
            state.train_step_v1(
                &[],
                golden.value_coefficient,
                golden.optimizer.learning_rate
            ),
            Err(NativePolicyTrainErrorV1::EmptyBatch)
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let empty = NativePolicyPhysicalDecisionV1 {
            substeps: &[],
            terminal_return: 0,
            baseline_bits: 0,
        };
        assert_eq!(
            state.train_step_v1(
                &[empty],
                golden.value_coefficient,
                golden.optimizer.learning_rate
            ),
            Err(NativePolicyTrainErrorV1::EmptyPhysicalDecision { group_index: 0 })
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let case_output = state.model_v1().forward_v1(encoded(case)).unwrap();
        let case_logit_bits = case_output
            .logits
            .iter()
            .map(|logit| logit.to_bits())
            .collect::<Vec<_>>();
        let bad_selected = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded(case))),
            selected_action_index: usize::MAX,
            expected_raw_action_logit_bits: &case_logit_bits,
            expected_value_bits: case_output.value.to_bits(),
        }];
        let bad_group = [NativePolicyPhysicalDecisionV1 {
            substeps: &bad_selected,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        assert!(matches!(
            state.train_step_v1(
                &bad_group,
                golden.value_coefficient,
                golden.optimizer.learning_rate
            ),
            Err(NativePolicyTrainErrorV1::SelectedActionOutOfRange { .. })
        ));
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let malformed = NativeEncodedDecisionViewV1::from_slices_unvalidated(
            NativeEncodedDecisionSchemaV1::contract_v1(),
            &case.state[..case.state.len() - 1],
            &case.object_features,
            &case.object_card_ids,
            &case.object_groups,
            &case.object_node_ids,
            &case.edge_features,
            &case.edge_source_indices,
            &case.edge_target_indices,
            &case.action_features,
            &case.action_ref_features,
            &case.action_ref_card_ids,
            &case.action_ref_action_indices,
            &case.action_ref_node_indices,
        );
        let malformed_substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(malformed)),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &[],
            expected_value_bits: 0,
        }];
        let malformed_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &malformed_substeps,
            terminal_return: 0,
            baseline_bits: 0,
        }];
        assert!(matches!(
            state.train_step_v1(
                &malformed_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate
            ),
            Err(NativePolicyTrainErrorV1::Model(_))
        ));
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let valid_substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded(case))),
            selected_action_index: 1,
            expected_raw_action_logit_bits: &case_logit_bits,
            expected_value_bits: case_output.value.to_bits(),
        }];
        let invalid_return = [NativePolicyPhysicalDecisionV1 {
            substeps: &valid_substeps,
            terminal_return: 2,
            baseline_bits: 0,
        }];
        assert_eq!(
            state.train_step_v1(
                &invalid_return,
                golden.value_coefficient,
                golden.optimizer.learning_rate
            ),
            Err(NativePolicyTrainErrorV1::InvalidTerminalReturn {
                group_index: 0,
                value: 2
            })
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let valid_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &valid_substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        assert_eq!(
            state.train_step_v1(&valid_groups, 0.0, golden.optimizer.learning_rate),
            Err(NativePolicyTrainErrorV1::InvalidValueCoefficient)
        );
        assert_eq!(
            state.train_step_v1(&valid_groups, golden.value_coefficient, f32::NAN),
            Err(NativePolicyTrainErrorV1::InvalidLearningRate)
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        assert!(matches!(
            state.train_step_v1(&valid_groups, golden.value_coefficient, f32::MAX),
            Err(NativePolicyTrainErrorV1::NonFinite {
                stage: "adam_scalar",
                ..
            })
        ));
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        let mut invalid_gauge_state = NativePolicyValueTrainStateV1::new_v1(
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap(),
        )
        .unwrap();
        invalid_gauge_state.with_fields_mut_for_test_v1(|invalid_gauge_state| {
            invalid_gauge_state.first_moments[SCORER_SECOND_BIAS][0] = f32::EPSILON;
        });
        let invalid_parameters = invalid_gauge_state.model_v1().parameter_snapshot_v1();
        let invalid_first = invalid_gauge_state.first_moment_snapshot_v1();
        let invalid_second = invalid_gauge_state.second_moment_snapshot_v1();
        assert_eq!(
            invalid_gauge_state.train_step_v1(
                &valid_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            ),
            Err(NativePolicyTrainErrorV1::OptimizerState)
        );
        assert_state_unchanged(
            &invalid_gauge_state,
            &invalid_parameters,
            &invalid_first,
            &invalid_second,
            0,
        );
    }

    /// v4 contract (`docs/native_trainer_terminal_reinforce_value_v4_candidate_v1.md`
    /// section 5): CPU backends (Sequential, FixedFourPartitions) admit only
    /// v3 batches. Any group with a nonzero `baseline_bits` is rejected at
    /// entry, before any forward/backward work, on both CPU entry points;
    /// the state is left byte-unchanged and the offending group index is
    /// reported even when it is not the first group.
    #[test]
    fn nonzero_baseline_bits_fail_closed_on_cpu_backends_v4() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let parameters = state.model_v1().parameter_snapshot_v1();
        let first = state.first_moment_snapshot_v1();
        let second = state.second_moment_snapshot_v1();

        let case = case_by_name(&forward, "ordered_edges_and_action_refs");
        let case_output = state.model_v1().forward_v1(encoded(case)).unwrap();
        let case_logit_bits = case_output
            .logits
            .iter()
            .map(|logit| logit.to_bits())
            .collect::<Vec<_>>();
        let substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(encoded(case))),
            selected_action_index: 1,
            expected_raw_action_logit_bits: &case_logit_bits,
            expected_value_bits: case_output.value.to_bits(),
        }];
        let baselined_group = NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0x3f00_0000, // f32::from_bits(0x3f00_0000) == 0.5
        };
        let groups = [baselined_group];

        assert_eq!(
            state.train_step_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            ),
            Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index: 0 })
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        // The FixedFourPartitions CPU backend shares the same entry-point
        // gate.
        assert_eq!(
            state.train_step_with_fixed_partition_parallel_backward_v1(
                &groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
                1,
                1,
            ),
            Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index: 0 })
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        // Only the second group carries a baseline; the rejection still
        // fires and names the actual offending index, not just index 0.
        let zero_group = NativePolicyPhysicalDecisionV1 {
            substeps: &substeps,
            terminal_return: 1,
            baseline_bits: 0,
        };
        let mixed_groups = [zero_group, baselined_group];
        assert_eq!(
            state.train_step_v1(
                &mixed_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            ),
            Err(NativePolicyTrainErrorV1::BaselineUnsupportedBackend { group_index: 1 })
        );
        assert_state_unchanged(&state, &parameters, &first, &second, 0);

        // All-zero baselines are v3 and must still succeed on the CPU
        // backend (the fail-closed gate is precise, not blanket-hostile).
        let all_zero_groups = [zero_group, zero_group];
        assert!(state
            .train_step_v1(
                &all_zero_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .is_ok());
    }

    /// `tensors_v1` against `snapshot_v1` for one valid state: the same step
    /// and anchor, and in order the same names, shapes and value bits, read
    /// in place from the state, hashing to the state's own digest.
    fn assert_tensors_are_the_snapshot_v1(state: &NativePolicyValueTrainStateV1) {
        use crate::expanded_deck_training_v1::checkpoint_container_v1::same_tensors_v1;
        let tensors = state.tensors_v1().unwrap();
        let snapshot = state.snapshot_v1().unwrap();
        assert_eq!(
            (tensors.adam_step, tensors.scorer_bias_anchor_bits),
            (snapshot.adam_step, snapshot.scorer_bias_anchor_bits)
        );
        let sections = [
            (&tensors.parameters, &snapshot.parameters),
            (&tensors.first_moments, &snapshot.first_moments),
            (&tensors.second_moments, &snapshot.second_moments),
        ];
        for (borrowed, owned) in sections {
            // The codec's stream (`TensorBitsV1`) and the fields themselves.
            assert!(same_tensors_v1(borrowed, owned));
            assert_eq!(borrowed.len(), owned.len());
            for (borrowed, owned) in borrowed.iter().zip(owned) {
                assert_eq!((borrowed.name, &borrowed.shape), (owned.name, &owned.shape));
                assert!(borrowed
                    .values
                    .iter()
                    .map(|value| value.to_bits())
                    .eq(owned.values.iter().map(|value| value.to_bits())));
            }
        }
        // Borrowed, not copied: the values are the state's own tensors.
        let mut held = Vec::new();
        state
            .model
            .visit_parameters_v1(|_, _, values| held.push(values.as_ptr()));
        held.extend(state.first_moments.iter().map(|values| values.as_ptr()));
        held.extend(state.second_moments.iter().map(|values| values.as_ptr()));
        let viewed: Vec<_> = [
            &tensors.parameters,
            &tensors.first_moments,
            &tensors.second_moments,
        ]
        .into_iter()
        .flatten()
        .map(|tensor| tensor.values.as_ptr())
        .collect();
        assert_eq!(viewed, held);
        // What the view reads hashes to the state's digest.
        let owned = |tensors: &[NativeNamedTensorRefV1<'_>]| -> Vec<NativeNamedParameterV1> {
            tensors
                .iter()
                .map(|tensor| NativeNamedParameterV1 {
                    name: tensor.name,
                    shape: tensor.shape.clone(),
                    values: tensor.values.to_vec(),
                })
                .collect()
        };
        let copied = NativePolicyValueTrainSnapshotV1 {
            adam_step: tensors.adam_step,
            scorer_bias_anchor_bits: tensors.scorer_bias_anchor_bits,
            parameters: owned(&tensors.parameters),
            first_moments: owned(&tensors.first_moments),
            second_moments: owned(&tensors.second_moments),
        };
        assert_eq!(
            compute_owned_train_snapshot_sha256_v1(&copied),
            state.state_sha256_v1().unwrap()
        );
    }

    #[test]
    fn the_borrowed_train_tensors_are_the_snapshot_and_hash_to_the_state_digest() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        assert_tensors_are_the_snapshot_v1(&state);
        // A trained state: Adam step 1, nonzero moments.
        let step = &golden.steps[2];
        let expected_outputs = expected_outputs_for_step(&model, &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let groups = groups_for_step(step, &substeps);
        state
            .train_step_v1(
                &groups[..8],
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        assert_eq!(state.adam_step_v1(), 1);
        assert!(state
            .first_moments
            .iter()
            .flatten()
            .any(|value| value.to_bits() != 0));
        assert_tensors_are_the_snapshot_v1(&state);
    }

    #[test]
    fn an_invalid_state_lends_no_tensors_and_fails_as_its_snapshot_does() {
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let valid = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        type StateChangeV1 = fn(&mut LiveTrainStateFieldsV1<Net8DimsV1>);
        let breaks: [(&str, StateChangeV1); 5] = [
            ("Adam step past i32", |state| state.adam_step = u64::MAX),
            ("a NaN first moment", |state| {
                state.first_moments[3][0] = f32::NAN;
            }),
            ("a negative second moment", |state| {
                state.second_moments[3][0] = -1.0;
            }),
            ("a missing moment tensor", |state| {
                state.first_moments.pop();
            }),
            ("a different gauge anchor", |state| {
                state.scorer_bias_anchor_bits ^= 1;
            }),
        ];
        for (what, change) in breaks {
            let mut state = valid.clone();
            state.with_fields_mut_for_test_v1(change);
            let refused = state.snapshot_v1().expect_err(what);
            assert_eq!(state.tensors_v1().map(|_| ()), Err(refused), "{what}");
        }
    }

    #[test]
    fn live_state_digest_memo_reuses_unchanged_digest_and_invalidates_every_mutation() {
        let (forward, golden) = fixtures();
        let model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        let mut state = NativePolicyValueTrainStateV1::new_v1(model.clone()).unwrap();
        let cold_debug = format!("{state:?}");

        reset_live_state_hash_compute_count_for_test_v1();
        let initial = state.state_sha256_v1().unwrap();
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);
        assert_eq!(initial, compute_live_train_state_sha256_dims_v1(&state));
        assert_eq!(state.state_sha256_v1().unwrap(), initial);
        assert_eq!(state.state_sha256_v1().unwrap(), initial);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);
        assert_eq!(format!("{state:?}"), cold_debug);

        // Clone preserves the initialized memoized digest.
        let cloned = state.clone();
        assert_eq!(cloned.state_sha256_v1().unwrap(), initial);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);

        // Non-digest metadata (`training_math`) keeps the valid digest.
        state.set_training_math_v1(TrainingMathV1::PortableV1);
        assert_eq!(state.state_sha256_v1().unwrap(), initial);
        state.set_training_math_v1(TrainingMathV1::PlatformLibm);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);

        let assert_invalidated_and_recomputed =
            |state: &NativePolicyValueTrainStateV1, previous: [u8; 32], what: &str| -> [u8; 32] {
                let before_count = live_state_hash_compute_count_for_test_v1();
                let updated = state.state_sha256_v1().expect(what);
                assert_eq!(
                    live_state_hash_compute_count_for_test_v1(),
                    before_count + 1,
                    "{what}: cold hash must run once after mutation"
                );
                assert_ne!(
                    updated, previous,
                    "{what}: digest must reflect mutated state"
                );
                assert_eq!(
                    updated,
                    compute_live_train_state_sha256_dims_v1(state),
                    "{what}: memoized digest must equal fresh uncached hash"
                );
                assert_eq!(state.state_sha256_v1().expect(what), updated);
                assert_eq!(
                    live_state_hash_compute_count_for_test_v1(),
                    before_count + 1,
                    "{what}: repeated query must hit memo"
                );
                updated
            };

        // 1. Ordinary train_step_v1.
        let step = &golden.steps[2];
        let expected_outputs = expected_outputs_for_step(&model, &forward, step);
        let substeps = substeps_for_step(&forward, step, &expected_outputs);
        let groups = groups_for_step(step, &substeps);
        state
            .train_step_v1(
                &groups[..8],
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let after_step = assert_invalidated_and_recomputed(&state, initial, "train_step_v1");

        // 2. GAE step (`gae_v1.rs` commit path).
        let v3_tensor = real_map_training_tensor_v3();
        let v3_view = crate::native_flat_tensorizer_v3::encoded_decision_view_v3(&v3_tensor);
        let v3_out = state
            .model_v1()
            .forward_feature_transfer_v3(v3_view)
            .unwrap();
        let v3_logit_bits: Vec<u32> = v3_out.logits.iter().map(|v| v.to_bits()).collect();
        let v3_substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(v3_view)),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &v3_logit_bits,
            expected_value_bits: v3_out.value.to_bits(),
        }];
        let v3_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &v3_substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        state
            .train_step_gae_feature_transfer_v3(
                &v3_groups,
                &[1.0],
                &[0.5],
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let after_gae = assert_invalidated_and_recomputed(
            &state,
            after_step,
            "train_step_gae_feature_transfer_v3",
        );

        // 3. Weighted step (`weighted_v3.rs` commit path).
        let w_out = state
            .model_v1()
            .forward_feature_transfer_v3(v3_view)
            .unwrap();
        let w_logit_bits: Vec<u32> = w_out.logits.iter().map(|v| v.to_bits()).collect();
        let w_substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(v3_view)),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &w_logit_bits,
            expected_value_bits: w_out.value.to_bits(),
        }];
        let w_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &w_substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        state
            .train_step_weighted_feature_transfer_v3(
                &w_groups,
                &[0.75],
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let after_weighted = assert_invalidated_and_recomputed(
            &state,
            after_gae,
            "train_step_weighted_feature_transfer_v3",
        );

        // 4-6. Test preclone mutators (moment, parameter, anchor).
        state.mutate_optimizer_moment_for_preclone_test_v2();
        let after_moment =
            assert_invalidated_and_recomputed(&state, after_weighted, "mutate_optimizer_moment");
        state.mutate_model_parameter_for_preclone_test_v2();
        let after_param =
            assert_invalidated_and_recomputed(&state, after_moment, "mutate_model_parameter");
        state.mutate_scorer_anchor_for_preclone_test_v2();
        let after_anchor =
            assert_invalidated_and_recomputed(&state, after_param, "mutate_scorer_anchor");

        // 7. replace_snapshot_v1 restores an earlier snapshot and invalidates the memo.
        let mut reset_state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let _ = reset_state.state_sha256_v1().unwrap();
        let target_snapshot = cloned.snapshot_v1().unwrap();
        let mut mutated_snapshot = target_snapshot.clone();
        mutated_snapshot.adam_step = 42;
        reset_state.replace_snapshot_v1(&mutated_snapshot).unwrap();
        let after_replace =
            assert_invalidated_and_recomputed(&reset_state, after_anchor, "replace_snapshot_v1");
        assert_eq!(
            after_replace,
            compute_owned_train_snapshot_sha256_v1(&mutated_snapshot)
        );

        // 8. Corrupting test mutation on a warm state clears the memo and fails closed.
        let mut corrupted = reset_state.clone();
        assert_eq!(corrupted.state_sha256_v1().unwrap(), after_replace);
        corrupted.with_fields_mut_for_test_v1(|fields| {
            fields.first_moments[3][0] = f32::NAN;
        });
        assert_eq!(
            corrupted.state_sha256_v1().unwrap_err(),
            NativePolicyTrainErrorV1::OptimizerState
        );

        // 9. Wide state (`NativePolicyValueTrainStateWideV1`) memoizes and invalidates too.
        let wide_model = NativePolicyValueNetWideV1::runner_fixed_wide_v1(
            NativePolicyValueModelConfigV1::contract_wide_v1(),
        )
        .unwrap();
        let mut wide_state = NativePolicyValueTrainStateWideV1::new_wide_v1(wide_model).unwrap();
        reset_live_state_hash_compute_count_for_test_v1();
        let wide_initial = wide_state.state_sha256_v1().unwrap();
        assert_eq!(wide_state.state_sha256_v1().unwrap(), wide_initial);
        assert_eq!(wide_state.clone().state_sha256_v1().unwrap(), wide_initial);
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 1);
        let wide_out = wide_state
            .model_v1()
            .forward_feature_transfer_v3_wide_v1(v3_view)
            .unwrap();
        let wide_logits: Vec<u32> = wide_out.logits.iter().map(|v| v.to_bits()).collect();
        let wide_substeps = [NativePolicySubstepV1 {
            forward: NativePolicyForwardInputV1::Encoded(Box::new(v3_view)),
            selected_action_index: 0,
            expected_raw_action_logit_bits: &wide_logits,
            expected_value_bits: wide_out.value.to_bits(),
        }];
        let wide_groups = [NativePolicyPhysicalDecisionV1 {
            substeps: &wide_substeps,
            terminal_return: 1,
            baseline_bits: 0,
        }];
        wide_state
            .train_step_feature_transfer_v3_dims_v1(
                &wide_groups,
                golden.value_coefficient,
                golden.optimizer.learning_rate,
            )
            .unwrap();
        let wide_after = wide_state.state_sha256_v1().unwrap();
        assert_eq!(live_state_hash_compute_count_for_test_v1(), 2);
        assert_ne!(wide_after, wide_initial);
        assert_eq!(
            wide_after,
            compute_live_train_state_sha256_dims_v1(&wide_state)
        );
    }
}
