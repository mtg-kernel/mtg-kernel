//! M1b's gap, P7 and watchdog exits (M1b design revision 15 §4.10, §4.11, §6) on the
//! receiver-level rig: P7's sender and receiver cases and its three watchdog-declared stalls,
//! gap rollover under saturation, coverage, both sides of the claim, rollover priority, the two
//! gap workers, the extra gap service and the registration cutoff. Live peers the test drives
//! play the actor, and local winners submit the uninterrupted reference's bytes. Each timing
//! bound is a small multiple of a service time measured earlier in the same test, plus the
//! sweep where one is involved and a fixed slack.

use super::pooled_actor_v1::ledger_sha256_v1;
use super::pooled_frames_v1::{encode_frame_v1, sha256_hex_v1, FrameHeaderV1, FrameV1};
use super::pooled_ingest_v1::{
    BatchPhaseV1, IngestDecisionV1, SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1,
    SubmissionV1,
};
use super::pooled_journal_v1::read_journal_v1;
use super::pooled_receiver_v1::{ReceiverHooksV1, ReceiverSettingsV1};
use super::pooled_test_support_v1::{
    live_peer_v1, live_peer_with_held_read_v1, record_frame_v1, silent_peer_v1, LivePeerV1, RigV1,
};
use super::*;
use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// (batch, slot, generation): a lease binding.
type KeyV1 = (u64, u64, u64);

/// How long a positive wait may take before the test fails.
const WAIT_V1: Duration = Duration::from_secs(60);
/// The receiver's sweep period (§4.9).
const SWEEP_V1: Duration = Duration::from_millis(50);
/// The fixed slack every timing bound carries, for CI.
const SLACK_V1: Duration = Duration::from_secs(3);
/// How long a negative check listens for a frame that must not come.
const QUIET_V1: Duration = Duration::from_millis(500);
/// The lease term: long, so no exit here can be met by an expiry.
const TERM_V1: Duration = Duration::from_secs(600);

/// Polls `condition` until it holds, or fails after a minute.
fn eventually_v1(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT_V1;
    while !condition() {
        assert!(Instant::now() < deadline, "{what}: not in time");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// `services` measured service times, plus `sweeps` sweeps, plus the fixed slack.
fn bound_v1(baseline: Duration, services: u32, sweeps: u32) -> Duration {
    baseline * services + SWEEP_V1 * sweeps + SLACK_V1
}

/// Gives a released worker time to take its job and reach its pause point.
fn settle_v1(baseline: Duration) {
    std::thread::sleep(QUIET_V1 + baseline * 2);
}

/// The batch's current gap slot.
fn gap_v1(rig: &RigV1) -> Option<usize> {
    rig.committer.with_table_v1(|table| table.gap_v1())
}

/// A peer's replies, where a reply not yet wanted is kept for a later wait, never dropped.
struct InboxV1<'a> {
    live: &'a LivePeerV1,
    kept: RefCell<Vec<FrameHeaderV1>>,
}

impl<'a> InboxV1<'a> {
    fn new_v1(live: &'a LivePeerV1) -> Self {
        Self {
            live,
            kept: RefCell::new(Vec::new()),
        }
    }

    /// The first reply `wanted` accepts, kept or arriving within `timeout`.
    fn wait_v1(
        &self,
        timeout: Duration,
        wanted: impl Fn(&FrameHeaderV1) -> bool,
    ) -> Option<FrameHeaderV1> {
        let mut kept = self.kept.borrow_mut();
        if let Some(position) = kept.iter().position(&wanted) {
            return Some(kept.remove(position));
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.live.next_reply_v1(left) {
                Some(header) if wanted(&header) => return Some(header),
                Some(header) => kept.push(header),
                None => return None,
            }
        }
    }

    /// Whether no reply `wanted` accepts arrives within the quiet window.
    fn quiet_v1(&self, wanted: impl Fn(&FrameHeaderV1) -> bool) -> bool {
        self.wait_v1(QUIET_V1, wanted).is_none()
    }

    /// Whether a reply `wanted` accepts has already arrived.
    fn has_v1(&self, wanted: impl Fn(&FrameHeaderV1) -> bool) -> bool {
        self.wait_v1(Duration::ZERO, wanted).is_some()
    }
}

/// Matches the GRANT for `transmission`.
fn grant_v1(transmission: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| matches!(header, FrameHeaderV1::Grant { transmission: id, .. } if *id == transmission)
}

/// Matches the ACK for `transmission`.
fn ack_v1(transmission: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| matches!(header, FrameHeaderV1::Ack { transmission: id, .. } if *id == transmission)
}

/// The RTS announcing `record`: its identity under its transmission id.
fn rts_v1(record: &FrameV1) -> FrameV1 {
    let FrameHeaderV1::Record {
        identity,
        transmission,
        ..
    } = &record.header
    else {
        panic!("an RTS announces a RECORD");
    };
    FrameV1 {
        header: FrameHeaderV1::Rts {
            identity: identity.clone(),
            transmission: *transmission,
        },
        body: Vec::new(),
    }
}

/// The credit an in-credit `record` charges, as (wire, decoded).
fn charge_v1(record: &FrameV1) -> (u64, u64) {
    let FrameHeaderV1::Record { identity, .. } = &record.header else {
        panic!("only a RECORD charges credit");
    };
    (identity.wire_length, identity.decoded_length)
}

fn plus_v1(left: (u64, u64), right: (u64, u64)) -> (u64, u64) {
    (left.0 + right.0, left.1 + right.1)
}

/// A RECORD's head and the first half of its body: a body that stalls halfway.
fn half_frame_v1(record: &FrameV1) -> Vec<u8> {
    let bytes = encode_frame_v1(&record.header, &record.body).unwrap();
    let head = bytes.len() - record.body.len();
    bytes[..head + record.body.len() / 2].to_vec()
}

/// The next `count` leases of `live`, by slot.
fn leases_v1(live: &LivePeerV1, count: usize) -> Vec<KeyV1> {
    let mut keys: Vec<KeyV1> = (0..count).map(|_| live.next_lease_v1(WAIT_V1)).collect();
    keys.sort_by_key(|key| key.1);
    keys
}

fn assert_slots_v1(keys: &[KeyV1], slots: &[u64]) {
    let leased: Vec<u64> = keys.iter().map(|key| key.1).collect();
    assert_eq!(leased, slots, "the pumps lease the earliest slots first");
}

/// One record's service time with no contention: an in-credit RECORD of the reference's bytes
/// for `key`, from its send to its ACK. The slot commits.
fn baseline_v1(rig: &RigV1, inbox: &InboxV1<'_>, key: KeyV1, transmission: u64) -> Duration {
    let record = rig.record_v1(key, transmission);
    let started = Instant::now();
    inbox.live.send_v1(&record);
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(transmission)).is_some(),
        "the baseline record is acknowledged"
    );
    let baseline = started.elapsed();
    assert!(rig.durable_v1(key.1), "the baseline record commits");
    baseline
}

/// A local winner for `slot`, which must publish.
fn win_locally_v1(rig: &RigV1, slot: u64) {
    assert_eq!(rig.commit_locally_v1(slot), IngestDecisionV1::Publish);
}

/// The audit slot's cross-check: the reference's bytes for `slot` as a local replay.
fn cross_check_v1(rig: &RigV1, slot: u64) -> IngestDecisionV1 {
    let bytes = Arc::new(rig.reference_v1(slot));
    let submission = SubmissionV1 {
        slot: slot as usize,
        generation: 0,
        source: SubmissionSourceV1::CrossCheck { worker: 0 },
        kind: SubmissionKindV1::Record(SlotIdentityV1 {
            behavior_sha256: rig.behavior.clone(),
            payload_sha256: sha256_hex_v1(&bytes),
            attempt: 0,
            ledger_sha256: ledger_sha256_v1(&[]).unwrap(),
        }),
    };
    rig.committer
        .submit_v1(&submission, Some(&bytes), None, Vec::new())
        .unwrap()
        .decision
}

/// The journal's records of `kind`.
fn journal_kinds_v1(rig: &RigV1, kind: &str) -> Vec<Value> {
    let (records, _) = read_journal_v1(&rig.journal).unwrap();
    records.into_iter().filter(|r| r["kind"] == kind).collect()
}

/// P7, the sender case. With a one-byte session credit and ordinary GRANTs held, a peer holding
/// two leases sends an ordinary RTS and then the gap's RTS. The gap's RTS is granted from the
/// GRANT reserve and the ordinary one is not. Once the gap's body commits, the waiting RTS is
/// the next gap's, and it is granted from the returned reserve.
#[test]
fn p7_sender_the_gap_rts_is_granted_from_the_reserve_while_ordinary_grants_wait() {
    let settings = ReceiverSettingsV1 {
        session_wire_credit_bytes: 1,
        session_decoded_credit_bytes: 1,
        ..ReceiverSettingsV1::default()
    };
    let hooks = ReceiverHooksV1 {
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-p7-sender",
        4,
        2_026_121_000,
        TERM_V1,
        settings,
        hooks,
    );
    let live = live_peer_v1(&rig.receiver, "p7-sender", 2);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 2);
    assert_slots_v1(&keys, &[0, 1]);
    assert_eq!(gap_v1(&rig), Some(0));
    let inbox = InboxV1::new_v1(&live);
    let ordinary = rig.record_v1(keys[1], 1);
    let gap = rig.record_v1(keys[0], 2);
    // The ordinary RTS goes first, so the gap's is not merely the head of the queue.
    live.send_v1(&rts_v1(&ordinary));
    live.send_v1(&rts_v1(&gap));
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(2)).is_some(),
        "the gap's RTS is granted from the GRANT reserve"
    );
    assert!(
        inbox.quiet_v1(grant_v1(1)),
        "the ordinary RTS waits while ordinary GRANTs are held"
    );
    live.send_v1(&gap);
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some());
    assert!(rig.durable_v1(0));
    assert_eq!(gap_v1(&rig), Some(1));
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(1)).is_some(),
        "the next gap's RTS is granted once the gap's body commits"
    );
    live.send_v1(&ordinary);
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(1)).is_some());
    assert!(rig.durable_v1(1));
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// P7, the receiver case. The only ordinary worker holds an ordinary body
/// (`block_ordinary_workers`). The gap's granted body is served by a gap worker and is
/// acknowledged within one measured service time plus the slack.
#[test]
fn p7_receiver_the_gap_body_is_served_by_a_gap_worker_within_one_service_time() {
    let settings = ReceiverSettingsV1 {
        workers: 1,
        ..ReceiverSettingsV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-p7-receiver",
        4,
        2_026_120_300,
        TERM_V1,
        settings,
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "p7-receiver", 2);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 2);
    assert_slots_v1(&keys, &[0, 1]);
    let inbox = InboxV1::new_v1(&live);
    let baseline = baseline_v1(&rig, &inbox, keys[0], 1);
    let ordinary_key = live.next_lease_v1(WAIT_V1);
    assert_eq!(ordinary_key.1, 2, "the freed capacity leases the next slot");
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        block_ordinary_workers: true,
        ..ReceiverHooksV1::default()
    });
    let ordinary = rig.record_v1(ordinary_key, 2);
    live.send_v1(&ordinary);
    eventually_v1("the ordinary body is admitted", || {
        live.peer.credit_used_v1() == charge_v1(&ordinary)
    });
    let gap = rig.record_v1(keys[1], 3);
    live.send_v1(&rts_v1(&gap));
    assert!(inbox.wait_v1(WAIT_V1, grant_v1(3)).is_some());
    let started = Instant::now();
    live.send_v1(&gap);
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(3)).is_some(),
        "the gap's body is acknowledged"
    );
    let took = started.elapsed();
    let bound = bound_v1(baseline, 1, 0);
    assert!(
        took <= bound,
        "the gap's body took {took:?}, above {bound:?}"
    );
    assert!(rig.durable_v1(1));
    assert!(
        !inbox.has_v1(ack_v1(2)),
        "the ordinary body is still held by the ordinary worker"
    );
    assert_eq!(live.peer.credit_used_v1(), charge_v1(&ordinary));
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some());
    eventually_v1("the ordinary body's credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    rig.close_v1();
}

/// P7's three watchdog-declared stalls, each under a small deadline. HELLO: a session whose
/// actor never answers fails to open at its deadline. Header: a frame's first bytes and then
/// nothing close the session. Body: a RECORD's header and half its body and then nothing close
/// the session, and its in-credit charge returns, so `credit_used_v1()` goes back to (0, 0).
#[test]
fn p7_the_watchdog_declares_hello_header_and_body_stalls() {
    const DEADLINE_MS: u64 = 2_000;
    let deadline = Duration::from_millis(DEADLINE_MS);
    let settings = ReceiverSettingsV1 {
        deadline_base_ms: DEADLINE_MS,
        ..ReceiverSettingsV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-stalls",
        4,
        2_026_120_400,
        TERM_V1,
        settings,
        ReceiverHooksV1::default(),
    );
    // HELLO.
    let started = Instant::now();
    let opened = silent_peer_v1(&rig.receiver, "stall-hello");
    let took = started.elapsed();
    assert!(opened.is_err(), "a silent actor's session never opens");
    assert!(
        took >= deadline,
        "ended by its deadline, not before: {took:?}"
    );
    let bound = deadline + SWEEP_V1 + SLACK_V1;
    assert!(
        took <= bound,
        "the HELLO stall took {took:?}, above {bound:?}"
    );
    // Header.
    let header = live_peer_v1(&rig.receiver, "stall-header", 1);
    let body = live_peer_v1(&rig.receiver, "stall-body", 1);
    rig.open_v1(&[&body]);
    let key = body.next_lease_v1(WAIT_V1);
    let record = rig.record_v1(key, 1);
    let bytes = encode_frame_v1(&record.header, &record.body).unwrap();
    let started = Instant::now();
    header.send_raw_v1(&bytes[..8]);
    eventually_v1("the header stall closes its session", || {
        header.peer.end_v1().is_some()
    });
    let took = started.elapsed();
    let end = header.peer.end_v1().unwrap();
    assert!(end.contains("deadline"), "{end}");
    assert!(
        took >= deadline,
        "ended by its deadline, not before: {took:?}"
    );
    assert!(
        took <= bound,
        "the header stall took {took:?}, above {bound:?}"
    );
    assert_eq!(header.peer.credit_used_v1(), (0, 0));
    // Body.
    let started = Instant::now();
    body.send_raw_v1(&half_frame_v1(&record));
    eventually_v1(
        "the stalled body is charged to the session's credit",
        || body.peer.credit_used_v1() == charge_v1(&record),
    );
    eventually_v1("the body stall closes its session", || {
        body.peer.end_v1().is_some()
    });
    let took = started.elapsed();
    let end = body.peer.end_v1().unwrap();
    assert!(end.contains("deadline"), "{end}");
    assert!(
        took >= deadline,
        "ended by its deadline, not before: {took:?}"
    );
    assert!(
        took <= bound,
        "the body stall took {took:?}, above {bound:?}"
    );
    // The partial body's charge returns once its reader, its read ended by the close's
    // interrupt, has dropped the bytes (revision 14, B1): promptly, not at the close itself.
    let closed = Instant::now();
    eventually_v1("the partial body's charge returns", || {
        body.peer.credit_used_v1() == (0, 0) && body.peer.reader_exited_v1()
    });
    assert!(
        closed.elapsed() <= SLACK_V1,
        "the interrupted reader let go after {:?}",
        closed.elapsed()
    );
    assert!(!rig.durable_v1(key.1), "a partial body commits nothing");
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// Gap rollover under saturation: ordinary GRANTs held, the only ordinary worker blocked
/// holding a job, and a gap worker that takes that job over held before its claim. First, the
/// gap slot commits locally while its GRANT is unused, and the next gap's RTS is granted within
/// one sweep and one service time. Then the partial-body ordering: the old gap's granted body
/// stalls halfway when a local winner makes its slot durable. The sweep closes that session.
/// The new gap's RTS waits for the retired reader to relinquish its buffer and reserve.
#[test]
fn gap_rollover_under_saturation_grants_the_next_gap_and_closes_a_partial_gap_body() {
    let settings = ReceiverSettingsV1 {
        workers: 1,
        ..ReceiverSettingsV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-rollover",
        4,
        2_026_121_000,
        TERM_V1,
        settings,
        ReceiverHooksV1::default(),
    );
    // Four sessions of one lease each: each slot's holder is a different session.
    let peers: Vec<_> = (0..4)
        .map(|index| live_peer_with_held_read_v1(&rig.receiver, &format!("rollover-{index}"), 1))
        .collect();
    let refs: Vec<&LivePeerV1> = peers.iter().map(|(peer, _)| peer).collect();
    rig.open_v1(&refs);
    let mut held: Vec<_> = peers
        .iter()
        .map(|(live, reader)| (live.next_lease_v1(WAIT_V1), live, reader))
        .collect();
    held.sort_by_key(|(key, _, _)| key.1);
    let keys: Vec<KeyV1> = held.iter().map(|(key, _, _)| *key).collect();
    assert_slots_v1(&keys, &[0, 1, 2, 3]);
    let (zero, holder_zero, _) = held[0];
    let (old, holder_old, _) = held[1];
    let (next, x, reader) = held[2];
    let (last, y, _) = held[3];
    let inbox_zero = InboxV1::new_v1(holder_zero);
    let inbox_old = InboxV1::new_v1(holder_old);
    let inbox_x = InboxV1::new_v1(x);
    let inbox_y = InboxV1::new_v1(y);
    let baseline = baseline_v1(&rig, &inbox_zero, zero, 1);
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_ordinary_grants: true,
        block_ordinary_workers: true,
        hold_gap_before_claim: true,
        ..ReceiverHooksV1::default()
    });
    // Saturation: an in-credit ordinary job holds the only ordinary worker, and the later gaps'
    // RTSs wait as ordinary ones.
    let saturating = rig.record_v1(last, 1);
    y.send_v1(&saturating);
    eventually_v1("the saturating body is admitted", || {
        y.peer.credit_used_v1() == charge_v1(&saturating)
    });
    let last_record = rig.record_v1(last, 2);
    y.send_v1(&rts_v1(&last_record));
    let next_record = rig.record_v1(next, 1);
    x.send_v1(&rts_v1(&next_record));
    let old_record = rig.record_v1(old, 1);
    holder_old.send_v1(&rts_v1(&old_record));
    assert!(
        inbox_old.wait_v1(WAIT_V1, grant_v1(1)).is_some(),
        "the gap's RTS is granted from the GRANT reserve"
    );
    assert!(inbox_x.quiet_v1(grant_v1(1)), "ordinary GRANTs are held");
    assert!(!inbox_y.has_v1(grant_v1(2)));
    // The gap slot commits locally while its GRANT is unused.
    let rolled = Instant::now();
    win_locally_v1(&rig, old.1);
    assert_eq!(gap_v1(&rig), Some(next.1 as usize));
    assert!(
        inbox_x.wait_v1(WAIT_V1, grant_v1(1)).is_some(),
        "the next gap's RTS is granted"
    );
    let took = rolled.elapsed();
    let bound = bound_v1(baseline, 1, 1);
    assert!(
        took <= bound,
        "the next gap's GRANT took {took:?}, above {bound:?}"
    );
    // The partial-body ordering.
    reader.arm_v1(next_record.body.len());
    x.send_raw_v1(&half_frame_v1(&next_record));
    reader.wait_v1(WAIT_V1);
    assert!(
        x.peer.end_v1().is_none(),
        "the stalled body's session is still open"
    );
    let durable_at = Instant::now();
    win_locally_v1(&rig, next.1);
    eventually_v1("the sweep closes the partial body's session", || {
        x.peer.end_v1().is_some()
    });
    let took = durable_at.elapsed();
    assert!(took <= bound, "the close took {took:?}, above {bound:?}");
    let end = x.peer.end_v1().unwrap();
    assert!(end.contains("GRANT reserve"), "{end}");
    // Hold past the earlier durability-relative deadline. The retired reader still owns
    // the reserve even after enough sweeps to have granted an RTS with free capacity.
    let held_for = bound.saturating_sub(durable_at.elapsed()) + SWEEP_V1;
    assert!(
        inbox_y.wait_v1(held_for, grant_v1(2)).is_none(),
        "the new gap's GRANT is withheld while the retired reader holds the buffer"
    );
    let released_at = Instant::now();
    reader.release_v1();
    let bound = SWEEP_V1 + SLACK_V1;
    assert!(
        inbox_y.wait_v1(bound, grant_v1(2)).is_some(),
        "the new gap's RTS is granted within {bound:?} of releasing the reader"
    );
    let took = released_at.elapsed();
    assert!(
        took <= bound,
        "the new gap's GRANT took {took:?}, above {bound:?}"
    );
    assert!(y.peer.end_v1().is_none());
    assert!(holder_old.peer.end_v1().is_none());
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(
        inbox_y.wait_v1(WAIT_V1, ack_v1(1)).is_some(),
        "the saturating body is judged once its workers are released"
    );
    assert!(rig.durable_v1(last.1));
    rig.close_v1();
}

/// Coverage: the only ordinary worker holds the gap slot's in-credit job before its claim
/// (`block_ordinary_workers`), and a gap worker takes it over and commits the slot. The job's
/// outcome (ACK) and its credit come back only once the held worker is released.
#[test]
fn coverage_the_outcome_and_credit_wait_for_the_paused_ordinary_worker() {
    let settings = ReceiverSettingsV1 {
        workers: 1,
        ..ReceiverSettingsV1::default()
    };
    let hooks = ReceiverHooksV1 {
        block_ordinary_workers: true,
        ..ReceiverHooksV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-coverage",
        4,
        2_026_120_300,
        TERM_V1,
        settings,
        hooks,
    );
    let live = live_peer_v1(&rig.receiver, "coverage", 2);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 2);
    assert_slots_v1(&keys, &[0, 1]);
    let inbox = InboxV1::new_v1(&live);
    // Slot 1 is not yet the gap, so no gap worker takes its body: the ordinary worker does.
    let record = rig.record_v1(keys[1], 1);
    let charged = charge_v1(&record);
    live.send_v1(&record);
    eventually_v1("the body is admitted in credit", || {
        live.peer.credit_used_v1() == charged
    });
    std::thread::sleep(QUIET_V1);
    win_locally_v1(&rig, keys[0].1);
    assert_eq!(gap_v1(&rig), Some(1));
    eventually_v1("a gap worker takes the job over and commits it", || {
        rig.durable_v1(1)
    });
    assert!(
        inbox.quiet_v1(ack_v1(1)),
        "the outcome waits for the paused ordinary worker"
    );
    assert_eq!(
        live.peer.credit_used_v1(),
        charged,
        "the credit waits for the paused ordinary worker"
    );
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(1)).is_some());
    eventually_v1("the credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// Both sides of the claim. First, a gap worker claims a job, and commits its slot, while the
/// ordinary worker holding the same job is paused before its claim. Then the ordinary worker
/// claims another job while the gap worker that took it over is held before its claim
/// (`hold_gap_before_claim`), and its publication finishes within two measured service times
/// plus the slack. Each outcome waits for the held worker.
#[test]
fn both_sides_of_the_claim_publish_without_waiting_on_the_held_worker() {
    let settings = ReceiverSettingsV1 {
        workers: 2,
        ..ReceiverSettingsV1::default()
    };
    let hooks = ReceiverHooksV1 {
        block_ordinary_workers: true,
        ..ReceiverHooksV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-claim",
        4,
        2_026_120_400,
        TERM_V1,
        settings,
        hooks,
    );
    let live = live_peer_v1(&rig.receiver, "claim", 4);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 4);
    assert_slots_v1(&keys, &[0, 1, 2, 3]);
    let inbox = InboxV1::new_v1(&live);
    // Neither slot is the gap, so each ordinary worker takes one body and pauses.
    let first = rig.record_v1(keys[1], 1);
    let second = rig.record_v1(keys[3], 2);
    live.send_v1(&first);
    live.send_v1(&second);
    let charged = plus_v1(charge_v1(&first), charge_v1(&second));
    eventually_v1("both bodies are admitted in credit", || {
        live.peer.credit_used_v1() == charged
    });
    std::thread::sleep(QUIET_V1);
    // The gap worker claims while the ordinary worker is held before its claim. The time from
    // the rollover to the commit is this test's measured service time.
    let rolled = Instant::now();
    win_locally_v1(&rig, keys[0].1);
    eventually_v1("the gap worker commits slot 1", || rig.durable_v1(1));
    let baseline = rolled.elapsed();
    assert!(
        inbox.quiet_v1(ack_v1(1)),
        "the outcome waits for the held worker"
    );
    assert_eq!(live.peer.credit_used_v1(), charged);
    // The ordinary worker claims while the gap worker is held before its claim.
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        block_ordinary_workers: true,
        hold_gap_before_claim: true,
        ..ReceiverHooksV1::default()
    });
    win_locally_v1(&rig, keys[2].1);
    assert_eq!(gap_v1(&rig), Some(3));
    settle_v1(baseline);
    assert!(
        !rig.durable_v1(3),
        "the gap worker is held before its claim"
    );
    let released = Instant::now();
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_gap_before_claim: true,
        ..ReceiverHooksV1::default()
    });
    eventually_v1("the ordinary worker commits slot 3", || rig.durable_v1(3));
    let took = released.elapsed();
    let bound = bound_v1(baseline, 2, 0);
    assert!(
        took <= bound,
        "the ordinary publication took {took:?}, above {bound:?}"
    );
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(1)).is_some(),
        "the first job's outcome follows its released ordinary worker"
    );
    assert!(
        inbox.quiet_v1(ack_v1(2)),
        "the outcome waits for the held gap worker"
    );
    assert_eq!(live.peer.credit_used_v1(), charge_v1(&second));
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some());
    eventually_v1("the credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// Rollover priority: two admitted ids for the gap slot, one holding the GRANT reserve and one
/// in credit, and a new-gap RTS waiting. A local winner commits the slot. The GRANT reserve's
/// job is served first (by a gap worker), and the new gap's RTS is granted within one sweep and
/// one service time, while the in-credit body is verified by an ordinary worker: its outcome
/// comes only once the ordinary workers are released.
#[test]
fn rollover_priority_serves_the_grant_reserve_job_first_and_grants_the_new_gap() {
    let mut rig = RigV1::new_v1(
        "pooled-gap-priority",
        4,
        2_026_121_000,
        TERM_V1,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "priority", 3);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 3);
    assert_slots_v1(&keys, &[0, 1, 2]);
    let inbox = InboxV1::new_v1(&live);
    let baseline = baseline_v1(&rig, &inbox, keys[0], 1);
    assert_eq!(gap_v1(&rig), Some(1));
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_all_workers: true,
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    let reserved = rig.record_v1(keys[1], 2);
    live.send_v1(&rts_v1(&reserved));
    assert!(inbox.wait_v1(WAIT_V1, grant_v1(2)).is_some());
    live.send_v1(&reserved);
    let new_gap = rig.record_v1(keys[2], 3);
    live.send_v1(&rts_v1(&new_gap));
    let in_credit = rig.record_v1(keys[1], 4);
    live.send_v1(&in_credit);
    // The reader admits in stream order, so the in-credit charge shows all three admitted.
    eventually_v1("both bodies and the RTS are admitted", || {
        live.peer.credit_used_v1() == charge_v1(&in_credit)
    });
    assert!(inbox.quiet_v1(grant_v1(3)), "the new gap's RTS waits");
    let rolled = Instant::now();
    win_locally_v1(&rig, keys[1].1);
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_ordinary_grants: true,
        block_ordinary_workers: true,
        ..ReceiverHooksV1::default()
    });
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(3)).is_some(),
        "the new gap's RTS is granted"
    );
    let took = rolled.elapsed();
    let bound = bound_v1(baseline, 1, 1);
    assert!(
        took <= bound,
        "the new gap's GRANT took {took:?}, above {bound:?}"
    );
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some(),
        "the GRANT reserve's job is served"
    );
    assert!(
        inbox.quiet_v1(ack_v1(4)),
        "the in-credit body waits for an ordinary worker"
    );
    assert_eq!(live.peer.credit_used_v1(), charge_v1(&in_credit));
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(4)).is_some());
    eventually_v1("the credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    live.send_v1(&new_gap);
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(3)).is_some());
    assert!(rig.durable_v1(2));
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// Two gap workers: an old-gap in-credit body A starts on one gap worker, the granted body B
/// arrives and is served on the other, and a local winner makes the slot durable. The next
/// gap's RTS is granted within one sweep and one service time, and its record is acknowledged
/// within one service time, without waiting for the rest of A. The hooks hold both gap workers
/// before their claims, so A and B are both in service when the slot becomes durable.
#[test]
fn two_gap_workers_serve_the_granted_body_beside_an_old_gap_body() {
    let settings = ReceiverSettingsV1 {
        workers: 1,
        ..ReceiverSettingsV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-two-workers",
        4,
        2_026_120_300,
        TERM_V1,
        settings,
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "two-workers", 4);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 4);
    assert_slots_v1(&keys, &[0, 1, 2, 3]);
    let inbox = InboxV1::new_v1(&live);
    // Slot 3 is not the gap, so its baseline leaves the gap at slot 0.
    let baseline = baseline_v1(&rig, &inbox, keys[3], 1);
    assert_eq!(gap_v1(&rig), Some(0));
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        block_ordinary_workers: true,
        hold_gap_before_claim: true,
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    // The only ordinary worker takes the first queued job (not the gap's) and pauses, so A,
    // queued behind it, goes to a gap worker under the extra gap service.
    let saturating = rig.record_v1(keys[2], 2);
    live.send_v1(&saturating);
    let a = rig.record_v1(keys[0], 3);
    live.send_v1(&a);
    eventually_v1("both in-credit bodies are admitted", || {
        live.peer.credit_used_v1() == plus_v1(charge_v1(&saturating), charge_v1(&a))
    });
    let b = rig.record_v1(keys[0], 4);
    live.send_v1(&rts_v1(&b));
    assert!(inbox.wait_v1(WAIT_V1, grant_v1(4)).is_some());
    live.send_v1(&b);
    let next = rig.record_v1(keys[1], 5);
    live.send_v1(&rts_v1(&next));
    settle_v1(baseline);
    assert!(
        !rig.durable_v1(0),
        "both gap workers hold before their claims"
    );
    assert!(
        !inbox.has_v1(grant_v1(5)),
        "B still holds the GRANT reserve"
    );
    let rolled = Instant::now();
    win_locally_v1(&rig, keys[0].1);
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        block_ordinary_workers: true,
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(5)).is_some(),
        "the next gap's RTS is granted"
    );
    let took = rolled.elapsed();
    let bound = bound_v1(baseline, 1, 1);
    assert!(
        took <= bound,
        "the next gap's GRANT took {took:?}, above {bound:?}"
    );
    let sent = Instant::now();
    live.send_v1(&next);
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(5)).is_some(),
        "the next gap's record is served"
    );
    let took = sent.elapsed();
    let bound = bound_v1(baseline, 1, 0);
    assert!(
        took <= bound,
        "the next gap's record took {took:?}, above {bound:?}"
    );
    assert!(rig.durable_v1(1));
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(3)).is_some(), "A is judged");
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(4)).is_some(), "B is judged");
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some());
    eventually_v1("the credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// The extra gap service, the reviewer's sequence, with the only ordinary worker held:
/// 1. gap worker 1 verifies slot 0's in-credit body, holding the extra gap service, while
///    slot 0 becomes durable;
/// 2. slot 1 becomes the gap with its GRANT outstanding, and an in-credit slot-1 body waits
///    on the held ordinary worker; gap worker 2 does not take it over;
/// 3. the granted slot-1 body arrives and starts on worker 2 while worker 1 is still busy,
///    then a local submission makes slot 1 durable while worker 2 still serves it.
///
/// Releasing only the ordinary worker acknowledges the in-credit slot-1 body at once, which
/// shows no gap worker held it. Slot 2's RTS gets its GRANT within one sweep and two service
/// times (one of them for that check), measured from slot 1's durable transition.
#[test]
fn the_extra_gap_service_leaves_the_other_gap_worker_free_for_the_granted_body() {
    let settings = ReceiverSettingsV1 {
        workers: 1,
        ..ReceiverSettingsV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-extra-service",
        4,
        2_026_120_400,
        TERM_V1,
        settings,
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "extra-service", 4);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 4);
    assert_slots_v1(&keys, &[0, 1, 2, 3]);
    let inbox = InboxV1::new_v1(&live);
    let baseline = baseline_v1(&rig, &inbox, keys[3], 1);
    assert_eq!(gap_v1(&rig), Some(0));
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        block_ordinary_workers: true,
        hold_gap_before_claim: true,
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    // Slot 1 is not yet the gap: the only ordinary worker takes its body, first in the queue.
    let waiting = rig.record_v1(keys[1], 2);
    live.send_v1(&waiting);
    // Step 1: slot 0's in-credit body, queued behind it, goes to gap worker 1.
    let extra = rig.record_v1(keys[0], 3);
    live.send_v1(&extra);
    eventually_v1("both in-credit bodies are admitted", || {
        live.peer.credit_used_v1() == plus_v1(charge_v1(&waiting), charge_v1(&extra))
    });
    settle_v1(baseline);
    win_locally_v1(&rig, keys[0].1);
    // Step 2.
    assert_eq!(gap_v1(&rig), Some(1));
    let granted = rig.record_v1(keys[1], 4);
    live.send_v1(&rts_v1(&granted));
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(4)).is_some(),
        "slot 1's RTS is granted from the GRANT reserve"
    );
    let next = rig.record_v1(keys[2], 5);
    live.send_v1(&rts_v1(&next));
    // Step 3.
    live.send_v1(&granted);
    settle_v1(baseline);
    assert!(
        !rig.durable_v1(1),
        "every worker serving slot 1 is held before its claim"
    );
    let durable_at = Instant::now();
    win_locally_v1(&rig, keys[1].1);
    assert_eq!(gap_v1(&rig), Some(2));
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_gap_before_claim: true,
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    assert!(
        inbox.wait_v1(WAIT_V1, ack_v1(2)).is_some(),
        "the waiting body has no gap worker holding it"
    );
    let took = durable_at.elapsed();
    let bound = bound_v1(baseline, 1, 0);
    assert!(
        took <= bound,
        "the waiting body took {took:?}, above {bound:?}"
    );
    assert!(
        !inbox.has_v1(grant_v1(5)),
        "the granted body still holds the GRANT reserve"
    );
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_ordinary_grants: true,
        ..ReceiverHooksV1::default()
    });
    assert!(
        inbox.wait_v1(WAIT_V1, grant_v1(5)).is_some(),
        "slot 2's RTS gets its GRANT"
    );
    let took = durable_at.elapsed();
    let bound = bound_v1(baseline, 2, 1);
    assert!(
        took <= bound,
        "slot 2's GRANT took {took:?}, above {bound:?}"
    );
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(3)).is_some());
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(4)).is_some());
    live.send_v1(&next);
    assert!(inbox.wait_v1(WAIT_V1, ack_v1(5)).is_some());
    assert!(rig.durable_v1(2));
    eventually_v1("the credit returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}

/// The registration cutoff (ruling 2). A reader pauses at a closing gate: its batch is sealed
/// and `commit_with_v1` runs in another thread, kept draining by one registration the test
/// holds. Its session then closes through a verification mismatch on another of its frames, an
/// admitted complete job. The paused frame, a FAIL, is never judged, so it never halts the
/// batch; the complete jobs registered before the cutoff are judged; the batch commits.
#[test]
fn registration_cutoff_cancels_a_paused_reader_and_judges_registered_jobs() {
    let hooks = ReceiverHooksV1 {
        hold_all_workers: true,
        ..ReceiverHooksV1::default()
    };
    let mut rig = RigV1::new_v1(
        "pooled-gap-cutoff",
        4,
        2_026_120_300,
        TERM_V1,
        ReceiverSettingsV1::default(),
        hooks,
    );
    let live = live_peer_v1(&rig.receiver, "cutoff", 2);
    rig.open_v1(&[&live]);
    let keys = leases_v1(&live, 2);
    assert_slots_v1(&keys, &[0, 1]);
    let (mismatch_key, good_key) = (keys[0], keys[1]);
    // Digest-valid bytes of another slot under slot 0's lease: verification refuses them.
    let mismatch = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        mismatch_key,
        &rig.reference_v1(2),
        1,
    );
    let good = rig.record_v1(good_key, 2);
    live.send_v1(&mismatch);
    live.send_v1(&good);
    let charged = plus_v1(charge_v1(&mismatch), charge_v1(&good));
    eventually_v1("both complete jobs are admitted", || {
        live.peer.credit_used_v1() == charged
    });
    // Seal: every slot committed locally and the audit slot (the last) cross-checked.
    for slot in 0..rig.episodes.len() as u64 {
        win_locally_v1(&rig, slot);
    }
    assert_eq!(cross_check_v1(&rig, 3), IngestDecisionV1::AlreadyCommitted);
    rig.committer.seal_with_v1(|_| Ok(())).unwrap();
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Sealed);
    // One registration the test holds keeps the gate draining until the cutoff is checked.
    let held = rig.committer.register_v1();
    let committing = {
        let committer = Arc::clone(&rig.committer);
        std::thread::spawn(move || {
            committer.commit_with_v1(Duration::from_secs(120), || -> Result<(), String> {
                Ok(())
            })
        })
    };
    // A probe whose session is never open is refused only while the gate is closing.
    eventually_v1("the gate is closing", || {
        rig.committer
            .register_with_v1(&|| false, &mut || -> Result<(), String> { Ok(()) })
            .is_err()
    });
    let fail = FrameV1 {
        header: FrameHeaderV1::Fail {
            epoch: rig.receiver.epoch_v1().to_string(),
            batch: good_key.0,
            slot: good_key.1,
            generation: good_key.2,
            ledger: Vec::new(),
            reason: "a FAIL paused at the closing gate".into(),
        },
        body: Vec::new(),
    };
    live.send_v1(&fail);
    std::thread::sleep(QUIET_V1);
    assert!(
        live.peer.end_v1().is_none(),
        "the session is open while its reader waits"
    );
    assert!(!committing.is_finished(), "the gate drains");
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    eventually_v1("the mismatch closes the session", || {
        live.peer.end_v1().is_some()
    });
    let end = live.peer.end_v1().unwrap();
    assert!(end.contains("verification"), "{end}");
    eventually_v1("both registered jobs are judged", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    assert!(journal_kinds_v1(&rig, "record_refused")
        .iter()
        .any(|r| r["slot"].as_u64() == Some(mismatch_key.1)));
    // Time for the paused reader to see its session closed.
    std::thread::sleep(QUIET_V1);
    assert!(
        !committing.is_finished(),
        "the held registration still drains the gate"
    );
    drop(held);
    let committed = committing.join().unwrap();
    assert!(committed.is_ok(), "{committed:?}");
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Committed);
    std::thread::sleep(QUIET_V1);
    assert_eq!(
        rig.committer.phase_v1(),
        BatchPhaseV1::Committed,
        "the paused FAIL is never judged"
    );
    assert!(
        !rig.receiver.run_stop_v1().stopped_v1(),
        "the FAIL never halts"
    );
    assert!(journal_kinds_v1(&rig, "run_halted").is_empty());
    rig.close_v1();
}
