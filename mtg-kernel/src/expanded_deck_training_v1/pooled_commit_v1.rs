//! Pooled collection (E3, design v5 §7.5; M1b design revision 2 §4): the commit path for one
//! batch.
//!
//! 1. **Batch open.** The batch's directories (`iterations/<j>/`, `attempt-000000/`,
//!    `collect/`) are created and each new one is synced through its parent, up to the first
//!    durable ancestor, before the first lease.
//! 2. **One lock per slot.** Every submission for a slot, local or remote, of any generation,
//!    takes that slot's lock; the table decides under it (§7.1, §7.3).
//! 3. **The stop lock** (revision 2 §4.6). A publication holds it shared from peek to judgment
//!    and rechecks the phase before writing; every change to a failed or stopped phase holds it
//!    exclusively. A stop therefore waits for publications in flight and is followed by none,
//!    and the decision returned is the one recorded.
//! 4. **Publish.** The first valid identity is published with the ordinary no-replace primitive.
//!    A name that already exists (recovery, P3) is compared with the submission: equal bytes are
//!    adopted with no relink, different bytes are a conflict that fails the batch.
//! 5. **Journal, then complete.** The slot's identity, with its ledger entries, is appended to
//!    the external journal and synced; only then is the slot complete and a sender acknowledged.
//! 6. **Seal, then commit.** The batch seals at exact coverage as `collection.json` is published.
//!    It commits as the iteration's `complete.json` is published, through the commit gate, which
//!    first waits for every frame registered with it to be judged (amendment A1 to §7.3).
//! 7. **The run stop.** Every stop decision sets the run-wide stop; after it nothing is
//!    published or committed in this learner epoch.

// Remote ingest (M1b) is the production caller of the parts only tests reach today.
#![allow(dead_code)]

use super::pooled_ingest_v1::{
    BatchPhaseV1, IngestDecisionV1, SlotIdentityV1, SlotTableV1, SubmissionKindV1, SubmissionV1,
};
use super::pooled_journal_v1::JournalV1;
use super::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::time::{Duration, Instant};

/// The outcome of one submission: its decision, and the slot's pin when it was published or
/// adopted by this submission.
#[derive(Debug)]
pub(crate) struct CommitOutcomeV1 {
    pub(crate) decision: IngestDecisionV1,
    pub(crate) pin: Option<PinnedFileV1>,
}

/// The run-wide stop and its lock (design v5 §7.3 rule 2; amendment A1; M1b revision 3 §4.1).
/// Every store publication, gate closure and outbound frame holds it shared and checks it first;
/// setting it takes it exclusively. Once set, across all batches, nothing is published, no gate
/// closes and no ACK, VERSION, LEASE, GRANT or GAP leaves. A holder of the shared lock never
/// sets the stop, so the lock is never taken twice by one thread.
#[derive(Default)]
pub(crate) struct RunStopV1 {
    lock: RwLock<Option<String>>,
}

impl RunStopV1 {
    /// The stop held shared for one action; `None` inside means the run has not stopped.
    pub(crate) fn shared_v1(&self) -> std::sync::RwLockReadGuard<'_, Option<String>> {
        self.lock.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// The stop held exclusively, for a transition that publishes and then sets it (revision 4
    /// §4.8).
    pub(crate) fn exclusive_v1(&self) -> std::sync::RwLockWriteGuard<'_, Option<String>> {
        self.lock.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sets the stop, after every shared holder has finished; the first reason stands.
    pub(crate) fn stop_v1(&self, reason: &str) {
        self.lock
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert_with(|| reason.to_string());
    }

    pub(crate) fn reason_v1(&self) -> Option<String> {
        self.shared_v1().clone()
    }

    pub(crate) fn stopped_v1(&self) -> bool {
        self.shared_v1().is_some()
    }
}

/// The commit gate's registrations (amendment A1): frames received for the batch and not yet
/// judged. The gate is open, closing or closed (revision 7 §4.2).
#[derive(Default)]
struct GateStateV1 {
    registered: usize,
    /// New registrations wait while the gate closes, so the drain cannot be starved.
    closing: bool,
    closed: bool,
}

#[derive(Default)]
struct CommitGateV1 {
    state: Mutex<GateStateV1>,
    changed: Condvar,
}

/// Ends the gate's closing state however the commit ends, so paused admissions resume.
struct ClosingV1<'a>(&'a CommitGateV1);

impl Drop for ClosingV1<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).closing = false;
        self.0.changed.notify_all();
    }
}

/// One received frame's registration with its batch's commit gate; dropping it, once the frame
/// is judged, ends the registration.
pub(crate) struct GateTicketV1 {
    gate: Arc<CommitGateV1>,
}

impl Drop for GateTicketV1 {
    fn drop(&mut self) {
        let mut state = lock(&self.gate.state);
        state.registered = state.registered.saturating_sub(1);
        self.gate.changed.notify_all();
    }
}

/// A committed slot's identity in compact form, retained for the learner epoch (revision 2
/// §4.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompactIdentityV1 {
    pub(crate) payload_sha256: String,
    pub(crate) ledger_sha256: String,
    pub(crate) attempt: u32,
}

/// A committed batch as the learner retains it: its behavior and each slot's compact identity.
#[derive(Clone, Debug)]
pub(crate) struct RetainedBatchV1 {
    pub(crate) behavior_sha256: String,
    pub(crate) slots: Vec<Option<CompactIdentityV1>>,
}

impl RetainedBatchV1 {
    /// The committed case of the ingest rule (§7.3 rule 2): identical is a no-op; a different
    /// identity or a FAIL halts the run.
    pub(crate) fn judge_v1(&self, submission: &SubmissionV1) -> IngestDecisionV1 {
        let slot = submission.slot;
        match (
            &submission.kind,
            self.slots.get(slot).and_then(Option::as_ref),
        ) {
            (SubmissionKindV1::Record(identity), Some(committed))
                if identity.behavior_sha256 == self.behavior_sha256
                    && identity.payload_sha256 == committed.payload_sha256
                    && identity.ledger_sha256 == committed.ledger_sha256
                    && identity.attempt == committed.attempt =>
            {
                IngestDecisionV1::AlreadyCommitted
            }
            (SubmissionKindV1::Record(identity), _) => IngestDecisionV1::HaltCommitted {
                reason: format!(
                    "slot {slot}: a record {} for a committed batch differs from its identity",
                    identity.payload_sha256
                ),
            },
            (SubmissionKindV1::Fail { reason, .. }, _) => IngestDecisionV1::HaltCommitted {
                reason: format!("slot {slot}: FAIL for a committed batch: {reason}"),
            },
        }
    }
}

pub(crate) struct BatchCommitterV1 {
    batch: u64,
    collect_dir: PathBuf,
    slot_locks: Vec<Mutex<()>>,
    stop_lock: RwLock<()>,
    table: Mutex<SlotTableV1>,
    journal: Arc<Mutex<JournalV1>>,
    run_stop: Arc<RunStopV1>,
    gate: Arc<CommitGateV1>,
    pins: Mutex<Vec<Option<PinnedFileV1>>>,
    /// Each committed slot's ledger entries, from its committed submission (revision 3 §4.8).
    committed_entries: Mutex<Vec<Option<Vec<NonNaturalLedgerEntryV1>>>>,
    /// Every entry known for the batch: completed local plays, and every submission judged
    /// before the batch failed (committed, FAIL or conflicting). A failed batch's ledger.
    known_entries: Mutex<Vec<NonNaturalLedgerEntryV1>>,
    /// The batch's tolerance (`max_non_natural_episode_fraction`): above zero it has a ledger.
    tolerance: f32,
    /// Set once either transition has attempted the ledger path, whatever the result: it is
    /// attempted at most once per batch (revision 6 §4.8).
    ledger_attempted: std::sync::atomic::AtomicBool,
    #[cfg(test)]
    fail_journal_for_test: Mutex<BTreeSet<usize>>,
    /// The ledger-visibility hook: the ledger's publication reports an error after its file is
    /// visible, as a failed directory sync or readback would.
    #[cfg(test)]
    fail_ledger_after_link_for_test: std::sync::atomic::AtomicBool,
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

/// The stop lock held for one decision: shared to publish or acknowledge, exclusive to stop.
enum StopGuardV1<'a> {
    Shared(std::sync::RwLockReadGuard<'a, ()>),
    Exclusive(std::sync::RwLockWriteGuard<'a, ()>),
}

fn is_stop_v1(decision: &IngestDecisionV1) -> bool {
    matches!(
        decision,
        IngestDecisionV1::FailBatch { .. }
            | IngestDecisionV1::StopBeforeComplete { .. }
            | IngestDecisionV1::HaltCommitted { .. }
    )
}

/// A failure's reason with its ledger publication's error, when there was one.
fn with_ledger_error_v1(reason: &str, ledger_error: Option<String>) -> String {
    match ledger_error {
        Some(error) => format!("{reason}; the ledger's publication failed: {error}"),
        None => reason.to_string(),
    }
}

fn stop_reason_v1(decision: &IngestDecisionV1) -> Option<&str> {
    match decision {
        IngestDecisionV1::FailBatch { reason }
        | IngestDecisionV1::StopBeforeComplete { reason }
        | IngestDecisionV1::HaltCommitted { reason } => Some(reason),
        _ => None,
    }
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
        run_stop: Arc<RunStopV1>,
        tolerance: f32,
    ) -> Result<Self, String> {
        if let Some(reason) = run_stop.reason_v1() {
            return Err(format!("the run stopped: {reason}"));
        }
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
            stop_lock: RwLock::new(()),
            table: Mutex::new(table),
            journal,
            run_stop,
            gate: Arc::default(),
            pins: Mutex::new(vec![None; slots]),
            committed_entries: Mutex::new(vec![None; slots]),
            known_entries: Mutex::new(Vec::new()),
            tolerance,
            ledger_attempted: std::sync::atomic::AtomicBool::new(false),
            #[cfg(test)]
            fail_journal_for_test: Mutex::new(BTreeSet::new()),
            #[cfg(test)]
            fail_ledger_after_link_for_test: std::sync::atomic::AtomicBool::new(false),
        })
    }

    pub(crate) fn phase_v1(&self) -> BatchPhaseV1 {
        lock(&self.table).phase_v1()
    }

    pub(crate) fn run_stop_v1(&self) -> &Arc<RunStopV1> {
        &self.run_stop
    }

    /// Runs `body` with the slot table locked (leases, cross-check bookkeeping, seal readiness).
    pub(crate) fn with_table_v1<R>(&self, body: impl FnOnce(&mut SlotTableV1) -> R) -> R {
        body(&mut lock(&self.table))
    }

    /// Registers a received frame with the commit gate (amendment A1). While the gate is closing
    /// this waits, holding nothing else, until the close has ended either way (revision 7 §4.2).
    /// The registration ends when the ticket is dropped, after the frame's judgment.
    pub(crate) fn register_v1(&self) -> GateTicketV1 {
        let mut state = lock(&self.gate.state);
        while state.closing {
            state = self
                .gate
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.registered += 1;
        GateTicketV1 {
            gate: Arc::clone(&self.gate),
        }
    }

    /// Registration as one operation with the frame's admission (M1b design revision 9 §4.3
    /// steps 6 and 7). It waits while the gate closes, and is cancelled once `open` turns false.
    /// Then, under the gate's lock, `admit` takes the session's lock and admits the frame only
    /// if its session is open at that instant; the frame registers only if it is admitted.
    pub(crate) fn register_with_v1(
        &self,
        open: &dyn Fn() -> bool,
        admit: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<GateTicketV1, String> {
        let mut state = lock(&self.gate.state);
        while state.closing {
            if !open() {
                return Err("the session closed while the gate was closing".into());
            }
            state = self
                .gate
                .changed
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        admit()?;
        state.registered += 1;
        Ok(GateTicketV1 {
            gate: Arc::clone(&self.gate),
        })
    }

    /// The P3 hook: the next identity append for `slot` fails.
    #[cfg(test)]
    pub(crate) fn fail_journal_for_test_v1(&self, slot: usize) {
        lock(&self.fail_journal_for_test).insert(slot);
    }

    /// The ledger-visibility hook (revision 6 §6).
    #[cfg(test)]
    pub(crate) fn fail_ledger_after_link_for_test_v1(&self) {
        self.fail_ledger_after_link_for_test
            .store(true, std::sync::atomic::Ordering::Release);
    }

    /// Submits a slot's sealed record or its FAIL (§7.2-§7.5). `sealed` holds the record's exact
    /// published bytes, and `trajectory`, when given, is the one they were serialized from; it is
    /// offered to parse-ahead after publication, as the in-process worker does. `entries` are the
    /// slot's ledger entries. A record for a durable slot may come without its bytes: its
    /// streamed digest was checked, and its identity decides (revision 6 §4.3). An error is
    /// local (the journal, a publication, the disk): the slot is not complete and its sender is
    /// not blamed (revision 2 §4.7).
    pub(crate) fn submit_v1(
        &self,
        submission: &SubmissionV1,
        sealed: Option<&Arc<Vec<u8>>>,
        trajectory: Option<ExpandedTrajectoryV1>,
        entries: Vec<NonNaturalLedgerEntryV1>,
    ) -> Result<CommitOutcomeV1, String> {
        let slot = submission.slot;
        ensure(
            slot < self.slot_locks.len(),
            "a submission outside the batch",
        )?;
        let _slot_lock = lock(&self.slot_locks[slot]);
        if let SubmissionKindV1::Record(identity) = &submission.kind {
            match sealed {
                Some(bytes) => {
                    if hex(&Sha256::digest(bytes.as_slice())) != identity.payload_sha256 {
                        return Err(format!(
                            "slot {slot}: payload digest does not match the submitted bytes"
                        ));
                    }
                }
                // A committed slot stays committed, so this holds through the judgment.
                None => ensure(
                    lock(&self.table).committed_identity_v1(slot).is_some(),
                    "a record submission carries its sealed bytes unless its slot is durable",
                )?,
            }
        }
        let mut exclusive = false;
        loop {
            let guard = if exclusive {
                StopGuardV1::Exclusive(
                    self.stop_lock
                        .write()
                        .unwrap_or_else(PoisonError::into_inner),
                )
            } else {
                StopGuardV1::Shared(
                    self.stop_lock
                        .read()
                        .unwrap_or_else(PoisonError::into_inner),
                )
            };
            let decision = if self.run_stop.stopped_v1() {
                IngestDecisionV1::EvidenceOnly
            } else {
                lock(&self.table).peek_v1(submission)
            };
            if is_stop_v1(&decision) && !exclusive {
                drop(guard);
                exclusive = true;
                continue;
            }
            return self.apply_v1(submission, decision, sealed, trajectory, entries, guard);
        }
    }

    fn apply_v1(
        &self,
        submission: &SubmissionV1,
        decision: IngestDecisionV1,
        sealed: Option<&Arc<Vec<u8>>>,
        trajectory: Option<ExpandedTrajectoryV1>,
        entries: Vec<NonNaturalLedgerEntryV1>,
        guard: StopGuardV1<'_>,
    ) -> Result<CommitOutcomeV1, String> {
        let slot = submission.slot;
        match &decision {
            IngestDecisionV1::Publish => {
                let SubmissionKindV1::Record(identity) = &submission.kind else {
                    unreachable!("only records publish")
                };
                let bytes = sealed.ok_or("a record that would publish carries its bytes")?;
                let name = format!("episode-{slot:04}.json");
                // The run stop held shared across the publication (revision 3 §4.1).
                let run = self.run_stop.shared_v1();
                if run.is_some() {
                    drop(run);
                    self.journal_evidence_v1(submission, "late_after_stop", "")?;
                    return Ok(CommitOutcomeV1 {
                        decision: IngestDecisionV1::EvidenceOnly,
                        pin: None,
                    });
                }
                let Some(pin) = self.publish_or_compare_v1(&name, bytes)? else {
                    // A file of this name with other bytes: a conflict, which fails the batch.
                    drop(run);
                    drop(guard);
                    let _exclusive = self
                        .stop_lock
                        .write()
                        .unwrap_or_else(PoisonError::into_inner);
                    let reason = format!("slot {slot}: {name} exists with different bytes");
                    lock(&self.known_entries).extend(entries);
                    let ledger_error = {
                        let mut run = self.run_stop.exclusive_v1();
                        let mut table = lock(&self.table);
                        self.fail_transition_v1(&mut run, &mut table, &reason)
                    };
                    self.journal_evidence_v1(
                        submission,
                        "conflict_with_existing_file",
                        &with_ledger_error_v1(&reason, ledger_error),
                    )?;
                    return Ok(CommitOutcomeV1 {
                        decision: IngestDecisionV1::FailBatch { reason },
                        pin: None,
                    });
                };
                self.journal_identity_v1(submission, identity, &pin, &entries)?;
                let recorded = lock(&self.table).judge_v1(submission);
                debug_assert_eq!(
                    recorded,
                    IngestDecisionV1::Publish,
                    "the slot lock and the stop lock held the decision"
                );
                lock(&self.known_entries).extend(entries.iter().cloned());
                lock(&self.committed_entries)[slot] = Some(entries);
                lock(&self.pins)[slot] = Some(pin.clone());
                drop(run);
                drop(guard);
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
                // The failure transition (revision 4 §4.8): this submission's entries are the
                // last the frozen ledger takes.
                let evidence_entries = entries.clone();
                lock(&self.known_entries).extend(entries);
                let ledger_error = {
                    let mut run = self.run_stop.exclusive_v1();
                    let mut table = lock(&self.table);
                    table.judge_v1(submission);
                    self.fail_transition_v1(&mut run, &mut table, reason)
                };
                self.journal_evidence_with_entries_v1(
                    submission,
                    "batch_failed",
                    &with_ledger_error_v1(reason, ledger_error),
                    &evidence_entries,
                )?;
                Ok(CommitOutcomeV1 {
                    decision,
                    pin: None,
                })
            }
            IngestDecisionV1::StopBeforeComplete { reason }
            | IngestDecisionV1::HaltCommitted { reason } => {
                lock(&self.table).judge_v1(submission);
                self.run_stop.stop_v1(reason);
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

    /// The identity receipt (§7.5 item 4), with the slot's ledger entries in full.
    fn journal_identity_v1(
        &self,
        submission: &SubmissionV1,
        identity: &SlotIdentityV1,
        pin: &PinnedFileV1,
        entries: &[NonNaturalLedgerEntryV1],
    ) -> Result<(), String> {
        #[cfg(test)]
        if lock(&self.fail_journal_for_test).remove(&submission.slot) {
            return Err(format!(
                "slot {}: the journal append failed (test hook)",
                submission.slot
            ));
        }
        lock(&self.journal).append_v1(&json!({
            "kind": "identity", "batch": self.batch, "slot": submission.slot,
            "generation": submission.generation, "source": format!("{:?}", submission.source),
            "payload_sha256": identity.payload_sha256, "behavior_sha256": identity.behavior_sha256,
            "attempt": identity.attempt, "ledger_sha256": identity.ledger_sha256,
            "ledger": entries, "path": pin.path,
        }))
    }

    fn journal_evidence_v1(
        &self,
        submission: &SubmissionV1,
        kind: &str,
        reason: &str,
    ) -> Result<(), String> {
        self.journal_evidence_with_entries_v1(submission, kind, reason, &[])
    }

    /// Evidence of a submission, with its ledger entries (a conflicting submission's are kept).
    fn journal_evidence_with_entries_v1(
        &self,
        submission: &SubmissionV1,
        kind: &str,
        reason: &str,
        entries: &[NonNaturalLedgerEntryV1],
    ) -> Result<(), String> {
        let detail = match &submission.kind {
            SubmissionKindV1::Record(identity) => {
                json!({"record": identity.payload_sha256, "attempt": identity.attempt,
                    "ledger_sha256": identity.ledger_sha256,
                    "behavior_sha256": identity.behavior_sha256})
            }
            SubmissionKindV1::Fail {
                ledger_sha256,
                reason,
            } => json!({"fail": reason, "ledger_sha256": ledger_sha256}),
        };
        let committed = lock(&self.table).committed_identity_v1(submission.slot);
        lock(&self.journal).append_v1(&json!({
            "kind": kind, "batch": self.batch, "slot": submission.slot,
            "generation": submission.generation, "source": format!("{:?}", submission.source),
            "reason": reason, "submission": detail, "ledger": entries,
            "committed": committed.map(|identity| json!({"record": identity.payload_sha256,
                "attempt": identity.attempt, "ledger_sha256": identity.ledger_sha256})),
        }))
    }

    /// Appends a record to the run's journal, as evidence (a diagnostic replay, a halt).
    pub(crate) fn journal_v1(&self, record: &Value) -> Result<(), String> {
        lock(&self.journal).append_v1(record)
    }

    /// Notes a completed local play's entries, whether or not its submission commits: in-process,
    /// every played attempt is known to the ledger (§7.4).
    pub(crate) fn note_local_play_v1(&self, entries: &[NonNaturalLedgerEntryV1]) {
        lock(&self.known_entries).extend(entries.iter().cloned());
    }

    /// An admitted batch's ledger: each committed slot's committed entries, so a slot played by
    /// two generations counts once and the ledger equals the in-process one. Sorted.
    fn winner_ledger_v1(&self) -> Vec<NonNaturalLedgerEntryV1> {
        let mut ledger: Vec<NonNaturalLedgerEntryV1> = lock(&self.committed_entries)
            .iter()
            .flatten()
            .flatten()
            .cloned()
            .collect();
        ledger.sort_by_key(|entry| (entry.slot, entry.attempt));
        ledger
    }

    /// A failed batch's frozen ledger: every distinct entry known now. Sorted.
    fn frozen_ledger_v1(&self) -> Vec<NonNaturalLedgerEntryV1> {
        let mut seen = BTreeSet::new();
        let mut ledger: Vec<NonNaturalLedgerEntryV1> = lock(&self.known_entries)
            .iter()
            .filter(|entry| seen.insert(serde_json::to_vec(entry).unwrap_or_default()))
            .cloned()
            .collect();
        ledger.sort_by_key(|entry| (entry.slot, entry.attempt));
        ledger
    }

    /// Attempts the batch's `non-natural.json` at positive tolerance. The path is attempted at
    /// most once per batch, whatever the result (revision 6 §4.8): an error may come after the
    /// file is visible, so no later transition writes it again.
    fn publish_ledger_v1(
        &self,
        entries: Vec<NonNaturalLedgerEntryV1>,
    ) -> Result<Option<PinnedFileV1>, String> {
        if self.tolerance <= 0.0
            || self
                .ledger_attempted
                .swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            return Ok(None);
        }
        let document = NonNaturalLedgerV1 {
            schema: NON_NATURAL_LEDGER_SCHEMA_V1.into(),
            entries,
        };
        let pin = publish_json(&self.collect_dir, "non-natural.json", &document)?;
        #[cfg(test)]
        if self
            .fail_ledger_after_link_for_test
            .load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(
                "non-natural.json: the directory sync failed after the link (test hook)".into(),
            );
        }
        Ok(Some(pin))
    }

    /// The ledger path's observed state, for a failure receipt: the digest of the file there,
    /// or its absence (revision 6 §4.8).
    fn observed_ledger_v1(&self) -> Value {
        let path = self.collect_dir.join("non-natural.json");
        match fs::read(&path) {
            Ok(bytes) => json!({"path": path, "sha256": hex(&Sha256::digest(&bytes))}),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                json!({"path": path, "absent": true})
            }
            Err(error) => json!({"path": path, "unreadable": error.to_string()}),
        }
    }

    /// The failure transition (revision 6 §4.8), with the run stop and the table held: unless
    /// the run has already stopped, the open batch fails, its ledger is frozen and its
    /// publication attempted at positive tolerance (unless the path was attempted), and the run
    /// stop is set whatever that publication's result. Returns the publication's error, for the
    /// failure's receipt.
    fn fail_transition_v1(
        &self,
        run: &mut std::sync::RwLockWriteGuard<'_, Option<String>>,
        table: &mut std::sync::MutexGuard<'_, SlotTableV1>,
        reason: &str,
    ) -> Option<String> {
        if run.is_some() {
            return None;
        }
        table.fail_v1();
        let published = self.publish_ledger_v1(self.frozen_ledger_v1());
        **run = Some(reason.to_string());
        published.err()
    }

    /// Fails the open batch through the failure transition, for an error the commit path did not
    /// decide (a local worker's). Holds the batch's lock exclusively.
    pub(crate) fn fail_with_v1(&self, reason: &str) -> Result<(), String> {
        let _exclusive = self
            .stop_lock
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let mut run = self.run_stop.exclusive_v1();
        let mut table = lock(&self.table);
        let ledger_error = self.fail_transition_v1(&mut run, &mut table, reason);
        drop(table);
        drop(run);
        self.journal_v1(&json!({"kind": "batch_failed_locally", "batch": self.batch,
            "reason": reason, "ledger_error": ledger_error, "ledger": self.observed_ledger_v1()}))
    }

    /// Every slot's pin in slot order, once every slot is complete.
    pub(crate) fn pins_in_slot_order_v1(&self) -> Option<Vec<PinnedFileV1>> {
        lock(&self.pins).iter().cloned().collect()
    }

    pub(crate) fn batch_v1(&self) -> u64 {
        self.batch
    }

    /// The seal transition (§7.3 rule 4; revision 6 §4.8), holding the batch's lock and the run
    /// stop exclusively throughout: the batch must be open at exact coverage with its
    /// cross-checks matched; at positive tolerance the winner-only ledger is published and the
    /// fraction cap checked; then `publish` writes `collection.json`, given the ledger's pin, and
    /// the batch seals. A cap exceeded, or an error in either publication before or after its
    /// file is visible, is the terminal failure transition under the same locks: the ledger path
    /// is not written again, and the run stops. A late submission is judged against the open
    /// batch or the sealed one, never between.
    pub(crate) fn seal_with_v1<T>(
        &self,
        publish: impl FnOnce(Option<PinnedFileV1>) -> Result<T, String>,
    ) -> Result<T, String> {
        let _exclusive = self
            .stop_lock
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let mut run = self.run_stop.exclusive_v1();
        if let Some(reason) = &*run {
            return Err(format!("the run stopped: {reason}"));
        }
        let mut table = lock(&self.table);
        if !table.ready_to_seal_v1() {
            return Err(format!(
                "pooled batch {}: {:?}, not at exact coverage with its cross-checks matched",
                self.batch,
                table.phase_v1()
            ));
        }
        let ledger = self.winner_ledger_v1();
        let failed_slots: BTreeSet<usize> = ledger.iter().map(|entry| entry.slot).collect();
        let failed_fraction = failed_slots.len() as f32 / self.slot_locks.len() as f32;
        let attempted = (|| {
            let ledger_pin = self.publish_ledger_v1(ledger)?;
            if self.tolerance > 0.0 && failed_fraction > self.tolerance {
                return Err(format!(
                    "non-natural episode fraction {failed_fraction} exceeds the configured \
                     maximum {}",
                    self.tolerance
                ));
            }
            publish(ledger_pin)
        })();
        match attempted {
            Ok(published) => {
                table.seal_v1();
                drop(table);
                drop(run);
                lock(&self.journal)
                    .append_v1(&json!({"kind": "batch_sealed", "batch": self.batch}))?;
                Ok(published)
            }
            Err(reason) => {
                let ledger_error = self.fail_transition_v1(&mut run, &mut table, &reason);
                let observed = self.observed_ledger_v1();
                drop(table);
                drop(run);
                self.journal_v1(&json!({"kind": "batch_failed", "batch": self.batch,
                    "reason": reason, "ledger_error": ledger_error, "ledger": observed}))?;
                Err(reason)
            }
        }
    }

    /// The commit gate (§7.3 rule 5; amendment A1; revision 7 §4.2), in order:
    /// 1. closing: new registrations pause;
    /// 2. draining: holding no lock a judgment needs, until no registered frame remains;
    /// 3. closed: under the batch's lock held exclusively and the run stop held shared, `publish`
    ///    writes the iteration's `complete.json`, only while the batch is sealed and the run has
    ///    not stopped, and the batch commits with it;
    /// 4. resuming: paused admissions register, and are judged once the batch lock is released.
    ///
    /// A `complete.json` error, before or after the file is visible, stops the run: the batch
    /// lock is kept while the shared run stop guard is traded for the exclusive one. A drain that
    /// outlasts `wait` also stops the run.
    pub(crate) fn commit_with_v1<T>(
        &self,
        wait: Duration,
        publish: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        lock(&self.gate.state).closing = true;
        let _closing = ClosingV1(&self.gate);
        let deadline = Instant::now() + wait;
        {
            let mut gate = lock(&self.gate.state);
            while gate.registered > 0 {
                if Instant::now() >= deadline {
                    let reason = format!(
                        "pooled batch {}: {} received frames were not judged in time",
                        self.batch, gate.registered
                    );
                    drop(gate);
                    self.run_stop.stop_v1(&reason);
                    let _ = self.journal_v1(&json!({"kind": "commit_failed",
                        "batch": self.batch, "reason": reason}));
                    return Err(reason);
                }
                gate = self
                    .gate
                    .changed
                    .wait_timeout(gate, Duration::from_millis(20))
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
        }
        let exclusive = self
            .stop_lock
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let run = self.run_stop.shared_v1();
        if let Some(reason) = &*run {
            return Err(format!(
                "pooled batch {}: the run stopped, so complete.json is not written: {reason}",
                self.batch
            ));
        }
        {
            let mut gate = lock(&self.gate.state);
            debug_assert_eq!(
                gate.registered, 0,
                "registrations pause while the gate closes"
            );
            gate.closed = true;
        }
        let mut table = lock(&self.table);
        if table.phase_v1() != BatchPhaseV1::Sealed {
            return Err(format!(
                "pooled batch {}: {:?} at the commit gate, so complete.json is not written",
                self.batch,
                table.phase_v1()
            ));
        }
        let published = match publish() {
            Ok(published) => published,
            Err(error) => {
                drop(table);
                drop(run);
                let reason = format!("pooled batch {}: complete.json: {error}", self.batch);
                self.run_stop.stop_v1(&reason);
                drop(exclusive);
                let _ = self.journal_v1(&json!({"kind": "commit_failed",
                    "batch": self.batch, "reason": reason}));
                return Err(reason);
            }
        };
        table.commit_v1();
        drop(table);
        drop(run);
        drop(exclusive);
        lock(&self.journal).append_v1(&json!({"kind": "batch_committed", "batch": self.batch}))?;
        Ok(published)
    }

    /// The committed batch in its retained form (revision 2 §4.1).
    pub(crate) fn retained_v1(&self, behavior_sha256: &str) -> RetainedBatchV1 {
        let table = lock(&self.table);
        RetainedBatchV1 {
            behavior_sha256: behavior_sha256.to_string(),
            slots: (0..self.slot_locks.len())
                .map(|slot| {
                    table
                        .committed_identity_v1(slot)
                        .map(|identity| CompactIdentityV1 {
                            payload_sha256: identity.payload_sha256,
                            ledger_sha256: identity.ledger_sha256,
                            attempt: identity.attempt,
                        })
                })
                .collect(),
        }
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
        committer_at(root, slots, 0.0)
    }

    fn committer_at(root: &Path, slots: usize, tolerance: f32) -> (BatchCommitterV1, PathBuf) {
        let journal_path = root.join("journal.jsonl");
        let journal = Arc::new(Mutex::new(
            JournalV1::create_v1(&journal_path, json!({"test": true})).unwrap(),
        ));
        let collect = root.join("run/iterations/000003/attempt-000000/collect");
        (
            BatchCommitterV1::open_v1(
                3,
                &collect,
                slots,
                slots - 1,
                journal,
                Arc::default(),
                tolerance,
            )
            .unwrap(),
            journal_path,
        )
    }

    /// One slot, committed locally and cross-checked: ready to seal.
    fn ready_one_slot(committer: &BatchCommitterV1) {
        let (zero, bytes) = record(0, b"{\"slot\":0}", SubmissionSourceV1::Local { worker: 0 });
        committer
            .submit_v1(&zero, Some(&bytes), None, Vec::new())
            .unwrap();
        let (check, check_bytes) = record(
            0,
            b"{\"slot\":0}",
            SubmissionSourceV1::CrossCheck { worker: 0 },
        );
        let outcome = committer
            .submit_v1(&check, Some(&check_bytes), None, Vec::new())
            .unwrap();
        assert_eq!(outcome.decision, IngestDecisionV1::AlreadyCommitted);
    }

    fn late_fail() -> SubmissionV1 {
        SubmissionV1 {
            slot: 0,
            generation: 1,
            source: remote(),
            kind: SubmissionKindV1::Fail {
                ledger_sha256: "late".into(),
                reason: "a stale FAIL".into(),
            },
        }
    }

    #[test]
    fn a_ledger_error_after_its_link_is_terminal_and_the_path_is_never_written_again() {
        let root = temp("ledger-visible");
        let (committer, journal) = committer_at(&root.0, 1, 0.5);
        ready_one_slot(&committer);
        committer.fail_ledger_after_link_for_test_v1();
        let mut collection_written = false;
        assert!(committer
            .seal_with_v1(|_| {
                collection_written = true;
                Ok(())
            })
            .is_err());
        assert!(!collection_written, "collection.json is not attempted");
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Failed);
        assert!(committer.run_stop_v1().stopped_v1());
        let ledger = root
            .0
            .join("run/iterations/000003/attempt-000000/collect/non-natural.json");
        let bytes = fs::read(&ledger).unwrap();
        let (records, _) = read_journal_v1(&journal).unwrap();
        let failed = records
            .iter()
            .find(|r| r["kind"] == "batch_failed")
            .unwrap();
        assert_eq!(failed["ledger"]["sha256"], hex(&Sha256::digest(&bytes)));
        let outcome = committer
            .submit_v1(&late_fail(), None, None, Vec::new())
            .unwrap();
        assert_eq!(outcome.decision, IngestDecisionV1::EvidenceOnly);
        assert_eq!(
            fs::read(&ledger).unwrap(),
            bytes,
            "the ledger path is never rewritten"
        );
        assert!(committer
            .commit_with_v1(Duration::from_secs(5), || Ok(()))
            .is_err());
    }

    #[test]
    fn a_collection_error_after_the_ledger_is_terminal_under_the_same_locks() {
        let root = temp("collection-visible");
        let (committer, journal) = committer_at(&root.0, 1, 0.5);
        ready_one_slot(&committer);
        let error = committer
            .seal_with_v1(|pin: Option<PinnedFileV1>| -> Result<(), String> {
                assert!(pin.is_some(), "the ledger was published first");
                Err("collection.json: the readback failed after the link".into())
            })
            .unwrap_err();
        assert!(error.contains("readback"));
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Failed);
        assert!(committer.run_stop_v1().stopped_v1());
        let (records, _) = read_journal_v1(&journal).unwrap();
        let failed = records
            .iter()
            .find(|r| r["kind"] == "batch_failed")
            .unwrap();
        assert!(failed["ledger"]["sha256"].is_string());
        assert!(
            failed["ledger_error"].is_null(),
            "the failure did not write the ledger"
        );
    }

    #[test]
    fn registrations_pause_while_the_gate_closes_so_alternating_frames_cannot_starve_it() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let root = temp("gate-drain");
        let (committer, journal) = committer(&root.0, 1);
        ready_one_slot(&committer);
        committer.seal_with_v1(|_| Ok(())).unwrap();
        let committer = Arc::new(committer);
        let stop = Arc::new(AtomicBool::new(false));
        // Two readers whose registrations overlap, as two sessions alternating durable replays.
        let readers: Vec<_> = [0u64, 2]
            .into_iter()
            .map(|offset| {
                let committer = Arc::clone(&committer);
                let stop = Arc::clone(&stop);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(offset));
                    let mut after_commit = 0usize;
                    while !stop.load(Ordering::Acquire) {
                        let ticket = committer.register_v1();
                        if committer.phase_v1() == BatchPhaseV1::Committed {
                            after_commit += 1;
                        }
                        std::thread::sleep(Duration::from_millis(4));
                        drop(ticket);
                    }
                    after_commit
                })
            })
            .collect();
        std::thread::sleep(Duration::from_millis(30));
        committer
            .commit_with_v1(Duration::from_secs(20), || Ok(()))
            .unwrap();
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Committed);
        std::thread::sleep(Duration::from_millis(30));
        stop.store(true, Ordering::Release);
        let resumed: usize = readers.into_iter().map(|r| r.join().unwrap()).sum();
        assert!(resumed > 0, "paused admissions resume after the close");
        let (records, _) = read_journal_v1(&journal).unwrap();
        assert!(records.iter().any(|r| r["kind"] == "batch_committed"));
    }

    #[test]
    fn a_complete_error_stops_the_run() {
        let root = temp("complete-error");
        let (committer, _) = committer(&root.0, 1);
        ready_one_slot(&committer);
        committer.seal_with_v1(|_| Ok(())).unwrap();
        assert!(committer
            .commit_with_v1(Duration::from_secs(5), || -> Result<(), String> {
                Err("complete.json: the directory sync failed".into())
            })
            .is_err());
        assert!(committer.run_stop_v1().stopped_v1());
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Sealed);
    }

    #[test]
    fn a_durable_slot_is_judged_by_identity_without_its_bytes() {
        let root = temp("durable");
        let (committer, _) = committer(&root.0, 2);
        let (pending, _) = record(1, b"{\"slot\":1}", remote());
        assert!(
            committer
                .submit_v1(&pending, None, None, Vec::new())
                .is_err(),
            "a slot that is not durable needs the bytes"
        );
        let (zero, bytes) = record(0, b"{\"slot\":0}", SubmissionSourceV1::Local { worker: 0 });
        committer
            .submit_v1(&zero, Some(&bytes), None, Vec::new())
            .unwrap();
        let (same, _) = record(0, b"{\"slot\":0}", remote());
        let outcome = committer.submit_v1(&same, None, None, Vec::new()).unwrap();
        assert_eq!(outcome.decision, IngestDecisionV1::AlreadyCommitted);
        let (other, _) = record(0, b"{\"slot\":\"other\"}", remote());
        let outcome = committer.submit_v1(&other, None, None, Vec::new()).unwrap();
        assert!(matches!(
            outcome.decision,
            IngestDecisionV1::FailBatch { .. }
        ));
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
        assert!(committer.winner_ledger_v1().is_empty());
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
        let sealing = |name: &str| {
            let path = collect.join(name);
            move |_ledger: Option<PinnedFileV1>| fs::write(&path, b"{}").map_err(err)
        };
        let local = SubmissionSourceV1::Local { worker: 0 };
        let (zero, zero_bytes) = record(0, b"{\"slot\":0}", local.clone());
        committer
            .submit_v1(&zero, Some(&zero_bytes), None, Vec::new())
            .unwrap();
        assert!(
            committer.seal_with_v1(sealing("collection.json")).is_err(),
            "slot 1 is missing"
        );
        let (one, one_bytes) = record(1, b"{\"slot\":1}", local);
        committer
            .submit_v1(&one, Some(&one_bytes), None, Vec::new())
            .unwrap();
        assert!(
            committer.seal_with_v1(sealing("collection.json")).is_err(),
            "the audit slot's cross-check is owed"
        );
        assert!(!collect.join("collection.json").exists());
        assert!(
            committer
                .commit_with_v1(Duration::from_secs(5), receipt("complete.json"))
                .is_err(),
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
        committer.seal_with_v1(sealing("collection.json")).unwrap();
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Sealed);
        assert!(!collect.join("complete.json").exists());
        committer
            .commit_with_v1(Duration::from_secs(5), receipt("complete.json"))
            .unwrap();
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
        committer.seal_with_v1(|_| Ok(())).unwrap();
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
            .commit_with_v1(Duration::from_secs(5), || {
                written = true;
                Ok(())
            })
            .is_err());
        assert!(!written, "no complete.json for a stopped batch");
        assert_eq!(committer.phase_v1(), BatchPhaseV1::Stopped);
    }
}
