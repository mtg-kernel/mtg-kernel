//! Single-host synchronous pipeline. A batch owns one immutable behavior
//! version and a fresh slot table. Worker threads and their scratch outlive it.

use super::ordered_update_preparation::{SlotReplayPlanV1, StagedGroupsV1};
use super::phase1_parallel_collection::CollectorV1;
use super::*;
use crate::sideboard_play_policy_v1::ReplayForwardRowsV1;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

type Job<C> = Box<dyn FnOnce(&mut C) + Send>;

struct WorkerPool<C> {
    queue: Option<mpsc::SyncSender<Job<C>>>,
    threads: Vec<JoinHandle<()>>,
}

impl<C: Default + 'static> WorkerPool<C> {
    fn new(name: &str, count: usize) -> Result<Self, String> {
        let (send, receive) = mpsc::sync_channel::<Job<C>>(count);
        let receive = Arc::new(Mutex::new(receive));
        let mut pool = Self {
            queue: Some(send),
            threads: Vec::new(),
        };
        for worker in 0..count {
            let receive = Arc::clone(&receive);
            let handle = thread::Builder::new()
                .name(format!("{name}-{worker}"))
                .stack_size(8 * 1024 * 1024)
                .spawn(move || {
                    let mut context = C::default();
                    loop {
                        let job = receive.lock().expect("worker queue lock").recv();
                        match job {
                            Ok(job) => job(&mut context),
                            Err(_) => break,
                        }
                    }
                })
                .map_err(err)?;
            pool.threads.push(handle);
        }
        Ok(pool)
    }

    fn queue(&self) -> &mpsc::SyncSender<Job<C>> {
        self.queue.as_ref().expect("worker pool is live")
    }
}

impl<C> Drop for WorkerPool<C> {
    fn drop(&mut self) {
        drop(self.queue.take());
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

#[derive(Default)]
struct Actor {
    batch: u64,
    collector: Option<CollectorV1>,
}

impl Actor {
    fn bind(&mut self, batch: &Batch) -> Result<&mut CollectorV1, String> {
        if self.batch != batch.serial {
            if let Some(collector) = &mut self.collector {
                collector.rebind(
                    &batch.input.policy,
                    &batch.input.verified_sources,
                    batch.input.training_math,
                )?;
            } else {
                self.collector = Some(CollectorV1::new(
                    &batch.input.policy,
                    batch.input.verified_sources.clone(),
                    batch.input.training_math,
                )?);
            }
            self.batch = batch.serial;
        }
        self.collector
            .as_mut()
            .ok_or_else(|| "actor has no behavior policy".into())
    }
}

#[derive(Default)]
struct Preparer {
    batch: u64,
    opponents: OpponentCacheV1,
    replay: ReplayForwardRowsV1,
}

pub struct PersistentWorkersV1 {
    actors: WorkerPool<Actor>,
    preparers: WorkerPool<Preparer>,
    serial: u64,
}

impl PersistentWorkersV1 {
    pub fn new(actors: usize, preparers: usize) -> Result<Self, String> {
        validate_collection_workers_v1(actors)?;
        validate_preparation_workers_v1(preparers)?;
        Ok(Self {
            actors: WorkerPool::new("persistent-actor", actors)?,
            preparers: WorkerPool::new("finished-game-preparer", preparers)?,
            serial: 0,
        })
    }

    pub(crate) fn actor_count(&self) -> usize {
        self.actors.threads.len()
    }

    pub(crate) fn preparer_count(&self) -> usize {
        self.preparers.threads.len()
    }
}

pub(crate) struct StagedCollectionV1<'a> {
    pub(crate) workers: &'a mut PersistentWorkersV1,
    pub(crate) update: Option<StagedUpdateV1>,
    pub(crate) requested_preparers: usize,
    pub(crate) max_tensor_bytes: usize,
    pub(crate) max_groups: usize,
    pub(crate) max_batch_bytes: u64,
    pub(crate) collection_finished_unix_ns: Option<u64>,
    pub(crate) deferred_records: Option<Vec<binary_trajectory_v1::BinaryTrajectoryV1>>,
    pub(crate) resident_learner: Option<&'a resident_cpu_v1::LearnerStateV1>,
}

pub(super) struct BatchInputV1 {
    pub(super) policy: FrozenPlayPolicyV1,
    pub(super) learner: ExpandedSeatBehaviorV1,
    pub(super) episodes: Vec<ExpandedEpisodeV1>,
    pub(super) verified_sources: Vec<ExpandedModelSourceV1>,
    pub(super) max_non_natural_episode_fraction: f32,
    pub(super) training_math: TrainingMathV1,
    pub(super) record_envelope: RecordEnvelopeV1,
    pub(super) output_directory: PathBuf,
    pub(super) started: Instant,
}

/// The local handoff owns the full seat records before serialization. Its batch
/// supplies the iteration/attempt, behavior state, schedule and original seed.
struct FinishedSlot {
    slot: usize,
    trajectory: ExpandedTrajectoryV1,
    retries: Vec<NonNaturalLedgerEntryV1>,
}

#[derive(PartialEq)]
struct SlotIdentity {
    record: RecordIdentity,
    retry_bytes: Vec<u8>,
}

#[derive(PartialEq)]
enum RecordIdentity {
    Canonical(String),
    Typed(Arc<ExpandedTrajectoryV1>),
}

struct StagedSlot {
    pin: Option<PinnedFileV1>,
    record: Option<Arc<ExpandedTrajectoryV1>>,
    groups: StagedGroupsV1,
}

type SlotCell<T> = Mutex<Option<(SlotIdentity, T)>>;

struct StagedSlots<T>(Vec<SlotCell<T>>);

impl<T> StagedSlots<T> {
    fn new(count: usize) -> Self {
        Self((0..count).map(|_| Mutex::new(None)).collect())
    }

    fn stage(
        &self,
        slot: usize,
        identity: SlotIdentity,
        publish: impl FnOnce(&SlotIdentity) -> Result<T, String>,
    ) -> Result<(), String> {
        let mut entry = self
            .0
            .get(slot)
            .ok_or("staged slot is outside the schedule")?
            .lock()
            .map_err(err)?;
        if let Some((previous, _)) = entry.as_ref() {
            return ensure(previous == &identity, "conflicting staged slot completion");
        }
        let value = publish(&identity)?;
        *entry = Some((identity, value));
        Ok(())
    }

    fn into_ordered(self) -> Result<Vec<T>, String> {
        self.0
            .into_iter()
            .enumerate()
            .map(|(slot, entry)| {
                entry
                    .into_inner()
                    .map_err(err)?
                    .map(|(_, value)| value)
                    .ok_or_else(|| format!("missing staged slot {slot}"))
            })
            .collect()
    }
}

#[derive(Default)]
struct Budget {
    groups: usize,
    tensors: usize,
    records: u64,
}

struct Batch {
    input: BatchInputV1,
    serial: u64,
    next: AtomicUsize,
    cancelled: AtomicBool,
    last_finished_ns: AtomicU64,
    slots: StagedSlots<StagedSlot>,
    defer_records: bool,
    ledger: Mutex<Vec<NonNaturalLedgerEntryV1>>,
    limits: Budget,
    budget: Mutex<Budget>,
}

impl Batch {
    fn stage(&self, finished: FinishedSlot, preparer: &mut Preparer) -> Result<(), String> {
        let FinishedSlot {
            slot,
            trajectory,
            retries,
        } = finished;
        let input = &self.input;
        let trajectory = Arc::new(trajectory);
        let name = format!("episode-{slot:04}.json");
        let (record, bytes, length) = if self.defer_records {
            (
                RecordIdentity::Typed(Arc::clone(&trajectory)),
                None,
                binary_trajectory_v1::tensor_payload_bytes_v1(&trajectory),
            )
        } else {
            let record = serialize_json_v1(&name, trajectory.as_ref())?;
            let length = record.len() as u64;
            let bytes = Arc::new(input.record_envelope.seal_owned_v1(record)?);
            (
                RecordIdentity::Canonical(hex(&Sha256::digest(bytes.as_slice()))),
                Some(bytes),
                length,
            )
        };
        let identity = SlotIdentity {
            record,
            retry_bytes: serde_json::to_vec(&retries).map_err(err)?,
        };
        self.slots.stage(slot, identity, |identity| {
            let mut ledger = self.ledger.lock().map_err(err)?;
            ledger.extend(retries);
            drop(ledger);
            let plan = SlotReplayPlanV1::new(&trajectory, self.limits.tensors, self.limits.groups)?;
            {
                let mut used = self.budget.lock().map_err(err)?;
                used.groups += plan.len();
                used.tensors += plan.payload;
                used.records += length;
                ensure(
                    used.groups <= self.limits.groups,
                    "staged preparation exceeds the group limit",
                )?;
                ensure(
                    used.tensors <= self.limits.tensors,
                    "staged preparation exceeds the tensor limit",
                )?;
                ensure(
                    used.records <= self.limits.records,
                    "staged preparation exceeds the record limit",
                )?;
            }
            let pin = match (&identity.record, &bytes) {
                (RecordIdentity::Canonical(sha256), Some(bytes)) => {
                    let pin = publish_json_shared_v1(&input.output_directory, &name, bytes)?;
                    ensure(&pin.sha256 == sha256, "staged trajectory digest differs")?;
                    Some(pin)
                }
                (RecordIdentity::Typed(_), None) => None,
                _ => return Err("staged record identity mode differs".into()),
            };
            if preparer.batch != self.serial {
                preparer
                    .opponents
                    .rebind_verified_v1(&input.verified_sources, input.training_math);
                preparer.batch = self.serial;
            }
            let opponent = trajectory
                .episode
                .opponent
                .as_ref()
                .map(|source| preparer.opponents.load(source))
                .transpose()?;
            let groups = plan.replay(
                &trajectory,
                &input.policy,
                &input.learner,
                opponent.as_deref(),
                &mut preparer.replay,
            )?;
            let record = if let (Some(pin), Some(bytes)) = (&pin, bytes) {
                let trajectory =
                    Arc::into_inner(trajectory).ok_or("legacy trajectory has another owner")?;
                trajectory_parse_ahead_v1::offer_serialized_v1(&pin.sha256, bytes, trajectory)?;
                None
            } else {
                Some(trajectory)
            };
            Ok(StagedSlot {
                pin,
                record,
                groups,
            })
        })
    }

    fn run_actor(
        self: &Arc<Self>,
        actor: &mut Actor,
        prepare: &mpsc::SyncSender<Job<Preparer>>,
        errors: &mpsc::Sender<String>,
    ) -> Result<(), String> {
        let input = &self.input;
        let collector = actor.bind(self)?;
        while !self.cancelled.load(Ordering::Acquire) {
            let slot = self.next.fetch_add(1, Ordering::Relaxed);
            let Some(episode) = input.episodes.get(slot) else {
                break;
            };
            let (trajectory, retries, _) = collector
                .play(
                    &input.learner,
                    episode,
                    slot,
                    input.max_non_natural_episode_fraction,
                    None,
                )
                .map_err(|(error, retries)| {
                    self.ledger
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .extend(retries);
                    format!("slot {slot}: {error}")
                })?;
            self.last_finished_ns
                .fetch_max(input.started.elapsed().as_nanos() as u64, Ordering::Relaxed);
            let batch = Arc::clone(self);
            let errors = errors.clone();
            let finished = FinishedSlot {
                slot,
                trajectory,
                retries,
            };
            prepare
                .send(Box::new(move |preparer| {
                    batch.report(&errors, || batch.stage(finished, preparer));
                    drop(batch);
                    drop(errors);
                }))
                .map_err(|_| "preparation pool stopped".to_string())?;
        }
        Ok(())
    }

    fn report(&self, errors: &mpsc::Sender<String>, work: impl FnOnce() -> Result<(), String>) {
        let result = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err("staging worker panicked".into()));
        if let Err(error) = result {
            self.cancelled.store(true, Ordering::Release);
            let _ = errors.send(error);
        }
    }
}

impl StagedCollectionV1<'_> {
    pub(super) fn collect(
        &mut self,
        input: BatchInputV1,
        ledger: &Mutex<Vec<NonNaturalLedgerEntryV1>>,
        last_finished: &mut Option<f64>,
    ) -> Result<Vec<PinnedFileV1>, String> {
        // Reused worker-local opponent policies are admitted only after all of
        // their files have been reverified against immutable source pins.
        let sources: Vec<_> = input
            .episodes
            .iter()
            .filter_map(|ep| ep.opponent.as_ref())
            .collect();
        ensure(
            sources
                .iter()
                .all(|source| input.verified_sources.contains(source)),
            "persistent preparation needs fully verified opponent sources",
        )?;
        ensure(
            input.verified_sources.len() <= 32,
            "preparation exceeds 32 distinct opponents",
        )?;
        self.workers.serial = self
            .workers
            .serial
            .checked_add(1)
            .ok_or("batch counter overflow")?;
        let count = input.episodes.len();
        let batch = Arc::new(Batch {
            input,
            serial: self.workers.serial,
            next: AtomicUsize::new(0),
            cancelled: AtomicBool::new(false),
            last_finished_ns: AtomicU64::new(0),
            slots: StagedSlots::new(count),
            defer_records: self.deferred_records.is_some(),
            ledger: Mutex::new(Vec::new()),
            limits: Budget {
                groups: self.max_groups,
                tensors: self.max_tensor_bytes,
                records: self.max_batch_bytes,
            },
            budget: Mutex::new(Budget::default()),
        });
        let (errors, results) = mpsc::channel();
        for _ in 0..self.workers.actor_count().min(count) {
            let stage = Arc::clone(&batch);
            let prepare = self.workers.preparers.queue().clone();
            let errors = errors.clone();
            if self
                .workers
                .actors
                .queue()
                .send(Box::new(move |actor| {
                    stage.report(&errors, || stage.run_actor(actor, &prepare, &errors));
                    drop(stage);
                    drop(errors);
                }))
                .is_err()
            {
                batch.cancelled.store(true, Ordering::Release);
                break;
            }
        }
        drop(errors);
        // Each job drops its last sender only after releasing its batch handle.
        // Drain everything, including jobs already in flight on failure.
        let failure = results
            .into_iter()
            .fold(None, |first, error| first.or(Some(error)));
        let batch = Arc::into_inner(batch).ok_or("staging worker retained its batch")?;
        ledger
            .lock()
            .map_err(err)?
            .extend(batch.ledger.into_inner().map_err(err)?);
        if let Some(error) = failure {
            return Err(error);
        }
        let budget = batch.budget.into_inner().map_err(err)?;
        let slots = batch.slots.into_ordered()?;
        let mut pins = Vec::with_capacity(slots.len());
        let mut groups = Vec::with_capacity(slots.len());
        for slot in slots {
            groups.push(slot.groups);
            if let Some(pin) = slot.pin {
                pins.push(pin);
            }
            if let (Some(records), Some(record)) = (&mut self.deferred_records, slot.record) {
                let trajectory =
                    Arc::into_inner(record).ok_or("staged trajectory has another owner")?;
                records.push(binary_trajectory_v1::BinaryTrajectoryV1(trajectory));
            }
        }
        *last_finished = Some(batch.last_finished_ns.into_inner() as f64 * 1e-9);
        self.update = Some(StagedUpdateV1 {
            pins: pins.clone(),
            learner: batch.input.learner,
            groups,
            budget,
            max_tensor_bytes: self.max_tensor_bytes,
            requested_workers: self.requested_preparers,
            actual_workers: self.workers.preparer_count(),
            elapsed: batch.input.started.elapsed().as_secs_f64(),
        });
        Ok(pins)
    }
}

pub(crate) struct StagedUpdateV1 {
    pins: Vec<PinnedFileV1>,
    learner: ExpandedSeatBehaviorV1,
    groups: Vec<StagedGroupsV1>,
    budget: Budget,
    max_tensor_bytes: usize,
    requested_workers: usize,
    actual_workers: usize,
    elapsed: f64,
}

impl StagedUpdateV1 {
    pub(super) fn into_groups<'a>(
        self,
        pins: &[PinnedFileV1],
        episodes: &'a [ExpandedTrajectoryV1],
        learner: &ExpandedSeatBehaviorV1,
    ) -> Result<(Vec<LearnerTensorGroupV1<'a>>, Value), String> {
        ensure(
            pins == self.pins && &self.learner == learner && episodes.len() == self.groups.len(),
            "staged preparation does not match ordered update pins and behavior",
        )?;
        // Preserve reread validation at the learner boundary as well.
        let schedule: Vec<_> = episodes
            .iter()
            .map(|episode| episode.episode.clone())
            .collect();
        let sources = verify_collection_opponent_sources_v1(&schedule)?;
        ensure(
            schedule
                .iter()
                .filter_map(|episode| episode.opponent.as_ref())
                .all(|source| sources.contains(source)),
            "staged preparation opponent no longer verifies",
        )?;
        let groups = self
            .groups
            .into_iter()
            .zip(episodes)
            .enumerate()
            .flat_map(|(ordinal, (groups, episode))| groups.bind(ordinal, episode))
            .collect();
        Ok((
            groups,
            json!({
                "schema": "mtg-kernel-staged-update-preparation/v1",
                "requested_workers": self.requested_workers,
                "started_workers": self.actual_workers,
                "physical_group_jobs": self.budget.groups,
                "distinct_opponent_sources": sources.len(),
                "decoded_tensor_payload_bytes": self.budget.tensors,
                "max_decoded_tensor_bytes": self.max_tensor_bytes,
                "preparation_elapsed_seconds": self.elapsed,
                "timing_scope": "collection start to final verified slot, including overlapping actor work",
            }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staged_slots_require_complete_numeric_order_and_identical_duplicates() {
        let slots = StagedSlots::new(3);
        let id = |hash: &str, retry| SlotIdentity {
            record: RecordIdentity::Canonical(hash.into()),
            retry_bytes: vec![retry],
        };
        slots.stage(2, id("third", 0), |_| Ok(12)).unwrap();
        slots
            .stage(2, id("third", 0), |_| panic!("duplicate republished"))
            .unwrap();
        assert!(slots.stage(2, id("conflict", 0), |_| Ok(0)).is_err());
        assert!(slots.stage(2, id("third", 1), |_| Ok(0)).is_err());
        assert!(slots.stage(3, id("outside", 0), |_| Ok(0)).is_err());
        slots.stage(0, id("first", 0), |_| Ok(10)).unwrap();
        slots.stage(1, id("second", 0), |_| Ok(11)).unwrap();
        assert_eq!(slots.into_ordered().unwrap(), [10, 11, 12]);
        assert!(StagedSlots::<()>::new(1).into_ordered().is_err());
    }
}
