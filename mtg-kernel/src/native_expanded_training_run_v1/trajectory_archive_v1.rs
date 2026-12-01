//! Archive-light (speed roadmap E6): how a run stores the trajectory bytes
//! of its committed updates.
//!
//! `full`, the default, keeps every trajectory, exactly as before, and is
//! never serialized: every existing config keeps its wire bytes, its run
//! identity and its receipts. `light` keeps the trajectory files of a pinned,
//! seed-derived sample of updates, one in every aligned block of
//! `sample_interval` lineage updates (`retains_update_v1`), and deletes the
//! other updates' trajectory files once their iteration has committed
//! (`prune_committed_v1`). Nothing else changes. The collection and update
//! commands are the full run's, so every trajectory, checkpoint and state
//! digest is the full run's too. Every checkpoint is kept, at today's cadence
//! of one per update, and so are the collection and update receipts, the
//! commands and any retry ledger.
//!
//! A non-default archive records its options in run.json, in every iteration
//! receipt and in the completion, with a chain over the ordered trajectory
//! digests of each update (`chain_link_v1`). The chain of a default full run
//! is the same function of its receipts (`verify_trajectory_archive_v1`), so a
//! matched full and light pair have the same chain. An unretained update's
//! digests resolve by regeneration (`regenerate_trajectories_v1`): its
//! collection runs again from the retained collecting checkpoint with the
//! run's pinned build into private scratch, and every regenerated digest must
//! equal the committed one and reproduce the chain link. Hash-resolving audits
//! stay absolute: a retained file must be present and match its pin, and an
//! unretained one resolves only by regeneration.
//!
//! The mode never switches in place: resuming a run directory under other
//! archive options is refused. A switch is a separate checkpoint continuation
//! (a new output directory from the last checkpoint), whose
//! `previous_iteration` pins the prior segment's last iteration receipt and
//! starts the new chain from it.

use super::*;

/// The schema, and the domain of every chain digest.
pub const TRAJECTORY_CHAIN_SCHEMA_V1: &str = "mtg-kernel-trajectory-chain/v1";
const SAMPLE_DOMAIN_V1: &[u8] = b"mtg-kernel-trajectory-archive-sample/v1";
const MAX_SAMPLE_INTERVAL_V1: u32 = 4096;
const ITERATION_SCHEMA_V1: &str = "mtg-kernel-native-expanded-iteration/v1";

/// A run's trajectory archive (`trajectory_archive` in the run config).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TrajectoryArchiveV1 {
    /// Every committed trajectory is kept (the default).
    Full {
        /// The prior segment's last iteration receipt, when this run
        /// continues it (`chain_genesis_v1`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_iteration: Option<PinnedFileV1>,
    },
    /// The committed trajectories of one pinned, seed-derived update in
    /// every aligned block of `sample_interval` lineage updates are kept.
    Light {
        sample_interval: u32,
        sample_seed: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_iteration: Option<PinnedFileV1>,
    },
}

impl Default for TrajectoryArchiveV1 {
    fn default() -> Self {
        Self::Full {
            previous_iteration: None,
        }
    }
}

fn is_sha256_hex_v1(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

impl TrajectoryArchiveV1 {
    /// The serde skip predicate: absence and an explicit plain `full` share
    /// bytes, and neither records anything new.
    pub fn is_default_full(&self) -> bool {
        matches!(
            self,
            Self::Full {
                previous_iteration: None
            }
        )
    }

    pub(super) fn previous_iteration_v1(&self) -> Option<&PinnedFileV1> {
        match self {
            Self::Full { previous_iteration }
            | Self::Light {
                previous_iteration, ..
            } => previous_iteration.as_ref(),
        }
    }

    /// Whether the update at lineage position `update` (the learner's Adam
    /// step before the update, the same in every segment of a lineage) keeps
    /// its trajectory files. Light keeps exactly one update per aligned block
    /// of `sample_interval`: the one at offset `sample_offset_v1` of its block.
    pub fn retains_update_v1(&self, update: u64) -> bool {
        match self {
            Self::Full { .. } => true,
            Self::Light {
                sample_interval,
                sample_seed,
                ..
            } => {
                // Validation admits 2..=4096; an unvalidated zero keeps all.
                let interval = u64::from(*sample_interval).max(1);
                update % interval == sample_offset_v1(*sample_seed, update / interval, interval)
            }
        }
    }

    /// The config-level checks (`NativeExpandedTrainingRunV1::validate_v1`).
    /// A non-default archive covers the ordinary update, whose collection a
    /// regeneration replays from its run plan alone.
    pub(super) fn validate_v1(&self, config: &NativeExpandedTrainingRunV1) -> Result<(), String> {
        if self.is_default_full() {
            return Ok(());
        }
        if let Self::Light {
            sample_interval, ..
        } = self
        {
            check(
                (2..=MAX_SAMPLE_INTERVAL_V1).contains(sample_interval),
                "trajectory_archive sample_interval must be in 2..=4096",
            )?;
        }
        if let Some(pin) = self.previous_iteration_v1() {
            check(
                pin.path.is_absolute() && is_sha256_hex_v1(&pin.sha256),
                "trajectory_archive previous_iteration requires an absolute SHA-256 pin",
            )?;
            check(
                config.initial_source.checkpoint.is_some(),
                "trajectory_archive previous_iteration requires a run that starts from a checkpoint",
            )?;
        }
        check(
            config.ex1.is_none()
                && config.search_targets.is_none()
                && config.e_supported.is_none()
                && config.soft_q.is_none()
                && config.encoder_refusal_voids.is_none(),
            "a non-default trajectory_archive covers the ordinary update only, without EX1, \
             search targets, E, SQ1 or encoder refusal voids",
        )
    }

    /// The chain a run starts from, after its start identity is loaded: none
    /// for the default archive; otherwise the genesis, once a continued
    /// receipt is verified as the one whose output is this run's start.
    pub(super) fn start_chain_v1(
        &self,
        identity_at_start: &ExpandedInferenceIdentityV1,
    ) -> Result<Option<String>, String> {
        if self.is_default_full() {
            return Ok(None);
        }
        if let Some(pin) = self.previous_iteration_v1() {
            let record = read_pin(pin)?;
            check(
                record["schema"] == ITERATION_SCHEMA_V1
                    && record["output_identity"] == value(identity_at_start)?,
                "trajectory_archive previous_iteration does not match the start checkpoint",
            )?;
        }
        Ok(Some(chain_genesis_v1(self.previous_iteration_v1())))
    }

    /// A completed iteration receipt must name exactly this run's archive
    /// options, and the default archive none.
    pub(super) fn check_receipt_options_v1(&self, receipt: &Value) -> Result<(), String> {
        let recorded = receipt.get("trajectory_archive");
        if self.is_default_full() {
            return check(
                recorded.is_none(),
                "a run with the default full archive recovered an archive receipt",
            );
        }
        check(
            recorded.and_then(|record| record.get("options")) == Some(&value(self)?),
            "iteration receipt archive options differ from the run's pinned options",
        )
    }

    /// The `trajectory_archive` member of a newly committed iteration
    /// receipt. `trajectories` are the committed pins, still all on disk.
    pub(super) fn iteration_record_v1(
        &self,
        chain_previous: &str,
        iteration: usize,
        update: u64,
        behavior_state_sha256: &str,
        trajectories: &[PinnedFileV1],
    ) -> Result<Value, String> {
        let bytes = trajectory_bytes_v1(trajectories)?;
        self.record_v1(
            chain_previous,
            iteration,
            update,
            behavior_state_sha256,
            trajectories,
            bytes,
        )
    }

    fn record_v1(
        &self,
        chain_previous: &str,
        iteration: usize,
        update: u64,
        behavior_state_sha256: &str,
        trajectories: &[PinnedFileV1],
        trajectory_bytes: u64,
    ) -> Result<Value, String> {
        Ok(json!({
            "options": self,
            "lineage_update": update,
            "retained": self.retains_update_v1(update),
            "trajectory_bytes": trajectory_bytes,
            "chain_previous": chain_previous,
            "chain": chain_link_v1(
                chain_previous,
                iteration,
                update,
                behavior_state_sha256,
                trajectories,
            )?,
        }))
    }

    /// A completed iteration's record against what this run derives for it:
    /// the options, the sample decision, the chain link over the committed
    /// pins and, while every file is present, their total length. Returns the
    /// link the next iteration chains from.
    pub(super) fn check_iteration_record_v1(
        &self,
        receipt: &Value,
        chain_previous: &str,
        iteration: usize,
        update: u64,
        behavior_state_sha256: &str,
        trajectories: &[PinnedFileV1],
    ) -> Result<String, String> {
        let recorded = receipt
            .get("trajectory_archive")
            .ok_or("iteration receipt lacks its trajectory archive record")?;
        let bytes = recorded["trajectory_bytes"]
            .as_u64()
            .ok_or("iteration receipt lacks its trajectory byte count")?;
        if trajectories.iter().all(|pin| pin.path.exists()) {
            check(
                trajectory_bytes_v1(trajectories)? == bytes,
                "iteration receipt trajectory byte count differs from its files",
            )?;
        }
        let expected = self.record_v1(
            chain_previous,
            iteration,
            update,
            behavior_state_sha256,
            trajectories,
            bytes,
        )?;
        check(
            *recorded == expected,
            "iteration receipt trajectory archive record or chain differs",
        )?;
        Ok(expected["chain"].as_str().unwrap_or_default().to_owned())
    }

    /// Whether a committed iteration's trajectories were pruned (in whole or
    /// in part, after a crash during the prune): its update is unretained
    /// and a committed trajectory file is absent.
    pub(super) fn pruned_v1(&self, update: u64, collection: &PinnedFileV1) -> Result<bool, String> {
        if self.retains_update_v1(update) {
            return Ok(false);
        }
        Ok(committed_trajectories_v1(collection)?
            .iter()
            .any(|pin| !pin.path.exists()))
    }

    /// Deletes the committed trajectory files of iteration `index` of the run
    /// at `root` when this archive does not retain its update; nothing
    /// otherwise. Idempotent: a resume finishes an interrupted prune. Only
    /// `episode-NNNN.json` files directly in the iteration's own collect
    /// directory are touched; commands, receipts, ledgers and checkpoints
    /// stay. Returns the number of files deleted.
    pub(super) fn prune_committed_v1(
        &self,
        root: &Path,
        index: usize,
        update: u64,
        collection: &PinnedFileV1,
        trajectories: &[PinnedFileV1],
    ) -> Result<usize, String> {
        if self.retains_update_v1(update) {
            return Ok(0);
        }
        let directory = collection
            .path
            .parent()
            .ok_or("collection receipt has no directory")?;
        let attempt = directory.parent().ok_or("collection has no attempt")?;
        check(
            directory.file_name().and_then(|name| name.to_str()) == Some("collect")
                && attempt
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("attempt-"))
                && attempt.parent()
                    == Some(
                        root.join("iterations")
                            .join(format!("{index:06}"))
                            .as_path(),
                    ),
            "a pruned collection lies outside its iteration's attempt",
        )?;
        for (slot, pin) in trajectories.iter().enumerate() {
            check(
                pin.path.parent() == Some(directory)
                    && pin.path.file_name().and_then(|name| name.to_str())
                        == Some(format!("episode-{slot:04}.json").as_str()),
                "a pruned trajectory lies outside its collect directory",
            )?;
        }
        // The path chain holds no link or reparse point, so a deletion
        // cannot reach into another tree.
        let parent = capture_existing_publication_parent_v1(directory).map_err(err)?;
        let mut removed = 0;
        for pin in trajectories {
            match fs::symlink_metadata(&pin.path) {
                Ok(metadata) => {
                    check(
                        metadata.is_file(),
                        "a pruned trajectory path is not a regular file",
                    )?;
                    fs::remove_file(&pin.path).map_err(err)?;
                    removed += 1;
                    #[cfg(test)]
                    if take_fail_during_prune_for_test_v1(index) {
                        return Err("failpoint: during prune".into());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        crate::durable_publication_v1::sync_parent_namespace_v1(&parent).map_err(err)?;
        Ok(removed)
    }
}

/// The retained offset in block `block`: the first eight bytes, little
/// endian, of SHA-256 over the sample domain, a zero byte, the seed and the
/// block (each a little-endian u64), modulo `interval` (at least one).
pub fn sample_offset_v1(seed: u64, block: u64, interval: u64) -> u64 {
    let mut hasher = Sha256::new();
    hasher.update(SAMPLE_DOMAIN_V1);
    hasher.update([0u8]);
    hasher.update(seed.to_le_bytes());
    hasher.update(block.to_le_bytes());
    let digest = hasher.finalize();
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(first) % interval.max(1)
}

/// Where a run's chain starts: 64 zeros, or for a continuation the digest of
/// the chain domain, `\0continues\0` and the continued receipt's SHA-256,
/// which binds that receipt and through it every earlier pin.
pub fn chain_genesis_v1(previous_iteration: Option<&PinnedFileV1>) -> String {
    match previous_iteration {
        None => "0".repeat(64),
        Some(pin) => {
            let mut hasher = Sha256::new();
            hasher.update(TRAJECTORY_CHAIN_SCHEMA_V1.as_bytes());
            hasher.update(b"\0continues\0");
            hasher.update(pin.sha256.as_bytes());
            format!("{:x}", hasher.finalize())
        }
    }
}

/// One update's chain link: SHA-256 over the chain domain, a zero byte, the
/// previous link, the run iteration and lineage update (little-endian u64s),
/// the collecting state's digest, the trajectory count (a little-endian u64)
/// and every trajectory SHA-256 in schedule order, digests as lowercase hex.
/// It reads no path, so it is the same for every archive mode.
pub fn chain_link_v1(
    previous: &str,
    iteration: usize,
    update: u64,
    behavior_state_sha256: &str,
    trajectories: &[PinnedFileV1],
) -> Result<String, String> {
    check(
        is_sha256_hex_v1(previous)
            && is_sha256_hex_v1(behavior_state_sha256)
            && trajectories.iter().all(|pin| is_sha256_hex_v1(&pin.sha256)),
        "trajectory chain input is not a lowercase SHA-256",
    )?;
    let mut hasher = Sha256::new();
    hasher.update(TRAJECTORY_CHAIN_SCHEMA_V1.as_bytes());
    hasher.update([0u8]);
    hasher.update(previous.as_bytes());
    hasher.update((iteration as u64).to_le_bytes());
    hasher.update(update.to_le_bytes());
    hasher.update(behavior_state_sha256.as_bytes());
    hasher.update((trajectories.len() as u64).to_le_bytes());
    for pin in trajectories {
        hasher.update(pin.sha256.as_bytes());
    }
    Ok(format!("{:x}", hasher.finalize()))
}

fn trajectory_bytes_v1(trajectories: &[PinnedFileV1]) -> Result<u64, String> {
    trajectories.iter().try_fold(0u64, |total, pin| {
        let length = fs::metadata(&pin.path).map_err(err)?.len();
        total
            .checked_add(length)
            .ok_or_else(|| "trajectory byte count overflow".to_owned())
    })
}

/// The committed trajectory pins of `collection`, through its pin.
fn committed_trajectories_v1(collection: &PinnedFileV1) -> Result<Vec<PinnedFileV1>, String> {
    let document = read_pin(collection)?;
    serde_json::from_value(document["trajectories"].clone()).map_err(err)
}

/// `validate_collection` for a committed iteration whose unretained
/// trajectories were pruned. The receipt-level checks are the same; the
/// collection must hold one pin per scheduled episode, a retry ledger must
/// still verify against the schedule, a trajectory file still present must
/// match its pin, and an absent one resolves only by regeneration. The
/// per-trajectory schedule checks ran before the iteration committed, and the
/// iteration receipt's chain link binds these same pins.
#[allow(clippy::too_many_arguments)]
pub(super) fn validate_pruned_collection_v1(
    collection: &PinnedFileV1,
    source: &ExpandedModelSourceV1,
    episodes: &[ExpandedEpisodeV1],
    before: &ExpandedInferenceIdentityV1,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
) -> Result<Vec<PinnedFileV1>, String> {
    let document = read_pin(collection)?;
    check(
        document["complete"] == true
            && document["source"] == value(source)?
            && document["behavior_state_sha256"] == before.state_sha256,
        "collection source/state does not match iteration",
    )?;
    check(
        document.get("collection_sampler").and_then(Value::as_str)
            == collection_sampler.identity_v1(),
        "collection sampler differs from the run config",
    )?;
    check(
        document.get("training_math").and_then(Value::as_str) == training_math.identity_v1(),
        "collection training math differs from the run config",
    )?;
    check(
        document.get("input_contract") == input_contract,
        "collection no-state-digest contract differs from the run's",
    )?;
    check(
        [
            "encoder_refusal_void_ledger",
            "encoder_refusal_attempts",
            "encoder_refusal_voids",
            "encoder_refusal_void_summary",
        ]
        .iter()
        .all(|key| document.get(*key).is_none()),
        "collection carries encoder refusal void metadata the run did not declare",
    )?;
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
    check(
        trajectories.len() == episodes.len(),
        "collection episode count differs",
    )?;
    if let Some(ledger) = document
        .get("non_natural_ledger")
        .filter(|ledger| !ledger.is_null())
    {
        let ledger: PinnedFileV1 = serde_json::from_value(ledger.clone()).map_err(err)?;
        crate::expanded_deck_training_v1::ledgered_retry_seed_overrides_v1(&ledger, episodes)?;
    }
    for trajectory in &trajectories {
        check(
            is_sha256_hex_v1(&trajectory.sha256),
            "collection trajectory pin is not a SHA-256",
        )?;
        if trajectory.path.exists() {
            verify_pin(trajectory)?;
        }
    }
    eprintln!(
        "collection validation: {} trajectories pruned by the light archive",
        trajectories
            .iter()
            .filter(|trajectory| !trajectory.path.exists())
            .count()
    );
    Ok(trajectories)
}

#[cfg(test)]
thread_local! {
    static FAIL_BEFORE_PRUNE_FOR_TEST_V1: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    static FAIL_DURING_PRUNE_FOR_TEST_V1: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

/// Fails the run once, after iteration `iteration`'s receipt is published
/// and before its prune.
#[cfg(test)]
pub(super) fn arm_fail_before_prune_for_test_v1(iteration: usize) {
    FAIL_BEFORE_PRUNE_FOR_TEST_V1.with(|slot| slot.set(Some(iteration)));
}

#[cfg(test)]
pub(super) fn take_fail_before_prune_for_test_v1(iteration: usize) -> bool {
    FAIL_BEFORE_PRUNE_FOR_TEST_V1
        .with(|slot| slot.get() == Some(iteration) && slot.take().is_some())
}

/// Fails the run once, after iteration `iteration`'s prune deleted its first
/// file.
#[cfg(test)]
pub(super) fn arm_fail_during_prune_for_test_v1(iteration: usize) {
    FAIL_DURING_PRUNE_FOR_TEST_V1.with(|slot| slot.set(Some(iteration)));
}

#[cfg(test)]
fn take_fail_during_prune_for_test_v1(iteration: usize) -> bool {
    FAIL_DURING_PRUNE_FOR_TEST_V1
        .with(|slot| slot.get() == Some(iteration) && slot.take().is_some())
}

// ---------------------------------------------------------------- audit tools

/// A run directory as its plan names it, for the audit tools.
struct ArchivedRunV1 {
    root: PathBuf,
    config: NativeExpandedTrainingRunV1,
}

/// Opens the run at `root`: its plan must name `root` as its output directory
/// (trajectories embed their sources' absolute paths, so an update resolves
/// only at its original logical paths). With `pinned_build`, the plan must
/// also name this build's commit, tracked tree and driver source.
fn open_archived_run_v1(root: &Path, pinned_build: bool) -> Result<ArchivedRunV1, String> {
    check(root.is_absolute(), "absolute run directory required")?;
    let manifest = read_json(&root.join("run.json"), SMALL_CAP)?;
    check(
        manifest["schema"] == SCHEMA,
        "not a native expanded training run plan",
    )?;
    let config: NativeExpandedTrainingRunV1 =
        serde_json::from_value(manifest["config"].clone()).map_err(err)?;
    config.validate_v1()?;
    check(
        config.output_directory == root,
        "the run directory is not its plan's output directory; trajectories resolve only at \
         their original logical paths",
    )?;
    check(
        manifest.get("trajectory_archive")
            == (!config.trajectory_archive.is_default_full())
                .then(|| value(&config.trajectory_archive))
                .transpose()?
                .as_ref(),
        "run plan archive record differs from its config",
    )?;
    if pinned_build {
        check(
            manifest["git_commit"] == env!("MTG_KERNEL_BUILD_GIT_HEAD")
                && manifest["tracked_tree_sha256"] == env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256")
                && manifest["implementation_sha256"]
                    == digest(include_bytes!("../native_expanded_training_run_v1.rs")),
            "regeneration requires the run's pinned build (commit, tracked tree and driver)",
        )?;
    }
    Ok(ArchivedRunV1 {
        root: root.to_path_buf(),
        config,
    })
}

/// One committed iteration as its receipts name it.
struct CommittedIterationV1 {
    receipt: Value,
    collection: PinnedFileV1,
    trajectories: Vec<PinnedFileV1>,
    /// The source and state that collected it.
    source: ExpandedModelSourceV1,
    behavior_state_sha256: String,
    /// Its lineage position: the learner's Adam step before the update.
    update: u64,
    chain_previous: String,
    chain: String,
}

/// The committed prefix of `run`, up to and including iteration `through`
/// when given, with every receipt pin verified, every iteration bound to its
/// predecessor's output checkpoint and state, and, for a non-default archive,
/// every recorded options, sample decision and chain link checked. Also
/// returns the sources after each iteration (completed-iteration opponents).
fn committed_iterations_v1(
    run: &ArchivedRunV1,
    through: Option<usize>,
) -> Result<(Vec<CommittedIterationV1>, Vec<ExpandedModelSourceV1>), String> {
    let archive = &run.config.trajectory_archive;
    let mut chain = chain_genesis_v1(archive.previous_iteration_v1());
    let mut current = run.config.initial_source.clone();
    let mut previous_after: Option<(String, u64)> = None;
    let mut committed = Vec::new();
    let mut history = Vec::new();
    let last = through.map_or(run.config.iterations.len(), |index| index + 1);
    check(
        last <= run.config.iterations.len(),
        "iteration outside the run plan",
    )?;
    for index in 0..last {
        let path = run
            .root
            .join("iterations")
            .join(format!("{index:06}"))
            .join("complete.json");
        if !path.exists() {
            check(through.is_none(), "the iteration has not committed")?;
            break;
        }
        let receipt = read_pin(&pin(&path)?)?;
        check(
            receipt["schema"] == ITERATION_SCHEMA_V1
                && receipt["iteration"] == index
                && receipt["source"] == value(&current)?,
            "iteration receipt does not continue the run's committed prefix",
        )?;
        archive.check_receipt_options_v1(&receipt)?;
        let collection = parse_pin(&receipt, "collection")?;
        let document = read_pin(&collection)?;
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
        let behavior_state_sha256 = document["behavior_state_sha256"]
            .as_str()
            .ok_or("collection lacks its behavior state")?
            .to_owned();
        let update_pin = parse_pin(&receipt, "update")?;
        let update_document = read_pin(&update_pin)?;
        let checkpoint = parse_pin(&update_document, "checkpoint")?;
        let after_step = receipt["output_identity"]["adam_step"]
            .as_u64()
            .ok_or("iteration receipt lacks its Adam step")?;
        let update = after_step
            .checked_sub(1)
            .ok_or("iteration receipt Adam step is zero")?;
        check(
            document["complete"] == true
                && document["source"] == value(&current)?
                && trajectories.len() == run.config.iterations[index].episodes.len()
                && update_document["complete"] == true
                && update_document["source"] == value(&current)?
                && update_document["trajectories"] == document["trajectories"]
                && update_document["before_state_sha256"] == behavior_state_sha256.as_str()
                && update_document["after_state_sha256"]
                    == receipt["output_identity"]["state_sha256"]
                && update_document["adam_step"] == after_step
                && receipt["output_identity"]["checkpoint_sha256"] == checkpoint.sha256.as_str(),
            "iteration collection, update and receipt disagree",
        )?;
        if let Some((state, step)) = &previous_after {
            check(
                behavior_state_sha256 == *state && update == *step,
                "iteration does not start from its predecessor's output state",
            )?;
        }
        let link = if archive.is_default_full() {
            chain_link_v1(&chain, index, update, &behavior_state_sha256, &trajectories)?
        } else {
            archive.check_iteration_record_v1(
                &receipt,
                &chain,
                index,
                update,
                &behavior_state_sha256,
                &trajectories,
            )?
        };
        let next = ExpandedModelSourceV1 {
            checkpoint: Some(checkpoint),
            ..current.clone()
        };
        previous_after = Some((
            receipt["output_identity"]["state_sha256"]
                .as_str()
                .ok_or("iteration receipt lacks its output state")?
                .to_owned(),
            after_step,
        ));
        committed.push(CommittedIterationV1 {
            receipt,
            collection,
            trajectories,
            source: current,
            behavior_state_sha256,
            update,
            chain_previous: std::mem::replace(&mut chain, link.clone()),
            chain: link,
        });
        history.push(next.clone());
        current = next;
    }
    Ok((committed, history))
}

/// Verifies the stored archive of the run at `root` without regenerating
/// anything: every receipt pin and chain link of the committed prefix, and
/// every retained trajectory file against its pin. A retained file that is
/// missing or differs fails the audit; an unretained update's trajectories
/// are listed as resolvable only by regeneration. For a default full run it
/// derives the same chain from the receipts, and every file must be present.
pub fn verify_trajectory_archive_v1(root: &Path) -> Result<Value, String> {
    let run = open_archived_run_v1(root, false)?;
    let archive = &run.config.trajectory_archive;
    let (committed, _) = committed_iterations_v1(&run, None)?;
    let mut iterations = Vec::with_capacity(committed.len());
    let mut by_regeneration = Vec::new();
    let mut verified_files = 0usize;
    let mut stored_bytes = 0u64;
    for (index, iteration) in committed.iter().enumerate() {
        let retained = archive.retains_update_v1(iteration.update);
        let mut present = 0usize;
        for trajectory in &iteration.trajectories {
            if trajectory.path.exists() {
                verify_pin(trajectory)?;
                stored_bytes = stored_bytes
                    .checked_add(fs::metadata(&trajectory.path).map_err(err)?.len())
                    .ok_or("stored byte count overflow")?;
                present += 1;
            } else {
                check(
                    !retained,
                    "a retained trajectory file is missing; hash-resolving audits require it",
                )?;
            }
        }
        verified_files += present;
        if present < iteration.trajectories.len() {
            by_regeneration.push(index);
        }
        iterations.push(json!({
            "iteration": index,
            "lineage_update": iteration.update,
            "retained": retained,
            "trajectories": iteration.trajectories.len(),
            "present": present,
            "chain": iteration.chain,
        }));
    }
    Ok(json!({
        "schema": "mtg-kernel-trajectory-archive-verification/v1",
        "run": run.root,
        "options": archive,
        "committed_iterations": committed.len(),
        "chain_genesis": chain_genesis_v1(archive.previous_iteration_v1()),
        "chain": committed.last().map(|iteration| iteration.chain.clone()),
        "iterations": iterations,
        "verified_trajectory_files": verified_files,
        "stored_trajectory_bytes": stored_bytes,
        "resolve_by_regeneration": by_regeneration,
        "engine": crate::engine_identity_v1::engine_identity_v1(),
    }))
}

/// Resolves committed iterations `first..=last` of the run at `root` by
/// deterministic regeneration, walking the run's receipts once. Each
/// iteration's collection command, rebuilt from the run plan and the
/// committed receipts (and equal to the saved one apart from its output
/// directory), runs again from the retained collecting checkpoint with this
/// build, which must be the run's pinned build, into
/// `scratch/<iteration>/collect` under the fresh scratch directory `scratch`.
/// Every regenerated trajectory digest must equal the committed one, any
/// retry ledger must be reproduced, and the regenerated digests must
/// reproduce the iteration's chain link and recorded byte count. An
/// unavailable or mismatched pin makes the update unresolvable and fails the
/// whole call at that iteration. With `keep_trajectories` the regenerated
/// files stay for a reader that needs the bytes; otherwise each verified
/// iteration's trajectory files are deleted from scratch and its regenerated
/// collection receipt stays.
pub fn regenerate_trajectories_v1(
    root: &Path,
    first: usize,
    last: usize,
    scratch: &Path,
    keep_trajectories: bool,
) -> Result<Value, String> {
    let started = Instant::now();
    let run = open_archived_run_v1(root, true)?;
    check(first <= last, "the first iteration follows the last")?;
    check(
        scratch.is_absolute() && !scratch.starts_with(root) && !scratch.exists(),
        "regeneration needs a fresh absolute scratch directory outside the run",
    )?;
    let (committed, history) = committed_iterations_v1(&run, Some(last))?;
    check(
        committed.len() == last + 1,
        "the iteration has not committed",
    )?;
    fs::create_dir_all(scratch).map_err(err)?;
    let mut records = Vec::with_capacity(last - first + 1);
    for iteration in first..=last {
        let record = regenerate_iteration_v1(
            &run,
            &committed[iteration],
            &history[..iteration],
            iteration,
            &scratch.join(format!("{iteration:06}")),
            keep_trajectories,
        )
        .map_err(|error| format!("iteration {iteration}: {error}"))?;
        records.push(record);
    }
    Ok(json!({
        "schema": "mtg-kernel-trajectory-regeneration/v1",
        "run": run.root,
        "options": run.config.trajectory_archive,
        "first": first,
        "last": last,
        "iterations": records,
        "matched": true,
        "trajectories_kept": keep_trajectories,
        "regeneration_seconds": started.elapsed().as_secs_f64(),
        "engine": crate::engine_identity_v1::engine_identity_v1(),
    }))
}

/// One iteration of `regenerate_trajectories_v1`. `history` holds the
/// sources after each earlier iteration (completed-iteration opponents).
fn regenerate_iteration_v1(
    run: &ArchivedRunV1,
    target: &CommittedIterationV1,
    history: &[ExpandedModelSourceV1],
    iteration: usize,
    scratch: &Path,
    keep_trajectories: bool,
) -> Result<Value, String> {
    let started = Instant::now();
    if let Some(checkpoint) = &target.source.checkpoint {
        verify_pin(checkpoint).map_err(|error| {
            format!(
                "the collecting checkpoint is unavailable or differs from its pin, so the \
                 update is unresolvable: {error}"
            )
        })?;
    }
    let episodes = resolve_episodes(&run.config, iteration, &target.source, history)?;
    check(
        target.receipt["episodes_sha256"] == identity(&episodes)?,
        "the rebuilt schedule differs from the committed one",
    )?;
    let output = scratch.join("collect");
    let command = collection_command(
        &run.config,
        iteration,
        &target.source,
        &episodes,
        None,
        output.clone(),
    );
    let attempt = target
        .collection
        .path
        .parent()
        .and_then(Path::parent)
        .ok_or("collection has no attempt")?;
    let mut saved = read_json(&attempt.join("collect-command.json"), SMALL_CAP)?;
    let mut rebuilt = published_value(&command)?;
    for document in [&mut saved, &mut rebuilt] {
        document
            .as_object_mut()
            .ok_or("collection command is not an object")?
            .remove("output_directory")
            .ok_or("collection command lacks its output directory")?;
    }
    check(
        saved == rebuilt,
        "the saved collection command differs from the one the run plan rebuilds",
    )?;
    fs::create_dir(scratch).map_err(err)?;
    execute_collect_with_carried_v1(command, None)?;
    let regenerated = pin(&output.join("collection.json"))?;
    let document = read_pin(&regenerated)?;
    let original = read_pin(&target.collection)?;
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
    check(
        trajectories.len() == target.trajectories.len(),
        "regenerated trajectory count differs",
    )?;
    for (slot, (fresh, committed)) in trajectories.iter().zip(&target.trajectories).enumerate() {
        check(
            fresh.sha256 == committed.sha256,
            &format!(
                "regenerated trajectory {slot} has SHA-256 {}, the committed digest is {}",
                fresh.sha256, committed.sha256
            ),
        )?;
        verify_pin(fresh)?;
    }
    check(
        document["behavior_state_sha256"] == target.behavior_state_sha256.as_str(),
        "regenerated collection ran from another state",
    )?;
    let ledger = |document: &Value| -> Result<Option<String>, String> {
        match document.get("non_natural_ledger") {
            None | Some(Value::Null) => Ok(None),
            Some(pin) => Ok(Some(
                serde_json::from_value::<PinnedFileV1>(pin.clone())
                    .map_err(err)?
                    .sha256,
            )),
        }
    };
    check(
        ledger(&document)? == ledger(&original)?,
        "regenerated retry ledger differs from the committed one",
    )?;
    let link = chain_link_v1(
        &target.chain_previous,
        iteration,
        target.update,
        &target.behavior_state_sha256,
        &trajectories,
    )?;
    check(
        link == target.chain,
        "regenerated digests do not reproduce the chain link",
    )?;
    let regenerated_bytes = trajectory_bytes_v1(&trajectories)?;
    if let Some(record) = target.receipt.get("trajectory_archive") {
        check(
            record["trajectory_bytes"] == regenerated_bytes,
            "regenerated trajectory bytes differ from the recorded count",
        )?;
    }
    if !keep_trajectories {
        for trajectory in &trajectories {
            fs::remove_file(&trajectory.path).map_err(err)?;
        }
    }
    Ok(json!({
        "iteration": iteration,
        "lineage_update": target.update,
        "retained": run.config.trajectory_archive.retains_update_v1(target.update),
        "collecting_source": target.source,
        "behavior_state_sha256": target.behavior_state_sha256,
        "committed_collection": target.collection,
        "regenerated_collection": regenerated,
        "trajectories": trajectories.len(),
        "trajectory_bytes": regenerated_bytes,
        "chain_previous": target.chain_previous,
        "chain": link,
        "seconds": started.elapsed().as_secs_f64(),
    }))
}
