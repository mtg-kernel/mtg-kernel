use std::process::Command;

#[test]
fn placement_and_exact_gpu_inference_are_refused_before_opening_inputs_v1() {
    let dir = std::env::temp_dir();
    let output = Command::new(env!("CARGO_BIN_EXE_native_expanded_training_run_v1"))
        .arg(dir.join("missing-placement-test-config.json"))
        .arg("--cpu-partition-v1")
        .arg(dir.join("missing-placement-test-spec.json"))
        .args(["--gpu-exact-inference", "0"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(
        stderr.contains("--cpu-partition-v1 is not available with --gpu-exact-inference"),
        "{stderr}"
    );
}
