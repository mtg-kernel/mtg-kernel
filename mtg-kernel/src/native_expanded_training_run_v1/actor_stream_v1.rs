//! One dispatcher for the learner process, including follow continuations.
//! Each request pins the *current* verified state. The synchronous response
//! must cover this update before the normal validation, replay and Adam step.
use super::*;
use crate::expanded_deck_training_v1::pooled_collection_v1::merge_actor_shards_v1;
use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Mutex, OnceLock};

struct Dispatcher {
    process: Child,
    replies: BufReader<ChildStdout>,
}
static DISPATCHER: OnceLock<Mutex<Dispatcher>> = OnceLock::new();
static GRADIENT_WORKERS: OnceLock<usize> = OnceLock::new();

pub(crate) fn gradient_workers(default: usize) -> usize {
    GRADIENT_WORKERS.get().copied().unwrap_or(default)
}

pub fn install(program: &Path, workers: usize) -> Result<(), String> {
    check(
        program.is_absolute(),
        "actor dispatcher needs an absolute path",
    )?;
    check(
        (1..=1024).contains(&workers),
        "invalid exact gradient worker count",
    )?;
    let mut process = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(err)?;
    let replies = BufReader::new(process.stdout.take().ok_or("missing dispatcher stdout")?);
    DISPATCHER
        .set(Mutex::new(Dispatcher { process, replies }))
        .map_err(|_| "actor dispatcher already installed".to_string())?;
    GRADIENT_WORKERS
        .set(workers)
        .map_err(|_| "gradient workers already installed".to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    batch: String,
    directories: Vec<PathBuf>,
    last_slot_tail_seconds: f64,
}

pub(super) fn installed() -> bool {
    DISPATCHER.get().is_some()
}

pub(super) fn collect(
    command: &ExpandedTrainingCommandV1,
    attempt: &Path,
    index: usize,
    state: &str,
    batch_bytes: u64,
) -> Result<
    (
        crate::expanded_deck_training_v1::resident_cpu_v1::StagedCollectionV1,
        f64,
    ),
    String,
> {
    let dispatcher = DISPATCHER.get().ok_or("actor dispatcher missing")?;
    let mut peer = dispatcher.lock().map_err(err)?;
    let path = attempt.join("collect-command.json");
    let batch = digest(&serde_json::to_vec(&(index, state, command)).map_err(err)?);
    let request =
        json!({"batch":batch,"path":path,"update":index,"state":state,"batch_bytes":batch_bytes});
    let input = peer
        .process
        .stdin
        .as_mut()
        .ok_or("missing dispatcher stdin")?;
    writeln!(input, "{request}").map_err(err)?;
    input.flush().map_err(err)?;
    let mut line = Vec::new();
    (&mut peer.replies)
        .take(1 << 20)
        .read_until(b'\n', &mut line)
        .map_err(err)?;
    check(
        line.ends_with(b"\n"),
        "actor dispatcher closed or sent oversized reply",
    )?;
    let reply: Reply = serde_json::from_slice(&line).map_err(err)?;
    check(
        reply.batch == batch && !reply.directories.is_empty() && reply.directories.len() <= 1024,
        "actor dispatcher batch differs",
    )?;
    check(
        reply.last_slot_tail_seconds.is_finite() && reply.last_slot_tail_seconds >= 0.0,
        "invalid last actor slot timing",
    )?;
    let start = Instant::now();
    let staged = merge_actor_shards_v1(command, &reply.directories, state, batch_bytes)?;
    let verify = start.elapsed().as_secs_f64();
    eprintln!(
        "{}",
        json!({"actor_batch": batch, "verify_seconds": verify})
    );
    Ok((staged, reply.last_slot_tail_seconds + verify))
}
