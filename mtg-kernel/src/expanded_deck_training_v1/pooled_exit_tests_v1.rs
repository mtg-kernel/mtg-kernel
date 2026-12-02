//! M1b's receiver exits (M1b design revision 12 §6), on the receiver-level rig: a real batch's
//! committer, the receiver with its verify workers and pumps, live peers the test drives, and
//! local winners that submit the uninterrupted reference's bytes. No game is played after the
//! reference collection.

use super::pooled_frames_v1::FrameHeaderV1;
use super::pooled_ingest_v1::{BatchPhaseV1, IngestDecisionV1};
use super::pooled_journal_v1::read_journal_v1;
use super::pooled_receiver_v1::{ReceiverHooksV1, ReceiverSettingsV1};
use super::pooled_test_support_v1::{live_peer_v1, record_frame_v1, LivePeerV1, RigV1};
use super::*;
use std::time::{Duration, Instant};

const WAIT_V1: Duration = Duration::from_secs(60);

/// Polls `condition` until it holds, or fails after a minute.
fn eventually_v1(what: &str, condition: impl Fn() -> bool) {
    let deadline = Instant::now() + WAIT_V1;
    while !condition() {
        assert!(Instant::now() < deadline, "{what}: not in time");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The next reply from `live` that `wanted` accepts within `timeout`, if any.
fn reply_within_v1(
    live: &LivePeerV1,
    timeout: Duration,
    wanted: impl Fn(&FrameHeaderV1) -> bool,
) -> Option<FrameHeaderV1> {
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match live.next_reply_v1(left) {
            Some(header) if wanted(&header) => return Some(header),
            Some(_) => {}
            None => return None,
        }
    }
}

/// A verified same-lease divergent record: the reference's bytes with one member that full
/// verification does not bind (the card database's hash) changed, so the leased episode and the
/// behavior still verify but the identity differs.
fn divergent_v1(reference: &[u8]) -> Vec<u8> {
    let mut record: Value = serde_json::from_slice(reference).unwrap();
    record["card_db_hash"] = json!("divergent-card-db-v1");
    serde_json::to_vec(&record).unwrap()
}

/// Digest-valid JSON that typed verification refuses: no trajectory at all.
fn malformed_v1() -> Vec<u8> {
    br#"{"schema":"not a trajectory"}"#.to_vec()
}

/// The journal's records of `kind`.
fn journal_kinds_v1(rig: &RigV1, kind: &str) -> Vec<Value> {
    let (records, _) = read_journal_v1(&rig.journal).unwrap();
    records.into_iter().filter(|r| r["kind"] == kind).collect()
}

/// Revision 12, both outcomes after durability. Slot A's lease is issued to a live peer, and a
/// local winner makes A durable. Slot B's digest-valid bytes under A's header are a wrong-lease
/// body: refused, journaled, the session closed, and no conflict, so the run continues. A
/// same-lease divergent record for A (the leased episode, verified, with other bytes) is the
/// §7.3 conflict: the open batch fails.
#[test]
fn after_durability_a_wrong_lease_body_is_refused_and_a_same_lease_divergent_one_conflicts() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-r12",
        4,
        2_026_120_200,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let first = live_peer_v1(&rig.receiver, "r12-first", 1);
    let second = live_peer_v1(&rig.receiver, "r12-second", 1);
    rig.open_v1(&[&first, &second]);
    let a = first.next_lease_v1(WAIT_V1);
    let c = second.next_lease_v1(WAIT_V1);
    assert_eq!(rig.commit_locally_v1(a.1), IngestDecisionV1::Publish);
    assert_eq!(rig.commit_locally_v1(c.1), IngestDecisionV1::Publish);
    let other_slot = (0..rig.episodes.len() as u64)
        .find(|slot| *slot != a.1)
        .unwrap();
    // The wrong-lease body: another slot's bytes, digest-valid, under A's header.
    let wrong = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        a,
        &rig.reference_v1(other_slot),
        1,
    );
    first.send_v1(&wrong);
    // Its RELEASE may be lost with the closed stream (§4.9), so the close is what is asserted.
    eventually_v1("the wrong-lease session closes", || {
        first.peer.end_v1().is_some()
    });
    assert!(
        reply_within_v1(&first, Duration::from_millis(500), |header| {
            matches!(
                header,
                FrameHeaderV1::Ack {
                    transmission: 1,
                    ..
                }
            )
        })
        .is_none(),
        "a wrong-lease body is never acknowledged"
    );
    let refused = journal_kinds_v1(&rig, "record_refused");
    assert!(
        refused
            .iter()
            .any(|r| r["slot"].as_u64() == Some(a.1) && r["durable"] == true),
        "{refused:?}"
    );
    assert!(!rig.receiver.run_stop_v1().stopped_v1(), "no conflict");
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Open);
    // The verified same-lease divergent record: C's episode and behavior, one other member
    // changed, so it passes the full typed verification with other bytes.
    let divergent = divergent_v1(&rig.reference_v1(c.1));
    let frame = record_frame_v1(&rig.receiver, &rig.lineage, &rig.behavior, c, &divergent, 1);
    second.send_v1(&frame);
    eventually_v1("the divergent record fails the batch", || {
        rig.committer.phase_v1() == BatchPhaseV1::Failed
    });
    assert!(rig.receiver.run_stop_v1().stopped_v1());
    let name = format!("episode-{:04}.json", c.1);
    let collect = rig
        .root
        .join("rig/iterations/000000/attempt-000000/collect");
    assert_eq!(fs::read(collect.join(name)).unwrap(), rig.reference_v1(c.1));
    second.peer.close_v1(Duration::from_secs(5));
    rig.close_v1();
}

/// S3, a malformed trajectory on both sides of durability: a digest-valid body that typed
/// verification refuses is refused and closes its session, with no conflict, whether its slot is
/// durable or not.
#[test]
fn a_malformed_trajectory_is_refused_on_both_sides_of_durability() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-malformed",
        4,
        2_026_120_300,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let before = live_peer_v1(&rig.receiver, "malformed-before", 1);
    let after = live_peer_v1(&rig.receiver, "malformed-after", 1);
    rig.open_v1(&[&before, &after]);
    let open_key = before.next_lease_v1(WAIT_V1);
    let durable_key = after.next_lease_v1(WAIT_V1);
    assert_eq!(
        rig.commit_locally_v1(durable_key.1),
        IngestDecisionV1::Publish
    );
    for (live, key) in [(&before, open_key), (&after, durable_key)] {
        let durable = rig.durable_v1(key.1);
        let frame = record_frame_v1(
            &rig.receiver,
            &rig.lineage,
            &rig.behavior,
            key,
            &malformed_v1(),
            1,
        );
        live.send_v1(&frame);
        eventually_v1("the malformed body's session closes", || {
            live.peer.end_v1().is_some()
        });
        assert!(
            journal_kinds_v1(&rig, "record_refused")
                .iter()
                .any(|r| r["slot"].as_u64() == Some(key.1)),
            "refused, durable {durable}"
        );
        assert!(
            !rig.receiver.run_stop_v1().stopped_v1(),
            "no conflict, durable {durable}"
        );
        assert_eq!(rig.durable_v1(key.1), durable, "nothing commits");
    }
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Open);
    rig.close_v1();
}

/// S3, a wrong-lease second body on an answered id: the first body for A is acknowledged and
/// commits; a second body under the same id carrying another slot's bytes fails verification.
/// It is refused, its session closes, and no outcome is sent again, so no second credit.
#[test]
fn a_wrong_lease_second_body_on_an_answered_id_is_refused_with_no_second_credit() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-second",
        4,
        2_026_120_400,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "second-body", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    live.send_v1(&rig.record_v1(a, 1));
    assert!(
        reply_within_v1(&live, WAIT_V1, |header| {
            matches!(
                header,
                FrameHeaderV1::Ack {
                    transmission: 1,
                    ..
                }
            )
        })
        .is_some(),
        "the first body is acknowledged"
    );
    assert!(rig.durable_v1(a.1));
    let other_slot = (0..rig.episodes.len() as u64)
        .find(|slot| *slot != a.1)
        .unwrap();
    let wrong = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        a,
        &rig.reference_v1(other_slot),
        1,
    );
    live.send_v1(&wrong);
    eventually_v1("the session closes", || live.peer.end_v1().is_some());
    assert!(
        reply_within_v1(&live, Duration::from_millis(500), |header| {
            matches!(
                header,
                FrameHeaderV1::Ack {
                    transmission: 1,
                    ..
                } | FrameHeaderV1::Release {
                    transmission: 1,
                    ..
                }
            )
        })
        .is_none(),
        "no outcome is sent again for the answered id"
    );
    assert!(journal_kinds_v1(&rig, "record_refused")
        .iter()
        .any(|r| r["slot"].as_u64() == Some(a.1) && r["durable"] == true));
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    rig.close_v1();
}
