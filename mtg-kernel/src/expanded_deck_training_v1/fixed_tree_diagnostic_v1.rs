//! The fixed-tree diagnostic: one existing update's learner step measured
//! both ways on the same batch (`native_expanded_training_run_v1
//! --fixed-tree-diagnostic UPDATE_COMMAND.json`).
//!
//! The update command of a completed iteration names a checkpoint and a
//! trajectory batch. [`diagnose_fixed_tree_v1`] takes it through the update's
//! own loading, validation, replay and target computation
//! (`execute_update_inner_v1`), and where the update would train it runs the
//! plain GAE step on copies of the loaded state instead:
//!
//! - under the sequential order (today's backward), at the given thread
//!   count, where the trainer replays that order on its preparation workers,
//!   and on one thread;
//! - under the fixed tree (`fixed_tree_backward_v1`), at the given thread
//!   count and on one thread.
//!
//! Each is repeated and timed by phase, and the first result of the two
//! threaded runs is compared element by element: the gradients, the loss and
//! the train state after the optimizer step. Nothing is published and no
//! file is written: the command's output directory is never read or created,
//! and the loaded state is only copied.
//!
//! **Relative differences.** `|a - b| / max(|a|, |b|, floor)`, with `floor`
//! the stated `relative_floor` (default [`DEFAULT_RELATIVE_FLOOR_V1`]). Two
//! values that are both smaller in magnitude than the floor are compared
//! against the floor, so sums that cancel to nearly zero do not dominate.
//!
//! **Whole update.** `update_seconds` is this invocation's input read and
//! behavior replay (measured once, the same work both ways) plus the median
//! learner step. Checkpoint publication and readback are not performed and
//! are the same both ways.

use super::*;
use crate::native_policy_train_step_v1::{
    NativePolicyTrainStepResultV1, NativePolicyValueTrainStateDimsV1, NetDimsV1,
};
use crate::native_training_phase_diagnostic_v1::ArithmeticCaptureV2;
use crate::native_training_phase_diagnostic_v1::NativeTrainingPhaseV1;

#[cfg(feature = "gpu-exact-v1")]
mod archived_pool_v1;
#[cfg(feature = "gpu-exact-v1")]
mod resident_chain_v1;
#[cfg(feature = "gpu-exact-v1")]
pub use archived_pool_v1::{diagnose_archive_pool_v1, ArchivePoolPlanV1};

/// The relative difference's default floor. Adam's epsilon is 1e-8; a
/// gradient element below a tenth of it moves no parameter visibly.
pub const DEFAULT_RELATIVE_FLOOR_V1: f64 = 1.0e-9;
/// The default number of repeats of each measurement.
pub const DEFAULT_REPEATS_V1: usize = 5;
/// The largest thread count the diagnostic takes (the preparation workers'
/// bound).
pub const MAX_THREADS_V1: usize = 32;
/// The largest repeat count the diagnostic takes.
pub const MAX_REPEATS_V1: usize = 1_000;

/// What the diagnostic measures with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FixedTreeDiagnosticOptionsV1 {
    /// Threads of the threaded measurements; `None` is the command's own
    /// preparation workers (one for a serial update).
    pub threads: Option<usize>,
    /// Repeats of each measurement; medians are reported.
    pub repeats: usize,
    /// The floor of the relative difference's denominator.
    pub relative_floor: f64,
}

impl Default for FixedTreeDiagnosticOptionsV1 {
    fn default() -> Self {
        Self {
            threads: None,
            repeats: DEFAULT_REPEATS_V1,
            relative_floor: DEFAULT_RELATIVE_FLOOR_V1,
        }
    }
}

impl FixedTreeDiagnosticOptionsV1 {
    pub fn validate_v1(&self) -> Result<(), String> {
        ensure(
            self.threads
                .is_none_or(|threads| (1..=MAX_THREADS_V1).contains(&threads)),
            "fixed-tree diagnostic threads must be in 1..=32",
        )?;
        ensure(
            (1..=MAX_REPEATS_V1).contains(&self.repeats),
            "fixed-tree diagnostic repeats must be in 1..=1000",
        )?;
        ensure(
            self.relative_floor.is_finite() && self.relative_floor > 0.0,
            "fixed-tree diagnostic relative floor must be positive",
        )
    }
}

/// Measures the learner step of `command` (an `update` or `update_prepared`
/// command of the plain CPU GAE update of a net-8 learner) both ways; see
/// the module documentation. The command's files must exist as it pins them.
pub fn diagnose_fixed_tree_v1(
    command: ExpandedTrainingCommandV1,
    options: FixedTreeDiagnosticOptionsV1,
) -> Result<Value, String> {
    options.validate_v1()?;
    match command {
        ExpandedTrainingCommandV1::Update {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            line_b,
            training_math,
            record_format,
            output_directory,
        } => execute_update_inner_v1(
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            output_directory,
            None,
            DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES,
            MAX_BATCH_BYTES,
            line_b,
            None,
            None,
            None,
            None,
            training_math,
            record_format,
            RecordEnvelopeV1::None,
            Some(&options),
        ),
        ExpandedTrainingCommandV1::UpdatePrepared {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            max_trajectory_batch_mebibytes,
            line_b,
            training_math,
            record_format,
            record_envelope,
            output_directory,
        } => {
            validate_preparation_workers_v1(preparation_workers)?;
            validate_max_prepared_tensor_mebibytes_v1(max_prepared_tensor_mebibytes)?;
            validate_max_trajectory_batch_mebibytes_v1(max_trajectory_batch_mebibytes)?;
            execute_update_inner_v1(
                source,
                trajectories,
                learning_rate,
                value_coefficient,
                update_backend,
                update_backward_execution,
                loss_selection,
                output_directory,
                Some(preparation_workers),
                max_prepared_tensor_mebibytes,
                trajectory_batch_bytes_v1(max_trajectory_batch_mebibytes),
                line_b,
                None,
                None,
                None,
                None,
                training_math,
                record_format,
                record_envelope,
                Some(&options),
            )
        }
        _ => Err(
            "the fixed-tree diagnostic takes an update or update_prepared command \
             (an iteration attempt's update-command.json)"
                .into(),
        ),
    }
}

/// What the update had done when it reached its learner step.
pub(super) struct PreparedBatchV1 {
    pub(super) episodes: usize,
    pub(super) before_state_sha256: String,
    pub(super) preparation_workers: Option<usize>,
    pub(super) input_read_seconds: f64,
    pub(super) behavior_replay_seconds: f64,
}

/// One way of running the learner step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModeV1 {
    /// Today's order, on the given threads (the exact parallel replay of the
    /// sequential order where the batch is large enough).
    Sequential,
    /// The fixed tree, on the given threads.
    FixedTree,
    /// The fixed tree on the batched GPU learner (`gpu_exact_v1::batched_v2`).
    #[cfg(feature = "gpu-exact-v1")]
    BatchedGpu,
}

/// One learner step's wall seconds, whole and by phase.
#[derive(Clone, Copy, Default)]
struct StepSecondsV1 {
    step: f64,
    setup_validation: f64,
    forward_loss: f64,
    backward_gauge: f64,
    adam_math: f64,
    finalization: f64,
}

/// The first repeat's result and state of one measurement, and every
/// repeat's seconds.
struct MeasuredV1 {
    capture: ArithmeticCaptureV2,
    result: NativePolicyTrainStepResultV1,
    state: NativePolicyValueTrainStateV1,
    after_state_sha256: String,
    /// Whether every repeat reached the first repeat's state.
    repeats_agree: bool,
    seconds: Vec<StepSecondsV1>,
}

#[allow(clippy::too_many_arguments)]
fn step_v1<D: NetDimsV1>(
    mode: ModeV1,
    threads: usize,
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
) -> Result<
    (
        NativePolicyTrainStepResultV1,
        NativePolicyValueTrainStateDimsV1<D>,
        StepSecondsV1,
        ArithmeticCaptureV2,
    ),
    String,
> {
    // The copy carries the update's one-step settings (the London keep
    // offset, the priority pass offset, the pregame announcement step
    // scale), which the step takes exactly as the update's own step would.
    let mut copy = state.clone();
    let mut profile = NativeTrainingPhaseProfileV1::default();
    let started = std::time::Instant::now();
    let mut capture = ArithmeticCaptureV2::default();
    let stepped = {
        let mut recorder = NativeTrainingPhaseRecorderV1::enabled_v1(&mut profile);
        recorder.arithmetic_capture = Some(&mut capture);
        match mode {
            ModeV1::Sequential => copy.train_step_gae_feature_transfer_profiled_dims_v1(
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
                None,
                threads,
                &mut recorder,
            ),
            ModeV1::FixedTree => copy.train_step_gae_feature_transfer_fixed_tree_dims_v1(
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
                threads,
                &mut recorder,
            ),
            #[cfg(feature = "gpu-exact-v1")]
            ModeV1::BatchedGpu => copy.train_step_gae_feature_transfer_batched_gpu_dims_v1(
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
                threads,
                &mut recorder,
            ),
        }
    };
    let step = started.elapsed().as_secs_f64();
    let result = stepped.map_err(err)?;
    let phase = |phase: NativeTrainingPhaseV1| profile.phase_elapsed_ns_v1(phase) as f64 / 1.0e9;
    Ok((
        result,
        copy,
        StepSecondsV1 {
            step,
            setup_validation: phase(NativeTrainingPhaseV1::SetupValidation),
            forward_loss: phase(NativeTrainingPhaseV1::ForwardLoss),
            backward_gauge: phase(NativeTrainingPhaseV1::BackwardGauge),
            adam_math: phase(NativeTrainingPhaseV1::AdamMath),
            finalization: phase(NativeTrainingPhaseV1::FinalizationCloning),
        },
        capture,
    ))
}

fn median_v1(values: impl Iterator<Item = f64>) -> f64 {
    let mut values = values.collect::<Vec<_>>();
    values.sort_by(f64::total_cmp);
    match values.len() {
        0 => 0.0,
        len if len % 2 == 1 => values[len / 2],
        len => (values[len / 2 - 1] + values[len / 2]) / 2.0,
    }
}

/// Differences of two equally shaped tensors, element by element.
#[derive(Clone, Copy, Default)]
struct DifferenceV1 {
    elements: usize,
    differing_elements: usize,
    max_abs: f64,
    max_rel: f64,
    max_magnitude: f64,
}

impl DifferenceV1 {
    fn of_v1(left: &[f32], right: &[f32], floor: f64) -> Result<Self, String> {
        ensure(
            left.len() == right.len(),
            "compared tensors differ in length",
        )?;
        let mut difference = Self {
            elements: left.len(),
            ..Self::default()
        };
        for (left, right) in left.iter().zip(right) {
            ensure(
                left.is_finite() && right.is_finite(),
                "non-finite diagnostic tensor",
            )?;
            difference.differing_elements += usize::from(left.to_bits() != right.to_bits());
            let (left, right) = (f64::from(*left), f64::from(*right));
            let magnitude = left.abs().max(right.abs());
            let abs = (left - right).abs();
            difference.max_abs = difference.max_abs.max(abs);
            difference.max_rel = difference.max_rel.max(abs / magnitude.max(floor));
            difference.max_magnitude = difference.max_magnitude.max(magnitude);
        }
        Ok(difference)
    }

    fn merge_v1(&mut self, other: &Self) {
        self.elements += other.elements;
        self.differing_elements += other.differing_elements;
        self.max_abs = self.max_abs.max(other.max_abs);
        self.max_rel = self.max_rel.max(other.max_rel);
        self.max_magnitude = self.max_magnitude.max(other.max_magnitude);
    }

    fn json_v1(&self) -> Value {
        json!({
            "elements": self.elements,
            "differing_elements": self.differing_elements,
            "max_abs": self.max_abs,
            "max_rel": self.max_rel,
            "max_magnitude": self.max_magnitude,
        })
    }
}

/// The differences of two lists of named tensors: the whole list and each
/// tensor that differs anywhere.
fn tensor_differences_v1<'a>(
    left: impl Iterator<Item = (&'static str, &'a [f32])>,
    right: impl Iterator<Item = (&'static str, &'a [f32])>,
    floor: f64,
) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    let mut hashes = [Sha256::new(), Sha256::new()];
    let mut maximum_at = None;
    let mut total = DifferenceV1::default();
    let mut differing = Vec::new();
    let (mut left, mut right) = (left, right);
    loop {
        match (left.next(), right.next()) {
            (None, None) => break,
            (Some((name, left)), Some((other, right))) => {
                ensure(name == other, "compared tensors differ in name")?;
                let difference = DifferenceV1::of_v1(left, right, floor)?;
                if difference.max_abs > total.max_abs || maximum_at.is_none() {
                    maximum_at = left
                        .iter()
                        .zip(right)
                        .position(|(&a, &b)| {
                            (f64::from(a) - f64::from(b)).abs() == difference.max_abs
                        })
                        .map(|i| (name, i));
                }
                for (hash, values) in hashes.iter_mut().zip([left, right]) {
                    hash.update((name.len() as u64).to_le_bytes());
                    hash.update(name.as_bytes());
                    hash.update((values.len() as u64).to_le_bytes());
                    for value in values {
                        hash.update(value.to_le_bytes());
                    }
                }
                total.merge_v1(&difference);
                if difference.differing_elements > 0 {
                    let mut entry = difference.json_v1();
                    entry["name"] = json!(name);
                    differing.push(entry);
                }
            }
            _ => return Err("compared tensor lists differ in length".into()),
        }
    }
    let mut document = total.json_v1();
    document["maximum_tensor_and_index"] = json!(maximum_at);
    document["buffer_sha256"] = json!(hashes.map(|h| format!("{:x}", h.finalize())));
    document["differing_tensors"] = json!(differing);
    Ok(document)
}

fn scalar_difference_v1(left: f32, right: f32, floor: f64) -> Value {
    let (a, b) = (f64::from(left), f64::from(right));
    let abs = (a - b).abs();
    json!({
        "sequential": left,
        "fixed_tree": right,
        "same_bits": left.to_bits() == right.to_bits(),
        "abs": abs,
        "rel": abs / a.abs().max(b.abs()).max(floor),
    })
}

fn timing_json_v1(measured: &MeasuredV1, batch: &PreparedBatchV1) -> Value {
    let median = |pick: fn(&StepSecondsV1) -> f64| median_v1(measured.seconds.iter().map(pick));
    let step = median(|seconds| seconds.step);
    json!({
        "gradient_pass_seconds": median(|seconds| seconds.backward_gauge),
        "forward_and_loss_seconds": median(|seconds| seconds.forward_loss),
        "setup_validation_seconds": median(|seconds| seconds.setup_validation),
        "adam_seconds": median(|seconds| seconds.adam_math),
        "finalization_seconds": median(|seconds| seconds.finalization),
        "learner_step_seconds": step,
        "update_seconds": batch.input_read_seconds + batch.behavior_replay_seconds + step,
        "after_state_sha256": measured.after_state_sha256,
        "repeats_agree": measured.repeats_agree,
        "samples": {
            "gradient_pass_seconds": measured
                .seconds
                .iter()
                .map(|seconds| seconds.backward_gauge)
                .collect::<Vec<_>>(),
            "learner_step_seconds": measured
                .seconds
                .iter()
                .map(|seconds| seconds.step)
                .collect::<Vec<_>>(),
        },
    })
}

/// The measurement, at the point where the update would train: `state` is
/// the loaded state with the update's one-step settings installed, and
/// `groups` with their targets are exactly the step's inputs. See the module
/// documentation.
#[allow(clippy::too_many_arguments)]
pub(super) fn measure_v1(
    options: &FixedTreeDiagnosticOptionsV1,
    state: &NativePolicyValueTrainStateV1,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
    batch: PreparedBatchV1,
) -> Result<Value, String> {
    options.validate_v1()?;
    let threads = options
        .threads
        .unwrap_or(batch.preparation_workers.unwrap_or(1));
    ensure(
        (1..=MAX_THREADS_V1).contains(&threads),
        "fixed-tree diagnostic threads must be in 1..=32",
    )?;
    #[cfg(feature = "gpu-exact-v1")]
    if archived_pool_v1::active_v1() {
        return archived_pool_v1::capture_v1(
            state,
            generation,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            batch,
            threads,
        );
    }
    #[cfg(feature = "gpu-exact-v1")]
    if std::env::var_os("MTG_ARCHIVED_LEARNER_AFTER_SHA").is_some() {
        return measure_archived_v1(
            options,
            state,
            generation,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            batch,
            threads,
            Some(std::env::var("MTG_ARCHIVED_LEARNER_AFTER_SHA").map_err(err)?),
            None,
        );
    }
    let floor = options.relative_floor;
    // Interleaved, so drift in the machine's load reaches every measurement.
    let mut plan = vec![(ModeV1::Sequential, threads), (ModeV1::FixedTree, threads)];
    if threads > 1 {
        plan.push((ModeV1::Sequential, 1));
        plan.push((ModeV1::FixedTree, 1));
    }
    let mut measured: Vec<Option<MeasuredV1>> = plan.iter().map(|_| None).collect();
    for _ in 0..options.repeats {
        for ((mode, threads), slot) in plan.iter().zip(&mut measured) {
            let (result, after, seconds, capture) = step_v1(
                *mode,
                *threads,
                state,
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
            )?;
            let sha256 = hex(&after.state_sha256_v1().map_err(err)?);
            match slot {
                None => {
                    *slot = Some(MeasuredV1 {
                        capture,
                        result,
                        state: after,
                        after_state_sha256: sha256,
                        repeats_agree: true,
                        seconds: vec![seconds],
                    });
                }
                Some(first) => {
                    first.repeats_agree &= first.after_state_sha256 == sha256
                        && first.result == result
                        && first.capture == capture;
                    first.seconds.push(seconds);
                }
            }
        }
    }
    let mut measured = measured
        .into_iter()
        .map(|slot| slot.ok_or_else(|| "the fixed-tree diagnostic measured nothing".to_string()));
    let sequential = measured.next().transpose()?.ok_or("no sequential step")?;
    let fixed_tree = measured.next().transpose()?.ok_or("no fixed-tree step")?;
    let sequential_single = measured.next().transpose()?;
    let fixed_tree_single = measured.next().transpose()?;

    let rows = sequential.result.selected_outputs.len();
    let chunk_rows = crate::native_policy_train_step_v1::FIXED_TREE_CHUNK_ROWS_V1;
    let chunks = crate::native_policy_train_step_v1::fixed_tree_chunk_count_v1(rows);
    // Restore the pre-projection bias from the gauge evidence.
    let raw_gradients = |arm: &MeasuredV1| {
        let mut gradients = arm.result.gradients.clone();
        let bias = gradients
            .iter_mut()
            .find(|tensor| tensor.name == "scorer.2.bias")
            .expect("scorer manifest");
        bias.values[0] = arm.result.scorer_bias_gauge.raw_gradient_residual;
        gradients
    };
    let left_raw = raw_gradients(&sequential);
    let right_raw = raw_gradients(&fixed_tree);
    let gradient = tensor_differences_v1(
        left_raw
            .iter()
            .map(|tensor| (tensor.name, tensor.values.as_slice())),
        right_raw
            .iter()
            .map(|tensor| (tensor.name, tensor.values.as_slice())),
        floor,
    )?;
    let sequential_after = sequential.state.tensors_v1().map_err(err)?;
    let fixed_tree_after = fixed_tree.state.tensors_v1().map_err(err)?;
    let section =
        |left: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>],
         right: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>]| {
            tensor_differences_v1(
                left.iter().map(|tensor| (tensor.name, tensor.values)),
                right.iter().map(|tensor| (tensor.name, tensor.values)),
                floor,
            )
        };
    let announcement = match (
        &sequential.capture.announcement,
        &fixed_tree.capture.announcement,
    ) {
        (Some(a), Some(b)) => Some(tensor_differences_v1(
            left_raw.iter().zip(a).map(|(p, v)| (p.name, v.as_slice())),
            right_raw.iter().zip(b).map(|(p, v)| (p.name, v.as_slice())),
            floor,
        )?),
        (None, None) => None,
        _ => return Err("announcement routing differs between arms".into()),
    };
    let parameter_difference = section(&sequential_after.parameters, &fixed_tree_after.parameters)?;
    let within = |value: &Value, limit: f64| value["max_abs"].as_f64().is_some_and(|x| x <= limit);
    let envelope_passed = sequential.capture.logits_sha256 == fixed_tree.capture.logits_sha256
        && sequential.result.loss.to_bits() == fixed_tree.result.loss.to_bits()
        && within(&gradient, 1e-6)
        && announcement.as_ref().is_none_or(|v| within(v, 1e-6))
        && within(&parameter_difference, 3e-8);
    let gauge = |measured: &MeasuredV1| {
        let gauge = &measured.result.scorer_bias_gauge;
        json!({
            "raw_gradient_residual": gauge.raw_gradient_residual,
            "high_precision_residual": gauge.high_precision_residual,
            "derived_absolute_bound": gauge.derived_absolute_bound,
        })
    };
    let ratio = |numerator: &MeasuredV1, denominator: &MeasuredV1| {
        let pass = |measured: &MeasuredV1| {
            median_v1(
                measured
                    .seconds
                    .iter()
                    .map(|seconds| seconds.backward_gauge),
            )
        };
        let (numerator, denominator) = (pass(numerator), pass(denominator));
        (denominator > 0.0).then(|| numerator / denominator)
    };

    let mut sequential_timing = json!({ "threads": threads });
    sequential_timing["at_threads"] = timing_json_v1(&sequential, &batch);
    let mut fixed_tree_timing = json!({ "threads": threads });
    fixed_tree_timing["at_threads"] = timing_json_v1(&fixed_tree, &batch);
    // On one thread the threaded measurement is the single-thread one.
    let sequential_single_ref = sequential_single.as_ref().unwrap_or(&sequential);
    let fixed_tree_single_ref = fixed_tree_single.as_ref().unwrap_or(&fixed_tree);
    sequential_timing["at_one_thread"] = timing_json_v1(sequential_single_ref, &batch);
    fixed_tree_timing["at_one_thread"] = timing_json_v1(fixed_tree_single_ref, &batch);

    Ok(json!({
        "schema": "mtg-kernel-fixed-tree-diagnostic/v1",
        "claim": "engineering measurement of one update's learner step; nothing was published \
                  and no playing-strength claim is made",
        "threads": threads,
        "repeats": options.repeats,
        "command_preparation_workers": batch.preparation_workers,
        "before_state_sha256": batch.before_state_sha256,
        "batch": {
            "episodes": batch.episodes,
            "physical_decisions": groups.len(),
            "rows": rows,
            "chunk_rows": chunk_rows,
            "chunks": chunks,
        },
        "input_read_seconds": batch.input_read_seconds,
        "behavior_replay_seconds": batch.behavior_replay_seconds,
        "update_seconds_definition": "input_read_seconds + behavior_replay_seconds (this \
            invocation's, the same work both ways) + the median learner_step_seconds; checkpoint \
            publication and readback are not performed",
        "sequential": sequential_timing,
        "fixed_tree": fixed_tree_timing,
        "gradient_pass_ratio_fixed_tree_over_sequential": {
            "at_threads": ratio(&fixed_tree, &sequential),
            "at_one_thread": ratio(fixed_tree_single_ref, sequential_single_ref),
        },
        "invariance": {
            "sequential_threads_agree":
                sequential.after_state_sha256 == sequential_single_ref.after_state_sha256 && sequential.result == sequential_single_ref.result && sequential.capture == sequential_single_ref.capture,
            "fixed_tree_threads_agree":
                fixed_tree.after_state_sha256 == fixed_tree_single_ref.after_state_sha256 && fixed_tree.result == fixed_tree_single_ref.result && fixed_tree.capture == fixed_tree_single_ref.capture,
            "repeats_agree": sequential.repeats_agree
                && fixed_tree.repeats_agree
                && sequential_single_ref.repeats_agree
                && fixed_tree_single_ref.repeats_agree,
        },
        "training_math": state.training_math_v1(),
        "rounding_envelope_passed": envelope_passed,
        "logits_and_values_sha256": [hex(&sequential.capture.logits_sha256),hex(&fixed_tree.capture.logits_sha256)],
        "difference": {
            "announcement_raw_gradient": announcement,
            "between": "the sequential order and the fixed tree, both at `threads` threads",
            "relative_definition": "|a - b| / max(|a|, |b|, relative_floor)",
            "relative_floor": floor,
            "gradient": gradient,
            "scorer_bias_gauge": {
                "sequential": gauge(&sequential),
                "fixed_tree": gauge(&fixed_tree),
            },
            "loss": scalar_difference_v1(sequential.result.loss, fixed_tree.result.loss, floor),
            "policy_sum": scalar_difference_v1(
                sequential.result.policy_sum,
                fixed_tree.result.policy_sum,
                floor,
            ),
            "value_sum": scalar_difference_v1(
                sequential.result.value_sum,
                fixed_tree.result.value_sum,
                floor,
            ),
            "parameters_after_step": parameter_difference,
            "first_moments_after_step": section(
                &sequential_after.first_moments,
                &fixed_tree_after.first_moments,
            )?,
            "second_moments_after_step": section(
                &sequential_after.second_moments,
                &fixed_tree_after.second_moments,
            )?,
        },
    }))
}

#[cfg(test)]
mod tests;
#[cfg(feature = "gpu-exact-v1")]
struct ScoreWitnessesV1 {
    rows: Vec<Vec<(Vec<u32>, u32)>>,
    sha256: String,
    label_logit_differences: usize,
    label_value_differences: usize,
}

#[cfg(feature = "gpu-exact-v1")]
trait ArchiveScorerV1 {
    fn score_archived_v1(
        &self,
        generation: FreshLineageGenerationV1,
        view: crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1<'_>,
        math: crate::training_math_v1::TrainingMathV1,
    ) -> Result<crate::native_policy_value_net_v1::NativePolicyValueOutputV1, String>;
}

#[cfg(feature = "gpu-exact-v1")]
impl ArchiveScorerV1 for crate::native_policy_value_net_v1::NativePolicyValueNetV1 {
    fn score_archived_v1(
        &self,
        generation: FreshLineageGenerationV1,
        view: crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1<'_>,
        math: crate::training_math_v1::TrainingMathV1,
    ) -> Result<crate::native_policy_value_net_v1::NativePolicyValueOutputV1, String> {
        let mode = math.forward_activation_v1();
        match generation {
            FreshLineageGenerationV1::V3 => self.forward_feature_transfer_v3_mode(view, mode),
            FreshLineageGenerationV1::V4 => self.forward_feature_transfer_v4_mode(view, mode),
        }
        .map_err(err)
    }
}

#[cfg(feature = "gpu-exact-v1")]
impl ArchiveScorerV1 for crate::native_policy_value_net_v1::NativePolicyValueNetWideV1 {
    fn score_archived_v1(
        &self,
        generation: FreshLineageGenerationV1,
        view: crate::native_policy_value_net_v1::NativeEncodedDecisionViewV1<'_>,
        math: crate::training_math_v1::TrainingMathV1,
    ) -> Result<crate::native_policy_value_net_v1::NativePolicyValueOutputV1, String> {
        let mode = math.forward_activation_v1();
        match generation {
            FreshLineageGenerationV1::V3 => {
                self.forward_feature_transfer_v3_wide_with_activation_v1(view, mode)
            }
            FreshLineageGenerationV1::V4 => {
                self.forward_feature_transfer_v4_wide_with_activation_v1(view, mode)
            }
        }
        .map_err(err)
    }
}

#[cfg(feature = "gpu-exact-v1")]
fn score_witnesses_v1<D: NetDimsV1>(
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    math: crate::training_math_v1::TrainingMathV1,
) -> Result<ScoreWitnessesV1, String>
where
    D::Net: ArchiveScorerV1,
{
    use sha2::{Digest, Sha256};

    let model = state.model_dims_v1();
    let mut witness_hash = Sha256::new();
    witness_hash.update(b"mtg-archived-fixed-scoring-witness/v1");
    witness_hash.update(serde_json::to_vec(&math).map_err(err)?);
    let mut changed_logit_bits = 0usize;
    let mut changed_value_bits = 0usize;
    let mut witnesses = Vec::with_capacity(groups.len());
    for group in groups {
        witness_hash.update((group.substeps.len() as u64).to_le_bytes());
        let mut rows = Vec::with_capacity(group.substeps.len());
        for row in group.substeps {
            let NativePolicyForwardInputV1::Encoded(view) = &row.forward else {
                return Err("archived companion needs original encoded views".into());
            };
            let scored = model.score_archived_v1(generation, **view, math)?;
            ensure(
                scored.logits.len() == row.expected_raw_action_logit_bits.len(),
                "independent scorer changed the archived action shape",
            )?;
            let logits: Vec<_> = scored.logits.iter().map(|logit| logit.to_bits()).collect();
            let value = scored.value.to_bits();
            witness_hash.update((logits.len() as u64).to_le_bytes());
            for (&bits, &archived) in logits.iter().zip(row.expected_raw_action_logit_bits) {
                witness_hash.update(bits.to_le_bytes());
                changed_logit_bits += usize::from(bits != archived);
            }
            witness_hash.update(value.to_le_bytes());
            changed_value_bits += usize::from(value != row.expected_value_bits);
            rows.push((logits, value));
        }
        witnesses.push(rows);
    }
    Ok(ScoreWitnessesV1 {
        rows: witnesses,
        sha256: format!("{:x}", witness_hash.finalize()),
        label_logit_differences: changed_logit_bits,
        label_value_differences: changed_value_bits,
    })
}

#[cfg(feature = "gpu-exact-v1")]
fn bind_witness_rows_v1<'a>(
    groups: &[NativePolicyPhysicalDecisionV1<'a>],
    witnesses: &'a ScoreWitnessesV1,
) -> Vec<Vec<NativePolicySubstepV1<'a>>> {
    groups
        .iter()
        .zip(&witnesses.rows)
        .map(|(group, rows)| {
            group
                .substeps
                .iter()
                .zip(rows)
                .map(|(substep, (logits, value))| NativePolicySubstepV1 {
                    expected_raw_action_logit_bits: logits,
                    expected_value_bits: *value,
                    ..substep.clone()
                })
                .collect()
        })
        .collect()
}

#[cfg(feature = "gpu-exact-v1")]
fn bind_witness_groups_v1<'a>(
    groups: &[NativePolicyPhysicalDecisionV1<'a>],
    rows: &'a [Vec<NativePolicySubstepV1<'a>>],
) -> Vec<NativePolicyPhysicalDecisionV1<'a>> {
    groups
        .iter()
        .zip(rows)
        .map(|(group, substeps)| NativePolicyPhysicalDecisionV1 { substeps, ..*group })
        .collect()
}

/// Bitwise SHA-256 digests of one v2 step (`tensor_differences_v1`'s
/// framing: per tensor, the u64 LE name length, the name, the u64 LE value
/// count, then each value's LE bytes): the raw gradient root with the
/// scorer bias restored from the gauge, the announcement buffer, the
/// parameters and both moments after Adam, and the logits digest. f32
/// `PartialEq` treats +0 and -0 as equal; these do not.
#[cfg(feature = "gpu-exact-v1")]
fn bitwise_digests_v1<D: NetDimsV1>(
    result: &NativePolicyTrainStepResultV1,
    capture: &ArithmeticCaptureV2,
    after: &NativePolicyValueTrainStateDimsV1<D>,
) -> Result<Value, String> {
    use sha2::{Digest, Sha256};
    fn digest<'a>(tensors: impl Iterator<Item = (&'a str, &'a [f32])>) -> String {
        let mut hash = Sha256::new();
        for (name, values) in tensors {
            hash.update((name.len() as u64).to_le_bytes());
            hash.update(name.as_bytes());
            hash.update((values.len() as u64).to_le_bytes());
            for value in values {
                hash.update(value.to_le_bytes());
            }
        }
        format!("{:x}", hash.finalize())
    }
    let mut raw = result.gradients.clone();
    let bias = raw
        .iter_mut()
        .find(|tensor| tensor.name == "scorer.2.bias")
        .ok_or("scorer manifest")?;
    bias.values[0] = result.scorer_bias_gauge.raw_gradient_residual;
    let tensors = after.tensors_dims_v1().map_err(err)?;
    let section = |part: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>]| {
        digest(part.iter().map(|t| (t.name, t.values)))
    };
    Ok(serde_json::json!({
        "raw_gradient": digest(raw.iter().map(|t| (t.name, t.values.as_slice()))),
        "announcement_raw_gradient": capture.announcement.as_ref().map(|buffer| {
            digest(raw.iter().zip(buffer).map(|(t, values)| (t.name, values.as_slice())))
        }),
        "parameters": section(&tensors.parameters),
        "first_moments": section(&tensors.first_moments),
        "second_moments": section(&tensors.second_moments),
        "logits_and_values": hex(&capture.logits_sha256),
        "loss_bits": result.loss.to_bits(),
        "policy_sum_bits": result.policy_sum.to_bits(),
        "value_sum_bits": result.value_sum.to_bits(),
        "gauge_high_precision_residual_bits": result.scorer_bias_gauge.high_precision_residual.to_bits(),
    }))
}

/// Where a v2 arm differs from the first v2 run: the logits digest, the
/// loss scalars, the first differing selected output, the gauge's raw
/// residual, and per tensor the gradient, parameter and moment differences.
#[cfg(feature = "gpu-exact-v1")]
fn describe_v2_difference_v1<D: NetDimsV1>(
    arm: &str,
    reference: (
        &NativePolicyTrainStepResultV1,
        &ArithmeticCaptureV2,
        &NativePolicyValueTrainStateDimsV1<D>,
    ),
    this: (
        &NativePolicyTrainStepResultV1,
        &ArithmeticCaptureV2,
        &NativePolicyValueTrainStateDimsV1<D>,
    ),
    floor: f64,
) -> String {
    let (left, left_capture, left_state) = reference;
    let (right, right_capture, right_state) = this;
    let differing =
        |a: &[crate::native_policy_value_net_v1::NativeNamedParameterV1],
         b: &[crate::native_policy_value_net_v1::NativeNamedParameterV1]| {
            tensor_differences_v1(
                a.iter().map(|t| (t.name, t.values.as_slice())),
                b.iter().map(|t| (t.name, t.values.as_slice())),
                floor,
            )
            .map(|value| value["differing_tensors"].clone())
            .unwrap_or_else(|error| serde_json::json!(error))
        };
    let first_output = left
        .selected_outputs
        .iter()
        .zip(&right.selected_outputs)
        .position(|(a, b)| {
            a.selected_logit.to_bits() != b.selected_logit.to_bits()
                || a.value.to_bits() != b.value.to_bits()
                || a.selected_log_probability.to_bits() != b.selected_log_probability.to_bits()
        });
    let states =
        match (left_state.tensors_dims_v1(), right_state.tensors_dims_v1()) {
            (Ok(a), Ok(b)) => {
                let section = |x: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>],
                           y: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>]| {
                tensor_differences_v1(
                    x.iter().map(|t| (t.name, t.values)),
                    y.iter().map(|t| (t.name, t.values)),
                    floor,
                )
                .map(|value| value["differing_tensors"].clone())
                .unwrap_or_else(|error| serde_json::json!(error))
            };
                serde_json::json!({
                    "parameters": section(&a.parameters, &b.parameters),
                    "first_moments": section(&a.first_moments, &b.first_moments),
                    "second_moments": section(&a.second_moments, &b.second_moments),
                })
            }
            _ => serde_json::json!("state tensors unavailable"),
        };
    format!(
        "CPU and GPU v2 results differ in arm {arm}: {}",
        serde_json::json!({
            "logits_and_values_same": left_capture.logits_sha256 == right_capture.logits_sha256,
            "announcement_same": left_capture.announcement == right_capture.announcement,
            "loss_bits": [left.loss.to_bits(), right.loss.to_bits()],
            "policy_sum_bits": [left.policy_sum.to_bits(), right.policy_sum.to_bits()],
            "value_sum_bits": [left.value_sum.to_bits(), right.value_sum.to_bits()],
            "selected_outputs": [left.selected_outputs.len(), right.selected_outputs.len()],
            "first_differing_selected_output": first_output.map(|i| (left.selected_outputs[i].group_index, left.selected_outputs[i].substep_index)),
            "raw_scorer_bias_bits": [
                left.scorer_bias_gauge.raw_gradient_residual.to_bits(),
                right.scorer_bias_gauge.raw_gradient_residual.to_bits(),
            ],
            "gauge_same": left.scorer_bias_gauge == right.scorer_bias_gauge,
            "gradient_differences": differing(&left.gradients, &right.gradients),
            "state_differences": states,
        })
    )
}

/// 2^-130, a subnormal: the W3 subnormal fixture's scale.
#[cfg(feature = "gpu-exact-v1")]
const SUBNORMAL_SCALE_BITS_V1: u32 = 0x0008_0000;

#[cfg(feature = "gpu-exact-v1")]
fn subnormal_count_v1(values: &[f32]) -> usize {
    values.iter().filter(|value| value.is_subnormal()).count()
}

/// The W3 subnormal fixture (`MTG_ARCHIVED_SUBNORMAL_FIXTURE=1`), the lighter
/// form the lead chose: the predecessor's parameters and both moments of the
/// whole first edge-encoder layer (`edge_encoder.0.*`) multiplied by 2^-130
/// on the host (round to nearest, gradual underflow), and nothing else. Its
/// activations are then subnormal (tanh is the identity there), so the next
/// layer's weight-gradient products and their leaf and tree partial sums are
/// too; the witness lines count subnormal values per digest and arm. (The
/// first form also scaled every third element of every other tensor, which
/// made the CPU arm take a microcode assist on a third of all operands.)
/// Both arms start from the same scaled bits.
#[cfg(feature = "gpu-exact-v1")]
fn apply_subnormal_fixture_v1<D: NetDimsV1>(
    state: &mut NativePolicyValueTrainStateDimsV1<D>,
) -> Result<Value, String> {
    let scale = f32::from_bits(SUBNORMAL_SCALE_BITS_V1);
    let mut snapshot = state.snapshot_dims_v1().map_err(err)?;
    let mut counts = serde_json::Map::new();
    for (label, section) in [
        ("parameters", &mut snapshot.parameters),
        ("first_moments", &mut snapshot.first_moments),
        ("second_moments", &mut snapshot.second_moments),
    ] {
        let mut subnormal = 0usize;
        for tensor in section.iter_mut() {
            if tensor.name == "scorer.2.bias" {
                continue;
            }
            if tensor.name.starts_with("edge_encoder.0.") {
                for value in tensor.values.iter_mut() {
                    *value *= scale;
                }
            }
            subnormal += subnormal_count_v1(&tensor.values);
        }
        counts.insert(label.into(), serde_json::json!(subnormal));
    }
    state.replace_snapshot_dims_v1(&snapshot).map_err(err)?;
    Ok(serde_json::json!({
        "scale_bits": format!("{SUBNORMAL_SCALE_BITS_V1:#010x}"),
        "whole_layer": "edge_encoder.0",
        "form": "light: only edge_encoder.0 (weights, bias and both moments)",
        "predecessor_subnormal_elements": counts,
        "fixture_state_sha256": hex(&state.state_sha256_dims_v1().map_err(err)?),
    }))
}

/// Subnormal elements of one v2 step's raw gradient (per tensor, nonzero
/// counts only) and of the state after Adam.
#[cfg(feature = "gpu-exact-v1")]
fn subnormal_census_v1<D: NetDimsV1>(
    result: &NativePolicyTrainStepResultV1,
    after: &NativePolicyValueTrainStateDimsV1<D>,
) -> Result<Value, String> {
    let mut gradient = serde_json::Map::new();
    for tensor in &result.gradients {
        let count = subnormal_count_v1(&tensor.values);
        if count > 0 {
            gradient.insert(tensor.name.into(), serde_json::json!(count));
        }
    }
    let tensors = after.tensors_dims_v1().map_err(err)?;
    let sum = |part: &[crate::native_policy_value_net_v1::NativeNamedTensorRefV1<'_>]| {
        part.iter()
            .map(|tensor| subnormal_count_v1(tensor.values))
            .sum::<usize>()
    };
    Ok(serde_json::json!({
        "raw_gradient_by_tensor": gradient,
        "parameters": sum(&tensors.parameters),
        "first_moments": sum(&tensors.first_moments),
        "second_moments": sum(&tensors.second_moments),
    }))
}

/// A v2 successor's checkpoint encodings (W3), from the caller that knows
/// the concrete state type.
#[cfg(feature = "gpu-exact-v1")]
pub(super) type SuccessorEncodingsV1<'a, D> =
    &'a dyn Fn(&NativePolicyValueTrainStateDimsV1<D>) -> Result<Value, String>;

/// Per-arm CPU sets (`MTG_ARCHIVED_ARM_CPUS`, for example
/// `cpu_v2_portable=0-1,14-23;gpu_v2_batched=4-5`): each arm's step runs
/// with the calling thread (and so every worker it spawns) on its own set,
/// and the process's own set is restored after the step.
#[cfg(feature = "gpu-exact-v1")]
fn arm_cpu_sets_v1() -> Result<std::collections::BTreeMap<String, Vec<usize>>, String> {
    let mut sets = std::collections::BTreeMap::new();
    let Ok(spec) = std::env::var("MTG_ARCHIVED_ARM_CPUS") else {
        return Ok(sets);
    };
    for part in spec.split(';').filter(|part| !part.is_empty()) {
        let (arm, cpus) = part
            .split_once('=')
            .ok_or("MTG_ARCHIVED_ARM_CPUS entries are ARM=CPUS")?;
        let mut set = Vec::new();
        for token in cpus.split(',') {
            let (first, last) = token.split_once('-').unwrap_or((token, token));
            let (first, last): (usize, usize) =
                (first.parse().map_err(err)?, last.parse().map_err(err)?);
            ensure(first <= last && last < 1024, "CPU range out of order")?;
            set.extend(first..=last);
        }
        ensure(!set.is_empty(), "empty CPU set")?;
        sets.insert(arm.to_owned(), set);
    }
    Ok(sets)
}

#[cfg(all(feature = "gpu-exact-v1", target_os = "linux"))]
fn thread_affinity_v1(set: Option<&[usize]>) -> Result<Vec<usize>, String> {
    extern "C" {
        fn sched_getaffinity(pid: i32, size: usize, mask: *mut u64) -> i32;
        fn sched_setaffinity(pid: i32, size: usize, mask: *const u64) -> i32;
    }
    let mut mask = [0u64; 16];
    if let Some(set) = set {
        for &cpu in set {
            mask[cpu / 64] |= 1u64 << (cpu % 64);
        }
        // SAFETY: a valid 1024-bit mask; pid 0 is the calling thread.
        if unsafe { sched_setaffinity(0, std::mem::size_of_val(&mask), mask.as_ptr()) } != 0 {
            return Err(format!(
                "sched_setaffinity: {}",
                std::io::Error::last_os_error()
            ));
        }
    }
    let mut current = [0u64; 16];
    // SAFETY: as above.
    if unsafe { sched_getaffinity(0, std::mem::size_of_val(&current), current.as_mut_ptr()) } != 0 {
        return Err(format!(
            "sched_getaffinity: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok((0..1024)
        .filter(|cpu| current[cpu / 64] >> (cpu % 64) & 1 == 1)
        .collect())
}

#[cfg(all(feature = "gpu-exact-v1", not(target_os = "linux")))]
fn thread_affinity_v1(set: Option<&[usize]>) -> Result<Vec<usize>, String> {
    match set {
        Some(_) => Err("per-arm CPU sets need Linux".into()),
        None => Ok(Vec::new()),
    }
}

#[cfg(feature = "gpu-exact-v1")]
#[allow(clippy::too_many_arguments)]
fn measure_archived_v1<D: NetDimsV1>(
    options: &FixedTreeDiagnosticOptionsV1,
    state: &NativePolicyValueTrainStateDimsV1<D>,
    generation: FreshLineageGenerationV1,
    groups: &[NativePolicyPhysicalDecisionV1<'_>],
    value_targets: &[f32],
    advantages: &[f32],
    value_coefficient: f32,
    learning_rate: f32,
    batch: PreparedBatchV1,
    threads: usize,
    expected_after: Option<String>,
    encodings: Option<SuccessorEncodingsV1<'_, D>>,
) -> Result<Value, String>
where
    D::Net: ArchiveScorerV1,
{
    use crate::gpu_exact_v1::{archived_timing_v1, arithmetic_v2_receipt};
    use crate::training_math_v1::TrainingMathV1;
    use sha2::{Digest, Sha256};

    ensure(
        matches!(batch.episodes, 120 | 480 | 960 | 1920),
        "unexpected archived learner batch",
    )?;
    ensure(
        state.training_math_dims_v1() == TrainingMathV1::PlatformLibm,
        "archived predecessor must replay platform math",
    )?;
    let mut portable = state.clone();
    portable.set_training_math_dims_v1(TrainingMathV1::PortableV1);
    let before = hex(&portable.state_sha256_dims_v1().map_err(err)?);
    ensure(
        before == batch.before_state_sha256,
        "portable learner clone changed the predecessor bits",
    )?;
    // W3 subnormal fixture: both v2 arms start from the scaled predecessor,
    // and its scorer witnesses come from the scaled parameters.
    let subnormal = std::env::var_os("MTG_ARCHIVED_SUBNORMAL_FIXTURE").is_some();
    let mut fixture_platform = None;
    let subnormal_fixture = if subnormal {
        ensure(
            expected_after.is_none(),
            "the subnormal fixture is not an archived update's successor",
        )?;
        let mut platform = state.clone();
        let report = apply_subnormal_fixture_v1(&mut platform)?;
        portable = platform.clone();
        portable.set_training_math_dims_v1(TrainingMathV1::PortableV1);
        fixture_platform = Some(platform);
        report
    } else {
        Value::Null
    };
    // The behavior replay above used the original archive. Portable math has
    // its own scorer witnesses, generated by the independent inference
    // forward on the same encoded views and the same parameter bits.
    let witness_start = std::time::Instant::now();
    let witnesses = score_witnesses_v1(
        fixture_platform.as_ref().unwrap_or(state),
        generation,
        groups,
        TrainingMathV1::PortableV1,
    )?;
    let portable_rows = bind_witness_rows_v1(groups, &witnesses);
    let portable_groups = bind_witness_groups_v1(groups, &portable_rows);
    let witness_seconds = witness_start.elapsed().as_secs_f64();
    let mut targets_hash = Sha256::new();
    targets_hash.update(b"mtg-archived-b120-fixed-v1-targets/v1");
    for values in [value_targets, advantages] {
        targets_hash.update((values.len() as u64).to_le_bytes());
        for value in values {
            targets_hash.update(value.to_bits().to_le_bytes());
        }
    }
    // The arms, in the mirrored order per repeat (forward, then reversed).
    // The default is the three arms of the original bracket.
    let arm_names: Vec<String> = std::env::var("MTG_ARCHIVED_ARMS")
        .unwrap_or_else(|_| "cpu_v1_sequential,cpu_v2_portable,gpu_v2_portable".into())
        .split(',')
        .map(str::to_owned)
        .collect();
    let known = [
        "cpu_v1_sequential",
        "cpu_v2_portable",
        "gpu_v2_portable",
        "gpu_v2_batched",
    ];
    ensure(
        !arm_names.is_empty()
            && arm_names.iter().all(|arm| known.contains(&arm.as_str()))
            && arm_names
                .iter()
                .enumerate()
                .all(|(i, arm)| !arm_names[..i].contains(arm)),
        "MTG_ARCHIVED_ARMS lists distinct arms among cpu_v1_sequential, cpu_v2_portable, gpu_v2_portable, gpu_v2_batched",
    )?;
    let arms: Vec<usize> = arm_names
        .iter()
        .map(|arm| known.iter().position(|k| k == arm).expect("checked"))
        .collect();
    ensure(
        !arms.contains(&2) || arithmetic_v2_receipt().is_some(),
        "gpu_v2_portable needs --gpu-arithmetic-v2",
    )?;
    ensure(
        !subnormal || !arms.contains(&0),
        "the subnormal fixture compares v2 arms only",
    )?;
    ensure(
        !arms.contains(&3) || crate::gpu_exact_v1::batched_v2_receipt().is_some(),
        "gpu_v2_batched needs --gpu-batched-v2",
    )?;
    // The batched learner must refuse the split objective before any device
    // work (M0 ruling): proved on these inputs before any timed arm runs.
    let split_refusal = if arms.contains(&3) {
        portable.batched_split_refusal_probe_v1(
            generation,
            &portable_groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
        )?
    } else {
        Value::Null
    };
    let order: Vec<usize> = arms.iter().chain(arms.iter().rev()).copied().collect();
    let labels = known;
    let mut samples = Vec::new();
    let mut v1_reference = expected_after.clone();
    let mut v2_reference = None;
    let mut v2_digests: Option<Value> = None;
    // Qualification witnesses (every leaf and tree node, per layer) of the
    // first CPU v2 run and the first batched GPU run, when asked for.
    let witness_dir = std::env::var_os("MTG_ARCHIVED_WITNESS_DIR").map(std::path::PathBuf::from);
    let mut witnessed = [false; 4];
    let arm_cpus = arm_cpu_sets_v1()?;
    let process_cpus = thread_affinity_v1(None)?;
    ensure(
        arm_cpus.keys().all(|arm| arm_names.contains(arm))
            && arm_cpus
                .values()
                .flatten()
                .all(|cpu| process_cpus.contains(cpu)),
        "MTG_ARCHIVED_ARM_CPUS names an absent arm or a CPU outside the process's set",
    )?;
    // One full warm-up of each arm before the mirrored timing order.
    let warmups = arms.len();
    for (turn, arm) in arms
        .iter()
        .copied()
        .chain(order.repeat(options.repeats))
        .enumerate()
    {
        let warmup = turn < warmups;
        // First bracket measures whole-step wall with device tracing off.
        // A second bracket reports phase samples for the same inputs.
        let trace = !warmup && (turn - warmups) / order.len() % 2 == 1;
        let input = if arm == 0 { state } else { &portable };
        let mode = match arm {
            0 => ModeV1::Sequential,
            3 => ModeV1::BatchedGpu,
            _ => ModeV1::FixedTree,
        };
        let run_step = || {
            step_v1(
                mode,
                threads,
                input,
                generation,
                if arm == 0 { groups } else { &portable_groups },
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
            )
        };
        let witness_this = witness_dir.is_some() && (arm == 1 || arm == 3) && !witnessed[arm];
        if witness_this {
            if arm == 1 {
                crate::native_policy_train_step_v1::fixed_tree_witness_v1::install_v1();
            } else {
                crate::gpu_exact_v1::batched_v2::arm_witness()?;
            }
        }
        let pinned = arm_cpus.get(labels[arm]);
        let step_cpus = match pinned {
            Some(set) => thread_affinity_v1(Some(set))?,
            None => process_cpus.clone(),
        };
        let (stepped, device_phases) = if arm >= 2 {
            archived_timing_v1::run(trace, run_step)?
        } else {
            (run_step(), Value::Null)
        };
        if pinned.is_some() {
            thread_affinity_v1(Some(&process_cpus))?;
        }
        if witness_this {
            let lines = if arm == 1 {
                crate::native_policy_train_step_v1::fixed_tree_witness_v1::take_v1()
            } else {
                crate::gpu_exact_v1::batched_v2::take_witness()
            }
            .unwrap_or_default();
            let path = witness_dir
                .as_ref()
                .expect("witness directory")
                .join(format!("{}.jsonl", labels[arm]));
            let mut text = lines.join("\n");
            text.push('\n');
            std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
            witnessed[arm] = true;
        }
        let (result, after, seconds, capture) = stepped?;
        let verify = std::time::Instant::now();
        let sha = hex(&after.state_sha256_dims_v1().map_err(err)?);
        let mut digests = if arm == 0 {
            Value::Null
        } else {
            bitwise_digests_v1(&result, &capture, &after)?
        };
        // Part of the digests, so every v2 arm and repeat must agree on them.
        if arm != 0 {
            if subnormal {
                digests["subnormal_census"] = subnormal_census_v1(&result, &after)?;
            }
            if let Some(encode) = encodings {
                digests["checkpoint_encodings"] = encode(&after)?;
            }
        }
        if arm == 0 {
            if let Some(expected) = &v1_reference {
                ensure(&sha == expected, "CPU v1 successor differs from reference")?;
            } else {
                v1_reference = Some(sha.clone());
            }
        } else if let Some((expected_sha, expected_result, expected_capture, expected_state)) =
            &v2_reference
        {
            let same = &sha == expected_sha
                && &result == expected_result
                && &capture == expected_capture
                && v2_digests.as_ref() == Some(&digests);
            if !same {
                return Err(describe_v2_difference_v1(
                    labels[arm],
                    (expected_result, expected_capture, expected_state),
                    (&result, &capture, &after),
                    options.relative_floor,
                ));
            }
        } else {
            v2_reference = Some((sha.clone(), result, capture, after));
            v2_digests = Some(digests.clone());
        }
        let verified = verify.elapsed().as_secs_f64();
        if !warmup {
            samples.push(serde_json::json!({
                "arm": labels[arm],
                "instrumented": trace,
                "after_state_sha256": sha,
                "bitwise_digests": digests,
                "learner_wall_s": seconds.step,
                "setup_validation_s": seconds.setup_validation,
                "forward_loss_inclusive_s": seconds.forward_loss,
                "backward_gauge_inclusive_s": seconds.backward_gauge,
                "adam_inclusive_s": seconds.adam_math,
                "finalization_s": seconds.finalization,
                "full_state_hash_and_comparison_s": verified,
                "step_cpus": step_cpus,
                "device_phases": device_phases,
                "batched_spans": if arm == 3 {
                    crate::gpu_exact_v1::batched_v2::last_spans()
                } else {
                    Value::Null
                },
            }));
        }
    }
    let cuda = arithmetic_v2_receipt();
    ensure(
        !arms.contains(&2)
            || cuda
                .as_ref()
                .is_some_and(|cuda| cuda["adam_updates"].as_u64().is_some_and(|n| n > 0)),
        "GPU performed no updates",
    )?;
    let batched = crate::gpu_exact_v1::batched_v2_receipt();
    ensure(
        !arms.contains(&3)
            || batched
                .as_ref()
                .is_some_and(|b| b["updates"].as_u64().is_some_and(|n| n > 0)),
        "batched GPU performed no updates",
    )?;
    Ok(serde_json::json!({
        "schema": "mtg-kernel-archived-b120-learner-timing/v1",
        "episodes": batch.episodes,
        "hidden_width": D::HIDDEN,
        "before_state_sha256": batch.before_state_sha256,
        "v1_expected_after_state_sha256": expected_after,
        "v1_reference_after_state_sha256": v1_reference,
        "scope": "timing on fixed archived inputs with v2 witnesses, not a v2 lineage",
        "portable_witness": {
            "sha256": witnesses.sha256,
            "seconds_outside_learner": witness_seconds,
            "substeps": witnesses.rows.iter().map(Vec::len).sum::<usize>(),
            "logit_bits_differing_from_v1": witnesses.label_logit_differences,
            "value_bits_differing_from_v1": witnesses.label_value_differences,
        },
        "fixed_v1_targets_sha256": format!("{:x}", targets_hash.finalize()),
        "input_read_s": batch.input_read_seconds,
        "behavior_replay_s": batch.behavior_replay_seconds,
        "threads": threads,
        "cpu_gpu_v2_same_bits": true,
        "arms": arm_names,
        "v2_bitwise_digests": v2_digests,
        "batched_split_refusal": split_refusal,
        "subnormal_fixture": subnormal_fixture,
        "cuda": cuda,
        "batched": batched,
        "samples": samples,
    }))
}
