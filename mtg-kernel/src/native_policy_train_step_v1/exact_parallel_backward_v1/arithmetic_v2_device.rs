//! CUDA phase B of the fixed-tree reference. Phase A uses the recorded CPU
//! tape, including its activation, ragged masks and objective coefficients.
//! Pack eight leaves at a time to bound scratch independently of batch size.

use super::*;
use cudarc::driver::{
    CudaContext, CudaFunction, CudaSlice, CudaStream, LaunchConfig, PushKernelArg,
};
use cudarc::nvrtc::{compile_ptx_with_opts, CompileOptions};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

const LEAF: usize = super::super::FIXED_TREE_CHUNK_ROWS_V1;
const PANEL: usize = 8 * LEAF;
static DEVICE: OnceLock<Mutex<Device>> = OnceLock::new();

pub(crate) fn installed() -> bool {
    DEVICE.get().is_some()
}

pub fn install(ordinal: usize) -> Result<(), String> {
    let context = CudaContext::new(ordinal).map_err(err)?;
    context.set_blocking_synchronize().map_err(err)?;
    let stream = context.default_stream();
    let ptx = compile_ptx_with_opts(
        include_str!("arithmetic_v2.cu"),
        CompileOptions {
            options: vec!["--fmad=false".into(), "--ftz=false".into()],
            ..Default::default()
        },
    )
    .map_err(err)?;
    let module = context.load_module(ptx).map_err(err)?;
    let device = Device {
        leaves: module.load_function("linear_leaves").map_err(err)?,
        merge: module.load_function("merge_leaves").map_err(err)?,
        stream,
        inputs: None,
        deltas: None,
        partial: None,
    };
    DEVICE
        .set(Mutex::new(device))
        .map_err(|_| "an arithmetic v2 device is already installed".into())
}

fn err(error: impl std::fmt::Debug) -> String {
    format!("arithmetic v2 CUDA: {error:?}")
}

struct Device {
    stream: Arc<CudaStream>,
    leaves: CudaFunction,
    merge: CudaFunction,
    inputs: Option<CudaSlice<f32>>,
    deltas: Option<CudaSlice<f32>>,
    partial: Option<CudaSlice<f32>>,
}

fn buffer<'a>(
    stream: &Arc<CudaStream>,
    slot: &'a mut Option<CudaSlice<f32>>,
    len: usize,
) -> Result<&'a mut CudaSlice<f32>, String> {
    if slot.as_ref().is_none_or(|b| b.len() < len) {
        *slot = Some(stream.alloc_zeros(len.max(1)).map_err(err)?);
    }
    Ok(slot.as_mut().expect("allocated"))
}

impl Device {
    fn linear(
        &mut self,
        weight: usize,
        input_dim: usize,
        output_dim: usize,
        terms: &[SubstepTermsV1<'_>],
    ) -> Result<Vec<f32>, String> {
        let mut x = Vec::new();
        let mut dy = Vec::new();
        let mut starts = vec![0u32];
        let mut bias_rows = Vec::new();
        for leaf in terms.chunks(LEAF) {
            for step in leaf {
                for linear in step.linears.iter().filter(|l| l.weight_index == weight) {
                    let first = bias_rows.len();
                    let end = first.checked_add(linear.rows).ok_or("row overflow")?;
                    let end = u32::try_from(end).map_err(err)?;
                    let rows = first as u32..end;
                    if weight == SCORER_SECOND_WEIGHT {
                        bias_rows.extend(rows.rev());
                    } else {
                        bias_rows.extend(rows);
                    }
                    x.extend_from_slice(linear.input);
                    dy.extend_from_slice(&step.d_outputs[linear.d_output.clone()]);
                }
            }
            starts.push(bias_rows.len() as u32);
        }
        let size = (input_dim + 1) * output_dim;
        if bias_rows.is_empty() {
            return Ok(vec![0.0; size]);
        }
        let count = (starts.len() - 1) as u32;
        let stream = &self.stream;
        let inputs = buffer(stream, &mut self.inputs, x.len())?;
        stream
            .memcpy_htod(&x, &mut inputs.slice_mut(..x.len()))
            .map_err(err)?;
        let deltas = buffer(stream, &mut self.deltas, dy.len())?;
        stream
            .memcpy_htod(&dy, &mut deltas.slice_mut(..dy.len()))
            .map_err(err)?;
        let starts = stream.clone_htod(&starts).map_err(err)?;
        let bias_rows = stream.clone_htod(&bias_rows).map_err(err)?;
        let partial = buffer(stream, &mut self.partial, size * count as usize)?;
        let k = u32::try_from(input_dim).map_err(err)?;
        let n = u32::try_from(output_dim).map_err(err)?;
        let size = u32::try_from(size).map_err(err)?;
        let launch = LaunchConfig {
            grid_dim: (size.div_ceil(256), count, 1),
            block_dim: (256, 1, 1),
            shared_mem_bytes: 0,
        };
        // Each leaf owns size elements. starts and bias_rows index packed rows.
        unsafe {
            stream
                .launch_builder(&self.leaves)
                .arg(&*inputs)
                .arg(&*deltas)
                .arg(&starts)
                .arg(&bias_rows)
                .arg(&k)
                .arg(&n)
                .arg(&mut *partial)
                .launch(launch)
        }
        .map_err(err)?;
        // Each column has one writer for the entire pairwise tree.
        unsafe {
            stream
                .launch_builder(&self.merge)
                .arg(&size)
                .arg(&count)
                .arg(&mut *partial)
                .launch(LaunchConfig::for_num_elems(size))
        }
        .map_err(err)?;
        stream
            .clone_dtoh(&partial.slice(..size as usize))
            .map_err(err)
    }
}

type Tensors = Vec<Vec<f32>>;

fn add(left: &mut Tensors, right: &Tensors) {
    for (a, b) in left.iter_mut().zip(right) {
        for (a, b) in a.iter_mut().zip(b) {
            *a += *b;
        }
    }
}

// Only touched embedding rows contribute. Preserve leaf and object order,
// including the position of an entirely absent row in the pairwise tree.
fn embeddings<D: NetDimsV1>(terms: &[SubstepTermsV1<'_>], size: usize) -> Vec<f32> {
    let width = D::CARD_EMBEDDING;
    let count = terms.len().div_ceil(LEAF);
    let mut touched = BTreeMap::new();
    for (i, step) in terms.iter().enumerate() {
        for (&token, row) in step
            .card_tokens
            .iter()
            .zip(step.d_card_embeddings.chunks_exact(width))
        {
            let sums = touched
                .entry(token)
                .or_insert_with(|| vec![0.0; width * count]);
            let start = (i / LEAF) * width;
            for (sum, value) in sums[start..start + width].iter_mut().zip(row) {
                *sum += *value;
            }
        }
    }
    let mut result = vec![0.0; size];
    for (token, mut sums) in touched {
        let mut stride = 1;
        while stride < count {
            for l in (0..count - stride).step_by(2 * stride) {
                for j in 0..width {
                    sums[l * width + j] += sums[(l + stride) * width + j];
                }
            }
            stride *= 2;
        }
        result[token * width..(token + 1) * width].copy_from_slice(&sums[..width]);
    }
    result
}

#[allow(clippy::too_many_arguments)]
pub(in crate::native_policy_train_step_v1) fn backward<D: NetDimsV1>(
    parameters: &[NativeNamedParameterV1],
    groups: &[GroupTapeV1<'_>],
    part: BackwardPartV1<'_>,
    group_count: f32,
    value_coefficient: f32,
    workers: usize,
    math: TrainingMathV1,
    mxcsr: ThreadMxcsrCheckV1,
) -> BackwardResultV1 {
    let mut device = DEVICE
        .get()
        .expect("installed")
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let mut visits = Vec::new();
    let mut gauge = ScorerBiasGaugeAccumulatorV1::for_math_v1(math);
    for (g, group) in groups
        .iter()
        .enumerate()
        .rev()
        .filter(|(g, _)| part.visits_v1(*g))
    {
        for (s, selected) in group.tapes.iter().enumerate().rev() {
            let joint = part.d_joint_log_probability_v1(g, group, s, group_count);
            gauge.observe(
                selected.tape.logits_v1(),
                selected.selected_action_index,
                joint,
            )?;
            visits.push(VisitV1 {
                index: visits.len(),
                selected,
                d_joint_log_probability: joint,
                d_value: if s == 0 {
                    part.d_value_v1(group, value_coefficient, group_count)
                } else {
                    0.0
                },
            });
        }
    }
    let mut levels: Vec<Option<Tensors>> = Vec::new();
    for panel in visits.chunks(PANEL) {
        let mut terms = Vec::with_capacity(panel.len());
        terms.resize_with(panel.len(), SubstepTermsV1::default);
        for outcome in record_block_dims_v1::<D>(
            parameters,
            panel,
            &mut terms,
            workers.max(1),
            ControlsV1::current_v1(),
            math,
            mxcsr,
        )? {
            match outcome {
                PhaseAOutcomeV1::Completed(result) => result?,
                PhaseAOutcomeV1::Panicked(payload) => resume_unwind(payload),
            }
        }
        let mut node = vec![embeddings::<D>(&terms, parameters[0].values.len())];
        for weight in (1..parameters.len()).step_by(2) {
            let bias_len = parameters[weight + 1].values.len();
            let weight_len = parameters[weight].values.len();
            let mut values = device
                .linear(weight, weight_len / bias_len, bias_len, &terms)
                .map_err(|message| NativePolicyTrainErrorV1::GpuExactBackend { message })?;
            let bias = values.split_off(weight_len);
            node.push(values);
            node.push(bias);
        }
        let mut level = 0;
        while level < levels.len() {
            let Some(mut left) = levels[level].take() else {
                break;
            };
            add(&mut left, &node);
            node = left;
            level += 1;
        }
        if level == levels.len() {
            levels.push(None);
        }
        levels[level] = Some(node);
    }
    let result = levels
        .into_iter()
        .flatten()
        .reduce(|right, mut left| {
            add(&mut left, &right);
            left
        })
        .unwrap_or_else(|| {
            parameters
                .iter()
                .map(|p| vec![0.0; p.values.len()])
                .collect()
        });
    Ok((result, gauge))
}
