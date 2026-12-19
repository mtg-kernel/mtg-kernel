//! Archive-light (speed roadmap E6): how a run stores the trajectory bytes
//! of its committed updates.
//!
//! `full`, the default, keeps every trajectory, exactly as before, and is
//! never serialized: every existing config keeps its wire bytes, its run
//! identity and its receipts. `light` keeps the trajectory files of a pinned,
//! seed-derived sample of updates, one in every aligned block of
//! `sample_interval` lineage updates (`retains_update_v1`), and deletes the
//! other updates' trajectory files once their iteration has committed
//! (`prune_committed_v1`), except the files of the episodes its protection
//! list names (`protected_episodes`), which stay in every update. Nothing else
//! changes. The collection and update commands are the full run's, so every
//! trajectory, checkpoint and state digest is the full run's too. Every
//! checkpoint is kept, at today's cadence of one per update, and so are the
//! collection and update receipts, the commands and any retry ledger.
//!
//! A non-default archive records its options and the SHA-256 of the one
//! executable that runs it in run.json (a resume under another executable is
//! refused), its options in every iteration receipt and in the completion,
//! with a chain over the ordered trajectory digests and total trajectory
//! bytes of each update (`chain_link_v1`). The chain of a default full run is
//! the same function of its receipts and files
//! (`verify_trajectory_archive_v1`), so a matched full and light pair have
//! the same chain. An unretained update's digests resolve by regeneration
//! (`regenerate_trajectories_v1`): its collection runs again from the
//! retained collecting checkpoint with the run's pinned build and executable
//! into private scratch, and every regenerated digest must equal the
//! committed one and reproduce the chain link. Hash-resolving audits stay
//! absolute: a kept file (a retained update's, or a protected episode's) must
//! be present and match its pin, and an unretained one resolves only by
//! regeneration. Verification checks every committed iteration's saved
//! collection command, a retained update's and a default full run's too, and
//! regeneration checks each one it reruns. The command must lie in one of the
//! iteration's own attempts and hold exactly the bytes the writer publishes
//! for the command the plan rebuilds for that attempt's original collect
//! directory (`check_saved_collection_command_v1`). So an unretained update
//! is listed as resolvable only while regeneration could rerun it.
//!
//! The audits accept exactly the run classes a light archive admits, for a
//! light and a default full run alike: a run with EX1 (or W5, which runs
//! within it), search targets, E, SQ1 or encoder-refusal voids is refused by
//! name before any audit work (`check_audited_run_classes_v1`), so every hash
//! of what they accept is checked and what they cannot fully check is
//! refused. Both audits read a run only under its shared run lock, so no
//! writer (and so no prune) runs while they read, and with the process's
//! strict reads held (`verified_bytes_cache_v1::strict_reads_v1`), so every
//! byte they rely on is read and checked on disk even in a process that
//! trained with resident reads; their own pin checks hash each file with no
//! cache at all. Both require the run's pinned build (and a non-default
//! archive's pinned executable), load the run's start and apply the writer's
//! trained-start rule to it whether or not any iteration has committed
//! (`audited_start_v1`), check every committed iteration's schedule digest
//! against the plan, require a completion to be exactly the one writer
//! recovery rebuilds from the receipts (the engine that wrote it aside), run
//! writer recovery's checks over every committed iteration
//! (`recover_committed_v1`: every source the run reads loads, so every file a
//! load reads is checked, and every update's checkpoint binds its
//! trajectories and the plan's optimizer settings), and open every pinned
//! input and every committed output checkpoint they rely on. A metadata error
//! other than NotFound is an error, never an absent file.
//!
//! Prune durability: before any file of an iteration is deleted, every
//! directory that holds something its receipt names (the attempt's collect/
//! and update/ directories, the attempt, the receipt directory and each
//! ancestor up to the run root, `pinned_namespaces_v1`) is made durable
//! (`durable_publication_v1::sync_directory_namespace_v1`), on a fresh commit
//! and on a resume alike. On Unix that is a directory fsync. On Windows it is a
//! directory-handle flush, and a light run is admitted only on NTFS or ReFS on
//! a local fixed volume (checked when the run starts and at every prune). The
//! claimed ordering, that no deletion becomes durable before the entries the
//! receipt names, is argued from those syncs. The process-kill crash tests
//! exercise the order of calls; they do not test power loss.
//!
//! The mode never switches in place: resuming a run directory under other
//! archive options is refused. A switch is a separate checkpoint continuation
//! (a new output directory from the last checkpoint), whose
//! `previous_iteration` pins the prior segment's last iteration receipt and
//! starts the new chain from it. A non-default archive that starts from a
//! trained checkpoint must name that receipt; read under its run's shared
//! lock, the receipt must end that run's contiguous receipt prefix and output
//! this run's start. A new continuation checks it before publishing its plan.

use super::*;
use crate::durable_publication_v1::sync_directory_namespace_v1;
use std::path::Component;

/// The schema, and the domain of every chain digest.
pub const TRAJECTORY_CHAIN_SCHEMA_V1: &str = "mtg-kernel-trajectory-chain/v1";
const SAMPLE_DOMAIN_V1: &[u8] = b"mtg-kernel-trajectory-archive-sample/v1";
const MAX_SAMPLE_INTERVAL_V1: u32 = 4096;
const SCRATCH_REFUSAL_V1: &str =
    "regeneration needs a fresh absolute scratch directory outside the run";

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
        /// The run's protection list: scheduled episode ids (`episode.id` in
        /// the plan) whose trajectory files are never pruned, in any update.
        /// A file another record will cite is named here before the run
        /// starts; the prune deletes nothing else. Empty, the default, is
        /// never serialized.
        #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
        protected_episodes: BTreeSet<String>,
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

/// A run class beyond the ordinary update: its name, whether a plan uses it
/// (read from the typed plan), and the members it records in a run's
/// documents.
struct RunClassV1 {
    name: &'static str,
    used: fn(&NativeExpandedTrainingRunV1) -> bool,
    members: &'static [&'static str],
}

/// The run classes beyond the ordinary update, in one list: EX1 (W5 runs
/// within it), search targets, E, SQ1 and encoder-refusal voids. A
/// non-default archive admits none of them (`TrajectoryArchiveV1::validate_v1`),
/// and the audits accept exactly the runs it admits: they refuse a plan that
/// uses one (`check_audited_run_classes_v1`), and an iteration receipt,
/// collection, update receipt or checkpoint that records any of its members
/// (`check_no_run_class_member_v1`). The members are every one the writer
/// records for the class in those documents: a collection's `ex1` and void
/// records, an iteration receipt's teacher and void records, an update
/// receipt's and a checkpoint's `e_supported`, `soft_q`, `search_targets`
/// and `ex1`.
const RUN_CLASSES_V1: [RunClassV1; 5] = [
    RunClassV1 {
        name: "EX1/W5",
        used: |config| config.ex1.is_some(),
        members: &["ex1"],
    },
    RunClassV1 {
        name: "search targets",
        used: |config| config.search_targets.is_some(),
        members: &["search_targets"],
    },
    RunClassV1 {
        name: "E",
        used: |config| config.e_supported.is_some(),
        members: &["e_supported"],
    },
    RunClassV1 {
        name: "SQ1",
        used: |config| config.soft_q.is_some(),
        members: &["soft_q"],
    },
    RunClassV1 {
        name: "encoder-refusal voids",
        used: |config| config.encoder_refusal_voids.is_some(),
        members: &[
            "encoder_refusal_voids",
            "encoder_refusal_void_summary",
            "encoder_refusal_void_ledger",
            "encoder_refusal_attempts",
        ],
    },
];

/// The run classes beyond the ordinary update that `config` uses, by name
/// (`RUN_CLASSES_V1`).
fn uncovered_run_classes_v1(config: &NativeExpandedTrainingRunV1) -> Vec<&'static str> {
    RUN_CLASSES_V1
        .iter()
        .filter(|class| (class.used)(config))
        .map(|class| class.name)
        .collect()
}

/// Refuses `what` if one of its member names `members` is a member of a run
/// class beyond the ordinary update (`RUN_CLASSES_V1`), whatever its value:
/// a run the audits accept records none.
fn check_no_run_class_member_v1<'a>(
    what: &str,
    members: impl IntoIterator<Item = &'a str>,
) -> Result<(), String> {
    for member in members {
        if let Some(class) = RUN_CLASSES_V1
            .iter()
            .find(|class| class.members.contains(&member))
        {
            return Err(format!(
                "{what} records the {} run class (`{member}`), which a run the audits accept does \
                 not use",
                class.name
            ));
        }
    }
    Ok(())
}

/// The member names of the JSON object `document` (none for any other value).
fn member_names_v1(document: &Value) -> impl Iterator<Item = &str> {
    document
        .as_object()
        .into_iter()
        .flat_map(|members| members.keys().map(String::as_str))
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

    /// Whether this archive deletes any trajectory file.
    fn prunes_v1(&self) -> bool {
        matches!(self, Self::Light { .. })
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

    /// Whether the protection list names scheduled episode `id` (a full
    /// archive keeps every file).
    fn protects_episode_v1(&self, id: &str) -> bool {
        match self {
            Self::Full { .. } => true,
            Self::Light {
                protected_episodes, ..
            } => protected_episodes.contains(id),
        }
    }

    /// Per scheduled slot of iteration `index`, whether its trajectory file
    /// stays once the iteration commits: every slot of a retained update, and
    /// a protected episode's slot in any update.
    pub(super) fn kept_slots_v1(
        &self,
        config: &NativeExpandedTrainingRunV1,
        index: usize,
        update: u64,
    ) -> Vec<bool> {
        let retained = self.retains_update_v1(update);
        config.iterations[index]
            .episodes
            .iter()
            .map(|scheduled| retained || self.protects_episode_v1(&scheduled.episode.id))
            .collect()
    }

    /// The config-level checks (`NativeExpandedTrainingRunV1::validate_v1`).
    /// A non-default archive covers the ordinary update, whose collection a
    /// regeneration replays from its run plan alone.
    pub(super) fn validate_v1(&self, config: &NativeExpandedTrainingRunV1) -> Result<(), String> {
        if self.is_default_full() {
            return Ok(());
        }
        if let Self::Light {
            sample_interval,
            protected_episodes,
            ..
        } = self
        {
            check(
                (2..=MAX_SAMPLE_INTERVAL_V1).contains(sample_interval),
                "trajectory_archive sample_interval must be in 2..=4096",
            )?;
            let scheduled: BTreeSet<&str> = config
                .iterations
                .iter()
                .flat_map(|iteration| iteration.episodes.iter())
                .map(|scheduled| scheduled.episode.id.as_str())
                .collect();
            check(
                protected_episodes
                    .iter()
                    .all(|id| scheduled.contains(id.as_str())),
                "trajectory_archive protected_episodes must name scheduled episodes",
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
            uncovered_run_classes_v1(config).is_empty(),
            "a non-default trajectory_archive covers the ordinary update only, without EX1, \
             search targets, E, SQ1 or encoder refusal voids",
        )
    }

    /// Admits a light archive on the volume of the run at `root` before any
    /// work: its prune needs a durable directory namespace
    /// (`sync_directory_namespace_v1`, NTFS or ReFS on Windows). Nothing for
    /// an archive that never prunes.
    pub(super) fn admit_v1(&self, root: &Path) -> Result<(), String> {
        if !self.prunes_v1() {
            return Ok(());
        }
        sync_directory_namespace_v1(root).map_err(|error| {
            format!("a light trajectory archive needs a durable directory namespace: {error}")
        })
    }

    /// The chain a run at `root` starts from, after its start identity is
    /// loaded: none for the default archive; otherwise the genesis. A run
    /// that starts from a trained checkpoint (a nonzero Adam step) must name
    /// the receipt it continues, which must be opened, verified as its run's
    /// last committed iteration and found to output exactly this start (the
    /// complete loaded identity). The writer checks this at every start, and
    /// both audits check it the same way on the start they load
    /// (`audited_start_v1`), committed receipts or none.
    pub(super) fn start_chain_v1(
        &self,
        root: &Path,
        identity_at_start: &ExpandedInferenceIdentityV1,
        config: &NativeExpandedTrainingRunV1,
    ) -> Result<Option<String>, String> {
        config.check_cube_start_v2(identity_at_start.adam_step)?;
        if self.is_default_full() {
            return Ok(None);
        }
        match self.previous_iteration_v1() {
            None => check(
                identity_at_start.adam_step == 0,
                &format!(
                    "a non-default trajectory_archive run that starts from a trained checkpoint \
                     (Adam step {}) must pin the receipt of the iteration it continues in \
                     previous_iteration",
                    identity_at_start.adam_step
                ),
            )?,
            Some(pin) => verify_parent_receipt_v1(pin, root, identity_at_start, config)?,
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
                trajectory_bytes,
            )?,
        }))
    }

    /// A completed iteration's record against what this run derives for it:
    /// the options, the sample decision and the chain link over the committed
    /// pins and the recorded byte count, which the link binds. While every
    /// file is present the count must equal their total length; after a
    /// partial prune it must cover the files still present, and a count
    /// changed after the receipt committed no longer reproduces the recorded
    /// link. Returns the link the next iteration chains from.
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
        let (present_bytes, all_present) = present_trajectory_bytes_v1(trajectories)?;
        if all_present {
            check(
                present_bytes == bytes,
                "iteration receipt trajectory byte count differs from its files",
            )?;
        } else {
            check(
                present_bytes <= bytes,
                "iteration receipt trajectory byte count is less than its present files",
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
    /// in part, after a crash during the prune): a slot this archive does not
    /// keep (`kept_slots_v1`) has no file.
    pub(super) fn pruned_v1(
        &self,
        collection: &PinnedFileV1,
        kept: &[bool],
    ) -> Result<bool, String> {
        if kept.iter().all(|&keep| keep) {
            return Ok(false);
        }
        let trajectories = committed_trajectories_v1(collection)?;
        if trajectories.len() != kept.len() {
            // The collection check reports the count.
            return Ok(false);
        }
        for (pin, &keep) in trajectories.iter().zip(kept) {
            if !keep && !present_v1(&pin.path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Deletes the committed trajectory files of iteration `index` of the run
    /// at `root` that this archive does not keep (`kept`, per slot); nothing
    /// for an archive that never prunes or an iteration whose every slot is
    /// kept. Idempotent: a resume finishes an interrupted prune. Only
    /// `episode-NNNN.json` files directly in the iteration's own collect
    /// directory are touched; commands, receipts, ledgers, checkpoints and
    /// protected files stay. Before the first deletion every namespace that
    /// holds something the iteration's receipt names is made durable
    /// (`pinned_namespaces_v1`, `sync_directory_namespace_v1`), so a deletion
    /// never outlives the receipt that commits it or what it names;
    /// afterwards the collect directory is. `collection` and `update` are the
    /// receipt's pins. Returns the number of files deleted.
    pub(super) fn prune_committed_v1(
        &self,
        root: &Path,
        index: usize,
        collection: &PinnedFileV1,
        update: &PinnedFileV1,
        trajectories: &[PinnedFileV1],
        kept: &[bool],
    ) -> Result<usize, String> {
        check(
            kept.len() == trajectories.len(),
            "the kept slots do not match the committed trajectories",
        )?;
        if !self.prunes_v1() || kept.iter().all(|&keep| keep) {
            return Ok(0);
        }
        let receipt_directory = root.join("iterations").join(format!("{index:06}"));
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
                && attempt.parent() == Some(receipt_directory.as_path()),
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
        check(
            receipt_directory.join("complete.json").is_file(),
            "a prune requires its iteration's committed receipt",
        )?;
        // Before any file the receipt commits is deleted, every namespace
        // holding something it names is durable, on a fresh commit and on a
        // resume (which may follow a crash between a link and its directory
        // sync): the receipt directory, the attempt and its collect/ and
        // update/ directories (collection, kept trajectories, ledgers, update
        // receipt, checkpoint), the collecting checkpoint's directories when
        // this run wrote it, iterations/ and the run root.
        for synced in pinned_namespaces_v1(root, &receipt_directory, collection, update)? {
            sync_directory_namespace_v1(&synced).map_err(err)?;
            #[cfg(test)]
            note_prune_event_for_test_v1(format!("sync {}", synced.display()));
        }
        // The path chain holds no link or reparse point, so a deletion
        // cannot reach into another tree.
        capture_existing_publication_parent_v1(directory).map_err(err)?;
        let mut removed = 0;
        for (pin, &keep) in trajectories.iter().zip(kept) {
            if keep {
                continue;
            }
            match fs::symlink_metadata(&pin.path) {
                Ok(metadata) => {
                    check(
                        metadata.is_file(),
                        "a pruned trajectory path is not a regular file",
                    )?;
                    fs::remove_file(&pin.path).map_err(err)?;
                    removed += 1;
                    #[cfg(test)]
                    note_prune_event_for_test_v1(format!("delete {}", pin.path.display()));
                    #[cfg(test)]
                    if take_fail_during_prune_for_test_v1(index) {
                        return Err("failpoint: during prune".into());
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        sync_directory_namespace_v1(directory).map_err(err)?;
        Ok(removed)
    }
}

/// The directories a prune of the iteration at `receipt_directory` makes
/// durable before its first deletion, deepest first: every directory from
/// that of each artifact the receipt names (the collection `collection` and
/// its retry ledgers, the update receipt `update` and its checkpoint, and the
/// update's collecting checkpoint) up to the run root `root`, for the
/// artifacts this run wrote under it, with the receipt directory,
/// `iterations/` and the root itself. Artifacts outside the run (a start
/// checkpoint) were written before it and are left as they are.
fn pinned_namespaces_v1(
    root: &Path,
    receipt_directory: &Path,
    collection: &PinnedFileV1,
    update: &PinnedFileV1,
) -> Result<Vec<PathBuf>, String> {
    let collection_document = read_pin(collection)?;
    let update_document = read_pin(update)?;
    let mut named = vec![
        collection.path.clone(),
        update.path.clone(),
        parse_pin(&update_document, "checkpoint")?.path,
    ];
    for member in ["non_natural_ledger", "encoder_refusal_void_ledger"] {
        if let Some(ledger) = collection_document
            .get(member)
            .filter(|ledger| !ledger.is_null())
        {
            named.push(
                serde_json::from_value::<PinnedFileV1>(ledger.clone())
                    .map_err(err)?
                    .path,
            );
        }
    }
    let source: ExpandedModelSourceV1 =
        serde_json::from_value(update_document["source"].clone()).map_err(err)?;
    named.extend(source.checkpoint.map(|checkpoint| checkpoint.path));
    let mut directories: BTreeSet<PathBuf> = [
        receipt_directory.to_path_buf(),
        root.join("iterations"),
        root.to_path_buf(),
    ]
    .into_iter()
    .collect();
    for path in &named {
        let mut directory = path.parent();
        while let Some(current) = directory.filter(|current| current.starts_with(root)) {
            directories.insert(current.to_path_buf());
            if current == root {
                break;
            }
            directory = current.parent();
        }
    }
    let mut ordered: Vec<PathBuf> = directories.into_iter().collect();
    ordered.sort_by_key(|directory| std::cmp::Reverse(directory.components().count()));
    Ok(ordered)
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
/// which binds that receipt and through it every earlier pin. Every reader
/// opens and verifies that receipt (`verify_parent_receipt_v1`) before it
/// relies on this value.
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
/// the collecting state's digest, the trajectory count (a little-endian u64),
/// every trajectory SHA-256 in schedule order, digests as lowercase hex, and
/// the trajectories' total length in bytes (a little-endian u64). It reads no
/// path, so it is the same for every archive mode.
pub fn chain_link_v1(
    previous: &str,
    iteration: usize,
    update: u64,
    behavior_state_sha256: &str,
    trajectories: &[PinnedFileV1],
    trajectory_bytes: u64,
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
    hasher.update(trajectory_bytes.to_le_bytes());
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

/// The total length of the trajectory files still present, and whether all
/// of them are.
fn present_trajectory_bytes_v1(trajectories: &[PinnedFileV1]) -> Result<(u64, bool), String> {
    let mut total = 0u64;
    let mut all_present = true;
    for pin in trajectories {
        match fs::metadata(&pin.path) {
            Ok(metadata) => {
                total = total
                    .checked_add(metadata.len())
                    .ok_or("trajectory byte count overflow")?;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => all_present = false,
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok((total, all_present))
}

/// The committed trajectory pins of `collection`, through its pin.
fn committed_trajectories_v1(collection: &PinnedFileV1) -> Result<Vec<PinnedFileV1>, String> {
    let document = read_pin(collection)?;
    serde_json::from_value(document["trajectories"].clone()).map_err(err)
}

/// `validate_collection` for a committed iteration whose unkept trajectories
/// were pruned. The receipt-level checks are the same; the collection must
/// hold one pin per scheduled episode, a retry ledger must still verify
/// against the schedule, a trajectory file still present must match its pin,
/// a kept one (`kept`, a protected episode's) must be present, and an absent
/// one resolves only by regeneration. The per-trajectory schedule checks ran
/// before the iteration committed, and the iteration receipt's chain link
/// binds these same pins.
#[allow(clippy::too_many_arguments)]
pub(super) fn validate_pruned_collection_v1(
    collection: &PinnedFileV1,
    source: &ExpandedModelSourceV1,
    episodes: &[ExpandedEpisodeV1],
    before: &ExpandedInferenceIdentityV1,
    collection_sampler: CollectionSamplerV1,
    training_math: TrainingMathV1,
    input_contract: Option<&Value>,
    kept: &[bool],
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
        trajectories.len() == episodes.len() && trajectories.len() == kept.len(),
        "collection episode count differs",
    )?;
    if let Some(ledger) = document
        .get("non_natural_ledger")
        .filter(|ledger| !ledger.is_null())
    {
        let ledger: PinnedFileV1 = serde_json::from_value(ledger.clone()).map_err(err)?;
        crate::expanded_deck_training_v1::ledgered_retry_seed_overrides_v1(&ledger, episodes)?;
    }
    let mut pruned = 0usize;
    for (trajectory, &keep) in trajectories.iter().zip(kept) {
        check(
            is_sha256_hex_v1(&trajectory.sha256),
            "collection trajectory pin is not a SHA-256",
        )?;
        if present_v1(&trajectory.path)? {
            verify_pin(trajectory)?;
        } else {
            check(
                !keep,
                "a protected trajectory file is missing; hash-resolving audits require it",
            )?;
            pruned += 1;
        }
    }
    eprintln!("collection validation: {pruned} trajectories pruned by the light archive");
    Ok(trajectories)
}

/// The SHA-256 of the running executable's bytes, hashed once per process:
/// on Linux the running image itself (`/proc/self/exe`), elsewhere the file
/// `current_exe` names, which Windows keeps from being rewritten while it
/// runs. A non-default archive records it in run.json, and regeneration
/// requires it.
pub fn running_executable_sha256_v1() -> Result<String, String> {
    #[cfg(test)]
    if let Some(forced) = EXECUTABLE_SHA256_FOR_TEST_V1.with(|slot| slot.borrow().clone()) {
        return Ok(forced);
    }
    static SHA256: std::sync::OnceLock<Result<String, String>> = std::sync::OnceLock::new();
    SHA256
        .get_or_init(|| {
            #[cfg(target_os = "linux")]
            let path = PathBuf::from("/proc/self/exe");
            #[cfg(not(target_os = "linux"))]
            let path = std::env::current_exe()
                .map_err(|error| format!("cannot locate the running executable: {error}"))?;
            let mut file = File::open(&path)
                .map_err(|error| format!("cannot open the running executable: {error}"))?;
            let mut hasher = Sha256::new();
            let mut buffer = vec![0u8; 1 << 20];
            loop {
                let count = file.read(&mut buffer).map_err(err)?;
                if count == 0 {
                    break;
                }
                hasher.update(&buffer[..count]);
            }
            Ok(format!("{:x}", hasher.finalize()))
        })
        .clone()
}

/// Takes the shared lock on the run lock of the run at `root`, which its
/// writer holds exclusively for as long as it runs. An audit holds it while
/// it reads, so no writer (and no prune) runs meanwhile; a run with an active
/// writer is refused rather than waited for.
fn lock_run_shared_v1(root: &Path) -> Result<File, String> {
    let lock = File::open(root.join("run.lock"))
        .map_err(|error| format!("cannot open the run lock of {}: {error}", root.display()))?;
    match lock.try_lock_shared() {
        Ok(()) => Ok(lock),
        Err(std::fs::TryLockError::WouldBlock) => Err(format!(
            "the run at {} has an active writer; its archive is read only while no writer holds \
             the run lock",
            root.display()
        )),
        Err(std::fs::TryLockError::Error(error)) => Err(format!(
            "cannot take the shared run lock of {}: {error}",
            root.display()
        )),
    }
}

/// The iteration index a receipt directory name (`NNNNNN`) encodes.
fn iteration_directory_index_v1(name: &str) -> Option<usize> {
    (name.len() == 6 && name.bytes().all(|b| b.is_ascii_digit()))
        .then(|| name.parse().ok())
        .flatten()
}

/// Whether `path` exists (links followed). Only a NotFound answer means
/// absent; any other metadata error (a directory this process cannot read,
/// say) is returned, so an unreadable receipt, completion or trajectory is
/// never taken for a missing one.
fn present_v1(path: &Path) -> Result<bool, String> {
    #[cfg(test)]
    if UNREADABLE_FOR_TEST_V1.with(|slot| {
        slot.borrow()
            .iter()
            .any(|unreadable| path.starts_with(unreadable))
    }) {
        return Err(format!(
            "cannot read the metadata of {}: an induced fault",
            path.display()
        ));
    }
    match fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(format!(
            "cannot read the metadata of {}: {error}",
            path.display()
        )),
    }
}

/// An audit's check of `pin`: its whole file is read from disk and hashed,
/// with no verified-bytes cache consulted (`verified_bytes_cache_v1`).
fn audit_verify_pin_v1(pin: &PinnedFileV1) -> Result<(), String> {
    let mut file = File::open(&pin.path).map_err(err)?;
    check(
        file.metadata().map_err(err)?.is_file(),
        "pinned artifact is not a file",
    )?;
    verify_pin_stream_v1(&mut file, None, &pin.sha256).map(drop)
}

/// An audit's read of the pinned record `pin` (`read_pin`): its file is
/// read from disk, hashed and opened, with no verified-bytes cache consulted.
fn audit_read_pin_v1(pin: &PinnedFileV1) -> Result<Value, String> {
    let file = File::open(&pin.path).map_err(err)?;
    let metadata = file.metadata().map_err(err)?;
    check(
        metadata.is_file() && metadata.len() <= SMALL_CAP,
        "artifact is not a bounded regular file",
    )?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(SMALL_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    check(
        bytes.len() as u64 <= SMALL_CAP,
        "artifact grew beyond bound",
    )?;
    check(digest(&bytes) == pin.sha256, "pinned artifact hash differs")?;
    let record = crate::expanded_deck_training_v1::record_envelope_v1::open_v1(&bytes, SMALL_CAP)?;
    strict_metadata_v1(&record)
}

/// Checks the continued receipt `pin`, reading nothing of its run before
/// taking that run's shared lock. The receipt must lie at its run's receipt
/// path (`<run>/iterations/<NNNNNN>/complete.json`) in a run other than the
/// one at `own_root`. Opened against its digest, its output identity must be
/// exactly `identity_at_start`, this run's loaded start, in every member.
/// That run's committed receipts must form a contiguous prefix that `pin`
/// ends, and with a completion `pin` must be its last pin. An older receipt
/// whose checkpoint the run starts from, or the last receipt after a gap, is
/// refused: a switch continues the last checkpoint.
fn verify_parent_receipt_v1(
    pin: &PinnedFileV1,
    own_root: &Path,
    identity_at_start: &ExpandedInferenceIdentityV1,
    config: &NativeExpandedTrainingRunV1,
) -> Result<(), String> {
    let name = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .and_then(|name| name.to_str())
            .map(str::to_owned)
    };
    let directory = pin.path.parent();
    let iterations = directory.and_then(Path::parent);
    let index = name(directory)
        .as_deref()
        .and_then(iteration_directory_index_v1);
    check(
        name(Some(pin.path.as_path())).as_deref() == Some("complete.json")
            && index.is_some()
            && name(iterations).as_deref() == Some("iterations"),
        "trajectory_archive previous_iteration is not at its run's iteration receipt path",
    )?;
    let index = index.ok_or("previous_iteration has no iteration")?;
    let iterations = iterations.ok_or("previous_iteration has no run")?;
    let parent_root = iterations.parent().ok_or("previous_iteration has no run")?;
    check(
        fs::canonicalize(parent_root).map_err(err)? != fs::canonicalize(own_root).map_err(err)?,
        "trajectory_archive previous_iteration is a receipt of this run",
    )?;
    let _shared = lock_run_shared_v1(parent_root)?;
    let record = audit_read_pin_v1(pin).map_err(|error| {
        format!("trajectory_archive previous_iteration does not open against its pin: {error}")
    })?;
    config.check_profile_v2(&record, None, true)?;
    check(
        record["iteration"] == index,
        "trajectory_archive previous_iteration is not its run's iteration receipt",
    )?;
    check(
        record["output_identity"] == value(identity_at_start)?,
        "trajectory_archive previous_iteration does not match the start checkpoint",
    )?;
    let mut committed = BTreeSet::new();
    for entry in fs::read_dir(iterations).map_err(err)? {
        let entry = entry.map_err(err)?;
        if let Some(found) = entry
            .file_name()
            .to_str()
            .and_then(iteration_directory_index_v1)
        {
            if present_v1(&entry.path().join("complete.json"))? {
                committed.insert(found);
            }
        }
    }
    check(
        committed.iter().copied().eq(0..committed.len()),
        "the continued run's iteration receipts are not a contiguous prefix",
    )?;
    check(
        committed.last() == Some(&index),
        "trajectory_archive previous_iteration is not its run's last committed iteration; a \
         switch continues the last checkpoint",
    )?;
    let completion = parent_root.join("completion.json");
    if present_v1(&completion)? {
        let document = read_json(&completion, SMALL_CAP)?;
        config.check_profile_v2(&document, Some(&record), false)?;
        let receipts: Vec<PinnedFileV1> =
            serde_json::from_value(document["iterations"].clone()).map_err(err)?;
        let last = receipts
            .last()
            .ok_or("the continued run's completion pins no receipt")?;
        check(
            last.sha256 == pin.sha256
                && fs::canonicalize(&last.path).map_err(err)?
                    == fs::canonicalize(&pin.path).map_err(err)?,
            "trajectory_archive previous_iteration is not the last receipt its run's completion \
             pins",
        )?;
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static FAIL_BEFORE_PRUNE_FOR_TEST_V1: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    static FAIL_DURING_PRUNE_FOR_TEST_V1: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    static PRUNE_EVENTS_FOR_TEST_V1: std::cell::RefCell<Option<Vec<String>>> =
        const { std::cell::RefCell::new(None) };
    static EXECUTABLE_SHA256_FOR_TEST_V1: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
    static AFTER_REGENERATED_COLLECTION_FOR_TEST_V1: std::cell::RefCell<
        Option<AfterRegeneratedCollectionHookV1>,
    > = const { std::cell::RefCell::new(None) };
    static UNREADABLE_FOR_TEST_V1: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Makes `present_v1` on this thread fail with an induced fault for every
/// path under one of `paths` (none, with an empty list), as for a directory
/// whose metadata this process cannot read.
#[cfg(test)]
pub(super) fn set_unreadable_for_test_v1(paths: Vec<PathBuf>) {
    UNREADABLE_FOR_TEST_V1.with(|slot| *slot.borrow_mut() = paths);
}

/// Runs on this thread with a regeneration's fresh collect directory, after
/// the collection and before its comparison.
#[cfg(test)]
pub(super) type AfterRegeneratedCollectionHookV1 = Box<dyn FnMut(&Path)>;

/// Sets (or clears, with None) this thread's regeneration hook.
#[cfg(test)]
pub(super) fn set_after_regenerated_collection_for_test_v1(
    hook: Option<AfterRegeneratedCollectionHookV1>,
) {
    AFTER_REGENERATED_COLLECTION_FOR_TEST_V1.with(|slot| *slot.borrow_mut() = hook);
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

/// Starts recording this thread's prune steps ("sync DIR", "delete FILE").
#[cfg(test)]
pub(super) fn record_prune_events_for_test_v1() {
    PRUNE_EVENTS_FOR_TEST_V1.with(|slot| *slot.borrow_mut() = Some(Vec::new()));
}

/// Stops recording and returns the prune steps recorded since the start.
#[cfg(test)]
pub(super) fn take_prune_events_for_test_v1() -> Vec<String> {
    PRUNE_EVENTS_FOR_TEST_V1.with(|slot| slot.borrow_mut().take().unwrap_or_default())
}

#[cfg(test)]
fn note_prune_event_for_test_v1(event: String) {
    PRUNE_EVENTS_FOR_TEST_V1.with(|slot| {
        if let Some(events) = slot.borrow_mut().as_mut() {
            events.push(event);
        }
    });
}

/// Makes `running_executable_sha256_v1` report `sha256` on this thread (a
/// different build), or the running executable again with None.
#[cfg(test)]
pub(super) fn set_executable_sha256_for_test_v1(sha256: Option<String>) {
    EXECUTABLE_SHA256_FOR_TEST_V1.with(|slot| *slot.borrow_mut() = sha256);
}

// ---------------------------------------------------------------- audit tools

/// A run directory as its plan names it, for the audit tools.
struct ArchivedRunV1 {
    root: PathBuf,
    config: NativeExpandedTrainingRunV1,
    manifest: Value,
}

/// The audits accept exactly the run classes a light archive admits, for a
/// light and a default full run alike: a run that uses EX1 (or W5), search
/// targets, E, SQ1 or encoder-refusal voids is refused by name, from its
/// plan alone, before any audit work. What they accept they check in full,
/// and what they cannot fully check they refuse.
fn check_audited_run_classes_v1(config: &NativeExpandedTrainingRunV1) -> Result<(), String> {
    let classes = uncovered_run_classes_v1(config);
    check(
        classes.is_empty(),
        &format!(
            "the trajectory archive audits accept only the run classes a light archive admits \
             (the ordinary update); this run uses {}",
            classes.join(", ")
        ),
    )
}

/// Opens the run at `root`: its plan must name only run classes the audits
/// accept (`check_audited_run_classes_v1`, checked first) and `root` as its
/// output directory (trajectories embed their sources' absolute paths, so an
/// update resolves only at its original logical paths).
fn open_archived_run_v1(root: &Path) -> Result<ArchivedRunV1, String> {
    check(root.is_absolute(), "absolute run directory required")?;
    let manifest = read_json(&root.join("run.json"), SMALL_CAP)?;
    let config: NativeExpandedTrainingRunV1 =
        serde_json::from_value(manifest["config"].clone()).map_err(err)?;
    check_audited_run_classes_v1(&config)?;
    config.validate_v1()?;
    config.check_profile_v2(&manifest, None, false)?;
    if config.hand_knowledge_by_name_v2 {
        check(
            manifest["run_config_sha256"] == identity(&config)?,
            "Cube run plan configuration differs",
        )?;
    }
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
    Ok(ArchivedRunV1 {
        root: root.to_path_buf(),
        config,
        manifest,
    })
}

/// Both audits run only under the run's pinned build: the commit, tracked
/// tree and driver source run.json records, for every run, and for a
/// non-default archive also its exact executable, whose SHA-256 run.json
/// records for every non-default archive (a non-default plan that records
/// none is refused). A default full run records no executable, and its plan
/// must not name one. Returns the executable digest checked, if any.
fn check_pinned_build_v1(run: &ArchivedRunV1) -> Result<Option<String>, String> {
    check(
        run.manifest["git_commit"] == env!("MTG_KERNEL_BUILD_GIT_HEAD")
            && run.manifest["tracked_tree_sha256"] == env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256")
            && run.manifest["implementation_sha256"]
                == digest(include_bytes!("../native_expanded_training_run_v1.rs")),
        "the audit requires the run's pinned build (commit, tracked tree and driver)",
    )?;
    if run.config.trajectory_archive.is_default_full() {
        check(
            run.manifest.get("executable_sha256").is_none(),
            "a default full run's plan pins no executable",
        )?;
        return Ok(None);
    }
    let pinned = run
        .manifest
        .get("executable_sha256")
        .and_then(Value::as_str)
        .ok_or("the audit requires the run's pinned executable, and this run records none")?;
    let running = running_executable_sha256_v1()?;
    check(
        pinned == running,
        &format!(
            "the audit requires the run's pinned executable: the run pins {pinned}, this \
             executable is {running}"
        ),
    )?;
    Ok(Some(running))
}

/// A run's start as the audits load and check it (`audited_start_v1`).
struct AuditedStartV1 {
    /// The loaded start identity.
    identity: ExpandedInferenceIdentityV1,
    /// A converted start's `input_contract` member and contract digest.
    input_contract: Option<Value>,
    initial_contract: Option<String>,
    /// The card-semantics projection after the start's load.
    projection: Option<CardSemanticsV1>,
}

/// Loads the run's start as writer recovery does (`load_run_start_v1`) and
/// applies the writer's trained-start rule to it
/// (`TrajectoryArchiveV1::start_chain_v1`), before the audits walk the
/// receipts and whether or not any iteration has committed: a non-default
/// archive that starts from a trained checkpoint must name the receipt it
/// continues, and that receipt, read under its run's shared lock, must end
/// its run's contiguous receipt prefix and output exactly the loaded start
/// identity, every member of it. The load reads through the process's pinned
/// readers under the audits' strict reads, so every file it reads (a fresh
/// import's parameters, a converted import's base import and conversion
/// record, a checkpoint) is read and checked on disk.
///
/// A start checkpoint must record no member of a run class beyond the
/// ordinary update (`check_no_run_class_member_v1`), checked before the
/// load: the writer refuses an ordinary update that continues such a
/// checkpoint. Once the start has loaded, run.json must equal, whole, the
/// plan the writer builds for its config and this start (`run_plan_v1`), as
/// writer recovery requires on resume. The audits adopt no member of it: the
/// build and executable pins it holds are the running build's, which
/// `check_pinned_build_v1` has already required, and every other member
/// follows from the config and the loaded start.
fn audited_start_v1(run: &ArchivedRunV1) -> Result<AuditedStartV1, String> {
    let config = &run.config;
    let mut projection = config.validate_with_projection_v1()?;
    if let Some(checkpoint) = &config.initial_source.checkpoint {
        check_no_run_class_member_v1(
            "the start checkpoint",
            crate::expanded_deck_training_v1::checkpoint_member_names_v1(checkpoint)?
                .iter()
                .map(String::as_str),
        )?;
    }
    let loaded = load_initial_for_run_v1(
        &config.initial_source,
        config.training_math,
        false,
        &mut projection,
    )
    .map_err(|error| format!("the run's initial source does not load: {error}"))?;
    let (input_contract, initial_contract) = if is_converted_source_v1(&config.initial_source) {
        let missing = "a converted initial source loaded without its contract";
        (
            Some(loaded.input_contract_record.clone().ok_or(missing)?),
            Some(loaded.contract_digest.clone().ok_or(missing)?),
        )
    } else {
        (None, None)
    };
    let plan = run_plan_v1(
        config,
        input_contract
            .as_ref()
            .map(|record| (&loaded.identity, record)),
    )?;
    check(
        run.manifest == plan,
        "the run plan differs from the one the writer builds for its config and start (writer \
         recovery requires it whole)",
    )?;
    config
        .trajectory_archive
        .start_chain_v1(&run.root, &loaded.identity, config)?;
    Ok(AuditedStartV1 {
        identity: loaded.identity,
        input_contract,
        initial_contract,
        projection,
    })
}

/// Writer recovery's checks of the committed prefix `walked`
/// (`run_native_expanded_training_observed_v1` on resume), run by the audits
/// without writing anything, from the start they loaded and checked
/// (`audited_start_v1`, which also checks the whole plan): every fixed
/// opponent loads with the learner's contract; every committed collection
/// passes the writer's validation (`validate_collection`, or
/// `validate_pruned_collection_v1` for a pruned light iteration); every
/// committed update's output checkpoint records no member of a run class
/// beyond the ordinary update (`check_no_run_class_member_v1`) and the
/// update passes `validate_update` under the run's settings, so its
/// checkpoint loads and binds its trajectories and the plan's learning rate
/// and value coefficient; and it outputs exactly its receipt's identity. A
/// run the audits accept has no teacher packet, search target, EX1 step or
/// void policy (`check_audited_run_classes_v1`), and its records and
/// checkpoints name none, so there is none to validate. The loads
/// read through the process's pinned readers, which the audits' strict reads
/// (`verified_bytes_cache_v1::strict_reads_v1`) keep from any resident
/// shortcut: every file a source's load reads (a fresh import's parameters,
/// a converted import's base import and conversion record, a phase-1
/// checkpoint's parent) is read and checked on disk.
fn recover_committed_v1(
    run: &ArchivedRunV1,
    walked: &CommittedRunV1,
    start: AuditedStartV1,
) -> Result<(), String> {
    let config = &run.config;
    let archive = &config.trajectory_archive;
    let AuditedStartV1 {
        identity,
        input_contract,
        initial_contract,
        mut projection,
    } = start;
    let line_b_frozen_sha256 = config
        .line_b
        .as_ref()
        .map(|_| line_b_frozen_sha256_v1(&config.initial_source))
        .transpose()?;
    for opponent in &config.opponents {
        check(
            load_opponent_contract_v1(&opponent.source, config.training_math).map_err(|error| {
                format!("fixed opponent {} does not load: {error}", opponent.id)
            })? == initial_contract,
            "fixed opponent and learner use different no-state-digest contracts",
        )?;
    }
    let mut before = identity;
    for (index, iteration) in walked.iterations.iter().enumerate() {
        let recovered = || -> Result<_, String> {
            let episodes =
                resolve_episodes(config, index, &iteration.source, &walked.history[..index])?;
            let trajectories = if archive.pruned_v1(&iteration.collection, &iteration.kept)? {
                validate_pruned_collection_v1(
                    &iteration.collection,
                    &iteration.source,
                    &episodes,
                    &before,
                    config.collection_sampler,
                    config.training_math,
                    input_contract.as_ref(),
                    &iteration.kept,
                )?
            } else {
                validate_collection(
                    &iteration.collection,
                    &iteration.source,
                    &episodes,
                    &before,
                    config.collection_sampler,
                    config.training_math,
                    input_contract.as_ref(),
                    None,
                    config.trajectory_batch_bytes_v1(),
                )?
            };
            // The checkpoint the update wrote records no run class beyond
            // the ordinary update, before the load reads it.
            check_no_run_class_member_v1(
                "the output checkpoint",
                crate::expanded_deck_training_v1::checkpoint_member_names_v1(
                    &iteration.output_checkpoint,
                )?
                .iter()
                .map(String::as_str),
            )?;
            let (_, after, next_projection) = validate_update(
                &parse_pin(&iteration.receipt, "update")?,
                &iteration.source,
                &trajectories,
                &before,
                config.learning_rate,
                config.value_coefficient,
                config.update_backend,
                config.preparation_workers,
                config.max_prepared_tensor_mebibytes,
                crate::expanded_deck_training_v1::preparation_groups_bound_v1(
                    config.trajectory_batch_bytes_v1(),
                ),
                line_b_frozen_sha256.as_deref(),
                None,
                None,
                None,
                None,
                config.training_math,
                input_contract.as_ref(),
                &config.loss_selection,
                projection.as_ref(),
            )?;
            check(
                iteration.receipt["output_identity"] == value(&after)?,
                "iteration checkpoint identity differs",
            )?;
            Ok((after, next_projection))
        };
        let (after, next_projection) =
            recovered().map_err(|error| format!("iteration {index}: {error}"))?;
        projection = next_projection;
        before = after;
    }
    Ok(())
}

/// The evidence an iteration receipt copies from its collection must be the
/// collection's (the writer copies it when it commits): the retry ledger pin
/// (`non_natural_ledger`, present exactly when the collection has one). A run
/// the audits accept (`check_audited_run_classes_v1`) records no class beyond
/// the ordinary update: neither the iteration receipt, nor its collection,
/// nor its update receipt has a member of any class in `RUN_CLASSES_V1`
/// (`check_no_run_class_member_v1`), so none names a teacher packet, search
/// target, EX1 step or record, or void policy. Its output checkpoint is
/// checked in writer recovery's walk (`recover_committed_v1`).
fn check_receipt_copies_v1(
    receipt: &Value,
    collection: &Value,
    update: &Value,
) -> Result<(), String> {
    let member =
        |document: &Value, name: &str| document.get(name).filter(|value| !value.is_null()).cloned();
    let ledger = |document: &Value| {
        member(document, "non_natural_ledger")
            .map(serde_json::from_value::<PinnedFileV1>)
            .transpose()
            .map_err(err)
    };
    check(
        ledger(receipt)? == ledger(collection)?,
        "iteration receipt retry ledger differs from its collection's",
    )?;
    check_no_run_class_member_v1("the iteration receipt", member_names_v1(receipt))?;
    check_no_run_class_member_v1("the collection", member_names_v1(collection))?;
    check_no_run_class_member_v1("the update receipt", member_names_v1(update))
}

/// One committed iteration as its receipts name it.
struct CommittedIterationV1 {
    receipt: Value,
    receipt_pin: PinnedFileV1,
    collection: PinnedFileV1,
    trajectories: Vec<PinnedFileV1>,
    /// Per slot, whether the archive keeps its file (`kept_slots_v1`).
    kept: Vec<bool>,
    /// The retry ledgers the collection pins.
    ledgers: Vec<PinnedFileV1>,
    /// The checkpoint the update wrote.
    output_checkpoint: PinnedFileV1,
    /// The source and state that collected it.
    source: ExpandedModelSourceV1,
    behavior_state_sha256: String,
    /// Its lineage position: the learner's Adam step before the update.
    update: u64,
    chain_previous: String,
    chain: String,
}

/// A run's committed prefix as the audits walk it.
struct CommittedRunV1 {
    iterations: Vec<CommittedIterationV1>,
    /// The sources after each iteration (completed-iteration opponents).
    history: Vec<ExpandedModelSourceV1>,
    genesis: String,
    /// The iterations whose update the sample retains.
    retained: Vec<usize>,
    /// Whether the run's completion exists (and was verified).
    completed: bool,
}

/// The committed prefix of `run`, with every receipt pin verified. The
/// iteration receipts must form a contiguous prefix of the plan (a gap, or a
/// missing iteration 0 with later receipts present, is refused), every
/// receipt's schedule digest must be the one the plan resolves for it, every
/// iteration is bound to its predecessor's output checkpoint and state, and
/// for a non-default archive every recorded option, sample decision and chain
/// link is checked; a continuation's parent receipt was checked against the
/// loaded start before (`audited_start_v1`). When the run's completion
/// exists, the whole plan must have committed and the completion must be
/// exactly the one writer recovery rebuilds from the stored receipts
/// (`run_completion_v1`, the engine aside): their pins in order, the final
/// source and identity, the plan's execution records and claims, and
/// (non-default) the options, chain genesis, chain head and retained
/// inventory these receipts derive.
fn committed_iterations_v1(run: &ArchivedRunV1) -> Result<CommittedRunV1, String> {
    let archive = &run.config.trajectory_archive;
    let planned = run.config.iterations.len();
    let iterations_root = run.root.join("iterations");
    let receipt_path = |index: usize| {
        iterations_root
            .join(format!("{index:06}"))
            .join("complete.json")
    };
    let mut prefix = 0usize;
    for index in 0..planned {
        if present_v1(&receipt_path(index))? {
            check(
                prefix == index,
                &format!(
                    "committed iterations are not a contiguous prefix: iteration {index} has a \
                     receipt after a missing one"
                ),
            )?;
            prefix += 1;
        }
    }
    if present_v1(&iterations_root)? {
        for entry in fs::read_dir(&iterations_root).map_err(err)? {
            let entry = entry.map_err(err)?;
            let beyond = entry
                .file_name()
                .to_str()
                .and_then(|name| name.parse::<usize>().ok())
                .is_some_and(|index| index >= planned);
            check(
                !(beyond && present_v1(&entry.path().join("complete.json"))?),
                "an iteration receipt lies outside the run plan",
            )?;
        }
    }
    let completion_path = run.root.join("completion.json");
    let completion = present_v1(&completion_path)?
        .then(|| read_json(&completion_path, SMALL_CAP))
        .transpose()?;
    check(
        completion.is_none() || prefix == planned,
        "the run completion exists but iteration receipts are missing",
    )?;
    let genesis = chain_genesis_v1(archive.previous_iteration_v1());
    let mut chain = genesis.clone();
    let mut current = run.config.initial_source.clone();
    let mut previous_after: Option<(String, u64)> = None;
    let mut committed: Vec<CommittedIterationV1> = Vec::with_capacity(prefix);
    let mut history = Vec::with_capacity(prefix);
    let mut retained = Vec::new();
    for index in 0..prefix {
        let receipt_pin = pin(&receipt_path(index))?;
        let receipt = audit_read_pin_v1(&receipt_pin)?;
        run.config
            .check_profile_v2(&receipt, Some(&run.manifest), true)?;
        check(
            receipt["iteration"] == index && receipt["source"] == value(&current)?,
            "iteration receipt does not continue the run's committed prefix",
        )?;
        // The schedule the plan names for this iteration is the one it ran.
        let episodes = resolve_episodes(&run.config, index, &current, &history)?;
        check(
            receipt["episodes_sha256"] == identity(&episodes)?,
            "iteration receipt schedule differs from the run plan",
        )?;
        archive.check_receipt_options_v1(&receipt)?;
        let collection = parse_pin(&receipt, "collection")?;
        let document = audit_read_pin_v1(&collection)?;
        let trajectories: Vec<PinnedFileV1> =
            serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
        let behavior_state_sha256 = document["behavior_state_sha256"]
            .as_str()
            .ok_or("collection lacks its behavior state")?
            .to_owned();
        let update_pin = parse_pin(&receipt, "update")?;
        let update_document = audit_read_pin_v1(&update_pin)?;
        check_receipt_copies_v1(&receipt, &document, &update_document)?;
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
        let mut ledgers = Vec::new();
        for member in ["non_natural_ledger", "encoder_refusal_void_ledger"] {
            if let Some(ledger) = document.get(member).filter(|ledger| !ledger.is_null()) {
                ledgers.push(serde_json::from_value::<PinnedFileV1>(ledger.clone()).map_err(err)?);
            }
        }
        let kept = archive.kept_slots_v1(&run.config, index, update);
        let link = if archive.is_default_full() {
            let mut all_present = true;
            for trajectory in &trajectories {
                all_present &= present_v1(&trajectory.path)?;
            }
            check(
                all_present,
                "a trajectory file of a full archive is missing; hash-resolving audits require it",
            )?;
            chain_link_v1(
                &chain,
                index,
                update,
                &behavior_state_sha256,
                &trajectories,
                trajectory_bytes_v1(&trajectories)?,
            )?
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
        if archive.retains_update_v1(update) {
            retained.push(index);
        }
        let next = ExpandedModelSourceV1 {
            checkpoint: Some(checkpoint.clone()),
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
            receipt_pin,
            collection,
            trajectories,
            kept,
            ledgers,
            output_checkpoint: checkpoint,
            source: current,
            behavior_state_sha256,
            update,
            chain_previous: std::mem::replace(&mut chain, link.clone()),
            chain: link,
        });
        history.push(next.clone());
        current = next;
    }
    if let Some(document) = &completion {
        let receipts: Vec<PinnedFileV1> = committed
            .iter()
            .map(|iteration| iteration.receipt_pin.clone())
            .collect();
        let last = committed
            .last()
            .ok_or("the run completion pins an empty plan")?;
        run.config
            .check_profile_v2(document, Some(&run.manifest), false)?;
        check(
            document["complete"] == true
                && document["completed_iterations"] == planned
                && document["planned_iterations"] == planned,
            "the run completion does not record this run's complete plan",
        )?;
        check(
            document["iterations"] == value(&receipts)?,
            "the run completion's receipt pins differ from the stored iteration receipts",
        )?;
        check(
            document["source"] == value(&current)?
                && document["actual_identity"] == last.receipt["output_identity"],
            "the run completion's final source or identity differs from its last receipt",
        )?;
        let expected = (!archive.is_default_full()).then(|| {
            json!({"options":archive, "chain_genesis":genesis, "chain":last.chain,
                "retained_iterations":retained})
        });
        check(
            document.get("trajectory_archive") == expected.as_ref(),
            "the run completion's trajectory archive record (options, chain genesis, chain head \
             or retained iterations) differs from its receipts",
        )?;
        // The checks above name what differs; this one compares all of it:
        // the completion must be exactly the one writer recovery rebuilds
        // from these receipts (`run_completion_v1`), every member but the
        // engine that wrote it, which stays outside every digest.
        let mut rebuilt = run_completion_v1(
            (&run.config, &run.manifest),
            &receipts,
            &current,
            last.receipt["output_identity"].clone(),
            crate::engine_identity_v1::engine_identity_v1(),
            (!archive.is_default_full()).then_some(last.chain.as_str()),
            &retained,
        );
        adopt_saved_completion_engine_v1(document, &mut rebuilt);
        check(
            *document == rebuilt,
            "the run completion differs from the one writer recovery rebuilds from its receipts",
        )?;
    }
    Ok(CommittedRunV1 {
        iterations: committed,
        history,
        genesis,
        retained,
        completed: completion.is_some(),
    })
}

/// The pinned inputs a regeneration of the run reads besides its own
/// checkpoints: every pin (`{"path", "sha256"}`) in the initial source, in
/// each fixed opponent's source and in the scheduled episodes, and the card
/// semantics table, each once.
fn source_input_pins_v1(config: &NativeExpandedTrainingRunV1) -> Result<Vec<PinnedFileV1>, String> {
    fn collect(document: &Value, found: &mut BTreeSet<(PathBuf, String)>) {
        match document {
            Value::Object(map) => {
                if let (2, Some(Value::String(path)), Some(Value::String(sha256))) =
                    (map.len(), map.get("path"), map.get("sha256"))
                {
                    found.insert((PathBuf::from(path), sha256.clone()));
                    return;
                }
                for child in map.values() {
                    collect(child, found);
                }
            }
            Value::Array(items) => items.iter().for_each(|item| collect(item, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    collect(&value(&config.initial_source)?, &mut found);
    for opponent in &config.opponents {
        collect(&value(&opponent.source)?, &mut found);
    }
    collect(&value(&config.iterations)?, &mut found);
    if let Some(semantics) = &config.card_semantics {
        found.insert((semantics.table_path.clone(), semantics.table_sha256.clone()));
    }
    Ok(found
        .into_iter()
        .map(|(path, sha256)| PinnedFileV1 { path, sha256 })
        .collect())
}

/// Opens every pinned input of the run (`source_input_pins_v1`) and the
/// output checkpoint of each of the first `through` committed iterations
/// against their pins. `unresolvable` names what a failure means for the
/// caller. Returns the numbers of inputs and checkpoints opened.
fn verify_stored_sources_v1(
    run: &ArchivedRunV1,
    walked: &CommittedRunV1,
    through: usize,
    unresolvable: &str,
) -> Result<(usize, usize), String> {
    let inputs = source_input_pins_v1(&run.config)?;
    for input in &inputs {
        audit_verify_pin_v1(input).map_err(|error| {
            format!(
                "the run input {} is missing or differs from its pin{unresolvable}: {error}",
                input.path.display()
            )
        })?;
    }
    let last = walked.iterations.len().checked_sub(1);
    for (index, iteration) in walked.iterations.iter().take(through).enumerate() {
        audit_verify_pin_v1(&iteration.output_checkpoint).map_err(|error| {
            if Some(index) == last {
                format!("the final checkpoint differs from its pin{unresolvable}: {error}")
            } else {
                format!(
                    "iteration {index}: the output checkpoint differs from its \
                     pin{unresolvable}: {error}"
                )
            }
        })?;
    }
    Ok((inputs.len(), through.min(walked.iterations.len())))
}

/// Verifies the stored archive of the run at `root` without regenerating
/// anything, under the run's shared lock and with the process's strict reads
/// held (`verified_bytes_cache_v1::strict_reads_v1`), so every file it relies
/// on is read and checked on disk even in a process that trained with
/// resident reads. A run outside the classes the audits accept is refused
/// first (`check_audited_run_classes_v1`). Every run must be read by its
/// pinned build (commit, tracked tree and driver), and a non-default archive
/// by its pinned executable too (`check_pinned_build_v1`), the same as
/// regeneration and resume. It loads the run's start and applies the
/// writer's trained-start rule (`audited_start_v1`), then checks the
/// committed prefix and its completion (`committed_iterations_v1`), every
/// pinned input and every committed output checkpoint
/// (`verify_stored_sources_v1`), writer recovery's checks of every committed
/// iteration, which load every source the run reads (`recover_committed_v1`),
/// every kept trajectory file (a retained update's or a protected episode's)
/// present and every present file against its pin, and every retry ledger
/// against its pin. A kept file that is missing or differs fails the audit.
/// Every committed iteration's saved collection command, a retained update's
/// and a default full run's too, must be in one of the iteration's own
/// attempts with exactly the writer's bytes for the command the plan rebuilds
/// (`check_saved_collection_command_v1`). An unretained update's absent
/// trajectories are listed as resolvable by regeneration, which reruns that
/// command, only on that basis; otherwise they resolve by no means and the
/// audit fails. For a default full run it derives the same chain from the
/// receipts and files, and every file must be present.
pub fn verify_trajectory_archive_v1(root: &Path) -> Result<Value, String> {
    let _strict = verified_bytes_cache_v1::global_v1().strict_reads_v1();
    let _shared = lock_run_shared_v1(root)?;
    let run = open_archived_run_v1(root)?;
    let archive = &run.config.trajectory_archive;
    let executable = check_pinned_build_v1(&run)?;
    let start = audited_start_v1(&run)?;
    let walked = committed_iterations_v1(&run)?;
    let (verified_inputs, verified_checkpoints) =
        verify_stored_sources_v1(&run, &walked, walked.iterations.len(), "")?;
    let mut iterations = Vec::with_capacity(walked.iterations.len());
    let mut by_regeneration = Vec::new();
    let mut verified_files = 0usize;
    let mut protected_files = 0usize;
    let mut verified_ledgers = 0usize;
    let mut verified_commands = 0usize;
    let mut stored_bytes = 0u64;
    for (index, iteration) in walked.iterations.iter().enumerate() {
        let retained = archive.retains_update_v1(iteration.update);
        let mut present = 0usize;
        for (trajectory, &keep) in iteration.trajectories.iter().zip(&iteration.kept) {
            if present_v1(&trajectory.path)? {
                audit_verify_pin_v1(trajectory)?;
                stored_bytes = stored_bytes
                    .checked_add(fs::metadata(&trajectory.path).map_err(err)?.len())
                    .ok_or("stored byte count overflow")?;
                present += 1;
                if keep && !retained {
                    protected_files += 1;
                }
            } else {
                check(
                    !keep,
                    if retained {
                        "a retained trajectory file is missing; hash-resolving audits require it"
                    } else {
                        "a protected trajectory file is missing; hash-resolving audits require it"
                    },
                )?;
            }
        }
        for ledger in &iteration.ledgers {
            audit_verify_pin_v1(ledger).map_err(|error| {
                format!("iteration {index}: the retry ledger differs from its pin: {error}")
            })?;
            verified_ledgers += 1;
        }
        verified_files += present;
        // Every committed iteration's saved collection command, a retained
        // update's and a default full run's too; a pruned update resolves by
        // regeneration only on it.
        let pruned = present < iteration.trajectories.len();
        let episodes = resolve_episodes(
            &run.config,
            index,
            &iteration.source,
            &walked.history[..index],
        )?;
        check_saved_collection_command_v1(&run.config, iteration, index, &episodes).map_err(
            |error| {
                if pruned {
                    format!(
                        "iteration {index}: its pruned trajectories cannot resolve by \
                         regeneration: {error}"
                    )
                } else {
                    format!("iteration {index}: {error}")
                }
            },
        )?;
        verified_commands += 1;
        if pruned {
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
    // Writer recovery's checks, after the archive's own.
    recover_committed_v1(&run, &walked, start)?;
    let final_checkpoint = walked
        .iterations
        .last()
        .map(|iteration| iteration.output_checkpoint.clone());
    Ok(json!({
        "schema": "mtg-kernel-trajectory-archive-verification/v1",
        "run": run.root,
        "options": archive,
        "executable_sha256": executable,
        "committed_iterations": walked.iterations.len(),
        "completion_verified": walked.completed,
        "previous_iteration": archive.previous_iteration_v1(),
        "chain_genesis": walked.genesis,
        "chain": walked.iterations.last().map(|iteration| iteration.chain.clone()),
        "retained_iterations": walked.retained,
        "iterations": iterations,
        "verified_trajectory_files": verified_files,
        "protected_trajectory_files": protected_files,
        "stored_trajectory_bytes": stored_bytes,
        "verified_retry_ledgers": verified_ledgers,
        "verified_collection_commands": verified_commands,
        "verified_inputs": verified_inputs,
        "verified_checkpoints": verified_checkpoints,
        "final_checkpoint": final_checkpoint,
        "resolve_by_regeneration": by_regeneration,
        "engine": crate::engine_identity_v1::engine_identity_v1(),
    }))
}

/// `path` as the filesystem resolves it, though it need not exist: its
/// longest existing prefix canonicalized (parent components, symbolic links,
/// junctions and `\\?\` prefixes resolved), then its remaining components,
/// which must be plain names. Only a NotFound answer shortens the prefix;
/// any other metadata error is returned.
fn resolved_path_v1(path: &Path) -> Result<PathBuf, String> {
    let components: Vec<Component<'_>> = path.components().collect();
    let mut split = components.len();
    loop {
        check(split > 0, "a path has no existing prefix")?;
        match fs::symlink_metadata(components[..split].iter().collect::<PathBuf>()) {
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => split -= 1,
            Err(error) => return Err(error.to_string()),
        }
    }
    let mut resolved =
        fs::canonicalize(components[..split].iter().collect::<PathBuf>()).map_err(err)?;
    for component in &components[split..] {
        match component {
            Component::Normal(name) => resolved.push(name),
            _ => return Err("a path's missing part is not plain names".into()),
        }
    }
    Ok(resolved)
}

/// The run's canonical directory, once `scratch` is absolute, absent, and
/// resolves (`resolved_path_v1`) neither inside the run nor around it.
fn check_scratch_outside_run_v1(root: &Path, scratch: &Path) -> Result<PathBuf, String> {
    check(
        scratch.is_absolute()
            && matches!(fs::symlink_metadata(scratch), Err(error) if error.kind() == std::io::ErrorKind::NotFound),
        SCRATCH_REFUSAL_V1,
    )?;
    let run = fs::canonicalize(root).map_err(err)?;
    let resolved = resolved_path_v1(scratch).map_err(|_| SCRATCH_REFUSAL_V1.to_owned())?;
    check(
        !resolved.starts_with(&run) && !run.starts_with(&resolved),
        SCRATCH_REFUSAL_V1,
    )?;
    Ok(run)
}

/// Resolves committed iterations `first..=last` of the run at `root` by
/// deterministic regeneration, under the run's shared lock and the process's
/// strict reads (as `verify_trajectory_archive_v1`), walking the run's
/// receipts once (`committed_iterations_v1`). A run outside the classes the
/// audits accept is refused first (`check_audited_run_classes_v1`). The
/// running build must be the run's pinned build and executable
/// (`check_pinned_build_v1`), and the run's start must load and pass the
/// writer's trained-start rule (`audited_start_v1`). Writer recovery's checks
/// must pass for every committed iteration (`recover_committed_v1`). Each
/// iteration's stored kept trajectories, retry ledgers and collecting
/// checkpoint must match their pins, and so must the run's final checkpoint.
/// Every committed iteration's saved collection command, inside the range or
/// not, must lie in one of the iteration's own attempts and be exactly the
/// one the run plan and the committed receipts rebuild for its original
/// collect directory (`check_saved_collection_command_v1`), as verification
/// requires. For each iteration in the range, that command, with only its
/// output directory moved to `scratch/<iteration>/collect` under the
/// fresh scratch directory `scratch`, which must resolve outside the run,
/// runs again from the collecting checkpoint. Every regenerated trajectory digest
/// must equal the committed one, each regenerated file must lie at its own
/// slot in that scratch collect directory (`episode-NNNN.json`, the name of
/// the committed file, and the retry ledger by the committed ledger's name),
/// any retry ledger must be reproduced, and the regenerated digests and byte
/// count must reproduce the iteration's chain link. An unavailable or
/// mismatched pin makes the update unresolvable and fails the whole call at
/// that iteration. With `keep_trajectories` the regenerated files stay for a
/// reader that needs the bytes; otherwise each verified iteration's
/// trajectory files, each checked to be at its scratch slot, are deleted from
/// scratch and its regenerated collection receipt stays.
pub fn regenerate_trajectories_v1(
    root: &Path,
    first: usize,
    last: usize,
    scratch: &Path,
    keep_trajectories: bool,
) -> Result<Value, String> {
    let started = Instant::now();
    let _strict = verified_bytes_cache_v1::global_v1().strict_reads_v1();
    let _shared = lock_run_shared_v1(root)?;
    let run = open_archived_run_v1(root)?;
    let executable = check_pinned_build_v1(&run)?.ok_or(
        "the audit requires the run's pinned executable, and this run records none (a default \
         full run keeps every trajectory)",
    )?;
    check(first <= last, "the first iteration follows the last")?;
    let canonical_run = check_scratch_outside_run_v1(root, scratch)?;
    let start = audited_start_v1(&run)?;
    let walked = committed_iterations_v1(&run)?;
    check(
        last < walked.iterations.len(),
        "the iteration has not committed",
    )?;
    // Every input the range reads: the run's pinned inputs and the output
    // checkpoints through `last` (collecting checkpoints and completed
    // iteration opponents), then the run's final checkpoint.
    verify_stored_sources_v1(
        &run,
        &walked,
        last + 1,
        ", so the updates that read it are unresolvable",
    )?;
    if let Some(final_iteration) = walked.iterations.get(last + 1..).and_then(<[_]>::last) {
        audit_verify_pin_v1(&final_iteration.output_checkpoint)
            .map_err(|error| format!("the final checkpoint differs from its pin: {error}"))?;
    }
    // Every committed iteration's saved collection command and attempt
    // layout, inside the range or not, as verification checks them; the
    // range reruns its own commands below on this basis.
    for (index, iteration) in walked.iterations.iter().enumerate() {
        let episodes = resolve_episodes(
            &run.config,
            index,
            &iteration.source,
            &walked.history[..index],
        )?;
        check_saved_collection_command_v1(&run.config, iteration, index, &episodes)
            .map_err(|error| format!("iteration {index}: {error}"))?;
    }
    fs::create_dir_all(scratch).map_err(err)?;
    check(
        !fs::canonicalize(scratch)
            .map_err(err)?
            .starts_with(&canonical_run),
        SCRATCH_REFUSAL_V1,
    )?;
    let mut records = Vec::with_capacity(last - first + 1);
    for iteration in first..=last {
        let record = regenerate_iteration_v1(
            &run,
            &walked.iterations[iteration],
            &walked.history[..iteration],
            iteration,
            &scratch.join(format!("{iteration:06}")),
            keep_trajectories,
        )
        .map_err(|error| format!("iteration {iteration}: {error}"))?;
        records.push(record);
    }
    // Writer recovery's checks, after the range's own.
    recover_committed_v1(&run, &walked, start)?;
    Ok(json!({
        "schema": "mtg-kernel-trajectory-regeneration/v1",
        "run": run.root,
        "options": run.config.trajectory_archive,
        "executable_sha256": executable,
        "first": first,
        "last": last,
        "iterations": records,
        "matched": true,
        "trajectories_kept": keep_trajectories,
        "regeneration_seconds": started.elapsed().as_secs_f64(),
        "engine": crate::engine_identity_v1::engine_identity_v1(),
    }))
}

/// The attempt directory that collected committed iteration `index` of the
/// run whose plan names `output_directory`, joined as the writer joins it:
/// `<output_directory>/iterations/<index:06>/attempt-<NNNNNN>`. The receipt's
/// collection pin must name `collect/collection.json` in one of that
/// iteration's own attempts, so the collect directory the command was saved
/// for is established by the plan and the iteration's index, not by the
/// receipt alone; a collection named anywhere else is refused.
fn collecting_attempt_v1(
    output_directory: &Path,
    index: usize,
    collection: &PinnedFileV1,
) -> Result<PathBuf, String> {
    fn named(path: Option<&Path>) -> Option<&str> {
        path.and_then(Path::file_name)
            .and_then(|name| name.to_str())
    }
    let iteration = output_directory
        .join("iterations")
        .join(format!("{index:06}"));
    let collect = collection.path.parent();
    let attempt = collect.and_then(Path::parent);
    let attempt_name = named(attempt).filter(|name| {
        name.strip_prefix("attempt-")
            .is_some_and(|number| number.len() == 6 && number.bytes().all(|b| b.is_ascii_digit()))
    });
    match attempt_name {
        Some(name)
            if named(Some(collection.path.as_path())) == Some("collection.json")
                && named(collect) == Some("collect")
                && attempt.and_then(Path::parent) == Some(iteration.as_path()) =>
        {
            Ok(iteration.join(name))
        }
        _ => Err(
            "the committed collection does not lie in one of its iteration's own attempts".into(),
        ),
    }
}

/// The saved collection command of committed iteration `index` (`target`,
/// whose schedule is `episodes`): `collect-command.json` of the attempt that
/// collected it, which must be one of the iteration's own attempts
/// (`collecting_attempt_v1`), must be present and must hold exactly the bytes
/// the writer publishes (`publish`) for the command the run plan and the
/// committed receipts rebuild for that attempt's original collect directory.
/// Verification checks it for every committed iteration (a retained update's,
/// a pruned one's, a default full run's), and lists a pruned update as
/// resolvable by regeneration only on that basis; regeneration checks it for
/// every committed iteration, inside its range or not, before it reruns any
/// command into scratch.
fn check_saved_collection_command_v1(
    config: &NativeExpandedTrainingRunV1,
    target: &CommittedIterationV1,
    index: usize,
    episodes: &[ExpandedEpisodeV1],
) -> Result<(), String> {
    let attempt = collecting_attempt_v1(&config.output_directory, index, &target.collection)?;
    let saved = attempt.join("collect-command.json");
    check(
        present_v1(&saved)?,
        &format!(
            "the saved collection command {} is missing",
            saved.display()
        ),
    )?;
    let rebuilt = collection_command(
        config,
        index,
        &target.source,
        episodes,
        None,
        attempt.join("collect"),
    );
    let expected = serde_json::to_vec(&rebuilt).map_err(err)?;
    let file = File::open(&saved).map_err(err)?;
    let metadata = file.metadata().map_err(err)?;
    check(
        metadata.is_file() && metadata.len() <= SMALL_CAP,
        "the saved collection command is not a bounded regular file",
    )?;
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(SMALL_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(err)?;
    check(
        bytes == expected,
        "the saved collection command differs from the bytes the writer publishes for the command \
         the run plan rebuilds for its original collect directory",
    )
}

/// Whether the regenerated pin `fresh` names its own slot in the scratch
/// collect directory `output`: a file directly in it, under the name of the
/// committed file it stands for.
fn in_scratch_slot_v1(fresh: &PinnedFileV1, committed: &PinnedFileV1, output: &Path) -> bool {
    committed
        .path
        .file_name()
        .is_some_and(|name| fresh.path == output.join(name))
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
        audit_verify_pin_v1(checkpoint).map_err(|error| {
            format!(
                "the collecting checkpoint is unavailable or differs from its pin, so the \
                 update is unresolvable: {error}"
            )
        })?;
    }
    // The stored originals: every present trajectory and every retry ledger
    // must match its pin, and every kept trajectory must be present.
    let mut stored = 0usize;
    for (slot, (trajectory, &keep)) in target.trajectories.iter().zip(&target.kept).enumerate() {
        if present_v1(&trajectory.path)? {
            audit_verify_pin_v1(trajectory).map_err(|error| {
                format!("the stored trajectory {slot} differs from its pin: {error}")
            })?;
            stored += 1;
        } else {
            check(
                !keep,
                &format!("the kept trajectory {slot} is missing from the stored archive"),
            )?;
        }
    }
    for ledger in &target.ledgers {
        audit_verify_pin_v1(ledger)
            .map_err(|error| format!("the stored retry ledger differs from its pin: {error}"))?;
    }
    let episodes = resolve_episodes(&run.config, iteration, &target.source, history)?;
    check(
        target.receipt["episodes_sha256"] == identity(&episodes)?,
        "the rebuilt schedule differs from the committed one",
    )?;
    // Its saved collection command was checked with every committed
    // iteration's before any rerun (`regenerate_trajectories_v1`).
    let output = scratch.join("collect");
    let command = collection_command(
        &run.config,
        iteration,
        &target.source,
        &episodes,
        None,
        output.clone(),
    );
    fs::create_dir(scratch).map_err(err)?;
    execute_collect_with_carried_v1(command, None)?;
    #[cfg(test)]
    AFTER_REGENERATED_COLLECTION_FOR_TEST_V1.with(|slot| {
        if let Some(hook) = slot.borrow_mut().as_mut() {
            hook(&output);
        }
    });
    let regenerated = pin(&output.join("collection.json"))?;
    let document = audit_read_pin_v1(&regenerated)?;
    let original = audit_read_pin_v1(&target.collection)?;
    let trajectories: Vec<PinnedFileV1> =
        serde_json::from_value(document["trajectories"].clone()).map_err(err)?;
    check(
        trajectories.len() == target.trajectories.len(),
        "regenerated trajectory count differs",
    )?;
    for (slot, (fresh, committed)) in trajectories.iter().zip(&target.trajectories).enumerate() {
        // Each fresh pin must name its own slot in this scratch collect
        // directory before it is accepted, and so before anything it names
        // is deleted: a receipt naming any other file (a retained original
        // with the committed digest, say) is refused, never deleted.
        check(
            in_scratch_slot_v1(fresh, committed, &output),
            &format!(
                "regenerated trajectory {slot} does not name its slot in the scratch collect \
                 directory"
            ),
        )?;
        check(
            fresh.sha256 == committed.sha256,
            &format!(
                "regenerated trajectory {slot} has SHA-256 {}, the committed digest is {}",
                fresh.sha256, committed.sha256
            ),
        )?;
        audit_verify_pin_v1(fresh)?;
    }
    check(
        document["behavior_state_sha256"] == target.behavior_state_sha256.as_str(),
        "regenerated collection ran from another state",
    )?;
    let ledger = |document: &Value| -> Result<Option<PinnedFileV1>, String> {
        match document.get("non_natural_ledger") {
            None | Some(Value::Null) => Ok(None),
            Some(pin) => Ok(Some(
                serde_json::from_value::<PinnedFileV1>(pin.clone()).map_err(err)?,
            )),
        }
    };
    // A fresh ledger must lie at the committed ledger's name in this scratch
    // collect directory, and is opened and hashed itself, not only named.
    match (ledger(&document)?, ledger(&original)?) {
        (None, None) => {}
        (Some(fresh), Some(committed)) => {
            check(
                in_scratch_slot_v1(&fresh, &committed, &output),
                "the regenerated retry ledger does not name its slot in the scratch collect \
                 directory",
            )?;
            audit_verify_pin_v1(&fresh).map_err(|error| {
                format!("the regenerated retry ledger differs from its pin: {error}")
            })?;
            check(
                fresh.sha256 == committed.sha256,
                "regenerated retry ledger differs from the committed one",
            )?;
        }
        _ => return Err("regenerated retry ledger differs from the committed one".into()),
    }
    let regenerated_bytes = trajectory_bytes_v1(&trajectories)?;
    if let Some(record) = target.receipt.get("trajectory_archive") {
        check(
            record["trajectory_bytes"] == regenerated_bytes,
            "regenerated trajectory bytes differ from the recorded count",
        )?;
    }
    let link = chain_link_v1(
        &target.chain_previous,
        iteration,
        target.update,
        &target.behavior_state_sha256,
        &trajectories,
        regenerated_bytes,
    )?;
    check(
        link == target.chain,
        "regenerated digests do not reproduce the chain link",
    )?;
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
        "stored_trajectories_verified": stored,
        "trajectories": trajectories.len(),
        "trajectory_bytes": regenerated_bytes,
        "chain_previous": target.chain_previous,
        "chain": link,
        "seconds": started.elapsed().as_secs_f64(),
    }))
}
