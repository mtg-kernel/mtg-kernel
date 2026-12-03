//! E4 M1: every option of `native_expanded_training_run_v1` that selects or
//! tunes a GPU learner, in every mode that accepts it, parses without a panic.
//!
//! Each option once, with an absent absolute input, must end in the input's
//! not-found error (the run refuses at the file, before any device or side
//! effect). Each option given twice must be refused cleanly. A duplicate-flag
//! table shorter than the option table (fixed in 9f8e551d: the fixed-tree
//! diagnostic's `--gpu-batched-v2-resident` panicked on `seen[5]`) fails here
//! at test time. No GPU is used: the child sees no CUDA device.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

fn absent_input(tag: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "mtg-kernel-gpu-flag-parse-{}-{tag}-absent.json",
        std::process::id()
    ));
    assert!(!path.exists(), "{} must not exist", path.display());
    path
}

/// (exit code, stderr) of one run with `args`.
fn run(args: &[OsString]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_native_expanded_training_run_v1"))
        .args(args)
        .env("CUDA_VISIBLE_DEVICES", "")
        .output()
        .expect("the training binary starts");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn args(parts: &[&str], input: &Path, position: usize) -> Vec<OsString> {
    let mut out: Vec<OsString> = parts.iter().map(OsString::from).collect();
    out.insert(position, input.to_path_buf().into_os_string());
    out
}

#[test]
fn fixed_tree_diagnostic_parses_every_option_once_and_refuses_it_twice() {
    let input = absent_input("diagnostic");
    for (flag, value) in [
        ("--threads", "2"),
        ("--repeats", "1"),
        ("--relative-floor", "0.5"),
        ("--gpu-arithmetic-v2", "0"),
        ("--gpu-batched-v2", "0"),
        ("--gpu-batched-v2-resident", "0"),
    ] {
        let (code, stderr) = run(&args(&["--fixed-tree-diagnostic", flag, value], &input, 1));
        assert_eq!(code, Some(1), "{flag} once: {stderr}");
        assert!(
            stderr.contains("(os error 2)") && !stderr.contains("panicked"),
            "{flag} once must refuse at the absent input: {stderr}"
        );
        let (code, stderr) = run(&args(
            &["--fixed-tree-diagnostic", flag, value, flag, value],
            &input,
            1,
        ));
        assert_eq!(code, Some(1), "{flag} twice: {stderr}");
        assert!(
            stderr.contains(&format!("{flag} given twice")) && !stderr.contains("panicked"),
            "{flag} twice must be refused as given twice: {stderr}"
        );
    }
}

#[test]
fn training_run_parses_every_gpu_option_once_and_refuses_it_twice() {
    let input = absent_input("training");
    for flag in [
        "--gpu-exact-inference",
        "--gpu-exact-learner",
        "--gpu-arithmetic-v2",
        "--gpu-batched-v2-resident",
    ] {
        let (code, stderr) = run(&args(&[flag, "0"], &input, 0));
        assert_eq!(code, Some(1), "{flag} once: {stderr}");
        assert!(
            stderr.contains("(os error 2)") && !stderr.contains("panicked"),
            "{flag} once must refuse at the absent config: {stderr}"
        );
        let (code, stderr) = run(&args(&[flag, "0", flag, "0"], &input, 0));
        assert_eq!(code, Some(1), "{flag} twice: {stderr}");
        assert!(
            stderr.contains("unknown option") && !stderr.contains("panicked"),
            "{flag} twice must be refused: {stderr}"
        );
    }
}
