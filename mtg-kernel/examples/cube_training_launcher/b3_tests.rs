//! PR4 round B3 (Neon's review of ee6754b39): one read path, enforced by a
//! source scan (ruling 2), and the execution slots by their own metadata.

use super::a3_tests::{conformance_text, materialize};
use super::*;
use std::collections::BTreeMap;

/// The sources the scan reads: the launcher (its examples, and the pod
/// runner's worker it includes) and the read-plan, tripwire, checkpoint-load
/// and calibration modules.
const SCANNED: &[&str] = &[
    "src/cube_read_plan_v1.rs",
    "src/cube_read_plan_v1/panel.rs",
    "src/cube_training_tripwire_v1.rs",
    "src/cube_owner_view_v1/checkpoint.rs",
    "examples/cube_training_launcher_v1.rs",
    "examples/cube_training_launcher/m5.rs",
    "examples/cube_training_launcher/reads.rs",
    "examples/cube_training_launcher/calibrate.rs",
    "examples/cube_training_launcher/d9.rs",
    "examples/cube_pod_runner/worker.rs",
];

/// A raw read or listing of a path.
const RAW: &[&str] = &[
    "fs::read(",
    "fs::read_to_string(",
    "File::open(",
    "read_dir(",
    ".read_to_string(",
];

/// The raw reads that stay, each with its reason: the read path's own
/// internals, the launcher's own binary, and listings that read names (and
/// each entry's own type) only. (file, a fragment naming exactly one line,
/// reason)
const ALLOWED: &[(&str, &str, &str)] = &[
    (
        "src/cube_read_plan_v1.rs",
        "    fs::read(path).map_err(io)",
        "read_regular itself: the bytes, after symlink_metadata shows a regular file",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "    match fs::read_dir(path) {",
        "read_dir_if_present itself: names, for the listings below and attempted_by_name",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "    let entries = fs::read_dir(set_dir)",
        "check_prep_identity: the names of a set's attempts, each probed by its own metadata",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "for item in fs::read_dir(&done)",
        "check_prep_retry: done/'s names and modification times only, after exec_receipt_present",
    ),
    (
        "src/cube_read_plan_v1.rs",
        "for dir_entry in fs::read_dir(&prep_dir)",
        "prep acceptance: prep/'s names against the receipt's outputs, each read by read_regular",
    ),
    (
        "examples/cube_training_launcher_v1.rs",
        "    fs::read(path)",
        "read_regular itself: the bytes, after require_regular",
    ),
    (
        "examples/cube_training_launcher_v1.rs",
        "let file = fs::File::open(path)?;",
        "read_table_bytes: the table's capped read, after require_regular",
    ),
    (
        "examples/cube_training_launcher_v1.rs",
        "fs::read(env::current_exe()?)",
        "the launcher's own binary, hashed for its digest: not an input",
    ),
    (
        "examples/cube_training_launcher/m5.rs",
        "fs::read(env::current_exe()?)",
        "the launcher's own binary, hashed for its digest: not an input",
    ),
    (
        "examples/cube_training_launcher/calibrate.rs",
        "for entry in fs::read_dir(exec_dir)",
        "a ring execution's names and each entry's own type, after require_directory",
    ),
];

/// The raw reads of `text`, by line number, outside comments and
/// `#[cfg(test)]` items (each skipped to its balanced closing brace, or its
/// `;` when it has no body).
fn raw_reads(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut skipping: Option<(i64, bool)> = None;
    for (index, line) in text.lines().enumerate() {
        let code = line.trim_start();
        if code.starts_with("//") {
            continue;
        }
        let braces = code.matches('{').count() as i64 - code.matches('}').count() as i64;
        if let Some((depth, opened)) = skipping.as_mut() {
            *depth += braces;
            *opened |= code.contains('{');
            if *depth <= 0 && (*opened || code.ends_with(';')) {
                skipping = None;
            }
            continue;
        }
        if let Some(rest) = code.strip_prefix("#[cfg(test)]") {
            let rest = rest.trim();
            if rest.is_empty() {
                skipping = Some((0, false));
            } else if braces > 0 {
                skipping = Some((braces, true));
            }
            continue;
        }
        if RAW.iter().any(|raw| code.contains(raw)) {
            out.push((index + 1, line.to_owned()));
        }
    }
    out
}

/// Ruling 2: no raw read of an input path outside the read path's helpers.
/// Every raw read the scan finds is one allowed line, and every allowed line
/// names exactly one raw read and gives its reason.
#[test]
fn b3_no_raw_input_read_outside_the_read_path() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = BTreeMap::new();
    let mut unexplained = Vec::new();
    for file in SCANNED {
        let reads = raw_reads(&fs::read_to_string(root.join(file)).unwrap());
        for (number, line) in &reads {
            let allowed = ALLOWED
                .iter()
                .filter(|(f, fragment, _)| f == file && line.contains(fragment))
                .count();
            if allowed != 1 {
                unexplained.push(format!("{file}:{number}: {}", line.trim()));
            }
        }
        found.insert(*file, reads);
    }
    assert!(
        unexplained.is_empty(),
        "raw reads outside the read path:\n{}",
        unexplained.join("\n")
    );
    for (file, fragment, reason) in ALLOWED {
        assert!(!reason.is_empty());
        let matches = found[file]
            .iter()
            .filter(|(_, line)| line.contains(fragment))
            .count();
        assert_eq!(matches, 1, "{file}: {fragment:?} names {matches} raw reads");
    }
}

/// The scan itself: it finds a raw read, and skips comments and test items.
#[test]
fn b3_the_scan_finds_raw_reads_and_skips_test_items() {
    let source = "fn a(p: &Path) {\n    let x = fs::read(p);\n}\n\
        // fs::read(p) in a comment\n\
        #[cfg(test)]\nmod tests {\n    fn b() {\n        fs::read_to_string(p);\n    }\n}\n\
        #[cfg(test)]\nfn c(\n    p: &Path,\n) {\n    fs::read_dir(p);\n}\n\
        fn d() {\n    let y = File::open(q);\n}\n";
    let lines: Vec<usize> = raw_reads(source).into_iter().map(|(n, _)| n).collect();
    assert_eq!(lines, vec![2, 18]);
}

#[cfg(unix)]
fn make_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
fn make_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::windows::fs::symlink_dir(target, link)
}

/// Neon finding 4 (B3): a ring execution's slot is a directory by its own
/// metadata, so a link at exec-0, even to a whole valid execution, is refused,
/// never followed. Run where links can be made (CI's Linux; a Windows desktop
/// without the link privilege skips it, as the harness does). ee6754b39
/// followed the link and accepted the execution.
#[test]
fn b3_a_linked_ring_execution_is_refused() {
    let doc: Value = serde_json::from_str(&conformance_text()).unwrap();
    let case = doc["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["id"] == "E23")
        .unwrap()
        .clone();
    let root = Scratch::new();
    materialize(&root.0, &doc, &case);
    let run_dir = root.0.join("m5-calibration/v1");
    let pilot: mtg_kernel::cube_pod_runner_v1::PilotInfo =
        serde_json::from_value(case["args"]["admitted"]["pilot"].clone()).unwrap();
    let binary = case["args"]["admitted"]["binary"]
        .as_str()
        .unwrap()
        .to_owned();
    m5::calibrate::read_ring_execution(&run_dir, "v1", 0, &pilot, &binary).unwrap();
    let moved = root.0.join("exec-0-elsewhere");
    fs::rename(run_dir.join("exec-0"), &moved).unwrap();
    if make_dir_symlink(&moved, &run_dir.join("exec-0")).is_err() {
        eprintln!("b3_a_linked_ring_execution_is_refused: no link privilege here, skipped");
        return;
    }
    let error = m5::calibrate::read_ring_execution(&run_dir, "v1", 0, &pilot, &binary)
        .unwrap_err()
        .to_string();
    assert!(error.contains("is not a directory"), "{error}");
}
