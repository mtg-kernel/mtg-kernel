//! Pooled collection (E3, design v5 §6, §7.2, §7.5, §8): the learner's side of remote play.
//!
//! - **Sessions.** A [`PeerSessionV1`] is one admitted actor (HELLO, identical build). Per
//!   batch the learner sends a VERSION naming the batch's collect command and leases only after
//!   the actor's VERSION_ACK carries the learner's own state digest.
//! - **Leases.** During a batch, one pump per peer leases the earliest gaps to the peer (holder
//!   `peer-<name>`), at most its worker count at a time, announces the gap (GAP) when it moves,
//!   and revokes a peer's expired generation when the slot is reissued.
//! - **Admission (§7.2 item 2).** The peer's reader admits frames at the transport: lineage,
//!   epoch, build, schema and the lease binding (the batch's behavior digest and a slot inside
//!   it). A binding mismatch ejects the session; a wire-digest mismatch drops the frame and
//!   re-leases the slot. Any generation is admitted (§7.2 items 1 and 4).
//! - **Verify and commit (§7.5).** Records go to R ordinary workers, and the gap's record to a
//!   dedicated gap worker with its own reserve (§8.2). A worker reserves the decoded length,
//!   opens and parses the record once, checks the leased episode and the retry identity, then
//!   submits through the batch's commit path; the peer gets its ACK only after COMPLETE.
//! - **Late frames.** A frame for a batch whose workers have ended (sealed, committed, or open
//!   with every slot committed) is judged inline on the compare-only path, which never writes.

// The transport file's peers (this milestone) and the bin are the production callers.
#![allow(dead_code)]

use super::pooled_actor_v1::{
    ledger_sha256_v1, own_build_v1, record_schema_v1, BatchVersionV1, LeaseBindingV1,
};
use super::pooled_carrier_v1::{CarrierStreamV1, ChildGuardV1};
use super::pooled_commit_v1::BatchCommitterV1;
use super::pooled_frames_v1::{
    payload_digest_matches_v1, read_frame_v1, write_frame_v1, DecodedBudgetV1, FrameHeaderV1,
    FrameV1, RecordIdentityV1, FRAME_SCHEMA_V1,
};
use super::pooled_ingest_v1::{
    BatchPhaseV1, IngestDecisionV1, SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1,
    SubmissionV1,
};
use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn default_receiver_workers() -> usize {
    2
}

fn default_decoded_budget_bytes() -> u64 {
    1 << 30
}

fn default_record_bound_bytes() -> u64 {
    64 << 20
}

fn default_version_wait_ms() -> u64 {
    600_000
}

/// The receiver's sizes (§8.1, §10.2): R ordinary workers, the decoded-memory budget shared by
/// every connection, and the record bound, which is also the gap reserve (one record).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ReceiverSettingsV1 {
    #[serde(default = "default_receiver_workers")]
    pub(crate) workers: usize,
    #[serde(default = "default_decoded_budget_bytes")]
    pub(crate) decoded_budget_bytes: u64,
    #[serde(default = "default_record_bound_bytes")]
    pub(crate) record_bound_bytes: u64,
    /// How long a batch waits for a peer's VERSION_ACK before leasing without that peer.
    #[serde(default = "default_version_wait_ms")]
    pub(crate) version_wait_ms: u64,
}

impl Default for ReceiverSettingsV1 {
    fn default() -> Self {
        Self {
            workers: default_receiver_workers(),
            decoded_budget_bytes: default_decoded_budget_bytes(),
            record_bound_bytes: default_record_bound_bytes(),
            version_wait_ms: default_version_wait_ms(),
        }
    }
}

/// Test hooks for P7's receiver case and its negative controls (§8.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReceiverHooksV1 {
    /// Ordinary workers take no job while set.
    pub(crate) hold_ordinary_workers: bool,
    /// The gap's record goes to the ordinary workers (a negative control).
    pub(crate) gap_to_ordinary: bool,
    /// No gap reserve (a negative control).
    pub(crate) no_gap_reserve: bool,
    /// Ordinary RTSs wait ungranted while set (P7's sender case); the gap's RTS does not.
    pub(crate) hold_ordinary_grants: bool,
}

/// The decoded memory a record holds while it is verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReservationV1 {
    /// An in-credit body: its worker reserves before decoding.
    None,
    Ordinary(u64),
    Gap,
}

struct RecordJobV1 {
    peer: Arc<PeerSessionV1>,
    batch: Arc<RemoteBatchV1>,
    identity: RecordIdentityV1,
    ledger: Vec<Value>,
    body: Arc<Vec<u8>>,
    reservation: ReservationV1,
}

/// One batch as remote play sees it.
pub(crate) struct RemoteBatchV1 {
    pub(crate) batch: u64,
    pub(crate) committer: Arc<BatchCommitterV1>,
    episodes: Vec<ExpandedEpisodeV1>,
    behavior_sha256: String,
    schema: String,
    tolerance: f32,
    version: BatchVersionV1,
    /// Remote holders by (slot, generation), to revoke an expired generation.
    holders: Mutex<BTreeMap<(u64, u64), Arc<PeerSessionV1>>>,
    failure: Mutex<Option<String>>,
    /// Set while the batch's verify workers run; afterwards frames are judged inline.
    workers_running: AtomicBool,
    /// Set when the batch's collection call has returned.
    done: AtomicBool,
}

impl RemoteBatchV1 {
    pub(crate) fn new_v1(
        committer: Arc<BatchCommitterV1>,
        episodes: Vec<ExpandedEpisodeV1>,
        behavior_sha256: String,
        tolerance: f32,
        command: ExpandedTrainingCommandV1,
        trajectory_format: TrajectoryRecordFormatV1,
        record_envelope: &RecordEnvelopeV1,
    ) -> Result<Self, String> {
        Ok(Self {
            batch: committer.batch_v1(),
            committer,
            episodes,
            behavior_sha256,
            schema: record_schema_v1(trajectory_format, record_envelope)?,
            tolerance,
            version: BatchVersionV1::new_v1(command)?,
            holders: Mutex::new(BTreeMap::new()),
            failure: Mutex::new(None),
            workers_running: AtomicBool::new(false),
            done: AtomicBool::new(false),
        })
    }

    /// The batch's failure from a remote frame, if any.
    pub(crate) fn failure_v1(&self) -> Option<String> {
        lock(&self.failure).clone()
    }

    /// The batch's verify workers start: records are queued for them from now on.
    pub(crate) fn start_workers_v1(&self) {
        self.workers_running.store(true, Ordering::Release);
    }

    fn fail_v1(&self, reason: String) {
        lock(&self.failure).get_or_insert(reason);
    }
}

/// One admitted actor.
pub(crate) struct PeerSessionV1 {
    pub(crate) name: String,
    holder: String,
    workers: usize,
    writer: Mutex<Box<dyn Write + Send>>,
    state: Mutex<PeerStateV1>,
    changed: Condvar,
    guard: Mutex<Option<ChildGuardV1>>,
}

#[derive(Default)]
struct PeerStateV1 {
    alive: bool,
    acked: Option<String>,
    outstanding: BTreeSet<(u64, u64, u64)>,
    announced_gap: Option<(u64, u64)>,
    end: Option<String>,
}

impl PeerSessionV1 {
    fn send_v1(&self, header: &FrameHeaderV1) -> Result<(), String> {
        let mut writer = lock(&self.writer);
        write_frame_v1(&mut *writer, header, &[]).map_err(|e| e.to_string())?;
        writer.flush().map_err(err)
    }

    pub(crate) fn alive_v1(&self) -> bool {
        lock(&self.state).alive
    }

    /// Why the session ended, once it has.
    pub(crate) fn end_v1(&self) -> Option<String> {
        lock(&self.state).end.clone()
    }

    fn forget_v1(&self, key: (u64, u64, u64)) {
        lock(&self.state).outstanding.remove(&key);
        self.changed.notify_all();
    }

    /// Says BYE and waits up to `grace` for the actor to exit.
    pub(crate) fn close_v1(&self, grace: Duration) {
        let _ = self.send_v1(&FrameHeaderV1::Bye {});
        if let Some(guard) = lock(&self.guard).take() {
            guard.finish_v1(grace);
        }
    }
}

/// The learner's receiver: shared by every session and batch of the run.
pub(crate) struct ReceiverV1 {
    pub(crate) settings: ReceiverSettingsV1,
    lineage: String,
    epoch: String,
    build: String,
    state: Mutex<ReceiverStateV1>,
    changed: Condvar,
}

struct ReceiverStateV1 {
    budget: DecodedBudgetV1,
    batches: BTreeMap<u64, Arc<RemoteBatchV1>>,
    ordinary: VecDeque<RecordJobV1>,
    gap_jobs: VecDeque<RecordJobV1>,
    pending_rts: VecDeque<(Arc<PeerSessionV1>, Arc<RemoteBatchV1>, RecordIdentityV1)>,
    grants: BTreeMap<(u64, u64, u64), ReservationV1>,
    hooks: ReceiverHooksV1,
}

impl ReceiverV1 {
    pub(crate) fn new_v1(
        settings: ReceiverSettingsV1,
        lineage: String,
        hooks: ReceiverHooksV1,
    ) -> Result<Arc<Self>, String> {
        ensure(
            settings.workers >= 1,
            "the receiver needs an ordinary worker",
        )?;
        let budget = if hooks.no_gap_reserve {
            DecodedBudgetV1::without_gap_reserve_for_test_v1(settings.decoded_budget_bytes)
        } else {
            DecodedBudgetV1::new_v1(settings.decoded_budget_bytes, settings.record_bound_bytes)
        };
        let mut nonce = [0u8; 16];
        let seed = format!(
            "{lineage}/{}/{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        );
        nonce.copy_from_slice(&Sha256::digest(seed.as_bytes())[..16]);
        Ok(Arc::new(Self {
            settings,
            lineage,
            epoch: hex(&nonce),
            build: own_build_v1()?,
            state: Mutex::new(ReceiverStateV1 {
                budget,
                batches: BTreeMap::new(),
                ordinary: VecDeque::new(),
                gap_jobs: VecDeque::new(),
                pending_rts: VecDeque::new(),
                grants: BTreeMap::new(),
                hooks,
            }),
            changed: Condvar::new(),
        }))
    }

    /// The learner process's epoch (a 128-bit nonce, §6.1).
    pub(crate) fn epoch_v1(&self) -> &str {
        &self.epoch
    }

    pub(crate) fn set_hooks_v1(&self, hooks: ReceiverHooksV1) {
        lock(&self.state).hooks = hooks;
        self.grant_waiting_v1();
        self.changed.notify_all();
    }

    /// Opens a session over `stream`: HELLO_L, then HELLO_A with this learner's own build.
    pub(crate) fn open_session_v1(
        self: &Arc<Self>,
        name: &str,
        workers: usize,
        credit_bytes: u64,
        stream: CarrierStreamV1,
    ) -> Result<Arc<PeerSessionV1>, String> {
        // A refused session's guard ends its actor when this returns early.
        let (mut reader, mut writer, guard) = stream.into_parts_v1();
        let hello = FrameHeaderV1::HelloL {
            lineage: self.lineage.clone(),
            epoch: self.epoch.clone(),
            schema: FRAME_SCHEMA_V1.into(),
            accepted_build: self.build.clone(),
            credit_bytes,
        };
        write_frame_v1(&mut writer, &hello, &[]).map_err(|e| format!("peer {name}: {e}"))?;
        writer.flush().map_err(err)?;
        let answer = read_frame_v1(&mut reader, 0)
            .map_err(|e| format!("peer {name}: {e}"))?
            .ok_or_else(|| format!("peer {name} closed before HELLO_A"))?;
        let FrameHeaderV1::HelloA {
            build,
            workers: actor_workers,
            ..
        } = answer.header
        else {
            return Err(format!("peer {name}: expected HELLO_A"));
        };
        ensure(
            build == self.build,
            &format!("peer {name}: an actor of another build is not admitted"),
        )?;
        let peer = Arc::new(PeerSessionV1 {
            name: name.into(),
            holder: format!("peer-{name}"),
            workers: workers
                .min(usize::try_from(actor_workers).map_err(err)?)
                .max(1),
            writer: Mutex::new(writer),
            state: Mutex::new(PeerStateV1 {
                alive: true,
                ..PeerStateV1::default()
            }),
            changed: Condvar::new(),
            guard: Mutex::new(Some(guard)),
        });
        let receiver = Arc::clone(self);
        let reading = Arc::clone(&peer);
        std::thread::Builder::new()
            .name(format!("e3-peer-{name}"))
            .spawn(move || receiver.read_loop_v1(&reading, &mut reader))
            .map_err(err)?;
        Ok(peer)
    }

    fn read_loop_v1(
        self: &Arc<Self>,
        peer: &Arc<PeerSessionV1>,
        reader: &mut Box<dyn Read + Send>,
    ) {
        let end = loop {
            let frame = match read_frame_v1(reader, self.settings.record_bound_bytes) {
                Ok(Some(frame)) => frame,
                Ok(None) => break "the actor closed its stream".to_string(),
                Err(error) => break error.to_string(),
            };
            if let Err(error) = self.admit_v1(peer, frame) {
                break error;
            }
        };
        self.end_session_v1(peer, end);
    }

    /// A session that ended loses its leases at once: they are reissued (§7.6, actor lost).
    fn end_session_v1(&self, peer: &Arc<PeerSessionV1>, end: String) {
        let outstanding = {
            let mut state = lock(&peer.state);
            state.alive = false;
            state.end.get_or_insert(end);
            std::mem::take(&mut state.outstanding)
        };
        peer.changed.notify_all();
        let batches: Vec<_> = lock(&self.state).batches.values().cloned().collect();
        for batch in batches {
            batch
                .committer
                .with_table_v1(|table| table.expire_holder_v1(&peer.holder, Instant::now()));
        }
        drop(outstanding);
        self.changed.notify_all();
    }

    fn batch_v1(&self, batch: u64) -> Option<Arc<RemoteBatchV1>> {
        lock(&self.state).batches.get(&batch).cloned()
    }

    /// Transport admission of a record identity (§7.2 item 2). `Ok(None)` refuses the frame at
    /// the transport (wrong lineage, epoch, build or schema, or a batch that is not routable);
    /// an error, a record that does not match its lease binding, also ejects the session.
    fn admit_identity_v1(
        &self,
        identity: &RecordIdentityV1,
    ) -> Result<Option<Arc<RemoteBatchV1>>, String> {
        let Some(batch) = self.batch_v1(identity.batch) else {
            return Ok(None);
        };
        if identity.lineage != self.lineage
            || identity.epoch != self.epoch
            || identity.actor_build != self.build
            || identity.schema != batch.schema
        {
            return Ok(None);
        }
        ensure(
            identity.behavior_sha256 == batch.behavior_sha256
                && (identity.slot as usize) < batch.episodes.len(),
            "a record that does not match its lease binding",
        )?;
        Ok(Some(batch))
    }

    fn admit_v1(self: &Arc<Self>, peer: &Arc<PeerSessionV1>, frame: FrameV1) -> Result<(), String> {
        // An ejected session's later frames never reach ingest.
        ensure(peer.alive_v1(), "the session was ejected")?;
        match frame.header {
            FrameHeaderV1::VersionAck { behavior_sha256 } => {
                lock(&peer.state).acked = Some(behavior_sha256);
                peer.changed.notify_all();
                Ok(())
            }
            FrameHeaderV1::Rts { identity } => match self.admit_identity_v1(&identity)? {
                Some(batch) => self.grant_or_hold_v1(peer, &batch, identity),
                None => Ok(()),
            },
            FrameHeaderV1::Record { identity, ledger } => {
                let Some(batch) = self.admit_identity_v1(&identity)? else {
                    return Ok(());
                };
                let key = (identity.batch, identity.slot, identity.generation);
                let reservation = lock(&self.state)
                    .grants
                    .remove(&key)
                    .unwrap_or(ReservationV1::None);
                if !payload_digest_matches_v1(&identity, &frame.body) {
                    // A wire-digest refusal: dropped at the transport, and the slot re-leased.
                    self.release_v1(reservation);
                    self.drop_lease_v1(peer, &batch, key);
                    return Ok(());
                }
                let job = RecordJobV1 {
                    peer: Arc::clone(peer),
                    batch: Arc::clone(&batch),
                    identity,
                    ledger,
                    body: Arc::new(frame.body),
                    reservation,
                };
                let Some(job) = self.enqueue_v1(job) else {
                    return Ok(());
                };
                // The compare-only path (§7.2 item 4), judged inline.
                let reservation = job.reservation;
                let judged = self.judge_v1(&job);
                self.release_v1(reservation);
                if let Err(error) = judged {
                    eprintln!(
                        "e3 receiver: a late record from {} refused: {error}",
                        peer.name
                    );
                }
                Ok(())
            }
            FrameHeaderV1::Fail {
                epoch,
                batch,
                slot,
                generation,
                ledger,
                reason,
            } => {
                let Some(remote) = self.batch_v1(batch).filter(|_| epoch == self.epoch) else {
                    return Ok(());
                };
                ensure(
                    (slot as usize) < remote.episodes.len(),
                    "a FAIL that does not match its lease binding",
                )?;
                let entries = parse_ledger_v1(&ledger)?;
                let submission = SubmissionV1 {
                    slot: slot as usize,
                    generation,
                    source: SubmissionSourceV1::Remote {
                        host: peer.name.clone(),
                    },
                    kind: SubmissionKindV1::Fail {
                        ledger_sha256: ledger_sha256_v1(&entries)?,
                        reason,
                    },
                };
                let outcome = remote
                    .committer
                    .submit_v1(&submission, None, None, entries)?;
                peer.forget_v1((batch, slot, generation));
                self.note_decision_v1(&remote, outcome.decision);
                Ok(())
            }
            FrameHeaderV1::Refuse {
                batch,
                slot,
                generation,
                ..
            } => {
                if let Some(remote) = self.batch_v1(batch) {
                    self.drop_lease_v1(peer, &remote, (batch, slot, generation));
                }
                Ok(())
            }
            FrameHeaderV1::Progress { .. } => Ok(()),
            other => Err(format!("a learner does not accept {}", other.kind_v1())),
        }
    }

    /// Ends `peer`'s lease at once so the slot is reissued.
    fn drop_lease_v1(&self, peer: &PeerSessionV1, batch: &RemoteBatchV1, key: (u64, u64, u64)) {
        peer.forget_v1(key);
        batch
            .committer
            .with_table_v1(|table| table.expire_lease_v1(key.1 as usize, key.2, Instant::now()));
        self.changed.notify_all();
    }

    fn note_decision_v1(&self, batch: &RemoteBatchV1, decision: IngestDecisionV1) {
        match decision {
            IngestDecisionV1::FailBatch { reason }
            | IngestDecisionV1::StopBeforeComplete { reason }
            | IngestDecisionV1::HaltCommitted { reason } => batch.fail_v1(reason),
            _ => {}
        }
        self.changed.notify_all();
    }

    fn is_gap_v1(batch: &RemoteBatchV1, slot: u64) -> bool {
        batch.committer.with_table_v1(|table| table.gap_v1()) == Some(slot as usize)
    }

    /// RTS (§8.1-§8.2): the gap's RTS is granted at once from the gap reserve; an ordinary RTS
    /// when the decoded budget allows, otherwise it waits in arrival order.
    fn grant_or_hold_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        batch: &Arc<RemoteBatchV1>,
        identity: RecordIdentityV1,
    ) -> Result<(), String> {
        let key = (identity.batch, identity.slot, identity.generation);
        let reservation = {
            let mut state = lock(&self.state);
            let gap = Self::is_gap_v1(batch, identity.slot);
            if gap && state.budget.try_reserve_gap_v1(identity.decoded_length) {
                Some(ReservationV1::Gap)
            } else if state.pending_rts.is_empty()
                && !state.hooks.hold_ordinary_grants
                && state.budget.try_reserve_v1(identity.decoded_length)
            {
                Some(ReservationV1::Ordinary(identity.decoded_length))
            } else {
                state.pending_rts.push_back((
                    Arc::clone(peer),
                    Arc::clone(batch),
                    identity.clone(),
                ));
                None
            }
        };
        if let Some(reservation) = reservation {
            lock(&self.state).grants.insert(key, reservation);
            peer.send_v1(&FrameHeaderV1::Grant {
                batch: key.0,
                slot: key.1,
                generation: key.2,
            })?;
        }
        Ok(())
    }

    /// Grants waiting RTSs, in order, while the budget allows.
    fn grant_waiting_v1(&self) {
        loop {
            let granted = {
                let mut guard = lock(&self.state);
                // Disjoint borrows of the waiting requests and the budget.
                let state = &mut *guard;
                // The gap's RTS goes ahead of every waiting request, from the gap reserve, even
                // when it arrived before its slot became the gap (§8.2).
                let gap = state
                    .pending_rts
                    .iter()
                    .position(|(_, batch, identity)| Self::is_gap_v1(batch, identity.slot));
                let gap = gap.filter(|&position| {
                    let bytes = state.pending_rts[position].2.decoded_length;
                    state.budget.try_reserve_gap_v1(bytes)
                });
                if let Some(position) = gap {
                    let (peer, _, identity) =
                        state.pending_rts.remove(position).expect("found above");
                    let key = (identity.batch, identity.slot, identity.generation);
                    state.grants.insert(key, ReservationV1::Gap);
                    Some((peer, key))
                } else if state.hooks.hold_ordinary_grants {
                    None
                } else {
                    match state.pending_rts.front() {
                        Some((_, _, identity))
                            if state.budget.try_reserve_v1(identity.decoded_length) =>
                        {
                            let bytes = identity.decoded_length;
                            let (peer, _, identity) =
                                state.pending_rts.pop_front().expect("checked above");
                            let key = (identity.batch, identity.slot, identity.generation);
                            state.grants.insert(key, ReservationV1::Ordinary(bytes));
                            Some((peer, key))
                        }
                        _ => None,
                    }
                }
            };
            let Some(granted) = granted else {
                return;
            };
            let (peer, key) = granted;
            let _ = peer.send_v1(&FrameHeaderV1::Grant {
                batch: key.0,
                slot: key.1,
                generation: key.2,
            });
        }
    }

    fn release_v1(&self, reservation: ReservationV1) {
        {
            let mut state = lock(&self.state);
            match reservation {
                ReservationV1::None => {}
                ReservationV1::Ordinary(bytes) => state.budget.release_v1(bytes),
                ReservationV1::Gap => state.budget.release_gap_v1(),
            }
        }
        self.grant_waiting_v1();
        self.changed.notify_all();
    }

    /// The batch's collection call has returned: later records are judged inline, then the
    /// pumps and verify workers stop once the queued records are judged. Both flags change
    /// under the receiver's lock, so no record is left queued after its workers end.
    pub(crate) fn close_batch_v1(&self, batch: &RemoteBatchV1) {
        {
            let _state = lock(&self.state);
            batch.workers_running.store(false, Ordering::Release);
            batch.done.store(true, Ordering::Release);
        }
        self.changed.notify_all();
    }

    /// Queues `job` for the batch's verify workers, or hands it back when they have ended.
    fn enqueue_v1(&self, job: RecordJobV1) -> Option<RecordJobV1> {
        let mut state = lock(&self.state);
        if !job.batch.workers_running.load(Ordering::Acquire) {
            return Some(job);
        }
        let gap = !state.hooks.gap_to_ordinary
            && (job.reservation == ReservationV1::Gap
                || Self::is_gap_v1(&job.batch, job.identity.slot));
        if gap {
            state.gap_jobs.push_back(job);
        } else {
            state.ordinary.push_back(job);
        }
        self.changed.notify_all();
        None
    }

    /// One verify worker: the gap worker takes only gap jobs (§8.2), an ordinary worker only
    /// ordinary ones. It returns when `batch` is done and no job of it is left.
    pub(crate) fn verify_loop_v1(&self, batch: &RemoteBatchV1, gap_worker: bool) {
        loop {
            let job = {
                let mut state = lock(&self.state);
                loop {
                    let held = !gap_worker && state.hooks.hold_ordinary_workers;
                    let queue = if gap_worker {
                        &mut state.gap_jobs
                    } else {
                        &mut state.ordinary
                    };
                    if !held {
                        if let Some(job) = queue.pop_front() {
                            break Some(job);
                        }
                    }
                    if batch.done.load(Ordering::Acquire) {
                        break None;
                    }
                    state = self
                        .changed
                        .wait_timeout(state, Duration::from_millis(20))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            };
            let Some(mut job) = job else {
                return;
            };
            if job.reservation == ReservationV1::None {
                job.reservation = self.reserve_for_v1(&job, gap_worker);
            }
            let reservation = job.reservation;
            if let Err(error) = self.judge_v1(&job) {
                // A record that fails verification does not match its lease binding (the
                // leased episode, the retry rule, one open and parse): it never reaches ingest,
                // its slot is re-leased, and the session is ejected (§7.2).
                let end = format!(
                    "ejected: batch {} slot {}: {error}",
                    job.identity.batch, job.identity.slot
                );
                eprintln!("e3 receiver: peer {}: {end}", job.peer.name);
                let key = (
                    job.identity.batch,
                    job.identity.slot,
                    job.identity.generation,
                );
                self.drop_lease_v1(&job.peer, &job.batch, key);
                self.end_session_v1(&job.peer, end);
            }
            self.release_v1(reservation);
        }
    }

    /// Reserves an in-credit body's decoded length, waiting for the budget (never the reader).
    fn reserve_for_v1(&self, job: &RecordJobV1, gap_worker: bool) -> ReservationV1 {
        let bytes = job.identity.decoded_length;
        let mut state = lock(&self.state);
        loop {
            if gap_worker && state.budget.try_reserve_gap_v1(bytes) {
                return ReservationV1::Gap;
            }
            if state.budget.try_reserve_v1(bytes) {
                return ReservationV1::Ordinary(bytes);
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Verifies a record (§7.5 item 2) and submits it; ACK only after COMPLETE (item 5).
    fn judge_v1(&self, job: &RecordJobV1) -> Result<(), String> {
        let identity = &job.identity;
        let batch = &job.batch;
        let slot = identity.slot as usize;
        // A record that could still commit is verified in full first (§7.5 item 2). Against a
        // committed slot, or a sealed or committed batch, the identity decides: an identical
        // record is a no-op and a different one is a conflict (§7.3), whatever its contents.
        let verify = batch.committer.with_table_v1(|table| {
            table.phase_v1() == BatchPhaseV1::Open && !table.committed_v1(slot)
        });
        let entries = parse_ledger_v1(&job.ledger)?;
        ensure(
            ledger_sha256_v1(&entries)? == identity.ledger_sha256
                && entries.len() == identity.attempt as usize,
            "the ledger does not match the record's identity",
        )?;
        let trajectory = if verify {
            let bound = self.settings.record_bound_bytes;
            ensure(
                trajectory_container_v1::record_length_v1(&job.body, bound)?
                    == identity.decoded_length,
                "the decoded length differs from the record's",
            )?;
            let trajectory = trajectory_container_v1::decode_any_v1(&job.body, bound)?;
            let episode = &batch.episodes[slot];
            verify_retry_identity_v1(episode, slot, &entries, batch.tolerance)?;
            let mut expected = episode.clone();
            if identity.attempt > 0 {
                expected.seed = derived_retry_seed_v1(&episode.id, episode.seed, identity.attempt);
            }
            ensure(
                trajectory.episode == expected
                    && trajectory.behavior_state_sha256 == batch.behavior_sha256,
                "the record is not the leased episode on the batch's behavior",
            )?;
            Some(trajectory)
        } else {
            None
        };
        let submission = SubmissionV1 {
            slot,
            generation: identity.generation,
            source: SubmissionSourceV1::Remote {
                host: job.peer.name.clone(),
            },
            kind: SubmissionKindV1::Record(SlotIdentityV1 {
                behavior_sha256: identity.behavior_sha256.clone(),
                payload_sha256: identity.payload_sha256.clone(),
                attempt: identity.attempt,
                ledger_sha256: identity.ledger_sha256.clone(),
            }),
        };
        let outcome =
            batch
                .committer
                .submit_v1(&submission, Some(&job.body), trajectory, entries)?;
        let key = (identity.batch, identity.slot, identity.generation);
        match &outcome.decision {
            IngestDecisionV1::Publish | IngestDecisionV1::AlreadyCommitted => {
                job.peer.forget_v1(key);
                let _ = job.peer.send_v1(&FrameHeaderV1::Ack {
                    batch: key.0,
                    slot: key.1,
                    generation: key.2,
                });
            }
            _ => job.peer.forget_v1(key),
        }
        self.note_decision_v1(batch, outcome.decision);
        Ok(())
    }

    /// Registers `batch` for routing, sends each live peer its VERSION and waits for the
    /// matching VERSION_ACK. Returns the peers that may lease in this batch.
    pub(crate) fn open_batch_v1(
        &self,
        batch: &Arc<RemoteBatchV1>,
        peers: &[Arc<PeerSessionV1>],
    ) -> Result<Vec<Arc<PeerSessionV1>>, String> {
        {
            let mut state = lock(&self.state);
            state.batches.insert(batch.batch, Arc::clone(batch));
            // At most the batch before and this one stay routable (L0).
            while state.batches.len() > 2 {
                state.batches.pop_first();
            }
        }
        let checkpoint = serde_json::to_value(&batch.version).map_err(err)?;
        let mut ready = Vec::new();
        for peer in peers.iter().filter(|peer| peer.alive_v1()) {
            lock(&peer.state).acked = None;
            if peer
                .send_v1(&FrameHeaderV1::Version {
                    behavior_sha256: batch.behavior_sha256.clone(),
                    checkpoint: checkpoint.clone(),
                })
                .is_err()
            {
                continue;
            }
            ready.push(Arc::clone(peer));
        }
        let deadline = Instant::now() + Duration::from_millis(self.settings.version_wait_ms);
        let mut admitted = Vec::new();
        for peer in ready {
            let mut state = lock(&peer.state);
            while state.alive && state.acked.is_none() && Instant::now() < deadline {
                state = peer
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            if state.acked.as_deref() == Some(batch.behavior_sha256.as_str()) {
                drop(state);
                admitted.push(peer);
            } else if state.alive {
                drop(state);
                eprintln!(
                    "e3 receiver: peer {} did not confirm the batch's behavior",
                    peer.name
                );
            }
        }
        Ok(admitted)
    }

    /// One peer's lease pump for `batch` (§7.1, §8.2). It returns when the batch is done or the
    /// session ends.
    pub(crate) fn pump_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        batch: &RemoteBatchV1,
        lease_term: Duration,
    ) -> Result<(), String> {
        let binding = serde_json::to_value(LeaseBindingV1 {
            lineage: self.lineage.clone(),
            epoch: self.epoch.clone(),
            command_sha256: batch.version.command_sha256.clone(),
            behavior_sha256: batch.behavior_sha256.clone(),
        })
        .map_err(err)?;
        loop {
            if batch.done.load(Ordering::Acquire)
                || batch.failure_v1().is_some()
                || !peer.alive_v1()
            {
                return Ok(());
            }
            let gap = batch
                .committer
                .with_table_v1(|table| table.gap_v1())
                .map(|slot| (batch.batch, slot as u64));
            let announce = {
                let mut state = lock(&peer.state);
                if gap.is_some() && state.announced_gap != gap {
                    state.announced_gap = gap;
                    gap
                } else {
                    None
                }
            };
            if let Some((gap_batch, gap_slot)) = announce {
                peer.send_v1(&FrameHeaderV1::Gap {
                    batch: gap_batch,
                    slot: gap_slot,
                })?;
            }
            let room = lock(&peer.state).outstanding.len() < peer.workers;
            let lease = room
                .then(|| {
                    batch.committer.with_table_v1(|table| {
                        table.lease_v1(&peer.holder, Instant::now(), lease_term)
                    })
                })
                .flatten();
            let Some((slot, generation)) = lease else {
                let state = lock(&peer.state);
                let _ = peer
                    .changed
                    .wait_timeout(state, Duration::from_millis(5))
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let slot = slot as u64;
            if generation > 0 {
                let previous = lock(&batch.holders).remove(&(slot, generation - 1));
                if let Some(previous) = previous {
                    previous.forget_v1((batch.batch, slot, generation - 1));
                    let _ = previous.send_v1(&FrameHeaderV1::Revoke {
                        batch: batch.batch,
                        slot,
                        generation: generation - 1,
                    });
                }
            }
            lock(&batch.holders).insert((slot, generation), Arc::clone(peer));
            lock(&peer.state)
                .outstanding
                .insert((batch.batch, slot, generation));
            peer.send_v1(&FrameHeaderV1::Lease {
                batch: batch.batch,
                slot,
                generation,
                binding: binding.clone(),
            })?;
        }
    }
}

fn parse_ledger_v1(ledger: &[Value]) -> Result<Vec<NonNaturalLedgerEntryV1>, String> {
    ledger
        .iter()
        .map(|entry| serde_json::from_value(entry.clone()).map_err(err))
        .collect()
}

/// The retry identity of one remote record (§7.5 item 2): its ledger entries are the slot's,
/// re-derive from the schedule, run contiguously from the first attempt, and number fewer than
/// the retry limit; at tolerance zero there are none. The rules are
/// `ledgered_retry_seed_overrides_v1`'s, for one slot.
fn verify_retry_identity_v1(
    episode: &ExpandedEpisodeV1,
    slot: usize,
    entries: &[NonNaturalLedgerEntryV1],
    tolerance: f32,
) -> Result<(), String> {
    ensure(
        tolerance > 0.0 || entries.is_empty(),
        "a retried record at tolerance zero",
    )?;
    ensure(
        (entries.len() as u32) < NON_NATURAL_RETRY_LIMIT,
        "a record whose slot exhausted its retry budget",
    )?;
    for (index, entry) in entries.iter().enumerate() {
        let attempt = index as u32 + 1;
        let expected_seed = if attempt == 1 {
            episode.seed
        } else {
            derived_retry_seed_v1(&episode.id, episode.seed, attempt - 1)
        };
        ensure(
            entry.slot == slot
                && entry.attempt == attempt
                && entry.episode_id == episode.id
                && entry.decks
                    == [
                        episode.selected[0].label.clone(),
                        episode.selected[1].label.clone(),
                    ]
                && entry.starting_player == episode.starting_player
                && entry.seed == expected_seed,
            "the record's ledger does not re-derive from the schedule",
        )?;
    }
    Ok(())
}
