//! Parallelize only independent episodes from one fixed collecting checkpoint.
//! Each worker owns its model, inference scratch, opponent cache and game/RNG
//! state. Only work indices are shared. Published trajectories and the learner
//! update keep the original schedule order, regardless of completion order.

use super::*;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::Instant;

pub(crate) fn validate_collection_workers_v1(workers: usize) -> Result<(), String> {
    ensure(
        (1..=1024).contains(&workers),
        "collection workers must be in 1..=1024",
    )
}

#[derive(Debug, Serialize)]
pub(super) struct WorkerTimingV1 {
    worker: usize,
    completed_episodes: usize,
    busy_seconds: f64,
    /// Schedule indices, including failed attempts inside each job's span.
    /// Reuses the worker clock already read for busy_seconds.
    episode_seconds: Vec<(usize, f64)>,
}

pub(super) struct CollectorV1 {
    pub(super) policy: FrozenPlayPolicyV1,
    pub(super) opponent_cache: OpponentCacheV1,
}

/// What playing one slot needs besides a worker's own policy and opponent
/// cache. In-process workers and pooled actors build it from the same collect
/// command, so a slot plays the same game whichever worker plays it.
pub(super) struct SlotPlayV1<'a> {
    pub(super) source: &'a ExpandedModelSourceV1,
    pub(super) learner: &'a ExpandedSeatBehaviorV1,
    pub(super) episodes: &'a [ExpandedEpisodeV1],
    pub(super) max_non_natural_episode_fraction: f32,
    pub(super) ex1: Option<&'a super::ex1_collect_v1::Ex1CollectOptionsV1>,
    pub(super) trajectory_format: TrajectoryRecordFormatV1,
}

/// Plays slot `index` on `collector`: the current-self opponent, the opponent
/// load and the tolerant collection, as the in-process worker always has.
/// Every attempt's ledger entries come back on success and on failure.
pub(super) fn play_slot_v1(
    collector: &mut CollectorV1,
    play: &SlotPlayV1<'_>,
    index: usize,
) -> Result<TolerantCollectionV1, (String, Vec<NonNaturalLedgerEntryV1>)> {
    let episode = &play.episodes[index];
    // Current-self opponents need a private policy, but not another
    // disk parse and validation of the same learner checkpoint.
    if episode.opponent.as_ref() == Some(play.source)
        && !collector.opponent_cache.contains(play.source)
    {
        // A frozen opponent keeps its production sampler even when
        // it shares the learner's source (for example `initial`
        // at the first update), exactly as the serial loader does.
        let policy = collector
            .policy
            .fork_for_collection_v3()
            .map_err(|error| (error, Vec::new()))?
            .with_legacy_collection_sampler_v1();
        collector.opponent_cache.insert(LoadedOpponentV1 {
            policy,
            behavior: play.learner.clone(),
        });
    }
    let opponent = episode
        .opponent
        .as_ref()
        .map(|opponent| collector.opponent_cache.load(opponent))
        .transpose()
        .map_err(|error| (error, Vec::new()))?;
    collect_episode_tolerant_with_options_v1(
        &mut collector.policy,
        play.learner,
        opponent,
        episode,
        index,
        play.max_non_natural_episode_fraction,
        play.ex1,
        play.trajectory_format.omits_opponent_tensors(),
    )
}

/// The sealed record a played slot publishes: the encoder-checked uniform
/// counts are checked against the trajectory's rows, then the record is
/// serialized in the run's format and sealed in its envelope. These are the
/// exact bytes the slot's file holds, wherever the slot was played.
pub(super) fn seal_slot_record_v1(
    collector: &CollectorV1,
    trajectory: &ExpandedTrajectoryV1,
    index: usize,
    trajectory_format: TrajectoryRecordFormatV1,
    record_envelope: RecordEnvelopeV1,
) -> Result<SealedSlotRecordV1, String> {
    // Encoder-checked uniform collection: the published game's own
    // counts by chair, which must equal its stored rows by actor.
    let uniform = collector.policy.uniform_selection_counts_v1().transpose()?;
    if let Some(counts) = &uniform {
        counts.matches_rows_v1(trajectory.decisions.iter().map(|row| row.actor))?;
    }
    let name = format!("episode-{index:04}.json");
    let raw_bytes = if trajectory_format.is_binary() {
        super::trajectory_container_v1::encode_v1(trajectory, trajectory_format)?
    } else {
        serialize_json_v1(&name, trajectory)?
    };
    let bytes = std::sync::Arc::new(record_envelope.seal_owned_v1(raw_bytes)?);
    Ok(SealedSlotRecordV1 {
        name,
        bytes,
        uniform,
    })
}

/// One slot's file name, sealed bytes and encoder-checked uniform counts.
pub(super) struct SealedSlotRecordV1 {
    pub(super) name: String,
    pub(super) bytes: std::sync::Arc<Vec<u8>>,
    pub(super) uniform: Option<crate::encoder_checked_uniform_v1::UniformSelectionCountsV1>,
}

/// Bounded dynamic scheduling with no shared model lock and no worker left
/// alive on return. A failed job or panic cancels new dispatch; already active
/// jobs join before the caller can attempt an update or publish completion.
/// A worker that finds no job left calls `on_idle` once before it stops.
pub(super) fn ordered_parallel_jobs_v1<W, T, F, I>(
    contexts: Vec<W>,
    job_count: usize,
    work: F,
    on_idle: I,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String>
where
    W: Send,
    T: Send,
    F: Fn(&mut W, usize) -> Result<T, String> + Sync,
    I: Fn() + Sync,
{
    let schedule: Vec<usize> = (0..job_count).collect();
    ordered_parallel_jobs_scheduled_v1(contexts, &schedule, work, on_idle)
}

pub(super) fn ordered_parallel_jobs_scheduled_v1<W, T, F, I>(
    contexts: Vec<W>,
    schedule: &[usize],
    work: F,
    on_idle: I,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String>
where
    W: Send,
    T: Send,
    F: Fn(&mut W, usize) -> Result<T, String> + Sync,
    I: Fn() + Sync,
{
    let job_count = schedule.len();
    ensure(
        !contexts.is_empty() && contexts.len() <= job_count,
        "invalid parallel job dimensions",
    )?;
    let next = AtomicUsize::new(0);
    let cancelled = AtomicBool::new(false);
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(contexts.len());
        let mut failure = None;
        for (worker, mut context) in contexts.into_iter().enumerate() {
            let next = &next;
            let cancelled = &cancelled;
            let work = &work;
            let on_idle = &on_idle;
            let spawned = thread::Builder::new()
                .name(format!("expanded-collector-{worker}"))
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    // Policy forwards on this thread may use the exact GPU
                    // service when the run installed one (same bits).
                    #[cfg(feature = "gpu-exact-v1")]
                    let _gpu = crate::gpu_exact_v1::service::enter_collector_v1();
                    let mut results = Vec::new();
                    let mut busy_seconds = 0.0;
                    let mut episode_seconds = Vec::new();
                    while !cancelled.load(Ordering::Acquire) {
                        let slot = next.fetch_add(1, Ordering::Relaxed);
                        if slot >= job_count || cancelled.load(Ordering::Acquire) {
                            if slot >= job_count {
                                on_idle();
                            }
                            break;
                        }
                        let index = schedule[slot];
                        let started = Instant::now();
                        let result = catch_unwind(AssertUnwindSafe(|| work(&mut context, index)));
                        let seconds = started.elapsed().as_secs_f64();
                        busy_seconds += seconds;
                        episode_seconds.push((index, seconds));
                        match result {
                            Ok(Ok(value)) => results.push((index, value)),
                            Ok(Err(error)) => {
                                cancelled.store(true, Ordering::Release);
                                return Err(format!(
                                    "collector {worker}, episode {index}: {error}"
                                ));
                            }
                            Err(_) => {
                                cancelled.store(true, Ordering::Release);
                                return Err(format!(
                                    "collector {worker}, episode {index}: worker panicked"
                                ));
                            }
                        }
                    }
                    let timing = WorkerTimingV1 {
                        worker,
                        completed_episodes: results.len(),
                        busy_seconds,
                        episode_seconds,
                    };
                    Ok((results, timing))
                });
            match spawned {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    cancelled.store(true, Ordering::Release);
                    failure = Some(format!("could not start collector {worker}: {error}"));
                    break;
                }
            }
        }
        let mut ordered: Vec<Option<T>> = (0..job_count).map(|_| None).collect();
        let mut timings = Vec::with_capacity(handles.len());
        // Join every child even after an error. No collector outlives this
        // call; `on_idle` may leave parse-ahead helpers running, which publish
        // nothing and only hand exact parses to later readers.
        for handle in handles {
            match handle.join() {
                Ok(Ok((results, timing))) => {
                    timings.push(timing);
                    for (index, value) in results {
                        if ordered[index].replace(value).is_some() && failure.is_none() {
                            failure = Some("collector produced a duplicate job index".into());
                        }
                    }
                }
                Ok(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Err(_) => {
                    cancelled.store(true, Ordering::Release);
                    failure.get_or_insert_with(|| "collector thread panicked".into());
                }
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        let outputs = ordered
            .into_iter()
            .enumerate()
            .map(|(index, result)| result.ok_or_else(|| format!("missing episode {index}")))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((outputs, timings))
    })
}

/// C4's faults for a pooled batch (E3 design v5 §7.8): a second submission for one slot,
/// made through the commit path as a peer's frame would arrive, keyed by the episode's seed.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum C4FaultV1 {
    /// C1: a divergent record after the slot's own record committed.
    ConflictAfter,
    /// C2: a divergent record before the slot's own record.
    ConflictBefore,
    /// C3(a): a FAIL from another holder while the slot's record is pending. A FAIL fails an
    /// open batch from any holder and generation (§7.3 rule 3).
    FailBefore,
    /// C3(b): a FAIL from another holder after the slot's record committed, before the seal.
    FailAfter,
}

#[cfg(test)]
impl C4FaultV1 {
    pub(super) const ALL: [Self; 4] = [
        Self::ConflictAfter,
        Self::ConflictBefore,
        Self::FailBefore,
        Self::FailAfter,
    ];

    fn before_v1(self) -> bool {
        matches!(self, Self::ConflictBefore | Self::FailBefore)
    }

    /// Submits the second submission for `own`'s slot; returns the batch failure it caused.
    fn submit_v1(
        self,
        committer: &super::pooled_commit_v1::BatchCommitterV1,
        own: &super::pooled_ingest_v1::SubmissionV1,
        bytes: &[u8],
    ) -> Result<Option<String>, String> {
        use super::pooled_ingest_v1::{
            IngestDecisionV1, SubmissionKindV1, SubmissionSourceV1, SubmissionV1,
        };
        let (kind, sealed) = match (self, &own.kind) {
            (Self::ConflictAfter | Self::ConflictBefore, SubmissionKindV1::Record(identity)) => {
                // One byte changed and the digest recomputed (P6's resend): the last digit, so
                // the record stays well-formed JSON.
                let mut divergent = bytes.to_vec();
                let digit = divergent
                    .iter()
                    .rposition(u8::is_ascii_digit)
                    .ok_or("a record without a digit")?;
                divergent[digit] = b'0' + (divergent[digit] - b'0' + 1) % 10;
                let mut identity = identity.clone();
                identity.payload_sha256 = hex(&Sha256::digest(&divergent));
                (
                    SubmissionKindV1::Record(identity),
                    Some(std::sync::Arc::new(divergent)),
                )
            }
            (Self::FailBefore | Self::FailAfter, _) => (
                SubmissionKindV1::Fail {
                    ledger_sha256: hex(&Sha256::digest(b"[]")),
                    reason: "a second holder's FAIL".into(),
                },
                None,
            ),
            _ => return Err("a C4 fault follows a record submission".into()),
        };
        let second = SubmissionV1 {
            slot: own.slot,
            generation: own.generation,
            source: SubmissionSourceV1::Remote {
                host: "c4-second-holder".into(),
            },
            kind,
        };
        let outcome = committer.submit_v1(&second, sealed.as_ref(), None, Vec::new())?;
        Ok(match outcome.decision {
            IngestDecisionV1::FailBatch { reason } => Some(reason),
            _ => None,
        })
    }
}

#[cfg(test)]
static C4_FAULTS_FOR_TEST_V1: Mutex<std::collections::BTreeMap<u64, C4FaultV1>> =
    Mutex::new(std::collections::BTreeMap::new());

/// Arms (or, with `None`, disarms) a C4 fault for the episode with `seed`. Tests use their
/// own seeds, so concurrent tests never see each other's faults.
#[cfg(test)]
pub(super) fn set_c4_fault_for_test_v1(seed: u64, fault: Option<C4FaultV1>) {
    let mut faults = C4_FAULTS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match fault {
        Some(kind) => faults.insert(seed, kind),
        None => faults.remove(&seed),
    };
}

#[cfg(test)]
fn c4_fault_for_test_v1(seed: u64) -> Option<C4FaultV1> {
    C4_FAULTS_FOR_TEST_V1
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .get(&seed)
        .copied()
}

/// What a pooled worker does with a slot it takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotPurposeV1 {
    /// Play the slot and submit its record.
    Play,
    /// Replay a committed slot and submit the replay for comparison (design v5 §9).
    CrossCheck,
    /// Replay a slot a remote FAIL failed, for the failure receipt only (§7.3 rule 3).
    Diagnostic,
}

/// What remote play gives the pooled runner (M1b revision 4): the local workers' lease claim, the
/// stop, the REVOKE of a remote holder a local reissue replaced, and the remote FAILs' diagnostic
/// replays.
pub(super) struct PooledRunnerRemoteV1<'a> {
    pub(super) claim: &'a (dyn Fn() -> super::pooled_ingest_v1::LeaseClaimV1 + Sync),
    pub(super) stop: &'a (dyn Fn() -> Option<String> + Sync),
    pub(super) on_reissue: &'a (dyn Fn(usize, &str, u64) + Sync),
    pub(super) diagnostic: &'a (dyn Fn() -> Option<usize> + Sync),
}

impl PooledRunnerRemoteV1<'static> {
    /// No remote play: local workers take any slot, nothing stops them from outside.
    #[cfg(test)]
    pub(super) fn local_only_v1() -> Self {
        Self {
            claim: &|| super::pooled_ingest_v1::LeaseClaimV1::Local,
            stop: &|| None,
            on_reissue: &|_, _, _| {},
            diagnostic: &|| None,
        }
    }
}

/// The pooled backend's job runner (E3, design v5 §7). Local workers lease the earliest gap
/// from the batch's slot table and submit through its commit path. When no slot is left to
/// lease, they replay the committed slots whose cross-check the batch still owes. Results come
/// back by slot (`None` for a slot this host did not play) with per-worker timings, and a failed
/// or panicking job cancels new dispatch as in `ordered_parallel_jobs_scheduled_v1`. `stop`
/// cancels it from outside (a batch failed by a remote frame), and while `may_play` is false the
/// workers lease no slot and only run cross-checks. `C` is a worker's own context (a
/// [`CollectorV1`] in collection).
#[allow(
    clippy::too_many_arguments,
    reason = "the runner's inputs, plus remote play's stop and local-play gate"
)]
pub(super) fn pooled_parallel_jobs_v1<C, T, F, I>(
    contexts: Vec<C>,
    job_count: usize,
    committer: &super::pooled_commit_v1::BatchCommitterV1,
    lease_term: std::time::Duration,
    work: F,
    on_idle: I,
    remote: &PooledRunnerRemoteV1<'_>,
) -> Result<(Vec<Option<T>>, Vec<WorkerTimingV1>), String>
where
    C: Send,
    T: Send,
    F: Fn(&mut C, usize, usize, u64, SlotPurposeV1) -> Result<Option<T>, String> + Sync,
    I: Fn() + Sync,
{
    ensure(
        !contexts.is_empty() && contexts.len() <= job_count,
        "invalid parallel job dimensions",
    )?;
    let cancelled = AtomicBool::new(false);
    let claimed_checks: Mutex<BTreeSet<usize>> = Mutex::new(BTreeSet::new());
    thread::scope(|scope| {
        let mut handles = Vec::with_capacity(contexts.len());
        let mut failure = None;
        for (worker, mut context) in contexts.into_iter().enumerate() {
            let cancelled = &cancelled;
            let claimed_checks = &claimed_checks;
            let work = &work;
            let on_idle = &on_idle;
            let spawned = thread::Builder::new()
                .name(format!("expanded-collector-{worker}"))
                .stack_size(8 * 1024 * 1024)
                .spawn_scoped(scope, move || {
                    #[cfg(feature = "gpu-exact-v1")]
                    let _gpu = crate::gpu_exact_v1::service::enter_collector_v1();
                    let holder = format!("local-{worker}");
                    let mut results = Vec::new();
                    let mut busy_seconds = 0.0;
                    let mut episode_seconds = Vec::new();
                    let mut idle_called = false;
                    while !cancelled.load(Ordering::Acquire) {
                        if let Some(reason) = (remote.stop)() {
                            // A remote FAIL's diagnostic replay runs before the runner stops; it
                            // never reverses the failure (§7.3 rule 3).
                            while let Some(slot) = (remote.diagnostic)() {
                                let _ = catch_unwind(AssertUnwindSafe(|| {
                                    work(&mut context, worker, slot, 0, SlotPurposeV1::Diagnostic)
                                }));
                            }
                            cancelled.store(true, Ordering::Release);
                            return Err(reason);
                        }
                        let claim = (remote.claim)();
                        let lease = committer.with_table_v1(|table| {
                            table.lease_v1(&holder, Instant::now(), lease_term, claim)
                        });
                        let (index, generation, purpose) = match lease {
                            Some(grant) => {
                                // Every reissue revokes a remote replaced holder (revision 4
                                // §4.5).
                                if let Some((replaced, previous)) = &grant.replaced {
                                    (remote.on_reissue)(grant.slot, replaced, *previous);
                                }
                                (grant.slot, grant.generation, SlotPurposeV1::Play)
                            }
                            None => {
                                if !idle_called {
                                    on_idle();
                                    idle_called = true;
                                }
                                let (pending, every_slot_committed) =
                                    committer.with_table_v1(|table| {
                                        let pending: Vec<usize> = table
                                            .pending_cross_checks_v1(Instant::now())
                                            .into_iter()
                                            .map(|(slot, _)| slot)
                                            .filter(|slot| table.committed_v1(*slot))
                                            .collect();
                                        (pending, table.gap_v1().is_none())
                                    });
                                let check = {
                                    let mut claimed = claimed_checks
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    pending.into_iter().find(|slot| claimed.insert(*slot))
                                };
                                match check {
                                    Some(index) => (index, 0, SlotPurposeV1::CrossCheck),
                                    None if every_slot_committed => break,
                                    None => {
                                        // Slots still in play on other workers.
                                        thread::sleep(std::time::Duration::from_millis(1));
                                        continue;
                                    }
                                }
                            }
                        };
                        let started = Instant::now();
                        let result = catch_unwind(AssertUnwindSafe(|| {
                            work(&mut context, worker, index, generation, purpose)
                        }));
                        let seconds = started.elapsed().as_secs_f64();
                        busy_seconds += seconds;
                        episode_seconds.push((index, seconds));
                        match result {
                            Ok(Ok(Some(value))) => results.push((index, value)),
                            Ok(Ok(None)) => {}
                            Ok(Err(error)) => {
                                cancelled.store(true, Ordering::Release);
                                return Err(format!(
                                    "collector {worker}, episode {index}: {error}"
                                ));
                            }
                            Err(_) => {
                                cancelled.store(true, Ordering::Release);
                                return Err(format!(
                                    "collector {worker}, episode {index}: worker panicked"
                                ));
                            }
                        }
                    }
                    let timing = WorkerTimingV1 {
                        worker,
                        completed_episodes: results.len(),
                        busy_seconds,
                        episode_seconds,
                    };
                    Ok((results, timing))
                });
            match spawned {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    cancelled.store(true, Ordering::Release);
                    failure = Some(format!("could not start collector {worker}: {error}"));
                    break;
                }
            }
        }
        let mut ordered: Vec<Option<T>> = (0..job_count).map(|_| None).collect();
        let mut timings = Vec::with_capacity(handles.len());
        for handle in handles {
            match handle.join() {
                Ok(Ok((results, timing))) => {
                    timings.push(timing);
                    for (index, value) in results {
                        if ordered[index].replace(value).is_some() && failure.is_none() {
                            failure = Some("collector produced a duplicate job index".into());
                        }
                    }
                }
                Ok(Err(error)) => {
                    failure.get_or_insert(error);
                }
                Err(_) => {
                    cancelled.store(true, Ordering::Release);
                    failure.get_or_insert_with(|| "collector thread panicked".into());
                }
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok((ordered, timings))
    })
}

/// What a collection's workers need, built once per collection and the same way on the learner
/// host and on a pooled actor (E3 design v5 §4): the learner's policy forked per worker, the
/// learner, its state digest, its input contract and the verified opponent sources.
pub(super) struct CollectionSetupV1 {
    pub(super) learner: ExpandedSeatBehaviorV1,
    pub(super) state_hash: String,
    pub(super) input_contract: Option<no_state_digest_v1::InputContractRecordV1>,
    pub(super) verified_sources: Vec<ExpandedModelSourceV1>,
    pub(super) contexts: Vec<CollectorV1>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "the collection command's setup fields"
)]
pub(super) fn collection_setup_v1(
    source: &ExpandedModelSourceV1,
    episodes: &[ExpandedEpisodeV1],
    worker_count: usize,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    ex1: Option<&super::ex1_collect_v1::Ex1CollectOptionsV1>,
    carried: Option<&super::CarriedLearnerV1>,
    refusal_voids: bool,
) -> Result<CollectionSetupV1, String> {
    let (policy, learner, state_hash) = if source.s_learner.is_some() {
        super::s_learner_v1::collection_learner_v1(source, training_math, collection_sampler)?
    } else if source.w_learner.is_some() {
        ensure(
            ex1.is_none(),
            "a wide learner refuses EX1 and W5 search collection",
        )?;
        super::w_learner_v1::collection_learner_v1(source, training_math, collection_sampler)?
    } else {
        let (mut policy, identity, transfer) =
            super::load_collection_policy_and_identity_v1(source, carried)?;
        super::bind_collection_training_math_v1(
            source,
            transfer.as_ref(),
            training_math,
            &mut policy,
        )?;
        collection_sampler.apply_to_learner_v1(&mut policy)?;
        if let Some(context) = &transfer {
            context.validate_batch(episodes)?;
        }
        let state_hash = identity.state_sha256.clone();
        let learner = ExpandedSeatBehaviorV1 {
            source: source.clone(),
            identity,
        };
        (policy, learner, state_hash)
    };
    let input_contract = no_state_digest_v1::policy_contract_record_v1(&policy)?;
    if refusal_voids {
        // V4 and its FlatV9 successor emit typed encoder refusals. Learner
        // and opponent generations are checked per episode by the collector.
        ensure(
            policy.feature_identity_v1().generation == FreshLineageGenerationV1::V4,
            "encoder_refusal_voids requires the V4 feature generation",
        )?;
    }
    let verified_sources = verify_collection_opponent_sources_v1(episodes)?;
    let contexts = (0..worker_count)
        .map(|_| {
            Ok(CollectorV1 {
                policy: policy.fork_for_collection_v3()?,
                opponent_cache: OpponentCacheV1::for_collection(verified_sources.clone())
                    .with_training_math_v1(training_math),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(CollectionSetupV1 {
        learner,
        state_hash,
        input_contract,
        verified_sources,
        contexts,
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "the collection command's fields, plus EX1's hook"
)]
pub(super) fn collect_parallel_v1(
    source: ExpandedModelSourceV1,
    episodes: Vec<ExpandedEpisodeV1>,
    workers: usize,
    max_non_natural_episode_fraction: f32,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    ex1: Option<super::ex1_collect_v1::Ex1CollectOptionsV1>,
    record_envelope: RecordEnvelopeV1,
    trajectory_format: TrajectoryRecordFormatV1,
    encoder_refusal_voids: Option<EncoderRefusalVoidsCommandV1>,
    output_directory: PathBuf,
    carried: Option<&super::CarriedLearnerV1>,
    pooled: Option<&super::pooled_stream_v1::PooledConfigV1>,
) -> Result<Value, String> {
    let started = Instant::now();
    if collection_sampler.is_encoder_checked_uniform_v1() {
        ensure(
            max_non_natural_episode_fraction == 0.0 && encoder_refusal_voids.is_none(),
            "encoder-checked uniform measurement refuses retries",
        )?;
        ensure(
            ex1.is_none(),
            "encoder-checked uniform measurement refuses search hooks",
        )?;
    }
    if let Some(voids) = &encoder_refusal_voids {
        voids.validate_v1()?;
        super::encoder_refusal_voids_v1::validate_voiding_batch_v1(&episodes, ex1.is_some())?;
    }
    validate_collection_workers_v1(workers)?;
    ensure(workers >= 2, "use collect for a single collection worker")?;
    ensure(
        !episodes.is_empty() && episodes.len() <= 1024,
        "invalid collection size",
    )?;
    ensure(
        !trajectory_format.uses_zstd1_payload() || record_envelope.is_none(),
        "binary_zstd1 trajectory format cannot be double-wrapped with record_envelope zstd1",
    )?;
    ensure(
        !(trajectory_format.omits_opponent_tensors() && ex1.is_some()),
        "learner-only trajectory format refuses EX1 collection",
    )?;
    validate_max_non_natural_episode_fraction_v1(max_non_natural_episode_fraction)?;
    if pooled.is_some() {
        // The pooled backend's scope (design v5 §14): no EX1 or W5 search, no refusal voids.
        ensure(
            ex1.is_none(),
            "the pooled backend refuses EX1 and W5 search collection",
        )?;
        ensure(
            encoder_refusal_voids.is_none(),
            "the pooled backend refuses encoder refusal voids",
        )?;
        // M1 keeps sealed JSON (2026-12-01): the receiver's typed bound sizes JSON records
        // (M1b design revision 14 §4.12).
        ensure(
            trajectory_format.is_json(),
            "the pooled backend decodes JSON trajectory records only",
        )?;
    }
    if pooled.is_some_and(|config| config.remote.is_some()) {
        ensure(
            !collection_sampler.is_encoder_checked_uniform_v1(),
            "pooled actors refuse encoder-checked uniform measurement",
        )?;
    }
    let mut ids = BTreeSet::new();
    for episode in &episodes {
        episode.configurations()?;
        ensure(ids.insert(&episode.id), "duplicate episode id")?;
    }
    ensure(
        !output_directory.exists(),
        "output directory already exists",
    )?;
    let CollectionSetupV1 {
        learner,
        state_hash,
        input_contract,
        verified_sources,
        contexts,
    } = collection_setup_v1(
        &source,
        &episodes,
        workers.min(episodes.len()),
        collection_sampler,
        training_math,
        ex1.as_ref(),
        carried,
        encoder_refusal_voids.is_some(),
    )?;
    let worker_count = contexts.len();
    let initialization_seconds = started.elapsed().as_secs_f64();
    // The pooled backend opens the batch with every new directory made durable (§7.5).
    let committer = match pooled {
        Some(config) => {
            let batch = super::pooled_stream_v1::batch_of_collect_dir_v1(&output_directory);
            let audit =
                super::pooled_ingest_v1::audit_slot_v1(&config.lineage, batch, episodes.len());
            Some(std::sync::Arc::new(
                super::pooled_commit_v1::BatchCommitterV1::open_v1(
                    batch,
                    &output_directory,
                    episodes.len(),
                    audit,
                    std::sync::Arc::clone(&config.journal),
                    std::sync::Arc::clone(&config.run_stop),
                    max_non_natural_episode_fraction,
                )?,
            ))
        }
        None => {
            fs::create_dir(&output_directory).map_err(err)?;
            None
        }
    };
    // Side channel, independent of `ordered_parallel_jobs_v1`'s own success/
    // failure return: a worker extends this the moment it has an attempt's
    // ledger entries, whether or not that worker (or a sibling) ultimately
    // fails, so the ledger is preserved even when the whole command aborts
    // (a slot exhausting `NON_NATURAL_RETRY_LIMIT`, which
    // `ordered_parallel_jobs_v1` turns into a fatal `Err` that discards
    // every worker's normal `T` return value).
    let mut schedule: Vec<usize> = (0..episodes.len()).collect();
    if let Some(options) = ex1.as_ref().filter(|e| e.w5.is_some()) {
        // W5 placement draws are pure hashes of `(run, update, seed, slot)`:
        // slots with small placement indices almost always run a heavy MCTS
        // search, while large indices usually finish before reaching the
        // placed decision. Starting small placements first avoids tail
        // stragglers while keeping outputs in exact `0..episodes.len()` order.
        schedule.sort_by_key(|&index| {
            let placement =
                crate::w5_xact_v1::w5_placement_index_v1(crate::w5_xact_v1::w5_placement_hash_v1(
                    &options.run,
                    options.update,
                    episodes[index].seed,
                    index as u64,
                ));
            (placement, index)
        });
    }
    if let Some(voids) = encoder_refusal_voids {
        return collect_parallel_voiding_v1(VoidingRunV1 {
            source: &source,
            episodes: &episodes,
            workers,
            worker_count,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            record_envelope,
            trajectory_format,
            voids: &voids,
            output_directory: &output_directory,
            contexts,
            schedule: &schedule,
            learner: &learner,
            state_hash: &state_hash,
            input_contract: input_contract.as_ref(),
            verified_sources: &verified_sources,
            started,
            initialization_seconds,
        });
    }
    let ledger: Mutex<Vec<NonNaturalLedgerEntryV1>> = Mutex::new(Vec::new());
    let play = SlotPlayV1 {
        source: &source,
        learner: &learner,
        episodes: &episodes,
        max_non_natural_episode_fraction,
        ex1: ex1.as_ref(),
        trajectory_format,
    };
    let collection_result = if let Some(committer) = &committer {
        let config = pooled.expect("a committer has its configuration");
        let ledger_sha256 = |entries: &[NonNaturalLedgerEntryV1]| {
            hex(&Sha256::digest(
                serde_json::to_vec(entries).unwrap_or_default(),
            ))
        };
        // Remote play (M1b): the batch is routable, and every live peer confirmed its behavior.
        let remote = match &config.remote {
            Some(remote) => {
                let command = ExpandedTrainingCommandV1::CollectParallel {
                    source: source.clone(),
                    episodes: episodes.clone(),
                    workers,
                    max_non_natural_episode_fraction,
                    collection_sampler,
                    training_math,
                    ex1: None,
                    record_envelope,
                    trajectory_format,
                    encoder_refusal_voids: None,
                    output_directory: output_directory.clone(),
                };
                let batch = std::sync::Arc::new(super::pooled_receiver_v1::RemoteBatchV1::new_v1(
                    std::sync::Arc::clone(committer),
                    episodes.clone(),
                    state_hash.clone(),
                    max_non_natural_episode_fraction,
                    command,
                    trajectory_format,
                    &record_envelope,
                )?);
                let admitted = remote.receiver.open_batch_v1(&batch, &remote.peers)?;
                Some((remote, batch, admitted))
            }
            None => None,
        };
        // Any stop of the run, local or remote, stops the local workers (revision 4 §4.1).
        let stop = || committer.run_stop_v1().reason_v1();
        let claim = || match &remote {
            Some((remote, _, admitted)) => remote.receiver.claim_v1(admitted, remote.local_play),
            None => super::pooled_ingest_v1::LeaseClaimV1::Local,
        };
        let on_reissue = |slot: usize, holder: &str, generation: u64| {
            if let Some((remote, batch, _)) = &remote {
                remote
                    .receiver
                    .revoke_v1(batch, slot as u64, holder, generation);
            }
        };
        let diagnostic = || {
            remote
                .as_ref()
                .and_then(|(_, batch, _)| batch.next_diagnostic_v1())
        };
        let runner_remote = PooledRunnerRemoteV1 {
            claim: &claim,
            stop: &stop,
            on_reissue: &on_reissue,
            diagnostic: &diagnostic,
        };
        let played = std::thread::scope(|scope| {
            if let Some((remote, batch, admitted)) = &remote {
                batch.start_workers_v1();
                let workers = remote.receiver.settings.workers;
                // R ordinary workers and two gap workers (M1b design revision 10 §4.10).
                for gap_worker in std::iter::repeat_n(false, workers).chain([true, true]) {
                    scope.spawn(move || remote.receiver.verify_loop_v1(batch, gap_worker));
                }
                for peer in admitted {
                    scope.spawn(move || remote.receiver.pump_v1(peer, batch, config.lease_term));
                }
            }
            let played = pooled_parallel_jobs_v1(
                contexts,
                episodes.len(),
                committer,
                config.lease_term,
                |collector, worker, index, generation, purpose| {
                    use super::pooled_ingest_v1::{
                        IngestDecisionV1, SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1,
                        SubmissionV1,
                    };
                    let episode = &episodes[index];
                    eprintln!(
                        "collect pooled episode {}/{} {}{}",
                        index + 1,
                        episodes.len(),
                        episode.id,
                        if purpose == SlotPurposeV1::CrossCheck {
                            " (cross-check)"
                        } else {
                            ""
                        }
                    );
                    if purpose == SlotPurposeV1::Diagnostic {
                        // Evidence only: the replay's outcome goes to the failure receipt.
                        let outcome = match play_slot_v1(collector, &play, index) {
                            Ok((trajectory, entries, _)) => match seal_slot_record_v1(
                                collector,
                                &trajectory,
                                index,
                                trajectory_format,
                                record_envelope,
                            ) {
                                Ok(sealed) => json!({"outcome": "record",
                                    "payload_sha256": hex(&Sha256::digest(sealed.bytes.as_slice())),
                                    "attempt": entries.len(), "ledger": entries}),
                                Err(error) => json!({"outcome": "error", "error": error}),
                            },
                            Err((reason, entries)) => {
                                json!({"outcome": "fail", "reason": reason, "ledger": entries})
                            }
                        };
                        committer.journal_v1(&json!({"kind": "diagnostic_replay",
                            "batch": committer.batch_v1(), "slot": index, "outcome": outcome}))?;
                        return Ok(None);
                    }
                    let source = match purpose {
                        SlotPurposeV1::CrossCheck => SubmissionSourceV1::CrossCheck { worker },
                        _ => SubmissionSourceV1::Local { worker },
                    };
                    // A replay never adds to the ledger: the slot's entries arrived with its play.
                    let record_ledger = |entries: &[NonNaturalLedgerEntryV1]| {
                        if purpose == SlotPurposeV1::Play {
                            committer.note_local_play_v1(entries);
                            ledger
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner)
                                .extend(entries.iter().cloned());
                        }
                    };
                    let (trajectory, entries, _ex1_record) =
                        match play_slot_v1(collector, &play, index) {
                            Ok(played) => played,
                            Err((collection_error, entries)) => {
                                record_ledger(&entries);
                                // The failure is also external evidence; the batch fails as in-process.
                                let fail = SubmissionV1 {
                                    slot: index,
                                    generation,
                                    source,
                                    kind: SubmissionKindV1::Fail {
                                        ledger_sha256: ledger_sha256(&entries),
                                        reason: collection_error.clone(),
                                    },
                                };
                                let _ = committer.submit_v1(&fail, None, None, entries);
                                return Err(collection_error);
                            }
                        };
                    record_ledger(&entries);
                    let SealedSlotRecordV1 { bytes, uniform, .. } = seal_slot_record_v1(
                        collector,
                        &trajectory,
                        index,
                        trajectory_format,
                        record_envelope,
                    )?;
                    let identity = SlotIdentityV1 {
                        behavior_sha256: state_hash.clone(),
                        payload_sha256: hex(&Sha256::digest(bytes.as_slice())),
                        attempt: entries.len() as u32,
                        ledger_sha256: ledger_sha256(&entries),
                    };
                    let submission = SubmissionV1 {
                        slot: index,
                        generation,
                        source,
                        kind: SubmissionKindV1::Record(identity),
                    };
                    let offered = (purpose == SlotPurposeV1::Play).then_some(trajectory);
                    #[cfg(test)]
                    let fault = (purpose == SlotPurposeV1::Play)
                        .then(|| c4_fault_for_test_v1(episode.seed))
                        .flatten();
                    #[cfg(test)]
                    let mut fault_failure = match fault {
                        Some(kind) if kind.before_v1() => {
                            kind.submit_v1(committer, &submission, &bytes)?
                        }
                        _ => None,
                    };
                    let outcome =
                        committer.submit_v1(&submission, Some(&bytes), offered, entries)?;
                    #[cfg(test)]
                    if let Some(kind) = fault.filter(|kind| !kind.before_v1()) {
                        fault_failure = kind.submit_v1(committer, &submission, &bytes)?;
                    }
                    #[cfg(test)]
                    if let Some(reason) = fault_failure {
                        return Err(reason);
                    }
                    match outcome.decision {
                        IngestDecisionV1::Publish => Ok(Some((
                            outcome.pin.ok_or("a published slot has its pin")?,
                            None::<PinnedFileV1>,
                            uniform,
                        ))),
                        IngestDecisionV1::AlreadyCommitted => Ok(None),
                        // The batch already failed; the worker that failed it reports why.
                        IngestDecisionV1::EvidenceOnly => Ok(None),
                        other => Err(format!("slot {index}: {other:?}")),
                    }
                },
                trajectory_parse_ahead_v1::start_helper_v1,
                &runner_remote,
            );
            if let Some((remote, batch, _)) = &remote {
                remote.receiver.close_batch_v1(batch);
            }
            played
        });
        // Every slot's pin comes from the commit path; a local play adds its uniform counts.
        played.and_then(|(local, timings)| {
            let pins = committer
                .pins_in_slot_order_v1()
                .ok_or("a pooled batch ended with a slot missing")?;
            let outputs = pins
                .into_iter()
                .zip(local)
                .map(|(pin, played)| {
                    (
                        pin,
                        None::<PinnedFileV1>,
                        played.and_then(|(_, _, uniform)| uniform),
                    )
                })
                .collect();
            Ok((outputs, timings))
        })
    } else {
        ordered_parallel_jobs_scheduled_v1(
            contexts,
            &schedule,
            |collector, index| {
                let episode = &episodes[index];
                eprintln!(
                    "collect parallel episode {}/{} {}",
                    index + 1,
                    episodes.len(),
                    episode.id
                );
                let (trajectory, entries, ex1_record) = play_slot_v1(collector, &play, index)
                    .map_err(|(collection_error, entries)| {
                        ledger
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .extend(entries);
                        collection_error
                    })?;
                ledger
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend(entries);
                // Publish directly from each private worker. The published bytes,
                // at most one batch of them, are kept with the trajectory they were
                // serialized from for validation and the update
                // (`trajectory_parse_ahead_v1`). A record envelope seals exactly
                // the serialized bytes (`record_envelope_v1`), and the sealed
                // bytes are the published and offered ones.
                let SealedSlotRecordV1 {
                    name,
                    bytes,
                    uniform,
                } = seal_slot_record_v1(
                    collector,
                    &trajectory,
                    index,
                    trajectory_format,
                    record_envelope,
                )?;
                let pin = publish_json_shared_v1(&output_directory, &name, &bytes)?;
                trajectory_parse_ahead_v1::offer_serialized_v1(&pin.sha256, bytes, trajectory)?;
                let ex1_pin = ex1_record
                    .map(|record| {
                        let ex1_name = format!("ex1-{index:04}.json");
                        let ex1_bytes = std::sync::Arc::new(
                            record_envelope
                                .seal_owned_v1(serialize_json_v1(&ex1_name, &record)?)?,
                        );
                        publish_json_shared_v1(&output_directory, &ex1_name, &ex1_bytes)
                    })
                    .transpose()?;
                Ok((pin, ex1_pin, uniform))
            },
            trajectory_parse_ahead_v1::start_helper_v1,
        )
    };
    let local_entries = ledger
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // The collection receipt, given the outputs and the ledger's pin (both backends).
    let receipt = |outputs: Vec<(
        PinnedFileV1,
        Option<PinnedFileV1>,
        Option<crate::encoder_checked_uniform_v1::UniformSelectionCountsV1>,
    )>,
                   worker_timings: Vec<WorkerTimingV1>,
                   ledger_pin: Option<PinnedFileV1>|
     -> Result<Value, String> {
        let mut ex1_outputs: Vec<Option<PinnedFileV1>> = Vec::with_capacity(outputs.len());
        let mut uniform_outputs = Vec::with_capacity(outputs.len());
        let outputs: Vec<PinnedFileV1> = outputs
            .into_iter()
            .map(|(pin, ex1_pin, uniform)| {
                ex1_outputs.push(ex1_pin);
                uniform_outputs.push(uniform);
                pin
            })
            .collect();
        let mut result = json!({
            "schema":"mtg-kernel-expanded-deck-collection/v1",
            "complete":true,
            "source":source,
            "behavior_state_sha256":state_hash,
            "trajectories":outputs,
            "collection_backend":"native-cpu-parallel-episodes-v1",
            "collection_workers_requested":workers,
            "collection_workers_started":worker_count,
            "collection_initialization_seconds":initialization_seconds,
            "collection_elapsed_seconds":started.elapsed().as_secs_f64(),
            "collection_worker_timings":worker_timings,
        });
        collection_sampler.record_v1(&mut result);
        if collection_sampler.is_encoder_checked_uniform_v1() {
            result["uniform_selection"] = uniform_selection_record_v1(uniform_outputs)?;
        }
        training_math.record_v1(&mut result);
        if let Some(record) = &input_contract {
            result["input_contract"] = json!(record);
        }
        if let Some(pin) = ledger_pin {
            result["non_natural_ledger"] = json!(pin);
        }
        if let Some(options) = &ex1 {
            let episodes: Vec<PinnedFileV1> = ex1_outputs.into_iter().flatten().collect();
            result["ex1"] = json!({"options":options,"episodes":episodes});
        }
        Ok(result)
    };
    if let (Some(committer), Some(config)) = (committer, pooled) {
        // Pooled (M1b revision 4 §4.8): the batch's ledger is published by exactly one of the
        // committer's two transitions. A failure goes through the failure transition (frozen
        // ledger, then the stop); success through the seal transition (ledger, fraction cap,
        // `collection.json`, seal), after which the batch waits for its commit gate (§7.3).
        let (outputs, worker_timings) = match collection_result {
            Ok(done) => done,
            Err(error) => {
                committer.fail_with_v1(&error)?;
                return Err(error);
            }
        };
        let result = committer.seal_with_v1(|ledger_pin| {
            let result = receipt(outputs, worker_timings, ledger_pin)?;
            publish_json(&output_directory, "collection.json", &result)?;
            Ok(result)
        })?;
        config.hold_sealed_v1(committer);
        return Ok(result);
    }
    let mut ledger_entries = local_entries;
    ledger_entries.sort_by_key(|entry| (entry.slot, entry.attempt));
    let failed_slots: BTreeSet<usize> = ledger_entries.iter().map(|entry| entry.slot).collect();
    let failed_fraction = failed_slots.len() as f32 / episodes.len() as f32;
    let non_natural_ledger_pin = if max_non_natural_episode_fraction > 0.0 {
        let document = NonNaturalLedgerV1 {
            schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
            entries: ledger_entries,
        };
        Some(publish_json(
            &output_directory,
            "non-natural.json",
            &document,
        )?)
    } else {
        None
    };
    let (outputs, worker_timings) = collection_result?;
    if max_non_natural_episode_fraction > 0.0 {
        ensure(
            failed_fraction <= max_non_natural_episode_fraction,
            &format!(
                "non-natural episode fraction {failed_fraction} exceeds the configured maximum \
                 {max_non_natural_episode_fraction}"
            ),
        )?;
    }
    let result = receipt(outputs, worker_timings, non_natural_ledger_pin)?;
    publish_json(&output_directory, "collection.json", &result)?;
    Ok(result)
}

/// The collection receipt's `uniform_selection` member: each published
/// game's checked and selected decisions by chair, in schedule order, and
/// their sum. Every game must carry its counts.
fn uniform_selection_record_v1(
    episodes: Vec<Option<crate::encoder_checked_uniform_v1::UniformSelectionCountsV1>>,
) -> Result<Value, String> {
    let episodes = episodes
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or("an encoder-checked uniform game is missing its counts")?;
    let mut total = crate::encoder_checked_uniform_v1::UniformSelectionCountsV1::default();
    for counts in &episodes {
        ensure(
            counts.every_selection_checked_v1(),
            "an encoder-checked uniform game has an unchecked selection",
        )?;
        total = total.checked_add_v1(counts)?;
    }
    Ok(json!({
        "selector": crate::encoder_checked_uniform_v1::ENCODER_CHECKED_UNIFORM_SELECTOR_VERSION_V1,
        "episodes": episodes,
        "total": total,
    }))
}

/// A voiding worker: its collector and a pristine fork to recover from.
struct VoidingCollectorV1 {
    collector: CollectorV1,
    pristine: FrozenPlayPolicyV1,
}

/// Everything `collect_parallel_v1` prepared, for the T15 voiding path.
struct VoidingRunV1<'a> {
    source: &'a ExpandedModelSourceV1,
    episodes: &'a [ExpandedEpisodeV1],
    workers: usize,
    worker_count: usize,
    max_non_natural_episode_fraction: f32,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    record_envelope: RecordEnvelopeV1,
    trajectory_format: TrajectoryRecordFormatV1,
    voids: &'a EncoderRefusalVoidsCommandV1,
    output_directory: &'a Path,
    contexts: Vec<CollectorV1>,
    schedule: &'a [usize],
    learner: &'a ExpandedSeatBehaviorV1,
    state_hash: &'a str,
    input_contract: Option<&'a no_state_digest_v1::InputContractRecordV1>,
    verified_sources: &'a [ExpandedModelSourceV1],
    started: Instant,
    initialization_seconds: f64,
}

/// T15 collection (`encoder_refusal_voids_v1`): every slot runs to its end
/// and returns its outcome as a value (a panic becomes that slot's fatal
/// outcome and the worker continues on a fresh fork), so the ledgers, the
/// published episodes and the stop are the same at every worker count. The
/// ledgers are published first, then exactly one of `collection-stop.json`
/// (the lowest failing slot, else the first cap crossed) or
/// `collection.json`.
fn collect_parallel_voiding_v1(run: VoidingRunV1<'_>) -> Result<Value, String> {
    use super::encoder_refusal_voids_v1::{
        collection_stop_v1, publish_stop_v1, void_summary_v1, CollectionStopReasonV1,
        EncoderRefusalVoidLedgerV1, SlotFailureV1, VoidingSlotV1,
        ENCODER_REFUSAL_VOID_LEDGER_FILE_V1, ENCODER_REFUSAL_VOID_LEDGER_SCHEMA_V1,
    };
    let VoidingRunV1 {
        source,
        episodes,
        workers,
        worker_count,
        max_non_natural_episode_fraction,
        collection_sampler,
        training_math,
        record_envelope,
        trajectory_format,
        voids,
        output_directory,
        contexts,
        schedule,
        learner,
        state_hash,
        input_contract,
        verified_sources,
        started,
        initialization_seconds,
    } = run;
    let non_natural: Mutex<Vec<NonNaturalLedgerEntryV1>> = Mutex::new(Vec::new());
    let void_entries = Mutex::new(Vec::new());
    let failures: Mutex<BTreeMap<usize, SlotFailureV1>> = Mutex::new(BTreeMap::new());
    // Each worker keeps a pristine fork to replace its policies after a panic.
    let workers_state = contexts
        .into_iter()
        .map(|collector| {
            Ok(VoidingCollectorV1 {
                pristine: collector.policy.fork_for_collection_v3()?,
                collector,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let collection_result = ordered_parallel_jobs_scheduled_v1(
        workers_state,
        schedule,
        |worker: &mut VoidingCollectorV1, index| {
            let episode = &episodes[index];
            eprintln!(
                "collect parallel episode {}/{} {}",
                index + 1,
                episodes.len(),
                episode.id
            );
            let fatal = |text: String| SlotFailureV1 {
                reason: CollectionStopReasonV1::OtherFatal,
                text,
            };
            let collector = &mut worker.collector;
            let played = catch_unwind(AssertUnwindSafe(|| -> Result<VoidingSlotV1, String> {
                if episode.opponent.as_ref() == Some(source)
                    && !collector.opponent_cache.contains(source)
                {
                    collector.opponent_cache.insert(LoadedOpponentV1 {
                        policy: collector
                            .policy
                            .fork_for_collection_v3()?
                            .with_legacy_collection_sampler_v1(),
                        behavior: learner.clone(),
                    });
                }
                let opponent = episode
                    .opponent
                    .as_ref()
                    .map(|opponent| collector.opponent_cache.load(opponent))
                    .transpose()?;
                Ok(super::collect_slot_voiding_v1(
                    &mut collector.policy,
                    learner,
                    opponent,
                    episode,
                    index,
                    max_non_natural_episode_fraction,
                    &voids.config,
                    trajectory_format.omits_opponent_tensors(),
                ))
            }));
            let mut slot = match played {
                Ok(Ok(slot)) => slot,
                Ok(Err(error)) => VoidingSlotV1 {
                    result: Err(fatal(error)),
                    non_natural: Vec::new(),
                    voids: Vec::new(),
                    panicked: false,
                },
                Err(payload) => VoidingSlotV1 {
                    result: Err(fatal(format!(
                        "episode {index}: worker panicked: {}",
                        super::encoder_refusal_voids_v1::panic_message_v1(payload.as_ref())
                    ))),
                    non_natural: Vec::new(),
                    voids: Vec::new(),
                    panicked: true,
                },
            };
            if slot.panicked {
                // The worker continues from its pristine fork and a new cache.
                match worker.pristine.fork_for_collection_v3() {
                    Ok(policy) => worker.collector.policy = policy,
                    Err(error) => {
                        let text = match &slot.result {
                            Err(failure) => format!("{}; {error}", failure.text),
                            Ok(_) => error,
                        };
                        slot.result = Err(fatal(text));
                    }
                }
                worker.collector.opponent_cache =
                    OpponentCacheV1::for_collection(verified_sources.to_vec())
                        .with_training_math_v1(training_math);
            }
            non_natural
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(slot.non_natural);
            void_entries
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .extend(slot.voids);
            // Every outcome, publication included, is a value: a job never
            // cancels its siblings, so the stop does not depend on scheduling.
            let published = slot.result.and_then(|trajectory| {
                let name = format!("episode-{index:04}.json");
                let publish = || -> Result<PinnedFileV1, String> {
                    let raw_bytes = if trajectory_format.is_binary() {
                        super::trajectory_container_v1::encode_v1(&trajectory, trajectory_format)?
                    } else {
                        serialize_json_v1(&name, &trajectory)?
                    };
                    let bytes = std::sync::Arc::new(record_envelope.seal_owned_v1(raw_bytes)?);
                    let pin = publish_json_shared_v1(output_directory, &name, &bytes)?;
                    trajectory_parse_ahead_v1::offer_serialized_v1(&pin.sha256, bytes, trajectory)?;
                    Ok(pin)
                };
                publish().map_err(fatal)
            });
            match published {
                Ok(pin) => Ok(Some(pin)),
                Err(failure) => {
                    failures
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .insert(index, failure);
                    Ok(None)
                }
            }
        },
        trajectory_parse_ahead_v1::start_helper_v1,
    );
    let mut non_natural = non_natural
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    non_natural.sort_by_key(|entry| (entry.slot, entry.attempt));
    let mut void_entries = void_entries
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    void_entries.sort_by_key(|entry| (entry.slot, entry.attempt));
    let failures = failures
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // Ledgers first.
    let non_natural_pin = if max_non_natural_episode_fraction > 0.0 {
        Some(publish_json(
            output_directory,
            "non-natural.json",
            &NonNaturalLedgerV1 {
                schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
                entries: non_natural.clone(),
            },
        )?)
    } else {
        None
    };
    let void_pin = publish_json(
        output_directory,
        ENCODER_REFUSAL_VOID_LEDGER_FILE_V1,
        &EncoderRefusalVoidLedgerV1 {
            schema: ENCODER_REFUSAL_VOID_LEDGER_SCHEMA_V1.into(),
            entries: void_entries.clone(),
        },
    )?;
    super::encoder_refusal_voids_v1::fail_after_ledgers_for_test_v1(output_directory)?;
    let stop = match &collection_result {
        Err(error) => Some((CollectionStopReasonV1::OtherFatal, None, error.clone())),
        Ok(_) => collection_stop_v1(
            voids,
            episodes.len(),
            &failures,
            &void_entries,
            &non_natural,
            max_non_natural_episode_fraction,
        ),
    };
    if let Some((reason, slot, text)) = stop {
        return Err(publish_stop_v1(
            output_directory,
            voids,
            reason,
            slot,
            text,
            episodes.len(),
            &void_entries,
            &non_natural,
            &void_pin,
            non_natural_pin.as_ref(),
        ));
    }
    let (outputs, worker_timings) = collection_result?;
    let outputs = outputs
        .into_iter()
        .enumerate()
        .map(|(index, pin)| pin.ok_or_else(|| format!("missing episode {index}")))
        .collect::<Result<Vec<_>, _>>()?;
    let summary = void_summary_v1(voids, episodes, &void_entries, &non_natural)?;
    let mut result = json!({
        "schema":"mtg-kernel-expanded-deck-collection/v1",
        "complete":true,
        "source":source,
        "behavior_state_sha256":state_hash,
        "trajectories":outputs,
        "collection_backend":"native-cpu-parallel-episodes-v1",
        "collection_workers_requested":workers,
        "collection_workers_started":worker_count,
        "collection_initialization_seconds":initialization_seconds,
        "collection_elapsed_seconds":started.elapsed().as_secs_f64(),
        "collection_worker_timings":worker_timings,
    });
    collection_sampler.record_v1(&mut result);
    training_math.record_v1(&mut result);
    if let Some(record) = input_contract {
        result["input_contract"] = json!(record);
    }
    if let Some(pin) = non_natural_pin {
        result["non_natural_ledger"] = json!(pin);
    }
    result["encoder_refusal_voids"] = json!(voids);
    result["encoder_refusal_void_ledger"] = json!(void_pin);
    result["encoder_refusal_attempts"] = json!(void_entries.len());
    result["encoder_refusal_void_summary"] = summary;
    publish_json(output_directory, "collection.json", &result)?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::super::pooled_test_support_v1::{
        loopback_peer_v1, pooled_fixture_v1, pooled_test_config_v1, test_receiver_with_v1,
    };
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn phase1_parallel_jobs_overlap_and_join_in_schedule_order() {
        let barrier = Arc::new(Barrier::new(4));
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let idle = AtomicUsize::new(0);
        let (results, timings) = ordered_parallel_jobs_v1(
            vec![0usize; 4],
            40,
            |seen, index| {
                *seen += 1;
                let concurrent = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(concurrent, Ordering::SeqCst);
                if *seen == 1 {
                    barrier.wait();
                }
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(index * 17)
            },
            || {
                idle.fetch_add(1, Ordering::SeqCst);
            },
        )
        .unwrap();
        assert_eq!(results, (0..40).map(|i| i * 17).collect::<Vec<_>>());
        assert_eq!(idle.load(Ordering::SeqCst), 4);
        assert_eq!(peak.load(Ordering::SeqCst), 4);
        assert_eq!(active.load(Ordering::SeqCst), 0);
        assert_eq!(timings.len(), 4);
        assert_eq!(
            timings.iter().map(|t| t.completed_episodes).sum::<usize>(),
            40
        );
        assert!(timings.iter().all(|t| t.completed_episodes >= 1));
    }

    #[test]
    fn phase1_parallel_jobs_return_error_and_join_active_workers() {
        let active = AtomicUsize::new(0);
        let barrier = Barrier::new(2);
        let result = ordered_parallel_jobs_v1(
            vec![(); 2],
            20,
            |_, index| {
                active.fetch_add(1, Ordering::SeqCst);
                if index < 2 {
                    barrier.wait();
                }
                active.fetch_sub(1, Ordering::SeqCst);
                if index == 0 {
                    Err("deliberate failure".to_string())
                } else {
                    Ok(index)
                }
            },
            // The other worker may run out of jobs before the failure is
            // visible to it; idle work then starts and must not disturb the
            // reported error.
            || (),
        );
        assert!(result.unwrap_err().contains("deliberate failure"));
        assert_eq!(active.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn phase1_parallel_jobs_convert_panic_to_failure() {
        let result = ordered_parallel_jobs_v1(
            vec![(); 2],
            4,
            |_, index| {
                assert_ne!(index, 0, "deliberate panic");
                Ok(index)
            },
            || (),
        );
        assert!(result.unwrap_err().contains("worker panicked"));
    }

    #[test]
    fn phase1_parallel_jobs_reject_invalid_dimensions() {
        for (workers, jobs) in [(0, 1), (2, 1), (1, 0)] {
            assert!(
                ordered_parallel_jobs_v1(vec![(); workers], jobs, |_, i| Ok(i), || ()).is_err()
            );
        }
        assert!(validate_collection_workers_v1(0).is_err());
        assert!(validate_collection_workers_v1(1025).is_err());
        assert!(validate_collection_workers_v1(1).is_ok());
        assert!(validate_collection_workers_v1(1024).is_ok());
    }

    #[test]
    fn phase1_parallel_command_preserves_legacy_collection_shape() {
        let source = json!({
            "play_import":{"path":"unused-import.json", "sha256":"a".repeat(64)},
            "feature_transfer":{
                "expected_feature_contract_digest":FEATURE_CONTRACT_DIGEST_V3,
                "expected_feature_encoding_digest":FEATURE_ENCODING_DIGEST_V3
            },
            "checkpoint":null
        });
        let legacy = json!({"mode":"collect", "source":source, "episodes":[],
            "output_directory":"unused-collection"});
        let command: ExpandedTrainingCommandV1 = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(command).unwrap(), legacy);
        let mut parallel = legacy.clone();
        parallel["mode"] = json!("collect_parallel");
        parallel["workers"] = json!(4);
        let command: ExpandedTrainingCommandV1 = serde_json::from_value(parallel.clone()).unwrap();
        assert_eq!(serde_json::to_value(command).unwrap(), parallel);
        let mut invalid = legacy;
        invalid["workers"] = json!(4);
        assert!(serde_json::from_value::<ExpandedTrainingCommandV1>(invalid).is_err());
        parallel.as_object_mut().unwrap().remove("workers");
        assert!(serde_json::from_value::<ExpandedTrainingCommandV1>(parallel).is_err());
    }

    /// A five-game parallel collection on two workers under a fresh temporary
    /// root, returning the root and the published trajectory pins.
    fn collect_parallel_for_parse_ahead_test_v1(
        label: &str,
    ) -> (crate::test_temp_dir_v1::TempTestDir, Vec<PinnedFileV1>) {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1(&format!(
            "expanded-collect-parallel-{label}"
        ));
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let deck = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let decks = [deck("Affinity"), deck("Terror")];
        let episodes: Vec<_> = (0..5u64)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("{label}-{index}"),
                seed: 2_026_101_600 + index,
                starting_player: (index % 2) as u8,
                learner_seat: 0,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                registered: decks.clone(),
                selected: decks.clone(),
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        let result = execute_v1(ExpandedTrainingCommandV1::CollectParallel {
            source,
            episodes,
            workers: 2,
            max_non_natural_episode_fraction: 0.0,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: None,
            output_directory: root.join("collect"),
        })
        .unwrap();
        let pins = serde_json::from_value(result["trajectories"].clone()).unwrap();
        (root, pins)
    }

    /// C4 through the pooled backend (E3 design v5 §7.4, §7.8): every open-batch failure
    /// follows the in-process tolerance rules. Two workers lease slots 0 and 1 first, so slot 1,
    /// which ends non-natural once at tolerance on and is retried, is always played before slot 2,
    /// which carries the failure; every worker finishes its slot before the tail publishes, so
    /// the ledger known at the failure is fixed.
    /// - **On:** C1, C2, C3(a), C3(b), a retry-exhausted slot and the fraction cap at seal each
    ///   publish `non-natural.json`, sorted by (slot, attempt), before the error. The cases with
    ///   an in-process counterpart give its error and its ledger byte for byte, and an admitted
    ///   batch gives the in-process store.
    /// - **Off:** C1, C2, C3(a), C3(b) and a first attempt that ends non-natural fail with no
    ///   ledger. That dispatch stops is the runner's own test,
    ///   `a_failed_slot_stops_new_leases_in_the_pooled_runner`.
    #[test]
    fn c4_pooled_open_batch_failures_follow_the_in_process_tolerance_rules() {
        use super::super::pooled_journal_v1::read_journal_v1;
        use crate::pooled_store_exactness_v1::{compare_stores_v1, StoreV1};
        let (root, source, episodes) = pooled_fixture_v1("pooled-c4", 6, 2_026_120_200);
        let retried = episodes[1].seed;
        let failing = episodes[2].clone();
        let exhausted = [
            failing.seed,
            derived_retry_seed_v1(&failing.id, failing.seed, 1),
            derived_retry_seed_v1(&failing.id, failing.seed, 2),
        ];
        let run = |dir: &str, tolerance: f32, pooled: bool| {
            let (config, journal) =
                pooled_test_config_v1(&root.join(format!("{dir}.{pooled}.journal")), "pooled-c4");
            let result = collect_parallel_v1(
                source.clone(),
                episodes.clone(),
                2,
                tolerance,
                CollectionSamplerV1::Legacy,
                TrainingMathV1::PlatformLibm,
                None,
                Default::default(),
                Default::default(),
                None,
                root.join(dir),
                None,
                pooled.then_some(&config),
            );
            (result, config, journal)
        };
        let both = |label: &str, tolerance: f32| {
            [("in-process", false), ("pooled", true)]
                .map(|(backend, pooled)| run(&format!("{label}-{backend}"), tolerance, pooled).0)
        };
        let with_fault = |suffix: &str, tolerance: f32| {
            C4FaultV1::ALL.map(|kind| {
                set_c4_fault_for_test_v1(failing.seed, Some(kind));
                let dir = format!("{kind:?}-{suffix}");
                let (result, _, journal) = run(&dir, tolerance, true);
                set_c4_fault_for_test_v1(failing.seed, None);
                (kind, dir, result, journal)
            })
        };
        set_force_non_natural_seeds_for_test_v1([retried]);
        let (admitted_in_process, ..) = run("collect", 0.5, false);
        let moved = fs::rename(root.join("collect"), root.join("collect-in-process"));
        let (admitted_pooled, admitted_config, _) = run("collect", 0.5, true);
        let capped = both("capped", 0.1);
        set_force_non_natural_seeds_for_test_v1(exhausted);
        let retry_exhausted = both("exhausted", 0.5);
        clear_force_non_natural_seeds_for_test_v1(exhausted);
        let faulted_on = with_fault("on", 0.5);
        let first_attempt_off = both("off", 0.0);
        clear_force_non_natural_seeds_for_test_v1([retried]);
        let faulted_off = with_fault("off", 0.0);

        let dir = |name: &str| root.join(name);
        let ledger = |name: &str| fs::read(dir(name).join("non-natural.json")).ok();
        let entries = |name: &str| -> Vec<(u64, u64)> {
            let document: Value = serde_json::from_slice(&ledger(name).unwrap()).unwrap();
            document["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| {
                    (
                        entry["slot"].as_u64().unwrap(),
                        entry["attempt"].as_u64().unwrap(),
                    )
                })
                .collect()
        };
        // Which worker played the failing slot is scheduling, not identity.
        let cause = |error: String| match error.strip_prefix("collector ") {
            Some(rest) => rest
                .split_once(", ")
                .map_or(error.clone(), |(_, tail)| tail.into()),
            None => error,
        };
        // Admitted: the pooled store is the in-process one, sealed and committed by the gate.
        moved.unwrap();
        admitted_in_process.unwrap();
        assert!(admitted_pooled.unwrap()["non_natural_ledger"].is_object());
        let comparison = compare_stores_v1(
            &StoreV1 {
                directory: dir("collect-in-process"),
                provenance: None,
            },
            &StoreV1 {
                directory: dir("collect"),
                provenance: None,
            },
            &dir("collect"),
        )
        .unwrap();
        assert!(comparison.passed(), "{:?}", comparison.differences);
        admitted_config.publish_complete_v1(0, || Ok(())).unwrap();
        // The fraction cap at seal and a retry-exhausted slot: the in-process error and ledger.
        for (label, [in_process, pooled], expected) in [
            ("capped", capped, vec![(1, 1)]),
            (
                "exhausted",
                retry_exhausted,
                vec![(1, 1), (2, 1), (2, 2), (2, 3)],
            ),
        ] {
            let error = cause(pooled.unwrap_err());
            assert_eq!(cause(in_process.unwrap_err()), error, "{label}");
            let name = format!("{label}-pooled");
            assert_eq!(
                ledger(&format!("{label}-in-process")),
                ledger(&name),
                "{label}"
            );
            assert_eq!(entries(&name), expected, "{label}");
            assert!(!dir(&name).join("collection.json").exists(), "{label}");
        }
        // A first attempt that ends non-natural, at tolerance off: the in-process error at once.
        let [in_process, pooled] = first_attempt_off;
        assert_eq!(cause(in_process.unwrap_err()), cause(pooled.unwrap_err()));
        for name in ["off-in-process", "off-pooled"] {
            assert!(ledger(name).is_none(), "{name}: no ledger at tolerance off");
            assert!(!dir(name).join("collection.json").exists(), "{name}");
        }
        // C1, C2, C3(a) and C3(b): the ledger by tolerance, the failure receipt and the first
        // identity standing.
        let correct = fs::read(dir("collect").join("episode-0002.json")).unwrap();
        let on_ledger = ledger("capped-in-process");
        assert!(on_ledger.is_some());
        for (expected_ledger, runs) in [(on_ledger, faulted_on), (None, faulted_off)] {
            for (kind, name, result, journal) in runs {
                let error = result.unwrap_err();
                let expected_cause = match kind {
                    C4FaultV1::ConflictAfter | C4FaultV1::ConflictBefore => {
                        "conflicting identities"
                    }
                    C4FaultV1::FailBefore | C4FaultV1::FailAfter => "FAIL from generation",
                };
                assert!(error.contains(expected_cause), "{name}: {error}");
                assert_eq!(
                    ledger(&name),
                    expected_ledger,
                    "{name}: the ledger by tolerance"
                );
                let slot_two = fs::read(dir(&name).join("episode-0002.json")).ok();
                match kind {
                    C4FaultV1::ConflictAfter | C4FaultV1::FailAfter => {
                        assert_eq!(slot_two.as_ref(), Some(&correct), "{name}")
                    }
                    C4FaultV1::ConflictBefore => assert!(
                        slot_two.is_some_and(|bytes| bytes != correct),
                        "{name}: the first identity stands"
                    ),
                    C4FaultV1::FailBefore => assert!(
                        slot_two.is_none(),
                        "{name}: a record after the FAIL is evidence only"
                    ),
                }
                assert!(!dir(&name).join("collection.json").exists(), "{name}");
                let (records, _) = read_journal_v1(&journal).unwrap();
                assert!(
                    records
                        .iter()
                        .any(|r| r["kind"] == "batch_failed" && r["slot"] == 2),
                    "{name}: the failure receipt"
                );
            }
        }
    }

    /// C4's "new dispatch stops", at the pooled runner (E3 design v5 §7.8): once a slot fails, no
    /// worker leases another. Two workers and eight slots of 30 ms each; slot 2 fails at once, so
    /// only a slot leased before the failure (slot 3 at most) can still be played.
    #[test]
    fn a_failed_slot_stops_new_leases_in_the_pooled_runner() {
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("pooled-runner-dispatch");
        let (config, _) = pooled_test_config_v1(&root.join("journal"), "pooled-runner-dispatch");
        let committer = super::super::pooled_commit_v1::BatchCommitterV1::open_v1(
            0,
            &root.join("collect"),
            8,
            7,
            std::sync::Arc::clone(&config.journal),
            std::sync::Arc::clone(&config.run_stop),
            0.0,
        )
        .unwrap();
        let played = Mutex::new(Vec::new());
        let result = pooled_parallel_jobs_v1(
            vec![(), ()],
            8,
            &committer,
            std::time::Duration::from_secs(600),
            |_context: &mut (),
             _worker: usize,
             index: usize,
             _generation: u64,
             _purpose: SlotPurposeV1| {
                played.lock().unwrap().push(index);
                if index == 2 {
                    return Err("slot 2 failed".to_string());
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
                Ok(None::<()>)
            },
            || {},
            &PooledRunnerRemoteV1::local_only_v1(),
        );
        let error = result.unwrap_err();
        assert!(error.contains("episode 2: slot 2 failed"), "{error}");
        let played = played.into_inner().unwrap();
        assert!(played.contains(&2));
        assert!(played.iter().all(|&index| index <= 3), "{played:?}");
    }

    /// The pooled backend at 0% remote share (E3 design v5 §5.2, the M1a exit): the same
    /// collection through the pooled runner, at the same logical root, publishes byte-identical
    /// trajectories and a collection receipt equal to the in-process run's in every deterministic
    /// member, with every pin resolving, and journals one identity per slot outside the store.
    #[test]
    fn pooled_collection_matches_the_in_process_collection_at_zero_remote_share() {
        pooled_zero_remote_exit_v1("pooled-zero-remote", 5, 2_026_120_100, 2);
    }

    /// The M1a exit once at B120 (build plan §4), on x86: the desktop, or a CI-built binary on a
    /// node under its rules.
    #[test]
    #[ignore = "root-owned qualification: 240 native games, the M1a exit at B120 on x86"]
    fn pooled_collection_matches_the_in_process_collection_at_zero_remote_share_b120() {
        pooled_zero_remote_exit_v1("pooled-zero-remote-b120", 120, 2_026_120_300, 4);
    }

    fn pooled_zero_remote_exit_v1(label: &str, count: u64, seed_base: u64, workers: usize) {
        use super::super::pooled_journal_v1::read_journal_v1;
        use super::super::pooled_stream_v1::PooledConfigV1;
        use crate::pooled_store_exactness_v1::{compare_stores_v1, StoreV1};
        let (root, source, episodes) = pooled_fixture_v1(label, count, seed_base);
        let collect = root.join("collect");
        let run = |pooled: Option<&PooledConfigV1>| {
            collect_parallel_v1(
                source.clone(),
                episodes.clone(),
                workers,
                0.0,
                CollectionSamplerV1::Legacy,
                TrainingMathV1::PlatformLibm,
                None,
                Default::default(),
                Default::default(),
                None,
                collect.clone(),
                None,
                pooled,
            )
            .unwrap()
        };
        run(None);
        let reference = root.join("collect-in-process");
        fs::rename(&collect, &reference).unwrap();
        let (config, journal_path) = pooled_test_config_v1(&root.join("journal"), label);
        run(Some(&config));
        let comparison = compare_stores_v1(
            &StoreV1 {
                directory: reference,
                provenance: None,
            },
            &StoreV1 {
                directory: collect.clone(),
                provenance: None,
            },
            &collect,
        )
        .unwrap();
        assert!(comparison.passed(), "{:?}", comparison.differences);
        let count = count as usize;
        assert!(
            comparison.files_compared > count,
            "every episode and the collection receipt"
        );
        assert!(
            comparison.pins_resolved >= 2 * count,
            "every trajectory pin, in both stores"
        );
        // Sealed as its receipt was published; the commit gate commits it once (§7.3).
        let mut written = false;
        config
            .publish_complete_v1(0, || {
                written = true;
                Ok(())
            })
            .unwrap();
        assert!(written);
        assert!(
            config.publish_complete_v1(0, || Ok(())).is_err(),
            "a batch commits once"
        );
        let (records, torn) = read_journal_v1(&journal_path).unwrap();
        assert!(!torn);
        let identities = records.iter().filter(|r| r["kind"] == "identity").count();
        assert_eq!(
            identities, count,
            "one identity per slot; the audit replay matched and wrote none"
        );
        let phases: Vec<&str> = records
            .iter()
            .filter_map(|r| r["kind"].as_str())
            .filter(|kind| kind.starts_with("batch_"))
            .collect();
        assert_eq!(phases, ["batch_open", "batch_sealed", "batch_committed"]);
    }

    /// The M1b exit on loopback (E3 design v5 §5.2): with an actor in this process over pipes,
    /// the pooled store at 50% and at 100% remote share equals the in-process store at the same
    /// logical root, and the journal shows which slots the actor played.
    #[test]
    fn pooled_collection_with_a_loopback_actor_matches_the_in_process_collection() {
        pooled_loopback_exit_v1("pooled-loopback", 6, 2_026_120_400, 2, 2);
    }

    /// The M1b process run at B120 (M1b design §6), on x86: the same exit over 120 slots, 360
    /// native games in all (the in-process reference, half and all), in one test process.
    #[test]
    #[ignore = "root-owned qualification: 360 native games, the M1b loopback exit at B120 on x86"]
    fn pooled_collection_with_a_loopback_actor_matches_the_in_process_collection_b120() {
        pooled_loopback_exit_v1("pooled-loopback-b120", 120, 2_026_120_500, 4, 4);
    }

    fn pooled_loopback_exit_v1(
        label: &str,
        count: u64,
        seed_base: u64,
        workers: usize,
        actor_workers: usize,
    ) {
        use super::super::pooled_journal_v1::read_journal_v1;
        use super::super::pooled_receiver_v1::{ReceiverHooksV1, ReceiverSettingsV1};
        use super::super::pooled_stream_v1::{PooledConfigV1, RemotePlayV1};
        use crate::pooled_store_exactness_v1::{compare_stores_v1, StoreV1};
        let (root, source, episodes) = pooled_fixture_v1(label, count, seed_base);
        let started = std::time::Instant::now();
        let run = |config: Option<&PooledConfigV1>| {
            collect_parallel_v1(
                source.clone(),
                episodes.clone(),
                workers,
                0.0,
                CollectionSamplerV1::Legacy,
                TrainingMathV1::PlatformLibm,
                None,
                Default::default(),
                Default::default(),
                None,
                root.join("collect"),
                None,
                config,
            )
        };
        run(None).unwrap();
        eprintln!(
            "{label}: the in-process reference took {:.1} s",
            started.elapsed().as_secs_f64()
        );
        fs::rename(root.join("collect"), root.join("collect-in-process")).unwrap();
        for (share, local_play) in [("half", true), ("all", false)] {
            let share_started = std::time::Instant::now();
            let (config, journal) =
                pooled_test_config_v1(&root.join(format!("{share}.journal")), label);
            // The measured shares (M1b design §6): at half, slot affinity gives the actor exactly
            // the odd slots and the local workers the even ones; at all, local play is off.
            let receiver = test_receiver_with_v1(
                &config,
                &root.join(format!("{share}.journal")),
                ReceiverSettingsV1 {
                    version_wait_ms: 10_000,
                    ..ReceiverSettingsV1::default()
                },
                ReceiverHooksV1 {
                    slot_affinity: local_play.then_some((2, 1)),
                    ..ReceiverHooksV1::default()
                },
            );
            let peer = loopback_peer_v1(&receiver, share, actor_workers);
            let config = config.with_remote_v1(RemotePlayV1 {
                receiver,
                peers: vec![std::sync::Arc::clone(&peer)],
                local_play,
            });
            let result = run(Some(&config));
            peer.close_v1(std::time::Duration::from_secs(5));
            result.unwrap();
            eprintln!(
                "{label} {share}: the pooled collection took {:.1} s",
                share_started.elapsed().as_secs_f64()
            );
            let comparison = compare_stores_v1(
                &StoreV1 {
                    directory: root.join("collect-in-process"),
                    provenance: None,
                },
                &StoreV1 {
                    directory: root.join("collect"),
                    provenance: None,
                },
                &root.join("collect"),
            )
            .unwrap();
            assert!(
                comparison.passed(),
                "{label} {share}: {:?}",
                comparison.differences
            );
            let (records, torn) = read_journal_v1(&journal).unwrap();
            assert!(!torn);
            let remote = records
                .iter()
                .filter(|r| {
                    r["kind"] == "identity"
                        && r["source"]
                            .as_str()
                            .is_some_and(|source| source.starts_with("Remote"))
                })
                .count();
            let count = count as usize;
            eprintln!("{label} {share}: {remote} of {count} slots played by the actor");
            if local_play {
                assert_eq!(
                    remote,
                    count / 2,
                    "{share}: exactly the actor's affinity slots"
                );
            } else {
                assert_eq!(remote, count, "{share}: every slot is the actor's");
            }
            // The commit gate writes a real marker, which the gate then holds to.
            config
                .publish_complete_v1(0, || {
                    publish_json(
                        &root.join("collect"),
                        "complete.json",
                        &json!({"complete": true}),
                    )
                })
                .unwrap();
            assert!(root.join("collect/complete.json").exists());
            fs::rename(root.join("collect"), root.join(format!("collect-{share}"))).unwrap();
        }
    }

    /// Parse-ahead end to end: every trajectory a parallel collection
    /// publishes is offered under its pin and parsed by idle workers, and
    /// validation's fields and the update's reader receive exactly a fresh
    /// parse of the file.
    #[test]
    fn parallel_collection_parses_its_trajectories_ahead_for_both_readers() {
        let (_root, pins) = collect_parallel_for_parse_ahead_test_v1("parse-ahead");
        for pin in &pins {
            trajectory_parse_ahead_v1::wait_until_parsed_for_test_v1(&pin.sha256);
        }
        let read = read_trajectory_batch_v1(&pins, 2).unwrap();
        for (pin, trajectory) in pins.iter().zip(&read) {
            let bytes = fs::read(&pin.path).unwrap();
            let fresh: ExpandedTrajectoryV1 = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                serde_json::to_vec(trajectory).unwrap(),
                serde_json::to_vec(&fresh).unwrap()
            );
            let document: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(
                take_collection_fields_v1(&pin.sha256, &bytes),
                Some(CollectionTrajectoryFieldsV1::of_document_v1(&document))
            );
            assert_eq!(
                trajectory_parse_ahead_v1::served_for_test_v1(&pin.sha256),
                [true, true]
            );
        }
    }

    /// Stage 1's failure-order check for parse-ahead (collab actor-learner
    /// design v1, section 2.6): a trajectory changed after it was parsed
    /// ahead fails the update's reader with exactly the error the reader
    /// gives without parse-ahead, since the pin check comes first; the held
    /// parse is never handed to a reader of other bytes; and once the
    /// published bytes are back, it is served to them.
    #[test]
    fn a_trajectory_changed_after_its_parse_ahead_fails_its_readers_as_before() {
        let (_root, pins) = collect_parallel_for_parse_ahead_test_v1("parse-ahead-changed");
        for pin in &pins {
            trajectory_parse_ahead_v1::wait_until_parsed_for_test_v1(&pin.sha256);
        }
        let original = fs::read(&pins[1].path).unwrap();
        let mut changed = original.clone();
        let middle = changed.len() / 2;
        changed[middle] ^= 1;
        fs::write(&pins[1].path, &changed).unwrap();
        // The pin check's error, which the two-worker reader reports with the
        // file's position, as it did before parse-ahead.
        let expected = format!(
            "preparation group 1: {}",
            read_pinned_bytes(&pins[1]).unwrap_err()
        );
        assert_eq!(read_trajectory_batch_v1(&pins, 2).unwrap_err(), expected);
        assert_eq!(take_collection_fields_v1(&pins[1].sha256, &changed), None);
        assert_eq!(
            trajectory_parse_ahead_v1::served_for_test_v1(&pins[1].sha256),
            [false, false]
        );
        fs::write(&pins[1].path, &original).unwrap();
        let read = read_trajectory_batch_v1(&pins, 2).unwrap();
        let fresh: ExpandedTrajectoryV1 = serde_json::from_slice(&original).unwrap();
        assert_eq!(
            serde_json::to_vec(&read[1]).unwrap(),
            serde_json::to_vec(&fresh).unwrap()
        );
        assert_eq!(
            trajectory_parse_ahead_v1::served_for_test_v1(&pins[1].sha256),
            [false, true]
        );
    }

    /// Current-self episodes on two workers under collection caches that keep
    /// nothing (0 entries) or whose budget is below one fork: each worker's
    /// fork goes to the transient slot and is served from there, and every
    /// trajectory is byte-identical to the default limits'.
    #[test]
    fn parallel_current_self_collection_matches_under_zero_and_sub_fork_cache_limits() {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("expanded-collect-parallel-tiny");
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let deck = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let decks = [deck("Affinity"), deck("Terror")];
        let episodes: Vec<_> = (0..4u64)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("tiny-cache-{index}"),
                seed: 2_026_111_600 + index,
                starting_player: (index % 2) as u8,
                learner_seat: (index % 2) as u8,
                opponent: Some(source.clone()),
                opponent_kind: None,
                opponent_search: None,
                registered: decks.clone(),
                selected: decks.clone(),
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        // A trajectory names its sources, not its output directory, so
        // collections into separate directories can match byte for byte.
        let collect = |label: &str| -> Vec<Vec<u8>> {
            let result = execute_v1(ExpandedTrainingCommandV1::CollectParallel {
                source: source.clone(),
                episodes: episodes.clone(),
                workers: 2,
                max_non_natural_episode_fraction: 0.0,
                collection_sampler: CollectionSamplerV1::Legacy,
                training_math: TrainingMathV1::PlatformLibm,
                ex1: None,
                record_envelope: Default::default(),
                trajectory_format: Default::default(),
                encoder_refusal_voids: None,
                output_directory: root.join(label),
            })
            .unwrap();
            let pins: Vec<PinnedFileV1> =
                serde_json::from_value(result["trajectories"].clone()).unwrap();
            pins.iter()
                .map(|pin| fs::read(&pin.path).unwrap())
                .collect()
        };
        // The collector caches are built on this thread and used on the
        // workers'; the shared count of their transient-slot serves shows the
        // limits reached them: each episode's fork is refused and then served
        // from the slot.
        let limited = |entries: usize, budget_bytes: usize, label: &str| {
            super::super::with_collection_opponent_cache_limits_for_test_v1(
                entries,
                budget_bytes,
                || super::super::count_collection_transient_hits_for_test_v1(|| collect(label)),
            )
        };
        let (reference, reference_transient_hits) =
            super::super::count_collection_transient_hits_for_test_v1(|| collect("default"));
        assert_eq!(reference.len(), episodes.len());
        assert_eq!(reference_transient_hits, 0);
        let (zero_entries, zero_entries_transient_hits) = limited(0, 256 << 20, "zero-entries");
        assert_eq!(zero_entries, reference);
        assert_eq!(zero_entries_transient_hits, episodes.len() as u64);
        let (sub_fork_budget, sub_fork_transient_hits) = limited(8, 1024, "sub-fork-budget");
        assert_eq!(sub_fork_budget, reference);
        assert_eq!(sub_fork_transient_hits, episodes.len() as u64);
    }

    /// Mirrors `expanded_deck_training_v1::tests::
    /// execute_v1_collect_writes_ledger_records_its_hash_and_enforces_the_fraction_cap`
    /// through the parallel path specifically: there, ledger entries reach
    /// disk through a `Mutex`-guarded side channel (see `collect_parallel_v1`'s
    /// doc comment on `ledger`) instead of a plain `Vec` accumulated by a
    /// single thread, since workers run concurrently.
    #[test]
    fn phase1_parallel_tolerant_collection_ledgers_and_enforces_the_fraction_cap() {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
        let root =
            crate::test_temp_dir_v1::TempTestDir::new_v1("expanded-collect-parallel-tolerant");
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let deck = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let decks = [deck("Affinity"), deck("Terror")];
        let episodes: Vec<_> = (0..4u64)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("tolerant-parallel-{index}"),
                seed: 2_026_091_900 + index,
                starting_player: (index % 2) as u8,
                learner_seat: 0,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                registered: decks.clone(),
                selected: decks.clone(),
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();

        // One slot fails its original attempt; a generous fraction budget
        // (1 of 4 = 0.25, budget 0.5) admits the retried result.
        set_force_non_natural_seeds_for_test_v1([episodes[1].seed]);
        let result = execute_v1(ExpandedTrainingCommandV1::CollectParallel {
            source: source.clone(),
            episodes: episodes.clone(),
            workers: 2,
            max_non_natural_episode_fraction: 0.5,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: None,
            output_directory: root.join("collect-admitted"),
        });
        clear_force_non_natural_seeds_for_test_v1([episodes[1].seed]);
        let result = result.unwrap();
        let trajectories = result["trajectories"].as_array().unwrap();
        assert_eq!(
            trajectories.len(),
            episodes.len(),
            "counts of actual completed work: exactly one trajectory per slot"
        );
        let ledger_pin: PinnedFileV1 =
            serde_json::from_value(result["non_natural_ledger"].clone()).unwrap();
        let ledger_document: Value = read_pinned(&ledger_pin).unwrap();
        let entries = ledger_document["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["slot"], 1);
        assert_eq!(entries[0]["seed"], episodes[1].seed);

        // Same setup, but a fraction budget too tight for even one failed
        // slot out of four must abort, with the ledger still preserved.
        let forced_seed = episodes[1].seed;
        set_force_non_natural_seeds_for_test_v1([forced_seed]);
        let error = execute_v1(ExpandedTrainingCommandV1::CollectParallel {
            source,
            episodes,
            workers: 2,
            max_non_natural_episode_fraction: 0.1,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: None,
            output_directory: root.join("collect-fraction-capped"),
        })
        .unwrap_err();
        clear_force_non_natural_seeds_for_test_v1([forced_seed]);
        assert!(
            error.contains("non-natural episode fraction"),
            "got: {error}"
        );
        assert!(
            root.join("collect-fraction-capped/non-natural.json")
                .exists(),
            "the ledger must be preserved on disk even though the fraction cap aborted the run"
        );
    }

    /// Real complete games, deliberately opt-in because these exercise native
    /// engine compute. This is a deterministic collection check, not strength.
    #[test]
    #[ignore = "root-owned native qualification: four Burn mirror games at workers 1, 2 and 4"]
    fn phase1_parallel_real_episodes_match_serial() {
        let template = FrozenPlayPolicyV1::training_fixture_v3();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: "fixture-only-import.json".into(),
                sha256: "a".repeat(64),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let mut model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        model
            .replace_parameter_snapshot_v1(&template.training_parameters_v3())
            .unwrap();
        let state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            identity: inference_identity_v1(&source, &template, &state).unwrap(),
            source: source.clone(),
        };
        drop(state);
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episodes: Vec<_> = (0..4)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("phase1-parallel-fixture-{index}"),
                seed: 2_026_091_301 + index,
                starting_player: (index % 2) as u8,
                learner_seat: (index % 2) as u8,
                // Exercise common-model self-play and a separately owned
                // policy for the other physical seat with the same weights.
                opponent: (index >= 2).then(|| source.clone()),
                opponent_kind: None,
                opponent_search: None,
                registered: [deck.clone(), deck.clone()],
                selected: [deck.clone(), deck.clone()],
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        let context = || {
            (
                template.fork_for_collection_v3().unwrap(),
                LoadedOpponentV1 {
                    policy: template.fork_for_collection_v3().unwrap(),
                    behavior: learner.clone(),
                },
            )
        };
        let collect = |context: &mut (FrozenPlayPolicyV1, LoadedOpponentV1), index: usize| {
            let opponent = episodes[index].opponent.as_ref().map(|_| &mut context.1);
            let trajectory = collect_episode(&mut context.0, &learner, opponent, &episodes[index])?;
            serde_json::to_vec(&trajectory).map_err(err)
        };
        let mut serial_context = context();
        let serial: Vec<_> = (0..episodes.len())
            .map(|index| collect(&mut serial_context, index).unwrap())
            .collect();
        for workers in [2, 4] {
            let contexts = (0..workers).map(|_| context()).collect();
            let (parallel, _) =
                ordered_parallel_jobs_v1(contexts, episodes.len(), collect, || ()).unwrap();
            assert_eq!(parallel, serial, "worker count {workers}");
        }
    }

    /// The same four games with every collector forward served by the exact
    /// GPU service (`gpu_exact_v1`): byte-identical trajectories, and the
    /// service really answered the forwards.
    #[cfg(feature = "gpu-exact-v1")]
    #[test]
    #[ignore = "needs a CUDA device (MTG_KERNEL_GPU_EXACT_TEST_ORDINAL) and native engine compute"]
    fn phase1_parallel_episodes_with_gpu_inference_match_serial_cpu() {
        let ordinal: usize = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
            .expect("set MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
            .parse()
            .unwrap();
        let template = FrozenPlayPolicyV1::training_fixture_v3();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: "fixture-only-import.json".into(),
                sha256: "a".repeat(64),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: FEATURE_CONTRACT_DIGEST_V3.into(),
                expected_feature_encoding_digest: FEATURE_ENCODING_DIGEST_V3.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let mut model =
            NativePolicyValueNetV1::runner_fixed_v1(NativePolicyValueModelConfigV1::contract_v1())
                .unwrap();
        model
            .replace_parameter_snapshot_v1(&template.training_parameters_v3())
            .unwrap();
        let state = NativePolicyValueTrainStateV1::new_v1(model).unwrap();
        let learner = ExpandedSeatBehaviorV1 {
            identity: inference_identity_v1(&source, &template, &state).unwrap(),
            source: source.clone(),
        };
        drop(state);
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episodes: Vec<_> = (0..6)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("gpu-exact-parallel-fixture-{index}"),
                seed: 2_026_103_101 + index,
                starting_player: (index % 2) as u8,
                learner_seat: (index % 2) as u8,
                opponent: (index >= 3).then(|| source.clone()),
                opponent_kind: None,
                opponent_search: None,
                registered: [deck.clone(), deck.clone()],
                selected: [deck.clone(), deck.clone()],
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        // The separate opponent seat gets its own parameters, so the service
        // serves two models in the same batches.
        let mut opponent_parameters = template.training_parameters_v3();
        for parameter in &mut opponent_parameters {
            if parameter.name == "object_encoder.0.weight" {
                for value in parameter.values.iter_mut().step_by(3) {
                    *value *= 1.5;
                }
            }
        }
        let context = || {
            let mut opponent = template.fork_for_collection_v3().unwrap();
            opponent
                .replace_training_parameters_v3(&opponent_parameters)
                .unwrap();
            (
                template.fork_for_collection_v3().unwrap(),
                LoadedOpponentV1 {
                    policy: opponent,
                    behavior: learner.clone(),
                },
            )
        };
        let collect = |context: &mut (FrozenPlayPolicyV1, LoadedOpponentV1), index: usize| {
            let opponent = episodes[index].opponent.as_ref().map(|_| &mut context.1);
            let trajectory = collect_episode(&mut context.0, &learner, opponent, &episodes[index])?;
            serde_json::to_vec(&trajectory).map_err(err)
        };
        // CPU reference on this thread, before any service exists.
        let mut serial_context = context();
        let serial: Vec<_> = (0..episodes.len())
            .map(|index| collect(&mut serial_context, index).unwrap())
            .collect();
        if crate::gpu_exact_v1::inference_receipt_v1().is_none() {
            crate::gpu_exact_v1::install_inference_service_v1(ordinal, 200).unwrap();
        }
        let before = crate::gpu_exact_v1::inference_receipt_v1().unwrap();
        for workers in [1, 3, 6] {
            let contexts = (0..workers).map(|_| context()).collect();
            let (parallel, _) =
                ordered_parallel_jobs_v1(contexts, episodes.len(), collect, || ()).unwrap();
            assert_eq!(parallel, serial, "GPU inference, worker count {workers}");
        }
        let after = crate::gpu_exact_v1::inference_receipt_v1().unwrap();
        let served = after["requests"].as_u64().unwrap() - before["requests"].as_u64().unwrap();
        assert!(
            served > 100,
            "the service answered only {served} forwards: {after}"
        );
        assert!(
            after["model_uploads"].as_u64().unwrap() >= 2,
            "learner and opponent are distinct models: {after}"
        );
        eprintln!("{after}");
    }

    /// RT1's default `collection_workers: 1` dispatches the serial `Collect`
    /// command, which plays on the calling thread. With the exact GPU service
    /// installed, that command must send its forwards to the service (it
    /// once ran every forward on the CPU), and publish the same trajectories
    /// as `CollectParallel` with two workers. The request count is the
    /// process's, so run device tests one at a time (`--test-threads 1`).
    #[cfg(feature = "gpu-exact-v1")]
    #[test]
    #[ignore = "needs a CUDA device (MTG_KERNEL_GPU_EXACT_TEST_ORDINAL) and native engine compute"]
    fn serial_collect_command_uses_the_gpu_service() {
        let ordinal: usize = std::env::var("MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
            .expect("set MTG_KERNEL_GPU_EXACT_TEST_ORDINAL")
            .parse()
            .unwrap();
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("expanded-collect-gpu-serial");
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let registered =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1("Burn").unwrap();
        let deck = ExpandedDeckListV1 {
            label: "Burn".into(),
            mainboard: registered.registered_configuration().mainboard().to_vec(),
            sideboard: registered.registered_configuration().sideboard().to_vec(),
        };
        let episodes: Vec<_> = (0..3u64)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("gpu-serial-{index}"),
                seed: 2_026_110_101 + index,
                starting_player: (index % 2) as u8,
                learner_seat: (index % 2) as u8,
                opponent: None,
                opponent_search: None,
                opponent_kind: None,
                registered: [deck.clone(), deck.clone()],
                selected: [deck.clone(), deck.clone()],
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        let run = |label: &str, workers: usize| {
            let output_directory = root.join(label);
            let command = if workers == 1 {
                ExpandedTrainingCommandV1::Collect {
                    source: source.clone(),
                    episodes: episodes.clone(),
                    max_non_natural_episode_fraction: 0.0,
                    collection_sampler: CollectionSamplerV1::Legacy,
                    training_math: TrainingMathV1::PlatformLibm,
                    ex1: None,
                    output_directory,
                }
            } else {
                ExpandedTrainingCommandV1::CollectParallel {
                    source: source.clone(),
                    episodes: episodes.clone(),
                    workers,
                    max_non_natural_episode_fraction: 0.0,
                    collection_sampler: CollectionSamplerV1::Legacy,
                    training_math: TrainingMathV1::PlatformLibm,
                    ex1: None,
                    record_envelope: Default::default(),
                    trajectory_format: Default::default(),
                    encoder_refusal_voids: None,
                    output_directory,
                }
            };
            let result = execute_v1(command).unwrap();
            let pins: Vec<PinnedFileV1> =
                serde_json::from_value(result["trajectories"].clone()).unwrap();
            pins.iter()
                .map(|pin| read_pinned_bytes(pin).unwrap())
                .collect::<Vec<_>>()
        };
        // CPU reference, when no earlier test in this process installed the
        // (process-wide) service.
        let cpu = crate::gpu_exact_v1::inference_receipt_v1()
            .is_none()
            .then(|| run("cpu", 1));
        if crate::gpu_exact_v1::inference_receipt_v1().is_none() {
            crate::gpu_exact_v1::install_inference_service_v1(ordinal, 200).unwrap();
        }
        let requests = || {
            crate::gpu_exact_v1::inference_receipt_v1().unwrap()["requests"]
                .as_u64()
                .unwrap()
        };
        let before = requests();
        let serial = run("serial", 1);
        let served = requests() - before;
        assert!(
            served > 100,
            "serial Collect sent only {served} forwards to the GPU service"
        );
        if let Some(cpu) = cpu {
            assert_eq!(serial, cpu, "serial Collect on the GPU against the CPU");
        }
        assert_eq!(run("parallel", 2), serial);
    }

    /// Line (b) collection sampler end to end through the real commands:
    /// serial Collect and CollectParallel publish byte-identical trajectories.
    /// Learner rows carry the unclamped identity at every width; opponent
    /// rows keep the legacy samplers, including a current-self opponent (the
    /// `initial` assignment at the first update, forked from the learner in
    /// the parallel path). Tampered identities or selections fail
    /// validation, and the legacy default publishes no new key.
    #[test]
    fn unclamped_learner_collection_is_serial_parallel_identical_and_keeps_opponents_legacy() {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V4;
        let root = crate::test_temp_dir_v1::TempTestDir::new_v1("expanded-collect-unclamped");
        let source_struct =
            fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
                &root.join("source"),
                feature_identity,
                |_parameters| {},
            );
        let descriptor_path = root.join("descriptor.json");
        let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
        fs::write(&descriptor_path, &descriptor_bytes).unwrap();
        let source = ExpandedModelSourceV1 {
            play_import: PinnedFileV1 {
                path: descriptor_path.canonicalize().unwrap(),
                sha256: sha(&descriptor_bytes),
            },
            feature_transfer: FrozenPlayObservationTransferV3 {
                expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
                expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
            },
            checkpoint: None,
            s_learner: None,
            w_learner: None,
        };
        let deck = |id: &str| {
            let registration =
                crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
            let cards = registration.registered_configuration();
            ExpandedDeckListV1 {
                label: id.into(),
                mainboard: cards.mainboard().to_vec(),
                sideboard: cards.sideboard().to_vec(),
            }
        };
        let decks = [deck("Burn"), deck("Faeries")];
        let episodes: Vec<_> = (0..4u64)
            .map(|index| ExpandedEpisodeV1 {
                id: format!("unclamped-{index}"),
                seed: 2_026_092_701 + index,
                starting_player: (index % 2) as u8,
                learner_seat: (index % 2) as u8,
                opponent: (index >= 2).then(|| source.clone()),
                opponent_search: None,
                opponent_kind: None,
                registered: decks.clone(),
                selected: decks.clone(),
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                cube_flat_action_contract: false,
                flat_v9: false,
                max_stack_objects: None,
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                priority_windows: None,
                london_keep_offset: None,
                deck_format: None,
            })
            .collect();
        let run = |label: &str, sampler: CollectionSamplerV1, workers: usize| {
            let output_directory = root.join(label);
            let command = if workers == 1 {
                ExpandedTrainingCommandV1::Collect {
                    source: source.clone(),
                    episodes: episodes.clone(),
                    max_non_natural_episode_fraction: 0.0,
                    collection_sampler: sampler,
                    training_math: TrainingMathV1::PlatformLibm,
                    ex1: None,
                    output_directory,
                }
            } else {
                ExpandedTrainingCommandV1::CollectParallel {
                    source: source.clone(),
                    episodes: episodes.clone(),
                    workers,
                    max_non_natural_episode_fraction: 0.0,
                    collection_sampler: sampler,
                    training_math: TrainingMathV1::PlatformLibm,
                    ex1: None,
                    record_envelope: Default::default(),
                    trajectory_format: Default::default(),
                    encoder_refusal_voids: None,
                    output_directory,
                }
            };
            let result = execute_v1(command).unwrap();
            assert_eq!(
                result.get("collection_sampler").and_then(Value::as_str),
                sampler.identity_v1()
            );
            let pins: Vec<PinnedFileV1> =
                serde_json::from_value(result["trajectories"].clone()).unwrap();
            pins.iter()
                .map(|pin| read_pinned_bytes(pin).unwrap())
                .collect::<Vec<_>>()
        };
        let unclamped = CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1;
        let serial = run("serial-unclamped", unclamped, 1);
        assert_eq!(run("parallel-unclamped", unclamped, 2), serial);
        let legacy_serial = run("serial-legacy", CollectionSamplerV1::Legacy, 1);
        assert_eq!(
            run("parallel-legacy", CollectionSamplerV1::Legacy, 2),
            legacy_serial
        );
        let (mut learner_rows, mut opponent_rows) = (0, 0);
        for (index, (bytes, legacy_bytes)) in serial.iter().zip(&legacy_serial).enumerate() {
            let legacy_text = String::from_utf8(legacy_bytes.clone()).unwrap();
            assert!(!legacy_text.contains("learner_sampler"));
            assert!(!legacy_text.contains(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1));
            let trajectory: ExpandedTrajectoryV1 = serde_json::from_slice(bytes).unwrap();
            assert_eq!(
                trajectory.learner_sampler.as_deref(),
                Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1)
            );
            let episode = &episodes[index];
            for row in &trajectory.decisions {
                if episode.opponent.is_none() || row.actor == episode.learner_seat {
                    learner_rows += 1;
                    assert_eq!(
                        row.sampler_identity.as_deref(),
                        Some(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1)
                    );
                } else {
                    opponent_rows += 1;
                    assert_eq!(
                        row.sampler_identity.as_deref(),
                        decision_sampler_identity_v1(row.logits.len())
                    );
                }
            }
            let mut changed = trajectory.clone();
            changed.learner_sampler = None;
            assert!(validate_trajectory(&changed).is_err());
            let mut changed = trajectory.clone();
            changed.learner_sampler = Some("unknown-sampler".into());
            assert!(validate_trajectory(&changed).is_err());
            let learner_choice = trajectory
                .decisions
                .iter()
                .position(|row| {
                    row.logits.len() > 1
                        && (episode.opponent.is_none() || row.actor == episode.learner_seat)
                })
                .unwrap();
            let mut changed = trajectory.clone();
            changed.decisions[learner_choice].sampler_identity = None;
            assert_eq!(
                validate_trajectory(&changed).unwrap_err(),
                "stored decision sampler identity differs from action width"
            );
            let mut changed = trajectory.clone();
            let row = &mut changed.decisions[learner_choice];
            row.selected = (row.selected + 1) % row.logits.len() as u32;
            assert_eq!(
                validate_trajectory(&changed).unwrap_err(),
                "stored action differs from recorded behavior sampler"
            );
            // A hook cannot silently override the recorded learner sampler.
            let mut hook = |_: &DecisionRecordV1| Ok(SeatRowDrawV1::None);
            assert_eq!(
                validate_episode_records_with_search_v1(
                    episode.configurations().unwrap(),
                    episode,
                    &trajectory.configuration_sha256,
                    &trajectory.decisions,
                    &trajectory.terminal,
                    trajectory.learner_sampler.as_deref(),
                    Some((episode.learner_seat, &mut hook)),
                )
                .unwrap_err(),
                "hooked seat conflicts with learner collection sampler or is invalid"
            );
            if episode.opponent.is_some() {
                // Hooked logits stay legacy even with an unclamped learner.
                let mut hook = |row: &DecisionRecordV1| {
                    assert_eq!(
                        row.sampler_identity.as_deref(),
                        decision_sampler_identity_v1(row.logits.len())
                    );
                    Ok(SeatRowDrawV1::Logits)
                };
                validate_episode_records_with_search_v1(
                    episode.configurations().unwrap(),
                    episode,
                    &trajectory.configuration_sha256,
                    &trajectory.decisions,
                    &trajectory.terminal,
                    trajectory.learner_sampler.as_deref(),
                    Some((1 - episode.learner_seat, &mut hook)),
                )
                .unwrap();
            }
        }
        assert!(learner_rows > 0 && opponent_rows > 0);
    }

    #[test]
    fn collection_sampler_is_omitted_when_legacy_and_named_by_version_otherwise() {
        assert_eq!(
            serde_json::to_value(CollectionSamplerV1::UnclampedSoftmaxF64IcdfU53V1).unwrap(),
            json!(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1)
        );
        let source = json!({
            "play_import":{"path":"unused-import.json", "sha256":"a".repeat(64)},
            "feature_transfer":{
                "expected_feature_contract_digest":FEATURE_CONTRACT_DIGEST_V3,
                "expected_feature_encoding_digest":FEATURE_ENCODING_DIGEST_V3
            },
            "checkpoint":null
        });
        for mode in ["collect", "collect_parallel"] {
            let mut legacy = json!({"mode":mode, "source":source, "episodes":[],
                "output_directory":"unused-collection"});
            if mode == "collect_parallel" {
                legacy["workers"] = json!(2);
            }
            let command: ExpandedTrainingCommandV1 =
                serde_json::from_value(legacy.clone()).unwrap();
            assert_eq!(serde_json::to_value(command).unwrap(), legacy);
            let mut unclamped = legacy.clone();
            unclamped["collection_sampler"] = json!(UNCLAMPED_SOFTMAX_SAMPLER_VERSION_V1);
            let command: ExpandedTrainingCommandV1 =
                serde_json::from_value(unclamped.clone()).unwrap();
            assert_eq!(serde_json::to_value(command).unwrap(), unclamped);
            let mut unknown = legacy;
            unknown["collection_sampler"] = json!("f32-q8-expq63-hamilton-splitmix64-v1");
            assert!(serde_json::from_value::<ExpandedTrainingCommandV1>(unknown).is_err());
        }
    }
}
