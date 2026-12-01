//! The resident update (E4 M1, design r3 §1): θ, m, v and the step stay on
//! the device between updates, and the host stays the authority.
//!
//! **Verified predecessor token.** Before an update the host names what it
//! holds: the lineage, the Adam step and the committed state digest of its
//! predecessor (`begin_update_v1`). The device combines them with its
//! arithmetic contract (learner program source, compile options, activation,
//! widths) into a token. The resident copy is reused only when its token is
//! that token and its recorded host bits equal the host predecessor bit for
//! bit; anything else reloads from the host (counted by reason).
//!
//! **Candidate isolation.** Adam writes the candidate into a buffer of its
//! own. The resident copy changes only at promotion (`promote_v1`), which the
//! caller runs after the durable commit marker. Promotion checks that the
//! device candidate is the committed state (64-bit witnesses of all three
//! sections against the host's committed tensors), then swaps the buffers
//! and sets the new token.
//!
//! **Invalidation.** A device error, an allocation failure, a failed
//! witness or a failed validation drops the resident copy and the candidate
//! (`invalidate_v1`): the next update reloads from the host's durable
//! checkpoint. A device error also marks the device lost, and the next use
//! rebuilds it (every buffer, stream and the context released, then opened
//! again). Nothing is retried in place.
//!
//! **Records.** Resident-execution events go to stderr
//! (`BATCHED_V2_RESIDENT {json}`) and, when `MTG_GPU_BATCHED_RESIDENT_LOG`
//! names a file, to that JSON-lines file. They never enter a receipt or a
//! pinned file.
//!
//! **Fault cases** (builds with `gpu-exact-fault-injection-v1` only):
//! `MTG_KERNEL_GPU_BATCHED_FAULT=SITE@STEP` makes SITE fail once in this
//! process, at the update whose predecessor Adam step is STEP. Sites here:
//! `trap-compute`, `trap-copy` (a device trap on that stream, reported at a
//! later synchronization), `oom` (a real oversized allocation at the
//! residency check), `witness` (one bit of the downloaded candidate altered),
//! `reset` (the device rebuilt before the update). The step and the update
//! executor add `validation`, `fail-before-marker`, `fail-before-promotion`,
//! `exit-before-marker`, `exit-before-promotion` and `exit-after-marker`.

use super::*;
use cudarc::nvrtc::compile_ptx_with_opts as compile_aux_ptx;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const AUX_SOURCE: &str = include_str!("resident_v2.cu");
const AUX_PROGRAM: &str = "mtg-kernel-gpu-batched-v2-resident/m1-r1";
const TOKEN_DOMAIN: &str = "mtg-kernel-batched-v2-predecessor-token/v1";
const CONTRACT_DOMAIN: &str = "mtg-kernel-batched-v2-arithmetic-contract/v1";
/// One salt per section (parameters, first moments, second moments).
const WITNESS_SALTS: [u64; 3] = [
    0x4d31_5745_0000_0001,
    0x4d31_5745_0000_0002,
    0x4d31_5745_0000_0003,
];

/// What the host holds before an update: its predecessor's lineage, Adam
/// step and committed state digest (hex SHA-256).
#[derive(Clone, Debug)]
pub(crate) struct ExpectedPredecessorV2 {
    pub(crate) lineage_sha256: String,
    pub(crate) adam_step: u64,
    pub(crate) state_sha256: String,
}

/// The device candidate after a verified download.
#[derive(Clone, Debug)]
struct CandidateInfoV2 {
    hidden: usize,
    emb: usize,
    lineage_sha256: String,
    next_step: u64,
    witness: [u64; 3],
}

/// Counted resident events (process lifetime; carried across rebuilds).
#[derive(Clone, Default, Debug, serde::Serialize)]
pub(crate) struct ResidentLogV2 {
    pub(crate) updates_begun: u64,
    pub(crate) reuses: u64,
    pub(crate) reloads: BTreeMap<String, u64>,
    pub(crate) reload_bytes: u64,
    pub(crate) promotions: u64,
    pub(crate) candidates_discarded: u64,
    pub(crate) invalidations: u64,
    pub(crate) rebuilds: u64,
    pub(crate) download_witnesses: u64,
    pub(crate) promotion_witnesses: u64,
    pub(crate) faults_fired: Vec<String>,
}

/// The device side of the resident helpers: one small program.
pub(super) struct AuxV2 {
    witness: CudaFunction,
    trap: CudaFunction,
    out: CudaSlice<u64>,
    program_sha256: String,
    ptx_sha256: String,
}

/// Resident mode's state on the device object.
pub(crate) struct ResidentModeV2 {
    expected: Option<ExpectedPredecessorV2>,
    candidate_info: Option<CandidateInfoV2>,
    pub(super) log: ResidentLogV2,
    candidate: Option<CudaSlice<f32>>,
    aux: Option<AuxV2>,
    /// The device loss (`device_loss`), when a step asks for it.
    pub(super) loss: Option<super::device_loss::LossDeviceV2>,
}

impl ResidentModeV2 {
    pub(super) fn new(log: ResidentLogV2) -> Self {
        Self {
            expected: None,
            candidate_info: None,
            log,
            candidate: None,
            aux: None,
            loss: None,
        }
    }

    /// The host-side parts that survive a device rebuild.
    pub(super) fn carry(&self) -> (Option<ExpectedPredecessorV2>, ResidentLogV2) {
        (self.expected.clone(), self.log.clone())
    }

    pub(super) fn restore(&mut self, expected: Option<ExpectedPredecessorV2>) {
        self.expected = expected;
    }
}

// ------------------------------------------------------------ fault cases

static FAULT_FIRED: AtomicBool = AtomicBool::new(false);
/// The predecessor Adam step of the update in progress (u64::MAX: none).
static CURRENT_STEP: AtomicU64 = AtomicU64::new(u64::MAX);

#[cfg(test)]
static FAULT_FOR_TEST: Mutex<Option<String>> = Mutex::new(None);

/// The armed fault case: a test's, else the environment's.
fn fault_spec() -> Option<String> {
    #[cfg(test)]
    if let Some(spec) = FAULT_FOR_TEST.lock().unwrap_or_else(PoisonError::into_inner).clone() {
        return Some(spec);
    }
    std::env::var("MTG_KERNEL_GPU_BATCHED_FAULT").ok()
}

/// Tests: arms (or clears) one fault case, which may fire once again.
#[cfg(test)]
pub(crate) fn set_fault_for_test(spec: Option<&str>) {
    *FAULT_FOR_TEST.lock().unwrap_or_else(PoisonError::into_inner) = spec.map(str::to_owned);
    FAULT_FIRED.store(false, Ordering::SeqCst);
}

/// Tests: the resident log so far, without rebuilding a lost device (a
/// device between rebuilds reports the carried log).
#[cfg(test)]
pub(crate) fn log_for_test() -> ResidentLogV2 {
    let Some(cell) = DEVICE.get() else {
        return ResidentLogV2::default();
    };
    let guard = cell.lock().unwrap_or_else(PoisonError::into_inner);
    match guard.as_ref().and_then(|d| d.resident_mode.as_ref()) {
        Some(mode) => mode.log.clone(),
        None => super::carried_log_v1().unwrap_or_default(),
    }
}

/// Tests: marks the device lost, so its next use rebuilds it (with the
/// code path the environment names then).
#[cfg(test)]
pub(crate) fn mark_lost_for_test(reason: &str) {
    let _ = with_device(|device| device.lost = Some(reason.to_owned()));
}

/// Tests: whether the armed fault case fired.
#[cfg(test)]
pub(crate) fn fault_fired_for_test() -> bool {
    FAULT_FIRED.load(Ordering::SeqCst)
}

/// Tests: alters the resident copy, `device` (one element of the device
/// buffer, with its host record and token kept) or `token` (the token only).
#[cfg(test)]
pub(crate) fn alter_resident_for_test(kind: &str) -> Result<(), String> {
    with_device(|device| -> Result<(), String> {
        let compute = device.compute.clone();
        let resident = device.resident.as_mut().ok_or("no resident state")?;
        match kind {
            "device" => {
                let mut value = [0.0f32; 1];
                compute
                    .memcpy_dtoh(&resident.state.slice(7..8), &mut value)
                    .map_err(err("read"))?;
                value[0] = f32::from_bits(value[0].to_bits() ^ 1);
                compute
                    .memcpy_htod(&value, &mut resident.state.slice_mut(7..8))
                    .map_err(err("write"))?;
                compute.synchronize().map_err(err("sync"))
            }
            "token" => {
                resident.token = Some("0".repeat(64));
                Ok(())
            }
            other => Err(format!("unknown alteration {other}")),
        }
    })?
}

/// Whether fault case `site` fires now: once per process, at the update
/// whose predecessor step the variable names. Always false outside builds
/// with `gpu-exact-fault-injection-v1` (and their tests).
pub(crate) fn fault_v1(site: &str) -> bool {
    if !cfg!(any(test, feature = "gpu-exact-fault-injection-v1")) {
        return false;
    }
    let Some(spec) = fault_spec() else {
        return false;
    };
    let Some((name, step)) = spec.split_once('@') else {
        return false;
    };
    let Ok(step) = step.parse::<u64>() else {
        return false;
    };
    if name != site || CURRENT_STEP.load(Ordering::SeqCst) != step {
        return false;
    }
    if FAULT_FIRED.swap(true, Ordering::SeqCst) {
        return false;
    }
    event("fault", serde_json::json!({"site": site, "predecessor_step": step}));
    let _ = with_device(|device| {
        if let Some(mode) = device.resident_mode.as_mut() {
            mode.log.faults_fired.push(format!("{site}@{step}"));
        }
    });
    true
}

/// `fault_v1` for callers that hold the device already.
fn fault_held(device: &mut BatchedDeviceV2, site: &str) -> bool {
    if !cfg!(any(test, feature = "gpu-exact-fault-injection-v1")) {
        return false;
    }
    let Some(spec) = fault_spec() else {
        return false;
    };
    let fires = spec.split_once('@').is_some_and(|(name, step)| {
        name == site && step.parse::<u64>().ok() == Some(CURRENT_STEP.load(Ordering::SeqCst))
    });
    if !fires || FAULT_FIRED.swap(true, Ordering::SeqCst) {
        return false;
    }
    let step = CURRENT_STEP.load(Ordering::SeqCst);
    event("fault", serde_json::json!({"site": site, "predecessor_step": step}));
    if let Some(mode) = device.resident_mode.as_mut() {
        mode.log.faults_fired.push(format!("{site}@{step}"));
    }
    true
}

// ------------------------------------------------------------ records

/// One resident event: stderr, and the JSON-lines log when one is named.
pub(crate) fn event(kind: &str, fields: serde_json::Value) {
    let mut record = serde_json::json!({"event": kind});
    if let (Some(target), serde_json::Value::Object(extra)) = (record.as_object_mut(), fields) {
        target.extend(extra);
    }
    let line = record.to_string();
    eprintln!("BATCHED_V2_RESIDENT {line}");
    if let Some(path) = std::env::var_os("MTG_GPU_BATCHED_RESIDENT_LOG") {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{line}");
        }
    }
}

// ------------------------------------------------------------ witnesses

fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// The host side of `m1_witness` over one section.
fn host_witness(values: &[f32], salt: u64) -> u64 {
    values.iter().enumerate().fold(0u64, |acc, (i, value)| {
        acc.wrapping_add(mix(salt ^ (((i as u64) << 32) | u64::from(value.to_bits()))))
    })
}

/// Witnesses of a device-layout state (parameters, then m, then v).
fn host_witnesses(state: &[f32]) -> [u64; 3] {
    let n = state.len() / 3;
    [0, 1, 2].map(|s| host_witness(&state[s * n..(s + 1) * n], WITNESS_SALTS[s]))
}

// ------------------------------------------------------------ token

fn arithmetic_contract(activation: i32, net: &NetShapeV2) -> String {
    let mut h = Sha256::new();
    for part in [
        CONTRACT_DOMAIN,
        PROGRAM,
        crate::native_policy_train_step_v1::FIXED_TREE_BACKWARD_NUMERICAL_BACKEND_IDENTITY_V1,
        "portable-math-v1",
    ] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(Sha256::digest(SOURCE.as_bytes()));
    for option in COMPILE_OPTIONS {
        h.update((option.len() as u64).to_le_bytes());
        h.update(option.as_bytes());
    }
    for value in [activation as u64, net.hidden as u64, net.emb as u64, net.total as u64, LEAF as u64] {
        h.update(value.to_le_bytes());
    }
    hex(&h.finalize())
}

/// The verified predecessor token: what binds the resident copy to the
/// host's committed state.
pub(crate) fn predecessor_token_v1(
    lineage_sha256: &str,
    arithmetic_contract: &str,
    adam_step: u64,
    state_sha256: &str,
) -> String {
    let mut h = Sha256::new();
    for part in [TOKEN_DOMAIN, lineage_sha256, arithmetic_contract] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    h.update(adam_step.to_le_bytes());
    h.update((state_sha256.len() as u64).to_le_bytes());
    h.update(state_sha256.as_bytes());
    hex(&h.finalize())
}

// ------------------------------------------------------------ device side

fn manifest_bits(sections: [&[&[f32]]; 3]) -> Vec<u32> {
    sections
        .iter()
        .flat_map(|tensors| tensors.iter())
        .flat_map(|tensor| tensor.iter().map(|v| v.to_bits()))
        .collect()
}

impl BatchedDeviceV2 {
    fn aux(&mut self) -> Result<&AuxV2, String> {
        let mode = self.resident_mode.as_mut().ok_or("resident mode is off")?;
        if mode.aux.is_none() {
            let arch: &'static str = Box::leak(
                format!("compute_{}{}", self.compute_capability.0, self.compute_capability.1).into_boxed_str(),
            );
            let options: Vec<String> = COMPILE_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
            let mut h = Sha256::new();
            h.update(AUX_PROGRAM.as_bytes());
            h.update(AUX_SOURCE.as_bytes());
            for option in &options {
                h.update(option.as_bytes());
            }
            let program_sha256 = hex(&h.finalize());
            let ptx = compile_aux_ptx(
                AUX_SOURCE,
                CompileOptions {
                    arch: Some(arch),
                    options,
                    name: Some("mtg_gpu_batched_v2_resident.cu".into()),
                    ..Default::default()
                },
            )
            .map_err(|e| format!("resident helper NVRTC: {e:?}"))?;
            let ptx_sha256 = hex(&Sha256::digest(ptx.to_src().as_bytes()));
            let module = if code_mode_v1()? == "cubin" {
                let image = nvrtc_cubin_v1(AUX_SOURCE, "mtg_gpu_batched_v2_resident.cu", self.compute_capability, &COMPILE_OPTIONS)?;
                event("helper-cubin", serde_json::json!({"cubin_sha256": hex(&Sha256::digest(&image))}));
                self.ctx.load_module(cudarc::nvrtc::Ptx::from_binary(image)).map_err(err("load resident cubin"))?
            } else {
                self.ctx.load_module(ptx).map_err(err("load resident module"))?
            };
            let witness = module.load_function("m1_witness").map_err(err("m1_witness"))?;
            let trap = module.load_function("m1_trap").map_err(err("m1_trap"))?;
            let out = self.compute.alloc_zeros::<u64>(3).map_err(err("witness alloc"))?;
            mode.aux = Some(AuxV2 {
                witness,
                trap,
                out,
                program_sha256,
                ptx_sha256,
            });
        }
        Ok(self
            .resident_mode
            .as_ref()
            .and_then(|m| m.aux.as_ref())
            .expect("compiled above"))
    }

    /// The three section witnesses of the device state at `base` (3·n words).
    fn device_witnesses(&mut self, base: u64, n: usize) -> Result<[u64; 3], String> {
        self.aux()?;
        let compute = self.compute.clone();
        let aux = self
            .resident_mode
            .as_mut()
            .and_then(|m| m.aux.as_mut())
            .expect("compiled");
        compute
            .memset_zeros(&mut aux.out)
            .map_err(err("witness reset"))?;
        let out = ptr(&aux.out, &compute);
        for s in 0..3u64 {
            launch(
                &compute,
                &aux.witness,
                LaunchConfig {
                    grid_dim: (112, 1, 1),
                    block_dim: (256, 1, 1),
                    shared_mem_bytes: 0,
                },
                &[
                    p(base + 4 * s * n as u64),
                    n as u64,
                    WITNESS_SALTS[s as usize],
                    p(out + 8 * s),
                ],
                "witness",
            )?;
        }
        let mut result = [0u64; 3];
        compute
            .memcpy_dtoh(&aux.out, &mut result)
            .map_err(err("witness download"))?;
        compute.synchronize().map_err(err("witness"))?;
        self.counters.d2h_bytes += 24;
        Ok(result)
    }

    /// A device trap on the compute or copy stream, for the fault cases.
    pub(super) fn fault_trap(&mut self) -> Result<(), String> {
        let stream = if fault_held(self, "trap-compute") {
            self.compute.clone()
        } else if fault_held(self, "trap-copy") {
            self.copy.clone()
        } else {
            return Ok(());
        };
        self.aux()?;
        let aux = self.resident_mode.as_ref().and_then(|m| m.aux.as_ref()).expect("compiled");
        launch(
            &stream,
            &aux.trap,
            LaunchConfig {
                grid_dim: (1, 1, 1),
                block_dim: (1, 1, 1),
                shared_mem_bytes: 0,
            },
            &[],
            "fault trap",
        )
    }

    /// Resident mode's `ensure_state`: reuse on the verified token and equal
    /// bits, otherwise reload from the host.
    pub(super) fn ensure_state_resident(
        &mut self,
        net: &NetShapeV2,
        parameters: &[&[f32]],
        first: &[&[f32]],
        second: &[&[f32]],
    ) -> Result<bool, String> {
        let started = Instant::now();
        let expected = self
            .resident_mode
            .as_ref()
            .and_then(|m| m.expected.clone())
            .ok_or("a resident update needs the host's predecessor (begin_update_v1)")?;
        if fault_held(self, "oom") {
            // A real allocation failure: far beyond any device's memory.
            let failed = self
                .compute
                .alloc_zeros::<u8>(1usize << 42)
                .map(|_| ())
                .map_err(err("resident allocation"));
            failed?;
            return Err("resident allocation: an oversized allocation succeeded".into());
        }
        let contract = arithmetic_contract(self.activation, net);
        let token = predecessor_token_v1(&expected.lineage_sha256, &contract, expected.adam_step, &expected.state_sha256);
        let host = manifest_bits([parameters, first, second]);
        let reason = match &self.resident {
            None => Some("absent"),
            Some(resident) if resident.hidden != net.hidden => Some("width"),
            Some(resident) if resident.token.as_deref() != Some(token.as_str()) => Some("token"),
            Some(resident) if resident.host != host => Some("bits"),
            Some(_) => None,
        };
        // The device copy itself, against its witnesses from when it was
        // written: an altered device buffer is not reused.
        let check = match (reason, self.resident.as_ref()) {
            (None, Some(resident)) => Some((resident.witness, ptr(&resident.state, &self.compute))),
            _ => None,
        };
        let reason = match check {
            Some((stored, base)) => {
                let device = self.device_witnesses(base, net.total)?;
                (Some(device) != stored).then_some("device-witness")
            }
            None => reason,
        };
        let compare_s = started.elapsed().as_secs_f64();
        let Some(reason) = reason else {
            let mode = self.resident_mode.as_mut().expect("resident mode");
            mode.log.reuses += 1;
            event("reuse", serde_json::json!({"predecessor_step": expected.adam_step,
                "token": token, "check_s": compare_s}));
            return Ok(false);
        };
        // Reload: the old copy goes first, so a failure leaves none.
        self.resident = None;
        let mut packed = Vec::with_capacity(3 * net.total);
        let mut layout = Vec::new();
        for tensors in [parameters, first, second] {
            net.to_device(tensors, &mut layout);
            packed.extend_from_slice(&layout);
        }
        let stream = &self.compute;
        let state = stream.clone_htod(&packed).map_err(err("state upload"))?;
        stream.synchronize().map_err(err("state upload"))?;
        self.counters.state_uploads += 1;
        self.counters.h2d_bytes += 4 * packed.len() as u64;
        self.resident = Some(ResidentV2 {
            hidden: net.hidden,
            host,
            state,
            token: Some(token.clone()),
            witness: Some(host_witnesses(&packed)),
        });
        let mode = self.resident_mode.as_mut().expect("resident mode");
        *mode.log.reloads.entry(reason.into()).or_default() += 1;
        mode.log.reload_bytes += 4 * packed.len() as u64;
        event("reload", serde_json::json!({"reason": reason, "predecessor_step": expected.adam_step,
            "token": token, "bytes": 4 * packed.len(), "seconds": started.elapsed().as_secs_f64()}));
        Ok(true)
    }

    /// The candidate buffer's address, allocated for `3 * total` floats.
    pub(super) fn candidate_ptr(&mut self, total: usize) -> Result<u64, String> {
        let compute = self.compute.clone();
        let mode = self.resident_mode.as_mut().ok_or("resident mode is off")?;
        // A candidate that was never promoted is discarded here.
        if mode.candidate_info.take().is_some() {
            mode.log.candidates_discarded += 1;
            event("discard", serde_json::json!({"why": "a new update began before promotion"}));
        }
        if mode.candidate.as_ref().is_none_or(|c| c.len() != 3 * total) {
            mode.candidate = None;
            mode.candidate = Some(compute.alloc_zeros::<f32>(3 * total).map_err(err("candidate alloc"))?);
        }
        Ok(ptr(mode.candidate.as_ref().expect("allocated"), &compute))
    }

    /// The download witness: the host copy equals the device candidate.
    pub(super) fn after_download(&mut self, net: &NetShapeV2, base: u64, candidate: &mut [f32]) -> Result<(), String> {
        let started = Instant::now();
        let n = net.total;
        let device = self.device_witnesses(base, n)?;
        if fault_held(self, "witness") {
            candidate[n / 2] = f32::from_bits(candidate[n / 2].to_bits() ^ 1);
        }
        let host = host_witnesses(candidate);
        let mode = self.resident_mode.as_mut().expect("resident mode");
        mode.log.download_witnesses += 1;
        if device != host {
            return Err(format!(
                "candidate download witness differs: device {device:016x?}, host {host:016x?}"
            ));
        }
        let expected = mode.expected.as_ref().ok_or("no predecessor named")?;
        mode.candidate_info = Some(CandidateInfoV2 {
            hidden: net.hidden,
            emb: net.emb,
            lineage_sha256: expected.lineage_sha256.clone(),
            next_step: expected.adam_step + 1,
            witness: device,
        });
        event("candidate", serde_json::json!({"next_step": expected.adam_step + 1,
            "witness": format!("{:016x}{:016x}{:016x}", device[0], device[1], device[2]),
            "seconds": started.elapsed().as_secs_f64()}));
        Ok(())
    }

    fn promote(&mut self, state_sha256: &str, sections: [&[&[f32]]; 3]) -> Result<(), String> {
        let started = Instant::now();
        let info = self
            .resident_mode
            .as_mut()
            .and_then(|m| m.candidate_info.take())
            .ok_or("no verified candidate to promote")?;
        let net = NetShapeV2::new(info.hidden, info.emb);
        // The committed tensors in the device layout, and their witnesses.
        let mut committed = Vec::with_capacity(3 * net.total);
        let mut layout = Vec::new();
        for tensors in sections {
            net.to_device(tensors, &mut layout);
            committed.extend_from_slice(&layout);
        }
        if committed.len() != 3 * net.total {
            return Err("committed state has another size than the candidate".into());
        }
        let host = host_witnesses(&committed);
        let base = {
            let compute = self.compute.clone();
            let mode = self.resident_mode.as_ref().expect("resident mode");
            ptr(mode.candidate.as_ref().ok_or("no candidate buffer")?, &compute)
        };
        let device = self.device_witnesses(base, net.total)?;
        let mode = self.resident_mode.as_mut().expect("resident mode");
        mode.log.promotion_witnesses += 1;
        if device != host || device != info.witness {
            return Err(format!(
                "promotion witness differs: device {device:016x?}, committed {host:016x?}, downloaded {:016x?}",
                info.witness
            ));
        }
        let contract = arithmetic_contract(self.activation, &net);
        let token = predecessor_token_v1(&info.lineage_sha256, &contract, info.next_step, state_sha256);
        let resident = self.resident.as_mut().ok_or("no resident state to replace")?;
        if resident.hidden != net.hidden {
            return Err("the resident state has another width than the candidate".into());
        }
        let mode = self.resident_mode.as_mut().expect("resident mode");
        let candidate = mode.candidate.as_mut().expect("checked above");
        std::mem::swap(&mut resident.state, candidate);
        resident.host = manifest_bits(sections);
        resident.token = Some(token.clone());
        resident.witness = Some(host);
        mode.log.promotions += 1;
        mode.expected = None;
        event("promote", serde_json::json!({"step": info.next_step, "token": token,
            "state_sha256": state_sha256, "seconds": started.elapsed().as_secs_f64()}));
        Ok(())
    }

    fn invalidate(&mut self, reason: &str, lost: bool) {
        self.resident = None;
        if let Some(mode) = self.resident_mode.as_mut() {
            mode.candidate_info = None;
            mode.candidate = None;
            mode.log.invalidations += 1;
        }
        if lost {
            self.lost = Some(reason.to_owned());
        }
        event("invalidate", serde_json::json!({"reason": reason, "device_lost": lost}));
    }
}

// ------------------------------------------------------------ entry points

/// Opens device `ordinal` for resident updates (`--gpu-batched-v2-resident`).
pub fn install_resident(ordinal: usize) -> Result<(), String> {
    install_with(ordinal, true)
}

/// Whether the resident batched learner is installed.
pub(crate) fn resident_installed() -> bool {
    INSTALLED.get().is_some_and(|i| i.resident)
}

/// Names the host's predecessor before an update; rebuilds the device first
/// for the `reset` fault case.
pub(crate) fn begin_update_v1(expected: ExpectedPredecessorV2) -> Result<(), String> {
    CURRENT_STEP.store(expected.adam_step, Ordering::SeqCst);
    with_device(|device| {
        if fault_held(device, "reset") {
            device.lost = Some("fault case: device reset".into());
        }
        let mode = device.resident_mode.as_mut().ok_or("resident mode is off")?;
        mode.log.updates_begun += 1;
        event("begin", serde_json::json!({"predecessor_step": expected.adam_step,
            "state_sha256": expected.state_sha256, "lineage_sha256": expected.lineage_sha256}));
        mode.expected = Some(expected);
        Ok(())
    })?
}

/// Promotes the verified candidate after the durable commit marker. On any
/// failure the device is invalidated, so the next update reloads.
pub(crate) fn promote_v1(state_sha256: &str, sections: [&[&[f32]]; 3]) -> Result<(), String> {
    with_device(|device| {
        let result = device.promote(state_sha256, sections);
        if let Err(error) = &result {
            device.invalidate(&format!("promotion: {error}"), false);
        }
        result
    })?
}

/// Drops the resident copy and the candidate; with `lost`, the device is
/// rebuilt before its next use.
pub(crate) fn invalidate_v1(reason: &str, lost: bool) {
    let _ = with_device(|device| device.invalidate(reason, lost));
}

/// The resident log and the helper program's hashes, for the sidecar.
pub(crate) fn resident_record_v1() -> Option<serde_json::Value> {
    let cell = DEVICE.get()?;
    let guard = cell.lock().unwrap_or_else(PoisonError::into_inner);
    let device = guard.as_ref()?;
    let mode = device.resident_mode.as_ref()?;
    Some(serde_json::json!({
        "log": mode.log,
        "helper_program_sha256": mode.aux.as_ref().map(|a| a.program_sha256.clone()),
        "helper_ptx_sha256": mode.aux.as_ref().map(|a| a.ptx_sha256.clone()),
        "device_loss": mode.loss.as_ref().map(|l| serde_json::json!({"program_sha256": l.program_sha256,
            "ptx_sha256": l.ptx_sha256, "proof": l.proof})),
        "counters": {"state_uploads": device.counters.state_uploads,
            "host_to_device_bytes": device.counters.h2d_bytes,
            "device_to_host_bytes": device.counters.d2h_bytes, "updates": device.counters.updates},
    }))
}

/// The lineage digest a resident update binds: the source's import, its
/// feature contract and, for a wide learner, its initial container.
pub(crate) fn lineage_sha256_v1(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    h.update(b"mtg-kernel-batched-v2-lineage/v1");
    for part in parts {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    hex(&h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_witness_matches_a_hand_computed_value_and_sees_one_bit() {
        let values = [1.0f32, -0.0, f32::from_bits(1)];
        let expected = (0..3u64).fold(0u64, |acc, i| {
            acc.wrapping_add(mix(7 ^ ((i << 32) | u64::from(values[i as usize].to_bits()))))
        });
        assert_eq!(host_witness(&values, 7), expected);
        let mut altered = values;
        altered[2] = f32::from_bits(0);
        assert_ne!(host_witness(&altered, 7), expected);
        let swapped = [values[1], values[0], values[2]];
        assert_ne!(host_witness(&swapped, 7), expected);
    }

    #[test]
    fn the_token_binds_every_field() {
        let base = predecessor_token_v1("l", "c", 3, "s");
        assert_eq!(base, predecessor_token_v1("l", "c", 3, "s"));
        for other in [
            predecessor_token_v1("m", "c", 3, "s"),
            predecessor_token_v1("l", "d", 3, "s"),
            predecessor_token_v1("l", "c", 4, "s"),
            predecessor_token_v1("l", "c", 3, "t"),
            predecessor_token_v1("lc", "", 3, "s"),
        ] {
            assert_ne!(base, other);
        }
    }
}
