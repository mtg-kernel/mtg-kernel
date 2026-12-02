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
//! **One update in flight.** `begin_update_v1` gives the calling thread a
//! lease and refuses a second caller while one is held. The resident state
//! check, Adam's candidate, the download witness and promotion each refuse a
//! thread that does not hold the lease, so no other update can replace the
//! predecessor, the gradient roots or the candidate between the backward
//! pass, Adam and promotion. The caller holds the lease until its update
//! returns.
//!
//! **Candidate isolation.** Adam writes the candidate into a buffer of its
//! own. The resident copy changes only at promotion (`promote_v1`), which the
//! caller runs after the durable commit marker, with the state it read back
//! from the committed checkpoint. Promotion compares 64-bit witnesses of the
//! device candidate's three sections with those of the committed tensors,
//! then swaps the buffers and sets the new token.
//!
//! **The witnesses detect corruption; they are not a proof of equality.**
//! Each is a 64-bit sum over one section, so a mismatch shows an altered or
//! misplaced buffer, but equal witnesses do not prove equal bytes. Exactness
//! rests on the committed-bytes comparisons (CPU v2 against the resident
//! GPU: checkpoint, state and logits digests), never on a witness. Witnesses
//! run after every upload (before first use), before every reuse, after the
//! candidate download and at promotion.
//!
//! **Invalidation.** A device error, an allocation failure, a failed
//! witness or a failed validation drops the resident copy and the candidate
//! (`invalidate_v1`): the next update reloads from the host's durable
//! checkpoint. A device error, during promotion too, also marks the device
//! lost, and the next use rebuilds it (every buffer, stream and the context
//! released, then opened again). Nothing is retried in place.
//!
//! **Records.** Resident-execution events go to stderr
//! (`BATCHED_V2_RESIDENT {json}`) and, when `MTG_GPU_BATCHED_RESIDENT_LOG`
//! names a file, to that JSON-lines file. The install opens the file and
//! keeps the handle, and refuses a destination under the run root (checked
//! on the path, case-insensitively on Windows, and on the opened file's real
//! path). The records never enter a checkpoint, a committed record or the
//! run identity.
//!
//! **Fault cases** (tests and builds with `gpu-exact-fault-injection-v1`
//! only; other builds compile no trap kernel):
//! `MTG_KERNEL_GPU_BATCHED_FAULT=SITE@STEP` makes SITE fail once in this
//! process, at the update whose predecessor Adam step is STEP. Sites here:
//! `trap-compute`, `trap-copy` (a device trap on that stream, reported at a
//! later synchronization), `oom` (a real oversized allocation at the
//! residency check), `upload` (one bit of the freshly uploaded state altered
//! on the device), `witness` (one bit of the downloaded candidate altered),
//! `reset` (the device rebuilt before the update). The step and the update
//! executor add `validation`, `fail-before-marker`, `fail-before-promotion`,
//! `exit-before-marker`, `exit-before-promotion` and `exit-after-marker`.

use super::*;
use cudarc::nvrtc::compile_ptx_with_opts as compile_aux_ptx;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const AUX_SOURCE: &str = include_str!("resident_v2.cu");
/// The fault cases' trap kernel. Its text follows `AUX_SOURCE`, and only
/// builds with the fault cases compile it into the helper program.
#[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
const AUX_TRAP_SOURCE: &str = include_str!("resident_trap_v2.cu");

/// The helper program's source: the witness kernel, and in builds with the
/// fault cases the trap kernel (together, the M1 r1 helper text).
#[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
fn aux_source() -> String {
    format!("{AUX_SOURCE}{AUX_TRAP_SOURCE}")
}

/// The helper program's source: the witness kernel only (no trap kernel
/// outside builds with the fault cases).
#[cfg(not(any(test, feature = "gpu-exact-fault-injection-v1")))]
fn aux_source() -> String {
    AUX_SOURCE.to_owned()
}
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
    /// Upload witnesses: the device copy checked right after each reload.
    pub(crate) upload_witnesses: u64,
    /// Device-to-host bytes of the downloaded candidates (θ, m and v).
    pub(crate) candidate_download_bytes: u64,
    /// Device-to-host bytes of witness results (24 per check).
    pub(crate) witness_download_bytes: u64,
    pub(crate) faults_fired: Vec<String>,
}

/// The device side of the resident helpers: one small program.
pub(super) struct AuxV2 {
    witness: CudaFunction,
    #[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
    trap: CudaFunction,
    out: CudaSlice<u64>,
    program_sha256: String,
    ptx_sha256: String,
    nvrtc_build: String,
    cubin_sha256: Option<String>,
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

// ------------------------------------------------------------ one update in flight

/// The resident update in flight, if any: the thread that began it and its
/// lease's serial. The device mutex is released between the backward pass,
/// Adam and promotion, so this, not that mutex, keeps a second update out.
static IN_FLIGHT: Mutex<Option<InFlightV2>> = Mutex::new(None);
static LEASE_SERIAL: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct InFlightV2 {
    thread: std::thread::ThreadId,
    serial: u64,
}

/// A resident update's lease, from `begin_update_v1` until the update
/// returns (after promotion, or on any failure). Dropping it ends the update
/// in flight; the caller keeps it for the whole update.
#[must_use = "dropping the lease ends the resident update in flight"]
#[derive(Debug)]
pub(crate) struct ResidentLeaseV1 {
    serial: u64,
}

impl Drop for ResidentLeaseV1 {
    fn drop(&mut self) {
        let mut slot = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|held| held.serial == self.serial) {
            *slot = None;
        }
    }
}

/// Makes the calling thread's update the one in flight, or refuses: while a
/// lease is held, a second caller (on any thread) is refused, not queued.
fn acquire_lease_v1() -> Result<ResidentLeaseV1, String> {
    let mut slot = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(held) = slot.as_ref() {
        return Err(format!(
            "a resident update is already in flight (lease {}); a second concurrent update is refused",
            held.serial
        ));
    }
    let serial = LEASE_SERIAL.fetch_add(1, Ordering::SeqCst) + 1;
    *slot = Some(InFlightV2 {
        thread: std::thread::current().id(),
        serial,
    });
    Ok(ResidentLeaseV1 { serial })
}

/// Refuses a resident step (`what`) on a thread that does not hold the
/// update in flight.
fn check_owner_v1(what: &str) -> Result<(), String> {
    let slot = IN_FLIGHT.lock().unwrap_or_else(PoisonError::into_inner);
    match slot.as_ref() {
        Some(held) if held.thread == std::thread::current().id() => Ok(()),
        Some(held) => Err(format!(
            "{what}: the resident update in flight (lease {}) belongs to another thread",
            held.serial
        )),
        None => Err(format!(
            "{what}: no resident update is in flight (begin_update_v1)"
        )),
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
    if let Some(spec) = FAULT_FOR_TEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
    {
        return Some(spec);
    }
    std::env::var("MTG_KERNEL_GPU_BATCHED_FAULT").ok()
}

/// Tests: arms (or clears) one fault case, which may fire once again.
#[cfg(test)]
pub(crate) fn set_fault_for_test(spec: Option<&str>) {
    *FAULT_FOR_TEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = spec.map(str::to_owned);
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
    event(
        "fault",
        serde_json::json!({"site": site, "predecessor_step": step}),
    );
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
    event(
        "fault",
        serde_json::json!({"site": site, "predecessor_step": step}),
    );
    if let Some(mode) = device.resident_mode.as_mut() {
        mode.log.faults_fired.push(format!("{site}@{step}"));
    }
    true
}

// ------------------------------------------------------------ records

/// The resident log the install opened and accepted (`install_resident`):
/// the open handle itself, so no later change of the pathname can redirect
/// the appends. Until then, events go to stderr only.
static RESIDENT_LOG: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// One resident event: stderr, and the accepted JSON-lines log, if any.
pub(crate) fn event(kind: &str, fields: serde_json::Value) {
    let mut record = serde_json::json!({"event": kind});
    if let (Some(target), serde_json::Value::Object(extra)) = (record.as_object_mut(), fields) {
        target.extend(extra);
    }
    let line = record.to_string();
    eprintln!("BATCHED_V2_RESIDENT {line}");
    let mut slot = RESIDENT_LOG.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(file) = slot.as_mut() {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
}

/// Whether `path` is `root` or lies under it, compared by components; on
/// Windows without regard to case, as its file names are case-insensitive.
fn under_v1(path: &Path, root: &Path) -> bool {
    let fold = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| {
                let part = c.as_os_str().to_string_lossy().into_owned();
                if cfg!(windows) {
                    part.to_lowercase()
                } else {
                    part
                }
            })
            .collect()
    };
    let (path, root) = (fold(path), fold(root));
    path.len() >= root.len() && path[..root.len()] == root[..]
}

/// Creates the resident log and keeps the handle (Astra rounds 3 and 4,
/// finding 1). The log is always a new file: an existing name is refused, so
/// the log can never be another name (a hard link) of a file already
/// written. A destination under the run root is refused twice: on the
/// pathname before anything is created (the run root resolved through its
/// longest existing ancestor, so this holds before the run directory
/// exists), and by what an open handle names (`create_validated_v1`). No
/// file is ever removed by path.
fn open_resident_log_v1(log: &Path, run_root: Option<&Path>) -> Result<std::fs::File, String> {
    if let Some(root) = run_root {
        resident_log_outside_v1(log, root)?;
    }
    create_validated_v1(log, run_root)
}

#[cfg(test)]
thread_local! {
    /// Tests: the next location lookup by handle on this thread fails.
    static FAIL_LOOKUP_FOR_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a test asked this thread's next lookup by handle to fail.
fn lookup_fails_for_test_v1() -> bool {
    #[cfg(test)]
    {
        FAIL_LOOKUP_FOR_TEST.with(|fail| fail.replace(false))
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Windows: the file is created new (`CREATE_NEW`) with append access and
/// DELETE; other handles may read and write it, but not rename or delete it,
/// while this one is open. It is marked delete-on-close at once, before
/// anything else can fail. Its location is then read from the handle
/// (`GetFinalPathNameByHandleW`) and judged, and only an accepted file has
/// the mark cleared: a refusal, a failed lookup or a failed clearing leaves
/// the mark, so the file goes with its handle.
#[cfg(windows)]
fn create_validated_v1(log: &Path, run_root: Option<&Path>) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_GENERIC_WRITE without FILE_WRITE_DATA (append only, as std's
    // append mode), FILE_READ_ATTRIBUTES, and DELETE.
    const APPEND_ONLY: u32 = 0x0012_0114;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const DELETE: u32 = 0x0001_0000;
    // FILE_SHARE_READ | FILE_SHARE_WRITE (no FILE_SHARE_DELETE).
    const SHARE_READ_WRITE: u32 = 0x1 | 0x2;
    let what = |detail: String| format!("MTG_GPU_BATCHED_RESIDENT_LOG {}: {detail}", log.display());
    let file = std::fs::OpenOptions::new()
        .append(true)
        .create_new(true)
        .access_mode(APPEND_ONLY | FILE_READ_ATTRIBUTES | DELETE)
        .share_mode(SHARE_READ_WRITE)
        .open(log)
        .map_err(|e| what(format!("{e} (the resident log must be a new file)")))?;
    if let Err(e) = delete_on_close_v1(&file, true) {
        return Err(what(format!(
            "the new file could not be marked delete-on-close ({e}); it remains"
        )));
    }
    let verdict = match run_root {
        None => Ok(()),
        Some(root) => handle_path_v1(&file).and_then(|real| final_path_outside_v1(&real, root)),
    };
    let accepted = verdict.and_then(|()| {
        delete_on_close_v1(&file, false).map_err(|e| what(format!("clearing delete-on-close: {e}")))
    });
    match accepted {
        Ok(()) => Ok(file),
        Err(error) => {
            drop(file);
            Err(format!("{error}; the new file was deleted with its handle"))
        }
    }
}

/// Sets or clears the delete-on-close mark of an open file
/// (FileDispositionInfo: the file goes when its last handle closes).
#[cfg(windows)]
fn delete_on_close_v1(file: &std::fs::File, delete: bool) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn SetFileInformationByHandle(
            file: *mut std::ffi::c_void,
            class: i32,
            info: *const std::ffi::c_void,
            size: u32,
        ) -> i32;
    }
    const FILE_DISPOSITION_INFO_CLASS: i32 = 4;
    // FILE_DISPOSITION_INFO { DeleteFile }.
    let flag = u8::from(delete);
    // SAFETY: the handle is open with DELETE access, and `info` points to a
    // one-byte FILE_DISPOSITION_INFO for the call.
    let done = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FILE_DISPOSITION_INFO_CLASS,
            (&raw const flag).cast(),
            1,
        )
    };
    if done == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(())
}

/// The open file's final path, from its handle (`GetFinalPathNameByHandleW`,
/// normalized, with the drive letter: the form `canonicalize` returns).
#[cfg(windows)]
fn handle_path_v1(file: &std::fs::File) -> Result<PathBuf, String> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetFinalPathNameByHandleW(
            file: *mut std::ffi::c_void,
            path: *mut u16,
            length: u32,
            flags: u32,
        ) -> u32;
    }
    if lookup_fails_for_test_v1() {
        return Err(
            "MTG_GPU_BATCHED_RESIDENT_LOG: the path by handle: lookup failed (test)".into(),
        );
    }
    let mut buffer = vec![0u16; 512];
    loop {
        let capacity = u32::try_from(buffer.len()).map_err(|e| e.to_string())?;
        // SAFETY: the handle is open for the call, and `buffer` holds
        // `capacity` UTF-16 units.
        let written = unsafe {
            GetFinalPathNameByHandleW(file.as_raw_handle(), buffer.as_mut_ptr(), capacity, 0)
        };
        if written == 0 {
            return Err(format!(
                "MTG_GPU_BATCHED_RESIDENT_LOG: the path by handle: {}",
                std::io::Error::last_os_error()
            ));
        }
        let written = written as usize;
        if written < buffer.len() {
            buffer.truncate(written);
            return Ok(PathBuf::from(std::ffi::OsString::from_wide(&buffer)));
        }
        // Too small: `written` is the size needed, with the terminating NUL.
        buffer.resize(written, 0);
    }
}

/// Linux: the directory of `log` is opened and held by fd, and its location,
/// read from that fd (the `/proc/self/fd` link), is judged before anything is
/// created. The file is then created unnamed in that directory (`O_TMPFILE`)
/// and named only after the check (`linkat`, which fails on an existing name:
/// create-new). On every refusal nothing was ever named, so nothing is
/// removed by path: the unnamed file goes with its descriptor. Without
/// `O_TMPFILE` (another architecture, or a file system without it) the
/// resident log is refused.
#[cfg(target_os = "linux")]
fn create_validated_v1(log: &Path, run_root: Option<&Path>) -> Result<std::fs::File, String> {
    use std::ffi::{c_char, c_int, c_uint, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};
    const AT_FDCWD: c_int = -100;
    const AT_SYMLINK_FOLLOW: c_int = 0x400;
    const O_WRONLY: c_int = 1;
    const O_CLOEXEC: c_int = 0x8_0000;
    // O_TMPFILE is __O_TMPFILE | O_DIRECTORY, whose value is per architecture
    // (libc 0.2.186).
    #[cfg(target_arch = "x86_64")]
    const O_TMPFILE: Option<c_int> = Some(0x40_0000 | 0x1_0000);
    #[cfg(target_arch = "aarch64")]
    const O_TMPFILE: Option<c_int> = Some(0x40_0000 | 0x4000);
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    const O_TMPFILE: Option<c_int> = None;
    unsafe extern "C" {
        fn openat(directory: c_int, path: *const c_char, flags: c_int, ...) -> c_int;
        fn linkat(
            old_directory: c_int,
            old_path: *const c_char,
            new_directory: c_int,
            new_path: *const c_char,
            flags: c_int,
        ) -> c_int;
    }
    let what = |detail: String| format!("MTG_GPU_BATCHED_RESIDENT_LOG {}: {detail}", log.display());
    let o_tmpfile = O_TMPFILE.ok_or_else(|| {
        what("O_TMPFILE is not known on this architecture; the resident log is refused".into())
    })?;
    let absolute = std::path::absolute(log).map_err(|e| what(e.to_string()))?;
    let (Some(parent), Some(name)) = (absolute.parent(), absolute.file_name()) else {
        return Err(what("no directory and file name".into()));
    };
    // The directory, held by fd, and its location read from that fd.
    let directory = std::fs::File::open(parent).map_err(|e| what(format!("its directory: {e}")))?;
    if !directory
        .metadata()
        .map_err(|e| what(e.to_string()))?
        .is_dir()
    {
        return Err(what("its parent is not a directory".into()));
    }
    let real = handle_path_v1(&directory)?;
    if let Some(root) = run_root {
        final_path_outside_v1(&real.join(name), root)?;
    }
    // An unnamed file in that directory.
    let here = CString::new(".").map_err(|e| what(e.to_string()))?;
    let mode: c_uint = 0o644;
    // SAFETY: the directory descriptor is open, `here` is NUL-terminated and
    // lives for the call, and `mode` is the variadic mode_t openat reads.
    let fd = unsafe {
        openat(
            directory.as_raw_fd(),
            here.as_ptr(),
            o_tmpfile | O_WRONLY | O_CLOEXEC,
            mode,
        )
    };
    if fd < 0 {
        return Err(what(format!(
            "O_TMPFILE in {}: {} (the resident log is refused)",
            real.display(),
            std::io::Error::last_os_error()
        )));
    }
    // SAFETY: `fd` is a new descriptor that nothing else owns.
    let file = unsafe { std::fs::File::from_raw_fd(fd) };
    // Named only now, create-new: linkat fails on an existing name.
    let source = CString::new(format!("/proc/self/fd/{fd}")).map_err(|e| what(e.to_string()))?;
    let target = CString::new(name.as_bytes()).map_err(|e| what(e.to_string()))?;
    // SAFETY: both strings are NUL-terminated and live for the call, the
    // descriptors are open, and AT_SYMLINK_FOLLOW resolves the /proc link to
    // the unnamed file.
    let linked = unsafe {
        linkat(
            AT_FDCWD,
            source.as_ptr(),
            directory.as_raw_fd(),
            target.as_ptr(),
            AT_SYMLINK_FOLLOW,
        )
    };
    if linked != 0 {
        return Err(what(format!(
            "{} (the resident log must be a new file; nothing was named)",
            std::io::Error::last_os_error()
        )));
    }
    Ok(file)
}

/// An open file's path, from its descriptor (the `/proc/self/fd` link).
#[cfg(target_os = "linux")]
fn handle_path_v1(file: &std::fs::File) -> Result<PathBuf, String> {
    use std::os::unix::io::AsRawFd;
    if lookup_fails_for_test_v1() {
        return Err(
            "MTG_GPU_BATCHED_RESIDENT_LOG: the path by handle: lookup failed (test)".into(),
        );
    }
    let link = PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
    let path = std::fs::read_link(&link)
        .map_err(|e| format!("MTG_GPU_BATCHED_RESIDENT_LOG: the path by handle: {e}"))?;
    if !path.is_absolute() || path.to_string_lossy().ends_with(" (deleted)") {
        return Err(format!(
            "MTG_GPU_BATCHED_RESIDENT_LOG: no path by handle ({})",
            path.display()
        ));
    }
    Ok(path)
}

/// Other systems: no resident log (fail closed).
#[cfg(not(any(windows, target_os = "linux")))]
fn create_validated_v1(log: &Path, _run_root: Option<&Path>) -> Result<std::fs::File, String> {
    let _ = lookup_fails_for_test_v1();
    Err(format!(
        "MTG_GPU_BATCHED_RESIDENT_LOG {}: the resident log needs Windows or Linux",
        log.display()
    ))
}

/// `path` as an absolute path whose longest existing ancestor is
/// canonicalized, so two paths compare by what they name even when the file
/// or the run root does not exist yet.
fn absolute_v1(path: &Path) -> Result<PathBuf, String> {
    let absolute = std::path::absolute(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut existing = absolute.as_path();
    let mut rest = Vec::new();
    loop {
        if let Ok(canonical) = existing.canonicalize() {
            let mut out = canonical;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return Ok(out);
        }
        match (existing.parent(), existing.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_owned());
                existing = parent;
            }
            _ => return Ok(absolute.clone()),
        }
    }
}

/// The resident log `log` (a pathname), refused when it lies under the run
/// root `root`: the run tree holds only the run's own records.
fn resident_log_outside_v1(log: &Path, root: &Path) -> Result<PathBuf, String> {
    let log = absolute_v1(log)?;
    final_path_outside_v1(&log, root)?;
    Ok(log)
}

/// `path`, already final (absolute, links resolved: a file's path by handle,
/// used as it is), refused when it lies under the run root `root`.
fn final_path_outside_v1(path: &Path, root: &Path) -> Result<(), String> {
    let root = absolute_v1(root)?;
    if under_v1(path, &root) {
        return Err(format!(
            "MTG_GPU_BATCHED_RESIDENT_LOG {} lies under the run root {}; the resident log must be outside the run tree",
            path.display(),
            root.display()
        ));
    }
    Ok(())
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
    for value in [
        activation as u64,
        net.hidden as u64,
        net.emb as u64,
        net.total as u64,
        LEAF as u64,
    ] {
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
                format!(
                    "compute_{}{}",
                    self.compute_capability.0, self.compute_capability.1
                )
                .into_boxed_str(),
            );
            let source = aux_source();
            let options: Vec<String> = COMPILE_OPTIONS.iter().map(|s| (*s).to_owned()).collect();
            let mut h = Sha256::new();
            h.update(AUX_PROGRAM.as_bytes());
            h.update(source.as_bytes());
            for option in &options {
                h.update(option.as_bytes());
            }
            let program_sha256 = hex(&h.finalize());
            let ptx = compile_aux_ptx(
                &source,
                CompileOptions {
                    arch: Some(arch),
                    options,
                    name: Some("mtg_gpu_batched_v2_resident.cu".into()),
                    ..Default::default()
                },
            )
            .map_err(|e| format!("resident helper NVRTC: {e:?}"))?;
            let ptx_src = ptx.to_src();
            let ptx_sha256 = hex(&Sha256::digest(ptx_src.as_bytes()));
            let nvrtc_build = nvrtc_build_v1(&ptx_src);
            let (module, cubin_sha256) = if code_mode_v1()? != "ptx-jit" {
                let image = nvrtc_cubin_v1(
                    &source,
                    "mtg_gpu_batched_v2_resident.cu",
                    self.compute_capability,
                    &COMPILE_OPTIONS,
                )?;
                let cubin_sha256 = hex(&Sha256::digest(&image));
                check_cubin_v1(
                    "resident helper",
                    &program_sha256,
                    self.compute_capability,
                    &nvrtc_build,
                    self.driver_version,
                    &cubin_sha256,
                )?;
                event(
                    "helper-cubin",
                    serde_json::json!({"cubin_sha256": cubin_sha256,
                    "program_sha256": program_sha256, "nvrtc_build": nvrtc_build}),
                );
                let module = self
                    .ctx
                    .load_module(cudarc::nvrtc::Ptx::from_binary(image))
                    .map_err(err("load resident cubin"))?;
                (module, Some(cubin_sha256))
            } else {
                (
                    self.ctx
                        .load_module(ptx)
                        .map_err(err("load resident module"))?,
                    None,
                )
            };
            let witness = module
                .load_function("m1_witness")
                .map_err(err("m1_witness"))?;
            #[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
            let trap = module.load_function("m1_trap").map_err(err("m1_trap"))?;
            let out = self
                .compute
                .alloc_zeros::<u64>(3)
                .map_err(err("witness alloc"))?;
            mode.aux = Some(AuxV2 {
                witness,
                #[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
                trap,
                out,
                program_sha256,
                ptx_sha256,
                nvrtc_build,
                cubin_sha256,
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
        if let Some(mode) = self.resident_mode.as_mut() {
            mode.log.witness_download_bytes += 24;
        }
        Ok(result)
    }

    /// Builds without the fault cases have no trap kernel and no trap.
    #[cfg(not(any(test, feature = "gpu-exact-fault-injection-v1")))]
    pub(super) fn fault_trap(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// A device trap on the compute or copy stream, for the fault cases.
    #[cfg(any(test, feature = "gpu-exact-fault-injection-v1"))]
    pub(super) fn fault_trap(&mut self) -> Result<(), String> {
        let stream = if fault_held(self, "trap-compute") {
            self.compute.clone()
        } else if fault_held(self, "trap-copy") {
            self.copy.clone()
        } else {
            return Ok(());
        };
        self.aux()?;
        let aux = self
            .resident_mode
            .as_ref()
            .and_then(|m| m.aux.as_ref())
            .expect("compiled");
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
        check_owner_v1("resident state")?;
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
        let token = predecessor_token_v1(
            &expected.lineage_sha256,
            &contract,
            expected.adam_step,
            &expected.state_sha256,
        );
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
            event(
                "reuse",
                serde_json::json!({"predecessor_step": expected.adam_step,
                "token": token, "check_s": compare_s}),
            );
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
        let compute = self.compute.clone();
        let mut state = compute.clone_htod(&packed).map_err(err("state upload"))?;
        compute.synchronize().map_err(err("state upload"))?;
        self.counters.state_uploads += 1;
        self.counters.h2d_bytes += 4 * packed.len() as u64;
        if fault_held(self, "upload") {
            // Fault case: one bit of the uploaded device copy altered.
            let mut value = [0.0f32; 1];
            compute
                .memcpy_dtoh(&state.slice(7..8), &mut value)
                .map_err(err("read"))?;
            value[0] = f32::from_bits(value[0].to_bits() ^ 1);
            compute
                .memcpy_htod(&value, &mut state.slice_mut(7..8))
                .map_err(err("write"))?;
            compute.synchronize().map_err(err("sync"))?;
        }
        // The upload witness, before any use: the device copy against the
        // host's packed state (corruption detection; see the module notes).
        let written = host_witnesses(&packed);
        let uploaded = self.device_witnesses(ptr(&state, &compute), net.total)?;
        let mode = self.resident_mode.as_mut().expect("resident mode");
        mode.log.upload_witnesses += 1;
        if uploaded != written {
            return Err(format!(
                "state upload witness differs: device {uploaded:016x?}, host {written:016x?}"
            ));
        }
        self.resident = Some(ResidentV2 {
            hidden: net.hidden,
            host,
            state,
            token: Some(token.clone()),
            witness: Some(written),
        });
        let mode = self.resident_mode.as_mut().expect("resident mode");
        *mode.log.reloads.entry(reason.into()).or_default() += 1;
        mode.log.reload_bytes += 4 * packed.len() as u64;
        event(
            "reload",
            serde_json::json!({"reason": reason, "predecessor_step": expected.adam_step,
            "token": token, "bytes": 4 * packed.len(), "seconds": started.elapsed().as_secs_f64()}),
        );
        Ok(true)
    }

    /// The candidate buffer's address, allocated for `3 * total` floats.
    pub(super) fn candidate_ptr(&mut self, total: usize) -> Result<u64, String> {
        check_owner_v1("resident candidate")?;
        let compute = self.compute.clone();
        let mode = self.resident_mode.as_mut().ok_or("resident mode is off")?;
        // A candidate that was never promoted is discarded here.
        if mode.candidate_info.take().is_some() {
            mode.log.candidates_discarded += 1;
            event(
                "discard",
                serde_json::json!({"why": "a new update began before promotion"}),
            );
        }
        if mode.candidate.as_ref().is_none_or(|c| c.len() != 3 * total) {
            mode.candidate = None;
            mode.candidate = Some(
                compute
                    .alloc_zeros::<f32>(3 * total)
                    .map_err(err("candidate alloc"))?,
            );
        }
        Ok(ptr(mode.candidate.as_ref().expect("allocated"), &compute))
    }

    /// The download witness: the host copy equals the device candidate.
    pub(super) fn after_download(
        &mut self,
        net: &NetShapeV2,
        base: u64,
        candidate: &mut [f32],
    ) -> Result<(), String> {
        check_owner_v1("candidate download witness")?;
        let started = Instant::now();
        let n = net.total;
        let device = self.device_witnesses(base, n)?;
        if fault_held(self, "witness") {
            candidate[n / 2] = f32::from_bits(candidate[n / 2].to_bits() ^ 1);
        }
        let host = host_witnesses(candidate);
        let mode = self.resident_mode.as_mut().expect("resident mode");
        mode.log.download_witnesses += 1;
        mode.log.candidate_download_bytes += 4 * candidate.len() as u64;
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
        event(
            "candidate",
            serde_json::json!({"next_step": expected.adam_step + 1,
            "witness": format!("{:016x}{:016x}{:016x}", device[0], device[1], device[2]),
            "seconds": started.elapsed().as_secs_f64()}),
        );
        Ok(())
    }

    /// Promotion; an error carries whether it was a device (CUDA) error,
    /// which marks the device lost.
    fn promote(
        &mut self,
        state_sha256: &str,
        sections: [&[&[f32]]; 3],
    ) -> Result<(), (String, bool)> {
        let started = Instant::now();
        let info = self
            .resident_mode
            .as_mut()
            .and_then(|m| m.candidate_info.take())
            .ok_or_else(|| ("no verified candidate to promote".to_owned(), false))?;
        let net = NetShapeV2::new(info.hidden, info.emb);
        // The committed tensors in the device layout, and their witnesses.
        let mut committed = Vec::with_capacity(3 * net.total);
        let mut layout = Vec::new();
        for tensors in sections {
            net.to_device(tensors, &mut layout);
            committed.extend_from_slice(&layout);
        }
        if committed.len() != 3 * net.total {
            return Err((
                "committed state has another size than the candidate".to_owned(),
                false,
            ));
        }
        let host = host_witnesses(&committed);
        let base = {
            let compute = self.compute.clone();
            let mode = self.resident_mode.as_ref().expect("resident mode");
            let candidate = mode
                .candidate
                .as_ref()
                .ok_or_else(|| ("no candidate buffer".to_owned(), false))?;
            ptr(candidate, &compute)
        };
        // A CUDA failure here is a device error: the device is lost.
        let device = self
            .device_witnesses(base, net.total)
            .map_err(|error| (error, true))?;
        let mode = self.resident_mode.as_mut().expect("resident mode");
        mode.log.promotion_witnesses += 1;
        if device != host || device != info.witness {
            return Err((
                format!(
                    "promotion witness differs: device {device:016x?}, committed {host:016x?}, downloaded {:016x?}",
                    info.witness
                ),
                false,
            ));
        }
        let contract = arithmetic_contract(self.activation, &net);
        let token = predecessor_token_v1(
            &info.lineage_sha256,
            &contract,
            info.next_step,
            state_sha256,
        );
        let resident = self
            .resident
            .as_mut()
            .ok_or_else(|| ("no resident state to replace".to_owned(), false))?;
        if resident.hidden != net.hidden {
            return Err((
                "the resident state has another width than the candidate".to_owned(),
                false,
            ));
        }
        let mode = self.resident_mode.as_mut().expect("resident mode");
        let candidate = mode.candidate.as_mut().expect("checked above");
        std::mem::swap(&mut resident.state, candidate);
        resident.host = manifest_bits(sections);
        resident.token = Some(token.clone());
        resident.witness = Some(host);
        mode.log.promotions += 1;
        mode.expected = None;
        event(
            "promote",
            serde_json::json!({"step": info.next_step, "token": token,
            "state_sha256": state_sha256, "seconds": started.elapsed().as_secs_f64()}),
        );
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
        event(
            "invalidate",
            serde_json::json!({"reason": reason, "device_lost": lost}),
        );
    }
}

// ------------------------------------------------------------ entry points

/// Opens device `ordinal` for resident updates (`--gpu-batched-v2-resident`).
/// `MTG_GPU_BATCHED_RESIDENT_LOG`, when set, must name a file that does not
/// exist yet, outside `run_root` (the run's output tree), or the install is
/// refused (`open_resident_log_v1`).
pub fn install_resident(ordinal: usize, run_root: Option<&Path>) -> Result<(), String> {
    let log = match std::env::var_os("MTG_GPU_BATCHED_RESIDENT_LOG") {
        Some(path) => Some(open_resident_log_v1(Path::new(&path), run_root)?),
        None => None,
    };
    *RESIDENT_LOG.lock().unwrap_or_else(PoisonError::into_inner) = log;
    install_with(ordinal, true)
}

/// Whether the resident batched learner is installed.
pub(crate) fn resident_installed() -> bool {
    INSTALLED.get().is_some_and(|i| i.resident)
}

/// Begins a resident update: takes the update in flight for this thread
/// (a second concurrent caller is refused) and names the host's predecessor;
/// rebuilds the device first for the `reset` fault case. The caller keeps the
/// lease until its update returns.
pub(crate) fn begin_update_v1(expected: ExpectedPredecessorV2) -> Result<ResidentLeaseV1, String> {
    let lease = acquire_lease_v1()?;
    CURRENT_STEP.store(expected.adam_step, Ordering::SeqCst);
    with_device(|device| -> Result<(), String> {
        if fault_held(device, "reset") {
            device.lost = Some("fault case: device reset".into());
        }
        let mode = device
            .resident_mode
            .as_mut()
            .ok_or("resident mode is off")?;
        mode.log.updates_begun += 1;
        event(
            "begin",
            serde_json::json!({"predecessor_step": expected.adam_step,
            "state_sha256": expected.state_sha256, "lineage_sha256": expected.lineage_sha256,
            "lease": lease.serial}),
        );
        mode.expected = Some(expected);
        Ok(())
    })??;
    Ok(lease)
}

/// Promotes the verified candidate after the durable commit marker, on the
/// thread that holds the update in flight. On any failure the device is
/// invalidated, so the next update reloads; a device (CUDA) error during
/// promotion also marks the device lost.
pub(crate) fn promote_v1(state_sha256: &str, sections: [&[&[f32]]; 3]) -> Result<(), String> {
    check_owner_v1("promotion")?;
    with_device(|device| {
        let result = device.promote(state_sha256, sections);
        if let Err((error, lost)) = &result {
            device.invalidate(&format!("promotion: {error}"), *lost);
        }
        result.map_err(|(error, _)| error)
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
        "helper_nvrtc_build": mode.aux.as_ref().map(|a| a.nvrtc_build.clone()),
        "helper_cubin_sha256": mode.aux.as_ref().and_then(|a| a.cubin_sha256.clone()),
        "device_loss": mode.loss.as_ref().map(|l| serde_json::json!({"program_sha256": l.program_sha256,
            "ptx_sha256": l.ptx_sha256, "nvrtc_build": l.nvrtc_build, "cubin_sha256": l.cubin_sha256,
            "proof": l.proof})),
        "counters": {"state_uploads": device.counters.state_uploads,
            "host_to_device_bytes": device.counters.h2d_bytes,
            "device_to_host_bytes": device.counters.d2h_bytes, "updates": device.counters.updates},
    }))
}

/// Tests: a salt mixed into every lineage digest, so a run can present
/// another lineage with its bits, state and Adam step unchanged.
#[cfg(test)]
static LINEAGE_SALT_FOR_TEST: Mutex<Option<String>> = Mutex::new(None);

/// Tests: sets (or clears) the lineage salt.
#[cfg(test)]
pub(crate) fn set_lineage_salt_for_test(salt: Option<&str>) {
    *LINEAGE_SALT_FOR_TEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = salt.map(str::to_owned);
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
    #[cfg(test)]
    if let Some(salt) = LINEAGE_SALT_FOR_TEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_deref()
    {
        h.update((salt.len() as u64).to_le_bytes());
        h.update(salt.as_bytes());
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
            acc.wrapping_add(mix(
                7 ^ ((i << 32) | u64::from(values[i as usize].to_bits()))
            ))
        });
        assert_eq!(host_witness(&values, 7), expected);
        let mut altered = values;
        altered[2] = f32::from_bits(0);
        assert_ne!(host_witness(&altered, 7), expected);
        let swapped = [values[1], values[0], values[2]];
        assert_ne!(host_witness(&swapped, 7), expected);
    }

    /// M1 exit review, finding 1: two concurrent callers. Exactly one holds
    /// the update in flight and passes the owner check that guards every
    /// resident step; the other is refused at both until that lease ends.
    #[test]
    fn two_concurrent_callers_get_one_update_in_flight() {
        use std::sync::{Arc, Barrier};
        let start = Arc::new(Barrier::new(2));
        let checked = Arc::new(Barrier::new(2));
        let released = Arc::new(Barrier::new(2));
        let callers: Vec<_> = (0..2)
            .map(|_| {
                let (start, checked, released) = (
                    Arc::clone(&start),
                    Arc::clone(&checked),
                    Arc::clone(&released),
                );
                std::thread::spawn(move || {
                    start.wait();
                    let lease = acquire_lease_v1();
                    let won = lease.is_ok();
                    let owner = check_owner_v1("step").is_ok();
                    checked.wait();
                    drop(lease);
                    released.wait();
                    // Once the first lease has ended, the refused caller begins.
                    let later = won || acquire_lease_v1().is_ok();
                    (won, owner, later)
                })
            })
            .collect();
        let results: Vec<(bool, bool, bool)> =
            callers.into_iter().map(|c| c.join().unwrap()).collect();
        assert_eq!(
            results.iter().filter(|r| r.0).count(),
            1,
            "exactly one caller holds the update"
        );
        assert!(
            results.iter().all(|&(won, owner, _)| won == owner),
            "only the holder passes the owner check"
        );
        assert!(
            results.iter().all(|r| r.2),
            "the refused caller begins after the first lease ends"
        );
        assert!(IN_FLIGHT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none());
        assert!(check_owner_v1("after").is_err());
    }

    /// M1 exit review, finding 5, and Astra rounds 3 and 4, finding 1: a
    /// resident log under the run root is refused, also through `..` and
    /// before the root exists; outside it is accepted; the log is always a
    /// new file (never an existing file or another name of one); a log that
    /// its handle places under the root is refused and no file remains; and
    /// a failed lookup by handle refuses the log and leaves no file.
    #[test]
    fn a_resident_log_under_the_run_root_is_refused() {
        let base = std::env::temp_dir().join(format!("m1-resident-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("run");
        std::fs::create_dir_all(&base).unwrap();
        assert!(resident_log_outside_v1(&root.join("resident.jsonl"), &root).is_err());
        assert!(resident_log_outside_v1(&root.join("iterations").join("x.jsonl"), &root).is_err());
        std::fs::create_dir_all(&root).unwrap();
        assert!(
            resident_log_outside_v1(&root.join("..").join("run").join("x.jsonl"), &root).is_err()
        );
        assert!(resident_log_outside_v1(&base.join("resident.jsonl"), &root).is_ok());
        assert!(resident_log_outside_v1(&base.join("run-other").join("x.jsonl"), &root).is_ok());
        // Windows names are case-insensitive: another spelling of the root
        // is the root.
        if cfg!(windows) {
            assert!(resident_log_outside_v1(&base.join("RUN").join("x.jsonl"), &root).is_err());
        }
        // The kept handle: created outside the root and written; a log under
        // the root is refused before any file is created.
        let first = open_resident_log_v1(&base.join("resident.jsonl"), Some(&root));
        // Linux without O_TMPFILE (another architecture, or a file system
        // without it) refuses every log by design. The refusal names nothing,
        // and the checks below that need an accepted log do not apply.
        let no_tmpfile = cfg!(target_os = "linux")
            && matches!(&first, Err(error) if error.contains("O_TMPFILE"));
        if no_tmpfile {
            let error = first.as_ref().unwrap_err();
            assert!(!base.join("resident.jsonl").exists(), "{error}");
            assert!(open_resident_log_v1(&root.join("y.jsonl"), Some(&root)).is_err());
            assert!(!root.join("y.jsonl").exists());
            eprintln!("no O_TMPFILE here, so the acceptance checks are skipped: {error}");
            let _ = std::fs::remove_dir_all(&base);
            return;
        }
        let mut file = first.unwrap();
        use std::io::Write;
        writeln!(file, "{{}}").unwrap();
        assert!(open_resident_log_v1(&root.join("y.jsonl"), Some(&root)).is_err());
        assert!(!root.join("y.jsonl").exists());
        drop(file);
        // Create-new only: an existing file is refused, with or without a
        // run root, and so is a hard link to a file under the root (another
        // name of its bytes); neither file's bytes change.
        assert!(open_resident_log_v1(&base.join("resident.jsonl"), Some(&root)).is_err());
        assert!(open_resident_log_v1(&base.join("resident.jsonl"), None).is_err());
        std::fs::write(root.join("committed.json"), b"{}").unwrap();
        std::fs::hard_link(root.join("committed.json"), base.join("alias.jsonl")).unwrap();
        assert!(open_resident_log_v1(&base.join("alias.jsonl"), Some(&root)).is_err());
        assert_eq!(std::fs::read(root.join("committed.json")).unwrap(), b"{}");
        assert_eq!(std::fs::read(base.join("resident.jsonl")).unwrap(), b"{}\n");
        // The check by handle by itself (what a link changed after the
        // pathname check would leave): a log under the root is refused, and no
        // file remains there (Windows: deleted with its handle; Linux: never
        // named).
        assert!(create_validated_v1(&root.join("z.jsonl"), Some(&root)).is_err());
        assert!(!root.join("z.jsonl").exists());
        // A lookup by handle that fails refuses the log, and no file remains.
        FAIL_LOOKUP_FOR_TEST.with(|fail| fail.set(true));
        let refused = create_validated_v1(&base.join("q.jsonl"), Some(&root)).unwrap_err();
        assert!(refused.contains("lookup failed (test)"), "{refused}");
        assert!(!base.join("q.jsonl").exists(), "{refused}");
        // Outside the root the log is accepted, and the file stays.
        let outside = create_validated_v1(&base.join("w.jsonl"), Some(&root)).unwrap();
        drop(outside);
        assert!(base.join("w.jsonl").exists());
        let _ = std::fs::remove_dir_all(&base);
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
