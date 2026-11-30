//! Synchronous actor over a private stdio pipe (remote peers use SSH).
//! A control line precedes each exact-length payload. The stdout lock keeps
//! a worker's header and record together and supplies transport backpressure.
use super::*;
use std::io::{BufRead, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    update: usize,
    batch: String,
    state: String,
    command: ExpandedTrainingCommandV1,
}

pub(super) struct ShardWriterV1 {
    send_ns: AtomicU64,
    update: usize,
    batch: String,
    state: String,
}

impl ShardWriterV1 {
    pub(super) fn check_state(&self, actual: &str) -> Result<(), String> {
        ensure(
            actual == self.state,
            "actor loaded a different behavior state",
        )
    }

    pub(super) fn record(
        &self,
        slot: usize,
        retry: usize,
        name: &str,
        trajectory: ExpandedTrajectoryV1,
        envelope: RecordEnvelopeV1,
    ) -> Result<PinnedFileV1, String> {
        let seed = trajectory.episode.seed;
        let record = binary_trajectory_v1::BinaryTrajectoryV1(trajectory);
        let canonical = record.canonical_record_v1(envelope)?;
        let canonical_sha = Sha256::digest(&canonical);
        drop(canonical);
        let mut payload = record.encode_v1()?;
        payload.extend_from_slice(&canonical_sha);
        let bytes = envelope.seal_owned_v1(payload)?;
        let digest = sha(&bytes);
        let header = json!({"type":"record-v1", "update":self.update, "batch":self.batch,
            "state":self.state, "slot":slot, "seed":seed, "retry":retry,
            "sha256":digest, "length":bytes.len()});
        let send_start = Instant::now();
        let mut out = std::io::stdout().lock();
        writeln!(out, "{header}").map_err(err)?;
        out.write_all(&bytes).map_err(err)?;
        out.flush().map_err(err)?;
        self.send_ns
            .fetch_add(send_start.elapsed().as_nanos() as u64, Ordering::Relaxed);
        Ok(PinnedFileV1 {
            path: PathBuf::from(name),
            sha256: digest,
        })
    }
}

/// One admitted peer per pipe, with a private, existing scratch root.
/// Only small receipts use disk on the actor. A killed actor may leave its
/// private receipt directory for the owner. New requests use fresh names.
pub fn serve_v1(root: &Path) -> Result<(), String> {
    ensure(
        root.is_absolute() && root.is_dir(),
        "actor needs an absolute scratch directory",
    )?;
    let mut input = std::io::stdin().lock();
    let mut sequence = 0u64;
    loop {
        let mut line = Vec::new();
        let n = (&mut input)
            .take((16 << 20) + 1)
            .read_until(b'\n', &mut line)
            .map_err(err)?;
        if n == 0 {
            return Ok(());
        }
        ensure(
            n <= 16 << 20 && line.ends_with(b"\n"),
            "invalid actor command length",
        )?;
        let req: Request = serde_json::from_slice(&line).map_err(err)?;
        let ExpandedTrainingCommandV1::CollectParallel {
            source,
            episodes,
            workers,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            ex1: None,
            record_envelope,
            shard: Some(shard),
            ..
        } = req.command
        else {
            return Err("actor needs a shard command".into());
        };
        let writer = ShardWriterV1 {
            send_ns: AtomicU64::new(0),
            update: req.update,
            batch: req.batch,
            state: req.state,
        };
        let dir = root.join(format!("shard-{}-{sequence}", std::process::id()));
        sequence += 1;
        let receipt = phase1_parallel_collection::collect_parallel_v1(
            source,
            episodes,
            workers,
            max_non_natural_episode_fraction,
            collection_sampler,
            training_math,
            None,
            record_envelope,
            Some(shard),
            dir.clone(),
            None,
            Some(&writer),
        )?;
        let ledger = if receipt.get("non_natural_ledger").is_some() {
            Some(fs::read_to_string(dir.join("non-natural.json")).map_err(err)?)
        } else {
            None
        };
        let complete = json!({"type":"complete-v1","batch":writer.batch,"update":writer.update,
            "state":writer.state,"receipt":receipt,"ledger":ledger,
            "worker_send_seconds":writer.send_ns.load(Ordering::Relaxed) as f64 * 1e-9});
        fs::remove_file(dir.join("collection.json")).map_err(err)?;
        if ledger.is_some() {
            fs::remove_file(dir.join("non-natural.json")).map_err(err)?;
        }
        fs::remove_dir(dir).map_err(err)?;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{complete}").map_err(err)?;
        out.flush().map_err(err)?;
    }
}
