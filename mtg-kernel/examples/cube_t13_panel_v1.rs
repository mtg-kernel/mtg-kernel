//! Subprocess supervision for the measurement-only Cube T13 panel.

use mtg_kernel::cube_worker_liveness_v1::{check_watchdog, LIVENESS};
use mtg_kernel::expanded_deck_training_v1::cube_t13_panel_v1::play_part_v1;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

#[path = "cube_t13_panel_v1/proof.rs"]
mod proof;

const WATCHDOG: Duration = Duration::from_secs(600);
const POLL: Duration = Duration::from_millis(250);
const REQUEST_LIMIT: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PinnedPart {
    path: PathBuf,
    sha256: String,
}

struct Worker {
    process: Child,
    journal: PathBuf,
    heartbeat: PathBuf,
    observed: (u64, Option<String>),
    last_progress: Instant,
    finished: bool,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }
}

fn read_request(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    file.take(REQUEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > REQUEST_LIMIT {
        return Err("T13 request exceeds 16 MiB".into());
    }
    Ok(bytes)
}

fn progress_path(dir: &Path, index: usize) -> PathBuf {
    dir.join(format!("worker-{index:03}.progress"))
}

fn start_worker(part: PinnedPart, dir: &Path, index: usize) -> Result<Worker, String> {
    let progress = progress_path(dir, index);
    let journal = dir.join(format!("worker-{index:03}.jsonl"));
    let stderr = dir.join(format!("worker-{index:03}.stderr.log"));
    let process = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
        .arg("worker")
        .arg(part.path)
        .arg(part.sha256)
        .arg(&progress)
        .stdin(Stdio::null())
        .stdout(File::create_new(&journal).map_err(|e| e.to_string())?)
        .stderr(File::create_new(stderr).map_err(|e| e.to_string())?)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(Worker {
        process,
        journal,
        heartbeat: progress.with_added_extension("live"),
        observed: (0, None),
        last_progress: Instant::now(),
        finished: false,
    })
}

fn read_last_event(path: &Path) -> Option<serde_json::Value> {
    let stream = BufReader::new(File::open(path).ok()?);
    stream
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .last()
}

fn supervise(plan: &Path, out: &Path) -> Result<(), String> {
    let parts: Vec<PinnedPart> =
        serde_json::from_slice(&read_request(plan)?).map_err(|e| e.to_string())?;
    if parts.is_empty() || parts.len() > 32 {
        return Err("T13 requires between 1 and 32 worker parts".into());
    }
    // Bind all requests before creating the output or launching any child.
    // Missing v2 evidence must never select the legacy heartbeat path.
    let expected = proof::preflight(&parts)?;
    fs::create_dir(out).map_err(|e| e.to_string())?;
    if let Some(expected) = expected {
        return proof::supervise(parts, expected, out);
    }
    let mut workers = parts
        .into_iter()
        .enumerate()
        .map(|(index, part)| start_worker(part, out, index))
        .collect::<Result<Vec<_>, _>>()?;
    while workers.iter().any(|worker| !worker.finished) {
        for (index, worker) in workers.iter_mut().enumerate() {
            if worker.finished {
                continue;
            }
            let failure =
                if let Some(status) = worker.process.try_wait().map_err(|e| e.to_string())? {
                    worker.finished = true;
                    if status.success() {
                        continue;
                    }
                    let last = read_last_event(&worker.journal);
                    match last.as_ref().and_then(|row| row["status"].as_str()) {
                        Some("encoder_refusal") => "encoder_refusal",
                        Some("technical_stop") => "technical_stop",
                        _ => "process_died",
                    }
                } else {
                    let sample = (
                        fs::metadata(&worker.journal)
                            .map_err(|e| e.to_string())?
                            .len(),
                        fs::read_to_string(&worker.heartbeat).ok(),
                    );
                    if let Some(at) = check_watchdog(
                        &worker.observed,
                        &sample,
                        worker.last_progress,
                        Instant::now(),
                        WATCHDOG,
                    ) {
                        worker.observed = sample;
                        worker.last_progress = at;
                        continue;
                    }
                    "watchdog_stop"
                };
            let row = json!({
                "status": failure,
                "worker": index,
                "watchdog": LIVENESS,
                "last_event": read_last_event(&worker.journal),
            });
            let mut stop = File::create_new(out.join("STOP.json")).map_err(|e| e.to_string())?;
            writeln!(stop, "{row}").map_err(|e| e.to_string())?;
            stop.sync_all().map_err(|e| e.to_string())?;
            return Err(format!("T13 panel stopped: {row}"));
        }
        if workers.iter().any(|worker| !worker.finished) {
            std::thread::sleep(POLL);
        }
    }
    Ok(())
}

fn run(args: &[OsString]) -> Result<(), String> {
    match args {
        [mode, request, expected, progress] if mode == "worker" => {
            let bytes = read_request(Path::new(request))?;
            if format!("{:x}", Sha256::digest(&bytes)) != expected.to_string_lossy() {
                return Err("T13 worker request SHA-256 mismatch".into());
            }
            play_part_v1(&bytes, Path::new(progress), io::stdout().lock())
        }
        [mode, plan, out] if mode == "supervise" => supervise(Path::new(plan), Path::new(out)),
        _ => Err("usage: cube_t13_panel_v1 supervise PART_PINS OUTPUT_DIR".into()),
    }
}

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let result = std::thread::Builder::new()
        // What the trainer's collectors have. An overflow would end the worker.
        .stack_size(64 * 1024 * 1024)
        .spawn(move || run(&args))
        .map_err(|error| error.to_string())
        .and_then(|thread| thread.join().map_err(|_| "T13 worker panicked".to_owned()))
        .and_then(|result| result);
    if let Err(error) = result {
        eprintln!("{error}");
        std::process::exit(1);
    }
}
