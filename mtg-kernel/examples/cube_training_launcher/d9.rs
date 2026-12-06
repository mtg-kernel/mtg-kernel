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
//! Startup has its own bound and never counts against the game watchdog: the
//! pod runner readies the worker (`GamePilot::prepare_attempt`) before it starts
//! watching the game, so a slow load cannot turn a decision-zero refusal into a
//! watchdog stop. One startup deadline covers the init write, the answer and
//! any wait for the worker to exit; no startup step waits without bound.
//! - A worker that refuses, loads another pilot or answers unreadably is an
//!   I/O failure, which stops the batch without a game record.
//! - A worker still alive at the deadline is killed and reaped, and is an I/O
//!   failure too, so no process is left behind.
//! - A worker that dies, before it is ready or during a game, is a process
//!   death (D11.9 item 1). A reply cut off mid-line or mid-character counts
//!   as a death (`worker.rs`).

use super::worker::{self, play_on_worker, AttemptWorker};
use super::Fallible;
use mtg_kernel::cube_draft_v1::GameCaps;
use mtg_kernel::cube_pilot_adapter_v1::{
    load_certified_pilot, D9AdapterError, D9ExportV1, D9PilotConfig, FastSessionCollector,
};
use mtg_kernel::cube_seat_v1::{AttemptOutcome, AttemptSpec, GamePilot};
use mtg_kernel::cube_training_driver_v1::{PilotPin, TrainingDriverError};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

pub(super) const D9_FLAG: &str = "--d9-attempt-worker";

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

/// Worker process entry for [`D9_FLAG`].
pub(super) fn run_d9_worker(path: PathBuf, interval: Duration) -> Fallible<()> {
    worker::on_worker_stack(move || {
        serve_d9(
            &path,
            interval,
            worker::stdin_lines(),
            &mut io::stdout().lock(),
        )
    })
}

/// Reads the init line, loads and verifies the pilot, answers, then plays
/// attempt requests.
pub(super) fn serve_d9(
    path: &Path,
    interval: Duration,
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
            worker::serve(path, interval, &pilot, requests, output)
        }
        Err(reason) => {
            worker::write_line(output, &D9Hello::Refused(reason.clone()))?;
            Err(format!("the D9 worker refused its binding: {reason}"))
        }
    }
}

thread_local! {
    static D9_WORKER: RefCell<Option<(String, AttemptWorker)>> = const { RefCell::new(None) };
}

/// The certified D9 pilot, played in supervised attempt workers.
pub(super) struct SupervisedD9Pilot {
    /// The game watchdog the worker's attempts run under.
    limit: Duration,
    /// Startup's own bound: launch, load and certification until the worker is
    /// ready. It never counts against the game watchdog.
    pub(super) startup_limit: Duration,
    binding: D9Binding,
    #[cfg(test)]
    pub(super) worker_command: Option<Box<dyn Fn() -> Command + Send + Sync>>,
}

fn io_failure(message: impl Into<String>) -> Box<AttemptOutcome> {
    Box::new(worker::worker_failure(
        mtg_kernel::cube_pod_runner_v1::ATTEMPT_WORKER_IO,
        message.into(),
    ))
}

/// Writes one line to `worker` by `deadline`. A worker that never takes its
/// input cannot hold startup: at the deadline it is killed, which ends the
/// write, and the write fails as timed out.
fn send_by(
    worker: &mut AttemptWorker,
    value: &impl Serialize,
    deadline: Instant,
) -> io::Result<()> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    let input = &mut worker.input;
    let child = &mut worker.child;
    std::thread::scope(|scope| {
        let (done, wait) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let _ = done.send(input.write_all(&line).and_then(|()| input.flush()));
        });
        match wait.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(written) => written,
            Err(_) => {
                let _ = child.kill();
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the D9 worker did not take its init line within its startup bound",
                ))
            }
        }
    })
}

impl SupervisedD9Pilot {
    /// Startup has a bound of one watchdog period, separate from the game's.
    pub(super) fn new(limit: Duration, binding: D9Binding) -> Self {
        Self {
            limit,
            startup_limit: limit,
            binding,
            #[cfg(test)]
            worker_command: None,
        }
    }

    fn command(&self) -> io::Result<Command> {
        #[cfg(test)]
        if let Some(command) = &self.worker_command {
            return Ok(command());
        }
        Ok(Command::new(std::env::current_exe()?))
    }

    /// Starts a worker and waits until it is ready with the certified pilot,
    /// all within one startup deadline: the init write, the answer and any
    /// wait for the worker to exit. The failures are typed:
    /// - a worker that ends its output before it is ready (mid-line or
    ///   mid-character included) and exits by the deadline is a process death,
    ///   with its exit status;
    /// - a worker still alive at the deadline is killed and reaped and is an
    ///   I/O failure, whether it never took its init line, never answered, or
    ///   ended its output and lingered;
    /// - a refusal, another pilot, an unreadable answer or a failed spawn is an
    ///   I/O failure.
    fn start(&self) -> Result<AttemptWorker, Box<AttemptOutcome>> {
        let deadline = Instant::now() + self.startup_limit;
        let command = self
            .command()
            .map_err(|error| io_failure(error.to_string()))?;
        let mut worker = AttemptWorker::launch(self.limit, command, D9_FLAG)
            .map_err(|error| io_failure(error.to_string()))?;
        let pid = worker.child.id();
        let init = D9Init {
            config: self.binding.config.clone(),
            export: self.binding.export.clone(),
        };
        match send_by(&mut worker, &init, deadline) {
            Ok(()) => {}
            // `send_by` has killed it; dropping the worker reaps it.
            Err(error) if error.kind() == io::ErrorKind::TimedOut => {
                return Err(io_failure(format!("pid {pid}: {error}; it was killed")))
            }
            Err(error) => return Err(Box::new(worker::worker_failed_by(worker, error, deadline))),
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let line = match worker.replies.recv_timeout(remaining) {
            Ok(Ok(line)) => line,
            Ok(Err(error)) => {
                return Err(Box::new(worker::worker_failed_by(worker, error, deadline)))
            }
            // An exited worker keeps its exit status; a live one is killed and
            // reaped when it is dropped.
            Err(RecvTimeoutError::Timeout) => {
                return Err(Box::new(worker::worker_failed_by(
                    worker,
                    io::Error::new(
                        io::ErrorKind::TimedOut,
                        "the D9 worker was not ready within its startup bound and was killed",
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
            Ok(D9Hello::Ready { .. }) => Err(io_failure(
                "the D9 worker loaded another pilot than its certified binding",
            )),
            Ok(D9Hello::Refused(reason)) => Err(io_failure(format!(
                "the D9 worker refused its binding: {reason}"
            ))),
            Err(error) => Err(io_failure(format!(
                "the D9 worker's startup answer is unreadable: {error}"
            ))),
        }
    }

    fn play_inner(
        &self,
        spec: &AttemptSpec<'_>,
        caps: &GameCaps,
        sample_pilot_path: bool,
    ) -> AttemptOutcome {
        D9_WORKER.with_borrow_mut(|held| {
            let key = &self.binding.config_sha256;
            let mut slot = held
                .take()
                .filter(|(held_key, _)| held_key == key)
                .map(|(_, worker)| worker);
            // Normally `prepare_attempt` has started it, outside the game watchdog.
            if slot.is_none() {
                match self.start() {
                    Ok(worker) => slot = Some(worker),
                    Err(failure) => return *failure,
                }
            }
            let outcome = play_on_worker(&mut slot, spec, caps, self.limit, sample_pilot_path);
            *held = slot.map(|worker| (key.clone(), worker));
            outcome
        })
    }
}

impl GamePilot for SupervisedD9Pilot {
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
            let key = &self.binding.config_sha256;
            if held.as_ref().is_some_and(|(held_key, _)| held_key == key) {
                return None;
            }
            *held = None;
            match self.start() {
                Ok(worker) => {
                    *held = Some((key.clone(), worker));
                    None
                }
                Err(failure) => Some(*failure),
            }
        })
    }
}
