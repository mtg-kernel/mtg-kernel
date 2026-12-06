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
//! A worker that refuses, loads another pilot or exits during startup is an I/O
//! failure, which stops the batch without a game record. A worker that exits
//! during a game is a process death (D11.9 item 1). Startup is outside the game
//! watchdog; the supervisor waits at most one watchdog period for the answer.

use super::worker::{self, play_in_slot, AttemptWorker};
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
use std::time::Duration;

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
    limit: Duration,
    binding: D9Binding,
    #[cfg(test)]
    pub(super) worker_command: Option<Box<dyn Fn() -> Command + Send + Sync>>,
}

impl SupervisedD9Pilot {
    pub(super) fn new(limit: Duration, binding: D9Binding) -> Self {
        Self {
            limit,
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

    fn launch(&self) -> io::Result<AttemptWorker> {
        let mut worker = AttemptWorker::launch(self.limit, self.command()?, D9_FLAG)?;
        worker.send(&D9Init {
            config: self.binding.config.clone(),
            export: self.binding.export.clone(),
        })?;
        let line = match worker.replies.recv_timeout(self.limit) {
            Ok(line) => line?,
            Err(RecvTimeoutError::Timeout) => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the D9 worker did not load its pilot within the watchdog period",
                ))
            }
            Err(RecvTimeoutError::Disconnected) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the D9 worker exited before loading its pilot",
                ))
            }
        };
        match serde_json::from_str::<D9Hello>(&line).map_err(io::Error::other)? {
            D9Hello::Ready { pin, config_sha256 }
                if pin == self.binding.config.pin
                    && config_sha256 == self.binding.config_sha256 =>
            {
                Ok(worker)
            }
            D9Hello::Ready { .. } => Err(io::Error::other(
                "the D9 worker loaded another pilot than its certified binding",
            )),
            D9Hello::Refused(reason) => Err(io::Error::other(format!(
                "the D9 worker refused its binding: {reason}"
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
            let outcome = play_in_slot(
                &mut slot,
                || self.launch(),
                spec,
                caps,
                self.limit,
                sample_pilot_path,
            );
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
}
