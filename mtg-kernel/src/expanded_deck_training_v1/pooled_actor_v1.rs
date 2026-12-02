//! Pooled collection (E3, design v5 §4, §6, §8.2; M1b design revision 3 §1 to §3): the actor.
//!
//! The actor is the learner's own executable in actor mode (`--pooled-actor-v1 WORKERS`); in M1b
//! it lives for one learner session. On its stream it answers HELLO_L with HELLO_A (its build,
//! its platform tuple and its admission receipt), then per batch:
//! - **VERSION** carries a pinned reference to the batch's collect command. The actor reads the
//!   file, checks its SHA-256, rebuilds the batch's collection setup from it exactly as
//!   `collect_parallel_v1` does, and answers VERSION_ACK with the state digest it computed,
//!   which the learner compares with its own.
//! - **LEASE** binds a slot to that command. It is accepted only past the actor's fences: the
//!   session epoch, a batch above the WATERMARK fence, a key never revoked, and a generation
//!   above any earlier one for its slot. A worker plays it through the in-process worker body
//!   (`play_slot_v1`, then `seal_slot_record_v1`), so its sealed bytes are the bytes the
//!   learner's own worker would publish, and queues the result only if, under the same lock,
//!   its key is still accepted.
//! - **Results** go out through the send queue: RECORD when the body's wire and decoded lengths
//!   both fit the session's credits, otherwise RTS and the body after GRANT; FAIL for a slot's
//!   ordinary fatal outcome; REFUSE for a lease the actor cannot serve. GAP promotes the gap
//!   slot's frames (§8.2).
//! - **Retention.** Every record stays in the actor's buffer until its ACK (committed or
//!   identical) or RELEASE (freed without commit), and its credit returns then. A REVOKE or
//!   WATERMARK returns credit only for a record it discards before transmission: a transmitted
//!   copy may still hold the receiver's memory. There is no resend within a session.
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

/// The session's two credits from HELLO_L (M1b design revision 3 §2, §3): wire bytes and decoded
/// bytes. A body is in-credit only if both of its lengths fit what remains. Its charge is held
/// under its key and returned exactly once.
#[derive(Debug)]
struct SessionCreditV1 {
    /// Wire bytes not charged.
    wire_remaining: u64,
    /// Decoded bytes not charged.
    decoded_remaining: u64,
    /// Every charge held, as (wire, decoded) bytes, by key.
    held: BTreeMap<LeaseKeyV1, (u64, u64)>,
}

impl SessionCreditV1 {
    /// Credits of `wire` and `decoded` bytes, nothing charged.
    fn new_v1(wire: u64, decoded: u64) -> Self {
        Self {
            wire_remaining: wire,
            decoded_remaining: decoded,
            held: BTreeMap::new(),
        }
    }

    /// Charges `key` with a body's wire and decoded lengths, if both fit and the key holds no
    /// charge. Returns whether it did.
    fn try_charge_v1(&mut self, key: LeaseKeyV1, wire: u64, decoded: u64) -> bool {
        if wire > self.wire_remaining
            || decoded > self.decoded_remaining
            || self.held.contains_key(&key)
        {
            return false;
        }
        self.wire_remaining -= wire;
        self.decoded_remaining -= decoded;
        self.held.insert(key, (wire, decoded));
        true
    }

    /// Returns `key`'s charge, if it holds one; a second call returns nothing.
    fn release_v1(&mut self, key: LeaseKeyV1) -> Option<(u64, u64)> {
        let (wire, decoded) = self.held.remove(&key)?;
        self.wire_remaining += wire;
        self.decoded_remaining += decoded;
        Some((wire, decoded))
    }

    /// The wire and decoded bytes not charged.
    fn remaining_v1(&self) -> (u64, u64) {
        (self.wire_remaining, self.decoded_remaining)
    }
}

/// Where a retained record stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RecordStageV1 {
    /// In-credit and charged: its body is queued, not yet transmitted.
    Queued,
    /// Over a credit: its RTS is queued or sent, and its body waits for GRANT.
    AwaitingGrant,
    /// Granted: its body is permitted and holds no credit, not yet transmitted.
    Granted,
    /// Transmitted: retained, with any charge, until its ACK or RELEASE.
    Transmitted,
}

/// A played record, retained from its creation until its ACK or RELEASE.
struct RecordEntryV1 {
    /// The record's identity, which its RTS and RECORD carry.
    identity: RecordIdentityV1,
    /// The slot's ledger entries, which its RECORD carries.
    ledger: Vec<Value>,
    /// The sealed bytes; sending encodes a copy.
    body: Arc<Vec<u8>>,
    /// Where the record stands.
    stage: RecordStageV1,
}

/// What a queued item sends.
enum OutboundKindV1 {
    /// A control frame, encoded when queued: VERSION_ACK, FAIL or REFUSE.
    Encoded(Vec<u8>),
    /// The RTS of the record under the item's key, encoded when sent.
    Rts,
    /// The body of the record under the item's key, encoded when sent.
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
/// the FIFO hook, every item shares one queue in arrival order and nothing is promoted. Items are
/// removed by key when a REVOKE, WATERMARK, ACK or RELEASE discards them.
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

    /// Removes every queued item whose key `selected` picks.
    fn discard_v1(&mut self, selected: impl Fn(LeaseKeyV1) -> bool) {
        for class in &mut self.classes {
            class.retain(|item| !item.key.is_some_and(&selected));
        }
    }
}

/// A frame the sender writes: taken from the outbox under the lock and encoded outside it.
enum SendV1 {
    /// A control frame, encoded when it was queued.
    Encoded(Vec<u8>),
    /// A header to encode with a record's retained body, or with no body.
    Frame(Box<FrameHeaderV1>, Option<Arc<Vec<u8>>>),
}

impl SendV1 {
    /// The frame's bytes. A body is encoded as a copy; its record keeps the original.
    fn encode_v1(self) -> Result<Vec<u8>, String> {
        let encoded = match self {
            Self::Encoded(bytes) => return Ok(bytes),
            Self::Frame(header, Some(body)) => encode_frame_v1(&header, &body),
            Self::Frame(header, None) => encode_frame_v1(&header, &[]),
        };
        encoded.map_err(|e| e.to_string())
    }
}

/// Everything the actor owes the learner (M1b design revision 3 §3): the played records,
/// retained until their ACK or RELEASE, the credit they hold, and the send queue. It plays and
/// writes nothing itself, so its accounting is tested without either.
struct OutboxV1 {
    /// The session's credits.
    credit: SessionCreditV1,
    /// Every record created and not yet acknowledged or released, by key.
    records: BTreeMap<LeaseKeyV1, RecordEntryV1>,
    /// What waits to be sent.
    queue: ActorQueueV1,
    /// The slot the last GAP named.
    gap: Option<(u64, u64)>,
    /// With the FIFO hook: the record whose RTS was sent last, whose GRANT the line waits for.
    blocked_on: Option<LeaseKeyV1>,
}

impl OutboxV1 {
    /// An empty outbox with the session's credits; `fifo` is the FIFO hook.
    fn new_v1(credit: SessionCreditV1, fifo: bool) -> Self {
        Self {
            credit,
            records: BTreeMap::new(),
            queue: ActorQueueV1::new_v1(fifo),
            gap: None,
            blocked_on: None,
        }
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

    /// Retains a played record and queues it. When its wire and decoded lengths both fit the
    /// remaining credits, they are charged now and its body is queued; otherwise its RTS is,
    /// and the body waits for GRANT. Returns whether it was in credit.
    fn offer_record_v1(
        &mut self,
        identity: RecordIdentityV1,
        ledger: Vec<Value>,
        body: Arc<Vec<u8>>,
    ) -> Result<bool, String> {
        let key = (identity.batch, identity.slot, identity.generation);
        if self.records.contains_key(&key) {
            return Err(format!(
                "a second record for batch {} slot {} generation {}",
                key.0, key.1, key.2
            ));
        }
        let in_credit =
            self.credit.try_charge_v1(key, identity.wire_length, identity.decoded_length);
        let (stage, class, kind) = if in_credit {
            (RecordStageV1::Queued, SendClassV1::Body, OutboundKindV1::Body)
        } else {
            (RecordStageV1::AwaitingGrant, SendClassV1::Rts, OutboundKindV1::Rts)
        };
        self.records.insert(
            key,
            RecordEntryV1 {
                identity,
                ledger,
                body,
                stage,
            },
        );
        let class = self.class_v1(class, key);
        self.queue.push_v1(
            class,
            OutboundV1 {
                key: Some(key),
                kind,
            },
        );
        Ok(in_credit)
    }

    /// GRANT: an awaiting record's body is now permitted, and holds no credit. It is queued as
    /// a body, except with the FIFO hook, whose line, blocked on this record, sends it next.
    /// Returns whether the GRANT applied; a duplicate or late one does nothing.
    fn grant_v1(&mut self, key: LeaseKeyV1) -> bool {
        let Some(entry) = self.records.get_mut(&key) else {
            return false;
        };
        if entry.stage != RecordStageV1::AwaitingGrant {
            return false;
        }
        entry.stage = RecordStageV1::Granted;
        if !self.queue.fifo {
            let class = self.class_v1(SendClassV1::Body, key);
            self.queue.push_v1(
                class,
                OutboundV1 {
                    key: Some(key),
                    kind: OutboundKindV1::Body,
                },
            );
        }
        true
    }

    /// ACK or RELEASE: the record is dropped whatever its stage, with any queued item of its
    /// key, and its charge, if it holds one, is returned (exactly once).
    fn settle_v1(&mut self, key: LeaseKeyV1) -> Option<(u64, u64)> {
        self.records.remove(&key);
        self.queue.discard_v1(|queued| queued == key);
        self.credit.release_v1(key)
    }

    /// REVOKE or WATERMARK: every untransmitted record and queued item whose key `selected`
    /// picks is dropped, and the dropped records' charges are returned. A transmitted record
    /// stays, holding its charge, until its ACK or RELEASE. Returns how many records were
    /// dropped.
    fn discard_v1(&mut self, selected: impl Fn(LeaseKeyV1) -> bool) -> usize {
        let dropped: Vec<LeaseKeyV1> = self
            .records
            .iter()
            .filter(|(key, entry)| selected(**key) && entry.stage != RecordStageV1::Transmitted)
            .map(|(key, _)| *key)
            .collect();
        for key in &dropped {
            self.records.remove(key);
            self.credit.release_v1(*key);
        }
        self.queue.discard_v1(&selected);
        dropped.len()
    }

    /// GAP: the slot's queued bodies and RTSs move to the gap class, and its later ones go
    /// there. Returns how many moved.
    fn gap_v1(&mut self, slot: (u64, u64)) -> usize {
        self.gap = Some(slot);
        self.queue.promote_v1(slot)
    }

    /// The next frame to write, in send order; a body is marked transmitted as it is taken.
    /// Items whose record was discarded, settled or already transmitted are skipped. With the
    /// FIFO hook, after an RTS nothing is taken until that record's GRANT arrives, when its body
    /// goes next, or until the record is gone.
    fn next_v1(&mut self) -> Option<SendV1> {
        if let Some(key) = self.blocked_on {
            match self.records.get(&key).map(|entry| entry.stage) {
                Some(RecordStageV1::AwaitingGrant) => return None,
                Some(RecordStageV1::Granted) => {
                    self.blocked_on = None;
                    return self.transmit_v1(key);
                }
                _ => self.blocked_on = None,
            }
        }
        while let Some(OutboundV1 { key, kind }) = self.queue.pop_v1() {
            let stage = key
                .and_then(|key| self.records.get(&key))
                .map(|entry| entry.stage);
            match (kind, key, stage) {
                (OutboundKindV1::Encoded(bytes), _, _) => return Some(SendV1::Encoded(bytes)),
                (OutboundKindV1::Rts, Some(key), Some(RecordStageV1::AwaitingGrant)) => {
                    if self.queue.fifo {
                        self.blocked_on = Some(key);
                    }
                    if let Some(entry) = self.records.get(&key) {
                        let header = FrameHeaderV1::Rts {
                            identity: entry.identity.clone(),
                        };
                        return Some(SendV1::Frame(Box::new(header), None));
                    }
                }
                (
                    OutboundKindV1::Rts | OutboundKindV1::Body,
                    Some(key),
                    Some(RecordStageV1::Queued | RecordStageV1::Granted),
                ) => {
                    if let Some(send) = self.transmit_v1(key) {
                        return Some(send);
                    }
                }
                // A discarded or settled record, one already transmitted, or a body that still
                // waits for its GRANT.
                _ => {}
            }
        }
        None
    }

    /// Takes a record's body for sending: its RECORD header and its retained bytes. The record
    /// counts as transmitted from now on.
    fn transmit_v1(&mut self, key: LeaseKeyV1) -> Option<SendV1> {
        let entry = self.records.get_mut(&key)?;
        entry.stage = RecordStageV1::Transmitted;
        let header = FrameHeaderV1::Record {
            identity: entry.identity.clone(),
            ledger: entry.ledger.clone(),
        };
        Some(SendV1::Frame(Box::new(header), Some(Arc::clone(&entry.body))))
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
    /// The retained records, their credit and the send queue.
    outbox: OutboxV1,
    /// The current batch's setup, by its command digest.
    setups: BTreeMap<String, Arc<BatchSetupV1>>,
    /// Set once the actor stops: BYE, the end of the stream, or a failure.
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
    /// RTS nothing more is sent until that record's GRANT arrives (its body goes next), the
    /// record is revoked or fenced, or the actor stops (a P7 negative control).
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
                .wait_timeout(held, std::time::Duration::from_millis(20))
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

    /// Retains and queues a played record if, under the fences' lock, its key is still
    /// accepted; otherwise the record is discarded and nothing is queued.
    fn offer_record_v1(
        &self,
        identity: RecordIdentityV1,
        ledger: Vec<Value>,
        body: Arc<Vec<u8>>,
    ) -> Result<(), String> {
        let key = (identity.batch, identity.slot, identity.generation);
        let mut state = lock_v1(self);
        if state.stopping || !state.fences.live_v1(key) {
            return Ok(());
        }
        state.outbox.offer_record_v1(identity, ledger, body)?;
        self.frames_ready.notify_all();
        Ok(())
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
                hooks.fifo_send_queue,
            ),
            setups: BTreeMap::new(),
            stopping: false,
            failure: None,
        }),
        leases_ready: Condvar::new(),
        frames_ready: Condvar::new(),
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

/// Reads the learner's frames until BYE or the end of the stream.
fn read_loop_v1(shared: &SharedV1, reader: &mut impl Read, workers: usize) -> Result<(), String> {
    loop {
        let Some(frame) =
            read_frame_v1(reader, CONTROL_BODY_LIMIT_V1).map_err(|e| e.to_string())?
        else {
            return Ok(());
        };
        match frame.header {
            FrameHeaderV1::Version {
                behavior_sha256,
                checkpoint,
            } => {
                let version: BatchVersionV1 = serde_json::from_value(checkpoint).map_err(err)?;
                let known = lock_v1(shared)
                    .setups
                    .get(&version.command_sha256)
                    .cloned();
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
            FrameHeaderV1::Grant {
                batch,
                slot,
                generation,
            } => {
                if lock_v1(shared).outbox.grant_v1((batch, slot, generation)) {
                    shared.frames_ready.notify_all();
                }
            }
            FrameHeaderV1::Ack {
                batch,
                slot,
                generation,
            }
            | FrameHeaderV1::Release {
                batch,
                slot,
                generation,
            } => {
                lock_v1(shared).outbox.settle_v1((batch, slot, generation));
                shared.frames_ready.notify_all();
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
                shared.frames_ready.notify_all();
            }
            FrameHeaderV1::Gap { batch, slot } => {
                lock_v1(shared).outbox.gap_v1((batch, slot));
                shared.frames_ready.notify_all();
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
                    state
                        .outbox
                        .discard_v1(|queued| fences.fenced_v1(queued.0));
                    shared.frames_ready.notify_all();
                }
            }
            FrameHeaderV1::Bye {} => return Ok(()),
            other => return Err(format!("an actor does not accept {}", other.kind_v1())),
        }
    }
}

/// Writes frames in send order until the actor stops or the stream fails. Frames still queued
/// when the actor stops are not sent.
fn send_loop_v1(shared: &SharedV1, writer: &mut impl Write) {
    loop {
        let next = {
            let mut state = lock_v1(shared);
            loop {
                if state.stopping {
                    break None;
                }
                if let Some(send) = state.outbox.next_v1() {
                    break Some(send);
                }
                state = shared
                    .frames_ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(send) = next else {
            let _ = writer.flush();
            return;
        };
        let written = send.encode_v1().and_then(|bytes| {
            writer
                .write_all(&bytes)
                .and_then(|()| writer.flush())
                .map_err(|error| format!("the stream closed: {error}"))
        });
        if let Err(error) = written {
            shared.stop_v1(Some(format!("e3 actor: {error}")));
            return;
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
    if lease.binding.lineage != session.lineage
        || lease.binding.behavior_sha256 != setup.state_hash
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
            let decoded_length = trajectory_container_v1::record_length_v1(&bytes, u64::MAX)?;
            let identity = RecordIdentityV1 {
                lineage: session.lineage.clone(),
                epoch: session.epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                attempt: u32::try_from(entries.len()).map_err(err)?,
                behavior_sha256: setup.state_hash.clone(),
                schema: setup.schema.clone(),
                payload_sha256: sha256_hex_v1(&bytes),
                ledger_sha256: ledger_sha256_v1(&entries)?,
                actor_build: session.build.clone(),
                payload_kind: PayloadKindV1::SealedJson,
                wire_length: bytes.len() as u64,
                decoded_length,
            };
            shared.offer_record_v1(identity, ledger_values_v1(&entries)?, bytes)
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

/// Unit tests for the actor's fences, credit, retention and send order, its platform tuple and
/// VERSION pin, and its HELLO and fences over a stream; none plays a game.
#[cfg(test)]
mod tests {
    use super::super::pooled_frames_v1::write_frame_v1;
    use super::*;
    use std::io::Cursor;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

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

    /// Offers a record for `key` of `wire` body bytes and `decoded` decoded bytes; returns
    /// whether it was in credit.
    fn offer_v1(outbox: &mut OutboxV1, key: LeaseKeyV1, wire: usize, decoded: u64) -> bool {
        let body = vec![7u8; wire];
        outbox
            .offer_record_v1(identity_v1(key, &body, decoded), Vec::new(), Arc::new(body))
            .unwrap()
    }

    /// The kind and lease key of the next frame the outbox gives the sender, if any.
    fn next_v1(outbox: &mut OutboxV1) -> Option<(&'static str, Option<LeaseKeyV1>)> {
        let bytes = outbox.next_v1()?.encode_v1().unwrap();
        let header = read_frame_v1(&mut Cursor::new(bytes), u64::MAX)
            .unwrap()
            .unwrap()
            .header;
        let key = match &header {
            FrameHeaderV1::Record { identity, .. } | FrameHeaderV1::Rts { identity } => {
                Some((identity.batch, identity.slot, identity.generation))
            }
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
            } => Some((*batch, *slot, *generation)),
            _ => None,
        };
        Some((header.kind_v1(), key))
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
        assert!(fences.accept_lease_v1((1, 0, 0), "epoch").is_err(), "a duplicate");
        assert!(fences.accept_lease_v1((1, 1, 0), "epoch").is_ok(), "another slot");
        assert!(fences.accept_lease_v1((1, 0, 2), "epoch").is_ok());
        assert!(fences.accept_lease_v1((1, 0, 1), "epoch").is_err(), "an older generation");
        fences.revoke_v1((1, 0, 3));
        assert!(!fences.live_v1((1, 0, 3)));
        assert!(fences.accept_lease_v1((1, 0, 3), "epoch").is_err(), "revoked first");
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
        assert!(!fences.live_v1((2, 0, 0)), "a lower WATERMARK never lowers the fence");
        assert!(fences.leased.keys().all(|&(batch, _)| batch > 2));
    }

    /// A body is in credit only if both of its lengths fit, and its charge returns once.
    #[test]
    fn a_body_is_in_credit_only_if_both_lengths_fit_and_its_charge_returns_once() {
        let mut credit = SessionCreditV1::new_v1(10, 100);
        assert!(!credit.try_charge_v1((1, 0, 0), 11, 1), "over the wire credit");
        assert!(!credit.try_charge_v1((1, 0, 0), 1, 101), "over the decoded credit");
        assert!(credit.try_charge_v1((1, 0, 0), 6, 60));
        assert!(!credit.try_charge_v1((1, 0, 0), 1, 1), "one charge per key");
        assert!(!credit.try_charge_v1((1, 1, 0), 4, 41));
        assert!(credit.try_charge_v1((1, 1, 0), 4, 40));
        assert_eq!(credit.remaining_v1(), (0, 0));
        assert_eq!(credit.release_v1((1, 0, 0)), Some((6, 60)));
        assert_eq!(credit.release_v1((1, 0, 0)), None);
        assert_eq!(credit.remaining_v1(), (6, 60));
    }

    /// An in-credit body is charged at the decision and keeps its charge once transmitted, even
    /// past a REVOKE, until its ACK returns it, once.
    #[test]
    fn an_in_credit_body_keeps_its_credit_until_its_ack_even_past_a_revoke() {
        let mut outbox = OutboxV1::new_v1(SessionCreditV1::new_v1(100, 1_000), false);
        let key = (1, 0, 0);
        assert!(offer_v1(&mut outbox, key, 10, 400));
        assert_eq!(outbox.credit.remaining_v1(), (90, 600));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some(key))));
        assert_eq!(next_v1(&mut outbox), None);
        assert_eq!(outbox.discard_v1(|queued| queued == key), 0);
        assert_eq!(outbox.credit.remaining_v1(), (90, 600));
        assert!(outbox.records.contains_key(&key), "retained until its ACK");
        assert_eq!(outbox.settle_v1(key), Some((10, 400)));
        assert_eq!(outbox.settle_v1(key), None);
        assert_eq!(outbox.credit.remaining_v1(), (100, 1_000));
        assert!(outbox.records.is_empty());
    }

    /// A body over either credit goes as an RTS, then once after its GRANT, holding no credit.
    #[test]
    fn a_body_over_either_credit_is_sent_once_after_its_grant_and_holds_no_credit() {
        let mut outbox = OutboxV1::new_v1(SessionCreditV1::new_v1(100, 50), false);
        let (decoded_over, wire_over) = ((1, 0, 0), (1, 1, 0));
        assert!(!offer_v1(&mut outbox, decoded_over, 10, 60));
        assert!(!offer_v1(&mut outbox, wire_over, 101, 10));
        assert_eq!(outbox.credit.remaining_v1(), (100, 50));
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some(decoded_over))));
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some(wire_over))));
        assert_eq!(next_v1(&mut outbox), None);
        assert!(outbox.grant_v1(decoded_over));
        assert!(!outbox.grant_v1(decoded_over), "a duplicate GRANT does nothing");
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some(decoded_over))));
        assert!(!outbox.grant_v1(decoded_over), "nor does a late one");
        assert_eq!(next_v1(&mut outbox), None, "a body is never sent twice");
        assert_eq!(outbox.credit.remaining_v1(), (100, 50));
        assert_eq!(outbox.settle_v1(decoded_over), None, "RELEASE: nothing was charged");
        assert!(!outbox.records.contains_key(&decoded_over));
        assert!(outbox.records.contains_key(&wire_over));
    }

    /// REVOKE and WATERMARK drop only untransmitted items, returning their credit at once.
    #[test]
    fn a_revoke_or_watermark_drops_only_untransmitted_items_and_returns_their_credit() {
        let mut outbox = OutboxV1::new_v1(SessionCreditV1::new_v1(100, 100), false);
        assert!(offer_v1(&mut outbox, (1, 0, 0), 10, 10));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 0, 0)))));
        assert!(offer_v1(&mut outbox, (1, 1, 0), 20, 20));
        assert!(!offer_v1(&mut outbox, (1, 2, 0), 200, 20));
        assert!(offer_v1(&mut outbox, (2, 0, 0), 30, 30));
        outbox.push_frame_v1(Some((1, 3, 0)), fail_v1((1, 3, 0)));
        outbox.push_frame_v1(None, version_ack_v1());
        assert_eq!(outbox.credit.remaining_v1(), (40, 40));
        // REVOKE of a queued body: dropped, and its credit back at once.
        assert_eq!(outbox.discard_v1(|queued| queued == (1, 1, 0)), 1);
        assert_eq!(outbox.credit.remaining_v1(), (60, 60));
        // WATERMARK 1: batch 1's RTS and FAIL go; its transmitted record stays.
        assert_eq!(outbox.discard_v1(|queued| queued.0 <= 1), 1);
        assert_eq!(outbox.credit.remaining_v1(), (60, 60));
        assert!(outbox.records.contains_key(&(1, 0, 0)));
        assert_eq!(next_v1(&mut outbox), Some(("VERSION_ACK", None)));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((2, 0, 0)))));
        assert_eq!(next_v1(&mut outbox), None);
        assert_eq!(outbox.settle_v1((1, 0, 0)), Some((10, 10)));
        assert_eq!(outbox.settle_v1((2, 0, 0)), Some((30, 30)));
        assert_eq!(outbox.credit.remaining_v1(), (100, 100));
    }

    /// GAP sends its slot's RTS and body ahead of ordinary bodies and RTSs, including a body
    /// granted after an ordinary one and a record offered after the GAP.
    #[test]
    fn gap_sends_its_slot_ahead_of_ordinary_bodies_and_rts() {
        let mut outbox = OutboxV1::new_v1(SessionCreditV1::new_v1(15, 100), false);
        assert!(offer_v1(&mut outbox, (1, 0, 0), 10, 10));
        assert!(!offer_v1(&mut outbox, (1, 1, 0), 10, 10));
        assert!(!offer_v1(&mut outbox, (1, 2, 0), 10, 10));
        assert_eq!(outbox.gap_v1((1, 2)), 1);
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some((1, 2, 0)))));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 0, 0)))));
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some((1, 1, 0)))));
        assert!(outbox.grant_v1((1, 1, 0)));
        assert!(outbox.grant_v1((1, 2, 0)));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 2, 0)))));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 1, 0)))));
        assert_eq!(outbox.settle_v1((1, 0, 0)), Some((10, 10)));
        assert_eq!(outbox.gap_v1((1, 4)), 0);
        assert!(offer_v1(&mut outbox, (1, 3, 0), 5, 5));
        assert!(offer_v1(&mut outbox, (1, 4, 0), 5, 5));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 4, 0)))));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 3, 0)))));
    }

    /// The FIFO hook blocks the line behind an RTS until its GRANT (its body goes next) or its
    /// discard, with control frames waiting behind it, and promotes nothing.
    #[test]
    fn the_fifo_hook_blocks_the_line_behind_an_rts_until_its_grant_or_its_discard() {
        let mut outbox = OutboxV1::new_v1(SessionCreditV1::new_v1(0, 0), true);
        assert!(!offer_v1(&mut outbox, (1, 0, 0), 1, 1));
        assert!(!offer_v1(&mut outbox, (1, 1, 0), 1, 1));
        outbox.push_frame_v1(None, version_ack_v1());
        assert_eq!(outbox.gap_v1((1, 1)), 0);
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some((1, 0, 0)))));
        assert_eq!(next_v1(&mut outbox), None);
        assert!(outbox.grant_v1((1, 0, 0)));
        assert_eq!(next_v1(&mut outbox), Some(("RECORD", Some((1, 0, 0)))));
        assert_eq!(next_v1(&mut outbox), Some(("RTS", Some((1, 1, 0)))));
        assert_eq!(next_v1(&mut outbox), None);
        assert_eq!(outbox.discard_v1(|queued| queued == (1, 1, 0)), 1);
        assert_eq!(next_v1(&mut outbox), Some(("VERSION_ACK", None)));
        assert_eq!(next_v1(&mut outbox), None);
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
        assert!(platform["libm"].as_str().unwrap().ends_with(" platform-libm"));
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
    /// its worker, once; BYE ends the actor.
    #[test]
    fn an_actor_admits_itself_and_ignores_every_lease_its_fences_refuse() {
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
        send(FrameHeaderV1::Bye {});
        assert_eq!(actor.join().unwrap(), Ok(()));
        assert_eq!(next(), None, "nothing else was sent");
    }
}
