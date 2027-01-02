use super::{
    as_external, check_sampled_commit, check_stop_ledger, damaged, external_io,
    index_from_update_path, invalid, is_link, json_bytes, ledger_path_for_kind, open_no_follow,
    proof_mismatch, proof_unneeded, publish_bytes, publish_fresh_bytes, published_stage_target,
    published_update_indices, read_commit, read_directory_v1, read_json, read_regular_file_v1,
    record_process_death, replace_bytes, run_samples_pilot_path, sha256_hex, stop_paths,
    store_directory, sync_directory, sync_parent_chain, unlinked_entry, update_directories,
    update_name, HostLossPolicy, PlannedStore, RunConfig, StopRecord, TrainingDriverError,
};
#[path = "cube_training_manifest_v1.rs"]
mod manifest;
use manifest::{read_resume_entry, verify_entry_commit, RecordsManifest};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const RUNNER_MARKER: &str = "runner-active.json";

/// The OS releases the lock on exit. The file itself stays at a stable path.
pub(super) struct RunLock {
    file: File,
}

impl Drop for RunLock {
    fn drop(&mut self) {
        // A child between fork and exec can keep the open file description alive.
        let _ = self.file.unlock();
    }
}

impl RunLock {
    pub(super) fn acquire(config: &RunConfig) -> Result<Self, TrainingDriverError> {
        let root = &config.root;
        let path = root.join("runner.lock");
        // #1161 round 5 item 2: the run root and runner.lock are checked by
        // link metadata before either is used, and the lock is opened
        // without following a link, so nothing is created or read through
        // a link before the inventory.
        unlinked_entry(root, &path)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        // #1161 round 6 item 1: an unsupported target refuses here, before any open.
        open_no_follow(&mut options)?;
        let file = match options.open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                let pending = root.join("pending");
                if config.resume.is_some()
                    || unlinked_entry(root, &root.join(RUNNER_MARKER))?.is_some()
                    || (unlinked_entry(root, &pending)?.is_some()
                        && !update_directories(&pending)?.is_empty())
                {
                    return Err(invalid(
                        "cannot verify an interrupted run without runner.lock",
                    ));
                }
                fs::create_dir_all(root)?;
                let file = options.create(true).truncate(false).open(&path)?;
                file.sync_all()?;
                sync_directory(root)?;
                file
            }
            Err(error) => return Err(error.into()),
        };
        // The handle, opened without following, is the lock file itself.
        if is_link(&file.metadata()?) {
            return Err(damaged("the store holds a link: runner.lock"));
        }
        unlinked_entry(root, &path)?;
        match file.try_lock() {
            // #1161 finding 4 (round 2): every open syncs the run root's
            // parent chain under the lock, whether or not it created the root.
            Ok(()) => {
                let guard = Self { file };
                sync_parent_chain(root)?;
                Ok(guard)
            }
            Err(TryLockError::WouldBlock) => Err(TrainingDriverError::RunAlreadyActive),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }
}

#[test]
fn dropped_run_lock_releases_even_with_a_duplicate_handle() {
    let root = std::env::temp_dir().join(format!("cube-run-lock-{}", std::process::id()));
    let config = RunConfig::shakedown(&root, "lock", super::Segment::BuilderOnly);
    let lock = RunLock::acquire(&config).unwrap();
    // Stand in for a child that inherited the handle between fork and exec.
    let duplicate = lock.file.try_clone().unwrap();
    drop(lock);
    let next = RunLock::acquire(&config).unwrap();
    drop(next);
    drop(duplicate);
    fs::remove_dir_all(root).unwrap();
}

fn receipt_path(root: &Path, seq: u64) -> PathBuf {
    root.join("resumes").join(format!("entry-{seq:020}.json"))
}

/// D0.3b entry selector and provenance from the authorized launcher record.
#[derive(Debug, Clone)]
pub struct ResumeAuthorization {
    pub manifest: PathBuf,
    pub manifest_sha256: String,
    pub entry_seq: u64,
    /// Git repository containing the manifest and the lead branch named by entry 1.
    pub records_repository: PathBuf,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ResumeReceipt {
    entry_seq: u64,
    pub(super) batch_index: u64,
    manifest_len: usize,
    manifest_sha256: String,
}

impl ResumeAuthorization {
    fn verify(
        &self,
        config: &RunConfig,
        next_batch: u64,
        previous: Option<ResumeReceipt>,
    ) -> Result<ResumeReceipt, TrainingDriverError> {
        let run_id = format!("{}/{}", config.namespace, config.run);
        let records = if config.namespace == super::M5_NAMESPACE {
            RecordsManifest::M5
        } else {
            RecordsManifest::Shakedown
        };
        // Refinement 8 (origin): the resume manifest is an admitted input.
        let manifest = read_regular_file_v1(&self.manifest).map_err(external_io)?;
        let digest = sha256_hex(&manifest);
        if digest != self.manifest_sha256 {
            return Err(proof_mismatch(
                "resume manifest sha256 differs from the D0.3b pin",
            ));
        }
        let entry = read_resume_entry(&manifest, self.entry_seq, records).map_err(as_external)?;
        if let Some(previous) = previous {
            if entry.start < previous.manifest_len
                || sha256_hex(&manifest[..previous.manifest_len]) != previous.manifest_sha256
            {
                return Err(proof_mismatch(
                    "resume needs a new entry in the append-only manifest",
                ));
            }
        }
        // A resume before any batch uses 0 for both fields.
        // An M5 entry's host-loss evidence lives in its signed host sidecar.
        if entry.resume.run_id != run_id
            || (records == RecordsManifest::Shakedown
                && entry.resume.host_loss_evidence.trim().is_empty())
            || entry.resume.last_published_update != next_batch.saturating_sub(1)
            || entry.resume.resume_batch != next_batch
        {
            return Err(proof_mismatch(
                "resume entry differs from the run or next untouched batch",
            ));
        }
        // Lead ruling 3 (2026-12-06 refinement): no host enters a hashed manifest
        // byte. An M5 replacement host is named only by the launcher-checked,
        // unhashed signed host sidecar beside the entry.
        if records == RecordsManifest::M5 && entry.resume.host.is_some() {
            return Err(invalid(
                "an M5 resume entry never names a host; its signed host sidecar does",
            ));
        }
        // Round 26 finding 1: the whole verification is external (git, the
        // records paths, the manifest's history), at this one call site.
        verify_entry_commit(&self.records_repository, &self.manifest, &manifest, &entry)
            .map_err(as_external)?;
        Ok(ResumeReceipt {
            entry_seq: self.entry_seq,
            batch_index: next_batch,
            manifest_len: manifest.len(),
            manifest_sha256: digest,
        })
    }
}

/// #1161 round 4 item 2: the stop state, classified once, under the lock,
/// right after the durable receipts are validated and before any comparison
/// of plan, pin, range or tripwire or any recovery step, on every entry point.
/// It passes only a run that holds no stop at all: no ledger record and no
/// committed stop.
///
/// L3 refuses every stop read-only (D11.6 item 4; #1161 finding 1). D8 first
/// finishes the publication of each batch whose stop is outstanding, and of
/// no other batch, as planned and checked before its first write (residual
/// 1; `PlannedStore::plan_stops`); a read-only open writes nothing. Then the
/// ledger refuses. A ledger-only stop is refused with no write.
pub(super) fn refuse_stops(config: &RunConfig, read_only: bool) -> Result<(), TrainingDriverError> {
    let root = &config.root;
    if config.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch
        || saved_policy_replays(root)?
    {
        return refuse_l3_stop(config, &stop_paths(root)?);
    }
    let mut store = PlannedStore::new(root, config.runtime_host.as_deref());
    if store.plan_stops()? {
        if read_only {
            return Err(TrainingDriverError::StoppedWithoutResolution);
        }
        store.apply_recovery()?;
    }
    check_stop_ledger(root)
}

/// A staged commit counts as completed so authorization precedes recovery.
/// On an unrecorded exit without proof, write only the process-death stop.
///
/// #1161 round 3 finding 3: `receipts` are every durable receipt, validated
/// under the lock on every branch before any repair, record or marker write;
/// the proof path uses them below. #1161 round 4 item 2: the run holds no
/// stop here (`refuse_stops` has refused every one).
pub(super) fn check_resume(
    config: &RunConfig,
    _lock: &RunLock,
    receipts: Vec<ResumeReceipt>,
) -> Result<Option<ResumeReceipt>, TrainingDriverError> {
    let root = &config.root;
    let marker = root.join(RUNNER_MARKER);
    let pending = update_directories(&root.join("pending"))?;
    if !marker.try_exists()? && pending.is_empty() {
        if config.resume.is_some() {
            return Err(proof_unneeded(
                "resume entry supplied without an unrecorded exit",
            ));
        }
        return Ok(None);
    }
    // L3 accepts only canonical batch names (update-NNNN), so the pending and
    // published copies of one batch always share a name and are compared below
    // before any receipt is written.
    if saved_policy_replays(root)? {
        for path in pending
            .iter()
            .chain(&update_directories(&root.join("updates"))?)
        {
            let batch = index_from_update_path(path)?;
            if path.file_name().and_then(|name| name.to_str()) != Some(update_name(batch).as_str())
            {
                return Err(invalid(
                    "a batch directory name is not the canonical update-NNNN",
                ));
            }
        }
    }
    let mut completed = BTreeSet::new();
    let mut published_copies: std::collections::BTreeMap<u64, Vec<PathBuf>> =
        std::collections::BTreeMap::new();
    for path in update_directories(&root.join("updates"))? {
        let batch = index_from_update_path(&path)?;
        published_copies
            .entry(batch)
            .or_default()
            .push(path.clone());
        completed.insert(batch);
    }
    let mut pending_commits = Vec::new();
    let mut pending_batches = BTreeSet::new();
    let mut abandoned: Option<(u64, PathBuf)> = None;
    let mut multiple_abandoned = false;
    for path in pending {
        let batch = index_from_update_path(&path)?;
        // Two pending spellings of one batch are refused before any receipt.
        if !pending_batches.insert(batch) {
            return Err(invalid("two pending copies of one batch"));
        }
        let Some(commit) = read_commit(&path, batch, false, config.runtime_host.as_deref())? else {
            // L3 replays only uncommitted work: a commit.json that fails validation
            // is damage, never an interrupted batch (L3 publishes it atomically).
            if saved_policy_replays(root)? && path.join("commit.json").try_exists()? {
                return Err(damaged(
                    "an unfinished batch holds a damaged commit.json; replay refused",
                ));
            }
            if abandoned.is_some() {
                multiple_abandoned = true;
            } else {
                abandoned = Some((batch, path));
            }
            continue;
        };
        // A pending copy of a published batch must hold the published commit, or
        // the proof would be spent before recovery refuses the conflict.
        // Reconcile by batch number, whatever the directory spelling (D0 and D8
        // stores keep theirs; L3 has already required canonical names).
        let pending_commit = read_regular_file_v1(path.join("commit.json"))?;
        // Before any receipt: a published copy of the same batch must share the
        // pending copy's directory name (recovery then reuses the published copy
        // when the commits are equal) and its commit.
        for published in published_copies.get(&batch).into_iter().flatten() {
            if published.file_name() != path.file_name() {
                return Err(invalid(
                    "pending and published copies of a batch use different names",
                ));
            }
            if published.join("commit.json").try_exists()?
                && read_regular_file_v1(published.join("commit.json"))? != pending_commit
            {
                return Err(damaged("pending and published commits differ"));
            }
        }
        completed.insert(batch);
        pending_commits.push(commit);
    }
    let saved: RunConfig = read_json(&root.join("run.json"))?;
    if saved.run != config.run || saved.namespace != config.namespace {
        return Err(invalid("run id differs from the interrupted run"));
    }
    let Some(proof) = &config.resume else {
        published_update_indices(root, config.runtime_host.as_deref())?;
        if saved.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch {
            // M4-INTERFACES-v3 section 6 item 5: an unproven relaunch under
            // L3 host-loss recovery fails closed without writing a terminal
            // process_death stop record, leaving proof-backed recovery possible.
            return Err(TrainingDriverError::ResumeAuthorizationRequired);
        }
        record_process_death(config, completed.last().copied(), abandoned)?;
        return check_stop_ledger(root).map(|()| None);
    };
    if saved.host_loss_policy != config.host_loss_policy {
        return Err(invalid("resume changed host_loss_policy"));
    }
    let next = completed.len() as u64;
    if completed.into_iter().ne(0..next) || next > config.update_range[1] {
        return Err(invalid("resume has no contiguous committed batch prefix"));
    }
    if let Some((abandoned_batch, _)) = &abandoned {
        match saved.host_loss_policy {
            HostLossPolicy::AbandonTouchedBatch => {
                return Err(invalid(
                    "host-loss resume cannot replay a batch that was touched",
                ));
            }
            HostLossPolicy::ReplayInterruptedBatch => {
                if multiple_abandoned {
                    return Err(invalid(
                        "host-loss resume found multiple unfinished pending batches",
                    ));
                }
                if *abandoned_batch != next {
                    return Err(invalid(
                        "interrupted uncommitted batch does not match the next batch index",
                    ));
                }
            }
        }
    }
    // Validate the committed prefix before the receipt or marker is written, so a
    // refused resume never consumes its entry (D11.7 item 3: sampled commits pin
    // pilot_path.json).
    published_update_indices(root, config.runtime_host.as_deref())?;
    let sampled = run_samples_pilot_path(root)?;
    for commit in &pending_commits {
        check_sampled_commit(sampled, commit)?;
    }
    // #1161 finding 2: open plans recovery against its destinations, after
    // this check and before the receipt is published or any pending state is
    // deleted (`PlannedStore`).
    // #1161 finding 3 (round 2): the receipts validated above decide whether
    // the entry was used, so a damaged one is damage, never a used entry.
    if receipts
        .iter()
        .any(|receipt| receipt.entry_seq == proof.entry_seq)
    {
        return Err(proof_mismatch("resume entry was already used"));
    }
    let marked = if marker.try_exists()? {
        read_json::<Option<ResumeReceipt>>(&marker)?
    } else {
        None
    };
    // #1161 finding 3: freshness is checked, under the run lock, against the
    // latest durable receipt, not only the marker's. A stop between a receipt's
    // publication and the marker's replacement, or a clean close and a fresh
    // marker after it, never rolls the authorization history back.
    let previous = latest_receipt(receipts, marked);
    proof.verify(config, next, previous).map(Some)
}

/// #1161 finding 1: under L3 a run that holds a stop anywhere (a ledger
/// record, a pending batch whose commit pins stop.json, or a published
/// stop.json) is refused before any recovery, ledger or index write, and both
/// the pending and the published evidence stay as they are. With a resume
/// entry the refusal is D11.6 item 4's. Without one it is the stop ledger's
/// own: no resolution while any committed stop is not yet in the ledger.
fn refuse_l3_stop(config: &RunConfig, stops: &[PathBuf]) -> Result<(), TrainingDriverError> {
    let root = &config.root;
    let mut committed = Vec::new();
    for path in update_directories(&root.join("updates"))? {
        if path.join("stop.json").try_exists()? {
            committed.push(path.join("stop.json"));
        }
    }
    for path in update_directories(&root.join("pending"))? {
        // A name that is not update-NNNN is refused below, as before.
        let Ok(batch) = index_from_update_path(&path) else {
            continue;
        };
        if read_commit(&path, batch, false, config.runtime_host.as_deref())?
            .is_some_and(|commit| commit.files.contains_key("stop.json"))
        {
            committed.push(path.join("stop.json"));
        }
    }
    if stops.is_empty() && committed.is_empty() {
        return Ok(());
    }
    if config.resume.is_some() {
        return Err(invalid(
            "a resume entry cannot reopen a run whose batch holds a stop record",
        ));
    }
    for path in &committed {
        // A torn record (parse error) has no ledger copy; a failed read is an
        // error (refinement 6).
        let ledgered = match read_json::<StopRecord>(path) {
            Ok(record) => ledger_path_for_kind(root, &record)?.is_some(),
            Err(TrainingDriverError::Io(message)) => return Err(TrainingDriverError::Io(message)),
            Err(_) => false,
        };
        if !ledgered {
            return Err(TrainingDriverError::StoppedWithoutResolution);
        }
    }
    check_stop_ledger(root)?;
    Err(TrainingDriverError::StoppedWithoutResolution)
}

/// The entry a receipt name `entry-<20 digits>.json` records.
fn receipt_seq(name: &str) -> Option<u64> {
    name.strip_prefix("entry-")
        .and_then(|name| name.strip_suffix(".json"))
        .filter(|seq| seq.len() == 20 && seq.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|seq| seq.parse().ok())
}

/// #1161 finding 3 (round 2): every durable receipt in `resumes/`, read with
/// the strict reader and checked against its name, before any decision uses
/// them. Only the publisher's staging debris for a receipt name is skipped;
/// any other entry is damage, and so is a receipt that does not parse or
/// names another entry.
///
/// #1161 round 4 item 5: the entries are validated in sorted name order, so
/// the first error is the same whatever order the filesystem lists them in.
pub(super) fn durable_receipts(root: &Path) -> Result<Vec<ResumeReceipt>, TrainingDriverError> {
    let directory = root.join("resumes");
    if !store_directory(&directory)? {
        return Ok(Vec::new());
    }
    let mut names = read_directory_v1(&directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<Result<Vec<_>, _>>()?;
    names.sort();
    let mut receipts = Vec::new();
    for name in names {
        let path = directory.join(&name);
        let name = name.to_string_lossy();
        if published_stage_target(&name)
            .and_then(receipt_seq)
            .is_some()
        {
            continue;
        }
        let seq = receipt_seq(&name)
            .ok_or_else(|| damaged(format!("resumes/ holds an unexpected entry: {name}")))?;
        let receipt: ResumeReceipt = read_json(&path)?;
        if receipt.entry_seq != seq {
            return Err(damaged("a resume receipt names another entry"));
        }
        receipts.push(receipt);
    }
    Ok(receipts)
}

/// #1161 finding 3: the latest durable resume receipt (the one binding the
/// longest manifest prefix), from the validated receipts and the marker's copy.
fn latest_receipt(
    receipts: Vec<ResumeReceipt>,
    marked: Option<ResumeReceipt>,
) -> Option<ResumeReceipt> {
    marked
        .into_iter()
        .chain(receipts)
        .max_by_key(|receipt| (receipt.manifest_len, receipt.entry_seq))
}

fn saved_policy_replays(root: &Path) -> Result<bool, TrainingDriverError> {
    let path = root.join("run.json");
    if !path.try_exists()? {
        return Ok(false);
    }
    Ok(read_json::<RunConfig>(&path)?.host_loss_policy == HostLossPolicy::ReplayInterruptedBatch)
}

/// The file survives a process exit which cannot run the driver's cleanup.
pub(super) struct RunnerMarker {
    path: PathBuf,
    in_batch: bool,
}

impl RunnerMarker {
    pub(super) fn open(
        root: &Path,
        receipt: Option<ResumeReceipt>,
    ) -> Result<Self, TrainingDriverError> {
        let path = root.join(RUNNER_MARKER);
        let resuming = receipt.is_some();
        if let Some(receipt) = &receipt {
            publish_fresh_bytes(
                root,
                &receipt_path(root, receipt.entry_seq),
                &json_bytes(receipt)?,
            )?;
        }
        let bytes = json_bytes(&receipt)?;
        if resuming && path.try_exists()? {
            replace_bytes(root, &path, &bytes)?;
        } else {
            if path.try_exists()? {
                return Err(TrainingDriverError::ResumeAuthorizationRequired);
            }
            publish_bytes(root, &path, &bytes)?;
        }
        // Retain the marker if recovery fails after accepting the resume entry.
        Ok(Self {
            path,
            in_batch: resuming,
        })
    }

    /// A marker that is never written or removed, for a completed builder
    /// opened read-only as a pick phase's predecessor (round 20 finding 1). It
    /// counts as in a batch, so its drop removes nothing.
    pub(super) fn read_only(root: &Path) -> Self {
        Self {
            path: root.join(RUNNER_MARKER),
            in_batch: true,
        }
    }

    /// Round 23 (audit #4): an explicit, fallible close under the run lock.
    /// Outside a batch the marker is removed and its directory synced, and any
    /// failure is returned; afterwards the drop removes nothing.
    pub(super) fn close(&mut self) -> Result<(), TrainingDriverError> {
        if self.in_batch {
            return Ok(());
        }
        match fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        self.in_batch = true;
        // Round 24 finding 1: the qualified directory flush, so the removal is
        // durable on Windows too (the plain sync is Unix-only).
        super::TrainingDriver::sync_directory_durably(
            self.path.parent().expect("runner marker parent"),
        )
    }

    pub(super) fn start_batch(&mut self) {
        self.in_batch = true;
    }

    pub(super) fn finish_batch(&mut self) {
        self.in_batch = false;
    }
}

impl Drop for RunnerMarker {
    fn drop(&mut self) {
        if !self.in_batch && !std::thread::panicking() && fs::remove_file(&self.path).is_ok() {
            let _ = sync_directory(self.path.parent().expect("runner marker parent"));
        }
    }
}
