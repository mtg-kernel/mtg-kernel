//! Parallelize only independent episodes from one fixed collecting checkpoint.
//! Each worker owns its model, inference scratch, opponent cache and game/RNG
//! state. Only work indices are shared. Published trajectories and the learner
//! update keep the original schedule order, regardless of completion order.

use super::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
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
    policy: FrozenPlayPolicyV1,
    opponent_cache: OpponentCacheV1,
}

impl CollectorV1 {
    pub(super) fn new(
        policy: &FrozenPlayPolicyV1,
        sources: Vec<ExpandedModelSourceV1>,
        math: TrainingMathV1,
    ) -> Result<Self, String> {
        Ok(Self {
            policy: policy.fork_for_collection_v3()?,
            opponent_cache: OpponentCacheV1::for_collection(sources).with_training_math_v1(math),
        })
    }

    pub(super) fn rebind(
        &mut self,
        policy: &FrozenPlayPolicyV1,
        sources: &[ExpandedModelSourceV1],
        math: TrainingMathV1,
    ) -> Result<(), String> {
        self.policy.rebind_collection_v1(policy)?;
        self.opponent_cache.rebind_verified_v1(sources, math);
        Ok(())
    }

    pub(super) fn play(
        &mut self,
        learner: &ExpandedSeatBehaviorV1,
        episode: &ExpandedEpisodeV1,
        slot: usize,
        max_non_natural_fraction: f32,
        ex1: Option<&ex1_collect_v1::Ex1CollectOptionsV1>,
    ) -> Result<TolerantCollectionV1, (String, Vec<NonNaturalLedgerEntryV1>)> {
        self.play_with_engine_start(learner, episode, slot, max_non_natural_fraction, ex1, || {})
    }

    fn play_with_engine_start(
        &mut self,
        learner: &ExpandedSeatBehaviorV1,
        episode: &ExpandedEpisodeV1,
        slot: usize,
        max_non_natural_fraction: f32,
        ex1: Option<&ex1_collect_v1::Ex1CollectOptionsV1>,
        engine_start: impl FnOnce(),
    ) -> Result<TolerantCollectionV1, (String, Vec<NonNaturalLedgerEntryV1>)> {
        let source = &learner.source;
        if episode.opponent.as_ref() == Some(source) && !self.opponent_cache.contains(source) {
            let policy = self
                .policy
                .fork_for_collection_v3()
                .map_err(|error| (error, Vec::new()))?
                .with_legacy_collection_sampler_v1();
            self.opponent_cache.insert(LoadedOpponentV1 {
                policy,
                behavior: learner.clone(),
            });
        }
        let opponent = episode
            .opponent
            .as_ref()
            .map(|source| self.opponent_cache.load(source))
            .transpose()
            .map_err(|error| (error, Vec::new()))?;
        engine_start();
        collect_episode_tolerant_v1(
            &mut self.policy,
            learner,
            opponent,
            episode,
            slot,
            max_non_natural_fraction,
            ex1,
        )
    }
}

fn collection_phase_profile_enabled_v1() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("MTG_KERNEL_PROFILE_COLLECTION_V1").is_some())
}

#[derive(Debug, Serialize)]
struct CollectionEpisodePhaseV1 {
    slot: usize,
    decisions: usize,
    trajectory_bytes: usize,
    actor_setup_seconds: f64,
    engine_seconds: f64,
    record_serialization_seconds: f64,
    publication_seconds: f64,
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
                        let index = next.fetch_add(1, Ordering::Relaxed);
                        if index >= job_count || cancelled.load(Ordering::Acquire) {
                            if index >= job_count {
                                on_idle();
                            }
                            break;
                        }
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
    shard: Option<super::pooled_collection_v1::CollectionShardV1>,
    output_directory: PathBuf,
    staged: Option<&mut persistent_actors_v1::StagedCollectionV1<'_>>,
    stream: Option<&actor_stream_v1::ShardWriterV1>,
) -> Result<Value, String> {
    let started = Instant::now();
    validate_collection_workers_v1(workers)?;
    ensure(workers >= 2, "use collect for a single collection worker")?;
    // A shard publishes under schedule indices (`pooled_collection_v1`).
    if let Some(shard) = &shard {
        shard.validate_v1(episodes.len())?;
        ensure(ex1.is_none(), "EX1 collection is not available pooled")?;
    }
    let first_slot = shard.map_or(0, |shard| shard.first_slot);
    // EX1's readers take plain trajectory JSON; the envelope is not offered there.
    ensure(
        record_envelope.is_none() || ex1.is_none(),
        "a record envelope is not available with EX1 collection",
    )?;
    ensure(
        !episodes.is_empty() && episodes.len() <= 1024,
        "invalid collection size",
    )?;
    validate_max_non_natural_episode_fraction_v1(max_non_natural_episode_fraction)?;
    let mut ids = BTreeSet::new();
    for episode in &episodes {
        episode.configurations()?;
        ensure(ids.insert(&episode.id), "duplicate episode id")?;
    }
    ensure(
        !output_directory.exists(),
        "output directory already exists",
    )?;
    let held = staged
        .as_ref()
        .and_then(|stage| stage.resident_learner)
        .filter(|held| held.source == source);
    let defer_records = staged
        .as_ref()
        .is_some_and(|stage| stage.deferred_records.is_some());
    let (policy, learner, state_hash) = if let Some(held) = held {
        held.reverify_v1()?;
        let mut policy = held.policy.duplicate_loaded_v1()?;
        collection_sampler.apply_to_learner_v1(&mut policy);
        let learner = ExpandedSeatBehaviorV1 {
            source: source.clone(),
            identity: inference_identity_with_state_sha256_v1(
                &source,
                &policy,
                &held.state,
                held.state_sha256.clone(),
            ),
        };
        (policy, learner, held.state_sha256.clone())
    } else if source.s_learner.is_some() {
        super::refuse_priority_pass_offset_v1(&episodes, "an S learner collection")?;
        super::s_learner_v1::collection_learner_v1(&source, training_math, collection_sampler)?
    } else {
        let (mut policy, mut state, transfer) = initialize_with_transfer_context(&source)?;
        bind_training_math_v1(
            &source,
            transfer.as_ref(),
            training_math,
            &mut policy,
            &mut state,
        )?;
        collection_sampler.apply_to_learner_v1(&mut policy);
        if let Some(context) = &transfer {
            // A registry-transfer continuation validates its whole pinned
            // batch, which a shard does not hold.
            ensure(
                shard.is_none(),
                "pooled collection does not take a registry-transfer source",
            )?;
            context.validate_batch(&episodes)?;
        }
        let state_hash = hex(&state.state_sha256_v1().map_err(err)?);
        let learner = ExpandedSeatBehaviorV1 {
            source: source.clone(),
            identity: inference_identity_with_state_sha256_v1(
                &source,
                &policy,
                &state,
                state_hash.clone(),
            ),
        };
        (policy, learner, state_hash)
    };
    if let Some(stream) = stream {
        stream.check_state(&state_hash)?;
    }
    let input_contract = no_state_digest_v1::policy_contract_record_v1(&policy)?;
    let verified_sources = verify_collection_opponent_sources_v1(&episodes)?;
    let worker_count = workers.min(episodes.len());
    let legacy_contexts = if staged.is_none() {
        (0..worker_count)
            .map(|_| CollectorV1::new(&policy, verified_sources.clone(), training_math))
            .collect::<Result<Vec<_>, String>>()?
    } else {
        Vec::new()
    };
    let initialization_seconds = started.elapsed().as_secs_f64();
    fs::create_dir(&output_directory).map_err(err)?;
    let last_episode_finished_ns = AtomicU64::new(0);
    // Side channel, independent of `ordered_parallel_jobs_v1`'s own success/
    // failure return: a worker extends this the moment it has an attempt's
    // ledger entries, whether or not that worker (or a sibling) ultimately
    // fails, so the ledger is preserved even when the whole command aborts
    // (a slot exhausting `NON_NATURAL_RETRY_LIMIT`, which
    // `ordered_parallel_jobs_v1` turns into a fatal `Err` that discards
    // every worker's normal `T` return value).
    let ledger: Mutex<Vec<NonNaturalLedgerEntryV1>> = Mutex::new(Vec::new());
    let phase_profiles: Mutex<Vec<CollectionEpisodePhaseV1>> = Mutex::new(Vec::new());
    let profile_enabled = staged.is_none() && collection_phase_profile_enabled_v1();
    let mut staged_workers = None;
    let mut last_finished = None;
    let collection_result = if let Some(staged) = staged {
        ensure(
            shard.is_none() && ex1.is_none(),
            "staging needs ordinary whole-batch collection",
        )?;
        staged_workers = Some(staged.workers.actor_count());
        staged
            .collect(
                persistent_actors_v1::BatchInputV1 {
                    policy,
                    learner,
                    episodes: episodes.clone(),
                    verified_sources,
                    max_non_natural_episode_fraction,
                    training_math,
                    record_envelope,
                    output_directory: output_directory.clone(),
                    started,
                },
                &ledger,
                &mut last_finished,
            )
            .map(|pins| {
                (
                    pins.into_iter().map(|pin| (pin, None)).collect(),
                    Vec::new(),
                )
            })
    } else {
        drop(policy);
        ordered_parallel_jobs_v1(
            legacy_contexts,
            episodes.len(),
            |collector, index| {
                let job_started = profile_enabled.then(Instant::now);
                let episode = &episodes[index];
                eprintln!(
                    "collect parallel episode {}/{} {}",
                    index + 1,
                    episodes.len(),
                    episode.id
                );
                let slot = first_slot + index;
                let mut engine_started = None;
                let (trajectory, entries, ex1_record) = collector
                    .play_with_engine_start(
                        &learner,
                        episode,
                        slot,
                        max_non_natural_episode_fraction,
                        ex1.as_ref(),
                        || engine_started = profile_enabled.then(Instant::now),
                    )
                    .map_err(|(collection_error, entries)| {
                        ledger
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .extend(entries);
                        collection_error
                    })?;
                let retries = entries.len();
                last_episode_finished_ns
                    .fetch_max(started.elapsed().as_nanos() as u64, Ordering::Relaxed);
                ledger
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .extend(entries);
                let serialization_started = profile_enabled.then(Instant::now);
                // Publish directly from each private worker. The published bytes,
                // at most one batch of them, are kept with the trajectory they were
                // serialized from for validation and the update
                // (`trajectory_parse_ahead_v1`). A record envelope seals exactly
                // the serialized bytes (`record_envelope_v1`), and the sealed
                // bytes are the published and offered ones.
                let name = format!("episode-{slot:04}.json");
                if let Some(stream) = stream {
                    let pin = stream.record(slot, retries, &name, trajectory, record_envelope)?;
                    return Ok((pin, None));
                }
                let bytes = std::sync::Arc::new(
                    record_envelope.seal_owned_v1(serialize_json_v1(&name, &trajectory)?)?,
                );
                let publication_started = profile_enabled.then(Instant::now);
                let decision_count = trajectory.decisions.len();
                let trajectory_bytes = bytes.len();
                let pin = publish_json_shared_v1(&output_directory, &name, &bytes)?;
                trajectory_parse_ahead_v1::offer_serialized_v1(&pin.sha256, bytes, trajectory)?;
                let ex1_pin = ex1_record
                    .map(|record| {
                        publish_json(&output_directory, &format!("ex1-{index:04}.json"), &record)
                    })
                    .transpose()?;
                if let (
                    Some(job_started),
                    Some(engine_started),
                    Some(serialization_started),
                    Some(publication_started),
                ) = (
                    job_started,
                    engine_started,
                    serialization_started,
                    publication_started,
                ) {
                    let finished = Instant::now();
                    phase_profiles
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .push(CollectionEpisodePhaseV1 {
                            slot,
                            decisions: decision_count,
                            trajectory_bytes,
                            actor_setup_seconds: (engine_started - job_started).as_secs_f64(),
                            engine_seconds: (serialization_started - engine_started).as_secs_f64(),
                            record_serialization_seconds: (publication_started
                                - serialization_started)
                                .as_secs_f64(),
                            publication_seconds: (finished - publication_started).as_secs_f64(),
                        });
                }
                Ok((pin, ex1_pin))
            },
            trajectory_parse_ahead_v1::start_helper_v1,
        )
    };
    let mut ledger_entries = ledger
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    let (outputs, ex1_outputs): (Vec<PinnedFileV1>, Vec<Option<PinnedFileV1>>) =
        outputs.into_iter().unzip();
    // The cap is a property of the whole schedule: a shard leaves it to the
    // merge, which sees every slot (`pooled_collection_v1::merge_shards_v1`).
    if max_non_natural_episode_fraction > 0.0 && shard.is_none() {
        ensure(
            failed_fraction <= max_non_natural_episode_fraction,
            &format!(
                "non-natural episode fraction {failed_fraction} exceeds the configured maximum \
                 {max_non_natural_episode_fraction}"
            ),
        )?;
    }
    let mut result = json!({
        "schema":"mtg-kernel-expanded-deck-collection/v1",
        "complete":true,
        "source":source,
        "behavior_state_sha256":state_hash,
        "trajectories":outputs,
        "collection_backend":"native-cpu-parallel-episodes-v1",
        "collection_workers_requested":workers,
        "collection_workers_started":staged_workers.map_or(worker_count, |count| count.min(episodes.len())),
        "collection_initialization_seconds":initialization_seconds,
        "collection_elapsed_seconds":started.elapsed().as_secs_f64(),
        "collection_worker_timings":worker_timings,
        "last_episode_finished_seconds":last_finished.unwrap_or_else(|| last_episode_finished_ns.load(Ordering::Relaxed) as f64 * 1e-9),
    });
    if staged_workers.is_some() {
        result["collection_execution"] = json!("persistent-actors/v1");
    }
    collection_sampler.record_v1(&mut result);
    training_math.record_v1(&mut result);
    if profile_enabled {
        let mut episodes = phase_profiles
            .into_inner()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        episodes.sort_by_key(|episode| episode.slot);
        result["collection_phase_profile"] = json!({
            "schema":"mtg-kernel-collection-phase-profile/v1",
            "episodes":episodes,
        });
    }
    if let Some(record) = &input_contract {
        result["input_contract"] = json!(record);
    }
    if let Some(pin) = non_natural_ledger_pin {
        result["non_natural_ledger"] = json!(pin);
    }
    if let Some(shard) = &shard {
        result["shard"] = json!(shard);
    }
    if let Some(options) = &ex1 {
        let episodes: Vec<PinnedFileV1> = ex1_outputs.into_iter().flatten().collect();
        result["ex1"] = json!({"options":options,"episodes":episodes});
    }
    if !defer_records {
        publish_json(&output_directory, "collection.json", &result)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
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
    fn collect_parallel_for_parse_ahead_test_v1(label: &str) -> (PathBuf, Vec<PinnedFileV1>) {
        let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
        let root = std::env::temp_dir().join(format!(
            "expanded-collect-parallel-{label}-{}",
            std::process::id()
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
            shard: None,
            output_directory: root.join("collect"),
        })
        .unwrap();
        let pins = serde_json::from_value(result["trajectories"].clone()).unwrap();
        (root, pins)
    }

    /// Parse-ahead end to end: every trajectory a parallel collection
    /// publishes is offered under its pin and parsed by idle workers, and
    /// validation's fields and the update's reader receive exactly a fresh
    /// parse of the file.
    #[test]
    fn parallel_collection_parses_its_trajectories_ahead_for_both_readers() {
        let (root, pins) = collect_parallel_for_parse_ahead_test_v1("parse-ahead");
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
        fs::remove_dir_all(root).unwrap();
    }

    /// Stage 1's failure-order check for parse-ahead (collab actor-learner
    /// design v1, section 2.6): a trajectory changed after it was parsed
    /// ahead fails the update's reader with exactly the error the reader
    /// gives without parse-ahead, since the pin check comes first; the held
    /// parse is never handed to a reader of other bytes; and once the
    /// published bytes are back, it is served to them.
    #[test]
    fn a_trajectory_changed_after_its_parse_ahead_fails_its_readers_as_before() {
        let (root, pins) = collect_parallel_for_parse_ahead_test_v1("parse-ahead-changed");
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
        fs::remove_dir_all(root).unwrap();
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
        let root = std::env::temp_dir().join(format!(
            "expanded-collect-parallel-tolerant-{}",
            std::process::id()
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
            shard: None,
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
            shard: None,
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
        let root = std::env::temp_dir().join(format!(
            "expanded-collect-gpu-serial-{}",
            std::process::id()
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
                    shard: None,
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
        let _ = fs::remove_dir_all(&root);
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
        let root =
            std::env::temp_dir().join(format!("expanded-collect-unclamped-{}", std::process::id()));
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
                runtime_rules: None,
                reset: None,
                opening: None,
                mulligan_modes: None,
                london_keep_offset: None,
                priority_windows: None,
                priority_pass_offset: None,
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
                    shard: None,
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
