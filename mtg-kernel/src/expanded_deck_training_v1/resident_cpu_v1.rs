//! Synchronous, in-process CPU learner for staged full-seat trajectories.

use super::binary_trajectory_v1::BinaryTrajectoryV1;
use super::*;
pub use crate::training_math_v1::TrainingMathV1;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(crate) struct ResidentCpuV1 {
    pub(super) learner: Option<LearnerStateV1>,
}

pub(crate) struct LearnerStateV1 {
    pub(super) source: ExpandedModelSourceV1,
    pub(super) state_sha256: String,
    pub(super) policy: FrozenPlayPolicyV1,
    pub(super) state: NativePolicyValueTrainStateV1,
}

impl LearnerStateV1 {
    pub(super) fn reverify_v1(&self) -> Result<(), String> {
        verify_fresh_import_v1(&self.source)?;
        check_pinned_v1(
            self.source
                .checkpoint
                .as_ref()
                .ok_or("resident state lacks its checkpoint")?,
        )
    }
}

pub(crate) fn verify_fresh_import_v1(source: &ExpandedModelSourceV1) -> Result<(), String> {
    let bytes = read_pinned_shared_v1(&source.play_import)?;
    let descriptor = fresh_initialization_source::parse_source_v1(&bytes).map_err(|error| {
        format!("resident CPU learner requires a fresh initialization source: {error}")
    })?;
    fresh_initialization_source::reverify_input_files_v1(&descriptor)
}

/// Batch admission checks the frozen schedule against numeric slot order.
/// The update replays behavior and checks full trajectory semantics as usual.
pub struct OrderedTrajectoryBatchV1(Vec<ExpandedTrajectoryV1>);

impl OrderedTrajectoryBatchV1 {
    /// Every slot must carry its scheduled episode, with a changed seed
    /// only when the pinned refusal ledger derives that retry.
    pub fn verify_v1(
        records: Vec<BinaryTrajectoryV1>,
        episodes: &[ExpandedEpisodeV1],
        behavior_state_sha256: &str,
        sampler: CollectionSamplerV1,
        math: TrainingMathV1,
        ledger: Option<&PinnedFileV1>,
        max_batch_bytes: u64,
    ) -> Result<Self, String> {
        ensure(
            records.len() == episodes.len() && (1..=1024).contains(&episodes.len()),
            "collection episode count differs",
        )?;
        let overrides = match ledger {
            Some(pin) => ledgered_retry_seed_overrides_v1(pin, episodes)?,
            None => vec![None; episodes.len()],
        };
        let mut payload = 0u64;
        for ((record, episode), seed) in records.iter().zip(episodes).zip(overrides) {
            let record = &record.0;
            let mut expected = episode.clone();
            if let Some(seed) = seed {
                expected.seed = seed;
            }
            ensure(
                record.episode == expected,
                "staged episode assignment differs",
            )?;
            ensure(
                record.behavior_state_sha256 == behavior_state_sha256
                    && record.learner_sampler.as_deref() == sampler.identity_v1()
                    && record.training_math == math
                    && record.input_contract.is_none(),
                "staged trajectory behavior differs",
            )?;
            payload = payload.saturating_add(binary_trajectory_v1::tensor_payload_bytes_v1(record));
            if payload > max_batch_bytes {
                return Err(record_envelope_v1::batch_bound_error_v1(max_batch_bytes));
            }
        }
        Ok(Self(records.into_iter().map(|record| record.0).collect()))
    }
}

pub(crate) struct StagedCollectionV1 {
    batch: OrderedTrajectoryBatchV1,
    prepared: Option<persistent_actors_v1::StagedUpdateV1>,
    receipt: Value,
    directory: PathBuf,
    workers: usize,
    envelope: RecordEnvelopeV1,
    max_batch_bytes: u64,
    pub(crate) collection_finished_unix_ns: Option<u64>,
}

impl StagedCollectionV1 {
    /// Builds the publication input for a verified numeric batch received
    /// from external actors. The learner will prepare and replay its rows.
    pub(crate) fn from_verified_records_v1(
        batch: OrderedTrajectoryBatchV1,
        receipt: Value,
        directory: PathBuf,
        workers: usize,
        envelope: RecordEnvelopeV1,
        max_batch_bytes: u64,
    ) -> Result<Self, String> {
        phase1_parallel_collection::validate_collection_workers_v1(workers)?;
        Ok(Self {
            batch,
            prepared: None,
            receipt,
            directory,
            workers,
            envelope,
            max_batch_bytes,
            collection_finished_unix_ns: None,
        })
    }

    pub(crate) fn last_finished_v1(&self) -> Option<f64> {
        self.receipt["last_episode_finished_seconds"].as_f64()
    }
}

impl ResidentCpuV1 {
    pub(crate) fn collect_v1<'a>(
        &'a self,
        command: ExpandedTrainingCommandV1,
        behavior_state_sha256: &str,
        mut staging: persistent_actors_v1::StagedCollectionV1<'a>,
    ) -> Result<StagedCollectionV1, String> {
        let ExpandedTrainingCommandV1::CollectParallel {
            episodes,
            collection_sampler,
            training_math,
            ex1: None,
            record_envelope,
            shard: None,
            output_directory,
            ..
        } = &command
        else {
            return Err("resident CPU collection needs ordinary parallel actors".into());
        };
        let directory = output_directory.clone();
        let (episodes, collection_sampler, training_math, envelope) = (
            episodes.clone(),
            *collection_sampler,
            *training_math,
            *record_envelope,
        );
        let max_batch_bytes = staging.max_batch_bytes;
        let workers = staging.workers.preparer_count();
        staging.deferred_records = Some(Vec::new());
        staging.resident_learner = self.learner.as_ref();
        let receipt = execute_with_staging_v1(command, Some(&mut staging), None)?;
        let records = staging
            .deferred_records
            .take()
            .ok_or("deferred records are missing")?;
        let prepared = staging
            .update
            .take()
            .ok_or("staged preparation is missing")?;
        let ledger = receipt
            .get("non_natural_ledger")
            .map(|pin| serde_json::from_value(pin.clone()).map_err(err))
            .transpose()?;
        let batch = OrderedTrajectoryBatchV1::verify_v1(
            records,
            &episodes,
            behavior_state_sha256,
            collection_sampler,
            training_math,
            ledger.as_ref(),
            max_batch_bytes,
        )?;
        #[cfg(test)]
        interrupt_v1(InterruptionV1::Staged)?;
        let mut collection = StagedCollectionV1::from_verified_records_v1(
            batch,
            receipt,
            directory,
            workers,
            envelope,
            max_batch_bytes,
        )?;
        collection.prepared = Some(prepared);
        collection.collection_finished_unix_ns = staging.collection_finished_unix_ns;
        Ok(collection)
    }

    pub(crate) fn update_v1(
        &mut self,
        command: ExpandedTrainingCommandV1,
        staged: StagedCollectionV1,
        bind_publication: impl FnOnce(PinnedFileV1, &[PinnedFileV1]) -> Result<(), String>,
    ) -> Result<Value, String> {
        let ExpandedTrainingCommandV1::UpdatePrepared {
            source,
            trajectories,
            learning_rate,
            value_coefficient,
            update_backend,
            update_backward_execution,
            loss_selection,
            output_directory,
            preparation_workers,
            max_prepared_tensor_mebibytes,
            max_trajectory_batch_mebibytes,
            line_b: None,
            training_math,
            record_format,
            record_envelope,
        } = command
        else {
            return Err("resident CPU learner needs an ordinary prepared update".into());
        };
        ensure(
            trajectories.is_empty()
                && update_backend.is_cpu()
                && update_backward_execution.is_sequential()
                && source.s_learner.is_none(),
            "incompatible resident CPU update",
        )?;
        let StagedCollectionV1 {
            batch,
            prepared,
            mut receipt,
            directory,
            workers,
            envelope,
            max_batch_bytes,
            ..
        } = staged;
        let records = &batch.0;
        let parent = capture_existing_publication_parent_v1(&directory).map_err(err)?;
        let bracketed = verified_bytes_cache_v1::global_v1().resident_v1();
        std::thread::scope(|scope| {
            #[cfg(test)]
            let timing = WRITER_TIMING_V1.with(std::cell::Cell::get);
            #[cfg(test)]
            let (release, writer_wait) = std::sync::mpsc::sync_channel(1);
            #[cfg(test)]
            let (writer_finished, learner_wait) = std::sync::mpsc::sync_channel(1);
            let stage_parent = &parent;
            let collect_directory = &directory;
            let writer = std::thread::Builder::new()
                .name("canonical-trajectory-writer".into())
                .spawn_scoped(scope, move || {
                    #[cfg(test)]
                    if timing == WriterTimingV1::AfterLearner {
                        writer_wait.recv().map_err(err)?;
                    }
                    let total = AtomicU64::new(0);
                    let result = phase1_parallel_collection::ordered_parallel_jobs_v1(
                        vec![(); workers.min(records.len())],
                        records.len(),
                        |_, slot| {
                            let name = format!("episode-{slot:04}.json");
                            let record = serialize_json_v1(&name, &records[slot])?;
                            total
                                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |total| {
                                    total
                                        .checked_add(record.len() as u64)
                                        .filter(|&next| next <= max_batch_bytes)
                                })
                                .map_err(|_| {
                                    record_envelope_v1::batch_bound_error_v1(max_batch_bytes)
                                })?;
                            let bytes = Arc::new(envelope.seal_owned_v1(record)?);
                            ensure(
                                bytes.len() as u64 <= MAX_FILE_BYTES,
                                "output exceeds file size limit",
                            )?;
                            let stage_name = format!(".{name}.stage");
                            let staged = crate::durable_publication_v1::stage_new_bytes_v1(
                                stage_parent,
                                stage_name.as_ref(),
                                name.as_ref(),
                                &bytes,
                                bracketed,
                            )
                            .map_err(err)?;
                            Ok((collect_directory.join(name), bytes, staged))
                        },
                        || {},
                    );
                    #[cfg(test)]
                    if timing == WriterTimingV1::BeforeLearner {
                        writer_finished.send(()).map_err(err)?;
                    }
                    result.map(|(staged, _)| staged)
                })
                .map_err(err)?;
            #[cfg(test)]
            if timing == WriterTimingV1::BeforeLearner {
                learner_wait.recv().map_err(err)?;
            }
            let publish = || {
                #[cfg(test)]
                if timing == WriterTimingV1::AfterLearner {
                    release.send(()).map_err(err)?;
                }
                let staged = writer.join().map_err(|_| "canonical writer panicked")??;
                #[cfg(test)]
                interrupt_v1(InterruptionV1::Written)?;
                let mut pins = Vec::with_capacity(staged.len());
                for (path, bytes, staged) in staged {
                    let written = staged.finish_v1(&parent, &bytes).map_err(err)?;
                    let sha256 = hex(&written.sha256());
                    verified_bytes_cache_v1::global_v1()
                        .record_verified_shared_v1(&path, &sha256, bytes);
                    pins.push(PinnedFileV1 { path, sha256 });
                }
                receipt["trajectories"] = json!(pins);
                let collection = publish_json(&directory, "collection.json", &receipt)?;
                bind_publication(collection, &pins)?;
                Ok(pins)
            };
            execute_update_inner_v1(
                source,
                trajectories,
                learning_rate,
                value_coefficient,
                update_backend,
                update_backward_execution,
                loss_selection,
                output_directory,
                Some(preparation_workers),
                max_prepared_tensor_mebibytes,
                trajectory_batch_bytes_v1(max_trajectory_batch_mebibytes),
                None,
                None,
                None,
                None,
                None,
                training_math,
                record_format,
                record_envelope,
                prepared,
                Some(UpdateInputV1 {
                    batch: records,
                    publish: Box::new(publish),
                    resident: &mut self.learner,
                }),
            )
        })
    }
}

type PublishRecordsV1<'a> = dyn FnOnce() -> Result<Vec<PinnedFileV1>, String> + 'a;

pub(super) struct UpdateInputV1<'a> {
    pub(super) batch: &'a [ExpandedTrajectoryV1],
    pub(super) publish: Box<PublishRecordsV1<'a>>,
    pub(super) resident: &'a mut Option<LearnerStateV1>,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum InterruptionV1 {
    Staged,
    Prepared,
    Updated,
    Written,
}

#[cfg(test)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum WriterTimingV1 {
    Overlap,
    BeforeLearner,
    AfterLearner,
}

#[cfg(test)]
thread_local! {
    pub(crate) static WRITER_TIMING_V1: std::cell::Cell<WriterTimingV1> = const {
        std::cell::Cell::new(WriterTimingV1::Overlap)
    };
    pub(crate) static INTERRUPT_V1: std::cell::Cell<Option<InterruptionV1>> = const {
        std::cell::Cell::new(None)
    };
}

#[cfg(test)]
pub(super) fn interrupt_v1(point: InterruptionV1) -> Result<(), String> {
    if INTERRUPT_V1.with(|slot| slot.get() == Some(point)) {
        INTERRUPT_V1.with(|slot| slot.set(None));
        Err(format!("resident CPU interruption at {point:?}"))
    } else {
        Ok(())
    }
}
