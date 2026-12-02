//! Pooled collection (E3, design v5 §4, §6, §8.2): the actor.
//!
//! The actor is the identical executable in actor mode (`--pooled-actor-v1`); in M1b it lives
//! for one learner session. On its stream it answers HELLO_L with HELLO_A, then per batch:
//! - **VERSION** names the batch's collect command. The actor rebuilds the batch's collection
//!   setup from it exactly as `collect_parallel_v1` does and answers VERSION_ACK with the state
//!   digest it computed, which the learner compares with its own.
//! - **LEASE** binds a slot to that command. A worker plays it through the in-process worker
//!   body (`play_slot_v1`, then `seal_slot_record_v1`), so its sealed bytes are the bytes the
//!   learner's own worker would publish.
//! - **Results** go out through the send queue: RECORD when the body fits the wire credit,
//!   otherwise RTS and the body after GRANT; FAIL for a slot's ordinary fatal outcome; REFUSE
//!   for a lease the actor cannot serve. GAP promotes the gap slot's frames (§8.2).
//!
//! Everything the actor writes to stdout is a frame; its diagnostics go to stderr.

// The bin's actor mode and the receiver's tests (M1b) are the callers.
#![allow(dead_code)]

use super::phase1_parallel_collection::{
    collection_setup_v1, play_slot_v1, seal_slot_record_v1, CollectorV1, SealedSlotRecordV1,
    SlotPlayV1,
};
use super::pooled_frames_v1::{
    encode_frame_v1, read_frame_v1, sha256_hex_v1, FrameHeaderV1, PayloadKindV1, RecordIdentityV1,
    SendClassV1, SendQueueV1, WireCreditV1, FRAME_SCHEMA_V1,
};
use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

/// The process option that runs the executable as an actor on stdin and stdout.
pub(crate) const ACTOR_FLAG_V1: &str = "--pooled-actor-v1";

/// The largest control frame body an actor reads (no M1b control frame has a body).
const CONTROL_BODY_LIMIT_V1: u64 = 0;

/// The digest that admits an actor (§9): SHA-256 of the running executable.
pub(crate) fn own_build_v1() -> Result<String, String> {
    static BUILD: OnceLock<Result<String, String>> = OnceLock::new();
    BUILD
        .get_or_init(|| {
            let exe = std::env::current_exe().map_err(err)?;
            let bytes = fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
            Ok(sha256_hex_v1(&bytes))
        })
        .clone()
}

/// The platform tuple an actor reports in HELLO_A.
pub(crate) fn platform_v1() -> Value {
    json!({"os": std::env::consts::OS, "arch": std::env::consts::ARCH,
        "family": std::env::consts::FAMILY})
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

/// What a VERSION frame carries in its `checkpoint` member: the batch's collect command and
/// the digest every LEASE of the batch binds.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BatchVersionV1 {
    pub(crate) command: ExpandedTrainingCommandV1,
    pub(crate) command_sha256: String,
}

impl BatchVersionV1 {
    pub(crate) fn new_v1(command: ExpandedTrainingCommandV1) -> Result<Self, String> {
        let command_sha256 = sha256_hex_v1(&serde_json::to_vec(&command).map_err(err)?);
        Ok(Self {
            command,
            command_sha256,
        })
    }
}

/// What a LEASE frame carries in its `binding` member (§7.2 item 2).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct LeaseBindingV1 {
    pub(crate) lineage: String,
    pub(crate) epoch: String,
    pub(crate) command_sha256: String,
    pub(crate) behavior_sha256: String,
}

/// One batch's setup on the actor, built from its collect command.
struct BatchSetupV1 {
    command_sha256: String,
    source: ExpandedModelSourceV1,
    episodes: Vec<ExpandedEpisodeV1>,
    max_non_natural_episode_fraction: f32,
    trajectory_format: TrajectoryRecordFormatV1,
    record_envelope: RecordEnvelopeV1,
    learner: ExpandedSeatBehaviorV1,
    state_hash: String,
    schema: String,
    /// One collector per actor worker, taken by each worker on its first lease of the batch.
    collectors: Mutex<Vec<CollectorV1>>,
}

fn batch_setup_v1(version: BatchVersionV1, workers: usize) -> Result<BatchSetupV1, String> {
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
    } = version.command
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
        command_sha256: version.command_sha256,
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

#[derive(Clone, Debug)]
struct ActorLeaseV1 {
    batch: u64,
    slot: u64,
    generation: u64,
    binding: LeaseBindingV1,
}

impl ActorLeaseV1 {
    fn key_v1(&self) -> (u64, u64, u64) {
        (self.batch, self.slot, self.generation)
    }
}

/// A record waiting for its GRANT, or sent and waiting for its ACK.
struct HeldRecordV1 {
    identity: RecordIdentityV1,
    ledger: Vec<Value>,
    bytes: Arc<Vec<u8>>,
}

struct ActorStateV1 {
    leases: VecDeque<ActorLeaseV1>,
    revoked: BTreeSet<(u64, u64, u64)>,
    setups: BTreeMap<String, Arc<BatchSetupV1>>,
    queue: SendQueueV1,
    credit: WireCreditV1,
    awaiting_grant: BTreeMap<(u64, u64, u64), HeldRecordV1>,
    gap: Option<(u64, u64)>,
    stopping: bool,
    failure: Option<String>,
}

struct SharedV1 {
    state: Mutex<ActorStateV1>,
    leases_ready: Condvar,
    frames_ready: Condvar,
    hooks: ActorHooksV1,
}

/// Test hooks for the fault cases (E3 design v5 §7.8, §8.3); all off by default.
#[derive(Clone, Default)]
pub(crate) struct ActorHooksV1 {
    /// Slots whose results wait until they are removed from the set ("the peer withholds slot
    /// 0", P7), with the condition variable a test notifies when it changes the set.
    pub(crate) held_slots: Arc<(Mutex<BTreeSet<u64>>, Condvar)>,
    /// One FIFO across the send classes, with no promotion (a P7 negative control).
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

fn lock(shared: &SharedV1) -> std::sync::MutexGuard<'_, ActorStateV1> {
    shared.state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl SharedV1 {
    /// Encodes and queues a frame; a slot's frame goes in the gap class while it is the gap.
    fn send_v1(
        &self,
        class: SendClassV1,
        slot: Option<(u64, u64)>,
        header: &FrameHeaderV1,
        body: &[u8],
    ) -> Result<(), String> {
        let bytes = encode_frame_v1(header, body).map_err(|e| e.to_string())?;
        let mut state = lock(self);
        let class = match (class, slot) {
            (SendClassV1::Body | SendClassV1::Rts, Some(key)) if state.gap == Some(key) => {
                SendClassV1::Gap
            }
            _ => class,
        };
        state.queue.push_v1(class, slot, bytes);
        self.frames_ready.notify_all();
        Ok(())
    }

    fn stop_v1(&self, failure: Option<String>) {
        let mut state = lock(self);
        state.stopping = true;
        if state.failure.is_none() {
            state.failure = failure;
        }
        self.leases_ready.notify_all();
        self.frames_ready.notify_all();
    }

    /// A played slot's sealed record: RECORD within the credit, otherwise RTS (§8.1).
    fn offer_record_v1(&self, held: HeldRecordV1) -> Result<(), String> {
        let identity = &held.identity;
        let key = (identity.batch, identity.slot, identity.generation);
        let slot = Some((identity.batch, identity.slot));
        let fits = lock(self)
            .credit
            .try_reserve_v1(key, held.bytes.len() as u64);
        if fits {
            let header = FrameHeaderV1::Record {
                identity: held.identity.clone(),
                ledger: held.ledger.clone(),
            };
            self.send_v1(SendClassV1::Body, slot, &header, &held.bytes)
        } else {
            let header = FrameHeaderV1::Rts {
                identity: held.identity.clone(),
            };
            lock(self).awaiting_grant.insert(key, held);
            self.send_v1(SendClassV1::Rts, slot, &header, &[])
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
    ensure((1..=64).contains(&workers), "an actor runs 1 to 64 workers")?;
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
    } = hello.header
    else {
        return Err("the learner's first frame is not HELLO_L".into());
    };
    ensure(schema == FRAME_SCHEMA_V1, "unknown frame schema")?;
    let answer = FrameHeaderV1::HelloA {
        build: build.clone(),
        platform: platform_v1(),
        workers: workers as u64,
        admission: json!({"lineage": lineage, "epoch": epoch, "admitted": accepted_build == build}),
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
            revoked: BTreeSet::new(),
            setups: BTreeMap::new(),
            queue: if hooks.fifo_send_queue {
                SendQueueV1::fifo_for_test_v1()
            } else {
                SendQueueV1::new_v1()
            },
            credit: WireCreditV1::new_v1(credit_bytes),
            awaiting_grant: BTreeMap::new(),
            gap: None,
            stopping: false,
            failure: None,
        }),
        leases_ready: Condvar::new(),
        frames_ready: Condvar::new(),
        hooks,
    };
    let session = (lineage, epoch, build);
    std::thread::scope(|scope| {
        let shared = &shared;
        let session = &session;
        scope.spawn(move || send_loop_v1(shared, writer));
        for worker in 0..workers {
            std::thread::Builder::new()
                .name(format!("e3-actor-{worker}"))
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || worker_loop_v1(shared, session))
                .map_err(err)?;
        }
        let read = read_loop_v1(shared, reader, workers);
        shared.stop_v1(read.as_ref().err().cloned());
        Ok::<(), String>(())
    })?;
    let failure = lock(&shared).failure.take();
    match failure {
        Some(failure) => Err(failure),
        None => Ok(()),
    }
}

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
                let command_sha256 =
                    sha256_hex_v1(&serde_json::to_vec(&version.command).map_err(err)?);
                ensure(
                    command_sha256 == version.command_sha256,
                    "a VERSION whose command does not match its digest",
                )?;
                let known = lock(shared).setups.get(&command_sha256).cloned();
                let setup = match known {
                    Some(setup) => setup,
                    None => {
                        let setup = Arc::new(batch_setup_v1(version, workers)?);
                        let mut state = lock(shared);
                        // A new batch replaces the older ones (L0: one open batch).
                        state.setups.clear();
                        state.setups.insert(command_sha256, Arc::clone(&setup));
                        setup
                    }
                };
                if setup.state_hash != behavior_sha256 {
                    eprintln!("e3 actor: VERSION digest differs from the rebuilt state");
                }
                shared.send_v1(
                    SendClassV1::Control,
                    None,
                    &FrameHeaderV1::VersionAck {
                        behavior_sha256: setup.state_hash.clone(),
                    },
                    &[],
                )?;
            }
            FrameHeaderV1::Lease {
                batch,
                slot,
                generation,
                binding,
            } => {
                let binding: LeaseBindingV1 = serde_json::from_value(binding).map_err(err)?;
                let mut state = lock(shared);
                state.leases.push_back(ActorLeaseV1 {
                    batch,
                    slot,
                    generation,
                    binding,
                });
                shared.leases_ready.notify_one();
            }
            FrameHeaderV1::Grant {
                batch,
                slot,
                generation,
            } => {
                let held = lock(shared)
                    .awaiting_grant
                    .remove(&(batch, slot, generation));
                if let Some(held) = held {
                    let header = FrameHeaderV1::Record {
                        identity: held.identity.clone(),
                        ledger: held.ledger.clone(),
                    };
                    shared.send_v1(SendClassV1::Body, Some((batch, slot)), &header, &held.bytes)?;
                }
            }
            FrameHeaderV1::Ack {
                batch,
                slot,
                generation,
            } => {
                lock(shared).credit.release_v1((batch, slot, generation));
            }
            FrameHeaderV1::Revoke {
                batch,
                slot,
                generation,
            } => {
                let key = (batch, slot, generation);
                let mut state = lock(shared);
                state.leases.retain(|lease| lease.key_v1() != key);
                state.revoked.insert(key);
                state.awaiting_grant.remove(&key);
                state.credit.release_v1(key);
            }
            FrameHeaderV1::Gap { batch, slot } => {
                let mut state = lock(shared);
                state.gap = Some((batch, slot));
                state.queue.promote_v1((batch, slot));
                shared.frames_ready.notify_all();
            }
            FrameHeaderV1::Watermark {
                discard_buffered, ..
            } => {
                if discard_buffered {
                    let mut state = lock(shared);
                    state.leases.clear();
                    let held: Vec<_> = state.awaiting_grant.keys().copied().collect();
                    for key in held {
                        state.awaiting_grant.remove(&key);
                        state.credit.release_v1(key);
                    }
                }
            }
            FrameHeaderV1::Bye {} => return Ok(()),
            other => return Err(format!("an actor does not accept {}", other.kind_v1())),
        }
    }
}

fn send_loop_v1(shared: &SharedV1, writer: &mut impl Write) {
    loop {
        let next = {
            let mut state = lock(shared);
            loop {
                if let Some(frame) = state.queue.pop_v1() {
                    break Some(frame);
                }
                if state.stopping {
                    break None;
                }
                state = shared
                    .frames_ready
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        let Some(frame) = next else {
            let _ = writer.flush();
            return;
        };
        if let Err(error) = writer.write_all(&frame.bytes).and_then(|()| writer.flush()) {
            shared.stop_v1(Some(format!("e3 actor: the stream closed: {error}")));
            return;
        }
    }
}

fn worker_loop_v1(shared: &SharedV1, session: &(String, String, String)) {
    let mut current: Option<(String, CollectorV1)> = None;
    loop {
        let lease = {
            let mut state = lock(shared);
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

/// Plays one leased slot and queues its RECORD (or RTS) or FAIL; a lease the actor cannot
/// serve is answered with REFUSE.
fn serve_lease_v1(
    shared: &SharedV1,
    session: &(String, String, String),
    current: &mut Option<(String, CollectorV1)>,
    lease: &ActorLeaseV1,
) -> Result<(), String> {
    let (lineage, epoch, build) = session;
    let refuse = |reason: &str| {
        shared.send_v1(
            SendClassV1::Control,
            None,
            &FrameHeaderV1::Refuse {
                epoch: epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                reason: reason.into(),
            },
            &[],
        )
    };
    let setup = lock(shared)
        .setups
        .get(&lease.binding.command_sha256)
        .cloned();
    let Some(setup) = setup else {
        return refuse("no VERSION for the lease's command");
    };
    if lease.binding.lineage != *lineage
        || lease.binding.epoch != *epoch
        || lease.binding.behavior_sha256 != setup.state_hash
    {
        return refuse("the lease's binding is not this session's batch");
    }
    let slot = usize::try_from(lease.slot).map_err(err)?;
    if slot >= setup.episodes.len() {
        return refuse("the lease's slot is outside the batch");
    }
    if current.as_ref().map(|(sha, _)| sha) != Some(&setup.command_sha256) {
        let collector = setup
            .collectors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pop()
            .ok_or("more actor workers than collectors for the batch")?;
        *current = Some((setup.command_sha256.clone(), collector));
    }
    let (_, collector) = current.as_mut().ok_or("no collector")?;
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
        .wait_for_slot_v1(lease.slot, || lock(shared).stopping);
    if lock(shared).revoked.contains(&lease.key_v1()) {
        return Ok(());
    }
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
            let ledger = entries
                .iter()
                .map(|entry| serde_json::to_value(entry).map_err(err))
                .collect::<Result<Vec<_>, _>>()?;
            let identity = RecordIdentityV1 {
                lineage: lineage.clone(),
                epoch: epoch.clone(),
                batch: lease.batch,
                slot: lease.slot,
                generation: lease.generation,
                attempt: u32::try_from(entries.len()).map_err(err)?,
                behavior_sha256: setup.state_hash.clone(),
                schema: setup.schema.clone(),
                payload_sha256: sha256_hex_v1(&bytes),
                ledger_sha256: ledger_sha256_v1(&entries)?,
                actor_build: build.clone(),
                payload_kind: PayloadKindV1::SealedJson,
                wire_length: bytes.len() as u64,
                decoded_length,
            };
            shared.offer_record_v1(HeldRecordV1 {
                identity,
                ledger,
                bytes,
            })
        }
        Err((reason, entries)) => {
            let ledger = entries
                .iter()
                .map(|entry| serde_json::to_value(entry).map_err(err))
                .collect::<Result<Vec<_>, _>>()?;
            shared.send_v1(
                SendClassV1::Control,
                Some((lease.batch, lease.slot)),
                &FrameHeaderV1::Fail {
                    epoch: epoch.clone(),
                    batch: lease.batch,
                    slot: lease.slot,
                    generation: lease.generation,
                    ledger,
                    reason,
                },
                &[],
            )
        }
    }
}
