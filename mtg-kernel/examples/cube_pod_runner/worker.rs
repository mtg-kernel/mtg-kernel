use mtg_kernel::cube_draft_v1::{game_decision_counter, GameCaps, GameEnd};
use mtg_kernel::cube_pod_runner_v1::watchdog_game_end;
use mtg_kernel::cube_seat_v1::{
    canonical_deck, AttemptOutcome, AttemptSpec, GamePilot, PilotSampleCounts, TypedUniformPilot,
    UniformPilot,
};
use mtg_kernel::cube_worker_liveness_v1::{
    check_watchdog, with_heartbeat, WorkerProgress, HEARTBEAT_INTERVAL,
};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::Fallible;

pub(super) const FLAG: &str = "--attempt-worker";
pub(super) const TYPED_FLAG: &str = "--typed-attempt-worker";
const POLL: Duration = Duration::from_millis(250);
const STACK_BYTES: usize = 64 << 20;
static NEXT_WORKER: AtomicU64 = AtomicU64::new(0);

#[derive(Serialize, Deserialize)]
struct Request {
    id: u64,
    cards: [Vec<u16>; 2],
    seats: [usize; 2],
    episode: u64,
    env_seed: u64,
    action_seed: u64,
    caps: GameCaps,
    #[serde(default)]
    sample_pilot_path: bool,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    id: u64,
    decisions: u64,
    physical_decisions: Option<u64>,
    policy_steps: Option<u64>,
    end: GameEnd,
    last_action_source: Option<u16>,
    #[serde(default)]
    first_player_seat: Option<usize>,
    #[serde(default)]
    last_acting_seat: Option<usize>,
    #[serde(default)]
    pilot_sample: Option<PilotSampleCounts>,
}

impl Reply {
    fn into_outcome(self) -> AttemptOutcome {
        AttemptOutcome {
            decisions: self.decisions,
            physical_decisions: self.physical_decisions,
            policy_steps: self.policy_steps,
            end: self.end,
            last_action_source: self.last_action_source,
            first_player_seat: self.first_player_seat,
            last_acting_seat: self.last_acting_seat,
            pilot_sample: self.pilot_sample,
        }
    }
}

/// The worker side's request lines. The supervisor owns the other end of
/// stdin: its exit must also stop a child whose game driver is stuck in an
/// engine call, so end of input exits this process. A failed thread spawn is
/// an error, not a panic.
pub(super) fn stdin_lines() -> Fallible<Receiver<io::Result<String>>> {
    let (input, requests) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("attempt-worker-stdin".to_owned())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                if input.send(line).is_err() {
                    return;
                }
            }
            std::process::exit(0);
        })
        .map_err(|error| format!("starting the worker's input thread failed: {error}"))?;
    Ok(requests)
}

/// Plays each attempt request in `requests` with `pilot`, answering with one
/// JSON reply line on `output`, and keeps the heartbeat file live.
pub(super) fn serve(
    progress_path: &Path,
    interval: Duration,
    pilot: &dyn GamePilot,
    requests: Receiver<io::Result<String>>,
    output: &mut dyn Write,
) -> Fallible<()> {
    let progress = WorkerProgress::new(0);
    with_heartbeat(progress_path, &progress, interval, || {
        for line in requests {
            let line = line.map_err(|error| error.to_string())?;
            let request: Request =
                serde_json::from_str(&line).map_err(|error| error.to_string())?;
            progress.begin(request.id);
            let decks = request.cards.each_ref().map(|cards| canonical_deck(cards));
            let spec = AttemptSpec {
                decks: [&decks[0], &decks[1]],
                seats: request.seats,
                episode: request.episode,
                env_seed: request.env_seed,
                action_seed: request.action_seed,
            };
            let outcome = if request.sample_pilot_path {
                pilot.play_sampled(&spec, &request.caps)
            } else {
                pilot.play(&spec, &request.caps)
            };
            let reply = Reply {
                id: request.id,
                decisions: outcome.decisions,
                physical_decisions: outcome.physical_decisions,
                policy_steps: outcome.policy_steps,
                end: outcome.end,
                last_action_source: outcome.last_action_source,
                first_player_seat: outcome.first_player_seat,
                last_acting_seat: outcome.last_acting_seat,
                pilot_sample: outcome.pilot_sample,
            };
            write_line(output, &reply)?;
        }
        Ok(())
    })
}

/// Writes one JSON line and flushes it.
pub(super) fn write_line(output: &mut dyn Write, value: &impl Serialize) -> Fallible<()> {
    let mut line = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    line.push(b'\n');
    output
        .write_all(&line)
        .and_then(|()| output.flush())
        .map_err(|error| error.to_string())
}

/// Runs a worker body on a thread with the engine's stack.
pub(super) fn on_worker_stack(
    body: impl FnOnce() -> Fallible<()> + Send + 'static,
) -> Fallible<()> {
    std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(body)
        .map_err(|error| error.to_string())?
        .join()
        .map_err(|_| "attempt worker panicked".to_owned())?
}

pub(super) fn run_worker(path: PathBuf, interval: Duration, typed: bool) -> Fallible<()> {
    on_worker_stack(move || {
        let pilot: &dyn GamePilot = if typed {
            &TypedUniformPilot
        } else {
            &UniformPilot
        };
        serve(
            &path,
            interval,
            pilot,
            stdin_lines()?,
            &mut io::stdout().lock(),
        )
    })
}

/// Forwards each newline-terminated line of a worker's output, without its
/// terminator. Lines are read as bytes and checked for their terminator before
/// they are decoded. Output that ends partway through a line, inside a UTF-8
/// character included, means the worker died mid-reply: that fragment is never
/// passed on, even when it parses, but as end of output. A failed read is end
/// of output too. The supervisor classifies either, and an undecodable line,
/// by whether the worker exits (`worker_failed_by`). The reader stops at its
/// first error. It runs on its own thread, which the supervisor never joins:
/// a read that a descendant's copy of the output keeps blocked is abandoned.
fn forward_frames(output: impl io::Read, send: Sender<io::Result<String>>) {
    let mut reader = BufReader::new(output);
    loop {
        let mut line = Vec::new();
        let frame = match reader.read_until(b'\n', &mut line) {
            Ok(0) => return,
            Ok(_) if line.last() != Some(&b'\n') => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the attempt worker's output ended partway through a reply",
            )),
            Ok(_) => {
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                String::from_utf8(line).map_err(|_| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the attempt worker wrote a line that is not UTF-8",
                    )
                })
            }
            Err(error) => Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("reading the attempt worker's output failed: {error}"),
            )),
        };
        let failed = frame.is_err();
        if send.send(frame).is_err() || failed {
            return;
        }
    }
}

/// Writes each queued line to a worker's input and reports each result, in
/// order. It runs on its own thread, which the supervisor never joins: a write
/// that never completes (the worker, or a descendant holding a copy of its
/// input, never reads) is abandoned at its deadline, and the thread ends when
/// the pipe does. It stops at its first error.
fn forward_lines(mut input: impl Write, lines: Receiver<Vec<u8>>, written: Sender<io::Result<()>>) {
    for line in lines {
        let result = input.write_all(&line).and_then(|()| input.flush());
        let failed = result.is_err();
        if written.send(result).is_err() || failed {
            return;
        }
    }
}

/// A supervised attempt subprocess and its line protocol. Its input and its
/// output each have a thread of their own, and the supervisor waits only on
/// their channels, always with a deadline, so no blocked pipe can hold it.
pub(super) struct AttemptWorker {
    child: Child,
    /// Lines for the writer thread (`forward_lines`), which owns the input.
    lines: Sender<Vec<u8>>,
    /// The writer thread's result for each line.
    written: Receiver<io::Result<()>>,
    /// Newline-terminated reply lines (`forward_frames`); the reader stops at
    /// the first read error or unterminated line.
    pub(super) replies: Receiver<io::Result<String>>,
    directory: PathBuf,
    next_id: u64,
    /// Set once the process is retired, so the destructor does not kill it
    /// again.
    retired: bool,
}

impl AttemptWorker {
    pub(super) fn launch(limit: Duration, mut command: Command, flag: &str) -> io::Result<Self> {
        remove_leftover_directories();
        let directory = loop {
            let index = NEXT_WORKER.fetch_add(1, Ordering::Relaxed);
            let candidate =
                std::env::temp_dir().join(format!("cube-pod-{}-{index}", std::process::id()));
            match std::fs::create_dir(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        };
        let interval = (limit / 4).clamp(Duration::from_millis(1), HEARTBEAT_INTERVAL);
        command
            .arg(flag)
            .arg(directory.join("progress"))
            .arg(interval.as_millis().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir(&directory);
                return Err(error);
            }
        };
        let input = child.stdin.take().expect("piped attempt input");
        let output = child.stdout.take().expect("piped attempt output");
        let (send, replies) = mpsc::channel();
        let (lines, queued) = mpsc::channel();
        let (done, written) = mpsc::channel();
        // A failed thread spawn is a typed launch failure, not a panic.
        let started = std::thread::Builder::new()
            .name("attempt-worker-output".to_owned())
            .spawn(move || forward_frames(output, send))
            .and_then(|_| {
                std::thread::Builder::new()
                    .name("attempt-worker-input".to_owned())
                    .spawn(move || forward_lines(input, queued, done))
            });
        if let Err(error) = started {
            let retired = retire_process(&mut child, Instant::now() + REAP_GRACE);
            let _ = std::fs::remove_dir_all(&directory);
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "starting the attempt worker's pipe threads failed: {error}; {}",
                    retired.describe()
                ),
            ));
        }
        Ok(Self {
            child,
            lines,
            written,
            replies,
            directory,
            next_id: 0,
            retired: false,
        })
    }

    /// Sends one JSON line and waits, until `deadline` at most, for the writer
    /// thread to have written it. A write still blocked then is abandoned with
    /// its thread, and the caller retires the worker.
    pub(super) fn send_by(&mut self, value: &impl Serialize, deadline: Instant) -> io::Result<()> {
        let mut line = serde_json::to_vec(value)?;
        line.push(b'\n');
        let stopped = || {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "the attempt worker's input writer has stopped",
            )
        };
        self.lines.send(line).map_err(|_| stopped())?;
        match self
            .written
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        {
            Ok(written) => written,
            Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the attempt worker did not take its input line by its deadline",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }

    /// Retires the process: an exit observed first is kept, and a live process
    /// is killed and reaped within [`REAP_GRACE`]. It never waits longer, and
    /// never after a failed kill.
    pub(super) fn retire(&mut self) -> Retired {
        self.retired = true;
        retire_process(&mut self.child, Instant::now() + REAP_GRACE)
    }

    fn play(
        &mut self,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        limit: Duration,
        sample_pilot_path: bool,
    ) -> io::Result<AttemptOutcome> {
        let id = self.next_id;
        self.next_id += 1;
        // A worker that does not take its request within one watchdog period
        // fails the attempt (`worker_failed_by`).
        self.send_by(
            &Request {
                id,
                cards: spec.decks.map(|deck| deck.card_ids()),
                seats: spec.seats,
                episode: spec.episode,
                env_seed: spec.env_seed,
                action_seed: spec.action_seed,
                caps: *caps,
                sample_pilot_path,
            },
            Instant::now() + limit,
        )?;
        let counter = game_decision_counter();
        let mut last_count = 0;
        let mut seen_at = Instant::now();
        let live = self.directory.join("progress.live");
        let accept = |line: io::Result<String>| -> io::Result<AttemptOutcome> {
            let reply: Reply = serde_json::from_str(&line?).map_err(io::Error::other)?;
            if reply.id != id {
                return Err(io::Error::other(format!(
                    "unexpected attempt worker reply id {}",
                    reply.id
                )));
            }
            counter.store(reply.decisions, Ordering::Relaxed);
            Ok(reply.into_outcome())
        };
        loop {
            // The watchdog's deadline is one period after the last progress
            // seen. Each reply wait is clamped to the time left, and none
            // starts once it has passed, so the watchdog check below decides
            // first (lead ruling, 12-06 14:37Z). A reply seen only after the
            // deadline stands only if that check finds new progress.
            let deadline = seen_at + limit;
            let left = deadline.saturating_duration_since(Instant::now());
            let mut late = None;
            if !left.is_zero() {
                match self.replies.recv_timeout(POLL.min(limit / 4).min(left)) {
                    Ok(line) if Instant::now() <= deadline => return accept(line),
                    Ok(line) => late = Some(line),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "attempt process closed its output",
                        ))
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            let count = read_progress(&live, id).unwrap_or(last_count);
            let Some(next_seen_at) =
                check_watchdog(&last_count, &count, seen_at, Instant::now(), limit)
            else {
                return Ok(AttemptOutcome {
                    decisions: last_count,
                    physical_decisions: None,
                    policy_steps: None,
                    end: watchdog_game_end(),
                    last_action_source: None,
                    first_player_seat: None,
                    last_acting_seat: None,
                    pilot_sample: None,
                });
            };
            seen_at = next_seen_at;
            last_count = count;
            counter.store(count, Ordering::Relaxed);
            if let Some(line) = late {
                return accept(line);
            }
        }
    }
}

impl Drop for AttemptWorker {
    /// No I/O (lead ruling, 12-06 14:37Z): a worker nobody retired, such as
    /// an idle one at thread exit, gets a silent best-effort kill, reaped
    /// within [`REAP_GRACE`], and its directory is left for the next launch to
    /// remove. Failures are typed only on the explicit retire paths.
    fn drop(&mut self) {
        if !self.retired {
            let _ = retire_process(&mut self.child, Instant::now() + REAP_GRACE);
        }
        leave_directory(std::mem::take(&mut self.directory));
    }
}

/// Worker directories left by destructors, which perform no I/O. The next
/// launch removes them, keeping any it cannot remove for the one after.
static LEFTOVER_DIRECTORIES: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Tests: while set, launches leave the leftover directories alone, so a test
/// can see what a destructor left.
#[cfg(test)]
static KEEP_LEFTOVERS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn leave_directory(directory: PathBuf) {
    LEFTOVER_DIRECTORIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(directory);
}

/// Removes the directories that destructors left (on the explicit launch
/// path). Removal deletes entries without reading or writing any of them, so a
/// FIFO among them cannot block it.
fn remove_leftover_directories() {
    let leftover = {
        let mut held = LEFTOVER_DIRECTORIES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        // Checked under the lock, so no sweep can take a directory left
        // while the flag is set.
        #[cfg(test)]
        if KEEP_LEFTOVERS.load(Ordering::SeqCst) {
            return;
        }
        std::mem::take(&mut *held)
    };
    for directory in leftover {
        if std::fs::remove_dir_all(&directory).is_err()
            && std::fs::symlink_metadata(&directory).is_ok()
        {
            leave_directory(directory);
        }
    }
}

/// At most this many bytes of a heartbeat file are read.
const HEARTBEAT_BYTES: u64 = 64;

/// `O_NONBLOCK` where its value is known without a libc binding; elsewhere
/// the regular-file checks in [`read_progress`] are the guard.
#[cfg(unix)]
const O_NONBLOCK: Option<i32> = if cfg!(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
)) {
    Some(0o4000)
} else if cfg!(target_os = "macos") {
    Some(0x0004)
} else {
    None
};

/// The decision count in a worker's heartbeat file for attempt `id`, if it
/// holds one. The supervisor never blocks on this file (lead ruling, 12-06
/// 14:37Z): anything but a regular file (a FIFO, a device, a directory, a
/// symlink) is refused before it is opened. The open is non-blocking where
/// the platform allows, the opened file must still be a regular file, and at
/// most [`HEARTBEAT_BYTES`] are read. A refused or unreadable file counts as
/// no progress, so the game's watchdog still bounds it.
fn read_progress(path: &Path, id: u64) -> Option<u64> {
    if !std::fs::symlink_metadata(path).ok()?.file_type().is_file() {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    if let Some(flag) = O_NONBLOCK {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(flag);
    }
    let file = options.open(path).ok()?;
    if !file.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut sample = String::new();
    file.take(HEARTBEAT_BYTES)
        .read_to_string(&mut sample)
        .ok()?;
    let (attempt, count) = sample.split_once(' ')?;
    (attempt.parse::<u64>().ok()? == id).then(|| count.parse::<u64>().ok())?
}

/// Plays one attempt on the calling thread's worker in `slot`, launching one
/// first; a failed launch is an I/O failure. See [`play_on_worker`].
pub(super) fn play_in_slot(
    slot: &mut Option<AttemptWorker>,
    launch: impl FnOnce() -> io::Result<AttemptWorker>,
    spec: &AttemptSpec<'_>,
    caps: &GameCaps,
    limit: Duration,
    sample_pilot_path: bool,
) -> AttemptOutcome {
    if slot.is_none() {
        match launch() {
            Ok(worker) => *slot = Some(worker),
            Err(error) => {
                return worker_failure(
                    mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
                    error.to_string(),
                )
            }
        }
    }
    play_on_worker(slot, spec, caps, limit, sample_pilot_path)
}

/// Plays one attempt on the started worker in `slot`. A watchdog end or any
/// worker failure retires the worker. A failure is typed by
/// [`worker_failed_by`], which waits at most `EXIT_GRACE` (or the watchdog
/// period, if shorter) for the worker to exit, plus [`REAP_GRACE`] for a kill.
/// A watchdog end stands only when its worker is killed and reaped: an exit
/// observed first is a process death, and a failed retirement is worker I/O.
pub(super) fn play_on_worker(
    slot: &mut Option<AttemptWorker>,
    spec: &AttemptSpec<'_>,
    caps: &GameCaps,
    limit: Duration,
    sample_pilot_path: bool,
) -> AttemptOutcome {
    let result =
        slot.as_mut()
            .expect("started attempt worker")
            .play(spec, caps, limit, sample_pilot_path);
    match result {
        Ok(outcome) if mtg_kernel::cube_pod_runner_v1::is_watchdog_end(&outcome.end) => {
            let mut worker = slot.take().expect("started attempt worker");
            let pid = worker.child.id();
            match worker.retire() {
                Retired::Killed => outcome,
                Retired::Exited(status) => {
                    process_death(pid, status, "it exited while its game was stalled")
                }
                retired => worker_failure(
                    mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
                    format!("pid {pid}: its game stalled; {}", retired.describe()),
                ),
            }
        }
        Ok(outcome) => outcome,
        Err(error) => worker_failed_by(
            slot.take().expect("started attempt worker"),
            error,
            Instant::now() + limit.min(EXIT_GRACE),
        ),
    }
}

/// How long a worker whose output has ended may take to exit in a game.
const EXIT_GRACE: Duration = Duration::from_secs(30);
/// How long a killed worker may take to exit before it is abandoned.
pub(super) const REAP_GRACE: Duration = Duration::from_secs(2);
const EXIT_POLL: Duration = Duration::from_millis(20);

/// The typed failure of a worker whose protocol failed with `error`. It takes
/// at most `deadline` (a wait for an exit) plus [`REAP_GRACE`] (a kill):
/// - an exit observed before any kill is a process death, with its status;
/// - after end of output (a reply cut off mid-line or mid-character, or a
///   failed read), a broken pipe or an undecodable line, the worker has until
///   `deadline` to exit, since the end can arrive just before the exit can be
///   observed;
/// - any other worker, and one still alive at `deadline`, is killed and reaped
///   within `REAP_GRACE`, an I/O failure that names a kill or reap that failed.
///   A failed kill is never followed by a wait.
pub(super) fn worker_failed_by(
    mut worker: AttemptWorker,
    error: io::Error,
    deadline: Instant,
) -> AttemptOutcome {
    let pid = worker.child.id();
    let ended = matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::InvalidData
    );
    if ended {
        if let Ok(Some(status)) = wait_until(&mut worker.child, deadline) {
            worker.retired = true;
            return process_death(pid, status, &error);
        }
    }
    match worker.retire() {
        Retired::Exited(status) => process_death(pid, status, &error),
        retired => {
            let late = if ended {
                "it did not exit by its deadline; "
            } else {
                ""
            };
            worker_failure(
                mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
                format!("pid {pid}: {error}; {late}{}", retired.describe()),
            )
        }
    }
}

fn process_death(pid: u32, status: ExitStatus, cause: impl std::fmt::Display) -> AttemptOutcome {
    worker_failure(
        mtg_kernel::cube_pod_runner_v1::ATTEMPT_PROCESS_DEATH,
        format!("pid {pid}, {status}, {cause}"),
    )
}

/// The process calls retirement makes. Tests stand in a process whose kill
/// fails or that never exits, which no real child can be made to be.
trait WorkerProcess {
    fn kill(&mut self) -> io::Result<()>;
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>>;
}

impl WorkerProcess for Child {
    fn kill(&mut self) -> io::Result<()> {
        Child::kill(self)
    }

    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        Child::try_wait(self)
    }
}

/// How retiring a worker process ended.
#[derive(Debug)]
pub(super) enum Retired {
    /// It had already exited: its status was observed before any kill.
    Exited(ExitStatus),
    /// It was killed, and it exited.
    Killed,
    /// The kill failed; it was not waited for.
    KillFailed(io::Error),
    /// It was killed but had not exited by the reap deadline; it was not
    /// waited for any longer.
    Unreaped,
    /// Reading its status after the kill failed.
    WaitFailed(io::Error),
}

impl Retired {
    pub(super) fn describe(&self) -> String {
        match self {
            Retired::Exited(status) => format!("it had exited ({status})"),
            Retired::Killed => "it was killed".to_owned(),
            Retired::KillFailed(error) => format!("killing it failed: {error}"),
            Retired::Unreaped => format!(
                "it was killed but had not exited {} ms later",
                REAP_GRACE.as_millis()
            ),
            Retired::WaitFailed(error) => {
                format!("it was killed, but reading its status failed: {error}")
            }
        }
    }
}

/// One look for an exit, then a kill and a wait until `deadline` at most. A
/// failed kill returns at once.
fn retire_process(process: &mut impl WorkerProcess, deadline: Instant) -> Retired {
    if let Ok(Some(status)) = process.try_wait() {
        return Retired::Exited(status);
    }
    if let Err(error) = process.kill() {
        return Retired::KillFailed(error);
    }
    match wait_until(process, deadline) {
        Ok(Some(_)) => Retired::Killed,
        Ok(None) => Retired::Unreaped,
        Err(error) => Retired::WaitFailed(error),
    }
}

/// Polls `process` until it exits or `deadline` passes. Each sleep is clamped
/// to the time left, so the last look is at the deadline, never a poll
/// interval past it.
fn wait_until(
    process: &mut impl WorkerProcess,
    deadline: Instant,
) -> io::Result<Option<ExitStatus>> {
    loop {
        if let Some(status) = process.try_wait()? {
            return Ok(Some(status));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(EXIT_POLL.min(left));
    }
}

/// Tests: the scheduling allowance on top of a supervision bound (a deadline
/// plus [`REAP_GRACE`]) when a test asserts that bound, launch included.
#[cfg(test)]
pub(super) const BOUND_SLACK: Duration = Duration::from_secs(2);

/// Tests: whether process `pid` still exists.
#[cfg(test)]
pub(super) fn process_alive(pid: u32) -> bool {
    if cfg!(windows) {
        let listing = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH"])
            .output()
            .expect("tasklist runs");
        String::from_utf8_lossy(&listing.stdout)
            .split_whitespace()
            .any(|token| token == pid.to_string())
    } else {
        Command::new("kill")
            .args(["-0", &pid.to_string()])
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }
}

/// Tests: the worker pid a supervision failure message names (`pid <n>`).
#[cfg(test)]
pub(super) fn failure_pid(message: &str) -> u32 {
    message
        .split_once("pid ")
        .and_then(|(_, rest)| {
            rest.split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .unwrap_or_else(|| panic!("no pid in {message:?}"))
}

/// Tests: the exit code a process-death message reports, even inside a longer
/// error. The death reads "pid {pid}, {status}, {cause}", and the status field
/// reads "exit code: N" on Windows and "exit status: N" on Unix, so a code is
/// never confused with digits of the pid.
#[cfg(test)]
pub(super) fn failure_exit_code(message: &str) -> Option<i64> {
    let (_, death) = message.split_once("pid ")?;
    let status = death.split(", ").nth(1)?;
    let code = status
        .strip_prefix("exit code: ")
        .or_else(|| status.strip_prefix("exit status: "))?;
    code.parse().ok()
}

thread_local! {
    static WORKER: RefCell<Option<(bool, AttemptWorker)>> = const { RefCell::new(None) };
}

pub(super) struct SupervisedUniformPilot {
    limit: Duration,
    typed: bool,
    #[cfg(test)]
    pub(super) worker_command: Option<fn() -> Command>,
}

impl SupervisedUniformPilot {
    pub(super) fn new(limit: Duration, typed: bool) -> Self {
        Self {
            limit,
            typed,
            #[cfg(test)]
            worker_command: None,
        }
    }

    fn launch(&self) -> io::Result<AttemptWorker> {
        let flag = if self.typed { TYPED_FLAG } else { FLAG };
        #[cfg(test)]
        if let Some(command) = self.worker_command {
            return AttemptWorker::launch(self.limit, command(), flag);
        }
        AttemptWorker::launch(self.limit, Command::new(std::env::current_exe()?), flag)
    }

    fn play_inner(
        &self,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sample_pilot_path: bool,
    ) -> AttemptOutcome {
        WORKER.with_borrow_mut(|held| {
            let mut slot = held
                .take()
                .filter(|(typed, _)| *typed == self.typed)
                .map(|(_, worker)| worker);
            let outcome = play_in_slot(
                &mut slot,
                || self.launch(),
                spec,
                caps,
                self.limit,
                sample_pilot_path,
            );
            *held = slot.map(|worker| (self.typed, worker));
            outcome
        })
    }
}

impl GamePilot for SupervisedUniformPilot {
    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.play_inner(spec, caps, false)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.play_inner(spec, caps, true)
    }
}

pub(super) fn worker_failure(code: &str, message: String) -> AttemptOutcome {
    AttemptOutcome {
        decisions: 0,
        physical_decisions: None,
        policy_steps: None,
        end: GameEnd::SessionError {
            code: code.to_owned(),
            message,
        },
        last_action_source: None,
        first_player_seat: None,
        last_acting_seat: None,
        pilot_sample: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mtg_kernel::cube_pod_runner_v1::{
        is_watchdog_end, run_read_plan, BuilderRef, DeckSource, GameRole, PilotInfo, PodCaps,
        PodSeeds, PodUse, ReadDeckSpec, ReadGameSpec, ReadPlan,
    };

    fn scripted_worker() -> Command {
        // Startup is outside the subprocess's game watchdog. The first game
        // replies before a heartbeat, the second advances, and the third stalls.
        std::thread::sleep(Duration::from_millis(1_150));
        let mut command = Command::new(if cfg!(windows) { "python" } else { "python3" });
        command.args([
            "-u",
            "-c",
            r#"
import json, os, pathlib, sys, time
heartbeat = pathlib.Path(sys.argv[2]).with_suffix(".live")
temporary = heartbeat.with_suffix(".tmp")
for line in sys.stdin:
    request = json.loads(line)
    attempt = request["id"]
    episode = request["episode"]
    decisions = 1
    if episode == 1:
        for decisions in range(1, 9):
            temporary.write_text(f"{attempt} {decisions}", encoding="ascii")
            os.replace(temporary, heartbeat)
            time.sleep(0.18)
    elif episode == 2:
        time.sleep(10)
    print(json.dumps({"id": attempt, "decisions": decisions, "physical_decisions": None,
                      "policy_steps": None, "end": {"kind": "natural", "winner_seat": 0,
                      "reason": "fixture"}, "last_action_source": None}))
"#,
        ]);
        command
    }

    #[test]
    fn supervised_pilot_keeps_completed_and_advancing_games_and_kills_a_stall() {
        let decks = (0..2)
            .map(|chair| ReadDeckSpec {
                source: DeckSource::Build,
                chair: Some(chair),
                build: Some(0),
                builder: BuilderRef::uniform(),
                build_seed: Some(0),
                cards: vec![0; 40],
                build_rows: None,
                dealt: None,
            })
            .collect();
        let games = (0..3)
            .map(|index| ReadGameSpec {
                group: index,
                role: GameRole::Cross,
                pairing: None,
                decks: [0, 1],
                chairs: [Some(0), Some(1)],
                seats: [0, 1],
                game_seed: u64::from(index),
                episode: u64::from(index),
            })
            .collect();
        let plan = ReadPlan {
            pod_use: PodUse::Test,
            namespace: "test".to_owned(),
            run: "supervised-pilot".to_owned(),
            pod_index: 0,
            seeds: PodSeeds::for_read(1, 2, None, "test", "test"),
            pins: Default::default(),
            pilot: PilotInfo::uniform(),
            caps: PodCaps {
                watchdog_seconds: 1,
                ..PodCaps::read_a2()
            },
            chairs: Vec::new(),
            decks,
            games,
            paired_builds: Vec::new(),
        };
        let record = run_read_plan(
            &plan,
            &SupervisedUniformPilot {
                typed: false,
                limit: Duration::from_secs(1),
                worker_command: Some(scripted_worker),
            },
            1,
        )
        .unwrap();

        assert_eq!(record.games[0].scores, Some([1, -1]));
        assert_eq!(record.games[0].attempts[0].decisions, 1);
        assert_eq!(record.games[1].scores, Some([1, -1]));
        assert_eq!(record.games[1].attempts[0].decisions, 8);
        assert!(is_watchdog_end(&record.games[2].attempts[0].end));
        assert_eq!(record.games[2].scores, None);
        assert_eq!(record.halts.len(), 1);
        assert_eq!(record.halts[0].game, 2);
    }

    fn python() -> Command {
        Command::new(if cfg!(windows) { "python" } else { "python3" })
    }

    /// A worker that writes `payload` with no line terminator, closes its
    /// output, and exits 43 a second later, so its exit status is not yet
    /// available when the supervisor reads the end of its output.
    fn dies_mid_reply(payload: &[u8]) -> Command {
        let hex: String = payload.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut command = python();
        command.args([
            "-u",
            "-c",
            "import os, sys, time\nsys.stdin.readline()\nos.write(1, bytes.fromhex(sys.argv[1]))\nos.close(1)\ntime.sleep(1)\nos._exit(43)\n",
            &hex,
        ]);
        command
    }

    const REPLY: &[u8] = br#"{"id": 0, "decisions": 4, "physical_decisions": null, "policy_steps": null, "end": {"kind": "natural", "winner_seat": 0, "reason": "fixture"}, "last_action_source": null}"#;

    fn cut_off_reply() -> Command {
        dies_mid_reply(&REPLY[..30])
    }

    fn unterminated_reply() -> Command {
        dies_mid_reply(REPLY)
    }

    /// The output ends inside a two-byte UTF-8 character.
    fn cut_mid_character() -> Command {
        let mut payload = REPLY[..REPLY.len() - 25].to_vec();
        payload.extend_from_slice("caf\u{e9}".as_bytes());
        payload.pop();
        dies_mid_reply(&payload)
    }

    /// Astra on PR3 (class A): a worker that dies during a reply is a process
    /// death, never an I/O failure or a reply, even while its exit status is
    /// still pending. A cut-off reply, a complete reply that lacks its line
    /// terminator and a reply cut inside a UTF-8 character are all unterminated
    /// frames.
    #[test]
    fn a_worker_that_dies_mid_reply_is_a_process_death() {
        let deck = canonical_deck(&[0; 40]);
        let spec = AttemptSpec {
            decks: [&deck, &deck],
            seats: [0, 1],
            episode: 0,
            env_seed: 1,
            action_seed: 2,
        };
        for script in [
            cut_off_reply as fn() -> Command,
            unterminated_reply,
            cut_mid_character,
        ] {
            let pilot = SupervisedUniformPilot {
                typed: false,
                limit: Duration::from_secs(30),
                worker_command: Some(script),
            };
            let outcome = pilot.play(&spec, &GameCaps::default());
            let GameEnd::SessionError { code, message } = &outcome.end else {
                panic!("a worker dying mid-reply was accepted: {outcome:?}");
            };
            assert_eq!(
                code,
                mtg_kernel::cube_pod_runner_v1::ATTEMPT_PROCESS_DEATH,
                "{message}"
            );
            assert_eq!(failure_exit_code(message), Some(43), "{message}");
            assert_eq!(outcome.decisions, 0);
        }
    }

    /// A worker that reads its request, closes its output and stays alive.
    fn closes_output_and_lives() -> Command {
        let mut command = python();
        command.args([
            "-u",
            "-c",
            "import os, sys, time\nsys.stdin.readline()\nos.close(1)\ntime.sleep(600)\n",
        ]);
        command
    }

    /// Astra on PR3 (class A): a worker that ends its output but never exits
    /// cannot hold the pod. It is killed and reaped within its bound (the 2 s
    /// watchdog period, then `REAP_GRACE`) and is an I/O failure; the
    /// supervisor used to wait for its exit without limit. The test asserts
    /// the bound itself; its 60 s guard only keeps a regression from hanging
    /// the suite.
    #[test]
    fn a_worker_that_closes_its_output_and_lives_is_killed_in_time() {
        let limit = Duration::from_secs(2);
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let pilot = SupervisedUniformPilot {
                typed: false,
                limit,
                worker_command: Some(closes_output_and_lives),
            };
            let deck = canonical_deck(&[0; 40]);
            let spec = AttemptSpec {
                decks: [&deck, &deck],
                seats: [0, 1],
                episode: 0,
                env_seed: 1,
                action_seed: 2,
            };
            let started = Instant::now();
            let outcome = pilot.play(&spec, &GameCaps::default());
            let _ = done.send((outcome, started.elapsed()));
        });
        let (outcome, elapsed) = outcome
            .recv_timeout(Duration::from_secs(60))
            .expect("the supervisor waited on a live worker without bound");
        let GameEnd::SessionError { code, message } = &outcome.end else {
            panic!("{outcome:?}");
        };
        assert_eq!(
            code,
            mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
            "{message}"
        );
        assert!(message.contains("killed"), "{message}");
        assert!(
            elapsed <= limit + REAP_GRACE + BOUND_SLACK,
            "{elapsed:?}: {message}"
        );
        assert!(!process_alive(failure_pid(message)), "{message}");
    }

    /// A stand-in process for retirement: its kill can fail, and it can
    /// never exit.
    #[derive(Default)]
    struct FakeProcess {
        /// The exit code it reports from its first look on, if any.
        exited: Option<u32>,
        kill_fails: bool,
        looks: u32,
        kills: u32,
    }

    impl WorkerProcess for FakeProcess {
        fn kill(&mut self) -> io::Result<()> {
            self.kills += 1;
            if self.kill_fails {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "fixture: access is denied",
                ));
            }
            Ok(())
        }

        fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
            self.looks += 1;
            Ok(self.exited.map(exit_status))
        }
    }

    #[cfg(windows)]
    fn exit_status(code: u32) -> ExitStatus {
        std::os::windows::process::ExitStatusExt::from_raw(code)
    }

    #[cfg(unix)]
    fn exit_status(code: u32) -> ExitStatus {
        std::os::unix::process::ExitStatusExt::from_raw(i32::try_from(code).unwrap() << 8)
    }

    /// The lead's ruling of 12-06 14:16Z (Astra on 08b8d1567, class A). A
    /// failed kill is typed and never followed by a wait, where the supervisor
    /// used to discard kill errors before an unbounded wait. A killed process
    /// that does not exit is abandoned at its reap deadline. An exit observed
    /// first is kept, and that process is not killed.
    #[test]
    fn retirement_is_typed_and_bounded() {
        let started = Instant::now();
        let mut unkillable = FakeProcess {
            kill_fails: true,
            ..FakeProcess::default()
        };
        let retired = retire_process(&mut unkillable, Instant::now() + Duration::from_secs(600));
        assert!(matches!(retired, Retired::KillFailed(_)), "{retired:?}");
        assert!(retired.describe().contains("access is denied"));
        assert_eq!(
            (unkillable.looks, unkillable.kills),
            (1, 1),
            "no look after a failed kill"
        );
        assert!(started.elapsed() < Duration::from_secs(5));

        let mut undying = FakeProcess::default();
        let deadline = Instant::now() + Duration::from_millis(300);
        let retired = retire_process(&mut undying, deadline);
        assert!(matches!(retired, Retired::Unreaped), "{retired:?}");
        assert_eq!(undying.kills, 1);
        assert!(Instant::now() < deadline + Duration::from_secs(1));

        let mut exited = FakeProcess {
            exited: Some(47),
            ..FakeProcess::default()
        };
        let retired = retire_process(&mut exited, Instant::now() + Duration::from_secs(600));
        assert!(
            matches!(&retired, Retired::Exited(status) if status.code() == Some(47)),
            "{retired:?}"
        );
        assert_eq!(exited.kills, 0, "an observed exit is never killed");
    }

    fn spec_for(deck: &mtg_kernel::cube_draft_v1::Deck) -> AttemptSpec<'_> {
        AttemptSpec {
            decks: [deck, deck],
            seats: [0, 1],
            episode: 0,
            env_seed: 1,
            action_seed: 2,
        }
    }

    /// A worker that takes its request and answers it, with no progress,
    /// 1.2 s later.
    fn late_reply() -> Command {
        let mut command = python();
        command.args([
            "-u",
            "-c",
            "import json, sys, time\nrequest = json.loads(sys.stdin.readline())\ntime.sleep(1.2)\nprint(json.dumps({'id': request['id'], 'decisions': 4, 'physical_decisions': None, 'policy_steps': None, 'end': {'kind': 'natural', 'winner_seat': 0, 'reason': 'fixture'}, 'last_action_source': None}), flush=True)\ntime.sleep(600)\n",
        ]);
        command
    }

    /// Astra on faad1a75d (class B) and the lead's ruling of 12-06 14:37Z: a
    /// reply that comes after the watchdog's deadline, with no progress since
    /// the last check, is not accepted. Here the watchdog period is 1.1 s with
    /// a 250 ms poll. faad1a75d's last wait before its check then ran from
    /// about 1.0 s to 1.25 s, so it accepted this reply at 1.2 s as a natural
    /// end. Now the wait stops at 1.1 s and the watchdog ends the game.
    #[test]
    fn a_reply_after_the_watchdog_deadline_is_not_accepted() {
        let pilot = SupervisedUniformPilot {
            typed: false,
            limit: Duration::from_millis(1_100),
            worker_command: Some(late_reply),
        };
        let deck = canonical_deck(&[0; 40]);
        let outcome = pilot.play(&spec_for(&deck), &GameCaps::default());
        assert!(is_watchdog_end(&outcome.end), "{outcome:?}");
        assert_eq!(outcome.decisions, 0);
    }

    /// The lead's ruling of 12-06 14:37Z: the supervisor reads a heartbeat
    /// only from a regular file, and only the count of its own attempt.
    #[test]
    fn the_heartbeat_read_takes_only_a_regular_file() {
        let directory =
            std::env::temp_dir().join(format!("cube-heartbeat-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).unwrap();
        let live = directory.join("progress.live");
        std::fs::write(&live, "3 7").unwrap();
        assert_eq!(read_progress(&live, 3), Some(7));
        assert_eq!(read_progress(&live, 4), None, "another attempt's count");
        std::fs::remove_file(&live).unwrap();
        assert_eq!(read_progress(&live, 3), None, "no file");
        std::fs::create_dir(&live).unwrap();
        assert_eq!(read_progress(&live, 3), None, "a directory is refused");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// A worker that takes its request, puts a FIFO where its heartbeat file
    /// goes, and never answers.
    #[cfg(unix)]
    fn fifo_heartbeat() -> Command {
        let mut command = python();
        command.args([
            "-u",
            "-c",
            "import os, pathlib, sys, time\nsys.stdin.readline()\nos.mkfifo(pathlib.Path(sys.argv[2]).with_suffix('.live'))\ntime.sleep(600)\n",
        ]);
        command
    }

    /// Astra on faad1a75d (class A) and the lead's ruling of 12-06 14:37Z:
    /// the supervisor never blocks on the worker's heartbeat file. A FIFO in
    /// its place is refused before it is opened, so the game's watchdog still
    /// ends the game within its bound. faad1a75d opened the FIFO, which
    /// blocks until a writer appears, so it never reached the watchdog. Unix
    /// only: Windows has no FIFOs in a directory.
    #[cfg(unix)]
    #[test]
    fn a_fifo_heartbeat_cannot_hold_the_supervisor() {
        let limit = Duration::from_secs(1);
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let pilot = SupervisedUniformPilot {
                typed: false,
                limit,
                worker_command: Some(fifo_heartbeat),
            };
            let deck = canonical_deck(&[0; 40]);
            let started = Instant::now();
            let outcome = pilot.play(&spec_for(&deck), &GameCaps::default());
            let _ = done.send((outcome, started.elapsed()));
        });
        let (outcome, elapsed) = outcome
            .recv_timeout(Duration::from_secs(60))
            .expect("the supervisor blocked on the heartbeat file");
        assert!(is_watchdog_end(&outcome.end), "{outcome:?}");
        assert!(elapsed <= limit + REAP_GRACE + BOUND_SLACK, "{elapsed:?}");
    }

    /// A worker that only sleeps.
    fn sleeper() -> Command {
        let mut command = python();
        command.args(["-c", "import time\ntime.sleep(600)\n"]);
        command
    }

    /// Resets [`KEEP_LEFTOVERS`] even when a test fails.
    struct KeepLeftovers;

    impl Drop for KeepLeftovers {
        fn drop(&mut self) {
            KEEP_LEFTOVERS.store(false, Ordering::SeqCst);
        }
    }

    /// The lead's ruling of 12-06 14:37Z (Astra on faad1a75d, class B): a
    /// destructor performs no I/O. A worker nobody retired gets a silent
    /// kill, and its directory is left for the next launch to remove.
    /// faad1a75d's destructor wrote failed retirements to stderr and removed
    /// the directory itself.
    #[test]
    fn dropping_an_unretired_worker_only_kills_it() {
        let worker = AttemptWorker::launch(Duration::from_secs(30), sleeper(), FLAG).unwrap();
        let (pid, directory) = (worker.child.id(), worker.directory.clone());
        let survived = {
            let _keep = KeepLeftovers;
            KEEP_LEFTOVERS.store(true, Ordering::SeqCst);
            drop(worker);
            directory.exists()
        };
        assert!(!process_alive(pid), "the destructor kills the worker");
        assert!(survived, "the destructor removed the directory itself");
        remove_leftover_directories();
        assert!(!directory.exists(), "the launch path removes it");
    }
}
