//! Store exactness exits for the pooled collection backend (E3 design v5 §5.2 and §7.8).
//!
//! **Continuation exit.** A candidate run store matches an uninterrupted reference store:
//! 1. the same set of files (lock files excepted);
//! 2. every deterministic file (trajectories, `non-natural.json`, checkpoints, command files)
//!    byte-identical at the same logical path;
//! 3. `run.json` equal in every member except its build provenance (`git_commit`,
//!    `tracked_tree_sha256`, `implementation_sha256`), which each store checks against its own
//!    build's receipt when one is given;
//! 4. the five timing documents (`collection.json`, `update.json`, `update-input.json`,
//!    `complete.json`, `completion.json`) equal in their deterministic members: every member except
//!    timings (`*_seconds`, `*_ns`), worker telemetry (`collection_worker_timings`, and the update
//!    preparation's `worker_timings`) and the
//!    `sha256` of pins to timing documents or `run.json`, whose bytes legitimately differ;
//! 5. every `{path, sha256}` pin in either store resolving within that store to a file with
//!    exactly that hash, pins of timing documents and `run.json` included;
//! 6. the reference complete and uninterrupted: no restart log and one attempt per iteration, so a
//!    prefix can never stand in for a run.
//!
//! The caller includes the successor iteration in both stores to cover "the next successor".
//! Pins hold absolute paths under the run's output root. Both runs of a comparison use the same
//! root (`logical_root`) in turn, and each store is resolved from wherever it now lives.
//!
//! **Stop exit.** For a case that must halt: a snapshot taken before the stop decision equals the
//! store after the halt, except for the files the case allows (the open-batch failure ledger).

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Documents whose timing members and pins are expected to differ between runs.
pub const TIMING_DOCUMENTS_V1: [&str; 5] = [
    "collection.json",
    "update.json",
    "update-input.json",
    "complete.json",
    "completion.json",
];

/// `run.json` members that name the build rather than the recipe.
pub const RUN_PROVENANCE_FIELDS_V1: [&str; 3] =
    ["git_commit", "tracked_tree_sha256", "implementation_sha256"];

/// Files that are not part of a run's evidence.
const IGNORED_FILES_V1: [&str; 1] = ["run.lock"];

/// A store to compare: where it lives now, and its build's provenance if known.
#[derive(Clone, Debug)]
pub struct StoreV1 {
    pub directory: PathBuf,
    pub provenance: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Default)]
pub struct ComparisonV1 {
    pub files_compared: usize,
    pub pins_resolved: usize,
    pub differences: Vec<String>,
}

impl ComparisonV1 {
    pub fn passed(&self) -> bool {
        self.differences.is_empty()
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every file under `root`, by `/`-separated relative path.
pub fn files_under_v1(root: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(directory) = stack.pop() {
        for entry in
            fs::read_dir(&directory).map_err(|e| format!("{}: {e}", directory.display()))?
        {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| e.to_string())?;
            if kind.is_dir() {
                stack.push(path);
            } else if kind.is_file() {
                let relative = path
                    .strip_prefix(root)
                    .map_err(|e| e.to_string())?
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.insert(relative, path);
            } else {
                return Err(format!("{}: not a file or directory", path.display()));
            }
        }
    }
    Ok(out)
}

fn base_name(relative: &str) -> &str {
    relative.rsplit('/').next().unwrap_or(relative)
}

fn is_timing_or_run_pin_path(path: &str) -> bool {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    base == "run.json" || TIMING_DOCUMENTS_V1.contains(&base)
}

/// The deterministic members of a timing document: timings and worker telemetry removed, and the
/// hashes of pins to timing documents or `run.json` neutralized (their paths are kept). Worker
/// telemetry is every per-worker record (v5 §5.2 item 4): the collection's
/// `collection_worker_timings`, and the update preparation's `worker_timings`, whose groups per
/// worker depend on scheduling.
pub fn deterministic_members_v1(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            let is_pin = map.len() == 2 && map.contains_key("path") && map.contains_key("sha256");
            let mut out = serde_json::Map::new();
            for (key, child) in map {
                if key.ends_with("_seconds")
                    || key.ends_with("_ns")
                    || key == "collection_worker_timings"
                    || key == "worker_timings"
                {
                    continue;
                }
                if is_pin
                    && key == "sha256"
                    && is_timing_or_run_pin_path(map["path"].as_str().unwrap_or(""))
                {
                    out.insert(key.clone(), json!("<timing-document pin>"));
                    continue;
                }
                out.insert(key.clone(), deterministic_members_v1(child));
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(deterministic_members_v1).collect()),
        other => other.clone(),
    }
}

/// Every `{path, sha256}` pin in a JSON value.
pub fn pins_in_v1(value: &Value, out: &mut Vec<(String, String)>) {
    match value {
        Value::Object(map) => {
            if let (Some(Value::String(path)), Some(Value::String(sha))) =
                (map.get("path"), map.get("sha256"))
            {
                if map.len() == 2 {
                    out.push((path.clone(), sha.clone()));
                }
            }
            for child in map.values() {
                pins_in_v1(child, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| pins_in_v1(item, out)),
        _ => {}
    }
}

/// Resolves every pin of every JSON file in a store against that store's own files.
fn check_pins_within_v1(
    label: &str,
    files: &BTreeMap<String, PathBuf>,
    hashes: &BTreeMap<String, String>,
    logical_root: &Path,
    differences: &mut Vec<String>,
) -> Result<usize, String> {
    let root = logical_root.to_string_lossy().replace('\\', "/");
    let root = root.trim_end_matches('/');
    let mut resolved = 0;
    for (relative, path) in files {
        if !relative.ends_with(".json") {
            continue;
        }
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue; // sealed or binary records hold no pins
        };
        let mut pins = Vec::new();
        pins_in_v1(&value, &mut pins);
        for (pin_path, sha) in pins {
            let normalized = pin_path.replace('\\', "/");
            let Some(rest) = normalized
                .strip_prefix(root)
                .and_then(|r| r.strip_prefix('/'))
            else {
                continue; // inputs outside the run (decks, sources) are not this store's files
            };
            match hashes.get(rest) {
                Some(actual) if *actual == sha => resolved += 1,
                Some(actual) => differences.push(format!(
                    "{label}: {relative} pins {rest} at {sha}, but that file hashes to {actual}"
                )),
                None => differences.push(format!(
                    "{label}: {relative} pins {rest}, which the store does not hold"
                )),
            }
        }
    }
    Ok(resolved)
}

fn hashes_of_v1(files: &BTreeMap<String, PathBuf>) -> Result<BTreeMap<String, String>, String> {
    files
        .iter()
        .map(|(relative, path)| {
            fs::read(path)
                .map(|bytes| (relative.clone(), sha256_hex(&bytes)))
                .map_err(|e| format!("{}: {e}", path.display()))
        })
        .collect()
}

/// A reference must be complete and uninterrupted.
fn check_uninterrupted_v1(files: &BTreeMap<String, PathBuf>, differences: &mut Vec<String>) {
    if files.contains_key("restarts.log") {
        differences.push("reference: has a restart log, so it is not an uninterrupted run".into());
    }
    let mut attempts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for relative in files.keys() {
        let parts: Vec<&str> = relative.split('/').collect();
        if parts.len() > 3 && parts[0] == "iterations" && parts[2].starts_with("attempt-") {
            let list = attempts.entry(parts[1].to_string()).or_default();
            if !list.iter().any(|a| a == parts[2]) {
                list.push(parts[2].to_string());
            }
        }
    }
    for (iteration, list) in attempts {
        if list.len() != 1 || list[0] != "attempt-000000" {
            differences.push(format!(
                "reference: iteration {iteration} has attempts {list:?}"
            ));
        }
    }
}

/// The continuation exit: `candidate` against the uninterrupted `reference`.
pub fn compare_stores_v1(
    reference: &StoreV1,
    candidate: &StoreV1,
    logical_root: &Path,
) -> Result<ComparisonV1, String> {
    let mut result = ComparisonV1::default();
    let keep = |files: BTreeMap<String, PathBuf>| -> BTreeMap<String, PathBuf> {
        files
            .into_iter()
            .filter(|(rel, _)| !IGNORED_FILES_V1.contains(&base_name(rel)))
            .collect()
    };
    let ref_files = keep(files_under_v1(&reference.directory)?);
    let cand_files = keep(files_under_v1(&candidate.directory)?);
    check_uninterrupted_v1(&ref_files, &mut result.differences);
    for missing in ref_files
        .keys()
        .filter(|rel| !cand_files.contains_key(*rel))
    {
        result
            .differences
            .push(format!("candidate lacks {missing}"));
    }
    for extra in cand_files
        .keys()
        .filter(|rel| !ref_files.contains_key(*rel))
    {
        result
            .differences
            .push(format!("candidate has an extra file {extra}"));
    }
    for (relative, ref_path) in &ref_files {
        let Some(cand_path) = cand_files.get(relative) else {
            continue;
        };
        let ref_bytes = fs::read(ref_path).map_err(|e| format!("{}: {e}", ref_path.display()))?;
        let cand_bytes =
            fs::read(cand_path).map_err(|e| format!("{}: {e}", cand_path.display()))?;
        result.files_compared += 1;
        let base = base_name(relative);
        if base == "run.json" {
            let mut ref_json: Value =
                serde_json::from_slice(&ref_bytes).map_err(|e| format!("{relative}: {e}"))?;
            let mut cand_json: Value =
                serde_json::from_slice(&cand_bytes).map_err(|e| format!("{relative}: {e}"))?;
            for (label, store, document) in [
                ("reference", reference, &mut ref_json),
                ("candidate", candidate, &mut cand_json),
            ] {
                for field in RUN_PROVENANCE_FIELDS_V1 {
                    let present = document.get(field).cloned();
                    if let (Some(expected), Some(found)) = (
                        store.provenance.as_ref().and_then(|p| p.get(field)),
                        &present,
                    ) {
                        if expected != found {
                            result.differences.push(format!("{label}: {relative} {field} is {found}, its build receipt says {expected}"));
                        }
                    }
                    if let Some(map) = document.as_object_mut() {
                        map.remove(field);
                    }
                }
            }
            if ref_json != cand_json {
                result
                    .differences
                    .push(format!("{relative}: recipe members differ"));
            }
        } else if TIMING_DOCUMENTS_V1.contains(&base) {
            let ref_json: Value =
                serde_json::from_slice(&ref_bytes).map_err(|e| format!("{relative}: {e}"))?;
            let cand_json: Value =
                serde_json::from_slice(&cand_bytes).map_err(|e| format!("{relative}: {e}"))?;
            if deterministic_members_v1(&ref_json) != deterministic_members_v1(&cand_json) {
                result
                    .differences
                    .push(format!("{relative}: deterministic members differ"));
            }
        } else if ref_bytes != cand_bytes {
            result
                .differences
                .push(format!("{relative}: deterministic file differs"));
        }
    }
    let ref_hashes = hashes_of_v1(&ref_files)?;
    let cand_hashes = hashes_of_v1(&cand_files)?;
    result.pins_resolved += check_pins_within_v1(
        "reference",
        &ref_files,
        &ref_hashes,
        logical_root,
        &mut result.differences,
    )?;
    result.pins_resolved += check_pins_within_v1(
        "candidate",
        &cand_files,
        &cand_hashes,
        logical_root,
        &mut result.differences,
    )?;
    Ok(result)
}

/// A store's files with their sizes and hashes, for the stop exit.
pub fn snapshot_v1(directory: &Path) -> Result<BTreeMap<String, String>, String> {
    hashes_of_v1(&files_under_v1(directory)?)
}

/// The stop exit's store clause: nothing created, changed or removed after the stop decision,
/// except the files in `allowed_new`, which must be new.
pub fn check_stop_exit_v1(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
    allowed_new: &[&str],
) -> Vec<String> {
    let mut differences = Vec::new();
    for (relative, hash) in before {
        match after.get(relative) {
            None => differences.push(format!("{relative} was removed after the stop")),
            Some(now) if now != hash => {
                differences.push(format!("{relative} changed after the stop"))
            }
            Some(_) => {}
        }
    }
    for relative in after.keys().filter(|rel| !before.contains_key(*rel)) {
        if !allowed_new.contains(&relative.as_str()) {
            differences.push(format!("{relative} was created after the stop"));
        }
    }
    differences
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempStoreV1(PathBuf);

    impl Drop for TempStoreV1 {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// v5 §5.2 item 4: the update preparation's per-worker telemetry is excluded like the
    /// collection's, while its deterministic counts still compare.
    #[test]
    fn update_preparation_worker_telemetry_is_not_a_deterministic_member() {
        let update = |groups: [usize; 2], jobs: usize| {
            json!({"update_preparation": {"physical_group_jobs": jobs,
                "worker_timings": [
                    {"worker": 0, "completed_groups": groups[0], "busy_wall_seconds": 0.5},
                    {"worker": 1, "completed_groups": groups[1], "busy_wall_seconds": 0.7}]}})
        };
        assert_eq!(
            deterministic_members_v1(&update([3, 1], 4)),
            deterministic_members_v1(&update([2, 2], 4))
        );
        assert_ne!(
            deterministic_members_v1(&update([3, 1], 4)),
            deterministic_members_v1(&update([3, 1], 5))
        );
    }

    fn temp_root(name: &str) -> TempStoreV1 {
        let root =
            std::env::temp_dir().join(format!("pooled-exactness-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        TempStoreV1(root)
    }

    fn write(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    /// A small two-iteration store at `dir` whose pins use `logical` as the run root.
    fn build_store(dir: &Path, logical: &str, elapsed: f64, provenance: &str) {
        let episode = br#"{"decisions":[1,2,3]}"#;
        let pin = |rel: &str, bytes: &[u8]| json!({"path": format!("{logical}/{rel}"), "sha256": sha256_hex(bytes)});
        write(&dir.join("run.json"), serde_json::to_vec(&json!({"schema": "run", "config": {"workers": 12},
            "git_commit": provenance, "tracked_tree_sha256": provenance, "implementation_sha256": provenance})).unwrap().as_slice());
        let run_bytes = fs::read(dir.join("run.json")).unwrap();
        for j in 0..2 {
            let it = format!("iterations/{j:06}");
            let collect = format!("{it}/attempt-000000/collect");
            write(&dir.join(format!("{collect}/episode-0000.json")), episode);
            let collection = json!({"schema": "collection", "complete": true,
                "trajectories": [pin(&format!("{collect}/episode-0000.json"), episode)],
                "collection_elapsed_seconds": elapsed, "collection_worker_timings": [{"worker": 0, "episode_seconds": [[0, elapsed]]}]});
            let collection_bytes = serde_json::to_vec(&collection).unwrap();
            write(
                &dir.join(format!("{collect}/collection.json")),
                &collection_bytes,
            );
            let checkpoint = serde_json::to_vec(&json!({"state": j, "batch": [pin(&format!("{collect}/episode-0000.json"), episode)]})).unwrap();
            write(
                &dir.join(format!("{it}/attempt-000000/update/checkpoint.json")),
                &checkpoint,
            );
            let complete = json!({"collection": pin(&format!("{collect}/collection.json"), &collection_bytes),
                "checkpoint": pin(&format!("{it}/attempt-000000/update/checkpoint.json"), &checkpoint),
                "run": pin("run.json", &run_bytes), "iteration_wall_seconds": elapsed});
            write(
                &dir.join(format!("{it}/complete.json")),
                &serde_json::to_vec(&complete).unwrap(),
            );
        }
    }

    fn compare(reference: &Path, candidate: &Path, logical: &str) -> ComparisonV1 {
        compare_stores_v1(
            &StoreV1 {
                directory: reference.to_path_buf(),
                provenance: None,
            },
            &StoreV1 {
                directory: candidate.to_path_buf(),
                provenance: None,
            },
            Path::new(logical),
        )
        .unwrap()
    }

    #[test]
    fn identical_stores_and_timing_only_differences_pass() {
        let root = temp_root("pass");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 2.5, "bbbb");
        let result = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(result.passed(), "{:?}", result.differences);
        assert!(
            result.pins_resolved >= 10,
            "pins resolved {}",
            result.pins_resolved
        );
    }

    #[test]
    fn a_changed_trajectory_byte_fails() {
        let root = temp_root("byte");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 1.0, "aaaa");
        let path = root
            .0
            .join("cand/iterations/000001/attempt-000000/collect/episode-0000.json");
        write(&path, br#"{"decisions":[1,2,4]}"#);
        let result = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(
            result
                .differences
                .iter()
                .any(|d| d.contains("episode-0000.json: deterministic file differs")),
            "{:?}",
            result.differences
        );
        assert!(
            result.differences.iter().any(|d| d.contains("hashes to")),
            "the stale pin is reported too: {:?}",
            result.differences
        );
    }

    #[test]
    fn a_deterministic_member_of_a_timing_document_fails() {
        let root = temp_root("member");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 1.0, "aaaa");
        let path = root
            .0
            .join("cand/iterations/000000/attempt-000000/collect/collection.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["complete"] = json!(false);
        write(&path, &serde_json::to_vec(&value).unwrap());
        let result = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(
            result
                .differences
                .iter()
                .any(|d| d.contains("collection.json: deterministic members differ")),
            "{:?}",
            result.differences
        );
    }

    #[test]
    fn an_unresolved_pin_fails() {
        let root = temp_root("pin");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 1.0, "aaaa");
        fs::remove_file(
            root.0
                .join("cand/iterations/000000/attempt-000000/update/checkpoint.json"),
        )
        .unwrap();
        let result = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(
            result
                .differences
                .iter()
                .any(|d| d.contains("does not hold")),
            "{:?}",
            result.differences
        );
        assert!(
            result
                .differences
                .iter()
                .any(|d| d.contains("candidate lacks")),
            "{:?}",
            result.differences
        );
    }

    #[test]
    fn run_json_recipe_differences_fail_and_provenance_is_checked_per_build() {
        let root = temp_root("run");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 1.0, "bbbb");
        let provenance = |v: &str| {
            Some(
                RUN_PROVENANCE_FIELDS_V1
                    .iter()
                    .map(|f| (f.to_string(), json!(v)))
                    .collect(),
            )
        };
        let ok = compare_stores_v1(
            &StoreV1 {
                directory: root.0.join("ref"),
                provenance: provenance("aaaa"),
            },
            &StoreV1 {
                directory: root.0.join("cand"),
                provenance: provenance("bbbb"),
            },
            Path::new(logical),
        )
        .unwrap();
        assert!(ok.passed(), "{:?}", ok.differences);
        let wrong = compare_stores_v1(
            &StoreV1 {
                directory: root.0.join("ref"),
                provenance: provenance("aaaa"),
            },
            &StoreV1 {
                directory: root.0.join("cand"),
                provenance: provenance("cccc"),
            },
            Path::new(logical),
        )
        .unwrap();
        assert!(
            wrong
                .differences
                .iter()
                .any(|d| d.contains("its build receipt says")),
            "{:?}",
            wrong.differences
        );
        let path = root.0.join("cand/run.json");
        let mut value: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["config"]["workers"] = json!(16);
        write(&path, &serde_json::to_vec(&value).unwrap());
        let recipe = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(
            recipe
                .differences
                .iter()
                .any(|d| d.contains("run.json: recipe members differ")),
            "{:?}",
            recipe.differences
        );
    }

    #[test]
    fn a_restarted_reference_is_refused() {
        let root = temp_root("restart");
        let logical = "/logical/run";
        build_store(&root.0.join("ref"), logical, 1.0, "aaaa");
        build_store(&root.0.join("cand"), logical, 1.0, "aaaa");
        write(
            &root
                .0
                .join("ref/iterations/000001/attempt-000001/collect-command.json"),
            b"{}",
        );
        write(
            &root
                .0
                .join("cand/iterations/000001/attempt-000001/collect-command.json"),
            b"{}",
        );
        let result = compare(&root.0.join("ref"), &root.0.join("cand"), logical);
        assert!(
            result
                .differences
                .iter()
                .any(|d| d.contains("has attempts")),
            "{:?}",
            result.differences
        );
    }

    #[test]
    fn the_stop_exit_allows_only_the_named_new_files() {
        let root = temp_root("stop");
        build_store(&root.0.join("run"), "/logical/run", 1.0, "aaaa");
        let before = snapshot_v1(&root.0.join("run")).unwrap();
        let ledger = "iterations/000001/attempt-000000/collect/non-natural.json";
        write(&root.0.join("run").join(ledger), b"{\"entries\":[]}");
        let after = snapshot_v1(&root.0.join("run")).unwrap();
        assert!(check_stop_exit_v1(&before, &after, &[ledger]).is_empty());
        assert_eq!(check_stop_exit_v1(&before, &after, &[]).len(), 1);
        write(&root.0.join("run/iterations/000000/complete.json"), b"{}");
        let changed = snapshot_v1(&root.0.join("run")).unwrap();
        assert!(check_stop_exit_v1(&before, &changed, &[ledger])
            .iter()
            .any(|d| d.contains("complete.json changed after the stop")));
    }
}
