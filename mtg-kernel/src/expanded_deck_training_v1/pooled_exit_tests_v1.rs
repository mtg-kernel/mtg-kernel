//! M1b's receiver exits (M1b design revision 13 §6), on the receiver-level rig: a real batch's
//! committer, the receiver with its verify workers and pumps, live peers the test drives, and
//! local winners that submit the uninterrupted reference's bytes. No game is played after the
//! reference collection.

use super::pooled_frame_relay_v1::deliver_v1;
use super::pooled_frames_v1::{sha256_hex_v1, FrameHeaderV1, FrameV1, RecordIdentityV1};
use super::pooled_ingest_v1::{
    BatchPhaseV1, IngestDecisionV1, SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1,
    SubmissionV1,
};
use super::pooled_journal_v1::read_journal_v1;
use super::pooled_receiver_v1::{ReceiverHooksV1, ReceiverSettingsV1};
use super::pooled_test_support_v1::{
    held_hello_v1, live_peer_v1, pooled_test_config_v1, record_frame_v1, scripted_peer_v1,
    silent_peer_v1, test_receiver_with_v1, try_live_peer_v1, LivePeerV1, RigV1,
};
use super::*;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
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
        2_026_121_000,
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

/// B1 (revision 14): a body owns its reservation until its last reference is released, whatever
/// its id's cached outcome. A second body with another payload on an answered id binds the
/// session's credit and is held in its inline verification while its session closes and a
/// replacement opens. The closed session still holds its carve and its reader allowance: the
/// budgets show both sessions' carves, and a third session is refused at the session limit.
/// When the reader lets go, the old carve returns exactly once, the third session opens,
/// and no outcome or credit is sent again for the second body.
#[test]
fn an_answered_ids_second_body_keeps_its_reservation_across_a_close_and_reopen() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-b1",
        4,
        2_026_120_400,
        Duration::from_secs(600),
        ReceiverSettingsV1 {
            max_sessions: 2,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    );
    let settings = rig.receiver.settings.clone();
    let carve = (
        settings.session_wire_credit_bytes,
        settings.session_decoded_credit_bytes,
    );
    let live = live_peer_v1(&rig.receiver, "b1-first", 1);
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
    eventually_v1("the first body's charge returns", || {
        live.peer.credit_used_v1() == (0, 0)
    });
    let (wire_free, decoded_free, held) = rig.receiver.budgets_v1();
    assert_eq!(held, 1);
    assert!(wire_free >= 2 * carve.0 && decoded_free >= 2 * carve.1);
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        hold_inline_verification: true,
        ..ReceiverHooksV1::default()
    });
    let other_slot = (0..rig.episodes.len() as u64)
        .find(|slot| *slot != a.1)
        .unwrap();
    let second = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        a,
        &rig.reference_v1(other_slot),
        1,
    );
    let charge = charge_of_v1(&second);
    live.send_v1(&second);
    eventually_v1(
        "the reader holds the second body at its verification",
        || rig.receiver.inline_held_v1() == 1,
    );
    assert_eq!(
        live.peer.credit_used_v1(),
        charge,
        "the second body is charged to the session's credit"
    );
    // Its reader now holds the body in its inline verification. The session closes meanwhile.
    rig.receiver
        .close_session_for_test_v1(&live.peer, "the B1 exit closes the session");
    assert!(live.peer.end_v1().is_some());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        live.peer.credit_used_v1(),
        charge,
        "the body keeps its charge after its session closes"
    );
    assert_eq!(live.peer.carve_returns_v1(), 0);
    assert!(!live.peer.reader_exited_v1());
    assert_eq!(
        rig.receiver.budgets_v1(),
        (wire_free, decoded_free, 1),
        "the closed session's carve and reader allowance are still held"
    );
    // The replacement session carves its own credit beside the held one.
    let replacement = live_peer_v1(&rig.receiver, "b1-replacement", 1);
    assert_eq!(
        rig.receiver.budgets_v1(),
        (wire_free - carve.0, decoded_free - carve.1, 2),
        "both sessions' carves are counted"
    );
    let refused = try_live_peer_v1(&rig.receiver, "b1-third", 1)
        .err()
        .unwrap();
    assert!(refused.contains("reader allowance"), "{refused}");
    // The reader lets go: it refuses the wrong-lease body, then exits.
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    eventually_v1("the closed session's last release", || {
        live.peer.carve_returns_v1() == 1
            && live.peer.reader_exited_v1()
            && rig.receiver.budgets_v1() == (wire_free, decoded_free, 1)
    });
    assert_eq!(live.peer.credit_used_v1(), (0, 0));
    let third = live_peer_v1(&rig.receiver, "b1-third", 1);
    assert_eq!(
        rig.receiver.budgets_v1(),
        (wire_free - carve.0, decoded_free - carve.1, 2),
        "the old allowance is reused by the third session"
    );
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(live.peer.carve_returns_v1(), 1, "exactly once");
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
    assert!(!rig.receiver.run_stop_v1().stopped_v1(), "no conflict");
    replacement.peer.close_v1(Duration::from_secs(5));
    third.peer.close_v1(Duration::from_secs(5));
    rig.close_v1();
}

#[test]
fn the_hello_reader_keeps_its_allowance_after_the_watchdog_closes_it() {
    let root = crate::test_temp_dir_v1::TempTestDir::new_v1("pooled-hello-allowance");
    let (config, _) = pooled_test_config_v1(&root, "hello-allowance");
    let receiver = test_receiver_with_v1(
        &config,
        &root,
        ReceiverSettingsV1 {
            max_sessions: 2,
            deadline_base_ms: 2_000,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    );
    let first = live_peer_v1(&receiver, "hello-first", 1);
    let (wire_free, decoded_free, held) = receiver.budgets_v1();
    assert_eq!(held, 1);
    let wire_credit = receiver.settings.session_wire_credit_bytes;
    let decoded_credit = receiver.settings.session_decoded_credit_bytes;
    assert!(wire_free >= 2 * wire_credit && decoded_free >= 2 * decoded_credit);

    let hello = held_hello_v1(&receiver);
    hello.hold.wait_v1(WAIT_V1);
    hello.interrupted.recv_timeout(WAIT_V1).unwrap();
    assert_eq!(
        receiver.budgets_v1(),
        (wire_free - wire_credit, decoded_free - decoded_credit, 2)
    );
    let refused = silent_peer_v1(&receiver, "hello-third").err().unwrap();
    assert!(refused.contains("reader allowance"), "{refused}");

    hello.hold.release_v1();
    assert!(hello.opening.join().unwrap().is_err());
    assert_eq!(receiver.budgets_v1(), (wire_free, decoded_free, 1));
    let third = live_peer_v1(&receiver, "hello-third", 1);
    assert_eq!(
        receiver.budgets_v1(),
        (wire_free - wire_credit, decoded_free - decoded_credit, 2)
    );
    first.peer.close_v1(Duration::from_secs(5));
    third.peer.close_v1(Duration::from_secs(5));
}

/// The reference's bytes for a slot with one tensor index array replaced by `zeros` zeros:
/// two bytes each in JSON, eight in the vector and sixteen with its growth room. Its episode and
/// behavior still verify.
fn inflated_v1(reference: &[u8], zeros: usize) -> Vec<u8> {
    let mut record: Value = serde_json::from_slice(reference).unwrap();
    record["decisions"][0]["tensor"]["object_card_ids"] = json!(vec![0; zeros]);
    serde_json::to_vec(&record).unwrap()
}

/// B2 (revision 14): a record that passes the length checks but exceeds its typed bound is
/// refused before its parse, on both sides of durability: journaled with the bound as its
/// reason, its session closed, and no conflict. Its episode and behavior would verify, so on the
/// durable side it is otherwise a verified same-lease divergent record, and on the other side a
/// submission that commits.
#[test]
fn a_record_above_its_typed_bound_is_refused_on_both_sides_of_durability() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-b2",
        4,
        2_026_120_300,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let factor = rig.receiver.settings.typed_bound_factor;
    assert!(
        factor < 12,
        "zeros in an index array reach twelve typed bytes per byte"
    );
    let before = live_peer_v1(&rig.receiver, "b2-before", 1);
    let after = live_peer_v1(&rig.receiver, "b2-after", 1);
    rig.open_v1(&[&before, &after]);
    let open_key = before.next_lease_v1(WAIT_V1);
    let durable_key = after.next_lease_v1(WAIT_V1);
    assert_eq!(
        rig.commit_locally_v1(durable_key.1),
        IngestDecisionV1::Publish
    );
    for (live, key) in [(&before, open_key), (&after, durable_key)] {
        let durable = rig.durable_v1(key.1);
        let reference = rig.reference_v1(key.1);
        // Enough zeros that the record's typed size passes F times its length, with room: each
        // adds two bytes and 24 typed bytes (16 in the vector, 8 in its reallocation).
        let zeros = 2 * (factor as usize * reference.len()) / (24 - 2 * factor as usize) + 100_000;
        let body = inflated_v1(&reference, zeros);
        let typed = super::pooled_typed_bound_v1::typed_size_v1(&body, false);
        assert!(typed > factor * body.len() as u64);
        assert!(body.len() as u64 <= rig.receiver.settings.record_bound_bytes);
        let frame = record_frame_v1(&rig.receiver, &rig.lineage, &rig.behavior, key, &body, 1);
        live.send_v1(&frame);
        eventually_v1("the over-bound body's session closes", || {
            live.peer.end_v1().is_some()
        });
        let refused = journal_kinds_v1(&rig, "record_refused");
        assert!(
            refused.iter().any(|r| {
                r["slot"].as_u64() == Some(key.1)
                    && r["reason"]
                        .as_str()
                        .is_some_and(|reason| reason.contains("above its typed bound"))
            }),
            "durable {durable}: {refused:?}"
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

// Revision 13's remaining receiver exits: transmission ids, late RECORDs on the live session,
// the verification cutoff, queued verification, the stalled writer and gate drainage.

/// A rig of four episodes from `seed_base`, with a 600 s lease term.
fn rig_v1(
    label: &str,
    seed_base: u64,
    settings: ReceiverSettingsV1,
    hooks: ReceiverHooksV1,
) -> RigV1 {
    RigV1::new_v1(
        label,
        4,
        seed_base,
        Duration::from_secs(600),
        settings,
        hooks,
    )
}

/// Every verify worker held before it takes a job.
fn held_workers_v1() -> ReceiverHooksV1 {
    ReceiverHooksV1 {
        hold_all_workers: true,
        ..ReceiverHooksV1::default()
    }
}

/// A RECORD for `key` whose small body is never read: the learner refuses its header first,
/// and a small body cannot back the stream up behind the refusal.
fn tiny_record_v1(rig: &RigV1, key: (u64, u64, u64), transmission: u64) -> FrameV1 {
    record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        key,
        br#"{"small":true}"#,
        transmission,
    )
}

/// An RTS for `record`'s identity under `transmission`.
fn rts_for_v1(record: &FrameV1, transmission: u64) -> FrameV1 {
    let FrameHeaderV1::Record { identity, .. } = &record.header else {
        panic!("an RTS announces a RECORD");
    };
    FrameV1 {
        header: FrameHeaderV1::Rts {
            identity: identity.clone(),
            transmission,
        },
        body: Vec::new(),
    }
}

/// `frame` again under transmission id `id`.
fn retransmitted_v1(frame: &FrameV1, id: u64) -> FrameV1 {
    let mut frame = frame.clone();
    match &mut frame.header {
        FrameHeaderV1::Record { transmission, .. } | FrameHeaderV1::Rts { transmission, .. } => {
            *transmission = id
        }
        other => panic!("a {} frame carries no transmission id", other.kind_v1()),
    }
    frame
}

/// The identity a RECORD or RTS frame carries, to change it.
fn identity_mut_v1(frame: &mut FrameV1) -> &mut RecordIdentityV1 {
    match &mut frame.header {
        FrameHeaderV1::Record { identity, .. } | FrameHeaderV1::Rts { identity, .. } => identity,
        other => panic!("a {} frame carries no record identity", other.kind_v1()),
    }
}

/// The in-credit charge a RECORD takes at admission: its (wire, decoded) lengths.
fn charge_of_v1(frame: &FrameV1) -> (u64, u64) {
    let FrameHeaderV1::Record { identity, .. } = &frame.header else {
        panic!("only a RECORD is charged");
    };
    (identity.wire_length, identity.decoded_length)
}

/// A FAIL for `key`, with no ledger.
fn fail_frame_v1(rig: &RigV1, key: (u64, u64, u64)) -> FrameV1 {
    FrameV1 {
        header: FrameHeaderV1::Fail {
            epoch: rig.receiver.epoch_v1().into(),
            batch: key.0,
            slot: key.1,
            generation: key.2,
            ledger: Vec::new(),
            reason: "a FAIL sent after its session closed".into(),
        },
        body: Vec::new(),
    }
}

/// The reference's bytes for `slot` as a local submission from `source`, at generation 0.
fn local_submission_v1(
    rig: &RigV1,
    slot: u64,
    source: SubmissionSourceV1,
) -> (SubmissionV1, Arc<Vec<u8>>) {
    let bytes = Arc::new(rig.reference_v1(slot));
    let submission = SubmissionV1 {
        slot: slot as usize,
        generation: 0,
        source,
        kind: SubmissionKindV1::Record(SlotIdentityV1 {
            behavior_sha256: rig.behavior.clone(),
            payload_sha256: sha256_hex_v1(&bytes),
            attempt: 0,
            ledger_sha256: super::pooled_actor_v1::ledger_sha256_v1(&[]).unwrap(),
        }),
    };
    (submission, bytes)
}

/// The test for ACK `id`.
fn ack_of_v1(id: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| matches!(header, FrameHeaderV1::Ack { transmission, .. } if *transmission == id)
}

/// The test for RELEASE `id`.
fn release_of_v1(id: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| matches!(header, FrameHeaderV1::Release { transmission, .. } if *transmission == id)
}

/// The test for GRANT `id`.
fn grant_of_v1(id: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| matches!(header, FrameHeaderV1::Grant { transmission, .. } if *transmission == id)
}

/// The test for either outcome of `id`, ACK or RELEASE.
fn outcome_of_v1(id: u64) -> impl Fn(&FrameHeaderV1) -> bool {
    move |header: &FrameHeaderV1| match header {
        FrameHeaderV1::Ack { transmission, .. } | FrameHeaderV1::Release { transmission, .. } => {
            *transmission == id
        }
        _ => false,
    }
}

/// Waits for `live`'s session to close, and checks that it closed for `reason`.
fn closed_with_v1(live: &LivePeerV1, reason: &str) {
    eventually_v1("the session closes", || live.peer.end_v1().is_some());
    let end = live.peer.end_v1().unwrap();
    assert!(
        end.contains(reason),
        "closed for {end:?}, not for {reason:?}"
    );
}

/// Whether the journal holds a refusal of a record for `slot`.
fn refused_slot_v1(rig: &RigV1, slot: u64) -> bool {
    journal_kinds_v1(rig, "record_refused")
        .iter()
        .any(|r| r["slot"].as_u64() == Some(slot))
}

/// The run continues: no conflict stopped it, and the batch is still open.
fn assert_running_v1(rig: &RigV1) {
    assert!(
        !rig.receiver.run_stop_v1().stopped_v1(),
        "no conflict stops the run"
    );
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Open);
}

/// Discards the replies `live` has already received, waiting up to `quiet` for each.
fn drain_replies_v1(live: &LivePeerV1, quiet: Duration) {
    while live.next_reply_v1(quiet).is_some() {}
}

/// Sends `frame` on a session the learner has closed. The write itself may fail once the stream
/// is shut down; that failure is not what the caller asserts, so it is caught.
fn send_after_close_v1(live: &LivePeerV1, frame: &FrameV1) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| live.send_v1(frame)));
}

/// Sets its flag when dropped, so scoped helper threads stop even when an assertion fails.
struct StopOnDropV1<'a>(&'a AtomicBool);

impl Drop for StopOnDropV1<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

/// The largest in-credit charge `live`'s session shows while `during` runs, sampled every
/// millisecond, with `during`'s result.
fn peak_credit_during_v1<T>(live: &LivePeerV1, during: impl FnOnce() -> T) -> ((u64, u64), T) {
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let sampler = scope.spawn(|| {
            let mut peak = (0, 0);
            while !done.load(Ordering::Acquire) {
                let (wire, decoded) = live.peer.credit_used_v1();
                peak = (peak.0.max(wire), peak.1.max(decoded));
                std::thread::sleep(Duration::from_millis(1));
            }
            peak
        });
        let result = {
            let _done = StopOnDropV1(&done);
            during()
        };
        (sampler.join().unwrap(), result)
    })
}

/// Reads `live`'s replies into `acked`, the ids it has acknowledged, until `enough` holds. A
/// RELEASE fails the test, and so does a minute without enough.
fn collect_acks_v1(
    live: &LivePeerV1,
    acked: &mut BTreeSet<u64>,
    enough: impl Fn(&BTreeSet<u64>) -> bool,
) {
    let deadline = Instant::now() + WAIT_V1;
    while !enough(&*acked) {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(
            !left.is_zero(),
            "{}: the ACKs did not come in time",
            live.peer.name
        );
        match live.next_reply_v1(left.min(Duration::from_millis(100))) {
            Some(FrameHeaderV1::Ack { transmission, .. }) => {
                acked.insert(transmission);
            }
            Some(FrameHeaderV1::Release { transmission, .. }) => {
                panic!("{}: RELEASE for {transmission}", live.peer.name)
            }
            _ => {}
        }
    }
}

/// §2, a repeated RTS: an RTS needs an unused id. One that repeats a granted id has no bytes to
/// judge, so it closes the session (S1), with no conflict.
#[test]
fn ids_a_repeated_rts_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-repeated-rts",
        2_026_121_000,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "repeated-rts", 1);
    rig.open_v1(&[&live]);
    let key = live.next_lease_v1(WAIT_V1);
    let rts = rts_for_v1(&tiny_record_v1(&rig, key, 1), 1);
    live.send_v1(&rts);
    assert!(
        reply_within_v1(&live, WAIT_V1, grant_of_v1(1)).is_some(),
        "the first RTS is granted"
    );
    live.send_v1(&rts);
    closed_with_v1(&live, "a repeated RTS");
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, a body before its GRANT: with ordinary GRANTs held, a RECORD whose id still awaits its
/// GRANT closes the session, before its body is read.
#[test]
fn ids_a_body_before_its_grant_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-before-grant",
        2_026_120_300,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1 {
            hold_ordinary_grants: true,
            ..ReceiverHooksV1::default()
        },
    );
    let live = live_peer_v1(&rig.receiver, "before-grant", 2);
    rig.open_v1(&[&live]);
    let first = live.next_lease_v1(WAIT_V1);
    let second = live.next_lease_v1(WAIT_V1);
    // The gap's RTS is granted from the GRANT reserve even while ordinary GRANTs are held, so
    // the RTS names the slot after the gap.
    let key = if first.1 > second.1 { first } else { second };
    assert_ne!(
        rig.committer.with_table_v1(|table| table.gap_v1()),
        Some(key.1 as usize)
    );
    let record = tiny_record_v1(&rig, key, 1);
    live.send_v1(&rts_for_v1(&record, 1));
    assert!(
        reply_within_v1(&live, Duration::from_millis(500), grant_of_v1(1)).is_none(),
        "the ordinary GRANT is held"
    );
    live.send_v1(&record);
    closed_with_v1(&live, "a body its id's state does not admit");
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, a granted body that differs from its RTS: a RECORD under a granted id must carry its
/// RTS's identity and both its lengths. One whose payload digest, decoded length or wire
/// length differs closes its session before anything is allocated for it.
#[test]
fn ids_a_granted_body_that_differs_from_its_rts_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-granted-differs",
        2_026_120_400,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let peers = [
        live_peer_v1(&rig.receiver, "differs-digest", 1),
        live_peer_v1(&rig.receiver, "differs-decoded", 1),
        live_peer_v1(&rig.receiver, "differs-wire", 1),
    ];
    rig.open_v1(&[&peers[0], &peers[1], &peers[2]]);
    for (index, live) in peers.iter().enumerate() {
        let key = live.next_lease_v1(WAIT_V1);
        let record = tiny_record_v1(&rig, key, 1);
        live.send_v1(&rts_for_v1(&record, 1));
        assert!(
            reply_within_v1(live, WAIT_V1, grant_of_v1(1)).is_some(),
            "{}: the RTS is granted",
            live.peer.name
        );
        let mut changed = record.clone();
        let what = match index {
            0 => {
                identity_mut_v1(&mut changed).payload_sha256 = sha256_hex_v1(b"another payload");
                "its payload digest"
            }
            1 => {
                identity_mut_v1(&mut changed).decoded_length += 1;
                "its decoded length"
            }
            _ => {
                identity_mut_v1(&mut changed).wire_length += 1;
                changed.body.push(0);
                "its wire length"
            }
        };
        live.send_v1(&changed);
        closed_with_v1(live, "a granted body that differs from its RTS");
        assert_eq!(
            live.peer.credit_used_v1(),
            (0, 0),
            "{what}: nothing was charged"
        );
    }
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, a second body during the first one's judgment: with every verify worker held, a RECORD
/// whose id is admitted closes the session. The first body, admitted before the close, is
/// still judged once the workers are released, and its slot commits.
#[test]
fn ids_a_second_body_during_the_first_ones_judgment_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-during-judgment",
        2_026_121_000,
        ReceiverSettingsV1::default(),
        held_workers_v1(),
    );
    let live = live_peer_v1(&rig.receiver, "during-judgment", 1);
    rig.open_v1(&[&live]);
    let key = live.next_lease_v1(WAIT_V1);
    live.send_v1(&rig.record_v1(key, 1));
    live.send_v1(&tiny_record_v1(&rig, key, 1));
    closed_with_v1(&live, "a body its id's state does not admit");
    assert!(!rig.durable_v1(key.1), "the first body waits for a worker");
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    eventually_v1("the first body, admitted before the close, commits", || {
        rig.durable_v1(key.1)
    });
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, a second body naming another binding: the first body for A is acknowledged; a body under
/// the same answered id for B, a binding also issued on this session, closes the session, and
/// B is not committed.
#[test]
fn ids_a_second_body_naming_another_binding_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-another-binding",
        2_026_120_300,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "another-binding", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    live.send_v1(&rig.record_v1(a, 1));
    assert!(
        reply_within_v1(&live, WAIT_V1, ack_of_v1(1)).is_some(),
        "the first body is acknowledged"
    );
    // A's outcome frees the peer's capacity, so the pump issues B on the same session.
    let b = live.next_lease_v1(WAIT_V1);
    assert_ne!(a.1, b.1);
    live.send_v1(&tiny_record_v1(&rig, b, 1));
    closed_with_v1(&live, "a second body naming another binding");
    assert!(!rig.durable_v1(b.1));
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §4.9, the id history limit: with a limit of two ids, two RTSs are granted, and a third id
/// closes the session (S1), so the id table stays bounded.
#[test]
fn ids_the_id_history_limit_closes_the_session() {
    let mut rig = rig_v1(
        "pooled-ids-history-limit",
        2_026_120_400,
        ReceiverSettingsV1 {
            id_history_limit: 2,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    );
    // Two workers allow four RTSs awaiting GRANT, so the allowance never closes it first.
    let live = live_peer_v1(&rig.receiver, "history-limit", 2);
    rig.open_v1(&[&live]);
    let key = live.next_lease_v1(WAIT_V1);
    let record = tiny_record_v1(&rig, key, 1);
    for id in 1..=2 {
        live.send_v1(&rts_for_v1(&record, id));
        assert!(
            reply_within_v1(&live, WAIT_V1, grant_of_v1(id)).is_some(),
            "RTS {id} is granted"
        );
    }
    live.send_v1(&rts_for_v1(&record, 3));
    closed_with_v1(&live, "the session's id history limit");
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, an identical second body on a durable slot: the first body is acknowledged and commits.
/// The same bytes again under the answered id take the durable path and get the cached ACK,
/// while the session's credit shows no charge, and the session stays open.
#[test]
fn ids_an_identical_second_body_on_a_durable_slot_gets_the_cached_ack_with_no_credit() {
    let mut rig = rig_v1(
        "pooled-ids-cached-ack",
        2_026_121_000,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "cached-ack", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    let record = rig.record_v1(a, 1);
    live.send_v1(&record);
    assert!(
        reply_within_v1(&live, WAIT_V1, ack_of_v1(1)).is_some(),
        "the first body is acknowledged"
    );
    assert!(rig.durable_v1(a.1));
    assert_eq!(
        live.peer.credit_used_v1(),
        (0, 0),
        "the first charge returned"
    );
    let (peak, answer) = peak_credit_during_v1(&live, || {
        live.send_v1(&record);
        reply_within_v1(&live, WAIT_V1, outcome_of_v1(1))
    });
    assert!(
        matches!(
            answer,
            Some(FrameHeaderV1::Ack {
                transmission: 1,
                ..
            })
        ),
        "the cached outcome: {answer:?}"
    );
    assert_eq!(peak, (0, 0), "the second body charged nothing");
    assert_eq!(live.peer.credit_used_v1(), (0, 0));
    assert!(live.peer.end_v1().is_none(), "the session stays open");
    assert_running_v1(&rig);
    rig.close_v1();
}

/// §2, a cached RELEASE always wins: the first body's publication meets a journal failure (P3)
/// and gets RELEASE, and a local winner then commits the slot. The identical body again under
/// the answered id gets RELEASE again on the now durable slot, never ACK, and charges nothing.
#[test]
fn ids_after_a_release_an_identical_second_body_gets_release_again_with_no_credit() {
    let mut rig = rig_v1(
        "pooled-ids-cached-release",
        2_026_120_300,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "cached-release", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    rig.committer.fail_journal_for_test_v1(a.1 as usize);
    let record = rig.record_v1(a, 1);
    live.send_v1(&record);
    assert!(
        reply_within_v1(&live, WAIT_V1, release_of_v1(1)).is_some(),
        "the journal failure releases the first body"
    );
    assert!(!rig.durable_v1(a.1));
    assert!(journal_kinds_v1(&rig, "local_error")
        .iter()
        .any(|r| r["slot"].as_u64() == Some(a.1)));
    assert_eq!(rig.commit_locally_v1(a.1), IngestDecisionV1::Publish);
    assert!(rig.durable_v1(a.1));
    let (peak, answer) = peak_credit_during_v1(&live, || {
        live.send_v1(&record);
        reply_within_v1(&live, WAIT_V1, outcome_of_v1(1))
    });
    assert!(
        matches!(
            answer,
            Some(FrameHeaderV1::Release {
                transmission: 1,
                ..
            })
        ),
        "the cached outcome: {answer:?}"
    );
    assert!(
        reply_within_v1(&live, Duration::from_millis(500), ack_of_v1(1)).is_none(),
        "an id answered with RELEASE is never acknowledged"
    );
    assert_eq!(peak, (0, 0), "the second body charged nothing");
    assert!(live.peer.end_v1().is_none(), "the session stays open");
    assert_running_v1(&rig);
    rig.close_v1();
}

/// Late RECORDs, durable and identical (envelope `none`): a local winner commits a slot leased
/// to the live peer. The reference's bytes for it under a fresh id take the durable fast path
/// and get ACK, with no charge, and the session stays open.
#[test]
fn late_record_identical_on_a_durable_slot_gets_ack() {
    let mut rig = rig_v1(
        "pooled-late-durable",
        2_026_120_400,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "late-durable", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    assert_eq!(rig.commit_locally_v1(a.1), IngestDecisionV1::Publish);
    let (peak, answer) = peak_credit_during_v1(&live, || {
        live.send_v1(&rig.record_v1(a, 1));
        reply_within_v1(&live, WAIT_V1, outcome_of_v1(1))
    });
    assert!(
        matches!(
            answer,
            Some(FrameHeaderV1::Ack {
                transmission: 1,
                ..
            })
        ),
        "{answer:?}"
    );
    assert_eq!(
        peak,
        (0, 0),
        "a durable identical body needs no reservation"
    );
    assert!(live.peer.end_v1().is_none());
    assert_running_v1(&rig);
    rig.close_v1();
}

/// Late RECORDs, pending: with every verify worker held, the live peer's body is admitted and
/// queued. The local winner's submission for the slot then fails at its journal append (P3), so
/// nothing commits. Released, the queued body is judged on its own: it publishes, gets ACK, and
/// its charge returns once.
#[test]
fn late_record_pending_publishes_after_the_local_submission_fails() {
    let mut rig = rig_v1(
        "pooled-late-pending",
        2_026_121_000,
        ReceiverSettingsV1::default(),
        held_workers_v1(),
    );
    let live = live_peer_v1(&rig.receiver, "late-pending", 1);
    rig.open_v1(&[&live]);
    let a = live.next_lease_v1(WAIT_V1);
    let record = rig.record_v1(a, 1);
    live.send_v1(&record);
    eventually_v1("the body is admitted in credit", || {
        live.peer.credit_used_v1() == charge_of_v1(&record)
    });
    rig.committer.fail_journal_for_test_v1(a.1 as usize);
    let (local, bytes) = local_submission_v1(&rig, a.1, SubmissionSourceV1::Local { worker: 0 });
    assert!(
        rig.committer
            .submit_v1(&local, Some(&bytes), None, Vec::new())
            .is_err(),
        "the local winner's journal append fails"
    );
    assert!(!rig.durable_v1(a.1), "nothing committed");
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(
        reply_within_v1(&live, WAIT_V1, ack_of_v1(1)).is_some(),
        "the remote body publishes"
    );
    assert!(rig.durable_v1(a.1));
    let identities = journal_kinds_v1(&rig, "identity");
    assert!(
        identities.iter().any(|r| {
            r["slot"].as_u64() == Some(a.1)
                && r["source"]
                    .as_str()
                    .is_some_and(|source| source.starts_with("Remote"))
        }),
        "{identities:?}"
    );
    assert_eq!(live.peer.credit_used_v1(), (0, 0));
    assert_running_v1(&rig);
    rig.close_v1();
}

/// Late RECORDs, expired and unused: with a 4 s lease term and a session credit too small for
/// any body, the live peer's RTS is granted, and its lease is left to expire with nothing
/// committed (the rig runs no local worker). The body then binds the grant its RTS received,
/// which is bound to the transmission and not the lease, and as the first valid submission it
/// commits and gets ACK.
#[test]
fn late_record_for_an_expired_unused_lease_binds_its_grant_and_commits() {
    let term = Duration::from_secs(4);
    let mut rig = RigV1::new_v1(
        "pooled-late-expired",
        4,
        2_026_120_300,
        term,
        ReceiverSettingsV1 {
            session_wire_credit_bytes: 1,
            session_decoded_credit_bytes: 1,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "late-expired", 1);
    rig.open_v1(&[&live]);
    let key = live.next_lease_v1(WAIT_V1);
    let leased = Instant::now();
    let record = rig.record_v1(key, 1);
    // The RTS goes halfway through the term, so the grant is due (§4.9: within one term of its
    // sending) half a term after the lease expires.
    std::thread::sleep(term / 2);
    live.send_v1(&rts_for_v1(&record, 1));
    assert!(
        reply_within_v1(&live, WAIT_V1, grant_of_v1(1)).is_some(),
        "the RTS is granted"
    );
    let expired = leased + term + Duration::from_millis(600);
    std::thread::sleep(expired.saturating_duration_since(Instant::now()));
    assert!(live.peer.end_v1().is_none(), "the grant is not yet due");
    assert!(
        !rig.durable_v1(key.1),
        "nothing committed while the lease ran"
    );
    live.send_v1(&record);
    assert!(
        reply_within_v1(&live, WAIT_V1, ack_of_v1(1)).is_some(),
        "the body for the expired lease is the first valid submission"
    );
    assert!(rig.durable_v1(key.1));
    assert_eq!(
        live.peer.credit_used_v1(),
        (0, 0),
        "the credit was never used"
    );
    assert_running_v1(&rig);
    rig.close_v1();
}

/// The verification cutoff (S1, ruling 6): with every verify worker held, a valid body and then
/// a malformed one are admitted on one session. Released, the malformed body is refused and
/// its session closes; the valid body, admitted before the close, is still judged and commits;
/// and a FAIL sent after the close is never admitted, so it neither fails the batch nor stops
/// the run.
#[test]
fn verification_cutoff_judges_admitted_jobs_and_admits_nothing_after_the_close() {
    let mut rig = rig_v1(
        "pooled-exit-cutoff",
        2_026_120_400,
        ReceiverSettingsV1::default(),
        held_workers_v1(),
    );
    let live = live_peer_v1(&rig.receiver, "cutoff", 2);
    rig.open_v1(&[&live]);
    let valid_key = live.next_lease_v1(WAIT_V1);
    let malformed_key = live.next_lease_v1(WAIT_V1);
    let valid = rig.record_v1(valid_key, 1);
    let malformed = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        malformed_key,
        &malformed_v1(),
        2,
    );
    live.send_v1(&valid);
    live.send_v1(&malformed);
    let (valid_wire, valid_decoded) = charge_of_v1(&valid);
    let (malformed_wire, malformed_decoded) = charge_of_v1(&malformed);
    let both = (
        valid_wire + malformed_wire,
        valid_decoded + malformed_decoded,
    );
    eventually_v1("both bodies are admitted", || {
        live.peer.credit_used_v1() == both
    });
    assert!(
        live.peer.end_v1().is_none(),
        "nothing is judged while the workers are held"
    );
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    closed_with_v1(&live, "a record failed verification");
    eventually_v1("the valid admitted job is judged", || {
        rig.durable_v1(valid_key.1)
    });
    assert!(refused_slot_v1(&rig, malformed_key.1));
    assert_running_v1(&rig);
    // A FAIL for the session's own binding: admitted against the open batch, it would fail it.
    send_after_close_v1(&live, &fail_frame_v1(&rig, malformed_key));
    std::thread::sleep(Duration::from_millis(500));
    assert_running_v1(&rig);
    assert!(
        journal_kinds_v1(&rig, "batch_failed").is_empty(),
        "the FAIL after the close is never admitted"
    );
    assert!(!rig.durable_v1(malformed_key.1));
    rig.close_v1();
}

/// Queued verification (ruling 1), envelope `none`: with every verify worker held, a valid body
/// and a malformed one are queued on two sessions, and local winners commit both slots before
/// either body's first decode. Released, each body is still decoded and verified before its
/// identity is compared: the valid one gets ACK; the malformed one is refused and closes its
/// session, never a conflict, and the run continues.
#[test]
fn queued_verification_decodes_each_body_after_its_slot_commits() {
    let mut rig = rig_v1(
        "pooled-exit-queued",
        2_026_121_000,
        ReceiverSettingsV1::default(),
        held_workers_v1(),
    );
    let valid_peer = live_peer_v1(&rig.receiver, "queued-valid", 1);
    let malformed_peer = live_peer_v1(&rig.receiver, "queued-malformed", 1);
    rig.open_v1(&[&valid_peer, &malformed_peer]);
    let valid_key = valid_peer.next_lease_v1(WAIT_V1);
    let malformed_key = malformed_peer.next_lease_v1(WAIT_V1);
    let valid = rig.record_v1(valid_key, 1);
    let malformed = record_frame_v1(
        &rig.receiver,
        &rig.lineage,
        &rig.behavior,
        malformed_key,
        &malformed_v1(),
        1,
    );
    valid_peer.send_v1(&valid);
    malformed_peer.send_v1(&malformed);
    // A charge is taken once the ordinary path is chosen, so each body is bound to be queued.
    eventually_v1("the valid body is admitted", || {
        valid_peer.peer.credit_used_v1() == charge_of_v1(&valid)
    });
    eventually_v1("the malformed body is admitted", || {
        malformed_peer.peer.credit_used_v1() == charge_of_v1(&malformed)
    });
    for key in [valid_key, malformed_key] {
        assert_eq!(rig.commit_locally_v1(key.1), IngestDecisionV1::Publish);
    }
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    assert!(
        reply_within_v1(&valid_peer, WAIT_V1, ack_of_v1(1)).is_some(),
        "the verified identical body is acknowledged"
    );
    closed_with_v1(&malformed_peer, "a record failed verification");
    assert!(refused_slot_v1(&rig, malformed_key.1));
    assert!(valid_peer.peer.end_v1().is_none());
    assert!(rig.durable_v1(valid_key.1) && rig.durable_v1(malformed_key.1));
    assert_running_v1(&rig);
    rig.close_v1();
}

/// A stalled writer (§4.11): writes stall once their send is decided. The first session's ACK
/// is decided and its writer stalls. A run stop set meanwhile completes at once, since no
/// writer holds the run stop lock while it writes; the watchdog closes the stalled session only
/// once its write deadline passes; and after the stop, a second session's RTS and body are
/// answered with RELEASE alone: no GRANT, ACK or other frame is decided.
#[test]
fn a_stalled_writer_does_not_block_the_stop_and_only_release_is_decided_after_it() {
    let base = Duration::from_millis(3_000);
    let mut rig = rig_v1(
        "pooled-exit-stalled-writer",
        2_026_120_300,
        ReceiverSettingsV1 {
            deadline_base_ms: 3_000,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    );
    let stalled = live_peer_v1(&rig.receiver, "stalled-writer", 2);
    let other = live_peer_v1(&rig.receiver, "after-the-stop", 1);
    rig.open_v1(&[&stalled, &other]);
    let first = stalled.next_lease_v1(WAIT_V1);
    let second = stalled.next_lease_v1(WAIT_V1);
    let other_key = other.next_lease_v1(WAIT_V1);
    // Each session's GAP came before its LEASEs; nothing else is owed to either.
    drain_replies_v1(&stalled, Duration::from_millis(200));
    drain_replies_v1(&other, Duration::from_millis(200));
    // The stalled session's slot after the gap: its commit moves no gap, so no GAP is decided
    // for the other session, whose writer stays idle while writes stall.
    let key = if first.1 > second.1 { first } else { second };
    rig.receiver.set_hooks_v1(ReceiverHooksV1 {
        stall_writes: true,
        ..ReceiverHooksV1::default()
    });
    let sent = Instant::now();
    stalled.send_v1(&rig.record_v1(key, 1));
    eventually_v1("the body commits", || rig.durable_v1(key.1));
    // Its ACK is decided at once, before the stop, and its write stalls.
    std::thread::sleep(Duration::from_millis(200));
    let stopping = Instant::now();
    rig.receiver
        .run_stop_v1()
        .stop_v1("the stalled-writer exit stops the run");
    let took = stopping.elapsed();
    assert!(
        took < Duration::from_millis(500),
        "the stop waited {took:?} on a stalled write"
    );
    assert!(
        stalled.peer.end_v1().is_none(),
        "the write deadline has not passed yet"
    );
    closed_with_v1(&stalled, "a read or write missed its deadline");
    let closed = sent.elapsed();
    assert!(
        closed >= base,
        "closed {closed:?} after the send, before its write deadline"
    );
    // Only the ACK decided before the stop may have reached the stalled peer.
    while let Some(reply) = stalled.next_reply_v1(Duration::from_millis(200)) {
        assert!(
            matches!(
                reply,
                FrameHeaderV1::Ack {
                    transmission: 1,
                    ..
                } | FrameHeaderV1::Release { .. }
                    | FrameHeaderV1::Bye {}
            ),
            "{reply:?} reached the stalled peer"
        );
    }
    // After the stop: an RTS whose GRANT would be decided now, and a valid body, which the
    // stopped run judges as evidence only.
    rig.receiver.set_hooks_v1(ReceiverHooksV1::default());
    let record = rig.record_v1(other_key, 2);
    other.send_v1(&rts_for_v1(&record, 1));
    other.send_v1(&record);
    let after_stop = |reply: &FrameHeaderV1| {
        matches!(reply, FrameHeaderV1::Release { .. } | FrameHeaderV1::Bye {})
    };
    let deadline = Instant::now() + WAIT_V1;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let reply = other
            .next_reply_v1(left)
            .expect("the body's RELEASE in time");
        assert!(after_stop(&reply), "{reply:?} was decided after the stop");
        if release_of_v1(2)(&reply) {
            break;
        }
    }
    while let Some(reply) = other.next_reply_v1(Duration::from_millis(500)) {
        assert!(after_stop(&reply), "{reply:?} was decided after the stop");
    }
    assert!(
        other.peer.end_v1().is_none(),
        "the idle session's writer never stalled"
    );
    assert!(journal_kinds_v1(&rig, "late_after_stop")
        .iter()
        .any(|r| r["slot"].as_u64() == Some(other_key.1)));
    rig.close_v1();
}

/// Gate drainage through the receiver (A1, §4.2): a 4-slot batch is sealed from local winners,
/// the audit slot cross-checked. Two live peers, each holding a binding issued before the seal,
/// keep sending their slot's identical bytes under fresh ids, so their durable replays overlap.
/// The commit gate still closes within its wait: new admissions pause and the registered
/// replays drain. The paused replays then resume and are judged as committed-batch frames:
/// replays sent after the commit are acknowledged, every replay gets ACK, and the run goes on.
#[test]
fn gate_drainage_commits_while_two_sessions_send_durable_replays() {
    let mut rig = rig_v1(
        "pooled-exit-gate-drain",
        2_026_120_400,
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let first = live_peer_v1(&rig.receiver, "drain-first", 1);
    let second = live_peer_v1(&rig.receiver, "drain-second", 1);
    rig.open_v1(&[&first, &second]);
    let keys = [first.next_lease_v1(WAIT_V1), second.next_lease_v1(WAIT_V1)];
    for slot in 0..rig.episodes.len() as u64 {
        assert_eq!(rig.commit_locally_v1(slot), IngestDecisionV1::Publish);
    }
    // The audit slot, the last, owes a cross-check: a second identical local submission.
    let audit = rig.episodes.len() as u64 - 1;
    let (check, bytes) =
        local_submission_v1(&rig, audit, SubmissionSourceV1::CrossCheck { worker: 0 });
    let outcome = rig
        .committer
        .submit_v1(&check, Some(&bytes), None, Vec::new())
        .unwrap();
    assert_eq!(outcome.decision, IngestDecisionV1::AlreadyCommitted);
    rig.committer.seal_with_v1(|_| Ok(())).unwrap();
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Sealed);
    let peers = [&first, &second];
    let frames = [rig.record_v1(keys[0], 1), rig.record_v1(keys[1], 1)];
    let last_sent = [AtomicU64::new(0), AtomicU64::new(0)];
    let stop = AtomicBool::new(false);
    let mut acked = [BTreeSet::new(), BTreeSet::new()];
    let sent: Vec<Vec<u64>> = std::thread::scope(|scope| {
        let stopping = StopOnDropV1(&stop);
        let senders: Vec<_> = peers
            .iter()
            .zip(&frames)
            .zip(&last_sent)
            .map(|((live, frame), last)| {
                let stop = &stop;
                scope.spawn(move || {
                    let mut sent = Vec::new();
                    while !stop.load(Ordering::Acquire) {
                        let id = sent.len() as u64 + 1;
                        last.store(id, Ordering::Release);
                        live.send_v1(&retransmitted_v1(frame, id));
                        sent.push(id);
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    sent
                })
            })
            .collect();
        // Both sessions are replaying before the gate starts to close.
        for (live, acked) in peers.iter().zip(acked.iter_mut()) {
            collect_acks_v1(live, acked, |acked| !acked.is_empty());
        }
        let committed = rig
            .committer
            .commit_with_v1(Duration::from_secs(20), || Ok(()));
        assert!(committed.is_ok(), "{committed:?}");
        assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Committed);
        // A replay sent after the commit returned is admitted after the gate closed, so once
        // one per session is acknowledged, frames were judged against the committed batch.
        for ((live, acked), last) in peers.iter().zip(acked.iter_mut()).zip(&last_sent) {
            let floor = last.load(Ordering::Acquire);
            collect_acks_v1(live, acked, |acked| {
                acked.range(floor + 1..).next().is_some()
            });
        }
        drop(stopping);
        senders
            .into_iter()
            .map(|sender| sender.join().unwrap())
            .collect()
    });
    for ((live, acked), sent) in peers.iter().zip(acked.iter_mut()).zip(&sent) {
        // Every replay, the paused ones included, is judged and acknowledged.
        let ids: BTreeSet<u64> = sent.iter().copied().collect();
        collect_acks_v1(live, acked, |acked| ids.is_subset(acked));
        assert!(
            live.peer.end_v1().is_none(),
            "{}: the session stays open",
            live.peer.name
        );
    }
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    assert_eq!(journal_kinds_v1(&rig, "batch_committed").len(), 1);
    rig.close_v1();
}

/// A local submission of `bytes` for `slot`, as a local worker's reissue would submit it.
fn submit_locally_v1(rig: &RigV1, slot: u64, bytes: Vec<u8>) -> IngestDecisionV1 {
    let bytes = Arc::new(bytes);
    let submission = SubmissionV1 {
        slot: slot as usize,
        generation: 0,
        source: SubmissionSourceV1::Local { worker: 0 },
        kind: SubmissionKindV1::Record(SlotIdentityV1 {
            behavior_sha256: rig.behavior.clone(),
            payload_sha256: sha256_hex_v1(&bytes),
            attempt: 0,
            ledger_sha256: super::pooled_actor_v1::ledger_sha256_v1(&[]).unwrap(),
        }),
    };
    rig.committer
        .submit_v1(&submission, Some(&bytes), None, Vec::new())
        .unwrap()
        .decision
}

/// P3's opening, shared by both outcomes: a remote record's payload is published, but its
/// journal append fails (the hook), so the slot is not complete. The transmission gets RELEASE,
/// and its lease ends, so the slot is reissued locally. Returns the record and its file's path.
fn p3_journal_failure_v1(rig: &RigV1, live: &LivePeerV1) -> (u64, FrameV1, PathBuf) {
    let key = live.next_lease_v1(WAIT_V1);
    rig.committer.fail_journal_for_test_v1(key.1 as usize);
    let frame = rig.record_v1(key, 1);
    live.send_v1(&frame);
    assert!(
        reply_within_v1(live, WAIT_V1, |header| {
            matches!(
                header,
                FrameHeaderV1::Release {
                    transmission: 1,
                    ..
                }
            )
        })
        .is_some(),
        "a local failure gives the transmission RELEASE"
    );
    assert!(!rig.durable_v1(key.1), "the slot is not complete");
    assert!(
        live.peer.end_v1().is_none(),
        "a local failure blames no one"
    );
    let path = rig.root.join(format!(
        "rig/iterations/000000/attempt-000000/collect/episode-{:04}.json",
        key.1
    ));
    assert!(
        path.exists(),
        "the payload was published before the journal append"
    );
    (key.1, frame, path)
}

/// P3, as A2 amends it, with an equal local record. After the journal failure, the local
/// reissue's equal record adopts the existing file with no relink, journals and completes. The
/// recorded copy, presented later on a replacement session, is refused and counted: never
/// acknowledged, never judged. The run continues.
#[test]
fn p3_a_journal_failure_is_reissued_locally_and_an_equal_record_adopts_the_file() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-p3-equal",
        4,
        2_026_121_000,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "p3-equal", 1);
    rig.open_v1(&[&live]);
    let (slot, frame, path) = p3_journal_failure_v1(&rig, &live);
    let modified = fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(rig.commit_locally_v1(slot), IngestDecisionV1::Publish);
    assert!(rig.durable_v1(slot));
    assert_eq!(
        fs::metadata(&path).unwrap().modified().unwrap(),
        modified,
        "the existing file is adopted, with no relink"
    );
    assert_eq!(fs::read(&path).unwrap(), rig.reference_v1(slot));
    let refused = rig.receiver.refused_bindings_v1();
    let (late, mut script, _replies) = scripted_peer_v1(&rig.receiver, "p3-equal-late");
    deliver_v1(&mut script, &frame).unwrap();
    eventually_v1("the replacement session closes", || late.end_v1().is_some());
    assert_eq!(
        rig.receiver.refused_bindings_v1(),
        refused + 1,
        "refused and counted"
    );
    assert!(!rig.receiver.run_stop_v1().stopped_v1());
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Open);
    live.peer.close_v1(Duration::from_secs(5));
    rig.close_v1();
}

/// P3 with a divergent local record: after the journal failure, the local reissue's record
/// differs from the published file. The comparison with the existing file under the slot's lock
/// is a conflict, so the open batch fails: the stop exit, with the remote record's file left as
/// it was.
#[test]
fn p3_a_divergent_local_record_after_a_journal_failure_takes_the_stop_exit() {
    let mut rig = RigV1::new_v1(
        "pooled-exit-p3-divergent",
        4,
        2_026_120_300,
        Duration::from_secs(600),
        ReceiverSettingsV1::default(),
        ReceiverHooksV1::default(),
    );
    let live = live_peer_v1(&rig.receiver, "p3-divergent", 1);
    rig.open_v1(&[&live]);
    let (slot, _frame, path) = p3_journal_failure_v1(&rig, &live);
    let divergent = divergent_v1(&rig.reference_v1(slot));
    assert!(matches!(
        submit_locally_v1(&rig, slot, divergent),
        IngestDecisionV1::FailBatch { .. }
    ));
    assert_eq!(rig.committer.phase_v1(), BatchPhaseV1::Failed);
    assert!(rig.receiver.run_stop_v1().stopped_v1());
    assert_eq!(
        fs::read(&path).unwrap(),
        rig.reference_v1(slot),
        "the file stands"
    );
    live.peer.close_v1(Duration::from_secs(5));
    rig.close_v1();
}
