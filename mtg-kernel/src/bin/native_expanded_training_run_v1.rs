mtg_kernel::fast_global_allocator!();

use mtg_kernel::native_expanded_training_run_v1::{
    run_native_expanded_training_v1, NativeExpandedTrainingRunV1,
};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::PathBuf;

const MAX_VALIDATION_CONFIG_BYTES: usize = 16 * 1024 * 1024;

fn main() {
    // SAFETY: first statement of main; no other thread exists yet.
    unsafe { mtg_kernel::retain_freed_memory_v1() };
    mtg_kernel::opt_out_of_power_throttling_v1();
    mtg_kernel::set_default_digest_memo_mib_v1(16);
    if let Err(error) = run() {
        eprintln!("native expanded training: {error}");
        std::process::exit(1);
    }
}
fn run() -> Result<(), String> {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--settle-vector-tanh")) {
        // The chain tools call this on the host before a stage enters its
        // metered cgroup, so the one-time proof is not charged to a segment.
        mtg_kernel::settle_vector_tanh_v1();
        return Ok(());
    }
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--validate-config")) {
        // Only the new read-only parser uses this stack. Preserve the legacy
        // entry point, parsing semantics and training execution below.
        return std::thread::Builder::new()
            .name("expanded-config-validation".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(validate_config_mode_v1)
            .map_err(|error| error.to_string())?
            .join()
            .map_err(|_| "config validation thread panicked".to_owned())?;
    }
    let first = std::env::args_os().nth(1);
    if first.as_deref() == Some(std::ffi::OsStr::new("--execute-collect-shard"))
        || first.as_deref() == Some(std::ffi::OsStr::new("--merge-collection-shards"))
    {
        // Pooled collection (pooled_collection_v1): a collector host runs one
        // shard of an iteration's collection, and the learner host merges the
        // shards, with this same pinned binary.
        return std::thread::Builder::new()
            .name("pooled-collection".into())
            .stack_size(64 * 1024 * 1024)
            .spawn(pooled_collection_mode_v1)
            .map_err(|error| error.to_string())?
            .join()
            .map_err(|_| "pooled collection thread panicked".to_owned())?;
    }
    // E4 M0 evidence: the portable tanh's full-domain digest, from this
    // executable (`--tanh-portable-digest THREADS`).
    #[cfg(feature = "gpu-exact-v1")]
    if first.as_deref() == Some(std::ffi::OsStr::new("--tanh-portable-digest")) {
        let threads = std::env::args()
            .nth(2)
            .and_then(|value| value.parse::<usize>().ok())
            .ok_or("usage: --tanh-portable-digest THREADS")?;
        let started = std::time::Instant::now();
        let digest = mtg_kernel::gpu_exact_v1::portable_tanh_full_domain_sha256(threads);
        println!(
            "{}",
            serde_json::json!({
                "function": "deterministic_math_v1::tanh_f32_v1",
                "domain": "0..=u32::MAX, outputs as u32 little-endian, in order",
                "sha256": digest,
                "expected": "ca7ea9903a2329fb6f22a0e9715efbc711da76a1291c939ee063f20fae223867",
                "matches": digest == "ca7ea9903a2329fb6f22a0e9715efbc711da76a1291c939ee063f20fae223867",
                "threads": threads,
                "seconds": started.elapsed().as_secs_f64(),
                "engine_commit": env!("MTG_KERNEL_BUILD_GIT_HEAD"),
            })
        );
        return Ok(());
    }
    if first.as_deref() == Some(std::ffi::OsStr::new("--fixed-tree-diagnostic")) {
        // The fixed-tree backward's measurement of one existing update
        // (`fixed_tree_diagnostic_v1`): read-only, it trains and publishes
        // nothing. On its own thread with the update's stack needs.
        return std::thread::Builder::new()
            .name("fixed-tree-diagnostic".into())
            .stack_size(64 * 1024 * 1024)
            .spawn(fixed_tree_diagnostic_mode_v1)
            .map_err(|error| error.to_string())?
            .join()
            .map_err(|_| "fixed-tree diagnostic thread panicked".to_owned())?;
    }
    let usage = concat!(
        "usage: native_expanded_training_run_v1 CONFIG.json [--max-new-iterations N] ",
        "[--gpu-exact-inference ORDINAL [--gpu-exact-latency-us N]] [--gpu-exact-learner ORDINAL | --gpu-arithmetic-v2 ORDINAL | --gpu-batched-v2-resident ORDINAL] ",
        "[--gpu-exact-kernels v1|v2] [--gpu-exact-wait spin|block] [--collect-external PROGRAM] ",
        "| CONFIG.json --follow SPOOL [--follow-driver-lock]"
    );
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let mut limit = None;
    let mut gpu_inference: Option<usize> = None;
    let mut gpu_latency_us: Option<u64> = None;
    let mut arithmetic_device = None;
    let mut resident_device: Option<usize> = None;
    let mut gpu_learner: Option<usize> = None;
    let mut gpu_kernels: Option<String> = None;
    let mut gpu_wait: Option<String> = None;
    let mut collect_external: Option<PathBuf> = None;
    let mut follow: Option<PathBuf> = None;
    let mut follow_driver_lock = false;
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
            Some("--max-new-iterations") if limit.is_none() => {
                limit = Some(number(args.next(), "iteration limit")? as usize);
            }
            Some("--gpu-exact-inference") if gpu_inference.is_none() => {
                gpu_inference = Some(number(args.next(), "GPU ordinal")? as usize);
            }
            Some("--gpu-arithmetic-v2") if arithmetic_device.is_none() => {
                arithmetic_device = Some(number(args.next(), "GPU ordinal")? as usize);
            }
            Some("--gpu-batched-v2-resident") if resident_device.is_none() => {
                resident_device = Some(number(args.next(), "GPU ordinal")? as usize);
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
            Some("--collect-external") if collect_external.is_none() => {
                collect_external = Some(PathBuf::from(text(args.next(), "collector program")?));
            }
            Some("--follow") if follow.is_none() => {
                follow = Some(PathBuf::from(text(args.next(), "spool directory")?));
            }
            Some("--follow-driver-lock") if !follow_driver_lock => follow_driver_lock = true,
            _ => return Err(format!("unknown option; {usage}")),
        }
    }
    if follow_driver_lock && follow.is_none() {
        return Err("--follow-driver-lock needs --follow".into());
    }
    // A followed process runs every config in full through the CPU entry
    // point; it takes no iteration limit, no GPU service and (until the two
    // are proved together) no external collector.
    if follow.is_some()
        && (limit.is_some()
            || gpu_inference.is_some()
            || gpu_learner.is_some()
            || arithmetic_device.is_some()
            || resident_device.is_some()
            || gpu_latency_us.is_some()
            || gpu_kernels.is_some()
            || gpu_wait.is_some()
            || collect_external.is_some())
    {
        return Err("--follow takes no other option".into());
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
    let config: NativeExpandedTrainingRunV1 =
        serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    if let Some(ordinal) = arithmetic_device {
        if !config.update_backward_execution.is_fixed_tree_v1() || gpu_learner.is_some() {
            return Err("--gpu-arithmetic-v2 requires update_backward_execution=arithmetic_v2 and exclusive learner selection".into());
        }
        config.validate_v1()?;
        install_arithmetic_device(ordinal)?;
    }
    if gpu_learner.is_some() && config.update_backward_execution.is_fixed_tree_v1() {
        return Err("--gpu-exact-learner requires sequential learner arithmetic".into());
    }
    // E4 M1: the resident batched learner gives the CPU v2 step's bits, so
    // like the other backends it is an execution option outside the run
    // identity. Its records go to stderr (and MTG_GPU_BATCHED_RESIDENT_LOG).
    if let Some(ordinal) = resident_device {
        if !config.update_backward_execution.is_fixed_tree_v1()
            || gpu_learner.is_some()
            || arithmetic_device.is_some()
            || follow.is_some()
        {
            return Err("--gpu-batched-v2-resident requires update_backward_execution=arithmetic_v2 and exclusive learner selection".into());
        }
        config.validate_v1()?;
        // The resident log must lie outside the run's output tree.
        #[cfg(feature = "gpu-exact-v1")]
        mtg_kernel::gpu_exact_v1::install_batched_v2_resident(
            ordinal,
            Some(config.output_directory.as_path()),
        )?;
        #[cfg(not(feature = "gpu-exact-v1"))]
        return Err(format!(
            "--gpu-batched-v2-resident {ordinal} needs a build with gpu-exact-v1"
        ));
    }
    if let Some(spool) = follow {
        return follow_mode(config, &spool, follow_driver_lock);
    }
    // The kernel version and wait mode change timing only, like the backends.
    if gpu_kernels.is_some() || gpu_wait.is_some() {
        #[cfg(feature = "gpu-exact-v1")]
        mtg_kernel::gpu_exact_v1::configure_v1(
            gpu_kernels.as_deref().unwrap_or("v2"),
            gpu_wait.as_deref().unwrap_or("spin"),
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
    // Pooled collection changes where games are played, never their bytes:
    // an execution option outside the run identity, checked by the run like
    // a local collection.
    if let Some(program) = collect_external {
        mtg_kernel::native_expanded_training_run_v1::install_external_collector_v1(program)?;
    }
    let result = run_native_expanded_training_v1(&config, limit);
    #[cfg(feature = "gpu-exact-v1")]
    if gpu_inference.is_some() || gpu_learner.is_some() || arithmetic_device.is_some() {
        // Written for failed invocations too: which backend ran is provenance.
        match mtg_kernel::gpu_exact_v1::invocation_receipt_v1(
            &config.output_directory,
            result.as_ref().map_err(String::as_str),
        ) {
            Ok(receipt) => eprintln!("{receipt}"),
            // A run error stays the reported failure; an otherwise complete
            // run without its provenance receipt fails.
            Err(error) if result.is_err() => eprintln!("gpu-exact receipt not written: {error}"),
            Err(error) => return Err(format!("gpu-exact receipt not written: {error}")),
        }
    }
    let result = result?;
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|e| e.to_string())?
    );
    Ok(())
}

/// `--follow SPOOL` (`native_expanded_training_run_v1::follow_v1`): runs
/// `config`, then each continuation the driver publishes in the spool, each
/// with its result line on stdout as a fresh process prints it. A refused
/// config exits with `REFUSED_EXIT_CODE` before any of its work.
fn follow_mode(
    config: NativeExpandedTrainingRunV1,
    spool: &std::path::Path,
    driver_lock: bool,
) -> Result<(), String> {
    use mtg_kernel::native_expanded_training_run_v1::follow_v1::{
        follow_v1, FollowErrorV1, SpoolV1, REFUSED_EXIT_CODE,
    };
    let spool = if driver_lock {
        let spool = SpoolV1::open_managed_v1(spool)?;
        if spool.driver_lost_v1()? {
            return Ok(());
        }
        spool
    } else {
        SpoolV1::open_v1(spool)?
    };
    let ended = follow_v1(
        config,
        |_| spool.wait_v1(),
        |result| {
            println!(
                "{}",
                serde_json::to_string(result).map_err(|e| e.to_string())?
            );
            Ok(())
        },
        |index, config, result| spool.publish_done_v1(index, config, result),
    );
    match ended {
        Ok(_) => Ok(()),
        Err(FollowErrorV1::Run(error)) => Err(error),
        Err(FollowErrorV1::Refused(reason)) => {
            eprintln!("native expanded training: follow refused the next config: {reason}");
            std::process::exit(REFUSED_EXIT_CODE);
        }
    }
}

/// `--execute-collect-shard SHARD.json`: plays one shard command (a
/// `collect_parallel` command that names its schedule position) and prints
/// its receipt. `--merge-collection-shards COLLECT_COMMAND.json SHARD_DIR...`:
/// merges shard outputs, in schedule order, into the whole command's output
/// directory and prints the merged receipt.
fn pooled_collection_mode_v1() -> Result<(), String> {
    use mtg_kernel::expanded_deck_training_v1::pooled_collection_v1::{
        execute_shard_file_v1, merge_shards_file_v1,
    };
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let receipt = match args.first().and_then(|mode| mode.to_str()) {
        Some("--execute-collect-shard") if args.len() == 2 => execute_shard_file_v1(&args[1])?,
        Some("--merge-collection-shards") if args.len() >= 3 => {
            merge_shards_file_v1(&args[1], &args[2..])?
        }
        _ => {
            return Err(
                "usage: native_expanded_training_run_v1 --execute-collect-shard SHARD.json | \
                 --merge-collection-shards COLLECT_COMMAND.json SHARD_DIR..."
                    .into(),
            )
        }
    };
    println!(
        "{}",
        serde_json::to_string(&receipt).map_err(|error| error.to_string())?
    );
    Ok(())
}

/// `--fixed-tree-diagnostic UPDATE_COMMAND.json [--threads N] [--repeats N]
/// [--relative-floor X]`: measures the learner step of one completed
/// iteration's update (the `update-command.json` its attempt directory
/// holds, with the checkpoint and trajectories it pins still in place) under
/// the sequential order and under the fixed tree, and prints one JSON
/// document (`expanded_deck_training_v1::fixed_tree_diagnostic_v1`). It
/// reads the command's inputs and writes nothing.
fn install_arithmetic_device(ordinal: usize) -> Result<(), String> {
    #[cfg(feature = "gpu-exact-v1")]
    return mtg_kernel::gpu_exact_v1::install_arithmetic_v2(ordinal);
    #[cfg(not(feature = "gpu-exact-v1"))]
    Err(format!(
        "--gpu-arithmetic-v2 {ordinal} needs a build with gpu-exact-v1"
    ))
}

fn fixed_tree_diagnostic_mode_v1() -> Result<(), String> {
    use mtg_kernel::expanded_deck_training_v1::fixed_tree_diagnostic_v1::{
        diagnose_fixed_tree_v1, FixedTreeDiagnosticOptionsV1,
    };
    use mtg_kernel::expanded_deck_training_v1::ExpandedTrainingCommandV1;
    let usage = "usage: native_expanded_training_run_v1 --fixed-tree-diagnostic \
                 ABS_UPDATE_COMMAND.json [--threads N] [--repeats N] [--relative-floor X] [--gpu-arithmetic-v2 ORDINAL] [--gpu-batched-v2 ORDINAL] [--gpu-batched-v2-resident ORDINAL]";
    let mut args = std::env::args_os().skip(2);
    let path = PathBuf::from(args.next().ok_or(usage)?);
    let mut options = FixedTreeDiagnosticOptionsV1::default();
    let mut ordinal = None;
    let mut batched = None;
    #[cfg(feature = "gpu-exact-v1")]
    let mut resident: Option<usize> = None;
    let mut seen = [false; 6];
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .and_then(|value| value.into_string().ok())
            .ok_or_else(|| format!("missing option value; {usage}"))?;
        let (index, name) = match flag.to_str() {
            Some("--threads") => (0, "--threads"),
            Some("--repeats") => (1, "--repeats"),
            Some("--relative-floor") => (2, "--relative-floor"),
            Some("--gpu-arithmetic-v2") => (3, "--gpu-arithmetic-v2"),
            Some("--gpu-batched-v2") => (4, "--gpu-batched-v2"),
            Some("--gpu-batched-v2-resident") => (5, "--gpu-batched-v2-resident"),
            _ => return Err(format!("unknown option; {usage}")),
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(format!("{name} given twice; {usage}"));
        }
        match index {
            0 => {
                options.threads = Some(
                    value
                        .parse::<usize>()
                        .map_err(|error| format!("{name}: {error}"))?,
                );
            }
            1 => {
                options.repeats = value
                    .parse::<usize>()
                    .map_err(|error| format!("{name}: {error}"))?;
            }
            3 => {
                ordinal = Some(
                    value
                        .parse::<usize>()
                        .map_err(|error| format!("{name}: {error}"))?,
                );
            }
            4 => {
                batched = Some(
                    value
                        .parse::<usize>()
                        .map_err(|error| format!("{name}: {error}"))?,
                );
            }
            5 => {
                let parsed = value
                    .parse::<usize>()
                    .map_err(|error| format!("{name}: {error}"))?;
                // Only a gpu-exact-v1 build uses it (the archived pool). Every
                // build parses it and refuses it given twice.
                #[cfg(feature = "gpu-exact-v1")]
                {
                    resident = Some(parsed);
                }
                #[cfg(not(feature = "gpu-exact-v1"))]
                let _ = parsed;
            }
            _ => {
                options.relative_floor = value
                    .parse::<f64>()
                    .map_err(|error| format!("{name}: {error}"))?;
            }
        }
    }
    options.validate_v1()?;
    if !path.is_absolute() {
        return Err("absolute update command path required".into());
    }
    let file = std::fs::File::open(&path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || metadata.len() > MAX_VALIDATION_CONFIG_BYTES as u64 {
        return Err("update command exceeds 16 MiB or is not a regular file".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_VALIDATION_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() > MAX_VALIDATION_CONFIG_BYTES {
        return Err("update command exceeds 16 MiB".into());
    }
    if std::env::var_os("MTG_ARCHIVED_POOL_PLAN").is_some() {
        #[cfg(feature = "gpu-exact-v1")]
        {
            use mtg_kernel::expanded_deck_training_v1::fixed_tree_diagnostic_v1::diagnose_archive_pool_v1;
            let plan = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
            if ordinal.is_none() && batched.is_none() && resident.is_none() {
                return Err("archived pool needs an explicit GPU ordinal".into());
            }
            if batched.is_some() && resident.is_some() {
                return Err("--gpu-batched-v2 and --gpu-batched-v2-resident are exclusive".into());
            }
            if let Some(ordinal) = ordinal {
                install_arithmetic_device(ordinal)?;
            }
            if let Some(ordinal) = batched {
                mtg_kernel::gpu_exact_v1::install_batched_v2(ordinal)?;
            }
            if let Some(ordinal) = resident {
                // The archived chain's commits live under its chain directory.
                let chain_root =
                    std::env::var_os("MTG_ARCHIVED_CHAIN_DIR").map(std::path::PathBuf::from);
                mtg_kernel::gpu_exact_v1::install_batched_v2_resident(
                    ordinal,
                    chain_root.as_deref(),
                )?;
            }
            let result = diagnose_archive_pool_v1(plan, options)?;
            println!(
                "{}",
                serde_json::to_string(&result).map_err(|error| error.to_string())?
            );
            return Ok(());
        }
        #[cfg(not(feature = "gpu-exact-v1"))]
        return Err("archived pool needs the gpu-exact-v1 feature".into());
    }
    let command: ExpandedTrainingCommandV1 =
        serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if std::env::var_os("MTG_ARCHIVED_LEARNER_AFTER_SHA").is_some() {
        if ordinal.is_none() && batched.is_none() {
            return Err("archived learner timing needs an explicit GPU ordinal".into());
        }
        if let Some(ordinal) = ordinal {
            install_arithmetic_device(ordinal)?;
        }
        #[cfg(feature = "gpu-exact-v1")]
        if let Some(ordinal) = batched {
            mtg_kernel::gpu_exact_v1::install_batched_v2(ordinal)?;
        }
        let result = diagnose_fixed_tree_v1(command, options)?;
        println!(
            "{}",
            serde_json::to_string(&result).map_err(|error| error.to_string())?
        );
        return Ok(());
    }
    if batched.is_some() {
        return Err("--gpu-batched-v2 runs only in the archived learner and pool modes".into());
    }
    let reference = if let Some(device) = ordinal {
        let control = diagnose_fixed_tree_v1(command.clone(), options)?;
        install_arithmetic_device(device)?;
        Some(control)
    } else {
        None
    };
    let mut result = diagnose_fixed_tree_v1(command, options)?;
    result["arithmetic_v2_device_ordinal"] = serde_json::json!(ordinal);
    if let Some(control) = reference {
        // Exact equality includes all ragged logits, raw gradients (including
        // the unprojected scorer bias), Adam tensors, and the full state.
        let pins = |report: &serde_json::Value| {
            serde_json::json!({
                "logits_and_values": report["logits_and_values_sha256"][1],
                "raw_gradient": report["difference"]["gradient"]["buffer_sha256"][1],
                "announcement_raw_gradient": report["difference"]["announcement_raw_gradient"]["buffer_sha256"][1],
                "parameters": report["difference"]["parameters_after_step"]["buffer_sha256"][1],
                "first_moments": report["difference"]["first_moments_after_step"]["buffer_sha256"][1],
                "second_moments": report["difference"]["second_moments_after_step"]["buffer_sha256"][1],
                "state": report["fixed_tree"]["at_threads"]["after_state_sha256"],
                "loss_bits": report["difference"]["loss"]["fixed_tree"].as_f64().map(|v|(v as f32).to_bits()),
            })
        };
        let cpu = pins(&control);
        let gpu = pins(&result);
        result["cpu_gpu_v2"] = serde_json::json!({
            "same_bits": cpu == gpu, "cpu": cpu, "gpu": gpu,
            "cpu_invariance": control["invariance"],
        });
        #[cfg(feature = "gpu-exact-v1")]
        {
            result["cuda"] = serde_json::json!(mtg_kernel::gpu_exact_v1::arithmetic_v2_receipt());
        }
    }
    result["update_command_sha256"] = serde_json::json!(format!("{:x}", Sha256::digest(&bytes)));
    result["runtime"] = serde_json::json!({
        "engine_commit": env!("MTG_KERNEL_BUILD_GIT_HEAD"),
        "tracked_tree_sha256": env!("MTG_KERNEL_BUILD_TRACKED_TREE_SHA256"),
        "target_arch": std::env::consts::ARCH,
        "target_os": std::env::consts::OS,
        "available_parallelism": std::thread::available_parallelism()
            .map_or(0, |count| count.get()),
    });
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|error| error.to_string())?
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
    config.validate_v1()?;
    let episode_count = config
        .iterations
        .iter()
        .try_fold(0_usize, |total, iteration| {
            total
                .checked_add(iteration.episodes.len())
                .ok_or("episode count overflow")
        })?;
    let result = serde_json::json!({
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
    println!(
        "{}",
        serde_json::to_string(&result).map_err(|error| error.to_string())?
    );
    Ok(())
}
