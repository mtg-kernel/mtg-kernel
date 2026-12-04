//! A stand-in for placement's system calls, so that the controller's logic
//! runs in tests on every platform. It keeps each thread's mask and policy in
//! memory. A thread created through [`StandInOsV1::spawn_v1`] inherits its
//! creator's, as a Linux thread does; any other thread starts on G at normal
//! policy. Planned outcomes make calls fail, or succeed without effect.

use super::{CpuSetV1, OsV1, PolicyV1, TopologyV1, ESRCH_V1};
use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

static NEXT_TID_V1: AtomicI32 = AtomicI32::new(1_000_000);
/// Stand-in thread ids of threads that have exited, for every stand-in.
static EXITED_V1: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());

/// A thread's stand-in id. Its drop, at the thread's exit, marks it exited.
struct ThreadMarkV1 {
    tid: i32,
}

impl Drop for ThreadMarkV1 {
    fn drop(&mut self) {
        EXITED_V1
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(self.tid);
    }
}

thread_local! {
    static MARK_V1: ThreadMarkV1 = ThreadMarkV1 {
        tid: NEXT_TID_V1.fetch_add(1, Ordering::Relaxed),
    };
    /// The creator's placement, for a thread created by `spawn_v1`.
    static INHERITED_V1: Cell<Option<(CpuSetV1, PolicyV1)>> = const { Cell::new(None) };
}

/// The calling thread's stand-in id, the same in every stand-in.
pub(crate) fn tid_v1() -> i32 {
    MARK_V1.with(|mark| mark.tid)
}

fn exited_v1(tid: i32) -> bool {
    EXITED_V1
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&tid)
}

/// One stand-in thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadV1 {
    pub(crate) mask: CpuSetV1,
    pub(crate) policy: PolicyV1,
    pub(crate) comm: String,
}

/// Planned outcomes.
#[derive(Debug, Default)]
pub(crate) struct PlannedV1 {
    /// Setting these threads' masks fails.
    pub(crate) failing_set_mask: BTreeSet<i32>,
    /// Setting these threads' masks succeeds and changes nothing.
    pub(crate) ignored_set_mask: BTreeSet<i32>,
    /// Lowering these threads' policies fails.
    pub(crate) failing_set_idle: BTreeSet<i32>,
    /// These threads are listed as live and answer as exited.
    pub(crate) vanishing: BTreeSet<i32>,
}

pub(crate) struct StandInOsV1 {
    granted: CpuSetV1,
    threads: Mutex<BTreeMap<i32, ThreadV1>>,
    planned: Mutex<PlannedV1>,
}

impl StandInOsV1 {
    /// A stand-in on `granted` that lives for the rest of the test process.
    pub(crate) fn leak_v1(granted: CpuSetV1) -> &'static Self {
        Box::leak(Box::new(Self {
            granted,
            threads: Mutex::new(BTreeMap::new()),
            planned: Mutex::new(PlannedV1::default()),
        }))
    }

    /// Every granted CPU online, with equal feature flags.
    pub(crate) fn topology_v1(&self) -> TopologyV1 {
        TopologyV1 {
            online: self.granted,
            flags: self
                .granted
                .cpus_v1()
                .map(|cpu| (cpu, "fpu sse2".to_owned()))
                .collect(),
            wsl_guest: false,
        }
    }

    fn threads_v1(&self) -> MutexGuard<'_, BTreeMap<i32, ThreadV1>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn planned_v1(&self) -> MutexGuard<'_, PlannedV1> {
        self.planned.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Makes the calling thread known: inherited from its creator, or on G at
    /// normal policy. Returns its id.
    pub(crate) fn enter_v1(&self) -> i32 {
        let tid = tid_v1();
        let mut threads = self.threads_v1();
        threads.entry(tid).or_insert_with(|| {
            let (mask, policy) = INHERITED_V1
                .take()
                .unwrap_or((self.granted, PolicyV1::Normal));
            let comm: String = std::thread::current()
                .name()
                .unwrap_or("unnamed")
                .chars()
                .take(15)
                .collect();
            ThreadV1 { mask, policy, comm }
        });
        tid
    }

    pub(crate) fn thread_v1(&self, tid: i32) -> Option<ThreadV1> {
        self.threads_v1().get(&tid).cloned()
    }

    /// Changes a thread's placement behind the controller's back.
    pub(crate) fn force_v1(&self, tid: i32, mask: Option<CpuSetV1>, policy: Option<PolicyV1>) {
        let mut threads = self.threads_v1();
        let thread = threads.get_mut(&tid).expect("a known stand-in thread");
        if let Some(mask) = mask {
            thread.mask = mask;
        }
        if let Some(policy) = policy {
            thread.policy = policy;
        }
    }

    /// Creates a thread that starts with the caller's stand-in placement.
    pub(crate) fn spawn_v1<T: Send + 'static>(
        &'static self,
        name: &str,
        body: impl FnOnce() -> T + Send + 'static,
    ) -> std::thread::JoinHandle<T> {
        let creator = self.enter_v1();
        let thread = self.thread_v1(creator).expect("the creator is known");
        let inherited = (thread.mask, thread.policy);
        std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                INHERITED_V1.set(Some(inherited));
                self.enter_v1();
                body()
            })
            .expect("stand-in thread spawn")
    }

    fn gone_v1(&self, tid: i32) -> bool {
        exited_v1(tid) || self.planned_v1().vanishing.contains(&tid)
    }
}

/// What a controller holds: a handle on a leaked stand-in.
pub(crate) struct StandInHandleV1(pub(crate) &'static StandInOsV1);

fn no_such_thread_v1() -> io::Error {
    io::Error::from_raw_os_error(ESRCH_V1)
}

impl OsV1 for StandInHandleV1 {
    fn tid_v1(&self) -> i32 {
        self.0.enter_v1()
    }

    fn mask_v1(&self, tid: i32) -> io::Result<CpuSetV1> {
        if self.0.gone_v1(tid) {
            return Err(no_such_thread_v1());
        }
        self.0
            .threads_v1()
            .get(&tid)
            .map(|thread| thread.mask)
            .ok_or_else(no_such_thread_v1)
    }

    fn set_mask_v1(&self, tid: i32, mask: &CpuSetV1) -> io::Result<()> {
        if self.0.planned_v1().failing_set_mask.contains(&tid) {
            return Err(io::Error::other("planned sched_setaffinity failure"));
        }
        if self.0.gone_v1(tid) {
            return Err(no_such_thread_v1());
        }
        let ignored = self.0.planned_v1().ignored_set_mask.contains(&tid);
        let mut threads = self.0.threads_v1();
        let thread = threads.get_mut(&tid).ok_or_else(no_such_thread_v1)?;
        if !ignored {
            thread.mask = *mask;
        }
        Ok(())
    }

    fn policy_v1(&self, tid: i32) -> io::Result<PolicyV1> {
        if self.0.gone_v1(tid) {
            return Err(no_such_thread_v1());
        }
        self.0
            .threads_v1()
            .get(&tid)
            .map(|thread| thread.policy)
            .ok_or_else(no_such_thread_v1)
    }

    fn set_idle_v1(&self, tid: i32) -> io::Result<()> {
        if self.0.planned_v1().failing_set_idle.contains(&tid) {
            return Err(io::Error::other("planned sched_setscheduler failure"));
        }
        if self.0.gone_v1(tid) {
            return Err(no_such_thread_v1());
        }
        let mut threads = self.0.threads_v1();
        threads.get_mut(&tid).ok_or_else(no_such_thread_v1)?.policy = PolicyV1::Idle;
        Ok(())
    }

    fn tasks_v1(&self) -> io::Result<Vec<i32>> {
        let vanishing = self.0.planned_v1().vanishing.clone();
        let threads = self.0.threads_v1();
        Ok(threads
            .keys()
            .copied()
            .filter(|tid| vanishing.contains(tid) || !exited_v1(*tid))
            .collect())
    }

    fn comm_v1(&self, tid: i32) -> String {
        if self.0.gone_v1(tid) {
            return String::new();
        }
        self.0
            .threads_v1()
            .get(&tid)
            .map(|thread| thread.comm.clone())
            .unwrap_or_default()
    }
}
