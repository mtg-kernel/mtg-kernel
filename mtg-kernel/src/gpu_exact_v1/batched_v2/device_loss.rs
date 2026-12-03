//! The loss on the device (E4 M1, loss placement, design r3 §3 and §3.1):
//! `MTG_GPU_BATCHED_LOSS=device` (or `device-qualify`) in resident mode.
//!
//! Host placement (the default, M0's) downloads each chunk's logits, runs
//! the log-softmax and its backward on the host, and uploads the logit
//! gradients before the chunk's backward: one synchronous round trip per
//! chunk. Device placement runs the same arithmetic in `loss_v2.cu` (libm's
//! expf and logf ported with explicit round-to-nearest intrinsics, proved
//! over all 2^32 inputs against libm before first use) and starts the
//! backward at once. The logits, values, statuses and selected
//! log-probabilities still come down, asynchronously, for the host's checks
//! (expected bits, the gauge, the stored outputs), which run one chunk
//! behind in visiting order. In `device-qualify` the host also computes the
//! full host loss of every row and requires the device's logit and value
//! gradients and selected log-probabilities to be bit-equal.

use super::*;

const LOSS_SOURCE: &str = include_str!("loss_v2.cu");
const LOSS_PROGRAM: &str = "mtg-kernel-gpu-batched-v2-device-loss/m1-r1";

/// Which placement the step asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LossPlacementV2 {
    Host,
    Device,
    DeviceQualify,
}

/// The placement `MTG_GPU_BATCHED_LOSS` selects (resident mode only).
pub(crate) fn loss_placement_v1() -> Result<LossPlacementV2, String> {
    match std::env::var("MTG_GPU_BATCHED_LOSS").as_deref() {
        Err(_) | Ok("host") => Ok(LossPlacementV2::Host),
        Ok("device") => Ok(LossPlacementV2::Device),
        Ok("device-qualify") => Ok(LossPlacementV2::DeviceQualify),
        Ok(other) => Err(format!(
            "MTG_GPU_BATCHED_LOSS must be host, device or device-qualify, not {other}"
        )),
    }
}

/// Per pass row (visiting order): what the device loss reads.
pub(crate) struct DeviceLossInputsV2 {
    pub(crate) selected: Vec<i32>,
    pub(crate) d_joint: Vec<f32>,
    pub(crate) target: Vec<f32>,
    pub(crate) value_row: Vec<u32>,
    pub(crate) value_coefficient: f32,
    pub(crate) group_count: f32,
    pub(crate) qualify: bool,
}

/// One chunk's device-loss outputs, as the host check reads them.
pub(crate) struct DeviceChunkV2<'a> {
    pub(crate) status: &'a [u32],
    pub(crate) selected_log_probability: &'a [f32],
    /// Qualification only.
    pub(crate) d_logits: Option<&'a [f32]>,
    pub(crate) d_values: Option<&'a [f32]>,
}

/// Download staging for one chunk slot (page-locked, cached).
pub(super) struct LossStageV2 {
    pub(super) logits: HostBuffer<f32>,
    pub(super) values: HostBuffer<f32>,
    pub(super) bad: HostBuffer<u32>,
    pub(super) status: HostBuffer<u32>,
    pub(super) sel_logp: HostBuffer<f32>,
    pub(super) d_logits: HostBuffer<f32>,
    pub(super) d_values: HostBuffer<f32>,
    pub(super) ready: CudaEvent,
}

/// The device loss's program, buffers and staging.
pub(super) struct LossDeviceV2 {
    pub(super) kernel: CudaFunction,
    witness: CudaFunction,
    pub(super) program_sha256: String,
    pub(super) ptx_sha256: String,
    /// The NVRTC build that compiled it (`nvrtc_build_v1`).
    pub(super) nvrtc_build: String,
    /// The loaded CUBIN's SHA-256 (cubin mode; an approved tuple).
    pub(super) cubin_sha256: Option<String>,
    pub(super) proof: Option<serde_json::Value>,
    rows_cap: usize,
    pub(super) selected: CudaSlice<i32>,
    pub(super) d_joint: CudaSlice<f32>,
    pub(super) target: CudaSlice<f32>,
    pub(super) value_row: CudaSlice<u32>,
    chunk_cap: (usize, usize),
    pub(super) status: CudaSlice<u32>,
    pub(super) sel_logp: CudaSlice<f32>,
    pub(super) stage: Vec<LossStageV2>,
}

fn host_mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// libm's outputs over all 2^32 inputs, as the device witness sums them.
fn host_math_witness(func: u32, threads: usize) -> u64 {
    let threads = threads.clamp(1, 32) as u64;
    let span = (1u64 << 32).div_ceil(threads);
    std::thread::scope(|scope| {
        let parts: Vec<_> = (0..threads)
            .map(|t| {
                scope.spawn(move || {
                    let mut acc = 0u64;
                    for i in t * span..((t + 1) * span).min(1 << 32) {
                        let x = f32::from_bits(i as u32);
                        let y = if func == 0 {
                            libm::expf(x)
                        } else {
                            libm::logf(x)
                        };
                        let mut bits = y.to_bits();
                        if bits & 0x7fff_ffff > 0x7f80_0000 {
                            bits = 0x7fc0_0000;
                        }
                        acc = acc.wrapping_add(host_mix((i << 32) | u64::from(bits)));
                    }
                    acc
                })
            })
            .collect();
        parts.into_iter().fold(0u64, |acc, part| {
            acc.wrapping_add(part.join().expect("witness thread"))
        })
    })
}

impl BatchedDeviceV2 {
    /// Compiles the device loss and proves its expf and logf against libm
    /// over every input (once per device).
    fn device_loss(&mut self) -> Result<&mut LossDeviceV2, String> {
        let present = self
            .resident_mode
            .as_ref()
            .is_some_and(|m| m.loss.is_some());
        if !present {
            let started = Instant::now();
            let arch: &'static str = Box::leak(
                format!(
                    "compute_{}{}",
                    self.compute_capability.0, self.compute_capability.1
                )
                .into_boxed_str(),
            );
            let options: Vec<String> = COMPILE_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
            let mut h = Sha256::new();
            h.update(LOSS_PROGRAM.as_bytes());
            h.update(LOSS_SOURCE.as_bytes());
            for option in &options {
                h.update(option.as_bytes());
            }
            let program_sha256 = hex(&h.finalize());
            let ptx = compile_ptx_with_opts(
                LOSS_SOURCE,
                CompileOptions {
                    arch: Some(arch),
                    options,
                    name: Some("mtg_gpu_batched_v2_loss.cu".into()),
                    ..Default::default()
                },
            )
            .map_err(|e| format!("device loss NVRTC: {e:?}"))?;
            let ptx_src = ptx.to_src();
            let ptx_sha256 = hex(&Sha256::digest(ptx_src.as_bytes()));
            let nvrtc_build = nvrtc_build_v1(&ptx_src);
            let (module, cubin_sha256) = if code_mode_v1()? != "ptx-jit" {
                let image = nvrtc_cubin_v1(
                    LOSS_SOURCE,
                    "mtg_gpu_batched_v2_loss.cu",
                    self.compute_capability,
                    &COMPILE_OPTIONS,
                )?;
                let cubin_sha256 = hex(&Sha256::digest(&image));
                check_cubin_v1(
                    "device loss",
                    &program_sha256,
                    self.compute_capability,
                    &nvrtc_build,
                    self.driver_version,
                    &cubin_sha256,
                )?;
                resident::event(
                    "device-loss-cubin",
                    serde_json::json!({"cubin_sha256": cubin_sha256,
                    "program_sha256": program_sha256, "nvrtc_build": nvrtc_build}),
                );
                let module = self
                    .ctx
                    .load_module(cudarc::nvrtc::Ptx::from_binary(image))
                    .map_err(err("load device loss cubin"))?;
                (module, Some(cubin_sha256))
            } else {
                (
                    self.ctx.load_module(ptx).map_err(err("load device loss"))?,
                    None,
                )
            };
            let kernel = module.load_function("m1_loss").map_err(err("m1_loss"))?;
            let witness = module
                .load_function("m1_math_witness")
                .map_err(err("m1_math_witness"))?;
            let s = &self.compute;
            let loss = LossDeviceV2 {
                kernel,
                witness,
                program_sha256,
                ptx_sha256,
                nvrtc_build,
                cubin_sha256,
                proof: None,
                rows_cap: 0,
                selected: s.alloc_zeros::<i32>(1).map_err(err("alloc"))?,
                d_joint: s.alloc_zeros::<f32>(1).map_err(err("alloc"))?,
                target: s.alloc_zeros::<f32>(1).map_err(err("alloc"))?,
                value_row: s.alloc_zeros::<u32>(1).map_err(err("alloc"))?,
                chunk_cap: (0, 0),
                status: s.alloc_zeros::<u32>(1).map_err(err("alloc"))?,
                sel_logp: s.alloc_zeros::<f32>(1).map_err(err("alloc"))?,
                stage: Vec::new(),
            };
            self.resident_mode
                .as_mut()
                .ok_or("device loss needs resident mode")?
                .loss = Some(loss);
            let proof = self.prove_loss_math()?;
            let loss = self
                .resident_mode
                .as_mut()
                .and_then(|m| m.loss.as_mut())
                .expect("set");
            loss.proof = Some(proof);
            resident::event(
                "device-loss-ready",
                serde_json::json!({"program_sha256": loss.program_sha256,
                "ptx_sha256": loss.ptx_sha256, "seconds": started.elapsed().as_secs_f64(), "proof": loss.proof}),
            );
        }
        Ok(self
            .resident_mode
            .as_mut()
            .and_then(|m| m.loss.as_mut())
            .expect("present"))
    }

    fn prove_loss_math(&mut self) -> Result<serde_json::Value, String> {
        let started = Instant::now();
        let compute = self.compute.clone();
        let loss = self
            .resident_mode
            .as_mut()
            .and_then(|m| m.loss.as_mut())
            .expect("set");
        let mut out = compute.alloc_zeros::<u64>(2).map_err(err("proof alloc"))?;
        let base = ptr(&out, &compute);
        const SPAN: u64 = 1 << 28;
        for func in 0..2u64 {
            let mut first = 0u64;
            while first < 1u64 << 32 {
                launch(
                    &compute,
                    &loss.witness,
                    LaunchConfig {
                        grid_dim: (2048, 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    },
                    &[func, first, SPAN, p(base + 8 * func)],
                    "loss math witness",
                )?;
                first += SPAN;
            }
        }
        let mut device = [0u64; 2];
        compute
            .memcpy_dtoh(&out, &mut device)
            .map_err(err("proof download"))?;
        compute.synchronize().map_err(err("proof"))?;
        let device_s = started.elapsed().as_secs_f64();
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        let host = [host_math_witness(0, threads), host_math_witness(1, threads)];
        let _ = &mut out;
        if device != host {
            return Err(format!(
                "device expf/logf differ from libm over the full domain: device {device:016x?}, libm {host:016x?}"
            ));
        }
        Ok(
            serde_json::json!({"inputs_per_function": 1u64 << 32, "functions": ["expf", "logf"],
            "witness": [format!("{:016x}", host[0]), format!("{:016x}", host[1])],
            "nan_payloads": "canonicalized on both sides", "device_s": device_s,
            "seconds": started.elapsed().as_secs_f64()}),
        )
    }

    /// Uploads a pass's per-row inputs and sizes the chunk buffers and two
    /// staging slots. Returns the device addresses the chunk loop uses.
    pub(super) fn prepare_device_loss(
        &mut self,
        inputs: &DeviceLossInputsV2,
        cap_rows: usize,
        cap_actions: usize,
    ) -> Result<(), String> {
        let ctx = self.ctx.clone();
        let compute = self.compute.clone();
        let loss = self.device_loss()?;
        let rows = inputs.selected.len();
        if loss.rows_cap < rows {
            loss.selected = compute.alloc_zeros::<i32>(rows).map_err(err("alloc"))?;
            loss.d_joint = compute.alloc_zeros::<f32>(rows).map_err(err("alloc"))?;
            loss.target = compute.alloc_zeros::<f32>(rows).map_err(err("alloc"))?;
            loss.value_row = compute.alloc_zeros::<u32>(rows).map_err(err("alloc"))?;
            loss.rows_cap = rows;
        }
        compute
            .memcpy_htod(&inputs.selected, &mut loss.selected.slice_mut(..rows))
            .map_err(err("upload"))?;
        compute
            .memcpy_htod(&inputs.d_joint, &mut loss.d_joint.slice_mut(..rows))
            .map_err(err("upload"))?;
        compute
            .memcpy_htod(&inputs.target, &mut loss.target.slice_mut(..rows))
            .map_err(err("upload"))?;
        compute
            .memcpy_htod(&inputs.value_row, &mut loss.value_row.slice_mut(..rows))
            .map_err(err("upload"))?;
        if loss.chunk_cap.0 < cap_rows || loss.chunk_cap.1 < cap_actions || loss.stage.is_empty() {
            loss.status = compute
                .alloc_zeros::<u32>(cap_rows.max(1))
                .map_err(err("alloc"))?;
            loss.sel_logp = compute
                .alloc_zeros::<f32>(cap_rows.max(1))
                .map_err(err("alloc"))?;
            loss.stage.clear();
            for _ in 0..2 {
                loss.stage.push(LossStageV2 {
                    logits: HostBuffer::new(&ctx, cap_actions.max(1), false),
                    values: HostBuffer::new(&ctx, cap_rows.max(1), false),
                    bad: HostBuffer::new(&ctx, cap_rows.max(1), false),
                    status: HostBuffer::new(&ctx, cap_rows.max(1), false),
                    sel_logp: HostBuffer::new(&ctx, cap_rows.max(1), false),
                    d_logits: HostBuffer::new(&ctx, cap_actions.max(1), false),
                    d_values: HostBuffer::new(&ctx, cap_rows.max(1), false),
                    ready: ctx.new_event(None).map_err(err("event"))?,
                });
            }
            loss.chunk_cap = (cap_rows, cap_actions);
        }
        self.counters.h2d_bytes += 16 * rows as u64;
        Ok(())
    }
}

/// A chunk whose device loss ran and whose host checks are pending.
pub(super) struct PendingChunkV2 {
    pub(super) slot: usize,
    pub(super) first_row: usize,
    pub(super) s: usize,
    pub(super) na: usize,
    pub(super) action_offsets: Vec<i32>,
}

/// The chunk's device loss on the compute stream, then its outputs' download
/// into staging slot `slot`, then the slot's ready event.
#[allow(clippy::too_many_arguments)]
pub(super) fn launch_chunk_v2(
    compute: &Arc<CudaStream>,
    dl: &mut LossDeviceV2,
    bufs: &Buffers,
    act_off: u64,
    s: usize,
    na: usize,
    first_row: usize,
    value_coefficient: f32,
    group_count: f32,
    slot: usize,
    qualify: bool,
) -> Result<(), String> {
    let status = ptr(&dl.status, compute);
    let sel_logp = ptr(&dl.sel_logp, compute);
    launch(
        compute,
        &dl.kernel,
        grid1(s, 128),
        &[
            p(bufs.logits),
            p(bufs.values),
            p(bufs.bad),
            p(act_off),
            s as u64,
            first_row as u64,
            p(ptr(&dl.selected, compute)),
            p(ptr(&dl.d_joint, compute)),
            p(ptr(&dl.target, compute)),
            p(ptr(&dl.value_row, compute)),
            f(value_coefficient),
            f(group_count),
            p(bufs.dlogits),
            p(bufs.dvalues),
            p(sel_logp),
            p(status),
        ],
        "device loss",
    )?;
    let stage = &mut dl.stage[slot];
    // SAFETY: page-locked staging sized for the largest chunk; the slot's
    // ready event orders its reuse (the host reads it after the event).
    unsafe {
        let stream = compute.cu_stream();
        cudarc::driver::result::memcpy_dtoh_async(stage.logits.slice_mut(na), bufs.logits, stream)
            .map_err(err("logits download"))?;
        cudarc::driver::result::memcpy_dtoh_async(stage.values.slice_mut(s), bufs.values, stream)
            .map_err(err("values download"))?;
        cudarc::driver::result::memcpy_dtoh_async(stage.bad.slice_mut(s), bufs.bad, stream)
            .map_err(err("flags download"))?;
        cudarc::driver::result::memcpy_dtoh_async(stage.status.slice_mut(s), status, stream)
            .map_err(err("status download"))?;
        cudarc::driver::result::memcpy_dtoh_async(stage.sel_logp.slice_mut(s), sel_logp, stream)
            .map_err(err("log-probability download"))?;
        if qualify {
            cudarc::driver::result::memcpy_dtoh_async(
                stage.d_logits.slice_mut(na),
                bufs.dlogits,
                stream,
            )
            .map_err(err("d_logits download"))?;
            cudarc::driver::result::memcpy_dtoh_async(
                stage.d_values.slice_mut(s),
                bufs.dvalues,
                stream,
            )
            .map_err(err("d_values download"))?;
        }
    }
    stage.ready.record(compute).map_err(err("record"))
}

/// The host checks of a pending chunk (after its downloads finished).
pub(super) fn check_chunk_v2(
    loss: &mut dyn FnMut(ChunkLossV2<'_>) -> bool,
    dl: &mut LossDeviceV2,
    chunk: &PendingChunkV2,
    qualify: bool,
    d_logits_scratch: &mut Vec<f32>,
    d_values_scratch: &mut Vec<f32>,
) -> Result<bool, String> {
    let stage = &dl.stage[chunk.slot];
    stage.ready.synchronize().map_err(err("device loss wait"))?;
    d_logits_scratch.clear();
    d_logits_scratch.resize(chunk.na, 0.0);
    d_values_scratch.clear();
    d_values_scratch.resize(chunk.s, 0.0);
    let _span = timing::host(Phase::Loss);
    Ok(loss(ChunkLossV2 {
        first_row: chunk.first_row,
        action_offsets: &chunk.action_offsets,
        logits: stage.logits.slice(chunk.na),
        values: stage.values.slice(chunk.s),
        nonfinite: stage.bad.slice(chunk.s),
        d_logits: d_logits_scratch,
        d_values: d_values_scratch,
        device: Some(DeviceChunkV2 {
            status: stage.status.slice(chunk.s),
            selected_log_probability: stage.sel_logp.slice(chunk.s),
            d_logits: qualify.then(|| stage.d_logits.slice(chunk.na)),
            d_values: qualify.then(|| stage.d_values.slice(chunk.s)),
        }),
    }))
}
