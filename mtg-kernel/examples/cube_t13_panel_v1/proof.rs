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
use std::time::{Duration, Instant};

const PART: &str = "cube-t13-part/v2";
const ROW: &str = "cube-t13-row/v2";
const PROFILE: &str = "cube-hand/v2";

// Only selects a diagnostic for display. Every condition stays in the
// individual worker summaries and all of them prevent acceptance.
const DIAGNOSTICS: [&str; 10] = [
    "encoder_refusal",
    "technical_stop",
    "watchdog_stop",
    "launch_failed",
    "process_died",
    "proof_lost",
    "availability_stop",
    "status_error",
    "terminated_open_key",
    "terminated_before_start",
];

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
    // Only a byte count for the final recheck. These bytes are never a row,
    // evidence of a start or result, or part of the published prefix hash.
    unpublished: u64,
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
            unpublished: 0,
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
        DIAGNOSTICS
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

    // An inspector gap may precede the start's newline. A gap on a
    // previous key or a typed stop rules out any subsequent start.
    fn can_start(&self, key: u64) -> bool {
        !matches!(self.status(), Some("encoder_refusal" | "technical_stop"))
            && self.expired.is_none()
            && self.gap.as_ref().is_none_or(|gap| gap.key == key)
            && self.seals.len() as u64 == self.results
    }

    fn pair(&mut self, expected: &Expected, files: &FilesV1, row: Value) -> Result<(), String> {
        let key = expected.first + self.results;
        require(key < expected.end, "extra T13 row after scheduled range")?;
        if self.pending.is_none() {
            require(
                self.can_start(key),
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
                if ended {
                    require(len == length - self.offset, "short T13 journal read")?;
                    // Defer classification until record_exit has both the
                    // kill outcome and the observed exit.
                    self.unpublished = len;
                }
                return Ok(());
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
        // A completed result without its seal cannot be followed by another
        // key. Choose its key up front. The decoder reports validation and
        // transport faults through the same error channel, both final.
        let current = if self.results > self.seals.len() as u64 {
            next - 1
        } else {
            next.min(expected.end - 1)
        };
        let key = self
            .gap
            .as_ref()
            .or(self.expired.as_ref())
            .map_or(current, |r| r.key);
        let gap = match files.read_gap(key) {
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
        if exit.is_none() && self.status().is_none() && self.due(now) {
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
        // Always check the complete observed bytes (including any start)
        // and every prior seal. The exit disposition resolves an open key.
        if self.seals.len() as u64 != self.results {
            self.loss("unsealed T13 result at exit");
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
        let length = file.metadata().map_err(err)?.len();
        require(
            length.checked_sub(self.offset) == Some(self.unpublished)
                && self.unpublished <= REQUEST_LIMIT,
            "T13 journal has unread bytes",
        )?;
        let mut hash = Sha256::new();
        let mut buffer = [0; 32 * 1024];
        let mut seen = 0_u64;
        loop {
            let n = file.read(&mut buffer).map_err(err)?;
            if n == 0 {
                break;
            }
            let prefix = self.offset.saturating_sub(seen).min(n as u64) as usize;
            hash.update(&buffer[..prefix]);
            seen += n as u64;
            require(
                seen <= length && !buffer[prefix..n].contains(&b'\n'),
                "T13 journal grew or acquired a complete row",
            )?;
        }
        require(
            seen == length && hash.finalize() == self.hash.clone().finalize(),
            "T13 journal changed after observation",
        )
    }

    fn finish(
        &mut self,
        expected: &Expected,
        files: &FilesV1,
        success: bool,
        interrupted: Option<Interrupted>,
    ) {
        let end = expected.first + self.results;
        if self.unpublished != 0 && interrupted.is_none() {
            self.loss("partial T13 journal at exit");
        }
        if self.pending.is_some() && interrupted.is_none() {
            self.loss("incomplete T13 pair at exit");
        }
        if success && end != expected.end {
            self.loss("T13 exit 0 without every scheduled result");
        }
        // A process may die before opening its proof directory. Any start
        // or worker evidence means the directory must already exist.
        let path = files.directory();
        if !success
            && self.offset == 0
            && self.unpublished == 0
            && self.live.is_none()
            && self.gap.is_none()
            && matches!(path.try_exists(), Ok(false))
        {
            return;
        }
        if let Err(e) = check_directory(path, expected.first..end, interrupted) {
            self.loss(e);
        }
    }
}

// The worker arms the inspector before writing the start. Only a complete
// start can leave an unpaired seal eligible for structural inspection.
enum Interrupted {
    BeforeStart,
    Open { key: u64, final_file: bool },
}

fn check_directory(
    path: &Path,
    keys: std::ops::Range<u64>,
    interrupted: Option<Interrupted>,
) -> Result<(), String> {
    let mut names: BTreeSet<_> = keys.map(|key| format!("seal-{key:05}.json")).collect();
    let (inspector, stage) = match interrupted {
        None => (false, None),
        Some(Interrupted::BeforeStart) => (true, None),
        Some(Interrupted::Open { key, final_file }) => {
            let seal = format!("seal-{key:05}.json");
            if final_file {
                names.insert(seal.clone());
            }
            (!final_file, Some(format!("{seal}.tmp")))
        }
    };
    let mut staged = false;
    for entry in fs::read_dir(path).map_err(err)? {
        let entry = entry.map_err(err)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or("invalid T13 proof filename")?;
        // The worker serializes publication. One in-flight temporary file
        // can coexist with its final hard link until the staging unlink.
        // Its bytes are never read or used as evidence.
        let staging = stage.as_deref() == Some(name)
            || (inspector && matches!(name, "live.tmp" | "gap.json.tmp"));
        require(
            entry.file_type().map_err(err)?.is_file()
                && (matches!(name, "live.json" | "gap.json")
                    || names.remove(name)
                    || (staging && !staged)),
            "extra or partial T13 proof at exit",
        )?;
        staged |= staging;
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

// A failed check is terminal. Only a successful observation is reread for
// immutability, and absence at the time of STOP permits a later publication.
enum FinishProbe {
    Unseen,
    Seen(RecordV1),
    Failed,
}

struct Slot {
    index: usize,
    expected: Expected,
    worker: Option<Worker>,
    pid: Option<u32>,
    files: Option<FilesV1>,
    exit: Option<Exit>,
    audit: Audit,
    // Cleanup only. A probe may rule out a finishing worker or reveal a
    // later change, but cannot increment the verified result or seal counts.
    probe: FinishProbe,
    kill_failed: bool,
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
            probe: FinishProbe::Unseen,
            kill_failed: false,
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

    // Without the result there is no independent count to pass to
    // FilesV1::read_seal. Inspect only the outstanding final file, using
    // the bounded RecordV1 wire. A later result must still go through pair.
    fn open_seal(&self, key: u64) -> Result<Option<RecordV1>, String> {
        let files = self.files.as_ref().ok_or("missing T13 proof binding")?;
        let path = files.directory().join(format!("seal-{key:05}.json"));
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(err(e)),
        };
        require(
            metadata.is_file() && metadata.len() <= 1024,
            "invalid T13 open seal file",
        )?;
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(err)?
            .take(1025)
            .read_to_end(&mut bytes)
            .map_err(err)?;
        let seal: RecordV1 = serde_json::from_slice(&bytes).map_err(err)?;
        let mut canonical = serde_json::to_vec(&seal).map_err(err)?;
        canonical.push(b'\n');
        require(
            bytes.len() as u64 == metadata.len()
                && canonical == bytes
                && seal.schema == "cube-t13-worker-proof/v1"
                && Some(seal.pid) == self.pid
                && seal.part_sha256 == self.expected.sha256
                && seal.key == key
                && seal.event == EventV1::Seal
                && seal.accepted <= 32_768
                && (seal.accepted == 0) == seal.last_accepted_ns.is_none(),
            "invalid T13 open seal identity or count",
        )?;
        let last = seal.last_accepted_ns.unwrap_or(seal.started_ns);
        let span = last.checked_sub(seal.started_ns).ok_or("T13 seal start")?;
        let tail = seal.observed_ns.checked_sub(last).ok_or("T13 seal time")?;
        require(
            tail <= seal.max_gap_ns
                && (seal.max_gap_ns == tail || seal.max_gap_ns <= span)
                && span <= seal.max_gap_ns.saturating_mul(seal.accepted)
                && self.audit.seals.last().is_none_or(|s| follows(s, &seal))
                && self.audit.live.as_ref().is_none_or(|s| follows(s, &seal))
                && self
                    .audit
                    .gap
                    .as_ref()
                    .map_or(!seal.expired(), |gap| matches_gap(gap, &seal)),
            "inconsistent T13 open seal timeline",
        )?;
        Ok(Some(seal))
    }

    fn finishing(&mut self) -> bool {
        let key = self.expected.first + self.audit.results;
        let Some(gap) = &self.audit.gap else {
            return false;
        };
        if self.exit.is_some()
            || self.audit.pending.is_none()
            || gap.key != key
            || !self.audit.issues.contains_key("watchdog_stop")
            || self.audit.issues.contains_key("proof_lost")
        {
            return false;
        }
        // Only finish itself or an already published matching seal proves
        // that play has returned. The first gap precludes the next key.
        match self.open_seal(key) {
            Ok(None) => gap.event == EventV1::GapAtFinish,
            Ok(Some(seal)) => {
                self.probe = FinishProbe::Seen(seal);
                true
            }
            Err(e) => {
                self.probe = FinishProbe::Failed;
                self.audit.loss(e);
                false
            }
        }
    }

    fn interrupted(&mut self, requested: bool) -> Option<Interrupted> {
        let key = self.expected.first + self.audit.results;
        if self.audit.pending.is_none() {
            if matches!(
                &self.probe,
                FinishProbe::Seen(saved) if self.audit.seals.last() != Some(saved)
            ) {
                self.audit.loss("T13 finishing seal changed before result");
            }
            if requested && key < self.expected.end && self.audit.can_start(key) {
                // Only zero-step inspection can precede a successful start
                // write. Finish without a start can follow a failed write.
                if self.audit.live.as_ref().is_some_and(|r| r.accepted != 0)
                    || self
                        .audit
                        .gap
                        .as_ref()
                        .is_some_and(|r| r.accepted != 0 || r.event != EventV1::GapWhileLive)
                {
                    self.audit.loss("T13 progress without a complete start");
                }
                self.audit.issue(
                    "terminated_before_start",
                    format!("termination requested with no complete start observed for key {key}"),
                );
                return Some(Interrupted::BeforeStart);
            }
            return None;
        }
        if !requested {
            return None;
        }
        self.audit.issue(
            "terminated_open_key",
            format!("termination requested with key {key} unresolved"),
        );
        if matches!(self.probe, FinishProbe::Failed) {
            return Some(Interrupted::Open {
                key,
                final_file: false,
            });
        }
        let final_file = match self.open_seal(key) {
            Ok(record) => {
                if matches!(
                    &self.probe,
                    FinishProbe::Seen(saved) if record.as_ref() != Some(saved)
                ) {
                    self.audit.loss("T13 finishing seal changed or disappeared");
                }
                record.is_some()
            }
            Err(e) => {
                self.audit.loss(e);
                false
            }
        };
        Some(Interrupted::Open { key, final_file })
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
        let requested = !exit.success && exit.termination_requested && !self.kill_failed;
        let interrupted = self.interrupted(requested);
        if let Some(files) = &self.files {
            self.audit
                .finish(&self.expected, files, exit.success, interrupted);
        } else {
            self.audit.loss("exit without T13 proof binding");
        }
        if !exit.success
            && !requested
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
        // STOP is immutable and may predate the typed result. Retain the
        // actual row on failure only, without changing the clean exit wire.
        if matches!(
            self.audit.status(),
            Some("encoder_refusal" | "technical_stop")
        ) {
            row["last_event"] = json!(self.audit.last_event);
        }
        let path = out.join(format!("worker-{:03}.exit.json", self.index));
        if let Err(e) = publish(&path, &row) {
            eprintln!("T13 exit publication failed ({e}): {row}");
            self.audit.issue("status_error", e);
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

    // Return true when this slot can be reaped. Check for a natural exit
    // immediately before any kill, including at the shared deadline.
    fn signal(&mut self, force: bool) -> bool {
        if self.exit.is_some() {
            return true;
        }
        let Some(worker) = &mut self.worker else {
            return true;
        };
        let observed = worker
            .process
            .try_wait()
            .map(|status| status.map(|s| Exit::observed(s, false)));
        self.after_exit_check(force, observed, |slot| {
            slot.worker.as_mut().unwrap().process.kill()
        })
    }

    fn after_exit_check(
        &mut self,
        force: bool,
        observed: std::io::Result<Option<Exit>>,
        kill: impl FnOnce(&mut Self) -> std::io::Result<()>,
    ) -> bool {
        match observed {
            Ok(Some(exit)) => {
                self.exit = Some(exit);
                return true;
            }
            Ok(None) if !force && !self.audit.issues.contains_key("status_error") => return false,
            Ok(None) => {}
            Err(e) => self.audit.issue("status_error", err(e)),
        }
        if let Err(e) = kill(self) {
            self.kill_failed = true;
            self.audit.issue("status_error", err(e));
        }
        true
    }

    fn reap(&mut self, out: &Path, common: &mut Option<Value>) {
        let Some(worker) = self.worker.as_mut().filter(|w| !w.finished) else {
            return;
        };
        let exit = if let Some(exit) = self.exit.take() {
            exit
        } else {
            match worker.process.wait() {
                Ok(status) => Exit::observed(status, true),
                Err(e) => {
                    self.audit.issue("status_error", err(e));
                    return;
                }
            }
        };
        // Preserve any last rows or an unwind latch racing the STOP write.
        if let Some(files) = &self.files {
            self.audit
                .observe(&self.expected, files, &worker.journal, true, Instant::now());
        }
        self.compare_loaded(common);
        self.record_exit(exit, out);
    }
}

fn stop_row(slots: &[Slot]) -> Option<Value> {
    let failed = DIAGNOSTICS.into_iter().find_map(|code| {
        slots
            .iter()
            .filter(|slot| slot.audit.issues.contains_key(code))
            .min_by_key(|slot| slot.index)
    })?;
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
    cleanup: impl FnOnce(&mut [Slot]),
) -> Result<(), String> {
    let published = publish(&out.join("STOP.json"), &row);
    cleanup(slots);
    published.map_err(|e| format!("T13 STOP publication failed ({e}): {row}"))?;
    Err(format!("T13 panel stopped: {row}"))
}

// STOP has already been attempted. This budget is solely for a finishing
// worker to flush its journal. It never renews game or worker availability.
fn shutdown(
    slots: &mut [Slot],
    now: impl Fn() -> Instant,
    mut pause: impl FnMut(Duration),
    mut signal: impl FnMut(&mut Slot, bool) -> bool,
    mut reap: impl FnMut(&mut Slot),
) {
    let deadline = now() + POLL * 2;
    let mut immediate = Vec::new();
    let mut candidates = Vec::new();
    for slot in slots {
        if slot.exit.is_none() && slot.audit.gap.is_some() && slot.audit.pending.is_some() {
            candidates.push(slot);
        } else {
            signal(slot, true);
            immediate.push(slot);
        }
    }
    let mut finishing = Vec::new();
    for slot in candidates {
        if now() < deadline && slot.finishing() {
            finishing.push(slot);
        } else {
            signal(slot, true);
            immediate.push(slot);
        }
    }
    // No peer or still-blocked game waits for a finisher. Cleanup time
    // consumes the same budget for every remaining child.
    for slot in immediate {
        reap(slot);
    }
    while !finishing.is_empty() && now() < deadline {
        finishing.retain_mut(|slot| {
            if signal(slot, false) {
                reap(slot);
                false
            } else {
                true
            }
        });
        let left = deadline.saturating_duration_since(now());
        if !finishing.is_empty() && !left.is_zero() {
            pause(POLL.min(left));
        }
    }
    for slot in &mut finishing {
        signal(slot, true);
    }
    for slot in finishing {
        reap(slot);
    }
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
            return stop(out, row, &mut slots, |slots| {
                shutdown(
                    slots,
                    Instant::now,
                    std::thread::sleep,
                    Slot::signal,
                    |slot| slot.reap(out, &mut common),
                );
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
