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
//! The launcher also gives the trainer a file each for stdout and stderr,
//! never a pipe. If nobody emptied a full pipe, every worker would stand still
//! in its next message. That can be before it has a game whose time could run
//! out, so no gap would show it.
//!
//! The trainer writes the rest. Only `progress.json` is ever replaced, the
//! others are synced before anything follows from them. That includes their
//! names, except on Windows, where a sudden power loss can take one:
//!
//! - `trainer.json` claims the folder;
//! - `progress.json`, once a second, is for alerts and proves nothing. One
//!   more write of it has to succeed before the trainer learns from a batch;
//! - `fatal-U-S.json`: slot S failed for good. Nothing starts any more, and
//!   the other games end at their next decision. An error outside the slots
//!   is in `fatal-U.json` or, before the first update, in `fatal-start.json`.
//!   A cap has no such file, only the collector's own `collection-stop.json`;
//! - `gap-U.json`: a game completed no physical decision for 600 s. It is
//!   written at once, and the batch stops;
//! - `final-U.json`: every slot with every attempt, before the trainer learns
//!   from the batch, after a failed one, and before the judge ends the process.
//!
//! A cause is what is fatal for a batch: a slot's third failed attempt, a
//! refusal without a retry, an error, a panic, a publication that failed, a
//! cap. The batch knows it and stops in one step, before any file names it.
//! No game starts between the end of a failed one and that step. Only while a
//! natural end is still being checked can another game start, although that
//! check can fail. A cap is known only after the last game, when the collector
//! has written its ledgers. `gap` names every cause that the batch knows by
//! then, and `final` also the later ones, each in full. The `file` of a cause
//! is the synced file that holds it alone, or null as long as there is none.
//! For a cap, and for any other stop that the collector wrote down first, that
//! is `collection-stop.json` in its output. A slot can have more than one
//! cause, and so can the batch outside the slots. The files after the first
//! one are called `fatal-U-S.2.json` or `fatal-U.2.json`, and so on.
//!
//! After a gap the trainer can't end as usual, so the judge ends the process.
//! It waits until every slot is done and the collector is back, and it gives
//! them 30 s from the stop. That is a time to wait and no date for evidence: a
//! slot that is done when the judge looks counts, also if it came later. A
//! slot is done once its worker has let go of it, with everything about it on
//! file. Until then it is pending, even if its result is on file already. A
//! game that is still open has no outcome and stays open in `final`. An error
//! that comes after the judge's last look is in no record.
//!
//! After a gap a cap is no cause, and neither `gap` nor `final` names it: a
//! game that stands still can keep the collector from ever counting. The
//! ledgers can be missing for the same reason. But every halt and refusal that
//! a cap counts is in `final`.
//!
//! After any other stop the judge ends the process only if a game is still
//! open after 30 s. Its codes are:
//!
//! - 75: a gap, and by the judge's last look no slot had failed for good, no
//!   error outside the slots had come up, and there was no fault. It doesn't
//!   say that the batch is within its caps. So it allows no repeat by itself:
//!   the launcher has to count the halts and refusals in `final` first;
//! - 76: there is a cause, and because of a gap or an open game the trainer
//!   can't end as usual;
//! - 77: a fault. Evidence can't be written or is incomplete, for example
//!   because a slot was still pending when the judge looked after the 30 s, or
//!   because the collector was not back then although no game was open. This is
//!   also the code without a gap or an open game, and no update is published.
//!
//! A game that sees the stop may have to wait while the judge syncs a file,
//! and its end is dated after that. So `final` can show a `first_expiry` for
//! it too. That decides nothing: another gap was first, or a cause ends the
//! run in any case.
//!
//! U counts the updates of a run over all its config files. Times are
//! nanoseconds of the monotonic clock since `origin_unix_ms`.
//!
//! A development read (`cube_m3_panel_v1`) runs under the same judge and
//! leaves the same files, with these differences: it needs no permission,
//! every accepted decision renews a game's clock, no game is repeated, every
//! refusal is a cause, and `game-U-S.json` holds the result of slot S. The
//! result of a failed game is part of its cause instead, and a game that the
//! stop cuts off has none. A result that can't be written is a fault and no
//! cause, and its slot is `not_written`. `gap` and `final` list the results
//! that the batch has registered by then. A result is on file a moment before
//! that, so `final` can call a slot pending although its file is there.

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
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError, WaitTimeoutResult};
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

/// Refuses a folder with a file whose name begins with one of `used`.
fn ensure_unused(folder: &Path, used: &[&str]) -> Result<(), String> {
    for entry in fs::read_dir(folder).map_err(err)? {
        let name = entry.map_err(err)?.file_name();
        let name = name.to_string_lossy();
        ensure(
            !used.iter().any(|used| name.starts_with(used)),
            "the supervision folder was used by an earlier start",
        )?;
    }
    Ok(())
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
    /// The worker of this slot wants to start an attempt.
    Start(usize),
    /// That start has waited a whole second, because a game is over and the
    /// batch doesn't know yet what follows. It gets here after each such wait,
    /// and never under the batch's lock.
    Waits(usize),
    /// The game in this slot comes to its next decision.
    Decision(usize),
    /// An action in this slot is counted, and the game hasn't gone on yet.
    Counted(usize),
    /// The game in this slot is over. The collector still has all its rows,
    /// and checks a natural end. A refused game gets here twice: before the
    /// refusal is recorded, and when the collector leaves the game.
    GameOver(usize),
    /// The collector has put a finished game together and checks it next.
    Check(usize),
    /// That check has panicked, and the rows of the game are dropped next.
    Rows(usize),
    /// The trainer has an attempt in this slot back, with a game or an error,
    /// and hasn't looked at it yet.
    Back(usize),
    /// The collector knows the outcome, and the batch doesn't.
    Returned(usize),
    /// An attempt in this slot is over, and the batch knows what follows.
    Over(usize),
    /// The attempts in this slot are over.
    Played(usize),
    /// The slot's rows go into the two ledgers now.
    Ledgers(usize),
    /// The slot's game is published now.
    Publication(usize),
    /// Before this file is written. The judge has the batch's lock then.
    Write(&'a str),
}

#[cfg(test)]
type Hold = Arc<dyn Fn(Moment<'_>) + Send + Sync>;

/// The exit code in tests if a file also failed that no test has refused.
/// Neither the program nor a test has it for anything else.
#[cfg(test)]
const UNREFUSED_EXIT: i32 = 79;

/// Tests set the judge's clock, read the exit code and hold a thread.
#[cfg(test)]
#[derive(Default)]
struct TestControls {
    /// What the judge's clock shows, and when a test has set it.
    now: Mutex<Option<(Instant, Instant)>>,
    exit: Mutex<Option<i32>>,
    hold: Mutex<Option<Hold>>,
    /// A file could not be written, and no test has refused it.
    unrefused: AtomicBool,
}

#[cfg(test)]
impl TestControls {
    /// The judge's clock stands at `now` for ten minutes, which is longer than
    /// a test waits. After that it goes on, so a judge that still waits comes
    /// to the end of its 30 s, and a test that has failed can end.
    fn set_clock(&self, now: Instant) {
        *lock(&self.now) = Some((now, Instant::now()));
    }

    /// `file` could not be written. A test refuses a file by a directory with
    /// its name. Only the claim of a folder also fails on purpose after it has
    /// got its name, and `open` looks for that itself.
    fn not_written(&self, file: &Path) {
        if !file.is_dir() && !file.ends_with("trainer.json") {
            self.unrefused.store(true, Ordering::Release);
        }
    }

    /// `code`, unless a file failed that no test has refused. A test that
    /// expects another fault could not tell the two apart.
    fn exit_code(&self, code: i32) -> i32 {
        if self.unrefused.load(Ordering::Acquire) {
            UNREFUSED_EXIT
        } else {
            code
        }
    }
}

impl Start {
    fn now(&self) -> Instant {
        #[cfg(test)]
        if let Some((now, set)) = *lock(&self.test.now) {
            return now + set.elapsed().saturating_sub(Duration::from_secs(600));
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

    /// Writes one new file. It is synced when this returns its digest, and so
    /// is its name, except on Windows.
    fn publish(&self, name: &str, document: &Value) -> Result<String, String> {
        #[cfg(test)]
        self.reached(Moment::Write(name));
        let bytes = serde_json::to_vec(document).map_err(err)?;
        capture_existing_publication_parent_v1(&self.folder)
            .and_then(|parent| {
                publish_new_bytes_v1(&parent, format!(".{name}.stage"), name, &bytes)
            })
            .map(|_| hex(&Sha256::digest(&bytes)))
            .map_err(|error| {
                #[cfg(test)]
                self.test.not_written(&self.folder.join(name));
                format!("{name} not written: {error}")
            })
    }

    /// Ends this process. A game can stand still inside a write to stderr, so
    /// the message gets one second and no more.
    fn end(&self, code: i32, reason: &str) {
        #[cfg(test)]
        let code = self.test.exit_code(code);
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
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetCurrentProcess() -> *mut std::ffi::c_void;
            fn TerminateProcess(process: *mut std::ffi::c_void, code: u32) -> i32;
        }
        // SAFETY: `GetCurrentProcess` returns a pseudo-handle that needs no
        // closing, and any code is allowed. If it works, it doesn't return.
        unsafe { TerminateProcess(GetCurrentProcess(), code as u32) };
    }
    // Another system, or Windows has refused.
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
                    // Not printed, because a full pipe could keep the answer.
                    failures += u64::from(written.is_err());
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

    /// Writes `progress.json` now. A write that failed before doesn't count,
    /// and one that takes longer than `limit` has failed.
    fn beat(&self, limit: Duration) -> Result<(), String> {
        let (answer, written) = mpsc::channel();
        // Without its thread nobody keeps the sender, and the wait ends.
        match &self.asks {
            Some(asks) => drop(asks.send(answer)),
            None => drop(answer),
        }
        written
            .recv_timeout(limit)
            .unwrap_or_else(|error| {
                Err(match error {
                    mpsc::RecvTimeoutError::Timeout => {
                        format!("not written within {} s", limit.as_secs_f64())
                    }
                    mpsc::RecvTimeoutError::Disconnected => {
                        "the thread that writes it has ended".into()
                    }
                })
            })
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
        ensure_unused(
            folder,
            &["trainer.json", "progress.json", "gap-", "fatal-", "final-"],
        )?;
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
        ensure_unused(&self.start.folder, &["game-"])?;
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

    /// A complete batch counts only if this start could be seen until its end.
    fn last_beat(&self, batch: &Batch) {
        if let Some(heartbeat) = &self.heartbeat {
            if let Err(error) = heartbeat.beat(STOP_GRACE) {
                lock(&batch.state).faults.push(error);
            }
        }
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
                gap: None,
                cap_after_gap: None,
                collecting: false,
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
    /// `open_v1`, but this process goes on when the judge ends it, and the
    /// judge's clock stands until the test sets it. So a busy machine can't use
    /// up its 30 s.
    pub(crate) fn open_for_test_v1(folder: &Path) -> Result<Self, String> {
        let supervision = Self::open(folder, Box::new(|_| {}))?;
        supervision.set_clock_for_test_v1(Duration::ZERO);
        Ok(supervision)
    }

    pub(crate) fn exit_code_for_test_v1(&self) -> Option<i32> {
        *lock(&self.start.test.exit)
    }

    /// Reads the exit code also after `finish_v1` or the drop, because both can
    /// end the process too.
    pub(crate) fn exit_watch_for_test_v1(&self) -> impl Fn() -> Option<i32> {
        let start = Arc::clone(&self.start);
        move || *lock(&start.test.exit)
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

    /// Whether the worker of `slot` is done with it. It has an outcome then.
    pub(crate) fn is_done_for_test_v1(&self, slot: usize) -> bool {
        let batch = lock(&self.current).batch.clone();
        batch.is_some_and(|batch| {
            let slot = &lock(&batch.state).slots[slot];
            slot.outcome() != Outcome::NotStarted && !slot.busy
        })
    }

    /// Sets the judge's clock to `now`, and it looks once. The exit code if it
    /// ended the process.
    pub(crate) fn look_for_test_v1(&self, now: Instant) -> Option<i32> {
        let batch = lock(&self.current).batch.clone()?;
        let mut state = lock(&batch.state);
        self.start.test.set_clock(now);
        let ended = batch.look_and_decide(&mut state);
        self.exit_code_for_test_v1().filter(|_| ended)
    }

    /// Sets the judge's clock `ahead` of the real one.
    pub(crate) fn set_clock_for_test_v1(&self, ahead: Duration) {
        self.start.test.set_clock(Instant::now() + ahead);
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
    /// A worker has it (`Job`), so something about it can still follow.
    busy: bool,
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
    /// What a read knows about its failed game.
    result: Option<Value>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Completed,
    Halted,
    Failed,
    Cancelled,
    NotStarted,
    /// Played, but its result can't be written. That is a fault.
    NotWritten,
    /// Only where the judge ends the process: the game is not over.
    Open,
    /// Only there too: the worker holds something that is not on file.
    Pending,
}

/// The first gap of a batch.
struct Gap {
    slot: usize,
    attempt: u32,
    /// The digest of its file, or `None` if it can't be written.
    sha256: Option<String>,
}

/// Something fatal for the batch.
struct Cause {
    /// The slot that failed for good, or `None` outside the slots.
    slot: Option<usize>,
    reason: CollectionStopReasonV1,
    text: String,
    /// A thread writes its file or has tried to, so no other one does.
    claimed: bool,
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
    gap: Option<Gap>,
    /// The cap that the collector met after the gap, in its own words.
    cap_after_gap: Option<String>,
    /// The collector is at work. When it is back, every worker has ended.
    collecting: bool,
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
        batch.keep(None, &json!({}));
    }
}

/// Goes with a thread of the scheduler. A panic outside the slots ends the
/// thread, but the scheduler hears of it only when it joins it. Until then it
/// can be waiting for a worker whose game stands still.
pub(super) struct Worker(Option<Arc<Batch>>);

impl Worker {
    /// For a thread that this driver thread is about to start.
    pub(super) fn of_this_driver() -> Self {
        Self(COLLECTING.with_borrow(Clone::clone))
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let (true, Some(batch)) = (std::thread::panicking(), &self.0) {
            // The scheduler says the same, once the other workers are done.
            let text = "collector thread panicked";
            batch.stopped(CollectionStopReasonV1::OtherFatal, text);
            batch.keep(None, &json!({}));
        }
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

/// Lets the judge go when the collector is back, also if it panics. Without a
/// gap that panic ends the trainer, but after one the judge does that.
struct Closer<'a>(&'a Batch);

impl Drop for Closer<'_> {
    fn drop(&mut self) {
        let Self(batch) = *self;
        let gap = lock(&batch.state).gap.is_some();
        if gap && std::thread::panicking() {
            let text = "the collector panicked outside the slots";
            batch.stopped(CollectionStopReasonV1::OtherFatal, text);
            batch.keep(None, &json!({}));
        }
        lock(&batch.state).collecting = false;
        batch.changed.notify_all();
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
        let Self { batch, slot } = *self;
        if std::thread::panicking() {
            let failure = SlotFailureV1 {
                reason: CollectionStopReasonV1::OtherFatal,
                text: "the collector panicked outside a game".into(),
            };
            batch.register(&mut lock(&batch.state), Some(slot), &failure);
            batch.keep(Some(slot), &json!({}));
        }
        // Everything about the slot is on file now, or there is a fault.
        lock(&batch.state).slots[slot].busy = false;
        batch.changed.notify_all();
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
        #[cfg(test)]
        let asked = Instant::now();
        let answer = loop {
            // No test waits this long. One that has failed before it answers
            // would never end otherwise.
            #[cfg(test)]
            assert!(asked.elapsed().as_secs() < 300, "nobody answers");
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
        let mut state = lock(&self.state);
        if state.stopped_at.is_some() {
            return None;
        }
        state.slots[slot].busy = true;
        Some(Job { batch: self, slot })
    }

    /// Starts one attempt with `begin` and the time, and keeps it, or refuses
    /// it. A refused attempt never plays, and its slot counts as cancelled.
    pub(super) fn begin(
        &self,
        slot: usize,
        begin: impl FnOnce(Instant) -> Option<ActiveAttempt>,
    ) -> Option<ActiveAttempt> {
        #[cfg(test)]
        self.reached(Moment::Start(slot));
        #[cfg(test)]
        let asked = Instant::now();
        let mut state = lock(&self.state);
        while state.stopped_at.is_none() {
            // No test waits this long. A start that never gives the lock back
            // would keep its test from ever ending.
            #[cfg(test)]
            assert!(asked.elapsed().as_secs() < 300, "slot {slot} still waits");
            // Read before the look, so that no game can have ended earlier
            // than a start that doesn't know of it.
            let now = Instant::now();
            let (_, games) = self.look(&state);
            if games.iter().any(|(_, sample)| sample.unclassified()) {
                // That end can be fatal. Its worker or a stop wakes this one.
                let waited = self.wait(state);
                state = waited.0;
                // Only after a real wait, so that a test notices a program
                // without one. The next look sees what changes meanwhile.
                #[cfg(test)]
                if waited.1.timed_out() {
                    drop(state);
                    self.reached(Moment::Waits(slot));
                    state = lock(&self.state);
                }
                continue;
            }
            // Dated and kept under one lock: no look and no stop comes between.
            let active = begin(now);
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
            break;
        }
        state.slots[slot].cancelled = true;
        None
    }

    /// Waits for the next change, but at most for a second.
    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> (MutexGuard<'a, State>, WaitTimeoutResult) {
        self.changed
            .wait_timeout(state, LOOK_INTERVAL)
            .unwrap_or_else(PoisonError::into_inner)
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
        lock(&self.state).slots[slot].only_cancelled()
    }

    /// An attempt is over. Its end, a cause that follows from it and the stop
    /// of the batch are one step: no look and no start comes between.
    pub(super) fn over(&self, attempt: ActiveAttempt) {
        let mut state = lock(&self.state);
        let (slot, failure) = attempt.end();
        if let Some(failure) = failure {
            self.register(&mut state, Some(slot), &failure);
        }
        drop(state);
        self.changed.notify_all();
        #[cfg(test)]
        self.reached(Moment::Over(slot));
    }

    /// Keeps a cause and stops the batch. No file has it yet. Only a report
    /// that says exactly the same again is no other cause.
    fn register(&self, state: &mut State, slot: Option<usize>, failure: &SlotFailureV1) {
        let known = state.causes.iter().any(|cause| {
            (cause.slot, cause.reason, &cause.text) == (slot, failure.reason, &failure.text)
        });
        if !known {
            state.causes.push(Cause {
                slot,
                reason: failure.reason,
                text: failure.text.clone(),
                claimed: false,
                file: None,
            });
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
        #[cfg(test)]
        {
            drop(state);
            self.reached(Moment::Played(slot));
        }
    }

    pub(super) fn published(&self, slot: usize, sha256: &str) {
        lock(&self.state).slots[slot].published = Some(sha256.to_owned());
    }

    /// A read's game is over, and its attempt ends here. The end, its cause if
    /// it has one and the stop of the batch are one step, as in `over`.
    /// `result` has the game's own count of `physical_decisions`. The file
    /// that holds it is synced when this returns.
    pub(super) fn keep_result(&self, game: ActiveAttempt, result: &Value) -> Result<(), String> {
        let mut state = lock(&self.state);
        let (slot, failure) = game.end();
        if let Some(failure) = &failure {
            state.slots[slot].result = Some(result.clone());
            self.register(&mut state, Some(slot), failure);
        }
        let attempts = state.slots[slot].attempts.clone();
        drop(state);
        self.changed.notify_all();
        #[cfg(test)]
        self.reached(Moment::Over(slot));
        if let Some(failure) = failure {
            self.keep(Some(slot), &json!({}));
            return Err(failure.text);
        }

        let (now, samples) = m3_progress_v1::look(&attempts, || self.start.now());
        let halted = samples
            .last()
            .is_some_and(|sample| sample.end == Some(End::NonNatural));
        let attempts = attempts.iter().zip(&samples);
        let attempts: Vec<_> = attempts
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
        // The lock is free meanwhile, so the judge never waits for this.
        let published = self.start.publish(&name, &document);
        let sha256 = published.inspect_err(|error| self.fault(error.clone()))?;
        let mut state = lock(&self.state);
        let slot = &mut state.slots[slot];
        slot.decisions = result["physical_decisions"].as_u64();
        slot.published = Some(sha256);
        slot.halted = halted;
        Ok(())
    }

    /// `slot` brings back `failure` and no game. `false`: another slot's
    /// outcome stands for this one. Otherwise it failed for good, and its files
    /// are synced when this returns. The answer and the cause are one step.
    /// The rows are the slot's own, so nothing here waits for a ledger.
    pub(super) fn fatal(
        &self,
        slot: usize,
        failure: &SlotFailureV1,
        non_natural: &[NonNaturalLedgerEntryV1],
        voids: &[EncoderRefusalVoidEntryV1],
    ) -> bool {
        {
            let mut state = lock(&self.state);
            if state.slots[slot].only_cancelled() {
                return false;
            }
            self.register(&mut state, Some(slot), failure);
        }
        let rows = json!({"non_natural": non_natural, "encoder_refusals": voids});
        self.keep(Some(slot), &rows);
        true
    }

    /// The collector stops for something outside the slots: a cap, an error of
    /// its scheduler or a panic. After a gap a cap is no cause, because the
    /// collector can't always get as far as to count. Every halt and refusal
    /// that a cap counts is in `final`.
    pub(super) fn stopped(&self, reason: CollectionStopReasonV1, text: &str) {
        use CollectionStopReasonV1::{NonNaturalCap, PerUpdateCap, RetryAffectedUnionCap, RunCap};
        let caps = [PerUpdateCap, RetryAffectedUnionCap, RunCap, NonNaturalCap];
        let failure = SlotFailureV1 {
            reason,
            text: text.into(),
        };
        let mut state = lock(&self.state);
        if state.gap.is_some() && caps.contains(&reason) {
            state.cap_after_gap = Some(failure.text);
        } else {
            self.register(&mut state, None, &failure);
        }
    }

    /// The batch failed with `error`. Every worker has ended, but the judge
    /// has not, so that a gap in its last look can't hide this either. After a
    /// gap only two errors are no cause: a missing game and a cap.
    fn not_collected(&self, error: &str) {
        {
            let mut state = lock(&self.state);
            if state.ended || !state.faults.is_empty() {
                return;
            }
            let follows = state.follows_from_the_gap(error);
            let told = |cause: &Cause| {
                // A read's scheduler puts its worker and the slot before the text.
                cause.text == error || (self.is_panel() && error.ends_with(&cause.text))
            };
            let mut causes = state.causes.iter_mut();
            match causes.find(|cause| told(cause)) {
                // The same error comes back once the collector's stop record
                // is written. It alone holds a cause outside the slots.
                Some(cause) if cause.slot.is_none() => {
                    cause
                        .file
                        .get_or_insert_with(|| COLLECTION_STOP_FILE_V1.into());
                }
                Some(_) => {}
                None if follows => {}
                None => {
                    let failure = SlotFailureV1 {
                        reason: CollectionStopReasonV1::OtherFatal,
                        text: error.into(),
                    };
                    self.register(&mut state, None, &failure);
                }
            }
        }
        self.keep(None, &json!({}));
        self.changed.notify_all();
    }

    /// Writes one file for every cause of `slot`, or of none, that has no file
    /// yet. The lock is free meanwhile, so the judge never waits for this. Two
    /// threads can fail outside the slots at the same time, so the one that
    /// writes a cause claims it first. The other one doesn't wait for the file.
    fn keep(&self, slot: Option<usize>, rows: &Value) {
        loop {
            let mut document = self.document("fatal");
            document["phase"] = json!(self.phase());
            // Its number among the causes of `slot`, and its index among all.
            let (number, index) = {
                let mut state = lock(&self.state);
                let causes = state.causes.iter().enumerate();
                let mut causes = causes.filter(|(_, cause)| cause.slot == slot).enumerate();
                let free = causes.find(|(_, (_, cause))| !cause.claimed && cause.file.is_none());
                let Some((number, (index, cause))) = free else {
                    return;
                };
                let (now, games) = self.look(&state);
                add(&mut document, self.cause(&state, now, &games, cause));
                state.causes[index].claimed = true;
                (number, index)
            };
            add(&mut document, rows.clone());
            let place = match slot {
                Some(slot) => format!("fatal-{}-{slot}", self.update),
                None => format!("fatal-{}", self.update),
            };
            let name = match number {
                0 => format!("{place}.json"),
                _ => format!("{place}.{}.json", number + 1),
            };
            let written = self.start.publish(&name, &document);
            let mut state = lock(&self.state);
            if let Err(error) = written {
                state.faults.push(error);
                return;
            }
            self.start.recorded.store(true, Ordering::Release);
            state.causes[index].file = Some(name);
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
            lock(&self.state).collecting = true;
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

    /// Looks at all games together, once a second, whenever something is over,
    /// and once more after the collector is back.
    fn judge(&self) {
        let mut state = lock(&self.state);
        while !self.look_and_decide(&mut state) {
            if !state.collecting && state.gap.is_none() {
                return;
            }
            state = self.wait(state).0;
        }
    }

    /// One look. `true`: it has ended the process, which only a test survives.
    fn look_and_decide(&self, state: &mut State) -> bool {
        let (now, games) = self.look(state);
        if state.gap.is_none() {
            if let Some(deciding) = deciding_game(&games) {
                self.keep_gap(state, now, &games, deciding);
            }
        }
        let Some(stopped_at) = state.stopped_at else {
            return false;
        };
        let overdue = now.saturating_duration_since(stopped_at) >= STOP_GRACE;
        let places = self.places(state, &games);
        let ends = if state.gap.is_some() {
            // A file that can't be written is a fault, and nobody waits for it.
            let on_file = !state.faults.is_empty() || !state.has_cause_without_file();
            // Until the collector is back it can still find an error.
            let over = !state.collecting && places.iter().all(|place| *place == Place::Done);
            overdue || (on_file && over)
        } else {
            // Without an open game the trainer comes to its end by itself.
            overdue && places.contains(&Place::Open)
        };
        if ends {
            self.end_early(state, now, &games, &places);
        }
        ends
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

    /// Where the work on every slot is.
    fn places(&self, state: &State, games: &[(Arc<Attempt>, Sample)]) -> Vec<Place> {
        let slots = state.slots.iter().enumerate();
        slots
            .map(|(index, slot)| {
                let mut attempts = games.iter().rev();
                let last = attempts.find(|(attempt, _)| attempt.game.slot == index);
                slot.place(last.map(|(_, sample)| sample))
            })
            .collect()
    }

    /// Writes down the first gap with everything that this look shows, and
    /// stops the batch. The lock stays taken, so between the look and the file
    /// the batch starts, classifies and registers nothing. A game can still
    /// mark its own end meanwhile. The file shows the look and not that. The
    /// deciding game is the same for good: whatever expires later has a later
    /// deadline.
    fn keep_gap(
        &self,
        state: &mut State,
        now: Instant,
        games: &[(Arc<Attempt>, Sample)],
        deciding: usize,
    ) {
        self.stop_locked(state);
        let (game, sample) = &games[deciding];
        let mut document = self.document("gap");
        document["look_ns"] = json!(self.start.nanos(now));
        document["stopped_ns"] = json!(state.stopped_at.map(|at| self.start.nanos(at)));
        document["deciding"] = self.game(now, game, sample);
        document["others"] = games
            .iter()
            .enumerate()
            .filter(|(index, (_, sample))| {
                // Also halts and refusals, whether or not they are a cause.
                *index != deciding
                    && (sample.end != Some(End::Natural) || sample.first_expiry.is_some())
            })
            .map(|(_, (attempt, sample))| self.game(now, attempt, sample))
            .collect();
        document["open_slots"] = games
            .iter()
            .filter(|(_, sample)| sample.playing())
            .map(|(attempt, _)| attempt.game.slot)
            .collect();
        document["causes"] = self.causes(state, now, games);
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
        let name = format!("gap-{}.json", self.update);
        let written = self.start.publish(&name, &document);
        state.gap = Some(Gap {
            slot: game.game.slot,
            attempt: game.attempt,
            sha256: written.map_err(|error| state.faults.push(error)).ok(),
        });
    }

    /// After a gap everything is on file, or the 30 s are over. Writes the
    /// final record and ends the process. The lock stays taken, so the record
    /// and the exit code say the same.
    fn end_early(
        &self,
        state: &mut State,
        now: Instant,
        games: &[(Arc<Attempt>, Sample)],
        places: &[Place],
    ) {
        let mut open = Vec::new();
        for (slot, place) in places.iter().enumerate() {
            match place {
                Place::Done => {}
                Place::Open => open.push(slot),
                Place::Pending => state.faults.push(format!(
                    "slot {slot}: its worker had not finished with it {} s after the stop",
                    STOP_GRACE.as_secs()
                )),
            }
        }
        // An open game holds up the collector, so that says nothing new. Without
        // one an error can still come up there, too late for any record.
        if open.is_empty() && state.collecting {
            state.faults.push(format!(
                "the collector had not finished {} s after the stop",
                STOP_GRACE.as_secs()
            ));
        }
        let (kind, mut reason) = match &state.gap {
            Some(gap) => {
                let Gap { slot, attempt, .. } = gap;
                let reason =
                    format!("slot {slot}, attempt {attempt}: no decision for {WATCHDOG_SECONDS} s");
                ("gap", reason)
            }
            None => {
                let seconds = STOP_GRACE.as_secs();
                let reason =
                    format!("slots {open:?} did not end within {seconds} s after the stop");
                ("stuck", reason)
            }
        };
        let written = self.record(state, now, games, &Ended::Early(kind), None);
        let code = if written.is_err() || !state.faults.is_empty() {
            FAULT_EXIT
        } else if !state.causes.is_empty() {
            CAUSE_EXIT
        } else {
            GAP_EXIT
        };
        let causes = state.causes.iter().map(|cause| &cause.text);
        for text in causes.chain(&state.faults).chain(written.as_ref().err()) {
            reason.push_str("; ");
            reason.push_str(text);
        }
        self.start.end(code, &reason);
    }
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

/// How a batch ended, for its final record.
enum Ended<'a> {
    Collected(&'a Value),
    /// Every game of a read has its result.
    Played,
    Failed(&'a str),
    /// The judge ends the process, for a gap or a stuck game.
    Early(&'static str),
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
        let mut state = lock(&self.state);
        if state.starts.try_recv().is_ok() {
            state.faults.push("a start was not registered".into());
        }
        if !state.causes.is_empty() {
            self.start.recorded.store(true, Ordering::Release);
        }
        let mut collection_sha256 = None;
        if result.is_ok() {
            if state.stopped_at.is_some() {
                state.faults.push("a stopped batch was collected".into());
            }
            match output.map(|output| fs::read(output.join("collection.json"))) {
                Some(Ok(bytes)) => collection_sha256 = Some(hex(&Sha256::digest(&bytes))),
                Some(Err(error)) => state.faults.push(format!("collection.json: {error}")),
                None => {}
            }
        }
        let (now, games) = self.look(&state);
        let ended = match result {
            Ok(Some(collection)) => Ended::Collected(collection),
            Ok(None) => Ended::Played,
            Err(error) => Ended::Failed(error),
        };
        if let Err(error) = self.record(&mut state, now, &games, &ended, collection_sha256) {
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

    /// Writes the final record. Whatever is not complete in it is a fault.
    fn record(
        &self,
        state: &mut State,
        now: Instant,
        games: &[(Arc<Attempt>, Sample)],
        ended: &Ended<'_>,
        collection_sha256: Option<String>,
    ) -> Result<(), String> {
        if state.has_cause_without_file() {
            state.faults.push("a cause has no file of its own".into());
        }
        let (outcome, error) = match ended {
            Ended::Collected(_) => ("collected", None),
            Ended::Played => ("played", None),
            Ended::Failed(error) => ("failed", Some(error)),
            Ended::Early(kind) => (*kind, None),
        };
        let published = match self.purpose {
            Purpose::Update { .. } => "trajectory_sha256",
            Purpose::Panel(_) => "game_sha256",
        };
        let mut document = self.document("final");
        document["outcome"] = json!(outcome);
        document["error"] = json!(error);
        if let Some(sha256) = collection_sha256 {
            document["collection_sha256"] = json!(sha256);
        }
        let nanos = |at: Option<Instant>| at.map(|at| self.start.nanos(at));
        document["asked_ns"] = json!(nanos(state.asked_at));
        document["allowed_ns"] = json!(nanos(state.allowed_at));
        document["stopped_ns"] = json!(nanos(state.stopped_at));
        document["look_ns"] = json!(self.start.nanos(now));
        document["gap"] = json!(state.gap.as_ref().map(|gap| json!({
            "slot": gap.slot,
            "attempt": gap.attempt,
            "sha256": gap.sha256,
        })));
        let places = self.places(state, games);
        let mut slots = Vec::new();
        for (index, scheduled) in self.schedule.iter().enumerate() {
            let slot = &state.slots[index];
            let attempts: Vec<_> = games
                .iter()
                .filter(|(attempt, _)| attempt.game.slot == index)
                .collect();
            let outcome = match (ended, places[index]) {
                (Ended::Early(_), Place::Open) => Outcome::Open,
                (Ended::Early(_), Place::Pending) => Outcome::Pending,
                _ => slot.outcome(),
            };
            slots.push(json!({
                "slot": index,
                "pair_index": index / 2,
                "episode_id": scheduled.episode_id,
                "scheduled_seed": scheduled.seed,
                "learner_seat": scheduled.learner_seat,
                "outcome": outcome,
                published: slot.published,
                "attempts": attempts
                    .iter()
                    .map(|(attempt, sample)| self.game(now, attempt, sample))
                    .collect::<Vec<_>>(),
            }));
            if matches!(outcome, Outcome::Open | Outcome::Pending) {
                continue;
            }
            // A read has no list of its games besides this one.
            let own = json!(slot.published);
            let collected = match ended {
                Ended::Collected(collection) => Some(&collection["trajectories"][index]["sha256"]),
                Ended::Played => Some(&own),
                Ended::Failed(_) | Ended::Early(_) => None,
            };
            if let Err(error) = slot.check(&attempts, collected) {
                state.faults.push(format!("slot {index}: {error}"));
            }
        }
        document["slots"] = json!(slots);
        document["causes"] = self.causes(state, now, games);
        document["faults"] = json!(state.faults);
        let name = format!("final-{}.json", self.update);
        self.start.publish(&name, &document).map(|_| ())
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
            Purpose::Panel(identity) => {
                document["read"] = identity.clone();
                let over = state.slots.iter().filter(|slot| slot.published.is_some());
                document["finished_slots"] = json!(over.count());
            }
        }
        document["scheduled_slots"] = json!(self.schedule.len());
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
            let mut shown = self.cause(state, now, games, cause);
            shown["file"] = json!(cause.file);
            shown
        });
        shown.collect()
    }

    /// One cause with all attempts of its slot, in the same form in every file.
    fn cause(
        &self,
        state: &State,
        now: Instant,
        games: &[(Arc<Attempt>, Sample)],
        cause: &Cause,
    ) -> Value {
        let attempts: Vec<_> = games
            .iter()
            .filter(|(attempt, _)| Some(attempt.game.slot) == cause.slot)
            .collect();
        let failed = attempts.iter().filter(|(_, sample)| {
            !matches!(sample.end, None | Some(End::Natural | End::Cancelled))
        });
        let scheduled = cause.slot.map(|slot| &self.schedule[slot]);
        let mut shown = json!({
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
        });
        if self.is_panel() {
            shown["result"] = json!(cause
                .slot
                .and_then(|slot| state.slots[slot].result.as_ref()));
        }
        shown
    }

    /// One attempt, in the same form in every file.
    fn game(&self, now: Instant, attempt: &Attempt, sample: &Sample) -> Value {
        let nanos = |at| self.start.nanos(at);
        let game = &attempt.game;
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
            "idle_ms": sample.playing().then_some(idle.as_millis() as u64),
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
            "failure": attempt.failure.get(),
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

/// Where the work on a slot is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    /// Nobody works on it, so everything about it is on file.
    Done,
    /// Its game goes on or stands still. Nobody holds an outcome of it.
    Open,
    /// Its worker holds something that isn't on file yet.
    Pending,
}

impl State {
    fn has_cause_without_file(&self) -> bool {
        self.causes.iter().any(|cause| cause.file.is_none())
    }

    /// Whether the collector's error only says that a game is missing, or which
    /// cap it met. After a gap neither is a cause.
    fn follows_from_the_gap(&self, error: &str) -> bool {
        let first = self.slots.iter().position(|slot| slot.published.is_none());
        let missing = first.map(|slot| format!("missing episode {slot}"));
        let texts = [&missing, &self.cap_after_gap];
        self.gap.is_some() && texts.into_iter().flatten().any(|text| text == error)
    }
}

impl Slot {
    /// Another slot's outcome stands for this one, which has none of its own.
    fn only_cancelled(&self) -> bool {
        self.cancelled && !self.failed
    }

    /// `last`: its last attempt, if it has one.
    fn place(&self, last: Option<&Sample>) -> Place {
        match last {
            Some(sample) if sample.playing() => Place::Open,
            Some(sample) if sample.end.is_none() => Place::Pending,
            _ if self.busy => Place::Pending,
            _ => Place::Done,
        }
    }

    fn outcome(&self) -> Outcome {
        if self.failed {
            Outcome::Failed
        } else if self.cancelled {
            Outcome::Cancelled
        } else if self.halted {
            Outcome::Halted
        } else if self.published.is_some() {
            Outcome::Completed
        } else if self.attempts.is_empty() {
            Outcome::NotStarted
        } else {
            Outcome::NotWritten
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
            outcome != Outcome::NotWritten,
            "its game has no result on file",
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
pub(super) mod test_waits;
#[cfg(test)]
mod tests;
