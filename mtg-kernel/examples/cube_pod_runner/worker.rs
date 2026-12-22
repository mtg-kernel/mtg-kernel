use mtg_kernel::cube_draft_v1::{game_decision_counter, GameCaps, GameEnd};
use mtg_kernel::cube_pod_runner_v1::watchdog_game_end;
use mtg_kernel::cube_seat_v1::{
    canonical_deck, AttemptOutcome, AttemptSpec, ByNamePilot, ByNameReset, GamePilot, HandRule,
    PilotSampleCounts, TypedUniformPilot, UniformPilot,
};
use mtg_kernel::cube_worker_liveness_v1::{
    check_watchdog, with_heartbeat, WorkerProgress, HEARTBEAT_INTERVAL,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::Fallible;

const FLAG: &str = "--attempt-worker";
const TYPED_FLAG: &str = "--typed-attempt-worker";
const BY_NAME_FLAG: &str = "--by-name-attempt-worker";
const TYPED_BY_NAME_FLAG: &str = "--typed-by-name-attempt-worker";
const POLL: Duration = Duration::from_millis(250);
const STACK_BYTES: usize = 64 << 20;
static NEXT_WORKER: AtomicU64 = AtomicU64::new(0);

/// What a by-name reset of a uniform worker can select.
const UNIFORM_RESETS: &[ByNameReset] = &[
    ByNameReset::ConfirmedByNameV2,
    ByNameReset::OpeningWorkBound,
    ByNameReset::Unconfirmed,
];

/// The flag of the uniform worker with this transport and hand rule.
fn uniform_flag(typed: bool, rule: HandRule) -> &'static str {
    match (typed, rule) {
        (false, HandRule::Legacy) => FLAG,
        (true, HandRule::Legacy) => TYPED_FLAG,
        (false, HandRule::ByNameV2) => BY_NAME_FLAG,
        (true, HandRule::ByNameV2) => TYPED_BY_NAME_FLAG,
    }
}

/// The transport and hand rule that `flag` fixes for a uniform worker, if it
/// is one's flag.
pub(super) fn uniform_worker(flag: &str) -> Option<(bool, HandRule)> {
    [HandRule::Legacy, HandRule::ByNameV2]
        .into_iter()
        .flat_map(|rule| [(false, rule), (true, rule)])
        .find(|&(typed, rule)| uniform_flag(typed, rule) == flag)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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

impl Request {
    /// Plays this attempt with `play`, whose last argument says whether to
    /// sample the pilot path.
    fn play<T>(&self, play: impl FnOnce(&AttemptSpec<'_>, &GameCaps, bool) -> T) -> T {
        let decks = self.cards.each_ref().map(|cards| canonical_deck(cards));
        let spec = AttemptSpec {
            decks: [&decks[0], &decks[1]],
            seats: self.seats,
            episode: self.episode,
            env_seed: self.env_seed,
            action_seed: self.action_seed,
        };
        play(&spec, &self.caps, self.sample_pilot_path)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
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
    fn new(id: u64, outcome: AttemptOutcome) -> Self {
        Self {
            id,
            decisions: outcome.decisions,
            physical_decisions: outcome.physical_decisions,
            policy_steps: outcome.policy_steps,
            end: outcome.end,
            last_action_source: outcome.last_action_source,
            first_player_seat: outcome.first_player_seat,
            last_acting_seat: outcome.last_acting_seat,
            pilot_sample: outcome.pilot_sample,
        }
    }

    /// The outcome of attempt `id`, if this reply is to that attempt.
    fn into_outcome(self, id: u64) -> Fallible<AttemptOutcome> {
        if self.id != id {
            return Err(format!("unexpected attempt worker reply id {}", self.id));
        }
        Ok(AttemptOutcome {
            decisions: self.decisions,
            physical_decisions: self.physical_decisions,
            policy_steps: self.policy_steps,
            end: self.end,
            last_action_source: self.last_action_source,
            first_player_seat: self.first_player_seat,
            last_acting_seat: self.last_acting_seat,
            pilot_sample: self.pilot_sample,
        })
    }
}

/// A line of the by-name protocol: a legacy request or reply, unchanged, in an
/// envelope that states the rule. The rule cannot be a field of theirs: a
/// reader that does not know a field may ignore it and play the legacy rule.
#[derive(Serialize, Deserialize)]
struct ByNameLine<T> {
    #[serde(flatten)]
    envelope: Value,
    attempt: T,
}

impl<T: Serialize + DeserializeOwned> ByNameLine<T> {
    /// Reads a line, refusing one that this side would write differently, such
    /// as one that repeats a field.
    fn read(line: &str) -> Fallible<Self> {
        let read: Self = serde_json::from_str(line).map_err(|error| error.to_string())?;
        if serde_json::to_string(&read).map_err(|error| error.to_string())? != line {
            return Err("it is not in the form that this side writes".to_owned());
        }
        Ok(read)
    }
}

/// All that a by-name line states beside its attempt. `binding` is the `launch`
/// of a request or the `reset` of a reply.
fn envelope(binding: &str, value: Value) -> Value {
    json!({
        "schema": "cube-attempt/v2",
        "cube_hand_profile": "cube-hand/v2",
        "hand_knowledge_by_name_v2": true,
        binding: value,
    })
}

/// The envelope of the reply to attempt `id` of `launch`, whose own reset
/// selected `status`.
fn reset_envelope(launch: &str, id: u64, status: ByNameReset) -> Value {
    let mut reset = json!({"launch": launch, "id": id, "status": status});
    if status != ByNameReset::Unconfirmed {
        reset["hand_knowledge_by_name_v2"] = (status == ByNameReset::ConfirmedByNameV2).into();
        reset["hand_departures_by_name_v1"] = false.into();
    }
    envelope("reset", reset)
}

/// A launch's name: the directory of its progress file, which no other launch
/// of this process shares. Each side reads it from its own path, never from a
/// message.
fn launch_name(progress: &Path) -> Fallible<&str> {
    let name = progress.parent().and_then(Path::file_name);
    name.and_then(OsStr::to_str)
        .ok_or_else(|| format!("{} is in no launch directory", progress.display()))
}

/// Accepts a by-name reply only with the evidence of this very attempt, of a
/// reset that its kind of worker can report (`resets`). An error names the
/// check that failed; until all have passed, the caller has no outcome to
/// count.
fn accept_by_name(
    line: &str,
    launch: &str,
    id: u64,
    seats: [usize; 2],
    resets: &[ByNameReset],
) -> Fallible<AttemptOutcome> {
    use mtg_kernel::cube_pod_runner_v1::{
        is_watchdog_end, ATTEMPT_PROCESS_DEATH, ATTEMPT_WORKER_IO,
    };
    let ByNameLine { envelope, attempt } = ByNameLine::<Reply>::read(line)?;
    let status = resets
        .iter()
        .find(|status| envelope == reset_envelope(launch, id, **status))
        .ok_or_else(|| format!("{envelope} is no reset evidence of attempt {id} of {launch}"))?;
    let supervisors_own = match &attempt.end {
        GameEnd::SessionError { code, .. } => {
            matches!(code.as_str(), ATTEMPT_PROCESS_DEATH | ATTEMPT_WORKER_IO)
        }
        end => is_watchdog_end(end),
    };
    if supervisors_own {
        return Err(format!(
            "it claims an end that only its supervisor reports: {:?}",
            attempt.end
        ));
    }
    let outcome = attempt.into_outcome(id)?;
    status.check(&outcome, seats)?;
    Ok(outcome)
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
            let outcome = request.play(|spec, caps, sampled| {
                if sampled {
                    pilot.play_sampled(spec, caps)
                } else {
                    pilot.play(spec, caps)
                }
            });
            write_line(output, &Reply::new(request.id, outcome))?;
        }
        Ok(())
    })
}

/// [`serve`] under the by-name rule. A line of the legacy protocol, a request
/// for another launch, or an attempt whose reset contradicts by-name play ends
/// the worker without a reply.
pub(super) fn serve_by_name(
    progress_path: &Path,
    interval: Duration,
    pilot: &dyn ByNamePilot,
    requests: Receiver<io::Result<String>>,
    output: &mut dyn Write,
) -> Fallible<()> {
    let launch = launch_name(progress_path)?;
    let progress = WorkerProgress::new(0);
    with_heartbeat(progress_path, &progress, interval, || {
        for line in requests {
            let line = line.map_err(|error| error.to_string())?;
            let request = ByNameLine::<Request>::read(&line)?;
            if request.envelope != envelope("launch", launch.into()) {
                return Err(format!("{} is no request to {launch}", request.envelope));
            }
            let id = request.attempt.id;
            progress.begin(id);
            let (outcome, status) = request
                .attempt
                .play(|spec, caps, sampled| pilot.play_by_name(spec, caps, sampled))?;
            let reply = ByNameLine {
                envelope: reset_envelope(launch, id, status),
                attempt: Reply::new(id, outcome),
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

/// Runs the uniform worker that `flag` names ([`uniform_worker`]).
pub(super) fn run_worker(path: PathBuf, interval: Duration, flag: &str) -> Fallible<()> {
    let (typed, rule) = uniform_worker(flag).ok_or("the flag names no uniform worker")?;
    on_worker_stack(move || {
        let requests = stdin_lines()?;
        let output = &mut io::stdout().lock();
        match (typed, rule) {
            (false, HandRule::Legacy) => serve(&path, interval, &UniformPilot, requests, output),
            (true, HandRule::Legacy) => {
                serve(&path, interval, &TypedUniformPilot, requests, output)
            }
            (false, HandRule::ByNameV2) => {
                serve_by_name(&path, interval, &UniformPilot, requests, output)
            }
            (true, HandRule::ByNameV2) => {
                serve_by_name(&path, interval, &TypedUniformPilot, requests, output)
            }
        }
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
    /// The worker's process; the destructor hands it to the sweeper.
    child: Option<Child>,
    /// Lines for the writer thread (`forward_lines`), which owns the input.
    lines: Sender<Vec<u8>>,
    /// The writer thread's result for each line.
    written: Receiver<io::Result<()>>,
    /// Newline-terminated reply lines (`forward_frames`); the reader stops at
    /// the first read error or unterminated line.
    pub(super) replies: Receiver<io::Result<String>>,
    directory: PathBuf,
    next_id: u64,
    /// The hand rule of every attempt, fixed by the flag it was launched with.
    rule: HandRule,
    /// The resets that this kind of worker can report by name.
    resets: &'static [ByNameReset],
    /// Set once the process is retired, so the destructor does not kill it
    /// again.
    retired: bool,
    /// Where the destructor sends the process to reap and the directory to
    /// remove: the detached sweeper's queue (`run_sweeper`).
    sweep: Sender<Leftover>,
}

impl AttemptWorker {
    /// Starts `command` as the worker that `flag` names. `rule` and `resets`
    /// are what that flag's worker plays and can report.
    pub(super) fn launch(
        limit: Duration,
        mut command: Command,
        flag: &str,
        rule: HandRule,
        resets: &'static [ByNameReset],
    ) -> io::Result<Self> {
        // No worker starts without a running sweeper, and its root is created
        // only after the sweeper has started (Astra on 3b759696a).
        let sweep = sweeper().map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("starting the attempt worker sweeper failed: {error}"),
            )
        })?;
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
        // Launch runs inside a startup or game deadline, so a failed launch
        // leaves its directory, and any process to reap, to the sweeper (lead
        // rulings, 12-06 14:55Z and 15:06Z).
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(error) => {
                sweep_later(
                    &sweep,
                    Leftover {
                        child: None,
                        directory,
                    },
                );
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
            let retired = retire_process(&mut child);
            sweep_later(
                &sweep,
                Leftover {
                    child: Some(child),
                    directory,
                },
            );
            return Err(io::Error::new(
                error.kind(),
                format!(
                    "starting the attempt worker's pipe threads failed: {error}; {}",
                    retired.describe()
                ),
            ));
        }
        Ok(Self {
            child: Some(child),
            lines,
            written,
            replies,
            directory,
            next_id: 0,
            rule,
            resets,
            retired: false,
            sweep,
        })
    }

    /// The worker's process, which it keeps until it is dropped.
    fn process(&mut self) -> &mut Child {
        self.child
            .as_mut()
            .expect("a worker keeps its process until it is dropped")
    }

    pub(super) fn pid(&self) -> u32 {
        self.child.as_ref().map_or(0, Child::id)
    }

    /// Sends one JSON line and waits, until `deadline` at most, for the writer
    /// thread to have written it ([`receive_by`]: an acknowledgement received
    /// at or after the deadline is a timeout). A write still blocked then is
    /// abandoned with its thread, and the caller retires the worker.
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
        match receive_by(&self.written, deadline) {
            Ok(written) => written,
            Err(RecvTimeoutError::Timeout) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the attempt worker did not take its input line by its deadline",
            )),
            Err(RecvTimeoutError::Disconnected) => Err(stopped()),
        }
    }

    /// Retires the process: an exit observed first is kept, and a live process
    /// is killed. It never waits: the destructor hands the killed process to
    /// the sweeper to reap (lead ruling, 12-06 15:06Z). A failed kill is
    /// typed.
    pub(super) fn retire(&mut self) -> Retired {
        self.retired = true;
        retire_process(self.process())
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
        let attempt = Request {
            id,
            cards: spec.decks.map(|deck| deck.card_ids()),
            seats: spec.seats,
            episode: spec.episode,
            env_seed: spec.env_seed,
            action_seed: spec.action_seed,
            caps: *caps,
            sample_pilot_path,
        };
        let live = self.directory.join("progress.live");
        let launch = launch_name(&live).map_err(io::Error::other)?;
        // A worker that does not take its request within one watchdog period
        // fails the attempt (`worker_failed_by`).
        let deadline = Instant::now() + limit;
        match self.rule {
            HandRule::Legacy => self.send_by(&attempt, deadline)?,
            HandRule::ByNameV2 => {
                let envelope = envelope("launch", launch.into());
                self.send_by(&ByNameLine { envelope, attempt }, deadline)?;
            }
        }
        let counter = game_decision_counter();
        let mut last_count = 0;
        let mut seen_at = Instant::now();
        let accept = |line: io::Result<String>| -> io::Result<AttemptOutcome> {
            let line = line?;
            let accepted = match self.rule {
                HandRule::Legacy => serde_json::from_str::<Reply>(&line)
                    .map_err(|error| error.to_string())
                    .and_then(|reply| reply.into_outcome(id)),
                HandRule::ByNameV2 => accept_by_name(&line, launch, id, spec.seats, self.resets)
                    .map_err(|check| format!("a by-name reply was refused: {check}")),
            };
            let outcome = accepted.map_err(io::Error::other)?;
            counter.store(outcome.decisions, Ordering::Relaxed);
            Ok(outcome)
        };
        let stalled = |decisions| AttemptOutcome {
            decisions,
            physical_decisions: None,
            policy_steps: None,
            end: watchdog_game_end(),
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            pilot_sample: None,
        };
        loop {
            // The watchdog's deadline is one period after the last progress
            // seen. Each reply wait is clamped to the time left, and none
            // starts once it has passed (lead ruling, 12-06 14:37Z). A reply
            // received at or after the deadline is never success: it is the
            // watchdog's expiry, which `play_on_worker` classifies like any
            // other (lead ruling, 12-06 14:55Z).
            let deadline = seen_at + limit;
            let left = deadline.saturating_duration_since(Instant::now());
            if !left.is_zero() {
                match self.replies.recv_timeout(POLL.min(limit / 4).min(left)) {
                    Ok(line) if Instant::now() < deadline => return accept(line),
                    Ok(_) => return Ok(stalled(last_count)),
                    Err(RecvTimeoutError::Disconnected) => {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "attempt process closed its output",
                        ))
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                }
            }
            let Some((count, next_seen_at)) = renew(
                last_count,
                read_progress(&live, id),
                seen_at,
                Instant::now(),
                limit,
            ) else {
                return Ok(stalled(last_count));
            };
            seen_at = next_seen_at;
            last_count = count;
            counter.store(count, Ordering::Relaxed);
        }
    }
}

impl Drop for AttemptWorker {
    /// No I/O and no wait (lead rulings, 12-06 14:37Z and 15:06Z). A worker
    /// nobody retired, such as an idle one at thread exit or a cached one of
    /// another binding, gets a silent best-effort kill. Its process, to reap,
    /// and its directory, to remove, go to the detached sweeper, so a drop
    /// inside a startup or game deadline does no cleanup there. Failures are
    /// typed only on the explicit retire paths.
    fn drop(&mut self) {
        let mut child = self.child.take();
        if let Some(child) = child.as_mut().filter(|_| !self.retired) {
            let _ = retire_process(child);
        }
        let directory = std::mem::take(&mut self.directory);
        sweep_later(&self.sweep, Leftover { child, directory });
    }
}

/// The watchdog's check of a heartbeat `sample` at `now`. Only a count above
/// `last_count` renews it, so a count that falls back or repeats is no
/// progress (lead ruling, 12-06 14:55Z). Gives the count and the time of the
/// last renewal, or `None` once one period has passed since `seen_at`
/// without one.
fn renew(
    last_count: u64,
    sample: Option<u64>,
    seen_at: Instant,
    now: Instant,
    limit: Duration,
) -> Option<(u64, Instant)> {
    let count = sample
        .filter(|count| *count > last_count)
        .unwrap_or(last_count);
    check_watchdog(&last_count, &count, seen_at, now, limit).map(|seen_at| (count, seen_at))
}

/// Receives from `receiver` until `deadline`. A message counts only if it was
/// received before the deadline: one received at or after it, even one that
/// was already queued, is a timeout, never success (lead ruling, 12-06
/// 14:55Z). The caller routes a timeout through exit classification
/// (`worker_failed_by`).
pub(super) fn receive_by<T>(
    receiver: &Receiver<T>,
    deadline: Instant,
) -> Result<T, RecvTimeoutError> {
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(_) if Instant::now() >= deadline => Err(RecvTimeoutError::Timeout),
        received => received,
    }
}

/// What a dropped worker or a failed launch leaves for the sweeper: its
/// process to reap, if one was started (already killed unless it had
/// exited), and its directory to remove.
struct Leftover {
    child: Option<Child>,
    directory: PathBuf,
}

/// The detached sweeper's queue (`run_sweeper`). It reaps the processes and
/// removes the directories of dropped workers and failed launches, so no
/// cleanup, reaping included, runs inside a startup or game deadline (lead
/// rulings, 12-06 14:55Z and 15:06Z). The first launch starts it. A start
/// that fails is not cached: that launch fails, and the next one tries again
/// (Astra on 3b759696a).
static SWEEPER: Mutex<Option<Sender<Leftover>>> = Mutex::new(None);

/// How long after a try the sweeper retries a leftover it could not finish (a
/// killed process still exiting, or a file it still holds), and how long it
/// keeps trying to remove a directory. A process is kept until its exit is
/// confirmed, however long that takes.
const SWEEP_RETRY: Duration = Duration::from_secs(1);
const SWEEP_PATIENCE: Duration = Duration::from_secs(300);

/// The sweeper's queue, starting the sweeper if it is not running.
fn sweeper() -> io::Result<Sender<Leftover>> {
    let mut running = SWEEPER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(queue) = running.as_ref() {
        return Ok(queue.clone());
    }
    let (queue, leftovers) = mpsc::channel();
    std::thread::Builder::new()
        .name("attempt-worker-sweeper".to_owned())
        .spawn(move || run_sweeper(leftovers))?;
    *running = Some(queue.clone());
    Ok(queue)
}

/// Queues `leftover` for the sweeper; no I/O and no wait.
fn sweep_later(sweep: &Sender<Leftover>, leftover: Leftover) {
    let _ = sweep.send(leftover);
}

/// A queued leftover and its schedule.
struct Pending {
    leftover: Leftover,
    queued_at: Instant,
    /// When it is next tried. Each leftover keeps its own schedule, so a
    /// burst of new arrivals never counts as tries of the others.
    due: Instant,
}

/// The sweeper thread. It tries each queued leftover when it arrives and
/// then every `SWEEP_RETRY` until it is finished, and blocks only while
/// nothing is pending.
fn run_sweeper(leftovers: Receiver<Leftover>) {
    let mut pending: Vec<Pending> = Vec::new();
    loop {
        let next = match pending.iter().map(|item| item.due).min() {
            None => leftovers.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(due) => leftovers.recv_timeout(due.saturating_duration_since(Instant::now())),
        };
        let now = Instant::now();
        match next {
            Ok(leftover) => pending.push(Pending {
                leftover,
                queued_at: now,
                due: now,
            }),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        sweep_due(&mut pending, now);
    }
}

/// Tries each leftover that is due at `now` and reschedules any it could not
/// finish, `SWEEP_RETRY` later. A leftover that is not yet due is left alone.
/// A process is never given up before its exit is confirmed. A directory that
/// still cannot be removed `SWEEP_PATIENCE` after it was queued is given up.
fn sweep_due(pending: &mut Vec<Pending>, now: Instant) {
    pending.retain_mut(|item| {
        if item.due > now {
            return true;
        }
        if sweep_one(&mut item.leftover) {
            return false;
        }
        if item.leftover.child.is_none() && now >= item.queued_at + SWEEP_PATIENCE {
            return false;
        }
        item.due = now + SWEEP_RETRY;
        true
    });
}

/// Reaps the leftover's process, then removes its directory: true once both
/// are done. The process handle is kept until its exit is confirmed: a
/// process still running, or one whose status cannot be read, is tried
/// again. The directory is done once it is removed or confirmed missing; a
/// removal or an inspection that fails otherwise is tried again. Removal
/// deletes entries without reading or writing any of them, so a FIFO among
/// them cannot block it, and it never follows a symlink.
fn sweep_one(leftover: &mut Leftover) -> bool {
    if let Some(child) = leftover.child.as_mut() {
        if !matches!(child.try_wait(), Ok(Some(_))) {
            return false;
        }
        leftover.child = None;
    }
    let missing = |error: &io::Error| error.kind() == io::ErrorKind::NotFound;
    match std::fs::remove_dir_all(&leftover.directory) {
        Ok(()) => true,
        Err(error) if missing(&error) => true,
        Err(_) => matches!(
            std::fs::symlink_metadata(&leftover.directory),
            Err(error) if missing(&error)
        ),
    }
}

/// The largest heartbeat file read, in bytes. The longest valid sample, two
/// 20-digit counts and a space, is 41 bytes.
const HEARTBEAT_BYTES: usize = 64;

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
/// the platform allows, and the opened file must still be a regular file. The
/// content must parse exactly ([`parse_heartbeat`]). A refused or unreadable
/// file counts as no progress, so the game's watchdog still bounds it.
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
    // One byte past the limit shows a longer file, which is refused.
    let mut sample = Vec::new();
    file.take(HEARTBEAT_BYTES as u64 + 1)
        .read_to_end(&mut sample)
        .ok()?;
    parse_heartbeat(&sample, id)
}

/// The count in a heartbeat sample for attempt `id`. The whole sample must
/// read exactly "<attempt> <count>" in decimal digits, as `with_heartbeat`
/// writes it, within [`HEARTBEAT_BYTES`]. A valid prefix followed by more
/// bytes is refused (lead ruling, 12-06 14:55Z).
fn parse_heartbeat(sample: &[u8], id: u64) -> Option<u64> {
    if sample.len() > HEARTBEAT_BYTES {
        return None;
    }
    let (attempt, count) = std::str::from_utf8(sample).ok()?.split_once(' ')?;
    let digits = |field: &str| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit());
    if !digits(attempt) || !digits(count) {
        return None;
    }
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
/// period, if shorter) for the worker to exit. A watchdog end stands only
/// when its worker is killed: an exit observed first is a process death, and
/// a failed kill is worker I/O. No path waits after a kill; the sweeper reaps.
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
            let pid = worker.pid();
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
const EXIT_POLL: Duration = Duration::from_millis(20);

/// The typed failure of a worker whose protocol failed with `error`. It takes
/// at most until `deadline`, and never waits after its kill:
/// - an exit observed before any kill is a process death, with its status;
/// - after end of output (a reply cut off mid-line or mid-character, or a
///   failed read), a broken pipe or an undecodable line, the worker has until
///   `deadline` to exit, since the end can arrive just before the exit can be
///   observed. This wait is the exit classification itself, bounded by the
///   same deadline;
/// - any other worker, and one still alive at `deadline`, is killed, an I/O
///   failure that names a kill that failed. The sweeper reaps it once the
///   worker is dropped.
pub(super) fn worker_failed_by(
    mut worker: AttemptWorker,
    error: io::Error,
    deadline: Instant,
) -> AttemptOutcome {
    let pid = worker.pid();
    let ended = matches!(
        error.kind(),
        io::ErrorKind::UnexpectedEof | io::ErrorKind::BrokenPipe | io::ErrorKind::InvalidData
    );
    let exited = if ended {
        wait_until(worker.process(), deadline).ok().flatten()
    } else {
        None
    };
    if let Some(status) = exited {
        worker.retired = true;
        return process_death(pid, status, &error);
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
    /// It was killed; the sweeper reaps it.
    Killed,
    /// The kill failed.
    KillFailed(io::Error),
}

impl Retired {
    pub(super) fn describe(&self) -> String {
        match self {
            Retired::Exited(status) => format!("it had exited ({status})"),
            Retired::Killed => "it was killed".to_owned(),
            Retired::KillFailed(error) => format!("killing it failed: {error}"),
        }
    }
}

/// One look for an exit, then a kill. It never waits: reaping a killed
/// process is the sweeper's (lead ruling, 12-06 15:06Z), and a failed kill
/// is returned at once.
fn retire_process(process: &mut impl WorkerProcess) -> Retired {
    if let Ok(Some(status)) = process.try_wait() {
        return Retired::Exited(status);
    }
    match process.kill() {
        Ok(()) => Retired::Killed,
        Err(error) => Retired::KillFailed(error),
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

/// Tests: the scheduling allowance on top of a supervision deadline when a
/// test asserts it, launch included. No path waits after its kill, so the
/// deadline itself is the bound.
#[cfg(test)]
pub(super) const BOUND_SLACK: Duration = Duration::from_secs(2);

/// Tests (PR4 part B): held by every test that asserts a supervision time
/// bound, so those tests never run at once and compete only with the rest of
/// the suite. Each also measures from an observed event, or leaves room
/// inside its bound for what precedes its deadline (the worker's launch, its
/// interpreter's startup, a large line's serialization), so a slow start
/// under load does not count against its slack.
#[cfg(test)]
pub(super) fn timing_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Tests: whether process `pid` is gone within `limit`. A killed worker exits
/// on its own time, since no path waits for it.
#[cfg(test)]
pub(super) fn gone_within(pid: u32, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while process_alive(pid) {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true
}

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
    static WORKER: RefCell<Option<(bool, HandRule, AttemptWorker)>> = const { RefCell::new(None) };
}

pub(super) struct SupervisedUniformPilot {
    limit: Duration,
    typed: bool,
    rule: HandRule,
    #[cfg(test)]
    pub(super) worker_command: Option<fn() -> Command>,
}

impl SupervisedUniformPilot {
    /// `rule` is the hand rule every attempt must play. No command line
    /// selects [`HandRule::ByNameV2`], and no caller passes it yet: a pod
    /// record does not say which rule it was played under, so a signed
    /// decision and a marked output format come first.
    pub(super) fn new(limit: Duration, typed: bool, rule: HandRule) -> Self {
        Self {
            limit,
            typed,
            rule,
            #[cfg(test)]
            worker_command: None,
        }
    }

    fn launch(&self) -> io::Result<AttemptWorker> {
        let flag = uniform_flag(self.typed, self.rule);
        #[cfg(test)]
        if let Some(command) = self.worker_command {
            return AttemptWorker::launch(self.limit, command(), flag, self.rule, UNIFORM_RESETS);
        }
        let command = Command::new(std::env::current_exe()?);
        AttemptWorker::launch(self.limit, command, flag, self.rule, UNIFORM_RESETS)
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
                .filter(|(typed, rule, _)| (*typed, *rule) == (self.typed, self.rule))
                .map(|(_, _, worker)| worker);
            let outcome = play_in_slot(
                &mut slot,
                || self.launch(),
                spec,
                caps,
                self.limit,
                sample_pilot_path,
            );
            *held = slot.map(|worker| (self.typed, self.rule, worker));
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
pub(super) mod tests {
    use super::*;
    use mtg_kernel::cube_draft_v1::{basic_land_ids, CubePool, Deck};
    use mtg_kernel::cube_pod_runner_v1::{
        is_watchdog_end, run_read_plan, BuilderRef, DeckSource, GameRole, PilotInfo, PodCaps,
        PodRunnerError, PodSeeds, PodUse, ReadDeckSpec, ReadGameSpec, ReadPlan,
    };

    /// The stall test's watchdog period. PR4 part B: 4 s (it was 1 s), with
    /// every derived time scaled with it, so the scripted worker's interpreter
    /// startup, which counts against game 0's watchdog, fits under load.
    const STALL_LIMIT: Duration = Duration::from_secs(4);

    fn scripted_worker() -> Command {
        // Startup is outside the subprocess's game watchdog: the launch takes
        // longer than one period. The first game replies before a heartbeat,
        // the second advances for longer than a period with a heartbeat well
        // within each one, and the third stalls.
        std::thread::sleep(STALL_LIMIT + Duration::from_millis(150));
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
            time.sleep(0.72)
    elif episode == 2:
        time.sleep(40)
    print(json.dumps({"id": attempt, "decisions": decisions, "physical_decisions": None,
                      "policy_steps": None, "end": {"kind": "natural", "winner_seat": 0,
                      "reason": "fixture"}, "last_action_source": None}))
"#,
        ]);
        command
    }

    #[test]
    fn supervised_pilot_keeps_completed_and_advancing_games_and_kills_a_stall() {
        let _timing = timing_test_lock();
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
                watchdog_seconds: STALL_LIMIT.as_secs(),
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
                rule: HandRule::Legacy,
                limit: STALL_LIMIT,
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
                rule: HandRule::Legacy,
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

    /// The marker `closes_output_and_lives` writes just before it closes its
    /// output.
    fn closed_marker() -> PathBuf {
        std::env::temp_dir().join(format!("cube-closed-output-{}.txt", std::process::id()))
    }

    /// A worker that reads its request, writes its marker, closes its output
    /// and stays alive.
    fn closes_output_and_lives() -> Command {
        let mut command = python();
        command.args([
            "-u",
            "-c",
            "import os, sys, time\nsys.stdin.readline()\nopen(sys.argv[1], 'w').write('closed')\nos.close(1)\ntime.sleep(600)\n",
        ]);
        command.arg(closed_marker());
        command
    }

    /// Astra on PR3 (class A): a worker that ends its output but never exits
    /// cannot hold the pod. It is killed at its bound (the watchdog period,
    /// shorter than `EXIT_GRACE`) and is an I/O failure; the sweeper reaps it.
    /// The supervisor used to wait for its exit without limit. The test
    /// asserts the bound itself, measured from the worker's own observed
    /// close, so its interpreter startup is outside it (PR4 part B); the
    /// period leaves that startup room to close before game 0's watchdog. Its
    /// 60 s guard only keeps a regression from hanging the suite. Round B2
    /// (Neon advisory): the close is observed in this process, on its
    /// monotonic clock (the marker appears just before the close), never by
    /// comparing two processes' wall clocks; a late observation can only
    /// shorten what is measured.
    #[test]
    fn a_worker_that_closes_its_output_and_lives_is_killed_in_time() {
        let _timing = timing_test_lock();
        let _ = std::fs::remove_file(closed_marker());
        let limit = Duration::from_secs(5);
        assert!(limit < EXIT_GRACE);
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let pilot = SupervisedUniformPilot {
                typed: false,
                rule: HandRule::Legacy,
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
            let outcome = pilot.play(&spec, &GameCaps::default());
            let _ = done.send((outcome, Instant::now()));
        });
        let guard = Instant::now() + Duration::from_secs(60);
        let closed = loop {
            if closed_marker().exists() {
                break Instant::now();
            }
            assert!(Instant::now() < guard, "the worker never closed its output");
            std::thread::sleep(Duration::from_millis(5));
        };
        let (outcome, ended) = outcome
            .recv_timeout(Duration::from_secs(60))
            .expect("the supervisor waited on a live worker without bound");
        let elapsed = ended.saturating_duration_since(closed);
        let GameEnd::SessionError { code, message } = &outcome.end else {
            panic!("{outcome:?}");
        };
        assert_eq!(
            code,
            mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
            "{message}"
        );
        assert!(message.contains("killed"), "{message}");
        assert!(elapsed <= limit + BOUND_SLACK, "{elapsed:?}: {message}");
        assert!(
            gone_within(failure_pid(message), Duration::from_secs(10)),
            "{message}"
        );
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

    /// The lead's rulings of 12-06 14:16Z and 15:06Z (Astra on 08b8d1567,
    /// class A). A failed kill is typed and never followed by a wait, where
    /// the supervisor used to discard kill errors before an unbounded wait. A
    /// killed process that does not exit is not waited for either: the
    /// sweeper reaps it. An exit observed first is kept, and that process is
    /// not killed.
    #[test]
    fn retirement_is_typed_and_bounded() {
        let mut unkillable = FakeProcess {
            kill_fails: true,
            ..FakeProcess::default()
        };
        let retired = retire_process(&mut unkillable);
        assert!(matches!(retired, Retired::KillFailed(_)), "{retired:?}");
        assert!(retired.describe().contains("access is denied"));
        assert_eq!(
            (unkillable.looks, unkillable.kills),
            (1, 1),
            "no look after a failed kill"
        );

        let mut undying = FakeProcess::default();
        let retired = retire_process(&mut undying);
        assert!(matches!(retired, Retired::Killed), "{retired:?}");
        assert_eq!(
            (undying.looks, undying.kills),
            (1, 1),
            "no wait after the kill"
        );

        let mut exited = FakeProcess {
            exited: Some(47),
            ..FakeProcess::default()
        };
        let retired = retire_process(&mut exited);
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
            rule: HandRule::Legacy,
            limit: Duration::from_millis(1_100),
            worker_command: Some(late_reply),
        };
        let deck = canonical_deck(&[0; 40]);
        let outcome = pilot.play(&spec_for(&deck), &GameCaps::default());
        assert!(is_watchdog_end(&outcome.end), "{outcome:?}");
        assert_eq!(outcome.decisions, 0);
    }

    /// A directory this test creates and so owns: a new name each time, never
    /// one that already existed (Astra on eeb96ae0f).
    fn fresh_directory(prefix: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let candidate = std::env::temp_dir().join(format!(
                "{prefix}-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::create_dir(&candidate) {
                Ok(()) => return candidate,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{}: {error}", candidate.display()),
            }
        }
    }

    /// The lead's rulings of 12-06 14:37Z and 14:55Z: the supervisor reads a
    /// heartbeat only from a regular file, only its own attempt's count, and
    /// never a valid sample followed by more bytes. On eeb96ae0f the 64-byte
    /// read accepted that sample.
    #[test]
    fn the_heartbeat_read_takes_only_a_regular_file() {
        let directory = fresh_directory("cube-heartbeat-read");
        let live = directory.join("progress.live");
        std::fs::write(&live, "3 7").unwrap();
        assert_eq!(read_progress(&live, 3), Some(7));
        assert_eq!(read_progress(&live, 4), None, "another attempt's count");
        let full = format!("3 {}7", "0".repeat(HEARTBEAT_BYTES - 3));
        assert_eq!(full.len(), HEARTBEAT_BYTES);
        std::fs::write(&live, &full).unwrap();
        assert_eq!(
            read_progress(&live, 3),
            Some(7),
            "a sample of the full size"
        );
        std::fs::write(&live, format!("{full}junk")).unwrap();
        assert_eq!(
            read_progress(&live, 3),
            None,
            "a valid prefix with more bytes"
        );
        std::fs::remove_file(&live).unwrap();
        assert_eq!(read_progress(&live, 3), None, "no file");
        std::fs::create_dir(&live).unwrap();
        assert_eq!(read_progress(&live, 3), None, "a directory is refused");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// The lead's ruling of 12-06 14:55Z: a heartbeat sample counts only in
    /// exactly the form `with_heartbeat` writes, "<attempt> <count>" in
    /// decimal digits. On eeb96ae0f a signed or trailing field could pass.
    #[test]
    fn the_heartbeat_parses_exactly() {
        assert_eq!(parse_heartbeat(b"3 7", 3), Some(7));
        assert_eq!(parse_heartbeat(b"3 7", 4), None, "another attempt's count");
        for refused in [
            &b"3 7\n"[..],
            b"3 7 ",
            b"3  7",
            b" 3 7",
            b"+3 7",
            b"3 +7",
            b"3 -7",
            b"3 7x",
            b"3 ",
            b" 7",
            b"3",
            b"",
            b"3 18446744073709551616",
        ] {
            assert_eq!(
                parse_heartbeat(refused, 3),
                None,
                "{:?}",
                String::from_utf8_lossy(refused)
            );
        }
    }

    /// The lead's ruling of 12-06 14:55Z (Astra's advisory on eeb96ae0f):
    /// only strictly increasing progress renews the watchdog. The check is
    /// driven directly with a 5, 4, 5 sequence and a 1 s period, so the test
    /// does not depend on which counts a poll happens to see (Astra on
    /// 3b759696a). The first 5 renews the watchdog, the 4 and the second 5 do
    /// not, so it expires one period after the first 5. On eeb96ae0f every
    /// change renewed it, so it was still live then.
    #[test]
    fn oscillating_progress_does_not_renew_the_watchdog() {
        let limit = Duration::from_secs(1);
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        assert_eq!(
            renew(0, Some(5), start, at(100), limit),
            Some((5, at(100))),
            "a rise renews it"
        );
        assert_eq!(
            renew(5, Some(4), at(100), at(600), limit),
            Some((5, at(100))),
            "a fall does not"
        );
        assert_eq!(
            renew(5, Some(5), at(100), at(1_050), limit),
            Some((5, at(100))),
            "a repeat does not"
        );
        assert_eq!(
            renew(5, Some(5), at(100), at(1_200), limit),
            None,
            "so it expires a period after the last rise"
        );
        assert_eq!(
            renew(5, Some(6), at(100), at(1_050), limit),
            Some((6, at(1_050))),
            "a new high renews it"
        );
    }

    /// The lead's ruling of 12-06 14:55Z (Astra on eeb96ae0f, class B): a
    /// message received at or after its deadline is a timeout, never success,
    /// even one already queued, as a Ready answer or a write acknowledgement
    /// can be when its deadline passes. eeb96ae0f's startup and write waits
    /// took a queued message with no time left.
    #[test]
    fn a_message_received_at_its_deadline_is_a_timeout() {
        let (send, receive) = mpsc::channel();
        send.send(1).unwrap();
        assert_eq!(
            receive_by(&receive, Instant::now()),
            Err(RecvTimeoutError::Timeout),
            "a queued message at the deadline"
        );
        send.send(2).unwrap();
        assert_eq!(
            receive_by(&receive, Instant::now() + Duration::from_secs(60)),
            Ok(2)
        );
        let started = Instant::now();
        assert_eq!(
            receive_by(&receive, Instant::now() + Duration::from_millis(50)),
            Err(RecvTimeoutError::Timeout)
        );
        assert!(started.elapsed() < Duration::from_secs(5));
        drop(send);
        assert_eq!(
            receive_by(&receive, Instant::now() + Duration::from_secs(60)),
            Err(RecvTimeoutError::Disconnected)
        );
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
        // PR4 part B: serialized with every other test that asserts a
        // supervision time bound.
        let _timing = timing_test_lock();
        let limit = Duration::from_secs(1);
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let pilot = SupervisedUniformPilot {
                typed: false,
                rule: HandRule::Legacy,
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
        assert!(elapsed <= limit + BOUND_SLACK, "{elapsed:?}");
    }

    /// A worker that only sleeps.
    fn sleeper() -> Command {
        let mut command = python();
        command.args(["-c", "import time\ntime.sleep(600)\n"]);
        command
    }

    /// The lead's rulings of 12-06 14:37Z, 14:55Z and 15:06Z (Astra on
    /// faad1a75d and eeb96ae0f, class B): a destructor performs no I/O and no
    /// wait. A worker nobody retired, such as a cached worker of another
    /// binding dropped inside a game, gets a silent kill. Its process, still
    /// unreaped, and its directory go to the sweeper's queue; nothing is
    /// reaped or removed on the dropping thread. faad1a75d's destructor wrote
    /// failed retirements to stderr and removed the directory itself, and
    /// 3195fcbfa's reaped the process inline and passed on only the
    /// directory. The check is on the handle the sweeper receives, not on a
    /// pid, which outlives a reap (Astra on 3b759696a). That the destructor
    /// makes one look and one kill and no wait is `retire_process`'s, shown
    /// with a stand-in in `retirement_is_typed_and_bounded`. The worker gets a
    /// queue of its own here, so no other test's sweeping can race this one;
    /// the directory is the one its launch created.
    #[test]
    fn dropping_an_unretired_worker_only_kills_it() {
        let limit = Duration::from_secs(30);
        let mut worker =
            AttemptWorker::launch(limit, sleeper(), FLAG, HandRule::Legacy, UNIFORM_RESETS)
                .unwrap();
        let (queue, swept) = mpsc::channel();
        worker.sweep = queue;
        let (pid, directory) = (worker.pid(), worker.directory.clone());
        drop(worker);
        let mut leftover = swept
            .try_recv()
            .expect("the destructor queues its leftover");
        assert_eq!(leftover.directory, directory);
        assert!(
            directory.exists(),
            "the destructor removed the directory itself"
        );
        assert!(
            leftover.child.is_some(),
            "the destructor reaped the process instead of handing it to the sweeper"
        );
        // The sweeper's part: reap the killed process, then remove the
        // directory. A worker the destructor had not killed would never
        // finish here (it sleeps for ten minutes).
        let until = Instant::now() + Duration::from_secs(10);
        while !sweep_one(&mut leftover) {
            assert!(
                Instant::now() < until,
                "the destructor did not kill the worker"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!process_alive(pid));
        assert!(!directory.exists());
    }

    /// Astra on 3b759696a (class B): each leftover keeps its own schedule by
    /// elapsed time. However often the sweeper runs, as it does on every new
    /// arrival, a leftover that is not yet due is left alone. On 3b759696a
    /// every arrival counted as a try of every pending leftover.
    #[test]
    fn the_sweeper_tries_each_leftover_on_its_own_schedule() {
        let directory = fresh_directory("cube-sweep-schedule");
        let start = Instant::now();
        let mut pending = vec![Pending {
            leftover: Leftover {
                child: None,
                directory: directory.clone(),
            },
            queued_at: start,
            due: start + SWEEP_RETRY,
        }];
        for _ in 0..1_000 {
            sweep_due(&mut pending, start);
        }
        assert_eq!(pending.len(), 1, "a leftover not yet due was dropped");
        assert!(directory.exists(), "a leftover not yet due was tried");
        sweep_due(&mut pending, start + SWEEP_RETRY);
        assert!(pending.is_empty());
        assert!(!directory.exists());
    }

    /// Astra on 3b759696a (class B): a process is kept until its exit is
    /// confirmed, long past the time a directory alone would be given up,
    /// and its directory waits for that exit. On 3b759696a a leftover was
    /// dropped after a count of tries, child and all.
    #[test]
    fn the_sweeper_keeps_a_process_until_its_exit_is_confirmed() {
        let directory = fresh_directory("cube-sweep-process");
        let child = sleeper().spawn().unwrap();
        let pid = child.id();
        let start = Instant::now();
        let mut pending = vec![Pending {
            leftover: Leftover {
                child: Some(child),
                directory: directory.clone(),
            },
            queued_at: start,
            due: start,
        }];
        let mut now = start + SWEEP_PATIENCE + SWEEP_RETRY;
        sweep_due(&mut pending, now);
        assert_eq!(pending.len(), 1, "a running process was given up");
        assert!(pending[0].leftover.child.is_some());
        assert!(directory.exists(), "the directory went before the exit");
        pending[0].leftover.child.as_mut().unwrap().kill().unwrap();
        let until = Instant::now() + Duration::from_secs(10);
        while !pending.is_empty() {
            assert!(
                Instant::now() < until,
                "the killed process was never reaped"
            );
            std::thread::sleep(Duration::from_millis(50));
            now += SWEEP_RETRY;
            sweep_due(&mut pending, now);
        }
        assert!(!process_alive(pid));
        assert!(!directory.exists());
    }

    /// Astra on 3b759696a (class B): a leftover's directory is done only once
    /// it is removed or confirmed missing; a directory that is still there is
    /// tried again. Windows also checks a directory that cannot be removed
    /// yet, because a file in it is held open. An inspection that fails for
    /// another reason cannot be caused here; `sweep_one` retries it, where
    /// 3b759696a counted any inspection error as removal.
    #[test]
    fn a_leftover_is_done_only_once_its_directory_is_gone() {
        let directory = fresh_directory("cube-sweep-directory");
        std::fs::write(directory.join("progress.live"), "0 1").unwrap();
        let mut leftover = Leftover {
            child: None,
            directory: directory.clone(),
        };
        assert!(sweep_one(&mut leftover), "a directory it removes");
        assert!(!directory.exists());
        assert!(sweep_one(&mut leftover), "a directory already missing");
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held_directory = fresh_directory("cube-sweep-held");
            let held = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .share_mode(0)
                .open(held_directory.join("held"))
                .unwrap();
            let mut leftover = Leftover {
                child: None,
                directory: held_directory.clone(),
            };
            assert!(!sweep_one(&mut leftover), "a directory still there");
            assert!(held_directory.exists());
            drop(held);
            assert!(sweep_one(&mut leftover));
            assert!(!held_directory.exists());
        }
    }

    /// #1342: the launch of the by-name lines below.
    pub(crate) const LAUNCH: &str = "cube-pod-7-3";
    pub(crate) const CAPS: GameCaps = GameCaps {
        max_decisions: 5,
        max_physical_decisions: 6,
        max_policy_steps: 7,
        max_stack_objects: Some(8),
    };
    /// The lines of legacy play, ordinary and sampled, and a reply.
    pub(crate) const REQUEST: &str = r#"{"id":0,"cards":[[0,0],[1]],"seats":[2,6],"episode":47,"env_seed":11,"action_seed":13,"caps":{"max_decisions":5,"max_physical_decisions":6,"max_policy_steps":7,"max_stack_objects":8},"sample_pilot_path":false}"#;
    pub(crate) const SAMPLED_REQUEST: &str = r#"{"id":0,"cards":[[0,0],[1]],"seats":[2,6],"episode":47,"env_seed":11,"action_seed":13,"caps":{"max_decisions":5,"max_physical_decisions":6,"max_policy_steps":7,"max_stack_objects":8},"sample_pilot_path":true}"#;
    const LEGACY_REPLY: &str = r#"{"id":0,"decisions":4,"physical_decisions":null,"policy_steps":9,"end":{"kind":"natural","winner_seat":2,"reason":"fixture"},"last_action_source":null,"first_player_seat":2,"last_acting_seat":6,"pilot_sample":null}"#;
    /// The reply to by-name attempt 1, and the reset it holds.
    const BY_NAME_REPLY: &str = r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true,"reset":{"hand_departures_by_name_v1":false,"hand_knowledge_by_name_v2":true,"id":1,"launch":"cube-pod-7-3","status":"confirmed_by_name_v2"},"schema":"cube-attempt/v2","attempt":{"id":1,"decisions":4,"physical_decisions":null,"policy_steps":9,"end":{"kind":"natural","winner_seat":2,"reason":"fixture"},"last_action_source":null,"first_player_seat":2,"last_acting_seat":6,"pilot_sample":null}}"#;
    const CONFIRMED: &str = r#"{"hand_departures_by_name_v1":false,"hand_knowledge_by_name_v2":true,"id":1,"launch":"cube-pod-7-3","status":"confirmed_by_name_v2"}"#;
    const BOUND: &str = r#"{"hand_departures_by_name_v1":false,"hand_knowledge_by_name_v2":false,"id":1,"launch":"cube-pod-7-3","status":"opening_work_bound"}"#;
    const UNCONFIRMED: &str = r#"{"id":1,"launch":"cube-pod-7-3","status":"unconfirmed"}"#;
    const SAMPLE: &str = r#"{"decisions":3,"refused_decisions":0,"offered_decisions_null":0,"offered_actions_null":0,"chosen_null":0,"offered_decisions_by_card":{"7":2},"offered_actions_by_card":{},"chosen_by_card":{}}"#;

    pub(crate) fn fixture_decks() -> [Deck; 2] {
        [canonical_deck(&[0, 0]), canonical_deck(&[1])]
    }

    pub(crate) fn fixture_spec(decks: &[Deck; 2]) -> AttemptSpec<'_> {
        AttemptSpec {
            decks: decks.each_ref(),
            seats: [2, 6],
            episode: 47,
            env_seed: 11,
            action_seed: 13,
        }
    }

    /// The outcome in the replies above.
    fn fixture_outcome() -> AttemptOutcome {
        AttemptOutcome {
            decisions: 4,
            physical_decisions: None,
            policy_steps: Some(9),
            end: GameEnd::Natural {
                winner_seat: Some(2),
                reason: "fixture".to_owned(),
            },
            last_action_source: None,
            first_player_seat: Some(2),
            last_acting_seat: Some(6),
            pilot_sample: None,
        }
    }

    /// Answers every attempt with the same outcome and reset.
    struct Stub(AttemptOutcome, ByNameReset);

    impl GamePilot for Stub {
        fn play(&self, _: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
            self.0.clone()
        }
    }

    impl ByNamePilot for Stub {
        fn play_by_name(
            &self,
            _: &AttemptSpec<'_>,
            _: &GameCaps,
            _: bool,
        ) -> Result<(AttemptOutcome, ByNameReset), String> {
            Ok((self.0.clone(), self.1))
        }
    }

    /// [`supervise_kind`] for a uniform worker.
    fn supervise(
        rule: HandRule,
        id: u64,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sampled: bool,
        reply: &str,
    ) -> (String, io::Result<AttemptOutcome>) {
        supervise_kind(UNIFORM_RESETS, rule, id, spec, caps, sampled, reply)
    }

    /// The line that the supervisor of launch [`LAUNCH`] writes for attempt
    /// `id`, and what it makes of `reply` from a worker that can report
    /// `resets`. There is no process: the reply is already there.
    pub(crate) fn supervise_kind(
        resets: &'static [ByNameReset],
        rule: HandRule,
        id: u64,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sampled: bool,
        reply: &str,
    ) -> (String, io::Result<AttemptOutcome>) {
        let (lines, sent) = mpsc::channel();
        let (done, written) = mpsc::channel();
        let (output, replies) = mpsc::channel();
        done.send(Ok(())).unwrap();
        output.send(Ok(reply.trim_end().to_owned())).unwrap();
        let mut worker = AttemptWorker {
            child: None,
            lines,
            written,
            replies,
            directory: std::env::temp_dir().join(LAUNCH),
            next_id: id,
            rule,
            resets,
            retired: true,
            sweep: mpsc::channel().0,
        };
        let played = worker.play(spec, caps, Duration::from_secs(60), sampled);
        (String::from_utf8(sent.recv().unwrap()).unwrap(), played)
    }

    /// What the worker loop of `rule` in `launch` answers to `line`, and how
    /// the loop ends.
    fn serve_one<P: GamePilot + ByNamePilot>(
        rule: HandRule,
        pilot: &P,
        launch: &str,
        line: &str,
    ) -> (String, Fallible<()>) {
        let progress = std::env::temp_dir().join(launch).join("progress");
        let interval = Duration::from_secs(3_600);
        let (input, requests) = mpsc::channel();
        input.send(Ok(line.trim_end().to_owned())).unwrap();
        drop(input);
        let mut output = Vec::new();
        let ended = match rule {
            HandRule::Legacy => serve(&progress, interval, pilot, requests, &mut output),
            HandRule::ByNameV2 => serve_by_name(&progress, interval, pilot, requests, &mut output),
        };
        (String::from_utf8(output).unwrap(), ended)
    }

    #[test]
    fn legacy_attempts_keep_their_bytes() {
        let decks = fixture_decks();
        let spec = fixture_spec(&decks);
        for (sampled, request) in [(false, REQUEST), (true, SAMPLED_REQUEST)] {
            let (line, played) =
                supervise(HandRule::Legacy, 0, &spec, &CAPS, sampled, LEGACY_REPLY);
            assert_eq!(line, format!("{request}\n"));
            assert_eq!(played.unwrap(), fixture_outcome());
            let pilot = Stub(fixture_outcome(), ByNameReset::Unconfirmed);
            let (reply, ended) = serve_one(HandRule::Legacy, &pilot, LAUNCH, &line);
            ended.unwrap();
            assert_eq!(reply, format!("{LEGACY_REPLY}\n"));
        }
    }

    /// A by-name line holds the legacy line for the same attempt, unchanged.
    /// Each reset status goes over the wire and is accepted with an outcome it
    /// can have.
    #[test]
    fn a_by_name_line_wraps_the_legacy_line() {
        let halted = AttemptOutcome {
            decisions: 0,
            end: GameEnd::Terminal {
                code: "fail_closed".to_owned(),
                classification: "halted".to_owned(),
                reason: "engine_halted:StepBoundExceeded:source:fixture".to_owned(),
            },
            last_acting_seat: None,
            ..fixture_outcome()
        };
        let failed = AttemptOutcome {
            end: GameEnd::SessionError {
                code: "unsupported_deck".to_owned(),
                message: "fixture".to_owned(),
            },
            first_player_seat: None,
            ..halted.clone()
        };
        let decks = fixture_decks();
        let spec = fixture_spec(&decks);
        for (outcome, status, reset) in [
            (fixture_outcome(), ByNameReset::ConfirmedByNameV2, CONFIRMED),
            (halted, ByNameReset::OpeningWorkBound, BOUND),
            (failed, ByNameReset::Unconfirmed, UNCONFIRMED),
        ] {
            let pilot = Stub(outcome.clone(), status);
            for sampled in [false, true] {
                let line = |rule| supervise(rule, 1, &spec, &CAPS, sampled, "").0;
                let answer = |rule, line: &str| {
                    let (reply, ended) = serve_one(rule, &pilot, LAUNCH, line);
                    ended.unwrap();
                    reply
                };
                let (bare, request) = (line(HandRule::Legacy), line(HandRule::ByNameV2));
                let bare_reply = answer(HandRule::Legacy, &bare);
                let reply = answer(HandRule::ByNameV2, &request);
                let wrapped = |binding: &str, attempt: &str| {
                    let attempt = attempt.trim_end();
                    format!(
                        r#"{{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true,{binding},"schema":"cube-attempt/v2","attempt":{attempt}}}"#
                    ) + "\n"
                };
                assert_eq!(request, wrapped(r#""launch":"cube-pod-7-3""#, &bare));
                assert_eq!(reply, wrapped(&format!(r#""reset":{reset}"#), &bare_reply));
                if status == ByNameReset::ConfirmedByNameV2 {
                    assert_eq!(reply, format!("{BY_NAME_REPLY}\n"));
                }
                let (_, played) = supervise(HandRule::ByNameV2, 1, &spec, &CAPS, sampled, &reply);
                assert_eq!(played.unwrap(), outcome);
            }
        }
    }

    /// One change at a time to `valid`, the reply that confirms by-name attempt
    /// 1 of [`LAUNCH`] at seats 2 and 6 with the outcome `expected`: the
    /// supervisor of a worker that can report `resets` refuses it, names the
    /// check, and counts nothing.
    pub(crate) fn refuse_each_change(
        resets: &'static [ByNameReset],
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sampled: bool,
        valid: &str,
        expected: &AttemptOutcome,
    ) {
        const EVIDENCE: &str = "is no reset evidence of attempt 1 of cube-pod-7-3";
        const FORM: &str = "not in the form that this side writes";
        const WATCHDOG: &str = r#"{"kind":"terminal","code":"watchdog","classification":"watchdog","reason":"watchdog_seconds"}"#;
        const DEATH: &str =
            r#"{"kind":"session_error","code":"attempt_worker_process_death","message":"fixture"}"#;
        const WORKER_IO: &str =
            r#"{"kind":"session_error","code":"attempt_worker_io","message":"fixture"}"#;
        const SUPERVISORS_OWN: &str = "an end that only its supervisor reports";
        let end = serde_json::to_string(&expected.end).unwrap();
        let end = end.as_str();
        let end_with_a_rule = format!(r#"{},"rule":1}}"#, end.strip_suffix('}').unwrap());
        let bound = if resets.contains(&ByNameReset::OpeningWorkBound) {
            "OpeningWorkBound does not fit"
        } else {
            EVIDENCE
        };
        let departed = BOUND.replace(r#"v1":false"#, r#"v1":true"#);
        let no_departures = BOUND.replace(r#""hand_departures_by_name_v1":false,"#, "");
        let no_knowledge = BOUND.replace(r#""hand_knowledge_by_name_v2":false,"#, "");
        let changes = [
            // The envelope.
            (r#""schema":"cube-attempt/v2","#, "", EVIDENCE),
            ("cube-attempt/v2", "cube-attempt/v1", EVIDENCE),
            ("cube-hand/v2", "cube-hand/v1", EVIDENCE),
            (r#"true,"reset""#, r#"false,"reset""#, EVIDENCE),
            (r#"true,"reset""#, r#"null,"reset""#, EVIDENCE),
            (r#"true,"reset""#, r#"1,"reset""#, EVIDENCE),
            (r#""schema""#, r#""rule":"by-name","schema""#, EVIDENCE),
            (r#""schema":"#, r#""schema":"cube","schema":"#, FORM),
            (r#""attempt":"#, r#""game":"#, "missing field `attempt`"),
            // The reset.
            (CONFIRMED, "null", EVIDENCE),
            (r#"true,"id":1"#, r#"false,"id":1"#, EVIDENCE),
            (r#"true,"id":1"#, r#"null,"id":1"#, EVIDENCE),
            (r#"true,"id":1"#, r#""true","id":1"#, EVIDENCE),
            (r#"v1":false"#, r#"v1":true"#, EVIDENCE),
            (r#"v1":false"#, r#"v1":null"#, EVIDENCE),
            (r#"v1":false"#, r#"v1":0"#, EVIDENCE),
            (r#""hand_departures_by_name_v1":false,"#, "", EVIDENCE),
            (r#""id":1,"launch""#, r#""id":0,"launch""#, EVIDENCE),
            (r#""id":1,"launch""#, r#""id":0,"id":1,"launch""#, FORM),
            ("cube-pod-7-3", "cube-pod-7-2", EVIDENCE),
            (r#""status""#, r#""seed":5,"status""#, EVIDENCE),
            ("confirmed_by_name_v2", "confirmed", EVIDENCE),
            // Unconfirmed, yet with both flags.
            ("confirmed_by_name_v2", "unconfirmed", EVIDENCE),
            // An opening bound, yet with by-name knowledge.
            ("confirmed_by_name_v2", "opening_work_bound", EVIDENCE),
            // An opening bound with the wrong departures flag, or with one
            // flag missing.
            (CONFIRMED, departed.as_str(), EVIDENCE),
            (CONFIRMED, no_departures.as_str(), EVIDENCE),
            (CONFIRMED, no_knowledge.as_str(), EVIDENCE),
            // The attempt.
            (CONFIRMED, BOUND, bound),
            (CONFIRMED, UNCONFIRMED, "Unconfirmed does not fit"),
            (
                r#""first_player_seat":2"#,
                r#""first_player_seat":6"#,
                "ConfirmedByNameV2 does not fit",
            ),
            (
                r#""first_player_seat":2"#,
                r#""first_player_seat":null"#,
                "ConfirmedByNameV2 does not fit",
            ),
            (end, WATCHDOG, SUPERVISORS_OWN),
            (end, DEATH, SUPERVISORS_OWN),
            (end, WORKER_IO, SUPERVISORS_OWN),
            (r#""id":1,"dec"#, r#""id":0,"dec"#, "reply id 0"),
            (r#""id":1,"dec"#, r#""id":0,"id":1,"dec"#, "duplicate field"),
            (r#""id":1,"dec"#, r#""rule":1,"id":1,"dec"#, "unknown field"),
            (end, end_with_a_rule.as_str(), FORM),
        ];
        let counter = game_decision_counter();
        let play = |reply: &str| {
            counter.store(77, Ordering::Relaxed);
            supervise_kind(resets, HandRule::ByNameV2, 1, spec, caps, sampled, reply).1
        };
        assert_eq!(play(valid).unwrap(), *expected);
        assert_eq!(counter.load(Ordering::Relaxed), expected.decisions);

        let refuse = |reply: &str, reason: &str| {
            let error = play(reply).expect_err(reply);
            assert_eq!(error.kind(), io::ErrorKind::Other, "{error}: {reply}");
            assert!(error.to_string().contains(reason), "{error}: {reply}");
            assert_eq!(counter.load(Ordering::Relaxed), 77, "{reply}");
        };
        for (from, to, reason) in changes {
            assert_eq!(valid.matches(from).count(), 1, "{from}");
            refuse(&valid.replace(from, to), reason);
        }
        let no_reset = valid.replace(&format!(r#""reset":{CONFIRMED},"#), "");
        assert_ne!(no_reset, valid);
        refuse(&no_reset, EVIDENCE);
        let (_, attempt) = valid.split_once(r#""attempt":"#).unwrap();
        let legacy = attempt.strip_suffix('}').unwrap();
        refuse(legacy, "missing field `attempt`");
    }

    /// The checks of [`refuse_each_change`] on a uniform worker's reply,
    /// ordinary and sampled.
    #[test]
    fn a_by_name_reply_needs_the_evidence_of_its_own_attempt() {
        let decks = fixture_decks();
        let spec = fixture_spec(&decks);
        let mut expected = fixture_outcome();
        refuse_each_change(
            UNIFORM_RESETS,
            &spec,
            &CAPS,
            false,
            BY_NAME_REPLY,
            &expected,
        );
        expected.pilot_sample = Some(PilotSampleCounts {
            decisions: 3,
            offered_decisions_by_card: [(7, 2)].into(),
            ..PilotSampleCounts::default()
        });
        let sampled = BY_NAME_REPLY.replace(
            r#""pilot_sample":null"#,
            &format!(r#""pilot_sample":{SAMPLE}"#),
        );
        refuse_each_change(UNIFORM_RESETS, &spec, &CAPS, true, &sampled, &expected);
    }

    /// A pilot whose reset contradicts by-name play reports no status, so the
    /// worker ends without a reply.
    #[test]
    fn issue1342_contradicted_by_name_play_gets_no_reply() {
        struct Contradicted;
        impl GamePilot for Contradicted {
            fn play(&self, _: &AttemptSpec<'_>, _: &GameCaps) -> AttemptOutcome {
                fixture_outcome()
            }
        }
        impl ByNamePilot for Contradicted {
            fn play_by_name(
                &self,
                _: &AttemptSpec<'_>,
                _: &GameCaps,
                _: bool,
            ) -> Result<(AttemptOutcome, ByNameReset), String> {
                Err("fixture".to_owned())
            }
        }
        let decks = fixture_decks();
        let (line, _) = supervise(
            HandRule::ByNameV2,
            1,
            &fixture_spec(&decks),
            &CAPS,
            false,
            "",
        );
        let served = serve_one(HandRule::ByNameV2, &Contradicted, LAUNCH, &line);
        assert_eq!(served, (String::new(), Err("fixture".to_owned())));
    }

    /// Neither loop answers a line of the other rule or a field it does not
    /// know, and the by-name loop answers no other schema, profile or launch.
    /// A legacy supervisor refuses a by-name reply, one with an unknown field
    /// and one to another attempt.
    #[test]
    fn a_worker_serves_only_its_own_rule_and_launch() {
        use HandRule::{ByNameV2, Legacy};
        let decks = fixture_decks();
        let spec = fixture_spec(&decks);
        let line = |rule| supervise(rule, 1, &spec, &CAPS, false, "").0;
        let (legacy, by_name) = (line(Legacy), line(ByNameV2));
        let change = |line: &str, from: &str, to: &str| {
            assert_eq!(line.matches(from).count(), 1, "{from}: {line}");
            line.replace(from, to)
        };
        let unknown = |line: &str| change(line, r#"{"id""#, r#"{"rule":1,"id""#);
        let repeated = change(&by_name, r#""schema":"#, r#""schema":"cube","schema":"#);

        let pilot = Stub(fixture_outcome(), ByNameReset::ConfirmedByNameV2);
        let refuse = |rule, launch: &str, line: &str, reason: &str| {
            let (output, ended) = serve_one(rule, &pilot, launch, line);
            assert_eq!(output, "", "{line}");
            let error = ended.expect_err(line);
            assert!(error.contains(reason), "{error}: {line}");
        };
        refuse(Legacy, LAUNCH, &by_name, "unknown field");
        refuse(Legacy, LAUNCH, &unknown(&legacy), "unknown field");
        refuse(ByNameV2, LAUNCH, &legacy, "missing field `attempt`");
        refuse(ByNameV2, LAUNCH, &unknown(&by_name), "unknown field");
        refuse(
            ByNameV2,
            LAUNCH,
            &repeated,
            "not in the form that this side writes",
        );
        for (from, to) in [
            ("cube-attempt/v2", "cube-attempt/v1"),
            ("cube-hand/v2", "cube-hand/v1"),
            (r#"true,"launch""#, r#"false,"launch""#),
        ] {
            let other = change(&by_name, from, to);
            refuse(ByNameV2, LAUNCH, &other, "is no request to cube-pod-7-3");
        }
        refuse(
            ByNameV2,
            "cube-pod-7-2",
            &by_name,
            "is no request to cube-pod-7-2",
        );

        let other_id = change(LEGACY_REPLY, r#"{"id":0"#, r#"{"id":1"#);
        for (reply, reason) in [
            (BY_NAME_REPLY.to_owned(), "unknown field"),
            (unknown(LEGACY_REPLY), "unknown field"),
            (other_id, "unexpected attempt worker reply id 1"),
        ] {
            let (_, played) = supervise(Legacy, 0, &spec, &CAPS, false, &reply);
            let error = played.expect_err(&reply);
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn each_uniform_flag_fixes_a_transport_and_a_rule() {
        for (flag, typed, rule) in [
            ("--attempt-worker", false, HandRule::Legacy),
            ("--typed-attempt-worker", true, HandRule::Legacy),
            ("--by-name-attempt-worker", false, HandRule::ByNameV2),
            ("--typed-by-name-attempt-worker", true, HandRule::ByNameV2),
        ] {
            assert_eq!(uniform_flag(typed, rule), flag);
            assert_eq!(uniform_worker(flag), Some((typed, rule)));
        }
        assert_eq!(uniform_worker("--by-name"), None);
        let refused = run_worker("progress".into(), POLL, "--by-name");
        assert_eq!(refused.unwrap_err(), "the flag names no uniform worker");
    }

    /// Two 40-card decks of Vintage Cube cards and one basic land each.
    fn cube_decks() -> [Deck; 2] {
        let list = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../data/cube_v1/mtgo_vintage_cube_20261007.json");
        let list = std::fs::read_to_string(list).unwrap();
        let cube = CubePool::from_json_texts(&list, "{}", None).unwrap();
        let basics = basic_land_ids().unwrap();
        [0usize, 1].map(|side| {
            let mut cards = cube.ids()[side * 23..(side + 1) * 23].to_vec();
            cards.extend([basics[side]; 17]);
            canonical_deck(&cards)
        })
    }

    /// The real by-name loop, on both transports, plays Cube decks as the
    /// pilot does in process, and the supervisor accepts its evidence.
    #[test]
    fn the_by_name_worker_proves_its_rule_on_cube_decks() {
        fn prove<P: GamePilot + ByNamePilot>(pilot: &P) {
            let decks = cube_decks();
            let spec = fixture_spec(&decks);
            let caps = GameCaps {
                max_decisions: 30,
                ..GameCaps::default()
            };
            for sampled in [false, true] {
                let by_name =
                    |reply: &str| supervise(HandRule::ByNameV2, 5, &spec, &caps, sampled, reply);
                let (line, _) = by_name("");
                let (reply, ended) = serve_one(HandRule::ByNameV2, pilot, LAUNCH, &line);
                ended.unwrap();
                let played = by_name(&reply).1.unwrap();
                assert!(played.decisions > 0, "{played:?}");
                assert_eq!(
                    (played, ByNameReset::ConfirmedByNameV2),
                    pilot.play_by_name(&spec, &caps, sampled).unwrap()
                );
            }
        }
        on_worker_stack(|| {
            prove(&UniformPilot);
            prove(&TypedUniformPilot);
            Ok(())
        })
        .unwrap();
    }

    /// [`run_worker`] in a real process, once for each flag: this test starts
    /// its own binary again with the worker's arguments, which the test
    /// harness takes for the names of more tests.
    #[test]
    fn run_worker_serves_the_rule_of_its_flag() {
        const TEST: &str = "worker::tests::run_worker_serves_the_rule_of_its_flag";
        let args: Vec<String> = std::env::args().collect();
        if let [.., flag, progress, interval] = args.as_slice() {
            if uniform_worker(flag).is_some() {
                let interval = Duration::from_millis(interval.parse().unwrap());
                run_worker(progress.into(), interval, flag).unwrap();
                return;
            }
        }
        let decks = cube_decks();
        let spec = fixture_spec(&decks);
        let caps = GameCaps {
            max_decisions: 30,
            ..GameCaps::default()
        };
        let limit = Duration::from_secs(60);
        for flag in [FLAG, TYPED_FLAG, BY_NAME_FLAG, TYPED_BY_NAME_FLAG] {
            let (_, rule) = uniform_worker(flag).unwrap();
            let mut command = Command::new(std::env::current_exe().unwrap());
            // With one thread, the harness would put the test's name in front
            // of the first reply.
            command.args(["--exact", TEST, "--test-threads=2", "--"]);
            let mut worker =
                AttemptWorker::launch(limit, command, flag, rule, UNIFORM_RESETS).unwrap();
            // The harness is the first to write to the worker's output.
            let deadline = Instant::now() + limit;
            let announced = |line: io::Result<String>| line.unwrap().starts_with("running");
            while !announced(receive_by(&worker.replies, deadline).unwrap()) {}
            let played = worker.play(&spec, &caps, limit, false).unwrap();
            assert!(played.decisions > 0, "{flag}: {played:?}");
            assert!(!is_watchdog_end(&played.end), "{flag}: {played:?}");
        }
    }

    /// A scripted worker of either rule. Its first seat wins every game, whose
    /// reason names the worker's flag and launch. If it is given a file, each
    /// by-name reply repeats the reset kept there, that of the first attempt.
    const PEER: &str = r#"
import json, pathlib, sys
kept, flag, progress = sys.argv[1:4]
launch = pathlib.Path(progress).parent.name
for line in sys.stdin:
    request = json.loads(line)
    attempt = request.get("attempt", request)
    first = attempt["seats"][0]
    reply = {"id": attempt["id"], "decisions": 1, "physical_decisions": None,
             "policy_steps": None, "end": {"kind": "natural", "winner_seat": first,
             "reason": f"{flag} {launch}"}, "last_action_source": None,
             "first_player_seat": first, "last_acting_seat": first, "pilot_sample": None}
    if "launch" in request:
        reset = {"hand_departures_by_name_v1": False, "hand_knowledge_by_name_v2": True,
                 "id": attempt["id"], "launch": launch, "status": "confirmed_by_name_v2"}
        if kept:
            kept_reset = pathlib.Path(kept)
            if not kept_reset.exists():
                kept_reset.write_text(json.dumps(reset), encoding="ascii")
            reset = json.loads(kept_reset.read_text(encoding="ascii"))
        reply = {"cube_hand_profile": "cube-hand/v2", "hand_knowledge_by_name_v2": True,
                 "reset": reset, "schema": "cube-attempt/v2", "attempt": reply}
    print(json.dumps(reply, separators=(",", ":")), flush=True)
"#;

    fn honest_peer() -> Command {
        let mut command = python();
        command.args(["-u", "-c", PEER, ""]);
        command
    }

    static REPEATING_LAUNCHES: AtomicU64 = AtomicU64::new(0);

    fn first_reset() -> PathBuf {
        std::env::temp_dir().join(format!("cube-first-reset-{}.json", std::process::id()))
    }

    /// A [`PEER`] that repeats the first reset, also in a later launch.
    fn repeating_peer() -> Command {
        REPEATING_LAUNCHES.fetch_add(1, Ordering::Relaxed);
        let mut command = python();
        command.args(["-u", "-c", PEER]).arg(first_reset());
        command
    }

    /// Evidence that was once valid proves nothing later: neither that of an
    /// earlier attempt of the same worker, nor that of an older launch at the
    /// same ID. The worker is killed, the plan returns the refusal as its I/O
    /// error, and no attempt is retried.
    #[test]
    fn repeated_reset_evidence_stops_the_plan() {
        let pilot = SupervisedUniformPilot {
            typed: false,
            rule: HandRule::ByNameV2,
            limit: Duration::from_secs(60),
            worker_command: Some(repeating_peer),
        };
        let plan = |games: u32| ReadPlan {
            pod_use: PodUse::Test,
            namespace: "test".to_owned(),
            run: "repeated-evidence".to_owned(),
            pod_index: 0,
            seeds: PodSeeds::for_read(1, 2, None, "test", "test"),
            pins: Default::default(),
            pilot: PilotInfo::uniform(),
            caps: PodCaps {
                watchdog_seconds: 60,
                ..PodCaps::read_a2()
            },
            chairs: Vec::new(),
            decks: (0..2)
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
                .collect(),
            games: (0..games)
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
                .collect(),
            paired_builds: Vec::new(),
        };
        let refused = |games: u32, launches: u64, attempt: u64| {
            let result = run_read_plan(&plan(games), &pilot, 1);
            let Err(PodRunnerError::Io(message)) = &result else {
                panic!("{result:?}");
            };
            let reason = format!("is no reset evidence of attempt {attempt} of cube-pod-");
            assert!(message.contains(&reason), "{message}");
            assert!(message.contains("it was killed"), "{message}");
            assert_eq!(REPEATING_LAUNCHES.load(Ordering::Relaxed), launches);
            assert!(
                gone_within(failure_pid(message), Duration::from_secs(10)),
                "{message}"
            );
        };
        // The second attempt of one worker repeats the first one's reset.
        let _ = std::fs::remove_file(first_reset());
        refused(2, 1, 1);

        // A launch completes its only game, then another repeats its reset.
        std::fs::remove_file(first_reset()).unwrap();
        let record = run_read_plan(&plan(1), &pilot, 1).unwrap();
        assert_eq!(record.games[0].scores, Some([1, -1]));
        refused(1, 3, 0);
        std::fs::remove_file(first_reset()).unwrap();
    }

    /// A thread keeps its worker for attempts of the same transport and rule,
    /// and starts another when either changes.
    #[test]
    fn a_worker_is_reused_only_for_its_transport_and_rule() {
        let deck = canonical_deck(&[0; 40]);
        let served_by = |typed: bool, rule: HandRule| {
            let pilot = SupervisedUniformPilot {
                typed,
                rule,
                limit: Duration::from_secs(60),
                worker_command: Some(honest_peer),
            };
            let outcome = pilot.play(&spec_for(&deck), &GameCaps::default());
            let GameEnd::Natural { reason, .. } = &outcome.end else {
                panic!("{outcome:?}");
            };
            let (flag, launch) = reason.split_once(' ').unwrap();
            assert_eq!(flag, uniform_flag(typed, rule));
            launch.to_owned()
        };
        let mut launches = Vec::new();
        for (typed, rule) in [
            (false, HandRule::Legacy),
            (true, HandRule::Legacy),
            (true, HandRule::ByNameV2),
            (false, HandRule::ByNameV2),
            (false, HandRule::Legacy),
        ] {
            let launch = served_by(typed, rule);
            assert_eq!(served_by(typed, rule), launch, "{typed} {rule:?}");
            assert!(!launches.contains(&launch), "{typed} {rule:?}: {launch}");
            launches.push(launch);
        }
    }
}
