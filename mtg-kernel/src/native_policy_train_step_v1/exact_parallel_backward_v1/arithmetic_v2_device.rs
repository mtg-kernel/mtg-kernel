//! CUDA phase B of the fixed-tree reference. Phase A uses the recorded CPU
//! tape, including its activation, ragged masks and objective coefficients.
//! Pack eight leaves at a time to bound scratch independently of batch size.

use super::*;
use crate::gpu_exact_v1::{
    net8_learner::{device_gradients, LearnerBuffersV1, LearnerSubstepV1, LearnerWeights},
    ExactDeviceV1,
};
use cudarc::driver::{
    CudaContext, CudaFunction, CudaSlice, CudaStream, LaunchConfig, PushKernelArg,
};
use cudarc::nvrtc::{compile_ptx_with_opts, CompileOptions};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use crate::gpu_exact_v1::archived_timing_v1 as timing;
use timing::Phase;

const LEAF: usize = super::super::FIXED_TREE_CHUNK_ROWS_V1;
const PANEL: usize = 8 * LEAF;
static DEVICE: OnceLock<Mutex<Device>> = OnceLock::new();

pub(crate) fn installed() -> bool {
    DEVICE.get().is_some()
        && ((std::env::var_os("MTG_ARCHIVED_LEARNER_AFTER_SHA").is_none()
            && std::env::var_os("MTG_ARCHIVED_POOL_PLAN").is_none())
            || timing::enabled())
}

pub fn install(ordinal: usize) -> Result<(), String> {
    let context = CudaContext::new(ordinal).map_err(err)?;
    context.set_blocking_synchronize().map_err(err)?;
    let stream = context.default_stream();
    let uuid = context.uuid().map_err(err)?.bytes.map(|byte| byte as u8);
    if let Some(expected) = std::env::var_os("MTG_ARCHIVED_LEARNER_DEVICE_UUID") {
        ensure_uuid_v1(&uuid, &expected)?;
    }
    eprintln!("ARITHMETIC_V2_CUDA_UUID {}", cuda_uuid_v1(&uuid));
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
        adam: module.load_function("update_adam").map_err(err)?,
        name: context.name().map_err(err)?,
        ordinal,
        updates: 0,
        restored_states: 0,
        uploaded: 0,
        downloaded: 0,
        state: None,
        network: None,
        transpose: module.load_function("transpose_weight").map_err(err)?,
        add_nodes: module.load_function("add_nodes").map_err(err)?,
        stream,
        inputs: None,
        deltas: None,
        partial: None,
    };
    DEVICE
        .set(Mutex::new(device))
        .map_err(|_| "an arithmetic v2 device is already installed".into())
}

fn cuda_uuid_v1(uuid: &[u8; 16]) -> String {
    let hex: String = uuid.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "GPU-{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn ensure_uuid_v1(uuid: &[u8; 16], expected: &std::ffi::OsStr) -> Result<(), String> {
    if expected == std::ffi::OsStr::new(&cuda_uuid_v1(uuid)) {
        Ok(())
    } else {
        Err(format!(
            "archived learner CUDA context has unexpected UUID {}",
            cuda_uuid_v1(uuid)
        ))
    }
}

fn err(error: impl std::fmt::Debug) -> String {
    format!("arithmetic v2 CUDA: {error:?}")
}

struct Network {
    width: usize,
    device: ExactDeviceV1,
    buffers: LearnerBuffersV1,
    model: Option<([u8; 32], NativePolicyValueModelConfigV1, LearnerWeights)>,
}

struct Device {
    network: Option<Network>,
    transpose: CudaFunction,
    add_nodes: CudaFunction,
    adam: CudaFunction,
    name: String,
    ordinal: usize,
    updates: u64,
    restored_states: u64,
    uploaded: u64,
    downloaded: u64,
    state: Option<([u8; 32], CudaSlice<f32>)>,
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
        self.uploaded += 4 * (x.len() + dy.len() + starts.len() + bias_rows.len()) as u64;
        self.downloaded += 4 * size as u64;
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

/// The production portable arithmetic. A leaf uploads only the valid rows
/// and keeps its tape, reverse deltas and full gradient on the device. We
/// hold at most one complete node per tree level and download only its root.
#[allow(clippy::too_many_arguments)]
pub(in crate::native_policy_train_step_v1) fn portable_backward(
    parameters: &[NativeNamedParameterV1],
    physical: &[NativePolicyPhysicalDecisionV1<'_>],
    tapes: &[GroupTapeV1<'_>],
    part: BackwardPartV1<'_>,
    count: f32,
    value_coefficient: f32,
    config: NativePolicyValueModelConfigV1,
) -> BackwardResultV1 {
    let pack = timing::host(Phase::HostPack);
    let math = TrainingMathV1::PortableV1;
    let mut gauge = ScorerBiasGaugeAccumulatorV1::for_math_v1(math);
    let mut deltas = Vec::new();
    let mut visits = Vec::new();
    let mut workspace = ReverseWorkspaceV1::default();
    for (g, group) in tapes
        .iter()
        .enumerate()
        .rev()
        .filter(|(g, _)| part.visits_v1(*g))
    {
        for (s, selected) in group.tapes.iter().enumerate().rev() {
            let joint = part.d_joint_log_probability_v1(g, group, s, count);
            gauge.observe(
                selected.tape.logits_v1(),
                selected.selected_action_index,
                joint,
            )?;
            prepare_reverse_logits_v1(selected, joint, &mut workspace, math);
            deltas.push(workspace.d_logits.clone());
            let view = match &physical[g].substeps[s].forward {
                NativePolicyForwardInputV1::Encoded(view) => **view,
                NativePolicyForwardInputV1::Packed { encoded, .. } => **encoded,
            };
            let value = if s == 0 {
                part.d_value_v1(group, value_coefficient, count)
            } else {
                0.0
            };
            visits.push((view, selected, value));
        }
    }
    if visits.is_empty() {
        return Ok((
            parameters
                .iter()
                .map(|p| vec![0.0; p.values.len()])
                .collect(),
            gauge,
        ));
    }
    let substeps: Vec<_> = visits
        .into_iter()
        .zip(&deltas)
        .map(|((view, s, d_value), d_logits)| LearnerSubstepV1 {
            view,
            logits: s.tape.logits_v1(),
            value: s.tape.value_v1(),
            d_logits,
            d_value,
        })
        .collect();
    let tensors: Vec<_> = parameters.iter().map(|p| p.values.as_slice()).collect();
    drop(pack);
    let mut d = DEVICE
        .get()
        .expect("installed")
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let failed = |message| NativePolicyTrainErrorV1::GpuExactBackend { message };
    let ordinal = d.ordinal;
    if d.network
        .as_ref()
        .is_none_or(|n| n.width != config.hidden_dim)
    {
        d.network = Some(Network {
            width: config.hidden_dim,
            device: ExactDeviceV1::open_portable(ordinal, config.hidden_dim).map_err(failed)?,
            buffers: Default::default(),
            model: None,
        });
    }
    let inject = {
        #[cfg(feature = "gpu-exact-fault-injection-v1")]
        {
            crate::gpu_exact_v1::fault_trigger_v1("learner") == Some(d.updates + 1)
        }
        #[cfg(not(feature = "gpu-exact-fault-injection-v1"))]
        {
            false
        }
    };
    let Device {
        network,
        add_nodes,
        uploaded,
        downloaded,
        ..
    } = &mut *d;
    let net = network.as_mut().expect("initialized");
    if inject {
        #[cfg(feature = "gpu-exact-fault-injection-v1")]
        net.device.inject_fault_v1();
        return Err(failed("injected arithmetic_v2 learner device fault".into()));
    }
    let key = state_key(tensors.iter().copied());
    if net
        .model
        .as_ref()
        .is_none_or(|(k, c, _)| *k != key || *c != config)
    {
        let weights = LearnerWeights::upload(&net.device, config, &tensors).map_err(failed)?;
        *uploaded += 8 * tensors.iter().map(|t| t.len() as u64).sum::<u64>()
            + 8 * (tensors.len() + 16) as u64;
        net.model = Some((key, config, weights));
    }
    let (_, _, model) = net.model.as_ref().expect("installed");
    let mut levels: Vec<Option<CudaSlice<f32>>> = Vec::new();
    let stream = &net.device.stream;
    let join = |mut left: CudaSlice<f32>,
                right: &CudaSlice<f32>|
     -> Result<CudaSlice<f32>, NativePolicyTrainErrorV1> {
        let n =
            u32::try_from(left.len()).map_err(|_| NativePolicyTrainErrorV1::ParameterManifest)?;
        // SAFETY: every node has the same validated flat parameter layout.
        timing::on_stream(stream, Phase::Backward, || unsafe {
            stream
                .launch_builder(add_nodes)
                .arg(&mut left)
                .arg(right)
                .arg(&n)
                .launch(LaunchConfig::for_num_elems(n))
        })
        .map_err(|e| failed(err(e)))?;
        Ok(left)
    };
    for leaf in substeps.chunks(LEAF) {
        let mut node =
            device_gradients(&net.device, &mut net.buffers, config, &tensors, model, leaf)
                .map_err(failed)?;
        let mut level = 0;
        while level < levels.len() {
            let Some(left) = levels[level].take() else {
                break;
            };
            node = join(left, &node)?;
            level += 1;
        }
        if level == levels.len() {
            levels.push(None);
        }
        levels[level] = Some(node);
    }
    let mut nodes = levels.into_iter().flatten();
    let first = nodes.next().expect("nonempty batch");
    let root = nodes.try_fold(first, |right, left| join(left, &right))?;
    *downloaded += 4 * root.len() as u64;
    let values = timing::on_stream(stream, Phase::Download, || stream.clone_dtoh(&root))
        .map_err(|e| failed(err(e)))?;
    let mut at = 0;
    let gradients = tensors
        .iter()
        .map(|t| {
            let start = at;
            at += t.len();
            values[start..at].to_vec()
        })
        .collect();
    Ok((gradients, gauge))
}

pub(crate) fn receipt() -> Option<serde_json::Value> {
    use sha2::{Digest, Sha256};
    let d = DEVICE.get()?.lock().unwrap_or_else(PoisonError::into_inner);
    Some(serde_json::json!({
        "arithmetic": "arithmetic_v2", "ordinal": d.ordinal, "device": d.name,
        "cuda_source_sha256": format!("{:x}",Sha256::digest(include_bytes!("arithmetic_v2.cu"))),
        "network_program_sha256": d.network.as_ref().map(|n| &n.device.identity.program_sha256),
        "network_hidden_width": d.network.as_ref().map(|n| n.width),
        "adam_updates": d.updates, "state_uploads": d.restored_states,
        "host_to_device_bytes": d.uploaded+d.network.as_ref().map_or(0,|n|n.buffers.uploaded),
        "device_to_host_bytes": d.downloaded+d.network.as_ref().map_or(0,|n|n.buffers.downloaded),
    }))
}

// The key covers precisely the three device arrays. Scalar optimizer controls
// and gradient inputs are supplied anew on every call.
fn state_key<'a>(rows: impl Iterator<Item = &'a [f32]>) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    for row in rows {
        hash.update((row.len() as u64).to_le_bytes());
        // SAFETY: f32 has no padding. This key is process-local.
        let bytes = unsafe {
            std::slice::from_raw_parts(row.as_ptr().cast::<u8>(), std::mem::size_of_val(row))
        };
        hash.update(bytes);
    }
    hash.finalize().into()
}

#[allow(clippy::too_many_arguments)]
pub(in crate::native_policy_train_step_v1) fn update(
    parameters: &[NativeNamedParameterV1],
    rest: &[Vec<f32>],
    announcement: Option<&(f32, Vec<Vec<f32>>)>,
    first: &[Vec<f32>],
    second: &[Vec<f32>],
    step: u64,
    learning_rate: f32,
    math: TrainingMathV1,
    anchor: u32,
) -> Result<AdamUpdateV1, NativePolicyTrainErrorV1> {
    let (step_size, correction) = adam_scalars_v1(step, learning_rate, math)?;
    let rows = || {
        parameters
            .iter()
            .map(|p| p.values.as_slice())
            .chain(first.iter().chain(second).map(Vec::as_slice))
    };
    let key = state_key(rows());
    let mut d = DEVICE
        .get()
        .expect("installed")
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let failure = |e| NativePolicyTrainErrorV1::GpuExactBackend { message: err(e) };
    let stream = d.stream.clone();
    let mut state = match d.state.take() {
        Some((resident_key, values)) if resident_key == key => values,
        _ => {
            let packed: Vec<_> = {
                let _pack = timing::host(Phase::HostPack);
                rows().flatten().copied().collect()
            };
            d.restored_states += 1;
            d.uploaded += 4 * packed.len() as u64;
            timing::on_stream(&stream, Phase::Upload, || stream.clone_htod(&packed))
                .map_err(failure)?
        }
    };
    let pack = timing::host(Phase::HostPack);
    let rest: Vec<_> = rest.iter().flatten().copied().collect();
    let n = u32::try_from(rest.len()).map_err(|_| NativePolicyTrainErrorV1::ParameterManifest)?;
    let bias = parameters[..SCORER_SECOND_BIAS]
        .iter()
        .map(|p| p.values.len() as u32)
        .sum::<u32>();
    let other = announcement.map(|(_, a)| a.iter().flatten().copied().collect::<Vec<_>>());
    drop(pack);
    let (rest, other) = timing::on_stream(&stream, Phase::Upload, || {
        Ok::<_, cudarc::driver::DriverError>((
            stream.clone_htod(&rest)?,
            other.map(|a| stream.clone_htod(&a)).transpose()?,
        ))
    })
    .map_err(failure)?;
    let split = u32::from(other.is_some());
    let scale = announcement.map_or(0.0, |(s, _)| *s);
    // SAFETY: each item owns the same index in three validated equally sized sections.
    timing::on_stream(&stream, Phase::Adam, || unsafe {
        stream
            .launch_builder(&d.adam)
            .arg(&mut state)
            .arg(&rest)
            .arg(other.as_ref().unwrap_or(&rest))
            .arg(&n)
            .arg(&split)
            .arg(&scale)
            .arg(&ADAM_BETA1_V1)
            .arg(&ADAM_BETA2_V1)
            .arg(&ADAM_EPSILON_V1)
            .arg(&step_size)
            .arg(&correction)
            .arg(&bias)
            .arg(&anchor)
            .launch(LaunchConfig::for_num_elems(n))
    })
    .map_err(failure)?;
    let packed = timing::on_stream(&stream, Phase::Download, || stream.clone_dtoh(&state))
        .map_err(failure)?;
    let verify = timing::host(Phase::Verify);
    let mut next = parameters.to_vec();
    let mut m = Vec::with_capacity(next.len());
    let mut v = Vec::with_capacity(next.len());
    let total = n as usize;
    let mut offset = 0;
    for p in &mut next {
        let end = offset + p.values.len();
        p.values.copy_from_slice(&packed[offset..end]);
        m.push(packed[total + offset..total + end].to_vec());
        v.push(packed[2 * total + offset..2 * total + end].to_vec());
        offset = end;
    }
    let key = state_key(
        next.iter()
            .map(|p| p.values.as_slice())
            .chain(m.iter().chain(&v).map(Vec::as_slice)),
    );
    drop(verify);
    let Device {
        network, transpose, ..
    } = &mut *d;
    if let Some(net) = network {
        if let Some((cached, _, model)) = &mut net.model {
            // A reset may supply another manifest. Only refresh the layouts
            // associated with the weights that produced this update.
            if *cached == state_key(parameters.iter().map(|p| p.values.as_slice())) {
                model
                    .refresh(&net.device, transpose, &state, &next)
                    .map_err(|message| NativePolicyTrainErrorV1::GpuExactBackend { message })?;
                *cached = state_key(next.iter().map(|p| p.values.as_slice()));
            }
        }
    }
    d.state = Some((key, state));
    d.updates += 1;
    d.uploaded += 4 * u64::from(n) * (1 + u64::from(split));
    d.downloaded += 12 * u64::from(n);
    Ok((next, m, v))
}
