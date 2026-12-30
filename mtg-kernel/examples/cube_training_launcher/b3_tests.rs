//! PR4 round B3 (Neon's review of ee6754b39): the execution slots by their
//! own metadata. Round B3's source scan (a list of files, read line by line)
//! gave way in round B4 to b4_tests' scan of the whole area by tokens.

use super::a3_tests::{conformance_text, materialize};
use super::*;

#[cfg(unix)]
pub(super) fn make_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(windows)]
pub(super) fn make_dir_symlink(target: &Path, link: &Path) -> std::io::Result<()> {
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
    assert!(materialize(&root.0, &doc, &case));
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
