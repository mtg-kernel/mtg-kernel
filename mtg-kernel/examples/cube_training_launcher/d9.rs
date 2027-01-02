//! D9 learned pilot in supervised attempt workers (M5 PR3; D11.3, M4 sections
//! 2 and 5, lead ruling 2).
//!
//! The supervisor never plays a checkpoint pilot in process. It certifies P1's
//! export binding once ([`D9Binding::certify`]: M2's loader must load exactly the
//! certified pin under the certified config), and each attempt worker repeats
//! that load before its first game:
//! 1. the supervisor starts `--d9-attempt-worker PROGRESS INTERVAL_MS` and writes
//!    one init line, `{"config": D9PilotConfig, "export": D9ExportV1}`;
//! 2. the worker loads the export through M2's collector and answers
//!    `{"ready": {"pin": <loaded pin>, "config_sha256": <canonical digest>}}`, or
//!    `{"refused": "<reason>"}` and exits;
//! 3. the supervisor accepts only the certified pin and config digest, then
//!    sends ordinary attempt requests (`worker.rs`).
//!
//! `--d9-by-name-attempt-worker` starts the same worker under the by-name hand
//! rule. Its init line and answer are the same, its requests and replies are
//! those of a by-name uniform worker (`worker.rs`), and each reply proves what
//! its own reset selected. Nothing selects it yet ([`SupervisedD9Pilot::new`]).
//!
//! Startup has its own bound and never counts against the game watchdog: the
//! pod runner readies the worker (`GamePilot::prepare_attempt`) before it starts
//! watching the game, so a slow load cannot turn a decision-zero refusal into a
//! watchdog stop. One startup deadline covers the init write, the answer and
//! any wait for the worker to exit. Nothing received at or after it counts as
//! success, and no cleanup runs inside it, reaping included: a kill is never
//! waited for, and the sweeper reaps the process (lead rulings, 12-06 14:55Z
//! and 15:06Z). So startup returns by `startup_limit` even when a descendant
//! of the worker holds its pipes: the pipe threads are abandoned, never joined
//! (lead ruling, 12-06 14:16Z).
//! - A worker that refuses, loads another pilot or answers unreadably is an
//!   I/O failure, which stops the batch without a game record.
//! - A worker still alive at the deadline is killed, and is an I/O failure
//!   too. An exit observed first is a death, and a kill that fails is named in
//!   the failure.
//! - A worker that dies, before it is ready or during a game, is a process
//!   death (D11.9 item 1). A reply cut off mid-line or mid-character counts
//!   as a death (`worker.rs`).

use super::worker::{self, play_on_worker, AttemptWorker};
use super::Fallible;
use mtg_kernel::cube_draft_v1::GameCaps;
use mtg_kernel::cube_pilot_adapter_v1::{
    load_certified_pilot, D9AdapterError, D9ExportV1, D9PilotConfig, FastSessionCollector,
};
use mtg_kernel::cube_seat_v1::{AttemptOutcome, AttemptSpec, ByNameReset, GamePilot, HandRule};
use mtg_kernel::cube_training_driver_v1::{PilotPin, TrainingDriverError};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

const D9_FLAG: &str = "--d9-attempt-worker";
const D9_BY_NAME_FLAG: &str = "--d9-by-name-attempt-worker";

/// What a by-name reset of a D9 worker can select. A deal over the work bound
/// fails that reset, so it never reports [`ByNameReset::OpeningWorkBound`].
pub(super) const D9_RESETS: &[ByNameReset] =
    &[ByNameReset::ConfirmedByNameV2, ByNameReset::Unconfirmed];

/// The flag of the D9 worker with this hand rule.
fn d9_flag(rule: HandRule) -> &'static str {
    match rule {
        HandRule::Legacy => D9_FLAG,
        HandRule::ByNameV2 => D9_BY_NAME_FLAG,
    }
}

/// The hand rule that `flag` fixes for a D9 worker, if it is one's flag.
pub(super) fn d9_worker(flag: &str) -> Option<HandRule> {
    [HandRule::Legacy, HandRule::ByNameV2]
        .into_iter()
        .find(|&rule| d9_flag(rule) == flag)
}

/// The supervisor's first line to a D9 worker.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct D9Init {
    config: D9PilotConfig,
    export: D9ExportV1,
}

/// The worker's answer to its init line.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
enum D9Hello {
    Ready {
        pin: PilotPin,
        config_sha256: String,
    },
    Refused(String),
}

/// A certified export binding verified in this process.
#[derive(Clone, Debug)]
pub(super) struct D9Binding {
    config: D9PilotConfig,
    export: D9ExportV1,
    config_sha256: String,
}

impl D9Binding {
    /// Tests: a binding that skips certification, for supervisor tests whose
    /// scripted workers never load it.
    #[cfg(test)]
    pub(super) fn unchecked_for_test(config: D9PilotConfig, export: D9ExportV1) -> Self {
        let config_sha256 = config.canonical_sha256().expect("config digest");
        Self {
            config,
            export,
            config_sha256,
        }
    }

    /// Ruling 2 and D11.3 item 1: M2's loader must load exactly `config.pin`
    /// from `export`, under M3's positive-zero keep offset. The loaded pilot is
    /// dropped; workers load their own.
    pub(super) fn certify(
        config: D9PilotConfig,
        export: D9ExportV1,
    ) -> Result<Self, D9AdapterError> {
        let config_sha256 = config.canonical_sha256()?;
        load_certified_pilot(config.clone(), &export)?;
        Ok(Self {
            config,
            export,
            config_sha256,
        })
    }

    /// The driver's load: the requested pin and config are the certified ones,
    /// field for field.
    pub(super) fn check_load(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<(), TrainingDriverError> {
        config.validate_m3_release()?;
        if &config.pin != pin || config != &self.config {
            return Err(TrainingDriverError::Invalid(
                "the checkpoint pilot's pin or D9PilotConfig differs from its certified export"
                    .to_owned(),
            ));
        }
        Ok(())
    }
}

/// Worker process entry for the flag of `rule` ([`d9_worker`]).
pub(super) fn run_d9_worker(path: PathBuf, interval: Duration, rule: HandRule) -> Fallible<()> {
    worker::on_worker_stack(move || {
        serve_d9(
            &path,
            interval,
            rule,
            worker::stdin_lines()?,
            &mut io::stdout().lock(),
        )
    })
}

/// Reads the init line, loads and verifies the pilot, answers, then plays
/// attempt requests under `rule`.
pub(super) fn serve_d9(
    path: &Path,
    interval: Duration,
    rule: HandRule,
    requests: Receiver<io::Result<String>>,
    output: &mut dyn Write,
) -> Fallible<()> {
    let init = requests
        .recv()
        .map_err(|_| "the D9 worker received no binding".to_owned())?
        .map_err(|error| error.to_string())?;
    let loaded = serde_json::from_str::<D9Init>(&init)
        .map_err(|error| error.to_string())
        .and_then(|init| {
            let config_sha256 = init
                .config
                .canonical_sha256()
                .map_err(|error| error.to_string())?;
            let pilot = load_certified_pilot(init.config, &init.export)
                .map_err(|error| error.to_string())?;
            Ok((pilot, config_sha256))
        });
    match loaded {
        Ok((pilot, config_sha256)) => {
            worker::write_line(
                output,
                &D9Hello::Ready {
                    pin: pilot.collector().pin().clone(),
                    config_sha256,
                },
            )?;
            match rule {
                HandRule::Legacy => worker::serve(path, interval, &pilot, requests, output),
                HandRule::ByNameV2 => {
                    worker::serve_by_name(path, interval, &pilot, requests, output)
                }
            }
        }
        Err(reason) => {
            worker::write_line(output, &D9Hello::Refused(reason.clone()))?;
            Err(format!("the D9 worker refused its binding: {reason}"))
        }
    }
}

/// What a held worker was started for: a certified config's digest and a hand
/// rule.
type WorkerKey = (String, HandRule);

thread_local! {
    static D9_WORKER: RefCell<Option<(WorkerKey, AttemptWorker)>> = const { RefCell::new(None) };
}

/// The certified D9 pilot, played in supervised attempt workers.
pub(super) struct SupervisedD9Pilot {
    /// The game watchdog the worker's attempts run under.
    limit: Duration,
    /// Startup's own bound: launch, load and certification until the worker is
    /// ready. It never counts against the game watchdog, and a kill at its end
    /// is not waited for.
    pub(super) startup_limit: Duration,
    binding: D9Binding,
    rule: HandRule,
    #[cfg(test)]
    pub(super) worker_command: Option<Box<dyn Fn() -> Command + Send + Sync>>,
}

fn io_failure(message: impl Into<String>) -> Box<AttemptOutcome> {
    Box::new(worker::worker_failure(
        mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
        message.into(),
    ))
}

/// A worker that answered but cannot be used is retired (killed, without a
/// wait; the sweeper reaps it) and is an I/O failure, naming a kill that
/// failed.
fn rejected(mut worker: AttemptWorker, message: String) -> Box<AttemptOutcome> {
    match worker.retire() {
        worker::Retired::Exited(_) | worker::Retired::Killed => io_failure(message),
        retired => io_failure(format!("{message}; {}", retired.describe())),
    }
}

impl SupervisedD9Pilot {
    /// Startup has a bound of one watchdog period, separate from the game's.
    /// `rule` is the hand rule every attempt must play. No command line
    /// selects [`HandRule::ByNameV2`], and no caller passes it yet: by-name
    /// pods can't be stored (#1342).
    pub(super) fn new(limit: Duration, binding: D9Binding, rule: HandRule) -> Self {
        Self {
            limit,
            startup_limit: limit,
            binding,
            rule,
            #[cfg(test)]
            worker_command: None,
        }
    }

    fn key(&self) -> WorkerKey {
        (self.binding.config_sha256.clone(), self.rule)
    }

    fn command(&self) -> io::Result<Command> {
        #[cfg(test)]
        if let Some(command) = &self.worker_command {
            return Ok(command());
        }
        Ok(Command::new(std::env::current_exe()?))
    }

    /// Starts a worker and waits until it is ready with the certified pilot.
    /// One startup deadline covers the init write, the answer and any wait for
    /// the worker to exit; a kill is never waited for. An acknowledgement or
    /// answer received at or after the deadline is a timeout, never success
    /// (`worker::receive_by`). Pipe threads are abandoned, never joined, so a
    /// descendant holding a pipe cannot extend startup. The failures are typed
    /// (`worker_failed_by`):
    /// - an exit observed before any kill is a process death, with its
    ///   status: a worker that ends its output before it is ready (mid-line or
    ///   mid-character included) and exits by the deadline, or one that has
    ///   exited by the time its init write or answer times out;
    /// - a worker still alive at the deadline is killed and is an I/O
    ///   failure, whether it never took its init line, never answered, or
    ///   ended its output and lingered. A kill that fails is named, and the
    ///   sweeper reaps a killed worker;
    /// - a refusal, another pilot, an unreadable answer or a failed launch is
    ///   an I/O failure.
    fn start(&self) -> Result<AttemptWorker, Box<AttemptOutcome>> {
        let deadline = Instant::now() + self.startup_limit;
        let command = self
            .command()
            .map_err(|error| io_failure(error.to_string()))?;
        let flag = d9_flag(self.rule);
        let mut worker = AttemptWorker::launch(self.limit, command, flag, self.rule, D9_RESETS)
            .map_err(|error| io_failure(error.to_string()))?;
        let init = D9Init {
            config: self.binding.config.clone(),
            export: self.binding.export.clone(),
        };
        if let Err(error) = worker.send_by(&init, deadline) {
            let error = if error.kind() == io::ErrorKind::TimedOut {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the D9 worker did not take its init line within its startup bound",
                )
            } else {
                error
            };
            return Err(Box::new(worker::worker_failed_by(worker, error, deadline)));
        }
        // An answer received at or after the deadline, even one already
        // queued, is the startup timeout, never Ready (lead ruling, 12-06
        // 14:55Z).
        let line = match worker::receive_by(&worker.replies, deadline) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                return Err(Box::new(worker::worker_failed_by(worker, error, deadline)))
            }
            Err(RecvTimeoutError::Timeout) => {
                return Err(Box::new(worker::worker_failed_by(
                    worker,
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the D9 worker was not ready within its startup bound",
                    ),
                    deadline,
                )))
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Box::new(worker::worker_failed_by(
                    worker,
                    io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the D9 worker closed its output before it was ready",
                    ),
                    deadline,
                )))
            }
        };
        match serde_json::from_str::<D9Hello>(&line) {
            Ok(D9Hello::Ready { pin, config_sha256 })
                if pin == self.binding.config.pin
                    && config_sha256 == self.binding.config_sha256 =>
            {
                Ok(worker)
            }
            Ok(D9Hello::Ready { .. }) => Err(rejected(
                worker,
                "the D9 worker loaded another pilot than its certified binding".to_owned(),
            )),
            Ok(D9Hello::Refused(reason)) => Err(rejected(
                worker,
                format!("the D9 worker refused its binding: {reason}"),
            )),
            Err(error) => Err(rejected(
                worker,
                format!("the D9 worker's startup answer is unreadable: {error}"),
            )),
        }
    }

    fn play_inner(
        &self,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sample_pilot_path: bool,
    ) -> AttemptOutcome {
        D9_WORKER.with_borrow_mut(|held| {
            let key = self.key();
            let mut slot = held
                .take()
                .filter(|(held_key, _)| *held_key == key)
                .map(|(_, worker)| worker);
            // Normally `prepare_attempt` has started it, outside the game watchdog.
            if slot.is_none() {
                match self.start() {
                    Ok(worker) => slot = Some(worker),
                    Err(failure) => return *failure,
                }
            }
            let outcome = play_on_worker(&mut slot, spec, caps, self.limit, sample_pilot_path);
            *held = slot.map(|worker| (key, worker));
            outcome
        })
    }
}

impl GamePilot for SupervisedD9Pilot {
    fn hand_rule(&self) -> HandRule {
        self.rule
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.play_inner(spec, caps, false)
    }

    fn play_sampled(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        self.play_inner(spec, caps, true)
    }

    /// The pod runner calls this before it starts the game watchdog, so a cold
    /// worker's startup counts only against its own bound.
    fn prepare_attempt(&self) -> Option<AttemptOutcome> {
        D9_WORKER.with_borrow_mut(|held| {
            let key = self.key();
            if held.as_ref().is_some_and(|(held_key, _)| *held_key == key) {
                return None;
            }
            *held = None;
            match self.start() {
                Ok(worker) => {
                    *held = Some((key, worker));
                    None
                }
                Err(failure) => Some(*failure),
            }
        })
    }
}
