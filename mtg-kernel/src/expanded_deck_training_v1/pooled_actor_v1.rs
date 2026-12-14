//! Pooled collection (E3, design v5 §4, §6, §8.2; M1b design revision 6 §1 to §3): the actor.
//!
//! The actor is the learner's own executable in actor mode (`--pooled-actor-v1 WORKERS`); in M1b
//! it lives for one learner session, and a session that closes ends it. On its stream it answers
//! HELLO_L with HELLO_A (its build, its platform tuple and its admission receipt), then per batch:
//! - **VERSION** carries a pinned reference to the batch's collect command. The actor reads the
//!   file, checks its SHA-256, rebuilds the batch's collection setup from it exactly as
//!   `collect_parallel_v1` does, and answers VERSION_ACK with the state digest it computed,
//!   which the learner compares with its own.
//! - **LEASE** binds a slot to that command. It is accepted only past the actor's fences: the
//!   session epoch, a batch above the WATERMARK fence, a key never revoked, and a generation
//!   above any earlier one for its slot. A worker plays it through the in-process worker body
//!   (`play_slot_v1`, then `seal_slot_record_v1`), so its sealed bytes are the bytes the
//!   learner's own worker would publish.
//! - **Results.** A worker queues its sealed result only while its key is still accepted, and
//!   only within the byte limit, or into the gap place if it is the gap's result; otherwise it
//!   waits holding it. A queued result goes as a RECORD when its wire and decoded lengths both
//!   fit the session's credits, and otherwise as an RTS within the RTS allowance, with its
//!   RECORD after GRANT. A slot's ordinary fatal outcome goes as FAIL, and a lease the actor
//!   cannot serve is answered with REFUSE. GAP promotes the gap slot's frames (§8.2).
//! - **Transmission ids.** Each RTS and each in-credit RECORD gets a fresh per-session id, and
//!   a granted RECORD repeats its RTS's. GRANT, ACK and RELEASE name the id they answer.
//! - **No retention (A2).** Once a RECORD is written the actor keeps no copy of it: only its id,
//!   and its credit charge if it was sent in credit, wait for its outcome, which is due within
//!   its lease's term. An overdue outcome, or a GRANT or outcome for an id never sent, closes
//!   the session.
//!
//! Everything the actor writes to stdout is a frame; its diagnostics go to stderr.

// The bin's actor mode, the carriers and the receiver's tests (M1b) are the callers.
#![allow(dead_code)]

use super::phase1_parallel_collection::{
    collection_setup_v1, play_slot_v1, seal_slot_record_v1, CollectorV1, SealedSlotRecordV1,
    SlotPlayV1,
};
use super::pooled_frames_v1::{
    encode_frame_v1, read_frame_v1, sha256_hex_v1, FrameHeaderV1, PayloadKindV1, RecordIdentityV1,
    SendClassV1, FRAME_SCHEMA_V1,
};
use super::*;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// The process option that runs the executable as an actor on stdin and stdout.
pub(crate) const ACTOR_FLAG_V1: &str = "--pooled-actor-v1";

/// The most workers one actor runs.
pub(crate) const MAX_WORKERS_V1: usize = 64;

/// The largest control frame body an actor reads (no frame to an actor has a body).
const CONTROL_BODY_LIMIT_V1: u64 = 0;

/// A lease's key: its batch, slot and generation.
type LeaseKeyV1 = (u64, u64, u64);

/// The digest that admits an actor (design v5 §9): the SHA-256 of the running executable's
/// file, computed once per process.
pub(crate) fn own_build_v1() -> Result<String, String> {
    static BUILD: OnceLock<Result<String, String>> = OnceLock::new();
    BUILD
        .get_or_init(|| file_sha256_v1(&std::env::current_exe().map_err(err)?))
        .clone()
}

/// The lowercase hexadecimal SHA-256 of the file at `path`, read in fixed blocks.
pub(crate) fn file_sha256_v1(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; 1 << 16];
    loop {
        match file.read(&mut block) {
            Ok(0) => return Ok(format!("{:x}", hasher.finalize())),
            Ok(count) => hasher.update(&block[..count]),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(format!("{}: {error}", path.display())),
        }
    }
}

/// The platform tuple an actor reports in HELLO_A (M1b design revision 3 §1), which the learner
/// requires to equal its own: the OS, its family and the architecture; the kernel release; the
/// C library; the math library; the vector features the build can use; and the training math a
/// command gets by default.
pub(crate) fn platform_v1() -> Value {
    json!({
        "os": std::env::consts::OS,
        "family": std::env::consts::FAMILY,
        "arch": std::env::consts::ARCH,
        "kernel": kernel_release_v1(),
        "libc": libc_v1(),
        "libm": libm_v1(),
        "cpu": cpu_features_v1(),
        "training_math": serde_json::to_value(TrainingMathV1::default()).unwrap_or(Value::Null),
    })
}

/// The kernel release: on Linux `/proc/sys/kernel/osrelease`, trimmed; `unknown` elsewhere or
/// when it cannot be read.
fn kernel_release_v1() -> String {
    #[cfg(target_os = "linux")]
    {
        if let Ok(release) = fs::read_to_string("/proc/sys/kernel/osrelease") {
            return release.trim().to_string();
        }
    }
    "unknown".into()
}

/// The C library of the build's target environment.
fn libc_v1() -> &'static str {
    if cfg!(target_env = "gnu") {
        "gnu"
    } else if cfg!(target_env = "musl") {
        "musl"
    } else if cfg!(target_env = "msvc") {
        "msvc"
    } else {
        "none"
    }
}

/// The math library's identity. The default training math calls the platform's own libm, which
/// has no identity constant, so it is named by the target's architecture, OS and environment.
/// The portable math's pure-Rust libm is linked into the executable, so the build digest
/// already pins it.
fn libm_v1() -> String {
    format!(
        "{}-{}-{} platform-libm",
        std::env::consts::ARCH,
        std::env::consts::OS,
        libc_v1()
    )
}

/// The vector features this build can use on this CPU, sorted: those detected among SSE4.2,
/// AVX, AVX2, FMA and AVX-512F.
#[cfg(target_arch = "x86_64")]
fn cpu_features_v1() -> Vec<&'static str> {
    let mut features: Vec<&'static str> = [
        ("sse4.2", std::arch::is_x86_feature_detected!("sse4.2")),
        ("avx", std::arch::is_x86_feature_detected!("avx")),
        ("avx2", std::arch::is_x86_feature_detected!("avx2")),
        ("fma", std::arch::is_x86_feature_detected!("fma")),
        ("avx512f", std::arch::is_x86_feature_detected!("avx512f")),
    ]
    .into_iter()
    .filter_map(|(name, detected)| detected.then_some(name))
    .collect();
    features.sort_unstable();
    features
}

/// The vector features this build can use on AArch64, where NEON is part of the architecture.
#[cfg(target_arch = "aarch64")]
fn cpu_features_v1() -> Vec<&'static str> {
    vec!["neon"]
}

/// No vector features are named on other architectures.
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
fn cpu_features_v1() -> Vec<&'static str> {
    Vec::new()
}

/// HELLO_A's admission member (M1b design revision 3 §1): the receipt of the actor's own
/// executable digest, and the session it answers as HELLO_L named it.
pub(crate) fn admission_v1(executable_sha256: &str, lineage: &str, epoch: &str) -> Value {
    json!({"executable_sha256": executable_sha256, "lineage": lineage, "epoch": epoch})
}

/// The record schema both ends expect for a batch: the run's trajectory format and envelope.
pub(crate) fn record_schema_v1(
    trajectory_format: TrajectoryRecordFormatV1,
    record_envelope: &RecordEnvelopeV1,
) -> Result<String, String> {
    Ok(format!(
        "mtg-kernel-expanded-record/v1 format={} envelope={}",
        serde_json::to_string(&trajectory_format).map_err(err)?,
        serde_json::to_string(record_envelope).map_err(err)?
    ))
}

/// The digest of a slot's ledger entries, as the commit path computes it.
pub(crate) fn ledger_sha256_v1(entries: &[NonNaturalLedgerEntryV1]) -> Result<String, String> {
    Ok(sha256_hex_v1(&serde_json::to_vec(entries).map_err(err)?))
}

/// Whether `text` is a lowercase hexadecimal SHA-256: 64 characters of `0-9` and `a-f`.
fn is_sha256_hex_v1(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// A slot's ledger entries as the JSON values its RECORD or FAIL carries.
fn ledger_values_v1(entries: &[NonNaturalLedgerEntryV1]) -> Result<Vec<Value>, String> {
    entries
        .iter()
        .map(|entry| serde_json::to_value(entry).map_err(err))
        .collect()
}

/// What a VERSION frame carries in its `checkpoint` member (M1b design revision 3 §2): a pinned
/// reference to the batch's collect command, which the learner writes once per batch into its
/// journal directory, and the digest every LEASE of the batch binds, which is that file's
/// SHA-256. The command itself never travels in a header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BatchVersionV1 {
    /// The collect command's file: its absolute path and SHA-256.
    pub(crate) command: PinnedFileV1,
    /// The digest every LEASE of the batch binds: the command file's SHA-256.
    pub(crate) command_sha256: String,
}

impl BatchVersionV1 {
    /// The VERSION of a batch whose collect command the learner wrote to `command`'s file. The
    /// pin is checked where the actor reads it.
    pub(crate) fn new_v1(command: PinnedFileV1) -> Self {
        Self {
            command_sha256: command.sha256.clone(),
            command,
        }
    }

    /// A well-formed VERSION: an absolute path, and one lowercase SHA-256 named twice.
    fn check_v1(&self) -> Result<(), String> {
        ensure(
            self.command.path.is_absolute(),
            "a VERSION's command path is not absolute",
        )?;
        ensure(
            is_sha256_hex_v1(&self.command.sha256) && self.command_sha256 == self.command.sha256,
            "a VERSION's command digests are not one SHA-256",
        )
    }

    /// Reads the pinned command file, checks its SHA-256 and parses it as the batch's command.
    pub(crate) fn read_command_v1(&self) -> Result<ExpandedTrainingCommandV1, String> {
        self.check_v1()?;
        let path = self.command.path.display();
        let bytes = read_pinned_bytes(&self.command).map_err(|e| format!("{path}: {e}"))?;
        serde_json::from_slice(&bytes)
            .map_err(|e| format!("{path}: the pinned command does not parse: {e}"))
    }
}

/// What a LEASE frame carries in its `binding` member (§7.2 item 2).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LeaseBindingV1 {
    /// The training lineage.
    pub(crate) lineage: String,
    /// The learner's session epoch.
    pub(crate) epoch: String,
    /// The batch's command digest, as its VERSION named it.
    pub(crate) command_sha256: String,
    /// The batch's behavior digest.
    pub(crate) behavior_sha256: String,
    /// The lease's term, in milliseconds: a written RECORD's outcome is due within it.
    pub(crate) lease_term_ms: u64,
}

/// One batch's setup on the actor, built from its collect command.
struct BatchSetupV1 {
    /// The command file's SHA-256, which the batch's leases bind.
    command_sha256: String,
    /// The learner's model source.
    source: ExpandedModelSourceV1,
    /// The batch's schedule, one episode per slot.
    episodes: Vec<ExpandedEpisodeV1>,
    /// The collection's non-Natural tolerance.
    max_non_natural_episode_fraction: f32,
    /// The run's trajectory format.
    trajectory_format: TrajectoryRecordFormatV1,
    /// The run's record envelope.
    record_envelope: RecordEnvelopeV1,
    /// The learner's seat behavior.
    learner: ExpandedSeatBehaviorV1,
    /// The learner's state digest, which VERSION_ACK reports and every record carries.
    state_hash: String,
    /// The record schema both ends expect.
    schema: String,
    /// One collector per actor worker, taken by each worker on its first lease of the batch.
    collectors: Mutex<Vec<CollectorV1>>,
}

/// Builds a batch's setup from its collect command, as `collect_parallel_v1` does.
fn batch_setup_v1(
    command: ExpandedTrainingCommandV1,
    command_sha256: String,
    workers: usize,
) -> Result<BatchSetupV1, String> {
    let ExpandedTrainingCommandV1::CollectParallel {
        source,
        episodes,
        max_non_natural_episode_fraction,
        collection_sampler,
        training_math,
        ex1,
        record_envelope,
        trajectory_format,
        encoder_refusal_voids,
        ..
    } = command
    else {
        return Err("a pooled batch is a parallel collection".into());
    };
    ensure(
        ex1.is_none() && encoder_refusal_voids.is_none(),
        "the pooled backend refuses EX1, W5 search and refusal voids",
    )?;
    ensure(
        !collection_sampler.is_encoder_checked_uniform_v1(),
        "pooled actors refuse encoder-checked uniform measurement",
    )?;
    let setup = collection_setup_v1(
        &source,
        &episodes,
        workers.min(episodes.len()).max(1),
        collection_sampler,
        training_math,
        None,
        None,
        false,
    )?;
    let schema = record_schema_v1(trajectory_format, &record_envelope)?;
    Ok(BatchSetupV1 {
        command_sha256,
        source,
        episodes,
        max_non_natural_episode_fraction,
        trajectory_format,
        record_envelope,
        learner: setup.learner,
        state_hash: setup.state_hash,
        schema,
        collectors: Mutex::new(setup.contexts),
    })
}

/// An accepted lease, waiting for a worker or being played.
#[derive(Clone, Debug)]
struct ActorLeaseV1 {
    /// The slot's batch.
    batch: u64,
    /// The leased slot.
    slot: u64,
    /// The lease's generation.
    generation: u64,
    /// What the lease binds.
    binding: LeaseBindingV1,
}

impl ActorLeaseV1 {
    /// The lease's key.
    fn key_v1(&self) -> LeaseKeyV1 {
        (self.batch, self.slot, self.generation)
    }
}

/// The actor's fences (M1b design revision 3 §3). They live under the actor's one lock, so a
/// LEASE's acceptance and a worker's enqueue are each judged against one consistent view.
#[derive(Debug)]
struct FencesV1 {
    /// The session epoch, from HELLO_L.
    epoch: String,
    /// The highest generation leased, by (batch, slot).
    leased: BTreeMap<(u64, u64), u64>,
    /// Every REVOKE received, including one that arrived before its LEASE.
    revoked: BTreeSet<LeaseKeyV1>,
    /// The highest batch a WATERMARK with discard named: it and every earlier batch are fenced.
    watermark: Option<u64>,
}

impl FencesV1 {
    /// Fences for a session of `epoch`, with nothing leased, revoked or fenced yet.
    fn new_v1(epoch: String) -> Self {
        Self {
            epoch,
            leased: BTreeMap::new(),
            revoked: BTreeSet::new(),
            watermark: None,
        }
    }

    /// Whether `batch` is at or below the WATERMARK fence.
    fn fenced_v1(&self, batch: u64) -> bool {
        self.watermark.is_some_and(|fence| batch <= fence)
    }

    /// Whether an accepted key's results may still be queued: it is not revoked, and its batch
    /// is above the fence.
    fn live_v1(&self, key: LeaseKeyV1) -> bool {
        !self.fenced_v1(key.0) && !self.revoked.contains(&key)
    }

    /// Judges a LEASE whose binding names `epoch`. It is accepted only for the session epoch, a
    /// batch above the fence, a key never revoked and a generation above any earlier one for its
    /// slot; acceptance records the generation as the slot's highest. The error says why the
    /// LEASE is ignored.
    fn accept_lease_v1(&mut self, key: LeaseKeyV1, epoch: &str) -> Result<(), &'static str> {
        let (batch, slot, generation) = key;
        if epoch != self.epoch {
            return Err("its binding names another session's epoch");
        }
        if self.fenced_v1(batch) {
            return Err("its batch is at or below the WATERMARK fence");
        }
        if self.revoked.contains(&key) {
            return Err("its generation was revoked");
        }
        if self
            .leased
            .get(&(batch, slot))
            .is_some_and(|&highest| generation <= highest)
        {
            return Err("its slot was leased at this or a later generation");
        }
        self.leased.insert((batch, slot), generation);
        Ok(())
    }

    /// Records a REVOKE, whether or not its LEASE has arrived.
    fn revoke_v1(&mut self, key: LeaseKeyV1) {
        self.revoked.insert(key);
    }

    /// Raises the fence to `batch`; a lower WATERMARK never lowers it. Keys at or below the
    /// fence are refused by the fence itself, so their entries are dropped.
    fn raise_watermark_v1(&mut self, batch: u64) {
        let fence = self.watermark.map_or(batch, |fence| fence.max(batch));
        self.watermark = Some(fence);
        self.leased.retain(|&(leased, _), _| leased > fence);
        self.revoked.retain(|&(revoked, _, _)| revoked > fence);
    }
}

/// A credit charge. It is neither `Copy` nor `Clone`, so returning it to the session's credits
/// consumes it: a charge returns exactly once.
#[derive(Debug, PartialEq, Eq)]
struct ChargeV1 {
    /// Wire bytes charged.
    wire: u64,
    /// Decoded bytes charged.
    decoded: u64,
}

/// The session's two credits from HELLO_L (M1b design §2, §3): wire bytes and decoded bytes. A
/// body is in credit only if both of its lengths fit what remains.
#[derive(Debug)]
struct SessionCreditV1 {
    /// Wire bytes not charged.
    wire_remaining: u64,
    /// Decoded bytes not charged.
    decoded_remaining: u64,
}

impl SessionCreditV1 {
    /// Credits of `wire` and `decoded` bytes, nothing charged.
    fn new_v1(wire: u64, decoded: u64) -> Self {
        Self {
            wire_remaining: wire,
            decoded_remaining: decoded,
        }
    }

    /// Whether a body's wire and decoded lengths both fit the remaining credits.
    fn fits_v1(&self, wire: u64, decoded: u64) -> bool {
        wire <= self.wire_remaining && decoded <= self.decoded_remaining
    }

    /// Charges a body's lengths if both fit.
    fn try_charge_v1(&mut self, wire: u64, decoded: u64) -> Option<ChargeV1> {
        if !self.fits_v1(wire, decoded) {
            return None;
        }
        self.wire_remaining -= wire;
        self.decoded_remaining -= decoded;
        Some(ChargeV1 { wire, decoded })
    }

    /// Returns a charge to the credits.
    fn release_v1(&mut self, charge: ChargeV1) {
        self.wire_remaining = self.wire_remaining.saturating_add(charge.wire);
        self.decoded_remaining = self.decoded_remaining.saturating_add(charge.decoded);
    }

    /// The wire and decoded bytes not charged.
    fn remaining_v1(&self) -> (u64, u64) {
        (self.wire_remaining, self.decoded_remaining)
    }
}

/// Where a result's memory is counted until its RECORD is written (M1b design §3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaceV1 {
    /// Under the byte limit.
    Limit,
    /// The gap place: one result outside the limit, used only by the current gap's result.
    GapPlace,
}

/// The room an offered result took: its memory's place, and whether its body goes in credit or
/// after its RTS's GRANT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RoomV1 {
    /// Where its memory is counted.
    place: PlaceV1,
    /// In credit: its RECORD goes unsolicited. Otherwise its RTS goes first.
    in_credit: bool,
}

/// Where a queued result stands. The first two are not yet announced (no RTS written, no RECORD
/// taken), so REVOKE and WATERMARK discard them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResultStageV1 {
    /// In credit and charged: its body is queued.
    Queued,
    /// Its RTS is queued, holding a place of the RTS allowance.
    RtsQueued,
    /// Its RTS was taken for writing with this id, and its body waits for GRANT.
    AwaitingGrant(u64),
    /// Its GRANT for this id arrived, and its body is queued.
    Granted(u64),
}

/// A played slot's sealed result, from its worker until its RECORD is taken for writing.
#[derive(Debug)]
struct HeldResultV1 {
    /// The record's identity.
    identity: RecordIdentityV1,
    /// The slot's ledger entries.
    ledger: Vec<Value>,
    /// The sealed bytes.
    body: Arc<Vec<u8>>,
    /// The lease's term: once the RECORD is written, its outcome is due within it.
    term: Duration,
}

impl HeldResultV1 {
    /// The result's lease key.
    fn key_v1(&self) -> LeaseKeyV1 {
        (
            self.identity.batch,
            self.identity.slot,
            self.identity.generation,
        )
    }
}

/// A result in the outbox.
struct HeldV1 {
    /// The result.
    result: Box<HeldResultV1>,
    /// Where its memory is counted.
    place: PlaceV1,
    /// Its credit charge, when it was decided in credit.
    charge: Option<ChargeV1>,
    /// Where it stands.
    stage: ResultStageV1,
}

/// A RECORD taken for writing and waiting for its outcome. Its bytes are gone (A2): only its
/// credit charge, if it was sent in credit, and the outcome's deadline remain, under its id.
#[derive(Debug)]
struct AwaitedOutcomeV1 {
    /// The charge its outcome returns.
    charge: Option<ChargeV1>,
    /// Set when its write completes: the outcome is due by then.
    deadline: Option<Instant>,
}

/// What a RECORD's completed write gives back to the outbox: its memory, and its outcome's
/// deadline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WrittenV1 {
    /// The RECORD's id.
    id: u64,
    /// Its wire length, counted where `place` says.
    size: u64,
    /// Where its memory was counted.
    place: PlaceV1,
    /// Its lease's term.
    term: Duration,
}

/// How a GRANT or an outcome (ACK or RELEASE) was taken (M1b design §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IdVerdictV1 {
    /// It applied to a transmission waiting for it.
    Applied,
    /// A repeat, or an id that needs nothing more: ignored.
    Ignored,
    /// An id this actor never sent: the session closes.
    NeverSent,
}

/// What a queued item sends.
enum OutboundKindV1 {
    /// A control frame, encoded when queued: VERSION_ACK, FAIL or REFUSE.
    Encoded(Vec<u8>),
    /// The RTS of the result under the item's key, encoded when sent.
    Rts,
    /// The RECORD of the result under the item's key, encoded when sent.
    Body,
}

/// One item of the send queue.
struct OutboundV1 {
    /// The lease the item belongs to; `None` for a session frame such as VERSION_ACK.
    key: Option<LeaseKeyV1>,
    /// What it sends.
    kind: OutboundKindV1,
}

impl OutboundV1 {
    /// The item's (batch, slot), if it belongs to a lease.
    fn slot_v1(&self) -> Option<(u64, u64)> {
        self.key.map(|(batch, slot, _)| (batch, slot))
    }
}

/// The actor's send queue (design v5 §8.2): control, then gap traffic, then bodies, then RTSs,
/// FIFO within each class. GAP promotes its slot's queued bodies and RTSs to the gap class. With
/// the FIFO hook, every item shares one queue in arrival order and nothing is promoted.
struct ActorQueueV1 {
    /// Items by class, from the highest priority to the lowest.
    classes: [VecDeque<OutboundV1>; 4],
    /// The FIFO hook: every class shares queue zero.
    fifo: bool,
}

impl ActorQueueV1 {
    /// An empty queue, by priority or, with `fifo`, in arrival order.
    fn new_v1(fifo: bool) -> Self {
        Self {
            classes: Default::default(),
            fifo,
        }
    }

    /// Appends an item to its class.
    fn push_v1(&mut self, class: SendClassV1, item: OutboundV1) {
        let index = if self.fifo { 0 } else { class as usize };
        self.classes[index].push_back(item);
    }

    /// Removes the next item in send order.
    fn pop_v1(&mut self) -> Option<OutboundV1> {
        self.classes.iter_mut().find_map(VecDeque::pop_front)
    }

    /// Moves the slot's queued bodies and RTSs to the end of the gap class, in send order.
    /// Returns how many moved.
    fn promote_v1(&mut self, slot: (u64, u64)) -> usize {
        if self.fifo {
            return 0;
        }
        let (higher, lower) = self.classes.split_at_mut(SendClassV1::Body as usize);
        let gap = &mut higher[SendClassV1::Gap as usize];
        let before = gap.len();
        for class in lower {
            let mut kept = VecDeque::with_capacity(class.len());
            for item in class.drain(..) {
                if item.slot_v1() == Some(slot) {
                    gap.push_back(item);
                } else {
                    kept.push_back(item);
                }
            }
            *class = kept;
        }
        gap.len() - before
    }

    /// Keeps only the queued items `keep` accepts.
    fn retain_v1(&mut self, keep: impl Fn(&OutboundV1) -> bool) {
        for class in &mut self.classes {
            class.retain(&keep);
        }
    }
}

/// A frame the sender writes: taken from the outbox under the lock, encoded outside it.
enum SendV1 {
    /// A control frame, encoded when it was queued.
    Encoded(Vec<u8>),
    /// An RTS, encoded when sent.
    Rts(Box<FrameHeaderV1>),
    /// A RECORD with its result's body, and what its completed write gives back.
    Record(Box<FrameHeaderV1>, Arc<Vec<u8>>, WrittenV1),
}

impl SendV1 {
    /// The frame's bytes and, for a RECORD, what its completed write gives back. A RECORD's
    /// frame is a copy of its body, and the body itself is dropped here, so the frame is the
    /// only copy while it is written (A2).
    fn encode_v1(self) -> Result<(Vec<u8>, Option<WrittenV1>), String> {
        match self {
            Self::Encoded(bytes) => Ok((bytes, None)),
            Self::Rts(header) => encode_frame_v1(&header, &[])
                .map(|bytes| (bytes, None))
                .map_err(|e| e.to_string()),
            Self::Record(header, body, written) => encode_frame_v1(&header, &body)
                .map(|bytes| (bytes, Some(written)))
                .map_err(|e| e.to_string()),
        }
    }
}

/// Everything the actor owes the learner (M1b design revision 6 §2, §3): its results until their
/// RECORDs are written, the ids that wait for a GRANT or an outcome, the session's credits, the
/// byte limit with its gap place, the RTS allowance, and the send queue. It plays and writes
/// nothing itself, so its accounting is tested without either.
///
/// **Memory.** Results queued, awaiting GRANT or being written count against the byte limit,
/// except the one in the gap place, and a worker whose result finds no room waits holding it.
/// So the actor's memory for results is bounded by the limit, plus one record for the gap place,
/// plus one record per worker, plus, while it is encoded, a second copy of the one record the
/// sender is writing.
struct OutboxV1 {
    /// The session's credits.
    credit: SessionCreditV1,
    /// The byte limit from HELLO_L.
    limit_bytes: u64,
    /// Bytes counted against the limit.
    used_bytes: u64,
    /// The result in the gap place, until its RECORD is written. A new GAP does not evict it.
    gap_place: Option<LeaseKeyV1>,
    /// RTSs queued or awaiting GRANT may number at most this (`2 * workers`), and only the
    /// gap's result takes the last place.
    rts_allowance: usize,
    /// RTSs queued or awaiting GRANT.
    rts_held: usize,
    /// Results not yet taken for writing, by lease key.
    held: BTreeMap<LeaseKeyV1, HeldV1>,
    /// Each RTS taken for writing, by id, until its RECORD is taken or an outcome drops it.
    rts_ids: BTreeMap<u64, LeaseKeyV1>,
    /// Each RECORD taken for writing, by id, until its outcome.
    outcomes: BTreeMap<u64, AwaitedOutcomeV1>,
    /// The next transmission id: every smaller one was sent.
    next_id: u64,
    /// What waits to be sent.
    queue: ActorQueueV1,
    /// The slot the last GAP named.
    gap: Option<(u64, u64)>,
    /// With the FIFO hook: the RTS whose GRANT the line waits for.
    blocked_on: Option<u64>,
}

impl OutboxV1 {
    /// An empty outbox: the session's credits, the actor's byte limit, the RTS allowance, and
    /// the FIFO hook.
    fn new_v1(credit: SessionCreditV1, limit_bytes: u64, rts_allowance: usize, fifo: bool) -> Self {
        Self {
            credit,
            limit_bytes,
            used_bytes: 0,
            gap_place: None,
            rts_allowance,
            rts_held: 0,
            held: BTreeMap::new(),
            rts_ids: BTreeMap::new(),
            outcomes: BTreeMap::new(),
            next_id: 0,
            queue: ActorQueueV1::new_v1(fifo),
            gap: None,
            blocked_on: None,
        }
    }

    /// Whether a result for `key` is held and not yet taken for writing.
    fn holds_v1(&self, key: LeaseKeyV1) -> bool {
        self.held.contains_key(&key)
    }

    /// The class for a body or RTS of `key`: the gap class while its slot is the gap.
    fn class_v1(&self, class: SendClassV1, key: LeaseKeyV1) -> SendClassV1 {
        match class {
            SendClassV1::Body | SendClassV1::Rts if self.gap == Some((key.0, key.1)) => {
                SendClassV1::Gap
            }
            other => other,
        }
    }

    /// Queues an encoded control frame: a lease's FAIL or REFUSE under its key, or a session
    /// frame under none.
    fn push_frame_v1(&mut self, key: Option<LeaseKeyV1>, bytes: Vec<u8>) {
        self.queue.push_v1(
            SendClassV1::Control,
            OutboundV1 {
                key,
                kind: OutboundKindV1::Encoded(bytes),
            },
        );
    }

    /// The room a result would take now, if any. Its memory goes under the byte limit, or else
    /// into the free gap place if it is the gap's result. Its body goes in credit if both of its
    /// lengths fit, or else through an RTS within the allowance, whose last place only the
    /// gap's result takes.
    fn room_v1(&self, identity: &RecordIdentityV1) -> Option<RoomV1> {
        let gaps = self.gap == Some((identity.batch, identity.slot));
        let place = if self.used_bytes.saturating_add(identity.wire_length) <= self.limit_bytes {
            PlaceV1::Limit
        } else if gaps && self.gap_place.is_none() {
            PlaceV1::GapPlace
        } else {
            return None;
        };
        let in_credit = self
            .credit
            .fits_v1(identity.wire_length, identity.decoded_length);
        let kept_for_gap = usize::from(!gaps);
        let rts_room = self.rts_held + kept_for_gap < self.rts_allowance;
        (in_credit || rts_room).then_some(RoomV1 { place, in_credit })
    }

    /// Queues a result in the room `room_v1` finds: in credit, charged now, with its RECORD
    /// queued; or else with its RTS queued. Without room, the result is handed back, and its
    /// worker waits holding it.
    fn offer_v1(&mut self, result: Box<HeldResultV1>) -> Result<RoomV1, Box<HeldResultV1>> {
        let Some(room) = self.room_v1(&result.identity) else {
            return Err(result);
        };
        let key = result.key_v1();
        let (wire, decoded) = (result.identity.wire_length, result.identity.decoded_length);
        let charge = if room.in_credit {
            self.credit.try_charge_v1(wire, decoded)
        } else {
            None
        };
        let (stage, class, kind) = if charge.is_some() {
            (
                ResultStageV1::Queued,
                SendClassV1::Body,
                OutboundKindV1::Body,
            )
        } else {
            self.rts_held += 1;
            (
                ResultStageV1::RtsQueued,
                SendClassV1::Rts,
                OutboundKindV1::Rts,
            )
        };
        match room.place {
            PlaceV1::Limit => self.used_bytes = self.used_bytes.saturating_add(wire),
            PlaceV1::GapPlace => self.gap_place = Some(key),
        }
        let class = self.class_v1(class, key);
        self.held.insert(
            key,
            HeldV1 {
                result,
                place: room.place,
                charge,
                stage,
            },
        );
        self.queue.push_v1(
            class,
            OutboundV1 {
                key: Some(key),
                kind,
            },
        );
        Ok(RoomV1 {
            place: room.place,
            in_credit: stage == ResultStageV1::Queued,
        })
    }

    /// GRANT for `id`: a result whose RTS awaits it gets its RECORD queued, and its RTS place
    /// returns. With the FIFO hook, the line blocked on this RTS sends that RECORD next. A
    /// repeated GRANT is ignored, and one for an id never sent closes the session.
    fn grant_v1(&mut self, id: u64) -> IdVerdictV1 {
        if id >= self.next_id {
            return IdVerdictV1::NeverSent;
        }
        let Some(&key) = self.rts_ids.get(&id) else {
            return IdVerdictV1::Ignored;
        };
        let Some(held) = self.held.get_mut(&key) else {
            return IdVerdictV1::Ignored;
        };
        if held.stage != ResultStageV1::AwaitingGrant(id) {
            return IdVerdictV1::Ignored;
        }
        held.stage = ResultStageV1::Granted(id);
        self.rts_held = self.rts_held.saturating_sub(1);
        let class = self.class_v1(SendClassV1::Body, key);
        self.queue.push_v1(
            class,
            OutboundV1 {
                key: Some(key),
                kind: OutboundKindV1::Body,
            },
        );
        IdVerdictV1::Applied
    }

    /// An outcome (ACK or RELEASE) for `id`. For a RECORD taken for writing, its charge, if it
    /// has one, returns and the id is forgotten. For an RTS whose RECORD is not yet taken, the
    /// result is dropped. A repeated outcome is ignored, and one for an id never sent closes
    /// the session.
    fn outcome_v1(&mut self, id: u64) -> IdVerdictV1 {
        if id >= self.next_id {
            return IdVerdictV1::NeverSent;
        }
        if let Some(awaited) = self.outcomes.remove(&id) {
            if let Some(charge) = awaited.charge {
                self.credit.release_v1(charge);
            }
            return IdVerdictV1::Applied;
        }
        match self.rts_ids.get(&id).copied() {
            Some(key) => {
                self.drop_held_v1(key);
                IdVerdictV1::Applied
            }
            None => IdVerdictV1::Ignored,
        }
    }

    /// Drops a held result. Its memory, its charge, and its RTS place while its RTS is queued or
    /// awaits GRANT return at once, and its queued RTS or RECORD goes.
    fn drop_held_v1(&mut self, key: LeaseKeyV1) {
        let Some(held) = self.held.remove(&key) else {
            return;
        };
        match held.place {
            PlaceV1::Limit => {
                let size = held.result.identity.wire_length;
                self.used_bytes = self.used_bytes.saturating_sub(size);
            }
            PlaceV1::GapPlace => self.gap_place = None,
        }
        match held.stage {
            ResultStageV1::Queued => {}
            ResultStageV1::RtsQueued => self.rts_held = self.rts_held.saturating_sub(1),
            ResultStageV1::AwaitingGrant(id) => {
                self.rts_held = self.rts_held.saturating_sub(1);
                self.rts_ids.remove(&id);
            }
            ResultStageV1::Granted(id) => {
                self.rts_ids.remove(&id);
            }
        }
        if let Some(charge) = held.charge {
            self.credit.release_v1(charge);
        }
        self.queue.retain_v1(|item| {
            item.key != Some(key) || matches!(item.kind, OutboundKindV1::Encoded(_))
        });
    }

    /// REVOKE or WATERMARK: every result `selected` picks that is not yet announced (no RTS
    /// written, no RECORD taken) is dropped, its memory and credit returned at once, and so is
    /// every queued FAIL or REFUSE of a picked key. A result whose RTS is outstanding stays, and
    /// is sent when granted. Returns how many results were dropped.
    fn discard_v1(&mut self, selected: impl Fn(LeaseKeyV1) -> bool) -> usize {
        let unannounced: Vec<LeaseKeyV1> = self
            .held
            .iter()
            .filter(|(key, held)| {
                selected(**key)
                    && matches!(held.stage, ResultStageV1::Queued | ResultStageV1::RtsQueued)
            })
            .map(|(key, _)| *key)
            .collect();
        for key in &unannounced {
            self.drop_held_v1(*key);
        }
        self.queue.retain_v1(|item| {
            !(matches!(item.kind, OutboundKindV1::Encoded(_)) && item.key.is_some_and(&selected))
        });
        unannounced.len()
    }

    /// GAP: the slot's queued bodies and RTSs move to the gap class, its later ones go there,
    /// and its result may take the gap place once that is free. Returns how many items moved.
    fn gap_v1(&mut self, slot: (u64, u64)) -> usize {
        self.gap = Some(slot);
        self.queue.promote_v1(slot)
    }

    /// The next frame to write, in send order. Taking an RTS gives it a fresh id. Taking a
    /// RECORD gives an in-credit one a fresh id and a granted one its RTS's, and hands its body
    /// to the sender, so the outbox keeps no copy (A2). With the FIFO hook, after an RTS nothing
    /// is taken until its GRANT arrives, when its RECORD goes next, or an outcome drops it.
    fn next_v1(&mut self) -> Option<SendV1> {
        if let Some(id) = self.blocked_on {
            let waiting = self.rts_ids.get(&id).copied();
            let stage = waiting
                .and_then(|key| self.held.get(&key))
                .map(|held| held.stage);
            match (waiting, stage) {
                (Some(_), Some(ResultStageV1::AwaitingGrant(_))) => return None,
                (Some(key), Some(ResultStageV1::Granted(_))) => {
                    self.blocked_on = None;
                    return self.take_record_v1(key);
                }
                _ => self.blocked_on = None,
            }
        }
        while let Some(OutboundV1 { key, kind }) = self.queue.pop_v1() {
            let stage = key
                .and_then(|key| self.held.get(&key))
                .map(|held| held.stage);
            let taken = match (kind, key, stage) {
                (OutboundKindV1::Encoded(bytes), _, _) => return Some(SendV1::Encoded(bytes)),
                (OutboundKindV1::Rts, Some(key), Some(ResultStageV1::RtsQueued)) => {
                    self.take_rts_v1(key)
                }
                (
                    OutboundKindV1::Body,
                    Some(key),
                    Some(ResultStageV1::Queued | ResultStageV1::Granted(_)),
                ) => self.take_record_v1(key),
                // A dropped result, or an item its result no longer needs.
                _ => None,
            };
            if taken.is_some() {
                return taken;
            }
        }
        None
    }

    /// Takes a queued RTS for writing, with a fresh id.
    fn take_rts_v1(&mut self, key: LeaseKeyV1) -> Option<SendV1> {
        let id = self.next_id;
        let held = self.held.get_mut(&key)?;
        held.stage = ResultStageV1::AwaitingGrant(id);
        let header = FrameHeaderV1::Rts {
            identity: held.result.identity.clone(),
            transmission: id,
        };
        self.next_id += 1;
        self.rts_ids.insert(id, key);
        if self.queue.fifo {
            self.blocked_on = Some(id);
        }
        Some(SendV1::Rts(Box::new(header)))
    }

    /// Takes a result's RECORD for writing. The result leaves the outbox with its body; its id
    /// waits for the outcome with its charge, and its memory stays counted until the write
    /// completes (`written_v1`).
    fn take_record_v1(&mut self, key: LeaseKeyV1) -> Option<SendV1> {
        let stage = self.held.get(&key)?.stage;
        let id = match stage {
            ResultStageV1::Queued => {
                let id = self.next_id;
                self.next_id += 1;
                id
            }
            ResultStageV1::Granted(id) => {
                self.rts_ids.remove(&id);
                id
            }
            ResultStageV1::RtsQueued | ResultStageV1::AwaitingGrant(_) => return None,
        };
        let held = self.held.remove(&key)?;
        let HeldResultV1 {
            identity,
            ledger,
            body,
            term,
        } = *held.result;
        let written = WrittenV1 {
            id,
            size: identity.wire_length,
            place: held.place,
            term,
        };
        self.outcomes.insert(
            id,
            AwaitedOutcomeV1 {
                charge: held.charge,
                deadline: None,
            },
        );
        let header = FrameHeaderV1::Record {
            identity,
            ledger,
            transmission: id,
        };
        Some(SendV1::Record(Box::new(header), body, written))
    }

    /// A RECORD's write completed at `now`: its memory returns, and its outcome is due within
    /// its lease's term from then.
    fn written_v1(&mut self, written: WrittenV1, now: Instant) {
        match written.place {
            PlaceV1::Limit => self.used_bytes = self.used_bytes.saturating_sub(written.size),
            PlaceV1::GapPlace => self.gap_place = None,
        }
        if let Some(awaited) = self.outcomes.get_mut(&written.id) {
            awaited.deadline = now.checked_add(written.term);
        }
    }

    /// A written RECORD whose outcome is overdue at `now`, if any.
    fn overdue_v1(&self, now: Instant) -> Option<u64> {
        self.outcomes
            .iter()
            .find(|(_, awaited)| awaited.deadline.is_some_and(|deadline| now > deadline))
            .map(|(id, _)| *id)
    }

    /// The earliest outcome deadline, for the sender's wait.
    fn next_deadline_v1(&self) -> Option<Instant> {
        self.outcomes
            .values()
            .filter_map(|awaited| awaited.deadline)
            .min()
    }
}

/// The session an actor serves, from HELLO_L, and its own build.
struct SessionV1 {
    /// The training lineage.
    lineage: String,
    /// The learner's session epoch.
    epoch: String,
    /// This actor's build digest.
    build: String,
}

/// The actor's state, under its one lock.
struct ActorStateV1 {
    /// Accepted leases no worker has taken yet.
    leases: VecDeque<ActorLeaseV1>,
    /// The fences every LEASE and every worker's result pass.
    fences: FencesV1,
    /// The results, ids, credits, byte limit, RTS allowance and send queue.
    outbox: OutboxV1,
    /// The current batch's setup, by its command digest.
    setups: BTreeMap<String, Arc<BatchSetupV1>>,
    /// Set once the actor stops: BYE, the end of the stream, a closed session or a failure.
    stopping: bool,
    /// The first failure, which the actor returns.
    failure: Option<String>,
}

/// What the actor's threads share.
struct SharedV1 {
    /// The state.
    state: Mutex<ActorStateV1>,
    /// Notified when a lease is queued or the actor stops.
    leases_ready: Condvar,
    /// Notified when the outbox changes or the actor stops.
    frames_ready: Condvar,
    /// Notified when memory, credit or an RTS place returns, GAP changes, the fences move or
    /// the actor stops: a worker waiting for room rechecks.
    room_ready: Condvar,
    /// The test hooks.
    hooks: ActorHooksV1,
}

/// Test hooks for the fault cases (E3 design v5 §7.8, §8.3); all off by default.
#[derive(Clone, Default)]
pub(crate) struct ActorHooksV1 {
    /// Slots whose results wait until they are removed from the set ("the peer withholds slot
    /// 0", P7), with the condition variable a test notifies when it changes the set.
    pub(crate) held_slots: Arc<(Mutex<BTreeSet<u64>>, Condvar)>,
    /// One FIFO across the send classes, with no promotion and head-of-line blocking: after an
    /// RTS nothing more is sent until its GRANT arrives (its RECORD goes next), an outcome drops
    /// its result, or the actor stops (a P7 negative control).
    pub(crate) fifo_send_queue: bool,
}

impl ActorHooksV1 {
    /// Holds or releases `slot`'s result.
    pub(crate) fn hold_slot_v1(&self, slot: u64, held: bool) {
        let (slots, changed) = &*self.held_slots;
        let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
        if held {
            slots.insert(slot);
        } else {
            slots.remove(&slot);
        }
        changed.notify_all();
    }

    /// Waits while `slot` is held, unless the actor is stopping.
    fn wait_for_slot_v1(&self, slot: u64, stopping: impl Fn() -> bool) {
        let (slots, changed) = &*self.held_slots;
        let mut held = slots.lock().unwrap_or_else(PoisonError::into_inner);
        while held.contains(&slot) && !stopping() {
            held = changed
                .wait_timeout(held, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// Locks the actor's state, through a poisoned lock too.
fn lock_v1(shared: &SharedV1) -> MutexGuard<'_, ActorStateV1> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SharedV1 {
    /// Stops the actor and wakes every thread; the first failure is kept.
    fn stop_v1(&self, failure: Option<String>) {
        let mut state = lock_v1(self);
        state.stopping = true;
        if state.failure.is_none() {
            state.failure = failure;
        }
        self.leases_ready.notify_all();
        self.frames_ready.notify_all();
        self.room_ready.notify_all();
    }

    /// Wakes the sender and every worker waiting for room, after the outbox or the fences
    /// changed.
    fn changed_v1(&self) {
        self.frames_ready.notify_all();
        self.room_ready.notify_all();
    }

    /// Queues a session frame (VERSION_ACK).
    fn queue_session_frame_v1(&self, header: &FrameHeaderV1) -> Result<(), String> {
        let bytes = encode_frame_v1(header, &[]).map_err(|e| e.to_string())?;
        lock_v1(self).outbox.push_frame_v1(None, bytes);
        self.frames_ready.notify_all();
        Ok(())
    }

    /// Queues a lease's FAIL or REFUSE if, under the fences' lock, its key is still accepted;
    /// otherwise the frame is discarded.
    fn queue_lease_frame_v1(&self, key: LeaseKeyV1, header: &FrameHeaderV1) -> Result<(), String> {
        let bytes = encode_frame_v1(header, &[]).map_err(|e| e.to_string())?;
        let mut state = lock_v1(self);
        if !state.stopping && state.fences.live_v1(key) {
            state.outbox.push_frame_v1(Some(key), bytes);
            self.frames_ready.notify_all();
        }
        Ok(())
    }

    /// Queues a played result once it has room (M1b design §3), if its key is still accepted
    /// then, under the fences' lock. Without room the worker waits holding the result, and
    /// rechecks whenever memory, credit or an RTS place returns or GAP changes. A result whose
    /// key is revoked or fenced while it waits is discarded.
    fn offer_result_v1(&self, mut result: Box<HeldResultV1>) -> Result<(), String> {
        let key = result.key_v1();
        let mut state = lock_v1(self);
        if state.outbox.holds_v1(key) {
            return Err(format!(
                "a second result for batch {} slot {} generation {}",
                key.0, key.1, key.2
            ));
        }
        loop {
            if state.stopping || !state.fences.live_v1(key) {
                return Ok(());
            }
            match state.outbox.offer_v1(result) {
                Ok(_) => {
                    self.frames_ready.notify_all();
                    return Ok(());
                }
                Err(back) => result = back,
            }
            state = self
                .room_ready
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Runs an actor on `reader` and `writer` until BYE, the end of the stream or a fatal error.
pub(crate) fn run_actor_v1(
    reader: &mut (impl Read + Send),
    writer: &mut (impl Write + Send),
    workers: usize,
) -> Result<(), String> {
    run_actor_with_hooks_v1(reader, writer, workers, ActorHooksV1::default())
}

/// [`run_actor_v1`] with test hooks.
pub(crate) fn run_actor_with_hooks_v1(
    reader: &mut (impl Read + Send),
    writer: &mut (impl Write + Send),
    workers: usize,
    hooks: ActorHooksV1,
) -> Result<(), String> {
    ensure(
        (1..=MAX_WORKERS_V1).contains(&workers),
        "an actor runs 1 to 64 workers",
    )?;
    let build = own_build_v1()?;
    let hello = read_frame_v1(reader, CONTROL_BODY_LIMIT_V1)
        .map_err(|e| e.to_string())?
        .ok_or("the learner closed the stream before HELLO_L")?;
    let FrameHeaderV1::HelloL {
        lineage,
        epoch,
        schema,
        accepted_build,
        credit_bytes,
        decoded_credit_bytes,
        actor_limit_bytes,
    } = hello.header
    else {
        return Err("the learner's first frame is not HELLO_L".into());
    };
    ensure(schema == FRAME_SCHEMA_V1, "unknown frame schema")?;
    let answer = FrameHeaderV1::HelloA {
        build: build.clone(),
        platform: platform_v1(),
        workers: workers as u64,
        admission: admission_v1(&build, &lineage, &epoch),
    };
    let encoded = encode_frame_v1(&answer, &[]).map_err(|e| e.to_string())?;
    writer.write_all(&encoded).map_err(err)?;
    writer.flush().map_err(err)?;
    ensure(
        accepted_build == build,
        "this actor's build is not the learner's",
    )?;
    let shared = SharedV1 {
        state: Mutex::new(ActorStateV1 {
            leases: VecDeque::new(),
            fences: FencesV1::new_v1(epoch.clone()),
            outbox: OutboxV1::new_v1(
                SessionCreditV1::new_v1(credit_bytes, decoded_credit_bytes),
                actor_limit_bytes,
                2 * workers,
                hooks.fifo_send_queue,
            ),
            setups: BTreeMap::new(),
            stopping: false,
            failure: None,
        }),
        leases_ready: Condvar::new(),
        frames_ready: Condvar::new(),
        room_ready: Condvar::new(),
        hooks,
    };
    let session = SessionV1 {
        lineage,
        epoch,
        build,
    };
    std::thread::scope(|scope| {
        let shared = &shared;
        let session = &session;
        scope.spawn(move || send_loop_v1(shared, writer));
        for worker in 0..workers {
            let spawned = std::thread::Builder::new()
                .name(format!("e3-actor-{worker}"))
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || worker_loop_v1(shared, session));
            if let Err(error) = spawned {
                // The sender and any started worker return once the actor stops.
                shared.stop_v1(Some(format!("e3 actor: worker {worker}: {error}")));
                return;
            }
        }
        let read = read_loop_v1(shared, reader, workers);
        shared.stop_v1(read.err());
    });
    let failure = lock_v1(&shared).failure.take();
    match failure {
        Some(failure) => Err(failure),
        None => Ok(()),
    }
}

/// Reads the learner's frames until BYE, the end of the stream or the session's close. A frame
/// read after the actor stopped ends the loop.
fn read_loop_v1(shared: &SharedV1, reader: &mut impl Read, workers: usize) -> Result<(), String> {
    loop {
        let Some(frame) =
            read_frame_v1(reader, CONTROL_BODY_LIMIT_V1).map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        if lock_v1(shared).stopping {
            return Ok(());
        }
        let kind = frame.header.kind_v1();
        match frame.header {
            FrameHeaderV1::Version {
                behavior_sha256,
                checkpoint,
            } => {
                let version: BatchVersionV1 = serde_json::from_value(checkpoint).map_err(err)?;
                let known = lock_v1(shared).setups.get(&version.command_sha256).cloned();
                let setup = match known {
                    Some(setup) => setup,
                    None => {
                        let command = version.read_command_v1()?;
                        let setup = Arc::new(batch_setup_v1(
                            command,
                            version.command_sha256.clone(),
                            workers,
                        )?);
                        let mut state = lock_v1(shared);
                        // A new batch replaces the older ones (L0: one open batch).
                        state.setups.clear();
                        state
                            .setups
                            .insert(version.command_sha256, Arc::clone(&setup));
                        setup
                    }
                };
                if setup.state_hash != behavior_sha256 {
                    eprintln!("e3 actor: VERSION digest differs from the rebuilt state");
                }
                shared.queue_session_frame_v1(&FrameHeaderV1::VersionAck {
                    behavior_sha256: setup.state_hash.clone(),
                })?;
            }
            FrameHeaderV1::Lease {
                batch,
                slot,
                generation,
                binding,
            } => {
                let binding: LeaseBindingV1 = serde_json::from_value(binding).map_err(err)?;
                let key = (batch, slot, generation);
                let accepted = {
                    let mut guard = lock_v1(shared);
                    let state = &mut *guard;
                    let accepted = state.fences.accept_lease_v1(key, &binding.epoch);
                    if accepted.is_ok() {
                        state.leases.push_back(ActorLeaseV1 {
                            batch,
                            slot,
                            generation,
                            binding,
                        });
                        shared.leases_ready.notify_one();
                    }
                    accepted
                };
                if let Err(reason) = accepted {
                    eprintln!(
                        "e3 actor: the LEASE of batch {batch} slot {slot} generation \
                         {generation} is ignored: {reason}"
                    );
                }
            }
            FrameHeaderV1::Grant { transmission, .. } => {
                let verdict = lock_v1(shared).outbox.grant_v1(transmission);
                take_verdict_v1(shared, verdict, kind, transmission)?;
            }
            FrameHeaderV1::Ack { transmission, .. }
            | FrameHeaderV1::Release { transmission, .. } => {
                let verdict = lock_v1(shared).outbox.outcome_v1(transmission);
                take_verdict_v1(shared, verdict, kind, transmission)?;
            }
            FrameHeaderV1::Revoke {
                batch,
                slot,
                generation,
            } => {
                let key = (batch, slot, generation);
                let mut guard = lock_v1(shared);
                let state = &mut *guard;
                state.fences.revoke_v1(key);
                state.leases.retain(|lease| lease.key_v1() != key);
                state.outbox.discard_v1(|queued| queued == key);
                shared.changed_v1();
            }
            FrameHeaderV1::Gap { batch, slot } => {
                lock_v1(shared).outbox.gap_v1((batch, slot));
                shared.changed_v1();
            }
            FrameHeaderV1::Watermark {
                batch,
                discard_buffered,
                ..
            } => {
                if discard_buffered {
                    let mut guard = lock_v1(shared);
                    let state = &mut *guard;
                    state.fences.raise_watermark_v1(batch);
                    let fences = &state.fences;
                    state.leases.retain(|lease| !fences.fenced_v1(lease.batch));
                    state.outbox.discard_v1(|queued| fences.fenced_v1(queued.0));
                    shared.changed_v1();
                }
            }
            FrameHeaderV1::Bye {} => return Ok(()),
            _ => return Err(format!("an actor does not accept {kind}")),
        }
    }
}

/// Acts on how a GRANT or an outcome was taken: an applied one wakes the sender and the waiting
/// workers, and one for an id this actor never sent closes the session (M1b design §2).
fn take_verdict_v1(
    shared: &SharedV1,
    verdict: IdVerdictV1,
    kind: &str,
    transmission: u64,
) -> Result<(), String> {
    match verdict {
        IdVerdictV1::Applied => {
            shared.changed_v1();
            Ok(())
        }
        IdVerdictV1::Ignored => Ok(()),
        IdVerdictV1::NeverSent => Err(format!(
            "e3 actor: {kind} for transmission {transmission}, which this actor never sent; \
             the session closes"
        )),
    }
}

/// What the sender does next.
enum SenderStepV1 {
    /// Write this frame.
    Send(SendV1),
    /// The outcome of this written RECORD is overdue: the session closes.
    Overdue(u64),
    /// The actor stopped.
    Stop,
}

/// Writes frames in send order until the actor stops, the stream fails, or a written RECORD's
/// outcome is overdue, which closes the session. Frames still queued when the actor stops are
/// not sent. Once a RECORD's write completes its memory returns to the outbox.
fn send_loop_v1(shared: &SharedV1, writer: &mut impl Write) {
    loop {
        let step = {
            let mut state = lock_v1(shared);
            loop {
                if state.stopping {
                    break SenderStepV1::Stop;
                }
                let now = Instant::now();
                if let Some(id) = state.outbox.overdue_v1(now) {
                    break SenderStepV1::Overdue(id);
                }
                if let Some(send) = state.outbox.next_v1() {
                    break SenderStepV1::Send(send);
                }
                let deadline = state.outbox.next_deadline_v1();
                state = match deadline {
                    Some(deadline) => {
                        shared
                            .frames_ready
                            .wait_timeout(state, deadline.saturating_duration_since(now))
                            .unwrap_or_else(PoisonError::into_inner)
                            .0
                    }
                    None => shared
                        .frames_ready
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner),
                };
            }
        };
        let send = match step {
            SenderStepV1::Send(send) => send,
            SenderStepV1::Overdue(id) => {
                shared.stop_v1(Some(format!(
                    "e3 actor: the outcome of transmission {id} is overdue; the session closes"
                )));
                let _ = writer.flush();
                return;
            }
            SenderStepV1::Stop => {
                let _ = writer.flush();
                return;
            }
        };
        let (bytes, written) = match send.encode_v1() {
            Ok(encoded) => encoded,
            Err(error) => {
                shared.stop_v1(Some(format!("e3 actor: {error}")));
                return;
            }
        };
        if let Err(error) = writer.write_all(&bytes).and_then(|()| writer.flush()) {
            shared.stop_v1(Some(format!("e3 actor: the stream closed: {error}")));
            return;
        }
        drop(bytes);
        if let Some(written) = written {
            lock_v1(shared).outbox.written_v1(written, Instant::now());
            shared.room_ready.notify_all();
        }
    }
}

/// One worker: takes accepted leases and serves them until the actor stops.
fn worker_loop_v1(shared: &SharedV1, session: &SessionV1) {
    let mut current: Option<(String, CollectorV1)> = None;
    loop {
        let lease = {
            let mut state = lock_v1(shared);
            loop {
                if state.stopping {
                    break None;
                }
                if let Some(lease) = state.leases.pop_front() {
                    break Some(lease);
                }
                state = shared
                    .leases_ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(lease) = lease else {
            return;
        };
        if let Err(error) = serve_lease_v1(shared, session, &mut current, &lease) {
            shared.stop_v1(Some(format!(
                "e3 actor: batch {} slot {}: {error}",
                lease.batch, lease.slot
            )));
            return;
        }
    }
}

/// Plays one leased slot and queues its RECORD (or RTS) or FAIL; a lease the actor cannot serve
/// is answered with REFUSE. A result whose key was revoked or fenced meanwhile is discarded.
fn serve_lease_v1(
    shared: &SharedV1,
    session: &SessionV1,
    current: &mut Option<(String, CollectorV1)>,
    lease: &ActorLeaseV1,
) -> Result<(), String> {
    let key = lease.key_v1();
    let refuse = |reason: &str| {
        shared.queue_lease_frame_v1(
            key,
            &FrameHeaderV1::Refuse {
                epoch: session.epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                reason: reason.into(),
            },
        )
    };
    let setup = lock_v1(shared)
        .setups
        .get(&lease.binding.command_sha256)
        .cloned();
    let Some(setup) = setup else {
        return refuse("no VERSION for the lease's command");
    };
    // The binding's epoch passed the fences when the LEASE was accepted.
    if lease.binding.lineage != session.lineage || lease.binding.behavior_sha256 != setup.state_hash
    {
        return refuse("the lease's binding is not this session's batch");
    }
    let Some(slot) = usize::try_from(lease.slot)
        .ok()
        .filter(|&slot| slot < setup.episodes.len())
    else {
        return refuse("the lease's slot is outside the batch");
    };
    if current.as_ref().map(|(sha, _)| sha) != Some(&setup.command_sha256) {
        let collector = setup
            .collectors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop();
        let Some(collector) = collector else {
            return refuse("every collector of the batch is taken by another worker");
        };
        *current = Some((setup.command_sha256.clone(), collector));
    }
    let Some((_, collector)) = current.as_mut() else {
        return Err("no collector".into());
    };
    let play = SlotPlayV1 {
        source: &setup.source,
        learner: &setup.learner,
        episodes: &setup.episodes,
        max_non_natural_episode_fraction: setup.max_non_natural_episode_fraction,
        ex1: None,
        trajectory_format: setup.trajectory_format,
    };
    let played = play_slot_v1(collector, &play, slot);
    shared
        .hooks
        .wait_for_slot_v1(lease.slot, || lock_v1(shared).stopping);
    match played {
        Ok((trajectory, entries, _ex1_record)) => {
            let SealedSlotRecordV1 { bytes, .. } = seal_slot_record_v1(
                collector,
                &trajectory,
                slot,
                setup.trajectory_format,
                setup.record_envelope,
            )?;
            // The wire body is the record's `zstd1` seal (M1b design §2; v5 §6.3): the
            // canonical bytes themselves for envelope `zstd1`, sealed here for `none`. The
            // digest stays over the canonical bytes, and the decoded length is the frame's
            // declared content size.
            let payload_sha256 = sha256_hex_v1(&bytes);
            let body = match setup.record_envelope {
                RecordEnvelopeV1::None => {
                    Arc::new(RecordEnvelopeV1::Zstd1.seal_v1(&bytes)?.into_owned())
                }
                RecordEnvelopeV1::Zstd1 => bytes,
            };
            let decoded_length = super::record_envelope_v1::record_length_v1(&body, u64::MAX)?;
            let identity = RecordIdentityV1 {
                lineage: session.lineage.clone(),
                epoch: session.epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                attempt: u32::try_from(entries.len()).map_err(err)?,
                behavior_sha256: setup.state_hash.clone(),
                schema: setup.schema.clone(),
                payload_sha256,
                ledger_sha256: ledger_sha256_v1(&entries)?,
                actor_build: session.build.clone(),
                payload_kind: PayloadKindV1::SealedJson,
                wire_length: body.len() as u64,
                decoded_length,
            };
            shared.offer_result_v1(Box::new(HeldResultV1 {
                identity,
                ledger: ledger_values_v1(&entries)?,
                body,
                term: Duration::from_millis(lease.binding.lease_term_ms),
            }))
        }
        Err((reason, entries)) => shared.queue_lease_frame_v1(
            key,
            &FrameHeaderV1::Fail {
                epoch: session.epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                ledger: ledger_values_v1(&entries)?,
                reason,
            },
        ),
    }
}

/// Unit tests for the actor's fences, credit, ids, byte limit, gap place, RTS allowance, outcome
/// deadline and send order, its platform tuple and VERSION pin, and its HELLO, fences and id
/// checks over a stream; none plays a game.
#[cfg(test)]
mod tests {
    use super::super::pooled_frames_v1::write_frame_v1;
    use super::*;
    use std::io::Cursor;
    use std::sync::mpsc::Receiver;

    /// A frame the sender took: its kind, its lease key and its transmission id.
    type SentV1 = (&'static str, Option<LeaseKeyV1>, Option<u64>);

    /// A record identity for `key` with `body` and the given decoded length.
    fn identity_v1(key: LeaseKeyV1, body: &[u8], decoded_length: u64) -> RecordIdentityV1 {
        RecordIdentityV1 {
            lineage: "lineage".into(),
            epoch: "epoch".into(),
            batch: key.0,
            slot: key.1,
            generation: key.2,
            attempt: 0,
            behavior_sha256: "behavior".into(),
            schema: "schema".into(),
            payload_sha256: sha256_hex_v1(body),
            ledger_sha256: "ledger".into(),
            actor_build: "build".into(),
            payload_kind: PayloadKindV1::SealedJson,
            wire_length: body.len() as u64,
            decoded_length,
        }
    }

    /// A sealed result for `key`: `wire` body bytes, `decoded` decoded bytes, a one-minute term.
    fn result_v1(key: LeaseKeyV1, wire: usize, decoded: u64) -> Box<HeldResultV1> {
        let body = vec![7u8; wire];
        Box::new(HeldResultV1 {
            identity: identity_v1(key, &body, decoded),
            ledger: Vec::new(),
            body: Arc::new(body),
            term: Duration::from_secs(60),
        })
    }

    /// An outbox with these (wire, decoded) credits and byte limit, for `workers` workers.
    fn outbox_v1(credit: (u64, u64), limit: u64, workers: usize, fifo: bool) -> OutboxV1 {
        let credit = SessionCreditV1::new_v1(credit.0, credit.1);
        OutboxV1::new_v1(credit, limit, 2 * workers, fifo)
    }

    /// Offers a result that must find room; returns whether it went in credit.
    fn offer_v1(outbox: &mut OutboxV1, key: LeaseKeyV1, wire: usize, decoded: u64) -> bool {
        outbox
            .offer_v1(result_v1(key, wire, decoded))
            .unwrap()
            .in_credit
    }

    /// Takes the next frame without completing its write: what it is, and for a RECORD what its
    /// completed write gives back.
    fn take_v1(outbox: &mut OutboxV1) -> Option<(SentV1, Option<WrittenV1>)> {
        let (bytes, written) = outbox.next_v1()?.encode_v1().unwrap();
        let header = read_frame_v1(&mut Cursor::new(bytes), u64::MAX)
            .unwrap()
            .unwrap()
            .header;
        let (key, transmission) = match &header {
            FrameHeaderV1::Record {
                identity,
                transmission,
                ..
            }
            | FrameHeaderV1::Rts {
                identity,
                transmission,
            } => (
                Some((identity.batch, identity.slot, identity.generation)),
                Some(*transmission),
            ),
            FrameHeaderV1::Fail {
                batch,
                slot,
                generation,
                ..
            }
            | FrameHeaderV1::Refuse {
                batch,
                slot,
                generation,
                ..
            } => (Some((*batch, *slot, *generation)), None),
            _ => (None, None),
        };
        Some(((header.kind_v1(), key, transmission), written))
    }

    /// Takes the next frame and completes its write at once.
    fn send_v1(outbox: &mut OutboxV1) -> Option<SentV1> {
        let (sent, written) = take_v1(outbox)?;
        if let Some(written) = written {
            outbox.written_v1(written, Instant::now());
        }
        Some(sent)
    }

    /// An encoded VERSION_ACK.
    fn version_ack_v1() -> Vec<u8> {
        let header = FrameHeaderV1::VersionAck {
            behavior_sha256: "behavior".into(),
        };
        encode_frame_v1(&header, &[]).unwrap()
    }

    /// An encoded FAIL for `key`.
    fn fail_v1(key: LeaseKeyV1) -> Vec<u8> {
        let header = FrameHeaderV1::Fail {
            epoch: "epoch".into(),
            batch: key.0,
            slot: key.1,
            generation: key.2,
            ledger: Vec::new(),
            reason: "failed".into(),
        };
        encode_frame_v1(&header, &[]).unwrap()
    }

    /// A LEASE is accepted only for the session epoch, an unrevoked key (even when its REVOKE
    /// came first) and a generation above every earlier one for its slot.
    #[test]
    fn a_lease_is_accepted_only_for_the_epoch_an_unrevoked_key_and_a_newer_generation() {
        let mut fences = FencesV1::new_v1("epoch".into());
        assert!(fences.accept_lease_v1((1, 0, 0), "another").is_err());
        assert!(fences.accept_lease_v1((1, 0, 0), "epoch").is_ok());
        assert!(
            fences.accept_lease_v1((1, 0, 0), "epoch").is_err(),
            "a duplicate"
        );
        assert!(
            fences.accept_lease_v1((1, 1, 0), "epoch").is_ok(),
            "another slot"
        );
        assert!(fences.accept_lease_v1((1, 0, 2), "epoch").is_ok());
        assert!(
            fences.accept_lease_v1((1, 0, 1), "epoch").is_err(),
            "an older generation"
        );
        fences.revoke_v1((1, 0, 3));
        assert!(!fences.live_v1((1, 0, 3)));
        assert!(
            fences.accept_lease_v1((1, 0, 3), "epoch").is_err(),
            "revoked first"
        );
        assert!(fences.accept_lease_v1((1, 0, 4), "epoch").is_ok());
        assert!(fences.live_v1((1, 0, 4)));
        fences.revoke_v1((1, 0, 4));
        assert!(!fences.live_v1((1, 0, 4)), "revoked after its LEASE");
    }

    /// The WATERMARK fence covers its batch and every earlier one, and never moves down.
    #[test]
    fn the_watermark_fences_its_batch_and_every_earlier_one() {
        let mut fences = FencesV1::new_v1("epoch".into());
        assert!(fences.accept_lease_v1((2, 0, 0), "epoch").is_ok());
        fences.raise_watermark_v1(2);
        assert!(!fences.live_v1((2, 0, 0)));
        assert!(!fences.live_v1((1, 5, 9)));
        assert!(fences.live_v1((3, 0, 0)));
        assert!(fences.accept_lease_v1((2, 1, 0), "epoch").is_err());
        assert!(fences.accept_lease_v1((3, 0, 0), "epoch").is_ok());
        fences.raise_watermark_v1(1);
        assert!(
            !fences.live_v1((2, 0, 0)),
            "a lower WATERMARK never lowers the fence"
        );
        assert!(fences.leased.keys().all(|&(batch, _)| batch > 2));
    }

    /// A body is in credit only if both of its lengths fit, and a charge returns by value.
    #[test]
    fn a_body_is_in_credit_only_if_both_lengths_fit_and_its_charge_returns_once() {
        let mut credit = SessionCreditV1::new_v1(10, 100);
        assert!(
            credit.try_charge_v1(11, 1).is_none(),
            "over the wire credit"
        );
        assert!(
            credit.try_charge_v1(1, 101).is_none(),
            "over the decoded credit"
        );
        let first = credit.try_charge_v1(6, 60).unwrap();
        assert!(credit.try_charge_v1(4, 41).is_none());
        let second = credit.try_charge_v1(4, 40).unwrap();
        assert_eq!(credit.remaining_v1(), (0, 0));
        credit.release_v1(first);
        assert_eq!(credit.remaining_v1(), (6, 60));
        credit.release_v1(second);
        assert_eq!(credit.remaining_v1(), (10, 100));
    }

    /// Each RTS and each in-credit RECORD gets a fresh id, and a granted RECORD repeats its
    /// RTS's. A repeated GRANT or outcome is ignored; one for an id never sent closes.
    #[test]
    fn ids_name_transmissions_and_repeated_or_unknown_ids_are_judged() {
        let mut outbox = outbox_v1((100, 100), 1_000, 2, false);
        assert!(offer_v1(&mut outbox, (1, 0, 0), 10, 10));
        assert!(!offer_v1(&mut outbox, (1, 1, 0), 200, 10));
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 0, 0)), Some(0)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 1, 0)), Some(1)))
        );
        assert_eq!(outbox.grant_v1(2), IdVerdictV1::NeverSent);
        assert_eq!(outbox.outcome_v1(2), IdVerdictV1::NeverSent);
        assert_eq!(
            outbox.grant_v1(0),
            IdVerdictV1::Ignored,
            "an in-credit id has no RTS"
        );
        assert_eq!(outbox.grant_v1(1), IdVerdictV1::Applied);
        assert_eq!(outbox.grant_v1(1), IdVerdictV1::Ignored, "a repeated GRANT");
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 1, 0)), Some(1)))
        );
        assert_eq!(send_v1(&mut outbox), None, "a body is sent once");
        assert_eq!(outbox.credit.remaining_v1(), (90, 90));
        assert_eq!(outbox.outcome_v1(0), IdVerdictV1::Applied);
        assert_eq!(outbox.credit.remaining_v1(), (100, 100));
        assert_eq!(
            outbox.outcome_v1(0),
            IdVerdictV1::Ignored,
            "a repeated outcome"
        );
        assert_eq!(outbox.outcome_v1(1), IdVerdictV1::Applied);
        assert_eq!(
            outbox.credit.remaining_v1(),
            (100, 100),
            "a granted body held no credit"
        );
        assert_eq!(
            outbox.grant_v1(1),
            IdVerdictV1::Ignored,
            "a GRANT after the outcome"
        );
        assert!(outbox.outcomes.is_empty() && outbox.rts_ids.is_empty());
    }

    /// Once its RECORD is taken for writing, the actor keeps no copy of a result: only its id
    /// and its charge wait for the outcome. Its memory returns when the write completes, and a
    /// REVOKE then returns nothing.
    #[test]
    fn a_written_record_leaves_only_its_id_and_its_charge() {
        let mut outbox = outbox_v1((100, 100), 1_000, 1, false);
        let result = result_v1((1, 0, 0), 10, 40);
        let body = Arc::clone(&result.body);
        assert!(outbox.offer_v1(result).unwrap().in_credit);
        assert_eq!(outbox.used_bytes, 10);
        let (sent, written) = take_v1(&mut outbox).unwrap();
        assert_eq!(sent, ("RECORD", Some((1, 0, 0)), Some(0)));
        assert_eq!(Arc::strong_count(&body), 1, "the actor holds no copy");
        assert!(outbox.held.is_empty());
        assert_eq!(outbox.used_bytes, 10, "counted until the write completes");
        outbox.written_v1(written.unwrap(), Instant::now());
        assert_eq!(outbox.used_bytes, 0);
        assert_eq!(outbox.discard_v1(|key| key == (1, 0, 0)), 0);
        assert_eq!(outbox.credit.remaining_v1(), (90, 60));
        assert_eq!(
            outbox.outcomes[&0].charge,
            Some(ChargeV1 {
                wire: 10,
                decoded: 40
            })
        );
        assert_eq!(outbox.outcome_v1(0), IdVerdictV1::Applied);
        assert_eq!(outbox.credit.remaining_v1(), (100, 100));
    }

    /// A written RECORD's outcome is due within its lease's term from the write's completion,
    /// and its outcome ends the wait.
    #[test]
    fn an_outcome_is_overdue_only_past_its_lease_term() {
        let term = Duration::from_secs(10);
        let mut outbox = outbox_v1((100, 100), 1_000, 1, false);
        let mut result = result_v1((1, 0, 0), 10, 10);
        result.term = term;
        assert!(outbox.offer_v1(result).is_ok());
        let (_, written) = take_v1(&mut outbox).unwrap();
        assert_eq!(outbox.next_deadline_v1(), None, "due only once written");
        let start = Instant::now();
        outbox.written_v1(written.unwrap(), start);
        assert_eq!(outbox.next_deadline_v1(), Some(start + term));
        assert_eq!(outbox.overdue_v1(start + term), None);
        assert_eq!(
            outbox.overdue_v1(start + term + Duration::from_millis(1)),
            Some(0)
        );
        assert_eq!(outbox.outcome_v1(0), IdVerdictV1::Applied);
        assert_eq!(outbox.overdue_v1(start + 2 * term), None);
        assert_eq!(outbox.next_deadline_v1(), None);
    }

    /// At most `2 * workers` RTSs are queued or await GRANT, and the last place is kept for the
    /// gap's result.
    #[test]
    fn the_last_rts_place_is_kept_for_the_gap_result() {
        let mut outbox = outbox_v1((0, 0), 1_000, 1, false);
        assert!(!offer_v1(&mut outbox, (1, 0, 0), 5, 5));
        let waiting = outbox.offer_v1(result_v1((1, 1, 0), 5, 5)).unwrap_err();
        outbox.gap_v1((1, 2));
        assert!(
            !offer_v1(&mut outbox, (1, 2, 0), 5, 5),
            "the gap's result takes it"
        );
        let waiting = outbox.offer_v1(waiting).unwrap_err();
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 2, 0)), Some(0)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 0, 0)), Some(1)))
        );
        assert_eq!(outbox.grant_v1(1), IdVerdictV1::Applied);
        let waiting = outbox.offer_v1(waiting).unwrap_err();
        assert_eq!(outbox.grant_v1(0), IdVerdictV1::Applied);
        assert!(!outbox.offer_v1(waiting).unwrap().in_credit);
        assert_eq!(outbox.rts_held, 1);
    }

    /// A result over the byte limit waits, unless it is the gap's and the gap place is free: a
    /// GAP naming its slot lets the waiting result in. The limit's room returns once a RECORD's
    /// write completes.
    #[test]
    fn a_result_over_the_limit_waits_until_it_is_the_gap_result() {
        let mut outbox = outbox_v1((1_000, 1_000), 10, 1, false);
        assert!(offer_v1(&mut outbox, (1, 0, 0), 10, 10));
        let waiting = outbox.offer_v1(result_v1((1, 1, 0), 5, 5)).unwrap_err();
        assert_eq!(outbox.gap_v1((1, 1)), 0);
        assert_eq!(outbox.offer_v1(waiting).unwrap().place, PlaceV1::GapPlace);
        assert_eq!(outbox.gap_place, Some((1, 1, 0)));
        let other = outbox.offer_v1(result_v1((1, 2, 0), 5, 5)).unwrap_err();
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 1, 0)), Some(0)))
        );
        assert_eq!(outbox.gap_place, None);
        let other = outbox.offer_v1(other).unwrap_err();
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 0, 0)), Some(1)))
        );
        assert_eq!(outbox.offer_v1(other).unwrap().place, PlaceV1::Limit);
    }

    /// Rollover: the old gap's result keeps the gap place while GAP moves, its RTS is granted
    /// at once, and the new gap's result takes the place once that RECORD's write completes.
    #[test]
    fn rollover_passes_the_gap_place_once_the_old_gap_result_is_written() {
        let mut outbox = outbox_v1((0, 0), 0, 1, false);
        outbox.gap_v1((1, 0));
        let room = outbox.offer_v1(result_v1((1, 0, 0), 5, 5)).unwrap();
        assert_eq!(room.place, PlaceV1::GapPlace);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 0, 0)), Some(0)))
        );
        outbox.gap_v1((1, 1));
        let waiting = outbox.offer_v1(result_v1((1, 1, 0), 5, 5)).unwrap_err();
        assert_eq!(outbox.grant_v1(0), IdVerdictV1::Applied);
        let (sent, written) = take_v1(&mut outbox).unwrap();
        assert_eq!(sent, ("RECORD", Some((1, 0, 0)), Some(0)));
        let waiting = outbox.offer_v1(waiting).unwrap_err();
        outbox.written_v1(written.unwrap(), Instant::now());
        assert_eq!(outbox.offer_v1(waiting).unwrap().place, PlaceV1::GapPlace);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 1, 0)), Some(1)))
        );
    }

    /// REVOKE and WATERMARK drop only results not yet announced, with their queued FAILs, and
    /// return their memory and credit at once; a result whose RTS is outstanding stays, and is
    /// sent when granted.
    #[test]
    fn a_revoke_keeps_a_result_whose_rts_is_outstanding() {
        let mut outbox = outbox_v1((10, 10), 1_000, 2, false);
        assert!(!offer_v1(&mut outbox, (1, 0, 0), 20, 5));
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 0, 0)), Some(0)))
        );
        assert!(offer_v1(&mut outbox, (1, 1, 0), 10, 5));
        assert!(!offer_v1(&mut outbox, (1, 2, 0), 20, 5));
        outbox.push_frame_v1(Some((1, 3, 0)), fail_v1((1, 3, 0)));
        outbox.push_frame_v1(None, version_ack_v1());
        assert_eq!((outbox.used_bytes, outbox.rts_held), (50, 2));
        assert_eq!(outbox.discard_v1(|key| key.0 == 1), 2);
        assert_eq!(outbox.credit.remaining_v1(), (10, 10));
        assert_eq!((outbox.used_bytes, outbox.rts_held), (20, 1));
        assert_eq!(send_v1(&mut outbox), Some(("VERSION_ACK", None, None)));
        assert_eq!(send_v1(&mut outbox), None);
        assert_eq!(outbox.grant_v1(0), IdVerdictV1::Applied);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 0, 0)), Some(0)))
        );
    }

    /// GAP sends its slot's RTS and RECORD ahead of ordinary bodies and RTSs, including a body
    /// granted after an ordinary one and a result offered after the GAP.
    #[test]
    fn gap_sends_its_slot_ahead_of_ordinary_bodies_and_rts() {
        let mut outbox = outbox_v1((15, 100), 1_000, 2, false);
        assert!(offer_v1(&mut outbox, (1, 0, 0), 10, 10));
        assert!(!offer_v1(&mut outbox, (1, 1, 0), 10, 10));
        assert!(!offer_v1(&mut outbox, (1, 2, 0), 10, 10));
        assert_eq!(outbox.gap_v1((1, 2)), 1);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 2, 0)), Some(0)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 0, 0)), Some(1)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 1, 0)), Some(2)))
        );
        assert_eq!(outbox.grant_v1(2), IdVerdictV1::Applied);
        assert_eq!(outbox.grant_v1(0), IdVerdictV1::Applied);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 2, 0)), Some(0)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 1, 0)), Some(2)))
        );
        assert_eq!(outbox.outcome_v1(1), IdVerdictV1::Applied);
        assert_eq!(outbox.gap_v1((1, 4)), 0);
        assert!(offer_v1(&mut outbox, (1, 3, 0), 5, 5));
        assert!(offer_v1(&mut outbox, (1, 4, 0), 5, 5));
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 4, 0)), Some(3)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 3, 0)), Some(4)))
        );
    }

    /// The FIFO hook blocks the line behind an RTS until its GRANT, when its RECORD goes next,
    /// or an outcome that drops its result; a REVOKE leaves the announced result in place, and
    /// nothing is promoted.
    #[test]
    fn the_fifo_hook_blocks_the_line_behind_an_rts() {
        let mut outbox = outbox_v1((0, 0), 1_000, 2, true);
        assert!(!offer_v1(&mut outbox, (1, 0, 0), 1, 1));
        assert!(!offer_v1(&mut outbox, (1, 1, 0), 1, 1));
        outbox.push_frame_v1(None, version_ack_v1());
        assert_eq!(outbox.gap_v1((1, 1)), 0);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 0, 0)), Some(0)))
        );
        assert_eq!(send_v1(&mut outbox), None);
        assert_eq!(outbox.grant_v1(0), IdVerdictV1::Applied);
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RECORD", Some((1, 0, 0)), Some(0)))
        );
        assert_eq!(
            send_v1(&mut outbox),
            Some(("RTS", Some((1, 1, 0)), Some(1)))
        );
        assert_eq!(send_v1(&mut outbox), None);
        assert_eq!(outbox.discard_v1(|key| key == (1, 1, 0)), 0);
        assert_eq!(send_v1(&mut outbox), None);
        assert_eq!(outbox.outcome_v1(1), IdVerdictV1::Applied);
        assert_eq!(send_v1(&mut outbox), Some(("VERSION_ACK", None, None)));
        assert_eq!(send_v1(&mut outbox), None);
    }

    /// The platform tuple names every member and is the same at every call.
    #[test]
    fn the_platform_tuple_names_every_member_and_is_stable() {
        let platform = platform_v1();
        for member in [
            "os",
            "family",
            "arch",
            "kernel",
            "libc",
            "libm",
            "cpu",
            "training_math",
        ] {
            assert!(platform.get(member).is_some(), "{member}");
        }
        assert_eq!(platform, platform_v1());
        assert!(["gnu", "musl", "msvc", "none"].contains(&platform["libc"].as_str().unwrap()));
        assert!(platform["libm"]
            .as_str()
            .unwrap()
            .ends_with(" platform-libm"));
        let cpu: Vec<&str> = platform["cpu"]
            .as_array()
            .unwrap()
            .iter()
            .map(|feature| feature.as_str().unwrap())
            .collect();
        let mut sorted = cpu.clone();
        sorted.sort_unstable();
        assert_eq!(cpu, sorted);
        assert_eq!(platform["training_math"], json!("platform-libm"));
    }

    /// A VERSION pins its command file: its JSON shape, and a read only at the pinned digest.
    #[test]
    fn a_version_pins_its_command_file_and_reads_it_only_at_that_digest() {
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("pooled-actor-version");
        let path = root.join("command.json");
        fs::write(&path, b"{}").unwrap();
        let pin = PinnedFileV1 {
            path: path.clone(),
            sha256: sha256_hex_v1(b"{}"),
        };
        let version = BatchVersionV1::new_v1(pin.clone());
        assert_eq!(
            serde_json::to_value(&version).unwrap(),
            json!({"command": {"path": path, "sha256": pin.sha256},
                "command_sha256": pin.sha256})
        );
        let error = version.read_command_v1().unwrap_err();
        assert!(error.contains("does not parse"), "{error}");
        fs::write(&path, b"{ }").unwrap();
        let error = version.read_command_v1().unwrap_err();
        assert!(error.contains("SHA differs"), "{error}");
        let relative = BatchVersionV1::new_v1(PinnedFileV1 {
            path: PathBuf::from("command.json"),
            sha256: pin.sha256.clone(),
        });
        let error = relative.read_command_v1().unwrap_err();
        assert!(error.contains("not absolute"), "{error}");
        let malformed = BatchVersionV1::new_v1(PinnedFileV1 {
            path: path.clone(),
            sha256: "ABC".into(),
        });
        let error = malformed.read_command_v1().unwrap_err();
        assert!(error.contains("not one SHA-256"), "{error}");
        let split = BatchVersionV1 {
            command_sha256: sha256_hex_v1(b"{ }"),
            ..version
        };
        let error = split.read_command_v1().unwrap_err();
        assert!(error.contains("not one SHA-256"), "{error}");
    }

    /// The actor's frames, read on a thread; `None` once its stream ends.
    fn frames_from_v1(mut reader: impl Read + Send + 'static) -> Receiver<Option<FrameHeaderV1>> {
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || loop {
            let header = read_frame_v1(&mut reader, u64::MAX)
                .ok()
                .flatten()
                .map(|frame| frame.header);
            let end = header.is_none();
            if sender.send(header).is_err() || end {
                return;
            }
        });
        receiver
    }

    /// Over a stream: HELLO_A carries the build, the platform tuple and the admission receipt;
    /// every LEASE the fences refuse is ignored; an accepted one with no VERSION is refused by
    /// its worker, once; and a GRANT for a transmission never sent closes the session.
    #[test]
    fn an_actor_admits_itself_ignores_fenced_leases_and_closes_on_an_unknown_id() {
        let (mut actor_reader, mut to_actor) = std::io::pipe().unwrap();
        let (from_actor, mut actor_writer) = std::io::pipe().unwrap();
        let actor = std::thread::spawn(move || {
            run_actor_with_hooks_v1(
                &mut actor_reader,
                &mut actor_writer,
                1,
                ActorHooksV1::default(),
            )
        });
        let frames = frames_from_v1(from_actor);
        let next = || {
            frames
                .recv_timeout(Duration::from_secs(60))
                .expect("a frame in time")
        };
        let mut send = |header: FrameHeaderV1| write_frame_v1(&mut to_actor, &header, &[]).unwrap();
        let build = own_build_v1().unwrap();
        send(FrameHeaderV1::HelloL {
            lineage: "lineage".into(),
            epoch: "epoch".into(),
            schema: FRAME_SCHEMA_V1.into(),
            accepted_build: build.clone(),
            credit_bytes: 1 << 20,
            decoded_credit_bytes: 1 << 20,
            actor_limit_bytes: 1 << 24,
        });
        let Some(FrameHeaderV1::HelloA {
            build: actor_build,
            platform,
            workers,
            admission,
        }) = next()
        else {
            panic!("the actor did not answer HELLO_A");
        };
        assert_eq!(actor_build, build);
        assert_eq!(platform, platform_v1());
        assert_eq!(workers, 1);
        assert_eq!(admission, admission_v1(&build, "lineage", "epoch"));
        let lease = |batch, slot, generation, epoch: &str| FrameHeaderV1::Lease {
            batch,
            slot,
            generation,
            binding: serde_json::to_value(LeaseBindingV1 {
                lineage: "lineage".into(),
                epoch: epoch.into(),
                command_sha256: "command".into(),
                behavior_sha256: "behavior".into(),
                lease_term_ms: 60_000,
            })
            .unwrap(),
        };
        send(lease(5, 0, 0, "another"));
        send(FrameHeaderV1::Revoke {
            batch: 5,
            slot: 1,
            generation: 0,
        });
        send(lease(5, 1, 0, "epoch"));
        send(FrameHeaderV1::Watermark {
            batch: 4,
            complete_through: 0,
            discard_buffered: true,
        });
        send(lease(4, 2, 0, "epoch"));
        send(lease(5, 3, 0, "epoch"));
        send(lease(5, 3, 0, "epoch"));
        let refused = next();
        assert!(
            matches!(
                refused,
                Some(FrameHeaderV1::Refuse {
                    batch: 5,
                    slot: 3,
                    generation: 0,
                    ..
                })
            ),
            "{refused:?}"
        );
        send(FrameHeaderV1::Grant {
            batch: 5,
            slot: 3,
            generation: 0,
            transmission: 0,
        });
        let ended = actor.join().unwrap();
        assert!(
            ended
                .as_ref()
                .is_err_and(|error| error.contains("never sent")),
            "{ended:?}"
        );
        assert_eq!(next(), None, "nothing else was sent");
    }
}
