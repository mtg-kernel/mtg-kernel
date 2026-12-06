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
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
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
/// engine call, so end of input exits this process.
pub(super) fn stdin_lines() -> Receiver<io::Result<String>> {
    let (input, requests) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if input.send(line).is_err() {
                return;
            }
        }
        std::process::exit(0);
    });
    requests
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
            stdin_lines(),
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
/// first error.
fn forward_frames(output: impl io::Read, send: mpsc::Sender<io::Result<String>>) {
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

/// A supervised attempt subprocess and its line protocol.
pub(super) struct AttemptWorker {
    pub(super) child: Child,
    pub(super) input: ChildStdin,
    /// Newline-terminated reply lines (`forward_frames`); the reader stops at
    /// the first read error or unterminated line.
    pub(super) replies: Receiver<io::Result<String>>,
    directory: PathBuf,
    next_id: u64,
}

impl AttemptWorker {
    pub(super) fn launch(limit: Duration, mut command: Command, flag: &str) -> io::Result<Self> {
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
        std::thread::spawn(move || forward_frames(output, send));
        Ok(Self {
            child,
            input,
            replies,
            directory,
            next_id: 0,
        })
    }

    pub(super) fn send(&mut self, value: &impl Serialize) -> io::Result<()> {
        serde_json::to_writer(&mut self.input, value)?;
        writeln!(self.input)?;
        self.input.flush()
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
        self.send(&Request {
            id,
            cards: spec.decks.map(|deck| deck.card_ids()),
            seats: spec.seats,
            episode: spec.episode,
            env_seed: spec.env_seed,
            action_seed: spec.action_seed,
            caps: *caps,
            sample_pilot_path,
        })?;
        let counter = game_decision_counter();
        let mut last_count = 0;
        let mut seen_at = Instant::now();
        let live = self.directory.join("progress.live");
        loop {
            match self.replies.recv_timeout(POLL.min(limit / 4)) {
                Ok(line) => {
                    let reply: Reply = serde_json::from_str(&line?).map_err(io::Error::other)?;
                    if reply.id != id {
                        return Err(io::Error::other(format!(
                            "unexpected attempt worker reply id {}",
                            reply.id
                        )));
                    }
                    counter.store(reply.decisions, Ordering::Relaxed);
                    return Ok(reply.into_outcome());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "attempt process closed its output",
                    ))
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            let count = std::fs::read_to_string(&live)
                .ok()
                .and_then(|sample| {
                    let (attempt, count) = sample.split_once(' ')?;
                    (attempt.parse::<u64>().ok()? == id).then(|| count.parse::<u64>().ok())?
                })
                .unwrap_or(last_count);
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
        }
    }
}

impl Drop for AttemptWorker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.directory);
    }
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
/// worker failure retires the worker; a failure is typed by
/// [`worker_failed_by`], which waits at most `EXIT_GRACE` (or the watchdog
/// period, if shorter) for the worker to exit.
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
        Ok(outcome) => {
            if mtg_kernel::cube_pod_runner_v1::is_watchdog_end(&outcome.end) {
                *slot = None;
            }
            outcome
        }
        Err(error) => worker_failed_by(
            slot.take().expect("started attempt worker"),
            error,
            Instant::now() + limit.min(EXIT_GRACE),
        ),
    }
}

/// How long a worker whose output has ended may take to exit.
const EXIT_GRACE: Duration = Duration::from_secs(30);
const EXIT_POLL: Duration = Duration::from_millis(20);

/// The typed failure of a worker whose protocol failed with `error`, deciding
/// by `deadline` and never waiting past it:
/// - a worker that has exited is a process death, with its exit status;
/// - after end of output (a reply cut off mid-line or mid-character, or a
///   failed read), a broken pipe or an undecodable line, the worker is given
///   until `deadline` to exit, since the end can arrive just before it becomes
///   waitable. A worker still alive then is killed and reaped, and is an I/O
///   failure, so it can never hold the pod;
/// - any other failure of a live worker is an I/O failure.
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
    let status = loop {
        match worker.child.try_wait() {
            Ok(None) if ended && Instant::now() < deadline => std::thread::sleep(EXIT_POLL),
            status => break status,
        }
    };
    match status {
        Ok(Some(status)) => worker_failure(
            mtg_kernel::cube_pod_runner_v1::ATTEMPT_PROCESS_DEATH,
            format!("pid {pid}, {status}, {error}"),
        ),
        Ok(None) if ended => {
            let _ = worker.child.kill();
            let _ = worker.child.wait();
            worker_failure(
                mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
                format!("pid {pid}: {error}; it did not exit in time and was killed"),
            )
        }
        Ok(None) => worker_failure(
            mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
            format!("pid {pid}: {error}"),
        ),
        Err(wait) => worker_failure(
            mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
            format!("pid {pid}: {error}, wait failed: {wait}"),
        ),
    }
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
            assert!(message.contains("43"), "{message}");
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
    /// cannot hold the pod. It is killed and reaped within its bound and is an
    /// I/O failure; the supervisor used to wait for its exit without limit.
    #[test]
    fn a_worker_that_closes_its_output_and_lives_is_killed_in_time() {
        let (done, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let pilot = SupervisedUniformPilot {
                typed: false,
                limit: Duration::from_secs(2),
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
            let _ = done.send(pilot.play(&spec, &GameCaps::default()));
        });
        let outcome = outcome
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
        assert!(!process_alive(failure_pid(message)), "{message}");
    }
}
