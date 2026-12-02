//! Shared fixtures for the pooled backend's tests (E3): a small real collection, a pooled
//! configuration whose journal lies outside every store, and actors that run as threads of the
//! test process over OS pipes (the identical executable, so HELLO admits them), optionally behind
//! the frame relay in either direction. A scripted session lets a test play the actor itself, to
//! deliver recorded frames late.

use super::pooled_actor_v1::{own_build_v1, platform_v1, run_actor_with_hooks_v1, ActorHooksV1};
use super::pooled_carrier_v1::CarrierStreamV1;
use super::pooled_frame_relay_v1::{relay_v1, RelayPlanV1};
use super::pooled_frames_v1::{write_frame_v1, FrameHeaderV1, FrameV1};
use super::pooled_journal_v1::JournalV1;
use super::pooled_receiver_v1::{PeerSessionV1, ReceiverHooksV1, ReceiverSettingsV1, ReceiverV1};
use super::pooled_stream_v1::PooledConfigV1;
use super::*;
use std::io::{PipeReader, PipeWriter, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The relay's body limit in tests.
const RELAY_BODY_LIMIT_V1: u64 = 64 << 20;

/// A small real collection: a synthetic fresh source and `count` Affinity-against-Terror
/// episodes from `seed_base`.
pub(super) fn pooled_fixture_v1(
    label: &str,
    count: u64,
    seed_base: u64,
) -> (
    crate::test_temp_dir_v1::TempTestDir,
    ExpandedModelSourceV1,
    Vec<ExpandedEpisodeV1>,
) {
    let feature_identity = crate::sideboard_play_policy_v1::FRESH_FEATURE_IDENTITY_V3;
    let root = crate::test_temp_dir_v1::TempTestDir::new_v1(&format!("expanded-collect-{label}"));
    let source_struct = fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
        &root.join("source"),
        feature_identity,
        |_parameters| {},
    );
    let descriptor_path = root.join("descriptor.json");
    let descriptor_bytes = serde_json::to_vec(&source_struct).unwrap();
    fs::write(&descriptor_path, &descriptor_bytes).unwrap();
    let source = ExpandedModelSourceV1 {
        play_import: PinnedFileV1 {
            path: descriptor_path.canonicalize().unwrap(),
            sha256: sha(&descriptor_bytes),
        },
        feature_transfer: FrozenPlayObservationTransferV3 {
            expected_feature_contract_digest: feature_identity.feature_contract_digest.into(),
            expected_feature_encoding_digest: feature_identity.feature_encoding_digest.into(),
        },
        checkpoint: None,
        s_learner: None,
        w_learner: None,
    };
    let deck = |id: &str| {
        let registration = crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
        let cards = registration.registered_configuration();
        ExpandedDeckListV1 {
            label: id.into(),
            mainboard: cards.mainboard().to_vec(),
            sideboard: cards.sideboard().to_vec(),
        }
    };
    let decks = [deck("Affinity"), deck("Terror")];
    let episodes = (0..count)
        .map(|index| ExpandedEpisodeV1 {
            id: format!("{label}-{index}"),
            seed: seed_base + index,
            starting_player: (index % 2) as u8,
            learner_seat: 0,
            opponent: None,
            opponent_kind: None,
            opponent_search: None,
            registered: decks.clone(),
            selected: decks.clone(),
            postboard: false,
            max_physical_decisions: 100_000,
            max_policy_steps: 1_000_000,
            cube_flat_action_contract: false,
            flat_v9: false,
            max_stack_objects: None,
            runtime_rules: None,
            reset: None,
            opening: None,
            mulligan_modes: None,
            priority_windows: None,
            london_keep_offset: None,
            deck_format: None,
        })
        .collect();
    (root, source, episodes)
}

/// A pooled configuration whose journal is `directory/pooled-journal.jsonl`, outside every
/// store, with a 600 s lease.
pub(super) fn pooled_test_config_v1(directory: &Path, lineage: &str) -> (PooledConfigV1, PathBuf) {
    pooled_test_config_with_term_v1(directory, lineage, Duration::from_secs(600))
}

/// [`pooled_test_config_v1`] with another lease term.
pub(super) fn pooled_test_config_with_term_v1(
    directory: &Path,
    lineage: &str,
    lease_term: Duration,
) -> (PooledConfigV1, PathBuf) {
    fs::create_dir_all(directory).unwrap();
    let journal_path = directory.join("pooled-journal.jsonl");
    let journal = JournalV1::create_v1(&journal_path, json!({"test": true})).unwrap();
    let config = PooledConfigV1::new_v1(lineage.into(), lease_term, journal);
    (config, journal_path)
}

/// A receiver with the default settings, waiting at most 10 s for a VERSION_ACK.
pub(super) fn test_receiver_v1(lineage: &str) -> Arc<ReceiverV1> {
    ReceiverV1::new_v1(
        ReceiverSettingsV1 {
            version_wait_ms: 10_000,
            ..ReceiverSettingsV1::default()
        },
        lineage.into(),
        ReceiverHooksV1::default(),
    )
    .unwrap()
}

/// An actor in this process over OS pipes.
pub(super) fn loopback_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: usize,
) -> Arc<PeerSessionV1> {
    relayed_peer_v1(receiver, name, workers, ActorHooksV1::default(), None, None).peer
}

/// A session with its relays' recorded frames and the actor's hooks.
pub(super) struct RelayedPeerV1 {
    pub(super) peer: Arc<PeerSessionV1>,
    /// Frames the learner sent, as the relay read them (only with a relay toward the actor).
    pub(super) to_actor: Arc<Mutex<Vec<FrameV1>>>,
    /// Frames the actor sent, as the relay read them (only with a relay toward the learner).
    pub(super) to_learner: Arc<Mutex<Vec<FrameV1>>>,
    pub(super) hooks: ActorHooksV1,
}

fn relay_thread_v1(
    name: String,
    mut from: PipeReader,
    mut to: PipeWriter,
    mut plan: Box<dyn RelayPlanV1>,
    recorded: Arc<Mutex<Vec<FrameV1>>>,
) {
    std::thread::spawn(move || {
        match relay_v1(&mut from, &mut to, &mut *plan, &recorded, RELAY_BODY_LIMIT_V1) {
            Ok(end) => eprintln!("relay {name}: {end:?}"),
            Err(error) => eprintln!("relay {name}: {error}"),
        }
        // Dropping both ends closes the stream downstream and upstream (a killed peer).
    });
}

/// An actor in this process, with `hooks`, behind an optional relay in each direction.
pub(super) fn relayed_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: usize,
    hooks: ActorHooksV1,
    to_actor_plan: Option<Box<dyn RelayPlanV1>>,
    to_learner_plan: Option<Box<dyn RelayPlanV1>>,
) -> RelayedPeerV1 {
    let to_actor = Arc::new(Mutex::new(Vec::new()));
    let to_learner = Arc::new(Mutex::new(Vec::new()));
    let (mut actor_reader, learner_writer) = std::io::pipe().unwrap();
    if let Some(plan) = to_actor_plan {
        let (relayed_reader, relay_writer) = std::io::pipe().unwrap();
        relay_thread_v1(
            format!("{name} to actor"),
            actor_reader,
            relay_writer,
            plan,
            Arc::clone(&to_actor),
        );
        actor_reader = relayed_reader;
    }
    let (mut learner_reader, mut actor_writer) = std::io::pipe().unwrap();
    if let Some(plan) = to_learner_plan {
        let (relayed_reader, relay_writer) = std::io::pipe().unwrap();
        relay_thread_v1(
            format!("{name} to learner"),
            learner_reader,
            relay_writer,
            plan,
            Arc::clone(&to_learner),
        );
        learner_reader = relayed_reader;
    }
    let label = name.to_string();
    let actor_hooks = hooks.clone();
    std::thread::spawn(move || {
        if let Err(error) =
            run_actor_with_hooks_v1(&mut actor_reader, &mut actor_writer, workers, actor_hooks)
        {
            eprintln!("loopback actor {label}: {error}");
        }
    });
    let stream = CarrierStreamV1::from_parts_v1(Box::new(learner_reader), Box::new(learner_writer));
    let peer = receiver
        .open_session_v1(name, workers, 64 << 20, stream)
        .unwrap();
    RelayedPeerV1 {
        peer,
        to_actor,
        to_learner,
        hooks,
    }
}

/// A session whose actor is the test itself: HELLO_A is written ahead, the returned writer
/// delivers frames to the learner, and the returned reader carries the learner's replies (its
/// HELLO_L first). Such a session is not one of the run's peers, so it gets no VERSION or LEASE.
pub(super) fn scripted_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
) -> (Arc<PeerSessionV1>, PipeWriter, PipeReader) {
    let (replies, learner_writer) = std::io::pipe().unwrap();
    let (learner_reader, mut script) = std::io::pipe().unwrap();
    let hello = FrameHeaderV1::HelloA {
        build: own_build_v1().unwrap(),
        platform: platform_v1(),
        workers: 1,
        admission: json!({"scripted": true}),
    };
    write_frame_v1(&mut script, &hello, &[]).unwrap();
    script.flush().unwrap();
    let stream = CarrierStreamV1::from_parts_v1(Box::new(learner_reader), Box::new(learner_writer));
    let peer = receiver.open_session_v1(name, 1, 64 << 20, stream).unwrap();
    (peer, script, replies)
}

/// Reads the learner's replies until a frame `wanted` accepts, or fails after `timeout`.
pub(super) fn await_reply_v1(
    replies: PipeReader,
    wanted: impl Fn(&FrameHeaderV1) -> bool + Send + 'static,
    timeout: Duration,
) -> Result<FrameHeaderV1, String> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut replies = replies;
        loop {
            match super::pooled_frames_v1::read_frame_v1(&mut replies, 0) {
                Ok(Some(frame)) if wanted(&frame.header) => {
                    let _ = sender.send(Ok(frame.header));
                    return;
                }
                Ok(Some(_)) => {}
                Ok(None) => {
                    let _ = sender.send(Err("the learner closed the session".to_string()));
                    return;
                }
                Err(error) => {
                    let _ = sender.send(Err(error.to_string()));
                    return;
                }
            }
        }
    });
    receiver
        .recv_timeout(timeout)
        .map_err(|_| "no such reply in time".to_string())?
}
