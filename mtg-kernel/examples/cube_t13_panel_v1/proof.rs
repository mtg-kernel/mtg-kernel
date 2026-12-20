//! Supervisor for the named T13 v2 request. The parent clock only bounds
//! availability. Decision intervals come from the worker's own monotonic
//! clock, including intervals wholly between two parent observations.

use super::{
    progress_path, read_request, start_worker, PinnedPart, Worker, LIVENESS, POLL, REQUEST_LIMIT,
    WATCHDOG,
};
use mtg_kernel::expanded_deck_training_v1::cube_t13_panel_v1::worker_proof::{
    EventV1, FilesV1, RecordV1,
};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::ExitStatus;
use std::time::Instant;

const PART: &str = "cube-t13-part/v2";
const ROW: &str = "cube-t13-row/v2";
const PROFILE: &str = "cube-hand/v2";

fn err(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn require(valid: bool, reason: &str) -> Result<(), String> {
    if valid {
        Ok(())
    } else {
        Err(reason.to_owned())
    }
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Arm {
    InitialWeights,
    Uniform,
}

// Match the worker's original field order and serde unit enum. This also
// admits the legacy positional part, positional source/decks and enum map.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Legacy {
    schema: String,
    first_key: u64,
    arm: Arm,
    #[serde(rename = "source")]
    _source: IgnoredAny,
    episodes: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    schema: String,
    first_key: u64,
    arm: String,
    source: Value,
    expected_model: Value,
    cube_hand_profile: String,
    hand_knowledge_by_name_v2: bool,
    episodes: Vec<Value>,
}

pub(super) struct Expected {
    sha256: String,
    first: u64,
    end: u64,
    arm: Arm,
    // Null only for the legacy decoder. V2 retains the request-derived
    // subset; the loaded weight and import digests come from the worker.
    model: Value,
    episodes: Vec<Value>,
}

fn end_key(first: u64, count: usize) -> Result<u64, String> {
    first
        .checked_add(count as u64)
        .filter(|&end| count != 0 && end <= 10_000)
        .ok_or_else(|| "T13 part outside the signed key range".into())
}

fn named_model(part: &Named) -> Result<Value, String> {
    let model = &part.expected_model;
    let transfer = &part.source["feature_transfer"];
    require(
        part.source["checkpoint"]["sha256"] == model["checkpoint_sha256"],
        "T13 checkpoint selection differs from source",
    )?;
    let mut expected = json!({
        "kind": model["kind"],
        "checkpoint_sha256": model["checkpoint_sha256"],
        "tensor_state_sha256": model["tensor_state_sha256"],
        "play_import_sha256": part.source["play_import"]["sha256"],
        "feature_contract_digest": transfer["expected_feature_contract_digest"],
        "feature_encoding_digest": transfer["expected_feature_encoding_digest"],
    });
    match model["kind"].as_str() {
        Some("id-only") => require(
            model.get("card_semantics").is_none() && model.get("binding").is_none(),
            "mixed T13 model selection",
        )?,
        Some("arm-e") => {
            expected["table_sha256"] = model["card_semantics"]["table_sha256"].clone();
            expected["binding"] = model["binding"].clone();
        }
        _ => return Err("invalid T13 model selection".into()),
    }
    require(
        expected
            .as_object()
            .unwrap()
            .values()
            .all(|v| v.as_str().is_some_and(|s| !s.is_empty())),
        "incomplete T13 model selection",
    )?;
    Ok(expected)
}

impl Expected {
    fn read(bytes: &[u8], pin: &str) -> Result<Self, String> {
        let sha256 = digest(bytes);
        require(sha256 == pin, "T13 supervisor request SHA-256 mismatch")?;
        if let Ok(part) = serde_json::from_slice::<Legacy>(bytes) {
            require(
                part.schema == "cube-t13-part/v1",
                "invalid legacy T13 schema",
            )?;
            return Ok(Self {
                sha256,
                first: part.first_key,
                end: end_key(part.first_key, part.episodes.len())?,
                arm: part.arm,
                model: Value::Null,
                episodes: Vec::new(),
            });
        }
        require(
            bytes.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'{'),
            "T13 v2 needs a named request",
        )?;
        let part: Named = serde_json::from_slice(bytes).map_err(err)?;
        require(
            part.schema == PART
                && part.cube_hand_profile == PROFILE
                && part.hand_knowledge_by_name_v2,
            "invalid T13 v2 request",
        )?;
        let arm: Arm = serde_json::from_value(Value::String(part.arm.clone())).map_err(err)?;
        let model = named_model(&part)?;
        let end = end_key(part.first_key, part.episodes.len())?;
        let mut episodes = Vec::with_capacity(part.episodes.len());
        for mut episode in part.episodes {
            require(
                episode["cube_hand_profile"] == PROFILE
                    && episode["hand_knowledge_by_name_v2"] == true
                    && episode["id"].as_str().is_some_and(|id| !id.is_empty())
                    && episode["seed"].is_u64()
                    && episode["learner_seat"].as_u64().is_some_and(|s| s < 2)
                    && episode["starting_player"] == 0
                    && episode.get("arm").is_none()
                    && episode.get("expected_model").is_none(),
                "invalid T13 v2 episode identity",
            )?;
            episode.sort_all_objects();
            let episode_sha256 = digest(&serde_json::to_vec(&episode).map_err(err)?);
            episodes.push(json!({
                "schema": ROW, "event": "start", "key": part.first_key + episodes.len() as u64,
                "part_sha256": sha256, "episode_sha256": episode_sha256,
                "id": episode["id"], "seed": episode["seed"], "arm": arm,
                "learner_seat": episode["learner_seat"], "starting_player": 0,
                "cube_hand_profile": PROFILE, "hand_knowledge_by_name_v2": true,
            }));
        }
        Ok(Self {
            sha256,
            first: part.first_key,
            end,
            arm,
            model,
            episodes,
        })
    }

    fn start(&self, key: u64, row: &Value) -> Result<(), String> {
        let model = &row["model"];
        let expected = self.model.as_object().ok_or("missing T13 model")?;
        let reported = model.as_object().ok_or("missing T13 loaded model")?;
        let loaded = [
            "weights_sha256",
            "import_feature_contract_digest",
            "import_feature_encoding_digest",
        ];
        require(
            reported.len() == expected.len() + loaded.len()
                && expected.iter().all(|(k, v)| reported.get(k) == Some(v))
                && loaded
                    .iter()
                    .all(|k| model[*k].as_str().is_some_and(|s| !s.is_empty()))
                && row["sampler"].as_str().is_some_and(|s| !s.is_empty()),
            "T13 loaded model or sampler differs",
        )?;
        let mut start = self.episodes[(key - self.first) as usize].clone();
        start["model"] = model.clone();
        start["sampler"] = row["sampler"].clone();
        require(*row == start, "T13 start differs from pinned episode")
    }
}

/// Complete this pass before the caller can enter either launch loop.
pub(super) fn preflight(parts: &[PinnedPart]) -> Result<Option<Vec<Expected>>, String> {
    let mut expected = Vec::<Expected>::new();
    let mut keys = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for (index, pin) in parts.iter().enumerate() {
        let bytes = read_request(&pin.path)?;
        let part = Expected::read(&bytes, &pin.sha256)
            .map_err(|e| format!("T13 worker {index} preflight: {e}"))?;
        if let Some(first) = expected.first() {
            require(
                first.arm == part.arm && first.model == part.model,
                "mixed T13 versions, arms or model pins",
            )?;
        }
        require(
            (part.first..part.end).all(|key| keys.insert(key)),
            "overlapping T13 key ranges",
        )?;
        for episode in &part.episodes {
            require(
                ids.insert(episode["id"].as_str().unwrap().to_owned()),
                "repeated T13 v2 episode id",
            )?;
        }
        expected.push(part);
    }
    Ok(expected
        .first()
        .is_some_and(|p| !p.model.is_null())
        .then_some(expected))
}

// Both records have already passed the worker's bounded, canonical, pinned
// decoder. A new success must fall at or after the earlier observation.
fn follows(a: &RecordV1, b: &RecordV1) -> bool {
    if b.key != a.key {
        return b.key > a.key && b.started_ns >= a.observed_ns;
    }
    if a.started_ns != b.started_ns
        || a.observed_ns > b.observed_ns
        || a.accepted > b.accepted
        || a.max_gap_ns > b.max_gap_ns
    {
        return false;
    }
    let previous = a.last_accepted_ns.unwrap_or(a.started_ns);
    let last = b.last_accepted_ns.unwrap_or(b.started_ns);
    let tail = b.observed_ns - last;
    if a.accepted == b.accepted {
        return a.last_accepted_ns == b.last_accepted_ns && b.max_gap_ns == a.max_gap_ns.max(tail);
    }
    let count = b.accepted - a.accepted;
    last >= a.observed_ns
        && last - previous <= b.max_gap_ns.saturating_mul(count)
        && b.max_gap_ns <= a.max_gap_ns.max(last - previous).max(tail)
}

fn matches_gap(gap: &RecordV1, seal: &RecordV1) -> bool {
    if seal.key != gap.key || !seal.expired() || !follows(gap, seal) {
        return false;
    }
    match gap.event {
        EventV1::GapBeforeStep => {
            let mut after = gap.clone();
            after.accepted += 1;
            after.last_accepted_ns = Some(gap.observed_ns);
            follows(&after, seal)
        }
        EventV1::GapWhileLive => true,
        EventV1::GapAtFinish => {
            gap.accepted == seal.accepted && gap.observed_ns == seal.observed_ns
        }
        _ => false,
    }
}

fn uniform_totals(value: &Value, decisions: u64) -> bool {
    let Some(counts) = value["selected"].as_array() else {
        return false;
    };
    counts.len() == 2
        && value["checked"] == value["selected"]
        && counts[0]
            .as_u64()
            .and_then(|a| counts[1].as_u64().and_then(|b| a.checked_add(b)))
            == Some(decisions)
}

/// Keep only a pending pair, the last event and at most one seal per
/// scheduled key. A growing unterminated line is never a progress signal.
struct Audit {
    offset: u64,
    hash: Sha256,
    pending: Option<Value>,
    last_event: Option<Value>,
    loaded: Option<Value>,
    results: u64,
    seals: Vec<RecordV1>,
    live: Option<RecordV1>,
    gap: Option<RecordV1>,
    expired: Option<RecordV1>,
    issues: BTreeMap<&'static str, String>,
    available: Instant,
}

impl Audit {
    fn new(available: Instant) -> Self {
        Self {
            offset: 0,
            hash: Sha256::new(),
            pending: None,
            last_event: None,
            loaded: None,
            results: 0,
            seals: Vec::new(),
            live: None,
            gap: None,
            expired: None,
            issues: BTreeMap::new(),
            available,
        }
    }

    fn issue(&mut self, code: &'static str, detail: impl Into<String>) {
        self.issues.entry(code).or_insert_with(|| detail.into());
    }

    fn loss(&mut self, detail: impl Into<String>) {
        self.issue("proof_lost", detail);
    }

    fn status(&self) -> Option<&'static str> {
        [
            "encoder_refusal",
            "technical_stop",
            "watchdog_stop",
            "launch_failed",
            "process_died",
            "proof_lost",
            "availability_stop",
            "status_error",
        ]
        .into_iter()
        .find(|code| self.issues.contains_key(code))
    }

    fn result(&mut self, row: &Value, arm: Arm) -> Result<u64, String> {
        let mut identity = row.clone();
        let fields = identity.as_object_mut().ok_or("invalid T13 result")?;
        require(
            fields.get("event") == Some(&json!("result"))
                && fields.contains_key("uniform")
                && fields.contains_key("outcome"),
            "incomplete T13 result",
        )?;
        for name in [
            "decisions",
            "status",
            "outcome",
            "uniform",
            "uniform_counts_error",
            "b21_record",
        ] {
            fields.remove(name);
        }
        identity["event"] = json!("start");
        require(
            self.pending.as_ref() == Some(&identity),
            "T13 result differs from its start",
        )?;
        // Retain the typed cause even if the same key also lost evidence,
        // exceeded its decision interval or exited abnormally.
        self.last_event = Some(row.clone());
        let status = row["status"].as_str().ok_or("missing T13 status")?;
        match status {
            "encoder_refusal" => self.issue("encoder_refusal", "typed worker refusal"),
            "technical_stop" => self.issue("technical_stop", "typed worker stop"),
            "natural" | "ordinary_halt" => {}
            _ => return Err("unknown T13 outcome".into()),
        }
        if row.get("uniform_counts_error").is_some() || row["b21_record"].get("error").is_some() {
            self.issue(
                "technical_stop",
                "incomplete uniform counts or recorder error",
            );
        }
        let count = row["decisions"]
            .as_u64()
            .filter(|&n| n <= 32_768)
            .ok_or("invalid T13 result count")?;
        let outcome = &row["outcome"];
        if matches!(status, "natural" | "ordinary_halt") {
            let valid = match arm {
                Arm::Uniform => uniform_totals(&row["uniform"], count),
                Arm::InitialWeights => row["uniform"].is_null(),
            };
            if !valid || outcome["policy_step_count"].as_u64() != Some(count) {
                self.loss("T13 terminal or sampler counts disagree");
            }
        } else if status == "encoder_refusal"
            && outcome["submitted_actions"].as_u64() != Some(count)
        {
            self.loss("T13 refusal count disagrees");
        }
        Ok(count)
    }

    fn note_expiry(&mut self, seal: &RecordV1) {
        if seal.expired() {
            self.issue(
                "watchdog_stop",
                format!("expired seal for key {}", seal.key),
            );
            self.expired.get_or_insert_with(|| seal.clone());
        }
    }

    fn pair(&mut self, expected: &Expected, files: &FilesV1, row: Value) -> Result<(), String> {
        let key = expected.first + self.results;
        require(key < expected.end, "extra T13 row after scheduled range")?;
        if self.pending.is_none() {
            // A gap may be published while the first start is blocked.
            // It can never authorize a subsequent start. Keep the original
            // terminal row even if more journal bytes appear after it.
            require(
                !matches!(self.status(), Some("encoder_refusal" | "technical_stop"))
                    && self.expired.is_none()
                    && self.gap.as_ref().is_none_or(|gap| gap.key == key)
                    && self.seals.len() as u64 == self.results,
                "T13 key after a final stop or lost seal",
            )?;
            expected.start(key, &row)?;
            let loaded = json!([row["model"], row["sampler"]]);
            require(
                self.loaded.get_or_insert_with(|| loaded.clone()) == &loaded,
                "T13 loaded model or sampler changed",
            )?;
            self.last_event = Some(row.clone());
            self.pending = Some(row);
        } else {
            let count = self.result(&row, expected.arm)?;
            // The worker publishes the seal before the result line. Once the
            // complete line is visible, absence is permanent proof loss.
            match files.read_seal(key, count) {
                Ok(seal) => {
                    if self.seals.last().is_some_and(|s| !follows(s, &seal))
                        || self.live.as_ref().is_some_and(|s| !follows(s, &seal))
                    {
                        self.loss(format!("inconsistent T13 timeline at key {key}"));
                    }
                    self.note_expiry(&seal);
                    self.seals.push(seal);
                }
                Err(e) => self.loss(format!("T13 key {key}: {e}")),
            }
            self.live = None;
            self.pending = None;
            self.results += 1;
        }
        Ok(())
    }

    fn drain(
        &mut self,
        expected: &Expected,
        files: &FilesV1,
        journal: &Path,
        ended: bool,
        now: Instant,
    ) -> Result<(), String> {
        let mut file = File::open(journal).map_err(err)?;
        let length = file.metadata().map_err(err)?.len();
        require(length >= self.offset, "T13 journal was truncated")?;
        file.seek(SeekFrom::Start(self.offset)).map_err(err)?;
        // Freeze the readable extent. The process can still be writing.
        let mut reader = BufReader::new(file.take(length - self.offset));
        let mut line = Vec::new();
        while self.offset < length {
            line.clear();
            let len = (&mut reader)
                .take(REQUEST_LIMIT + 1)
                .read_until(b'\n', &mut line)
                .map_err(err)? as u64;
            require(
                len != 0 && len <= REQUEST_LIMIT,
                "invalid T13 journal extent",
            )?;
            if !line.ends_with(b"\n") {
                return require(!ended, "partial T13 journal at exit");
            }
            let row: Value = serde_json::from_slice(&line).map_err(err)?;
            require(
                serde_json::to_vec(&row).map_err(err)? == line[..line.len() - 1],
                "duplicate or noncanonical T13 row",
            )?;
            self.pair(expected, files, row)?;
            self.offset += len;
            self.hash.update(&line);
            self.available = now;
        }
        Ok(())
    }

    fn check_gap(&mut self, expected: &Expected, files: &FilesV1, present: bool) {
        // The first gap is published before its seal and prevents rollover.
        // Even a blocked first start or an unwind may have a gap but no pair.
        let next = expected.first + self.results;
        let key = self
            .gap
            .as_ref()
            .or(self.expired.as_ref())
            .map_or(next.min(expected.end - 1), |r| r.key);
        let mut evidence = files.read_gap(key);
        if evidence.is_err() && key == next && next > expected.first {
            // A failed seal can accompany a complete result. Check the
            // independently known last result as well as the next start.
            evidence = files.read_gap(next - 1);
        }
        let gap = match evidence {
            Ok(Some(record)) => record,
            Ok(None) => {
                if present || self.gap.is_some() || self.expired.is_some() {
                    self.loss("missing immutable T13 gap");
                }
                return;
            }
            Err(e) => return self.loss(format!("invalid T13 gap: {e}")),
        };
        if self.gap.as_ref().is_some_and(|prior| prior != &gap) {
            self.loss("T13 first gap changed");
            return;
        }
        let consistent = self.seals.last().is_none_or(|seal| {
            if seal.key == gap.key {
                matches_gap(&gap, seal)
            } else {
                follows(seal, &gap)
            }
        });
        if consistent {
            self.issue(
                "watchdog_stop",
                format!("confirmed gap for key {}", gap.key),
            );
        }
        // A conflicting hint is a separate fault. It cannot overrule a
        // correctly bound immutable witness from a blocked worker.
        if !consistent || self.live.as_ref().is_some_and(|live| !follows(live, &gap)) {
            self.loss("T13 gap contradicts the observed timeline");
        }
        self.gap = Some(gap);
    }

    fn observe(
        &mut self,
        expected: &Expected,
        files: &FilesV1,
        journal: &Path,
        ended: bool,
        now: Instant,
    ) {
        // Inspect the immutable name before the journal snapshot. A newly
        // arriving gap for a later key must not be checked against an old
        // journal cursor. Exit always forces the independent final check.
        let present = match files.directory().join("gap.json").try_exists() {
            Ok(exists) => exists,
            Err(e) => {
                self.loss(err(e));
                false
            }
        };
        if let Err(e) = self.drain(expected, files, journal, ended, now) {
            self.loss(e);
        }
        if present || ended || self.expired.is_some() || self.gap.is_some() {
            self.check_gap(expected, files, present);
        }
        let next = expected.first + self.results;
        if ended {
            self.recheck(files, journal);
        } else if next < expected.end && self.gap.is_none() {
            // An old live file is normal at rollover. Only a distinct,
            // matched, advancing sample can renew supervisor availability.
            // Missing or unreadable volatile bytes never prove a game gap.
            if let Ok(Some(live)) = files.read_live(next) {
                let previous = self.live.as_ref().or_else(|| self.seals.last());
                if previous.is_some_and(|s| !follows(s, &live)) {
                    self.loss("T13 live timeline regressed");
                } else if self.live.as_ref() != Some(&live) {
                    self.live = Some(live);
                    self.available = now;
                }
            }
        }
    }

    fn due(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.available) >= WATCHDOG
    }

    fn poll(
        &mut self,
        expected: &Expected,
        files: &FilesV1,
        journal: &Path,
        now: Instant,
        mut try_exit: impl FnMut() -> std::io::Result<Option<Exit>>,
    ) -> Option<Exit> {
        let mut exit = try_exit().unwrap_or_else(|e| {
            self.issue("status_error", err(e));
            None
        });
        self.observe(expected, files, journal, exit.is_some(), now);
        if exit.is_none() && self.due(now) {
            // The process can finish during the first read. Reap and drain
            // before charging an availability failure. Never infer expiry.
            exit = try_exit().unwrap_or_else(|e| {
                self.issue("status_error", err(e));
                None
            });
            self.observe(expected, files, journal, exit.is_some(), now);
            if exit.is_none() && self.due(now) && self.status().is_none() {
                let phase = if self.results + expected.first == expected.end {
                    "waiting for worker exit"
                } else if self.pending.is_some() || self.live.is_some() {
                    "waiting for worker proof"
                } else if self.results == 0 {
                    "waiting for worker startup"
                } else {
                    "waiting for next key"
                };
                self.issue("availability_stop", phase);
            }
        }
        exit
    }

    fn recheck(&mut self, files: &FilesV1, journal: &Path) {
        if self.pending.is_some() || self.seals.len() as u64 != self.results {
            self.loss("unsealed or incomplete T13 pair at exit");
        }
        if let Err(e) = self.check_bytes(journal) {
            self.loss(e);
        }
        // Reopen every immutable seal. Deletion or replacement since the
        // earlier poll must not turn a once-valid prefix into an acceptance.
        for index in 0..self.seals.len() {
            let saved = &self.seals[index];
            match files.read_seal(saved.key, saved.accepted) {
                Ok(record) if &record == saved => {}
                Ok(_) => self.loss("T13 seal changed after publication"),
                Err(e) => self.loss(e),
            }
        }
    }

    fn check_bytes(&self, journal: &Path) -> Result<(), String> {
        let mut file = File::open(journal).map_err(err)?;
        require(
            file.metadata().map_err(err)?.len() == self.offset,
            "T13 journal has unread bytes",
        )?;
        let mut hash = Sha256::new();
        let mut buffer = [0; 32 * 1024];
        loop {
            let n = file.read(&mut buffer).map_err(err)?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
        }
        require(
            hash.finalize() == self.hash.clone().finalize(),
            "T13 journal changed after observation",
        )
    }

    fn finish(&mut self, expected: &Expected, files: &FilesV1, success: bool) {
        let end = expected.first + self.results;
        if success && end != expected.end {
            self.loss("T13 exit 0 without every scheduled result");
        }
        // A process may die before opening its proof directory. If present,
        // even a failure must have exactly the seals of the observed prefix.
        // In particular a failed start write can leave an orphan zero seal.
        let path = files.directory();
        if !success && self.results == 0 && matches!(path.try_exists(), Ok(false)) {
            return;
        }
        if let Err(e) = check_directory(path, expected.first..end) {
            self.loss(e);
        }
    }
}

fn check_directory(path: &Path, keys: std::ops::Range<u64>) -> Result<(), String> {
    let mut names: BTreeSet<_> = keys.map(|key| format!("seal-{key:05}.json")).collect();
    for entry in fs::read_dir(path).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or("invalid T13 proof filename")?;
        require(
            entry.file_type().map_err(err)?.is_file()
                && (matches!(name, "live.json" | "gap.json") || names.remove(name)),
            "extra or partial T13 proof at exit",
        )?;
    }
    require(
        names.is_empty(),
        "T13 proof directory lacks scheduled seals",
    )
}

fn publish(path: &Path, row: &Value) -> Result<(), String> {
    let mut file = File::create_new(path).map_err(err)?;
    serde_json::to_writer(&mut file, row).map_err(err)?;
    file.write_all(b"\n").map_err(err)?;
    file.sync_all().map_err(err)?;
    #[cfg(unix)]
    File::open(path.parent().ok_or("missing T13 output directory")?)
        .and_then(|parent| parent.sync_all())
        .map_err(err)?;
    Ok(())
}

#[derive(Serialize)]
struct Exit {
    success: bool,
    code: Option<i32>,
    description: String,
    termination_requested: bool,
}

impl Exit {
    fn observed(status: ExitStatus, termination_requested: bool) -> Self {
        Self {
            success: status.success(),
            code: status.code(),
            description: status.to_string(),
            termination_requested,
        }
    }
}

struct Slot {
    index: usize,
    expected: Expected,
    worker: Option<Worker>,
    pid: Option<u32>,
    files: Option<FilesV1>,
    exit: Option<Exit>,
    audit: Audit,
}

impl Slot {
    fn new(index: usize, expected: Expected) -> Self {
        Self {
            index,
            expected,
            worker: None,
            pid: None,
            files: None,
            exit: None,
            audit: Audit::new(Instant::now()),
        }
    }

    fn binding(&self) -> Value {
        json!({
            "schema": "cube-t13-worker-binding/v1", "worker": self.index, "pid": self.pid,
            "part_schema": PART, "part_sha256": self.expected.sha256, "arm": self.expected.arm,
            "first_key": self.expected.first, "end_key_exclusive": self.expected.end,
        })
    }

    fn launch(&mut self, pin: PinnedPart, out: &Path) -> Result<(), String> {
        require(
            self.worker.is_none() && self.expected.sha256 == pin.sha256,
            "T13 launch already consumed or pin changed",
        )?;
        let worker = start_worker(pin, out, self.index)?;
        let pid = worker.process.id();
        self.pid = Some(pid);
        self.audit.available = worker.last_progress;
        // Retain ownership before any fallible post-spawn operation. The
        // caller writes STOP before this child or its peers are terminated.
        self.worker = Some(worker);
        self.files = Some(FilesV1::new(
            &progress_path(out, self.index),
            pid,
            &self.expected.sha256,
        )?);
        publish(
            &out.join(format!("worker-{:03}.binding.json", self.index)),
            &self.binding(),
        )
    }

    fn summary(&self) -> Value {
        let audit = &self.audit;
        let next = self.expected.first + audit.results;
        let unseen = next + u64::from(audit.pending.is_some());
        json!({
            "binding": self.binding(), "exit": self.exit, "conditions": audit.issues,
            "results": audit.results, "seals": audit.seals.len(),
            "open_key": audit.pending.as_ref().map(|_| next),
            "no_start_observed": [unseen, self.expected.end],
            "journal_prefix_bytes": audit.offset,
            "journal_prefix_sha256": format!("{:x}", audit.hash.clone().finalize()),
            "first_gap": audit.gap, "expired_seal": audit.expired, "last_live": audit.live,
        })
    }

    fn observe(&mut self, ended: bool, now: Instant) {
        if let (Some(worker), Some(files)) = (&self.worker, &self.files) {
            self.audit
                .observe(&self.expected, files, &worker.journal, ended, now);
        }
    }

    fn compare_loaded(&mut self, common: &mut Option<Value>) {
        if let Some(actual) = &self.audit.loaded {
            if common.get_or_insert_with(|| actual.clone()) != actual {
                self.audit
                    .loss("mixed T13 loaded model or sampler across parts");
            }
        }
    }

    fn record_exit(&mut self, exit: Exit, out: &Path) {
        if let Some(worker) = &mut self.worker {
            worker.finished = true;
        }
        if let Some(files) = &self.files {
            self.audit.finish(&self.expected, files, exit.success);
        } else {
            self.audit.loss("exit without T13 proof binding");
        }
        if !exit.success
            && !exit.termination_requested
            && (exit.code != Some(1)
                || self.audit.pending.is_some()
                || self.audit.results == 0
                || !matches!(
                    self.audit.status(),
                    Some("encoder_refusal" | "technical_stop" | "watchdog_stop")
                ))
        {
            self.audit.issue("process_died", exit.description.clone());
        }
        self.exit = Some(exit);
        let mut row = self.summary();
        row["schema"] = json!("cube-t13-worker-exit/v1");
        let path = out.join(format!("worker-{:03}.exit.json", self.index));
        if let Err(e) = publish(&path, &row) {
            eprintln!("T13 exit publication failed ({e}): {row}");
            self.audit.issue("status_error", e);
        }
    }

    fn try_exit(&mut self) -> Option<Exit> {
        let worker = self.worker.as_mut()?;
        match worker.process.try_wait() {
            Ok(status) => status.map(|s| Exit::observed(s, false)),
            Err(e) => {
                self.audit.issue("status_error", err(e));
                None
            }
        }
    }

    fn poll(&mut self, out: &Path, common: &mut Option<Value>) {
        if self.exit.is_some() {
            return;
        }
        let (Some(worker), Some(files)) = (&mut self.worker, &self.files) else {
            return;
        };
        let exit = self.audit.poll(
            &self.expected,
            files,
            &worker.journal,
            Instant::now(),
            || {
                worker
                    .process
                    .try_wait()
                    .map(|s| s.map(|s| Exit::observed(s, false)))
            },
        );
        self.compare_loaded(common);
        if let Some(exit) = exit {
            self.record_exit(exit, out);
        }
    }

    fn terminate(&mut self, out: &Path, common: &mut Option<Value>) {
        if self.exit.is_some() || self.worker.is_none() {
            return;
        }
        let exit = if let Some(exit) = self.try_exit() {
            exit
        } else {
            let process = &mut self.worker.as_mut().unwrap().process;
            if let Err(e) = process.kill() {
                self.audit.issue("status_error", err(e));
            }
            match process.wait() {
                Ok(status) => Exit::observed(status, true),
                Err(e) => {
                    self.audit.issue("status_error", err(e));
                    return;
                }
            }
        };
        // Preserve any last rows or an unwind latch racing the STOP write.
        self.observe(true, Instant::now());
        self.compare_loaded(common);
        self.record_exit(exit, out);
    }
}

fn stop_row(slots: &[Slot]) -> Option<Value> {
    let failed = slots.iter().find(|s| s.audit.status().is_some())?;
    Some(json!({
        "schema": "cube-t13-supervisor-stop/v1",
        "status": failed.audit.status(), "worker": failed.index, "watchdog": LIVENESS,
        "last_event": failed.audit.last_event,
        "workers": slots.iter().map(Slot::summary).collect::<Vec<_>>(),
    }))
}

fn dispatch(
    slots: &mut [Slot],
    parts: Vec<PinnedPart>,
    mut launch: impl FnMut(&mut Slot, PinnedPart) -> Result<(), String>,
) {
    // Exactly one consuming launch pass. No replacement after a stop.
    for (slot, part) in slots.iter_mut().zip(parts) {
        if let Err(e) = launch(slot, part) {
            slot.audit.issue("launch_failed", e);
            break;
        }
    }
}

fn stop(
    out: &Path,
    row: Value,
    slots: &mut [Slot],
    mut terminate: impl FnMut(&mut Slot),
) -> Result<(), String> {
    let published = publish(&out.join("STOP.json"), &row);
    for slot in slots {
        terminate(slot);
    }
    published.map_err(|e| format!("T13 STOP publication failed ({e}): {row}"))?;
    Err(format!("T13 panel stopped: {row}"))
}

pub(super) fn supervise(
    parts: Vec<PinnedPart>,
    expected: Vec<Expected>,
    out: &Path,
) -> Result<(), String> {
    require(
        !parts.is_empty() && parts.len() == expected.len(),
        "T13 schedule mismatch",
    )?;
    let mut slots: Vec<_> = expected
        .into_iter()
        .enumerate()
        .map(|(index, part)| Slot::new(index, part))
        .collect();
    dispatch(&mut slots, parts, |slot, part| slot.launch(part, out));
    let mut common = None;
    loop {
        // Collect simultaneous conditions on all peers before choosing a
        // primary status. Only this supervisor's own children are in scope.
        for slot in &mut slots {
            slot.poll(out, &mut common);
        }
        if let Some(row) = stop_row(&slots) {
            return stop(out, row, &mut slots, |slot| {
                slot.terminate(out, &mut common)
            });
        }
        if slots.iter().all(|slot| slot.exit.is_some()) {
            return Ok(());
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(test)]
#[path = "proof/tests.rs"]
mod tests;
