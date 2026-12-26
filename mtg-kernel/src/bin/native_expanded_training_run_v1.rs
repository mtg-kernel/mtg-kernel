mtg_kernel::fast_global_allocator!();

#[cfg(feature = "eternal-fixtures")]
use mtg_kernel::expanded_deck_training_v1::m3_supervision_v1::SupervisionV1;
use mtg_kernel::expanded_deck_training_v1::{
    configure_opponent_caches_v1, portable_chain_v1, ExpandedModelSourceV1,
    OpponentCacheRunOptionsV1,
};
use mtg_kernel::native_expanded_training_run_v1::interval_clock_v1::{
    publish_interval_record_v1, IntervalClockV1, INTERVAL_CLOCK_SCHEMA_V1, T9_THROUGH_UPDATES_V1,
};
#[cfg(feature = "eternal-fixtures")]
use mtg_kernel::native_expanded_training_run_v1::run_native_expanded_training_supervised_v1;
use mtg_kernel::native_expanded_training_run_v1::trajectory_archive_v1;
use mtg_kernel::native_expanded_training_run_v1::{
    run_native_expanded_training_timed_v1, run_native_expanded_training_v1,
    NativeExpandedTrainingRunV1,
};
#[cfg(feature = "fixture-flat-v4-json")]
use mtg_kernel::spellbench_scorer_v1::fixture_transport_v1;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

#[path = "native_expanded_training_run_v1/cube_one_update_clock_v1.rs"]
mod cube_one_update_clock_v1;

const MAX_VALIDATION_CONFIG_BYTES: usize = 16 * 1024 * 1024;

fn main() {
    // SAFETY: first statement of main; no other thread exists yet.
    unsafe { mtg_kernel::retain_freed_memory_v1() };
    mtg_kernel::opt_out_of_power_throttling_v1();
    mtg_kernel::set_default_digest_memo_mib_v1(16);
    // The driver runs on its own thread with an explicit stack, so its depth
    // does not depend on the platform's main-thread default (1 MiB on
    // Windows, where serial replay's opponent loads ran within about 64 KiB
    // of it). A panic is re-raised on the main thread, which exits as before.
    let driver = std::thread::Builder::new()
        .name("native-expanded-training".into())
        .stack_size(DRIVER_STACK_BYTES)
        .spawn(run)
        .unwrap_or_else(|error| {
            eprintln!("native expanded training: driver thread: {error}");
            std::process::exit(1);
        });
    match driver.join() {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            eprintln!("native expanded training: {error}");
            std::process::exit(1);
        }
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// The driver thread's stack: 16 MiB, as `--validate-config` uses.
const DRIVER_STACK_BYTES: usize = 16 * 1024 * 1024;

fn run() -> Result<(), String> {
    // Bounds only the opt-in interval clock's setup and invocation scopes.
    let invocation_started = std::time::Instant::now();
    // Check the standalone grammar before any mode can consume or ignore a flag.
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let cube_record = cube_one_update_clock_v1::take_record(&mut args)?;
    match args.first().and_then(|arg| arg.to_str()) {
        Some("--paper-ppo-v1" | "--check-paper-ppo-v1") => {
            if std::env::args_os().len() != 2 {
                return Err("the paper driver takes one framed configuration on stdin".into());
            }
            let check_only = std::env::args_os().nth(1).unwrap() == "--check-paper-ppo-v1";
            return mtg_kernel::native_expanded_training_run_v1::paper_ppo_v1::serve(
                std::io::stdin().lock(),
                std::io::stdout().lock(),
                check_only,
            );
        }
        Some("--settle-vector-tanh") => {
            mtg_kernel::settle_vector_tanh_v1();
            return Ok(());
        }
        Some("--write-portable-chain") => return write_portable_chain(),
        Some("--inspect-portable-chain") => return inspect_portable_chain(),
        Some("--verify-trajectory-archive") => return verify_trajectory_archive(),
        Some("--regenerate-trajectories") => return regenerate_trajectories(),
        Some("--validate-config") => {
            // Only the read-only parser uses this stack.
            return std::thread::Builder::new()
                .name("expanded-config-validation".into())
                .stack_size(16 * 1024 * 1024)
                .spawn(validate_config_mode_v1)
                .map_err(|error| error.to_string())?
                .join()
                .map_err(|_| "config validation thread panicked".to_owned())?;
        }
        _ => {}
    }
    let usage = concat!(
        "usage: native_expanded_training_run_v1 CONFIG.json [--max-new-iterations N] ",
        "[--opponent-cache-entries N] [--opponent-cache-mib N] ",
        "[--collection-opponent-cache-entries N] [--collection-opponent-cache-mib N] ",
        "[--gpu-exact-inference ORDINAL [--gpu-exact-latency-us N]] [--gpu-exact-learner ORDINAL] ",
        "[--gpu-exact-kernels v1|v2] [--gpu-exact-wait spin|block] ",
        "[--portable-output ABS_PACKAGE_DIRECTORY] [--interval-clock-v1 ABS_RECORD.json]"
    );
    #[cfg(feature = "eternal-fixtures")]
    let usage = format!("{usage} [--supervision-v1 ABS_FOLDER]");
    #[cfg(feature = "eternal-fixtures")]
    let usage = usage.as_str();
    let mut args = args.into_iter();
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let mut limit = None;
    let mut opponent_cache = OpponentCacheRunOptionsV1::default();
    let mut gpu_inference: Option<usize> = None;
    let mut gpu_latency_us: Option<u64> = None;
    let mut gpu_learner: Option<usize> = None;
    let mut gpu_kernels: Option<String> = None;
    let mut gpu_wait: Option<String> = None;
    let mut portable_output = None;
    let mut interval_record: Option<PathBuf> = None;
    #[cfg(feature = "eternal-fixtures")]
    let mut supervision: Option<SupervisionV1> = None;
    #[cfg(feature = "fixture-flat-v4-json")]
    let mut fixture_mode = None;
    let number = |value: Option<std::ffi::OsString>, what: &str| -> Result<u64, String> {
        value
            .ok_or(format!("missing {what}"))?
            .to_str()
            .ok_or(format!("invalid {what}"))?
            .parse::<u64>()
            .map_err(|e| format!("{what}: {e}"))
    };
    let text = |value: Option<std::ffi::OsString>, what: &str| -> Result<String, String> {
        value
            .ok_or(format!("missing {what}"))?
            .into_string()
            .map_err(|_| format!("invalid {what}"))
    };
    while let Some(flag) = args.next() {
        match flag.to_str() {
            #[cfg(feature = "fixture-flat-v4-json")]
            Some("--fixture-flat-v4") if fixture_mode.is_none() => {
                fixture_mode = Some(text(args.next(), "FlatV4 fixture mode")?);
            }
            Some("--max-new-iterations") if limit.is_none() => {
                limit = Some(number(args.next(), "iteration limit")? as usize);
            }
            Some("--opponent-cache-entries") if opponent_cache.entries.is_none() => {
                opponent_cache.entries =
                    Some(number(args.next(), "opponent cache entries")? as usize);
            }
            Some("--opponent-cache-mib") if opponent_cache.budget_mib.is_none() => {
                opponent_cache.budget_mib =
                    Some(number(args.next(), "opponent cache MiB")? as usize);
            }
            Some("--collection-opponent-cache-entries")
                if opponent_cache.collection_entries.is_none() =>
            {
                opponent_cache.collection_entries =
                    Some(number(args.next(), "collection opponent cache entries")? as usize);
            }
            Some("--collection-opponent-cache-mib")
                if opponent_cache.collection_budget_mib.is_none() =>
            {
                opponent_cache.collection_budget_mib =
                    Some(number(args.next(), "collection opponent cache MiB")? as usize);
            }
            Some("--gpu-exact-inference") if gpu_inference.is_none() => {
                gpu_inference = Some(number(args.next(), "GPU ordinal")? as usize);
            }
            Some("--gpu-exact-learner") if gpu_learner.is_none() => {
                gpu_learner = Some(number(args.next(), "GPU ordinal")? as usize);
            }
            Some("--gpu-exact-latency-us") if gpu_latency_us.is_none() => {
                gpu_latency_us = Some(number(args.next(), "latency")?);
            }
            Some("--gpu-exact-kernels") if gpu_kernels.is_none() => {
                gpu_kernels = Some(text(args.next(), "kernel version")?);
            }
            Some("--gpu-exact-wait") if gpu_wait.is_none() => {
                gpu_wait = Some(text(args.next(), "wait mode")?);
            }
            Some("--portable-output") if portable_output.is_none() => {
                let output = PathBuf::from(args.next().ok_or("missing portable output path")?);
                if !output.is_absolute() || output.try_exists().map_err(|e| e.to_string())? {
                    return Err("portable output must be an unused absolute directory".into());
                }
                portable_output = Some(output);
            }
            // Opt-in T9 timing (signed M3.2): one record, published after the
            // run, of the interval from the first collect dispatch through the
            // durable publication of update 16. It changes nothing in the run.
            Some("--interval-clock-v1") if interval_record.is_none() => {
                let record = PathBuf::from(args.next().ok_or("missing interval clock record")?);
                let parent_exists = record.parent().is_some_and(|parent| parent.is_dir());
                if !record.is_absolute()
                    || !parent_exists
                    || record.try_exists().map_err(|e| e.to_string())?
                {
                    return Err(
                        "interval clock record must be an unused absolute path in an existing directory"
                            .into(),
                    );
                }
                interval_record = Some(record);
            }
            // Opt-in supervision of this start (issue #1342). Its folder names
            // the run and the start, and from here on every refusal below
            // leaves a file in it.
            #[cfg(feature = "eternal-fixtures")]
            Some("--supervision-v1") if supervision.is_none() => {
                let folder = PathBuf::from(args.next().ok_or("missing supervision folder")?);
                supervision = Some(SupervisionV1::open_v1(&folder)?);
            }
            _ => return Err(format!("unknown option; {usage}")),
        }
    }
    #[cfg(feature = "eternal-fixtures")]
    if supervision.is_some() && interval_record.is_some() {
        return Err("--supervision-v1 and --interval-clock-v1 exclude each other".into());
    }
    if gpu_latency_us.is_some() && gpu_inference.is_none() {
        return Err("--gpu-exact-latency-us needs --gpu-exact-inference".into());
    }
    if (gpu_kernels.is_some() || gpu_wait.is_some())
        && gpu_inference.is_none()
        && gpu_learner.is_none()
    {
        return Err(
            "--gpu-exact-kernels and --gpu-exact-wait need --gpu-exact-inference or --gpu-exact-learner"
                .into(),
        );
    }
    // Zero: eager batching (every queued request, no extra wait).
    let gpu_latency_us = gpu_latency_us.unwrap_or(0);
    if !path.is_absolute() {
        return Err("absolute config path required".into());
    }
    let metadata = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 * 1024 {
        return Err("config exceeds 16 MiB".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 16 * 1024 * 1024 {
        return Err("config exceeds 16 MiB".into());
    }
    let config = NativeExpandedTrainingRunV1::from_json_v1(
        std::str::from_utf8(&bytes).map_err(|e| e.to_string())?,
    )?;
    #[cfg(feature = "fixture-flat-v4-json")]
    if let Some(mode) = &fixture_mode {
        if interval_record.is_some()
            || gpu_inference.is_some()
            || gpu_learner.is_some()
            || portable_output.is_some()
        {
            return Err("--fixture-flat-v4 requires a standalone CPU fixture".into());
        }
        fixture_transport_v1::install_v1(mode)?;
    }
    configure_opponent_caches_v1(&opponent_cache)?;
    if let Some(path) = cube_record {
        return cube_one_update_clock_v1::run(&config, &bytes, &path, invocation_started);
    }
    // The kernel version and wait mode change timing only, like the backends.
    if gpu_kernels.is_some() || gpu_wait.is_some() {
        #[cfg(feature = "gpu-exact-v1")]
        mtg_kernel::gpu_exact_v1::configure_v1(
            gpu_kernels.as_deref().unwrap_or("v2"),
            gpu_wait.as_deref().unwrap_or("block"),
        )?;
    }
    // Exact GPU inference changes timing only: replies equal the CPU
    // forward's bits, so it is an execution option outside the run identity.
    // Its receipt goes to stderr and to the output's gpu-exact-receipts/.
    if let Some(ordinal) = gpu_inference {
        #[cfg(feature = "gpu-exact-v1")]
        mtg_kernel::gpu_exact_v1::install_inference_service_v1(ordinal, gpu_latency_us)?;
        #[cfg(not(feature = "gpu-exact-v1"))]
        return Err(format!(
            "--gpu-exact-inference {ordinal} ({gpu_latency_us} us) needs a build with gpu-exact-v1"
        ));
    }
    // The exact GPU learner likewise gives the CPU backward's gradients.
    if let Some(ordinal) = gpu_learner {
        #[cfg(feature = "gpu-exact-v1")]
        mtg_kernel::gpu_exact_v1::install_learner_v1(ordinal)?;
        #[cfg(not(feature = "gpu-exact-v1"))]
        return Err(format!(
            "--gpu-exact-learner {ordinal} needs a build with gpu-exact-v1"
        ));
    }
    let mut interval_clock = interval_record
        .as_ref()
        .map(|_| IntervalClockV1::new_v1(T9_THROUGH_UPDATES_V1, invocation_started));
    #[cfg(not(feature = "eternal-fixtures"))]
    let result = match interval_clock.as_mut() {
        Some(clock) => run_native_expanded_training_timed_v1(&config, limit, clock),
        None => run_native_expanded_training_v1(&config, limit),
    };
    #[cfg(feature = "eternal-fixtures")]
    let result = match (interval_clock.as_mut(), &supervision) {
        (Some(clock), _) => run_native_expanded_training_timed_v1(&config, limit, clock),
        (None, Some(supervision)) => {
            run_native_expanded_training_supervised_v1(&config, limit, supervision)
        }
        (None, None) => run_native_expanded_training_v1(&config, limit),
    };
    let run_complete = result
        .as_ref()
        .is_ok_and(|result| result["complete"] == true);
    let outcome = (|| -> Result<(), String> {
        #[cfg(feature = "gpu-exact-v1")]
        if gpu_inference.is_some() || gpu_learner.is_some() {
            // Written for failed invocations too: which backend ran is provenance.
            match mtg_kernel::gpu_exact_v1::invocation_receipt_v1(
                &config.output_directory,
                result.as_ref().map_err(String::as_str),
            ) {
                Ok(receipt) => eprintln!("{receipt}"),
                // A run error stays the reported failure; an otherwise complete
                // run without its provenance receipt fails.
                Err(error) if result.is_err() => {
                    eprintln!("gpu-exact receipt not written: {error}")
                }
                Err(error) => return Err(format!("gpu-exact receipt not written: {error}")),
            }
        }
        let mut result = result?;
        #[cfg(feature = "fixture-flat-v4-json")]
        if fixture_mode.is_some() {
            result["fixture_flat_v4"] = fixture_transport_v1::receipt_v1()?;
        }
        if let Some(output) = portable_output.filter(|_| result["complete"] == true) {
            let source: ExpandedModelSourceV1 =
                serde_json::from_value(result["source"].clone()).map_err(|e| e.to_string())?;
            let manifest = portable_chain_v1::write_v1(&source, &output)?;
            result["portable_chain"] = serde_json::to_value(manifest).map_err(|e| e.to_string())?;
        }
        println!(
            "{}",
            serde_json::to_string(&result).map_err(|e| e.to_string())?
        );
        Ok(())
    })();
    #[cfg(feature = "eternal-fixtures")]
    if let Some(supervision) = supervision {
        supervision.finish_v1(outcome.as_ref().err().map(String::as_str));
    }
    let (Some(clock), Some(path)) = (interval_clock, interval_record) else {
        return outcome;
    };
    // The record is written for failed invocations too, after everything the
    // invocation does; a run error stays the reported failure.
    let status = outcome
        .as_ref()
        .map(|()| run_complete)
        .map_err(String::as_str);
    let record = clock.finish_v1(status);
    publish_clock(&config, &bytes, &path, record, outcome)
}

fn publish_clock(
    config: &NativeExpandedTrainingRunV1,
    bytes: &[u8],
    path: &Path,
    mut record: serde_json::Value,
    outcome: Result<(), String>,
) -> Result<(), String> {
    record["config_sha256"] = format!("{:x}", Sha256::digest(bytes)).into();
    record["output_directory"] =
        serde_json::to_value(&config.output_directory).unwrap_or(serde_json::Value::Null);
    record["engine_commit"] = env!("MTG_KERNEL_BUILD_GIT_HEAD").into();
    record["tracked_tree_sha256"] = env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256").into();
    match (publish_interval_record_v1(path, &record), outcome) {
        (_, Err(error)) => Err(error),
        (Err(error), Ok(())) => Err(format!("interval clock record not written: {error}")),
        (Ok(()), Ok(())) => Ok(()),
    }
}

fn write_portable_chain() -> Result<(), String> {
    let usage = concat!(
        "usage: native_expanded_training_run_v1 ",
        "--write-portable-chain ABS_SOURCE.json ABS_PACKAGE_DIRECTORY"
    );
    let mut args = std::env::args_os().skip(2);
    let source = PathBuf::from(args.next().ok_or(usage)?);
    let output = PathBuf::from(args.next().ok_or(usage)?);
    if !source.is_absolute() || args.next().is_some() {
        return Err(usage.into());
    }
    const SOURCE_CAP: u64 = 1024 * 1024;
    let metadata = std::fs::metadata(&source).map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > SOURCE_CAP {
        return Err("portable source is not a bounded regular file".into());
    }
    let file = std::fs::File::open(source).map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.take(SOURCE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > SOURCE_CAP {
        return Err("portable source exceeds byte cap".into());
    }
    let source: ExpandedModelSourceV1 =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let manifest = portable_chain_v1::write_v1(&source, &output)?;
    println!(
        "{}",
        serde_json::to_string(&manifest).map_err(|error| error.to_string())?
    );
    Ok(())
}

fn inspect_portable_chain() -> Result<(), String> {
    let usage = concat!(
        "usage: native_expanded_training_run_v1 ",
        "--inspect-portable-chain ABS_PACKAGE_DIRECTORY MANIFEST_SHA256"
    );
    let mut args = std::env::args_os().skip(2);
    let output = PathBuf::from(args.next().ok_or(usage)?);
    let expected = args.next().ok_or(usage)?;
    if args.next().is_some() {
        return Err(usage.into());
    }
    let identity = portable_chain_v1::inspect_v1(&output, expected.to_str().ok_or(usage)?)?;
    println!(
        "{}",
        serde_json::to_string(&identity).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// Archive-light audit (`trajectory_archive_v1`): verifies a run's stored
/// archive under its shared run lock, with the run's pinned build (and a
/// non-default archive's pinned executable): the contiguous receipt prefix
/// and its completion, the trajectory chain, every pinned input, every
/// output checkpoint, every kept trajectory file, every retry ledger, a
/// continuation's parent receipt, and writer recovery's checks of every
/// committed iteration (every source the run reads loads; every update's
/// checkpoint binds its trajectories, the plan's optimizer settings and any
/// teacher packet). It prints its record and reads only.
fn verify_trajectory_archive() -> Result<(), String> {
    let usage =
        "usage: native_expanded_training_run_v1 --verify-trajectory-archive ABS_RUN_DIRECTORY";
    let mut args = std::env::args_os().skip(2);
    let root = PathBuf::from(args.next().ok_or(usage)?);
    if !root.is_absolute() || args.next().is_some() {
        return Err(usage.into());
    }
    let record = trajectory_archive_v1::verify_trajectory_archive_v1(&root)?;
    println!(
        "{}",
        serde_json::to_string(&record).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// Archive-light resolution (`trajectory_archive_v1`): regenerates committed
/// updates FIRST..=LAST from their retained collecting checkpoints into a
/// fresh scratch directory that resolves outside the run, with this build,
/// which must be the run's pinned build and exact executable, and prints the
/// record. It also requires the receipt walk and writer recovery's checks
/// that verification runs. Any digest mismatch fails. The regenerated trajectory files stay only with
/// `--keep-trajectories`; otherwise only regenerated files at their own
/// scratch slots are deleted.
fn regenerate_trajectories() -> Result<(), String> {
    let usage = concat!(
        "usage: native_expanded_training_run_v1 --regenerate-trajectories ",
        "ABS_RUN_DIRECTORY FIRST LAST ABS_SCRATCH_DIRECTORY [--keep-trajectories]"
    );
    let mut args = std::env::args_os().skip(2);
    let root = PathBuf::from(args.next().ok_or(usage)?);
    let mut iteration = || {
        args.next()
            .and_then(|value| value.to_str().and_then(|text| text.parse::<usize>().ok()))
            .ok_or(usage)
    };
    let first = iteration()?;
    let last = iteration()?;
    let scratch = PathBuf::from(args.next().ok_or(usage)?);
    let keep = match args.next() {
        None => false,
        Some(flag) if flag == "--keep-trajectories" => true,
        Some(_) => return Err(usage.into()),
    };
    if !root.is_absolute() || !scratch.is_absolute() || args.next().is_some() {
        return Err(usage.into());
    }
    let record =
        trajectory_archive_v1::regenerate_trajectories_v1(&root, first, last, &scratch, keep)?;
    println!(
        "{}",
        serde_json::to_string(&record).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// Config/card validation only. This path never follows a model/checkpoint
/// pin, initializes a learner, opens a GPU, creates output paths or runs games.
/// Backend availability and source contents remain execution-time checks.
fn validate_config_mode_v1() -> Result<(), String> {
    let mut args = std::env::args_os().skip(2);
    let path = PathBuf::from(
        args.next()
            .ok_or("usage: native_expanded_training_run_v1 --validate-config ABS_CONFIG.json")?,
    );
    if args.next().is_some() {
        return Err("unexpected validation arguments".into());
    }
    if !path.is_absolute() {
        return Err("absolute config path required".into());
    }
    let file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_VALIDATION_CONFIG_BYTES as u64 {
        return Err("config exceeds 16 MiB or is not a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_VALIDATION_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_VALIDATION_CONFIG_BYTES {
        return Err("config exceeds 16 MiB".into());
    }
    let text = std::str::from_utf8(&bytes).map_err(|error| error.to_string())?;
    let config = NativeExpandedTrainingRunV1::from_json_v1(text)?;
    let cube_hand = config.validate_for_receipt_v1()?;
    let episode_count = config
        .iterations
        .iter()
        .try_fold(0_usize, |total, iteration| {
            total
                .checked_add(iteration.episodes.len())
                .ok_or("episode count overflow")
        })?;
    let mut result = serde_json::json!({
        "schema": "phase1-native-expanded-config-validation/v1",
        "config_sha256": format!("{:x}", Sha256::digest(&bytes)),
        "iterations": config.iterations.len(),
        "episode_count": episode_count,
        "collection_workers": config.collection_workers,
        "preparation_workers": config.preparation_workers,
        "runtime": {
            "engine_commit": env!("MTG_KERNEL_BUILD_GIT_HEAD"),
            "tracked_tree_sha256": env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256"),
            "card_db_hash": format!("{:016x}", mtg_kernel::card_def::KERNEL_CARDDB_HASH),
            "card_registry_sha256": format!("{:x}", Sha256::digest(include_bytes!("../../../data/cards_v1.json"))),
            "feature_identity_source_sha256": format!("{:x}", Sha256::digest(include_bytes!("../../../data/flat_policy_v3/feature_identity.rs"))),
        },
        "validation_scope": "config-shape-and-registered-cards-only",
        "native_execution": false,
        "model_loaded": false,
    });
    if let Some(profile) = cube_hand {
        result["schema"] =
            serde_json::json!("phase1-native-expanded-config-validation/cube-hand-v2");
        result["cube_hand"] = profile;
    }
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|error| error.to_string())?
    );
    Ok(())
}
