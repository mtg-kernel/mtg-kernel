//! M1b's fault cases through the receiver (E3 design v5 §7.8, as A2 amends P1 to P3; build plan
//! §4; M1b design revision 10 §6), on loopback with actors in this process and the frame relay.
//! A case whose run continues meets the §5.2 continuation exit against the uninterrupted
//! same-build reference at the same logical root; a case that stops meets the stop exit.

use super::phase1_parallel_collection::collect_parallel_v1;
use super::pooled_actor_v1::ActorHooksV1;
use super::pooled_frame_relay_v1::{deliver_v1, RelayFaultV1, RelayPlanV1, SeededPlanV1};
use super::pooled_frames_v1::{FrameHeaderV1, FrameV1};
use super::pooled_journal_v1::read_journal_v1;
use super::pooled_receiver_v1::ReceiverV1;
use super::pooled_stream_v1::{PooledConfigV1, RemotePlayV1};
use super::pooled_test_support_v1::{
    await_reply_v1, live_peer_v1, pooled_fixture_v1, pooled_test_config_with_term_v1,
    record_frame_v1, relayed_peer_v1, scripted_peer_v1, test_receiver_v1, LivePeerV1,
    RelayedPeerV1,
};
use super::*;
use crate::pooled_store_exactness_v1::{compare_stores_v1, StoreV1};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One case: a fixture and its uninterrupted in-process reference store, moved to `reference`.
struct CaseV1 {
    root: crate::test_temp_dir_v1::TempTestDir,
    source: ExpandedModelSourceV1,
    episodes: Vec<ExpandedEpisodeV1>,
    tolerance: f32,
}

impl CaseV1 {
    fn new_v1(label: &str, count: u64, seed_base: u64, tolerance: f32) -> Self {
        let (root, source, episodes) = pooled_fixture_v1(label, count, seed_base);
        let case = Self {
            root,
            source,
            episodes,
            tolerance,
        };
        case.collect_v1(None).unwrap();
        fs::rename(case.root.join("collect"), case.root.join("reference")).unwrap();
        case
    }

    fn collect_v1(&self, pooled: Option<&PooledConfigV1>) -> Result<Value, String> {
        collect_parallel_v1(
            self.source.clone(),
            self.episodes.clone(),
            2,
            self.tolerance,
            CollectionSamplerV1::Legacy,
            TrainingMathV1::PlatformLibm,
            None,
            Default::default(),
            Default::default(),
            None,
            self.root.join("collect"),
            None,
            pooled,
        )
    }

    /// The §5.2 continuation exit against the reference, for the store at `collect`.
    fn assert_exact_v1(&self, label: &str) {
        let comparison = compare_stores_v1(
            &StoreV1 {
                directory: self.root.join("reference"),
                provenance: None,
            },
            &StoreV1 {
                directory: self.root.join("collect"),
                provenance: None,
            },
            &self.root.join("collect"),
        )
        .unwrap();
        assert!(comparison.passed(), "{label}: {:?}", comparison.differences);
    }

    /// A pooled configuration with one actor, made by `peer`.
    fn remote_v1(
        &self,
        label: &str,
        lease_term: Duration,
        local_play: bool,
        peer: impl FnOnce(&Arc<ReceiverV1>) -> RelayedPeerV1,
    ) -> (PooledConfigV1, PathBuf, RelayedPeerV1) {
        let directory = self.root.join(format!("{label}.journal"));
        let (config, journal) = pooled_test_config_with_term_v1(&directory, label, lease_term);
        let receiver = test_receiver_v1(&config, &directory);
        let relayed = peer(&receiver);
        let config = config.with_remote_v1(RemotePlayV1 {
            receiver,
            peers: vec![Arc::clone(&relayed.peer)],
            local_play,
        });
        (config, journal, relayed)
    }

    /// A pooled configuration whose one actor is a live peer the test drives, at 100% remote
    /// share: local workers take only expired slots while it is open.
    fn live_remote_v1(
        &self,
        label: &str,
        lease_term: Duration,
    ) -> (PooledConfigV1, PathBuf, LivePeerV1) {
        let directory = self.root.join(format!("{label}.journal"));
        let (config, journal) = pooled_test_config_with_term_v1(&directory, label, lease_term);
        let receiver = test_receiver_v1(&config, &directory);
        let live = live_peer_v1(&receiver, label, 2);
        let config = config.with_remote_v1(RemotePlayV1 {
            receiver,
            peers: vec![Arc::clone(&live.peer)],
            local_play: false,
        });
        (config, journal, live)
    }

    /// The reference's canonical bytes for `slot`.
    fn reference_v1(&self, slot: u64) -> Vec<u8> {
        fs::read(self.root.join(format!("reference/episode-{slot:04}.json"))).unwrap()
    }

    /// Every file of a store, by name, with its bytes.
    fn files_v1(&self, store: &str) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(self.root.join(store))
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }
}

fn receiver_of_v1(config: &PooledConfigV1) -> Arc<ReceiverV1> {
    Arc::clone(&config.remote.as_ref().expect("remote play").receiver)
}

/// The first recorded RECORD frame for a slot.
fn recorded_record_v1(frames: &[FrameV1], slot: u64) -> FrameV1 {
    frames
        .iter()
        .find(|frame| {
            matches!(&frame.header, FrameHeaderV1::Record { identity, .. } if identity.slot == slot)
        })
        .cloned()
        .expect("a recorded RECORD for the slot")
}

/// Canonical bytes with one byte changed (P6's and C5's conflicting resend, whose digest is
/// recomputed by the frame).
fn changed_v1(mut canonical: Vec<u8>) -> Vec<u8> {
    let middle = canonical.len() / 2;
    canonical[middle] ^= 1;
    canonical
}

/// Polls the journal until a record `wanted` accepts appears.
fn await_journal_v1(journal: &Path, wanted: impl Fn(&Value) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let (records, _) = read_journal_v1(journal).unwrap();
        if records.iter().any(&wanted) {
            return;
        }
        assert!(Instant::now() < deadline, "no such journal record in time");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits for the live peer's ACK of `transmission`.
fn await_ack_v1(live: &LivePeerV1, transmission: u64) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match live.next_reply_v1(left) {
            Some(FrameHeaderV1::Ack {
                transmission: acked,
                ..
            }) if acked == transmission => return,
            Some(_) => {}
            None => panic!("no ACK of transmission {transmission} in time"),
        }
    }
}

/// P8's plan: seeded delay, reorder and duplication on every frame, except HELLO, VERSION and
/// BYE, which wait for a reply and would stall if a reorder held them with nothing behind.
fn p8_plan_v1(seed: u64) -> Box<dyn RelayPlanV1> {
    let mut seeded = SeededPlanV1::new_v1(seed, 3, 150, 150);
    Box::new(move |index: u64, header: &FrameHeaderV1| match header {
        FrameHeaderV1::HelloL { .. }
        | FrameHeaderV1::HelloA { .. }
        | FrameHeaderV1::Version { .. }
        | FrameHeaderV1::VersionAck { .. }
        | FrameHeaderV1::Bye {} => RelayFaultV1::Pass,
        _ => seeded.fault_v1(index, header),
    })
}

/// P8: seeded random delay, reorder and duplication on every frame, both ways, at 100% remote
/// share with a short lease. A duplicated actor frame repeats a transmission id: a second body
/// on a durable slot gets the cached outcome, and any other repeat closes the session, whose
/// slots are reissued locally. The store equals the reference.
#[test]
fn p8_seeded_delay_reorder_and_duplication_leave_the_store_exact() {
    let case = CaseV1::new_v1("pooled-p8", 8, 2_026_120_500, 0.0);
    let (config, _journal, relayed) =
        case.remote_v1("pooled-p8", Duration::from_secs(2), false, |receiver| {
            relayed_peer_v1(
                receiver,
                "p8",
                2,
                ActorHooksV1::default(),
                Some(p8_plan_v1(81)),
                Some(p8_plan_v1(82)),
            )
        });
    let result = case.collect_v1(Some(&config));
    relayed.peer.close_v1(Duration::from_secs(5));
    result.unwrap();
    case.assert_exact_v1("p8");
}

/// P1, as A2 amends it: a RECORD cut inside its body ends the session, and its slot is reissued
/// locally; the batch completes exactly. The recorded full copy, presented later on a
/// replacement session, is refused and counted: never acknowledged, never judged.
#[test]
fn p1_a_record_cut_mid_body_is_reissued_locally_and_its_late_copy_is_refused() {
    let case = CaseV1::new_v1("pooled-p1", 6, 2_026_120_600, 0.0);
    let cut = |_: u64, header: &FrameHeaderV1| match header {
        FrameHeaderV1::Record { .. } => RelayFaultV1::Truncate,
        _ => RelayFaultV1::Pass,
    };
    let (config, journal, relayed) =
        case.remote_v1("pooled-p1", Duration::from_secs(600), false, |receiver| {
            relayed_peer_v1(
                receiver,
                "p1",
                2,
                ActorHooksV1::default(),
                None,
                Some(Box::new(cut)),
            )
        });
    case.collect_v1(Some(&config)).unwrap();
    case.assert_exact_v1("p1");
    assert!(relayed.peer.end_v1().is_some(), "the cut ended the session");
    let copy = {
        let frames = relayed.to_learner.lock().unwrap();
        let slot = frames
            .iter()
            .find_map(|frame| match &frame.header {
                FrameHeaderV1::Record { identity, .. } => Some(identity.slot),
                _ => None,
            })
            .unwrap();
        recorded_record_v1(&frames, slot)
    };
    let before = case.files_v1("collect");
    let identities = |records: &[Value]| records.iter().filter(|r| r["kind"] == "identity").count();
    let (records_before, _) = read_journal_v1(&journal).unwrap();
    let receiver = receiver_of_v1(&config);
    let refused = receiver.refused_bindings_v1();
    let (late, mut script, replies) = scripted_peer_v1(&receiver, "p1-late");
    deliver_v1(&mut script, &copy).unwrap();
    let reply = await_reply_v1(
        replies,
        |header| matches!(header, FrameHeaderV1::Ack { .. }),
        Duration::from_secs(30),
    );
    assert!(reply.is_err(), "the copy is never acknowledged: {reply:?}");
    assert_eq!(
        receiver.refused_bindings_v1(),
        refused + 1,
        "refused and counted"
    );
    assert!(late.end_v1().is_some(), "the replacement session closed");
    assert_eq!(
        case.files_v1("collect"),
        before,
        "the late copy writes nothing"
    );
    let (records_after, _) = read_journal_v1(&journal).unwrap();
    assert_eq!(
        identities(&records_after),
        identities(&records_before),
        "never judged"
    );
    relayed.peer.close_v1(Duration::from_secs(5));
}

/// P2: the peer is lost after a full body arrives and before its verification ends: the commit
/// completes from the admitted remote frame, and the batch completes exactly.
#[test]
fn p2_a_full_record_commits_though_its_peer_is_lost() {
    let case = CaseV1::new_v1("pooled-p2", 6, 2_026_120_700, 0.0);
    let mut records = 0;
    let lose_after_first_record = move |_: u64, header: &FrameHeaderV1| {
        if records >= 1 {
            return RelayFaultV1::Truncate;
        }
        if matches!(header, FrameHeaderV1::Record { .. }) {
            records += 1;
        }
        RelayFaultV1::Pass
    };
    let (config, journal, relayed) =
        case.remote_v1("pooled-p2", Duration::from_secs(600), false, |receiver| {
            relayed_peer_v1(
                receiver,
                "p2",
                2,
                ActorHooksV1::default(),
                None,
                Some(Box::new(lose_after_first_record)),
            )
        });
    case.collect_v1(Some(&config)).unwrap();
    case.assert_exact_v1("p2");
    let (records, _) = read_journal_v1(&journal).unwrap();
    assert!(
        records.iter().any(|r| r["kind"] == "identity"
            && r["source"]
                .as_str()
                .is_some_and(|source| source.contains("p2"))),
        "the record that arrived whole committed from the peer"
    );
    relayed.peer.close_v1(Duration::from_secs(5));
}

/// P5: a partition toward the actor longer than the lease (its first two LEASEs held 2.5 s, the
/// lease 1 s). The slots are reissued locally, the session outlives the partition, its
/// post-heal frames are judged under §7.3, and the store is exact.
#[test]
fn p5_a_partition_longer_than_the_lease_re_leases_and_stays_exact() {
    let case = CaseV1::new_v1("pooled-p5", 8, 2_026_120_800, 0.0);
    let mut held = 0;
    let partition = move |_: u64, header: &FrameHeaderV1| match header {
        FrameHeaderV1::Lease { .. } if held < 2 => {
            held += 1;
            RelayFaultV1::Delay(Duration::from_millis(2_500))
        }
        _ => RelayFaultV1::Pass,
    };
    let (config, journal, relayed) =
        case.remote_v1("pooled-p5", Duration::from_secs(1), true, |receiver| {
            relayed_peer_v1(
                receiver,
                "p5",
                2,
                ActorHooksV1::default(),
                Some(Box::new(partition)),
                None,
            )
        });
    let result = case.collect_v1(Some(&config));
    let end = relayed.peer.end_v1();
    relayed.peer.close_v1(Duration::from_secs(5));
    result.unwrap();
    case.assert_exact_v1("p5");
    assert_eq!(end, None, "the session outlived the partition");
    let (records, _) = read_journal_v1(&journal).unwrap();
    assert!(
        records
            .iter()
            .any(|r| r["kind"] == "identity" && r["generation"].as_u64() > Some(0)),
        "a slot was reissued after its lease expired"
    );
}

/// P6 on an open batch: a conflicting resend on the live session (one byte changed, digest
/// recomputed) of a committed slot fails the batch. The stop exit: no ledger at tolerance zero,
/// no seal, the first identity's file untouched, the conflict in the journal.
#[test]
fn p6_a_conflicting_resend_fails_the_open_batch() {
    let case = CaseV1::new_v1("pooled-p6", 6, 2_026_120_900, 0.0);
    let (config, journal, live) = case.live_remote_v1("pooled-p6", Duration::from_secs(5));
    let receiver = receiver_of_v1(&config);
    let canonical = |slot: u64| case.reference_v1(slot);
    let (result, key) = std::thread::scope(|scope| {
        let driver = scope.spawn(|| {
            let key = live.next_lease_v1(Duration::from_secs(120));
            let behavior = live.behavior_v1();
            let bytes = canonical(key.1);
            live.send_v1(&record_frame_v1(
                &receiver,
                "pooled-p6",
                &behavior,
                key,
                &bytes,
                1,
            ));
            await_ack_v1(&live, 1);
            let other = changed_v1(bytes);
            live.send_v1(&record_frame_v1(
                &receiver,
                "pooled-p6",
                &behavior,
                key,
                &other,
                2,
            ));
            key
        });
        let result = case.collect_v1(Some(&config));
        (result, driver.join().unwrap())
    });
    live.peer.close_v1(Duration::from_secs(5));
    let error = result.unwrap_err();
    assert!(error.contains("conflicting identities"), "{error}");
    let collect = case.root.join("collect");
    assert!(!collect.join("collection.json").exists());
    assert!(!collect.join("non-natural.json").exists());
    let name = format!("episode-{:04}.json", key.1);
    assert_eq!(
        fs::read(collect.join(&name)).unwrap(),
        case.reference_v1(key.1)
    );
    await_journal_v1(&journal, |r| {
        r["kind"] == "batch_failed" && r["slot"].as_u64() == Some(key.1)
    });
}

/// C5 through the receiver, on the live session: after the seal (`collection.json`, and the
/// ledger at tolerance on) and before `complete.json`, a conflicting resend and a stale FAIL
/// each reach the compare-only path, and the commit gate refuses `complete.json` with the
/// sealed files unchanged and the evidence in the journal. Both at tolerance off and on.
#[test]
fn c5_late_frames_after_the_seal_stop_the_run_before_complete() {
    for (label, tolerance, fail) in [
        ("pooled-c5-resend-off", 0.0, false),
        ("pooled-c5-resend-on", 0.5, false),
        ("pooled-c5-fail-off", 0.0, true),
        ("pooled-c5-fail-on", 0.5, true),
    ] {
        let case = CaseV1::new_v1(label, 4, 2_026_121_000, tolerance);
        let (config, journal, live) = case.live_remote_v1(label, Duration::from_secs(600));
        let receiver = receiver_of_v1(&config);
        let canonical = |slot: u64| case.reference_v1(slot);
        // The live peer plays every slot with the reference's bytes.
        let (result, served) = std::thread::scope(|scope| {
            let driver = scope.spawn(|| {
                let mut served = Vec::new();
                let mut transmission = 0;
                while served.len() < 4 {
                    let key = live.next_lease_v1(Duration::from_secs(120));
                    transmission += 1;
                    let frame = record_frame_v1(
                        &receiver,
                        label,
                        &live.behavior_v1(),
                        key,
                        &canonical(key.1),
                        transmission,
                    );
                    live.send_v1(&frame);
                    served.push((key, transmission));
                }
                served
            });
            let result = case.collect_v1(Some(&config));
            (result, driver.join().unwrap())
        });
        result.unwrap();
        let sealed = case.files_v1("collect");
        assert!(sealed.contains_key("collection.json"));
        assert_eq!(sealed.contains_key("non-natural.json"), tolerance > 0.0);
        let (key, last) = served[0];
        let late = if fail {
            FrameV1 {
                header: FrameHeaderV1::Fail {
                    epoch: receiver.epoch_v1().into(),
                    batch: key.0,
                    slot: key.1,
                    generation: key.2,
                    ledger: Vec::new(),
                    reason: "a stale holder's FAIL".into(),
                },
                body: Vec::new(),
            }
        } else {
            let other = changed_v1(canonical(key.1));
            record_frame_v1(
                &receiver,
                label,
                &live.behavior_v1(),
                key,
                &other,
                last + 100,
            )
        };
        live.send_v1(&late);
        await_journal_v1(&journal, |r| {
            r["kind"] == "run_stopped" && r["slot"].as_u64() == Some(key.1)
        });
        let mut written = false;
        assert!(
            config
                .publish_complete_v1(0, || {
                    written = true;
                    Ok(())
                })
                .is_err(),
            "{label}: the commit gate refuses complete.json"
        );
        assert!(!written, "{label}");
        assert_eq!(
            case.files_v1("collect"),
            sealed,
            "{label}: the sealed files stand"
        );
        live.peer.close_v1(Duration::from_secs(5));
    }
}
