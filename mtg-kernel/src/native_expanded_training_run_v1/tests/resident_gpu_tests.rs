//! E4 M1: the resident batched GPU learner through the production run
//! driver. Every test here needs a real GPU and runs only when asked
//! (`--ignored`), one at a time (`--test-threads=1`): the device is
//! process-wide.
//!
//! * `m1_resident_in_process_matrix`: the CPU v2 reference, then the
//!   resident GPU run, every publication crash point with the device alive
//!   across crash and resume, the device fault cases, stale and altered
//!   resident states, the v2 checkpoint record and the width-128 learner.
//!   Every row compares the whole run directory with the uninterrupted run
//!   (`normalized_run_v1`).
//! * `m1_resident_emit_config` and `m1_resident_child_run`: the roles an
//!   outside runner uses for process-death cases (a fresh process resumes).
//!
//! Environment: `MTG_M1_GPU` (ordinal, default 0), `MTG_M1_OUT` (a
//! directory for `matrix.jsonl`), `MTG_M1_CRASH_STRIDE` (every Nth publication
//! index; default 1, all of them),
//! `MTG_M1_ITERATIONS` (default 3).

use super::*;
use crate::durable_publication_v1::crash_points_for_test_v1::{with_crash_point_v1, CrashPointV1};
use crate::expanded_deck_training_v1::PregameAdvantageV1;
use crate::gpu_exact_v1::batched_v2;
use std::collections::BTreeMap;
use std::time::Instant;

fn gae_loss_m1() -> ExpandedLossSelectionV1 {
    ExpandedLossSelectionV1::GaeAdvantageValueV1 {
        gamma: 1.0,
        lambda: 0.9,
        entropy_coefficient: 0.0,
        pregame_advantage: PregameAdvantageV1::Gae,
        pregame_announcement_step_scale: None,
    }
}

/// The net-8 portable arithmetic-v2 config the matrix runs: the parallel
/// two-episode schedule, extended to `iterations` iterations.
fn resident_config_v1(label: &str, iterations: usize) -> NativeExpandedTrainingRunV1 {
    let mut config = parallel_two_iteration_config_v1(label);
    config.training_math = TrainingMathV1::PortableV1;
    config.update_backward_execution = UpdateBackwardExecutionV1::FixedTreeV1;
    while config.iterations.len() < iterations {
        let index = config.iterations.len() as u64;
        let mut next = config.iterations[1].clone();
        for (n, scheduled) in next.episodes.iter_mut().enumerate() {
            scheduled.episode.id = format!("{label}-iter-{index}-{n}");
            scheduled.episode.seed += 7_919 * index;
        }
        config.iterations.push(next);
    }
    config.validate_v1().unwrap();
    config
}

/// The width-128 portable arithmetic-v2 config (`fixed_tree_tests`'s
/// fixture), extended to `iterations` iterations.
fn wide_config_v1(label: &str, iterations: usize) -> NativeExpandedTrainingRunV1 {
    use crate::expanded_deck_training_v1::w_learner_v1::{
        encode_w_state_v1, WLearnerSourceV1, W_LEARNER_SOURCE_SCHEMA_V1,
    };
    use crate::native_policy_train_step_v1::NativePolicyValueTrainStateWideV1;
    use crate::native_policy_value_net_v1::{
        NativePolicyValueModelConfigV1, NativePolicyValueNetWideV1,
    };
    let mut config =
        real_two_iteration_config_v1(label, gae_loss_m1(), ExpandedUpdateBackendV1::Cpu);
    let mut initial = NativePolicyValueTrainStateWideV1::new_wide_v1(
        NativePolicyValueNetWideV1::runner_fixed_wide_v1(
            NativePolicyValueModelConfigV1::contract_wide_v1(),
        )
        .unwrap(),
    )
    .unwrap();
    initial.set_training_math_dims_v1(TrainingMathV1::PortableV1);
    let bytes = encode_w_state_v1(&initial).unwrap();
    let path = config
        .initial_source
        .play_import
        .path
        .with_file_name("initial-wide.bin");
    fs::write(&path, &bytes).unwrap();
    config.initial_source.w_learner = Some(Box::new(WLearnerSourceV1 {
        schema: W_LEARNER_SOURCE_SCHEMA_V1.into(),
        initial: PinnedFileV1 {
            path,
            sha256: digest(&bytes),
        },
    }));
    config.record_format = crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V1;
    config.training_math = TrainingMathV1::PortableV1;
    config.update_backward_execution = UpdateBackwardExecutionV1::FixedTreeV1;
    config.preparation_workers = 2;
    while config.iterations.len() < iterations {
        let index = config.iterations.len() as u64;
        let mut next = config.iterations[1].clone();
        for (n, scheduled) in next.episodes.iter_mut().enumerate() {
            scheduled.episode.id = format!("{label}-iter-{index}-{n}");
            scheduled.episode.seed += 7_919 * index;
        }
        config.iterations.push(next);
    }
    config.validate_v1().unwrap();
    config
}

// ------------------------------------------------------------ comparison

/// `NNNNNN` when `part` is exactly an attempt directory's name,
/// `attempt-NNNNNN` (six digits).
fn attempt_number_v1(part: &str) -> Option<&str> {
    let number = part.strip_prefix("attempt-")?;
    (number.len() == 6 && number.bytes().all(|b| b.is_ascii_digit())).then_some(number)
}

/// A run-relative path's comparison key, and its iteration and attempt when
/// it lies in an iteration's attempt directory, `iterations/<n>/attempt-NNNNNN/...`
/// (the attempt directory directly under an iteration directory). Only those
/// merge (rule 1): their key names the attempt `attempt-N`. Any other path is
/// its own key, verbatim, whatever `attempt-` text it holds (Astra round 4,
/// finding 4).
fn attempt_key_v1(relative: &Path) -> (String, Option<(String, String)>) {
    let parts: Vec<String> = relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let sep = std::path::MAIN_SEPARATOR_STR;
    let in_iteration = parts.len() >= 4
        && parts[0] == "iterations"
        && !parts[1].is_empty()
        && parts[1].bytes().all(|b| b.is_ascii_digit());
    if in_iteration {
        if let Some(number) = attempt_number_v1(parts[2].as_str()) {
            let place = (parts[..2].join(sep), number.to_owned());
            let mut key = parts.clone();
            key[2] = "attempt-N".to_owned();
            return (key.join(sep), Some(place));
        }
    }
    (parts.join(sep), None)
}

/// Text (a JSON string or key) with the attempt directories of the paths it
/// holds named `attempt-N`: `iterations<sep><n><sep>attempt-NNNNNN` followed
/// by a separator or the end, with `iterations` a whole word (not after a
/// letter, digit or `_`); separators are `/` and `\`. Other `attempt-` text
/// stays verbatim.
fn normalize_attempt_paths_v1(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_sep = |b: u8| b == b'/' || b == b'\\';
    let back = |mut j: usize, pick: &dyn Fn(u8) -> bool| {
        while j > 0 && pick(bytes[j - 1]) {
            j -= 1;
        }
        j
    };
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut search) = (0, 0);
    while let Some(found) = text[search..].find("attempt-") {
        let at = search + found;
        search = at + 1;
        let end = at + 14;
        let digits = bytes.len() >= end && bytes[at + 8..end].iter().all(u8::is_ascii_digit);
        let bounded = end == bytes.len() || (end < bytes.len() && is_sep(bytes[end]));
        if !digits || !bounded {
            continue;
        }
        // Back from the attempt directory: separators, the iteration number,
        // separators, then `iterations` as a whole word.
        let a = back(at, &is_sep);
        let b = back(a, &|c: u8| c.is_ascii_digit());
        let c = back(b, &is_sep);
        let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
        let named =
            text[..c].ends_with("iterations") && (c == 10 || (c > 10 && !word(bytes[c - 11])));
        if a == at || b == a || c == b || !named {
            continue;
        }
        out.push_str(&text[copied..at + 8]);
        out.push('N');
        copied = end;
        search = end;
    }
    out.push_str(&text[copied..]);
    out
}

fn timing_key(key: &str) -> bool {
    ["seconds", "elapsed", "timing", "profile", "_ns"]
        .iter()
        .any(|part| key.contains(part))
}

// ---- The recovery comparator (resumed runs against the uninterrupted one;
// also D and K's uninterrupted runs against the reference).
//
// Every normalization, what it neutralizes and why (each affected file's
// content is still compared directly):
// 1. merged attempt view: copies of one file in an iteration's attempt
//    directories (`iterations/<n>/attempt-NNNNNN/...`, the attempt directory
//    directly under an iteration directory) merge under `attempt-N`, the
//    highest attempt's copy winning (a resumed iteration may reuse an
//    earlier attempt's collection); `attempt-` text anywhere else (another
//    directory, a file name) is compared verbatim (Astra round 4, finding 4);
// 2. the run directory, in its plain and canonical (`\\?\`) forms, becomes
//    `<RUN>` inside JSON string fields; in JSON string fields and keys, the
//    attempt directory of a path (`iterations<sep><n><sep>attempt-NNNNNN`)
//    becomes `attempt-N`, by the same rule;
// 3. any 64-hex string that is the sha256 of a file in the run (a pin's
//    digest, or a loose field such as `output_identity.checkpoint_sha256`)
//    becomes `<FILE:normalized name>`: such digests differ only through
//    attempt paths embedded in the hashed file, and that file is itself in
//    the comparison;
// 4. `episodes_sha256` becomes `<DERIVED>`: the digest of the resolved
//    episode specs, which embed the opponent checkpoint's pin; the episode
//    files carrying the same specs are compared;
// 5. timing members are dropped; `run.lock`, staging files and the driver's
//    `restarts.log` (written only after a restart) are left out.
// No byte of a binary record is rewritten (M1 exit review, finding 4). A v2
// checkpoint container (`checkpoint_container_v1`) is split by its layout:
// its JSON document is normalized as JSON (rules 2 to 5, on its fields
// only), and its header constants, section table and tensor data are
// compared exactly, as entries of their own. Normalization is chosen by
// known record format only (that container, or a `.json` file that parses
// as JSON); every other file is an unknown format and is compared verbatim
// (Astra round 2, finding 2).
//
// Keys (Astra round 3, finding 4): a container's sections are keyed in a
// namespace of their own (`EntryV1::Section`), which no file entry
// (`EntryV1::File`) can take. Two names that normalize to one key (two JSON
// keys of one object naming one attempt directory) are a collision: no value
// overwrites another, and each collision counts as a difference, so a
// comparison involving one never passes. Rule 1's merge of an iteration's
// attempts (different attempt numbers) is the only intended merge.
//
// Used for resumed runs against the uninterrupted one, and for D and K's
// uninterrupted runs against the reference. CPU-vs-GPU identity never uses
// this comparator: see `raw_identity_v1`.

/// A key of the recovery comparator's view: a file of the run, by its
/// normalized relative path, or one section of the v2 checkpoint container
/// at such a path. Sections are their own variant, so no file entry can take
/// a section's key.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EntryV1 {
    File(String),
    Section(String, &'static str),
}

impl EntryV1 {
    /// The file's normalized path (for a section, its container's).
    fn path(&self) -> &str {
        match self {
            Self::File(path) | Self::Section(path, _) => path,
        }
    }
}

impl std::fmt::Display for EntryV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(path) => f.write_str(path),
            Self::Section(path, section) => write!(f, "{path} (container section {section})"),
        }
    }
}

/// The recovery comparator's view of a run directory: its entries, and every
/// normalized-key collision found while building them (each a difference).
#[derive(Clone)]
struct RunViewV1 {
    entries: BTreeMap<EntryV1, Vec<u8>>,
    collisions: Vec<String>,
}

/// A v2 checkpoint container's parts: the constant header, the JSON
/// document, the section table and the tensor data.
type ContainerPartsV1<'a> = (&'a [u8], &'a [u8], &'a [u8], &'a [u8]);

/// A v2 checkpoint container's parts by its layout: the constant header
/// (magic, version, reserved), the JSON document, the section table, and the
/// tensor data from the data start (the first multiple of 256 at or after
/// the table's end; the padding before it must be zeros). None for any other
/// bytes.
fn container_parts_v1(bytes: &[u8]) -> Option<ContainerPartsV1<'_>> {
    if bytes.len() < 32 || &bytes[..8] != b"MTGCKPT\0" {
        return None;
    }
    let document_length =
        usize::try_from(u64::from_le_bytes(bytes[16..24].try_into().ok()?)).ok()?;
    let table_length = usize::try_from(u64::from_le_bytes(bytes[24..32].try_into().ok()?)).ok()?;
    let document_end = 32usize.checked_add(document_length)?;
    let table_end = document_end.checked_add(table_length)?;
    let data_start = table_end.div_ceil(256).checked_mul(256)?;
    if data_start > bytes.len() || bytes[table_end..data_start].iter().any(|b| *b != 0) {
        return None;
    }
    Some((
        &bytes[..16],
        &bytes[32..document_end],
        &bytes[document_end..table_end],
        &bytes[data_start..],
    ))
}

/// Normalizes one JSON value of the file `file` in place (rules 2 to 5).
/// Two keys of one object that normalize to one key are recorded in
/// `collisions`; the first stays and the second is not written over it.
fn normalize_json(
    value: &mut Value,
    runs: &[String],
    files: &BTreeMap<String, String>,
    file: &str,
    collisions: &mut Vec<String>,
) {
    match value {
        Value::String(text) => {
            if text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit()) {
                if let Some(name) = files.get(text.as_str()) {
                    *text = format!("<FILE:{name}>");
                    return;
                }
            }
            for run in runs {
                if text.contains(run.as_str()) {
                    *text = text.replace(run.as_str(), "<RUN>");
                }
            }
            if text.contains("attempt-") {
                *text = normalize_attempt_paths_v1(text);
            }
        }
        Value::Object(map) => {
            map.retain(|key, _| !timing_key(key));
            // Attempt directories in keys too (maps keyed by a path). A key that
            // normalizes to one already present is a collision: recorded,
            // never written over the first.
            if map.keys().any(|key| key.contains("attempt-")) {
                let entries = std::mem::take(map);
                for (key, item) in entries {
                    let normalized = normalize_attempt_paths_v1(&key);
                    if map.contains_key(&normalized) {
                        collisions.push(format!("{file}: JSON key {key} normalizes to the key {normalized} already present"));
                    } else {
                        map.insert(normalized, item);
                    }
                }
            }
            for (key, item) in map.iter_mut() {
                if key == "episodes_sha256" {
                    *item = json!("<DERIVED>");
                } else {
                    normalize_json(item, runs, files, file, collisions);
                }
            }
        }
        Value::Array(items) => {
            for item in items.iter_mut() {
                normalize_json(item, runs, files, file, collisions);
            }
        }
        _ => {}
    }
}

/// The recovery comparator's view of a run directory (see above). Returns the
/// view and the number of iterations that took more than one attempt.
fn normalized_run_v1(directory: &Path) -> (RunViewV1, usize) {
    let mut runs = vec![directory.to_string_lossy().to_string()];
    if let Ok(canonical) = directory.canonicalize() {
        runs.insert(0, canonical.to_string_lossy().to_string());
    }
    let all = files_under_v1(directory);
    let files: BTreeMap<String, String> = all
        .iter()
        .map(|(path, bytes)| (digest(bytes), attempt_key_v1(path).0))
        .collect();
    let mut chosen: BTreeMap<String, (String, PathBuf)> = BTreeMap::new();
    let mut multi = std::collections::BTreeSet::new();
    let mut collisions = Vec::new();
    for path in all.keys() {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        if name == "run.lock"
            || name == "restarts.log"
            || (name.starts_with('.') && name.contains(".stage"))
        {
            continue;
        }
        let (key, place) = attempt_key_v1(path);
        let attempt = match place {
            Some((iteration, number)) => {
                if number != "000000" {
                    multi.insert(iteration);
                }
                number
            }
            None => String::new(),
        };
        match chosen.get(&key) {
            // Rule 1: a higher attempt's copy of the same file wins.
            Some((existing, _)) if existing.as_str() < attempt.as_str() => {
                chosen.insert(key, (attempt, path.clone()));
            }
            Some((existing, _)) if existing.as_str() > attempt.as_str() => {}
            // Two files of one attempt with one key (not reachable with
            // structural keys; kept as a collision).
            Some((_, other)) => collisions.push(format!(
                "files {} and {} normalize to the name {key}",
                other.display(),
                path.display()
            )),
            None => {
                chosen.insert(key, (attempt, path.clone()));
            }
        }
    }
    let mut out = BTreeMap::new();
    for (key, (_, path)) in chosen {
        let raw = &all[&path];
        // The v2 checkpoint container (named .json): its document as JSON;
        // its header constants, table and tensors exactly, as sections.
        if let Some((head, document, table, data)) = container_parts_v1(raw) {
            // A document that does not parse (an altered byte) is compared
            // verbatim.
            let document = match serde_json::from_slice::<Value>(document) {
                Ok(mut value) => {
                    normalize_json(&mut value, &runs, &files, &key, &mut collisions);
                    serde_json::to_vec(&value).unwrap()
                }
                Err(_) => document.to_vec(),
            };
            out.insert(EntryV1::Section(key.clone(), "head"), head.to_vec());
            out.insert(EntryV1::Section(key.clone(), "table"), table.to_vec());
            out.insert(EntryV1::Section(key.clone(), "tensors"), data.to_vec());
            out.insert(EntryV1::File(key), document);
            continue;
        }
        // The other known record format: a JSON record (a `.json` file that
        // parses as JSON), normalized in its fields. Any other file is an
        // unknown format and is compared verbatim.
        let parsed = if key.ends_with(".json") {
            serde_json::from_slice::<Value>(raw).ok()
        } else {
            None
        };
        let bytes = match parsed {
            Some(mut value) => {
                normalize_json(&mut value, &runs, &files, &key, &mut collisions);
                serde_json::to_vec(&value).unwrap()
            }
            None => raw.clone(),
        };
        out.insert(EntryV1::File(key), bytes);
    }
    (
        RunViewV1 {
            entries: out,
            collisions,
        },
        multi.len(),
    )
}

/// CPU-vs-GPU identity: NO normalization of any kind and no options. The
/// committed checkpoints (`checkpoint.json`, `*.bin`) and the trajectories
/// (`episode-*.json`) as raw bytes, and each update record's state and loss
/// fields exactly, at the same paths.
fn raw_identity_v1(directory: &Path) -> BTreeMap<String, Vec<u8>> {
    const FIELDS: [&str; 9] = [
        "before_state_sha256",
        "after_state_sha256",
        "adam_step",
        "loss",
        "policy_sum",
        "value_sum",
        "policy_substeps",
        "physical_decisions",
        "checkpoint",
    ];
    let mut out = BTreeMap::new();
    for (path, bytes) in files_under_v1(directory) {
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let key = path.to_string_lossy().to_string();
        if name == "checkpoint.json" || name.ends_with(".bin") || name.starts_with("episode-") {
            out.insert(key, bytes);
        } else if name == "update.json" {
            let record: Value = serde_json::from_slice(&bytes).unwrap();
            let subset: serde_json::Map<String, Value> = FIELDS
                .iter()
                .map(|f| {
                    (
                        (*f).to_owned(),
                        record.get(*f).cloned().unwrap_or(Value::Null),
                    )
                })
                .collect();
            out.insert(key, serde_json::to_vec(&Value::Object(subset)).unwrap());
        }
    }
    out
}

fn copy_tree_v1(from: &Path, to: &Path) {
    for (relative, bytes) in files_under_v1(from) {
        let target = to.join(relative);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, bytes).unwrap();
    }
}

/// Every difference between two maps, by key.
fn map_differences_v1<K: Ord + std::fmt::Display>(
    reference: &BTreeMap<K, Vec<u8>>,
    candidate: &BTreeMap<K, Vec<u8>>,
) -> Vec<String> {
    let mut differences = Vec::new();
    for (key, bytes) in reference {
        match candidate.get(key) {
            None => differences.push(format!("missing {key}")),
            Some(other) if other != bytes => differences.push(format!("differs {key}")),
            Some(_) => {}
        }
    }
    for key in candidate.keys() {
        if !reference.contains_key(key) {
            differences.push(format!("extra {key}"));
        }
    }
    differences
}

/// Every difference between two normalized runs: each collision in either
/// view (a collision is a difference, so a comparison involving one never
/// passes), then by entry.
fn run_differences_v1(reference: &RunViewV1, candidate: &RunViewV1) -> Vec<String> {
    let mut differences: Vec<String> = reference
        .collisions
        .iter()
        .map(|c| format!("collision in the reference: {c}"))
        .collect();
    differences.extend(
        candidate
            .collisions
            .iter()
            .map(|c| format!("collision: {c}")),
    );
    differences.extend(map_differences_v1(&reference.entries, &candidate.entries));
    differences
}

/// The final identity's state digest and step: compared exactly.
fn final_identity(result: &Value) -> (Value, Value) {
    (
        result["actual_identity"]["state_sha256"].clone(),
        result["actual_identity"]["adam_step"].clone(),
    )
}

// ------------------------------------------------------------ records

struct MatrixV1 {
    out: Option<PathBuf>,
    rows: Vec<Value>,
    failures: Vec<String>,
}

impl MatrixV1 {
    fn row(&mut self, mut row: Value, ok: bool) {
        row["ok"] = json!(ok);
        let line = row.to_string();
        eprintln!("M1_MATRIX {line}");
        if let Some(out) = &self.out {
            use std::io::Write;
            let mut file = fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(out.join("matrix.jsonl"))
                .unwrap();
            writeln!(file, "{line}").unwrap();
        }
        if !ok {
            self.failures.push(row["case"].to_string());
        }
        self.rows.push(row);
    }
}

fn log_delta(before: &batched_v2_log::Log, after: &batched_v2_log::Log) -> Value {
    json!({
        "reuses": after.reuses - before.reuses,
        "reloads": after.reloads.iter().map(|(k, v)| (k.clone(), v - before.reloads.get(k).copied().unwrap_or(0)))
            .filter(|(_, v)| *v > 0).collect::<BTreeMap<_, _>>(),
        "promotions": after.promotions - before.promotions,
        "invalidations": after.invalidations - before.invalidations,
        "rebuilds": after.rebuilds - before.rebuilds,
        "candidates_discarded": after.candidates_discarded - before.candidates_discarded,
        "faults_fired": after.faults_fired[before.faults_fired.len().min(after.faults_fired.len())..].to_vec(),
    })
}

mod batched_v2_log {
    pub(super) type Log = crate::gpu_exact_v1::batched_v2::ResidentLogV2;
}

fn take_log() -> batched_v2_log::Log {
    batched_v2::log_for_test()
}

/// Runs `config` once, then (after an error) resumes it with no fault armed,
/// and compares the result with the uninterrupted reference.
#[allow(clippy::too_many_arguments)]
fn faulted_row(
    matrix: &mut MatrixV1,
    case: &str,
    config: &NativeExpandedTrainingRunV1,
    fault: &str,
    expect_error: bool,
    reference: &RunViewV1,
    reference_identity: &(Value, Value),
) {
    let _ = fs::remove_dir_all(&config.output_directory);
    let started = Instant::now();
    let before = take_log();
    batched_v2::set_fault_for_test(Some(fault));
    let first = run_native_expanded_training_v1(config, None);
    let fired = batched_v2::fault_fired_for_test();
    batched_v2::set_fault_for_test(None);
    let first_error = first.as_ref().err().cloned();
    let resumed = if first.is_err() {
        run_native_expanded_training_v1(config, None)
    } else {
        first
    };
    let after = take_log();
    let (row_ok, detail) = match &resumed {
        Ok(result) => {
            let (candidate, incomplete) = normalized_run_v1(&config.output_directory);
            let differences = run_differences_v1(reference, &candidate);
            let identity = final_identity(result);
            (
                differences.is_empty()
                    && &identity == reference_identity
                    && fired
                    && (first_error.is_some() == expect_error),
                json!({"differences": differences, "incomplete_attempts": incomplete,
                    "identity_equal": &identity == reference_identity}),
            )
        }
        Err(error) => (false, json!({"resume_error": error})),
    };
    matrix.row(
        json!({"case": case, "fault": fault, "fired": fired, "first_error": first_error,
            "detail": detail, "resident": log_delta(&before, &after),
            "seconds": started.elapsed().as_secs_f64()}),
        row_ok,
    );
    let _ = fs::remove_dir_all(&config.output_directory);
}

fn ordinal_v1() -> usize {
    std::env::var("MTG_M1_GPU")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

fn iterations_v1() -> usize {
    std::env::var("MTG_M1_ITERATIONS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3)
}

#[test]
#[ignore = "requires a real GPU; explicit E4 M1 execution only"]
fn m1_resident_in_process_matrix() {
    let out = std::env::var_os("MTG_M1_OUT").map(PathBuf::from);
    if let Some(out) = &out {
        fs::create_dir_all(out).unwrap();
    }
    let mut matrix = MatrixV1 {
        out,
        rows: Vec::new(),
        failures: Vec::new(),
    };
    let iterations = iterations_v1();
    let config = resident_config_v1("m1-resident", iterations);
    let directory = config.output_directory.clone();
    let parent = directory.parent().unwrap().to_path_buf();
    let wide = wide_config_v1("m1-wide", iterations);
    let mut record_v2 = resident_config_v1("m1-record-v2", iterations);
    record_v2.record_format = crate::expanded_deck_training_v1::CheckpointRecordFormatV1::V2;
    record_v2.validate_v1().unwrap();

    // ---- A: the CPU v2 references, before any device is installed.
    let mut references = BTreeMap::new();
    for (name, run) in [
        ("net8", &config),
        ("wide", &wide),
        ("record-v2", &record_v2),
    ] {
        let _ = fs::remove_dir_all(&run.output_directory);
        let started = Instant::now();
        let result = run_native_expanded_training_v1(run, None).unwrap();
        let identity = final_identity(&result);
        let target = run.output_directory.with_file_name(format!("{name}-cpu"));
        let _ = fs::remove_dir_all(&target);
        fs::rename(&run.output_directory, &target).unwrap();
        let (files, _) = normalized_run_v1(&target);
        matrix.row(
            json!({"case": format!("A cpu-reference {name}"), "identity": identity.0, "adam_step": identity.1,
                "files": files.entries.len(), "collisions": files.collisions,
                "seconds": started.elapsed().as_secs_f64()}),
            result["complete"] == true,
        );
        references.insert(name, (target, identity));
    }
    // The normalized trees are keyed by relative paths, so a run compares
    // with its reference after the reference directory moved.
    let normalized_reference = |name: &str| {
        let (target, identity) = &references[name];
        let tmp = target.with_file_name(format!("{name}-compare"));
        let _ = fs::remove_dir_all(&tmp);
        (target.clone(), identity.clone(), tmp)
    };

    // ---- B: the resident GPU runs, uninterrupted.
    crate::gpu_exact_v1::install_batched_v2_resident(ordinal_v1(), None).unwrap();
    let mut gpu_references = BTreeMap::new();
    for (name, run) in [
        ("net8", &config),
        ("wide", &wide),
        ("record-v2", &record_v2),
    ] {
        let (cpu_dir, cpu_identity, _) = normalized_reference(name);
        let _ = fs::remove_dir_all(&run.output_directory);
        let before = take_log();
        let started = Instant::now();
        let result = run_native_expanded_training_v1(run, None).unwrap();
        let after = take_log();
        let identity = final_identity(&result);
        // Compare at the same path: move the CPU reference into place.
        let gpu_dir = run.output_directory.with_file_name(format!("{name}-gpu"));
        let _ = fs::remove_dir_all(&gpu_dir);
        fs::rename(&run.output_directory, &gpu_dir).unwrap();
        fs::rename(&cpu_dir, &run.output_directory).unwrap();
        let cpu_raw = raw_identity_v1(&run.output_directory);
        fs::rename(&run.output_directory, &cpu_dir).unwrap();
        fs::rename(&gpu_dir, &run.output_directory).unwrap();
        let gpu_raw = raw_identity_v1(&run.output_directory);
        // The recovery rows' reference (normalized view of the GPU run).
        let (gpu_files, _) = normalized_run_v1(&run.output_directory);
        // CPU v2 = GPU: raw identity, no normalization.
        let checkpoints = gpu_raw
            .keys()
            .filter(|k| k.ends_with("checkpoint.json") || k.ends_with(".bin"))
            .count();
        let differences = if checkpoints == 0 {
            vec!["no committed checkpoint".to_owned()]
        } else {
            map_differences_v1(&cpu_raw, &gpu_raw)
        };
        let delta = log_delta(&before, &after);
        let resident_ok = after.promotions - before.promotions == iterations as u64
            && after.reuses - before.reuses == iterations as u64 - 1;
        matrix.row(
            json!({"case": format!("B gpu-uninterrupted {name}"), "identity": identity.0,
                "identity_equal_cpu": identity == cpu_identity, "differences": differences,
                "resident": delta, "seconds": started.elapsed().as_secs_f64()}),
            identity == cpu_identity && differences.is_empty() && resident_ok,
        );
        fs::rename(&run.output_directory, &gpu_dir).unwrap();
        gpu_references.insert(name, (gpu_dir, identity, gpu_files));
    }
    let (_, gpu_identity, gpu_files) = gpu_references["net8"].clone();

    // ---- C: every publication crash point, the device alive throughout.
    let _ = fs::remove_dir_all(&directory);
    // The durable publisher numbers publications under the canonical path
    // (on Windows the verbatim \\?\ form), so the plan's root is canonical too.
    std::fs::create_dir_all(&parent).unwrap();
    let crash_root = parent
        .canonicalize()
        .unwrap()
        .join(directory.file_name().unwrap());
    let (_, publications, _) = with_crash_point_v1(&crash_root, None, || {
        run_native_expanded_training_v1(&config, None)
    });
    let _ = fs::remove_dir_all(&directory);
    // Labels only: the uninterrupted run's files in modification order
    // (parallel trajectory publications may share a slot).
    let names: Vec<String> = {
        let (gpu_dir, _, _) = &gpu_references["net8"];
        let mut files: Vec<(std::time::SystemTime, String)> = files_under_v1(gpu_dir)
            .into_keys()
            .filter(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.'))
            .map(|p| {
                let modified = fs::metadata(gpu_dir.join(&p))
                    .and_then(|m| m.modified())
                    .unwrap();
                (modified, p.to_string_lossy().to_string())
            })
            .collect();
        files.sort();
        files.into_iter().map(|(_, name)| name).collect()
    };
    // Negative checks: the recovery comparator still fails one altered byte
    // (a checkpoint's tensor bytes; a trajectory's content), each on a copy
    // of the uninterrupted GPU run at the run path. The altered file itself
    // must be reported, not only the files that pin its digest.
    for (what, pick, from_end) in [
        ("checkpoint tensor byte", "checkpoint.json", Some(1000usize)),
        ("trajectory byte", "episode-0000.json", None),
    ] {
        let _ = fs::remove_dir_all(&directory);
        let (gpu_dir, _, _) = &gpu_references["net8"];
        copy_tree_v1(gpu_dir, &directory);
        let target = files_under_v1(&directory)
            .into_keys()
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy() == pick))
            .max()
            .unwrap();
        let mut bytes = fs::read(directory.join(&target)).unwrap();
        // The checkpoint: a tensor byte near its end. The trajectory: its
        // middle byte, inside the compared episode content.
        let at = from_end.map_or(bytes.len() / 2, |back| bytes.len() - back);
        bytes[at] ^= 1;
        fs::write(directory.join(&target), &bytes).unwrap();
        let (files, _) = normalized_run_v1(&directory);
        let differences = run_differences_v1(&gpu_files, &files);
        let key = attempt_key_v1(&target).0;
        let altered_reported = differences.iter().any(|d| {
            *d == format!("differs {}", EntryV1::File(key.clone()))
                || ["head", "table", "tensors"].into_iter().any(|section| {
                    *d == format!("differs {}", EntryV1::Section(key.clone(), section))
                })
        });
        matrix.row(
            json!({"case": format!("C negative {what}"), "altered": target.to_string_lossy(), "altered_key": key,
                "byte": at, "altered_file_reported": altered_reported, "differences": differences}),
            altered_reported,
        );
        let _ = fs::remove_dir_all(&directory);
    }
    let stride = std::env::var("MTG_M1_CRASH_STRIDE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1usize)
        .max(1);
    for index in (0..publications).step_by(stride) {
        let name = names.get(index).cloned().unwrap_or_default();
        for point in [CrashPointV1::BeforeFinal, CrashPointV1::AfterFinal] {
            let started = Instant::now();
            let before = take_log();
            let (crashed_run, _, crashed) =
                with_crash_point_v1(&crash_root, Some((index, point)), || {
                    run_native_expanded_training_v1(&config, None)
                });
            let resumed = run_native_expanded_training_v1(&config, None);
            let after = take_log();
            let (ok, detail) = match &resumed {
                Ok(result) => {
                    let (files, incomplete) = normalized_run_v1(&directory);
                    let differences = run_differences_v1(&gpu_files, &files);
                    let identity = final_identity(result);
                    (
                        crashed
                            && crashed_run.is_err()
                            && differences.is_empty()
                            && identity == gpu_identity,
                        json!({"differences": differences, "restarted_iterations": incomplete,
                            "identity_equal": identity == gpu_identity, "state_sha256": identity.0}),
                    )
                }
                Err(error) => (false, json!({"resume_error": error})),
            };
            matrix.row(
                json!({"case": format!("C crash publication {index} {point:?}"), "publication": name,
                    "crashed": crashed, "detail": detail, "resident": log_delta(&before, &after),
                    "seconds": started.elapsed().as_secs_f64()}),
                ok,
            );
            let _ = fs::remove_dir_all(&directory);
        }
    }

    matrix.row(
        json!({"case": "C publications", "publications": publications}),
        publications >= 20,
    );

    // ---- E: device fault cases at the second update (predecessor step 1).
    // Sticky device errors (the traps) run last: on this driver a sticky
    // error is not recoverable in the process even after a primary-context
    // reset, so their recovery (a fresh process resuming from the durable
    // checkpoint) is the process runner's; here they must fail closed.
    for (site, expect_error) in [
        ("oom", true),
        ("witness", true),
        ("validation", true),
        ("reset", false),
        ("fail-before-marker", true),
        ("fail-before-promotion", true),
        ("fail-after-marker", true),
    ] {
        faulted_row(
            &mut matrix,
            &format!("E fault {site}@1"),
            &config,
            &format!("{site}@1"),
            expect_error,
            &gpu_files,
            &gpu_identity,
        );
    }
    // The first update too, for the commit points, and for `upload` (one bit
    // of the freshly uploaded copy altered: the first update reloads, and
    // the upload witness must stop it before first use).
    for site in ["fail-before-marker", "fail-before-promotion", "upload"] {
        faulted_row(
            &mut matrix,
            &format!("E fault {site}@0"),
            &config,
            &format!("{site}@0"),
            true,
            &gpu_files,
            &gpu_identity,
        );
    }

    // ---- F: stale and altered resident states.
    // F1: two iterations, an altered device buffer, then the third.
    for (case, alteration, reason) in [
        ("F altered device buffer", "device", "device-witness"),
        ("F altered token", "token", "token"),
    ] {
        let _ = fs::remove_dir_all(&directory);
        let started = Instant::now();
        run_native_expanded_training_v1(&config, Some(iterations - 1)).unwrap();
        batched_v2::alter_resident_for_test(alteration).unwrap();
        let before = take_log();
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        let after = take_log();
        let (files, _) = normalized_run_v1(&directory);
        let differences = run_differences_v1(&gpu_files, &files);
        let reloaded = after.reloads.get(reason).copied().unwrap_or(0)
            > before.reloads.get(reason).copied().unwrap_or(0);
        matrix.row(
            json!({"case": case, "expected_reload": reason, "reloaded": reloaded, "differences": differences,
                "resident": log_delta(&before, &after), "seconds": started.elapsed().as_secs_f64()}),
            reloaded && differences.is_empty() && final_identity(&result) == gpu_identity,
        );
    }
    // F2: a run from the start while the device holds the last state (a
    // later step of the same lineage), and a run of another lineage.
    {
        let _ = fs::remove_dir_all(&directory);
        let before = take_log();
        let started = Instant::now();
        let result = run_native_expanded_training_v1(&config, None).unwrap();
        let after = take_log();
        let (files, _) = normalized_run_v1(&directory);
        let differences = run_differences_v1(&gpu_files, &files);
        let reloaded = after.reloads.get("token").copied().unwrap_or(0)
            > before.reloads.get("token").copied().unwrap_or(0);
        matrix.row(
            json!({"case": "F stale resident from a later step", "reloaded_on_token": reloaded,
                "differences": differences, "resident": log_delta(&before, &after),
                "seconds": started.elapsed().as_secs_f64()}),
            reloaded && differences.is_empty() && final_identity(&result) == gpu_identity,
        );
        // Another lineage, alone: a run stopped before its first promotion
        // leaves the resident copy as that run's step-0 predecessor (bits,
        // state and Adam step); the same config, run again under a test
        // lineage salt, then differs from it in the lineage only.
        let other = resident_config_v1("m1-other-lineage", 2);
        let _ = fs::remove_dir_all(&other.output_directory);
        batched_v2::set_fault_for_test(Some("fail-before-promotion@0"));
        let stopped = run_native_expanded_training_v1(&other, None);
        let stopped_fired = batched_v2::fault_fired_for_test();
        batched_v2::set_fault_for_test(None);
        let _ = fs::remove_dir_all(&other.output_directory);
        batched_v2::set_lineage_salt_for_test(Some("m1-other-lineage"));
        let before = take_log();
        let rerun = run_native_expanded_training_v1(&other, None);
        let after = take_log();
        batched_v2::set_lineage_salt_for_test(None);
        let delta = log_delta(&before, &after);
        // One reload in the whole run, by reason `token` (no `bits`, `width`
        // or `device-witness` reload): the lineage alone forced it.
        let token_only = delta["reloads"] == json!({"token": 1});
        let stopped_ok = stopped.is_err() && stopped_fired;
        matrix.row(
            json!({"case": "F resident of another lineage (lineage alone differs)",
                "stopped_before_promotion": stopped_ok, "rerun_ok": rerun.is_ok(),
                "reloaded_on_token_only": token_only, "resident": delta}),
            stopped_ok && rerun.is_ok() && token_only,
        );
        let _ = fs::remove_dir_all(&other.output_directory);
    }

    // ---- D: the loss on the device (qualified: every row's gradients and
    // selected log-probability equal the host loss's), then plain; and K:
    // the CUBIN code path (the device rebuilt with MTG_GPU_BATCHED_CODE).
    for (case, env_name, env_value, rebuild) in [
        (
            "D device-loss qualify",
            "MTG_GPU_BATCHED_LOSS",
            "device-qualify",
            false,
        ),
        ("D device-loss", "MTG_GPU_BATCHED_LOSS", "device", false),
        // K runs the qualification mode: each complete tuple is recorded. The
        // helper here is the test build's (with the trap kernel), so these
        // tuples are not production ones; those come from the production
        // build's own qualification run.
        (
            "K cubin code",
            "MTG_GPU_BATCHED_CODE",
            "cubin-qualify",
            true,
        ),
    ] {
        std::env::set_var(env_name, env_value);
        if rebuild {
            batched_v2::mark_lost_for_test("code path change");
        }
        for name in ["net8", "wide"] {
            let run = if name == "wide" { &wide } else { &config };
            let (_, identity, files) = gpu_references[name].clone();
            let _ = fs::remove_dir_all(&run.output_directory);
            let before = take_log();
            let started = Instant::now();
            let result = run_native_expanded_training_v1(run, None);
            let after = take_log();
            let (ok, detail) = match &result {
                Ok(result) => {
                    let (candidate, _) = normalized_run_v1(&run.output_directory);
                    let differences = run_differences_v1(&files, &candidate);
                    (
                        differences.is_empty() && final_identity(result) == identity,
                        json!({"differences": differences}),
                    )
                }
                Err(error) => (false, json!({"error": error})),
            };
            matrix.row(
                json!({"case": format!("{case} {name}"), "detail": detail, "resident": log_delta(&before, &after),
                    "record": crate::gpu_exact_v1::batched_v2_resident_record(),
                    "receipt": crate::gpu_exact_v1::batched_v2_receipt(),
                    "seconds": started.elapsed().as_secs_f64()}),
                ok,
            );
            let _ = fs::remove_dir_all(&run.output_directory);
        }
        std::env::remove_var(env_name);
        if rebuild {
            batched_v2::mark_lost_for_test("code path change back");
        }
    }

    // ---- W: the width-128 learner and the v2 record under a fault case.
    for name in ["wide", "record-v2"] {
        let run = if name == "wide" { &wide } else { &record_v2 };
        let (_, identity, files) = gpu_references[name].clone();
        faulted_row(
            &mut matrix,
            &format!("W {name} fail-before-promotion@1"),
            run,
            "fail-before-promotion@1",
            true,
            &files,
            &identity,
        );
    }

    // ---- S: a sticky device error, last: the update fails, every later use
    // of the device in this process fails closed, and the run directory holds
    // only the durable prefix (the completed iterations, equal to the
    // uninterrupted run's); the fresh-process resume is the process runner's.
    {
        let _ = fs::remove_dir_all(&directory);
        batched_v2::set_fault_for_test(Some("trap-compute@1"));
        let first = run_native_expanded_training_v1(&config, None);
        let fired = batched_v2::fault_fired_for_test();
        batched_v2::set_fault_for_test(None);
        let again = run_native_expanded_training_v1(&config, None);
        let (files, incomplete) = normalized_run_v1(&directory);
        // Only completed attempts survive normalization: what is left must
        // be the uninterrupted run's bytes, and every file of the completed
        // prefix (iteration 0, the update before the fault) must be there.
        let sep = std::path::MAIN_SEPARATOR;
        let prefix = format!("iterations{sep}000000{sep}");
        let prefix_keys: Vec<&EntryV1> = gpu_files
            .entries
            .keys()
            .filter(|key| key.path().starts_with(&prefix))
            .collect();
        let prefix_missing: Vec<String> = prefix_keys
            .iter()
            .copied()
            .filter(|key| files.entries.get(*key) != gpu_files.entries.get(*key))
            .map(ToString::to_string)
            .collect();
        // A collision in either view fails the row, as in every comparison.
        let collisions: Vec<&String> = gpu_files
            .collisions
            .iter()
            .chain(&files.collisions)
            .collect();
        let prefix_ok = !prefix_keys.is_empty()
            && prefix_missing.is_empty()
            && collisions.is_empty()
            && files
                .entries
                .keys()
                .any(|key| key.path().contains("complete.json"))
            && files
                .entries
                .iter()
                .all(|(key, bytes)| gpu_files.entries.get(key) == Some(bytes));
        let ok = fired
            && first.as_ref().is_err_and(|e| e.contains("CUDA"))
            && again.as_ref().is_err_and(|e| e.contains("CUDA"))
            && prefix_ok;
        matrix.row(
            json!({"case": "S sticky trap-compute@1 fails closed in process", "fired": fired,
                "first_error": first.err(), "second_error": again.err(), "durable_prefix_equal": prefix_ok,
                "prefix_files": prefix_keys.len(), "prefix_missing": prefix_missing,
                "collisions": collisions, "incomplete_attempts": incomplete}),
            ok,
        );
    }

    let _ = parent;
    // No silent sections: every section has its expected, nonzero row count.
    let crash_rows = 2 * publications.div_ceil(stride);
    let expected: BTreeMap<&str, usize> = [
        ("A", 3),
        ("B", 3),
        ("C", 3 + crash_rows),
        ("E", 10),
        ("F", 4),
        ("D", 4),
        ("K", 2),
        ("W", 2),
        ("S", 1),
    ]
    .into_iter()
    .collect();
    let mut actual: BTreeMap<String, usize> = BTreeMap::new();
    for row in &matrix.rows {
        let section = row["case"]
            .as_str()
            .unwrap_or("")
            .split(' ')
            .next()
            .unwrap_or("")
            .to_owned();
        *actual.entry(section).or_default() += 1;
    }
    let counts_ok = publications >= 20
        && expected
            .iter()
            .all(|(section, want)| *want > 0 && actual.get(*section) == Some(want));
    if !counts_ok {
        matrix.failures.push("section row counts".into());
    }
    let summary = json!({"case": "summary", "rows": matrix.rows.len(), "failures": matrix.failures,
        "section_rows_expected": expected, "section_rows_actual": actual, "publications": publications,
        "crash_stride": stride, "resident_log": take_log(), "receipt": crate::gpu_exact_v1::batched_v2_receipt()});
    let ok = matrix.failures.is_empty();
    matrix.row(summary, ok);
    assert!(ok, "M1 matrix failures: {:?}", matrix.failures);
}

/// Writes a matrix config (`MTG_M1_VARIANT`: `net8`, default, or `wide`)
/// to `MTG_M1_CONFIG` for the outside runner's process-death cases.
#[test]
#[ignore = "explicit E4 M1 execution only"]
fn m1_resident_emit_config() {
    let path = PathBuf::from(std::env::var_os("MTG_M1_CONFIG").expect("MTG_M1_CONFIG"));
    let variant = std::env::var("MTG_M1_VARIANT").unwrap_or_else(|_| "net8".into());
    let config = match variant.as_str() {
        "wide" => wide_config_v1("m1-child-wide", iterations_v1()),
        _ => resident_config_v1("m1-child", iterations_v1()),
    };
    fs::write(&path, serde_json::to_vec_pretty(&config).unwrap()).unwrap();
    eprintln!("M1_CONFIG {}", path.display());
}

/// Runs the config at `MTG_M1_CONFIG` to completion (or to a fault case's
/// process exit), on the resident GPU when `MTG_M1_GPU` is set, and prints
/// the result.
#[test]
#[ignore = "explicit E4 M1 execution only"]
fn m1_resident_child_run() {
    let path = PathBuf::from(std::env::var_os("MTG_M1_CONFIG").expect("MTG_M1_CONFIG"));
    let config: NativeExpandedTrainingRunV1 =
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    if let Some(ordinal) = std::env::var("MTG_M1_GPU")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        // The child's run root: its resident log must lie outside it.
        crate::gpu_exact_v1::install_batched_v2_resident(
            ordinal,
            Some(config.output_directory.as_path()),
        )
        .unwrap();
    }
    let result = run_native_expanded_training_v1(&config, None).unwrap();
    println!(
        "M1_CHILD_RESULT {}",
        json!({"identity": final_identity(&result).0,
        "adam_step": final_identity(&result).1, "resident": crate::gpu_exact_v1::batched_v2_resident_record()})
    );
}

/// Astra rounds 3 and 4, finding 4 (no GPU): the recovery comparator's
/// keys. A container's sections never share a key with a file, even one
/// named like the old synthetic keys; only copies of one file in an
/// iteration's attempt directories merge (the higher attempt wins);
/// `attempt-` text anywhere else is compared verbatim, so run-root files
/// `attempt-000001.json` and `attempt-000002.json` are two entries and an
/// extra one is reported; and two JSON keys of one object naming one
/// attempt directory are a collision, a difference even against the same
/// view.
#[test]
fn the_comparator_keeps_sections_apart_and_fails_on_collisions() {
    let base = std::env::temp_dir().join(format!("m1-comparator-keys-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let write = |relative: &str, bytes: &[u8]| {
        let path = base.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    };
    // A v2 container at c.json, and a file named like a section's old key.
    let document = br#"{"k":1}"#;
    let table = b"TT";
    let mut container = b"MTGCKPT\0".to_vec();
    container.extend_from_slice(&[0u8; 8]);
    container.extend_from_slice(&(document.len() as u64).to_le_bytes());
    container.extend_from_slice(&(table.len() as u64).to_le_bytes());
    container.extend_from_slice(document);
    container.extend_from_slice(table);
    container.resize(256, 0);
    container.extend_from_slice(b"tensor bytes");
    write("c.json", &container);
    write("c.json#head", b"a file, not a section");
    // Rule 1: copies of one file in two attempt directories of an iteration
    // merge (the higher attempt wins).
    write("iterations/000000/attempt-000000/x.json", br#"{"v":0}"#);
    write("iterations/000000/attempt-000001/x.json", br#"{"v":1}"#);
    let (view, incomplete) = normalized_run_v1(&base);
    assert!(view.collisions.is_empty(), "{:?}", view.collisions);
    assert_eq!(incomplete, 1);
    let sep = std::path::MAIN_SEPARATOR;
    assert_eq!(
        view.entries[&EntryV1::File(format!("iterations{sep}000000{sep}attempt-N{sep}x.json"))],
        br#"{"v":1}"#.to_vec()
    );
    assert_eq!(
        view.entries[&EntryV1::Section("c.json".into(), "head")],
        container[..16].to_vec()
    );
    assert_eq!(
        view.entries[&EntryV1::Section("c.json".into(), "tensors")],
        b"tensor bytes".to_vec()
    );
    assert_eq!(
        view.entries[&EntryV1::File("c.json#head".into())],
        b"a file, not a section".to_vec()
    );
    assert_eq!(view.entries.len(), 6);
    assert!(run_differences_v1(&view, &view).is_empty());
    // One changed byte of the file named like a section: reported as that
    // file, and nothing else differs.
    write("c.json#head", b"a file, not a sectioN");
    let (changed, _) = normalized_run_v1(&base);
    assert_eq!(
        run_differences_v1(&view, &changed),
        vec!["differs c.json#head".to_owned()]
    );
    write("c.json#head", b"a file, not a section");
    // Astra round 4: run-root files attempt-000001.json and attempt-000002.json
    // are two entries, and against a reference holding only the second, the
    // first is reported.
    write("attempt-000002.json", b"2");
    let (reference, _) = normalized_run_v1(&base);
    write("attempt-000001.json", b"1");
    let (candidate, _) = normalized_run_v1(&base);
    for name in ["attempt-000001.json", "attempt-000002.json"] {
        assert!(
            candidate.entries.contains_key(&EntryV1::File(name.into())),
            "{name}"
        );
    }
    assert_eq!(
        run_differences_v1(&reference, &candidate),
        vec!["extra attempt-000001.json".to_owned()]
    );
    // Attempt-like file names inside an attempt directory, and attempt-like
    // directories outside an iteration, are verbatim too: no merge, no
    // collision.
    write("iterations/000000/attempt-000001/attempt-000001.json", b"1");
    write("iterations/000000/attempt-000001/attempt-000002.json", b"2");
    write("other/attempt-000000/y.json", b"0");
    write("other/attempt-000001/y.json", b"1");
    let (names, _) = normalized_run_v1(&base);
    assert!(names.collisions.is_empty(), "{:?}", names.collisions);
    for name in [
        format!("iterations{sep}000000{sep}attempt-N{sep}attempt-000001.json"),
        format!("iterations{sep}000000{sep}attempt-N{sep}attempt-000002.json"),
        format!("other{sep}attempt-000000{sep}y.json"),
        format!("other{sep}attempt-000001{sep}y.json"),
    ] {
        assert!(
            names.entries.contains_key(&EntryV1::File(name.clone())),
            "{name}"
        );
    }
    // In JSON text only a path's attempt directory is normalized, and two
    // keys naming one attempt directory are a collision.
    write(
        "keys.json",
        br#"{"iterations/000001/attempt-000000/f": 1, "iterations/000001/attempt-000001/f": 2, "p/attempt-000000/f": 3, "p/attempt-000001/f": 4, "s": "iterations/000001/attempt-000003/update.json and attempt-000003"}"#,
    );
    let (keys, _) = normalized_run_v1(&base);
    assert_eq!(keys.collisions.len(), 1, "{:?}", keys.collisions);
    assert!(!run_differences_v1(&keys, &keys).is_empty());
    let normalized: Value =
        serde_json::from_slice(&keys.entries[&EntryV1::File("keys.json".into())]).unwrap();
    assert_eq!(
        normalized["s"],
        json!("iterations/000001/attempt-N/update.json and attempt-000003")
    );
    assert!(normalized.get("p/attempt-000000/f").is_some());
    assert!(normalized.get("p/attempt-000001/f").is_some());
    let _ = fs::remove_dir_all(&base);
}
