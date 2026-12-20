//! Standalone Cube timing. The driver owns both clock edges and every training
//! artifact. Slot retries stay inside collection. A previous invocation, even
//! one that left only an empty output directory, cannot supply this interval.

use super::{
    run_native_expanded_training_timed_v1, trajectory_archive_v1::TrajectoryArchiveV1,
    IntervalClockV1, NativeExpandedTrainingRunV1, INTERVAL_CLOCK_SCHEMA_V1,
};
use mtg_kernel::durable_publication_v1::capture_existing_publication_parent_v1;
use mtg_kernel::expanded_deck_training_v1::ExpandedUpdateBackendV1;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

const FLAG: &str = "--cube-one-update-clock-v1";
const USAGE: &str = "usage: native_expanded_training_run_v1 ABS_CONFIG.json \
                     --cube-one-update-clock-v1 ABS_RECORD.json";
const PROFILE: &str = "cube-hand/v2";
const SCHEMA: &str = "mtg-kernel-native-expanded-training-run/cube-hand-v2";

/// Leave just the config for the normal reader. In particular, no other mode
/// can consume this switch as a value or install an exact GPU service.
pub(super) fn take_record(args: &mut Vec<OsString>) -> Result<Option<PathBuf>, String> {
    let prefix = b"--cube-one-update-clock";
    if !args
        .iter()
        .any(|arg| arg.as_encoded_bytes().starts_with(prefix))
    {
        return Ok(None);
    }
    let [config, flag, record] = args.as_slice() else {
        return Err(USAGE.into());
    };
    if flag != FLAG || !Path::new(config).is_absolute() || !Path::new(record).is_absolute() {
        return Err(USAGE.into());
    }
    let record = PathBuf::from(record);
    args.truncate(1);
    Ok(Some(record))
}

fn check_plan(config: &NativeExpandedTrainingRunV1) -> Result<(), String> {
    let [iteration] = config.iterations.as_slice() else {
        return Err("Cube timing requires exactly one planned iteration".into());
    };
    // The ordinary driver still validates the schema, deck contract and every
    // episode, and checks the loaded start before publishing the plan.
    if config.schema != SCHEMA
        || !config.hand_knowledge_by_name_v2
        || config.cube_hand_profile.as_deref() != Some(PROFILE)
        || iteration.episodes.is_empty()
        || iteration
            .episodes
            .iter()
            .any(|item| !item.episode.hand_knowledge_by_name_v2)
    {
        return Err("Cube timing requires cube-hand/v2 throughout the schedule".into());
    }
    if config.update_backend != ExpandedUpdateBackendV1::Cpu {
        return Err("Cube timing requires a CPU update".into());
    }
    // External search packets can arrive after dispatch. Their inputs cannot
    // be reserved as a new run or failure record, even on an invalid plan.
    if config.search_targets.is_some() {
        return Err("Cube timing does not accept external search targets".into());
    }
    // Scheduled assignments provide the opponents. Reject all collector-only
    // sources before an absent nested input can become a new clock or run path.
    if iteration.episodes.iter().any(|item| {
        let episode = &item.episode;
        episode.opponent.is_some()
            || episode.opponent_search.is_some()
            || episode.opponent_kind.is_some()
    }) {
        return Err("Cube timing does not accept embedded episode opponents".into());
    }
    if config
        .line_b
        .as_ref()
        .is_some_and(|options| options.teacher.is_some())
    {
        return Err("Cube timing does not accept a line (b) teacher".into());
    }
    let previous = match &config.trajectory_archive {
        TrajectoryArchiveV1::Full { previous_iteration }
        | TrajectoryArchiveV1::Light {
            previous_iteration, ..
        } => previous_iteration,
    };
    if previous.is_some() || config.encoder_refusal_previous_iteration.is_some() {
        return Err("Cube timing cannot continue a previous iteration".into());
    }
    Ok(())
}

// A missing input must not become the destination of a failure record.
// Check file presence only. The driver owns validation of the pinned bytes.
fn check_input_files(config: &NativeExpandedTrainingRunV1) -> Result<(), String> {
    let require_file = |path: &Path| {
        if !path.is_absolute() {
            return Err("Cube timing requires absolute input paths".into());
        }
        let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("expected a Cube input file at {}", path.display()));
        }
        Ok(())
    };
    let sources = std::iter::once(&config.initial_source)
        .chain(config.opponents.iter().map(|opponent| &opponent.source))
        .chain(config.e_supported.iter().map(|options| &options.teacher));
    for source in sources {
        for pin in std::iter::once(&source.play_import)
            .chain(source.checkpoint.iter())
            .chain(source.s_learner.iter().map(|s| &s.initial))
            .chain(source.w_learner.iter().map(|w| &w.initial))
        {
            require_file(&pin.path)?;
        }
    }
    if let Some(table) = &config.card_semantics {
        require_file(&table.table_path)?;
    }
    if let Some(ledger) = &config.chain_ledger {
        require_file(&ledger.source)?;
    }
    Ok(())
}

fn require_absent(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
        Ok(_) => Err(format!("Cube output already exists: {}", path.display())),
    }
}

#[cfg(any(windows, test))]
fn windows_alias(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ');
    let base = base.to_ascii_uppercase();
    name.contains(':')
        || name.ends_with(['.', ' '])
        || matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
        )
        || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|n| {
                let digit = matches!(n.as_bytes(), [b'1'..=b'9']);
                digit || matches!(n, "\u{b9}" | "\u{b2}" | "\u{b3}")
            })
}

fn destination(path: &Path) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or("Cube timing output is not UTF-8")?;
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err("Cube timing output needs a parent and file name".into());
    };
    if !path.is_absolute()
        || text.ends_with(std::path::is_separator)
        || text
            .split(std::path::is_separator)
            .any(|p| matches!(p, "." | ".."))
    {
        return Err("Cube timing requires absolute output paths without traversal".into());
    }
    #[cfg(windows)]
    for component in path.components() {
        use std::path::{Component, Prefix};
        let ambiguous = match component {
            Component::Normal(part) => windows_alias(part.to_str().ok_or("invalid output name")?),
            Component::Prefix(prefix) => {
                matches!(prefix.kind(), Prefix::DeviceNS(_) | Prefix::Verbatim(_))
            }
            _ => false,
        };
        if ambiguous {
            return Err("ambiguous Windows output name for Cube timing".into());
        }
    }
    let parent = capture_existing_publication_parent_v1(parent).map_err(|e| e.to_string())?;
    require_absent(path)?;
    Ok(parent.canonical_path().join(name))
}

/// Both parents must already exist, so the new root cannot contain the
/// record or vice versa. The caller retains exclusive custody of both.
fn claim_output(root: &Path, record: &Path) -> Result<(), String> {
    let directory = destination(root)?;
    let sidecar = destination(record)?;
    let left = directory.as_os_str().as_encoded_bytes();
    let right = sidecar.as_os_str().as_encoded_bytes();
    if directory == sidecar || (cfg!(windows) && left.eq_ignore_ascii_case(right)) {
        return Err("Cube timing record aliases the run directory".into());
    }
    create_run_directory(root, record)
}

fn create_run_directory(root: &Path, record: &Path) -> Result<(), String> {
    fs::create_dir(root).map_err(|e| format!("cannot create fresh Cube run directory: {e}"))?;
    // Resolve case, short-name and other filesystem aliases against the now
    // existing directory. Only this fresh, still empty claim may be undone.
    if let Err(error) = require_absent(record) {
        fs::remove_dir(root).map_err(|cleanup| {
            format!("{error}. Cannot release fresh Cube directory: {cleanup}")
        })?;
        return Err(error);
    }
    Ok(())
}

fn one_completion(root: &Path, result: &Value) -> bool {
    let Some([pin]) = result["iterations"].as_array().map(Vec::as_slice) else {
        return false;
    };
    let expected = root.join("iterations").join("000000").join("complete.json");
    result["schema"] == SCHEMA
        && result["complete"] == true
        && result["planned_iterations"] == 1
        && result["completed_iterations"] == 1
        && result["cube_hand_profile"] == PROFILE
        && result["hand_knowledge_by_name_v2"] == true
        && result["device"] == "cpu"
        && result.get("gpu_ordinal") == Some(&Value::Null)
        && result["actual_identity"]["adam_step"] == 1
        && pin["path"].as_str().map(Path::new) == Some(expected.as_path())
        && pin["sha256"]
            .as_str()
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn one_interval(record: &Value) -> bool {
    let interval = &record["interval"];
    let outside = &record["outside_interval"];
    let (Some(setup), Some(elapsed), Some(tail), Some(total)) = (
        outside["setup_ns"].as_u64(),
        interval["elapsed_ns"].as_u64(),
        outside["final_ns"].as_u64(),
        record["process"]["invocation_ns"].as_u64(),
    ) else {
        return false;
    };
    record["schema"] == INTERVAL_CLOCK_SCHEMA_V1
        && record["unit"] == "ns"
        && record["valid"] == true
        && record["process"]["process_id"] == std::process::id()
        && record["run"] == json!({"returned":"ok","complete":true,"error":null})
        && interval["through_updates"] == 1
        && interval["complete"] == true
        && interval["incomplete_reasons"] == json!([])
        && interval["unlisted_reasons"] == 0
        && interval["events_after_endpoint"] == 0
        && interval["collect_dispatch_ns"] == json!([0])
        && interval["published_ns"] == json!([elapsed])
        && elapsed > 0
        && setup.checked_add(elapsed).and_then(|n| n.checked_add(tail)) == Some(total)
}

/// Keep the actual return status and both offsets even if finalization failed.
/// A generic interval can be valid for a partial run or have later events.
fn check_outcome(
    root: &Path,
    record: &mut Value,
    result: Result<Value, String>,
) -> Result<(), String> {
    let outcome = result.and_then(|run| {
        if !one_completion(root, &run) {
            return Err("Cube timing requires one completed CPU iteration".into());
        }
        if !one_interval(record) {
            return Err("Cube timing requires exactly one fresh dispatch and publication".into());
        }
        Ok(())
    });
    if outcome.is_err() {
        record["valid"] = false.into();
    }
    outcome
}

pub(super) fn run(
    config: &NativeExpandedTrainingRunV1,
    bytes: &[u8],
    path: &Path,
    invocation_started: Instant,
) -> Result<(), String> {
    check_plan(config)?;
    #[cfg(feature = "gpu-exact-v1")]
    if mtg_kernel::gpu_exact_v1::inference_receipt_v1().is_some()
        || mtg_kernel::gpu_exact_v1::learner_receipt_v1().is_some()
    {
        return Err("Cube timing requires a process without exact GPU services".into());
    }
    if std::env::var_os("MTG_KERNEL_CACHE_DIAGNOSTICS_V1").is_some() {
        return Err("Cube timing cannot append to a cache diagnostics file".into());
    }
    check_input_files(config)?;
    claim_output(&config.output_directory, path)?;
    let mut clock = IntervalClockV1::new_v1(1, invocation_started);
    let result = run_native_expanded_training_timed_v1(config, None, &mut clock);
    let result = result.and_then(|run| {
        let line = serde_json::to_string(&run).map_err(|e| e.to_string())?;
        let mut out = std::io::stdout().lock();
        writeln!(out, "{line}")
            .and_then(|()| out.flush())
            .map_err(|e| format!("writing Cube run result: {e}"))?;
        Ok(run)
    });
    let status = result
        .as_ref()
        .map(|run| run["complete"] == true)
        .map_err(String::as_str);
    let mut record = clock.finish_v1(status);
    let outcome = check_outcome(&config.output_directory, &mut record, result);
    super::publish_clock(config, bytes, path, record, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue1342_cube_one_update_clock_standalone_arguments() {
        let config = std::env::temp_dir().join("config.json").into_os_string();
        let path = std::env::temp_dir().join("clock.json");
        let flag = OsString::from(FLAG);
        let record = path.clone().into_os_string();
        let valid = vec![config.clone(), flag.clone(), record.clone()];
        let mut args = valid.clone();
        assert_eq!(take_record(&mut args).unwrap(), Some(path));
        assert_eq!(args.as_slice(), std::slice::from_ref(&config));

        for mut args in [
            vec![config.clone()],
            vec!["--validate-config".into(), config.clone()],
            vec![config.clone(), "--interval-clock-v1".into(), record.clone()],
        ] {
            let before = args.clone();
            assert_eq!(take_record(&mut args).unwrap(), None);
            assert_eq!(args, before);
        }
        for mut args in [
            vec![flag.clone()],
            vec![config.clone(), flag.clone()],
            vec![config.clone(), format!("{FLAG}=x").into()],
            vec![config.clone(), flag.clone(), "relative.json".into()],
            vec![config.clone(), flag.clone(), flag.clone()],
            vec!["--settle-vector-tanh".into(), flag.clone(), record.clone()],
            vec!["--validate-config".into(), config.clone(), flag.clone()],
            vec![flag, config, record],
        ] {
            assert!(take_record(&mut args).is_err());
        }
        for other in [
            FLAG,
            "--interval-clock-v1",
            "--max-new-iterations",
            "--gpu-exact-inference",
            "--gpu-exact-learner",
            "--gpu-exact-latency-us",
            "--gpu-exact-kernels",
            "--gpu-exact-wait",
            "--portable-output",
            "--opponent-cache-entries",
            "--fixture-flat-v4",
            "--unknown",
        ] {
            for index in [1, 3] {
                let mut args = valid.clone();
                let value = match other {
                    FLAG | "--interval-clock-v1" => valid[2].clone(),
                    _ => OsString::from("1"),
                };
                args.insert(index, value);
                args.insert(index, OsString::from(other));
                assert!(take_record(&mut args).is_err(), "{other} at {index}");
            }
        }
    }

    // Only decode a schedule. These synthetic pins are never loaded.
    fn plan() -> NativeExpandedTrainingRunV1 {
        let deck = json!({"label":"deck","mainboard":vec![0; 40],"sideboard":[]});
        let slot = |id: &str| {
            json!({
                "opponent":{"kind":"current"},
                "episode":{
                    "id":id,"seed":1,"starting_player":0,"learner_seat":0,
                    "registered":[deck,deck],"selected":[deck,deck],"postboard":false,
                    "max_physical_decisions":100,"max_policy_steps":100,
                    "deck_format":"limited40-v1","cube_flat_action_contract":true,
                    "hand_knowledge_by_name_v2":true
                }
            })
        };
        let config = json!({
            "schema":SCHEMA,"cube_hand_profile":PROFILE,"hand_knowledge_by_name_v2":true,
            "initial_source":{
                "play_import":{"path":"play.json","sha256":"a".repeat(64)},
                "feature_transfer":{
                    "expected_feature_contract_digest":"b".repeat(64),
                    "expected_feature_encoding_digest":"c".repeat(64)
                },
                "checkpoint":{"path":"start.json","sha256":"d".repeat(64)}
            },
            "opponents":[],"iterations":[{"episodes":[slot("a"),slot("b")]}],
            "learning_rate":0.0001,"value_coefficient":0.5,"output_directory":"run",
            "collection_workers":2,"max_non_natural_episode_fraction":0.5,
            "encoder_refusal_voids":{
                "eligible_kinds":["UnsupportedVisibleObservation"],
                "max_voided_slots_per_update":1,"max_retry_affected_slots_per_update":1,
                "max_run_void_fraction":0.005,"min_run_slots_for_fraction":2000
            }
        });
        NativeExpandedTrainingRunV1::from_json_v1(&config.to_string()).unwrap()
    }

    #[test]
    fn issue1342_cube_one_update_clock_counts_iterations_and_preserves_retry_options() {
        let mut run = plan();
        let before = serde_json::to_vec(&run).unwrap();
        check_plan(&run).unwrap();
        assert_eq!(serde_json::to_vec(&run).unwrap(), before);
        run.encoder_refusal_voids = None;
        check_plan(&run).unwrap();
        run.max_non_natural_episode_fraction = 0.0;
        check_plan(&run).unwrap();
        for length in [0, 2, 16] {
            let mut wrong = run.clone();
            wrong.iterations = vec![run.iterations[0].clone(); length];
            assert!(check_plan(&wrong).is_err());
        }
        let mut gpu = run.clone();
        gpu.update_backend = ExpandedUpdateBackendV1::Cuda { device_ordinal: 0 };
        assert!(check_plan(&gpu).is_err());
        let mut mixed = run.clone();
        mixed.iterations[0].episodes[1]
            .episode
            .hand_knowledge_by_name_v2 = false;
        assert!(check_plan(&mixed).is_err());
        let mut legacy = run.clone();
        legacy.hand_knowledge_by_name_v2 = false;
        assert!(check_plan(&legacy).is_err());
        legacy.hand_knowledge_by_name_v2 = true;
        legacy.cube_hand_profile = None;
        assert!(check_plan(&legacy).is_err());

        let previous = run.initial_source.checkpoint.clone();
        run.encoder_refusal_previous_iteration = previous.clone();
        assert!(check_plan(&run).is_err());
        run.encoder_refusal_previous_iteration = None;
        run.trajectory_archive = TrajectoryArchiveV1::Full {
            previous_iteration: previous,
        };
        assert!(check_plan(&run).is_err());
    }

    fn completion(root: &Path) -> Value {
        json!({
            "schema":SCHEMA,"complete":true,"planned_iterations":1,"completed_iterations":1,
            "cube_hand_profile":PROFILE,"hand_knowledge_by_name_v2":true,
            "device":"cpu","gpu_ordinal":null,"actual_identity":{"adam_step":1},
            "iterations":[{"path":root.join("iterations/000000/complete.json"),
                           "sha256":"a".repeat(64)}]
        })
    }

    fn record() -> Value {
        json!({
            "schema":INTERVAL_CLOCK_SCHEMA_V1,"unit":"ns","valid":true,
            "interval":{
                "through_updates":1,"complete":true,"elapsed_ns":20,
                "collect_dispatch_ns":[0],"published_ns":[20],"events_after_endpoint":0,
                "incomplete_reasons":[],"unlisted_reasons":0
            },
            "outside_interval":{"setup_ns":7,"final_ns":5},
            "process":{"invocation_ns":32,"process_id":std::process::id()},
            "run":{"returned":"ok","complete":true,"error":null}
        })
    }

    #[test]
    fn issue1342_cube_one_update_clock_requires_one_completed_cpu_iteration() {
        let root = Path::new("run");
        let run = completion(root);
        let mut good = record();
        check_outcome(root, &mut good, Ok(run.clone())).unwrap();
        assert_eq!(good, record());

        for (field, value) in [
            ("/complete", json!(false)),
            ("/planned_iterations", json!(2)),
            ("/completed_iterations", json!(0)),
            ("/iterations", json!([])),
            (
                "/iterations",
                json!([run["iterations"][0], run["iterations"][0]]),
            ),
            ("/iterations/0/path", json!("other")),
            ("/iterations/0/sha256", Value::Null),
            ("/hand_knowledge_by_name_v2", json!(false)),
            ("/actual_identity/adam_step", json!(2)),
            ("/device", json!("cuda")),
            ("/gpu_ordinal", json!(0)),
        ] {
            let mut bad = run.clone();
            *bad.pointer_mut(field).unwrap() = value;
            assert!(!one_completion(root, &bad), "{field}");
        }
    }

    #[test]
    fn issue1342_cube_one_update_clock_requires_exactly_one_positive_pair() {
        let root = Path::new("run");
        let run = completion(root);
        for (field, value) in [
            ("/valid", json!(false)),
            ("/run/complete", json!(false)),
            ("/run/returned", json!("error")),
            ("/run/error", json!("late failure")),
            ("/interval/through_updates", json!(16)),
            ("/interval/complete", json!(false)),
            ("/interval/collect_dispatch_ns", json!([1])),
            ("/interval/collect_dispatch_ns", json!([0, 1])),
            ("/interval/elapsed_ns", Value::Null),
            ("/interval/published_ns", json!([])),
            ("/interval/published_ns", json!([19])),
            ("/interval/published_ns", json!([20, 20])),
            ("/interval/events_after_endpoint", json!(1)),
            ("/interval/incomplete_reasons", json!(["prior attempt"])),
            ("/interval/unlisted_reasons", json!(1)),
            ("/outside_interval/setup_ns", Value::Null),
            ("/outside_interval/final_ns", Value::Null),
            ("/outside_interval/final_ns", json!(u64::MAX)),
            ("/process/invocation_ns", json!(33)),
            ("/process/process_id", Value::Null),
        ] {
            let mut bad = record();
            *bad.pointer_mut(field).unwrap() = value;
            assert!(
                check_outcome(root, &mut bad, Ok(run.clone())).is_err(),
                "{field}"
            );
            assert_eq!(bad["valid"], false);
        }
        let mut zero = record();
        zero["interval"]["elapsed_ns"] = json!(0);
        zero["interval"]["published_ns"] = json!([0]);
        zero["process"]["invocation_ns"] = json!(12);
        assert!(!one_interval(&zero));
    }

    #[test]
    fn issue1342_cube_one_update_clock_keeps_partial_and_failed_publication_evidence() {
        let root = Path::new("run");
        let mut partial = record();
        partial["run"]["complete"] = json!(false);
        let mut run = completion(root);
        run["complete"] = json!(false);
        assert!(check_outcome(root, &mut partial, Ok(run)).is_err());
        assert_eq!(partial["valid"], false);
        assert_eq!(partial["interval"], record()["interval"]);
        assert_eq!(partial["run"]["complete"], false);

        let error = "completion.json failed";
        let mut failed = record();
        failed["valid"] = json!(false);
        failed["run"] = json!({"returned":"error","complete":null,"error":error});
        let before = failed.clone();
        let outcome = check_outcome(root, &mut failed, Err(error.into()));
        assert_eq!(outcome.unwrap_err(), error);
        assert_eq!(failed, before);
    }

    fn check_unsupported_inputs(config: &NativeExpandedTrainingRunV1, record: &Path) {
        let refuse = |wire: Value, expected: &str| {
            let raw = wire.to_string();
            let parsed = NativeExpandedTrainingRunV1::from_json_v1(&raw).unwrap();
            assert_eq!(
                run(&parsed, raw.as_bytes(), record, Instant::now()).unwrap_err(),
                expected
            );
            assert!(!config.output_directory.exists() && !record.exists());
        };
        let pin = json!({"path":record, "sha256":"a".repeat(64)});
        let mut source = json!(config.initial_source);
        source["play_import"] = pin.clone();
        for (field, input) in [
            ("opponent", source.clone()),
            ("opponent_search", pin.clone()),
            (
                "opponent_kind",
                json!({"kind":"public_checkpoint", "config":pin, "checkpoint":pin}),
            ),
            (
                "opponent_kind",
                json!({"kind":"legacy", "source":source, "v3_forced_actions":false, "admission":pin}),
            ),
        ] {
            let mut wire = json!(config);
            wire["iterations"][0]["episodes"][1]["episode"][field] = input;
            refuse(
                wire,
                "Cube timing does not accept embedded episode opponents",
            );
        }
        let mut wire = json!(config);
        wire["line_b"] = json!({
            "optimizer_mask":"line-b-head-only-mask-v1",
            "teacher":{"direction":"reverse-kl", "coefficient":1.0, "temperature":1.0,
                       "rollouts":1, "workers":1, "games":[null,null]}
        });
        refuse(wire, "Cube timing does not accept a line (b) teacher");
    }

    #[test]
    fn issue1342_cube_one_update_clock_fresh_outputs_and_error_precedence() {
        let parent = fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("cube-clock-test-{}", std::process::id()));
        fs::create_dir(&parent).unwrap();
        let root = parent.join("run");
        let record = parent.join("record.json");
        // A declared bank file may be missing. Refuse the mode before the
        // driver can publish an error at that same path.
        let mut searched = plan();
        searched.output_directory = root.clone();
        let import = parent.join("play.json");
        fs::write(&import, b"{}").unwrap();
        searched.initial_source.play_import.path = import.clone();
        searched.initial_source.checkpoint = None;
        check_plan(&searched).unwrap();
        check_input_files(&searched).unwrap();
        check_unsupported_inputs(&searched, &record);
        searched.search_targets = Some(
            serde_json::from_value(json!({
                "packets_directory":parent, "bank_spec":{"path":record,"sha256":"a".repeat(64)},
                "opponents":[], "coefficient":1.0, "denominator":1, "run":"test", "arm":"test",
                "seed":1, "update_offset":0, "wait_seconds":1, "allocation":{}
            }))
            .unwrap(),
        );
        assert_eq!(
            run(&searched, b"{}", &record, Instant::now()).unwrap_err(),
            "Cube timing does not accept external search targets"
        );
        assert!(!root.exists() && !record.exists());
        fs::remove_file(import).unwrap();
        assert!(claim_output(&root, &root).is_err());
        // Exercise the post-create collision even on a case-sensitive volume.
        assert!(create_run_directory(&root, &root)
            .unwrap_err()
            .contains("Cube output already exists"));
        assert!(!root.exists());
        fs::create_dir(&root).unwrap();
        assert!(create_run_directory(&root, &root).is_err());
        assert!(root.is_dir());
        fs::remove_dir(&root).unwrap();
        assert!(claim_output(&root, &root.join("completion.json")).is_err());
        assert!(claim_output(&record.join("run"), &record).is_err());
        assert!(destination(Path::new("relative.json")).is_err());
        let traversal = format!("{}/run/../record.json", parent.display());
        assert!(destination(Path::new(&traversal)).is_err());
        let trailing = format!("{}/record.json/", parent.display());
        assert!(destination(Path::new(&trailing)).is_err());
        #[cfg(windows)]
        assert!(claim_output(&root, &parent.join("RUN")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("missing", &record).unwrap();
            assert!(claim_output(&root, &record).is_err());
            fs::remove_file(&record).unwrap();
            std::os::unix::fs::symlink(&parent, &record).unwrap();
            assert!(claim_output(&root, &record.join("clock.json")).is_err());
            fs::remove_file(&record).unwrap();
        }
        assert!(!root.exists());
        claim_output(&root, &record).unwrap();
        assert!(claim_output(&root, &record).is_err());

        let mut inputs = plan();
        inputs.initial_source.play_import.path = record.clone();
        inputs.initial_source.checkpoint = None;
        assert!(check_input_files(&inputs).is_err());

        let mut config = plan();
        config.output_directory = root.clone();
        let error = "original failure";
        let save = |path: &Path, outcome| {
            let diagnostic = json!({"valid":false});
            crate::publish_clock(&config, b"raw", path, diagnostic, outcome)
        };
        assert_eq!(save(&record, Err(error.into())).unwrap_err(), error);
        assert!(check_input_files(&inputs).is_ok());
        let before = fs::read(&record).unwrap();
        let saved: Value = serde_json::from_slice(&before).unwrap();
        assert_eq!(saved["output_directory"], json!(root));
        assert_eq!(
            saved["config_sha256"],
            format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(b"raw"))
        );
        assert!(claim_output(&parent.join("other"), &record).is_err());
        assert_eq!(fs::read(&record).unwrap(), before);

        let missing = parent.join("missing/record.json");
        assert!(save(&missing, Ok(()))
            .unwrap_err()
            .contains("record not written"));
        assert_eq!(save(&missing, Err(error.into())).unwrap_err(), error);
        fs::remove_file(record).unwrap();
        fs::remove_dir(root).unwrap();
        fs::remove_dir(parent).unwrap();
    }

    #[test]
    fn issue1342_cube_one_update_clock_windows_output_aliases() {
        for name in [
            "name.",
            "name ",
            "file:stream",
            "NUL.json",
            "cOm1",
            "lpt\u{b2}.txt",
        ] {
            assert!(windows_alias(name), "{name}");
        }
        assert!(!windows_alias("clock.json"));
    }
}
