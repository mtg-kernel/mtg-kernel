//! The batched strict arithmetic-v2 learner backend (E4 M0, scratch): the
//! whole update's forward, backward, fixed tree and Adam on one CUDA device,
//! bit for bit the CPU v2 learner (`fixed_tree_backward_v1` under
//! portable math).
//!
//! **Shape.** The pass's rows (substeps in the fixed tree's visiting order)
//! are cut into chunks of `2^m` leaves of 64 rows. A chunk of `2^m` leaves is
//! a complete canonical subtree and the last partial chunk is the canonical
//! node of its range, so the tree over the chunk roots is the CPU's tree.
//! Per chunk: one launch per layer per stage (forward with its tape, then
//! dZ, dX and per-leaf dW chains per layer, then the leaf tree and the
//! sparse card-embedding tree to the chunk root).
//!
//! **Exactness** (design r3 §2): every element has one writer and one
//! sequential chain in the CPU v2 order; explicit round-to-nearest
//! intrinsics; NVRTC `--fmad=false --ftz=false --prec-div=true
//! --prec-sqrt=true`; no vendor GEMM, no floating-point atomics. The order
//! rules and the two probe corrections (D1 `d_obj_hidden`, D2 `d_obj_base`)
//! follow `CPU-V2-ORDER-SPEC.md`.
//!
//! **Host.** The loss stays on the host (the caller's callback gets each
//! chunk's logits and values and returns the logit and value gradients). A
//! packing thread validates and packs the next chunk into pinned staging and
//! uploads it on a copy stream while the device computes (double-buffered).
//! The predecessor state stays resident on the device between steps and is
//! reused only when its bytes equal the step's predecessor exactly. Adam
//! writes the candidate into separate buffers.
//!
//! **Layout.** On the device each layer is `[k][o]` (input-major) with the
//! bias as row `k == K`, layers in manifest order, then the card embedding.
//! The host permutes the manifest tensors at the boundary.

use super::archived_timing_v1 as timing;
use crate::native_policy_value_net_v1::{
    NativeEncodedDecisionViewV1, NativePolicyValueModelConfigV1, ACTION_FEATURE_DIM_V1,
    ACTION_REF_FEATURE_DIM_V1, CARD_VOCAB_SIZE_V1, EDGE_FEATURE_DIM_V1, OBJECT_FEATURE_DIM_V1,
    OBJECT_GROUP_COUNT_V1, STATE_DIM_V1,
};
use cudarc::driver::{
    CudaContext, CudaEvent, CudaFunction, CudaSlice, CudaStream, DevicePtr, LaunchConfig,
    PushKernelArg,
};
use cudarc::nvrtc::{compile_ptx_with_opts, CompileOptions};
use sha2::{Digest, Sha256};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use timing::Phase;

mod device_loss;
mod resident;
pub(crate) use device_loss::{
    loss_placement_v1, DeviceChunkV2, DeviceLossInputsV2, LossPlacementV2,
};
#[cfg(test)]
pub(crate) use resident::{
    alter_resident_for_test, fault_fired_for_test, log_for_test, mark_lost_for_test,
    set_fault_for_test, set_lineage_salt_for_test, ResidentLogV2,
};

/// The resident log a pending rebuild carries (tests).
#[cfg(test)]
fn carried_log_v1() -> Option<resident::ResidentLogV2> {
    CARRIED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|c| c.resident.as_ref().map(|(_, log)| log.clone()))
}
pub(crate) use resident::{
    begin_update_v1, event as resident_event_v1, fault_v1, install_resident, invalidate_v1,
    lineage_sha256_v1, promote_v1, resident_installed, resident_record_v1, ExpectedPredecessorV2,
    ResidentLeaseV1,
};

/// Rows per leaf: the arithmetic-v2 contract's constant.
pub(crate) const LEAF: usize = 64;
const SOURCE: &str = include_str!("batched_v2.cu");
const PROGRAM: &str = "mtg-kernel-gpu-batched-arithmetic-v2/m0-r1";
const LAYERS: usize = 16;
const MAX_CHUNK_LEAVES: usize = 512;
const D_STATE: usize = STATE_DIM_V1;
const D_OBJ: usize = OBJECT_FEATURE_DIM_V1;
const D_EDGE: usize = EDGE_FEATURE_DIM_V1;
const D_ACT: usize = ACTION_FEATURE_DIM_V1;
const D_REF: usize = ACTION_REF_FEATURE_DIM_V1;
const GROUPS: usize = OBJECT_GROUP_COUNT_V1;
const VOCAB: usize = CARD_VOCAB_SIZE_V1;
const _: () = assert!(LEAF == crate::native_policy_train_step_v1::FIXED_TREE_CHUNK_ROWS_V1);

fn err(what: &str) -> impl Fn(cudarc::driver::DriverError) -> String + '_ {
    move |error| format!("batched v2 CUDA {what}: {error:?}")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ------------------------------------------------------------------ shape

/// Which rows a layer runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowKind {
    Object = 0,
    Edge = 1,
    Substep = 2,
    Ref = 3,
    Action = 4,
}

#[derive(Clone, Copy, Debug)]
struct LayerShape {
    k: usize,
    n: usize,
    rows: RowKind,
    tanh: bool,
    /// First input column whose gradient a later step reads.
    grad_begin: usize,
}

/// One width's network: the 16 linears in manifest order, their device
/// offsets, and the card embedding after them.
#[derive(Clone, Debug)]
pub(crate) struct NetShapeV2 {
    pub(crate) hidden: usize,
    pub(crate) emb: usize,
    layers: [LayerShape; LAYERS],
    off: [usize; LAYERS + 1],
    /// Elements of every parameter, m and v buffer.
    pub(crate) total: usize,
    /// `scorer.2.bias` in the device layout.
    pub(crate) anchor: usize,
}

impl NetShapeV2 {
    pub(crate) fn new(hidden: usize, emb: usize) -> Self {
        use RowKind::*;
        let h = hidden;
        let l = |k, n, rows, tanh, grad_begin| LayerShape {
            k,
            n,
            rows,
            tanh,
            grad_begin,
        };
        let layers = [
            l(D_OBJ + emb, h, Object, true, D_OBJ),
            l(h, h, Object, true, 0),
            l(D_EDGE + 2 * h, h, Edge, true, D_EDGE),
            l(h, h, Edge, true, 0),
            l(2 * h, h, Object, true, 0),
            l(h, h, Object, true, 0),
            l(D_STATE + GROUPS * h, h, Substep, true, D_STATE),
            l(h, h, Substep, true, 0),
            l(D_REF + h, h, Ref, true, D_REF),
            l(h, h, Ref, true, 0),
            l(D_ACT + h, h, Action, true, D_ACT),
            l(h, h, Action, true, 0),
            l(2 * h, h, Action, true, 0),
            l(h, 1, Action, false, 0),
            l(h, h, Substep, true, 0),
            l(h, 1, Substep, false, 0),
        ];
        let mut off = [0usize; LAYERS + 1];
        for (layer, shape) in layers.iter().enumerate() {
            off[layer + 1] = off[layer] + (shape.k + 1) * shape.n;
        }
        let total = off[LAYERS] + VOCAB * emb;
        let anchor = off[13] + layers[13].k;
        Self {
            hidden,
            emb,
            layers,
            off,
            total,
            anchor,
        }
    }

    /// Elements of the dense layers (everything before the embedding).
    pub(crate) fn dense(&self) -> usize {
        self.off[LAYERS]
    }

    /// Manifest tensor lengths (33).
    pub(crate) fn manifest_lens(&self) -> Vec<usize> {
        let mut lens = vec![VOCAB * self.emb];
        for shape in &self.layers {
            lens.push(shape.k * shape.n);
            lens.push(shape.n);
        }
        lens
    }

    /// The 33 manifest tensors (`[out][in]` weights) in the device layout.
    pub(crate) fn to_device(&self, manifest: &[&[f32]], out: &mut Vec<f32>) {
        out.clear();
        out.resize(self.total, 0.0);
        for (layer, shape) in self.layers.iter().enumerate() {
            let (k, n, base) = (shape.k, shape.n, self.off[layer]);
            let weight = manifest[1 + 2 * layer];
            for o in 0..n {
                let row = &weight[o * k..(o + 1) * k];
                for (i, &value) in row.iter().enumerate() {
                    out[base + i * n + o] = value;
                }
            }
            out[base + k * n..base + (k + 1) * n].copy_from_slice(manifest[2 + 2 * layer]);
        }
        out[self.dense()..].copy_from_slice(manifest[0]);
    }

    /// The device layout back into the 33 manifest tensors.
    pub(crate) fn to_manifest(&self, device: &[f32]) -> Vec<Vec<f32>> {
        let mut tensors = Vec::with_capacity(1 + 2 * LAYERS);
        tensors.push(device[self.dense()..self.total].to_vec());
        for (layer, shape) in self.layers.iter().enumerate() {
            let (k, n, base) = (shape.k, shape.n, self.off[layer]);
            let mut weight = vec![0.0f32; k * n];
            for o in 0..n {
                for i in 0..k {
                    weight[o * k + i] = device[base + i * n + o];
                }
            }
            tensors.push(weight);
            tensors.push(device[base + k * n..base + (k + 1) * n].to_vec());
        }
        tensors
    }
}

// --------------------------------------------------------------- program

struct KernelsV2 {
    gather: CudaFunction,
    fwd_tile: CudaFunction,
    fwd_col: CudaFunction,
    dz: CudaFunction,
    dx_tile: CudaFunction,
    dx_col: CudaFunction,
    dw_leaf_tile: CudaFunction,
    dw_bias_leaf: CudaFunction,
    dw_leaf_col: CudaFunction,
    tree: CudaFunction,
    tree_level: CudaFunction,
    segsum: CudaFunction,
    group_grad: CudaFunction,
    edge_dh: CudaFunction,
    emb_tree: CudaFunction,
    adam: CudaFunction,
    tanh_proof: CudaFunction,
}

struct ProgramV2 {
    hidden: usize,
    emb: usize,
    k: KernelsV2,
    program_sha256: String,
    ptx_sha256: String,
    compile_seconds: f64,
    /// `ptx-jit` (M0: NVRTC PTX, the driver compiles it at load) or
    /// `cubin` (E4 M1: NVRTC compiles to the device's SASS; no driver JIT).
    code: &'static str,
    /// The loaded SASS image's SHA-256 (cubin mode).
    cubin_sha256: Option<String>,
    load_seconds: f64,
    /// The NVRTC build that compiled it (`nvrtc_build_v1`).
    nvrtc_build: String,
}

/// The device-code path (`MTG_GPU_BATCHED_CODE`): `ptx` (default, M0),
/// `cubin` (approved tuples only) or `cubin-qualify` (a qualification run:
/// every image's complete tuple is recorded for the lead's approval, and the
/// run's receipts name this mode).
pub(crate) fn code_mode_v1() -> Result<&'static str, String> {
    match std::env::var("MTG_GPU_BATCHED_CODE").as_deref() {
        Err(_) | Ok("ptx") => Ok("ptx-jit"),
        Ok("cubin") => Ok("cubin"),
        Ok("cubin-qualify") => Ok("cubin-qualify"),
        Ok(other) => Err(format!(
            "MTG_GPU_BATCHED_CODE must be ptx, cubin or cubin-qualify, not {other}"
        )),
    }
}

/// The driver release (`610.88`, from nvidia-smi), once per process: the
/// CUDA API version (`13030`) can stay the same across driver updates.
static DRIVER_RELEASE: OnceLock<Result<String, String>> = OnceLock::new();

/// The driver release; a CUBIN tuple needs it. Only a version-shaped
/// release (`version_shaped_v1`: `610.88`) is accepted; anything else is an
/// unknown release, which refuses every CUBIN in both CUBIN modes.
pub(crate) fn driver_release_v1() -> Result<String, String> {
    DRIVER_RELEASE
        .get_or_init(|| {
            let mut seen = Vec::new();
            for program in ["nvidia-smi", "/usr/lib/wsl/lib/nvidia-smi"] {
                let Ok(out) = std::process::Command::new(program)
                    .args(["--query-gpu=driver_version", "--format=csv,noheader"])
                    .output()
                else {
                    continue;
                };
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                let first = text.lines().next().unwrap_or("").trim().to_owned();
                if out.status.success() && version_shaped_v1(&first) {
                    return Ok(first);
                }
                seen.push(format!("{first:?}"));
            }
            Err(format!(
                "the driver release is unknown (nvidia-smi gave no version-shaped release; seen: [{}])",
                seen.join(", ")
            ))
        })
        .clone()
}

/// Whether `text` is version-shaped: two or more dot-separated groups, each
/// one or more ASCII digits (`610.88`, `12.8.61`); not `..`, `610.`, `610`.
fn version_shaped_v1(text: &str) -> bool {
    let groups: Vec<&str> = text.split('.').collect();
    groups.len() >= 2
        && groups
            .iter()
            .all(|g| !g.is_empty() && g.bytes().all(|b| b.is_ascii_digit()))
}

/// The driver release if this process has read it (receipts).
fn driver_release_recorded_v1() -> Option<String> {
    DRIVER_RELEASE.get().and_then(|r| r.as_ref().ok().cloned())
}

/// Refuses an NVRTC identity without both its build ID (`Compiler Build ID:
/// CL-` and digits) and its full version (`Cuda compilation tools, release
/// R, VV` with both `R` and `V` version-shaped: `release 12.8, V12.8.61`).
/// Both CUBIN modes refuse such an identity before anything else.
fn complete_nvrtc_build_v1(build: &str) -> Result<(), String> {
    let parts: Vec<&str> = build.split("; ").map(str::trim).collect();
    let id = parts.iter().any(|p| {
        p.strip_prefix("Compiler Build ID: CL-")
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
    });
    let version = parts.iter().any(|p| {
        p.strip_prefix("Cuda compilation tools, release ")
            .and_then(|rest| rest.split_once(", V"))
            .is_some_and(|(release, full)| version_shaped_v1(release) && version_shaped_v1(full))
    });
    if id && version {
        Ok(())
    } else {
        Err(format!(
            "incomplete NVRTC identity ({build}); a CUBIN tuple needs the build ID (CL- and digits) and the full version (V and a version)"
        ))
    }
}

/// The NVRTC build that wrote a PTX text, from its header (`Compiler Build
/// ID: …` and `Cuda compilation tools, release …, V…`): the full version,
/// which `nvrtcVersion`'s major and minor cannot tell apart.
pub(crate) fn nvrtc_build_v1(ptx: &str) -> String {
    let parts: Vec<&str> = ptx
        .lines()
        .take(24)
        .map(|line| line.trim_start_matches('/').trim())
        .filter(|line| {
            line.starts_with("Compiler Build ID:") || line.starts_with("Cuda compilation tools")
        })
        .collect();
    if parts.is_empty() {
        "unknown".to_owned()
    } else {
        parts.join("; ")
    }
}

/// One qualified CUBIN (lead ruling for the M1 exit): the program, on this
/// device architecture, driver (API version and release) and NVRTC build,
/// gives this CUBIN.
pub(crate) struct ApprovedCubinV1 {
    pub(crate) what: &'static str,
    pub(crate) arch: &'static str,
    pub(crate) driver_version: i32,
    pub(crate) driver_release: &'static str,
    pub(crate) nvrtc_build: &'static str,
    pub(crate) program_sha256: &'static str,
    pub(crate) cubin_sha256: &'static str,
}

impl ApprovedCubinV1 {
    /// Whether `tuple` is this approved tuple: every field equal.
    fn matches_v1(&self, tuple: &CubinTupleV1<'_>) -> bool {
        self.what == tuple.what
            && self.arch == tuple.arch
            && self.driver_version == tuple.driver_version
            && self.driver_release == tuple.driver_release
            && self.nvrtc_build == tuple.nvrtc_build
            && self.program_sha256 == tuple.program_sha256
            && self.cubin_sha256 == tuple.cubin_sha256
    }
}

/// A CUBIN image's complete tuple, as it is about to load.
#[derive(Clone, Copy)]
pub(crate) struct CubinTupleV1<'a> {
    pub(crate) what: &'a str,
    pub(crate) arch: &'a str,
    pub(crate) driver_version: i32,
    pub(crate) driver_release: &'a str,
    pub(crate) nvrtc_build: &'a str,
    pub(crate) program_sha256: &'a str,
    pub(crate) cubin_sha256: &'a str,
}

/// The NVRTC identity of the approved tuples.
const NVRTC_12_8_61_V1: &str =
    "Compiler Build ID: CL-35404655; Cuda compilation tools, release 12.8, V12.8.61";

/// The approved CUBIN tuples (the lead's ruling R7-3, 2026-12-02): exactly the
/// four of the production qualification run at 6b7ed985
/// (`runs/cubin-qualify-6b7ed985/RESULT-r1.json`, 847b89ef: both widths, the
/// device loss on, both runs ending on the CPU v2 states, fault cases not
/// compiled). Cubin mode loads only these; the default PTX mode does not use
/// this table.
pub(crate) const APPROVED_CUBINS_V1: &[ApprovedCubinV1] = &[
    ApprovedCubinV1 {
        what: "resident helper",
        arch: "sm_89",
        driver_version: 13030,
        driver_release: "610.88",
        nvrtc_build: NVRTC_12_8_61_V1,
        program_sha256: "2e6885ee4b08eba167cad546a35d140dae8bfa4beaed78513622a191442187bf",
        cubin_sha256: "4727c9b16226f62cb621369230a05858a9c882ee8f5af370e47ee6e4f9fecf75",
    },
    ApprovedCubinV1 {
        what: "learner hidden 64",
        arch: "sm_89",
        driver_version: 13030,
        driver_release: "610.88",
        nvrtc_build: NVRTC_12_8_61_V1,
        program_sha256: "8d089dccc9344f33844f6e6950b60a7991756dcbbe3bc9ee27d837d51d235b9c",
        cubin_sha256: "d826088979fa78334b9d7db91661144ab42c9d1a1c74d657fcd8c061cd0770ff",
    },
    ApprovedCubinV1 {
        what: "learner hidden 128",
        arch: "sm_89",
        driver_version: 13030,
        driver_release: "610.88",
        nvrtc_build: NVRTC_12_8_61_V1,
        program_sha256: "12f8a53f17be872e6d4bd8132b99e243a5fb0dbdd465d92bb92bd3abe07278eb",
        cubin_sha256: "0f07a3f3c79eb90e61b021b18e51ae4a94b0a99003881744cb030716141eacaa",
    },
    ApprovedCubinV1 {
        what: "device loss",
        arch: "sm_89",
        driver_version: 13030,
        driver_release: "610.88",
        nvrtc_build: NVRTC_12_8_61_V1,
        program_sha256: "02222c5ba45f386b0e09384ce29e2e7946ec451be78178d81c4c5ff0fca8ddba",
        cubin_sha256: "704fc73ffa3ec786dfe7c1d9d6e5766fab8896f03f2998665ae9f72f1e629c14",
    },
];

/// Checks a CUBIN's complete tuple (architecture, driver API version and
/// release, NVRTC build, program, CUBIN) before it loads. An incomplete NVRTC
/// identity or an unknown driver release refuses the image before the mode
/// is read; the mode then decides (`cubin_decision_v1`).
pub(crate) fn check_cubin_v1(
    what: &str,
    program_sha256: &str,
    cc: (i32, i32),
    nvrtc_build: &str,
    driver_version: i32,
    cubin_sha256: &str,
) -> Result<(), String> {
    complete_nvrtc_build_v1(nvrtc_build)?;
    let driver_release = driver_release_v1()?;
    let arch = format!("sm_{}{}", cc.0, cc.1);
    let tuple = CubinTupleV1 {
        what,
        arch: &arch,
        driver_version,
        driver_release: &driver_release,
        nvrtc_build,
        program_sha256,
        cubin_sha256,
    };
    cubin_decision_v1(code_mode_v1()?, &tuple)
}

/// The decision on one complete tuple in `mode`. In `cubin-qualify` every
/// tuple, approved or not, is recorded (`cubin-qualification`, with
/// `approved`) and loads; in `cubin` only an approved tuple (every field
/// equal) loads, and any other is refused.
fn cubin_decision_v1(mode: &str, tuple: &CubinTupleV1<'_>) -> Result<(), String> {
    let approved = APPROVED_CUBINS_V1.iter().any(|a| a.matches_v1(tuple));
    let record = serde_json::json!({"what": tuple.what, "arch": tuple.arch,
        "driver_version": tuple.driver_version, "driver_release": tuple.driver_release,
        "nvrtc_build": tuple.nvrtc_build, "program_sha256": tuple.program_sha256,
        "cubin_sha256": tuple.cubin_sha256,
        "fault_cases_compiled": cfg!(any(test, feature = "gpu-exact-fault-injection-v1"))});
    if mode == "cubin-qualify" {
        resident::event(
            "cubin-qualification",
            serde_json::json!({"tuple": record, "approved": approved}),
        );
        return Ok(());
    }
    if approved {
        return Ok(());
    }
    Err(format!(
        "MTG_GPU_BATCHED_CODE=cubin: this CUBIN tuple is not approved: {record}"
    ))
}

/// NVRTC straight to the SASS of `cc` (a CUBIN), with `options` after the
/// architecture. The image and its log on failure.
pub(crate) fn nvrtc_cubin_v1(
    source: &str,
    name: &str,
    cc: (i32, i32),
    options: &[&str],
) -> Result<Vec<u8>, String> {
    use cudarc::nvrtc::{result as nv, sys as nvsys};
    let src = std::ffi::CString::new(source).map_err(|_| "source has a NUL byte")?;
    let cname = std::ffi::CString::new(name).map_err(|_| "name has a NUL byte")?;
    let prog =
        nv::create_program(&src, Some(&cname)).map_err(|e| format!("nvrtc create: {e:?}"))?;
    let mut all = vec![format!("--gpu-architecture=sm_{}{}", cc.0, cc.1)];
    all.extend(options.iter().map(|o| (*o).to_owned()));
    // SAFETY: a live program; options outlive the call.
    let compiled = unsafe { nv::compile_program(prog, &all) };
    let result = (|| -> Result<Vec<u8>, String> {
        if let Err(error) = compiled {
            // SAFETY: as above.
            let log = unsafe { nv::get_program_log(prog) }.unwrap_or_default();
            let log: Vec<u8> = log
                .iter()
                .take_while(|c| **c != 0)
                .map(|c| *c as u8)
                .collect();
            return Err(format!(
                "nvrtc cubin {name}: {error:?} {}",
                String::from_utf8_lossy(&log)
            ));
        }
        let mut size = 0usize;
        // SAFETY: valid program and out pointer.
        unsafe { nvsys::nvrtcGetCUBINSize(prog, &mut size) }
            .result()
            .map_err(|e| format!("nvrtc cubin size: {e:?}"))?;
        let mut image = vec![0u8; size];
        // SAFETY: `image` holds `size` bytes.
        unsafe { nvsys::nvrtcGetCUBIN(prog, image.as_mut_ptr().cast()) }
            .result()
            .map_err(|e| format!("nvrtc cubin: {e:?}"))?;
        Ok(image)
    })();
    // SAFETY: the program is not used again.
    let _ = unsafe { nv::destroy_program(prog) };
    result
}

const COMPILE_OPTIONS: [&str; 4] = [
    "--fmad=false",
    "--ftz=false",
    "--prec-div=true",
    "--prec-sqrt=true",
];

fn compile_program(
    ctx: &Arc<CudaContext>,
    hidden: usize,
    emb: usize,
    cc: (i32, i32),
    driver_version: i32,
) -> Result<ProgramV2, String> {
    let started = Instant::now();
    let source = format!("#define HD {hidden}\n#define EMB_DIM {emb}\n{SOURCE}");
    let options: Vec<String> = COMPILE_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
    let mut h = Sha256::new();
    h.update(PROGRAM.as_bytes());
    h.update(source.as_bytes());
    for option in &options {
        h.update(option.as_bytes());
    }
    let program_sha256 = hex(&h.finalize());
    let arch: &'static str = Box::leak(format!("compute_{}{}", cc.0, cc.1).into_boxed_str());
    let ptx = compile_ptx_with_opts(
        &source,
        CompileOptions {
            arch: Some(arch),
            options,
            name: Some("mtg_gpu_batched_v2.cu".into()),
            ..Default::default()
        },
    )
    .map_err(|e| format!("batched v2 NVRTC (hidden {hidden}): {e:?}"))?;
    let ptx_src = ptx.to_src();
    let ptx_sha256 = hex(&Sha256::digest(ptx_src.as_bytes()));
    let nvrtc_build = nvrtc_build_v1(&ptx_src);
    let code = code_mode_v1()?;
    let compiled_at = started.elapsed().as_secs_f64();
    let (module, cubin_sha256, compile_seconds) = if code != "ptx-jit" {
        let image = nvrtc_cubin_v1(&source, "mtg_gpu_batched_v2.cu", cc, &COMPILE_OPTIONS)?;
        let cubin_sha256 = hex(&Sha256::digest(&image));
        check_cubin_v1(
            &format!("learner hidden {hidden}"),
            &program_sha256,
            cc,
            &nvrtc_build,
            driver_version,
            &cubin_sha256,
        )?;
        let compile_seconds = started.elapsed().as_secs_f64();
        (
            ctx.load_module(cudarc::nvrtc::Ptx::from_binary(image))
                .map_err(err("load cubin"))?,
            Some(cubin_sha256),
            compile_seconds,
        )
    } else {
        (
            ctx.load_module(ptx).map_err(err("load module"))?,
            None,
            compiled_at,
        )
    };
    let load_seconds = started.elapsed().as_secs_f64() - compile_seconds;
    let load = |name: &str| {
        module
            .load_function(name)
            .map_err(|e| format!("batched v2 kernel {name}: {e:?}"))
    };
    let k = KernelsV2 {
        gather: load("b2_gather")?,
        fwd_tile: load("b2_fwd_tile")?,
        fwd_col: load("b2_fwd_col")?,
        dz: load("b2_dz")?,
        dx_tile: load("b2_dx_tile")?,
        dx_col: load("b2_dx_col")?,
        dw_leaf_tile: load("b2_dw_leaf_tile")?,
        dw_bias_leaf: load("b2_dw_bias_leaf")?,
        dw_leaf_col: load("b2_dw_leaf_col")?,
        tree: load("b2_tree")?,
        tree_level: load("b2_tree_level")?,
        segsum: load("b2_segsum")?,
        group_grad: load("b2_group_grad")?,
        edge_dh: load("b2_edge_dh")?,
        emb_tree: load("b2_emb_tree")?,
        adam: load("b2_adam")?,
        tanh_proof: load("b2_tanh_proof")?,
    };
    Ok(ProgramV2 {
        hidden,
        emb,
        k,
        program_sha256,
        ptx_sha256,
        compile_seconds,
        code,
        cubin_sha256,
        load_seconds,
        nvrtc_build,
    })
}

/// The fast tanh's binary32 constants, derived again from their binary64
/// sources (`tanh_fast.cu` `check_constants`): any difference refuses the
/// device before it runs.
fn check_fast_tanh_constants() -> Result<(), String> {
    let c = [
        (0x3f2a01a01a01a01au64, 0x39500d01u32, 0u32),
        (0x3f56c16c16c16c17, 0x3ab60b61, 0xae13e93f),
        (0x3f81111111111111, 0x3c088889, 0xafeeeeef),
        (0x3fa5555555555555, 0x3d2aaaab, 0xb0aaaaab),
        (0x3fc5555555555555, 0x3e2aaaab, 0xb1aaaaab),
    ];
    for (source, high, low) in c {
        let value = f64::from_bits(source);
        let h = value as f32;
        if h.to_bits() != high {
            return Err(format!(
                "fast tanh constant {high:#010x} differs from its source"
            ));
        }
        if low != 0 && ((value - f64::from(h)) as f32).to_bits() != low {
            return Err(format!(
                "fast tanh constant {low:#010x} differs from its source"
            ));
        }
    }
    if ((2.0 * f64::from_bits(0x3ff71547652b82fe)) as f32).to_bits() != 0x4038aa3b {
        return Err("fast tanh 2/ln2 constant differs from its source".into());
    }
    let ln2 = f64::from_bits(0x3fe62e42fefa39ef);
    let (la, lb, lc) = (
        f64::from(f32::from_bits(0x3f317200)),
        f64::from(f32::from_bits(0x35bfbe80)),
        f64::from(f32::from_bits(0x2be7bc00)),
    );
    if la + lb + lc != ln2 || (la + lb) - ln2 != -lc {
        return Err("fast tanh ln2 split is not exact".into());
    }
    for k in 0..=26 {
        let k = f64::from(k);
        if f64::from((k * lb) as f32) != k * lb || f64::from((k * la) as f32) != k * la {
            return Err("fast tanh k*ln2 parts are inexact".into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- launches

/// One kernel argument slot: the kernel reads 4 bytes (int, unsigned,
/// float) or 8 bytes (pointers, 64-bit integers) from it.
fn p(ptr: u64) -> u64 {
    ptr
}
fn i(value: usize) -> u64 {
    u64::from(i32::try_from(value).expect("kernel int argument fits i32") as u32)
}
fn f(value: f32) -> u64 {
    u64::from(value.to_bits())
}

fn launch(
    stream: &Arc<CudaStream>,
    func: &CudaFunction,
    cfg: LaunchConfig,
    args: &[u64],
    what: &str,
) -> Result<(), String> {
    let mut builder = stream.launch_builder(func);
    for slot in args {
        builder.arg(slot);
    }
    // SAFETY: every caller passes the kernel's parameters in order, each in
    // its own slot, with device pointers into buffers sized by the pack plan.
    unsafe { builder.launch(cfg) }
        .map(|_| ())
        .map_err(|e| format!("batched v2 launch {what}: {e:?}"))
}

fn grid1(n: usize, threads: u32) -> LaunchConfig {
    LaunchConfig {
        grid_dim: ((n as u64).div_ceil(u64::from(threads)) as u32, 1, 1),
        block_dim: (threads, 1, 1),
        shared_mem_bytes: 0,
    }
}

fn ptr<T>(slice: &CudaSlice<T>, stream: &CudaStream) -> u64 {
    // Event tracking is disabled on this context, so no event is recorded.
    let (raw, _sync) = slice.device_ptr(stream);
    raw
}

// --------------------------------------------------------------- staging

/// Page-locked host memory (write-combined for upload staging, cached for
/// downloads), or plain memory when the driver refuses to pin.
struct HostBuffer<T: Copy + Default> {
    ptr: *mut T,
    len: usize,
    pinned: bool,
    fallback: Vec<T>,
}

unsafe impl<T: Copy + Default + Send> Send for HostBuffer<T> {}

impl<T: Copy + Default> HostBuffer<T> {
    fn new(ctx: &Arc<CudaContext>, len: usize, write_combined: bool) -> Self {
        let len = len.max(1);
        let flags = if write_combined {
            cudarc::driver::sys::CU_MEMHOSTALLOC_WRITECOMBINED
        } else {
            0
        };
        let pinned = if ctx.bind_to_thread().is_ok() {
            // SAFETY: a fresh allocation of `len` elements, freed in Drop.
            unsafe { cudarc::driver::result::malloc_host(len * std::mem::size_of::<T>(), flags) }
                .ok()
                .map(|raw| raw as *mut T)
        } else {
            None
        };
        match pinned {
            Some(raw) if !raw.is_null() => Self {
                ptr: raw,
                len,
                pinned: true,
                fallback: Vec::new(),
            },
            _ => {
                let mut fallback = vec![T::default(); len];
                Self {
                    ptr: fallback.as_mut_ptr(),
                    len,
                    pinned: false,
                    fallback,
                }
            }
        }
    }

    fn slice(&self, len: usize) -> &[T] {
        assert!(len <= self.len);
        // SAFETY: `ptr` owns `self.len` elements for the buffer's lifetime.
        unsafe { std::slice::from_raw_parts(self.ptr, len) }
    }

    fn slice_mut(&mut self, len: usize) -> &mut [T] {
        assert!(len <= self.len);
        // SAFETY: as above; `&mut self` is the only writer.
        unsafe { std::slice::from_raw_parts_mut(self.ptr, len) }
    }
}

impl<T: Copy + Default> Drop for HostBuffer<T> {
    fn drop(&mut self) {
        if self.pinned {
            // SAFETY: allocated by malloc_host above; callers synchronize
            // every stream that reads it before dropping the device.
            let _ = unsafe { cudarc::driver::result::free_host(self.ptr.cast()) };
        }
        let _ = &self.fallback;
    }
}

// ----------------------------------------------------------------- packing

/// One chunk's sizes and where its arrays sit in its staging slot.
#[derive(Clone, Debug, Default)]
struct ChunkPack {
    first_row: usize,
    s: usize,
    no: usize,
    ne: usize,
    nr: usize,
    na: usize,
    leaves: usize,
    nseg: usize,
    ntok: usize,
    nocc: usize,
    floats: usize,
    ints: usize,
    f_state: usize,
    f_obj: usize,
    f_edge: usize,
    f_ref: usize,
    f_act: usize,
    i_leaf: [usize; 5],
    i_act_off: usize,
    i_card: usize,
    i_sub_obj: usize,
    i_group: usize,
    i_esrc: usize,
    i_etgt: usize,
    i_sub_edge: usize,
    i_rnode: usize,
    i_ract: usize,
    i_sub_ref: usize,
    i_sub_act: usize,
    i_edge_start: usize,
    i_edge_fwd: usize,
    i_edge_bwd: usize,
    i_group_start: usize,
    i_group_list: usize,
    i_ref_pool_start: usize,
    i_ref_pool_list: usize,
    i_ref_node_start: usize,
    i_ref_node_list: usize,
    i_seg_start: usize,
    i_seg_occ: usize,
    i_seg_leaf: usize,
    i_tok_seg: usize,
    i_tok_id: usize,
    /// Chunk-local action starts (S + 1), for the host loss.
    action_offsets: Vec<i32>,
    /// Every row passed the forward's input validation.
    valid: bool,
    pack_seconds: f64,
}

/// Sizes of one chunk, from the views alone (no copying).
#[derive(Clone, Copy, Debug, Default)]
struct ChunkSize {
    s: usize,
    no: usize,
    ne: usize,
    nr: usize,
    na: usize,
}

impl ChunkSize {
    fn of(views: &[&NativeEncodedDecisionViewV1<'_>]) -> Self {
        let mut size = Self {
            s: views.len(),
            ..Self::default()
        };
        for view in views {
            size.no += view.object_card_ids.len();
            size.ne += view.edge_source_indices.len();
            size.nr += view.action_ref_card_ids.len();
            size.na += view.action_features.len() / D_ACT;
        }
        size
    }

    fn floats(&self) -> usize {
        self.s * D_STATE + self.no * D_OBJ + self.ne * D_EDGE + self.nr * D_REF + self.na * D_ACT
    }

    fn ints(&self) -> usize {
        let leaves = self.s.div_ceil(LEAF);
        // Every int array the packer writes, each rounded up to 4 entries.
        let arrays = [
            leaves + 1,
            leaves + 1,
            leaves + 1,
            leaves + 1,
            leaves + 1,
            self.s + 1,
            self.no,
            self.no,
            self.no,
            self.ne,
            self.ne,
            self.ne,
            self.nr,
            self.nr,
            self.nr,
            self.na,
            self.no + 1,
            2 * self.ne,
            self.no + 1,
            2 * self.ne,
            self.s * GROUPS + 1,
            self.no,
            self.na + 1,
            self.nr,
            self.no + 1,
            self.nr,
            self.no + 1,
            self.no,
            self.no,
            self.no + 1,
            self.no,
        ];
        arrays.iter().map(|n| n.div_ceil(4) * 4).sum()
    }
}

/// Reusable integer scratch for one packer.
#[derive(Default)]
struct PackScratch {
    ints: Vec<i32>,
    count: Vec<u32>,
    occ: Vec<(u32, u32)>,
}

/// Copies `src` into `dst`, returning whether every value is finite.
#[inline]
fn copy_finite(dst: &mut [f32], src: &[f32]) -> bool {
    let mut bad = 0u32;
    for (d, s) in dst.iter_mut().zip(src) {
        *d = *s;
        bad |= u32::from(s.to_bits() & 0x7f80_0000 == 0x7f80_0000);
    }
    bad == 0
}

fn in_range(values: &[i64], upper: usize) -> bool {
    values
        .iter()
        .all(|&v| v >= 0 && usize::try_from(v).is_ok_and(|v| v < upper))
}

/// `NativeEncodedDecisionViewV1::validate`'s structural checks (everything
/// but finiteness, which the packer checks while copying), and V8's absent
/// pairing rows. A false result sends the step to the CPU v2 path for the
/// canonical error, so this may refuse more than `validate` but never less.
fn structurally_valid(
    view: &NativeEncodedDecisionViewV1<'_>,
    config: &NativePolicyValueModelConfigV1,
) -> bool {
    let schema = view.schema;
    let objects = view.object_card_ids.len();
    let edges = view.edge_source_indices.len();
    let refs = view.action_ref_card_ids.len();
    schema.version == config.feature_schema_version
        && schema.registry_version == config.feature_registry_version
        && schema.contract_digest == config.feature_contract_digest
        && schema.encoding_digest == config.feature_encoding_digest
        && schema.state_dim == config.state_dim
        && schema.object_feature_dim == config.object_feature_dim
        && schema.edge_feature_dim == config.edge_feature_dim
        && schema.action_feature_dim == config.action_feature_dim
        && schema.object_group_count == config.object_group_count
        && schema.action_ref_feature_dim == config.action_ref_feature_dim
        && view.state.len() == D_STATE
        && objects > 0
        && view.object_features.len() == objects * D_OBJ
        && view.object_groups.len() == objects
        && view.object_node_ids.len() == objects
        && in_range(view.object_card_ids, config.card_vocab_size)
        && in_range(view.object_groups, GROUPS)
        && view
            .object_node_ids
            .iter()
            .enumerate()
            .all(|(position, &value)| value == position as i64)
        && view.edge_target_indices.len() == edges
        && view.edge_features.len() == edges * D_EDGE
        && in_range(view.edge_source_indices, objects)
        && in_range(view.edge_target_indices, objects)
        && !view.action_features.is_empty()
        && view.action_features.len().is_multiple_of(D_ACT)
        && view.action_ref_features.len() == refs * D_REF
        && view.action_ref_action_indices.len() == refs
        && view.action_ref_node_indices.len() == refs
        && in_range(view.action_ref_card_ids, config.card_vocab_size)
        && in_range(
            view.action_ref_action_indices,
            view.action_features.len() / D_ACT,
        )
        && in_range(view.action_ref_node_indices, objects)
        && view.pairing_node_indices.is_empty()
}

/// Appends `values` at a 4-aligned position and returns it.
fn put(ints: &mut Vec<i32>, values: impl IntoIterator<Item = i32>) -> usize {
    let at = ints.len();
    ints.extend(values);
    while !ints.len().is_multiple_of(4) {
        ints.push(0);
    }
    at
}

/// A stable counting sort of `(destination, entry)` pairs into per-destination
/// lists, the pairs' order kept within each destination.
fn csr(
    ints: &mut Vec<i32>,
    destinations: usize,
    pairs: &[(u32, i32)],
    count: &mut Vec<u32>,
) -> (usize, usize) {
    count.clear();
    count.resize(destinations + 1, 0);
    for &(d, _) in pairs {
        count[d as usize + 1] += 1;
    }
    for d in 0..destinations {
        count[d + 1] += count[d];
    }
    let starts = put(ints, count.iter().map(|&c| c as i32));
    let list = ints.len();
    ints.resize(list + pairs.len(), 0);
    let mut fill: Vec<u32> = count[..destinations].to_vec();
    for &(d, entry) in pairs {
        let slot = &mut fill[d as usize];
        ints[list + *slot as usize] = entry;
        *slot += 1;
    }
    while !ints.len().is_multiple_of(4) {
        ints.push(0);
    }
    (starts, list)
}

/// Packs rows `rows` (a chunk) into staging: features into `floats`, every
/// index array into `ints` (a scratch vector, copied to staging after).
fn pack_chunk(
    views: &[&NativeEncodedDecisionViewV1<'_>],
    first_row: usize,
    config: &NativePolicyValueModelConfigV1,
    floats: &mut [f32],
    scratch: &mut PackScratch,
) -> ChunkPack {
    let started = Instant::now();
    let size = ChunkSize::of(views);
    let leaves = size.s.div_ceil(LEAF);
    let mut pack = ChunkPack {
        first_row,
        s: size.s,
        no: size.no,
        ne: size.ne,
        nr: size.nr,
        na: size.na,
        leaves,
        floats: size.floats(),
        valid: true,
        ..ChunkPack::default()
    };
    let mut valid = views.iter().all(|view| structurally_valid(view, config));
    if !valid {
        pack.valid = false;
        return pack;
    }
    // Features, ragged, in row order, with the finiteness check fused.
    pack.f_state = 0;
    pack.f_obj = size.s * D_STATE;
    pack.f_edge = pack.f_obj + size.no * D_OBJ;
    pack.f_ref = pack.f_edge + size.ne * D_EDGE;
    pack.f_act = pack.f_ref + size.nr * D_REF;
    let (mut a_state, mut a_obj, mut a_edge, mut a_ref, mut a_act) = (
        pack.f_state,
        pack.f_obj,
        pack.f_edge,
        pack.f_ref,
        pack.f_act,
    );
    for view in views {
        let mut copy = |at: &mut usize, src: &[f32]| {
            valid &= copy_finite(&mut floats[*at..*at + src.len()], src);
            *at += src.len();
        };
        copy(&mut a_state, view.state);
        copy(&mut a_obj, view.object_features);
        copy(&mut a_edge, view.edge_features);
        copy(&mut a_ref, view.action_ref_features);
        copy(&mut a_act, view.action_features);
    }
    if !valid {
        pack.valid = false;
        return pack;
    }
    // Index arrays, chunk-local.
    let PackScratch { ints, count, occ } = scratch;
    ints.clear();
    let (mut obj_off, mut edge_off, mut ref_off, mut act_off) = (
        Vec::with_capacity(size.s + 1),
        Vec::with_capacity(size.s + 1),
        Vec::with_capacity(size.s + 1),
        Vec::with_capacity(size.s + 1),
    );
    let (mut o, mut e, mut r, mut a) = (0usize, 0usize, 0usize, 0usize);
    for view in views {
        obj_off.push(o as i32);
        edge_off.push(e as i32);
        ref_off.push(r as i32);
        act_off.push(a as i32);
        o += view.object_card_ids.len();
        e += view.edge_source_indices.len();
        r += view.action_ref_card_ids.len();
        a += view.action_features.len() / D_ACT;
    }
    obj_off.push(o as i32);
    edge_off.push(e as i32);
    ref_off.push(r as i32);
    act_off.push(a as i32);
    let sub_off: Vec<i32> = (0..=size.s as i32).collect();
    for (t, offs) in [&obj_off, &edge_off, &sub_off, &ref_off, &act_off]
        .iter()
        .enumerate()
    {
        pack.i_leaf[t] = put(ints, (0..=leaves).map(|l| offs[(LEAF * l).min(size.s)]));
    }
    pack.i_act_off = put(ints, act_off.iter().copied());
    pack.i_card = put(
        ints,
        views
            .iter()
            .flat_map(|v| v.object_card_ids.iter().map(|&t| t as i32)),
    );
    pack.i_sub_obj = put(
        ints,
        views
            .iter()
            .enumerate()
            .flat_map(|(s, v)| std::iter::repeat_n(s as i32, v.object_card_ids.len())),
    );
    pack.i_group = put(
        ints,
        views
            .iter()
            .flat_map(|v| v.object_groups.iter().map(|&g| g as i32)),
    );
    pack.i_esrc = put(
        ints,
        views.iter().enumerate().flat_map(|(s, v)| {
            let base = obj_off[s];
            v.edge_source_indices.iter().map(move |&x| base + x as i32)
        }),
    );
    pack.i_etgt = put(
        ints,
        views.iter().enumerate().flat_map(|(s, v)| {
            let base = obj_off[s];
            v.edge_target_indices.iter().map(move |&x| base + x as i32)
        }),
    );
    pack.i_sub_edge = put(
        ints,
        views
            .iter()
            .enumerate()
            .flat_map(|(s, v)| std::iter::repeat_n(s as i32, v.edge_source_indices.len())),
    );
    pack.i_rnode = put(
        ints,
        views.iter().enumerate().flat_map(|(s, v)| {
            let base = obj_off[s];
            v.action_ref_node_indices
                .iter()
                .map(move |&x| base + x as i32)
        }),
    );
    pack.i_ract = put(
        ints,
        views.iter().enumerate().flat_map(|(s, v)| {
            let base = act_off[s];
            v.action_ref_action_indices
                .iter()
                .map(move |&x| base + x as i32)
        }),
    );
    pack.i_sub_ref = put(
        ints,
        views
            .iter()
            .enumerate()
            .flat_map(|(s, v)| std::iter::repeat_n(s as i32, v.action_ref_card_ids.len())),
    );
    pack.i_sub_act = put(
        ints,
        views
            .iter()
            .enumerate()
            .flat_map(|(s, v)| std::iter::repeat_n(s as i32, v.action_features.len() / D_ACT)),
    );
    // Edge pooling (forward, P1): per object, every source-pass edge in edge
    // order, then every target-pass edge in edge order (entry = 2e + pass).
    // Edge scatter (backward, B3 row 17): per object, edge by edge, the
    // source part then the target part (spec D2). Both share the starts.
    let esrc: Vec<i32> = ints[pack.i_esrc..pack.i_esrc + size.ne].to_vec();
    let etgt: Vec<i32> = ints[pack.i_etgt..pack.i_etgt + size.ne].to_vec();
    let mut pairs: Vec<(u32, i32)> = Vec::with_capacity(2 * size.ne);
    pairs.extend((0..size.ne).map(|e| (esrc[e] as u32, 2 * e as i32)));
    pairs.extend((0..size.ne).map(|e| (etgt[e] as u32, 2 * e as i32 + 1)));
    let (edge_start, edge_fwd) = csr(ints, size.no, &pairs, count);
    pairs.clear();
    for e in 0..size.ne {
        pairs.push((esrc[e] as u32, 2 * e as i32));
        pairs.push((etgt[e] as u32, 2 * e as i32 + 1));
    }
    let (_, edge_bwd) = csr(ints, size.no, &pairs, count);
    pack.i_edge_start = edge_start;
    pack.i_edge_fwd = edge_fwd;
    pack.i_edge_bwd = edge_bwd;
    // Group pooling (P2): destination s * 20 + group, objects in order.
    pairs.clear();
    for object in 0..size.no {
        let s = ints[pack.i_sub_obj + object] as u32;
        let g = ints[pack.i_group + object] as u32;
        pairs.push((s * GROUPS as u32 + g, object as i32));
    }
    let (group_start, group_list) = csr(ints, size.s * GROUPS, &pairs, count);
    pack.i_group_start = group_start;
    pack.i_group_list = group_list;
    // Ref pooling (P3) by action, and the ref scatter by node (D1), refs in order.
    let ract: Vec<i32> = ints[pack.i_ract..pack.i_ract + size.nr].to_vec();
    let rnode: Vec<i32> = ints[pack.i_rnode..pack.i_rnode + size.nr].to_vec();
    pairs.clear();
    pairs.extend((0..size.nr).map(|r| (ract[r] as u32, r as i32)));
    let (pool_start, pool_list) = csr(ints, size.na, &pairs, count);
    pack.i_ref_pool_start = pool_start;
    pack.i_ref_pool_list = pool_list;
    pairs.clear();
    pairs.extend((0..size.nr).map(|r| (rnode[r] as u32, r as i32)));
    let (node_start, node_list) = csr(ints, size.no, &pairs, count);
    pack.i_ref_node_start = node_start;
    pack.i_ref_node_list = node_list;
    // Card-embedding occurrences: non-padding objects, stably by token, then
    // segments per (token, leaf) in object order.
    occ.clear();
    for object in 0..size.no {
        let token = ints[pack.i_card + object];
        if token != 0 {
            occ.push((token as u32, object as u32));
        }
    }
    occ.sort_by_key(|&(token, _)| token);
    let (mut seg_start, mut seg_occ, mut seg_leaf, mut tok_seg, mut tok_id) = (
        Vec::new(),
        Vec::with_capacity(occ.len()),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    );
    let mut previous: Option<(u32, usize)> = None;
    for (q, &(token, object)) in occ.iter().enumerate() {
        let leaf = ints[pack.i_sub_obj + object as usize] as usize / LEAF;
        let new_token = previous.is_none_or(|(t, _)| t != token);
        let new_segment = new_token || previous.is_some_and(|(_, l)| l != leaf);
        if new_token {
            tok_seg.push(seg_leaf.len() as i32);
            tok_id.push(token as i32);
        }
        if new_segment {
            seg_start.push(q as i32);
            seg_leaf.push(leaf as i32);
        }
        seg_occ.push(object as i32);
        previous = Some((token, leaf));
    }
    seg_start.push(occ.len() as i32);
    tok_seg.push(seg_leaf.len() as i32);
    pack.nseg = seg_leaf.len();
    pack.ntok = tok_id.len();
    pack.nocc = occ.len();
    pack.i_seg_start = put(ints, seg_start);
    pack.i_seg_occ = put(ints, seg_occ);
    pack.i_seg_leaf = put(ints, seg_leaf);
    pack.i_tok_seg = put(ints, tok_seg);
    pack.i_tok_id = put(ints, tok_id);
    pack.ints = ints.len();
    pack.action_offsets = act_off;
    pack.pack_seconds = started.elapsed().as_secs_f64();
    pack
}

// ------------------------------------------------------------------ device

/// Activation, gradient and staging buffers sized for the largest chunk.
struct WorkV2 {
    hidden: usize,
    cap: ChunkSize,
    max_ints: usize,
    chunk_leaves: usize,
    roots_cap: usize,
    feat: [CudaSlice<f32>; 2],
    ints: [CudaSlice<i32>; 2],
    x0: CudaSlice<f32>,
    obj_h1: CudaSlice<f32>,
    obj_base: CudaSlice<f32>,
    x2: CudaSlice<f32>,
    edge_h1: CudaSlice<f32>,
    edge_h: CudaSlice<f32>,
    x4: CudaSlice<f32>,
    node_h1: CudaSlice<f32>,
    obj_hidden: CudaSlice<f32>,
    x6: CudaSlice<f32>,
    state_h1: CudaSlice<f32>,
    state_hidden: CudaSlice<f32>,
    x8: CudaSlice<f32>,
    ref_h1: CudaSlice<f32>,
    ref_h: CudaSlice<f32>,
    x10: CudaSlice<f32>,
    act_h1: CudaSlice<f32>,
    act_h: CudaSlice<f32>,
    x12: CudaSlice<f32>,
    scorer_h: CudaSlice<f32>,
    logits: CudaSlice<f32>,
    value_h: CudaSlice<f32>,
    values: CudaSlice<f32>,
    dlogits: CudaSlice<f32>,
    dvalues: CudaSlice<f32>,
    bad: CudaSlice<u32>,
    dz: CudaSlice<f32>,
    d_value_h: CudaSlice<f32>,
    d_sh_value: CudaSlice<f32>,
    d_scorer_h: CudaSlice<f32>,
    dx12: CudaSlice<f32>,
    d_state_hidden: CudaSlice<f32>,
    d_act_h1: CudaSlice<f32>,
    dx10: CudaSlice<f32>,
    d_ref_h: CudaSlice<f32>,
    d_ref_h1: CudaSlice<f32>,
    dx8: CudaSlice<f32>,
    d_state_h1: CudaSlice<f32>,
    dx6: CudaSlice<f32>,
    group_term: CudaSlice<f32>,
    d_obj_hidden: CudaSlice<f32>,
    d_node_h1: CudaSlice<f32>,
    dx4: CudaSlice<f32>,
    d_edge_h: CudaSlice<f32>,
    d_edge_h1: CudaSlice<f32>,
    dx2: CudaSlice<f32>,
    d_obj_base: CudaSlice<f32>,
    d_obj_h1: CudaSlice<f32>,
    dx0: CudaSlice<f32>,
    segval: CudaSlice<f32>,
    partial: CudaSlice<f32>,
    roots: CudaSlice<f32>,
    ann_root: CudaSlice<f32>,
    cand: CudaSlice<f32>,
    stage_floats: [HostBuffer<f32>; 2],
    stage_ints: [HostBuffer<i32>; 2],
    copied: [CudaEvent; 2],
    used: [CudaEvent; 2],
    bytes: usize,
}

impl WorkV2 {
    #[allow(clippy::too_many_arguments)]
    fn allocate(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        net: &NetShapeV2,
        cap: ChunkSize,
        max_ints: usize,
        chunk_leaves: usize,
        roots_cap: usize,
    ) -> Result<Self, String> {
        let h = net.hidden;
        let e = net.emb;
        let mut bytes = 0usize;
        let mut alloc = |n: usize| -> Result<CudaSlice<f32>, String> {
            bytes += 4 * n.max(1);
            stream.alloc_zeros::<f32>(n.max(1)).map_err(err("alloc"))
        };
        let (s, no, ne, nr, na) = (cap.s, cap.no, cap.ne, cap.nr, cap.na);
        let rows = s.max(no).max(ne).max(nr).max(na);
        let floats = cap.floats();
        let work = Self {
            hidden: h,
            cap,
            max_ints,
            chunk_leaves,
            roots_cap,
            feat: [alloc(floats)?, alloc(floats)?],
            ints: [
                stream
                    .alloc_zeros::<i32>(max_ints.max(1))
                    .map_err(err("alloc"))?,
                stream
                    .alloc_zeros::<i32>(max_ints.max(1))
                    .map_err(err("alloc"))?,
            ],
            x0: alloc(no * (D_OBJ + e))?,
            obj_h1: alloc(no * h)?,
            obj_base: alloc(no * h)?,
            x2: alloc(ne * (D_EDGE + 2 * h))?,
            edge_h1: alloc(ne * h)?,
            edge_h: alloc(ne * h)?,
            x4: alloc(no * 2 * h)?,
            node_h1: alloc(no * h)?,
            obj_hidden: alloc(no * h)?,
            x6: alloc(s * (D_STATE + GROUPS * h))?,
            state_h1: alloc(s * h)?,
            state_hidden: alloc(s * h)?,
            x8: alloc(nr * (D_REF + h))?,
            ref_h1: alloc(nr * h)?,
            ref_h: alloc(nr * h)?,
            x10: alloc(na * (D_ACT + h))?,
            act_h1: alloc(na * h)?,
            act_h: alloc(na * h)?,
            x12: alloc(na * 2 * h)?,
            scorer_h: alloc(na * h)?,
            logits: alloc(na)?,
            value_h: alloc(s * h)?,
            values: alloc(s)?,
            dlogits: alloc(na)?,
            dvalues: alloc(s)?,
            bad: stream.alloc_zeros::<u32>(s.max(1)).map_err(err("alloc"))?,
            dz: alloc(rows * h)?,
            d_value_h: alloc(s * h)?,
            d_sh_value: alloc(s * h)?,
            d_scorer_h: alloc(na * h)?,
            dx12: alloc(na * 2 * h)?,
            d_state_hidden: alloc(s * h)?,
            d_act_h1: alloc(na * h)?,
            dx10: alloc(na * h)?,
            d_ref_h: alloc(nr * h)?,
            d_ref_h1: alloc(nr * h)?,
            dx8: alloc(nr * h)?,
            d_state_h1: alloc(s * h)?,
            dx6: alloc(s * GROUPS * h)?,
            group_term: alloc(no * h)?,
            d_obj_hidden: alloc(no * h)?,
            d_node_h1: alloc(no * h)?,
            dx4: alloc(no * 2 * h)?,
            d_edge_h: alloc(ne * h)?,
            d_edge_h1: alloc(ne * h)?,
            dx2: alloc(ne * 2 * h)?,
            d_obj_base: alloc(no * h)?,
            d_obj_h1: alloc(no * h)?,
            dx0: alloc(no * e)?,
            segval: alloc(no * e)?,
            partial: alloc(net.dense() * chunk_leaves)?,
            roots: alloc(net.total * roots_cap)?,
            ann_root: alloc(net.total)?,
            cand: alloc(3 * net.total)?,
            stage_floats: [
                HostBuffer::new(ctx, floats, true),
                HostBuffer::new(ctx, floats, true),
            ],
            stage_ints: [
                HostBuffer::new(ctx, max_ints, true),
                HostBuffer::new(ctx, max_ints, true),
            ],
            copied: [
                ctx.new_event(None).map_err(err("event"))?,
                ctx.new_event(None).map_err(err("event"))?,
            ],
            used: [
                ctx.new_event(None).map_err(err("event"))?,
                ctx.new_event(None).map_err(err("event"))?,
            ],
            bytes: 0,
        };
        stream.synchronize().map_err(err("allocation"))?;
        Ok(Self { bytes, ..work })
    }

    fn fits(
        &self,
        net: &NetShapeV2,
        cap: &ChunkSize,
        max_ints: usize,
        chunk_leaves: usize,
        chunks: usize,
    ) -> bool {
        self.hidden == net.hidden
            && self.cap.s >= cap.s
            && self.cap.no >= cap.no
            && self.cap.ne >= cap.ne
            && self.cap.nr >= cap.nr
            && self.cap.na >= cap.na
            && self.max_ints >= max_ints
            && self.chunk_leaves >= chunk_leaves
            && self.roots_cap >= chunks
    }
}

/// The predecessor's parameters and moments, resident between steps.
struct ResidentV2 {
    hidden: usize,
    /// The manifest bytes they were uploaded from (exact reuse check).
    host: Vec<u32>,
    state: CudaSlice<f32>,
    /// Resident mode's verified predecessor token (`resident`); None in M0
    /// mode, where reuse is by the bits alone.
    token: Option<String>,
    /// Resident mode: the section witnesses of `state` when it was written
    /// (upload or promotion), checked on the device before each reuse.
    witness: Option<[u64; 3]>,
}

#[derive(Default, Clone, Copy)]
struct CountersV2 {
    updates: u64,
    passes: u64,
    chunks: u64,
    state_uploads: u64,
    h2d_bytes: u64,
    d2h_bytes: u64,
    cpu_resolutions: u64,
}

pub(crate) struct BatchedDeviceV2 {
    ctx: Arc<CudaContext>,
    compute: Arc<CudaStream>,
    copy: Arc<CudaStream>,
    ordinal: usize,
    name: String,
    uuid: String,
    compute_capability: (i32, i32),
    driver_version: i32,
    nvrtc_version: (i32, i32),
    programs: Vec<ProgramV2>,
    tanh_proof: Option<serde_json::Value>,
    activation: i32,
    resident: Option<ResidentV2>,
    work: Option<WorkV2>,
    counters: CountersV2,
    pinned_staging: bool,
    last_spans: serde_json::Value,
    /// Qualification witnesses of the passes run while armed.
    witness: Option<Vec<String>>,
    /// Every device buffer of the last allocation, counted (W3 bound).
    allocation: Option<serde_json::Value>,
    /// Resident updates (E4 M1); None for the M0 diagnostic arms.
    resident_mode: Option<resident::ResidentModeV2>,
    /// Set by a device error: the next use rebuilds the device.
    lost: Option<String>,
}

/// How the device was installed, for rebuilds.
struct InstalledV2 {
    ordinal: usize,
    resident: bool,
}

static INSTALLED: OnceLock<InstalledV2> = OnceLock::new();
/// The device; None between a rebuild's release and its reopening.
static DEVICE: OnceLock<Mutex<Option<BatchedDeviceV2>>> = OnceLock::new();

fn cuda_uuid(uuid: &[u8; 16]) -> String {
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

/// Opens device `ordinal` for the batched backend. The step runs only where
/// a caller asks for it explicitly (the archived diagnostic's
/// `gpu_v2_batched` arm); nothing else changes.
pub fn install(ordinal: usize) -> Result<(), String> {
    install_with(ordinal, false)
}

fn install_with(ordinal: usize, resident: bool) -> Result<(), String> {
    if INSTALLED.get().is_some() {
        return Err("a batched v2 device is already installed".into());
    }
    let device = open(ordinal, resident.then(resident::ResidentLogV2::default))?;
    INSTALLED
        .set(InstalledV2 { ordinal, resident })
        .map_err(|_| "a batched v2 device is already installed".to_owned())?;
    DEVICE
        .set(Mutex::new(Some(device)))
        .map_err(|_| "a batched v2 device is already installed".into())
}

/// Opens the device; resident mode when `resident_log` is given.
fn open(
    ordinal: usize,
    resident_log: Option<resident::ResidentLogV2>,
) -> Result<BatchedDeviceV2, String> {
    check_fast_tanh_constants()?;
    let ctx = CudaContext::new(ordinal).map_err(err("context"))?;
    // SAFETY: before any allocation on this context object; every buffer
    // below is synchronized by explicit events and stream synchronizations.
    unsafe { ctx.disable_event_tracking() };
    ctx.set_blocking_synchronize()
        .map_err(err("blocking wait"))?;
    let uuid_bytes = ctx.uuid().map_err(err("uuid"))?.bytes.map(|b| b as u8);
    let uuid = cuda_uuid(&uuid_bytes);
    if let Some(expected) = std::env::var_os("MTG_ARCHIVED_LEARNER_DEVICE_UUID") {
        if expected.as_os_str() != std::ffi::OsStr::new(&uuid) {
            return Err(format!(
                "batched v2 CUDA context has unexpected UUID {uuid}"
            ));
        }
    }
    eprintln!("BATCHED_V2_CUDA_UUID {uuid}");
    let compute = ctx.new_stream().map_err(err("stream"))?;
    let copy = ctx.new_stream().map_err(err("stream"))?;
    let mut driver_version = 0;
    // SAFETY: valid out pointer; the context above initialized the driver.
    unsafe { cudarc::driver::sys::cuDriverGetVersion(&mut driver_version) };
    let (mut major, mut minor) = (0, 0);
    // SAFETY: valid out pointers; NVRTC is loaded dynamically by cudarc.
    unsafe { cudarc::nvrtc::sys::nvrtcVersion(&mut major, &mut minor) };
    let activation = match std::env::var("MTG_GPU_BATCHED_TANH").as_deref() {
        Err(_) | Ok("fast") => 3,
        Ok("binary64") => 1,
        Ok(other) => {
            return Err(format!(
                "MTG_GPU_BATCHED_TANH must be fast or binary64, not {other}"
            ))
        }
    };
    let device = BatchedDeviceV2 {
        name: ctx.name().map_err(err("name"))?,
        compute_capability: ctx.compute_capability().map_err(err("capability"))?,
        ctx,
        compute,
        copy,
        ordinal,
        uuid,
        driver_version,
        nvrtc_version: (major, minor),
        programs: Vec::new(),
        tanh_proof: None,
        activation,
        resident: None,
        work: None,
        counters: CountersV2::default(),
        pinned_staging: true,
        last_spans: serde_json::Value::Null,
        witness: None,
        allocation: None,
        resident_mode: resident_log.map(resident::ResidentModeV2::new),
        lost: None,
    };
    Ok(device)
}

pub(crate) fn installed() -> bool {
    DEVICE.get().is_some()
}

/// Runs `body` with the installed device, rebuilding it first when a device
/// error marked it lost.
pub(crate) fn with_device<R>(body: impl FnOnce(&mut BatchedDeviceV2) -> R) -> Result<R, String> {
    let device = DEVICE.get().ok_or("no batched v2 device installed")?;
    let mut guard = device.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.as_ref().is_none_or(|d| d.lost.is_some()) {
        rebuild(&mut guard)?;
    }
    Ok(body(guard.as_mut().expect("rebuilt above")))
}

/// Releases every buffer, stream, module and the context of a lost device,
/// then opens it again. Counters, the resident log, the named predecessor
/// and armed witnesses carry over; no device state does.
fn rebuild(slot: &mut Option<BatchedDeviceV2>) -> Result<(), String> {
    let installed = INSTALLED.get().ok_or("no batched v2 device installed")?;
    let old = slot.take();
    if let Some(device) = &old {
        // Kept outside the device until a rebuild succeeds.
        *CARRIED.lock().unwrap_or_else(PoisonError::into_inner) = Some(CarriedV2 {
            reason: device.lost.clone(),
            counters: device.counters,
            witness: device.witness.clone(),
            resident: device.resident_mode.as_ref().map(|m| m.carry()),
        });
    }
    // Every buffer, stream and module of the old device goes first; then the
    // primary context is reset explicitly (releasing the last reference
    // does not clear a sticky error), so the context opened next is new.
    drop(old);
    let started = Instant::now();
    let dev =
        cudarc::driver::result::device::get(installed.ordinal as i32).map_err(err("device"))?;
    // SAFETY: this process's only user of the device's primary context is
    // this backend (resident mode), and it holds no object of the old one.
    let reset = unsafe { cudarc::driver::sys::cuDevicePrimaryCtxReset_v2(dev) }.result();
    reset.map_err(err("primary context reset"))?;
    let CarriedV2 {
        reason,
        counters,
        witness,
        resident: carried,
    } = CARRIED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default();
    let log = carried
        .as_ref()
        .map(|(_, log)| log.clone())
        .or_else(|| installed.resident.then(resident::ResidentLogV2::default));
    let mut device = open(installed.ordinal, log)?;
    device.counters = counters;
    device.witness = witness;
    if let (Some(mode), Some((expected, _))) = (device.resident_mode.as_mut(), carried) {
        mode.restore(expected);
        mode.log.rebuilds += 1;
    }
    resident::event(
        "rebuild",
        serde_json::json!({"reason": reason, "seconds": started.elapsed().as_secs_f64()}),
    );
    *slot = Some(device);
    *CARRIED.lock().unwrap_or_else(PoisonError::into_inner) = None;
    Ok(())
}

/// What a rebuild carries from the old device to the new one.
#[derive(Clone, Default)]
struct CarriedV2 {
    reason: Option<String>,
    counters: CountersV2,
    witness: Option<Vec<String>>,
    resident: Option<(Option<ExpectedPredecessorV2>, resident::ResidentLogV2)>,
}

static CARRIED: Mutex<Option<CarriedV2>> = Mutex::new(None);

/// The installed device's identity, programs and counters.
pub fn receipt() -> Option<serde_json::Value> {
    let guard = DEVICE.get()?.lock().unwrap_or_else(PoisonError::into_inner);
    let device = guard.as_ref()?;
    let c = device.counters;
    Some(serde_json::json!({
        "schema": "mtg-kernel-gpu-batched-v2-receipt/m0",
        "ordinal": device.ordinal,
        "device": device.name,
        "uuid": device.uuid,
        "compute_capability": [device.compute_capability.0, device.compute_capability.1],
        "driver_version": device.driver_version,
        "driver_release": driver_release_recorded_v1(),
        "nvrtc_version": [device.nvrtc_version.0, device.nvrtc_version.1],
        "compile_options": COMPILE_OPTIONS,
        "cuda_source_sha256": hex(&Sha256::digest(SOURCE.as_bytes())),
        "programs": device.programs.iter().map(|p| serde_json::json!({
            "hidden": p.hidden, "embedding": p.emb, "program_sha256": p.program_sha256,
            "ptx_sha256": p.ptx_sha256, "compile_seconds": p.compile_seconds,
            "code": p.code, "cubin_sha256": p.cubin_sha256, "load_seconds": p.load_seconds,
            "nvrtc_build": p.nvrtc_build,
        })).collect::<Vec<_>>(),
        "activation": if device.activation == 3 { "fast-exact-tanh" } else { "binary64-portable-tanh" },
        "tanh_proof": device.tanh_proof,
        "pinned_staging": device.pinned_staging,
        "chunk_leaves": device.work.as_ref().map(|w| w.chunk_leaves),
        "device_buffer_bytes": device.work.as_ref().map(|w| w.bytes),
        "allocation": device.allocation,
        "updates": c.updates, "passes": c.passes, "chunks": c.chunks,
        "state_uploads": c.state_uploads, "host_to_device_bytes": c.h2d_bytes,
        "device_to_host_bytes": c.d2h_bytes, "cpu_resolutions": c.cpu_resolutions,
    }))
}

/// Collects qualification witnesses (every leaf and tree node of every pass,
/// per layer) for the steps run from now until `take_witness`.
pub(crate) fn arm_witness() -> Result<(), String> {
    with_device(|device| device.witness = Some(Vec::new()))
}

/// The witness lines collected since `arm_witness`, and stops collecting.
pub(crate) fn take_witness() -> Option<Vec<String>> {
    DEVICE
        .get()?
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()?
        .witness
        .take()
}

/// SHA-256 over `deterministic_math_v1::tanh_f32_v1`'s output bits (u32,
/// little-endian) for every input 0..=u32::MAX in order: the digest the
/// device's fast exact tanh and its binary64 reference produce. The same
/// computation as the `#[ignore]` test in `deterministic_math_v1`, run from
/// the release executable so the evidence needs no test build.
pub fn portable_tanh_full_domain_sha256(threads: usize) -> String {
    const BLOCK: u32 = 1 << 22;
    let threads = threads.clamp(1, 32);
    let mut hasher = Sha256::new();
    let mut outputs = vec![0u32; BLOCK as usize];
    let mut bytes = vec![0u8; 4 * BLOCK as usize];
    for block in 0..(1u64 << 32) / u64::from(BLOCK) {
        let base = (block as u32) * BLOCK;
        let span = (BLOCK as usize).div_ceil(threads);
        std::thread::scope(|scope| {
            for (t, part) in outputs.chunks_mut(span).enumerate() {
                scope.spawn(move || {
                    let first = base + (t * span) as u32;
                    for (offset, out) in part.iter_mut().enumerate() {
                        *out = crate::deterministic_math_v1::tanh_f32_v1(f32::from_bits(
                            first + offset as u32,
                        ))
                        .to_bits();
                    }
                });
            }
        });
        for (chunk, out) in bytes.chunks_exact_mut(4).zip(&outputs) {
            chunk.copy_from_slice(&out.to_le_bytes());
        }
        hasher.update(&bytes);
    }
    hex(&hasher.finalize())
}

/// The last step's spans (host and stream), for the diagnostic's samples.
pub(crate) fn last_spans() -> serde_json::Value {
    DEVICE.get().map_or(serde_json::Value::Null, |d| {
        d.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map_or(serde_json::Value::Null, |d| d.last_spans.clone())
    })
}

/// One chunk's forward outputs for the host loss, and its gradients back.
pub(crate) struct ChunkLossV2<'a> {
    /// Index of the chunk's first row in the pass.
    pub(crate) first_row: usize,
    /// Chunk-local action starts, rows + 1.
    pub(crate) action_offsets: &'a [i32],
    pub(crate) logits: &'a [f32],
    pub(crate) values: &'a [f32],
    /// Per row: a non-finite pre-activation, logit or value.
    pub(crate) nonfinite: &'a [u32],
    pub(crate) d_logits: &'a mut [f32],
    pub(crate) d_values: &'a mut [f32],
    /// Device loss placement (E4 M1): the device's statuses, selected
    /// log-probabilities and (qualification) gradients. `d_logits` and
    /// `d_values` above are then scratch.
    pub(crate) device: Option<DeviceChunkV2<'a>>,
}

/// How a pass ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PassEndV2 {
    /// Every chunk ran; the pass's gradient root is on the device.
    Complete,
    /// A row failed input validation or the host loss stopped the pass. The
    /// caller resolves the failure on the CPU v2 path.
    Stopped,
}

/// Accumulated spans of one step.
#[derive(Default)]
struct SpansV2 {
    pack_thread: Duration,
    pack_wait: Duration,
    loss_host: Duration,
    host_other: Duration,
    upload_state: Duration,
    download: Duration,
    chunks: usize,
    rows: usize,
    h2d_ms: f64,
}

impl BatchedDeviceV2 {
    fn program(&mut self, hidden: usize, emb: usize) -> Result<usize, String> {
        if let Some(index) = self
            .programs
            .iter()
            .position(|p| p.hidden == hidden && p.emb == emb)
        {
            return Ok(index);
        }
        let program = compile_program(
            &self.ctx,
            hidden,
            emb,
            self.compute_capability,
            self.driver_version,
        )?;
        if self.tanh_proof.is_none() {
            self.tanh_proof = Some(self.prove_tanh(&program)?);
        }
        self.programs.push(program);
        Ok(self.programs.len() - 1)
    }

    /// The fast tanh against the binary64 reference over all 2^32 inputs on
    /// this device: any mismatch refuses the device.
    fn prove_tanh(&self, program: &ProgramV2) -> Result<serde_json::Value, String> {
        let started = Instant::now();
        let stream = &self.compute;
        let mut counters = stream.alloc_zeros::<u32>(2).map_err(err("proof alloc"))?;
        stream
            .memcpy_htod(&[0u32, u32::MAX], &mut counters)
            .map_err(err("proof init"))?;
        let base = ptr(&counters, stream);
        const SPAN: u64 = 1 << 26;
        let mut first = 0u64;
        while first < 1u64 << 32 {
            launch(
                stream,
                &program.k.tanh_proof,
                LaunchConfig {
                    grid_dim: (2048, 1, 1),
                    block_dim: (256, 1, 1),
                    shared_mem_bytes: 0,
                },
                &[first, SPAN, p(base), p(base + 4)],
                "tanh proof",
            )?;
            first += SPAN;
        }
        let mut result = [0u32; 2];
        stream
            .memcpy_dtoh(&counters, &mut result)
            .map_err(err("proof download"))?;
        stream.synchronize().map_err(err("proof"))?;
        if result[0] != 0 {
            return Err(format!(
                "fast tanh differs from the binary64 reference on {} inputs, first {:#010x}",
                result[0], result[1]
            ));
        }
        Ok(serde_json::json!({
            "inputs": 1u64 << 32, "mismatches": 0, "seconds": started.elapsed().as_secs_f64(),
            "program_sha256": program.program_sha256,
        }))
    }

    fn chunk_leaves(hidden: usize) -> Result<usize, String> {
        let leaves = match std::env::var("MTG_GPU_BATCHED_CHUNK_LEAVES") {
            Ok(text) => text
                .parse::<usize>()
                .map_err(|e| format!("MTG_GPU_BATCHED_CHUNK_LEAVES: {e}"))?,
            Err(_) if hidden <= 64 => 256,
            Err(_) => 128,
        };
        if !leaves.is_power_of_two() || leaves > MAX_CHUNK_LEAVES {
            return Err(format!(
                "chunk leaves must be a power of two up to {MAX_CHUNK_LEAVES}"
            ));
        }
        Ok(leaves)
    }

    /// Makes the step's predecessor resident: reuses the device copy when
    /// its bytes equal `manifest` (parameters, then m, then v) exactly.
    pub(crate) fn ensure_state(
        &mut self,
        net: &NetShapeV2,
        parameters: &[&[f32]],
        first: &[&[f32]],
        second: &[&[f32]],
    ) -> Result<bool, String> {
        if self.resident_mode.is_some() {
            return self.ensure_state_resident(net, parameters, first, second);
        }
        let started = Instant::now();
        let same = self.resident.as_ref().is_some_and(|resident| {
            resident.hidden == net.hidden && {
                let mut at = 0usize;
                parameters.iter().chain(first).chain(second).all(|tensor| {
                    let bits = &resident.host[at..];
                    at += tensor.len();
                    bits.len() >= tensor.len()
                        && tensor
                            .iter()
                            .zip(bits)
                            .all(|(value, &stored)| value.to_bits() == stored)
                }) && at == resident.host.len()
            }
        });
        if same {
            return Ok(false);
        }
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
        let host = parameters
            .iter()
            .chain(first)
            .chain(second)
            .flat_map(|tensor| tensor.iter().map(|v| v.to_bits()))
            .collect();
        self.resident = Some(ResidentV2 {
            hidden: net.hidden,
            host,
            state,
            token: None,
            witness: None,
        });
        let _ = started;
        Ok(true)
    }

    /// Sizes the work buffers for the largest chunk of every pass in
    /// `passes` (and every chunk root), so that no pass of one step
    /// reallocates a buffer another pass's result lives in.
    pub(crate) fn reserve(
        &mut self,
        net: &NetShapeV2,
        passes: &[&[&NativeEncodedDecisionViewV1<'_>]],
    ) -> Result<(), String> {
        let chunk_leaves = Self::chunk_leaves(net.hidden)?;
        let chunk_rows = chunk_leaves * LEAF;
        let mut cap = ChunkSize::default();
        let mut max_ints = 0usize;
        let mut chunks = 1usize;
        for rows in passes {
            chunks = chunks.max(rows.len().div_ceil(chunk_rows));
            for chunk in rows.chunks(chunk_rows) {
                let size = ChunkSize::of(chunk);
                cap.s = cap.s.max(size.s);
                cap.no = cap.no.max(size.no);
                cap.ne = cap.ne.max(size.ne);
                cap.nr = cap.nr.max(size.nr);
                cap.na = cap.na.max(size.na);
                max_ints = max_ints.max(size.ints());
            }
        }
        if self
            .work
            .as_ref()
            .is_some_and(|w| w.fits(net, &cap, max_ints, chunk_leaves, chunks))
        {
            return Ok(());
        }
        // Grow with headroom so similar batches reuse the buffers.
        let grow = |n: usize| n + n / 8;
        self.compute.synchronize().map_err(err("sync"))?;
        self.copy.synchronize().map_err(err("sync"))?;
        self.work = None;
        let cap = ChunkSize {
            s: grow(cap.s),
            no: grow(cap.no),
            ne: grow(cap.ne),
            nr: grow(cap.nr),
            na: grow(cap.na),
        };
        self.work = Some(WorkV2::allocate(
            &self.ctx,
            &self.compute,
            net,
            cap,
            grow(cap.ints().max(max_ints)),
            chunk_leaves,
            grow(chunks),
        )?);
        let work = self.work.as_ref().expect("allocated");
        self.pinned_staging =
            work.stage_floats.iter().all(|b| b.pinned) && work.stage_ints.iter().all(|b| b.pinned);
        // Every device allocation this device makes, by kind: the work
        // buffers' floats (`device_buffer_bytes`), their two integer staging
        // buffers, the nonfinite flags, the resident predecessor (counted
        // twice: a new one is uploaded before the old one is released) and
        // the tanh proof's counters.
        let int_bytes = 2 * 4 * work.max_ints.max(1);
        let flag_bytes = 4 * work.cap.s.max(1);
        let resident_bytes = 2 * 4 * 3 * net.total;
        let proof_bytes = 2 * 4;
        self.allocation = Some(serde_json::json!({
            "cap": {"s": work.cap.s, "no": work.cap.no, "ne": work.cap.ne, "nr": work.cap.nr, "na": work.cap.na},
            "max_ints": work.max_ints,
            "chunk_leaves": work.chunk_leaves,
            "roots_cap": work.roots_cap,
            "float_work_bytes": work.bytes,
            "int_staging_bytes": int_bytes,
            "nonfinite_flag_bytes": flag_bytes,
            "resident_state_bytes_twice": resident_bytes,
            "tanh_proof_bytes": proof_bytes,
            "all_device_buffer_bytes": work.bytes + int_bytes + flag_bytes + resident_bytes + proof_bytes,
        }));
        Ok(())
    }

    /// Runs one backward pass over `rows` (visiting order): every chunk's
    /// forward, the host loss through `loss`, the backward and the chunk
    /// root; then the tree over the chunk roots. With `announcement`, the
    /// root is kept in the announcement buffer for Adam.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_pass(
        &mut self,
        net: &NetShapeV2,
        config: &NativePolicyValueModelConfigV1,
        rows: &[&NativeEncodedDecisionViewV1<'_>],
        announcement: bool,
        loss: &mut dyn FnMut(ChunkLossV2<'_>) -> bool,
        device_loss: Option<&DeviceLossInputsV2>,
    ) -> Result<PassEndV2, String> {
        let started = Instant::now();
        let mut spans = SpansV2::default();
        if self.resident_mode.is_some() && !announcement {
            self.fault_trap()?;
        }
        let program = self.program(net.hidden, net.emb)?;
        let chunk_leaves = Self::chunk_leaves(net.hidden)?;
        let chunk_rows = chunk_leaves * LEAF;
        let chunks = rows.len().div_ceil(chunk_rows);
        self.reserve(net, &[rows])?;
        self.counters.passes += 1;
        if rows.is_empty() {
            // No row: every gradient is +0.
            let work = self.work.as_mut().expect("allocated");
            let target = if announcement {
                &mut work.ann_root
            } else {
                &mut work.roots
            };
            self.compute
                .memset_zeros(&mut target.slice_mut(..net.total))
                .map_err(err("zero root"))?;
            return Ok(PassEndV2::Complete);
        }
        // Device loss placement: inputs uploaded, staging sized, and the
        // device loss taken out of the mode for the pass (put back below).
        let mut device_loss_state = match device_loss {
            Some(inputs) => {
                let cap = self.work.as_ref().expect("allocated").cap;
                self.prepare_device_loss(inputs, cap.s, cap.na)?;
                self.resident_mode.as_mut().and_then(|m| m.loss.take())
            }
            None => None,
        };
        let qualify = device_loss.is_some_and(|d| d.qualify);
        let device_scalars = device_loss.map(|d| (d.value_coefficient, d.group_count));
        let ctx = &self.ctx;
        let compute = &self.compute;
        let copy = &self.copy;
        let k = &self.programs[program].k;
        let counters = &mut self.counters;
        let act = self.activation as usize;
        let witness = &mut self.witness;
        let pass_name = if announcement { "announcement" } else { "main" };
        let level_m = chunk_leaves.trailing_zeros() as usize;
        let mut chunk_tokens: Vec<Vec<u32>> = Vec::new();
        let resident = self
            .resident
            .as_ref()
            .ok_or("predecessor state is not resident")?;
        let params = ptr(&resident.state, compute);
        let work = self.work.as_mut().expect("allocated");
        // Device addresses only: nothing below borrows the buffers' owners.
        let bufs = Buffers::of(work, compute);
        let feat_ptrs = [ptr(&work.feat[0], compute), ptr(&work.feat[1], compute)];
        let int_ptrs = [ptr(&work.ints[0], compute), ptr(&work.ints[1], compute)];
        let stage_floats = &mut work.stage_floats;
        let stage_ints = &mut work.stage_ints;
        let copied = &work.copied;
        let used = &work.used;
        let roots_ptr = bufs.roots;
        let ann_ptr = ptr(&work.ann_root, compute);
        let outcome = std::thread::scope(|scope| -> Result<PassEndV2, String> {
            // The packer: packs chunk c into slot c % 2 once the driver hands
            // the slot back, uploads it on the copy stream, and reports.
            let (slot_tx, slot_rx): (SyncSender<usize>, Receiver<usize>) = sync_channel(2);
            let (done_tx, done_rx) =
                sync_channel::<(Result<ChunkPack, String>, Option<(CudaEvent, CudaEvent)>)>(2);
            slot_tx.send(0).expect("packer channel");
            if chunks > 1 {
                slot_tx.send(1).expect("packer channel");
            }
            let copy_stream = copy.clone();
            let packer_ctx = ctx.clone();
            let packer = scope.spawn(move || -> Duration {
                let mut busy = Duration::ZERO;
                let mut scratch = PackScratch::default();
                let _ = packer_ctx.bind_to_thread();
                for chunk in 0..chunks {
                    let Ok(slot) = slot_rx.recv() else { break };
                    let began = Instant::now();
                    let mut h2d = None;
                    let result = (|| -> Result<ChunkPack, String> {
                        // The slot's previous upload has finished before its
                        // host memory is rewritten.
                        copied[slot].synchronize().map_err(err("staging wait"))?;
                        let first_row = chunk * chunk_rows;
                        let rows = &rows[first_row..(first_row + chunk_rows).min(rows.len())];
                        let capacity = stage_floats[slot].len;
                        let floats = stage_floats[slot].slice_mut(capacity);
                        let pack = pack_chunk(rows, first_row, config, floats, &mut scratch);
                        if !pack.valid {
                            return Ok(pack);
                        }
                        stage_ints[slot]
                            .slice_mut(pack.ints)
                            .copy_from_slice(&scratch.ints[..pack.ints]);
                        // The device slot's previous chunk has finished its compute.
                        copy_stream.wait(&used[slot]).map_err(err("slot wait"))?;
                        let timed = cudarc::driver::sys::CUevent_flags::CU_EVENT_DEFAULT;
                        let h2d_start = copy_stream
                            .record_event(Some(timed))
                            .map_err(err("event"))?;
                        // SAFETY: staging and device slots are sized for the
                        // largest chunk; the events above order every reuse.
                        unsafe {
                            cudarc::driver::result::memcpy_htod_async(
                                feat_ptrs[slot],
                                stage_floats[slot].slice(pack.floats),
                                copy_stream.cu_stream(),
                            )
                            .map_err(err("feature upload"))?;
                            cudarc::driver::result::memcpy_htod_async(
                                int_ptrs[slot],
                                stage_ints[slot].slice(pack.ints),
                                copy_stream.cu_stream(),
                            )
                            .map_err(err("index upload"))?;
                        }
                        let h2d_end = copy_stream
                            .record_event(Some(timed))
                            .map_err(err("event"))?;
                        h2d = Some((h2d_start, h2d_end));
                        copied[slot].record(&copy_stream).map_err(err("record"))?;
                        Ok(pack)
                    })();
                    busy += began.elapsed();
                    let stop = !matches!(&result, Ok(pack) if pack.valid);
                    if done_tx.send((result, h2d)).is_err() || stop {
                        break;
                    }
                }
                busy
            });
            let mut dl = device_loss_state.as_mut();
            let driven = (|| -> Result<PassEndV2, String> {
                let mut pending: Option<device_loss::PendingChunkV2> = None;
                let mut logits_host = Vec::new();
                let mut values_host = Vec::new();
                let mut bad_host = Vec::new();
                let mut dlogits_host = Vec::new();
                let mut dvalues_host = Vec::new();
                for chunk in 0..chunks {
                    let slot = chunk % 2;
                    let waited = Instant::now();
                    let (pack, h2d) = done_rx
                        .recv()
                        .map_err(|_| "batched v2 packer stopped".to_string())?;
                    let mut pack = pack?;
                    spans.pack_wait += waited.elapsed();
                    if !pack.valid {
                        return Ok(PassEndV2::Stopped);
                    }
                    counters.chunks += 1;
                    counters.h2d_bytes += 4 * (pack.floats + pack.ints) as u64;
                    compute.wait(&copied[slot]).map_err(err("upload wait"))?;
                    let geo = Geometry::new(&pack, feat_ptrs[slot], int_ptrs[slot]);
                    timing::on_stream(compute, Phase::Forward, || {
                        forward(compute, k, net, &geo, &bufs, params, act)
                    })?;
                    if let Some(dl) = dl.as_deref_mut() {
                        // Device placement: the loss, then the backward at
                        // once; the host checks this chunk one chunk later.
                        let (vc, gc) = device_scalars.expect("device loss inputs");
                        timing::on_stream(compute, Phase::Loss, || {
                            device_loss::launch_chunk_v2(
                                compute,
                                dl,
                                &bufs,
                                geo.act_off,
                                pack.s,
                                pack.na,
                                pack.first_row,
                                vc,
                                gc,
                                slot,
                                qualify,
                            )
                        })?;
                        counters.d2h_bytes += 4
                            * (pack.na + 4 * pack.s + if qualify { pack.na + pack.s } else { 0 })
                                as u64;
                    } else {
                        // Logits, values and failure flags to the host loss.
                        logits_host.resize(pack.na, 0.0f32);
                        values_host.resize(pack.s, 0.0f32);
                        bad_host.resize(pack.s, 0u32);
                        timing::on_stream(compute, Phase::Download, || -> Result<(), String> {
                            unsafe {
                                cudarc::driver::result::memcpy_dtoh_async(
                                    &mut logits_host[..],
                                    bufs.logits,
                                    compute.cu_stream(),
                                )
                                .map_err(err("logits download"))?;
                                cudarc::driver::result::memcpy_dtoh_async(
                                    &mut values_host[..],
                                    bufs.values,
                                    compute.cu_stream(),
                                )
                                .map_err(err("values download"))?;
                                cudarc::driver::result::memcpy_dtoh_async(
                                    &mut bad_host[..],
                                    bufs.bad,
                                    compute.cu_stream(),
                                )
                                .map_err(err("flags download"))?;
                            }
                            Ok(())
                        })?;
                        compute.synchronize().map_err(err("forward"))?;
                        // The chunk's upload finished before its forward began.
                        if let Some((start, end)) = &h2d {
                            spans.h2d_ms +=
                                f64::from(start.elapsed_ms(end).map_err(err("h2d span"))?);
                        }
                        counters.d2h_bytes += 4 * (pack.na + 2 * pack.s) as u64;
                        let lossed = Instant::now();
                        dlogits_host.clear();
                        dlogits_host.resize(pack.na, 0.0f32);
                        dvalues_host.clear();
                        dvalues_host.resize(pack.s, 0.0f32);
                        let proceed = {
                            let _span = timing::host(Phase::Loss);
                            loss(ChunkLossV2 {
                                first_row: pack.first_row,
                                action_offsets: &pack.action_offsets,
                                logits: &logits_host,
                                values: &values_host,
                                nonfinite: &bad_host,
                                d_logits: &mut dlogits_host,
                                d_values: &mut dvalues_host,
                                device: None,
                            })
                        };
                        spans.loss_host += lossed.elapsed();
                        if !proceed {
                            return Ok(PassEndV2::Stopped);
                        }
                        timing::on_stream(compute, Phase::Upload, || -> Result<(), String> {
                            // Pageable sources: the driver stages them before returning.
                            unsafe {
                                cudarc::driver::result::memcpy_htod_async(
                                    bufs.dlogits,
                                    &dlogits_host[..],
                                    compute.cu_stream(),
                                )
                                .map_err(err("d_logits upload"))?;
                                cudarc::driver::result::memcpy_htod_async(
                                    bufs.dvalues,
                                    &dvalues_host[..],
                                    compute.cu_stream(),
                                )
                                .map_err(err("d_values upload"))?;
                            }
                            Ok(())
                        })?;
                        counters.h2d_bytes += 4 * (pack.na + pack.s) as u64;
                    }
                    timing::on_stream(compute, Phase::Backward, || {
                        backward(compute, k, net, &geo, &bufs, params)
                    })?;
                    let root = bufs.roots + 4 * (chunk * net.total) as u64;
                    let tree_done = match witness.as_mut() {
                        Some(lines) => {
                            chunk_tokens.push(witness_chunk(
                                compute,
                                k,
                                net,
                                &geo,
                                &bufs,
                                chunk,
                                chunk_leaves,
                                pass_name,
                                lines,
                            )?);
                            true
                        }
                        None => false,
                    };
                    timing::on_stream(compute, Phase::Reduce, || {
                        reduce(compute, k, net, &geo, &bufs, root, tree_done)
                    })?;
                    if let Some(lines) = witness.as_mut() {
                        let tokens = chunk_tokens.last().map_or(&[][..], Vec::as_slice);
                        witness_chunk_root(
                            compute, net, root, chunk, level_m, pass_name, lines, tokens,
                        )?;
                    }
                    used[slot].record(compute).map_err(err("record"))?;
                    if let Some(dl) = dl.as_deref_mut() {
                        // The previous chunk's host checks, while this
                        // chunk's backward runs.
                        let current = device_loss::PendingChunkV2 {
                            slot,
                            first_row: pack.first_row,
                            s: pack.s,
                            na: pack.na,
                            action_offsets: std::mem::take(&mut pack.action_offsets),
                        };
                        if let Some(previous) = pending.replace(current) {
                            let checked = Instant::now();
                            let proceed = device_loss::check_chunk_v2(
                                loss,
                                dl,
                                &previous,
                                qualify,
                                &mut dlogits_host,
                                &mut dvalues_host,
                            )?;
                            spans.loss_host += checked.elapsed();
                            if !proceed {
                                return Ok(PassEndV2::Stopped);
                            }
                        }
                        if let Some((start, end)) = &h2d {
                            start.synchronize().map_err(err("h2d span"))?;
                            end.synchronize().map_err(err("h2d span"))?;
                            spans.h2d_ms +=
                                f64::from(start.elapsed_ms(end).map_err(err("h2d span"))?);
                        }
                    }
                    if chunk + 2 < chunks {
                        slot_tx
                            .send(slot)
                            .map_err(|_| "batched v2 packer stopped".to_string())?;
                    }
                    spans.chunks += 1;
                    spans.rows += pack.s;
                }
                if let (Some(dl), Some(previous)) = (dl.as_deref_mut(), pending.take()) {
                    let checked = Instant::now();
                    let proceed = device_loss::check_chunk_v2(
                        loss,
                        dl,
                        &previous,
                        qualify,
                        &mut dlogits_host,
                        &mut dvalues_host,
                    )?;
                    spans.loss_host += checked.elapsed();
                    if !proceed {
                        return Ok(PassEndV2::Stopped);
                    }
                }
                // The tree over the chunk roots; node 0 is the pass's root.
                let roots = roots_ptr;
                match witness.as_mut() {
                    Some(lines) => witness_roots(
                        compute,
                        k,
                        net,
                        roots,
                        chunks,
                        level_m,
                        pass_name,
                        lines,
                        &chunk_tokens,
                    )?,
                    None => timing::on_stream(compute, Phase::Reduce, || {
                        launch(
                            compute,
                            &k.tree,
                            grid1(net.total, 256),
                            &[p(roots), net.total as u64, i(chunks), net.total as u64],
                            "root tree",
                        )
                    })?,
                }
                if announcement {
                    let target = ann_ptr;
                    unsafe {
                        cudarc::driver::result::memcpy_dtod_async(
                            target,
                            roots,
                            4 * net.total,
                            compute.cu_stream(),
                        )
                    }
                    .map_err(err("announcement root"))?;
                }
                Ok(PassEndV2::Complete)
            })();
            drop(slot_tx);
            // Unblock a packer waiting to report.
            while done_rx.try_recv().is_ok() {}
            drop(done_rx);
            let busy = packer.join().unwrap_or_default();
            spans.pack_thread += busy;
            driven
        });
        // Every stream is idle before the staging slots are reused.
        let synced = self
            .copy
            .synchronize()
            .and_then(|()| self.compute.synchronize())
            .map_err(err("pass"));
        if let (Some(state), Some(mode)) = (device_loss_state, self.resident_mode.as_mut()) {
            mode.loss = Some(state);
        }
        timing::add_host(Phase::HostPack, spans.pack_thread);
        timing::add_host(Phase::PackWait, spans.pack_wait);
        spans.host_other = started
            .elapsed()
            .saturating_sub(spans.pack_wait + spans.loss_host);
        self.last_spans = serde_json::json!({
            "pass_wall_s": started.elapsed().as_secs_f64(),
            "pack_thread_s": spans.pack_thread.as_secs_f64(),
            "pack_wait_exposed_s": spans.pack_wait.as_secs_f64(),
            "host_loss_s": spans.loss_host.as_secs_f64(),
            "h2d_copy_stream_s": spans.h2d_ms / 1000.0,
            "chunks": spans.chunks,
            "rows": spans.rows,
            "chunk_leaves": chunk_leaves,
        });
        let _ = (spans.upload_state, spans.download);
        synced?;
        outcome
    }

    /// Adam into the candidate buffers from the resident predecessor and the
    /// pass roots, then the candidate (parameters, m, v) and the requested
    /// roots in the device layout, downloaded.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn adam_and_download(
        &mut self,
        net: &NetShapeV2,
        announcement_scale: Option<f32>,
        beta1: f32,
        beta2: f32,
        epsilon: f32,
        step_size: f32,
        correction2_sqrt: f32,
        anchor_bits: u32,
    ) -> Result<DownloadV2, String> {
        let program = self.program(net.hidden, net.emb)?;
        // Resident mode: the candidate has its own buffer, apart from the
        // resident predecessor and from the work buffers.
        let resident_candidate = match self.resident_mode {
            Some(_) => Some(self.candidate_ptr(net.total)?),
            None => None,
        };
        let compute = &self.compute;
        let k = &self.programs[program].k;
        let counters = &mut self.counters;
        let work = self.work.as_mut().ok_or("no pass ran")?;
        let resident = self
            .resident
            .as_ref()
            .ok_or("predecessor state is not resident")?;
        let n = net.total;
        let state = ptr(&resident.state, compute);
        let cand = resident_candidate.unwrap_or_else(|| ptr(&work.cand, compute));
        let rest = ptr(&work.roots, compute);
        let ann = ptr(&work.ann_root, compute);
        timing::on_stream(compute, Phase::Adam, || {
            launch(
                compute,
                &k.adam,
                grid1(n, 256),
                &[
                    p(state),
                    p(state + 4 * n as u64),
                    p(state + 8 * n as u64),
                    p(cand),
                    p(cand + 4 * n as u64),
                    p(cand + 8 * n as u64),
                    p(rest),
                    p(ann),
                    n as u64,
                    i(usize::from(announcement_scale.is_some())),
                    f(announcement_scale.unwrap_or(0.0)),
                    f(beta1),
                    f(beta2),
                    f(epsilon),
                    f(step_size),
                    f(correction2_sqrt),
                    net.anchor as u64,
                    u64::from(anchor_bits),
                ],
                "adam",
            )
        })?;
        let mut candidate = vec![0.0f32; 3 * n];
        let mut rest_root = vec![0.0f32; n];
        let mut ann_root = announcement_scale.map(|_| vec![0.0f32; n]);
        timing::on_stream(compute, Phase::Download, || -> Result<(), String> {
            unsafe {
                cudarc::driver::result::memcpy_dtoh_async(
                    &mut candidate[..],
                    cand,
                    compute.cu_stream(),
                )
                .map_err(err("candidate download"))?;
                cudarc::driver::result::memcpy_dtoh_async(
                    &mut rest_root[..],
                    rest,
                    compute.cu_stream(),
                )
                .map_err(err("root download"))?;
                if let Some(ann_root) = ann_root.as_mut() {
                    cudarc::driver::result::memcpy_dtoh_async(
                        &mut ann_root[..],
                        ann,
                        compute.cu_stream(),
                    )
                    .map_err(err("announcement root download"))?;
                }
            }
            Ok(())
        })?;
        compute.synchronize().map_err(err("adam"))?;
        counters.d2h_bytes += 4 * (4 * n + ann_root.as_ref().map_or(0, Vec::len)) as u64;
        counters.updates += 1;
        if resident_candidate.is_some() {
            // Errors the driver wrapper recorded asynchronously surface here.
            self.ctx.check_err().map_err(err("device"))?;
            self.after_download(net, cand, &mut candidate)?;
        }
        Ok(DownloadV2 {
            candidate,
            rest_root,
            announcement_root: ann_root,
        })
    }

    pub(crate) fn note_cpu_resolution(&mut self) {
        self.counters.cpu_resolutions += 1;
    }
}

/// What Adam leaves on the host, in the device layout.
pub(crate) struct DownloadV2 {
    /// Parameters, then m, then v.
    pub(crate) candidate: Vec<f32>,
    pub(crate) rest_root: Vec<f32>,
    pub(crate) announcement_root: Option<Vec<f32>>,
}

// ------------------------------------------------------------ chunk kernels

/// Device addresses of one chunk's packed inputs.
struct Geometry {
    s: usize,
    no: usize,
    ne: usize,
    nr: usize,
    na: usize,
    leaves: usize,
    nseg: usize,
    ntok: usize,
    state_f: u64,
    obj_f: u64,
    edge_f: u64,
    ref_f: u64,
    act_f: u64,
    leaf: [u64; 5],
    act_off: u64,
    card: u64,
    sub_obj: u64,
    group: u64,
    esrc: u64,
    etgt: u64,
    sub_edge: u64,
    rnode: u64,
    ract: u64,
    sub_ref: u64,
    sub_act: u64,
    edge_start: u64,
    edge_fwd: u64,
    edge_bwd: u64,
    group_start: u64,
    group_list: u64,
    ref_pool_start: u64,
    ref_pool_list: u64,
    ref_node_start: u64,
    ref_node_list: u64,
    seg_start: u64,
    seg_occ: u64,
    seg_leaf: u64,
    tok_seg: u64,
    tok_id: u64,
}

impl Geometry {
    fn new(pack: &ChunkPack, fb: u64, ib: u64) -> Self {
        let fl = |at: usize| fb + 4 * at as u64;
        let it = |at: usize| ib + 4 * at as u64;
        Self {
            s: pack.s,
            no: pack.no,
            ne: pack.ne,
            nr: pack.nr,
            na: pack.na,
            leaves: pack.leaves,
            nseg: pack.nseg,
            ntok: pack.ntok,
            state_f: fl(pack.f_state),
            obj_f: fl(pack.f_obj),
            edge_f: fl(pack.f_edge),
            ref_f: fl(pack.f_ref),
            act_f: fl(pack.f_act),
            leaf: pack.i_leaf.map(it),
            act_off: it(pack.i_act_off),
            card: it(pack.i_card),
            sub_obj: it(pack.i_sub_obj),
            group: it(pack.i_group),
            esrc: it(pack.i_esrc),
            etgt: it(pack.i_etgt),
            sub_edge: it(pack.i_sub_edge),
            rnode: it(pack.i_rnode),
            ract: it(pack.i_ract),
            sub_ref: it(pack.i_sub_ref),
            sub_act: it(pack.i_sub_act),
            edge_start: it(pack.i_edge_start),
            edge_fwd: it(pack.i_edge_fwd),
            edge_bwd: it(pack.i_edge_bwd),
            group_start: it(pack.i_group_start),
            group_list: it(pack.i_group_list),
            ref_pool_start: it(pack.i_ref_pool_start),
            ref_pool_list: it(pack.i_ref_pool_list),
            ref_node_start: it(pack.i_ref_node_start),
            ref_node_list: it(pack.i_ref_node_list),
            seg_start: it(pack.i_seg_start),
            seg_occ: it(pack.i_seg_occ),
            seg_leaf: it(pack.i_seg_leaf),
            tok_seg: it(pack.i_tok_seg),
            tok_id: it(pack.i_tok_id),
        }
    }

    fn rows(&self, kind: RowKind) -> usize {
        match kind {
            RowKind::Object => self.no,
            RowKind::Edge => self.ne,
            RowKind::Substep => self.s,
            RowKind::Ref => self.nr,
            RowKind::Action => self.na,
        }
    }

    fn row_sub(&self, kind: RowKind) -> u64 {
        match kind {
            RowKind::Object => self.sub_obj,
            RowKind::Edge => self.sub_edge,
            RowKind::Substep => 0,
            RowKind::Ref => self.sub_ref,
            RowKind::Action => self.sub_act,
        }
    }
}

/// Device addresses of the work buffers.
struct Buffers {
    x0: u64,
    obj_h1: u64,
    obj_base: u64,
    x2: u64,
    edge_h1: u64,
    edge_h: u64,
    x4: u64,
    node_h1: u64,
    obj_hidden: u64,
    x6: u64,
    state_h1: u64,
    state_hidden: u64,
    x8: u64,
    ref_h1: u64,
    ref_h: u64,
    x10: u64,
    act_h1: u64,
    act_h: u64,
    x12: u64,
    scorer_h: u64,
    logits: u64,
    value_h: u64,
    values: u64,
    dlogits: u64,
    dvalues: u64,
    bad: u64,
    dz: u64,
    d_value_h: u64,
    d_sh_value: u64,
    d_scorer_h: u64,
    dx12: u64,
    d_state_hidden: u64,
    d_act_h1: u64,
    dx10: u64,
    d_ref_h: u64,
    d_ref_h1: u64,
    dx8: u64,
    d_state_h1: u64,
    dx6: u64,
    group_term: u64,
    d_obj_hidden: u64,
    d_node_h1: u64,
    dx4: u64,
    d_edge_h: u64,
    d_edge_h1: u64,
    dx2: u64,
    d_obj_base: u64,
    d_obj_h1: u64,
    dx0: u64,
    segval: u64,
    partial: u64,
    roots: u64,
}

impl Buffers {
    fn of(w: &WorkV2, s: &CudaStream) -> Self {
        Self {
            x0: ptr(&w.x0, s),
            obj_h1: ptr(&w.obj_h1, s),
            obj_base: ptr(&w.obj_base, s),
            x2: ptr(&w.x2, s),
            edge_h1: ptr(&w.edge_h1, s),
            edge_h: ptr(&w.edge_h, s),
            x4: ptr(&w.x4, s),
            node_h1: ptr(&w.node_h1, s),
            obj_hidden: ptr(&w.obj_hidden, s),
            x6: ptr(&w.x6, s),
            state_h1: ptr(&w.state_h1, s),
            state_hidden: ptr(&w.state_hidden, s),
            x8: ptr(&w.x8, s),
            ref_h1: ptr(&w.ref_h1, s),
            ref_h: ptr(&w.ref_h, s),
            x10: ptr(&w.x10, s),
            act_h1: ptr(&w.act_h1, s),
            act_h: ptr(&w.act_h, s),
            x12: ptr(&w.x12, s),
            scorer_h: ptr(&w.scorer_h, s),
            logits: ptr(&w.logits, s),
            value_h: ptr(&w.value_h, s),
            values: ptr(&w.values, s),
            dlogits: ptr(&w.dlogits, s),
            dvalues: ptr(&w.dvalues, s),
            bad: ptr(&w.bad, s),
            dz: ptr(&w.dz, s),
            d_value_h: ptr(&w.d_value_h, s),
            d_sh_value: ptr(&w.d_sh_value, s),
            d_scorer_h: ptr(&w.d_scorer_h, s),
            dx12: ptr(&w.dx12, s),
            d_state_hidden: ptr(&w.d_state_hidden, s),
            d_act_h1: ptr(&w.d_act_h1, s),
            dx10: ptr(&w.dx10, s),
            d_ref_h: ptr(&w.d_ref_h, s),
            d_ref_h1: ptr(&w.d_ref_h1, s),
            dx8: ptr(&w.dx8, s),
            d_state_h1: ptr(&w.d_state_h1, s),
            dx6: ptr(&w.dx6, s),
            group_term: ptr(&w.group_term, s),
            d_obj_hidden: ptr(&w.d_obj_hidden, s),
            d_node_h1: ptr(&w.d_node_h1, s),
            dx4: ptr(&w.dx4, s),
            d_edge_h: ptr(&w.d_edge_h, s),
            d_edge_h1: ptr(&w.d_edge_h1, s),
            dx2: ptr(&w.dx2, s),
            d_obj_base: ptr(&w.d_obj_base, s),
            d_obj_h1: ptr(&w.d_obj_h1, s),
            dx0: ptr(&w.dx0, s),
            segval: ptr(&w.segval, s),
            partial: ptr(&w.partial, s),
            roots: ptr(&w.roots, s),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn gather(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    x: u64,
    ld_x: usize,
    dcol: usize,
    src: u64,
    ld_s: usize,
    map: u64,
    len: usize,
    rows: usize,
) -> Result<(), String> {
    if rows == 0 || len == 0 {
        return Ok(());
    }
    launch(
        s,
        &k.gather,
        grid1(rows * len, 256),
        &[
            p(x),
            i(ld_x),
            i(dcol),
            p(src),
            i(ld_s),
            p(map),
            i(len),
            i(rows),
        ],
        "gather",
    )
}

/// `out` rows of one segment sum (see `b2_segsum`).
struct SegSumV2 {
    out: u64,
    ld_o: usize,
    ocol: usize,
    dpr: usize,
    row_map: u64,
    starts: u64,
    list: u64,
    shift: usize,
    alt_col: usize,
    src: u64,
    ld_s: usize,
    scol: usize,
    init: u64,
    ld_i: usize,
    post: u64,
    n_dest: usize,
    width: usize,
}

impl Default for SegSumV2 {
    fn default() -> Self {
        Self {
            out: 0,
            ld_o: 0,
            ocol: 0,
            dpr: 1,
            row_map: 0,
            starts: 0,
            list: 0,
            shift: 0,
            alt_col: 0,
            src: 0,
            ld_s: 0,
            scol: 0,
            init: 0,
            ld_i: 0,
            post: 0,
            n_dest: 0,
            width: 0,
        }
    }
}

fn segsum(s: &Arc<CudaStream>, k: &KernelsV2, a: SegSumV2) -> Result<(), String> {
    if a.n_dest == 0 {
        return Ok(());
    }
    launch(
        s,
        &k.segsum,
        grid1(a.n_dest * a.width, 256),
        &[
            p(a.out),
            i(a.ld_o),
            i(a.ocol),
            i(a.dpr),
            p(a.row_map),
            p(a.starts),
            p(a.list),
            i(a.shift),
            i(a.alt_col),
            p(a.src),
            i(a.ld_s),
            i(a.scol),
            p(a.init),
            i(a.ld_i),
            p(a.post),
            i(a.n_dest),
            i(a.width),
        ],
        "segsum",
    )
}

/// Layer `l` forward on `rows` rows: `y = act(b + x W)`.
#[allow(clippy::too_many_arguments)]
fn layer_forward(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    bufs: &Buffers,
    params: u64,
    act: usize,
    l: usize,
    x: u64,
    y: u64,
) -> Result<(), String> {
    let shape = net.layers[l];
    let rows = geo.rows(shape.rows);
    if rows == 0 {
        return Ok(());
    }
    let w = params + 4 * net.off[l] as u64;
    let b = w + 4 * (shape.k * shape.n) as u64;
    let row_sub = geo.row_sub(shape.rows);
    if shape.n == 1 {
        return launch(
            s,
            &k.fwd_col,
            grid1(rows, 128),
            &[
                p(x),
                i(rows),
                i(shape.k),
                p(w),
                p(b),
                p(y),
                p(row_sub),
                p(bufs.bad),
            ],
            "forward column",
        );
    }
    let a = if shape.tanh { act } else { 0 };
    launch(
        s,
        &k.fwd_tile,
        LaunchConfig {
            grid_dim: (rows.div_ceil(64) as u32, (net.hidden / 64) as u32, 1),
            block_dim: (256, 1, 1),
            shared_mem_bytes: 0,
        },
        &[
            p(x),
            i(rows),
            i(shape.k),
            p(w),
            p(b),
            p(y),
            i(a),
            p(row_sub),
            p(bufs.bad),
        ],
        "forward tile",
    )
}

/// The chunk forward with its tape (F1-F4, P1-P3).
fn forward(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    b: &Buffers,
    params: u64,
    act: usize,
) -> Result<(), String> {
    let h = net.hidden;
    let e = net.emb;
    let k0 = net.layers[0].k;
    let k2 = net.layers[2].k;
    let k6 = net.layers[6].k;
    let k8 = net.layers[8].k;
    let k10 = net.layers[10].k;
    let embedding = params + 4 * net.dense() as u64;
    unsafe {
        cudarc::driver::result::memset_d8_async(b.bad, 0, 4 * geo.s, s.cu_stream())
            .map_err(err("flags"))?;
    }
    let fwd = |l: usize, x: u64, y: u64| layer_forward(s, k, net, geo, b, params, act, l, x, y);
    // Objects: features, then the token's embedding row (token 0 reads the +0 row).
    gather(s, k, b.x0, k0, 0, geo.obj_f, D_OBJ, 0, D_OBJ, geo.no)?;
    gather(s, k, b.x0, k0, D_OBJ, embedding, e, geo.card, e, geo.no)?;
    fwd(0, b.x0, b.obj_h1)?;
    fwd(1, b.obj_h1, b.obj_base)?;
    // Edges: features, source object, target object.
    gather(s, k, b.x2, k2, 0, geo.edge_f, D_EDGE, 0, D_EDGE, geo.ne)?;
    gather(s, k, b.x2, k2, D_EDGE, b.obj_base, h, geo.esrc, h, geo.ne)?;
    gather(
        s,
        k,
        b.x2,
        k2,
        D_EDGE + h,
        b.obj_base,
        h,
        geo.etgt,
        h,
        geo.ne,
    )?;
    fwd(2, b.x2, b.edge_h1)?;
    fwd(3, b.edge_h1, b.edge_h)?;
    // Node update input: object base, then the edge pool (P1, pass-major).
    gather(s, k, b.x4, 2 * h, 0, b.obj_base, h, 0, h, geo.no)?;
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.x4,
            ld_o: 2 * h,
            ocol: h,
            starts: geo.edge_start,
            list: geo.edge_fwd,
            shift: 1,
            src: b.edge_h,
            ld_s: h,
            n_dest: geo.no,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    fwd(4, b.x4, b.node_h1)?;
    fwd(5, b.node_h1, b.obj_hidden)?;
    // State input: state, then the 20 group pools (P2).
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.x6,
            ld_o: k6,
            ocol: D_STATE,
            dpr: GROUPS,
            starts: geo.group_start,
            list: geo.group_list,
            src: b.obj_hidden,
            ld_s: h,
            n_dest: geo.s * GROUPS,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    gather(s, k, b.x6, k6, 0, geo.state_f, D_STATE, 0, D_STATE, geo.s)?;
    fwd(6, b.x6, b.state_h1)?;
    fwd(7, b.state_h1, b.state_hidden)?;
    // Refs: features, then the referenced object's hidden row.
    gather(s, k, b.x8, k8, 0, geo.ref_f, D_REF, 0, D_REF, geo.nr)?;
    gather(s, k, b.x8, k8, D_REF, b.obj_hidden, h, geo.rnode, h, geo.nr)?;
    fwd(8, b.x8, b.ref_h1)?;
    fwd(9, b.ref_h1, b.ref_h)?;
    // Actions: features, then the ref pool (P3).
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.x10,
            ld_o: k10,
            ocol: D_ACT,
            starts: geo.ref_pool_start,
            list: geo.ref_pool_list,
            src: b.ref_h,
            ld_s: h,
            n_dest: geo.na,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    gather(s, k, b.x10, k10, 0, geo.act_f, D_ACT, 0, D_ACT, geo.na)?;
    fwd(10, b.x10, b.act_h1)?;
    fwd(11, b.act_h1, b.act_h)?;
    // Scorer input: the substep's state hidden row, then the action row.
    gather(
        s,
        k,
        b.x12,
        2 * h,
        0,
        b.state_hidden,
        h,
        geo.sub_act,
        h,
        geo.na,
    )?;
    gather(s, k, b.x12, 2 * h, h, b.act_h, h, 0, h, geo.na)?;
    fwd(12, b.x12, b.scorer_h)?;
    fwd(13, b.scorer_h, b.logits)?;
    fwd(14, b.state_hidden, b.value_h)?;
    fwd(15, b.value_h, b.values)
}

/// Layer `l` backward: dZ, then dX from `grad_begin`, then the per-leaf dW
/// and bias chains into `partial`.
#[allow(clippy::too_many_arguments)]
fn layer_backward(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    b: &Buffers,
    params: u64,
    l: usize,
    x: u64,
    y: u64,
    dy: u64,
    ld_y: usize,
    dx: u64,
) -> Result<(), String> {
    let shape = net.layers[l];
    let (kk, n) = (shape.k, shape.n);
    let rows = geo.rows(shape.rows);
    let w = params + 4 * net.off[l] as u64;
    let leaf_start = geo.leaf[shape.rows as usize];
    let dense = net.dense() as u64;
    let off = net.off[l] as u64;
    let mut dz = dy;
    if rows > 0 && (shape.tanh || ld_y != n) {
        launch(
            s,
            &k.dz,
            grid1(rows * n, 256),
            &[
                p(dy),
                i(ld_y),
                p(y),
                p(b.dz),
                i(rows),
                i(n),
                i(usize::from(shape.tanh)),
            ],
            "dz",
        )?;
        dz = b.dz;
    }
    let kbeg = shape.grad_begin;
    if rows > 0 && dx != 0 {
        if n == 1 {
            launch(
                s,
                &k.dx_col,
                grid1(rows * (kk - kbeg), 256),
                &[p(dz), i(rows), p(w + 4 * kbeg as u64), i(kk - kbeg), p(dx)],
                "dx column",
            )?;
        } else {
            launch(
                s,
                &k.dx_tile,
                LaunchConfig {
                    grid_dim: (rows.div_ceil(64) as u32, (kk - kbeg).div_ceil(64) as u32, 1),
                    block_dim: (256, 1, 1),
                    shared_mem_bytes: 0,
                },
                &[p(dz), i(rows), p(w), i(kk), i(kbeg), p(dx)],
                "dx tile",
            )?;
        }
    }
    // Leaf partials are written for every leaf, rows or not (+0 without rows).
    if n == 1 {
        let reverse = usize::from(l == 13);
        launch(
            s,
            &k.dw_leaf_col,
            grid1(geo.leaves * (kk + 1), 128),
            &[
                p(x),
                i(kk),
                p(dz),
                p(leaf_start),
                i(geo.leaves),
                dense,
                off,
                p(b.partial),
                i(reverse),
                p(geo.act_off),
                i(geo.s),
            ],
            "dw column",
        )
    } else {
        let ot = if net.hidden < 128 { net.hidden } else { 128 };
        launch(
            s,
            &k.dw_leaf_tile,
            LaunchConfig {
                grid_dim: (
                    kk.div_ceil(64) as u32,
                    geo.leaves as u32,
                    (net.hidden / ot) as u32,
                ),
                block_dim: (256, 1, 1),
                shared_mem_bytes: 0,
            },
            &[p(x), i(kk), p(dz), p(leaf_start), dense, off, p(b.partial)],
            "dw tile",
        )?;
        launch(
            s,
            &k.dw_bias_leaf,
            grid1(geo.leaves * net.hidden, 128),
            &[
                p(dz),
                p(leaf_start),
                i(geo.leaves),
                i(kk),
                dense,
                off,
                p(b.partial),
            ],
            "dw bias",
        )
    }
}

/// The chunk backward (B1-B3 with the spec's D1 and D2 orders).
fn backward(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    b: &Buffers,
    params: u64,
) -> Result<(), String> {
    let h = net.hidden;
    let back =
        |l, x, y, dy, ld_y, dx| layer_backward(s, k, net, geo, b, params, l, x, y, dy, ld_y, dx);
    // Value head, then scorer.
    back(15, b.value_h, b.values, b.dvalues, 1, b.d_value_h)?;
    back(14, b.state_hidden, b.value_h, b.d_value_h, h, b.d_sh_value)?;
    back(13, b.scorer_h, b.logits, b.dlogits, 1, b.d_scorer_h)?;
    back(12, b.x12, b.scorer_h, b.d_scorer_h, h, b.dx12)?;
    // d_state_hidden = (+0, then the substep's action rows in order) + the value term.
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.d_state_hidden,
            ld_o: h,
            starts: geo.act_off,
            src: b.dx12,
            ld_s: 2 * h,
            post: b.d_sh_value,
            n_dest: geo.s,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    // Actions (d_act_h is the scorer input's second half), then refs.
    back(
        11,
        b.act_h1,
        b.act_h,
        b.dx12 + 4 * h as u64,
        2 * h,
        b.d_act_h1,
    )?;
    back(10, b.x10, b.act_h1, b.d_act_h1, h, b.dx10)?;
    gather(s, k, b.d_ref_h, h, 0, b.dx10, h, geo.ract, h, geo.nr)?;
    back(9, b.ref_h1, b.ref_h, b.d_ref_h, h, b.d_ref_h1)?;
    back(8, b.x8, b.ref_h1, b.d_ref_h1, h, b.dx8)?;
    // State.
    back(
        7,
        b.state_h1,
        b.state_hidden,
        b.d_state_hidden,
        h,
        b.d_state_h1,
    )?;
    back(6, b.x6, b.state_h1, b.d_state_h1, h, b.dx6)?;
    // D1: d_obj_hidden = (+0, then the refs naming the object in ref order) + the group term.
    if geo.no > 0 {
        launch(
            s,
            &k.group_grad,
            grid1(geo.no * h, 256),
            &[
                p(b.group_term),
                p(b.dx6),
                p(geo.sub_obj),
                p(geo.group),
                i(geo.no),
            ],
            "group grad",
        )?;
    }
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.d_obj_hidden,
            ld_o: h,
            starts: geo.ref_node_start,
            list: geo.ref_node_list,
            src: b.dx8,
            ld_s: h,
            post: b.group_term,
            n_dest: geo.no,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    // Node update, then edges.
    back(5, b.node_h1, b.obj_hidden, b.d_obj_hidden, h, b.d_node_h1)?;
    back(4, b.x4, b.node_h1, b.d_node_h1, h, b.dx4)?;
    if geo.ne > 0 {
        launch(
            s,
            &k.edge_dh,
            grid1(geo.ne * h, 256),
            &[p(b.d_edge_h), p(b.dx4), p(geo.esrc), p(geo.etgt), i(geo.ne)],
            "edge dh",
        )?;
    }
    back(3, b.edge_h1, b.edge_h, b.d_edge_h, h, b.d_edge_h1)?;
    back(2, b.x2, b.edge_h1, b.d_edge_h1, h, b.dx2)?;
    // D2: d_obj_base = node1's base-half gradient, then edge by edge the
    // source part and the target part (interleaved backward CSR).
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.d_obj_base,
            ld_o: h,
            starts: geo.edge_start,
            list: geo.edge_bwd,
            shift: 1,
            alt_col: h,
            src: b.dx2,
            ld_s: 2 * h,
            init: b.dx4,
            ld_i: 2 * h,
            n_dest: geo.no,
            width: h,
            ..SegSumV2::default()
        },
    )?;
    // Objects; the embedding columns' gradient feeds the card tree.
    back(1, b.obj_h1, b.obj_base, b.d_obj_base, h, b.d_obj_h1)?;
    back(0, b.x0, b.obj_h1, b.d_obj_h1, h, b.dx0)
}

/// The chunk's leaf tree to its root: dense partials, then the card rows.
fn reduce(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    b: &Buffers,
    root: u64,
    tree_done: bool,
) -> Result<(), String> {
    let dense = net.dense();
    if !tree_done {
        launch(
            s,
            &k.tree,
            grid1(dense, 256),
            &[p(b.partial), dense as u64, i(geo.leaves), dense as u64],
            "leaf tree",
        )?;
    }
    unsafe {
        cudarc::driver::result::memcpy_dtod_async(root, b.partial, 4 * dense, s.cu_stream())
            .map_err(err("chunk root"))?;
        cudarc::driver::result::memset_d8_async(
            root + 4 * dense as u64,
            0,
            4 * (net.total - dense),
            s.cu_stream(),
        )
        .map_err(err("chunk root"))?;
    }
    if geo.nseg == 0 {
        return Ok(());
    }
    let e = net.emb;
    segsum(
        s,
        k,
        SegSumV2 {
            out: b.segval,
            ld_o: e,
            starts: geo.seg_start,
            list: geo.seg_occ,
            src: b.dx0,
            ld_s: e,
            n_dest: geo.nseg,
            width: e,
            ..SegSumV2::default()
        },
    )?;
    launch(
        s,
        &k.emb_tree,
        grid1(geo.ntok * e, 128),
        &[
            p(b.segval),
            p(geo.seg_leaf),
            p(geo.tok_seg),
            p(geo.tok_id),
            i(geo.ntok),
            i(geo.leaves),
            p(root + 4 * dense as u64),
        ],
        "embedding tree",
    )
}

// ---------------------------------------------------------- qualification

type CardRowsV2 = std::collections::BTreeMap<u32, Vec<f32>>;

/// One node's witness line (`fixed_tree_backward_v1::witness_v1`'s format):
/// per layer the SHA-256 of the weight in manifest order (`[out][in]`) and
/// then the bias, and one over the card rows (token as u32 LE, then values).
fn witness_line(
    net: &NetShapeV2,
    pass: &str,
    level: usize,
    node: usize,
    dense: &[f32],
    rows: &CardRowsV2,
) -> String {
    let mut digests = Vec::with_capacity(LAYERS + 1);
    // Subnormal values per digest (W3 subnormal evidence; digests unchanged).
    let mut subnormal = vec![0usize; LAYERS + 1];
    for (l, shape) in net.layers.iter().enumerate() {
        let base = net.off[l];
        let mut hash = Sha256::new();
        for o in 0..shape.n {
            for k in 0..shape.k {
                let value = dense[base + k * shape.n + o];
                hash.update(value.to_bits().to_le_bytes());
                subnormal[l] += usize::from(value.is_subnormal());
            }
        }
        for o in 0..shape.n {
            let value = dense[base + shape.k * shape.n + o];
            hash.update(value.to_bits().to_le_bytes());
            subnormal[l] += usize::from(value.is_subnormal());
        }
        digests.push(hex(&hash.finalize()));
    }
    let mut hash = Sha256::new();
    for (token, row) in rows {
        hash.update(token.to_le_bytes());
        for value in row {
            hash.update(value.to_bits().to_le_bytes());
            subnormal[LAYERS] += usize::from(value.is_subnormal());
        }
    }
    digests.push(hex(&hash.finalize()));
    serde_json::json!({
        "pass": pass, "level": level, "node": node, "digests": digests, "card_rows": rows.len(),
        "subnormal_by_digest": subnormal,
    })
    .to_string()
}

/// Two nodes' card rows combined as the CPU tree combines them: rows both
/// hold are added (left first), a row only one holds is carried.
fn combine_rows(left: &CardRowsV2, right: Option<&CardRowsV2>) -> CardRowsV2 {
    let mut out = left.clone();
    if let Some(right) = right {
        for (token, row) in right {
            match out.get_mut(token) {
                Some(sum) => {
                    for (a, b) in sum.iter_mut().zip(row) {
                        *a += *b;
                    }
                }
                None => {
                    out.insert(*token, row.clone());
                }
            }
        }
    }
    out
}

fn download_f32(s: &Arc<CudaStream>, src: u64, len: usize) -> Result<Vec<f32>, String> {
    let mut host = vec![0.0f32; len];
    if len > 0 {
        unsafe { cudarc::driver::result::memcpy_dtoh_async(&mut host[..], src, s.cu_stream()) }
            .map_err(err("witness download"))?;
        s.synchronize().map_err(err("witness download"))?;
    }
    Ok(host)
}

fn download_i32(s: &Arc<CudaStream>, src: u64, len: usize) -> Result<Vec<i32>, String> {
    let mut host = vec![0i32; len];
    if len > 0 {
        unsafe { cudarc::driver::result::memcpy_dtoh_async(&mut host[..], src, s.cu_stream()) }
            .map_err(err("witness download"))?;
        s.synchronize().map_err(err("witness download"))?;
    }
    Ok(host)
}

/// The chunk's leaves and in-chunk levels, witnessed: the leaf tree runs one
/// level per launch (the same operations as `b2_tree`), each level's nodes
/// are read back, and the card rows are combined on the host. Returns the
/// chunk's tokens. Global node indices: level `l` node `j` of chunk `c` is
/// `c * (chunk_leaves >> l) + j`.
#[allow(clippy::too_many_arguments)]
fn witness_chunk(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    geo: &Geometry,
    b: &Buffers,
    chunk: usize,
    chunk_leaves: usize,
    pass: &str,
    lines: &mut Vec<String>,
) -> Result<Vec<u32>, String> {
    let dense = net.dense();
    let e = net.emb;
    s.synchronize().map_err(err("witness"))?;
    // The leaves' card rows, from the per-(token, leaf) segment sums.
    let tok_seg = download_i32(s, geo.tok_seg, geo.ntok + 1)?;
    let tok_id = download_i32(s, geo.tok_id, geo.ntok)?;
    let seg_leaf = download_i32(s, geo.seg_leaf, geo.nseg)?;
    // `reduce` fills the segment sums too; the same kernel runs here first
    // (same inputs, same bits) so the leaves' rows can be read back.
    if geo.nseg > 0 {
        segsum(
            s,
            k,
            SegSumV2 {
                out: b.segval,
                ld_o: e,
                starts: geo.seg_start,
                list: geo.seg_occ,
                src: b.dx0,
                ld_s: e,
                n_dest: geo.nseg,
                width: e,
                ..SegSumV2::default()
            },
        )?;
    }
    let segval = download_f32(s, b.segval, geo.nseg * e)?;
    let mut rows: Vec<CardRowsV2> = vec![CardRowsV2::new(); geo.leaves];
    for t in 0..geo.ntok {
        for seg in tok_seg[t] as usize..tok_seg[t + 1] as usize {
            rows[seg_leaf[seg] as usize]
                .insert(tok_id[t] as u32, segval[seg * e..(seg + 1) * e].to_vec());
        }
    }
    for (l, leaf_rows) in rows.iter().enumerate() {
        let node = download_f32(s, b.partial + 4 * (l * dense) as u64, dense)?;
        lines.push(witness_line(
            net,
            pass,
            0,
            chunk * chunk_leaves + l,
            &node,
            leaf_rows,
        ));
    }
    let levels = chunk_leaves.trailing_zeros() as usize;
    let mut count = geo.leaves;
    for level in 1..=levels {
        let stride = 1usize << (level - 1);
        if stride < geo.leaves {
            launch(
                s,
                &k.tree_level,
                grid1(dense, 256),
                &[
                    p(b.partial),
                    dense as u64,
                    i(geo.leaves),
                    dense as u64,
                    i(stride),
                ],
                "witness leaf level",
            )?;
        }
        let next = count.div_ceil(2);
        let mut combined = Vec::with_capacity(next);
        for j in 0..next {
            let left = &rows[2 * j];
            combined.push(combine_rows(left, rows.get(2 * j + 1)));
        }
        rows = combined;
        count = next;
        for (j, node_rows) in rows.iter().enumerate() {
            let position = j << level;
            let node = download_f32(s, b.partial + 4 * (position * dense) as u64, dense)?;
            lines.push(witness_line(
                net,
                pass,
                level,
                chunk * (chunk_leaves >> level) + j,
                &node,
                node_rows,
            ));
        }
    }
    // The host's level-m card rows, for the chunk-root cross-check.
    let tokens: Vec<u32> = tok_id.iter().map(|&t| t as u32).collect();
    let expected = rows.into_iter().next().unwrap_or_default();
    lines.push(
        serde_json::json!({
            "pass": pass, "check": "host-card-rows", "chunk": chunk,
            "rows": expected.len(),
            "sha256": hex(&Sha256::digest(
                expected.iter().flat_map(|(t, row)| {
                    t.to_le_bytes().into_iter().chain(row.iter().flat_map(|v| v.to_bits().to_le_bytes()))
                }).collect::<Vec<u8>>()
            )),
        })
        .to_string(),
    );
    Ok(tokens)
}

/// The device's chunk root (level m): its dense part and its card rows for
/// the chunk's tokens, as written by `b2_emb_tree`. The comparison checks it
/// against the host's level-m line of the same node.
#[allow(clippy::too_many_arguments)]
fn witness_chunk_root(
    s: &Arc<CudaStream>,
    net: &NetShapeV2,
    root: u64,
    chunk: usize,
    level_m: usize,
    pass: &str,
    lines: &mut Vec<String>,
    tokens: &[u32],
) -> Result<(), String> {
    s.synchronize().map_err(err("witness"))?;
    let all = download_f32(s, root, net.total)?;
    let dense = net.dense();
    let e = net.emb;
    let rows: CardRowsV2 = tokens
        .iter()
        .map(|&t| {
            (
                t,
                all[dense + t as usize * e..dense + (t as usize + 1) * e].to_vec(),
            )
        })
        .collect();
    let mut line: serde_json::Value = serde_json::from_str(&witness_line(
        net,
        pass,
        level_m,
        chunk,
        &all[..dense],
        &rows,
    ))
    .expect("json");
    line["source"] = serde_json::json!("device-chunk-root");
    lines.push(line.to_string());
    Ok(())
}

/// The tree over the chunk roots, one level per launch, every node read back.
#[allow(clippy::too_many_arguments)]
fn witness_roots(
    s: &Arc<CudaStream>,
    k: &KernelsV2,
    net: &NetShapeV2,
    roots: u64,
    chunks: usize,
    level_m: usize,
    pass: &str,
    lines: &mut Vec<String>,
    chunk_tokens: &[Vec<u32>],
) -> Result<(), String> {
    let total = net.total;
    let dense = net.dense();
    let e = net.emb;
    let mut tokens: Vec<std::collections::BTreeSet<u32>> = chunk_tokens
        .iter()
        .map(|t| t.iter().copied().collect())
        .collect();
    let mut stride = 1usize;
    let mut level = level_m;
    while stride < chunks {
        launch(
            s,
            &k.tree_level,
            grid1(total, 256),
            &[p(roots), total as u64, i(chunks), total as u64, i(stride)],
            "witness root level",
        )?;
        level += 1;
        let next = tokens.len().div_ceil(2);
        tokens = (0..next)
            .map(|j| {
                let mut set = tokens[2 * j].clone();
                if let Some(right) = tokens.get(2 * j + 1) {
                    set.extend(right);
                }
                set
            })
            .collect();
        for (j, set) in tokens.iter().enumerate() {
            let position = j * 2 * stride;
            let node = download_f32(s, roots + 4 * (position * total) as u64, total)?;
            let rows: CardRowsV2 = set
                .iter()
                .map(|&t| {
                    (
                        t,
                        node[dense + t as usize * e..dense + (t as usize + 1) * e].to_vec(),
                    )
                })
                .collect();
            lines.push(witness_line(net, pass, level, j, &node[..dense], &rows));
        }
        stride *= 2;
    }
    Ok(())
}

#[cfg(test)]
mod identity_tests_v1 {
    use super::*;

    /// Astra round 3, finding 5: only complete identities qualify. The
    /// driver release must be version-shaped, and the NVRTC identity must
    /// carry a CL build ID with digits and a version-shaped V version. The
    /// NVRTC check runs first in `check_cubin_v1`, before the mode is read,
    /// so `cubin` and `cubin-qualify` both refuse.
    #[test]
    fn incomplete_cubin_identities_are_refused() {
        for good in ["610.88", "535.104.05", "12.8.61"] {
            assert!(version_shaped_v1(good), "{good}");
        }
        for bad in [
            "", ".", "..", "610", "610.", ".88", "610..88", "610.88a", "v610.88", " 610.88",
        ] {
            assert!(!version_shaped_v1(bad), "{bad:?}");
        }
        let full = "Compiler Build ID: CL-35404655; Cuda compilation tools, release 12.8, V12.8.61";
        assert!(complete_nvrtc_build_v1(full).is_ok());
        for bad in [
            "unknown",
            "Compiler Build ID: CL-35404655",
            "Cuda compilation tools, release 12.8, V12.8.61",
            "Compiler Build ID: ; Cuda compilation tools, release 12.8, V12.8.61",
            "Compiler Build ID: CL-; Cuda compilation tools, release 12.8, V12.8.61",
            "Compiler Build ID: CL-3540x655; Cuda compilation tools, release 12.8, V12.8.61",
            "Compiler Build ID: 35404655; Cuda compilation tools, release 12.8, V12.8.61",
            "Compiler Build ID: CL-35404655; Cuda compilation tools, release 12.8, V",
            "Compiler Build ID: CL-35404655; Cuda compilation tools, release 12.8, V..",
            "Compiler Build ID: CL-35404655; Cuda compilation tools, release 12.8, V12",
            "Compiler Build ID: CL-35404655; Cuda compilation tools, release , V12.8.61",
        ] {
            assert!(complete_nvrtc_build_v1(bad).is_err(), "{bad}");
            assert!(
                check_cubin_v1("x", "p", (8, 9), bad, 13030, "c").is_err(),
                "{bad}"
            );
        }
    }

    /// The lead's ruling R7-3: the approved table holds exactly the four
    /// production tuples (847b89ef); cubin mode accepts each, and refuses
    /// each with any one field changed.
    #[test]
    fn cubin_mode_accepts_exactly_the_approved_tuples() {
        let names: Vec<&str> = APPROVED_CUBINS_V1.iter().map(|a| a.what).collect();
        assert_eq!(
            names,
            [
                "resident helper",
                "learner hidden 64",
                "learner hidden 128",
                "device loss"
            ]
        );
        let changed = |hex: &str| {
            let mut out = hex[..hex.len() - 1].to_owned();
            out.push(if hex.ends_with('0') { '1' } else { '0' });
            out
        };
        for a in APPROVED_CUBINS_V1 {
            assert!(
                version_shaped_v1(a.driver_release)
                    && complete_nvrtc_build_v1(a.nvrtc_build).is_ok()
            );
            for hex in [a.program_sha256, a.cubin_sha256] {
                assert!(
                    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
                    "{hex}"
                );
            }
            let tuple = CubinTupleV1 {
                what: a.what,
                arch: a.arch,
                driver_version: a.driver_version,
                driver_release: a.driver_release,
                nvrtc_build: a.nvrtc_build,
                program_sha256: a.program_sha256,
                cubin_sha256: a.cubin_sha256,
            };
            assert!(cubin_decision_v1("cubin", &tuple).is_ok(), "{}", a.what);
            let what = format!("{} (changed)", a.what);
            let (program, cubin) = (changed(a.program_sha256), changed(a.cubin_sha256));
            let nvrtc =
                "Compiler Build ID: CL-35404656; Cuda compilation tools, release 12.8, V12.8.61";
            let variants = [
                CubinTupleV1 {
                    what: &what,
                    ..tuple
                },
                CubinTupleV1 {
                    arch: "sm_90",
                    ..tuple
                },
                CubinTupleV1 {
                    driver_version: a.driver_version + 1,
                    ..tuple
                },
                CubinTupleV1 {
                    driver_release: "610.89",
                    ..tuple
                },
                CubinTupleV1 {
                    nvrtc_build: nvrtc,
                    ..tuple
                },
                CubinTupleV1 {
                    program_sha256: &program,
                    ..tuple
                },
                CubinTupleV1 {
                    cubin_sha256: &cubin,
                    ..tuple
                },
            ];
            for (field, variant) in variants.iter().enumerate() {
                assert!(
                    cubin_decision_v1("cubin", variant).is_err(),
                    "{} field {field}",
                    a.what
                );
            }
        }
    }
}
