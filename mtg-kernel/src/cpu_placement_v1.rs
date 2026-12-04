//! CPU placement of an ordinary training run (`--cpu-partition-v1`): an
//! execution-only process option, outside the run identity, on 64-bit Linux.
//!
//! The design is the L1 partition delta, revision 7, §3 (collab
//! `LANES/speed-lead/l1-partition-engine-20261201/L1-PARTITION-DELTA.md`),
//! approved with the L1 pipeline engine design v4. It places the threads of
//! the ordinary entry (`run_with_persistent_workers_v1` without a pool) on
//! the CPUs the process was granted, G:
//!
//! - **shared**, today's placement and the default: every thread on G at
//!   normal policy;
//! - **priority**: every thread on G, and a collection thread created while
//!   its batch is collected beside an update runs at `SCHED_IDLE`;
//! - **partition**: while a batch is collected beside an update, that
//!   batch's collection threads run on the collection set C and the learner
//!   threads on the learner set L. Whichever side finishes first hands all of
//!   G to the other (elastic endpoints).
//!
//! One process-global controller makes every change under one mutex. A run
//! attaches as its first act and detaches as its last. Every thread created
//! at a role site registers as its first statement and deregisters as its
//! last act. The overlap opens just before the helper that collects the next
//! batch starts, and closes when either side finishes.
//!
//! Placement never changes a result. No training file records it: its
//! receipt goes to stderr and to `cpu-placement-receipts/`, and the states
//! and deterministic bytes are the same in every mode (delta §5). A run's
//! receipt number is reserved when the run takes its output's writer lock,
//! and the receipt is published under it, complete, by a rename. Without
//! the option nothing here runs: no run admission, no registry and no lock
//! on any thread path.

// Off 64-bit Linux the option is refused, so only tests build a controller.
#![cfg_attr(
    not(all(target_os = "linux", target_pointer_width = "64")),
    allow(dead_code)
)]

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// The schema of the file `--cpu-partition-v1` names.
pub const SPEC_SCHEMA_V1: &str = "mtg-kernel-cpu-partition/v1";

/// The schema of a run's placement receipt.
pub const RECEIPT_SCHEMA_V1: &str = "mtg-kernel-cpu-placement-invocation-receipt/v1";

/// How receipts and timing lines name an external collector's backend: its
/// child process keeps the placement it inherited at launch.
pub const EXTERNAL_BACKEND_V1: &str = "external collector, static collection endpoints";

/// Where a run's receipts go, beside its training files.
pub const RECEIPT_DIRECTORY_V1: &str = "cpu-placement-receipts";

/// What a thread at a role site reports when the generation check refuses
/// it (delta §3.2, "Generation check"): it does no work, and its site fails.
pub(crate) const REFUSED_WORKER_V1: &str =
    "cpu placement: this thread's run has detached (a stale run generation); it does no work";

const MAX_SPEC_BYTES_V1: u64 = 64 * 1024;
/// glibc's `cpu_set_t`: 1024 CPUs in 64-bit words.
const CPU_WORDS_V1: usize = 16;
/// Linux's "no such process", which a thread that exited returns.
const ESRCH_V1: i32 = 3;
const MAX_KEPT_DEGRADATIONS_V1: usize = 256;
/// Event kinds a receipt counts without keeping their details: one or more
/// for every thread at a role site. A failure among them is a separate
/// degradation event, which the receipt keeps.
const COUNTED_ONLY_V1: [&str; 4] = [
    "register",
    "deregister",
    "helper_reserved",
    "helper_released",
];
const MAX_KEPT_LAUNCHES_V1: usize = 4096;
#[cfg(test)]
const MAX_HISTORY_V1: usize = 1 << 16;

fn check(ok: bool, message: &str) -> Result<(), String> {
    if ok {
        Ok(())
    } else {
        Err(message.to_owned())
    }
}

/// A set of CPU numbers below 1024.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuSetV1 {
    words: [u64; CPU_WORDS_V1],
}

impl CpuSetV1 {
    /// The CPU numbers a set can hold.
    pub const CAPACITY_V1: usize = CPU_WORDS_V1 * 64;

    /// Parses a CPU list in the kernel's format (`0-3,8,10-11`).
    pub fn parse_v1(list: &str) -> Result<Self, String> {
        let invalid = || format!("invalid CPU list {list:?}");
        let number = |text: &str| text.trim().parse::<usize>().map_err(|_| invalid());
        let mut set = Self::default();
        for part in list.trim().split(',').map(str::trim) {
            if part.is_empty() {
                if list.trim().is_empty() {
                    continue;
                }
                return Err(invalid());
            }
            let (first, last) = match part.split_once('-') {
                Some((first, last)) => (number(first)?, number(last)?),
                None => (number(part)?, number(part)?),
            };
            if first > last || last >= Self::CAPACITY_V1 {
                return Err(invalid());
            }
            for cpu in first..=last {
                set.words[cpu / 64] |= 1u64 << (cpu % 64);
            }
        }
        Ok(set)
    }

    /// The set of exactly these CPUs.
    pub fn of_v1(cpus: impl IntoIterator<Item = usize>) -> Result<Self, String> {
        let mut set = Self::default();
        for cpu in cpus {
            check(cpu < Self::CAPACITY_V1, "CPU number out of range")?;
            set.words[cpu / 64] |= 1u64 << (cpu % 64);
        }
        Ok(set)
    }

    pub fn contains_v1(&self, cpu: usize) -> bool {
        cpu < Self::CAPACITY_V1 && self.words[cpu / 64] & (1u64 << (cpu % 64)) != 0
    }

    pub fn is_empty_v1(&self) -> bool {
        self.words.iter().all(|word| *word == 0)
    }

    pub fn count_v1(&self) -> usize {
        self.words
            .iter()
            .map(|word| word.count_ones() as usize)
            .sum()
    }

    pub fn cpus_v1(&self) -> impl Iterator<Item = usize> + '_ {
        (0..Self::CAPACITY_V1).filter(|cpu| self.contains_v1(*cpu))
    }

    pub fn union_v1(&self, other: &Self) -> Self {
        let mut out = *self;
        for (word, other) in out.words.iter_mut().zip(&other.words) {
            *word |= other;
        }
        out
    }

    pub fn intersection_v1(&self, other: &Self) -> Self {
        let mut out = *self;
        for (word, other) in out.words.iter_mut().zip(&other.words) {
            *word &= other;
        }
        out
    }

    pub fn is_subset_v1(&self, other: &Self) -> bool {
        self.intersection_v1(other) == *self
    }

    /// The kernel's list format, which [`Self::parse_v1`] reads back.
    pub fn list_v1(&self) -> String {
        let mut parts = Vec::new();
        let mut cpus = self.cpus_v1().peekable();
        while let Some(first) = cpus.next() {
            let mut last = first;
            while let Some(next) = cpus.next_if_eq(&(last + 1)) {
                last = next;
            }
            parts.push(if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            });
        }
        parts.join(",")
    }
}

impl fmt::Debug for CpuSetV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CpuSetV1({})", self.list_v1())
    }
}

impl Serialize for CpuSetV1 {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.list_v1())
    }
}

/// The placement mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlacementModeV1 {
    Shared,
    Priority,
    Partition,
}

/// The file `--cpu-partition-v1` names, for example
/// `{"schema": "mtg-kernel-cpu-partition/v1", "mode": "partition",
/// "collection_cpus": "0-5", "learner_cpus": "6-7"}`. Shared and priority
/// name no sets.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlacementSpecV1 {
    pub schema: String,
    pub mode: PlacementModeV1,
    #[serde(default)]
    pub collection_cpus: Option<String>,
    #[serde(default)]
    pub learner_cpus: Option<String>,
}

/// What install checks the granted CPUs against.
#[derive(Clone, Debug, Default)]
pub(crate) struct TopologyV1 {
    pub(crate) online: CpuSetV1,
    /// Each CPU's feature flags (`/proc/cpuinfo`'s `flags`, or `Features` on
    /// arm64), sorted.
    pub(crate) flags: BTreeMap<usize, String>,
    pub(crate) wsl_guest: bool,
}

/// Each CPU's feature flags from `/proc/cpuinfo`, sorted and deduplicated.
pub(crate) fn cpu_flags_v1(cpuinfo: &str) -> BTreeMap<usize, String> {
    let mut flags = BTreeMap::new();
    let mut processor = None;
    for line in cpuinfo.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "processor" => processor = value.trim().parse::<usize>().ok(),
            "flags" | "Features" => {
                if let Some(cpu) = processor {
                    let set: BTreeSet<&str> = value.split_whitespace().collect();
                    flags.insert(cpu, set.into_iter().collect::<Vec<_>>().join(" "));
                }
            }
            _ => {}
        }
    }
    flags
}

/// The checked collection and learner sets of a placement file against the
/// granted CPUs G (delta §3): G must be online with equal feature flags on
/// every CPU, since the desktop mixes core types; a partition's sets must be
/// non-empty, disjoint and together exactly G. Shared and priority use G on
/// both sides.
pub(crate) fn check_spec_v1(
    spec: &PlacementSpecV1,
    granted: &CpuSetV1,
    topology: &TopologyV1,
) -> Result<(CpuSetV1, CpuSetV1), String> {
    check(
        spec.schema == SPEC_SCHEMA_V1,
        "cpu placement file has an unknown schema",
    )?;
    check(!granted.is_empty_v1(), "cpu placement: no CPU is granted")?;
    check(
        granted.is_subset_v1(&topology.online),
        "cpu placement: a granted CPU is offline",
    )?;
    let mut flags = granted.cpus_v1().map(|cpu| topology.flags.get(&cpu));
    let first = flags.next().flatten();
    check(
        first.is_some() && flags.all(|other| other == first),
        "cpu placement: the granted CPUs differ in their feature flags",
    )?;
    match spec.mode {
        PlacementModeV1::Shared | PlacementModeV1::Priority => {
            check(
                spec.collection_cpus.is_none() && spec.learner_cpus.is_none(),
                "cpu placement: only partition names CPU sets",
            )?;
            Ok((*granted, *granted))
        }
        PlacementModeV1::Partition => {
            let set = |list: &Option<String>, name: &str| {
                CpuSetV1::parse_v1(
                    list.as_deref()
                        .ok_or_else(|| format!("cpu placement: partition needs {name}"))?,
                )
            };
            let collection = set(&spec.collection_cpus, "collection_cpus")?;
            let learner = set(&spec.learner_cpus, "learner_cpus")?;
            check(
                !collection.is_empty_v1() && !learner.is_empty_v1(),
                "cpu placement: a partition set is empty",
            )?;
            check(
                collection.intersection_v1(&learner).is_empty_v1(),
                "cpu placement: the partition sets intersect",
            )?;
            check(
                collection.union_v1(&learner) == *granted,
                "cpu placement: the partition sets are not exactly the granted CPUs",
            )?;
            Ok((collection, learner))
        }
    }
}

/// A thread's scheduling policy, as placement reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyV1 {
    /// `SCHED_OTHER`.
    Normal,
    /// `SCHED_IDLE`.
    Idle,
    Other(i32),
}

/// The system calls placement makes, behind a trait so that its logic also
/// runs, in tests, against a stand-in.
pub(crate) trait OsV1: Send + Sync {
    /// The calling thread's id.
    fn tid_v1(&self) -> i32;
    fn mask_v1(&self, tid: i32) -> io::Result<CpuSetV1>;
    fn set_mask_v1(&self, tid: i32, mask: &CpuSetV1) -> io::Result<()>;
    fn policy_v1(&self, tid: i32) -> io::Result<PolicyV1>;
    /// Lowers a thread to `SCHED_IDLE`. Placement never raises a policy.
    fn set_idle_v1(&self, tid: i32) -> io::Result<()>;
    /// The process's live thread ids.
    fn tasks_v1(&self) -> io::Result<Vec<i32>>;
    /// A thread's name (`comm`), empty once it has exited.
    fn comm_v1(&self, tid: i32) -> String;
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub(crate) mod linux_v1 {
    use super::{cpu_flags_v1, CpuSetV1, OsV1, PolicyV1, TopologyV1, CPU_WORDS_V1};
    use std::ffi::c_int;
    use std::io;

    const SCHED_OTHER_V1: c_int = 0;
    const SCHED_IDLE_V1: c_int = 5;
    const SCHED_RESET_ON_FORK_V1: c_int = 0x4000_0000;

    #[repr(C)]
    struct SchedParamV1 {
        // Read by the kernel only.
        #[allow(dead_code)]
        priority: c_int,
    }

    unsafe extern "C" {
        fn gettid() -> c_int;
        fn sched_getaffinity(pid: c_int, size: usize, mask: *mut u64) -> c_int;
        fn sched_setaffinity(pid: c_int, size: usize, mask: *const u64) -> c_int;
        fn sched_getscheduler(pid: c_int) -> c_int;
        fn sched_setscheduler(pid: c_int, policy: c_int, param: *const SchedParamV1) -> c_int;
    }

    /// The kernel's placement calls (glibc 2.30 or later, for `gettid`).
    pub(crate) struct LinuxOsV1;

    impl OsV1 for LinuxOsV1 {
        fn tid_v1(&self) -> i32 {
            // SAFETY: gettid takes no argument and always succeeds.
            unsafe { gettid() }
        }

        fn mask_v1(&self, tid: i32) -> io::Result<CpuSetV1> {
            let mut words = [0u64; CPU_WORDS_V1];
            // SAFETY: `words` is writable for the size passed, a whole number
            // of the kernel's 64-bit mask words.
            let result = unsafe {
                sched_getaffinity(tid, std::mem::size_of_val(&words), words.as_mut_ptr())
            };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(CpuSetV1 { words })
        }

        fn set_mask_v1(&self, tid: i32, mask: &CpuSetV1) -> io::Result<()> {
            // SAFETY: the mask is readable for the size passed.
            let result = unsafe {
                sched_setaffinity(tid, std::mem::size_of_val(&mask.words), mask.words.as_ptr())
            };
            if result != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        fn policy_v1(&self, tid: i32) -> io::Result<PolicyV1> {
            // SAFETY: a plain value argument.
            let policy = unsafe { sched_getscheduler(tid) };
            if policy < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(match policy & !SCHED_RESET_ON_FORK_V1 {
                SCHED_OTHER_V1 => PolicyV1::Normal,
                SCHED_IDLE_V1 => PolicyV1::Idle,
                other => PolicyV1::Other(other),
            })
        }

        fn set_idle_v1(&self, tid: i32) -> io::Result<()> {
            let param = SchedParamV1 { priority: 0 };
            // SAFETY: `param` lives through the call; SCHED_IDLE takes
            // priority 0, and lowering a thread needs no privilege.
            if unsafe { sched_setscheduler(tid, SCHED_IDLE_V1, &param) } != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        fn tasks_v1(&self) -> io::Result<Vec<i32>> {
            let mut tids = Vec::new();
            for entry in std::fs::read_dir("/proc/self/task")? {
                if let Some(tid) = entry?
                    .file_name()
                    .to_str()
                    .and_then(|name| name.parse().ok())
                {
                    tids.push(tid);
                }
            }
            tids.sort_unstable();
            Ok(tids)
        }

        fn comm_v1(&self, tid: i32) -> String {
            std::fs::read_to_string(format!("/proc/self/task/{tid}/comm"))
                .map(|comm| comm.trim_end().to_owned())
                .unwrap_or_default()
        }
    }

    /// The online CPUs, each CPU's feature flags, and whether this kernel is
    /// a WSL guest's.
    pub(crate) fn topology_v1() -> Result<TopologyV1, String> {
        let online = std::fs::read_to_string("/sys/devices/system/cpu/online")
            .map_err(|error| format!("cpu placement: online CPUs: {error}"))?;
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo")
            .map_err(|error| format!("cpu placement: /proc/cpuinfo: {error}"))?;
        let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        Ok(TopologyV1 {
            online: CpuSetV1::parse_v1(&online)?,
            flags: cpu_flags_v1(&cpuinfo),
            wsl_guest: release.to_ascii_lowercase().contains("microsoft"),
        })
    }
}

/// A registered thread's role (delta §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleV1 {
    Learner,
    Collection,
}

/// The controller's phase: solo, or one batch collected beside an update,
/// named by the epoch that opened it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub(crate) enum PhaseV1 {
    #[default]
    Solo,
    Overlap {
        batch: usize,
        epoch: u64,
    },
}

/// A placement: a mask and a policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct PlacementV1 {
    pub(crate) mask: CpuSetV1,
    pub(crate) policy: PolicyV1,
}

#[derive(Clone, Debug)]
struct EntryV1 {
    role: RoleV1,
    batch: Option<usize>,
    generation: u64,
    comm: String,
    /// Fixed at registration and at each transition.
    expected: PlacementV1,
}

/// One recorded event.
#[derive(Clone, Debug)]
pub(crate) struct EventV1 {
    pub(crate) kind: &'static str,
    pub(crate) epoch: u64,
    pub(crate) generation: Option<u64>,
    pub(crate) degradation: bool,
    pub(crate) tid: Option<i32>,
    pub(crate) detail: Value,
}

impl EventV1 {
    fn json_v1(&self) -> Value {
        json!({"kind": self.kind, "epoch": self.epoch, "run_generation": self.generation,
            "degradation": self.degradation, "tid": self.tid, "detail": self.detail})
    }
}

/// An external collector's launch: the launching thread's effective
/// placement, read under the lock that is held until the child exists, so
/// the child inherits exactly this.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct LaunchV1 {
    pub(crate) backend: &'static str,
    pub(crate) epoch: u64,
    pub(crate) phase: PhaseV1,
    pub(crate) role: RoleV1,
    pub(crate) batch: Option<usize>,
    pub(crate) mask: Option<CpuSetV1>,
    pub(crate) policy: Option<PolicyV1>,
    pub(crate) launched: bool,
}

/// The attached run.
struct RunStateV1 {
    generation: u64,
    /// Where the run's receipt goes once the run holds the output's writer
    /// lock.
    output: PathBuf,
    /// The receipt number reserved under the run's writer lock, once the run
    /// took that lock.
    invocation: Option<InvocationV1>,
    /// Detach has begun: the run's parse-ahead helpers take no more work.
    detaching: bool,
    first_epoch: u64,
    counts: BTreeMap<&'static str, u64>,
    degradations: u64,
    kept_degradations: Vec<Value>,
    /// Full details for transitions, audits, and their repairs. The
    /// per-thread registration and reservation events are counted.
    events: Vec<Value>,
    launches: Vec<LaunchV1>,
    launches_reported: usize,
}

/// An invocation reserved under the writer lock. The permanent marker is
/// independent of the staged and final receipt names.
#[derive(Clone, Debug)]
struct InvocationV1 {
    index: usize,
    partial: PathBuf,
    path: PathBuf,
}

/// The run a thread's work belongs to: its controller (by address) and run
/// generation. Parse-ahead claims stay within it (delta §3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct OwnerV1 {
    controller: usize,
    generation: u64,
}

impl OwnerV1 {
    fn of_v1(controller: &ControllerV1, generation: u64) -> Self {
        Self {
            controller: controller as *const ControllerV1 as usize,
            generation,
        }
    }
}

#[derive(Default)]
struct StateV1 {
    run: Option<RunStateV1>,
    /// The last run generation issued; each attach takes the next.
    generation: u64,
    epoch: u64,
    phase: PhaseV1,
    registry: BTreeMap<i32, EntryV1>,
    /// Degradation events while no run was attached (a stale generation).
    unattached_degradations: u64,
    #[cfg(test)]
    history: Vec<EventV1>,
}

/// The process's placement controller (delta §3.2).
pub(crate) struct ControllerV1 {
    os: Box<dyn OsV1>,
    mode: PlacementModeV1,
    granted: CpuSetV1,
    collection: CpuSetV1,
    learner: CpuSetV1,
    topology: Value,
    state: Mutex<StateV1>,
    /// Parse-ahead helpers that the attached run's collectors started and
    /// that have not yet exited. Kept apart from the placement lock, so that
    /// detach waits on it without holding that lock.
    reserved_helpers: Mutex<usize>,
    helper_released: Condvar,
    /// A test's hook, run at each [`HookPointV1`] outside the placement lock.
    #[cfg(test)]
    test_hook: Mutex<Option<TestHookV1>>,
}

/// A point at which a test's hook runs, on the thread at that point.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookPointV1 {
    /// A thread created at a role site, as its first statement begins and
    /// before it registers.
    BeforeRegister,
    /// The same thread, once its registration or refusal has returned.
    AfterRegister,
    /// The helper is about to claim a parse from the shared queue.
    BeforeParseClaim,
    /// A GAE worker has processed its first item and is still alive.
    WorkerProgress,
    /// The caller is about to begin its own share of parallel backward work.
    BeforeBackwardMainDrain,
    /// The run thread, once the run's body has returned (its writer lock
    /// released) and before the run detaches.
    BeforeDetach,
}

/// What a test's hook is told at its point.
#[cfg(test)]
#[derive(Clone, Debug)]
pub(crate) struct HookCallV1 {
    pub(crate) point: HookPointV1,
    pub(crate) role: RoleV1,
    pub(crate) batch: Option<usize>,
    pub(crate) generation: u64,
    /// The calling thread's name, if it has one.
    pub(crate) name: Option<String>,
}

#[cfg(test)]
pub(crate) type TestHookV1 = std::sync::Arc<dyn Fn(&HookCallV1) + Send + Sync>;

/// The thread's placement: its controller, run, role and batch.
#[derive(Clone, Copy)]
struct CurrentV1 {
    controller: &'static ControllerV1,
    generation: u64,
    role: RoleV1,
    batch: Option<usize>,
    /// The thread's expected policy is `SCHED_IDLE`: it was demoted, or it
    /// inherited that from a demoted creator in priority mode.
    idle: bool,
}

thread_local! {
    static CURRENT_V1: Cell<Option<CurrentV1>> = const { Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TEST_INSTALLED_V1: Cell<Option<&'static ControllerV1>> = const { Cell::new(None) };
    static LOCKS_TAKEN_FOR_TEST_V1: Cell<u64> = const { Cell::new(0) };
}

static INSTALLED_V1: OnceLock<ControllerV1> = OnceLock::new();

/// Installs placement for this process from the file `--cpu-partition-v1`
/// names. Called before the run's config or anything else is read. The
/// granted group G is the calling thread's affinity, which must be the
/// process's (its host slot claim). Refused off 64-bit Linux and when the
/// file or G fails [`check_spec_v1`]. Once only.
pub fn install_v1(path: &Path) -> Result<(), String> {
    check(
        path.is_absolute(),
        "cpu placement file path must be absolute",
    )?;
    let metadata =
        std::fs::metadata(path).map_err(|error| format!("cpu placement file: {error}"))?;
    check(
        metadata.is_file() && metadata.len() <= MAX_SPEC_BYTES_V1,
        "cpu placement file must be a file of at most 64 KiB",
    )?;
    let bytes = std::fs::read(path).map_err(|error| format!("cpu placement file: {error}"))?;
    let spec: PlacementSpecV1 =
        serde_json::from_slice(&bytes).map_err(|error| format!("cpu placement file: {error}"))?;
    let controller = platform_controller_v1(spec)?;
    INSTALLED_V1
        .set(controller)
        .map_err(|_| "cpu placement is already installed".to_string())
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn platform_controller_v1(spec: PlacementSpecV1) -> Result<ControllerV1, String> {
    ControllerV1::new_v1(
        spec,
        Box::new(linux_v1::LinuxOsV1),
        linux_v1::topology_v1()?,
    )
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
fn platform_controller_v1(_spec: PlacementSpecV1) -> Result<ControllerV1, String> {
    Err("cpu placement (--cpu-partition-v1) is available on 64-bit Linux only".into())
}

fn installed_v1() -> Option<&'static ControllerV1> {
    #[cfg(test)]
    if let Some(controller) = TEST_INSTALLED_V1.get() {
        return Some(controller);
    }
    INSTALLED_V1.get()
}

/// The ordinary entry's first act. Without placement, nothing (no
/// admission). Placement refuses persistent actors and the process-wide
/// exact GPU inference service, whose threads lack placement registration.
pub(crate) fn attach_run_v1(
    persistent_workers: bool,
    output: &Path,
) -> Result<Option<RunV1>, String> {
    let Some(controller) = installed_v1() else {
        return Ok(None);
    };
    check(
        !persistent_workers,
        "cpu placement is not available with persistent actors",
    )?;
    #[cfg(feature = "gpu-exact-v1")]
    check(
        !crate::gpu_exact_v1::service::global_installed_v1(),
        "cpu placement is not available with exact GPU inference",
    )?;
    controller.attach_v1(output).map(Some)
}

/// Records that the attached run took its output's writer lock, and
/// reserves its receipt number under that lock, so that receipts are
/// numbered in the order runs took the lock (review round 1, finding 7).
/// Refused when the reservation cannot be written: the run then does no
/// work. Without placement, nothing.
pub(crate) fn admitted_v1() -> Result<(), String> {
    let Some(current) = CURRENT_V1.get() else {
        return Ok(());
    };
    let controller = current.controller;
    let output = {
        let state = controller.lock_v1();
        match state
            .run
            .as_ref()
            .filter(|run| run.generation == current.generation)
        {
            Some(run) if run.invocation.is_none() => run.output.clone(),
            _ => return Ok(()),
        }
    };
    // The caller holds the output's writer lock, so no other run on this
    // output reserves a number at the same time.
    let invocation = reserve_invocation_v1(&output)
        .map_err(|error| format!("cpu placement receipt reservation: {error}"))?;
    let mut state = controller.lock_v1();
    if let Some(run) = state
        .run
        .as_mut()
        .filter(|run| run.generation == current.generation)
    {
        run.invocation = Some(invocation);
    }
    Ok(())
}

/// The receipt name of invocation index. The width is a minimum.
pub(crate) fn invocation_name_v1(index: usize) -> String {
    format!("invocation-{index:06}.json")
}

/// A current reservation or a legacy reservation or final receipt.
fn invocation_index_v1(name: &str) -> Option<usize> {
    let (digits, suffix) = name.strip_prefix("invocation-")?.split_once(".json")?;
    if !matches!(suffix, "" | ".partial" | ".reserved")
        || digits.len() < 6
        || (digits.len() > 6 && digits.starts_with('0'))
        || !digits.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    digits.parse().ok()
}

fn next_invocation_v1(index: usize) -> io::Result<usize> {
    index
        .checked_add(1)
        .ok_or_else(|| io::Error::other("receipt invocation number exhausted"))
}

/// Reserves the next number under the writer lock. Publication never moves
/// or removes this marker, so a directory scan cannot lose the reservation
/// when a previous writer publishes after releasing its writer lock.
fn reserve_invocation_v1(output: &Path) -> io::Result<InvocationV1> {
    let directory = output.join(RECEIPT_DIRECTORY_V1);
    std::fs::create_dir_all(&directory)?;
    let mut next = 0;
    for entry in std::fs::read_dir(&directory)? {
        if let Some(index) = entry?.file_name().to_str().and_then(invocation_index_v1) {
            next = next.max(next_invocation_v1(index)?);
        }
    }
    loop {
        let name = invocation_name_v1(next);
        let path = directory.join(&name);
        let partial = directory.join(format!("{name}.partial"));
        // In a mixed-version store, a legacy publisher may still move its
        // partial to final. Check those names in that order.
        if partial.try_exists()? || path.try_exists()? {
            next = next_invocation_v1(next)?;
            continue;
        }
        let marker = directory.join(format!("{name}.reserved"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(marker)
        {
            Ok(file) => {
                file.sync_all()?;
                sync_directory_v1(&directory)?;
                sync_directory_v1(output)?;
                return Ok(InvocationV1 {
                    index: next,
                    partial,
                    path,
                });
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                next = next_invocation_v1(next)?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Makes a directory's entries durable on Linux. Elsewhere the file's own
/// flush is used.
fn sync_directory_v1(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// Writes one line to stderr. A failed write is ignored: placement never
/// fails, or unwinds, because stderr cannot be written.
fn stderr_line_v1(line: impl fmt::Display) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "{line}");
}

/// What a thread created at a role site registers with: its role, its batch
/// (for a collection thread) and its creator's run generation.
#[derive(Clone, Copy)]
pub(crate) struct ChildV1 {
    controller: &'static ControllerV1,
    generation: u64,
    role: RoleV1,
    batch: Option<usize>,
    /// The creator's expected policy is `SCHED_IDLE`: in priority mode a
    /// child that inherited it keeps it as its expectation.
    creator_idle: bool,
}

/// The placement of a thread the caller is about to create at a role site:
/// None unless the caller is placed in a run. A collection thread created
/// by a collection thread inherits its batch.
pub(crate) fn child_v1(role: RoleV1) -> Option<ChildV1> {
    let current = CURRENT_V1.get()?;
    let batch = match (role, current.role) {
        (RoleV1::Collection, RoleV1::Collection) => current.batch,
        _ => None,
    };
    Some(ChildV1 {
        controller: current.controller,
        generation: current.generation,
        role,
        batch,
        creator_idle: current.idle,
    })
}

/// The run the calling thread's work belongs to, None unless it is placed.
/// Takes no lock.
pub(crate) fn owner_v1() -> Option<OwnerV1> {
    CURRENT_V1
        .get()
        .map(|current| OwnerV1::of_v1(current.controller, current.generation))
}

/// Registers the calling thread, as the first statement of a thread created
/// at a role site. Inert without a placement. A thread whose run generation
/// is no longer the attached run's is refused: it registers nothing, the
/// refusal is a degradation event, and the thread does no work
/// ([`RegistrationV1::work_allowed_v1`]; delta §3.2, "Generation check").
pub(crate) fn register_v1(child: Option<ChildV1>) -> RegistrationV1 {
    match child {
        Some(child) => {
            #[cfg(test)]
            child.controller.hook_v1(
                HookPointV1::BeforeRegister,
                child.role,
                child.batch,
                child.generation,
            );
            let registration = child.controller.register_child_v1(child);
            #[cfg(test)]
            child.controller.hook_v1(
                HookPointV1::AfterRegister,
                child.role,
                child.batch,
                child.generation,
            );
            registration
        }
        None => RegistrationV1::of_v1(RegistrationStateV1::Inert),
    }
}

enum RegistrationStateV1 {
    Inert,
    Refused,
    Registered {
        controller: &'static ControllerV1,
        tid: i32,
        generation: u64,
    },
}

/// A thread's registration. Its drop deregisters, as the thread's last act.
/// Not `Send`: it belongs to the thread that registered.
pub(crate) struct RegistrationV1 {
    state: RegistrationStateV1,
    _thread: PhantomData<*const ()>,
}

/// Calls a test hook with the placement of the working thread.
#[cfg(test)]
pub(crate) fn worker_hook_for_test_v1(point: HookPointV1) {
    if let Some(current) = CURRENT_V1.get() {
        current
            .controller
            .hook_v1(point, current.role, current.batch, current.generation);
    }
}

impl RegistrationV1 {
    fn of_v1(state: RegistrationStateV1) -> Self {
        Self {
            state,
            _thread: PhantomData,
        }
    }

    /// A registration of nothing, for an exit guard that exists before its
    /// thread registers.
    pub(crate) fn inert_v1() -> Self {
        Self::of_v1(RegistrationStateV1::Inert)
    }

    /// Whether the thread may work (delta §3.2, "Generation check"): a thread
    /// the generation check refused does no work, and its site reports this
    /// error instead of doing its share.
    pub(crate) fn work_allowed_v1(&self) -> Result<(), String> {
        match self.state {
            RegistrationStateV1::Refused => Err(REFUSED_WORKER_V1.to_owned()),
            RegistrationStateV1::Inert | RegistrationStateV1::Registered { .. } => Ok(()),
        }
    }

    /// The generation check refused the thread: it registered nothing, and a
    /// parse-ahead helper in this state takes no work.
    pub(crate) fn refused_v1(&self) -> bool {
        matches!(self.state, RegistrationStateV1::Refused)
    }

    /// Claims one item while this registration still belongs to the active
    /// run. The placement lock spans the claim so detach cannot begin in
    /// between the generation check and marking an item running.
    pub(crate) fn claim_if_current_v1<T>(&self, claim: impl FnOnce() -> Option<T>) -> Option<T> {
        match self.state {
            RegistrationStateV1::Inert => claim(),
            RegistrationStateV1::Refused => None,
            RegistrationStateV1::Registered {
                controller,
                generation,
                ..
            } => {
                let state = controller.lock_v1();
                if state
                    .run
                    .as_ref()
                    .is_some_and(|run| run.generation == generation && !run.detaching)
                {
                    claim()
                } else {
                    None
                }
            }
        }
    }

    /// Deregisters now, if registered.
    pub(crate) fn deregister_v1(&mut self) {
        if let RegistrationStateV1::Registered {
            controller,
            tid,
            generation,
        } = std::mem::replace(&mut self.state, RegistrationStateV1::Inert)
        {
            let mut state = controller.lock_v1();
            if state
                .registry
                .get(&tid)
                .is_some_and(|entry| entry.generation == generation)
            {
                state.registry.remove(&tid);
                controller.record_v1(&mut state, "deregister", false, Some(tid), Value::Null);
            }
            drop(state);
            CURRENT_V1.set(None);
        }
    }
}

impl Drop for RegistrationV1 {
    fn drop(&mut self) {
        self.deregister_v1();
    }
}

/// A parse-ahead helper's reservation (delta §3.2). The collector that
/// starts the helper takes it before the spawn. The helper releases it as
/// its very last act, after its deregistration, or the spawn's failure
/// drops it at once. Detach waits until the run holds none.
pub(crate) struct HelperReservationV1 {
    child: ChildV1,
    held: bool,
}

impl ChildV1 {
    pub(crate) fn reserve_helper_v1(self) -> HelperReservationV1 {
        let controller = self.controller;
        *controller
            .reserved_helpers
            .lock()
            .unwrap_or_else(PoisonError::into_inner) += 1;
        let tid = controller.os.tid_v1();
        let mut state = controller.lock_v1();
        controller.record_v1(&mut state, "helper_reserved", false, Some(tid), Value::Null);
        HelperReservationV1 {
            child: self,
            held: true,
        }
    }
}

impl HelperReservationV1 {
    /// The helper's placement: the starting collector's role, batch and run.
    pub(crate) fn child_v1(&self) -> ChildV1 {
        self.child
    }

    /// The run whose queued parses the helper may claim.
    pub(crate) fn owner_v1(&self) -> OwnerV1 {
        OwnerV1::of_v1(self.child.controller, self.child.generation)
    }

    pub(crate) fn release_v1(&mut self) {
        if !std::mem::take(&mut self.held) {
            return;
        }
        let controller = self.child.controller;
        {
            // Recorded while still held, so detach's drain ends after it.
            let tid = controller.os.tid_v1();
            let mut state = controller.lock_v1();
            controller.record_v1(&mut state, "helper_released", false, Some(tid), Value::Null);
        }
        *controller
            .reserved_helpers
            .lock()
            .unwrap_or_else(PoisonError::into_inner) -= 1;
        controller.helper_released.notify_all();
    }
}

impl Drop for HelperReservationV1 {
    fn drop(&mut self) {
        self.release_v1();
    }
}

/// Names one overlap: its batch and the epoch that opened it.
#[derive(Clone, Copy)]
pub(crate) struct OverlapTokenV1 {
    controller: &'static ControllerV1,
    generation: u64,
    batch: usize,
    epoch: u64,
}

/// The open overlap of one batch, kept in the in-flight handle beside the
/// helper's join handle. Its drop closes the overlap if it is still open and
/// then re-applies the solo placement. The handle joins in its own `Drop`,
/// which Rust runs before it drops the handle's fields, so this always
/// follows the join.
pub(crate) struct OverlapGuardV1 {
    token: OverlapTokenV1,
}

/// Opens the overlap just before the collection helper is spawned. An
/// unplaced caller has no guard. A stale caller gets a refusal.
pub(crate) fn open_overlap_v1(batch: usize) -> Result<Option<OverlapGuardV1>, String> {
    match CURRENT_V1.get() {
        None => Ok(None),
        Some(current) => current
            .controller
            .open_v1(current.generation, batch)
            .map(Some),
    }
}

impl OverlapGuardV1 {
    /// The helper's placement (collection, this batch) and the token it
    /// closes the overlap with when its collection returns.
    pub(crate) fn helper_v1(&self) -> (ChildV1, OverlapTokenV1) {
        let token = self.token;
        let child = ChildV1 {
            controller: token.controller,
            generation: token.generation,
            role: RoleV1::Collection,
            batch: Some(token.batch),
            // The run thread opens the overlap, and it is never demoted.
            creator_idle: false,
        };
        (child, token)
    }

    /// Closes the overlap from the run thread, once its update is committed.
    pub(crate) fn close_v1(&self) {
        self.token.controller.close_v1(&self.token, "committed");
    }
}

impl Drop for OverlapGuardV1 {
    fn drop(&mut self) {
        let controller = self.token.controller;
        let mut state = controller.lock_v1();
        controller.close_locked_v1(&mut state, &self.token, "joined");
        if state.phase == PhaseV1::Solo {
            // The run thread is on G after every join.
            controller.drift_v1(&mut state, "rejoin");
            controller.apply_phase_v1(&mut state, "rejoin");
            let detail = json!({"batch": self.token.batch});
            controller.record_v1(&mut state, "rejoin", false, None, detail);
            controller.audit_v1(&mut state, "rejoin");
        } else {
            let detail = json!({"batch": self.token.batch, "phase": state.phase});
            controller.record_v1(&mut state, "rejoin_not_solo", true, None, detail);
        }
    }
}

/// Closes an overlap when the helper's collection returns. A no-op without
/// placement, and for an obsolete token.
pub(crate) fn close_overlap_v1(token: Option<OverlapTokenV1>) {
    if let Some(token) = token {
        token.controller.close_v1(&token, "collected");
    }
}

/// Creates a child process (an external collector) while holding the
/// placement lock, after recording the creating thread's effective
/// placement, which the child inherits. A transition therefore cannot fall
/// between the record and the child's creation. Without placement it only
/// creates the child.
pub(crate) fn spawn_child_v1<T>(spawn: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    match CURRENT_V1.get() {
        Some(current) => current.controller.spawn_child_locked_v1(current, spawn),
        None => spawn(),
    }
}

/// The placement member of the run's per-iteration timing line: the mode,
/// the run's degradation count so far, and the external collector launches
/// since the previous line. None without placement.
pub(crate) fn timing_member_v1(external_collector: bool) -> Option<Value> {
    let current = CURRENT_V1.get()?;
    let controller = current.controller;
    let mut state = controller.lock_v1();
    let run = state
        .run
        .as_mut()
        .filter(|run| run.generation == current.generation)?;
    let launches = run.launches[run.launches_reported..].to_vec();
    run.launches_reported = run.launches.len();
    Some(
        json!({"mode": controller.mode, "run_generation": run.generation,
        "degradation_events": run.degradations,
        "external_collector": external_collector.then_some(EXTERNAL_BACKEND_V1),
        "external_launches": launches}),
    )
}

/// The attached run. `finish_v1` detaches it; its drop does so on an
/// unwinding exit.
pub(crate) struct RunV1 {
    controller: &'static ControllerV1,
    generation: u64,
    tid: i32,
    done: bool,
    _thread: PhantomData<*const ()>,
}

impl RunV1 {
    /// Detaches, as the run's last act, and publishes the run's receipt: on
    /// stderr, and under the number the run reserved when it took its
    /// output's writer lock. An otherwise successful run whose receipt
    /// cannot be written fails.
    pub(crate) fn finish_v1(mut self, result: Result<Value, String>) -> Result<Value, String> {
        #[cfg(test)]
        self.controller.hook_v1(
            HookPointV1::BeforeDetach,
            RoleV1::Learner,
            None,
            self.generation,
        );
        self.done = true;
        let outcome = result.as_ref().map_err(String::as_str);
        let (receipt, invocation) = self
            .controller
            .detach_v1(self.generation, self.tid, outcome);
        match (publish_receipt_v1(&receipt, invocation.as_ref()), result) {
            (Err(error), Ok(_)) => Err(format!("cpu placement receipt not written: {error}")),
            (Err(error), Err(failure)) => {
                stderr_line_v1(format_args!("cpu placement receipt not written: {error}"));
                Err(failure)
            }
            (Ok(()), result) => result,
        }
    }
}

impl Drop for RunV1 {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        let (receipt, invocation) =
            self.controller
                .detach_v1(self.generation, self.tid, Err("the run unwound"));
        if let Err(error) = publish_receipt_v1(&receipt, invocation.as_ref()) {
            stderr_line_v1(format_args!("cpu placement receipt not written: {error}"));
        }
    }
}

/// A test's hook on the receipts written under one directory, run while a
/// receipt is being written (`with_receipt_hook_v1`).
#[cfg(test)]
type ReceiptHookV1 = std::sync::Arc<dyn Fn(&Path) + Send + Sync>;

#[cfg(test)]
static RECEIPT_HOOK_V1: Mutex<Option<(PathBuf, ReceiptHookV1)>> = Mutex::new(None);

#[cfg(test)]
fn receipt_hook_for_test_v1(directory: &Path) {
    let hook = RECEIPT_HOOK_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .filter(|(armed, _)| armed == directory)
        .map(|(_, hook)| std::sync::Arc::clone(hook));
    if let Some(hook) = hook {
        hook(directory);
    }
}

/// Writes the receipt to a new staging file, flushes it, then links it at
/// the final name. A final receipt is complete and publication cannot
/// replace an existing one. The invocation's reservation survives either
/// outcome.
fn publish_receipt_v1(receipt: &Value, invocation: Option<&InvocationV1>) -> Result<(), String> {
    stderr_line_v1(receipt);
    let Some(invocation) = invocation else {
        return Ok(());
    };
    let failed = |path: &Path, error: io::Error| format!("{}: {error}", path.display());
    let bytes = serde_json::to_vec_pretty(receipt).map_err(|error| error.to_string())?;
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&invocation.partial)
            .map_err(|error| failed(&invocation.partial, error))?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|error| failed(&invocation.partial, error))?;
    }
    let directory = invocation
        .path
        .parent()
        .ok_or("a receipt path has no directory")?;
    #[cfg(test)]
    receipt_hook_for_test_v1(directory);
    std::fs::hard_link(&invocation.partial, &invocation.path)
        .map_err(|error| failed(&invocation.path, error))?;
    std::fs::remove_file(&invocation.partial)
        .map_err(|error| failed(&invocation.partial, error))?;
    sync_directory_v1(directory).map_err(|error| failed(directory, error))
}

impl ControllerV1 {
    pub(crate) fn new_v1(
        spec: PlacementSpecV1,
        os: Box<dyn OsV1>,
        topology: TopologyV1,
    ) -> Result<Self, String> {
        let granted = os
            .mask_v1(os.tid_v1())
            .map_err(|error| format!("cpu placement: the process's affinity: {error}"))?;
        let (collection, learner) = check_spec_v1(&spec, &granted, &topology)?;
        let flags = granted
            .cpus_v1()
            .next()
            .and_then(|cpu| topology.flags.get(&cpu))
            .cloned()
            .unwrap_or_default();
        let mut topology_record = json!({"online_cpus": topology.online,
            "feature_flags_equal": true,
            "feature_flags_sha256": format!("{:x}", Sha256::digest(flags.as_bytes())),
            "wsl_guest": topology.wsl_guest,
            "physical_placement": !topology.wsl_guest});
        if topology.wsl_guest {
            topology_record["note"] = json!("a WSL guest mask is not physical placement");
        }
        Ok(Self {
            os,
            mode: spec.mode,
            granted,
            collection,
            learner,
            topology: topology_record,
            state: Mutex::new(StateV1::default()),
            reserved_helpers: Mutex::new(0),
            helper_released: Condvar::new(),
            #[cfg(test)]
            test_hook: Mutex::new(None),
        })
    }

    /// Runs the test's hook, if one is set, outside the placement lock.
    #[cfg(test)]
    fn hook_v1(&self, point: HookPointV1, role: RoleV1, batch: Option<usize>, generation: u64) {
        let hook = self
            .test_hook
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(hook) = hook {
            hook(&HookCallV1 {
                point,
                role,
                batch,
                generation,
                name: std::thread::current().name().map(str::to_owned),
            });
        }
    }

    fn lock_v1(&self) -> MutexGuard<'_, StateV1> {
        #[cfg(test)]
        LOCKS_TAKEN_FOR_TEST_V1.set(LOCKS_TAKEN_FOR_TEST_V1.get() + 1);
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Records an event. A degradation event also goes to stderr as JSON and
    /// counts in the run's receipt; the run continues.
    fn record_v1(
        &self,
        state: &mut StateV1,
        kind: &'static str,
        degradation: bool,
        tid: Option<i32>,
        detail: Value,
    ) {
        let event = EventV1 {
            kind,
            epoch: state.epoch,
            generation: state.run.as_ref().map(|run| run.generation),
            degradation,
            tid,
            detail,
        };
        if degradation {
            stderr_line_v1(json!({"cpu_placement_degradation_v1": event.json_v1()}));
        }
        match state.run.as_mut() {
            Some(run) => {
                *run.counts.entry(kind).or_default() += 1;
                if degradation {
                    run.degradations += 1;
                    if run.kept_degradations.len() < MAX_KEPT_DEGRADATIONS_V1 {
                        run.kept_degradations.push(event.json_v1());
                    }
                }
                // The audit's details (delta §3.2, "The audit") are kept in
                // production, not only counted.
                if !COUNTED_ONLY_V1.contains(&kind) {
                    run.events.push(event.json_v1());
                }
            }
            None if degradation => state.unattached_degradations += 1,
            None => {}
        }
        #[cfg(test)]
        if state.history.len() < MAX_HISTORY_V1 {
            state.history.push(event);
        }
    }

    fn failed_call_v1(
        &self,
        state: &mut StateV1,
        tid: i32,
        cause: &str,
        call: &str,
        error: &io::Error,
    ) {
        let detail = json!({"cause": cause, "call": call, "error": error.to_string()});
        self.record_v1(state, "failed_call", true, Some(tid), detail);
    }

    /// The mask a thread's role and batch get in `phase`.
    fn mask_for_v1(&self, phase: PhaseV1, role: RoleV1, batch: Option<usize>) -> CpuSetV1 {
        match (self.mode, phase) {
            (PlacementModeV1::Partition, PhaseV1::Overlap { batch: open, .. }) => match role {
                RoleV1::Learner => self.learner,
                RoleV1::Collection if batch == Some(open) => self.collection,
                RoleV1::Collection => self.granted,
            },
            _ => self.granted,
        }
    }

    /// A thread's actual placement; None, recorded, when a call fails.
    fn observe_v1(&self, state: &mut StateV1, tid: i32, cause: &str) -> Option<PlacementV1> {
        match (self.os.mask_v1(tid), self.os.policy_v1(tid)) {
            (Ok(mask), Ok(policy)) => Some(PlacementV1 { mask, policy }),
            (Err(error), _) | (_, Err(error)) => {
                self.failed_call_v1(state, tid, cause, "read placement", &error);
                None
            }
        }
    }

    /// Sets a registered thread's mask and reads it back. A failed call or a
    /// different readback is a degradation event; the thread then keeps the
    /// mask the kernel left it.
    fn apply_mask_v1(
        &self,
        state: &mut StateV1,
        tid: i32,
        mask: &CpuSetV1,
        cause: &str,
    ) -> Option<CpuSetV1> {
        if let Err(error) = self.os.set_mask_v1(tid, mask) {
            self.failed_call_v1(state, tid, cause, "sched_setaffinity", &error);
            return None;
        }
        match self.os.mask_v1(tid) {
            Ok(actual) => {
                if actual != *mask {
                    let detail =
                        json!({"cause": cause, "expected_mask": mask, "actual_mask": actual});
                    self.record_v1(state, "readback_mismatch", true, Some(tid), detail);
                }
                Some(actual)
            }
            Err(error) => {
                self.failed_call_v1(state, tid, cause, "sched_getaffinity", &error);
                None
            }
        }
    }

    /// Registers `tid` under the lock: its policy, read and never raised,
    /// and the mask its role and batch get in the current phase, applied and
    /// read back. `creator_idle` says the thread's creator is expected at
    /// `SCHED_IDLE`. Returns the thread's expected policy, or None when
    /// `tid` is already registered.
    fn register_locked_v1(
        &self,
        state: &mut StateV1,
        tid: i32,
        role: RoleV1,
        batch: Option<usize>,
        generation: u64,
        creator_idle: bool,
    ) -> Option<PolicyV1> {
        if state.registry.contains_key(&tid) {
            let detail = json!({"role": role, "batch": batch});
            self.record_v1(state, "already_registered", true, Some(tid), detail);
            return None;
        }
        let comm = self.os.comm_v1(tid);
        let actual = match self.os.policy_v1(tid) {
            Ok(policy) => Some(policy),
            Err(error) => {
                self.failed_call_v1(state, tid, "register", "sched_getscheduler", &error);
                None
            }
        };
        let overlap_of_batch = matches!(state.phase,
            PhaseV1::Overlap { batch: open, .. } if Some(open) == batch);
        let policy = match role {
            // A learner thread's expected policy is fixed at normal: each is
            // created by a learner thread, and none is ever demoted.
            RoleV1::Learner => {
                if actual.is_some_and(|policy| policy != PolicyV1::Normal) {
                    let detail = json!({"comm": comm, "role": role,
                        "expected_policy": PolicyV1::Normal, "actual_policy": actual});
                    self.record_v1(state, "policy_mismatch", true, Some(tid), detail);
                }
                PolicyV1::Normal
            }
            RoleV1::Collection => match actual {
                // Inherited from a demoted creator in priority mode, a late
                // child included: recorded as expected, never restored.
                Some(PolicyV1::Idle)
                    if self.mode == PlacementModeV1::Priority
                        && (creator_idle || overlap_of_batch) =>
                {
                    PolicyV1::Idle
                }
                _ if self.mode == PlacementModeV1::Priority && overlap_of_batch => {
                    match self.os.set_idle_v1(tid) {
                        Ok(()) => match self.os.policy_v1(tid) {
                            Ok(PolicyV1::Idle) => {}
                            Ok(other) => {
                                let detail = json!({"cause": "register",
                                    "expected_policy": PolicyV1::Idle, "actual_policy": other});
                                self.record_v1(state, "readback_mismatch", true, Some(tid), detail);
                            }
                            Err(error) => self.failed_call_v1(
                                state,
                                tid,
                                "register",
                                "sched_getscheduler",
                                &error,
                            ),
                        },
                        Err(error) => self.failed_call_v1(
                            state,
                            tid,
                            "register",
                            "sched_setscheduler",
                            &error,
                        ),
                    }
                    PolicyV1::Idle
                }
                // Idle outside priority mode, or inherited from a creator
                // expected at normal policy, is drift (review round 1,
                // finding 5), as is any other policy: recorded with normal
                // as the expectation, and never raised.
                Some(PolicyV1::Idle | PolicyV1::Other(_)) => {
                    let detail = json!({"comm": comm, "role": role,
                        "expected_policy": PolicyV1::Normal, "actual_policy": actual});
                    self.record_v1(state, "policy_mismatch", true, Some(tid), detail);
                    PolicyV1::Normal
                }
                _ => PolicyV1::Normal,
            },
        };
        let mask = self.mask_for_v1(state.phase, role, batch);
        let readback = self.apply_mask_v1(state, tid, &mask, "register");
        let detail = json!({"comm": comm, "role": role, "batch": batch,
            "expected": {"mask": mask, "policy": policy}, "actual_mask": readback,
            "actual_policy": actual});
        self.record_v1(state, "register", false, Some(tid), detail);
        state.registry.insert(
            tid,
            EntryV1 {
                role,
                batch,
                generation,
                comm,
                expected: PlacementV1 { mask, policy },
            },
        );
        Some(policy)
    }

    fn register_child_v1(&'static self, child: ChildV1) -> RegistrationV1 {
        let tid = self.os.tid_v1();
        let mut state = self.lock_v1();
        if state.run.as_ref().map(|run| run.generation) != Some(child.generation) {
            let detail = json!({"role": child.role, "batch": child.batch,
                "thread_generation": child.generation});
            self.record_v1(&mut state, "stale_generation", true, Some(tid), detail);
            return RegistrationV1::of_v1(RegistrationStateV1::Refused);
        }
        let Some(policy) = self.register_locked_v1(
            &mut state,
            tid,
            child.role,
            child.batch,
            child.generation,
            child.creator_idle,
        ) else {
            return RegistrationV1::of_v1(RegistrationStateV1::Inert);
        };
        drop(state);
        CURRENT_V1.set(Some(CurrentV1 {
            controller: self,
            generation: child.generation,
            role: child.role,
            batch: child.batch,
            idle: policy == PolicyV1::Idle,
        }));
        RegistrationV1::of_v1(RegistrationStateV1::Registered {
            controller: self,
            tid,
            generation: child.generation,
        })
    }

    /// Records each registered thread's drift from its expectation, before a
    /// transition overwrites that expectation.
    fn drift_v1(&self, state: &mut StateV1, cause: &str) {
        let tids: Vec<i32> = state.registry.keys().copied().collect();
        for tid in tids {
            let Some(actual) = self.observe_v1(state, tid, cause) else {
                continue;
            };
            let entry = &state.registry[&tid];
            if actual != entry.expected {
                let detail = json!({"cause": cause, "comm": entry.comm, "role": entry.role,
                    "batch": entry.batch, "expected": entry.expected, "actual": actual});
                self.record_v1(state, "drift", true, Some(tid), detail);
            }
        }
    }

    /// Applies, and reads back, the mask the current phase gives every
    /// registered thread. Policies never change at a transition.
    fn apply_phase_v1(&self, state: &mut StateV1, cause: &str) {
        let tids: Vec<i32> = state.registry.keys().copied().collect();
        for tid in tids {
            let entry = &state.registry[&tid];
            let mask = self.mask_for_v1(state.phase, entry.role, entry.batch);
            self.apply_mask_v1(state, tid, &mask, cause);
            if let Some(entry) = state.registry.get_mut(&tid) {
                entry.expected.mask = mask;
            }
        }
    }

    /// Checks every live thread (delta §3.2, "The audit"): a registered
    /// thread against its expectation, recorded and then repaired where
    /// repair is allowed (masks, and lowering a policy, never raising one);
    /// an unregistered thread listed with its name and left untouched; a
    /// thread that vanishes counted as exited.
    fn audit_v1(&self, state: &mut StateV1, cause: &'static str) {
        let tasks = match self.os.tasks_v1() {
            Ok(tasks) => tasks,
            Err(error) => {
                self.failed_call_v1(state, 0, cause, "list threads", &error);
                return;
            }
        };
        let mut unregistered = Vec::new();
        let mut exited = 0usize;
        let mut checked = 0usize;
        for &tid in &tasks {
            let Some(entry) = state.registry.get(&tid).cloned() else {
                let comm = self.os.comm_v1(tid);
                if comm.is_empty() {
                    exited += 1;
                } else {
                    unregistered.push(json!({"tid": tid, "comm": comm}));
                }
                continue;
            };
            let (mask, policy) = match (self.os.mask_v1(tid), self.os.policy_v1(tid)) {
                (Ok(mask), Ok(policy)) => (mask, policy),
                (Err(error), _) | (_, Err(error)) if error.raw_os_error() == Some(ESRCH_V1) => {
                    exited += 1;
                    continue;
                }
                (Err(error), _) | (_, Err(error)) => {
                    self.failed_call_v1(state, tid, cause, "read placement", &error);
                    continue;
                }
            };
            checked += 1;
            let actual = PlacementV1 { mask, policy };
            if actual == entry.expected {
                continue;
            }
            let detail = json!({"cause": cause, "comm": entry.comm, "role": entry.role,
                "batch": entry.batch, "expected": entry.expected, "actual": actual});
            self.record_v1(state, "audit_mismatch", true, Some(tid), detail);
            if mask != entry.expected.mask {
                let readback = self.apply_mask_v1(state, tid, &entry.expected.mask, "audit repair");
                let detail = json!({"cause": cause, "mask": readback});
                self.record_v1(state, "repair", false, Some(tid), detail);
            }
            if policy == PolicyV1::Normal && entry.expected.policy == PolicyV1::Idle {
                let readback = self
                    .os
                    .set_idle_v1(tid)
                    .and_then(|()| self.os.policy_v1(tid));
                let detail = json!({"cause": cause,
                    "policy": readback.as_ref().ok(),
                    "error": readback.as_ref().err().map(ToString::to_string)});
                let failed = !matches!(readback, Ok(PolicyV1::Idle));
                self.record_v1(state, "repair", failed, Some(tid), detail);
            }
        }
        let live: BTreeSet<i32> = tasks.iter().copied().collect();
        exited += state
            .registry
            .keys()
            .filter(|tid| !live.contains(tid))
            .count();
        let detail = json!({"cause": cause, "checked": checked, "exited": exited,
            "unregistered_count": unregistered.len(), "unregistered": unregistered});
        self.record_v1(state, "audit", false, None, detail);
    }

    fn attach_v1(&'static self, output: &Path) -> Result<RunV1, String> {
        check(
            CURRENT_V1.get().is_none(),
            "cpu placement: this thread is already placed",
        )?;
        let tid = self.os.tid_v1();
        let mut state = self.lock_v1();
        check(
            state.run.is_none(),
            "cpu placement: another run is attached",
        )?;
        if !state.registry.is_empty() {
            let detail = json!({"cause": "attach", "entries": state.registry.len()});
            self.record_v1(&mut state, "registry_not_empty", true, Some(tid), detail);
            return Err("cpu placement: threads of an earlier run are still registered".into());
        }
        state.generation += 1;
        let generation = state.generation;
        state.phase = PhaseV1::Solo;
        state.run = Some(RunStateV1 {
            generation,
            output: output.to_path_buf(),
            invocation: None,
            detaching: false,
            first_epoch: state.epoch,
            counts: BTreeMap::new(),
            degradations: 0,
            kept_degradations: Vec::new(),
            events: Vec::new(),
            launches: Vec::new(),
            launches_reported: 0,
        });
        let detail = json!({"mode": self.mode});
        self.record_v1(&mut state, "attach", false, Some(tid), detail);
        // The run thread: learner role, on G, at normal policy.
        self.register_locked_v1(&mut state, tid, RoleV1::Learner, None, generation, false);
        drop(state);
        CURRENT_V1.set(Some(CurrentV1 {
            controller: self,
            generation,
            role: RoleV1::Learner,
            batch: None,
            idle: false,
        }));
        Ok(RunV1 {
            controller: self,
            generation,
            tid,
            done: false,
            _thread: PhantomData,
        })
    }

    /// Waits, without the placement lock, until every parse-ahead helper the
    /// run reserved has deregistered and exited.
    fn drain_helpers_v1(&self) {
        let mut reserved = self
            .reserved_helpers
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while *reserved > 0 {
            reserved = self
                .helper_released
                .wait(reserved)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The run's last act (delta §3.2, "Run ownership"): its parse-ahead
    /// helpers stop taking work, the drain waits for them, and then, under
    /// the lock, it audits, removes the run thread, requires that no other
    /// entry remains, records the detach and clears the run. Returns the
    /// run's receipt and the receipt number it reserved under its writer
    /// lock, if it took that lock.
    fn detach_v1(
        &self,
        generation: u64,
        tid: i32,
        outcome: Result<&Value, &str>,
    ) -> (Value, Option<InvocationV1>) {
        if let Some(run) = self
            .lock_v1()
            .run
            .as_mut()
            .filter(|run| run.generation == generation)
        {
            // Helpers check this before each claim: none drains its run's
            // remaining queued parses while detach waits for it.
            run.detaching = true;
        }
        self.drain_helpers_v1();
        let mut state = self.lock_v1();
        self.audit_v1(&mut state, "detach");
        if state
            .registry
            .get(&tid)
            .is_some_and(|entry| entry.generation == generation)
        {
            state.registry.remove(&tid);
            self.record_v1(&mut state, "deregister", false, Some(tid), Value::Null);
        }
        if !state.registry.is_empty() {
            let entries: Vec<Value> = state
                .registry
                .iter()
                .map(|(tid, entry)| {
                    json!({"tid": tid, "comm": entry.comm, "role": entry.role,
                        "batch": entry.batch, "run_generation": entry.generation})
                })
                .collect();
            let detail = json!({"cause": "detach", "entries": entries});
            self.record_v1(&mut state, "registry_not_empty", true, Some(tid), detail);
            state.registry.clear();
        }
        if state.phase != PhaseV1::Solo {
            let detail = json!({"phase": state.phase});
            self.record_v1(
                &mut state,
                "overlap_open_at_detach",
                true,
                Some(tid),
                detail,
            );
            state.epoch += 1;
            state.phase = PhaseV1::Solo;
        }
        self.record_v1(&mut state, "detach", false, Some(tid), Value::Null);
        let receipt = self.receipt_v1(&state, outcome);
        let invocation = state.run.take().and_then(|run| run.invocation);
        drop(state);
        CURRENT_V1.set(None);
        (receipt, invocation)
    }

    fn receipt_v1(&self, state: &StateV1, outcome: Result<&Value, &str>) -> Value {
        let partition = self.mode == PlacementModeV1::Partition;
        let run = state.run.as_ref();
        let launches = run.map_or(&[][..], |run| &run.launches[..]);
        json!({"schema": RECEIPT_SCHEMA_V1,
            "entry": "ordinary",
            "invocation": run.and_then(|run| run.invocation.as_ref()).map(|invocation| invocation.index),
            "mode": self.mode,
            "granted_cpus": self.granted,
            "collection_cpus": partition.then_some(self.collection),
            "learner_cpus": partition.then_some(self.learner),
            "topology": self.topology,
            "run_generation": run.map(|run| run.generation),
            "epochs": [run.map(|run| run.first_epoch), state.epoch],
            "event_counts": run.map(|run| &run.counts),
            "degradation_events": run.map_or(0, |run| run.degradations),
            "degradations": run.map(|run| &run.kept_degradations),
            "events": run.map(|run| &run.events),
            "events_dropped": 0,
            "unattached_degradation_events": state.unattached_degradations,
            "external_collector": (!launches.is_empty())
                .then(|| json!({"backend": EXTERNAL_BACKEND_V1, "launches": launches})),
            "completed_iterations": outcome.ok().and_then(|result| result.get("completed_iterations")),
            "error": outcome.err()})
    }

    fn open_v1(&'static self, generation: u64, batch: usize) -> Result<OverlapGuardV1, String> {
        let mut state = self.lock_v1();
        if !state
            .run
            .as_ref()
            .is_some_and(|run| run.generation == generation && !run.detaching)
        {
            let detail = json!({"cause": "open_overlap", "batch": batch,
                "thread_generation": generation});
            self.record_v1(&mut state, "stale_generation", true, None, detail);
            return Err(REFUSED_WORKER_V1.to_owned());
        }
        if let PhaseV1::Overlap { .. } = state.phase {
            let detail = json!({"open": state.phase, "batch": batch});
            self.record_v1(&mut state, "overlap_already_open", true, None, detail);
        }
        self.drift_v1(&mut state, "open_overlap");
        state.epoch += 1;
        let epoch = state.epoch;
        state.phase = PhaseV1::Overlap { batch, epoch };
        self.apply_phase_v1(&mut state, "open_overlap");
        self.record_v1(
            &mut state,
            "open_overlap",
            false,
            None,
            json!({"batch": batch}),
        );
        self.audit_v1(&mut state, "open_overlap");
        Ok(OverlapGuardV1 {
            token: OverlapTokenV1 {
                controller: self,
                generation,
                batch,
                epoch,
            },
        })
    }

    fn close_v1(&self, token: &OverlapTokenV1, cause: &'static str) -> bool {
        let mut state = self.lock_v1();
        self.close_locked_v1(&mut state, token, cause)
    }

    /// Closes the overlap `token` names, only while it is still the open one:
    /// a new epoch, the solo phase, and every registered thread on G.
    fn close_locked_v1(
        &self,
        state: &mut StateV1,
        token: &OverlapTokenV1,
        cause: &'static str,
    ) -> bool {
        let open = PhaseV1::Overlap {
            batch: token.batch,
            epoch: token.epoch,
        };
        if state.phase != open {
            let detail = json!({"cause": cause, "batch": token.batch, "epoch": token.epoch});
            self.record_v1(state, "obsolete_close", false, None, detail);
            return false;
        }
        self.drift_v1(state, "close_overlap");
        state.epoch += 1;
        state.phase = PhaseV1::Solo;
        self.apply_phase_v1(state, "close_overlap");
        let detail = json!({"cause": cause, "batch": token.batch, "opened_epoch": token.epoch});
        self.record_v1(state, "close_overlap", false, None, detail);
        self.audit_v1(state, "close_overlap");
        true
    }

    fn spawn_child_locked_v1<T>(
        &self,
        current: CurrentV1,
        spawn: impl FnOnce() -> io::Result<T>,
    ) -> io::Result<T> {
        let tid = self.os.tid_v1();
        let mut state = self.lock_v1();
        let placement = self.observe_v1(&mut state, tid, "external launch");
        // The child inherits what was observed, for good: compare it with the
        // launching thread's expectation now (review round 1, finding 5). A
        // failed read is already a degradation event.
        let entry = state
            .registry
            .get(&tid)
            .filter(|entry| entry.generation == current.generation)
            .cloned();
        match (entry, placement) {
            (Some(entry), Some(actual)) if actual != entry.expected => {
                let detail = json!({"comm": entry.comm, "role": entry.role,
                    "batch": entry.batch, "expected": entry.expected, "actual": actual});
                self.record_v1(&mut state, "launch_mismatch", true, Some(tid), detail);
            }
            (None, Some(actual)) => {
                let detail = json!({"role": current.role, "batch": current.batch,
                    "thread_generation": current.generation, "actual": actual});
                self.record_v1(&mut state, "launch_unregistered", true, Some(tid), detail);
            }
            _ => {}
        }
        let result = spawn();
        let launch = LaunchV1 {
            backend: EXTERNAL_BACKEND_V1,
            epoch: state.epoch,
            phase: state.phase,
            role: current.role,
            batch: current.batch,
            mask: placement.map(|placement| placement.mask),
            policy: placement.map(|placement| placement.policy),
            launched: result.is_ok(),
        };
        let detail = serde_json::to_value(&launch).unwrap_or(Value::Null);
        self.record_v1(&mut state, "external_launch", false, Some(tid), detail);
        if let Some(run) = state.run.as_mut() {
            if run.launches.len() < MAX_KEPT_LAUNCHES_V1 {
                run.launches.push(launch);
            }
        }
        drop(state);
        result
    }
}

#[cfg(test)]
pub(crate) mod stand_in_v1;

/// Test access to a controller. Tests never install the process-global one,
/// so concurrent tests keep the disabled path.
#[cfg(test)]
pub(crate) mod test_support_v1 {

    use super::*;

    impl ControllerV1 {
        /// A controller that lives for the rest of the test process.
        pub(crate) fn leak_v1(
            spec: PlacementSpecV1,
            os: Box<dyn OsV1>,
            topology: TopologyV1,
        ) -> Result<&'static Self, String> {
            Ok(Box::leak(Box::new(Self::new_v1(spec, os, topology)?)))
        }

        pub(crate) fn history_v1(&self) -> Vec<EventV1> {
            self.lock_v1().history.clone()
        }

        pub(crate) fn phase_v1(&self) -> PhaseV1 {
            self.lock_v1().phase
        }

        pub(crate) fn attached_v1(&self) -> Option<u64> {
            self.lock_v1().run.as_ref().map(|run| run.generation)
        }

        /// Every registered thread: its id, role, batch and expectation.
        pub(crate) fn registered_v1(&self) -> Vec<(i32, RoleV1, Option<usize>, PlacementV1)> {
            self.lock_v1()
                .registry
                .iter()
                .map(|(tid, entry)| (*tid, entry.role, entry.batch, entry.expected))
                .collect()
        }

        pub(crate) fn reserved_helpers_v1(&self) -> usize {
            *self
                .reserved_helpers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        }

        /// (G, C, L).
        pub(crate) fn sets_v1(&self) -> (CpuSetV1, CpuSetV1, CpuSetV1) {
            (self.granted, self.collection, self.learner)
        }

        pub(crate) fn os_v1(&self) -> &dyn OsV1 {
            &*self.os
        }

        pub(crate) fn audit_for_test_v1(&self) {
            let mut state = self.lock_v1();
            self.audit_v1(&mut state, "test");
        }
    }

    /// A controller for tests: the kernel's calls on 64-bit Linux, with G the
    /// calling thread's affinity, and elsewhere a stand-in on CPUs 0-7. With
    /// `split` k, a partition puts G's first k CPUs in C and the rest in L.
    /// None when G is too small for that partition.
    pub(crate) fn platform_controller_v1(
        mode: PlacementModeV1,
        split: Option<usize>,
    ) -> Option<&'static ControllerV1> {
        let (os, topology) = platform_os_v1();
        let granted = os.mask_v1(os.tid_v1()).expect("the test thread's affinity");
        let cpus: Vec<usize> = granted.cpus_v1().collect();
        let sets = match (mode, split) {
            (PlacementModeV1::Partition, Some(k)) if (1..cpus.len()).contains(&k) => {
                let collection = CpuSetV1::of_v1(cpus[..k].iter().copied()).ok()?;
                let learner = CpuSetV1::of_v1(cpus[k..].iter().copied()).ok()?;
                Some((collection.list_v1(), learner.list_v1()))
            }
            (PlacementModeV1::Partition, _) => return None,
            _ => None,
        };
        let spec = PlacementSpecV1 {
            schema: SPEC_SCHEMA_V1.into(),
            mode,
            collection_cpus: sets.as_ref().map(|sets| sets.0.clone()),
            learner_cpus: sets.map(|sets| sets.1),
        };
        Some(ControllerV1::leak_v1(spec, os, topology).expect("a test placement"))
    }

    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    fn platform_os_v1() -> (Box<dyn OsV1>, TopologyV1) {
        let topology = linux_v1::topology_v1().expect("the test host's topology");
        (Box::new(linux_v1::LinuxOsV1), topology)
    }

    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    fn platform_os_v1() -> (Box<dyn OsV1>, TopologyV1) {
        let os = stand_in_v1::StandInOsV1::leak_v1(CpuSetV1::parse_v1("0-7").expect("CPU list"));
        (Box::new(stand_in_v1::StandInHandleV1(os)), os.topology_v1())
    }

    /// A partition with exactly these sets: the kernel's calls on 64-bit
    /// Linux, with G the calling thread's affinity, and elsewhere a stand-in
    /// on CPUs 0-7. The sets must split G.
    pub(crate) fn platform_partition_controller_v1(
        collection: CpuSetV1,
        learner: CpuSetV1,
    ) -> &'static ControllerV1 {
        let (os, topology) = platform_os_v1();
        let spec = PlacementSpecV1 {
            schema: SPEC_SCHEMA_V1.into(),
            mode: PlacementModeV1::Partition,
            collection_cpus: Some(collection.list_v1()),
            learner_cpus: Some(learner.list_v1()),
        };
        ControllerV1::leak_v1(spec, os, topology).expect("a test partition")
    }

    /// The CPUs a test controller is granted on this platform: the calling
    /// thread's affinity on 64-bit Linux, and CPUs 0-7 elsewhere.
    pub(crate) fn platform_granted_v1() -> CpuSetV1 {
        let (os, _) = platform_os_v1();
        os.mask_v1(os.tid_v1()).expect("the test thread's affinity")
    }

    /// The receipts a run wrote under `output`, in the order of their
    /// numbers. Reservations not yet published (`.partial`) are left out.
    pub(crate) fn receipts_v1(output: &Path) -> Vec<Value> {
        let directory = output.join(RECEIPT_DIRECTORY_V1);
        let mut paths: Vec<PathBuf> = match std::fs::read_dir(directory) {
            Ok(entries) => entries
                .map(|entry| entry.expect("receipt entry").path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.ends_with(".json"))
                })
                .collect(),
            Err(_) => return Vec::new(),
        };
        paths.sort_by_key(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .and_then(invocation_index_v1)
        });
        paths
            .iter()
            .map(|path| {
                serde_json::from_slice(&std::fs::read(path).expect("receipt"))
                    .expect("receipt JSON")
            })
            .collect()
    }

    /// Whether an output-relative path is a placement receipt.
    pub(crate) fn is_receipt_path_v1(relative: &Path) -> bool {
        relative.starts_with(RECEIPT_DIRECTORY_V1)
    }

    impl ControllerV1 {
        /// The events recorded in run `generation`, in order.
        pub(crate) fn run_history_v1(&self, generation: u64) -> Vec<EventV1> {
            self.history_v1()
                .into_iter()
                .filter(|event| event.generation == Some(generation))
                .collect()
        }

        pub(crate) fn mode_v1(&self) -> PlacementModeV1 {
            self.mode
        }

        /// Every registered thread whose actual placement differs from its
        /// expectation, read under the placement lock (so no transition or
        /// registration falls between the two). Exited threads are skipped.
        pub(crate) fn mismatches_for_test_v1(&self) -> Vec<(i32, PlacementV1, PlacementV1)> {
            let state = self.lock_v1();
            state
                .registry
                .iter()
                .filter_map(|(tid, entry)| {
                    let actual = PlacementV1 {
                        mask: self.os.mask_v1(*tid).ok()?,
                        policy: self.os.policy_v1(*tid).ok()?,
                    };
                    (actual != entry.expected).then_some((*tid, entry.expected, actual))
                })
                .collect()
        }
    }

    /// Runs `body` with `controller` as this thread's installed placement.
    pub(crate) fn with_installed_v1<R>(
        controller: &'static ControllerV1,
        body: impl FnOnce() -> R,
    ) -> R {
        struct RestoreV1(Option<&'static ControllerV1>);
        impl Drop for RestoreV1 {
            fn drop(&mut self) {
                TEST_INSTALLED_V1.set(self.0);
            }
        }
        let _restore = RestoreV1(TEST_INSTALLED_V1.replace(Some(controller)));
        body()
    }

    /// Placement locks this thread has taken.
    pub(crate) fn locks_taken_v1() -> u64 {
        LOCKS_TAKEN_FOR_TEST_V1.get()
    }

    impl ControllerV1 {
        /// Sets (or, with None, clears) the hook this controller runs at
        /// each [`HookPointV1`].
        pub(crate) fn set_test_hook_v1(&self, hook: Option<TestHookV1>) {
            *self
                .test_hook
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = hook;
        }
    }

    /// The address of the calling thread's controller, if it is placed.
    pub(crate) fn current_controller_address_v1() -> Option<usize> {
        CURRENT_V1
            .get()
            .map(|current| controller_address_v1(current.controller))
    }

    /// Runs `body` with `hook` armed for the receipts written under
    /// `directory`: the hook runs while each receipt is being written, before
    /// it is complete. One armed hook at a time, across test threads.
    pub(crate) fn with_receipt_hook_v1<R>(
        directory: &Path,
        hook: impl Fn(&Path) + Send + Sync + 'static,
        body: impl FnOnce() -> R,
    ) -> R {
        static ARMED: Mutex<()> = Mutex::new(());
        struct DisarmV1;
        impl Drop for DisarmV1 {
            fn drop(&mut self) {
                *RECEIPT_HOOK_V1
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
            }
        }
        let _armed = ARMED.lock().unwrap_or_else(PoisonError::into_inner);
        let hook: ReceiptHookV1 = std::sync::Arc::new(hook);
        *RECEIPT_HOOK_V1
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((directory.to_path_buf(), hook));
        let _disarm = DisarmV1;
        body()
    }

    /// Runs `body` on a thread registered (with `role`) in a run that has
    /// since detached, while the next run of `controller` is attached: every
    /// thread `body` creates at a role site carries a stale run generation
    /// (delta §3.2, "Generation check"). The first run detaches with that
    /// thread still registered, which it records as a degradation. Returns
    /// what `body` returns.
    pub(crate) fn on_stale_thread_v1<R: Send>(
        controller: &'static ControllerV1,
        role: RoleV1,
        body: impl FnOnce() -> R + Send,
    ) -> R {
        std::thread::scope(|scope| {
            with_installed_v1(controller, || {
                let output = Path::new("/never-written");
                let first = attach_run_v1(false, output)
                    .expect("the first run attaches")
                    .expect("placement is installed");
                let child = child_v1(role);
                let (registered_tx, registered_rx) = std::sync::mpsc::channel();
                let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
                let stale = scope.spawn(move || {
                    let _registration = register_v1(child);
                    registered_tx.send(()).expect("the test waits");
                    go_rx.recv().expect("the test starts the body");
                    body()
                });
                registered_rx
                    .recv()
                    .expect("the stale thread registers in the first run");
                first
                    .finish_v1(Ok(json!({})))
                    .expect("the first run detaches");
                let second = attach_run_v1(false, output)
                    .expect("the next run attaches")
                    .expect("placement is installed");
                go_tx.send(()).expect("the stale thread waits");
                let result = stale.join();
                second
                    .finish_v1(Ok(json!({})))
                    .expect("the next run detaches");
                result.unwrap_or_else(|payload| std::panic::resume_unwind(payload))
            })
        })
    }

    /// The calling thread's placement, if it is placed: run generation, role
    /// and batch.
    pub(crate) fn current_v1() -> Option<(u64, RoleV1, Option<usize>)> {
        CURRENT_V1
            .get()
            .map(|current| (current.generation, current.role, current.batch))
    }

    impl OverlapTokenV1 {
        pub(crate) fn epoch_v1(&self) -> u64 {
            self.epoch
        }
    }

    impl HelperReservationV1 {
        /// The address of the reserving run's controller.
        pub(crate) fn controller_address_v1(&self) -> usize {
            controller_address_v1(self.child.controller)
        }
    }

    /// A controller's address, which keys the parse-ahead helpers' test plan.
    pub(crate) fn controller_address_v1(controller: &ControllerV1) -> usize {
        controller as *const ControllerV1 as usize
    }

    impl OverlapGuardV1 {
        pub(crate) fn token_v1(&self) -> OverlapTokenV1 {
            self.token
        }
    }
}

#[cfg(test)]
mod tests;
