//! Pooled collection (E3, design v5 §6-§8; M1b design revision 15 §4): the learner's side of
//! remote play.
//!
//! - **S1 (§4.0).** Any ambiguous transport state closes the session. No frame of it is
//!   admitted after the close, its readers paused at a closing gate are cancelled, its
//!   admitted complete frames are still judged, and its live leases expire so their slots are
//!   reissued locally.
//! - **A2.** A binding is valid only on the session that issued it. A frame carrying another is
//!   refused and counted, never judged, and closes the session.
//! - **Admission (§4.3)** runs in the reader in stream order. Registering a header with its
//!   batch's commit gate is part of admitting it (amendment A1), and waits while the gate
//!   closes; the frame is admitted only if its session is open at that instant.
//! - **Durability decides a RECORD's path.** A durable slot's body identical to the committed
//!   identity streams through a bounded zstd decoder and is judged by its canonical digest, with
//!   no reservation. Any other payload (S3) binds an ordinary reservation at once, or its session
//!   closes, and is given the same full verification as before durability: one that fails it is
//!   refused, and only a verified same-lease divergent record is a conflict. A body for a slot
//!   that is not durable needs its id's grant or the session's credit, and keeps its
//!   verification obligation.
//! - **Transmission ids (§2).** Each id is awaiting GRANT, granted, admitted or answered, and
//!   gets one outcome; a session's history of them is bounded.
//! - **Memory (§4.9).** Each session's credits are carved from the receiver-wide budgets at
//!   HELLO; grants use the rest, beside two gap reserves. A body's reservation, and its
//!   outcome, wait for the last worker holding it.
//! - **Verification** runs on R ordinary workers and two gap workers. Each gap worker serves one
//!   job at a time: the GRANT reserve's, else the current gap slot's, under a receiver-wide
//!   limit of one such service outside the GRANT reserve. A worker holds no lock and no claim
//!   while it verifies, and claims only to publish. A body that fails verification is refused
//!   (RELEASE), and its session closes.
//! - **Writes** go through one writer thread per session, which decides each send under the run
//!   stop lock and writes outside it. A watchdog enforces deadlines on every read and write and
//!   runs the sweep: reservations a durable slot no longer needs return, and overdue grants and
//!   partial bodies holding a rolled-over GRANT reserve close their sessions.

// The transport file's peers and the bin are the production callers.
#![allow(dead_code)]

use super::pooled_actor_v1::{
    ledger_sha256_v1, own_build_v1, platform_v1, record_schema_v1, BatchVersionV1, LeaseBindingV1,
};
use super::pooled_carrier_v1::{CarrierStreamV1, ChildGuardV1};
use super::pooled_commit_v1::{BatchCommitterV1, GateTicketV1, RetainedBatchV1, RunStopV1};
use super::pooled_frames_v1::{
    read_frame_body_v1, read_frame_head_v1, sha256_hex_v1, write_frame_v1, DecodedBudgetV1,
    FrameHeadV1, FrameHeaderV1, RecordIdentityV1, FRAME_SCHEMA_V1,
};
use super::pooled_ingest_v1::{
    IngestDecisionV1, LeaseClaimV1, SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1,
    SubmissionV1,
};
use super::pooled_journal_v1::JournalV1;
use super::pooled_typed_bound_v1::FIXED_BYTES_V1;
use super::record_envelope_v1;
use super::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The durable path's zstd window bound (§4.3): 1 MiB, above level 1's 512 KiB.
const DECODE_WINDOW_LOG_V1: u32 = 20;

/// F, the typed bound's factor (revision 15 §4.12).
pub(crate) const TYPED_BOUND_FACTOR_V1: u64 = 8;

/// Ends a session's stream from another thread (§1).
pub(crate) type InterruptV1 = Box<dyn Fn() + Send + Sync>;

/// The receiver's sizes and deadlines (§8.1, §10.2; revision 8 §4.9, §4.11).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub(crate) struct ReceiverSettingsV1 {
    pub(crate) workers: usize,
    pub(crate) wire_budget_bytes: u64,
    pub(crate) decoded_budget_bytes: u64,
    /// The largest record, also the size of the wire and decoded GRANT reserves.
    pub(crate) record_bound_bytes: u64,
    pub(crate) session_wire_credit_bytes: u64,
    pub(crate) session_decoded_credit_bytes: u64,
    /// The actor's byte limit for results not yet written (§3), sent in HELLO_L.
    pub(crate) actor_limit_bytes: u64,
    /// The most transmission ids one session may use (§4.9).
    pub(crate) id_history_limit: usize,
    /// F (revision 14 §4.12): a record's typed size may be at most this many times its decoded
    /// length. One typed bound, F times the record bound, is each verify worker's working set
    /// and each session reader's inline working set.
    pub(crate) typed_bound_factor: u64,
    /// The most sessions holding a reader allowance at once (revision 14 §4.9): a session holds
    /// one from HELLO until its last release, open or closing.
    pub(crate) max_sessions: usize,
    pub(crate) outbox_frames: usize,
    pub(crate) version_wait_ms: u64,
    pub(crate) deadline_base_ms: u64,
    pub(crate) min_rate_bytes_per_second: u64,
}

impl Default for ReceiverSettingsV1 {
    fn default() -> Self {
        Self {
            workers: 2,
            wire_budget_bytes: 1 << 30,
            decoded_budget_bytes: 2 << 30,
            record_bound_bytes: 64 << 20,
            session_wire_credit_bytes: 64 << 20,
            session_decoded_credit_bytes: 256 << 20,
            actor_limit_bytes: 1 << 30,
            id_history_limit: 1 << 18,
            typed_bound_factor: TYPED_BOUND_FACTOR_V1,
            max_sessions: 4,
            outbox_frames: 4096,
            version_wait_ms: 600_000,
            deadline_base_ms: 30_000,
            min_rate_bytes_per_second: 1 << 20,
        }
    }
}

impl ReceiverSettingsV1 {
    pub(super) fn check_typed_workspace_v1(&self) -> Result<(), String> {
        let allowance = self
            .record_bound_bytes
            .saturating_mul(self.typed_bound_factor);
        ensure(
            allowance >= FIXED_BYTES_V1,
            "the receiver's typed allowance cannot cover the record opening workspace",
        )
    }

    fn deadline_v1(&self, bytes: u64) -> Duration {
        Duration::from_millis(self.deadline_base_ms)
            + Duration::from_secs_f64(bytes as f64 / self.min_rate_bytes_per_second.max(1) as f64)
    }
}

/// Test hooks for P7, its negative controls and the coverage exit (§8.3); all off by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReceiverHooksV1 {
    /// Ordinary workers block after taking a job, holding it (P7's receiver case).
    pub(crate) block_ordinary_workers: bool,
    /// The gap's record goes to the ordinary workers (a negative control).
    pub(crate) gap_to_ordinary: bool,
    /// No gap reserves (a negative control; fixed when the receiver is made).
    pub(crate) no_gap_reserve: bool,
    /// Ordinary RTSs wait ungranted (P7's sender case); the gap's RTS does not.
    pub(crate) hold_ordinary_grants: bool,
    /// Every verify worker waits before taking a job (the queued-verification exit).
    pub(crate) hold_all_workers: bool,
    /// The gap worker waits after verifying, before its claim (the claim exits).
    pub(crate) hold_gap_before_claim: bool,
    /// Each session's writer stalls inside its write, once the send is decided, until the hook
    /// clears or the session ends (the stalled-writer exit, §6).
    pub(crate) stall_writes: bool,
    /// A reader waits before verifying a durable slot's other payload inline, until the hook
    /// clears, whether or not its session has closed meanwhile (the B1 exit, revision 14 §6).
    pub(crate) hold_inline_verification: bool,
    /// The measured-shares hook (§5): each batch opened leases by slot affinity, (modulus,
    /// remainder): the remote slots are those with `slot % modulus == remainder`.
    pub(crate) slot_affinity: Option<(u64, u64)>,
}

/// What a bound body holds until its last reference (revision 8 §4.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReservationV1 {
    InCredit { wire: u64, decoded: u64 },
    Granted { wire: u64, decoded: u64 },
    GapGrant,
}

/// (batch, slot, generation): a lease binding.
type KeyV1 = (u64, u64, u64);

/// A session id's state (§2).
#[derive(Clone, Debug)]
enum IdStateV1 {
    AwaitingGrant(RecordIdentityV1),
    Granted {
        identity: RecordIdentityV1,
        reservation: Option<ReservationV1>,
        due: Instant,
    },
    Admitted(KeyV1),
    Answered {
        key: KeyV1,
        ack: bool,
    },
}

struct RecordJobV1 {
    peer: Arc<PeerSessionV1>,
    batch: Arc<RemoteBatchV1>,
    identity: RecordIdentityV1,
    transmission: u64,
    entries: Vec<NonNaturalLedgerEntryV1>,
    /// The canonical published bytes (§2), until the last holder lets go: it drops the job's
    /// reference before the reservation returns (revision 14 §4.9, B1). Each holder works on a
    /// reference of its own, dropped before it lets go.
    canonical: Mutex<Option<Arc<Vec<u8>>>>,
    reservation: Mutex<Option<ReservationV1>>,
    ticket: Mutex<Option<GateTicketV1>>,
    /// Exactly one worker claims a job's commit (§4.10).
    claimed: AtomicBool,
    /// Workers holding the job; its bytes, its reservation and its outcome wait for the last
    /// (revision 8 §4.9). Admission gives it one hold, which its first worker inherits.
    holders: AtomicUsize,
    /// The claimer's outcome, ACK when true, sent when the last holder lets go.
    outcome: Mutex<Option<bool>>,
}

impl RecordJobV1 {
    fn key_v1(&self) -> KeyV1 {
        (
            self.identity.batch,
            self.identity.slot,
            self.identity.generation,
        )
    }
}

/// A batch past its commit, as retained for the learner epoch (§4.1).
struct RetainedRemoteV1 {
    retained: RetainedBatchV1,
    episodes: Vec<ExpandedEpisodeV1>,
    tolerance: f32,
    schema: String,
    envelope: RecordEnvelopeV1,
}

enum RoutableV1 {
    Live(Arc<RemoteBatchV1>),
    Retained(Arc<RetainedRemoteV1>),
}

impl RoutableV1 {
    fn envelope_v1(&self) -> RecordEnvelopeV1 {
        match self {
            Self::Live(live) => live.envelope,
            Self::Retained(retained) => retained.envelope,
        }
    }
}

/// One live batch as remote play sees it.
pub(crate) struct RemoteBatchV1 {
    pub(crate) batch: u64,
    pub(crate) committer: Arc<BatchCommitterV1>,
    episodes: Vec<ExpandedEpisodeV1>,
    behavior_sha256: String,
    schema: String,
    tolerance: f32,
    envelope: RecordEnvelopeV1,
    command: ExpandedTrainingCommandV1,
    version: OnceLock<BatchVersionV1>,
    diagnostics: Mutex<VecDeque<usize>>,
    workers_running: AtomicBool,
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
            envelope: *record_envelope,
            command,
            version: OnceLock::new(),
            diagnostics: Mutex::new(VecDeque::new()),
            workers_running: AtomicBool::new(false),
            done: AtomicBool::new(false),
        })
    }

    /// Why the run stopped, if it did.
    pub(crate) fn failure_v1(&self) -> Option<String> {
        self.committer.run_stop_v1().reason_v1()
    }

    /// The batch's verify workers start: records are queued for them from now on.
    pub(crate) fn start_workers_v1(&self) {
        self.workers_running.store(true, Ordering::Release);
    }

    /// The next slot a remote FAIL left for a local diagnostic replay (§7.3 rule 3).
    pub(crate) fn next_diagnostic_v1(&self) -> Option<usize> {
        lock(&self.diagnostics).pop_front()
    }
}

/// A session's read or write in progress, with its deadline (§4.11).
#[derive(Clone, Copy, Debug)]
enum IoV1 {
    Reading(Instant),
    Writing(Instant),
}

/// An admitted frame whose body is still being read. A close retires it: its registration ends
/// at once, and its reservation stays with its reader, which returns it once it has let go of
/// the body's bytes (revision 14 §4.4, B1).
struct PartialFrameV1 {
    ticket: Option<GateTicketV1>,
    reservation: Option<ReservationV1>,
    key: KeyV1,
    retired: bool,
}

/// A durable slot's frame, judged on its streamed bytes (§4.3).
struct DurableFrameV1 {
    identity: RecordIdentityV1,
    transmission: u64,
    entries: Vec<NonNaturalLedgerEntryV1>,
    body_length: u64,
    ticket: Option<GateTicketV1>,
    /// A second body's cached outcome (§2): ACK when true.
    cached: Option<bool>,
}

/// An RTS waiting for its GRANT.
struct PendingRtsV1 {
    peer: Arc<PeerSessionV1>,
    batch: Arc<RemoteBatchV1>,
    identity: RecordIdentityV1,
    transmission: u64,
}

/// One actor's session.
pub(crate) struct PeerSessionV1 {
    pub(crate) name: String,
    id: u64,
    holder: String,
    state: Mutex<PeerStateV1>,
    changed: Condvar,
    outbox: Mutex<OutboxV1>,
    outbox_changed: Condvar,
    interrupt: Mutex<Option<InterruptV1>>,
    guard: Mutex<Option<ChildGuardV1>>,
}

#[derive(Default)]
struct PeerStateV1 {
    alive: bool,
    /// Leases the peer may hold: the smaller of the configured and the actor's workers.
    workers: usize,
    /// The actor's worker count from HELLO_A, which sets the RTS allowance.
    actor_workers: usize,
    acked: Option<String>,
    outstanding: BTreeSet<KeyV1>,
    issued: BTreeSet<KeyV1>,
    announced_gap: Option<(u64, u64)>,
    end: Option<String>,
    /// The session's credits, carved from the budgets at HELLO, with its reader allowance, until
    /// its last release (revision 14 §4.9, B1).
    carved: Option<(u64, u64)>,
    /// Whether the reader, including the reads during HELLO, has finished and dropped its bytes.
    reader_exited: bool,
    /// How many times the session's carve has returned: once, at its last release.
    carve_returns: u32,
    wire_used: u64,
    decoded_used: u64,
    ids: BTreeMap<u64, IdStateV1>,
    awaiting_grant: usize,
    granted: BTreeSet<u64>,
    io: Option<IoV1>,
    partial: Option<PartialFrameV1>,
}

/// A session's last release (revision 14 §4.9, B1): once it has closed, its reader has exited and
/// every body charged to its credit has let go, its carve (its credits, and with it its reader
/// allowance) is taken to return, exactly once.
fn last_release_v1(state: &mut PeerStateV1) -> Option<(u64, u64)> {
    if state.end.is_none()
        || !state.reader_exited
        || state.wire_used != 0
        || state.decoded_used != 0
    {
        return None;
    }
    let carve = state.carved.take()?;
    state.carve_returns += 1;
    Some(carve)
}

#[derive(Default)]
struct OutboxV1 {
    frames: VecDeque<FrameHeaderV1>,
    closing: bool,
}

impl PeerSessionV1 {
    pub(crate) fn alive_v1(&self) -> bool {
        lock(&self.state).alive
    }

    /// Why the session ended, once it has.
    pub(crate) fn end_v1(&self) -> Option<String> {
        lock(&self.state).end.clone()
    }

    /// The session's in-credit charges now, as (wire, decoded): the "no second credit" exits.
    pub(crate) fn credit_used_v1(&self) -> (u64, u64) {
        let state = lock(&self.state);
        (state.wire_used, state.decoded_used)
    }

    /// How many times the session's carve has returned (B1's exit: exactly once).
    pub(crate) fn carve_returns_v1(&self) -> u32 {
        lock(&self.state).carve_returns
    }

    /// Whether the session's reader has exited.
    pub(crate) fn reader_exited_v1(&self) -> bool {
        lock(&self.state).reader_exited
    }

    fn forget_v1(&self, key: KeyV1) {
        lock(&self.state).outstanding.remove(&key);
        self.changed.notify_all();
    }

    /// Queues `header` for the session's writer; a full outbox closes the session (S1).
    fn queue_v1(&self, header: FrameHeaderV1, limit: usize) -> Result<(), String> {
        let mut outbox = lock(&self.outbox);
        if outbox.closing {
            return Ok(());
        }
        if outbox.frames.len() >= limit {
            return Err(format!("peer {}: the outbox is full", self.name));
        }
        outbox.frames.push_back(header);
        self.outbox_changed.notify_all();
        Ok(())
    }

    /// Says BYE and waits up to `grace` for the actor to exit.
    pub(crate) fn close_v1(&self, grace: Duration) {
        {
            let mut outbox = lock(&self.outbox);
            outbox.frames.push_back(FrameHeaderV1::Bye {});
            outbox.closing = true;
            self.outbox_changed.notify_all();
        }
        if let Some(guard) = lock(&self.guard).take() {
            guard.finish_v1(grace);
        }
    }

    fn interrupt_v1(&self) {
        if let Some(interrupt) = lock(&self.interrupt).as_ref() {
            interrupt();
        }
        if let Some(guard) = lock(&self.guard).take() {
            guard.finish_v1(Duration::ZERO);
        }
    }
}

/// The learner's receiver, shared by every session and batch of the run.
pub(crate) struct ReceiverV1 {
    pub(crate) settings: ReceiverSettingsV1,
    lineage: String,
    epoch: String,
    build: String,
    platform: Value,
    commands_dir: PathBuf,
    journal: Arc<Mutex<JournalV1>>,
    lease_term: Duration,
    run_stop: Arc<RunStopV1>,
    next_session: AtomicU64,
    sessions: Mutex<Vec<Weak<PeerSessionV1>>>,
    /// Frames refused for a binding not issued on their session (A2).
    refused_bindings: AtomicU64,
    state: Mutex<ReceiverStateV1>,
    changed: Condvar,
}

struct ReceiverStateV1 {
    wire: DecodedBudgetV1,
    decoded: DecodedBudgetV1,
    /// Whether a gap worker holds the one gap service outside the GRANT reserve (revision 11
    /// §4.10): taken at dispatch, held until that service finishes, across gap changes.
    extra_gap_service: bool,
    /// Sessions holding a reader allowance: from HELLO until their last release (B1).
    sessions_held: usize,
    /// Readers waiting at the B1 exit's hold, each with its body.
    inline_held: usize,
    batches: BTreeMap<u64, RoutableV1>,
    ordinary: VecDeque<Arc<RecordJobV1>>,
    gap_jobs: VecDeque<Arc<RecordJobV1>>,
    in_progress: Vec<Arc<RecordJobV1>>,
    pending_rts: VecDeque<PendingRtsV1>,
    hooks: ReceiverHooksV1,
}

impl ReceiverV1 {
    pub(crate) fn new_v1(
        settings: ReceiverSettingsV1,
        lineage: String,
        journal: Arc<Mutex<JournalV1>>,
        commands_dir: PathBuf,
        lease_term: Duration,
        hooks: ReceiverHooksV1,
    ) -> Result<Arc<Self>, String> {
        ensure(
            settings.workers >= 1,
            "the receiver needs an ordinary worker",
        )?;
        settings.check_typed_workspace_v1()?;
        let reserve = if hooks.no_gap_reserve {
            0
        } else {
            settings.record_bound_bytes
        };
        let mut nonce = [0u8; 16];
        let seed = format!(
            "{lineage}/{}/{:?}",
            std::process::id(),
            std::time::SystemTime::now()
        );
        nonce.copy_from_slice(&Sha256::digest(seed.as_bytes())[..16]);
        let receiver = Arc::new(Self {
            settings: settings.clone(),
            lineage,
            epoch: hex(&nonce),
            build: own_build_v1()?,
            platform: platform_v1(),
            commands_dir,
            journal,
            lease_term,
            run_stop: Arc::default(),
            next_session: AtomicU64::new(0),
            sessions: Mutex::new(Vec::new()),
            refused_bindings: AtomicU64::new(0),
            state: Mutex::new(ReceiverStateV1 {
                wire: DecodedBudgetV1::new_v1(settings.wire_budget_bytes, reserve),
                decoded: DecodedBudgetV1::new_v1(settings.decoded_budget_bytes, reserve),
                extra_gap_service: false,
                sessions_held: 0,
                inline_held: 0,
                batches: BTreeMap::new(),
                ordinary: VecDeque::new(),
                gap_jobs: VecDeque::new(),
                in_progress: Vec::new(),
                pending_rts: VecDeque::new(),
                hooks,
            }),
            changed: Condvar::new(),
        });
        let watched = Arc::downgrade(&receiver);
        std::thread::Builder::new()
            .name("e3-receiver-watchdog".into())
            .spawn(move || watchdog_v1(&watched))
            .map_err(err)?;
        Ok(receiver)
    }

    pub(crate) fn run_stop_v1(&self) -> Arc<RunStopV1> {
        Arc::clone(&self.run_stop)
    }

    /// The learner process's epoch (a 128-bit nonce, §6.1).
    pub(crate) fn epoch_v1(&self) -> &str {
        &self.epoch
    }

    /// Frames refused for a binding not issued on their session (A2).
    pub(crate) fn refused_bindings_v1(&self) -> u64 {
        self.refused_bindings.load(Ordering::Acquire)
    }

    pub(crate) fn set_hooks_v1(&self, hooks: ReceiverHooksV1) {
        lock(&self.state).hooks = hooks;
        self.grant_waiting_v1();
        self.changed.notify_all();
    }

    fn journal_v1(&self, record: &Value) {
        if let Err(error) = lock(&self.journal).append_v1(record) {
            eprintln!("e3 receiver: journal: {error}");
        }
    }

    fn live_sessions_v1(&self) -> Vec<Arc<PeerSessionV1>> {
        let mut sessions = lock(&self.sessions);
        sessions.retain(|session| session.strong_count() > 0);
        sessions.iter().filter_map(Weak::upgrade).collect()
    }

    /// Opens a session over `stream` (§1, §4.9): its credits are carved from the budgets, then
    /// HELLO_L, then HELLO_A with this learner's build, platform tuple and executable digest,
    /// under the HELLO deadline.
    pub(crate) fn open_session_v1(
        self: &Arc<Self>,
        name: &str,
        workers: usize,
        stream: CarrierStreamV1,
        interrupt: Option<InterruptV1>,
    ) -> Result<Arc<PeerSessionV1>, String> {
        let carve = (
            self.settings.session_wire_credit_bytes,
            self.settings.session_decoded_credit_bytes,
        );
        {
            // Reserve the reader allowance and credits atomically, before HELLO's buffers.
            // A closing session counts until its reader and last charged body have let go.
            let mut state = lock(&self.state);
            if state.sessions_held >= self.settings.max_sessions {
                return Err(format!(
                    "peer {name}: {} sessions already hold a reader allowance",
                    state.sessions_held
                ));
            }
            if !state.wire.try_reserve_v1(carve.0) {
                return Err(format!(
                    "peer {name}: the wire budget cannot back its credit"
                ));
            }
            if !state.decoded.try_reserve_v1(carve.1) {
                state.wire.release_v1(carve.0);
                return Err(format!(
                    "peer {name}: the decoded budget cannot back its credit"
                ));
            }
            state.sessions_held += 1;
        }
        let (mut reader, mut writer, guard) = stream.into_parts_v1();
        let peer = Arc::new(PeerSessionV1 {
            name: name.into(),
            id: self.next_session.fetch_add(1, Ordering::Relaxed),
            holder: format!("peer-{name}"),
            state: Mutex::new(PeerStateV1 {
                carved: Some(carve),
                io: Some(IoV1::Reading(Instant::now() + self.settings.deadline_v1(0))),
                ..PeerStateV1::default()
            }),
            changed: Condvar::new(),
            outbox: Mutex::new(OutboxV1::default()),
            outbox_changed: Condvar::new(),
            interrupt: Mutex::new(interrupt),
            guard: Mutex::new(Some(guard)),
        });
        lock(&self.sessions).push(Arc::downgrade(&peer));
        let opened = (|| -> Result<(), String> {
            let hello = FrameHeaderV1::HelloL {
                lineage: self.lineage.clone(),
                epoch: self.epoch.clone(),
                schema: FRAME_SCHEMA_V1.into(),
                accepted_build: self.build.clone(),
                credit_bytes: carve.0,
                decoded_credit_bytes: carve.1,
                actor_limit_bytes: self.settings.actor_limit_bytes,
            };
            write_frame_v1(&mut writer, &hello, &[]).map_err(|e| e.to_string())?;
            writer.flush().map_err(err)?;
            let head = read_frame_head_v1(&mut reader, 0)
                .map_err(|e| e.to_string())?
                .ok_or("the actor closed before HELLO_A")?;
            let FrameHeaderV1::HelloA {
                build,
                platform,
                workers: actor_workers,
                admission,
            } = head.header_v1().clone()
            else {
                return Err("the actor's first frame is not HELLO_A".to_string());
            };
            self.journal_v1(
                &json!({"kind": "session_hello", "peer": name, "build": build,
                "platform": platform, "workers": actor_workers, "admission": admission}),
            );
            ensure(
                build == self.build
                    && platform == self.platform
                    && admission["executable_sha256"] == json!(self.build),
                "an actor whose build, platform or executable is not the learner's",
            )?;
            let actor_workers = usize::try_from(actor_workers).map_err(err)?;
            ensure(actor_workers >= 1, "an actor with no workers")?;
            let mut state = lock(&peer.state);
            if let Some(end) = &state.end {
                return Err(end.clone());
            }
            state.io = None;
            state.alive = true;
            state.workers = workers.max(1).min(actor_workers);
            state.actor_workers = actor_workers;
            Ok(())
        })();
        if let Err(error) = opened {
            self.close_session_v1(&peer, &error);
            drop(reader);
            self.reader_finished_v1(&peer);
            return Err(format!("peer {name}: {error}"));
        }
        let receiver = Arc::clone(self);
        let reading = Arc::clone(&peer);
        let spawned = std::thread::Builder::new()
            .name(format!("e3-peer-{name}"))
            .spawn(move || receiver.read_loop_v1(&reading, reader));
        if let Err(error) = spawned {
            self.close_session_v1(&peer, "its reader did not start");
            self.reader_finished_v1(&peer);
            return Err(format!("peer {name}: {error}"));
        }
        let receiver = Arc::clone(self);
        let writing = Arc::clone(&peer);
        let spawned = std::thread::Builder::new()
            .name(format!("e3-writer-{name}"))
            .spawn(move || receiver.write_loop_v1(&writing, &mut writer));
        if let Err(error) = spawned {
            self.close_session_v1(&peer, "its writer did not start");
            return Err(format!("peer {name}: {error}"));
        }
        Ok(peer)
    }

    /// The session's writer: each send is decided under the run stop lock and written outside
    /// it, under a deadline (§4.11). BYE and RELEASE are sent after a stop too.
    fn write_loop_v1(&self, peer: &Arc<PeerSessionV1>, writer: &mut Box<dyn Write + Send>) {
        loop {
            let header = {
                let mut outbox = lock(&peer.outbox);
                loop {
                    if let Some(header) = outbox.frames.pop_front() {
                        break Some(header);
                    }
                    if outbox.closing || !peer.alive_v1() {
                        break None;
                    }
                    outbox = peer
                        .outbox_changed
                        .wait_timeout(outbox, Duration::from_millis(50))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            };
            let Some(header) = header else {
                return;
            };
            let always = matches!(
                header,
                FrameHeaderV1::Bye {} | FrameHeaderV1::Release { .. }
            );
            if !always {
                let run = self.run_stop.shared_v1();
                if run.is_some() {
                    continue;
                }
            }
            lock(&peer.state).io =
                Some(IoV1::Writing(Instant::now() + self.settings.deadline_v1(0)));
            // The stalled-writer exit: the send is decided, and the write stalls in place.
            while lock(&self.state).hooks.stall_writes && peer.alive_v1() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let written = write_frame_v1(writer, &header, &[])
                .map_err(|e| e.to_string())
                .and_then(|()| writer.flush().map_err(err));
            lock(&peer.state).io = None;
            if let Err(error) = written {
                self.end_session_v1(peer, format!("write failed: {error}"));
                return;
            }
            if matches!(header, FrameHeaderV1::Bye {}) {
                return;
            }
        }
    }

    fn send_v1(&self, peer: &PeerSessionV1, header: FrameHeaderV1) {
        if let Err(error) = peer.queue_v1(header, self.settings.outbox_frames) {
            peer.interrupt_v1();
            eprintln!("e3 receiver: {error}");
        }
    }

    fn read_loop_v1(self: &Arc<Self>, peer: &Arc<PeerSessionV1>, mut reader: Box<dyn Read + Send>) {
        let end = loop {
            // The next frame may be long in coming; once its first byte arrives, the rest of
            // its header and its body read under deadlines.
            let mut first = [0u8; 1];
            match reader.read(&mut first) {
                Ok(0) => break "the actor closed its stream".to_string(),
                Ok(_) => {}
                Err(error) => break format!("read failed: {error}"),
            }
            if !peer.alive_v1() {
                break "the session closed".to_string();
            }
            lock(&peer.state).io =
                Some(IoV1::Reading(Instant::now() + self.settings.deadline_v1(0)));
            let mut chained = (&first[..]).chain(&mut *reader);
            let head = match read_frame_head_v1(&mut chained, self.settings.record_bound_bytes) {
                Ok(Some(head)) => head,
                Ok(None) => break "the actor closed its stream".to_string(),
                Err(error) => break error.to_string(),
            };
            if let Err(error) = self.admit_v1(peer, head, &mut chained) {
                break error;
            }
            lock(&peer.state).io = None;
        };
        self.close_session_v1(peer, &end);
        drop(reader);
        self.reader_finished_v1(peer);
    }

    /// The reader has finished HELLO or the frame loop and released its own buffers. Queued
    /// bodies charged to this session can still defer its last release (B1).
    fn reader_finished_v1(&self, peer: &PeerSessionV1) {
        let carve = {
            let mut state = lock(&peer.state);
            state.reader_exited = true;
            last_release_v1(&mut state)
        };
        if let Some(carve) = carve {
            self.return_carve_v1(carve);
        }
        peer.changed.notify_all();
    }

    /// Closes a session (S1) and interrupts its stream.
    fn close_session_v1(&self, peer: &Arc<PeerSessionV1>, reason: &str) {
        self.end_session_v1(peer, reason.to_string());
        peer.interrupt_v1();
    }

    /// Ends a session (S1): nothing of it is admitted after this, its partial frame is retired,
    /// its unused grants give their reservations back, its live leases expire so their slots
    /// are reissued locally, and its admitted complete frames are still judged (§4.4). Its
    /// carve returns at its last release, which is now only if its reader has exited and no
    /// body charged to its credit is held (B1).
    fn end_session_v1(&self, peer: &Arc<PeerSessionV1>, end: String) {
        let (ticket, grants, carve) = {
            let mut state = lock(&peer.state);
            if state.end.is_some() {
                return;
            }
            state.alive = false;
            state.end = Some(end);
            state.outstanding.clear();
            state.io = None;
            let granted: Vec<u64> = std::mem::take(&mut state.granted).into_iter().collect();
            let mut grants = Vec::new();
            for transmission in granted {
                if let Some(IdStateV1::Granted { reservation, .. }) =
                    state.ids.get_mut(&transmission)
                {
                    grants.extend(reservation.take());
                }
            }
            // The partial frame is retired: its registration ends now, and its reservation
            // stays with its reader until the reader has let go of the body's bytes.
            let ticket = state.partial.as_mut().and_then(|partial| {
                partial.retired = true;
                partial.ticket.take()
            });
            (ticket, grants, last_release_v1(&mut state))
        };
        drop(ticket);
        for reservation in grants {
            self.release_v1(peer, reservation);
        }
        if let Some(carve) = carve {
            self.return_carve_v1(carve);
        }
        {
            let mut outbox = lock(&peer.outbox);
            outbox.closing = true;
            peer.outbox_changed.notify_all();
        }
        peer.changed.notify_all();
        let live: Vec<Arc<RemoteBatchV1>> = lock(&self.state)
            .batches
            .values()
            .filter_map(|routable| match routable {
                RoutableV1::Live(batch) => Some(Arc::clone(batch)),
                RoutableV1::Retained(_) => None,
            })
            .collect();
        for batch in live {
            batch
                .committer
                .with_table_v1(|table| table.expire_holder_v1(&peer.holder, Instant::now()));
        }
        lock(&self.state)
            .pending_rts
            .retain(|pending| pending.peer.id != peer.id);
        self.changed.notify_all();
    }

    /// A session's last release (B1): its credits return to the budgets and its reader
    /// allowance to the pool, together and once.
    fn return_carve_v1(&self, (wire, decoded): (u64, u64)) {
        let mut state = lock(&self.state);
        state.wire.release_v1(wire);
        state.decoded.release_v1(decoded);
        state.sessions_held = state.sessions_held.saturating_sub(1);
        drop(state);
        self.grant_waiting_v1();
        self.changed.notify_all();
    }

    /// The ordinary budgets' free bytes, as (wire, decoded), and the sessions holding a reader
    /// allowance: the B1 exit's budget checks.
    pub(crate) fn budgets_v1(&self) -> (u64, u64, usize) {
        let state = lock(&self.state);
        (
            state.wire.available_v1(),
            state.decoded.available_v1(),
            state.sessions_held,
        )
    }

    /// Closes a session from a test, as any S1 close does (the B1 exit).
    #[cfg(test)]
    pub(crate) fn close_session_for_test_v1(&self, peer: &Arc<PeerSessionV1>, reason: &str) {
        self.close_session_v1(peer, reason);
    }

    fn routable_v1(&self, batch: u64) -> Option<RoutableV1> {
        lock(&self.state)
            .batches
            .get(&batch)
            .map(|routable| match routable {
                RoutableV1::Live(live) => RoutableV1::Live(Arc::clone(live)),
                RoutableV1::Retained(retained) => RoutableV1::Retained(Arc::clone(retained)),
            })
    }

    fn durable_key_v1(&self, (batch, slot, _): KeyV1) -> bool {
        self.routable_v1(batch)
            .is_some_and(|routable| durable_v1(&routable, slot))
    }

    /// Steps 6 and 7 (A1; revision 9 §4.3): waits for a live batch's gate, with no read
    /// deadline and cancelled if the session closes, then registers and admits the frame in one
    /// operation under the gate's lock and the session's lock. `admit` checks that the session
    /// is open and moves the frame's id. A retained batch has no gate.
    fn admit_at_gate_v1(
        &self,
        peer: &PeerSessionV1,
        routable: &RoutableV1,
        admit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<Option<GateTicketV1>, String> {
        lock(&peer.state).io = None;
        match routable {
            RoutableV1::Live(live) => {
                let open = || peer.alive_v1();
                live.committer.register_with_v1(&open, admit).map(Some)
            }
            RoutableV1::Retained(_) => admit().map(|()| None),
        }
    }

    /// Admits one frame (§4.3), reading its body if it has one. An error closes the session.
    fn admit_v1(
        self: &Arc<Self>,
        peer: &Arc<PeerSessionV1>,
        head: FrameHeadV1,
        reader: &mut impl Read,
    ) -> Result<(), String> {
        if !matches!(head.header_v1(), FrameHeaderV1::Record { .. }) {
            ensure(
                head.body_length_v1() == 0,
                "a body on a frame that carries none",
            )?;
        }
        match head.header_v1().clone() {
            FrameHeaderV1::VersionAck { behavior_sha256 } => {
                lock(&peer.state).acked = Some(behavior_sha256);
                peer.changed.notify_all();
                Ok(())
            }
            FrameHeaderV1::Progress { .. } => Ok(()),
            FrameHeaderV1::Rts {
                identity,
                transmission,
            } => self.admit_rts_v1(peer, identity, transmission),
            FrameHeaderV1::Record {
                identity,
                ledger,
                transmission,
            } => self.admit_record_v1(peer, identity, ledger, transmission, head, reader),
            FrameHeaderV1::Fail {
                epoch,
                batch,
                slot,
                generation,
                ledger,
                reason,
            } => self.admit_fail_v1(peer, &epoch, (batch, slot, generation), ledger, reason),
            FrameHeaderV1::Refuse {
                epoch,
                batch,
                slot,
                generation,
                ..
            } => {
                let key = (batch, slot, generation);
                self.issued_v1(peer, key, &epoch)?;
                peer.forget_v1(key);
                if let Some(RoutableV1::Live(live)) = self.routable_v1(batch) {
                    end_lease_if_current_v1(&live, slot as usize, generation);
                }
                Ok(())
            }
            other => Err(format!("a learner does not accept {}", other.kind_v1())),
        }
    }

    /// A2: a binding is valid only on the session that issued it. Another session's binding,
    /// or another epoch's, is refused and counted, never judged, and closes the session.
    fn issued_v1(&self, peer: &PeerSessionV1, key: KeyV1, epoch: &str) -> Result<(), String> {
        if epoch == self.epoch && lock(&peer.state).issued.contains(&key) {
            return Ok(());
        }
        self.refused_bindings.fetch_add(1, Ordering::AcqRel);
        self.journal_v1(&json!({"kind": "binding_refused", "peer": peer.name,
            "batch": key.0, "slot": key.1, "generation": key.2, "epoch": epoch}));
        Err("a binding not issued on this session".into())
    }

    /// The binding checks a RECORD or RTS passes, in stream order (§4.3): a binding issued on
    /// this session (A2), lineage and build, the behavior digest, the schema, the slot and the
    /// record bound.
    fn bind_v1(
        &self,
        peer: &PeerSessionV1,
        identity: &RecordIdentityV1,
    ) -> Result<RoutableV1, String> {
        let key = (identity.batch, identity.slot, identity.generation);
        self.issued_v1(peer, key, &identity.epoch)?;
        ensure(
            identity.lineage == self.lineage && identity.actor_build == self.build,
            "a record from another lineage or build",
        )?;
        let routable = self
            .routable_v1(identity.batch)
            .ok_or("a record for a batch that is not routable")?;
        let (behavior, schema, slots) = match &routable {
            RoutableV1::Live(live) => (
                live.behavior_sha256.clone(),
                live.schema.clone(),
                live.episodes.len(),
            ),
            RoutableV1::Retained(retained) => (
                retained.retained.behavior_sha256.clone(),
                retained.schema.clone(),
                retained.episodes.len(),
            ),
        };
        ensure(
            identity.behavior_sha256 == behavior
                && identity.schema == schema
                && (identity.slot as usize) < slots,
            "a record that does not match its lease binding",
        )?;
        ensure(
            identity.decoded_length <= self.settings.record_bound_bytes
                && identity.wire_length <= self.settings.record_bound_bytes,
            "a record above the record bound",
        )?;
        Ok(routable)
    }

    fn admit_rts_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        identity: RecordIdentityV1,
        transmission: u64,
    ) -> Result<(), String> {
        let routable = self.bind_v1(peer, &identity)?;
        {
            let mut state = lock(&peer.state);
            ensure(!state.ids.contains_key(&transmission), "a repeated RTS")?;
            ensure(
                state.ids.len() < self.settings.id_history_limit,
                "the session's id history limit",
            )?;
            ensure(
                state.awaiting_grant < 2 * state.actor_workers,
                "the RTS allowance is full",
            )?;
            state.awaiting_grant += 1;
            state
                .ids
                .insert(transmission, IdStateV1::AwaitingGrant(identity.clone()));
        }
        if durable_v1(&routable, identity.slot) {
            // A durable slot needs no memory: its GRANT goes at once (§4.9).
            self.grant_v1(peer, transmission, None);
            return Ok(());
        }
        let RoutableV1::Live(batch) = routable else {
            return Err("a retained batch is always durable".into());
        };
        lock(&self.state).pending_rts.push_back(PendingRtsV1 {
            peer: Arc::clone(peer),
            batch,
            identity,
            transmission,
        });
        self.grant_waiting_v1();
        Ok(())
    }

    /// Moves `transmission` from awaiting GRANT to granted, holding `reservation`, and sends
    /// its GRANT. An id no longer awaiting, or a closed session, gives the reservation back.
    fn grant_v1(
        &self,
        peer: &PeerSessionV1,
        transmission: u64,
        reservation: Option<ReservationV1>,
    ) {
        let granted = {
            let mut state = lock(&peer.state);
            let identity = match state.ids.get(&transmission) {
                Some(IdStateV1::AwaitingGrant(identity)) if state.alive => Some(identity.clone()),
                _ => None,
            };
            match identity {
                Some(identity) => {
                    state.awaiting_grant = state.awaiting_grant.saturating_sub(1);
                    state.granted.insert(transmission);
                    let key = (identity.batch, identity.slot, identity.generation);
                    state.ids.insert(
                        transmission,
                        IdStateV1::Granted {
                            identity,
                            reservation,
                            due: Instant::now() + self.lease_term,
                        },
                    );
                    Ok(key)
                }
                None => Err(reservation),
            }
        };
        match granted {
            Ok((batch, slot, generation)) => self.send_v1(
                peer,
                FrameHeaderV1::Grant {
                    batch,
                    slot,
                    generation,
                    transmission,
                },
            ),
            Err(Some(reservation)) => self.release_v1(peer, reservation),
            Err(None) => {}
        }
    }

    /// Grants waiting RTSs: the gap's first, from the GRANT reserve, then ordinary ones in
    /// order while the budgets allow (§8.2; §4.9, §4.10).
    fn grant_waiting_v1(&self) {
        loop {
            let picked = {
                let mut guard = lock(&self.state);
                let state = &mut *guard;
                state.pending_rts.retain(|pending| pending.peer.alive_v1());
                let gap = state
                    .pending_rts
                    .iter()
                    .position(|pending| is_gap_v1(&pending.batch, pending.identity.slot));
                let gap = gap.filter(|&position| {
                    let (wire, decoded) = {
                        let identity = &state.pending_rts[position].identity;
                        (identity.wire_length, identity.decoded_length)
                    };
                    if !state.wire.try_reserve_gap_v1(wire) {
                        return false;
                    }
                    if state.decoded.try_reserve_gap_v1(decoded) {
                        return true;
                    }
                    state.wire.release_gap_v1();
                    false
                });
                let pick = match gap {
                    Some(position) => Some((position, ReservationV1::GapGrant)),
                    None if state.hooks.hold_ordinary_grants => None,
                    None => match state.pending_rts.front() {
                        Some(front) => {
                            let (wire, decoded) =
                                (front.identity.wire_length, front.identity.decoded_length);
                            if state.wire.try_reserve_v1(wire) {
                                if state.decoded.try_reserve_v1(decoded) {
                                    Some((0, ReservationV1::Granted { wire, decoded }))
                                } else {
                                    state.wire.release_v1(wire);
                                    None
                                }
                            } else {
                                None
                            }
                        }
                        None => None,
                    },
                };
                pick.and_then(|(position, reservation)| {
                    state
                        .pending_rts
                        .remove(position)
                        .map(|pending| (pending, reservation))
                })
            };
            let Some((pending, reservation)) = picked else {
                return;
            };
            self.grant_v1(&pending.peer, pending.transmission, Some(reservation));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn admit_record_v1(
        self: &Arc<Self>,
        peer: &Arc<PeerSessionV1>,
        identity: RecordIdentityV1,
        ledger: Vec<Value>,
        transmission: u64,
        head: FrameHeadV1,
        reader: &mut impl Read,
    ) -> Result<(), String> {
        let routable = self.bind_v1(peer, &identity)?;
        let body_length = head.body_length_v1();
        ensure(
            body_length == identity.wire_length,
            "a body whose length differs from its identity",
        )?;
        let key = (identity.batch, identity.slot, identity.generation);
        let slot = identity.slot as usize;
        // The header's retry identity, against the schedule (§4.3).
        let entries = parse_ledger_v1(&ledger)?;
        match &routable {
            RoutableV1::Live(live) => {
                verify_retry_identity_v1(&live.episodes[slot], slot, &entries, live.tolerance)?
            }
            RoutableV1::Retained(retained) => verify_retry_identity_v1(
                &retained.episodes[slot],
                slot,
                &entries,
                retained.tolerance,
            )?,
        }
        ensure(
            ledger_sha256_v1(&entries)? == identity.ledger_sha256
                && entries.len() == identity.attempt as usize,
            "the record's ledger does not match its identity",
        )?;
        // The id's state (§2), checked before registration.
        let cached = {
            let state = lock(&peer.state);
            match state.ids.get(&transmission) {
                None => {
                    ensure(
                        state.ids.len() < self.settings.id_history_limit,
                        "the session's id history limit",
                    )?;
                    None
                }
                Some(IdStateV1::Granted {
                    identity: granted, ..
                }) => {
                    ensure(
                        *granted == identity,
                        "a granted body that differs from its RTS",
                    )?;
                    None
                }
                Some(IdStateV1::Answered { key: answered, ack }) => {
                    ensure(*answered == key, "a second body naming another binding")?;
                    Some(*ack)
                }
                Some(_) => return Err("a body its id's state does not admit".into()),
            }
        };
        // Steps 6 and 7 (§4.3): wait for the gate, then register and admit in one operation
        // under the gate's lock and the session's lock. A first body's id becomes admitted,
        // taking its grant's reservation; a second body's id stays answered.
        let mut granted: Option<Option<ReservationV1>> = None;
        let mut admit = || -> Result<(), String> {
            let mut state = lock(&peer.state);
            ensure(state.alive, "the session closed")?;
            if cached.is_none() {
                granted = match state.ids.get_mut(&transmission) {
                    Some(IdStateV1::Granted { reservation, .. }) => Some(reservation.take()),
                    None => None,
                    Some(_) => return Err("a body its id's state does not admit".into()),
                };
                state.granted.remove(&transmission);
                state.ids.insert(transmission, IdStateV1::Admitted(key));
            }
            Ok(())
        };
        let ticket = self.admit_at_gate_v1(peer, &routable, &mut admit)?;
        let durable = durable_v1(&routable, identity.slot);
        // A durable slot: the fast path for its committed identity, else S3 (§4.3).
        let identical = durable && identical_v1(&routable, &identity);
        if let Some(ack) = cached {
            ensure(durable, "a second body on a slot that is not durable")?;
            let frame = DurableFrameV1 {
                identity,
                transmission,
                entries,
                body_length,
                ticket,
                cached: Some(ack),
            };
            if identical {
                return self.judge_durable_v1(peer, &routable, frame, reader);
            }
            return self.judge_other_payload_v1(peer, &routable, frame, None, head, reader);
        }
        if durable {
            let frame = DurableFrameV1 {
                identity,
                transmission,
                entries,
                body_length,
                ticket,
                cached: None,
            };
            if identical {
                if let Some(Some(reservation)) = granted {
                    self.release_v1(peer, reservation);
                }
                return self.judge_durable_v1(peer, &routable, frame, reader);
            }
            return self.judge_other_payload_v1(
                peer,
                &routable,
                frame,
                granted.flatten(),
                head,
                reader,
            );
        }
        let RoutableV1::Live(batch) = routable else {
            return Err("a retained batch is always durable".into());
        };
        let reservation = match granted {
            Some(Some(reservation)) => reservation,
            Some(None) => return Err("a granted body with no reservation for a live slot".into()),
            None => self.charge_credit_v1(peer, &identity)?,
        };
        let (partial, wire) = self.read_partial_body_v1(
            peer,
            PartialFrameV1 {
                ticket,
                reservation: Some(reservation),
                key,
                retired: false,
            },
            head,
            reader,
        )?;
        // The canonical bytes and their digest (§2): a mismatch is a corrupt frame (S1).
        let canonical =
            canonical_v1(batch.envelope, &wire, identity.decoded_length).and_then(|canonical| {
                ensure(
                    sha256_hex_v1(&canonical) == identity.payload_sha256,
                    "a body whose canonical bytes do not match its digest",
                )?;
                Ok(canonical)
            });
        drop(wire);
        let canonical = match canonical {
            Ok(canonical) => canonical,
            Err(error) => {
                self.finish_partial_v1(peer, partial);
                return Err(error);
            }
        };
        let job = Arc::new(RecordJobV1 {
            peer: Arc::clone(peer),
            batch,
            identity,
            transmission,
            entries,
            canonical: Mutex::new(Some(canonical)),
            reservation: Mutex::new(partial.reservation),
            ticket: Mutex::new(partial.ticket),
            claimed: AtomicBool::new(false),
            holders: AtomicUsize::new(1),
            outcome: Mutex::new(None),
        });
        if let Some(job) = self.enqueue_v1(job) {
            self.judge_v1(&job, false);
        }
        Ok(())
    }

    /// Reads a bound body as the session's partial frame (§4.4). The reader gets its partial
    /// frame back whatever happens: if the read fails, or the session closed and retired the
    /// frame meanwhile, the body's bytes are dropped first and then its reservation returns
    /// (B1). The body's deadline ends with its read: no deadline runs while it is judged.
    fn read_partial_body_v1(
        &self,
        peer: &PeerSessionV1,
        partial: PartialFrameV1,
        head: FrameHeadV1,
        reader: &mut impl Read,
    ) -> Result<(PartialFrameV1, Arc<Vec<u8>>), String> {
        let body_length = head.body_length_v1();
        {
            let mut state = lock(&peer.state);
            state.partial = Some(partial);
            state.io = Some(IoV1::Reading(
                Instant::now() + self.settings.deadline_v1(body_length),
            ));
        }
        let read = read_frame_body_v1(reader, head).map_err(|e| e.to_string());
        let partial = {
            let mut state = lock(&peer.state);
            state.io = None;
            state.partial.take()
        };
        let Some(partial) = partial else {
            return Err("a partial frame its reader no longer holds".into());
        };
        match read {
            Ok(wire) if !partial.retired => Ok((partial, Arc::new(wire))),
            read => {
                let error = match read {
                    Ok(wire) => {
                        drop(wire);
                        "the session closed while its body was read".to_string()
                    }
                    Err(error) => error,
                };
                self.finish_partial_v1(peer, partial);
                Err(error)
            }
        }
    }

    /// A reader lets go of its partial frame: its registration ends, then its reservation
    /// returns. The caller has dropped the body's bytes.
    fn finish_partial_v1(&self, peer: &PeerSessionV1, partial: PartialFrameV1) {
        drop(partial.ticket);
        if let Some(reservation) = partial.reservation {
            self.release_v1(peer, reservation);
        }
    }

    /// Charges a body with an unused id to the session's credit (§4.9); a body that does not
    /// fit closes the session (S1), before anything is allocated.
    fn charge_credit_v1(
        &self,
        peer: &PeerSessionV1,
        identity: &RecordIdentityV1,
    ) -> Result<ReservationV1, String> {
        let mut state = lock(&peer.state);
        let (wire, decoded) = (identity.wire_length, identity.decoded_length);
        let (wire_credit, decoded_credit) = state.carved.unwrap_or((0, 0));
        ensure(
            state.wire_used + wire <= wire_credit && state.decoded_used + decoded <= decoded_credit,
            "a body bound to neither a grant nor the session's credit",
        )?;
        state.wire_used += wire;
        state.decoded_used += decoded;
        Ok(ReservationV1::InCredit { wire, decoded })
    }

    fn release_v1(&self, peer: &PeerSessionV1, reservation: ReservationV1) {
        match reservation {
            ReservationV1::InCredit { wire, decoded } => {
                let carve = {
                    let mut state = lock(&peer.state);
                    state.wire_used = state.wire_used.saturating_sub(wire);
                    state.decoded_used = state.decoded_used.saturating_sub(decoded);
                    // This body may be the session's last release (B1).
                    last_release_v1(&mut state)
                };
                if let Some(carve) = carve {
                    self.return_carve_v1(carve);
                }
            }
            ReservationV1::Granted { wire, decoded } => {
                let mut state = lock(&self.state);
                state.wire.release_v1(wire);
                state.decoded.release_v1(decoded);
            }
            ReservationV1::GapGrant => {
                let mut state = lock(&self.state);
                state.wire.release_gap_v1();
                state.decoded.release_gap_v1();
            }
        }
        self.grant_waiting_v1();
        self.changed.notify_all();
    }

    /// The fast path for a durable slot (revision 13 §4.3): a body whose header identity equals
    /// the committed one streams through its digest, in constant memory, and is identical once
    /// its bytes match.
    fn judge_durable_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        routable: &RoutableV1,
        frame: DurableFrameV1,
        reader: &mut impl Read,
    ) -> Result<(), String> {
        let DurableFrameV1 {
            identity,
            transmission,
            entries,
            body_length,
            ticket,
            cached,
        } = frame;
        lock(&peer.state).io = Some(IoV1::Reading(
            Instant::now() + self.settings.deadline_v1(body_length),
        ));
        let digest = stream_canonical_digest_v1(
            reader,
            body_length,
            routable.envelope_v1(),
            identity.decoded_length,
        )?;
        lock(&peer.state).io = None;
        ensure(
            digest == identity.payload_sha256,
            "a body whose canonical bytes do not match its digest",
        )?;
        let decision = self.judge_durable_identity_v1(peer, routable, &identity, None, entries);
        drop(ticket);
        let key = (identity.batch, identity.slot, identity.generation);
        self.answer_durable_v1(peer, transmission, key, cached, &decision);
        Ok(())
    }

    /// A durable slot's body with another payload (revision 13 §4.3, S3). It binds an ordinary
    /// reservation at once (its grant's, else the session's credit, else one from the budgets),
    /// or its session closes with no conflict declared. It is read, opened and checked against
    /// its digest, then given the same full verification as before durability, in the reader,
    /// since nothing can commit to the slot. One that fails it is refused and closes its
    /// session; only a verified same-lease divergent record is judged, as the §7.3 conflict.
    fn judge_other_payload_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        routable: &RoutableV1,
        frame: DurableFrameV1,
        granted: Option<ReservationV1>,
        head: FrameHeadV1,
        reader: &mut impl Read,
    ) -> Result<(), String> {
        let DurableFrameV1 {
            identity,
            transmission,
            entries,
            body_length: _,
            ticket,
            cached,
        } = frame;
        let key = (identity.batch, identity.slot, identity.generation);
        let reservation = match granted {
            Some(reservation) => reservation,
            None => match self.charge_credit_v1(peer, &identity) {
                Ok(reservation) => reservation,
                Err(_) => self.reserve_at_once_v1(&identity).ok_or_else(|| {
                    "a durable slot's other payload found no reservation at once".to_string()
                })?,
            },
        };
        let (partial, wire) = self.read_partial_body_v1(
            peer,
            PartialFrameV1 {
                ticket,
                reservation: Some(reservation),
                key,
                retired: false,
            },
            head,
            reader,
        )?;
        let canonical = canonical_v1(routable.envelope_v1(), &wire, identity.decoded_length)
            .and_then(|canonical| {
                ensure(
                    sha256_hex_v1(&canonical) == identity.payload_sha256,
                    "a body whose canonical bytes do not match its digest",
                )?;
                Ok(canonical)
            });
        drop(wire);
        let canonical = match canonical {
            Ok(canonical) => canonical,
            Err(error) => {
                self.finish_partial_v1(peer, partial);
                return Err(error);
            }
        };
        let (episodes, behavior) = match routable {
            RoutableV1::Live(live) => (&live.episodes, live.behavior_sha256.as_str()),
            RoutableV1::Retained(retained) => (
                &retained.episodes,
                retained.retained.behavior_sha256.as_str(),
            ),
        };
        // The B1 exit holds the reader here, with the body, whatever becomes of its session.
        self.hold_inline_verification_v1();
        // The same full verification as before durability (S3), within the typed bound (B2).
        // The body keeps its reservation through it, even if its session closes meanwhile, and
        // its bytes are dropped before the reservation returns (B1).
        let verified = verify_record_v1(
            &canonical,
            &identity,
            &episodes[identity.slot as usize],
            behavior,
            self.settings.record_bound_bytes,
            self.settings.typed_bound_factor,
        );
        match verified {
            Err(error) => {
                self.journal_v1(&json!({"kind": "record_refused", "batch": key.0,
                    "slot": key.1, "generation": key.2, "peer": peer.name, "reason": error,
                    "durable": true}));
                drop(canonical);
                self.finish_partial_v1(peer, partial);
                if cached.is_none() {
                    self.outcome_v1(peer, transmission, key, false);
                }
                Err(error)
            }
            Ok(trajectory) => {
                drop(trajectory);
                let decision = self.judge_durable_identity_v1(
                    peer,
                    routable,
                    &identity,
                    Some(&canonical),
                    entries,
                );
                drop(canonical);
                self.finish_partial_v1(peer, partial);
                self.answer_durable_v1(peer, transmission, key, cached, &decision);
                Ok(())
            }
        }
    }

    /// The B1 exit's hold: a reader about to verify a durable slot's other payload waits while
    /// the hook is set, holding the body.
    fn hold_inline_verification_v1(&self) {
        let mut state = lock(&self.state);
        if !state.hooks.hold_inline_verification {
            return;
        }
        state.inline_held += 1;
        while state.hooks.hold_inline_verification {
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.inline_held -= 1;
    }

    /// Readers waiting at the B1 exit's hold.
    pub(crate) fn inline_held_v1(&self) -> usize {
        lock(&self.state).inline_held
    }

    /// Judges a durable slot's identity: against the live batch's committer, or the retained
    /// batch, whose conflict halts the run. A local error is evidence only.
    fn judge_durable_identity_v1(
        &self,
        peer: &PeerSessionV1,
        routable: &RoutableV1,
        identity: &RecordIdentityV1,
        canonical: Option<&Arc<Vec<u8>>>,
        entries: Vec<NonNaturalLedgerEntryV1>,
    ) -> IngestDecisionV1 {
        let submission = submission_v1(peer, identity);
        match routable {
            RoutableV1::Live(live) => {
                match live
                    .committer
                    .submit_v1(&submission, canonical, None, entries)
                {
                    Ok(outcome) => outcome.decision,
                    Err(error) => {
                        self.journal_v1(&json!({"kind": "local_error", "batch": identity.batch,
                            "slot": identity.slot, "generation": identity.generation,
                            "reason": error}));
                        IngestDecisionV1::EvidenceOnly
                    }
                }
            }
            RoutableV1::Retained(retained) => {
                let decision = retained.retained.judge_v1(&submission);
                if let IngestDecisionV1::HaltCommitted { reason } = &decision {
                    self.halt_committed_v1(identity.batch, reason, &submission);
                }
                decision
            }
        }
    }

    /// A durable slot's answer (§2): a first body's one outcome, or a second body's cached one
    /// when it is identical, with no credit. A conflict was applied by its judgment, and a
    /// second body gets nothing more.
    fn answer_durable_v1(
        &self,
        peer: &PeerSessionV1,
        transmission: u64,
        key: KeyV1,
        cached: Option<bool>,
        decision: &IngestDecisionV1,
    ) {
        match cached {
            None => self.outcome_v1(peer, transmission, key, acked_v1(decision)),
            Some(ack) => {
                if *decision == IngestDecisionV1::AlreadyCommitted {
                    self.send_outcome_v1(peer, transmission, key, ack);
                }
            }
        }
    }

    /// An ordinary reservation of a body's wire and decoded lengths, taken at once from the
    /// budgets, if they allow it.
    fn reserve_at_once_v1(&self, identity: &RecordIdentityV1) -> Option<ReservationV1> {
        let mut state = lock(&self.state);
        let (wire, decoded) = (identity.wire_length, identity.decoded_length);
        if !state.wire.try_reserve_v1(wire) {
            return None;
        }
        if !state.decoded.try_reserve_v1(decoded) {
            state.wire.release_v1(wire);
            return None;
        }
        Some(ReservationV1::Granted { wire, decoded })
    }

    /// A conflict against a committed batch halts the run, with the implicated range (§7.4).
    fn halt_committed_v1(&self, batch: u64, reason: &str, submission: &SubmissionV1) {
        let through = lock(&self.state)
            .batches
            .keys()
            .max()
            .copied()
            .unwrap_or(batch);
        self.run_stop.stop_v1(reason);
        self.journal_v1(
            &json!({"kind": "run_halted", "batch": batch, "slot": submission.slot,
            "reason": reason, "source": format!("{:?}", submission.source),
            "implicated": {"from": batch, "through": through}}),
        );
    }

    /// Decides an id's one outcome (§2) and sends it.
    fn outcome_v1(&self, peer: &PeerSessionV1, transmission: u64, key: KeyV1, ack: bool) {
        {
            let mut state = lock(&peer.state);
            state
                .ids
                .insert(transmission, IdStateV1::Answered { key, ack });
            state.outstanding.remove(&key);
        }
        peer.changed.notify_all();
        self.send_outcome_v1(peer, transmission, key, ack);
    }

    fn send_outcome_v1(&self, peer: &PeerSessionV1, transmission: u64, key: KeyV1, ack: bool) {
        let (batch, slot, generation) = key;
        let header = if ack {
            FrameHeaderV1::Ack {
                batch,
                slot,
                generation,
                transmission,
            }
        } else {
            FrameHeaderV1::Release {
                batch,
                slot,
                generation,
                transmission,
            }
        };
        self.send_v1(peer, header);
    }

    fn admit_fail_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        epoch: &str,
        key: KeyV1,
        ledger: Vec<Value>,
        reason: String,
    ) -> Result<(), String> {
        self.issued_v1(peer, key, epoch)?;
        let (batch, slot, generation) = key;
        let slot = usize::try_from(slot).map_err(err)?;
        let entries = parse_ledger_v1(&ledger)?;
        let submission = SubmissionV1 {
            slot,
            generation,
            source: SubmissionSourceV1::Remote {
                host: peer.name.clone(),
            },
            kind: SubmissionKindV1::Fail {
                ledger_sha256: ledger_sha256_v1(&entries)?,
                reason,
            },
        };
        let routable = self
            .routable_v1(batch)
            .ok_or("a FAIL for a batch that is not routable")?;
        if let RoutableV1::Live(live) = &routable {
            ensure(
                slot < live.episodes.len(),
                "a FAIL outside its lease binding",
            )?;
            verify_fail_retries_v1(&live.episodes[slot], slot, &entries, live.tolerance)?;
        }
        let mut admit = || ensure(peer.alive_v1(), "the session closed");
        let ticket = self.admit_at_gate_v1(peer, &routable, &mut admit)?;
        match routable {
            RoutableV1::Live(live) => {
                let outcome = live.committer.submit_v1(&submission, None, None, entries);
                drop(ticket);
                peer.forget_v1(key);
                if let Ok(outcome) = outcome {
                    if matches!(outcome.decision, IngestDecisionV1::FailBatch { .. }) {
                        lock(&live.diagnostics).push_back(slot);
                    }
                }
            }
            RoutableV1::Retained(retained) => {
                if let IngestDecisionV1::HaltCommitted { reason } =
                    retained.retained.judge_v1(&submission)
                {
                    self.halt_committed_v1(batch, &reason, &submission);
                }
            }
        }
        Ok(())
    }

    /// Queues `job` for the batch's verify workers, or hands it back for inline judgment when
    /// they have ended.
    fn enqueue_v1(&self, job: Arc<RecordJobV1>) -> Option<Arc<RecordJobV1>> {
        let mut state = lock(&self.state);
        if !job.batch.workers_running.load(Ordering::Acquire) {
            return Some(job);
        }
        // Only the job holding the GRANT reserve is the gap worker's alone (§4.10); any other
        // job, the gap slot's in-credit ones included, is ordinary.
        let gap = !state.hooks.gap_to_ordinary
            && *lock(&job.reservation) == Some(ReservationV1::GapGrant);
        if gap {
            state.gap_jobs.push_back(job);
        } else {
            state.ordinary.push_back(job);
        }
        self.changed.notify_all();
        None
    }

    /// One verify worker (§8.2; revision 11 §4.10). A worker taking a job from a queue inherits
    /// its hold. Each of the two gap workers serves one job at a time, in order: the GRANT
    /// reserve's job; else, holding the receiver-wide extra gap service, a queued job for the
    /// current gap slot; else, under the same limit, a takeover of a started one, which adds a
    /// hold and decodes again under this worker's takeover reserve, its own working set.
    pub(crate) fn verify_loop_v1(&self, batch: &RemoteBatchV1, gap_worker: bool) {
        loop {
            let (job, takeover, extra) = {
                let mut state = lock(&self.state);
                loop {
                    let hooks = state.hooks;
                    if !hooks.hold_all_workers {
                        if gap_worker {
                            if let Some(picked) = self.pick_gap_job_v1(&mut state, hooks) {
                                break picked;
                            }
                        } else if let Some(job) = state.ordinary.pop_front() {
                            state.in_progress.push(Arc::clone(&job));
                            break (Some(job), false, false);
                        }
                    }
                    if batch.done.load(Ordering::Acquire) && !hooks.hold_all_workers {
                        break (None, false, false);
                    }
                    state = self
                        .changed
                        .wait_timeout(state, Duration::from_millis(20))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            };
            let Some(job) = job else {
                return;
            };
            if !gap_worker {
                // P7's receiver case: block holding the job.
                let mut state = lock(&self.state);
                while state.hooks.block_ordinary_workers && !batch.done.load(Ordering::Acquire) {
                    state = self
                        .changed
                        .wait_timeout(state, Duration::from_millis(20))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
            }
            self.judge_v1(&job, gap_worker);
            let mut state = lock(&self.state);
            if !takeover {
                state.in_progress.retain(|other| !Arc::ptr_eq(other, &job));
            }
            if extra {
                state.extra_gap_service = false;
            }
            drop(state);
            self.changed.notify_all();
        }
    }

    /// A gap worker's next job (revision 11 §4.10): the GRANT reserve's; else, only if it can
    /// take the receiver-wide extra gap service, a queued job for the current gap slot; else,
    /// under the same limit, a takeover of a started one. The service is taken here, under the
    /// receiver's lock, and held until the job's service ends, whatever the gap does meanwhile.
    /// Returns the job, whether it is a takeover, and whether it holds the extra service.
    fn pick_gap_job_v1(
        &self,
        state: &mut ReceiverStateV1,
        hooks: ReceiverHooksV1,
    ) -> Option<(Option<Arc<RecordJobV1>>, bool, bool)> {
        if let Some(job) = state.gap_jobs.pop_front() {
            return Some((Some(job), false, false));
        }
        if hooks.gap_to_ordinary || state.extra_gap_service {
            return None;
        }
        let current = |job: &RecordJobV1| is_gap_v1(&job.batch, job.identity.slot);
        if let Some(position) = state.ordinary.iter().position(|job| current(job)) {
            let job = state.ordinary.remove(position)?;
            state.extra_gap_service = true;
            return Some((Some(job), false, true));
        }
        if hooks.no_gap_reserve {
            return None;
        }
        let started = state
            .in_progress
            .iter()
            .find(|job| !job.claimed.load(Ordering::Acquire) && current(job))
            .cloned()?;
        started.holders.fetch_add(1, Ordering::AcqRel);
        state.extra_gap_service = true;
        Some((Some(started), true, true))
    }

    /// Verifies and judges a job, as one of its holders (§7.5 item 2; revision 9 §4.3, §4.9,
    /// §4.10). It holds no lock and no claim while it verifies, and every pause lies before
    /// its claim; a holder that finds the commit claimed skips its decode. The claimer goes
    /// straight to publication, which takes the slot and batch locks and waits on no worker.
    /// It decides the outcome: a verification failure refuses the record and closes its
    /// session; a local failure blames no one; either way the transmission gets RELEASE, and
    /// its generation's lease ends if current. The reservation and the outcome wait for the
    /// last holder.
    fn judge_v1(&self, job: &Arc<RecordJobV1>, gap_worker: bool) {
        if job.claimed.load(Ordering::Acquire) {
            self.let_go_v1(job);
            return;
        }
        // The job keeps its verification obligation, even if its slot became durable since
        // its admission: its header is never trusted in place of its bytes.
        let verified = self.verify_v1(job);
        if gap_worker {
            // The claim exits: the gap worker held after verifying, before its claim.
            let mut state = lock(&self.state);
            while state.hooks.hold_gap_before_claim && !job.batch.done.load(Ordering::Acquire) {
                state = self
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        if job.claimed.swap(true, Ordering::AcqRel) {
            self.let_go_v1(job);
            return;
        }
        let key = job.key_v1();
        let slot = job.identity.slot as usize;
        let mut refused = false;
        let decision = match verified {
            Err(error) => {
                self.journal_v1(&json!({"kind": "record_refused", "batch": key.0,
                    "slot": key.1, "generation": key.2, "peer": job.peer.name,
                    "reason": error}));
                end_lease_if_current_v1(&job.batch, slot, key.2);
                refused = true;
                IngestDecisionV1::EvidenceOnly
            }
            Ok(trajectory) => {
                let submission = submission_v1(&job.peer, &job.identity);
                // This holder's own reference to the bytes, dropped before it lets go (B1).
                let canonical = lock(&job.canonical).clone();
                let submitted = match &canonical {
                    Some(canonical) => job.batch.committer.submit_v1(
                        &submission,
                        Some(canonical),
                        Some(trajectory),
                        job.entries.clone(),
                    ),
                    None => Err("a job whose bytes were released before its claim".to_string()),
                };
                drop(canonical);
                match submitted {
                    Ok(outcome) => outcome.decision,
                    Err(error) => {
                        self.journal_v1(&json!({"kind": "local_error", "batch": key.0,
                            "slot": key.1, "generation": key.2, "reason": error}));
                        end_lease_if_current_v1(&job.batch, slot, key.2);
                        IngestDecisionV1::EvidenceOnly
                    }
                }
            }
        };
        *lock(&job.outcome) = Some(acked_v1(&decision));
        drop(lock(&job.ticket).take());
        self.let_go_v1(job);
        if refused {
            self.close_session_v1(&job.peer, "a record failed verification");
        }
    }

    /// A holder lets go of a job; the last one drops the job's bytes, then returns its
    /// reservation and sends its outcome (revision 8 §4.9; revision 14, B1), so the actor's
    /// credit returns only when no worker holds the bytes. Bytes published to the parse-ahead
    /// store stay there, counted against its own bound.
    fn let_go_v1(&self, job: &RecordJobV1) {
        if job.holders.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        drop(lock(&job.canonical).take());
        if let Some(reservation) = lock(&job.reservation).take() {
            self.release_v1(&job.peer, reservation);
        }
        drop(lock(&job.ticket).take());
        if let Some(ack) = lock(&job.outcome).take() {
            self.outcome_v1(&job.peer, job.transmission, job.key_v1(), ack);
        }
    }

    /// A job's full verification (§7.5 item 2), the same code as after durability (S3), within
    /// the typed bound (B2), on this holder's own reference to the bytes.
    fn verify_v1(&self, job: &RecordJobV1) -> Result<ExpandedTrajectoryV1, String> {
        let canonical = lock(&job.canonical)
            .clone()
            .ok_or("a job whose bytes were released before its verification")?;
        verify_record_v1(
            &canonical,
            &job.identity,
            &job.batch.episodes[job.identity.slot as usize],
            &job.batch.behavior_sha256,
            self.settings.record_bound_bytes,
            self.settings.typed_bound_factor,
        )
    }

    /// Registers `batch` for routing, writes its pinned command once, sends each open session
    /// its VERSION and waits for the matching VERSION_ACK. Returns the sessions that may lease;
    /// one that does not confirm is closed (S1).
    pub(crate) fn open_batch_v1(
        &self,
        batch: &Arc<RemoteBatchV1>,
        peers: &[Arc<PeerSessionV1>],
    ) -> Result<Vec<Arc<PeerSessionV1>>, String> {
        if let Some(reason) = self.run_stop.reason_v1() {
            return Err(format!("the run stopped: {reason}"));
        }
        let version = match batch.version.get() {
            Some(version) => version.clone(),
            None => {
                let bytes = serde_json::to_vec(&batch.command).map_err(err)?;
                let sha256 = sha256_hex_v1(&bytes);
                super::pooled_commit_v1::create_durable_directories_v1(&self.commands_dir)?;
                let name = format!("{sha256}.json");
                let path = self.commands_dir.join(&name);
                if !path.exists() {
                    publish_json_shared_v1(&self.commands_dir, &name, &Arc::new(bytes))?;
                }
                let version = BatchVersionV1::new_v1(PinnedFileV1 { path, sha256 });
                let _ = batch.version.set(version.clone());
                version
            }
        };
        lock(&self.state)
            .batches
            .insert(batch.batch, RoutableV1::Live(Arc::clone(batch)));
        #[cfg(test)]
        if let Some(affinity) = lock(&self.state).hooks.slot_affinity {
            batch
                .committer
                .with_table_v1(|table| table.set_affinity_for_test_v1(Some(affinity)));
        }
        let checkpoint = serde_json::to_value(&version).map_err(err)?;
        let mut asked = Vec::new();
        for peer in peers.iter().filter(|peer| peer.alive_v1()) {
            lock(&peer.state).acked = None;
            self.send_v1(
                peer,
                FrameHeaderV1::Version {
                    behavior_sha256: batch.behavior_sha256.clone(),
                    checkpoint: checkpoint.clone(),
                },
            );
            asked.push(Arc::clone(peer));
        }
        let deadline = Instant::now() + Duration::from_millis(self.settings.version_wait_ms);
        let mut admitted = Vec::new();
        for peer in asked {
            let mut state = lock(&peer.state);
            while state.alive && state.acked.is_none() && Instant::now() < deadline {
                state = peer
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            let confirmed = state.acked.as_deref() == Some(batch.behavior_sha256.as_str());
            drop(state);
            if confirmed {
                admitted.push(peer);
            } else if peer.alive_v1() {
                self.close_session_v1(&peer, "the batch's behavior was not confirmed");
            }
        }
        Ok(admitted)
    }

    /// The batch committed: it is retained for the learner epoch (§4.1).
    pub(crate) fn retire_batch_v1(&self, batch: u64) {
        let mut state = lock(&self.state);
        let retained = match state.batches.get(&batch) {
            Some(RoutableV1::Live(live)) => Arc::new(RetainedRemoteV1 {
                retained: live.committer.retained_v1(&live.behavior_sha256),
                episodes: live.episodes.clone(),
                tolerance: live.tolerance,
                schema: live.schema.clone(),
                envelope: live.envelope,
            }),
            _ => return,
        };
        state.batches.insert(batch, RoutableV1::Retained(retained));
    }

    /// The local workers' lease claim (§4.11): any slot with local play on or with no open
    /// session left; otherwise only expired slots.
    pub(crate) fn claim_v1(
        &self,
        admitted: &[Arc<PeerSessionV1>],
        local_play: bool,
    ) -> LeaseClaimV1 {
        if local_play || !admitted.iter().any(|peer| peer.alive_v1()) {
            LeaseClaimV1::Local
        } else {
            LeaseClaimV1::LocalExpiredOnly
        }
    }

    /// Sends REVOKE to the remote holder of a replaced generation (§4.5).
    pub(crate) fn revoke_v1(
        &self,
        batch: &RemoteBatchV1,
        slot: u64,
        holder: &str,
        generation: u64,
    ) {
        let key = (batch.batch, slot, generation);
        for peer in self.live_sessions_v1() {
            if peer.holder == holder && peer.alive_v1() {
                peer.forget_v1(key);
                self.send_v1(
                    &peer,
                    FrameHeaderV1::Revoke {
                        batch: key.0,
                        slot: key.1,
                        generation: key.2,
                    },
                );
            }
        }
    }

    /// The batch's collection call has returned: later records are judged inline, and the
    /// pumps and verify workers stop once the queued records are judged.
    pub(crate) fn close_batch_v1(&self, batch: &RemoteBatchV1) {
        {
            let _state = lock(&self.state);
            batch.workers_running.store(false, Ordering::Release);
            batch.done.store(true, Ordering::Release);
        }
        self.changed.notify_all();
    }

    /// One session's lease pump for `batch` (§7.1, §8.2): at most its capacity in live leases,
    /// earliest gaps first (never an expired slot), GAP when the gap moves, REVOKE to a remote
    /// holder it replaces. It ends with the batch, the run or the session; a pump that fails
    /// closes its session (S1, §4.11).
    pub(crate) fn pump_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        batch: &RemoteBatchV1,
        lease_term: Duration,
    ) {
        if let Err(error) = self.pump_leases_v1(peer, batch, lease_term) {
            self.close_session_v1(peer, &format!("the lease pump failed: {error}"));
        }
    }

    fn pump_leases_v1(
        &self,
        peer: &Arc<PeerSessionV1>,
        batch: &RemoteBatchV1,
        lease_term: Duration,
    ) -> Result<(), String> {
        let binding = serde_json::to_value(LeaseBindingV1 {
            lineage: self.lineage.clone(),
            epoch: self.epoch.clone(),
            command_sha256: batch
                .version
                .get()
                .map(|version| version.command_sha256.clone())
                .unwrap_or_default(),
            behavior_sha256: batch.behavior_sha256.clone(),
            lease_term_ms: u64::try_from(lease_term.as_millis()).map_err(err)?,
        })
        .map_err(err)?;
        loop {
            if batch.done.load(Ordering::Acquire) || self.run_stop.stopped_v1() || !peer.alive_v1()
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
                self.send_v1(
                    peer,
                    FrameHeaderV1::Gap {
                        batch: gap_batch,
                        slot: gap_slot,
                    },
                );
                // The gap moved: a waiting RTS for the new gap is granted from the GRANT
                // reserve first (§4.10), whatever moved it.
                self.grant_waiting_v1();
            }
            let room = {
                let state = lock(&peer.state);
                state.outstanding.len() < state.workers
            };
            let grant = if room {
                batch.committer.with_table_v1(|table| {
                    table.lease_v1(
                        &peer.holder,
                        Instant::now(),
                        lease_term,
                        LeaseClaimV1::Remote,
                    )
                })
            } else {
                None
            };
            let Some(grant) = grant else {
                let state = lock(&peer.state);
                let _ = peer
                    .changed
                    .wait_timeout(state, Duration::from_millis(5))
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            if let Some((replaced, previous)) = &grant.replaced {
                self.revoke_v1(batch, grant.slot as u64, replaced, *previous);
            }
            let key = (batch.batch, grant.slot as u64, grant.generation);
            {
                let mut state = lock(&peer.state);
                state.issued.insert(key);
                state.outstanding.insert(key);
            }
            self.send_v1(
                peer,
                FrameHeaderV1::Lease {
                    batch: key.0,
                    slot: key.1,
                    generation: key.2,
                    binding: binding.clone(),
                },
            );
        }
    }

    /// The sweep (§4.9, §4.10), every 50 ms from the watchdog: a durable slot needs no memory,
    /// so waiting RTSs for one are granted at once and unused grants for one give their
    /// reservations back. An unused grant past its term, or a partial body holding the GRANT
    /// reserve of a slot that has become durable, closes its session (S1). Waiting RTSs are
    /// granted when capacity is available. A retired reader returns its reserve after its read.
    fn sweep_v1(&self) {
        let durable_pending: Vec<PendingRtsV1> = {
            let mut state = lock(&self.state);
            let (durable, waiting): (Vec<PendingRtsV1>, Vec<PendingRtsV1>) =
                state.pending_rts.drain(..).partition(|pending| {
                    let slot = pending.identity.slot as usize;
                    pending
                        .batch
                        .committer
                        .with_table_v1(|table| table.committed_identity_v1(slot).is_some())
                });
            state.pending_rts = waiting.into();
            durable
        };
        for pending in durable_pending {
            self.grant_v1(&pending.peer, pending.transmission, None);
        }
        let now = Instant::now();
        for peer in self.live_sessions_v1() {
            let (granted, gap_partial) = {
                let state = lock(&peer.state);
                if !state.alive {
                    continue;
                }
                let granted: Vec<(u64, KeyV1, Instant, bool)> = state
                    .granted
                    .iter()
                    .filter_map(|transmission| match state.ids.get(transmission) {
                        Some(IdStateV1::Granted {
                            identity,
                            reservation,
                            due,
                        }) => Some((
                            *transmission,
                            (identity.batch, identity.slot, identity.generation),
                            *due,
                            reservation.is_some(),
                        )),
                        _ => None,
                    })
                    .collect();
                let gap_partial = state.partial.as_ref().and_then(|partial| {
                    (partial.reservation == Some(ReservationV1::GapGrant)).then_some(partial.key)
                });
                (granted, gap_partial)
            };
            if granted.iter().any(|(_, _, due, _)| *due <= now) {
                self.close_session_v1(&peer, "an unused grant passed its term");
                continue;
            }
            if gap_partial.is_some_and(|key| self.durable_key_v1(key)) {
                self.close_session_v1(
                    &peer,
                    "a partial body held the GRANT reserve of a slot that became durable",
                );
                continue;
            }
            for (transmission, key, _, held) in granted {
                if held && self.durable_key_v1(key) {
                    let released = match lock(&peer.state).ids.get_mut(&transmission) {
                        Some(IdStateV1::Granted { reservation, .. }) => reservation.take(),
                        _ => None,
                    };
                    if let Some(reservation) = released {
                        self.release_v1(&peer, reservation);
                    }
                }
            }
        }
        self.grant_waiting_v1();
    }
}

/// Whether a routable batch's slot is durable: every slot of a retained batch is.
fn durable_v1(routable: &RoutableV1, slot: u64) -> bool {
    match routable {
        RoutableV1::Retained(_) => true,
        RoutableV1::Live(live) => live
            .committer
            .with_table_v1(|table| table.committed_identity_v1(slot as usize).is_some()),
    }
}

fn acked_v1(decision: &IngestDecisionV1) -> bool {
    matches!(
        decision,
        IngestDecisionV1::Publish | IngestDecisionV1::AlreadyCommitted
    )
}

/// Ends a lease generation only if it is still the slot's current one (§4.3).
fn end_lease_if_current_v1(batch: &RemoteBatchV1, slot: usize, generation: u64) {
    batch
        .committer
        .with_table_v1(|table| table.expire_lease_v1(slot, generation, Instant::now()));
}

/// The watchdog (§4.11): a session past its read or write deadline is closed and interrupted,
/// and the sweep runs. It stops when the receiver is gone.
fn watchdog_v1(receiver: &Weak<ReceiverV1>) {
    loop {
        std::thread::sleep(Duration::from_millis(50));
        let Some(receiver) = receiver.upgrade() else {
            return;
        };
        let now = Instant::now();
        for peer in receiver.live_sessions_v1() {
            let overdue = matches!(
                lock(&peer.state).io,
                Some(IoV1::Reading(deadline) | IoV1::Writing(deadline)) if deadline <= now
            );
            if overdue {
                receiver.close_session_v1(&peer, "a read or write missed its deadline");
            }
        }
        receiver.sweep_v1();
    }
}

/// The canonical published bytes of a wire body (§2): the frame itself for envelope `zstd1`,
/// its content for `none`. The frame must declare `decoded_length`.
fn canonical_v1(
    envelope: RecordEnvelopeV1,
    wire: &Arc<Vec<u8>>,
    decoded_length: u64,
) -> Result<Arc<Vec<u8>>, String> {
    ensure(
        record_envelope_v1::is_sealed_v1(wire),
        "a record body that is not a zstd1 frame",
    )?;
    ensure(
        record_envelope_v1::record_length_v1(wire, decoded_length)? == decoded_length,
        "the frame's content size differs from the record's decoded length",
    )?;
    match envelope {
        RecordEnvelopeV1::Zstd1 => Ok(Arc::clone(wire)),
        RecordEnvelopeV1::None => Ok(Arc::new(
            record_envelope_v1::open_v1(wire, decoded_length)?.into_owned(),
        )),
    }
}

/// A reader that hashes what passes through it.
struct HashingReaderV1<'a, R> {
    inner: R,
    hasher: &'a mut Sha256,
}

impl<R: Read> Read for HashingReaderV1<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer)?;
        self.hasher.update(&buffer[..read]);
        Ok(read)
    }
}

/// Streams a durable slot's body (§4.3): one zstd frame through a decoder with a bounded
/// window, its content counted against `decoded_length`, nothing after it. Returns SHA-256 over
/// the canonical bytes: the content for envelope `none`, the frame for `zstd1`.
fn stream_canonical_digest_v1(
    reader: &mut impl Read,
    wire_length: u64,
    envelope: RecordEnvelopeV1,
    decoded_length: u64,
) -> Result<String, String> {
    let mut frame_hasher = Sha256::new();
    let mut content_hasher = Sha256::new();
    {
        let tee = HashingReaderV1 {
            inner: reader.take(wire_length),
            hasher: &mut frame_hasher,
        };
        let mut decoder = zstd::stream::read::Decoder::new(tee)
            .map_err(err)?
            .single_frame();
        decoder.window_log_max(DECODE_WINDOW_LOG_V1).map_err(err)?;
        let mut content = 0u64;
        let mut buffer = vec![0u8; 64 << 10];
        loop {
            let read = decoder
                .read(&mut buffer)
                .map_err(|e| format!("a durable body that is not one zstd1 frame: {e}"))?;
            if read == 0 {
                break;
            }
            content += read as u64;
            ensure(
                content <= decoded_length,
                "a durable body longer than its decoded length",
            )?;
            content_hasher.update(&buffer[..read]);
        }
        ensure(
            content == decoded_length,
            "a durable body shorter than its decoded length",
        )?;
        let mut rest = decoder.finish();
        let mut trailing = [0u8; 1];
        ensure(
            rest.read(&mut trailing).map_err(err)? == 0,
            "bytes after the record's zstd frame",
        )?;
    }
    Ok(match envelope {
        RecordEnvelopeV1::Zstd1 => hex(&frame_hasher.finalize()),
        RecordEnvelopeV1::None => hex(&content_hasher.finalize()),
    })
}

/// The leased episode at `attempt`: its seed derived for a retry (§7.5 item 2).
fn expected_episode_v1(episode: &ExpandedEpisodeV1, attempt: u32) -> ExpandedEpisodeV1 {
    let mut expected = episode.clone();
    if attempt > 0 {
        expected.seed = derived_retry_seed_v1(&episode.id, episode.seed, attempt);
    }
    expected
}

/// Whether a durable slot's frame carries the committed identity (revision 13 §4.3's fast
/// path): the batch's behavior, and the committed payload, ledger and attempt.
fn identical_v1(routable: &RoutableV1, identity: &RecordIdentityV1) -> bool {
    let slot = identity.slot as usize;
    match routable {
        RoutableV1::Live(live) => {
            identity.behavior_sha256 == live.behavior_sha256
                && live.committer.with_table_v1(|table| {
                    table.committed_identity_v1(slot).is_some_and(|committed| {
                        committed.payload_sha256 == identity.payload_sha256
                            && committed.ledger_sha256 == identity.ledger_sha256
                            && committed.attempt == identity.attempt
                    })
                })
        }
        RoutableV1::Retained(retained) => {
            identity.behavior_sha256 == retained.retained.behavior_sha256
                && retained
                    .retained
                    .slots
                    .get(slot)
                    .and_then(Option::as_ref)
                    .is_some_and(|committed| {
                        committed.payload_sha256 == identity.payload_sha256
                            && committed.ledger_sha256 == identity.ledger_sha256
                            && committed.attempt == identity.attempt
                    })
        }
    }
}

/// The full verification of a record's canonical bytes (§7.5 item 2), the same before and after
/// durability (S3): the decoded length, one typed parse within the typed bound (B2: a record
/// whose typed size exceeds `factor` times its decoded length is refused before the parse), the
/// leased episode at the record's attempt, and the batch's behavior.
fn verify_record_v1(
    canonical: &[u8],
    identity: &RecordIdentityV1,
    episode: &ExpandedEpisodeV1,
    behavior: &str,
    bound: u64,
    factor: u64,
) -> Result<ExpandedTrajectoryV1, String> {
    ensure(
        trajectory_container_v1::record_length_v1(canonical, bound)? == identity.decoded_length,
        "the decoded length differs from the record's",
    )?;
    let trajectory = super::pooled_typed_bound_v1::decode_within_bound_v1(
        canonical,
        identity.decoded_length,
        bound,
        factor,
    )?;
    let expected = expected_episode_v1(episode, identity.attempt);
    ensure(
        trajectory.episode == expected && trajectory.behavior_state_sha256 == behavior,
        "the record is not the leased episode on the batch's behavior",
    )?;
    Ok(trajectory)
}

fn is_gap_v1(batch: &RemoteBatchV1, slot: u64) -> bool {
    batch.committer.with_table_v1(|table| table.gap_v1()) == Some(slot as usize)
}

fn submission_v1(peer: &PeerSessionV1, identity: &RecordIdentityV1) -> SubmissionV1 {
    SubmissionV1 {
        slot: identity.slot as usize,
        generation: identity.generation,
        source: SubmissionSourceV1::Remote {
            host: peer.name.clone(),
        },
        kind: SubmissionKindV1::Record(SlotIdentityV1 {
            behavior_sha256: identity.behavior_sha256.clone(),
            payload_sha256: identity.payload_sha256.clone(),
            attempt: identity.attempt,
            ledger_sha256: identity.ledger_sha256.clone(),
        }),
    }
}

fn parse_ledger_v1(ledger: &[Value]) -> Result<Vec<NonNaturalLedgerEntryV1>, String> {
    ledger
        .iter()
        .map(|entry| serde_json::from_value(entry.clone()).map_err(err))
        .collect()
}

/// A record's retry identity (§7.5 item 2): fewer entries than the retry limit, re-deriving
/// from the schedule.
fn verify_retry_identity_v1(
    episode: &ExpandedEpisodeV1,
    slot: usize,
    entries: &[NonNaturalLedgerEntryV1],
    tolerance: f32,
) -> Result<(), String> {
    ensure(
        (entries.len() as u32) < NON_NATURAL_RETRY_LIMIT,
        "a record whose slot exhausted its retry budget",
    )?;
    verify_entries_v1(episode, slot, entries, tolerance)
}

/// A FAIL's retry entries: at most the retry limit, re-deriving like a record's.
fn verify_fail_retries_v1(
    episode: &ExpandedEpisodeV1,
    slot: usize,
    entries: &[NonNaturalLedgerEntryV1],
    tolerance: f32,
) -> Result<(), String> {
    ensure(
        (entries.len() as u32) <= NON_NATURAL_RETRY_LIMIT,
        "a FAIL with more attempts than the retry limit",
    )?;
    verify_entries_v1(episode, slot, entries, tolerance)
}

/// Entries that re-derive from the schedule, contiguous from the first attempt; none at
/// tolerance zero (`ledgered_retry_seed_overrides_v1`'s rules for one slot).
fn verify_entries_v1(
    episode: &ExpandedEpisodeV1,
    slot: usize,
    entries: &[NonNaturalLedgerEntryV1],
    tolerance: f32,
) -> Result<(), String> {
    ensure(
        tolerance > 0.0 || entries.is_empty(),
        "retried attempts at tolerance zero",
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
            "ledger entries that do not re-derive from the schedule",
        )?;
    }
    Ok(())
}
