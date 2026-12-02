//! Execution-only preparation of one fixed update. Independent physical groups
//! replay against immutable models; loss, backward and Adam stay in the caller's
//! original order. No model/RNG state is mutated by these workers.

use super::*;
use crate::sideboard_play_policy_v1::ReplayForwardRowsV1;
use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::Instant;

const MAX_WORKERS: usize = 32;
const MAX_OPPONENTS: usize = 32;
const MAX_GROUPS: usize = 65_536;
/// Bound on the decoded tensor payload one prepared update may hold. The
/// historical constant (256 MiB) is the default; since campaign 002 it is
/// config-driven through `max_prepared_tensor_mebibytes` on the run config
/// and the prepared update command, so an update can carry more games than
/// ten without silently changing any existing config (absent means 256).
/// Admitted range 64..=4096 MiB; the actual bound is recorded in the
/// preparation telemetry (`max_decoded_tensor_bytes`) and re-verified on
/// resume against the run configuration.
pub(crate) const DEFAULT_MAX_PREPARED_TENSOR_MEBIBYTES: usize = 256;
pub(crate) const MIN_PREPARED_TENSOR_MEBIBYTES: usize = 64;
pub(crate) const MAX_PREPARED_TENSOR_MEBIBYTES: usize = 4096;
const MEBIBYTE: usize = 1024 * 1024;

pub(crate) fn validate_max_prepared_tensor_mebibytes_v1(mebibytes: usize) -> Result<(), String> {
    ensure(
        (MIN_PREPARED_TENSOR_MEBIBYTES..=MAX_PREPARED_TENSOR_MEBIBYTES).contains(&mebibytes),
        "max_prepared_tensor_mebibytes must be in 64..=4096",
    )
}
/// Bound on the record bytes (decompressed, for sealed files) of one prepared
/// update's trajectory batch. The historical constant (`MAX_BATCH_BYTES`,
/// 512 MiB) is the default; it is config-driven through
/// `max_trajectory_batch_mebibytes` on the run config and the prepared update
/// command, so an update can carry more than about 190 games of about
/// 2.7 MiB each without changing any existing config (absent means 512 and is
/// never serialized). Admitted range 1..=4096 MiB: in bytes at most 2^32, so
/// every sum and comparison against it, all in u64, cannot overflow. It
/// bounds only the batch total; each file keeps its own 512 MiB bound
/// (`MAX_FILE_BYTES`), and parse-ahead keeps its fixed retention.
pub(crate) const DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES: usize = 512;
pub(crate) const MAX_TRAJECTORY_BATCH_MEBIBYTES: usize = 4096;
const _: () = assert!((DEFAULT_MAX_TRAJECTORY_BATCH_MEBIBYTES as u64) << 20 == MAX_BATCH_BYTES);

pub(crate) fn validate_max_trajectory_batch_mebibytes_v1(mebibytes: usize) -> Result<(), String> {
    ensure(
        (1..=MAX_TRAJECTORY_BATCH_MEBIBYTES).contains(&mebibytes),
        "max_trajectory_batch_mebibytes must be in 1..=4096",
    )
}

/// The batch bound in bytes of a validated `max_trajectory_batch_mebibytes`.
pub(crate) fn trajectory_batch_bytes_v1(mebibytes: usize) -> u64 {
    (mebibytes as u64) << 20
}

/// The physical-group bound of a prepared update whose trajectory batch bound
/// is `batch_bytes`: the historical 65,536 up to the default batch bound, and
/// above it in proportion (128 groups per MiB), so a raised
/// `max_trajectory_batch_mebibytes` admits the games it admits (a 480-game
/// update has about 64,000). At most 524,288 for 4,096 MiB. The groups' rows
/// stay bounded by `max_prepared_tensor_mebibytes`.
pub(crate) fn preparation_groups_bound_v1(batch_bytes: u64) -> usize {
    let scaled =
        (MAX_GROUPS as u64).saturating_mul(batch_bytes.max(MAX_BATCH_BYTES)) / MAX_BATCH_BYTES;
    usize::try_from(scaled).unwrap_or(usize::MAX)
}
const WORKER_STACK_BYTES: usize = 8 * 1024 * 1024;

pub(crate) fn validate_preparation_workers_v1(workers: usize) -> Result<(), String> {
    ensure(
        (1..=MAX_WORKERS).contains(&workers),
        "preparation workers must be in 1..=32",
    )
}

#[derive(Debug, Serialize)]
pub(super) struct WorkerTimingV1 {
    worker: usize,
    completed_groups: usize,
    busy_wall_seconds: f64,
}

#[derive(Debug, Serialize)]
pub(super) struct PreparationTelemetryV1 {
    schema: &'static str,
    requested_workers: usize,
    started_workers: usize,
    physical_group_jobs: usize,
    distinct_opponent_sources: usize,
    opponent_load_calls: usize,
    opponent_cache_hits: usize,
    current_model_reuses: usize,
    decoded_tensor_payload_bytes: usize,
    max_decoded_tensor_bytes: usize,
    worker_stack_reservation_bytes: usize,
    validation_and_planning_seconds: f64,
    opponent_loading_seconds: f64,
    behavior_binding_seconds: f64,
    parallel_replay_seconds: f64,
    preparation_elapsed_seconds: f64,
    worker_timings: Vec<WorkerTimingV1>,
    timing_scope: &'static str,
    memory_scope: &'static str,
}

pub(super) struct PreparedGroupsV1<'a> {
    pub(super) groups: Vec<LearnerTensorGroupV1<'a>>,
    pub(super) telemetry: PreparationTelemetryV1,
}

#[derive(Clone, Copy)]
struct GroupJobV1 {
    episode: usize,
    start: usize,
    end: usize,
    opponent: Option<usize>,
}

fn decoded_payload_bytes(t: &TensorBitsV1) -> Result<usize, String> {
    let mut bytes = 0usize;
    for values in [
        &t.state,
        &t.object_features,
        &t.edge_features,
        &t.action_features,
        &t.action_ref_features,
    ] {
        bytes = bytes
            .checked_add(std::mem::size_of_val(values.as_slice()))
            .ok_or("decoded tensor payload overflow")?;
    }
    for values in [
        &t.object_card_ids,
        &t.object_groups,
        &t.object_node_ids,
        &t.edge_source_indices,
        &t.edge_target_indices,
        &t.action_ref_card_ids,
        &t.action_ref_action_indices,
        &t.action_ref_node_indices,
    ] {
        bytes = bytes
            .checked_add(std::mem::size_of_val(values.as_slice()))
            .ok_or("decoded tensor payload overflow")?;
    }
    Ok(bytes)
}

fn plan_v1(
    episodes: &[ExpandedTrajectoryV1],
    max_decoded_tensor_bytes: usize,
    max_groups: usize,
) -> Result<(Vec<GroupJobV1>, Vec<ExpandedModelSourceV1>, usize), String> {
    ensure(
        !episodes.is_empty() && episodes.len() <= 1024,
        "invalid preparation episode count",
    )?;
    let mut sources = Vec::new();
    let mut jobs = Vec::new();
    let mut payload = 0usize;
    // Sequential per-trajectory validation retains the original seat RNG and
    // grouping checks. Only the independent forwards below become parallel.
    for (episode_index, episode) in episodes.iter().enumerate() {
        validate_trajectory(episode)?;
        let opponent = if let Some(source) = &episode.episode.opponent {
            let index = match sources.iter().position(|existing| existing == source) {
                Some(index) => index,
                None => {
                    ensure(
                        sources.len() < MAX_OPPONENTS,
                        "preparation exceeds 32 distinct opponents",
                    )?;
                    sources.push(source.clone());
                    sources.len() - 1
                }
            };
            Some(index)
        } else {
            None
        };
        let mut start = 0;
        while start < episode.decisions.len() {
            let end = start + episode.decisions[start].substep_count as usize;
            for row in &episode.decisions[start..end] {
                payload = payload
                    .checked_add(decoded_payload_bytes(&row.tensor)?)
                    .ok_or("preparation tensor payload overflow")?;
                if payload > max_decoded_tensor_bytes {
                    return Err(format!(
                        "preparation exceeds {} MiB decoded tensor payload",
                        max_decoded_tensor_bytes / MEBIBYTE
                    ));
                }
            }
            if jobs.len() >= max_groups {
                return Err(format!("preparation exceeds {max_groups} physical groups"));
            }
            jobs.push(GroupJobV1 {
                episode: episode_index,
                start,
                end,
                opponent,
            });
            start = end;
        }
    }
    Ok((jobs, sources, payload))
}

/// Each result occupies its original ordinal. After a failure, lower in-flight
/// jobs still finish; monotonic dispatch ensures no lower job was skipped.
/// Higher jobs already in flight may finish, but never affect error selection.
fn ordered_jobs_v1<T: Send, F: Fn(usize) -> Result<T, String> + Sync>(
    workers: usize,
    job_count: usize,
    work: F,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String> {
    ordered_jobs_bounded_v1(workers, job_count, MAX_GROUPS, work)
}

/// [`ordered_jobs_v1`] admitting up to `max_jobs` jobs.
fn ordered_jobs_bounded_v1<T: Send, F: Fn(usize) -> Result<T, String> + Sync>(
    workers: usize,
    job_count: usize,
    max_jobs: usize,
    work: F,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String> {
    ordered_jobs_with_state_bounded_v1(
        workers,
        job_count,
        max_jobs,
        || (),
        |_, ordinal| work(ordinal),
    )
}

/// [`ordered_jobs_v1`] whose jobs also get their worker's own state: made by
/// `state` on that worker's thread, handed to each of its jobs in turn and
/// dropped there. A job's result must not depend on which worker ran it or on
/// what that worker ran before, so state may only hold storage and exact
/// caches. A worker takes no job after one of its own fails or panics (every
/// later ordinal is past the first error), so no job sees state such a job
/// left behind.
#[cfg(test)]
fn ordered_jobs_with_state_v1<S, T, M, F>(
    workers: usize,
    job_count: usize,
    state: M,
    work: F,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String>
where
    T: Send,
    M: Fn() -> S + Sync,
    F: Fn(&mut S, usize) -> Result<T, String> + Sync,
{
    ordered_jobs_with_state_bounded_v1(workers, job_count, MAX_GROUPS, state, work)
}

/// [`ordered_jobs_with_state_v1`] admitting up to `max_jobs` jobs.
fn ordered_jobs_with_state_bounded_v1<S, T, M, F>(
    workers: usize,
    job_count: usize,
    max_jobs: usize,
    state: M,
    work: F,
) -> Result<(Vec<T>, Vec<WorkerTimingV1>), String>
where
    T: Send,
    M: Fn() -> S + Sync,
    F: Fn(&mut S, usize) -> Result<T, String> + Sync,
{
    validate_preparation_workers_v1(workers)?;
    ensure(
        job_count > 0 && job_count <= max_jobs,
        "invalid preparation job count",
    )?;
    let next = AtomicUsize::new(0);
    let first_error = AtomicUsize::new(job_count);
    // Learner threads under CPU placement (L1 partition delta §3.2): each
    // registers before any work.
    let placement = crate::cpu_placement_v1::child_v1(crate::cpu_placement_v1::RoleV1::Learner);
    thread::scope(|scope| {
        let mut handles = Vec::new();
        let mut spawn_error = None;
        for worker in 0..workers.min(job_count) {
            let next = &next;
            let first_error = &first_error;
            let state = &state;
            let work = &work;
            match thread::Builder::new()
                .name(format!("expanded-preparation-{worker}"))
                .stack_size(WORKER_STACK_BYTES)
                .spawn_scoped(scope, move || {
                    let registration = crate::cpu_placement_v1::register_v1(placement);
                    let mut values = Vec::new();
                    // A worker the generation check refuses prepares nothing:
                    // the first job it would take fails with that refusal.
                    if let Err(refused) = registration.work_allowed_v1() {
                        let ordinal = next.fetch_add(1, Ordering::Relaxed);
                        if ordinal < job_count {
                            first_error.fetch_min(ordinal, Ordering::AcqRel);
                            values.push((ordinal, Err(refused)));
                        }
                        let timing = WorkerTimingV1 {
                            worker,
                            completed_groups: values.len(),
                            busy_wall_seconds: 0.0,
                        };
                        return (values, timing);
                    }
                    let mut state = state();
                    let mut busy = 0.0;
                    loop {
                        let ordinal = next.fetch_add(1, Ordering::Relaxed);
                        if ordinal >= job_count || ordinal >= first_error.load(Ordering::Acquire) {
                            break;
                        }
                        let started = Instant::now();
                        let result = catch_unwind(AssertUnwindSafe(|| work(&mut state, ordinal)))
                            .unwrap_or_else(|_| Err("preparation worker panicked".into()));
                        busy += started.elapsed().as_secs_f64();
                        if result.is_err() {
                            first_error.fetch_min(ordinal, Ordering::AcqRel);
                        }
                        values.push((ordinal, result));
                    }
                    let timing = WorkerTimingV1 {
                        worker,
                        completed_groups: values.len(),
                        busy_wall_seconds: busy,
                    };
                    (values, timing)
                }) {
                Ok(handle) => handles.push(handle),
                Err(error) => {
                    first_error.store(0, Ordering::Release);
                    spawn_error = Some(format!(
                        "could not start preparation worker {worker}: {error}"
                    ));
                    break;
                }
            }
        }
        let mut ordered: Vec<Option<Result<T, String>>> = (0..job_count).map(|_| None).collect();
        let mut timings = Vec::new();
        let mut join_error = None;
        for handle in handles {
            match handle.join() {
                Ok((values, timing)) => {
                    timings.push(timing);
                    for (ordinal, result) in values {
                        if ordered[ordinal].replace(result).is_some() {
                            join_error = Some("duplicate preparation result ordinal".to_owned());
                        }
                    }
                }
                Err(_) => {
                    first_error.store(0, Ordering::Release);
                    join_error = Some("preparation worker panicked outside a job".to_owned());
                }
            }
        }
        if let Some(error) = spawn_error.or(join_error) {
            return Err(error);
        }
        let mut results = Vec::with_capacity(job_count);
        for (ordinal, result) in ordered.into_iter().enumerate() {
            match result {
                Some(Ok(value)) => results.push(value),
                Some(Err(error)) => return Err(format!("preparation group {ordinal}: {error}")),
                None => return Err(format!("missing preparation result {ordinal}")),
            }
        }
        Ok((results, timings))
    })
}

/// The same bounded, ordered worker executor for independent pinned input reads.
/// Numeric replay and optimizer work still begin only after all inputs validate.
#[cfg(test)]
pub(super) fn read_trajectories_v1(
    pins: &[PinnedFileV1],
    workers: usize,
) -> Result<Vec<(u64, ExpandedTrajectoryV1)>, String> {
    read_trajectories_bounded_v1(pins, workers, MAX_BATCH_BYTES)
}

/// Reads and parses pinned trajectories in order within the batch bound `batch_bytes`.
pub(super) fn read_trajectories_bounded_v1(
    pins: &[PinnedFileV1],
    workers: usize,
    batch_bytes: u64,
) -> Result<Vec<(u64, ExpandedTrajectoryV1)>, String> {
    // A file parsed ahead by an idle collection worker yields that parse of
    // exactly these bytes instead of a second one.
    let parsed_ahead = AtomicUsize::new(0);
    // Sealed files (`record_envelope_v1`) open only within the batch bound,
    // decided in pin order before any is opened.
    let admitted =
        record_envelope_v1::admit_batch_v1(pins.iter().map(|pin| pin.path.as_path()), batch_bytes)?;
    let read = |ordinal: usize| {
        let bytes = super::read_pinned_shared_v1(&pins[ordinal])?;
        admitted[ordinal].check_v1(&bytes)?;
        let length = record_envelope_v1::record_length_v1(&bytes, MAX_FILE_BYTES)?;
        let episode =
            match trajectory_parse_ahead_v1::take_trajectory_v1(&pins[ordinal].sha256, &bytes) {
                Some(episode) => {
                    parsed_ahead.fetch_add(1, Ordering::Relaxed);
                    episode
                }
                None => {
                    serde_json::from_slice(&record_envelope_v1::open_v1(&bytes, MAX_FILE_BYTES)?)
                        .map_err(err)?
                }
            };
        // The batch bound counts record bytes, sealed (`record_envelope_v1`)
        // or not.
        Ok((length, episode))
    };
    let episodes = if workers == 1 {
        (0..pins.len())
            .map(read)
            .collect::<Result<Vec<_>, String>>()?
    } else {
        ordered_jobs_v1(workers, pins.len(), read)?.0
    };
    eprintln!(
        "update input: {} of {} trajectories parsed ahead",
        parsed_ahead.into_inner(),
        pins.len()
    );
    Ok(episodes)
}

/// Process-wide cache of loaded opponent models keyed by their pinned source.
/// A run's fixed opponents (the block's initial policy and the frozen partner)
/// were parsed from their 20 MB checkpoints twice per update; now each source
/// is loaded once per process and every update receives a private fork
/// (`fork_for_collection_v3`, the path the current model already takes).
/// Replay still checks every row against the rollout's recorded logits, so a
/// fork that scored differently would fail the update rather than pass.
/// Bounded and least-recently-used; entries are immutable once inserted. A
/// policy that cannot be forked is used directly and never cached, as before.
/// Converted (`no_state_digest_v1`) and ordinary entries share the bound, so
/// either kind can evict the other.
///
/// An entry keeps every file its full load read, with the bytes verified
/// against their pins (`opponent_cache_files_v1`). A prepared update's hit
/// rereads them and compares bytes (`holds_bytes_v1`), so any change is a
/// miss whose full load reports exactly its own error; a collection's hit
/// follows the boundary's pin check of the same files
/// (`verify_collection_opponent_sources_v1`). A source of any other kind, or
/// whose checkpoint names a further file (a phase-1 archive-distillation
/// parent), is not kept and loads in full every time.
///
/// 32 entries hold a W5 pool roster (17 fixed opponents and the current
/// model) across iterations; at 8 the roster evicted itself and most pool
/// episodes paid a full load. An entry holds one policy and every verified
/// file of its load: for a W5 net-8 opponent, a 15 MB checkpoint container
/// plus its import inputs (about 30 MB in all; a 20 MB v1 JSON checkpoint or
/// a converted source, which also keeps its base's files, holds more). The
/// bound counts entries, not bytes, so 32 large sources can hold 1 to 2 GB;
/// a run holds only the sources it plays.
const OPPONENT_CACHE_ENTRIES: usize = 32;

struct CachedOpponentV1 {
    source: ExpandedModelSourceV1,
    policy: Arc<FrozenPlayPolicyV1>,
    identity: ExpandedInferenceIdentityV1,
    /// For a converted (`no_state_digest_v1`) policy, the per-forward check
    /// setting it loaded under; a hit must match the current one, as a full
    /// load would.
    no_state_digest_check: Option<bool>,
    /// Every file the full load read, with its verified bytes.
    files: Arc<super::VerifiedFilesV1>,
}

static OPPONENT_CACHE: OnceLock<Mutex<VecDeque<CachedOpponentV1>>> = OnceLock::new();

/// Whether the cache holds `source`. Its checkpoint, if any, was probed clean
/// of a further file when it was kept.
pub(super) fn holds_source_v1(source: &ExpandedModelSourceV1) -> bool {
    OPPONENT_CACHE
        .get()
        .and_then(|cache| cache.lock().ok())
        .is_some_and(|entries| entries.iter().any(|entry| &entry.source == source))
}

/// Load one opponent, forking it from the cache when its source is cached;
/// the flag reports a cache hit. `revalidate`: a hit must first find every
/// file of the entry holding its verified bytes (a prepared update's load);
/// otherwise the caller verified them (a collection, at its boundary).
pub(super) fn load_opponent_cached_v1(
    source: &ExpandedModelSourceV1,
    revalidate: bool,
) -> Result<(LoadedOpponentV1, bool), String> {
    let cache = OPPONENT_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    let cached = {
        let mut entries = cache
            .lock()
            .map_err(|_| "opponent cache poisoned".to_string())?;
        let check = no_state_digest_v1::check_enabled_v1();
        match entries.iter().position(|entry| {
            &entry.source == source && entry.no_state_digest_check.is_none_or(|kept| kept == check)
        }) {
            Some(index) => {
                let entry = entries.remove(index).ok_or("opponent cache index")?;
                let policy = Arc::clone(&entry.policy);
                let identity = entry.identity.clone();
                let files = Arc::clone(&entry.files);
                entries.push_back(entry);
                Some((policy, identity, files))
            }
            None => None,
        }
    };
    // A changed, missing or replaced file makes the hit a miss: the full
    // load below reports exactly its own error.
    let cached = cached.filter(|(_, _, files)| {
        !revalidate
            || files
                .iter()
                .all(|(path, bytes)| no_state_digest_v1::holds_bytes_v1(path, bytes))
    });
    if let Some((policy, identity, _)) = cached {
        // A hit bypasses loading, so the entry's input contract is resolved
        // again: its receipt and its policy must still agree. The receipt's
        // model digest is the policy's model digest (the installed contract's,
        // else the import's), never the effective FlatV7 or FlatV8 identity,
        // which a transferred opponent's import does not carry.
        ensure(
            identity.model.feature_contract_digest == policy.model_feature_contract_digest_v1(),
            "cached opponent no-state-digest contract differs from its receipt",
        )?;
        return Ok((
            LoadedOpponentV1 {
                policy: policy.fork_for_collection_v3()?,
                behavior: ExpandedSeatBehaviorV1 {
                    source: source.clone(),
                    identity,
                },
            },
            true,
        ));
    }
    let (policy, identity) = load_expanded_inference_any_math_v1(source)?;
    // The tag is the check model the loaded policy actually holds, never a
    // setting sampled apart from its load.
    let no_state_digest_check = policy
        .input_contract_v1()
        .map(|_| policy.no_state_digest_check_v1());
    let behavior = ExpandedSeatBehaviorV1 {
        source: source.clone(),
        identity: identity.clone(),
    };
    // The files this load read, verified again; a source the cache cannot
    // re-verify exactly is not kept.
    let files = match super::opponent_cache_files_v1(source) {
        Ok(Some(files)) => Some(Arc::new(files)),
        _ => None,
    };
    match (policy.fork_for_collection_v3(), files) {
        (Ok(fork), Some(files)) => {
            let mut entries = cache
                .lock()
                .map_err(|_| "opponent cache poisoned".to_string())?;
            // Concurrent collectors can miss the same source before either
            // load finishes. Keep one template per descriptor rather than
            // letting duplicate insertions evict the rest of the roster.
            if let Some(index) = entries.iter().position(|entry| &entry.source == source) {
                entries.remove(index);
            }
            while entries.len() >= OPPONENT_CACHE_ENTRIES {
                entries.pop_front();
            }
            entries.push_back(CachedOpponentV1 {
                source: source.clone(),
                policy: Arc::new(policy),
                identity,
                no_state_digest_check,
                files,
            });
            Ok((
                LoadedOpponentV1 {
                    policy: fork,
                    behavior,
                },
                false,
            ))
        }
        (Ok(fork), None) => {
            // Nothing kept for this descriptor may outlive a load that could
            // not re-verify it.
            cache
                .lock()
                .map_err(|_| "opponent cache poisoned".to_string())?
                .retain(|entry| &entry.source != source);
            Ok((
                LoadedOpponentV1 {
                    policy: fork,
                    behavior,
                },
                false,
            ))
        }
        (Err(_), _) => Ok((LoadedOpponentV1 { policy, behavior }, false)),
    }
}

/// Which replayed rows may take a worker's exact row cache
/// (`FrozenPlayPolicyV1::score_replay_tensor_ref_v1`) in place of the
/// reference forward. The row-cached forward is the one collection ran, so a
/// row replayed through it needs another forward to check it as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReplayRowCacheV1 {
    /// No row: every row takes the reference forward.
    Off,
    /// The learner's rows, for a caller whose learner step derives every
    /// learner row's outputs again with its own forward and refuses any bit
    /// that differs from the stored row (the native CPU steps:
    /// `validate_forward_output_bits_v1`). The other seat's rows have no
    /// second check and keep the reference forward.
    LearnerRows,
}

/// The prepared replay with every row through the reference forward.
pub(super) fn prepare_v1<'a>(
    episodes: &'a [ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_groups: usize,
    training_math: TrainingMathV1,
) -> Result<PreparedGroupsV1<'a>, String> {
    prepare_with_row_cache_v1(
        episodes,
        policy,
        learner,
        workers,
        max_prepared_tensor_mebibytes,
        max_groups,
        training_math,
        ReplayRowCacheV1::Off,
    )
}

/// [`prepare_v1`] with `row_cache`'s rows replayed through each worker's
/// exact row cache: the same groups, telemetry and errors.
#[allow(
    clippy::too_many_arguments,
    reason = "prepare_v1's inputs and the row cache choice"
)]
pub(super) fn prepare_with_row_cache_v1<'a>(
    episodes: &'a [ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_groups: usize,
    training_math: TrainingMathV1,
    row_cache: ReplayRowCacheV1,
) -> Result<PreparedGroupsV1<'a>, String> {
    let mut hits = 0;
    let mut prepared = prepare_with_loader_bounded_v1(
        episodes,
        policy,
        learner,
        workers,
        max_prepared_tensor_mebibytes,
        max_groups,
        row_cache,
        |source| {
            let (mut loaded, hit) = load_opponent_cached_v1(source, true)?;
            hits += usize::from(hit);
            bind_opponent_math_v1(source, &mut loaded.policy, training_math)?;
            Ok(loaded)
        },
    )?;
    prepared.telemetry.opponent_cache_hits = hits;
    Ok(prepared)
}

#[cfg(test)]
fn prepare_with_loader_v1<'a, F>(
    episodes: &'a [ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    row_cache: ReplayRowCacheV1,
    load: F,
) -> Result<PreparedGroupsV1<'a>, String>
where
    F: FnMut(&ExpandedModelSourceV1) -> Result<LoadedOpponentV1, String>,
{
    prepare_with_loader_bounded_v1(
        episodes,
        policy,
        learner,
        workers,
        max_prepared_tensor_mebibytes,
        MAX_GROUPS,
        row_cache,
        load,
    )
}

/// [`prepare_with_loader_v1`] with the update's physical-group bound
/// ([`preparation_groups_bound_v1`]).
#[allow(
    clippy::too_many_arguments,
    reason = "prepare_with_loader_v1's inputs, the group bound and the row cache choice"
)]
fn prepare_with_loader_bounded_v1<'a, F>(
    episodes: &'a [ExpandedTrajectoryV1],
    policy: &FrozenPlayPolicyV1,
    learner: &ExpandedSeatBehaviorV1,
    workers: usize,
    max_prepared_tensor_mebibytes: usize,
    max_groups: usize,
    row_cache: ReplayRowCacheV1,
    mut load: F,
) -> Result<PreparedGroupsV1<'a>, String>
where
    F: FnMut(&ExpandedModelSourceV1) -> Result<LoadedOpponentV1, String>,
{
    validate_preparation_workers_v1(workers)?;
    validate_max_prepared_tensor_mebibytes_v1(max_prepared_tensor_mebibytes)?;
    let max_decoded_tensor_bytes = max_prepared_tensor_mebibytes * MEBIBYTE;
    let started = Instant::now();
    let (jobs, sources, payload) = plan_v1(episodes, max_decoded_tensor_bytes, max_groups)?;
    let planning = started.elapsed().as_secs_f64();
    let loading_started = Instant::now();
    let mut loads = 0;
    let mut current_reuses = 0;
    // Error values remain attached to the source rather than returning before
    // an earlier trajectory's replay error has been examined.
    let opponents: Vec<Result<LoadedOpponentV1, String>> = sources
        .iter()
        .map(|source| {
            if source == &learner.source {
                current_reuses += 1;
                policy
                    .fork_for_collection_v3()
                    .map(|policy| LoadedOpponentV1 {
                        policy,
                        behavior: learner.clone(),
                    })
            } else {
                loads += 1;
                load(source)
            }
            .and_then(|loaded| {
                // Every opponent row is replayed under the learner's contract.
                ensure(
                    loaded.policy.input_contract_v1() == policy.input_contract_v1(),
                    "learner and opponent use different no-state-digest contracts",
                )?;
                Ok(loaded)
            })
        })
        .collect();
    let loading = loading_started.elapsed().as_secs_f64();
    let binding_started = Instant::now();
    let bindings: Vec<Result<(), String>> = episodes
        .iter()
        .map(|episode| {
            let other = if let Some(source) = &episode.episode.opponent {
                let index = sources
                    .iter()
                    .position(|candidate| candidate == source)
                    .ok_or("preparation opponent index absent")?;
                Some(opponents[index].as_ref().map_err(Clone::clone)?)
            } else {
                None
            };
            validate_actual_behaviors_v1(episode, learner, other.map(|other| &other.behavior))
        })
        .collect();
    let binding = binding_started.elapsed().as_secs_f64();
    let replay_started = Instant::now();
    // A worker replays the rows `row_cache` names through its own exact row
    // cache: the same outputs, bit for bit, for a fraction of the work.
    let replay_group = |cache: &mut ReplayForwardRowsV1, ordinal: usize| -> Result<_, String> {
        let job = jobs[ordinal];
        bindings[job.episode].as_ref().map_err(Clone::clone)?;
        let trajectory = &episodes[job.episode];
        let opponent = job
            .opponent
            .map(|index| opponents[index].as_ref().map_err(Clone::clone))
            .transpose()?;
        replay_group_v1(
            trajectory,
            job.start..job.end,
            policy,
            opponent,
            row_cache,
            cache,
            |row, tensor| (row, tensor),
        )
        .map(|group| group.map(|(reward, rows)| (reward, job.episode, rows)))
    };
    let (ordered, worker_timings) = ordered_jobs_with_state_bounded_v1(
        workers,
        jobs.len(),
        max_groups,
        ReplayForwardRowsV1::default,
        replay_group,
    )?;
    let replay = replay_started.elapsed().as_secs_f64();
    drop(opponents);
    let groups = ordered.into_iter().flatten().collect();
    Ok(PreparedGroupsV1 {
        groups,
        telemetry: PreparationTelemetryV1 {
            schema: "mtg-kernel-ordered-update-preparation/v1",
            requested_workers: workers,
            started_workers: workers.min(jobs.len()),
            physical_group_jobs: jobs.len(),
            distinct_opponent_sources: sources.len(),
            opponent_load_calls: loads,
            opponent_cache_hits: 0,
            current_model_reuses: current_reuses,
            decoded_tensor_payload_bytes: payload,
            max_decoded_tensor_bytes,
            worker_stack_reservation_bytes: workers.min(jobs.len()) * WORKER_STACK_BYTES,
            validation_and_planning_seconds: planning,
            opponent_loading_seconds: loading,
            behavior_binding_seconds: binding,
            parallel_replay_seconds: replay,
            preparation_elapsed_seconds: started.elapsed().as_secs_f64(),
            worker_timings,
            timing_scope: "wall time, not CPU time or utilization; immutable model loads and replay only; backward/Adam unchanged",
            memory_scope: "decoded numeric tensor payload bound; excludes parsed input, model storage, vector headers, forward scratch and later learner tapes; at most 32 retained opponent policies and 32 worker stacks",
        },
    })
}

type OwnedReplayRowsV1 = (i8, Vec<NativeFlatDecisionTensorV2>);

fn replay_group_v1<'a, T>(
    trajectory: &'a ExpandedTrajectoryV1,
    range: std::ops::Range<usize>,
    policy: &FrozenPlayPolicyV1,
    opponent: Option<&LoadedOpponentV1>,
    row_cache: ReplayRowCacheV1,
    cache: &mut ReplayForwardRowsV1,
    keep: impl Fn(&'a DecisionRecordV1, NativeFlatDecisionTensorV2) -> T,
) -> Result<Option<(i8, Vec<T>)>, String> {
    let first = &trajectory.decisions[range.start];
    let learner_rows = first.actor == trajectory.episode.learner_seat;
    let acting = if learner_rows {
        policy
    } else {
        opponent.map_or(policy, |other| &other.policy)
    };
    let contract = trajectory_contract_v1(trajectory)?;
    contract.require_policy_contract_v1(policy)?;
    let cached = learner_rows && row_cache == ReplayRowCacheV1::LearnerRows;
    let mut rows = Vec::new();
    for row in &trajectory.decisions[range] {
        let common = row.tensor.tensor();
        let output = acting.score_replay_tensor_ref_v1(
            contract.generation,
            &common,
            &row.tensor.pairing_node_indices,
            cached.then_some(&mut *cache),
        )?;
        ensure(
            bits(&output.logits) == row.logits && output.value.to_bits() == row.value,
            "stored tensor does not reproduce rollout outputs",
        )?;
        if learner_rows {
            rows.push(keep(row, common));
        }
    }
    Ok((!rows.is_empty()).then(|| {
        (
            trajectory.terminal.terminal_reward[first.actor as usize] as i8,
            rows,
        )
    }))
}

pub(super) struct StagedGroupsV1 {
    rows: Vec<(usize, OwnedReplayRowsV1)>,
}

impl StagedGroupsV1 {
    pub(super) fn bind(
        self,
        ordinal: usize,
        episode: &ExpandedTrajectoryV1,
    ) -> impl Iterator<Item = LearnerTensorGroupV1<'_>> {
        self.rows
            .into_iter()
            .map(move |(start, (reward, tensors))| {
                let decisions = &episode.decisions[start..start + tensors.len()];
                (reward, ordinal, decisions.iter().zip(tensors).collect())
            })
    }
}

pub(super) struct SlotReplayPlanV1 {
    jobs: Vec<GroupJobV1>,
    pub(super) payload: usize,
}

impl SlotReplayPlanV1 {
    pub(super) fn new(
        episode: &ExpandedTrajectoryV1,
        max_bytes: usize,
        max_groups: usize,
    ) -> Result<Self, String> {
        let (jobs, _, payload) = plan_v1(std::slice::from_ref(episode), max_bytes, max_groups)?;
        Ok(Self { jobs, payload })
    }

    pub(super) fn len(&self) -> usize {
        self.jobs.len()
    }

    pub(super) fn replay(
        self,
        trajectory: &ExpandedTrajectoryV1,
        policy: &FrozenPlayPolicyV1,
        learner: &ExpandedSeatBehaviorV1,
        opponent: Option<&LoadedOpponentV1>,
        cache: &mut ReplayForwardRowsV1,
    ) -> Result<StagedGroupsV1, String> {
        if let Some(opponent) = opponent {
            ensure(
                opponent.policy.input_contract_v1() == policy.input_contract_v1(),
                "learner and opponent use different no-state-digest contracts",
            )?;
        }
        validate_actual_behaviors_v1(trajectory, learner, opponent.map(|other| &other.behavior))?;
        let mut rows = Vec::new();
        for job in self.jobs {
            if let Some(group) = replay_group_v1(
                trajectory,
                job.start..job.end,
                policy,
                opponent,
                ReplayRowCacheV1::LearnerRows,
                cache,
                |_, tensor| tensor,
            )? {
                rows.push((job.start, group));
            }
        }
        Ok(StagedGroupsV1 { rows })
    }
}

#[cfg(test)]
mod tests;
