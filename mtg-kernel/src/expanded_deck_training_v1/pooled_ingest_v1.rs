//! Pooled collection (E3, design v5 §7.1-§7.3, §8.2, §9): the per-batch slot table and the
//! ingest rule, as pure state with no I/O. The commit path calls [`SlotTableV1::judge_v1`] under
//! the slot's lock and acts on the decision. Publication, the external journal and acknowledgement
//! (§7.5) live with the commit path.
//!
//! **What a decision means.**
//! - `Publish`: the first valid identity for an open slot. The caller publishes with the
//!   no-replace primitive, records the identity in the journal, then marks the slot complete.
//! - `AlreadyCommitted`: an identical later submission. Nothing is written; a remote sender is
//!   acknowledged.
//! - `RefuseNotOpen`: the batch has not opened yet. The frame never reaches ingest.
//! - `FailBatch`: a conflict, or a FAIL, against an open batch. The batch fails exactly as an
//!   in-process slot failure does (ledger by tolerance, §7.4).
//! - `StopBeforeComplete`: a conflict or FAIL that arrives after the batch sealed (its
//!   `collection.json` is published) and before its `complete.json`. The run stops before
//!   `complete.json`; the sealed ledger stands; nothing is written to the store.
//! - `HaltCommitted`: a conflict or FAIL against a committed batch. The run halts at once.
//! - `EvidenceOnly`: the batch already failed or the run stopped. The frame is evidence only.

// Remote ingest (M1b) is the production caller of the parts only tests reach today.
#![allow(dead_code)]

use std::time::{Duration, Instant};

/// What a submission says its slot published (§7.5 item 4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SlotIdentityV1 {
    /// State digest of the behavior checkpoint the slot was played on.
    pub(crate) behavior_sha256: String,
    /// SHA-256 of the sealed record bytes.
    pub(crate) payload_sha256: String,
    /// The published attempt index (0 unless earlier attempts ended non-natural).
    pub(crate) attempt: u32,
    /// Digest of the slot's ledger entries (the empty-ledger digest when there were none).
    pub(crate) ledger_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmissionKindV1 {
    Record(SlotIdentityV1),
    /// The slot's ordinary fatal outcome, with the digest of its ledger entries.
    Fail {
        ledger_sha256: String,
        reason: String,
    },
}

/// Where a submission came from. Cross-check replays are local submissions with a purpose.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SubmissionSourceV1 {
    Local { worker: usize },
    Remote { host: String },
    CrossCheck { worker: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubmissionV1 {
    pub(crate) slot: usize,
    pub(crate) generation: u64,
    pub(crate) source: SubmissionSourceV1,
    pub(crate) kind: SubmissionKindV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BatchPhaseV1 {
    NotOpen,
    Open,
    /// `collection.json` (and the ledger, above zero tolerance) published; no `complete.json`.
    Sealed,
    Committed,
    Failed,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum IngestDecisionV1 {
    Publish,
    AlreadyCommitted,
    RefuseNotOpen,
    FailBatch { reason: String },
    StopBeforeComplete { reason: String },
    HaltCommitted { reason: String },
    EvidenceOnly,
}

/// The ingest rule (§7.3) for one submission, given its batch's phase and the identity its slot
/// committed, if any. Pure: the caller holds the slot's lock.
pub(crate) fn decide_v1(
    phase: BatchPhaseV1,
    committed: Option<&SlotIdentityV1>,
    submission: &SubmissionV1,
) -> IngestDecisionV1 {
    let slot = submission.slot;
    let difference = match (&submission.kind, committed) {
        (SubmissionKindV1::Record(identity), Some(existing)) if identity == existing => None,
        (SubmissionKindV1::Record(_), None) => {
            return match phase {
                BatchPhaseV1::NotOpen => IngestDecisionV1::RefuseNotOpen,
                BatchPhaseV1::Open => IngestDecisionV1::Publish,
                // A sealed or committed batch has every slot committed; an empty slot there is a
                // bookkeeping fault, judged as a conflict.
                BatchPhaseV1::Sealed => IngestDecisionV1::StopBeforeComplete {
                    reason: format!("slot {slot}: a record for a sealed batch's uncommitted slot"),
                },
                BatchPhaseV1::Committed => IngestDecisionV1::HaltCommitted {
                    reason: format!(
                        "slot {slot}: a record for a committed batch's uncommitted slot"
                    ),
                },
                BatchPhaseV1::Failed | BatchPhaseV1::Stopped => IngestDecisionV1::EvidenceOnly,
            };
        }
        (SubmissionKindV1::Record(identity), Some(existing)) => Some(format!(
            "slot {slot}: conflicting identities, committed {} and submitted {}",
            existing.payload_sha256, identity.payload_sha256
        )),
        (SubmissionKindV1::Fail { reason, .. }, _) => Some(format!(
            "slot {slot}: FAIL from generation {}: {reason}",
            submission.generation
        )),
    };
    match (phase, difference) {
        (BatchPhaseV1::NotOpen, _) => IngestDecisionV1::RefuseNotOpen,
        (BatchPhaseV1::Failed | BatchPhaseV1::Stopped, _) => IngestDecisionV1::EvidenceOnly,
        (_, None) => IngestDecisionV1::AlreadyCommitted,
        (BatchPhaseV1::Open, Some(reason)) => IngestDecisionV1::FailBatch { reason },
        (BatchPhaseV1::Sealed, Some(reason)) => IngestDecisionV1::StopBeforeComplete { reason },
        (BatchPhaseV1::Committed, Some(reason)) => IngestDecisionV1::HaltCommitted { reason },
    }
}

/// Why a slot must also be replayed on the learner host before the batch seals (§7.2 item 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum CrossCheckV1 {
    /// The batch's audit slot, chosen by hash of lineage and batch.
    Audit,
    /// A remote slot whose record carries ledgered failed attempts.
    LedgeredRemote,
    /// The slot was first committed from an expired generation.
    StaleCommit,
}

/// Who asks for a lease (M1b revision 3 §4.11).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LeaseClaimV1 {
    /// A remote peer: never a slot whose lease expired.
    Remote,
    /// A local worker with local play on: any free or expired slot.
    Local,
    /// A local worker with local play off: only a slot whose lease expired.
    LocalExpiredOnly,
}

/// A granted lease: the slot, its generation, and the holder and generation it replaced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LeaseGrantV1 {
    pub(crate) slot: usize,
    pub(crate) generation: u64,
    pub(crate) replaced: Option<(String, u64)>,
}

#[derive(Clone, Debug)]
struct LeaseV1 {
    holder: String,
    generation: u64,
    expires: Instant,
}

#[derive(Clone, Debug, Default)]
struct SlotV1 {
    committed: Option<SlotIdentityV1>,
    committed_from_remote: bool,
    generation: u64,
    lease: Option<LeaseV1>,
    cross_checks: Vec<CrossCheckV1>,
    cross_check_matched: bool,
}

/// One open batch's slots. Every method that changes a slot is called with that slot's lock held
/// by the caller (the commit path keeps one mutex per slot); the table itself is plain data.
#[derive(Debug)]
pub(crate) struct SlotTableV1 {
    phase: BatchPhaseV1,
    slots: Vec<SlotV1>,
    /// The measured-shares hook (M1b design §5, slot affinity): (modulus, remainder).
    #[cfg(test)]
    affinity: Option<(u64, u64)>,
}

impl SlotTableV1 {
    pub(crate) fn new_v1(slots: usize, audit_slot: usize) -> Self {
        let mut table = Self {
            phase: BatchPhaseV1::NotOpen,
            slots: vec![SlotV1::default(); slots],
            #[cfg(test)]
            affinity: None,
        };
        table.slots[audit_slot]
            .cross_checks
            .push(CrossCheckV1::Audit);
        table
    }

    pub(crate) fn phase_v1(&self) -> BatchPhaseV1 {
        self.phase
    }

    pub(crate) fn open_v1(&mut self) {
        assert_eq!(self.phase, BatchPhaseV1::NotOpen, "a batch opens once");
        self.phase = BatchPhaseV1::Open;
    }

    /// Leases the lowest slot `claim` may take (earliest gap first). A slot whose lease expired
    /// is local work only (M1b revision 3 §4.11): a remote peer never takes it, so a blackholed
    /// peer cannot reacquire it, and local workers with local play off take only such slots. A
    /// replaced lease advances the slot's generation and is returned, so its holder can be sent
    /// REVOKE.
    pub(crate) fn lease_v1(
        &mut self,
        holder: &str,
        now: Instant,
        term: Duration,
        claim: LeaseClaimV1,
    ) -> Option<LeaseGrantV1> {
        if self.phase != BatchPhaseV1::Open {
            return None;
        }
        let index = self.slots.iter().enumerate().position(|(index, slot)| {
            slot.committed.is_none()
                && self.affine_v1(index, claim)
                && match &slot.lease {
                    None => claim != LeaseClaimV1::LocalExpiredOnly,
                    Some(lease) => lease.expires <= now && claim != LeaseClaimV1::Remote,
                }
        })?;
        let slot = &mut self.slots[index];
        let replaced = slot
            .lease
            .as_ref()
            .map(|lease| (lease.holder.clone(), lease.generation));
        if slot.lease.is_some() {
            slot.generation += 1;
        }
        slot.lease = Some(LeaseV1 {
            holder: holder.to_string(),
            generation: slot.generation,
            expires: now + term,
        });
        Some(LeaseGrantV1 {
            slot: index,
            generation: slot.generation,
            replaced,
        })
    }

    /// The measured-shares hook (M1b design §5): with an affinity (modulus, remainder), remote
    /// claims take only the slots where `slot % modulus == remainder`, and local claims only the
    /// others, so a run's remote share is exact.
    #[cfg(test)]
    pub(crate) fn set_affinity_for_test_v1(&mut self, affinity: Option<(u64, u64)>) {
        self.affinity = affinity;
    }

    /// Whether `claim` may take `slot` under the measured-shares hook; always, without it.
    fn affine_v1(&self, slot: usize, claim: LeaseClaimV1) -> bool {
        #[cfg(test)]
        if let Some((modulus, remainder)) = self.affinity {
            return ((slot as u64) % modulus == remainder) == (claim == LeaseClaimV1::Remote);
        }
        let _ = (slot, claim);
        true
    }

    /// Ends every live lease of `holder` (its session ended), so each slot is reissued at once
    /// with a new generation (§7.6: a lost actor's unfinished slots are re-leased).
    pub(crate) fn expire_holder_v1(&mut self, holder: &str, now: Instant) {
        for slot in &mut self.slots {
            if let Some(lease) = slot.lease.as_mut().filter(|lease| lease.holder == holder) {
                lease.expires = lease.expires.min(now);
            }
        }
    }

    /// Ends one lease generation at once (a REFUSE, or a record refused at the transport).
    pub(crate) fn expire_lease_v1(&mut self, slot: usize, generation: u64, now: Instant) {
        if let Some(lease) = self
            .slots
            .get_mut(slot)
            .and_then(|slot| slot.lease.as_mut())
            .filter(|lease| lease.generation == generation)
        {
            lease.expires = lease.expires.min(now);
        }
    }

    /// The lowest slot without a committed record (the gap the GAP frame announces).
    pub(crate) fn gap_v1(&self) -> Option<usize> {
        self.slots.iter().position(|slot| slot.committed.is_none())
    }

    /// Whether a slot holds a committed record.
    pub(crate) fn committed_v1(&self, slot: usize) -> bool {
        self.slots[slot].committed.is_some()
    }

    /// The identity a slot committed, if any.
    pub(crate) fn committed_identity_v1(&self, slot: usize) -> Option<SlotIdentityV1> {
        self.slots.get(slot).and_then(|slot| slot.committed.clone())
    }

    /// The decision a submission would get, with no change to the table. The commit path peeks
    /// under the slot's lock, publishes and journals for `Publish`, then calls
    /// [`Self::judge_v1`], which under the same lock reaches the same decision and records it.
    pub(crate) fn peek_v1(&self, submission: &SubmissionV1) -> IngestDecisionV1 {
        decide_v1(
            self.phase,
            self.slots[submission.slot].committed.as_ref(),
            submission,
        )
    }

    /// Fails an open batch for a conflict found outside the table: a file already at a slot's
    /// name whose bytes differ from the submission (§7.5 item 3).
    pub(crate) fn fail_v1(&mut self) {
        if self.phase == BatchPhaseV1::Open {
            self.phase = BatchPhaseV1::Failed;
        }
    }

    /// Judges a submission and, for `Publish`, records the identity as committed. The caller has
    /// published the bytes and journaled the identity before it acknowledges (§7.5).
    pub(crate) fn judge_v1(&mut self, submission: &SubmissionV1) -> IngestDecisionV1 {
        let slot = &self.slots[submission.slot];
        let decision = decide_v1(self.phase, slot.committed.as_ref(), submission);
        match &decision {
            IngestDecisionV1::Publish => {
                let SubmissionKindV1::Record(identity) = &submission.kind else {
                    unreachable!("only records publish")
                };
                let stale = slot
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.generation != submission.generation);
                let remote = matches!(submission.source, SubmissionSourceV1::Remote { .. });
                let ledgered = identity.attempt > 0;
                let slot = &mut self.slots[submission.slot];
                slot.committed = Some(identity.clone());
                slot.committed_from_remote = remote;
                // A stale winner leaves the current holder in place, never revoked, so its
                // bytes are compared (§7.2 item 3; revision 3 §4.5).
                if !stale {
                    slot.lease = None;
                }
                if remote && ledgered {
                    slot.cross_checks.push(CrossCheckV1::LedgeredRemote);
                }
                if stale {
                    slot.cross_checks.push(CrossCheckV1::StaleCommit);
                }
                if matches!(submission.source, SubmissionSourceV1::CrossCheck { .. }) {
                    slot.cross_check_matched = true;
                }
            }
            IngestDecisionV1::AlreadyCommitted => {
                let slot = &mut self.slots[submission.slot];
                let current_holder = slot
                    .lease
                    .as_ref()
                    .is_some_and(|lease| lease.generation == submission.generation);
                let stale_commit = slot.cross_checks.contains(&CrossCheckV1::StaleCommit);
                if matches!(submission.source, SubmissionSourceV1::CrossCheck { .. })
                    || (stale_commit && current_holder)
                {
                    slot.cross_check_matched = true;
                }
                if current_holder {
                    slot.lease = None;
                }
            }
            IngestDecisionV1::FailBatch { .. } => self.phase = BatchPhaseV1::Failed,
            IngestDecisionV1::StopBeforeComplete { .. }
            | IngestDecisionV1::HaltCommitted { .. } => self.phase = BatchPhaseV1::Stopped,
            IngestDecisionV1::RefuseNotOpen | IngestDecisionV1::EvidenceOnly => {}
        }
        decision
    }

    /// Slots whose cross-check a local worker may replay now, with the reasons. A stale
    /// commit's check belongs to its current holder until that holder is lost (its lease ended
    /// or expired; revision 3 §4.5).
    pub(crate) fn pending_cross_checks_v1(&self, now: Instant) -> Vec<(usize, Vec<CrossCheckV1>)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, slot)| !slot.cross_checks.is_empty() && !slot.cross_check_matched)
            .filter(|(_, slot)| {
                !slot.cross_checks.contains(&CrossCheckV1::StaleCommit)
                    || slot.lease.as_ref().is_none_or(|lease| lease.expires <= now)
            })
            .map(|(index, slot)| (index, slot.cross_checks.clone()))
            .collect()
    }

    /// Whether any owed cross-check has not matched.
    fn cross_checks_owed_v1(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| !slot.cross_checks.is_empty() && !slot.cross_check_matched)
    }

    /// The batch seals only at exact coverage with every mandatory cross-check arrived and
    /// matched (§7.3 rule 4).
    pub(crate) fn ready_to_seal_v1(&self) -> bool {
        self.phase == BatchPhaseV1::Open
            && self.slots.iter().all(|slot| slot.committed.is_some())
            && !self.cross_checks_owed_v1()
    }

    pub(crate) fn seal_v1(&mut self) {
        assert!(
            self.ready_to_seal_v1(),
            "seal at exact coverage after the cross-checks"
        );
        self.phase = BatchPhaseV1::Sealed;
    }

    pub(crate) fn commit_v1(&mut self) {
        assert_eq!(
            self.phase,
            BatchPhaseV1::Sealed,
            "a batch commits after it seals"
        );
        self.phase = BatchPhaseV1::Committed;
    }

    /// Slots committed from a remote record, in slot order (for the timeline and the journal).
    pub(crate) fn remote_slots_v1(&self) -> Vec<usize> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.committed_from_remote)
            .map(|(i, _)| i)
            .collect()
    }
}

/// The batch's audit slot: a deterministic pick by hash of the lineage digest and the batch.
pub(crate) fn audit_slot_v1(lineage_sha256: &str, batch: u64, slots: usize) -> usize {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("e3-audit-v1\n{lineage_sha256}\n{batch}").as_bytes());
    let value = u64::from_le_bytes(digest[..8].try_into().expect("eight bytes"));
    (value % slots as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity(payload: &str) -> SlotIdentityV1 {
        SlotIdentityV1 {
            behavior_sha256: "beta".into(),
            payload_sha256: payload.into(),
            attempt: 0,
            ledger_sha256: "empty".into(),
        }
    }

    fn record(
        slot: usize,
        generation: u64,
        source: SubmissionSourceV1,
        payload: &str,
    ) -> SubmissionV1 {
        SubmissionV1 {
            slot,
            generation,
            source,
            kind: SubmissionKindV1::Record(identity(payload)),
        }
    }

    fn fail(slot: usize, generation: u64) -> SubmissionV1 {
        SubmissionV1 {
            slot,
            generation,
            source: SubmissionSourceV1::Remote {
                host: "peer".into(),
            },
            kind: SubmissionKindV1::Fail {
                ledger_sha256: "empty".into(),
                reason: "non-natural".into(),
            },
        }
    }

    fn remote() -> SubmissionSourceV1 {
        SubmissionSourceV1::Remote {
            host: "peer".into(),
        }
    }

    fn local() -> SubmissionSourceV1 {
        SubmissionSourceV1::Local { worker: 0 }
    }

    fn open_table(slots: usize) -> SlotTableV1 {
        let mut table = SlotTableV1::new_v1(slots, slots - 1);
        table.open_v1();
        table
    }

    #[test]
    fn a_batch_not_yet_open_refuses_every_submission() {
        let mut table = SlotTableV1::new_v1(4, 3);
        assert_eq!(
            table.judge_v1(&record(0, 0, remote(), "a")),
            IngestDecisionV1::RefuseNotOpen
        );
        assert_eq!(table.judge_v1(&fail(0, 0)), IngestDecisionV1::RefuseNotOpen);
        assert_eq!(table.phase_v1(), BatchPhaseV1::NotOpen);
    }

    #[test]
    fn the_first_valid_identity_commits_and_an_identical_resend_is_a_no_op() {
        let mut table = open_table(4);
        assert_eq!(
            table.judge_v1(&record(1, 0, remote(), "a")),
            IngestDecisionV1::Publish
        );
        assert_eq!(
            table.judge_v1(&record(1, 0, remote(), "a")),
            IngestDecisionV1::AlreadyCommitted
        );
        assert_eq!(
            table.judge_v1(&record(1, 3, local(), "a")),
            IngestDecisionV1::AlreadyCommitted
        );
        assert_eq!(table.phase_v1(), BatchPhaseV1::Open);
    }

    #[test]
    fn c1_and_c2_a_conflict_fails_the_open_batch_in_either_arrival_order() {
        for (first, second) in [("correct", "divergent"), ("divergent", "correct")] {
            let mut table = open_table(4);
            assert_eq!(
                table.judge_v1(&record(2, 0, remote(), first)),
                IngestDecisionV1::Publish
            );
            let decision = table.judge_v1(&record(2, 1, local(), second));
            assert!(
                matches!(decision, IngestDecisionV1::FailBatch { .. }),
                "{first} then {second}: {decision:?}"
            );
            assert_eq!(table.phase_v1(), BatchPhaseV1::Failed);
            assert_eq!(
                table.judge_v1(&record(3, 0, local(), "x")),
                IngestDecisionV1::EvidenceOnly
            );
        }
    }

    #[test]
    fn c3_a_stale_fail_fails_an_open_batch_stops_a_sealed_one_and_halts_a_committed_one() {
        // (a) the replacement's record is pending: the FAIL fails the open batch.
        let mut table = open_table(2);
        assert!(matches!(
            table.judge_v1(&fail(0, 0)),
            IngestDecisionV1::FailBatch { .. }
        ));
        // (b) the replacement committed, the batch is not sealed: still an open-batch failure.
        let mut table = open_table(2);
        assert_eq!(
            table.judge_v1(&record(0, 1, local(), "a")),
            IngestDecisionV1::Publish
        );
        assert!(matches!(
            table.judge_v1(&fail(0, 0)),
            IngestDecisionV1::FailBatch { .. }
        ));
        // Sealed, not committed (C5's window): the run stops before complete.json.
        let mut table = open_table(2);
        for slot in 0..2 {
            assert_eq!(
                table.judge_v1(&record(slot, 0, local(), "a")),
                IngestDecisionV1::Publish
            );
        }
        assert_eq!(
            table.judge_v1(&record(
                1,
                0,
                SubmissionSourceV1::CrossCheck { worker: 1 },
                "a"
            )),
            IngestDecisionV1::AlreadyCommitted
        );
        table.seal_v1();
        assert!(matches!(
            table.judge_v1(&fail(0, 0)),
            IngestDecisionV1::StopBeforeComplete { .. }
        ));
        // (c) after the batch committed: the run halts.
        let mut table = open_table(2);
        for slot in 0..2 {
            table.judge_v1(&record(slot, 0, local(), "a"));
        }
        table.judge_v1(&record(
            1,
            0,
            SubmissionSourceV1::CrossCheck { worker: 1 },
            "a",
        ));
        table.seal_v1();
        table.commit_v1();
        assert!(matches!(
            table.judge_v1(&fail(0, 0)),
            IngestDecisionV1::HaltCommitted { .. }
        ));
        assert_eq!(table.phase_v1(), BatchPhaseV1::Stopped);
    }

    #[test]
    fn a_conflicting_resend_after_seal_or_commit_stops_or_halts_and_an_identical_one_is_a_no_op() {
        for committed in [false, true] {
            let mut table = open_table(2);
            for slot in 0..2 {
                table.judge_v1(&record(slot, 0, remote(), "a"));
            }
            table.judge_v1(&record(
                1,
                0,
                SubmissionSourceV1::CrossCheck { worker: 0 },
                "a",
            ));
            table.seal_v1();
            if committed {
                table.commit_v1();
            }
            assert_eq!(
                table.judge_v1(&record(0, 0, remote(), "a")),
                IngestDecisionV1::AlreadyCommitted
            );
            let decision = table.judge_v1(&record(0, 0, remote(), "b"));
            if committed {
                assert!(
                    matches!(decision, IngestDecisionV1::HaltCommitted { .. }),
                    "{decision:?}"
                );
            } else {
                assert!(
                    matches!(decision, IngestDecisionV1::StopBeforeComplete { .. }),
                    "{decision:?}"
                );
            }
        }
    }

    #[test]
    fn leases_go_to_the_earliest_gap_and_an_expired_lease_advances_the_generation() {
        let mut table = open_table(3);
        let now = Instant::now();
        let term = Duration::from_secs(2);
        let lease = |table: &mut SlotTableV1, holder: &str, at: Instant, claim| {
            table
                .lease_v1(holder, at, term, claim)
                .map(|grant| (grant.slot, grant.generation))
        };
        assert_eq!(
            lease(&mut table, "peer", now, LeaseClaimV1::Remote),
            Some((0, 0))
        );
        assert_eq!(
            lease(&mut table, "peer", now, LeaseClaimV1::Remote),
            Some((1, 0))
        );
        assert_eq!(
            table.judge_v1(&record(1, 0, remote(), "a")),
            IngestDecisionV1::Publish
        );
        assert_eq!(table.gap_v1(), Some(0));
        assert_eq!(
            lease(&mut table, "local", now, LeaseClaimV1::Local),
            Some((2, 0))
        );
        assert_eq!(
            lease(&mut table, "local", now, LeaseClaimV1::Local),
            None,
            "every open slot is under a live lease"
        );
        // Slot 0's lease expires: it is local work only, and the reissue advances its
        // generation and names the replaced holder.
        assert_eq!(
            lease(&mut table, "peer", now + term, LeaseClaimV1::Remote),
            None
        );
        assert_eq!(
            table.lease_v1("local", now + term, term, LeaseClaimV1::LocalExpiredOnly),
            Some(LeaseGrantV1 {
                slot: 0,
                generation: 1,
                replaced: Some(("peer".into(), 0)),
            })
        );
        // The expired holder's record still reaches ingest and commits first; the slot owes a
        // stale-commit cross-check.
        assert_eq!(
            table.judge_v1(&record(0, 0, remote(), "a")),
            IngestDecisionV1::Publish
        );
        // The current holder (generation 1) keeps the slot: while it lives its check is not a
        // local replay's, and its own identical submission meets it. (Slot 2, the audit slot,
        // owes its own check throughout.)
        let slot_zero_owed = |table: &SlotTableV1, at: Instant| {
            table
                .pending_cross_checks_v1(at)
                .iter()
                .any(|(slot, why)| *slot == 0 && why.contains(&CrossCheckV1::StaleCommit))
        };
        assert!(!slot_zero_owed(&table, now + term));
        assert!(slot_zero_owed(&table, now + term + term));
        assert_eq!(
            table.judge_v1(&record(0, 1, local(), "a")),
            IngestDecisionV1::AlreadyCommitted
        );
        assert!(!slot_zero_owed(&table, now + term + term));
    }

    #[test]
    fn the_batch_seals_only_at_exact_coverage_after_every_cross_check_matches() {
        let mut table = open_table(3);
        let mut ledgered = identity("r");
        ledgered.attempt = 1;
        table.judge_v1(&SubmissionV1 {
            slot: 0,
            generation: 0,
            source: remote(),
            kind: SubmissionKindV1::Record(ledgered.clone()),
        });
        table.judge_v1(&record(1, 0, local(), "b"));
        assert!(!table.ready_to_seal_v1(), "slot 2 is missing");
        table.judge_v1(&record(2, 0, local(), "c"));
        let pending: Vec<usize> = table
            .pending_cross_checks_v1(Instant::now())
            .into_iter()
            .map(|(slot, _)| slot)
            .collect();
        assert_eq!(
            pending,
            vec![0, 2],
            "the ledgered remote slot and the audit slot"
        );
        assert!(!table.ready_to_seal_v1());
        table.judge_v1(&SubmissionV1 {
            slot: 0,
            generation: 0,
            source: SubmissionSourceV1::CrossCheck { worker: 0 },
            kind: SubmissionKindV1::Record(ledgered),
        });
        table.judge_v1(&record(
            2,
            0,
            SubmissionSourceV1::CrossCheck { worker: 1 },
            "c",
        ));
        assert!(table.ready_to_seal_v1());
        assert_eq!(table.remote_slots_v1(), vec![0]);
    }

    #[test]
    fn a_cross_check_that_disagrees_fails_the_batch() {
        let mut table = open_table(2);
        table.judge_v1(&record(0, 0, remote(), "a"));
        table.judge_v1(&record(1, 0, remote(), "b"));
        let decision = table.judge_v1(&record(
            1,
            0,
            SubmissionSourceV1::CrossCheck { worker: 0 },
            "b-replayed-differently",
        ));
        assert!(matches!(decision, IngestDecisionV1::FailBatch { .. }));
        assert!(!table.ready_to_seal_v1());
    }

    #[test]
    fn the_audit_slot_is_a_deterministic_pick_in_range() {
        let a = audit_slot_v1("lineage", 7, 120);
        assert_eq!(a, audit_slot_v1("lineage", 7, 120));
        assert!(a < 120);
        let picks: std::collections::BTreeSet<usize> =
            (0..64).map(|j| audit_slot_v1("lineage", j, 120)).collect();
        assert!(
            picks.len() > 32,
            "picks spread over the batch: {}",
            picks.len()
        );
    }
}
