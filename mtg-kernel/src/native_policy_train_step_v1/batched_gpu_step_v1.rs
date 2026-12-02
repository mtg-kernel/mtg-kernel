//! The batched strict arithmetic-v2 learner step (E4 M0, scratch): the
//! plain GAE update under the fixed tree and portable math, with the whole
//! learner on one device (`gpu_exact_v1::batched_v2`): forward with its
//! tape, backward, the fixed tree, the card-embedding tree and Adam. The
//! loss, the scorer-bias gauge, Adam's scalars, validation and the commit
//! stay on the host, computed by the CPU v2 step's own functions.
//!
//! Every result bit is the CPU v2 step's
//! (`train_step_gae_feature_transfer_fixed_tree_dims_v1`): the loss
//! scalars, the selected outputs, the gauge record, the gradient snapshot,
//! the logits digest, the announcement buffer and the committed state.
//!
//! **Failures.** Device flags (non-finite pre-activations, per substep), the
//! expected-bits check, input validation and every host check localize a
//! failure; the step then reruns on the CPU v2 path, on a clone of the
//! untouched state with the step's one-step settings, and returns that
//! path's error, so the error and its precedence are the CPU's. If the CPU
//! path succeeds where this one failed, the step fails with a backend error
//! naming the disagreement. A device error fails the step directly.

use super::pregame_announcement_step_v1::{gradient_l2_v1, PregameAnnouncementStepRecordV1};
use super::*;
use crate::expanded_deck_training_v1::london_keep_offset_v1::{
    mulligan_rows_v1, offset_logits_v1, OffsetVectorV1,
};
use crate::expanded_deck_training_v1::priority_pass_offset_v1::{
    pass_offset_logits_v1, validate_pass_offset_v1, PassOffsetMarksV1,
};
use crate::gpu_exact_v1::archived_timing_v1 as timing;
use crate::gpu_exact_v1::batched_v2::{self, ChunkLossV2, NetShapeV2, PassEndV2};
use crate::native_policy_value_net_v1::{
    ACTION_FEATURE_DIM_V1, ACTION_REF_FEATURE_DIM_V1, CARD_VOCAB_SIZE_V1, EDGE_FEATURE_DIM_V1,
    OBJECT_FEATURE_DIM_V1, OBJECT_GROUP_COUNT_V1, STATE_DIM_V1,
};
use sha2::{Digest, Sha256};

/// The batched learner's typed refusal of the split objective
/// (`pregame_announcement_step_scale`), raised before any device work.
pub(crate) const BATCHED_GPU_V2_REFUSES_SPLIT_V1: &str =
    "pregame-announcement-step-refused-by-batched-gpu-v2";

/// Which terms one pass differentiates (`BackwardPartV1`'s three cases).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PassKindV2 {
    All,
    Rest,
    Announcement,
}

/// Why the step did not finish on the device.
enum FailureV2 {
    /// Resolve on the CPU v2 path for the canonical error.
    Resolve(String),
    /// A device or driver error.
    Backend(String),
}

fn resolve(reason: impl Into<String>) -> FailureV2 {
    FailureV2::Resolve(reason.into())
}

fn failed(error: impl std::fmt::Debug) -> FailureV2 {
    FailureV2::Resolve(format!("{error:?}"))
}

/// The step's one-step settings, kept to rerun it on the CPU v2 path.
#[derive(Clone)]
struct SettingsV2 {
    london: Option<OffsetVectorV1>,
    priority: Option<PassOffsetMarksV1>,
    scale: Option<f32>,
}

/// One row of a pass: a substep in the visiting order.
#[derive(Clone, Copy)]
struct RowV2 {
    group: u32,
    substep: u32,
    /// The substep's position in forward (batch) order.
    flat: u32,
}

/// Every substep's forward outputs, in forward order.
struct ForwardStoreV2 {
    logit_base: Vec<usize>,
    logits: Vec<f32>,
    values: Vec<f32>,
    selected_log_probability: Vec<f32>,
}

/// What the host loss reads for one pass.
struct LossInputsV2<'a> {
    kind: PassKindV2,
    rows: &'a [RowV2],
    groups: &'a [NativePolicyPhysicalDecisionV1<'a>],
    views: &'a [&'a NativeEncodedDecisionViewV1<'a>],
    value_targets: &'a [f32],
    advantages: &'a [f32],
    marks: &'a [bool],
    group_count: f32,
    value_coefficient: f32,
    math: TrainingMathV1,
    london: Option<&'a OffsetVectorV1>,
    priority: Option<&'a PassOffsetMarksV1>,
}

/// What the host loss accumulates over one pass.
struct LossStateV2 {
    gauge: ScorerBiasGaugeAccumulatorV1,
    store: Option<ForwardStoreV2>,
    failure: Option<String>,
    grad_output: Vec<f32>,
}

/// One chunk's host loss, row by row in visiting order: the expected-bits
/// check, the offsets, the log-softmax, the pass's two loss-root
/// coefficients, the gauge observation and Torch's LogSoftmaxBackward,
/// each exactly as the CPU v2 step computes it. Returns false (and records
/// why) at the first failure.
fn host_loss_v2(
    inputs: &LossInputsV2<'_>,
    state: &mut LossStateV2,
    chunk: ChunkLossV2<'_>,
) -> bool {
    let ChunkLossV2 {
        first_row,
        action_offsets,
        logits: chunk_logits,
        values,
        nonfinite,
        d_logits,
        d_values,
        device,
    } = chunk;
    for (i, &value) in values.iter().enumerate() {
        let row = inputs.rows[first_row + i];
        let (g, s, q) = (row.group as usize, row.substep as usize, row.flat as usize);
        let substep = &inputs.groups[g].substeps[s];
        let (a0, a1) = (action_offsets[i] as usize, action_offsets[i + 1] as usize);
        let logits = &chunk_logits[a0..a1];
        let mut fail = |reason: String| {
            state.failure = Some(reason);
            false
        };
        // Device loss placement: a row the device finished needs only the
        // expected-bits check, the stored outputs and the gauge here.
        if let Some(device) = device.as_ref() {
            if device.status[i] == 0 && device.d_logits.is_none() {
                if logits.len() != substep.expected_raw_action_logit_bits.len()
                    || logits
                        .iter()
                        .zip(substep.expected_raw_action_logit_bits)
                        .any(|(logit, &bits)| logit.to_bits() != bits)
                    || value.to_bits() != substep.expected_value_bits
                {
                    return fail(format!(
                        "device forward differs from the expected bits at group {g} substep {s}"
                    ));
                }
                let selected = substep.selected_action_index;
                if let Some(store) = state.store.as_mut() {
                    let base = store.logit_base[q];
                    store.logits[base..base + logits.len()].copy_from_slice(logits);
                    store.values[q] = value;
                    store.selected_log_probability[q] = device.selected_log_probability[i];
                }
                let d_joint_log_probability = match inputs.kind {
                    PassKindV2::Rest if inputs.marks[g] => 0.0,
                    _ => -inputs.advantages[g] / inputs.group_count,
                };
                if let Err(error) = state
                    .gauge
                    .observe(logits, selected, d_joint_log_probability)
                {
                    return fail(format!("{error:?}"));
                }
                continue;
            }
        }
        if nonfinite[i] != 0 {
            return fail(format!("non-finite forward value at group {g} substep {s}"));
        }
        if logits.len() != substep.expected_raw_action_logit_bits.len()
            || logits
                .iter()
                .zip(substep.expected_raw_action_logit_bits)
                .any(|(logit, &bits)| logit.to_bits() != bits)
            || value.to_bits() != substep.expected_value_bits
        {
            return fail(format!(
                "device forward differs from the expected bits at group {g} substep {s}"
            ));
        }
        let selected = substep.selected_action_index;
        if selected >= logits.len() {
            return fail(format!(
                "selected action out of range at group {g} substep {s}"
            ));
        }
        // The London keep offset, then the priority pass offset (gae_v1.rs).
        let view = inputs.views[q];
        let offset = match inputs.london {
            Some(offset) => {
                match offset_logits_v1(logits, view.state, view.action_features, offset) {
                    Ok(offset) => offset,
                    Err(error) => return fail(error),
                }
            }
            None => None,
        };
        let pass_row = inputs
            .priority
            .and_then(|marks| marks.rows.get(q).copied().flatten());
        let offset = match (pass_row, inputs.priority) {
            (Some(pass_row), Some(marks)) => {
                match pass_offset_logits_v1(
                    offset.as_deref().unwrap_or(logits),
                    pass_row,
                    marks.offset,
                ) {
                    Ok(offset) => Some(offset),
                    Err(error) => return fail(error),
                }
            }
            _ => offset,
        };
        let (selected_log_probability, log_probabilities) = match selected_log_softmax_math_v1(
            offset.as_deref().unwrap_or(logits),
            selected,
            inputs.math,
        ) {
            Ok(result) => result,
            Err(error) => return fail(format!("{error:?}")),
        };
        if let Some(store) = state.store.as_mut() {
            let base = store.logit_base[q];
            store.logits[base..base + logits.len()].copy_from_slice(logits);
            store.values[q] = value;
            store.selected_log_probability[q] = selected_log_probability;
        }
        // BackwardPartV1's coefficients (no W5 mask under arithmetic v2).
        let d_joint_log_probability = match inputs.kind {
            PassKindV2::Rest if inputs.marks[g] => 0.0,
            _ => -inputs.advantages[g] / inputs.group_count,
        };
        let d_value = if s == 0 {
            match inputs.kind {
                PassKindV2::Announcement => 0.0,
                PassKindV2::All | PassKindV2::Rest => {
                    (inputs.value_coefficient / inputs.group_count)
                        * (2.0 * (value - inputs.value_targets[g]))
                }
            }
        } else {
            0.0
        };
        if let Err(error) = state
            .gauge
            .observe(logits, selected, d_joint_log_probability)
        {
            return fail(format!("{error:?}"));
        }
        // Torch LogSoftmaxBackward (`prepare_reverse_logits_v1`).
        let grad_output = &mut state.grad_output;
        grad_output.clear();
        grad_output.resize(log_probabilities.len(), 0.0);
        grad_output[selected] = d_joint_log_probability;
        let grad_output_sum = grad_output
            .iter()
            .copied()
            .fold(0.0f32, |sum, value| sum + value);
        for (a, (gradient, log_probability)) in
            grad_output.iter().zip(&log_probabilities).enumerate()
        {
            d_logits[a0 + a] =
                *gradient - inputs.math.exp_f32_v1(*log_probability) * grad_output_sum;
        }
        d_values[i] = d_value;
        // Device loss qualification: the device's gradients and selected
        // log-probability must be the host's, bit for bit.
        if let Some(device) = device.as_ref() {
            let same = device.status[i] == 0
                && device.selected_log_probability[i].to_bits()
                    == selected_log_probability.to_bits()
                && device
                    .d_values
                    .is_some_and(|dv| dv[i].to_bits() == d_value.to_bits())
                && device.d_logits.is_some_and(|dl| {
                    dl[a0..a1]
                        .iter()
                        .zip(&d_logits[a0..a1])
                        .all(|(x, y)| x.to_bits() == y.to_bits())
                });
            if !same {
                return fail(format!(
                    "device loss differs from the host loss at group {g} substep {s}"
                ));
            }
        }
    }
    true
}

impl<D: NetDimsV1> NativePolicyValueTrainStateDimsV1<D> {
    /// The arithmetic-v2 update step as the update executors run it: on the
    /// resident batched device when one is installed
    /// (`--gpu-batched-v2-resident`, E4 M1), otherwise the CPU v2 step. Both
    /// give the same bits; the choice is execution only.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn train_step_gae_feature_transfer_arithmetic_v2_routed_dims_v1(
        &mut self,
        generation: crate::sideboard_play_policy_v1::FreshLineageGenerationV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        workers: usize,
        recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        if batched_v2::resident_installed() {
            self.train_step_gae_feature_transfer_batched_gpu_dims_v1(
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
                workers,
                recorder,
            )
        } else {
            self.train_step_gae_feature_transfer_fixed_tree_dims_v1(
                generation,
                groups,
                value_targets,
                advantages,
                value_coefficient,
                learning_rate,
                workers,
                recorder,
            )
        }
    }

    /// The one-step settings this state carries into its next step: the
    /// London keep offset, the priority pass offset and its marked rows, and
    /// the pregame announcement step scale (scratch diagnostics).
    pub(crate) fn one_step_settings_v1(&self) -> serde_json::Value {
        serde_json::json!({
            "london_keep_offset": self.london_keep_offset.as_ref().map(|offset| format!("{offset:?}")),
            "priority_pass_offset_bits": self.priority_pass_offset.as_ref().map(|marks| marks.offset.to_bits()),
            "priority_pass_marked_rows": self.priority_pass_offset.as_ref().map(|marks| {
                marks.rows.iter().filter(|row| row.is_some()).count()
            }),
            "pregame_announcement_step_scale": self.pregame_announcement_step_scale,
        })
    }

    /// Proves the split-objective refusal on this step's inputs: a clone
    /// with the announcement step scale set must fail with the typed refusal,
    /// leave the device's counters unchanged (no device work) and leave the
    /// state's digest unchanged. Returns the evidence.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn batched_split_refusal_probe_v1(
        &self,
        generation: crate::sideboard_play_policy_v1::FreshLineageGenerationV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
    ) -> Result<serde_json::Value, String> {
        let counters = |receipt: Option<serde_json::Value>| {
            receipt.map(|r| {
                [
                    "updates",
                    "passes",
                    "chunks",
                    "state_uploads",
                    "host_to_device_bytes",
                ]
                .map(|key| r[key].clone())
            })
        };
        let before_state = self.state_sha256_dims_v1().map_err(|e| format!("{e:?}"))?;
        let before = counters(batched_v2::receipt());
        let mut probe = self.clone();
        *probe.pregame_announcement_step_scale_mut_dims_v1() = Some(0.5);
        let outcome = probe.train_step_gae_feature_transfer_batched_gpu_dims_v1(
            generation,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            1,
            &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
        );
        let after = counters(batched_v2::receipt());
        let after_state = probe.state_sha256_dims_v1().map_err(|e| format!("{e:?}"))?;
        match outcome {
            Err(NativePolicyTrainErrorV1::PregameAnnouncementStep { code })
                if code == BATCHED_GPU_V2_REFUSES_SPLIT_V1 => {}
            Err(other) => {
                return Err(format!(
                    "batched v2 refused the split objective with {other:?}"
                ))
            }
            Ok(_) => return Err("batched v2 ran a split-objective step".into()),
        }
        if before != after || before_state != after_state {
            return Err("the split-objective refusal touched the device or the state".into());
        }
        Ok(serde_json::json!({
            "scale": 0.5,
            "error": format!("PregameAnnouncementStep {{ code: {BATCHED_GPU_V2_REFUSES_SPLIT_V1:?} }}"),
            "device_counters_unchanged": true,
            "state_unchanged": true,
        }))
    }

    /// The plain GAE update of either fresh-lineage generation under the
    /// fixed tree and portable math, on the installed batched device (see
    /// the module documentation). The same bits as
    /// `train_step_gae_feature_transfer_fixed_tree_dims_v1`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn train_step_gae_feature_transfer_batched_gpu_dims_v1(
        &mut self,
        generation: crate::sideboard_play_policy_v1::FreshLineageGenerationV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        workers: usize,
        recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, NativePolicyTrainErrorV1> {
        // Taken before anything can return, exactly as the CPU step takes them.
        let settings = SettingsV2 {
            london: self.london_keep_offset_mut_dims_v1().take(),
            priority: self.priority_pass_offset_mut_dims_v1().take(),
            scale: self.pregame_announcement_step_scale_mut_dims_v1().take(),
        };
        *self.pregame_announcement_step_record_mut_dims_v1() = None;
        // M0 ruling: split-objective parity is deferred to the v2
        // qualification, so the batched learner fails closed on any step that
        // carries the announcement step scale, before any device work. The
        // split path below stays implemented but unreachable.
        if settings.scale.is_some() {
            return Err(NativePolicyTrainErrorV1::PregameAnnouncementStep {
                code: BATCHED_GPU_V2_REFUSES_SPLIT_V1,
            });
        }
        let outcome = self.batched_step_v1(
            generation,
            groups,
            value_targets,
            advantages,
            value_coefficient,
            learning_rate,
            &settings,
            recorder,
        );
        match outcome {
            Ok(result) => Ok(result),
            Err(FailureV2::Backend(message)) => {
                // Resident mode (E4 M1): a device error drops the resident
                // copy and the candidate and rebuilds the device before its
                // next use; the update fails and is not retried here.
                if batched_v2::resident_installed() {
                    batched_v2::invalidate_v1(&format!("device error: {message}"), true);
                }
                Err(NativePolicyTrainErrorV1::GpuExactBackend { message })
            }
            Err(FailureV2::Resolve(reason)) => {
                if batched_v2::resident_installed() {
                    batched_v2::invalidate_v1(&format!("failed validation: {reason}"), false);
                }
                let _ = batched_v2::with_device(|device| device.note_cpu_resolution());
                // The state is untouched: the device step commits last.
                let mut probe = self.clone();
                *probe.london_keep_offset_mut_dims_v1() = settings.london;
                *probe.priority_pass_offset_mut_dims_v1() = settings.priority;
                *probe.pregame_announcement_step_scale_mut_dims_v1() = settings.scale;
                let cpu = timing::without_device_v1(|| {
                    probe.train_step_gae_feature_transfer_fixed_tree_dims_v1(
                        generation,
                        groups,
                        value_targets,
                        advantages,
                        value_coefficient,
                        learning_rate,
                        workers,
                        &mut NativeTrainingPhaseRecorderV1::disabled_v1(),
                    )
                });
                Err(match cpu {
                    Err(error) => error,
                    Ok(_) => NativePolicyTrainErrorV1::GpuExactBackend {
                        message: format!(
                            "batched arithmetic v2 failed where the CPU v2 step succeeds: {reason}"
                        ),
                    },
                })
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn batched_step_v1(
        &mut self,
        generation: crate::sideboard_play_policy_v1::FreshLineageGenerationV1,
        groups: &[NativePolicyPhysicalDecisionV1<'_>],
        value_targets: &[f32],
        advantages: &[f32],
        value_coefficient: f32,
        learning_rate: f32,
        settings: &SettingsV2,
        recorder: &mut NativeTrainingPhaseRecorderV1<'_>,
    ) -> Result<NativePolicyTrainStepResultV1, FailureV2> {
        let setup_timer = recorder.start_v1(NativeTrainingPhaseV1::SetupValidation);
        let config = match generation {
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V3 => {
                self.model.feature_transfer_config_v3()
            }
            crate::sideboard_play_policy_v1::FreshLineageGenerationV1::V4 => {
                self.model.feature_transfer_config_v4()
            }
        };
        let math = self.training_math;
        // What the batched kernels run; everything else goes to the CPU path.
        if math != TrainingMathV1::PortableV1 {
            return Err(resolve("the batched learner runs portable math only"));
        }
        if self.no_state_digest_columns.is_some() {
            return Err(resolve(
                "the batched learner refuses the no-state-digest contract",
            ));
        }
        if crate::gpu_exact_v1::learner_installed_v1() {
            return Err(resolve("an exact GPU learner is installed"));
        }
        if settings.scale.is_some() && !is_net8_dims_v1::<D>() {
            return Err(resolve("the announcement step scale is net-8 only"));
        }
        if config.hidden_dim != D::HIDDEN
            || config.card_embedding_dim != D::CARD_EMBEDDING
            || config.card_vocab_size != CARD_VOCAB_SIZE_V1
            || config.state_dim != STATE_DIM_V1
            || config.object_feature_dim != OBJECT_FEATURE_DIM_V1
            || config.edge_feature_dim != EDGE_FEATURE_DIM_V1
            || config.action_feature_dim != ACTION_FEATURE_DIM_V1
            || config.object_group_count != OBJECT_GROUP_COUNT_V1
            || config.action_ref_feature_dim != ACTION_REF_FEATURE_DIM_V1
        {
            return Err(resolve("model configuration outside the batched kernels"));
        }
        if !batched_v2::installed() {
            return Err(FailureV2::Backend(
                "no batched arithmetic v2 device installed".into(),
            ));
        }
        // The CPU v2 step's setup validation, in its order.
        let mxcsr = ThreadMxcsrCheckV1::VerifyArithmeticV2;
        mxcsr.verify_v1().map_err(failed)?;
        super::gae_v1::validate_gae_inputs_v1(groups, value_targets, advantages).map_err(failed)?;
        if !value_coefficient.is_finite() || value_coefficient <= 0.0 {
            return Err(resolve("invalid value coefficient"));
        }
        if !learning_rate.is_finite() || learning_rate <= 0.0 {
            return Err(resolve("invalid learning rate"));
        }
        let parameters = self.model.parameter_snapshot_v1();
        validate_parameter_manifest_dims_v1::<D>(&parameters).map_err(failed)?;
        if parameters.len() != PARAMETER_TENSOR_COUNT {
            return Err(resolve("the batched learner runs the 33-tensor nets only"));
        }
        validate_optimizer_state_dims_v1::<D>(
            &parameters,
            &self.first_moments,
            &self.second_moments,
        )
        .map_err(failed)?;
        validate_canonical_gauge_state(
            &parameters,
            &self.first_moments,
            &self.second_moments,
            self.scorer_bias_anchor_bits,
        )
        .map_err(failed)?;
        // Forward order: each substep's view and its logits' position.
        let mut views: Vec<&NativeEncodedDecisionViewV1<'_>> = Vec::new();
        let mut group_base = Vec::with_capacity(groups.len());
        let mut logit_base = Vec::new();
        let mut logit_count = 0usize;
        for group in groups {
            group_base.push(views.len());
            for substep in group.substeps {
                let NativePolicyForwardInputV1::Encoded(view) = &substep.forward else {
                    return Err(resolve("the batched learner reads encoded inputs only"));
                };
                logit_base.push(logit_count);
                logit_count += view.action_features.len() / ACTION_FEATURE_DIM_V1;
                views.push(&**view);
            }
        }
        if let Some(marks) = &settings.priority {
            if marks.rows.len() != views.len() || validate_pass_offset_v1(marks.offset).is_err() {
                return Err(resolve("priority pass offset marks differ from the batch"));
            }
        }
        let group_count = exact_group_count_f32(groups.len()).map_err(failed)?;
        // Announcement rows: a pregame decision with a mulligan row, read
        // from the group's first substep (gae_v1.rs).
        let marks: Vec<bool> = match settings.scale {
            Some(_) => groups
                .iter()
                .enumerate()
                .map(|(g, _)| {
                    let first = views[group_base[g]];
                    mulligan_rows_v1(
                        first.state,
                        first.action_features,
                        first.action_features.len() / ACTION_FEATURE_DIM_V1,
                    )
                    .map(|rows| !rows.is_empty())
                })
                .collect::<Result<_, _>>()
                .map_err(resolve)?,
            None => vec![false; groups.len()],
        };
        let split = settings.scale.is_some() && marks.iter().any(|mark| *mark);
        let rows_of = |announcement: bool| -> Vec<RowV2> {
            let mut rows = Vec::new();
            for (g, group) in groups.iter().enumerate().rev() {
                if announcement && !marks[g] {
                    continue;
                }
                for s in (0..group.substeps.len()).rev() {
                    rows.push(RowV2 {
                        group: g as u32,
                        substep: s as u32,
                        flat: (group_base[g] + s) as u32,
                    });
                }
            }
            rows
        };
        let main_rows = rows_of(false);
        let announcement_rows = if split { rows_of(true) } else { Vec::new() };
        let net = NetShapeV2::new(D::HIDDEN, D::CARD_EMBEDDING);
        if net.total != D::PARAMETER_COUNT
            || net.manifest_lens()
                != parameters
                    .iter()
                    .map(|p| p.values.len())
                    .collect::<Vec<_>>()
        {
            return Err(FailureV2::Backend(
                "batched layout differs from the parameter manifest".into(),
            ));
        }
        recorder.finish_v1(setup_timer);

        // ---- the passes: forward, host loss, backward, trees -------------
        let forward_timer = recorder.start_v1(NativeTrainingPhaseV1::ForwardLoss);
        let parameter_slices: Vec<&[f32]> =
            parameters.iter().map(|p| p.values.as_slice()).collect();
        let first_slices: Vec<&[f32]> = self.first_moments.iter().map(Vec::as_slice).collect();
        let second_slices: Vec<&[f32]> = self.second_moments.iter().map(Vec::as_slice).collect();
        let mut logit_base_all = logit_base;
        logit_base_all.push(logit_count);
        let main_kind = if split {
            PassKindV2::Rest
        } else {
            PassKindV2::All
        };
        let mut main_state = LossStateV2 {
            gauge: ScorerBiasGaugeAccumulatorV1::for_math_v1(math),
            store: Some(ForwardStoreV2 {
                logit_base: logit_base_all,
                logits: vec![0.0; logit_count],
                values: vec![0.0; views.len()],
                selected_log_probability: vec![0.0; views.len()],
            }),
            failure: None,
            grad_output: Vec::new(),
        };
        let mut announcement_state = LossStateV2 {
            gauge: ScorerBiasGaugeAccumulatorV1::for_math_v1(math),
            store: None,
            failure: None,
            grad_output: Vec::new(),
        };
        let main_views: Vec<&NativeEncodedDecisionViewV1<'_>> = main_rows
            .iter()
            .map(|row| views[row.flat as usize])
            .collect();
        let announcement_views: Vec<&NativeEncodedDecisionViewV1<'_>> = announcement_rows
            .iter()
            .map(|row| views[row.flat as usize])
            .collect();
        let anchor_bits = self.scorer_bias_anchor_bits;
        // Loss placement (E4 M1, resident mode only): the device loss, unless
        // the step carries a logit offset, which stays on the host.
        let placement = if batched_v2::resident_installed() {
            batched_v2::loss_placement_v1().map_err(FailureV2::Backend)?
        } else {
            batched_v2::LossPlacementV2::Host
        };
        let device_inputs = match placement {
            batched_v2::LossPlacementV2::Host => None,
            _ if settings.london.is_some() || settings.priority.is_some() => None,
            placement => Some(batched_v2::DeviceLossInputsV2 {
                selected: main_rows
                    .iter()
                    .map(|row| {
                        groups[row.group as usize].substeps[row.substep as usize]
                            .selected_action_index as i32
                    })
                    .collect(),
                d_joint: main_rows
                    .iter()
                    .map(|row| match main_kind {
                        PassKindV2::Rest if marks[row.group as usize] => 0.0,
                        _ => -advantages[row.group as usize] / group_count,
                    })
                    .collect(),
                target: main_rows
                    .iter()
                    .map(|row| value_targets[row.group as usize])
                    .collect(),
                value_row: main_rows
                    .iter()
                    .map(|row| u32::from(row.substep == 0))
                    .collect(),
                value_coefficient,
                group_count,
                qualify: placement == batched_v2::LossPlacementV2::DeviceQualify,
            }),
        };
        let passes = batched_v2::with_device(|device| -> Result<(), FailureV2> {
            device
                .ensure_state(&net, &parameter_slices, &first_slices, &second_slices)
                .map_err(FailureV2::Backend)?;
            // Every pass's buffers at once: no later pass may reallocate the
            // buffer an earlier pass's root lives in.
            device
                .reserve(
                    &net,
                    &[main_views.as_slice(), announcement_views.as_slice()],
                )
                .map_err(FailureV2::Backend)?;
            let main_inputs = LossInputsV2 {
                kind: main_kind,
                rows: &main_rows,
                groups,
                views: &views,
                value_targets,
                advantages,
                marks: &marks,
                group_count,
                value_coefficient,
                math,
                london: settings.london.as_ref(),
                priority: settings.priority.as_ref(),
            };
            // The announcement pass first, as the CPU step runs it: its root
            // moves to the announcement buffer, and the main pass's root then
            // stays where Adam reads it.
            if split {
                let announcement_inputs = LossInputsV2 {
                    kind: PassKindV2::Announcement,
                    rows: &announcement_rows,
                    ..main_inputs
                };
                let end = device
                    .run_pass(
                        &net,
                        &config,
                        &announcement_views,
                        true,
                        &mut |chunk| {
                            host_loss_v2(&announcement_inputs, &mut announcement_state, chunk)
                        },
                        None,
                    )
                    .map_err(FailureV2::Backend)?;
                if end == PassEndV2::Stopped {
                    return Err(resolve(
                        announcement_state
                            .failure
                            .take()
                            .unwrap_or_else(|| "input validation".into()),
                    ));
                }
            }
            let end = device
                .run_pass(
                    &net,
                    &config,
                    &main_views,
                    false,
                    &mut |chunk| host_loss_v2(&main_inputs, &mut main_state, chunk),
                    device_inputs.as_ref(),
                )
                .map_err(FailureV2::Backend)?;
            if end == PassEndV2::Stopped {
                return Err(resolve(
                    main_state
                        .failure
                        .take()
                        .unwrap_or_else(|| "input validation".into()),
                ));
            }
            Ok(())
        })
        .map_err(FailureV2::Backend)?;
        passes?;
        recorder.finish_v1(forward_timer);

        // ---- loss scalars, selected outputs and the logits digest ---------
        let backward_timer = recorder.start_v1(NativeTrainingPhaseV1::BackwardGauge);
        let store = main_state
            .store
            .take()
            .expect("the main pass keeps the forward store");
        let mut selected_outputs = Vec::with_capacity(views.len());
        let mut physical_terms = Vec::with_capacity(groups.len());
        let mut policy_sum = 0.0f32;
        let mut value_sum = 0.0f32;
        for (g, group) in groups.iter().enumerate() {
            let substep_count =
                physical_substep_count_u32_v1(g, group.substeps.len()).map_err(failed)?;
            let mut joint_log_probability: Option<f32> = None;
            for (s, substep) in group.substeps.iter().enumerate() {
                let q = group_base[g] + s;
                let log_probability = store.selected_log_probability[q];
                joint_log_probability = Some(match joint_log_probability {
                    None => log_probability,
                    Some(active) => active + log_probability,
                });
                selected_outputs.push(NativeSelectedOutputV1 {
                    group_index: g,
                    substep_index: s,
                    selected_action_index: substep.selected_action_index,
                    selected_logit: store.logits
                        [store.logit_base[q] + substep.selected_action_index],
                    value: store.values[q],
                    selected_log_probability: log_probability,
                });
            }
            let joint_log_probability = joint_log_probability.expect("nonempty group checked");
            let value = store.values[group_base[g]];
            let policy_term = -joint_log_probability * advantages[g];
            let value_error = value - value_targets[g];
            let value_term = value_error * value_error;
            policy_sum += policy_term;
            value_sum += value_term;
            physical_terms.push(NativePhysicalLossTermV1 {
                joint_log_probability,
                value,
                terminal_return: group.terminal_return,
                substep_count,
            });
        }
        let loss = (policy_sum + value_coefficient * value_sum) / group_count;
        finite_scalar("gae_loss", 0, policy_sum).map_err(failed)?;
        finite_scalar("gae_loss", 1, value_sum).map_err(failed)?;
        finite_scalar("gae_loss", 2, loss).map_err(failed)?;
        if let Some(capture) = recorder.arithmetic_capture.as_mut() {
            let mut hash = Sha256::new();
            for (g, group) in groups.iter().enumerate() {
                hash.update((group.substeps.len() as u64).to_le_bytes());
                for s in 0..group.substeps.len() {
                    let q = group_base[g] + s;
                    let logits = &store.logits[store.logit_base[q]..store.logit_base[q + 1]];
                    hash.update((logits.len() as u64).to_le_bytes());
                    for logit in logits {
                        hash.update(logit.to_bits().to_le_bytes());
                    }
                    hash.update(store.values[q].to_bits().to_le_bytes());
                }
            }
            capture.logits_sha256 = hash.finalize().into();
        }

        // ---- Adam on the device, the candidate and the roots downloaded ---
        let next_step = self
            .adam_step
            .checked_add(1)
            .ok_or_else(|| resolve("adam step overflow"))?;
        let (step_size, correction2_sqrt) =
            adam_scalars_v1(next_step, learning_rate, math).map_err(failed)?;
        let mut download = batched_v2::with_device(|device| {
            device.adam_and_download(
                &net,
                if split { settings.scale } else { None },
                ADAM_BETA1_V1,
                ADAM_BETA2_V1,
                ADAM_EPSILON_V1,
                step_size,
                correction2_sqrt,
                anchor_bits,
            )
        })
        .map_err(FailureV2::Backend)?
        .map_err(FailureV2::Backend)?;
        // Fault case (test builds): a candidate that fails host validation.
        if batched_v2::fault_v1("validation") {
            download.candidate[0] = f32::NAN;
        }
        // The announcement buffer, then the rest (the CPU step's order).
        let scorer_bias_before = parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        let announcement_step = match &download.announcement_root {
            Some(root) => {
                let mut announcement = net.to_manifest(root);
                validate_finite_nested("gae_announcement_gradient", &announcement)
                    .map_err(failed)?;
                let gauge = std::mem::take(&mut announcement_state.gauge);
                gauge
                    .finish(announcement[SCORER_SECOND_BIAS][0], scorer_bias_before)
                    .map_err(failed)?;
                if let Some(capture) = recorder.arithmetic_capture.as_mut() {
                    capture.announcement = Some(announcement.clone());
                }
                announcement[SCORER_SECOND_BIAS][0] = 0.0;
                Some((settings.scale.expect("split has a scale"), announcement))
            }
            None => None,
        };
        let mut gradients = net.to_manifest(&download.rest_root);
        validate_finite_nested("gae_gradient", &gradients).map_err(failed)?;
        let gauge = std::mem::take(&mut main_state.gauge);
        let mut scorer_bias_gauge = gauge
            .finish(gradients[SCORER_SECOND_BIAS][0], scorer_bias_before)
            .map_err(failed)?;
        gradients[SCORER_SECOND_BIAS][0] = 0.0;
        recorder.finish_v1(backward_timer);

        let adam_timer = recorder.start_v1(NativeTrainingPhaseV1::AdamMath);
        let n = net.total;
        let candidate = &download.candidate;
        // Adam's own checks: every updated element finite, v not negative
        // (an element Adam skipped keeps the validated predecessor bits).
        if candidate[..2 * n].iter().any(|value| !value.is_finite())
            || candidate[2 * n..]
                .iter()
                .any(|value| !value.is_finite() || *value < 0.0)
        {
            return Err(resolve("non-finite or negative Adam state"));
        }
        let next_values = net.to_manifest(&candidate[..n]);
        let mut next_first_moments = net.to_manifest(&candidate[n..2 * n]);
        let mut next_second_moments = net.to_manifest(&candidate[2 * n..]);
        let mut next_parameters = named_state_snapshot(&parameters, &next_values);
        next_parameters[SCORER_SECOND_BIAS].values[0] =
            f32::from_bits(self.scorer_bias_anchor_bits);
        next_first_moments[SCORER_SECOND_BIAS][0] = 0.0;
        next_second_moments[SCORER_SECOND_BIAS][0] = 0.0;
        scorer_bias_gauge.parameter_after_bits =
            next_parameters[SCORER_SECOND_BIAS].values[0].to_bits();
        recorder.finish_v1(adam_timer);

        let finalization_timer = recorder.start_v1(NativeTrainingPhaseV1::FinalizationCloning);
        let mut candidate_model = self.model.clone();
        candidate_model
            .replace_parameter_snapshot_v1(&next_parameters)
            .map_err(failed)?;
        validate_optimizer_state_dims_v1::<D>(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
        )
        .map_err(failed)?;
        validate_canonical_gauge_state(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
            self.scorer_bias_anchor_bits,
        )
        .map_err(failed)?;
        self.check_no_state_digest_candidate_dims_v1(
            &next_parameters,
            &next_first_moments,
            &next_second_moments,
        )
        .map_err(failed)?;
        let gradient_snapshot = named_state_snapshot(&parameters, &gradients);
        *self.pregame_announcement_step_record_mut_dims_v1() =
            settings.scale.map(|scale| PregameAnnouncementStepRecordV1 {
                scale,
                routed_groups: match &announcement_step {
                    Some(_) => marks.iter().filter(|mark| **mark).count(),
                    None => 0,
                },
                announcement_gradient_l2: announcement_step
                    .as_ref()
                    .map_or(0.0, |(_, announcement)| gradient_l2_v1(announcement)),
                rest_gradient_l2: gradient_l2_v1(&gradients),
            });
        self.commit_step_dims_v1(
            candidate_model,
            next_step,
            next_first_moments,
            next_second_moments,
        );
        recorder.finish_v1(finalization_timer);
        Ok(NativePolicyTrainStepResultV1 {
            policy_sum,
            value_sum,
            loss,
            adam_step: next_step,
            selected_outputs,
            physical_terms,
            gradients: gradient_snapshot,
            scorer_bias_gauge,
        })
    }
}
