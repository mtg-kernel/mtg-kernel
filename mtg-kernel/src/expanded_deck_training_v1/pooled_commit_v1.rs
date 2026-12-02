//! Pooled collection (E3, design v5 §7.5): the commit path for one open batch.
//!
//! 1. **Batch open.** The batch's directories (`iterations/<j>/`, `attempt-000000/`,
//!    `collect/`) are created and each new one is synced through its parent, up to the first
//!    durable ancestor, before the first lease.
//! 2. **One lock per slot.** Every submission for a slot, local or remote, of any generation,
//!    takes that slot's lock; the table decides under it (§7.1, §7.3).
//! 3. **Publish.** The first valid identity is published with the ordinary no-replace primitive.
//!    A name that already exists (recovery, P3) is compared with the submission: equal bytes are
//!    adopted with no relink, different bytes are a conflict that fails the batch.
//! 4. **Journal, then complete.** The slot's identity is appended to the external journal and
//!    synced; only then is the slot complete and a remote sender acknowledged.
//! 5. **Seal, then commit.** The batch seals at exact coverage as `collection.json` is published,
//!    and commits as the iteration's `complete.json` is, each with the table locked (§7.3).
//!
//! The batch's ledger collects every ledger entry submitted, as the in-process collector's side
//! channel does, so the run's existing tail publishes it by tolerance (§7.4).

// Remote ingest (M1b) is the production caller of the parts only tests reach today.
#![allow(dead_code)]

use super::pooled_ingest_v1::{
    BatchPhaseV1, IngestDecisionV1, SlotIdentityV1, SlotTableV1, SubmissionKindV1, SubmissionV1,
};
use super::pooled_journal_v1::JournalV1;
use super::*;
use std::sync::{Arc, Mutex, PoisonError};

/// The outcome of one submission: its decision, and the slot's pin when it was published or
/// adopted by this submission.
#[derive(Debug)]
pub(crate) struct CommitOutcomeV1 {
    pub(crate) decision: IngestDecisionV1,
    pub(crate) pin: Option<PinnedFileV1>,
}

pub(crate) struct BatchCommitterV1 {
    batch: u64,
    collect_dir: PathBuf,
    slot_locks: Vec<Mutex<()>>,
    table: Mutex<SlotTableV1>,
    journal: Arc<Mutex<JournalV1>>,
    pins: Mutex<Vec<Option<PinnedFileV1>>>,
    ledger: Mutex<Vec<NonNaturalLedgerEntryV1>>,
}

/// Syncs a directory so a new entry in it survives power loss (Unix; elsewhere a no-op, and the
/// run claims process-crash consistency only).
fn sync_directory_v1(directory: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        fs::File::open(directory)
            .and_then(|handle| handle.sync_all())
            .map_err(|e| format!("{}: {e}", directory.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = directory;
    }
    Ok(())
}

/// Creates `directory` and any missing ancestors, syncing each new directory's parent after its
/// entry is made, so every new level is durable before anything is published under it.
pub(crate) fn create_durable_directories_v1(directory: &Path) -> Result<Vec<PathBuf>, String> {
    let mut missing = Vec::new();
    let mut cursor = directory.to_path_buf();
    while !cursor.exists() {
        missing.push(cursor.clone());
        cursor = cursor
            .parent()
            .ok_or_else(|| format!("{}: no existing ancestor", directory.display()))?
            .to_path_buf();
    }
    missing.reverse();
    for created in &missing {
        fs::create_dir(created).map_err(|e| format!("{}: {e}", created.display()))?;
        sync_directory_v1(created)?;
        sync_directory_v1(created.parent().expect("a created directory has a parent"))?;
    }
    Ok(missing)
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl BatchCommitterV1 {
    /// Opens batch `batch` at `collect_dir` (`iterations/<j>/attempt-000000/collect`): makes its
    /// directories durable, opens the slot table and journals the opening.
    pub(crate) fn open_v1(
        batch: u64,
        collect_dir: &Path,
        slots: usize,
        audit_slot: usize,
        journal: Arc<Mutex<JournalV1>>,
    ) -> Result<Self, String> {
        let created = create_durable_directories_v1(collect_dir)?;
        let mut table = SlotTableV1::new_v1(slots, audit_slot);
        table.open_v1();
        lock(&journal).append_v1(&json!({
            "kind": "batch_open", "batch": batch, "slots": slots, "audit_slot": audit_slot,
            "directories_created": created.len(),
        }))?;
        Ok(Self {
            batch,
            collect_dir: collect_dir.to_path_buf(),
            slot_locks: (0..slots).map(|_| Mutex::new(())).collect(),
            table: Mutex::new(table),
            journal,
            pins: Mutex::new(vec![None; slots]),
            ledger: Mutex::new(Vec::new()),
        })
    }

    pub(crate) fn phase_v1(&self) -> BatchPhaseV1 {
        lock(&self.table).phase_v1()
    }

    /// Runs `body` with the slot table locked (leases, cross-check bookkeeping, seal readiness).
    pub(crate) fn with_table_v1<R>(&self, body: impl FnOnce(&mut SlotTableV1) -> R) -> R {
        body(&mut lock(&self.table))
    }

    /// Submits a slot's sealed record or its FAIL (§7.2-§7.5). `sealed` holds the record's exact
    /// published bytes, and `trajectory`, when given, is the one they were serialized from; it is
    /// offered to parse-ahead after publication, as the in-process worker does.
    pub(crate) fn submit_v1(
        &self,
        submission: &SubmissionV1,
        sealed: Option<&Arc<Vec<u8>>>,
        trajectory: Option<ExpandedTrajectoryV1>,
        entries: Vec<NonNaturalLedgerEntryV1>,
    ) -> Result<CommitOutcomeV1, String> {
        let slot = submission.slot;
        let _slot_lock = lock(&self.slot_locks[slot]);
        if let SubmissionKindV1::Record(identity) = &submission.kind {
            let bytes = sealed.ok_or("a record submission carries its sealed bytes")?;
            if hex(&Sha256::digest(bytes.as_slice())) != identity.payload_sha256 {
                return Err(format!(
                    "slot {slot}: payload digest does not match the submitted bytes"
                ));
            }
        }
        let decision = lock(&self.table).peek_v1(submission);
        match &decision {
            IngestDecisionV1::Publish => {
                let SubmissionKindV1::Record(identity) = &submission.kind else {
                    unreachable!("only records publish")
                };
                let bytes = sealed.expect("checked above");
                let name = format!("episode-{slot:04}.json");
                let pin = match self.publish_or_compare_v1(&name, bytes)? {
                    Some(pin) => pin,
                    None => {
                        lock(&self.table).fail_v1();
                        let reason = format!("slot {slot}: {name} exists with different bytes");
                        self.journal_evidence_v1(
                            submission,
                            "conflict_with_existing_file",
                            &reason,
                        )?;
                        return Ok(CommitOutcomeV1 {
                            decision: IngestDecisionV1::FailBatch { reason },
                            pin: None,
                        });
                    }
                };
                self.journal_identity_v1(submission, identity, &pin)?;
                let recorded = lock(&self.table).judge_v1(submission);
                debug_assert_eq!(
                    recorded,
                    IngestDecisionV1::Publish,
                    "the slot lock held the decision"
                );
                lock(&self.ledger).extend(entries);
                lock(&self.pins)[slot] = Some(pin.clone());
                if let Some(trajectory) = trajectory {
                    trajectory_parse_ahead_v1::offer_serialized_v1(
                        &pin.sha256,
                        Arc::clone(bytes),
                        trajectory,
                    )?;
                }
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: Some(pin),
                })
            }
            IngestDecisionV1::AlreadyCommitted => {
                lock(&self.table).judge_v1(submission);
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: None,
                })
            }
            IngestDecisionV1::FailBatch { reason } => {
                lock(&self.table).judge_v1(submission);
                lock(&self.ledger).extend(entries);
                self.journal_evidence_v1(submission, "batch_failed", reason)?;
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: None,
                })
            }
            IngestDecisionV1::StopBeforeComplete { reason }
            | IngestDecisionV1::HaltCommitted { reason } => {
                lock(&self.table).judge_v1(submission);
                self.journal_evidence_v1(submission, "run_stopped", reason)?;
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: None,
                })
            }
            IngestDecisionV1::EvidenceOnly => {
                self.journal_evidence_v1(submission, "late_after_stop", "")?;
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: None,
                })
            }
            IngestDecisionV1::RefuseNotOpen => Ok(CommitOutcomeV1 {
                decision,
                pin: None,
            }),
        }
    }

    /// Publishes `bytes` as `name`, or adopts an existing file with exactly these bytes. Returns
    /// `None` when a file of that name holds different bytes.
    fn publish_or_compare_v1(
        &self,
        name: &str,
        bytes: &Arc<Vec<u8>>,
    ) -> Result<Option<PinnedFileV1>, String> {
        let path = self.collect_dir.join(name);
        if !path.exists() {
            return publish_json_shared_v1(&self.collect_dir, name, bytes).map(Some);
        }
        let existing = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if existing != **bytes {
            return Ok(None);
        }
        let parent = crate::durable_publication_v1::capture_existing_publication_parent_v1(
            &self.collect_dir,
        )
        .map_err(err)?;
        let expectation =
            crate::durable_publication_v1::DurableFileExpectationV1::from_bytes(bytes)
                .map_err(err)?;
        let receipt = crate::durable_publication_v1::verify_existing_publication_v1(
            &parent,
            name,
            expectation,
        )
        .map_err(err)?;
        Ok(Some(PinnedFileV1 {
            path,
            sha256: hex(&receipt.sha256()),
        }))
    }

    fn journal_identity_v1(
        &self,
        submission: &SubmissionV1,
        identity: &SlotIdentityV1,
        pin: &PinnedFileV1,
    ) -> Result<(), String> {
        lock(&self.journal).append_v1(&json!({
            "kind": "identity", "batch": self.batch, "slot": submission.slot, "generation": submission.generation,
            "source": format!("{:?}", submission.source), "payload_sha256": identity.payload_sha256,
            "behavior_sha256": identity.behavior_sha256, "attempt": identity.attempt,
            "ledger_sha256": identity.ledger_sha256, "path": pin.path,
        }))
    }

    fn journal_evidence_v1(
        &self,
        submission: &SubmissionV1,
        kind: &str,
        reason: &str,
    ) -> Result<(), String> {
        let detail = match &submission.kind {
            SubmissionKindV1::Record(identity) => {
                json!({"record": identity.payload_sha256, "attempt": identity.attempt})
            }
            SubmissionKindV1::Fail {
                ledger_sha256,
                reason,
            } => json!({"fail": reason, "ledger_sha256": ledger_sha256}),
        };
        lock(&self.journal).append_v1(&json!({
            "kind": kind, "batch": self.batch, "slot": submission.slot, "generation": submission.generation,
            "source": format!("{:?}", submission.source), "reason": reason, "submission": detail,
        }))
    }

    /// The ledger entries known for the batch, sorted by (slot, attempt) as the in-process
    /// collector publishes them.
    pub(crate) fn ledger_v1(&self) -> Vec<NonNaturalLedgerEntryV1> {
        let mut entries = lock(&self.ledger).clone();
        entries.sort_by_key(|entry| (entry.slot, entry.attempt));
        entries
    }

    /// Every slot's pin in slot order, once every slot is complete.
    pub(crate) fn pins_in_slot_order_v1(&self) -> Option<Vec<PinnedFileV1>> {
        lock(&self.pins).iter().cloned().collect()
    }

    pub(crate) fn batch_v1(&self) -> u64 {
        self.batch
    }

    /// Seals the batch at exact coverage (§7.3 rule 4): every slot committed and every owed
    /// cross-check matched. `publish` writes `collection.json` with the table locked, so a late
    /// submission is judged against the open batch or against the sealed one, never between.
    pub(crate) fn seal_with_v1<T>(
        &self,
        publish: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut table = lock(&self.table);
        if !table.ready_to_seal_v1() {
            return Err(format!(
                "pooled batch {}: {:?}, not at exact coverage with its cross-checks matched",
                self.batch,
                table.phase_v1()
            ));
        }
        let published = publish()?;
        table.seal_v1();
        lock(&self.journal).append_v1(&json!({"kind": "batch_sealed", "batch": self.batch}))?;
        Ok(published)
    }

    /// The commit gate (§7.3): `publish` writes the iteration's `complete.json` only while the
    /// batch is sealed (no conflict or FAIL has stopped it since), with the table locked, and the
    /// batch commits with it.
    pub(crate) fn commit_with_v1<T>(
        &self,
        publish: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let mut table = lock(&self.table);
        if table.phase_v1() != BatchPhaseV1::Sealed {
            return Err(format!(
                "pooled batch {}: {:?} at the commit gate, so complete.json is not written",
                self.batch,
                table.phase_v1()
            ));
        }
        let published = publish()?;
        table.commit_v1();
        lock(&self.journal).append_v1(&json!({"kind": "batch_committed", "batch": self.batch}))?;
        Ok(published)
    }
}

#[cfg(test)]
mod tests {
    use super::super::pooled_ingest_v1::SubmissionSourceV1;
    use super::super::pooled_journal_v1::read_journal_v1;
    use super::*;

    struct TempDirV1(PathBuf);

    impl Drop for TempDirV1 {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(name: &str) -> TempDirV1 {
        // The publication primitive refuses linked ancestors (macOS's /var is one), so the
        // temporary root is resolved first.
        let base = fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = base.join(format!("pooled-commit-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        TempDirV1(dir)
    }

    fn committer(root: &Path, slots: usize) -> (BatchCommitterV1, PathBuf) {
        let journal_path = root.join("journal.jsonl");
        let journal = Arc::new(Mutex::new(
            JournalV1::create_v1(&journal_path, json!({"test": true})).unwrap(),
        ));
        let collect = root.join("run/iterations/000003/attempt-000000/collect");
        (
            BatchCommitterV1::open_v1(3, &collect, slots, slots - 1, journal).unwrap(),
            journal_path,
        )
    }

    fn record(
        slot: usize,
        bytes: &[u8],
        source: SubmissionSourceV1,
    ) -> (SubmissionV1, Arc<Vec<u8>>) {
        let identity = SlotIdentityV1 {
            behavior_sha256: "beta".into(),
            payload_sha256: hex(&Sha256::digest(bytes)),
            attempt: 0,
            ledger_sha256: "empty".into(),
        };
        (
            SubmissionV1 {
                slot,
                generation: 0,
                source,
                kind: SubmissionKindV1::Record(identity),
            },
            Arc::new(bytes.to_vec()),
        )
    }

    fn remote() -> SubmissionSourceV1 {
        SubmissionSourceV1::Remote {
            host: "peer".into(),
        }
    }

    #[test]
    fn batch_open_creates_every_level_durably_and_journals_it() {
        let root = temp("open");
        let (committer, journal) = committer(&root.0, 2);
        assert!(root
            .0
            .join("run/iterations/000003/attempt-000000/collect")
            .is_dir());
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Open);
        let (records, torn) = read_journal_v1(&journal).unwrap();
        assert!(!torn);
        assert_eq!(records[1]["kind"], "batch_open");
        assert_eq!(
            records[1]["directories_created"], 5,
            "run, iterations, 000003, attempt-000000, collect"
        );
    }

    #[test]
    fn a_record_is_published_journaled_then_completed_and_an_identical_resend_writes_nothing() {
        let root = temp("publish");
        let (committer, journal) = committer(&root.0, 2);
        let (submission, bytes) = record(0, b"{\"slot\":0}", remote());
        let outcome = committer
            .submit_v1(&submission, Some(&bytes), None, Vec::new())
            .unwrap();
        assert_eq!(outcome.decision, IngestDecisionV1::Publish);
        let path = root
            .0
            .join("run/iterations/000003/attempt-000000/collect/episode-0000.json");
        assert_eq!(fs::read(&path).unwrap(), b"{\"slot\":0}");
        assert_eq!(outcome.pin.unwrap().sha256, submission_payload(&submission));
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        let again = committer
            .submit_v1(&submission, Some(&bytes), None, Vec::new())
            .unwrap();
        assert_eq!(again.decision, IngestDecisionV1::AlreadyCommitted);
        assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), modified);
        let (records, _) = read_journal_v1(&journal).unwrap();
        let identities: Vec<_> = records.iter().filter(|r| r["kind"] == "identity").collect();
        assert_eq!(
            identities.len(),
            1,
            "one identity record, written before completion"
        );
        assert_eq!(identities[0]["slot"], 0);
    }

    fn submission_payload(submission: &SubmissionV1) -> String {
        match &submission.kind {
            SubmissionKindV1::Record(identity) => identity.payload_sha256.clone(),
            SubmissionKindV1::Fail { .. } => unreachable!(),
        }
    }

    #[test]
    fn a_conflicting_record_fails_the_open_batch_and_leaves_the_first_file_alone() {
        let root = temp("conflict");
        let (committer, journal) = committer(&root.0, 2);
        let (first, first_bytes) = record(1, b"{\"a\":1}", SubmissionSourceV1::Local { worker: 0 });
        committer
            .submit_v1(&first, Some(&first_bytes), None, Vec::new())
            .unwrap();
        let (second, second_bytes) = record(1, b"{\"a\":2}", remote());
        let outcome = committer
            .submit_v1(&second, Some(&second_bytes), None, Vec::new())
            .unwrap();
        assert!(matches!(
            outcome.decision,
            IngestDecisionV1::FailBatch { .. }
        ));
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Failed);
        let path = root
            .0
            .join("run/iterations/000003/attempt-000000/collect/episode-0001.json");
        assert_eq!(fs::read(path).unwrap(), b"{\"a\":1}");
        let (records, _) = read_journal_v1(&journal).unwrap();
        assert!(records
            .iter()
            .any(|r| r["kind"] == "batch_failed" && r["slot"] == 1));
    }

    #[test]
    fn an_existing_file_is_adopted_when_equal_and_is_a_conflict_when_different() {
        let root = temp("existing");
        let (committer, _) = committer(&root.0, 3);
        let collect = root.0.join("run/iterations/000003/attempt-000000/collect");
        fs::write(collect.join("episode-0000.json"), b"{\"same\":true}").unwrap();
        let (equal, equal_bytes) = record(
            0,
            b"{\"same\":true}",
            SubmissionSourceV1::Local { worker: 1 },
        );
        let outcome = committer
            .submit_v1(&equal, Some(&equal_bytes), None, Vec::new())
            .unwrap();
        assert_eq!(
            outcome.decision,
            IngestDecisionV1::Publish,
            "adopted with no relink"
        );
        fs::write(collect.join("episode-0001.json"), b"{\"other\":true}").unwrap();
        let (different, different_bytes) = record(
            1,
            b"{\"mine\":true}",
            SubmissionSourceV1::Local { worker: 1 },
        );
        let outcome = committer
            .submit_v1(&different, Some(&different_bytes), None, Vec::new())
            .unwrap();
        assert!(matches!(
            outcome.decision,
            IngestDecisionV1::FailBatch { .. }
        ));
        assert_eq!(
            fs::read(collect.join("episode-0001.json")).unwrap(),
            b"{\"other\":true}"
        );
    }

    #[test]
    fn a_record_whose_bytes_do_not_match_its_digest_is_refused_before_ingest() {
        let root = temp("digest");
        let (committer, _) = committer(&root.0, 2);
        let (submission, _) = record(0, b"{\"x\":1}", remote());
        let wrong = Arc::new(b"{\"x\":2}".to_vec());
        assert!(committer
            .submit_v1(&submission, Some(&wrong), None, Vec::new())
            .is_err());
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Open);
    }

    #[test]
    fn every_slot_complete_gives_pins_in_slot_order() {
        let root = temp("pins");
        let (committer, _) = committer(&root.0, 2);
        for slot in [1usize, 0] {
            let (submission, bytes) =
                record(slot, format!("{{\"slot\":{slot}}}").as_bytes(), remote());
            committer
                .submit_v1(&submission, Some(&bytes), None, Vec::new())
                .unwrap();
        }
        let pins = committer.pins_in_slot_order_v1().unwrap();
        assert!(
            pins[0].path.ends_with("episode-0000.json")
                && pins[1].path.ends_with("episode-0001.json")
        );
        assert!(committer.ledger_v1().is_empty());
    }

    #[test]
    fn the_batch_seals_at_exact_coverage_and_commits_only_through_the_gate() {
        let root = temp("seal");
        let (committer, journal) = committer(&root.0, 2);
        let collect = root.0.join("run/iterations/000003/attempt-000000/collect");
        let receipt = |name: &str| {
            let path = collect.join(name);
            move || fs::write(&path, b"{}").map_err(err)
        };
        let local = SubmissionSourceV1::Local { worker: 0 };
        let (zero, zero_bytes) = record(0, b"{\"slot\":0}", local.clone());
        committer
            .submit_v1(&zero, Some(&zero_bytes), None, Vec::new())
            .unwrap();
        assert!(
            committer.seal_with_v1(receipt("collection.json")).is_err(),
            "slot 1 is missing"
        );
        let (one, one_bytes) = record(1, b"{\"slot\":1}", local);
        committer
            .submit_v1(&one, Some(&one_bytes), None, Vec::new())
            .unwrap();
        assert!(
            committer.seal_with_v1(receipt("collection.json")).is_err(),
            "the audit slot's cross-check is owed"
        );
        assert!(!collect.join("collection.json").exists());
        assert!(
            committer.commit_with_v1(receipt("complete.json")).is_err(),
            "an open batch does not commit"
        );
        let (replay, replay_bytes) = record(
            1,
            b"{\"slot\":1}",
            SubmissionSourceV1::CrossCheck { worker: 1 },
        );
        let outcome = committer
            .submit_v1(&replay, Some(&replay_bytes), None, Vec::new())
            .unwrap();
        assert_eq!(outcome.decision, IngestDecisionV1::AlreadyCommitted);
        committer.seal_with_v1(receipt("collection.json")).unwrap();
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Sealed);
        assert!(!collect.join("complete.json").exists());
        committer.commit_with_v1(receipt("complete.json")).unwrap();
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Committed);
        assert!(collect.join("collection.json").exists() && collect.join("complete.json").exists());
        let (records, torn) = read_journal_v1(&journal).unwrap();
        assert!(!torn);
        let phases: Vec<&str> = records
            .iter()
            .filter_map(|r| r["kind"].as_str())
            .filter(|kind| kind.starts_with("batch_"))
            .collect();
        assert_eq!(phases, ["batch_open", "batch_sealed", "batch_committed"]);
    }

    #[test]
    fn a_conflict_after_the_seal_stops_the_run_before_complete() {
        let root = temp("sealed-conflict");
        let (committer, _) = committer(&root.0, 1);
        let (zero, zero_bytes) =
            record(0, b"{\"slot\":0}", SubmissionSourceV1::Local { worker: 0 });
        committer
            .submit_v1(&zero, Some(&zero_bytes), None, Vec::new())
            .unwrap();
        let (replay, replay_bytes) = record(
            0,
            b"{\"slot\":0}",
            SubmissionSourceV1::CrossCheck { worker: 0 },
        );
        committer
            .submit_v1(&replay, Some(&replay_bytes), None, Vec::new())
            .unwrap();
        committer.seal_with_v1(|| Ok(())).unwrap();
        let (late, late_bytes) = record(0, b"{\"slot\":\"other\"}", remote());
        let outcome = committer
            .submit_v1(&late, Some(&late_bytes), None, Vec::new())
            .unwrap();
        assert!(matches!(
            outcome.decision,
            IngestDecisionV1::StopBeforeComplete { .. }
        ));
        let mut written = false;
        assert!(committer
            .commit_with_v1(|| {
                written = true;
                Ok(())
            })
            .is_err());
        assert!(!written, "no complete.json for a stopped batch");
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Stopped);
    }
}
