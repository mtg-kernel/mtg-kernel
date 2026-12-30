//! Cube pod runner CLI (`mtg-kernel-cube-pod-record/v2` and
//! `mtg-kernel-cube-read-plan/v3`).
//!
//! Modes (`eternal-fixtures` build):
//! 1. Training / client pods:
//!    `cube_pod_runner_v1 --namespace NS --run RUN --pods N [--pod-start J]`
//!    `[--use training|shakedown|test|client] [--older 6,7]`
//!    `[--workers W] [--watchdog-seconds 600]`
//!    `[--cube PATH] [--gaps PATH] [--fence PATH]`
//!    `[--out PATH] [--report PATH] [--run-record PATH]`
//! 2. Prep set (`READ-PLAN-v1` section 4-5, drafts and builds without playing):
//!    `cube_pod_runner_v1 --prep-set DIR --execution E --declaration PATH`
//!    `--binary-pin SHA --card-index-pin SHA --cube-table-pin SHA`
//!    `[--panel-pin SHA] [--platform ID] [--host HOST]`
//!    `[--cube PATH] [--gaps PATH] [--fence PATH]`
//! 3. Supervised plan set (`READ-PLAN-v1` section 5-6, writes `exec-<E>/`):
//!    `cube_pod_runner_v1 --plan-set DIR --execution E --declaration PATH`
//!    `--binary-pin SHA --card-index-pin SHA --cube-table-pin SHA`
//!    `[--pool-pin SHA] [--constants-pin SHA] [--panel-pin SHA]`
//!    `[--platform ID] [--host HOST] [--workers W]`
//!    `[--cube PATH] [--gaps PATH] [--fence PATH]`
//! 4. Single-pod worker (spawned by the supervisor for `--plan-set`):
//!    `cube_pod_runner_v1 --worker-plan PLAN --out RECORD --timing TIMING`
//!    `--journal JOURNAL --execution E [--host HOST] [--workers W]`
//!    `[--cube PATH] [--gaps PATH] [--fence PATH]`
//!
//! For D0.4 reads, supply `--ordered-pool PATH --ordered-pool-pin SHA`
//! and `--cube-table PATH` with the table and index pins. The separate
//! `--pool-pin` binds the dealer input document. Repeat `--checkpoint
//! STATE_SHA=PATH` for each learned policy named by a prep or plan.
mtg_kernel::fast_global_allocator!();

use mtg_kernel::cube_draft_build_v1::card_index::{CardIndexV1, CubeTableSourceV1};
use mtg_kernel::cube_draft_v1::{basic_land_ids, CubePool};
use mtg_kernel::cube_owner_view_v1::cube_pool_from_ordered_ids;
use mtg_kernel::cube_pod_runner_v1::{
    run_training_pod, run_uniform_training_batch, training_roles_with_older,
    uniform_training_chairs, validate_training_pod_config, BatchReport, PilotInfo, PodCaps,
    PodPins, PodRecordVersion, PodUse, TrainingPodConfig, UniformBatchConfig,
    DEFAULT_WATCHDOG_SECONDS,
};
use mtg_kernel::cube_read_plan_v1::{
    execute_read_plan_v1, parse_and_validate_read_plan_json,
    run_prep_set_execution_with_ended_claim, sha256_hex, supervise_plan_set_execution_with_options,
    to_canonical_compact_json, to_canonical_pretty_json, write_read_pilot_path_sidecar,
    CheckpointSeatFactory, CommandPodWorkerLauncher, PodProgressJournal, ReadPlanRunOptions,
    ReadPlanSetOptions, RuntimePins, RuntimeVerification, ShakedownManifestPin,
};
#[path = "cube_pod_runner/worker.rs"]
mod worker;
use mtg_kernel::cube_seat_v1::HandRule;
use mtg_kernel::cube_training_driver_v1::read_regular_file_v1;
use mtg_kernel::cube_worker_liveness_v1::LIVENESS;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use worker::SupervisedUniformPilot;

type Fallible<T> = Result<T, String>;

const VALUE_FLAGS: &[&str] = &[
    "--checkpoint",
    "--ordered-pool",
    "--ordered-pool-pin",
    "--cube-table",
    "--namespace",
    "--run",
    "--pods",
    "--pod-start",
    "--use",
    "--older",
    "--workers",
    "--watchdog-seconds",
    "--cube",
    "--gaps",
    "--fence",
    "--out",
    "--report",
    "--run-record",
    "--prep-set",
    "--ended-prep-claim",
    "--plan-set",
    "--worker-plan",
    "--timing",
    "--journal",
    "--execution",
    "--declaration",
    "--binary-pin",
    "--card-index-pin",
    "--cube-table-pin",
    "--pool-pin",
    "--constants-pin",
    "--panel-pin",
    "--shakedown-manifest",
    "--shakedown-manifest-pin",
    "--shakedown-records-repo",
    "--platform",
    "--host",
    "--record-version",
    "--pilot-sample-denom",
];

struct Args {
    values: BTreeMap<String, String>,
    checkpoints: Vec<String>,
}

impl Args {
    fn parse(raw: Vec<String>) -> Fallible<Self> {
        let mut checkpoints = Vec::new();
        let mut values = BTreeMap::new();
        let mut items = raw.into_iter();
        while let Some(name) = items.next() {
            if !VALUE_FLAGS.contains(&name.as_str()) {
                return Err(format!("unknown argument {name:?}"));
            }
            let value = items
                .next()
                .ok_or_else(|| format!("{name} requires a value"))?;
            if name == "--checkpoint" {
                checkpoints.push(value);
                continue;
            }
            if values.insert(name.clone(), value).is_some() {
                return Err(format!("{name} specified twice"));
            }
        }
        Ok(Args {
            values,
            checkpoints,
        })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn required(&self, name: &str) -> Fallible<&str> {
        self.get(name).ok_or_else(|| format!("{name} is required"))
    }

    fn number(&self, name: &str) -> Fallible<Option<u64>> {
        self.get(name)
            .map(|text| {
                text.parse::<u64>()
                    .map_err(|error| format!("{name} {text:?}: {error}"))
            })
            .transpose()
    }
}

fn parse_use(text: &str) -> Fallible<PodUse> {
    match text {
        "training" => Ok(PodUse::Training),
        "shakedown" => Ok(PodUse::Shakedown),
        "dose" => Ok(PodUse::Dose),
        "read_a" => Ok(PodUse::ReadA),
        "read_b" => Ok(PodUse::ReadB),
        "paired_build" => Ok(PodUse::PairedBuild),
        "sizing" => Ok(PodUse::Sizing),
        "test" => Ok(PodUse::Test),
        "client" => Ok(PodUse::Client),
        other => Err(format!("unknown --use {other:?}")),
    }
}

fn parse_older(text: &str) -> Fallible<[usize; 2]> {
    let parts: Vec<&str> = text.split(',').collect();
    if parts.len() != 2 {
        return Err(format!(
            "--older {text:?}: expected two comma-separated chair indices"
        ));
    }
    let a = parts[0]
        .parse::<usize>()
        .map_err(|error| format!("--older {text:?}: {error}"))?;
    let b = parts[1]
        .parse::<usize>()
        .map_err(|error| format!("--older {text:?}: {error}"))?;
    Ok([a, b])
}

/// PR4 round B4: every input through the library's one read path (a regular
/// file by its own metadata before any open).
fn read_bytes(path: impl AsRef<Path>) -> Fallible<Vec<u8>> {
    let path = path.as_ref();
    read_regular_file_v1(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn utf8(path: &str, bytes: &[u8]) -> Fallible<String> {
    String::from_utf8(bytes.to_vec()).map_err(|error| format!("{path}: {error}"))
}

struct LoadedPool {
    seats: CheckpointSeatFactory,
    pool: CubePool,
    cube_path: String,
    gaps_path: String,
    fence_path: Option<String>,
    cube_sha256: String,
    fence_sha256: Option<String>,
}

fn load_pool(args: &Args) -> Fallible<LoadedPool> {
    let cube_path = args
        .get("--cube")
        .unwrap_or("data/cube_v1/mtgo_vintage_cube_20261007.json")
        .to_owned();
    let gaps_path = args
        .get("--gaps")
        .unwrap_or("data/cube_v1/mtgo_vintage_cube_20261007_gaps.json")
        .to_owned();
    let fence_path = args.get("--fence").map(str::to_owned);
    let cube_bytes = read_bytes(&cube_path)?;
    let ordered = args.get("--ordered-pool").is_some()
        || args.get("--ordered-pool-pin").is_some()
        || args.get("--cube-table").is_some()
        || !args.checkpoints.is_empty();
    // D0.4 derives eligibility from the provisional index and fence. The legacy
    // census gap record applies only to the historical cube-list-order path.
    let gaps_bytes = if ordered {
        b"{}".to_vec()
    } else {
        read_bytes(&gaps_path)?
    };
    let fence_bytes = fence_path.as_deref().map(read_bytes).transpose()?;
    let fence_text = match (fence_path.as_deref(), &fence_bytes) {
        (Some(path), Some(bytes)) => Some(utf8(path, bytes)?),
        _ => None,
    };
    let list = utf8(&cube_path, &cube_bytes)?;
    let mut pool = CubePool::from_json_texts(
        &list,
        &utf8(&gaps_path, &gaps_bytes)?,
        fence_text.as_deref(),
    )
    .map_err(|error| error.to_string())?;
    let mut seats = CheckpointSeatFactory::default();
    if ordered {
        if ["--worker-plan", "--prep-set", "--plan-set"]
            .iter()
            .all(|flag| args.get(flag).is_none())
        {
            return Err("ordered pool and checkpoint inputs require read mode".into());
        }
        args.required("--fence")?;
        let source = CubeTableSourceV1::read_v1(
            Path::new(args.required("--cube-table")?),
            args.required("--cube-table-pin")?,
        )
        .map_err(|e| e.to_string())?;
        let (index, _) = CardIndexV1::provisional_v1(&list, &source).map_err(|e| e.to_string())?;
        if index.pin_sha256() != args.required("--card-index-pin")? {
            return Err("derived card index sha256 mismatch".into());
        }
        let table = source.bind_v1(&index).map_err(|e| e.to_string())?;
        let bytes = read_bytes(args.required("--ordered-pool")?)?;
        let pin = args.required("--ordered-pool-pin")?;
        if sha256_hex(&bytes) != pin {
            return Err("ordered pool file sha256 mismatch".into());
        }
        let ids: Vec<u16> = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let (ordered_pool, canonical_pin) =
            cube_pool_from_ordered_ids(&ids).map_err(|e| e.to_string())?;
        let basics = basic_land_ids().map_err(|e| e.to_string())?;
        let mut expected: Vec<_> = pool
            .ids()
            .iter()
            .copied()
            .filter(|id| index.contains(*id) && !basics.contains(id))
            .collect();
        expected.sort_unstable();
        if ids != expected || pin != canonical_pin {
            return Err("ordered pool differs from the canonical D0.4 derivation".into());
        }
        pool = ordered_pool;
        let threads = args.number("--workers")?.unwrap_or(1).max(1) as usize;
        for spec in &args.checkpoints {
            let (pin, path) = spec
                .split_once('=')
                .ok_or("--checkpoint requires STATE_SHA=PATH")?;
            seats.load(Path::new(path), pin, &table, threads)?;
        }
    }
    Ok(LoadedPool {
        seats,
        pool,
        cube_path,
        gaps_path,
        fence_path,
        cube_sha256: sha256_hex(&cube_bytes),
        fence_sha256: fence_bytes.as_deref().map(sha256_hex),
    })
}

fn check_d8_pool(namespace: &str, args: &Args) -> Fallible<()> {
    const D0_POOL: &str = "6caee9eafeaaa61f9178ac97c300ebffc60f43385ae3f832949c600e9fa739bc";
    if matches!(namespace, "dose-d8" | "read-d8-aa")
        && args.get("--ordered-pool-pin") != Some(D0_POOL)
    {
        return Err("D8 reads require the signed D0.4 ordered pool".into());
    }
    Ok(())
}

fn load_verification(args: &Args, loaded: &LoadedPool) -> Fallible<RuntimeVerification> {
    let dir = args
        .get("--prep-set")
        .or_else(|| args.get("--plan-set"))
        .ok_or("missing read set")?;
    let manifest = read_bytes(Path::new(dir).join("manifest.json"))?;
    #[derive(serde::Deserialize)]
    struct Namespace {
        namespace: String,
    }
    let manifest: Namespace = serde_json::from_slice(&manifest).map_err(|e| e.to_string())?;
    check_d8_pool(&manifest.namespace, args)?;
    let binary = match args.get("--binary-pin") {
        Some(pin) => pin.to_owned(),
        None => {
            let exe = std::env::current_exe().map_err(|error| format!("current_exe: {error}"))?;
            let bytes =
                std::fs::read(&exe).map_err(|error| format!("{}: {error}", exe.display()))?;
            sha256_hex(&bytes)
        }
    };
    let fence_record = loaded
        .fence_sha256
        .clone()
        .ok_or_else(|| "--fence is required for read-plan/prep pin verification".to_owned())?;
    let card_index = args.required("--card-index-pin")?.to_owned();
    let cube_table = args.required("--cube-table-pin")?.to_owned();
    let declaration_path = args.required("--declaration")?;
    let declaration_bytes = read_bytes(declaration_path)?;
    let platform = args.get("--platform").unwrap_or("local").to_owned();
    let host = args.get("--host").unwrap_or("local").to_owned();
    let shakedown_manifest = match (
        args.get("--shakedown-manifest"),
        args.get("--shakedown-manifest-pin"),
        args.get("--shakedown-records-repo"),
    ) {
        (None, None, None) => None,
        (Some(path), Some(sha256), Some(repo)) => Some(ShakedownManifestPin {
            path: PathBuf::from(path),
            sha256: sha256.to_owned(),
            records_repo: PathBuf::from(repo),
        }),
        _ => {
            return Err(
                "the shakedown manifest, its pin, and records repo must be supplied together"
                    .to_owned(),
            )
        }
    };
    Ok(RuntimeVerification {
        pins: RuntimePins {
            binary,
            cube_list: loaded.cube_sha256.clone(),
            fence_record,
            card_index,
            cube_table,
            pool_sha256: args.get("--pool-pin").map(str::to_owned),
            constants_sha256: args.get("--constants-pin").map(str::to_owned),
        },
        platform,
        host,
        declaration_bytes,
        pinned_panel_sha256: args.get("--panel-pin").map(str::to_owned),
        shakedown_manifest,
        // The pod runner is the D8/uniform reader; it never runs M5 reads.
        m5_binding: None,
    })
}

fn run_worker_plan(args: &Args, loaded: &LoadedPool) -> Fallible<()> {
    let plan_path = args.required("--worker-plan")?;
    let out_path = PathBuf::from(args.required("--out")?);
    let timing_path = PathBuf::from(args.required("--timing")?);
    let journal_path = PathBuf::from(args.required("--journal")?);
    let execution = args
        .number("--execution")?
        .ok_or("--execution is required")?;
    let workers = args.number("--workers")?.unwrap_or(1).max(1) as usize;
    let host = args.get("--host").unwrap_or("local");

    let plan_text = utf8(plan_path, &read_bytes(plan_path)?)?;
    let plan = parse_and_validate_read_plan_json(&plan_text).map_err(|e| e.to_string())?;
    check_d8_pool(&plan.namespace, args)?;
    if args.get("--ordered-pool").is_some()
        && (plan.pins.cube_list.as_ref() != Some(&loaded.cube_sha256)
            || plan.pins.fence_record != loaded.fence_sha256
            || plan.pins.card_index.as_deref() != args.get("--card-index-pin")
            || plan.pins.cube_table.as_deref() != args.get("--cube-table-pin"))
    {
        return Err("worker plan input pins differ from the verified ordered pool inputs".into());
    }
    plan.preflight_seats(&loaded.seats)
        .map_err(|e| e.to_string())?;
    let record_version = match args.get("--record-version").unwrap_or("v2") {
        "v2" => PodRecordVersion::V2,
        "v3" => PodRecordVersion::V3,
        other => return Err(format!("unknown --record-version {other:?}")),
    };
    let pilot_sample_denom = args.number("--pilot-sample-denom")?.unwrap_or(0);
    let journal = PodProgressJournal::create(journal_path).map_err(|e| e.to_string())?;
    let run_opts = ReadPlanRunOptions {
        execution,
        workers,
        host,
        watchdog_override: None,
        journal: Some(&journal),
        record_version,
        pilot_sample_denom,
    };
    let output = execute_read_plan_v1(
        &loaded.pool,
        &plan,
        &loaded.seats,
        &SupervisedUniformPilot::new(
            Duration::from_secs(plan.caps.watchdog_seconds),
            false,
            HandRule::Legacy,
        ),
        &run_opts,
    )
    .map_err(|e| e.to_string())?;

    // #1161 v3 rules: the reduced ends' full text goes to the optional,
    // unhashed diagnostics sidecar first; a failure keeps the pod's outcome.
    if let Some(exec_dir) = out_path.parent().and_then(Path::parent) {
        let _ = mtg_kernel::cube_read_plan_v1::write_read_diagnostics(
            exec_dir,
            plan.pod_index,
            &output.diagnostics,
        );
    }
    let record_text = to_canonical_pretty_json(&output.record).map_err(|e| e.to_string())?;
    let mut rec_file =
        File::create_new(&out_path).map_err(|e| format!("{}: {e}", out_path.display()))?;
    rec_file
        .write_all(record_text.as_bytes())
        .map_err(|e| format!("{}: {e}", out_path.display()))?;
    rec_file
        .sync_all()
        .map_err(|e| format!("{}: {e}", out_path.display()))?;

    let mut timing_file =
        File::create_new(&timing_path).map_err(|e| format!("{}: {e}", timing_path.display()))?;
    for entry in &output.timings {
        let line = to_canonical_compact_json(entry).map_err(|e| e.to_string())?;
        writeln!(timing_file, "{line}").map_err(|e| format!("{}: {e}", timing_path.display()))?;
    }
    timing_file
        .sync_all()
        .map_err(|e| format!("{}: {e}", timing_path.display()))?;
    if pilot_sample_denom > 0 {
        let sample = output.pilot_sample.as_ref().ok_or_else(|| {
            format!(
                "worker pod {} missing required pilot_path sample for denom {pilot_sample_denom}",
                plan.pod_index
            )
        })?;
        let sidecar_path = out_path
            .parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."))
            .join("pilot_path")
            .join(format!("pod-{:06}.json", plan.pod_index));
        write_read_pilot_path_sidecar(&sidecar_path, &plan, pilot_sample_denom, sample)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn write_training_run_record(
    pod_use: PodUse,
    namespace: &str,
    run: &str,
    workers: usize,
    caps: PodCaps,
    run_record_path: &Path,
) -> Fallible<()> {
    validate_training_pod_config(pod_use, namespace, run, caps)
        .map_err(|error| error.to_string())?;
    if matches!(pod_use, PodUse::Training | PodUse::Shakedown) {
        #[derive(serde::Serialize)]
        struct RunRecord<'a> {
            schema: &'static str,
            liveness: &'static str,
            namespace: &'a str,
            run: &'a str,
            workers: usize,
            caps: PodCaps,
        }
        let record = RunRecord {
            schema: "mtg-kernel-cube-pod-run/v1",
            liveness: LIVENESS,
            namespace,
            run,
            workers,
            caps,
        };
        let text = to_canonical_pretty_json(&record).map_err(|error| error.to_string())?;
        let mut file = File::create_new(run_record_path)
            .map_err(|error| format!("{}: {error}", run_record_path.display()))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| format!("{}: {error}", run_record_path.display()))?;
    }
    Ok(())
}

fn run_cli(args: &Args) -> Fallible<()> {
    let loaded = load_pool(args)?;

    if args.get("--worker-plan").is_some() {
        return run_worker_plan(args, &loaded);
    }

    if let Some(prep_dir) = args.get("--prep-set") {
        let execution = args
            .number("--execution")?
            .ok_or("--execution is required with --prep-set")?;
        let verification = load_verification(args, &loaded)?;
        let receipt = run_prep_set_execution_with_ended_claim(
            &loaded.pool,
            Path::new(prep_dir),
            execution,
            &loaded.seats,
            &verification,
            None,
            args.get("--ended-prep-claim"),
        )
        .map_err(|error| error.to_string())?;
        let text = to_canonical_pretty_json(&receipt).map_err(|e| e.to_string())?;
        print!("{text}");
        return Ok(());
    }

    if let Some(plan_dir) = args.get("--plan-set") {
        let execution = args
            .number("--execution")?
            .ok_or("--execution is required with --plan-set")?;
        let workers = args.number("--workers")?.unwrap_or(1).max(1) as usize;
        let verification = load_verification(args, &loaded)?;
        let exe = std::env::current_exe().map_err(|error| format!("current_exe: {error}"))?;
        let cube_path = loaded.cube_path.clone();
        let gaps_path = loaded.gaps_path.clone();
        let fence_path = loaded.fence_path.clone();
        let host = verification.host.clone();
        let launcher = CommandPodWorkerLauncher::new(
            move |plan_path: &Path,
                  record_path: &Path,
                  timing_path: &Path,
                  journal_path: &Path,
                  exec_num: u64| {
                let mut cmd = Command::new(&exe);
                cmd.arg("--worker-plan")
                    .arg(plan_path)
                    .arg("--out")
                    .arg(record_path)
                    .arg("--timing")
                    .arg(timing_path)
                    .arg("--journal")
                    .arg(journal_path)
                    .arg("--execution")
                    .arg(exec_num.to_string())
                    .arg("--workers")
                    .arg(workers.to_string())
                    .arg("--host")
                    .arg(&host)
                    .arg("--cube")
                    .arg(&cube_path)
                    .arg("--gaps")
                    .arg(&gaps_path);
                if let Some(ref fp) = fence_path {
                    cmd.arg("--fence").arg(fp);
                }
                for flag in [
                    "--cube-table",
                    "--cube-table-pin",
                    "--card-index-pin",
                    "--ordered-pool",
                    "--ordered-pool-pin",
                    "--record-version",
                    "--pilot-sample-denom",
                ] {
                    if let Some(value) = args.get(flag) {
                        cmd.arg(flag).arg(value);
                    }
                }
                for spec in &args.checkpoints {
                    cmd.arg("--checkpoint").arg(spec);
                }
                cmd
            },
        );
        let record_version = match args.get("--record-version").unwrap_or("v2") {
            "v2" => PodRecordVersion::V2,
            "v3" => PodRecordVersion::V3,
            other => return Err(format!("unknown --record-version {other:?}")),
        };
        let pilot_sample_denom = args.number("--pilot-sample-denom")?.unwrap_or(0);
        let receipt = supervise_plan_set_execution_with_options(
            &loaded.pool,
            Path::new(plan_dir),
            execution,
            &loaded.seats,
            &verification,
            &launcher,
            ReadPlanSetOptions {
                record_version,
                pilot_sample_denom,
            },
        )
        .map_err(|error| error.to_string())?;
        let text = to_canonical_pretty_json(&receipt).map_err(|e| e.to_string())?;
        print!("{text}");
        return Ok(());
    }

    // Default mode: training or client pod batch.
    let namespace = args.required("--namespace")?.to_owned();
    let run = args.required("--run")?.to_owned();
    let pods = args.number("--pods")?.ok_or("--pods is required")?;
    if pods == 0 {
        return Err("--pods must be at least 1".to_owned());
    }
    let pod_start = args.number("--pod-start")?.unwrap_or(0);
    let pod_use = parse_use(args.get("--use").unwrap_or("training"))?;
    let older = parse_older(args.get("--older").unwrap_or("6,7"))?;
    let roles = training_roles_with_older(older).map_err(|error| error.to_string())?;
    let workers = args.number("--workers")?.unwrap_or(1).max(1) as usize;
    let watchdog_seconds = args
        .number("--watchdog-seconds")?
        .unwrap_or(DEFAULT_WATCHDOG_SECONDS);

    let out_path = args.get("--out").map(PathBuf::from);
    if let Some(path) = out_path.as_ref().filter(|path| path.exists()) {
        return Err(format!(
            "{} already exists; outputs are created fresh",
            path.display()
        ));
    }
    let run_record_path = args.get("--run-record").map_or_else(
        || {
            out_path
                .as_deref()
                .unwrap_or_else(|| Path::new("pods.jsonl"))
                .with_file_name("run.json")
        },
        PathBuf::from,
    );
    let report_path = args.get("--report").map(PathBuf::from);
    if let Some(path) = report_path.as_ref().filter(|path| path.exists()) {
        return Err(format!(
            "{} already exists; outputs are created fresh",
            path.display()
        ));
    }

    let pins = PodPins {
        binary: None,
        cube_list: Some(loaded.cube_sha256),
        fence_record: loaded.fence_sha256,
        card_index: None,
        cube_table: None,
    };

    let mut caps = PodCaps::training_a2();
    caps.watchdog_seconds = watchdog_seconds;

    let pod_end = pod_start
        .checked_add(pods)
        .ok_or("--pod-start + --pods overflows u64")?;

    write_training_run_record(pod_use, &namespace, &run, workers, caps, &run_record_path)?;
    let pilot = SupervisedUniformPilot::new(
        Duration::from_secs(watchdog_seconds),
        false,
        HandRule::Legacy,
    );
    let records = if pod_use == PodUse::Client {
        let mut out = Vec::with_capacity(pods as usize);
        for pod_index in pod_start..pod_end {
            let pod_cfg = TrainingPodConfig {
                pod_use,
                namespace: namespace.clone(),
                run: run.clone(),
                pod_index,
                pins: pins.clone(),
                pilot_info: PilotInfo::uniform(),
                caps,
                workers,
            };
            let mut chairs = uniform_training_chairs(roles);
            let rec = run_training_pod(&loaded.pool, &pod_cfg, &mut chairs, &pilot)
                .map_err(|error| error.to_string())?;
            out.push(rec);
        }
        out
    } else {
        let batch_config = UniformBatchConfig {
            pod_use,
            namespace,
            run,
            pod_indices: (pod_start..pod_end).collect(),
            roles,
            pins,
            pilot_info: PilotInfo::uniform(),
            caps,
            workers,
        };
        run_uniform_training_batch(&loaded.pool, &batch_config, &pilot)
            .map_err(|error| error.to_string())?
    };

    let report = BatchReport::from_records(&records);

    match out_path {
        Some(path) => {
            let file =
                File::create_new(&path).map_err(|error| format!("{}: {error}", path.display()))?;
            let mut writer = BufWriter::new(file);
            for record in &records {
                writeln!(writer, "{}", record.to_json_line())
                    .map_err(|error| format!("{}: {error}", path.display()))?;
            }
            writer
                .flush()
                .map_err(|error| format!("{}: {error}", path.display()))?;
        }
        None => {
            let stdout = io::stdout();
            let mut writer = BufWriter::new(stdout.lock());
            for record in &records {
                writeln!(writer, "{}", record.to_json_line())
                    .map_err(|error| format!("stdout: {error}"))?;
            }
            writer.flush().map_err(|error| format!("stdout: {error}"))?;
        }
    }

    let report_json = serde_json::to_string_pretty(&report).expect("a batch report is plain data");
    if let Some(path) = report_path {
        let mut file =
            File::create_new(&path).map_err(|error| format!("{}: {error}", path.display()))?;
        writeln!(file, "{report_json}").map_err(|error| format!("{}: {error}", path.display()))?;
        file.flush()
            .map_err(|error| format!("{}: {error}", path.display()))?;
    } else {
        eprintln!("{report_json}");
    }

    Ok(())
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let result = match args.as_slice() {
        [flag, path, interval] if worker::uniform_worker(flag).is_some() => interval
            .parse::<u64>()
            .map_err(|error| format!("invalid heartbeat interval: {error}"))
            .and_then(|ms| {
                worker::run_worker(PathBuf::from(path), Duration::from_millis(ms), flag)
            }),
        _ => Args::parse(args).and_then(|args| run_cli(&args)),
    };
    if let Err(error) = result {
        eprintln!("cube_pod_runner_v1: {error}");
        std::process::exit(2);
    }
}

#[cfg(test)]
#[path = "cube_pod_runner/preflight_tests.rs"]
mod preflight_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_pool_consumes_pinned_ascending_ids() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data");
        let cube = root.join("cube_v1/mtgo_vintage_cube_20261007.json");
        let table = root.join("card_semantics_v1/cube_table_v1.json");
        let table_pin = sha256_hex(&std::fs::read(&table).unwrap());
        let list = std::fs::read_to_string(&cube).unwrap();
        let source = CubeTableSourceV1::read_v1(&table, &table_pin).unwrap();
        let (index, _) = CardIndexV1::provisional_v1(&list, &source).unwrap();
        let eligible = CubePool::from_json_texts(&list, "{}", None).unwrap();
        let basics = basic_land_ids().unwrap();
        let mut ids: Vec<_> = eligible
            .ids()
            .iter()
            .copied()
            .filter(|id| index.contains(*id) && !basics.contains(id))
            .collect();
        assert!(!ids.is_sorted());
        ids.sort_unstable();
        let temp = super::preflight_tests::TempDir::new("ordered-pool");
        let dir = &temp.0;
        let pool = dir.join("pool.json");
        let fence = dir.join("fence.json");
        std::fs::write(&fence, "[]").unwrap();
        let bytes = format!("{}\n", serde_json::to_string(&ids).unwrap());
        std::fs::write(&pool, &bytes).unwrap();
        let mut args = Args::parse(vec![
            "--prep-set".into(),
            ".".into(),
            "--cube".into(),
            cube.display().to_string(),
            "--cube-table".into(),
            table.display().to_string(),
            "--cube-table-pin".into(),
            table_pin,
            "--card-index-pin".into(),
            index.pin_sha256(),
            "--fence".into(),
            fence.display().to_string(),
            "--ordered-pool".into(),
            pool.display().to_string(),
            "--ordered-pool-pin".into(),
            sha256_hex(bytes.as_bytes()),
        ])
        .unwrap();
        assert_eq!(load_pool(&args).unwrap().pool.ids(), ids);
        ids.swap(0, 1);
        let swapped = format!("{}\n", serde_json::to_string(&ids).unwrap());
        std::fs::write(&pool, &swapped).unwrap();
        assert!(load_pool(&args)
            .err()
            .unwrap()
            .contains("file sha256 mismatch"));
        args.values
            .insert("--ordered-pool-pin".into(), sha256_hex(swapped.as_bytes()));
        assert!(load_pool(&args).err().unwrap().contains("ascending"));
    }

    #[test]
    fn training_cli_validates_before_publishing_liveness_record() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("d5-cli-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let record_path = dir.join("run.json");
        let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/cube_v1");

        for (namespace, run, seconds, problem) in [
            ("bad_namespace", "valid", "600", "namespace"),
            ("test", "bad_run", "600", "run"),
            ("test", "valid", "0", "watchdog_seconds"),
        ] {
            let args = Args::parse(vec![
                "--use".to_owned(),
                "training".to_owned(),
                "--namespace".to_owned(),
                namespace.to_owned(),
                "--run".to_owned(),
                run.to_owned(),
                "--pods".to_owned(),
                "1".to_owned(),
                "--watchdog-seconds".to_owned(),
                seconds.to_owned(),
                "--run-record".to_owned(),
                record_path.to_string_lossy().into_owned(),
                "--cube".to_owned(),
                data.join("mtgo_vintage_cube_20261007.json")
                    .to_string_lossy()
                    .into_owned(),
                "--gaps".to_owned(),
                data.join("mtgo_vintage_cube_20261007_gaps.json")
                    .to_string_lossy()
                    .into_owned(),
            ])
            .unwrap();
            assert!(run_cli(&args).unwrap_err().contains(problem));
            assert!(
                !record_path.exists(),
                "invalid CLI settings published run.json"
            );
        }

        write_training_run_record(
            PodUse::Training,
            "test",
            "valid",
            2,
            PodCaps::training_a2(),
            &record_path,
        )
        .unwrap();
        let bytes = std::fs::read(&record_path).unwrap();
        let record: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(record["schema"], "mtg-kernel-cube-pod-run/v1");
        assert_eq!(record["liveness"], LIVENESS);
        assert_eq!(record["caps"]["max_stack_objects"], 128);
        assert_eq!(record["workers"], 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
