//! T13 v2 worker evidence, separate from the journal and legacy heartbeat.
//! The launching process supplies the child's actual PID, the exact request
//! digest and a fresh progress path. A live sample is only an availability
//! hint. Only a gap or an expired seal proves a violation. Every result needs
//! its own matching seal, in schedule order, even after a successful exit.
//! An absent, stale or unreadable proof cannot establish why a worker stopped.

use super::decision_progress::{ActiveKey, Event, Gap, Sample, Worker, LIMIT};
use super::{ensure, err, WorkerProgress};
use crate::durable_publication_v1::{
    capture_existing_publication_parent_v1, publish_new_bytes_v1, revalidate_parent_v1,
    ValidatedPublicationParentV1,
};
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

const SCHEMA: &str = "cube-t13-worker-proof/v1";
const MAX_BYTES: u64 = 1024;
const INSPECT: Duration = Duration::from_millis(250);
const LIVE_INTERVAL: Duration = Duration::from_secs(5);

/// A gap record describes the interval *before* the named event. In
/// particular, the triggering step is included in the seal, not in that
/// gap's accepted count. The first gap is immutable.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventV1 {
    Live,
    GapBeforeStep,
    GapWhileLive,
    GapAtFinish,
    Seal,
}

/// Integer nanoseconds since this worker opened its proof. These timestamps
/// share one monotonic origin across keys, never across processes. For a seal
/// observed_ns is the finish time. max_gap_ns includes the initial and final
/// intervals, excluding setup and idle time between keys.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RecordV1 {
    pub schema: String,
    pub pid: u32,
    pub part_sha256: String,
    pub key: u64,
    pub event: EventV1,
    pub accepted: u64,
    pub started_ns: u64,
    pub last_accepted_ns: Option<u64>,
    pub observed_ns: u64,
    pub max_gap_ns: u64,
}

impl RecordV1 {
    pub fn expired(&self) -> bool {
        Duration::from_nanos(self.max_gap_ns) >= LIMIT
    }

    fn validate(&self, files: &FilesV1, key: u64) -> Result<(), String> {
        ensure(
            self.schema == SCHEMA
                && self.pid == files.pid
                && self.part_sha256 == files.part_sha256
                && self.key == key
                && key < 10_000
                && self.accepted <= 32_768,
            "invalid T13 proof identity or count",
        )?;
        let last = self.last_accepted_ns.unwrap_or(self.started_ns);
        ensure(
            (self.accepted == 0) == self.last_accepted_ns.is_none()
                && self.started_ns <= last
                && last <= self.observed_ns,
            "invalid T13 proof timeline",
        )?;
        let tail = self.observed_ns - last;
        let elapsed = self.observed_ns - self.started_ns;
        ensure(
            tail <= self.max_gap_ns
                && self.max_gap_ns <= elapsed
                && last - self.started_ns <= self.max_gap_ns.saturating_mul(self.accepted)
                && (self.max_gap_ns == tail || self.max_gap_ns <= last - self.started_ns),
            "invalid T13 proof maximum gap",
        )?;
        let valid = match self.event {
            EventV1::Live => !self.expired(),
            EventV1::Seal => true,
            EventV1::GapBeforeStep | EventV1::GapWhileLive | EventV1::GapAtFinish => {
                self.expired()
                    && self.max_gap_ns == tail
                    && u128::from(last - self.started_ns)
                        <= (LIMIT.as_nanos() - 1) * u128::from(self.accepted)
                    && (self.event != EventV1::GapBeforeStep || self.accepted < 32_768)
            }
        };
        ensure(valid, "inconsistent T13 proof event")
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        let mut bytes = serde_json::to_vec(self).map_err(err)?;
        bytes.push(b'\n');
        ensure(bytes.len() as u64 <= MAX_BYTES, "oversize T13 proof")?;
        Ok(bytes)
    }
}

/// Paths and bounded reads for one pinned subprocess. Construction never
/// creates anything. Readers must supply the expected key, not trust a key
/// discovered in the file. The caller checks order across successive seals.
pub struct FilesV1 {
    directory: PathBuf,
    pid: u32,
    part_sha256: String,
}

impl FilesV1 {
    pub fn new(progress: &Path, pid: u32, part_sha256: &str) -> Result<Self, String> {
        ensure(
            progress.file_name().is_some()
                && pid != 0
                && part_sha256.len() == 64
                && part_sha256
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
            "invalid T13 proof binding",
        )?;
        Ok(Self {
            directory: progress.with_added_extension(format!("t13-proof-{pid}-{part_sha256}")),
            pid,
            part_sha256: part_sha256.to_owned(),
        })
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }

    fn read(&self, name: &str, key: u64) -> Result<Option<RecordV1>, String> {
        let file = match File::open(self.directory.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        ensure(bytes.len() as u64 <= MAX_BYTES, "oversize T13 proof")?;
        let record: RecordV1 = serde_json::from_slice(&bytes).map_err(err)?;
        record.validate(self, key)?;
        // Also reject positional encodings, omitted null fields, trailing
        // fragments and a missing terminator. Only the writer's bytes count.
        ensure(record.bytes()? == bytes, "noncanonical T13 proof")?;
        Ok(Some(record))
    }

    /// A fast key can seal before its first live sample. A prior key's live
    /// file is stale and never renews this key's deadline.
    pub fn read_live(&self, key: u64) -> Result<Option<RecordV1>, String> {
        let live = self.read("live.json", key)?;
        ensure(
            live.as_ref().is_none_or(|r| r.event == EventV1::Live),
            "expected a T13 live sample",
        )?;
        Ok(live)
    }

    pub fn read_gap(&self, key: u64) -> Result<Option<RecordV1>, String> {
        let gap = self.read("gap.json", key)?;
        ensure(
            gap.as_ref().is_none_or(|r| {
                matches!(
                    r.event,
                    EventV1::GapBeforeStep | EventV1::GapWhileLive | EventV1::GapAtFinish
                )
            }),
            "expected a T13 gap",
        )?;
        Ok(gap)
    }

    /// Pass the independent result-row count. A valid expired seal is
    /// returned so the caller can distinguish expiry from proof loss.
    pub fn read_seal(&self, key: u64, decisions: u64) -> Result<RecordV1, String> {
        let record = self.read(&seal_name(key), key)?.ok_or("missing T13 seal")?;
        ensure(
            record.event == EventV1::Seal && record.accepted == decisions,
            "T13 seal differs from the journal",
        )?;
        Ok(record)
    }
}

fn seal_name(key: u64) -> String {
    format!("seal-{key:05}.json")
}

fn nanos(duration: Duration) -> Result<u64, String> {
    duration.as_nanos().try_into().map_err(err)
}

enum Evidence<'a> {
    Sample(&'a Sample),
    Gap(&'a Gap),
}

// Serialize filesystem operations separately from the clock. The callback
// never waits for this mutex. Finish samples the clock before waiting for I/O.
struct Output {
    files: FilesV1,
    parent: ValidatedPublicationParentV1,
    origin: Instant,
    next_key: u64,
    last_live: Option<(u64, Instant)>,
    gap: Option<u64>,
    loss: Option<String>,
}

impl Output {
    fn create(files: FilesV1, first_key: u64, origin: Instant) -> Result<Self, String> {
        let directory = files.directory();
        let parent = directory.parent().ok_or("missing T13 proof parent")?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let owner = capture_existing_publication_parent_v1(parent).map_err(err)?;
        let name = directory.file_name().ok_or("missing T13 proof name")?;
        let path = owner.canonical_path().join(name);
        // Never adopt an old worker's files, even after PID reuse.
        fs::create_dir(&path).map_err(err)?;
        let parent = capture_existing_publication_parent_v1(&path).map_err(err)?;
        Ok(Self {
            files,
            parent,
            origin,
            next_key: first_key,
            last_live: None,
            gap: None,
            loss: None,
        })
    }

    fn elapsed(&self, at: Instant) -> Result<u64, String> {
        nanos(
            at.checked_duration_since(self.origin)
                .ok_or("T13 clock moved before the proof origin")?,
        )
    }

    fn record(&self, evidence: Evidence<'_>) -> Result<RecordV1, String> {
        let (key, event, accepted, start, last, observed, maximum) = match evidence {
            Evidence::Sample(s) => (
                s.key,
                if s.finished_at.is_some() {
                    EventV1::Seal
                } else {
                    EventV1::Live
                },
                s.accepted,
                s.started_at,
                s.last_accepted_at,
                s.observed_at,
                s.max_gap,
            ),
            Evidence::Gap(g) => (
                g.key,
                match g.event {
                    Event::Accepted(_) => EventV1::GapBeforeStep,
                    Event::Live => EventV1::GapWhileLive,
                    Event::Finish(_) => EventV1::GapAtFinish,
                },
                g.accepted_before,
                g.started_at,
                (g.accepted_before != 0).then_some(g.since),
                g.observed_at,
                g.observed_at.duration_since(g.since),
            ),
        };
        let record = RecordV1 {
            schema: SCHEMA.into(),
            pid: self.files.pid,
            part_sha256: self.files.part_sha256.clone(),
            key,
            event,
            accepted,
            started_ns: self.elapsed(start)?,
            last_accepted_ns: last.map(|at| self.elapsed(at)).transpose()?,
            observed_ns: self.elapsed(observed)?,
            max_gap_ns: nanos(maximum)?,
        };
        record.validate(&self.files, self.next_key)?;
        Ok(record)
    }

    fn publish(&self, evidence: Evidence<'_>) -> Result<(), String> {
        let record = self.record(evidence)?;
        let bytes = record.bytes()?;
        let name = match record.event {
            EventV1::Live => {
                // Volatile availability only. A crash can leave a staging
                // file, which is never a proof and is never read or reused.
                revalidate_parent_v1(&self.parent).map_err(err)?;
                let directory = self.parent.canonical_path();
                let stage = directory.join("live.tmp");
                let mut file = File::create_new(&stage).map_err(err)?;
                file.write_all(&bytes).map_err(err)?;
                file.flush().map_err(err)?;
                drop(file);
                return fs::rename(stage, directory.join("live.json")).map_err(err);
            }
            EventV1::Seal => seal_name(record.key),
            _ => "gap.json".into(),
        };
        // One immutable seal per key and at most one immutable gap per
        // worker. No partial final names, no overwrite and no retries.
        publish_new_bytes_v1(&self.parent, format!("{name}.tmp"), &name, &bytes).map_err(err)?;
        Ok(())
    }

    fn send(&mut self, evidence: Evidence<'_>) {
        if let Err(failure) = self.publish(evidence) {
            self.loss.get_or_insert(failure);
        }
    }

    fn latch(&mut self, gap: Option<Gap>) {
        if let Some(first) = gap.filter(|_| self.gap.is_none()) {
            self.gap = Some(first.key);
            self.send(Evidence::Gap(&first));
        }
    }

    fn status(&self) -> Result<(), String> {
        match (self.gap, &self.loss) {
            (Some(key), Some(e)) => Err(format!("T13 key {key}: decision gap, proof lost: {e}")),
            (Some(key), None) => Err(format!("T13 key {key}: decision gap >= 600 s")),
            (None, Some(e)) => Err(format!("T13 key {}: proof lost: {e}", self.next_key)),
            (None, None) => Ok(()),
        }
    }
}

pub(super) struct Run<C = fn() -> Instant> {
    clock: Worker<C>,
    output: Mutex<Output>,
}

impl Run {
    pub(super) fn create(
        progress_path: &Path,
        part_sha256: &str,
        keys: Range<u64>,
    ) -> Result<Self, String> {
        let files = FilesV1::new(progress_path, std::process::id(), part_sha256)?;
        let output = Output::create(files, keys.start, Instant::now())
            .map_err(|e| format!("T13 proof unavailable: {e}"))?;
        Ok(Self {
            clock: Worker::new(keys),
            output: Mutex::new(output),
        })
    }
}

impl<C: Fn() -> Instant + Sync> Run<C> {
    fn output(&self) -> Result<std::sync::MutexGuard<'_, Output>, String> {
        self.output.lock().map_err(|_| "T13 proof lock lost".into())
    }

    pub(super) fn begin(&self, key: u64) -> Result<ActiveKey<'_, C>, String> {
        let output = self.output()?;
        output.status()?;
        ensure(key == output.next_key, "T13 preceding seal missing")?;
        self.clock
            .begin(key)
            .ok_or_else(|| format!("T13 key {key}: proof start lost"))
    }

    pub(super) fn finish(
        &self,
        active: ActiveKey<'_, C>,
        counted: (u64, u64),
    ) -> Result<(), String> {
        let end = self.clock.finish_key(active, counted);
        let mut output = self.output()?;
        // A failed final reconciliation is never itself a timing witness.
        // An earlier proven gap must still reach the reader.
        output.latch(self.clock.first_gap());
        if let Some(sealed) = end {
            output.send(Evidence::Sample(&sealed));
        } else {
            output
                .loss
                .get_or_insert_with(|| "unsealed key or counter mismatch".into());
        }
        output.status()?;
        output.next_key += 1;
        Ok(())
    }

    fn inspect(&self, progress: &WorkerProgress) -> Result<(), String> {
        let mut output = self.output()?;
        let sample = self.clock.inspect(|| progress.sample());
        // Even with a missed live sample, an acceptance may have already
        // latched the gap before the next call into the engine blocked.
        output.latch(self.clock.first_gap());
        output.status()?;
        if let Some(sample) = sample.filter(|sample| {
            output.last_live.is_none_or(|(key, at)| {
                key != sample.key || sample.observed_at.duration_since(at) >= LIVE_INTERVAL
            })
        }) {
            output.last_live = Some((sample.key, sample.observed_at));
            output.send(Evidence::Sample(&sample));
        }
        output.status()
    }

    fn watch<T>(
        &self,
        progress: &WorkerProgress,
        mut tick: impl FnMut(&mpsc::Receiver<()>) -> bool + Send,
        play: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        std::thread::scope(|scope| {
            let (stop, wait) = mpsc::channel();
            let inspector = std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    while tick(&wait) {
                        // Loss of the volatile file is fatal at rollover,
                        // but does not prevent a later independent gap
                        // publication while the same game is blocked.
                        if self.inspect(progress).is_err() && self.output()?.gap.is_some() {
                            break;
                        }
                    }
                    // A late step can be followed by an unwind before
                    // finish or the next tick. Preserve only a gap already
                    // observed by this worker. Never invent a finish time.
                    let mut output = self.output()?;
                    output.latch(self.clock.first_gap());
                    output.status()
                })
                .map_err(|e| format!("T13 proof inspector unavailable: {e}"))?;
            let result = play();
            drop(stop);
            let inspection = inspector
                .join()
                .unwrap_or_else(|_| Err("T13 proof inspector panicked".into()));
            // A scorer, recorder or journal failure keeps its original cause.
            result.and_then(|value| inspection.map(|()| value))
        })
    }
}

pub(super) fn with_inspector<T>(
    proof: Option<&Run>,
    progress: &WorkerProgress,
    play: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    match proof {
        Some(run) => run.watch(
            progress,
            |wait| wait.recv_timeout(INSPECT) == Err(mpsc::RecvTimeoutError::Timeout),
            play,
        ),
        None => play(),
    }
}

#[cfg(test)]
mod tests;
