//! Shared fixtures for the pooled backend's tests (E3): a small real collection, a pooled
//! configuration whose journal lies outside every store, and actors that run as threads of the
//! test process (the identical executable, so HELLO admits them) over loopback sockets, so the
//! receiver's watchdog can interrupt them (M1b design §1), optionally behind the frame relay in
//! either direction. A scripted session lets a test play the actor itself.

use super::pooled_actor_v1::{
    admission_v1, own_build_v1, platform_v1, run_actor_with_hooks_v1, ActorHooksV1,
};
use super::pooled_carrier_v1::CarrierStreamV1;
use super::pooled_frame_relay_v1::{relay_v1, RelayPlanV1};
use super::pooled_frames_v1::{write_frame_v1, FrameHeaderV1, FrameV1};
use super::pooled_journal_v1::JournalV1;
use super::pooled_receiver_v1::{
    InterruptV1, PeerSessionV1, ReceiverHooksV1, ReceiverSettingsV1, ReceiverV1,
};
use super::pooled_stream_v1::PooledConfigV1;
use super::*;
use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};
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
    let source_struct =
        fresh_initialization_source::write_synthetic_fresh_source_with_parameters_v1(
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
        let registration =
            crate::sideboard::checked_in_pauper_registered_deck_by_id_v1(id).unwrap();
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
pub(crate) fn pooled_test_config_v1(directory: &Path, lineage: &str) -> (PooledConfigV1, PathBuf) {
    pooled_test_config_with_term_v1(directory, lineage, Duration::from_secs(600))
}

/// [`pooled_test_config_v1`] with another lease term.
pub(crate) fn pooled_test_config_with_term_v1(
    directory: &Path,
    lineage: &str,
    lease_term: Duration,
) -> (PooledConfigV1, PathBuf) {
    fs::create_dir_all(directory).unwrap();
    let journal_path = directory.join("pooled-journal.jsonl");
    let journal = JournalV1::create_v1(&journal_path, json!({"test": true})).unwrap();
    let config = PooledConfigV1::new_v1(lineage.into(), lease_term, Arc::new(Mutex::new(journal)));
    (config, journal_path)
}

/// A receiver sharing `config`'s lineage, journal and lease term, writing each batch's pinned
/// command under `directory`, with the default settings and a 10 s VERSION wait.
pub(super) fn test_receiver_v1(config: &PooledConfigV1, directory: &Path) -> Arc<ReceiverV1> {
    test_receiver_with_v1(
        config,
        directory,
        ReceiverSettingsV1 {
            version_wait_ms: 10_000,
            ..ReceiverSettingsV1::default()
        },
        ReceiverHooksV1::default(),
    )
}

/// [`test_receiver_v1`] with `settings` and `hooks`.
pub(crate) fn test_receiver_with_v1(
    config: &PooledConfigV1,
    directory: &Path,
    settings: ReceiverSettingsV1,
    hooks: ReceiverHooksV1,
) -> Arc<ReceiverV1> {
    ReceiverV1::new_v1(
        settings,
        config.lineage.clone(),
        Arc::clone(&config.journal),
        directory.join("commands"),
        config.lease_term,
        hooks,
    )
    .unwrap()
}

/// A connected loopback socket pair: the learner's end and the far end. The listener closes
/// once the pair is made.
fn socket_pair_v1() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let far = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (near, _) = listener.accept().unwrap();
    drop(listener);
    near.set_nodelay(true).unwrap();
    far.set_nodelay(true).unwrap();
    (near, far)
}

/// The learner's end of a socket as a carrier stream. Stalled-read fixtures also end the actor's
/// writes, so a blocked read sees EOF on Windows. The interrupt does not keep the actor alive.
fn learner_stream_v1(
    socket: TcpStream,
    actor_socket: Option<Weak<TcpStream>>,
) -> (CarrierStreamV1, InterruptV1) {
    let reader = socket.try_clone().unwrap();
    let handle = socket.try_clone().unwrap();
    let stream = CarrierStreamV1::from_parts_v1(Box::new(reader), Box::new(socket));
    let interrupt: InterruptV1 = Box::new(move || {
        if let Some(actor) = actor_socket.as_ref().and_then(Weak::upgrade) {
            let _ = actor.shutdown(Shutdown::Write);
        }
        let _ = handle.shutdown(Shutdown::Both);
    });
    (stream, interrupt)
}

/// Holds a learner read after it receives bytes into the requested buffer, which stays owned by
/// the reader until `release_v1` or the test drops this handle.
pub(super) struct ReadHoldV1 {
    bytes: Arc<AtomicUsize>,
    entered: mpsc::Receiver<()>,
    release: mpsc::Sender<()>,
}

struct HeldReaderV1 {
    inner: Box<dyn Read + Send>,
    bytes: Arc<AtomicUsize>,
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}

impl Read for HeldReaderV1 {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buffer);
        if matches!(read, Ok(n) if n > 0) && self.bytes.load(Ordering::Acquire) == buffer.len() {
            self.bytes.store(0, Ordering::Release);
            let _ = self.entered.send(());
            let _ = self.release.recv();
        }
        read
    }
}

impl ReadHoldV1 {
    fn attach_v1(stream: &mut CarrierStreamV1) -> Self {
        let bytes = Arc::new(AtomicUsize::new(0));
        let (entered_tx, entered) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let inner = std::mem::replace(&mut stream.reader, Box::new(std::io::empty()));
        stream.reader = Box::new(HeldReaderV1 {
            inner,
            bytes: Arc::clone(&bytes),
            entered: entered_tx,
            release: release_rx,
        });
        Self {
            bytes,
            entered,
            release,
        }
    }

    pub(super) fn arm_v1(&self, bytes: usize) {
        self.bytes.store(bytes, Ordering::Release);
    }

    pub(super) fn wait_v1(&self, timeout: Duration) {
        self.entered
            .recv_timeout(timeout)
            .expect("the reader holds the buffer");
    }

    pub(super) fn release_v1(&self) {
        self.release.send(()).expect("the reader is held");
    }
}

/// An actor in this process over a loopback socket.
pub(crate) fn loopback_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: usize,
) -> Arc<PeerSessionV1> {
    relayed_peer_v1(receiver, name, workers, ActorHooksV1::default(), None, None).peer
}

/// A session with its relays' recorded frames.
pub(super) struct RelayedPeerV1 {
    pub(super) peer: Arc<PeerSessionV1>,
    /// Frames the actor sent, as the relay read them (only with a relay toward the learner).
    pub(super) to_learner: Arc<Mutex<Vec<FrameV1>>>,
}

/// Relays frames from `from` to `to` under `plan`. When the relay ends, `far` is shut down, as
/// for a killed peer: the learner sees the stream end, and the actor's other half fails.
fn relay_thread_v1(
    name: String,
    mut from: impl Read + Send + 'static,
    mut to: impl Write + Send + 'static,
    mut plan: Box<dyn RelayPlanV1>,
    recorded: Arc<Mutex<Vec<FrameV1>>>,
    far: TcpStream,
) {
    std::thread::spawn(move || {
        match relay_v1(
            &mut from,
            &mut to,
            &mut *plan,
            &recorded,
            RELAY_BODY_LIMIT_V1,
        ) {
            Ok(end) => eprintln!("relay {name}: {end:?}"),
            Err(error) => eprintln!("relay {name}: {error}"),
        }
        let _ = far.shutdown(Shutdown::Both);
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
    let (near, far) = socket_pair_v1();
    let mut actor_reader: Box<dyn Read + Send> = Box::new(far.try_clone().unwrap());
    if let Some(plan) = to_actor_plan {
        let (relayed_reader, relay_writer) = std::io::pipe().unwrap();
        relay_thread_v1(
            format!("{name} to actor"),
            far.try_clone().unwrap(),
            relay_writer,
            plan,
            Arc::clone(&to_actor),
            far.try_clone().unwrap(),
        );
        actor_reader = Box::new(relayed_reader);
    }
    let mut actor_writer: Box<dyn Write + Send> = Box::new(far.try_clone().unwrap());
    if let Some(plan) = to_learner_plan {
        let (relay_reader, relayed_writer) = std::io::pipe().unwrap();
        relay_thread_v1(
            format!("{name} to learner"),
            relay_reader,
            far.try_clone().unwrap(),
            plan,
            Arc::clone(&to_learner),
            far.try_clone().unwrap(),
        );
        actor_writer = Box::new(relayed_writer);
    }
    drop(far);
    let label = name.to_string();
    std::thread::spawn(move || {
        if let Err(error) =
            run_actor_with_hooks_v1(&mut actor_reader, &mut actor_writer, workers, hooks)
        {
            eprintln!("loopback actor {label}: {error}");
        }
    });
    let (stream, interrupt) = learner_stream_v1(near, None);
    let peer = receiver
        .open_session_v1(name, workers, stream, Some(interrupt))
        .unwrap();
    RelayedPeerV1 { peer, to_learner }
}

/// A session whose actor is the test itself: HELLO_A is written ahead, the returned writer
/// delivers frames to the learner, and the returned reader carries the learner's replies (its
/// HELLO_L first). Such a session is not one of the run's peers, so it is issued no binding:
/// any record it presents is refused under A2.
pub(super) fn scripted_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
) -> (Arc<PeerSessionV1>, TcpStream, TcpStream) {
    let (near, far) = socket_pair_v1();
    let mut script = far.try_clone().unwrap();
    write_frame_v1(&mut script, &actor_hello_v1(1), &[]).unwrap();
    script.flush().unwrap();
    let (stream, interrupt) = learner_stream_v1(near, None);
    let peer = receiver
        .open_session_v1(name, 1, stream, Some(interrupt))
        .unwrap();
    (peer, script, far)
}

/// A live session the test drives as its actor (the M1b exits): HELLO and VERSION are answered
/// for it, each LEASE it is issued is handed to the test, and the test sends the frames it
/// chooses under those bindings, on the binding's own session (A2).
pub(super) struct LivePeerV1 {
    pub(super) peer: Arc<PeerSessionV1>,
    writer: Arc<Mutex<TcpStream>>,
    /// Each LEASE issued, as (batch, slot, generation), in order.
    leases: Mutex<std::sync::mpsc::Receiver<(u64, u64, u64)>>,
    /// Every other frame the learner sends: GRANT, ACK, RELEASE, GAP, REVOKE, WATERMARK, BYE.
    replies: Mutex<std::sync::mpsc::Receiver<FrameHeaderV1>>,
    /// The behavior digest of the last VERSION.
    behavior: Arc<Mutex<Option<String>>>,
}

impl LivePeerV1 {
    /// Sends one whole frame to the learner.
    pub(super) fn send_v1(&self, frame: &FrameV1) {
        super::pooled_frame_relay_v1::deliver_v1(&mut *self.writer.lock().unwrap(), frame).unwrap();
    }

    /// The behavior digest of the last VERSION.
    pub(super) fn behavior_v1(&self) -> String {
        self.behavior.lock().unwrap().clone().expect("a VERSION")
    }

    /// Writes raw bytes to the learner: part of a frame, to stall it (the watchdog exits).
    pub(super) fn send_raw_v1(&self, bytes: &[u8]) {
        let mut writer = self.writer.lock().unwrap();
        writer.write_all(bytes).unwrap();
        writer.flush().unwrap();
    }

    /// The next LEASE, as (batch, slot, generation).
    pub(super) fn next_lease_v1(&self, timeout: Duration) -> (u64, u64, u64) {
        self.leases
            .lock()
            .unwrap()
            .recv_timeout(timeout)
            .expect("a LEASE in time")
    }

    /// The next other frame from the learner, if one comes within `timeout`.
    pub(super) fn next_reply_v1(&self, timeout: Duration) -> Option<FrameHeaderV1> {
        self.replies.lock().unwrap().recv_timeout(timeout).ok()
    }
}

/// Opens a session whose actor never answers HELLO (the HELLO stall): the receiver's watchdog
/// must end it at its deadline, so this returns the open's error. The far end is held open
/// meanwhile, so only the deadline can end it.
pub(super) fn silent_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
) -> Result<Arc<PeerSessionV1>, String> {
    let (near, far) = socket_pair_v1();
    let far = Arc::new(far);
    let (stream, interrupt) = learner_stream_v1(near, Some(Arc::downgrade(&far)));
    let opened = receiver.open_session_v1(name, 1, stream, Some(interrupt));
    drop(far);
    opened
}

/// A partial HELLO_A with its reader held and a notification for the watchdog's interruption.
pub(super) struct HeldHelloV1 {
    pub(super) hold: ReadHoldV1,
    pub(super) interrupted: mpsc::Receiver<()>,
    pub(super) opening: std::thread::JoinHandle<Result<Arc<PeerSessionV1>, String>>,
}

pub(super) fn held_hello_v1(receiver: &Arc<ReceiverV1>) -> HeldHelloV1 {
    let (near, far) = socket_pair_v1();
    let far = Arc::new(far);
    let (mut stream, interrupt) = learner_stream_v1(near, Some(Arc::downgrade(&far)));
    let hold = ReadHoldV1::attach_v1(&mut stream);
    let hello = super::pooled_frames_v1::encode_frame_v1(&actor_hello_v1(1), &[]).unwrap();
    hold.arm_v1(u32::from_le_bytes(hello[4..8].try_into().unwrap()) as usize);
    (&*far).write_all(&hello[..hello.len() - 1]).unwrap();
    let (notify, interrupted) = mpsc::channel();
    let receiver = Arc::clone(receiver);
    let opening = std::thread::spawn(move || {
        let interrupt: InterruptV1 = Box::new(move || {
            interrupt();
            let _ = notify.send(());
        });
        let result = receiver.open_session_v1("held-hello", 1, stream, Some(interrupt));
        drop(far);
        result
    });
    HeldHelloV1 {
        hold,
        interrupted,
        opening,
    }
}

/// Opens a [`LivePeerV1`] named `name` with `workers` lease capacity.
pub(super) fn live_peer_v1(receiver: &Arc<ReceiverV1>, name: &str, workers: u64) -> LivePeerV1 {
    try_live_peer_v1(receiver, name, workers).unwrap()
}

pub(super) fn live_peer_with_held_read_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: u64,
) -> (LivePeerV1, ReadHoldV1) {
    try_live_peer_with_v1(receiver, name, workers, ReadHoldV1::attach_v1).unwrap()
}

/// Opens a [`LivePeerV1`], or returns why the receiver did not admit its session.
pub(super) fn try_live_peer_v1(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: u64,
) -> Result<LivePeerV1, String> {
    try_live_peer_with_v1(receiver, name, workers, |_| ()).map(|(peer, ())| peer)
}

fn actor_hello_v1(workers: u64) -> FrameHeaderV1 {
    let build = own_build_v1().unwrap();
    FrameHeaderV1::HelloA {
        build: build.clone(),
        platform: platform_v1(),
        workers,
        admission: admission_v1(&build, "", ""),
    }
}

fn try_live_peer_with_v1<T>(
    receiver: &Arc<ReceiverV1>,
    name: &str,
    workers: u64,
    configure: impl FnOnce(&mut CarrierStreamV1) -> T,
) -> Result<(LivePeerV1, T), String> {
    let (near, far) = socket_pair_v1();
    let far = Arc::new(far);
    let mut script = far.try_clone().unwrap();
    write_frame_v1(&mut script, &actor_hello_v1(workers), &[]).unwrap();
    script.flush().unwrap();
    let (mut stream, interrupt) = learner_stream_v1(near, Some(Arc::downgrade(&far)));
    let configured = configure(&mut stream);
    let peer = receiver.open_session_v1(name, workers as usize, stream, Some(interrupt))?;
    let writer = Arc::new(Mutex::new(script));
    let behavior = Arc::new(Mutex::new(None));
    let (lease_sender, leases) = std::sync::mpsc::channel();
    let (reply_sender, replies) = std::sync::mpsc::channel();
    {
        let writer = Arc::clone(&writer);
        let behavior = Arc::clone(&behavior);
        std::thread::spawn(move || loop {
            let Ok(Some(frame)) = super::pooled_frames_v1::read_frame_v1(&mut &*far, 0) else {
                return;
            };
            match frame.header {
                FrameHeaderV1::HelloL { .. } => {}
                FrameHeaderV1::Version {
                    behavior_sha256, ..
                } => {
                    *behavior.lock().unwrap() = Some(behavior_sha256.clone());
                    let ack = FrameHeaderV1::VersionAck { behavior_sha256 };
                    let mut writer = writer.lock().unwrap();
                    if write_frame_v1(&mut *writer, &ack, &[]).is_err() {
                        return;
                    }
                    let _ = writer.flush();
                }
                FrameHeaderV1::Lease {
                    batch,
                    slot,
                    generation,
                    ..
                } => {
                    let _ = lease_sender.send((batch, slot, generation));
                }
                other => {
                    let _ = reply_sender.send(other);
                }
            }
        });
    }
    let peer = LivePeerV1 {
        peer,
        writer,
        leases: Mutex::new(leases),
        replies: Mutex::new(replies),
        behavior,
    };
    Ok((peer, configured))
}

/// A RECORD frame for `key` carrying `canonical`, a slot's canonical bytes at attempt 0 with no
/// retries, as the fixtures' collections publish them (envelope `none`): its wire body is the
/// `zstd1` seal (M1b design §2).
pub(super) fn record_frame_v1(
    receiver: &ReceiverV1,
    lineage: &str,
    behavior: &str,
    key: (u64, u64, u64),
    canonical: &[u8],
    transmission: u64,
) -> FrameV1 {
    use super::pooled_frames_v1::{sha256_hex_v1, PayloadKindV1, RecordIdentityV1};
    let envelope = RecordEnvelopeV1::default();
    let body = RecordEnvelopeV1::Zstd1
        .seal_v1(canonical)
        .unwrap()
        .into_owned();
    let identity = RecordIdentityV1 {
        lineage: lineage.into(),
        epoch: receiver.epoch_v1().into(),
        batch: key.0,
        slot: key.1,
        generation: key.2,
        attempt: 0,
        behavior_sha256: behavior.into(),
        schema: super::pooled_actor_v1::record_schema_v1(
            TrajectoryRecordFormatV1::default(),
            &envelope,
        )
        .unwrap(),
        payload_sha256: sha256_hex_v1(canonical),
        ledger_sha256: super::pooled_actor_v1::ledger_sha256_v1(&[]).unwrap(),
        actor_build: own_build_v1().unwrap(),
        payload_kind: PayloadKindV1::SealedJson,
        wire_length: body.len() as u64,
        decoded_length: canonical.len() as u64,
    };
    FrameV1 {
        header: FrameHeaderV1::Record {
            identity,
            ledger: Vec::new(),
            transmission,
        },
        body,
    }
}

/// A receiver-level rig for the M1b exits (design revision 11 §6): a real batch's committer and
/// its remote batch, the receiver with chosen settings and hooks, R ordinary and two gap verify
/// workers, and a pump per live peer. A "local winner" is the uninterrupted reference's bytes
/// submitted for a slot as a local worker's, so no game is played after the reference.
pub(super) struct RigV1 {
    pub(super) root: crate::test_temp_dir_v1::TempTestDir,
    pub(super) episodes: Vec<ExpandedEpisodeV1>,
    /// The batch's behavior digest, as the reference trajectories carry it.
    pub(super) behavior: String,
    pub(super) lineage: String,
    pub(super) journal: PathBuf,
    pub(super) receiver: Arc<ReceiverV1>,
    pub(super) committer: Arc<super::pooled_commit_v1::BatchCommitterV1>,
    pub(super) batch: Arc<super::pooled_receiver_v1::RemoteBatchV1>,
    lease_term: Duration,
    threads: Vec<std::thread::JoinHandle<()>>,
}

impl RigV1 {
    /// A fixture of `count` episodes and its reference collection, a committer for batch 0 at
    /// tolerance zero, and the receiver. Nothing is leased until [`Self::open_v1`].
    pub(super) fn new_v1(
        label: &str,
        count: u64,
        seed_base: u64,
        lease_term: Duration,
        settings: ReceiverSettingsV1,
        hooks: ReceiverHooksV1,
    ) -> Self {
        let (root, source, episodes) = pooled_fixture_v1(label, count, seed_base);
        super::phase1_parallel_collection::collect_parallel_v1(
            source.clone(),
            episodes.clone(),
            2,
            0.0,
            CollectionSamplerV1::Legacy,
            TrainingMathV1::PlatformLibm,
            None,
            Default::default(),
            Default::default(),
            None,
            root.join("reference"),
            None,
            None,
        )
        .unwrap();
        let first: Value =
            serde_json::from_slice(&fs::read(root.join("reference/episode-0000.json")).unwrap())
                .unwrap();
        let behavior = first["behavior_state_sha256"]
            .as_str()
            .expect("the reference's behavior digest")
            .to_string();
        let directory = root.join(format!("{label}.journal"));
        let (config, journal) = pooled_test_config_with_term_v1(&directory, label, lease_term);
        let receiver = test_receiver_with_v1(&config, &directory, settings, hooks);
        let collect = root.join("rig/iterations/000000/attempt-000000/collect");
        let committer = Arc::new(
            super::pooled_commit_v1::BatchCommitterV1::open_v1(
                0,
                &collect,
                episodes.len(),
                episodes.len() - 1,
                Arc::clone(&config.journal),
                receiver.run_stop_v1(),
                0.0,
            )
            .unwrap(),
        );
        let command = ExpandedTrainingCommandV1::CollectParallel {
            source,
            episodes: episodes.clone(),
            workers: 2,
            max_non_natural_episode_fraction: 0.0,
            collection_sampler: CollectionSamplerV1::Legacy,
            training_math: TrainingMathV1::PlatformLibm,
            ex1: None,
            record_envelope: Default::default(),
            trajectory_format: Default::default(),
            encoder_refusal_voids: None,
            output_directory: collect,
        };
        let batch = Arc::new(
            super::pooled_receiver_v1::RemoteBatchV1::new_v1(
                Arc::clone(&committer),
                episodes.clone(),
                behavior.clone(),
                0.0,
                command,
                Default::default(),
                &Default::default(),
            )
            .unwrap(),
        );
        Self {
            root,
            episodes,
            behavior,
            lineage: label.into(),
            journal,
            receiver,
            committer,
            batch,
            lease_term,
            threads: Vec::new(),
        }
    }

    /// Opens the batch for `peers` (VERSION, then their VERSION_ACKs), starts R ordinary and two
    /// gap verify workers, and a lease pump per admitted peer.
    pub(super) fn open_v1(&mut self, peers: &[&LivePeerV1]) {
        let sessions: Vec<Arc<PeerSessionV1>> =
            peers.iter().map(|live| Arc::clone(&live.peer)).collect();
        let admitted = self.receiver.open_batch_v1(&self.batch, &sessions).unwrap();
        assert_eq!(
            admitted.len(),
            sessions.len(),
            "every live peer confirms its VERSION"
        );
        self.batch.start_workers_v1();
        let workers = self.receiver.settings.workers;
        for gap_worker in std::iter::repeat_n(false, workers).chain([true, true]) {
            let receiver = Arc::clone(&self.receiver);
            let batch = Arc::clone(&self.batch);
            self.threads.push(std::thread::spawn(move || {
                receiver.verify_loop_v1(&batch, gap_worker)
            }));
        }
        for peer in admitted {
            let receiver = Arc::clone(&self.receiver);
            let batch = Arc::clone(&self.batch);
            let term = self.lease_term;
            self.threads.push(std::thread::spawn(move || {
                receiver.pump_v1(&peer, &batch, term)
            }));
        }
    }

    /// The reference's canonical bytes for `slot`.
    pub(super) fn reference_v1(&self, slot: u64) -> Vec<u8> {
        fs::read(self.root.join(format!("reference/episode-{slot:04}.json"))).unwrap()
    }

    /// A RECORD of the reference's bytes for `key`, under `transmission`.
    pub(super) fn record_v1(&self, key: (u64, u64, u64), transmission: u64) -> FrameV1 {
        record_frame_v1(
            &self.receiver,
            &self.lineage,
            &self.behavior,
            key,
            &self.reference_v1(key.1),
            transmission,
        )
    }

    /// A local winner: the reference's bytes for `slot`, submitted as a local worker's.
    pub(super) fn commit_locally_v1(&self, slot: u64) -> super::pooled_ingest_v1::IngestDecisionV1 {
        use super::pooled_ingest_v1::{
            SlotIdentityV1, SubmissionKindV1, SubmissionSourceV1, SubmissionV1,
        };
        let bytes = Arc::new(self.reference_v1(slot));
        let submission = SubmissionV1 {
            slot: slot as usize,
            generation: 0,
            source: SubmissionSourceV1::Local { worker: 0 },
            kind: SubmissionKindV1::Record(SlotIdentityV1 {
                behavior_sha256: self.behavior.clone(),
                payload_sha256: super::pooled_frames_v1::sha256_hex_v1(&bytes),
                attempt: 0,
                ledger_sha256: super::pooled_actor_v1::ledger_sha256_v1(&[]).unwrap(),
            }),
        };
        self.committer
            .submit_v1(&submission, Some(&bytes), None, Vec::new())
            .unwrap()
            .decision
    }

    /// Whether `slot` is durably committed.
    pub(super) fn durable_v1(&self, slot: u64) -> bool {
        self.committer
            .with_table_v1(|table| table.committed_identity_v1(slot as usize).is_some())
    }

    /// Ends the batch: the pumps and verify workers stop once queued work is judged.
    pub(super) fn close_v1(mut self) {
        self.receiver.close_batch_v1(&self.batch);
        for thread in self.threads.drain(..) {
            thread.join().unwrap();
        }
    }
}

/// Reads the learner's replies until a frame `wanted` accepts, or fails after `timeout`.
pub(super) fn await_reply_v1(
    replies: impl Read + Send + 'static,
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
