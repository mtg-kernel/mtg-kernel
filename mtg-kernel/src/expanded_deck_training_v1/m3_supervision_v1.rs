//! Opt-in supervision of one start of a training run (issue #1342, M3).
//!
//! The trainer is the only judge of its own watchdog, keeps the evidence of
//! every batch, and plays a batch only with permission. A launcher starts it,
//! reads its files and decides what comes next. Without `--supervision-v1`
//! nothing here runs. With it a completed run writes the same files as
//! before, plus one marker (`supervision.json`) in its output.
//!
//! The flag names a folder that belongs to one start. The launcher writes
//! into it, each file under its final name in one step:
//!
//! - `start.json`, before the start: the run ID and the number of the start;
//! - `permit-U.json`, before update U may play: `play` or `end`, for this
//!   run, start and update and the last published `complete.json`.
//!
//! The trainer writes the rest. Only `progress.json` is ever replaced, the
//! others are synced before anything follows from them:
//!
//! - `trainer.json` claims the folder;
//! - `progress.json`, once a second, is for alerts and proves nothing. One
//!   more write of it has to succeed before the trainer learns from a batch;
//! - `fatal-U-S.json`: slot S failed for good. Nothing starts any more, and
//!   the other games end at their next decision. An error outside the slots
//!   is in `fatal-U.json` or, before the first update, in `fatal-start.json`;
//! - `gap-U.json`: a game completed no physical decision for 600 s, and the
//!   process ends at once;
//! - `stuck-U.json`: a game is still open 30 s after the batch has stopped,
//!   and the process ends at once;
//! - `final-U.json`: every slot with every attempt, before the trainer learns
//!   from the batch and also after a failed one.
//!
//! A cause is what is fatal for a batch: a slot's third failed attempt, a
//! refusal without a retry, an error, a panic, a publication that failed, a
//! cap. The batch knows it and stops in one step, before any file is written.
//! `gap`, `stuck` and `final` name every cause in full. Its `file` is the
//! synced file that holds it alone, or null as long as there is none.
//!
//! The judge ends the process with one of these codes:
//!
//! - 75: a gap, and nothing else was wrong. Only this can lead to a repeat;
//! - 76: there is a cause, and because of a gap or an open game the trainer
//!   can't end as usual;
//! - 77: a fault. Evidence is incomplete or can't be written. This is also
//!   the code without a gap or an open game, and no update is published.
//!
//! U counts the updates of a run over all its config files. Times are
//! nanoseconds of the monotonic clock since `origin_unix_ms`.
//!
//! A development read (`cube_m3_panel_v1`) runs under the same judge and
//! leaves the same files, with these differences: it needs no permission,
//! every accepted decision renews a game's clock, no game is repeated, and
//! `game-U-S.json` holds the result of slot S. That file is synced before the
//! game counts as over, and `gap` and `stuck` list every result by then. If it
//! can't be written, that is a fault.

use super::encoder_refusal_voids_v1::{
    CollectionStopReasonV1, EncoderRefusalVoidEntryV1, EncoderRefusalVoidsV1, SlotFailureV1,
    COLLECTION_STOP_FILE_V1,
};
use super::m3_halt_charge_v1::LastActionV1;
use super::m3_progress_v1::{self, ActiveAttempt, Attempt, End, Observer, Sample};
use super::{
    derived_retry_seed_v1, ensure, err, execute_command_v1, hex, CarriedLearnerV1,
    CollectEpisodeErrorV1, ExpandedEpisodeV1, ExpandedTrainingCommandV1, ExpandedTrajectoryV1,
    NonNaturalLedgerEntryV1, NON_NATURAL_RETRY_LIMIT,
};
use crate::durable_publication_v1::{capture_existing_publication_parent_v1, publish_new_bytes_v1};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// In a run's output from its first supervised start on.
pub(crate) const MARKER_FILE_V1: &str = "supervision.json";

/// The watchdog and its limit, which `m3_progress_v1` applies.
pub(super) const WATCHDOG: &str = "per-decision-v1";
pub(super) const WATCHDOG_SECONDS: u64 = 600;
/// How long a game may take to come back after the batch has stopped.
const STOP_GRACE: Duration = Duration::from_secs(30);
const LOOK_INTERVAL: Duration = Duration::from_secs(1);
const PERMISSION_INTERVAL: Duration = Duration::from_millis(10);
const MAX_INPUT_BYTES: u64 = 64 * 1024;

const GAP_EXIT: i32 = 75;
const CAUSE_EXIT: i32 = 76;
const FAULT_EXIT: i32 = 77;

/// The result of a slot that ended without an outcome of its own.
pub(super) const CANCELLED: &str = "cancelled: the batch stopped for another reason";

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

fn schema(kind: &str) -> String {
    format!("mtg-kernel-m3-{kind}/v1")
}

/// Adds the members of one JSON object to another.
fn add(document: &mut Value, members: Value) {
    if let (Value::Object(document), Value::Object(members)) = (document, members) {
        document.extend(members);
    }
}

/// The published state that a permission has to name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum AfterV1 {
    /// The last `complete.json`, also one of an earlier config file.
    #[serde(rename = "complete_sha256")]
    Complete(String),
    /// Before the first update of a run: its `run.json`.
    #[serde(rename = "genesis_sha256")]
    Genesis(String),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartFile {
    schema: String,
    run_id: String,
    start: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Permission {
    schema: String,
    run_id: String,
    start: u64,
    update: u64,
    after: AfterV1,
    decision: Decision,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Play,
    End,
}

/// A small regular file, or `None` while nothing has that name.
pub(super) fn read_input(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(err(error)),
        Ok(metadata) => {
            ensure(
                metadata.is_file() && metadata.len() <= MAX_INPUT_BYTES,
                "not a regular file of at most 64 KiB",
            )?;
            fs::read(path).map(Some).map_err(err)
        }
    }
}

// ---- One start -----------------------------------------------------------------

/// What stays the same for one start.
struct Start {
    folder: PathBuf,
    run_id: String,
    number: u64,
    origin: Instant,
    origin_unix_ms: u64,
    /// Whether a file already says why this start ended badly.
    recorded: AtomicBool,
    /// Ends the process with an exit code. It returns only in tests.
    end_process: Box<dyn Fn(i32) + Send + Sync>,
    #[cfg(test)]
    test: TestControls,
}

/// Where a test can hold a thread of a supervised batch.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Moment<'a> {
    /// The game in this slot comes to its next decision.
    Decision(usize),
    /// An action in this slot is counted, and the game hasn't gone on yet.
    Counted(usize),
    /// An attempt in this slot is over, and the batch knows what follows.
    Over(usize),
    /// Before this file is written. The judge has the batch's lock then.
    Write(&'a str),
}

#[cfg(test)]
type Hold = Arc<dyn Fn(Moment<'_>) + Send + Sync>;

/// Tests set the judge's clock, read the exit code and hold a thread.
#[cfg(test)]
#[derive(Default)]
struct TestControls {
    now: Mutex<Option<Instant>>,
    exit: Mutex<Option<i32>>,
    hold: Mutex<Option<Hold>>,
}

impl Start {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = *lock(&self.test.now) {
            return now;
        }
        Instant::now()
    }

    fn nanos(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.origin).as_nanos() as u64
    }

    fn document(&self, kind: &str) -> Value {
        json!({
            "schema": schema(kind),
            "run_id": self.run_id,
            "start": self.number,
            "origin_unix_ms": self.origin_unix_ms,
            "watchdog": WATCHDOG,
            "seconds": WATCHDOG_SECONDS,
        })
    }

    #[cfg(test)]
    fn reached(&self, moment: Moment<'_>) {
        let hold = lock(&self.test.hold).clone();
        if let Some(hold) = hold {
            hold(moment);
        }
    }

    /// Writes one new file. It and its name are synced when this returns its
    /// digest.
    fn publish(&self, name: &str, document: &Value) -> Result<String, String> {
        #[cfg(test)]
        self.reached(Moment::Write(name));
        let bytes = serde_json::to_vec(document).map_err(err)?;
        capture_existing_publication_parent_v1(&self.folder)
            .and_then(|parent| {
                publish_new_bytes_v1(&parent, format!(".{name}.stage"), name, &bytes)
            })
            .map(|_| hex(&Sha256::digest(&bytes)))
            .map_err(|error| format!("{name} not written: {error}"))
    }

    /// Ends this process. A game can stand still inside a write to stderr, so
    /// the message gets one second and no more.
    fn end(&self, code: i32, reason: &str) {
        let text = format!(
            "native expanded training: supervision ends this process with code {code}: {reason}"
        );
        let (printed, wait) = mpsc::channel();
        let printer = std::thread::Builder::new().spawn(move || {
            eprintln!("{text}");
            let _ = printed.send(());
        });
        if printer.is_ok() {
            let _ = wait.recv_timeout(LOOK_INTERVAL);
        }
        self.recorded.store(true, Ordering::Release);
        #[cfg(test)]
        lock(&self.test.exit).get_or_insert(code);
        (self.end_process)(code);
    }
}

/// Ends the process at once. A game that stands still can't be joined, and an
/// exit handler could wait for it.
fn end_process(code: i32) {
    #[cfg(unix)]
    {
        unsafe extern "C" {
            fn _exit(status: std::ffi::c_int) -> !;
        }
        // SAFETY: `_exit` takes any status and doesn't return. Every file
        // that matters is synced, and the system releases everything else.
        unsafe { _exit(code) }
    }
    #[cfg(not(unix))]
    std::process::exit(code);
}

/// What `progress.json` shows.
#[derive(Clone)]
struct Current {
    phase: &'static str,
    since: Instant,
    iteration: Option<usize>,
    update: Option<u64>,
    batch: Option<Arc<Batch>>,
}

/// Gets the result of one write of `progress.json`.
type Asked = mpsc::Sender<Result<(), String>>;

/// The thread that replaces `progress.json`. It judges nothing, so a slow
/// disk never delays the judge.
struct Heartbeat {
    asks: Option<mpsc::Sender<Asked>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Heartbeat {
    fn start(start: Arc<Start>, current: Arc<Mutex<Current>>) -> Result<Self, String> {
        let (asks, asked) = mpsc::channel::<Asked>();
        let thread = std::thread::Builder::new()
            .name("m3-heartbeat".into())
            .spawn(move || {
                let mut pause = Duration::ZERO;
                let mut failures = 0u64;
                for sequence in 0u64.. {
                    let asked = asked.recv_timeout(pause);
                    let shown = lock(&current).clone();
                    let written = write_progress(&start, &shown, sequence, failures);
                    if let Err(error) = &written {
                        if failures == 0 {
                            eprintln!("native expanded training: progress.json: {error}");
                        }
                        failures += 1;
                    }
                    match asked {
                        Ok(answer) => drop(answer.send(written)),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    pause = LOOK_INTERVAL;
                }
            })
            .map_err(err)?;
        Ok(Self {
            asks: Some(asks),
            thread: Some(thread),
        })
    }

    /// Writes `progress.json` now. A write that failed before doesn't count.
    fn beat(&self) -> Result<(), String> {
        let (answer, written) = mpsc::channel();
        // Without its thread nobody keeps the sender, and the wait ends.
        match &self.asks {
            Some(asks) => drop(asks.send(answer)),
            None => drop(answer),
        }
        written
            .recv()
            .unwrap_or_else(|_| Err("the thread that writes it has ended".into()))
            .map_err(|error| format!("progress.json: {error}"))
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        // The thread notices, writes once more and ends.
        drop(self.asks.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn write_progress(
    start: &Start,
    current: &Current,
    sequence: u64,
    failures: u64,
) -> Result<(), String> {
    let mut document = start.document("progress");
    document["pid"] = json!(std::process::id());
    document["sequence"] = json!(sequence);
    document["written_unix_ms"] = json!(unix_ms());
    document["earlier_write_failures"] = json!(failures);
    document["phase"] = json!(current.phase);
    document["phase_ms"] = json!(current.since.elapsed().as_millis() as u64);
    document["iteration"] = json!(current.iteration);
    document["update"] = json!(current.update);
    if let Some(batch) = &current.batch {
        batch.show(&mut document);
    }
    let bytes = serde_json::to_vec(&document).map_err(err)?;
    let next = start.folder.join(".progress.json.next");
    let mut file = File::create(&next).map_err(err)?;
    file.write_all(&bytes).map_err(err)?;
    file.sync_all().map_err(err)?;
    drop(file);
    fs::rename(&next, start.folder.join("progress.json")).map_err(err)?;
    #[cfg(unix)]
    File::open(&start.folder)
        .and_then(|folder| folder.sync_all())
        .map_err(err)?;
    Ok(())
}

/// One supervised start of the trainer. Whoever opens it ends it with
/// `finish_v1`.
pub struct SupervisionV1 {
    start: Arc<Start>,
    current: Arc<Mutex<Current>>,
    /// A run or a read has it, for good.
    claimed: AtomicBool,
    finished: bool,
    heartbeat: Option<Heartbeat>,
}

impl SupervisionV1 {
    /// Claims `folder`, which holds the `start.json` of this start and no file
    /// of an earlier one.
    pub fn open_v1(folder: &Path) -> Result<Self, String> {
        Self::open(folder, Box::new(end_process))
    }

    fn open(folder: &Path, end_process: Box<dyn Fn(i32) + Send + Sync>) -> Result<Self, String> {
        ensure(
            folder.is_absolute() && folder.is_dir(),
            "the supervision folder must be an existing absolute directory",
        )?;
        let input = read_input(&folder.join("start.json"))
            .and_then(|input| input.ok_or_else(|| "missing".into()))
            .and_then(|input| serde_json::from_slice::<StartFile>(&input).map_err(err))
            .map_err(|error| format!("start.json: {error}"))?;
        ensure(
            input.schema == schema("start")
                && (1..=128).contains(&input.run_id.len())
                && input
                    .run_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)),
            "start.json has another schema or an invalid run ID",
        )?;
        for entry in fs::read_dir(folder).map_err(err)? {
            let name = entry.map_err(err)?.file_name();
            let name = name.to_string_lossy();
            ensure(
                ![
                    "trainer.json",
                    "progress.json",
                    "game-",
                    "gap-",
                    "stuck-",
                    "fatal-",
                    "final-",
                ]
                .iter()
                .any(|used| name.starts_with(used)),
                "the supervision folder was used by an earlier start",
            )?;
        }
        let origin = Instant::now();
        let start = Arc::new(Start {
            folder: folder.to_path_buf(),
            run_id: input.run_id,
            number: input.start,
            origin,
            origin_unix_ms: unix_ms(),
            recorded: AtomicBool::new(false),
            end_process,
            #[cfg(test)]
            test: TestControls::default(),
        });
        // Never replaces a file, so of two trainers in one folder only one
        // gets past this line.
        let mut claim = start.document("trainer");
        claim["pid"] = json!(std::process::id());
        if let Err(error) = start.publish("trainer.json", &claim) {
            // The file can be there although its sync failed. This start is
            // used up then, and a plain exit would look like a crash.
            let ours = serde_json::to_vec(&claim).map_err(err)?;
            let used_up = match fs::read(folder.join("trainer.json")) {
                Ok(bytes) => bytes == ours,
                Err(other) => other.kind() != std::io::ErrorKind::NotFound,
            };
            if used_up {
                start.end(FAULT_EXIT, &error);
            }
            return Err(error);
        }
        let mut supervision = Self {
            start,
            current: Arc::new(Mutex::new(Current {
                phase: "starting",
                since: origin,
                iteration: None,
                update: None,
                batch: None,
            })),
            claimed: AtomicBool::new(false),
            finished: false,
            heartbeat: None,
        };
        supervision.heartbeat = Some(Heartbeat::start(
            Arc::clone(&supervision.start),
            Arc::clone(&supervision.current),
        )?);
        Ok(supervision)
    }

    fn enter(&self, phase: &'static str, change: impl FnOnce(&mut Current)) {
        let mut current = lock(&self.current);
        current.phase = phase;
        current.since = Instant::now();
        change(&mut current);
    }

    /// A run or a read takes this start. No second one gets it, because every
    /// permission allows one batch, once.
    pub(crate) fn claim_v1(&self) -> Result<(), String> {
        ensure(
            !self.claimed.swap(true, Ordering::AcqRel),
            "this supervised start already belongs to a run",
        )
    }

    /// The document that binds an output to this run ID.
    pub(crate) fn marker_v1(&self) -> Value {
        json!({"schema": schema("marker"), "run_id": self.start.run_id})
    }

    /// The trainer begins update `update`, number `iteration` of its config.
    pub(crate) fn prepare_v1(&self, iteration: usize, update: u64) {
        self.enter("preparing", |current| {
            current.iteration = Some(iteration);
            current.update = Some(update);
        });
    }

    /// Collects the prepared update's batch into `output` once it is allowed
    /// to play. `false`: the answer was `end`, and nothing was played.
    pub(crate) fn collect_v1(
        &self,
        command: ExpandedTrainingCommandV1,
        carried: Option<&CarriedLearnerV1>,
        episodes: &[ExpandedEpisodeV1],
        after: AfterV1,
        output: &Path,
    ) -> Result<bool, String> {
        let (batch, observer) = self.batch(episodes, after)?;
        lock(&self.current).batch = Some(Arc::clone(&batch));
        let result = batch.judged(|| {
            execute_command_v1(command, carried, None, true, false, Some(observer))
                .map(|(collection, _)| collection)
        });
        let ended = lock(&batch.state).ended;
        self.enter(if ended { "ending" } else { "learning" }, |current| {
            current.batch = None;
        });
        if ended {
            return Ok(false);
        }
        #[cfg(test)]
        if let Some(code) = *lock(&self.start.test.exit) {
            return Err(format!("the judge ended this process with code {code}"));
        }
        if result.is_ok() {
            // The trainer is about to learn, and has to be seen until then.
            self.last_beat(&batch);
        }
        let collection = result.as_ref().map(Some).map_err(String::as_str);
        batch.settle(collection, Some(output))?;
        result.map(|_| true)
    }

    /// A complete batch counts only if this start could be seen until its end.
    fn last_beat(&self, batch: &Batch) {
        if let Some(heartbeat) = &self.heartbeat {
            if let Err(error) = heartbeat.beat() {
                lock(&batch.state).faults.push(error);
            }
        }
    }

    /// Plays one read: `play` starts every game with the observer it gets and
    /// ends it with `keep_result`. Returns when every slot has its result.
    pub(super) fn panel_v1(
        &self,
        update: u64,
        identity: Value,
        episodes: &[ExpandedEpisodeV1],
        play: impl FnOnce(&Observer) -> Result<(), String>,
    ) -> Result<(), String> {
        self.claim_v1()?;
        let (batch, observer) = self.new_batch(episodes, update, Purpose::Panel(identity));
        self.enter(batch.phase(), |current| {
            current.update = Some(update);
            current.batch = Some(Arc::clone(&batch));
        });
        let result = batch.judged(|| play(&observer));
        self.enter("ending", |current| current.batch = None);
        #[cfg(test)]
        if let Some(code) = *lock(&self.start.test.exit) {
            return Err(format!("the judge ended this process with code {code}"));
        }
        if result.is_ok() {
            self.last_beat(&batch);
        }
        let played = result.as_ref().map(|()| None).map_err(String::as_str);
        batch.settle(played, None)?;
        result
    }

    fn batch(
        &self,
        episodes: &[ExpandedEpisodeV1],
        after: AfterV1,
    ) -> Result<(Arc<Batch>, Observer), String> {
        let prepared = {
            let current = lock(&self.current);
            current.iteration.zip(current.update)
        };
        let (iteration, update) = prepared.ok_or("no update was prepared")?;
        let purpose = Purpose::Update { iteration, after };
        Ok(self.new_batch(episodes, update, purpose))
    }

    fn new_batch(
        &self,
        episodes: &[ExpandedEpisodeV1],
        update: u64,
        purpose: Purpose,
    ) -> (Arc<Batch>, Observer) {
        let (mut observer, starts) = m3_progress_v1::channel(update);
        let batch = Arc::new(Batch {
            start: Arc::clone(&self.start),
            purpose,
            update,
            schedule: episodes
                .iter()
                .map(|episode| Scheduled {
                    episode_id: episode.id.clone(),
                    seed: episode.seed,
                    learner_seat: episode.learner_seat,
                })
                .collect(),
            stopping: AtomicBool::new(false),
            state: Mutex::new(State {
                starts,
                slots: episodes.iter().map(|_| Slot::default()).collect(),
                asked_at: None,
                allowed_at: None,
                stopped_at: None,
                closed: false,
                ended: false,
                causes: Vec::new(),
                faults: Vec::new(),
            }),
            changed: Condvar::new(),
        });
        observer.supervise(Arc::clone(&batch));
        (batch, observer)
    }

    /// The trainer is done, with an error or without. An error that no file
    /// names yet gets one, so that it isn't taken for a crash.
    pub fn finish_v1(mut self, error: Option<&str>) {
        self.record_end(error);
    }

    fn record_end(&mut self, error: Option<&str>) {
        self.finished = true;
        let (phase, iteration, update) = {
            let current = lock(&self.current);
            (current.phase, current.iteration, current.update)
        };
        self.enter("ended", |_| {});
        let Some(error) = error else { return };
        if self.start.recorded.swap(true, Ordering::AcqRel) {
            return;
        }
        let mut document = self.start.document("fatal");
        document["iteration"] = json!(iteration);
        document["update"] = json!(update);
        document["phase"] = json!(phase);
        document["slot"] = Value::Null;
        document["reason"] = json!(CollectionStopReasonV1::OtherFatal);
        document["error"] = json!(error);
        let name = match update {
            Some(update) => format!("fatal-{update}.json"),
            None => "fatal-start.json".into(),
        };
        if let Err(problem) = self.start.publish(&name, &document) {
            self.start.end(FAULT_EXIT, &problem);
        }
    }
}

impl Drop for SupervisionV1 {
    fn drop(&mut self) {
        // A panic leaves no file, because it is a crash.
        if !self.finished && !std::thread::panicking() {
            self.record_end(Some(
                "the trainer refused to start; its last message says why",
            ));
        }
    }
}

/// For tests of a whole run.
#[cfg(test)]
impl SupervisionV1 {
    /// `open_v1`, but this process goes on when the judge ends it.
    pub(crate) fn open_for_test_v1(folder: &Path) -> Result<Self, String> {
        Self::open(folder, Box::new(|_| {}))
    }

    pub(crate) fn exit_code_for_test_v1(&self) -> Option<i32> {
        *lock(&self.start.test.exit)
    }

    /// Calls `pause` with the slot before every decision.
    pub(crate) fn pause_for_test_v1(&self, pause: impl Fn(usize) + Send + Sync + 'static) {
        self.hold_for_test_v1(move |moment| {
            if let Moment::Decision(slot) = moment {
                pause(slot);
            }
        });
    }

    /// Calls `hold` at every moment, on the thread that gets there.
    pub(crate) fn hold_for_test_v1(&self, hold: impl Fn(Moment<'_>) + Send + Sync + 'static) {
        *lock(&self.start.test.hold) = Some(Arc::new(hold));
    }

    /// The judge's clock stands still from now on, `ahead` of the real one.
    pub(crate) fn set_clock_for_test_v1(&self, ahead: Duration) {
        *lock(&self.start.test.now) = Some(Instant::now() + ahead);
    }
}

/// The saved deal keeps pair p in slots 2p and 2p + 1, learner seat 0 first.
pub(crate) fn check_schedule_v1<'a>(
    episodes: impl IntoIterator<Item = &'a ExpandedEpisodeV1>,
) -> Result<(), String> {
    let mut slots = 0;
    for episode in episodes {
        ensure(
            usize::from(episode.learner_seat) == slots % 2,
            "supervision needs adjacent pairs with learner seats 0 and 1",
        )?;
        slots += 1;
    }
    ensure(
        slots > 0 && slots % 2 == 0,
        "supervision needs whole pairs of games",
    )
}

// ---- One batch -----------------------------------------------------------------

/// What a batch is played for.
enum Purpose {
    /// The update that the trainer learns from, number `iteration` of its
    /// config. A permission has to name `after`.
    Update { iteration: usize, after: AfterV1 },
    /// A development read: one opponent's games against a finished checkpoint.
    /// Its identity goes into every file.
    Panel(Value),
}

struct Scheduled {
    episode_id: String,
    seed: u64,
    learner_seat: u8,
}

/// What happened in one scheduled slot.
#[derive(Default)]
struct Slot {
    attempts: Vec<Arc<Attempt>>,
    /// Ended or refused because the batch stopped for another reason.
    cancelled: bool,
    /// It failed for good.
    failed: bool,
    /// The completed game's own count, and the digest it was published with.
    decisions: Option<u64>,
    published: Option<String>,
    /// The published result of a read's game is an ordinary halt.
    halted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Completed,
    Halted,
    Failed,
    Cancelled,
    NotStarted,
}

/// Something fatal for the batch.
struct Cause {
    /// The slot that failed for good, or `None` outside the slots.
    slot: Option<usize>,
    reason: CollectionStopReasonV1,
    text: String,
    /// The synced file that holds it alone.
    file: Option<String>,
}

struct State {
    /// Each attempt arrives here once, when it starts.
    starts: mpsc::Receiver<Arc<Attempt>>,
    slots: Vec<Slot>,
    asked_at: Option<Instant>,
    allowed_at: Option<Instant>,
    /// The first cause, fault or gap.
    stopped_at: Option<Instant>,
    /// Every worker has ended.
    closed: bool,
    /// The answer was `end`.
    ended: bool,
    causes: Vec<Cause>,
    faults: Vec<String>,
}

/// One batch: its games, its judge and its evidence. A thread that needs both
/// takes the lock of `state` before the one of a game.
pub(super) struct Batch {
    start: Arc<Start>,
    purpose: Purpose,
    update: u64,
    schedule: Vec<Scheduled>,
    /// `stopped_at` is set. Every game asks before every decision.
    stopping: AtomicBool,
    state: Mutex<State>,
    changed: Condvar,
}

thread_local! {
    /// The batch that this driver thread collects.
    static COLLECTING: RefCell<Option<Arc<Batch>>> = const { RefCell::new(None) };
}

/// A worker thread that can't start is fatal, though no slot has failed. The
/// text is the scheduler's own, which comes once the other workers are done.
pub(super) fn worker_not_started(worker: usize, error: &std::io::Error) {
    if let Some(batch) = COLLECTING.with_borrow(Clone::clone) {
        let text = format!("could not start collector {worker}: {error}");
        batch.stopped(CollectionStopReasonV1::OtherFatal, &text);
        batch.keep(None, json!({}));
    }
}

/// What a slot fails with if this end of an attempt is fatal for it. The
/// collector says the same (`collect_slot_voiding_v1`), but only after it has
/// prepared the policies anew. `last`: no attempt is left. `retries_halts`:
/// the run allows a retry after a halt.
pub(super) fn failure_of<T>(
    outcome: &Result<T, CollectEpisodeErrorV1>,
    last: bool,
    retries_halts: bool,
    voids: &EncoderRefusalVoidsV1,
) -> Option<SlotFailureV1> {
    use CollectionStopReasonV1::{FatalRefusal, OtherFatal, RetryExhausted};
    let error = outcome.as_ref().err()?;
    let (allows_retry, otherwise) = match error {
        CollectEpisodeErrorV1::NonNatural(_) => (retries_halts, OtherFatal),
        CollectEpisodeErrorV1::EncoderRefusal(refusal) => {
            let listed = refusal.eligible && voids.lists_kind_v1(&refusal.kind);
            (listed, FatalRefusal)
        }
        // Another cause has stopped the batch.
        CollectEpisodeErrorV1::Other(text) if text == CANCELLED => return None,
        CollectEpisodeErrorV1::Other(_) => (false, OtherFatal),
    };
    let reason = match (allows_retry, last) {
        (true, false) => return None,
        (true, true) => RetryExhausted,
        (false, _) => otherwise,
    };
    Some(SlotFailureV1 {
        reason,
        text: error.to_string(),
    })
}

/// Lets the judge go when the workers have ended, also if the driver panics.
struct Closer<'a>(&'a Batch);

impl Drop for Closer<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).closed = true;
        self.0.changed.notify_all();
        drop(COLLECTING.take());
    }
}

/// Held while a worker is busy with one slot.
pub(super) struct Job<'a> {
    batch: &'a Batch,
    slot: usize,
}

impl Drop for Job<'_> {
    /// The collector itself catches a panic inside a game. One outside is just
    /// as fatal, but the scheduler tells it only after every worker has ended.
    fn drop(&mut self) {
        if std::thread::panicking() {
            let failure = SlotFailureV1 {
                reason: CollectionStopReasonV1::OtherFatal,
                text: "the collector panicked outside a game".into(),
            };
            self.batch.fatal(self.slot, &failure, &[], &[]);
        }
    }
}

/// For the collector and its games.
impl Batch {
    pub(super) fn is_panel(&self) -> bool {
        matches!(self.purpose, Purpose::Panel(_))
    }

    fn phase(&self) -> &'static str {
        match self.purpose {
            Purpose::Update { .. } => "collecting",
            Purpose::Panel(_) => "playing",
        }
    }

    /// Waits for the permission to play this batch. Everything before the
    /// first game is ready by then, so the launcher's check runs beside it.
    pub(super) fn wait_to_play(&self) -> Result<(), String> {
        lock(&self.state).asked_at = Some(self.start.now());
        let name = format!("permit-{}.json", self.update);
        let path = self.start.folder.join(&name);
        let answer = loop {
            match read_input(&path) {
                Ok(None) => std::thread::sleep(PERMISSION_INTERVAL),
                Ok(Some(input)) => break self.read_permission(&input),
                Err(error) => break Err(error),
            }
        };
        match answer {
            Ok(Decision::Play) => {
                lock(&self.state).allowed_at = Some(self.start.now());
                Ok(())
            }
            Ok(Decision::End) => {
                lock(&self.state).ended = true;
                Err("the run ends before this batch".into())
            }
            Err(error) => {
                let text = format!("{name}: {error}");
                self.fault(text.clone());
                Err(text)
            }
        }
    }

    fn read_permission(&self, input: &[u8]) -> Result<Decision, String> {
        let permission: Permission = serde_json::from_slice(input).map_err(err)?;
        let after = match &self.purpose {
            Purpose::Update { after, .. } => Some(after),
            Purpose::Panel(_) => None,
        };
        ensure(
            permission.schema == schema("permission")
                && permission.run_id == self.start.run_id
                && permission.start == self.start.number
                && permission.update == self.update
                && Some(&permission.after) == after,
            "it names another run, start, update or predecessor",
        )?;
        Ok(permission.decision)
    }

    /// The work on one slot, or `None` once the batch has stopped.
    pub(super) fn job(&self, slot: usize) -> Option<Job<'_>> {
        (!self.stopping.load(Ordering::Acquire)).then(|| Job { batch: self, slot })
    }

    /// Starts one attempt with `begin` and keeps it, or refuses it. A refused
    /// attempt never plays, and its slot counts as cancelled.
    pub(super) fn begin(
        &self,
        slot: usize,
        begin: impl FnOnce() -> Option<ActiveAttempt>,
    ) -> Option<ActiveAttempt> {
        let mut state = lock(&self.state);
        if state.stopped_at.is_none() {
            // Dated and kept under one lock: no look and no stop comes between.
            let active = begin();
            let kept = match state.starts.try_recv() {
                Ok(attempt) if active.is_some() => self.keep_start(&mut state, slot, attempt),
                _ => Err("it was not recorded".into()),
            };
            match kept {
                Ok(()) => return active,
                Err(error) => {
                    let fault = format!("the start of a game in slot {slot}: {error}");
                    state.faults.push(fault);
                    self.stop_locked(&mut state);
                }
            }
        }
        state.slots[slot].cancelled = true;
        None
    }

    fn keep_start(
        &self,
        state: &mut State,
        slot: usize,
        attempt: Arc<Attempt>,
    ) -> Result<(), String> {
        let scheduled = &self.schedule[slot];
        let earlier = &mut state.slots[slot].attempts;
        let number = attempt.attempt;
        let seed = match number {
            1 => scheduled.seed,
            _ => derived_retry_seed_v1(&scheduled.episode_id, scheduled.seed, number - 1),
        };
        let game = &attempt.game;
        let limit = match self.purpose {
            Purpose::Update { .. } => NON_NATURAL_RETRY_LIMIT,
            Purpose::Panel(_) => 1,
        };
        ensure(
            number as usize == earlier.len() + 1
                && number <= limit
                && attempt.attempt_seed == seed
                && game.update == self.update
                && (game.slot, game.pair_index) == (slot, slot / 2)
                && game.episode_id == scheduled.episode_id
                && game.scheduled_seed == scheduled.seed,
            "it differs from the schedule",
        )?;
        ensure(
            earlier.last().is_none_or(|last| {
                let last = last.sample(attempt.started_at);
                matches!(last.end, Some(End::NonNatural | End::EncoderRefusal))
                    && last.ended_at.is_some_and(|at| at <= attempt.started_at)
            }),
            "the attempt before it did not end in a way that allows a retry",
        )?;
        earlier.push(attempt);
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn reached(&self, moment: Moment<'_>) {
        self.start.reached(moment);
    }

    /// Whether the game in `slot` ends here, before its next decision.
    pub(super) fn cancels(&self, slot: usize) -> bool {
        #[cfg(test)]
        self.reached(Moment::Decision(slot));
        let stopping = self.stopping.load(Ordering::Acquire);
        if stopping {
            lock(&self.state).slots[slot].cancelled = true;
        }
        stopping
    }

    /// Whether another cause stands for `slot`, which has none of its own.
    pub(super) fn cancelled(&self, slot: usize) -> bool {
        let state = lock(&self.state);
        let slot = &state.slots[slot];
        slot.cancelled && !slot.failed
    }

    /// An attempt is over. Its end, a cause that follows from it and the stop
    /// of the batch are one step: no look and no start comes between.
    pub(super) fn over(&self, attempt: ActiveAttempt) {
        let mut state = lock(&self.state);
        let (slot, failure) = attempt.end();
        if let Some(failure) = failure {
            self.register(&mut state, Some(slot), &failure);
        }
        #[cfg(test)]
        {
            drop(state);
            self.reached(Moment::Over(slot));
        }
    }

    /// Keeps a cause and stops the batch. No file has it yet. A slot has one
    /// cause, and so has everything outside the slots: a later error adds its
    /// text, and its reason counts, as in the collector's own stop record.
    fn register(&self, state: &mut State, slot: Option<usize>, failure: &SlotFailureV1) {
        match state.causes.iter_mut().find(|cause| cause.slot == slot) {
            None => state.causes.push(Cause {
                slot,
                reason: failure.reason,
                text: failure.text.clone(),
                file: None,
            }),
            Some(cause) => {
                cause.reason = failure.reason;
                if failure.text.contains(&cause.text) {
                    cause.text.clone_from(&failure.text);
                } else if !cause.text.contains(&failure.text) {
                    cause.text = format!("{}; {}", cause.text, failure.text);
                }
            }
        }
        if let Some(slot) = slot {
            state.slots[slot].failed = true;
        }
        self.stop_locked(state);
    }

    /// From now on no game and no attempt starts, and every running game ends
    /// before its next decision.
    fn stop_locked(&self, state: &mut State) {
        if state.stopped_at.is_none() {
            state.stopped_at = Some(self.start.now());
            self.stopping.store(true, Ordering::Release);
            self.changed.notify_all();
        }
    }

    fn fault(&self, text: String) {
        let mut state = lock(&self.state);
        state.faults.push(text);
        self.stop_locked(&mut state);
    }

    /// The attempts in `slot` are over. A failure can also come from outside
    /// a game, so this is before the worker prepares anything new.
    pub(super) fn played(&self, slot: usize, result: &Result<ExpandedTrajectoryV1, SlotFailureV1>) {
        let mut state = lock(&self.state);
        match result {
            Ok(game) => {
                state.slots[slot].decisions = Some(game.terminal.physical_decision_count);
            }
            Err(failure) if failure.text == CANCELLED => {}
            Err(failure) => self.register(&mut state, Some(slot), failure),
        }
    }

    pub(super) fn published(&self, slot: usize, sha256: &str) {
        lock(&self.state).slots[slot].published = Some(sha256.to_owned());
    }

    /// The game that a read plays in `slot` is over, and ends here. Its file is
    /// synced under the lock that the judge needs too, so a gap file shows the
    /// game either still running or with its result. `result` has the game's
    /// own count of `physical_decisions`. A failure is a cause, as in `fatal`.
    pub(super) fn keep_result(
        &self,
        slot: usize,
        game: ActiveAttempt,
        end: End,
        failure: Option<&SlotFailureV1>,
        result: &Value,
    ) -> Result<(), String> {
        let mut state = lock(&self.state);
        game.end_as(end);
        if let Some(failure) = failure {
            self.register(&mut state, Some(slot), failure);
            drop(state);
            self.keep(Some(slot), json!({"result": result}));
            return Err(failure.text.clone());
        }
        let (now, samples) = m3_progress_v1::look(&state.slots[slot].attempts, || self.start.now());
        let attempts: Vec<_> = state.slots[slot]
            .attempts
            .iter()
            .zip(&samples)
            .map(|(attempt, sample)| self.game(now, attempt, sample))
            .collect();
        let scheduled = &self.schedule[slot];
        let mut document = self.document("game");
        let members = json!({
            "slot": slot,
            "pair_index": slot / 2,
            "episode_id": scheduled.episode_id,
            "scheduled_seed": scheduled.seed,
            "learner_seat": scheduled.learner_seat,
            "attempts": attempts,
            "result": result,
        });
        add(&mut document, members);
        let name = format!("game-{}-{slot}.json", self.update);
        match self.start.publish(&name, &document) {
            Ok(sha256) => {
                let over = &mut state.slots[slot];
                over.decisions = result["physical_decisions"].as_u64();
                over.published = Some(sha256);
                over.halted = end == End::NonNatural;
                Ok(())
            }
            Err(error) => {
                state.faults.push(error.clone());
                self.stop_locked(&mut state);
                Err(error)
            }
        }
    }

    /// `slot` failed for good. Its file is synced when this returns.
    pub(super) fn fatal(
        &self,
        slot: usize,
        failure: &SlotFailureV1,
        non_natural: &[NonNaturalLedgerEntryV1],
        voids: &[EncoderRefusalVoidEntryV1],
    ) {
        self.register(&mut lock(&self.state), Some(slot), failure);
        let halts: Vec<_> = non_natural.iter().filter(|row| row.slot == slot).collect();
        let refusals: Vec<_> = voids.iter().filter(|row| row.slot == slot).collect();
        let rows = json!({"non_natural": halts, "encoder_refusals": refusals});
        self.keep(Some(slot), rows);
    }

    /// The collector stops for something outside the slots: a cap, or an error
    /// of its scheduler. Its own stop record comes next.
    pub(super) fn stopped(&self, reason: CollectionStopReasonV1, text: &str) {
        let failure = SlotFailureV1 {
            reason,
            text: text.into(),
        };
        self.register(&mut lock(&self.state), None, &failure);
    }

    /// The batch failed with `error`. Every worker has ended, but the judge
    /// has not, so that a gap in its last look can't hide this either.
    fn not_collected(&self, error: &str) {
        let mut state = lock(&self.state);
        if state.ended || !state.faults.is_empty() {
            return;
        }
        let told = |cause: &Cause| {
            // A read's scheduler puts its worker and the slot before the text.
            cause.text.contains(error) || (self.is_panel() && error.ends_with(&cause.text))
        };
        let mut causes = state.causes.iter_mut();
        match causes.find(|cause| told(cause)) {
            // The same error comes back once the collector's stop record is
            // written. It alone holds a cause outside the slots.
            Some(cause) if cause.slot.is_none() => {
                cause
                    .file
                    .get_or_insert_with(|| COLLECTION_STOP_FILE_V1.into());
            }
            Some(_) => {}
            None => {
                let failure = SlotFailureV1 {
                    reason: CollectionStopReasonV1::OtherFatal,
                    text: error.into(),
                };
                self.register(&mut state, None, &failure);
            }
        }
    }

    /// Writes the file of a cause that has none yet. The lock is free
    /// meanwhile, so the judge never waits for this.
    fn keep(&self, slot: Option<usize>, rows: Value) {
        let mut document = self.document("fatal");
        document["phase"] = json!(self.phase());
        {
            let state = lock(&self.state);
            let mut causes = state.causes.iter();
            let Some(cause) = causes.find(|cause| cause.slot == slot && cause.file.is_none())
            else {
                return;
            };
            let (now, games) = self.look(&state);
            add(&mut document, self.cause(now, &games, cause));
        }
        add(&mut document, rows);
        let name = match slot {
            Some(slot) => format!("fatal-{}-{slot}.json", self.update),
            None => format!("fatal-{}.json", self.update),
        };
        let written = self.start.publish(&name, &document);
        let mut state = lock(&self.state);
        if let Err(error) = written {
            state.faults.push(error);
            return;
        }
        self.start.recorded.store(true, Ordering::Release);
        if let Some(cause) = state.causes.iter_mut().find(|cause| cause.slot == slot) {
            cause.file = Some(name);
        }
    }
}

/// The judge of the watchdog.
impl Batch {
    /// Runs `collect` with the judge beside it. Both have ended on return.
    fn judged<T>(
        self: &Arc<Self>,
        collect: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        std::thread::scope(|scope| {
            let closer = Closer(self);
            let judge = std::thread::Builder::new()
                .name("m3-judge".into())
                .spawn_scoped(scope, || {
                    let judging = std::panic::AssertUnwindSafe(|| self.judge());
                    if std::panic::catch_unwind(judging).is_err() {
                        self.start.end(FAULT_EXIT, "the judge panicked");
                    }
                });
            if let Err(error) = judge {
                let text = format!("the judge did not start: {error}");
                self.fault(text.clone());
                return Err(text);
            }
            COLLECTING.set(Some(Arc::clone(self)));
            let result = collect();
            if let Err(error) = &result {
                self.not_collected(error);
            }
            drop(closer);
            result
        })
    }

    /// Looks at all games together, once a second and once more after every
    /// worker has ended.
    fn judge(&self) {
        let mut state = lock(&self.state);
        loop {
            let (now, games) = self.look(&state);
            let deciding = deciding_game(&games);
            let overdue = state
                .stopped_at
                .is_some_and(|at| now.saturating_duration_since(at) >= STOP_GRACE);
            let open = overdue && games.iter().any(|(_, sample)| playing(sample));
            if deciding.is_some() || open {
                return self.end_early(state, now, &games, deciding);
            }
            if state.closed {
                return;
            }
            state = self
                .changed
                .wait_timeout(state, LOOK_INTERVAL)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Every attempt so far, all at one time. The caller holds the lock that a
    /// new start needs.
    fn look(&self, state: &State) -> (Instant, Vec<(Arc<Attempt>, Sample)>) {
        let attempts: Vec<_> = state
            .slots
            .iter()
            .flat_map(|slot| slot.attempts.iter().cloned())
            .collect();
        let (now, samples) = m3_progress_v1::look(&attempts, || self.start.now());
        (now, attempts.into_iter().zip(samples).collect())
    }

    /// A gap has come, or a game is still open 30 s after the stop. Ends the
    /// process with everything that this look shows. The lock stays taken, so
    /// nothing starts, ends or fails between the look and the end.
    fn end_early(
        &self,
        mut state: MutexGuard<'_, State>,
        now: Instant,
        games: &[(Arc<Attempt>, Sample)],
        deciding: Option<usize>,
    ) {
        self.stop_locked(&mut state);
        let open: Vec<usize> = games
            .iter()
            .filter(|(_, sample)| playing(sample))
            .map(|(attempt, _)| attempt.game.slot)
            .collect();
        let kind = if deciding.is_some() { "gap" } else { "stuck" };
        let mut document = self.document(kind);
        document["look_ns"] = json!(self.start.nanos(now));
        document["stopped_ns"] = json!(state.stopped_at.map(|at| self.start.nanos(at)));
        document["deciding"] = json!(deciding.map(|index| {
            let (attempt, sample) = &games[index];
            self.game(now, attempt, sample)
        }));
        document["others"] = games
            .iter()
            .enumerate()
            .filter(|(index, (_, sample))| {
                // Also halts and refusals, whether or not they are a cause.
                Some(*index) != deciding
                    && (sample.end != Some(End::Natural) || sample.first_expiry.is_some())
            })
            .map(|(_, (attempt, sample))| self.game(now, attempt, sample))
            .collect();
        document["open_slots"] = json!(open);
        document["causes"] = self.causes(&state, now, games);
        document["faults"] = json!(state.faults);
        if self.is_panel() {
            let results = state.slots.iter().enumerate();
            document["results"] = results
                .filter_map(|(slot, over)| {
                    let sha256 = over.published.as_ref()?;
                    Some(json!({"slot": slot, "sha256": sha256}))
                })
                .collect();
        }
        let code = if !state.faults.is_empty() {
            FAULT_EXIT
        } else if !state.causes.is_empty() {
            CAUSE_EXIT
        } else {
            GAP_EXIT
        };
        let mut reason = match deciding.map(|index| &games[index].0) {
            Some(game) => format!(
                "slot {}, attempt {}: no decision for {WATCHDOG_SECONDS} s",
                game.game.slot, game.attempt
            ),
            None => format!(
                "slots {open:?} did not end within {} s after the stop",
                STOP_GRACE.as_secs()
            ),
        };
        let causes = state.causes.iter().map(|cause| &cause.text);
        for text in causes.chain(&state.faults) {
            reason.push_str("; ");
            reason.push_str(text);
        }
        let name = format!("{kind}-{}.json", self.update);
        match self.start.publish(&name, &document) {
            Ok(_) => self.start.end(code, &reason),
            Err(error) => self.start.end(FAULT_EXIT, &format!("{error}; {reason}")),
        }
    }
}

/// Whether the game itself still goes on. The collector's check of a finished
/// one is no reason to end the process.
fn playing(sample: &Sample) -> bool {
    sample.end.is_none() && sample.terminal_at.is_none()
}

/// The game whose gap decides: the earliest deadline, then the lowest slot. A
/// look shows every gap that is over by then, so a later one decides the same.
fn deciding_game(games: &[(Arc<Attempt>, Sample)]) -> Option<usize> {
    games
        .iter()
        .enumerate()
        .filter_map(|(index, (attempt, sample))| {
            let expiry = sample.first_expiry?;
            Some((expiry.deadline, attempt.game.slot, attempt.attempt, index))
        })
        .min()
        .map(|(.., index)| index)
}

/// The evidence of the batch.
impl Batch {
    /// Every worker and the judge have ended. Writes the final record, and
    /// ends the process if the evidence is not complete. Only an update has a
    /// collection and an output.
    fn settle(
        &self,
        result: Result<Option<&Value>, &str>,
        output: Option<&Path>,
    ) -> Result<(), String> {
        // Only an error outside the slots can be without its file until now.
        self.keep(None, json!({}));
        let mut document = self.document("final");
        document["outcome"] = json!(match result {
            Ok(Some(_)) => "collected",
            Ok(None) => "played",
            Err(_) => "failed",
        });
        document["error"] = json!(result.err());
        let mut state = lock(&self.state);
        if state.starts.try_recv().is_ok() {
            state.faults.push("a start was not registered".into());
        }
        if !state.causes.is_empty() {
            self.start.recorded.store(true, Ordering::Release);
        }
        if state.causes.iter().any(|cause| cause.file.is_none()) {
            state.faults.push("a cause has no file of its own".into());
        }
        if result.is_ok() {
            if state.stopped_at.is_some() {
                state.faults.push("a stopped batch was collected".into());
            }
            match output.map(|output| fs::read(output.join("collection.json"))) {
                Some(Ok(bytes)) => {
                    document["collection_sha256"] = json!(hex(&Sha256::digest(&bytes)));
                }
                Some(Err(error)) => state.faults.push(format!("collection.json: {error}")),
                None => {}
            }
        }
        let nanos = |at: Option<Instant>| at.map(|at| self.start.nanos(at));
        document["asked_ns"] = json!(nanos(state.asked_at));
        document["allowed_ns"] = json!(nanos(state.allowed_at));
        document["stopped_ns"] = json!(nanos(state.stopped_at));
        let (now, games) = self.look(&state);
        let mut slots = Vec::new();
        for (index, scheduled) in self.schedule.iter().enumerate() {
            let slot = &state.slots[index];
            let attempts: Vec<_> = games
                .iter()
                .filter(|(attempt, _)| attempt.game.slot == index)
                .collect();
            let published = match self.purpose {
                Purpose::Update { .. } => "trajectory_sha256",
                Purpose::Panel(_) => "game_sha256",
            };
            slots.push(json!({
                "slot": index,
                "pair_index": index / 2,
                "episode_id": scheduled.episode_id,
                "scheduled_seed": scheduled.seed,
                "learner_seat": scheduled.learner_seat,
                "outcome": slot.outcome(),
                published: slot.published,
                "attempts": attempts
                    .iter()
                    .map(|(attempt, sample)| self.game(now, attempt, sample))
                    .collect::<Vec<_>>(),
            }));
            // A read has no list of its games besides this one.
            let own = json!(slot.published);
            let collected = result
                .ok()
                .map(|c| c.map_or(&own, |c| &c["trajectories"][index]["sha256"]));
            if let Err(error) = slot.check(&attempts, collected) {
                state.faults.push(format!("slot {index}: {error}"));
            }
        }
        document["slots"] = json!(slots);
        document["causes"] = self.causes(&state, now, &games);
        document["faults"] = json!(state.faults);
        let name = format!("final-{}.json", self.update);
        if let Err(error) = self.start.publish(&name, &document) {
            state.faults.push(error);
        }
        if state.faults.is_empty() {
            return Ok(());
        }
        let faults = state.faults.join("; ");
        drop(state);
        self.start.end(FAULT_EXIT, &faults);
        Err(format!("supervision fault: {faults}"))
    }

    fn document(&self, kind: &str) -> Value {
        let mut document = self.start.document(kind);
        document["update"] = json!(self.update);
        match &self.purpose {
            Purpose::Update { iteration, after } => {
                document["iteration"] = json!(iteration);
                document["after"] = json!(after);
            }
            Purpose::Panel(identity) => document["read"] = identity.clone(),
        }
        document
    }

    /// Adds this batch to `progress.json`.
    fn show(&self, document: &mut Value) {
        let state = lock(&self.state);
        let entered = match (state.asked_at, state.allowed_at) {
            (_, Some(at)) => Some((self.phase(), at)),
            (Some(at), None) => Some(("waiting", at)),
            (None, None) => None,
        };
        if let Some((phase, since)) = entered {
            document["phase"] = json!(phase);
            document["phase_ms"] = json!(since.elapsed().as_millis() as u64);
        }
        match &self.purpose {
            Purpose::Update { after, .. } => document["after"] = json!(after),
            Purpose::Panel(identity) => document["read"] = identity.clone(),
        }
        document["scheduled_slots"] = json!(self.schedule.len());
        let over = state.slots.iter().filter(|slot| slot.published.is_some());
        document["finished_slots"] = json!(over.count());
        document["stopping"] = json!(state.stopped_at.is_some());
        document["faults"] = json!(state.faults);
        let (now, games) = self.look(&state);
        document["causes"] = self.causes(&state, now, &games);
        drop(state);
        // A read has too many finished games to show them every second.
        document["games"] = games
            .iter()
            .filter(|(_, sample)| !self.is_panel() || sample.end.is_none())
            .map(|(attempt, sample)| self.game(now, attempt, sample))
            .collect();
    }

    /// Every cause so far. `file` is null as long as no synced file holds it.
    fn causes(&self, state: &State, now: Instant, games: &[(Arc<Attempt>, Sample)]) -> Value {
        let shown = state.causes.iter().map(|cause| {
            let mut shown = self.cause(now, games, cause);
            shown["file"] = json!(cause.file);
            shown
        });
        shown.collect()
    }

    /// One cause with all attempts of its slot, in the same form in every file.
    fn cause(&self, now: Instant, games: &[(Arc<Attempt>, Sample)], cause: &Cause) -> Value {
        let attempts: Vec<_> = games
            .iter()
            .filter(|(attempt, _)| Some(attempt.game.slot) == cause.slot)
            .collect();
        let failed = attempts.iter().filter(|(_, sample)| {
            !matches!(sample.end, None | Some(End::Natural | End::Cancelled))
        });
        let scheduled = cause.slot.map(|slot| &self.schedule[slot]);
        json!({
            "slot": cause.slot,
            "pair_index": cause.slot.map(|slot| slot / 2),
            "episode_id": scheduled.map(|game| &game.episode_id),
            "scheduled_seed": scheduled.map(|game| game.seed),
            "learner_seat": scheduled.map(|game| game.learner_seat),
            "reason": cause.reason,
            "error": cause.text,
            "failed_attempts": failed.count(),
            "attempts": attempts
                .iter()
                .map(|(attempt, sample)| self.game(now, attempt, sample))
                .collect::<Vec<_>>(),
        })
    }

    /// One attempt, in the same form in every file.
    fn game(&self, now: Instant, attempt: &Attempt, sample: &Sample) -> Value {
        let nanos = |at| self.start.nanos(at);
        let game = &attempt.game;
        let playing = playing(sample);
        let idle = now.saturating_duration_since(sample.last_progress);
        let mut shown = json!({
            "pair_index": game.pair_index,
            "slot": game.slot,
            "attempt": attempt.attempt,
            "episode_id": game.episode_id,
            "scheduled_seed": game.scheduled_seed,
            "attempt_seed": attempt.attempt_seed,
            "learner_seat": self.schedule[game.slot].learner_seat,
            "started_ns": nanos(attempt.started_at),
            "physical_decisions": sample.physical_decisions,
            "last_progress_ns": nanos(sample.last_progress),
            "idle_ms": playing.then_some(idle.as_millis() as u64),
            "last_action": LastActionV1::of(sample.last_action()),
            "first_expiry": sample.first_expiry.map(|expiry| json!({
                "deadline_ns": nanos(expiry.deadline),
                "physical_decisions": expiry.physical_decisions,
                "last_action": LastActionV1::of(sample.expiry_action),
            })),
            "game_over_ns": sample.terminal_at.map(nanos),
            "end": sample.end.map(|end| match end {
                End::Natural => "natural",
                End::NonNatural => "non_natural",
                End::EncoderRefusal => "encoder_refusal",
                End::Error => "error",
                End::Panicked => "panicked",
                End::Cancelled => "cancelled",
            }),
            "ended_ns": sample.ended_at.map(nanos),
        });
        if self.is_panel() {
            shown["driver_decisions"] = json!(sample.driver_decisions);
            if sample.first_expiry.is_some() {
                shown["first_expiry"]["driver_decisions"] = json!(sample.expiry_driver_decisions);
            }
        }
        shown
    }
}

impl Slot {
    fn outcome(&self) -> Outcome {
        if self.failed {
            Outcome::Failed
        } else if self.cancelled {
            Outcome::Cancelled
        } else if self.halted {
            Outcome::Halted
        } else if self.published.is_some() {
            Outcome::Completed
        } else {
            Outcome::NotStarted
        }
    }

    /// `collected`: the digest that a complete collection names for this slot.
    fn check(
        &self,
        attempts: &[&(Arc<Attempt>, Sample)],
        collected: Option<&Value>,
    ) -> Result<(), String> {
        let outcome = self.outcome();
        ensure(
            attempts.iter().all(|(_, sample)| sample.end.is_some()),
            "an attempt has no end",
        )?;
        ensure(
            outcome != Outcome::NotStarted || attempts.is_empty(),
            "its last attempt has no outcome",
        )?;
        let end = match outcome {
            Outcome::Completed => Some(End::Natural),
            Outcome::Halted => Some(End::NonNatural),
            _ => None,
        };
        if end.is_some() {
            ensure(
                attempts.last().is_some_and(|(_, sample)| {
                    sample.end == end && Some(sample.physical_decisions) == self.decisions
                }),
                "its published game is not the last attempt",
            )?;
        }
        let Some(collected) = collected else {
            return Ok(());
        };
        ensure(
            end.is_some() && collected.as_str() == self.published.as_deref(),
            "the collection holds another game or none",
        )
    }
}

#[cfg(test)]
mod tests;
