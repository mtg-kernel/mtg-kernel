//! M1b's fault cases through the receiver (E3 design v5 §7.8; build plan §4), on loopback with
//! actors in this process and the frame relay. A case whose run continues meets the §5.2
//! continuation exit against an in-process reference at the same logical root; a case that
//! stops meets the stop exit.

use super::phase1_parallel_collection::collect_parallel_v1;
use super::pooled_actor_v1::ActorHooksV1;
use super::pooled_frame_relay_v1::{deliver_v1, RelayFaultV1, RelayPlanV1, SeededPlanV1};
use super::pooled_frames_v1::{sha256_hex_v1, FrameHeaderV1, FrameV1};
use super::pooled_journal_v1::read_journal_v1;
use super::pooled_receiver_v1::ReceiverV1;
use super::pooled_stream_v1::{PooledConfigV1, RemotePlayV1};
use super::pooled_test_support_v1::{
    await_reply_v1, pooled_fixture_v1, pooled_test_config_with_term_v1, relayed_peer_v1,
    scripted_peer_v1, test_receiver_v1, RelayedPeerV1,
};
use super::*;
use crate::pooled_store_exactness_v1::{compare_stores_v1, StoreV1};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// One case: a fixture and its in-process reference store, moved aside to `reference`.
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
        let (config, journal) = pooled_test_config_with_term_v1(
            &self.root.join(format!("{label}.journal")),
            label,
            lease_term,
        );
        let receiver = test_receiver_v1(label);
        let relayed = peer(&receiver);
        let config = config.with_remote_v1(RemotePlayV1 {
            receiver,
            peers: vec![Arc::clone(&relayed.peer)],
            local_play,
        });
        (config, journal, relayed)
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

/// One byte of the body changed and the digest recomputed (P6's resend).
fn mutated_v1(mut frame: FrameV1) -> FrameV1 {
    if let FrameHeaderV1::Record { identity, .. } = &mut frame.header {
        let middle = frame.body.len() / 2;
        frame.body[middle] ^= 1;
        identity.payload_sha256 = sha256_hex_v1(&frame.body);
    }
    frame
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
/// share with a short lease, leave the store exact.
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

/// P1: a RECORD cut inside its body ends the session; the slot is re-leased and the batch
/// completes exactly. The recorded full copy, delivered late through another admitted session,
/// is a submission: identical, so a no-op that is acknowledged and writes nothing.
#[test]
fn p1_a_record_cut_mid_body_is_dropped_and_its_late_copy_is_a_no_op() {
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
    let end = relayed.peer.end_v1().unwrap_or_default();
    assert!(end.contains("partial frame"), "the session ended: {end}");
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
    let (identities_before, _) = read_journal_v1(&journal).unwrap();
    let (_late, mut script, replies) = scripted_peer_v1(&receiver_of_v1(&config), "p1-late");
    deliver_v1(&mut script, &copy).unwrap();
    let FrameHeaderV1::Record { identity, .. } = &copy.header else {
        unreachable!()
    };
    let (batch, slot, generation) = (identity.batch, identity.slot, identity.generation);
    await_reply_v1(
        replies,
        move |header| {
            *header
                == FrameHeaderV1::Ack {
                    batch,
                    slot,
                    generation,
                }
        },
        Duration::from_secs(30),
    )
    .unwrap();
    assert_eq!(case.files_v1("collect"), before, "the late copy writes nothing");
    let (identities_after, _) = read_journal_v1(&journal).unwrap();
    let count = |records: &[Value]| records.iter().filter(|r| r["kind"] == "identity").count();
    assert_eq!(count(&identities_after), count(&identities_before));
    relayed.peer.close_v1(Duration::from_secs(5));
}

/// P2: the peer is lost after a full body arrives and before its verification ends: the commit
/// completes, the batch completes exactly, and the late copy is a no-op.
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

/// P5: a partition longer than the lease (the actor's first records held 2.5 s, the lease 1 s):
/// the slots are re-leased, the post-heal frames are submissions, and the store is exact.
#[test]
fn p5_a_partition_longer_than_the_lease_re_leases_and_stays_exact() {
    let case = CaseV1::new_v1("pooled-p5", 8, 2_026_120_800, 0.0);
    let mut held = 0;
    let partition = move |_: u64, header: &FrameHeaderV1| match header {
        FrameHeaderV1::Record { .. } | FrameHeaderV1::Rts { .. } if held < 2 => {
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
                None,
                Some(Box::new(partition)),
            )
        });
    let result = case.collect_v1(Some(&config));
    relayed.peer.close_v1(Duration::from_secs(5));
    result.unwrap();
    case.assert_exact_v1("p5");
    let (records, _) = read_journal_v1(&journal).unwrap();
    assert!(
        records
            .iter()
            .any(|r| r["kind"] == "identity" && r["generation"].as_u64() > Some(0)),
        "a slot was re-leased after its lease expired"
    );
}

/// P6 on an open batch: a conflicting resend (one byte changed, digest recomputed) of a
/// committed slot fails the batch (stop exit: no ledger at tolerance zero, no seal, the first
/// identity's file untouched, the conflict in the journal).
#[test]
fn p6_a_conflicting_resend_fails_the_open_batch() {
    let case = CaseV1::new_v1("pooled-p6", 6, 2_026_120_900, 0.0);
    let hooks = ActorHooksV1::default();
    hooks.hold_slot_v1(5, true);
    let actor_hooks = hooks.clone();
    let (config, journal, relayed) =
        case.remote_v1("pooled-p6", Duration::from_secs(600), false, move |receiver| {
            relayed_peer_v1(
                receiver,
                "p6",
                2,
                actor_hooks,
                None,
                Some(Box::new(|_: u64, _: &FrameHeaderV1| RelayFaultV1::Pass)),
            )
        });
    let receiver = receiver_of_v1(&config);
    let recorded = Arc::clone(&relayed.to_learner);
    let collect = case.root.join("collect");
    let resend = std::thread::spawn(move || {
        // Once slot 0 is committed and slot 5 is still held, the batch is open.
        let deadline = Instant::now() + Duration::from_secs(120);
        while !collect.join("episode-0000.json").exists() {
            assert!(Instant::now() < deadline, "slot 0 never committed");
            std::thread::sleep(Duration::from_millis(10));
        }
        let copy = mutated_v1(recorded_record_v1(&recorded.lock().unwrap(), 0));
        let (_late, mut script, _replies) = scripted_peer_v1(&receiver, "p6-resend");
        deliver_v1(&mut script, &copy).unwrap();
        std::thread::sleep(Duration::from_millis(500));
    });
    let result = case.collect_v1(Some(&config));
    hooks.hold_slot_v1(5, false);
    resend.join().unwrap();
    relayed.peer.close_v1(Duration::from_secs(5));
    let error = result.unwrap_err();
    assert!(error.contains("conflicting identities"), "{error}");
    let collect = case.root.join("collect");
    assert!(!collect.join("collection.json").exists());
    assert!(!collect.join("non-natural.json").exists());
    let reference = fs::read(case.root.join("reference/episode-0000.json")).unwrap();
    assert_eq!(fs::read(collect.join("episode-0000.json")).unwrap(), reference);
    await_journal_v1(&journal, |r| r["kind"] == "batch_failed" && r["slot"] == 0);
}

/// C5 through the receiver: after the seal (`collection.json`, and the ledger at tolerance on)
/// and before `complete.json`, a conflicting resend and a stale FAIL each reach the compare-only
/// path, and the commit gate refuses `complete.json` with the sealed files unchanged and the
/// evidence in the journal. Both variants at tolerance off and on.
#[test]
fn c5_late_frames_after_the_seal_stop_the_run_before_complete() {
    for (label, tolerance, fail) in [
        ("pooled-c5-resend-off", 0.0, false),
        ("pooled-c5-resend-on", 0.5, false),
        ("pooled-c5-fail-off", 0.0, true),
        ("pooled-c5-fail-on", 0.5, true),
    ] {
        let case = CaseV1::new_v1(label, 4, 2_026_121_000, tolerance);
        let (config, journal, relayed) =
            case.remote_v1(label, Duration::from_secs(600), false, |receiver| {
                relayed_peer_v1(
                    receiver,
                    "c5",
                    2,
                    ActorHooksV1::default(),
                    None,
                    Some(Box::new(|_: u64, _: &FrameHeaderV1| RelayFaultV1::Pass)),
                )
            });
        case.collect_v1(Some(&config)).unwrap();
        relayed.peer.close_v1(Duration::from_secs(5));
        let sealed = case.files_v1("collect");
        assert!(sealed.contains_key("collection.json"));
        assert_eq!(sealed.contains_key("non-natural.json"), tolerance > 0.0);
        let copy = recorded_record_v1(&relayed.to_learner.lock().unwrap(), 1);
        let late = if fail {
            let FrameHeaderV1::Record { identity, .. } = &copy.header else {
                unreachable!()
            };
            FrameV1 {
                header: FrameHeaderV1::Fail {
                    epoch: identity.epoch.clone(),
                    batch: identity.batch,
                    slot: identity.slot,
                    generation: identity.generation,
                    ledger: Vec::new(),
                    reason: "a stale holder's FAIL".into(),
                },
                body: Vec::new(),
            }
        } else {
            mutated_v1(copy)
        };
        let (_late, mut script, _replies) = scripted_peer_v1(&receiver_of_v1(&config), "c5-late");
        deliver_v1(&mut script, &late).unwrap();
        await_journal_v1(&journal, |r| r["kind"] == "run_stopped" && r["slot"] == 1);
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
        assert_eq!(case.files_v1("collect"), sealed, "{label}: the sealed files stand");
    }
}
