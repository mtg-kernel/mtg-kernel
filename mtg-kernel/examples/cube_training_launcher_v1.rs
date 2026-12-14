//! D8 learned training. Invoke once per segment and stage:
//! `cube_training_launcher_v1 prepare|run ROOT b<n>|k<n> INPUTS.json --threads N`.
//! For a host-loss resume, append `--resume-entry SEQ --records-repository PATH`.
//! Paths in INPUTS are relative to the working directory. Each of cube_table,
//! cube_list, ordered_pool, card_database (cube_card_ids/v1 export), fence,
//! read_plan and manifest is {"path":"...","sha256":"..."}.
//! Also supply binary_sha256, card_index_sha256, initial_state_sha256 and
//! manifest_prefix_sha256, host and build_profile (the declared provenance labels).
//! Optional baseline contains pin (CensusBaselinePin)
//! and summary, manifest and authorization paths for full mode.
//! Preparing k1 can also supply builder_baseline for b1's earlier full-mode evidence.
//! Append `--typed-uniform-pilot` to `run` to use the prototype in-process game transport.
//! Append `--fill-pod-tails` to let games from a second pod use vacant game-worker slots.
//!
//! Prepare pins the manifest up to the new training_run heading. Use its exit
//! receipt to append that entry with run_id, tripwire (the run.json object)
//! and files containing the run.json path and sha256. For run, update only
//! manifest.sha256 to cover the appended bytes. Keep the original prefix pin.
//! After b1 completes, prepare k1 under the same ROOT with its new prefix.
//!
//! M5 (D11) uses its own stages and inputs:
//! `cube_training_launcher_v1 m5-prepare|m5-run ROOT b<n>|k1|k1r<n>|k2|k2r<n> INPUTS.json --threads N`
//! (K2 plays the gate and pauses at entry, exit status 75, until Gate 5's signed gate entry),
//! and `m4-smoke ROOT smoke INPUTS.json --threads N` for D15's isolated uniform smoke.
//! See `cube_training_launcher/m5.rs` for the M5 inputs and manifest entries.
//!
//! PR4: `m5-calibrate ROOT v<n> M5-INPUTS.json --threads N` runs D12's ring
//! (`cube_training_launcher/calibrate.rs`), and `m5-prep|m5-read ROOT SET
//! M5-INPUTS.json --execution E --threads N` run a `dose-m5` read set `SET`
//! (`dose-m5/v<n>/<set>` under ROOT) with P1 in supervised D9 workers
//! (`cube_training_launcher/reads.rs`).

mtg_kernel::fast_global_allocator!();

use mtg_kernel::card_def::KERNEL_CARDDB_HASH;
use mtg_kernel::cube_draft_build_v1::card_index::{CardIndexV1, CubeTableSourceV1};
use mtg_kernel::cube_draft_build_v1::model::ModelCardRowsV1;
use mtg_kernel::cube_draft_v1::{basic_land_ids, CubePool};
use mtg_kernel::cube_owner_view_v1::cube_pool_from_ordered_ids;
use mtg_kernel::cube_pilot_adapter_v1::D9PilotConfig;
use mtg_kernel::cube_pod_runner_v1::{seed, PodPins, PodRecordVersion, SeedPart};
use mtg_kernel::cube_read_plan_v1::{sha256_hex, shakedown_entry_values};
use mtg_kernel::cube_seat_v1::GamePilot;
use mtg_kernel::cube_training_driver_v1::{
    load_checkpoint_read_only_bytes_v1, CensusBaselineFiles, CensusBaselinePin, HostLossPolicy,
    OpenIntent, PilotPin, PilotProvider, ResumeAuthorization, RunConfig, RunOutcome, Segment,
    TrainingDriver, TrainingDriverError, TripwireMode, UniformOnlyPilotProvider,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Duration,
};

#[path = "cube_training_launcher/d9.rs"]
mod d9;
#[path = "cube_training_launcher/m5.rs"]
mod m5;
#[path = "cube_pod_runner/worker.rs"]
mod worker;
type Fallible<T> = Result<T, String>;
#[cfg(all(test, target_arch = "x86_64"))]
#[path = "cube_training_launcher/tests.rs"]
mod tests;
type ResultBox<T> = Result<T, Box<dyn std::error::Error>>;

struct Supervised {
    typed_uniform_pilot: bool,
}
impl PilotProvider for Supervised {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        Arc::new(worker::SupervisedUniformPilot::new(
            Duration::from_secs(mtg_kernel::cube_pod_runner_v1::DEFAULT_WATCHDOG_SECONDS),
            self.typed_uniform_pilot,
        ))
    }
    /// A checkpoint pilot plays only through its certified export binding
    /// (`m5.rs`, D9 workers); this provider holds none.
    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        UniformOnlyPilotProvider.load_checkpoint(pin, config)
    }
}

/// PR4 round B2 (Neon finding 5, advisory 1): a launcher input (an inputs
/// file, a pinned input, a signed note or sidecar, a store or set file) is
/// opened only once its own metadata (lstat: a link is not followed) shows a
/// regular file. A link, a folder or a FIFO is refused before any open, alike
/// on every platform (a FIFO would block the open). An absent path keeps its
/// own NotFound error. PR4 round B4: the library's one read path,
/// `read_regular_file_v1`, which applies that check.
pub(crate) fn read_regular(path: &Path) -> io::Result<Vec<u8>> {
    mtg_kernel::cube_training_driver_v1::read_regular_file_v1(path)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pinned {
    path: PathBuf,
    sha256: String,
}
impl Pinned {
    fn read(&self) -> ResultBox<Vec<u8>> {
        let bytes = read_regular(&self.path)?;
        if sha256_hex(&bytes) != self.sha256 {
            return Err(format!("sha256 mismatch for {}", self.path.display()).into());
        }
        Ok(bytes)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Baseline {
    pin: CensusBaselinePin,
    manifest: PathBuf,
    summary: PathBuf,
    authorization: PathBuf,
}

impl Baseline {
    fn files(&self) -> CensusBaselineFiles {
        CensusBaselineFiles {
            manifest: self.manifest.clone(),
            summary: self.summary.clone(),
            authorization: self.authorization.clone(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    host: String,
    build_profile: String,
    cube_table: Pinned,
    cube_list: Pinned,
    ordered_pool: Pinned,
    card_database: Pinned,
    fence: Pinned,
    read_plan: Pinned,
    manifest: Pinned,
    manifest_prefix_sha256: String,
    card_index_sha256: String,
    binary_sha256: String,
    initial_state_sha256: String,
    initial_checkpoint: Option<Pinned>,
    baseline: Option<Baseline>,
    builder_baseline: Option<Baseline>,
    #[serde(default)]
    host_loss_policy: Option<HostLossPolicy>,
    #[serde(default)]
    pod_record_version: Option<PodRecordVersion>,
    #[serde(default)]
    pilot_sample_denom: Option<u64>,
}

struct Data {
    pool: CubePool,
    rows: Arc<ModelCardRowsV1>,
    table: mtg_kernel::cube_training_driver_v1::CubeTableV1,
    entries: Vec<Value>,
}

/// D0.4 / D15 table, index, pool, card-database and read-plan pins, shared by D8 and M5.
struct TablePins<'a> {
    cube_table: &'a Pinned,
    cube_list: &'a Pinned,
    ordered_pool: &'a Pinned,
    card_database: &'a Pinned,
    fence: &'a Pinned,
    read_plan: &'a Pinned,
    card_index_sha256: &'a str,
    /// M5 only (refinement 4): this machine's name, refused in every pinned
    /// file's bytes, scanned on the same single read that checks the pin. D8
    /// passes None and is unchanged.
    host: Option<&'a str>,
}

/// Refinement 5: parses JSON that refuses duplicate member names anywhere.
fn strict_json<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> ResultBox<T> {
    Ok(mtg_kernel::cube_training_driver_v1::strict_from_slice(
        bytes,
    )?)
}

/// Refinements 4 to 6: refuses `bytes` that contain `host`, compared
/// case-insensitively. The raw text is scanned first, so a value a later
/// duplicate member would hide is still seen; then JSON bytes must pass the
/// strict reader, and every decoded key and string is scanned, so an escape
/// such as `\u0068` cannot hide a name either. Bytes that are not JSON at all
/// (a syntax error, not a duplicate) are scanned as text only.
fn refuse_host_bytes(what: &str, bytes: &[u8], host: &str) -> ResultBox<()> {
    let host = host.trim().to_ascii_lowercase();
    let names = |named: bool| -> ResultBox<()> {
        if named {
            return Err(format!(
                "{what} names this run's host; host identity never enters hashed bytes"
            )
            .into());
        }
        Ok(())
    };
    if !host.is_empty() {
        names(
            String::from_utf8_lossy(bytes)
                .to_ascii_lowercase()
                .contains(&host),
        )?;
    }
    // A syntax check that ignores duplicates decides whether the bytes are JSON.
    if serde_json::from_slice::<serde::de::IgnoredAny>(bytes).is_err() {
        return Ok(());
    }
    let decoded = strict_json::<Value>(bytes)
        .map_err(|error| format!("{what} is not strict JSON: {error}"))?;
    if host.is_empty() {
        return Ok(());
    }
    names(value_names_host(&decoded, &host))
}

/// Whether any decoded key or string in `value` contains `host` (lower-case),
/// compared case-insensitively.
fn value_names_host(value: &Value, host: &str) -> bool {
    let names = |text: &str| text.to_ascii_lowercase().contains(host);
    match value {
        Value::String(text) => names(text),
        Value::Array(items) => items.iter().any(|item| value_names_host(item, host)),
        Value::Object(fields) => fields
            .iter()
            .any(|(key, item)| names(key) || value_names_host(item, host)),
        _ => false,
    }
}

/// The cube table's single read with `CubeTableSourceV1::read_v1`'s file checks,
/// so the same bytes are scanned and parsed.
fn read_table_bytes(path: &Path) -> ResultBox<Vec<u8>> {
    const CAP: u64 = 64 * 1024 * 1024;
    // PR4 round B4: the library's one open (a regular file by its own
    // metadata before the open).
    let file = mtg_kernel::cube_training_driver_v1::open_regular_file_v1(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > CAP {
        return Err("the table must be a regular file of at most 64 MiB".into());
    }
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut io::Read::take(file, CAP + 1), &mut bytes)?;
    if bytes.len() as u64 > CAP {
        return Err("the table exceeds 64 MiB".into());
    }
    Ok(bytes)
}

struct Tables {
    pool: CubePool,
    rows: Arc<ModelCardRowsV1>,
    table: mtg_kernel::cube_training_driver_v1::CubeTableV1,
}

impl TablePins<'_> {
    /// One read per pinned file; in M5 those same bytes are host-scanned.
    fn read(&self, pinned: &Pinned, what: &str) -> ResultBox<Vec<u8>> {
        let bytes = pinned.read()?;
        if let Some(host) = self.host {
            refuse_host_bytes(what, &bytes, host)?;
        }
        Ok(bytes)
    }

    /// M5 parses with the one strict reader (refinement 6); D8 is unchanged.
    fn parse<T: serde::de::DeserializeOwned>(&self, bytes: &[u8]) -> ResultBox<T> {
        if self.host.is_some() {
            strict_json(bytes)
        } else {
            Ok(serde_json::from_slice(bytes)?)
        }
    }

    fn load(&self) -> ResultBox<Tables> {
        // PR4 round B3: one read of the table, by its own metadata, on both
        // paths (D8 read it through CubeTableSourceV1::read_v1, which follows
        // a link); in M5 the same bytes are host-scanned.
        let bytes = read_table_bytes(&self.cube_table.path)?;
        if let Some(host) = self.host {
            refuse_host_bytes("the cube table", &bytes, host)?;
        }
        let source = CubeTableSourceV1::from_bytes_v1(&bytes, &self.cube_table.sha256)?;
        let list = self.read(self.cube_list, "the cube list")?;
        let list = std::str::from_utf8(&list)?;
        let (index, _) = CardIndexV1::provisional_v1(list, &source)?;
        if index.pin_sha256() != self.card_index_sha256 {
            return Err("derived card index sha256 mismatch".into());
        }
        let ids: Vec<u16> = self.parse(&self.read(self.ordered_pool, "the ordered pool")?)?;
        let (pool, canonical_pin) = cube_pool_from_ordered_ids(&ids)?;
        let fence = self.read(self.fence, "the fence")?;
        let eligible = CubePool::from_json_texts(list, "{}", Some(std::str::from_utf8(&fence)?))?;
        let basics = basic_land_ids()?;
        let mut expected: Vec<_> = eligible
            .ids()
            .iter()
            .copied()
            .filter(|id| index.contains(*id) && !basics.contains(id))
            .collect();
        expected.sort_unstable();
        if self.ordered_pool.sha256 != canonical_pin || ids != expected {
            return Err("ordered pool differs from the canonical D0.4 derivation".into());
        }
        let db: Value = self.parse(&self.read(self.card_database, "the card database export")?)?;
        if db["schema"] != "cube_card_ids/v1"
            || db["kernel_carddb_hash"] != format!("{KERNEL_CARDDB_HASH:016x}")
        {
            return Err("card database export differs from the compiled registry".into());
        }
        let mut exported = std::collections::BTreeSet::new();
        for row in db["cards"]
            .as_array()
            .ok_or("missing card database export rows")?
        {
            let id = row["card_id"]
                .as_u64()
                .and_then(|id| u16::try_from(id).ok())
                .ok_or("invalid exported card id")?;
            if row["name"]
                .as_str()
                .and_then(mtg_kernel::card_def::card_id_by_name)
                != Some(id)
                || !exported.insert(id)
            {
                return Err("card database export differs from registry rows".into());
            }
        }
        if index.ids().iter().any(|id| !exported.contains(id)) {
            return Err("card database export omits indexed cards".into());
        }
        if !std::str::from_utf8(&self.read(self.read_plan, "the read plan")?)?
            .contains("mtg-kernel-cube-read-plan/v3")
        {
            return Err("expected the v3 D8 read plan".into());
        }
        let table = source.bind_v1(&index)?;
        let rows = Arc::new(ModelCardRowsV1::with_registry_basics_v1(
            index.ids().to_vec(),
            table.vector_width(),
            table.scaled_rows().to_vec(),
            table.dense_columns().len(),
            table.dense_rows().to_vec(),
        )?);
        Ok(Tables { pool, rows, table })
    }
}

fn valid_lead_branch(branch: &str) -> bool {
    !(branch.is_empty()
        || branch == "@"
        || branch.ends_with('.')
        || branch.contains("..")
        || branch.contains("@{")
        || branch.contains(['~', '^', ':', '?', '*', '[', '\\'])
        || branch
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.') || part.ends_with(".lock"))
        || branch.starts_with('-')
        || branch.chars().any(|c| c.is_whitespace() || c.is_control()))
}

impl Inputs {
    fn load(&self) -> ResultBox<Data> {
        if env::consts::ARCH != "x86_64" {
            return Err("D0.25 requires an x86-64 shakedown host".into());
        }
        if sha256_hex(&fs::read(env::current_exe()?)?) != self.binary_sha256 {
            return Err("launcher binary sha256 mismatch".into());
        }
        let Tables { pool, rows, table } = TablePins {
            cube_table: &self.cube_table,
            cube_list: &self.cube_list,
            ordered_pool: &self.ordered_pool,
            card_database: &self.card_database,
            fence: &self.fence,
            read_plan: &self.read_plan,
            card_index_sha256: &self.card_index_sha256,
            host: None,
        }
        .load()?;
        let manifest = self.manifest.read()?;
        if !manifest.ends_with(b"\n") {
            return Err("manifest must end with LF".into());
        }
        let entries = shakedown_entry_values(&manifest)?;
        let expected = ["d0_signed", "a6_part2_countersigned", "panel", "fixtures"];
        if !entries
            .iter()
            .take(4)
            .map(|e| e["kind"].as_str())
            .eq(expected.map(Some))
        {
            return Err("manifest must begin with signed D0, A6, panel and fixtures".into());
        }
        let branch = entries[0]["lead_branch"]
            .as_str()
            .ok_or("manifest lacks lead_branch")?;
        if !valid_lead_branch(branch) {
            return Err("invalid manifest lead_branch".into());
        }
        for baseline in self.baseline.iter().chain(&self.builder_baseline) {
            if baseline.pin.build_sha256 != self.binary_sha256
                || baseline.pin.fence_sha256 != self.fence.sha256
            {
                return Err("baseline build or fence differs".into());
            }
            baseline.pin.verify_files(&baseline.files())?;
        }
        Ok(Data {
            pool,
            rows,
            table,
            entries,
        })
    }

    fn config(&self, args: &Args, data: &Data) -> ResultBox<RunConfig> {
        let (segment, _) =
            parse_training_run(&args.run).ok_or("invalid stage, segment or thread count")?;
        let mut cfg = RunConfig::shakedown(args.root.join(&args.run), &args.run, segment);
        cfg.workers = args.threads;
        cfg.fill_pod_tails = args.fill_pod_tails;
        if let Some(policy) = self.host_loss_policy {
            cfg.host_loss_policy = policy;
        }
        if let Some(version) = self.pod_record_version {
            cfg.pod_record_version = version;
            cfg.interfaces = version.interfaces_str().to_owned();
        }
        if let Some(denom) = self.pilot_sample_denom {
            cfg.pilot_sample_denom = denom;
        }
        if self.host.trim().is_empty() || self.build_profile.trim().is_empty() {
            return Err("host and build_profile must be supplied".into());
        }
        cfg.host = Some(self.host.clone());
        cfg.build_profile = Some(self.build_profile.clone());
        cfg.open_intent = if args.prepare {
            OpenIntent::PrepareFresh
        } else {
            OpenIntent::Run
        };
        cfg.pins = PodPins {
            binary: Some(self.binary_sha256.clone()),
            cube_table: Some(self.cube_table.sha256.clone()),
            cube_list: Some(self.cube_list.sha256.clone()),
            card_index: Some(self.card_index_sha256.clone()),
            fence_record: Some(self.fence.sha256.clone()),
        };
        cfg.manifest_prefix_sha256 = Some(self.manifest_prefix_sha256.clone());
        cfg.platform = Some(format!("{}-{}", env::consts::ARCH, env::consts::OS));
        cfg.launch_pins = [
            ("ordered_pool", &self.ordered_pool.sha256),
            ("card_database_export", &self.card_database.sha256),
            ("read_plan", &self.read_plan.sha256),
            ("initial_state", &self.initial_state_sha256),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.clone()))
        .collect();
        if let Some(ic) = &self.initial_checkpoint {
            cfg.launch_pins
                .insert("initial_checkpoint".to_owned(), ic.sha256.clone());
        }
        set_table_metadata(&mut cfg, &data.table);
        if let Some(b) = &self.baseline {
            cfg.tripwire = TripwireMode::Full {
                baseline: b.pin.clone(),
            };
            cfg.tripwire_files = Some(b.files());
        }
        cfg.resume = args.resume.as_ref().map(|(seq, repo)| ResumeAuthorization {
            entry_seq: *seq,
            records_repository: repo.clone(),
            manifest: self.manifest.path.clone(),
            manifest_sha256: self.manifest.sha256.clone(),
        });
        Ok(cfg)
    }
}

fn set_table_metadata(
    cfg: &mut RunConfig,
    table: &mtg_kernel::cube_training_driver_v1::CubeTableV1,
) {
    cfg.metadata.card_database_sha256 = format!("{KERNEL_CARDDB_HASH:016x}");
    cfg.metadata.column_scales = table.divisors().iter().map(|&v| v as u32).collect();
    cfg.metadata.dense_fields = table
        .dense_columns()
        .iter()
        .map(|f| f.token.clone())
        .collect();
}

fn parse_training_run(run: &str) -> Option<(Segment, u64)> {
    let (segment, digits) = if let Some(rest) = run.strip_prefix('b') {
        (Segment::BuilderOnly, rest)
    } else if let Some(rest) = run.strip_prefix('k') {
        (Segment::PickPhase, rest)
    } else {
        return None;
    };
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let generation: u64 = digits.parse().ok()?;
    (generation >= 1).then_some((segment, generation))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    D8,
    M5,
    Smoke,
    /// PR4: D12's ring.
    Calibrate,
    /// PR4: a dose-m5 prep set.
    Prep,
    /// PR4: a dose-m5 plan set.
    Read,
}

#[derive(Clone)]
struct Args {
    mode: Mode,
    prepare: bool,
    root: PathBuf,
    run: String,
    inputs: PathBuf,
    threads: usize,
    resume: Option<(u64, PathBuf)>,
    typed_uniform_pilot: bool,
    fill_pod_tails: bool,
    /// PR4: the read set's execution (`m5-prep`, `m5-read`).
    execution: Option<u64>,
}
impl Args {
    fn parse(args: &[String]) -> ResultBox<Self> {
        if let [stage, root, set, inputs, execution_flag, execution, threads_flag, threads] = args {
            if matches!(stage.as_str(), "m5-prep" | "m5-read") {
                let threads: usize = threads.parse()?;
                if execution_flag != "--execution" || threads_flag != "--threads" || threads == 0 {
                    return Err("usage: m5-prep|m5-read ROOT dose-m5/v<n>/<set> M5-INPUTS.json --execution E --threads N".into());
                }
                return Ok(Self {
                    mode: if stage == "m5-prep" {
                        Mode::Prep
                    } else {
                        Mode::Read
                    },
                    prepare: false,
                    root: root.into(),
                    run: set.clone(),
                    inputs: inputs.into(),
                    threads,
                    resume: None,
                    typed_uniform_pilot: false,
                    fill_pod_tails: false,
                    execution: Some(execution.parse()?),
                });
            }
        }
        let [stage, root, run, inputs, threads_flag, threads, rest @ ..] = args else {
            return Err("usage: prepare|run ROOT b<n>|k<n> INPUTS.json --threads N [--resume-entry SEQ --records-repository PATH] [--typed-uniform-pilot] [--fill-pod-tails] | m5-prepare|m5-run ROOT b<n>|k<n>|k<n>r<m> M5-INPUTS.json --threads N [--resume-entry SEQ --records-repository PATH] (k2 plays the gate; exit 75 while it waits for Gate 5) | m4-smoke ROOT RUN M5-INPUTS.json --threads N".into());
        };
        let threads = threads.parse()?;
        let (mode, prepare) = match stage.as_str() {
            "prepare" => (Mode::D8, true),
            "run" => (Mode::D8, false),
            "m5-prepare" => (Mode::M5, true),
            "m5-run" => (Mode::M5, false),
            "m4-smoke" => (Mode::Smoke, false),
            "m5-calibrate" => (Mode::Calibrate, false),
            _ => return Err("invalid stage, segment or thread count".into()),
        };
        let valid_run = match mode {
            Mode::D8 => parse_training_run(run).is_some(),
            Mode::M5 => mtg_kernel::cube_training_driver_v1::m5_run_phase(run).is_some(),
            Mode::Smoke => run == "smoke",
            Mode::Calibrate => m5::calibration_run_number(run).is_some(),
            Mode::Prep | Mode::Read => false,
        };
        if !valid_run || threads_flag != "--threads" || threads == 0 {
            return Err("invalid stage, segment or thread count".into());
        }
        let mut rest = rest;
        let mut typed_uniform_pilot = false;
        let mut fill_pod_tails = false;
        if stage == "run" {
            while let [options @ .., flag] = rest {
                match flag.as_str() {
                    "--typed-uniform-pilot" if !typed_uniform_pilot => typed_uniform_pilot = true,
                    "--fill-pod-tails" if !fill_pod_tails => fill_pod_tails = true,
                    _ => break,
                }
                rest = options;
            }
        }
        let resume = match rest {
            [] => None,
            [flag, seq, repo, path]
                if matches!(stage.as_str(), "run" | "m5-run")
                    && flag == "--resume-entry"
                    && repo == "--records-repository" =>
            {
                Some((seq.parse()?, PathBuf::from(path)))
            }
            _ => return Err("invalid resume arguments".into()),
        };
        Ok(Self {
            mode,
            prepare,
            root: root.into(),
            run: run.clone(),
            inputs: inputs.into(),
            threads,
            resume,
            typed_uniform_pilot,
            fill_pod_tails,
            execution: None,
        })
    }
}

fn training_entry<'a>(entries: &'a [Value], run: &str) -> ResultBox<Option<&'a Value>> {
    let run_id = format!("shakedown-pods/{run}");
    let mut matches = entries
        .iter()
        .filter(|e| e["kind"] == "training_run" && e["run_id"] == run_id);
    let entry = matches.next();
    if matches.next().is_some() {
        return Err("duplicate training_run entry".into());
    }
    if run == "b1" && entry.is_some_and(|e| e["seq"] != 5) {
        return Err("b1 training_run must be entry 5".into());
    }
    Ok(entry)
}

fn verify_run(config: &RunConfig, entry: &Value) -> ResultBox<RunConfig> {
    verify_run_bytes(config, entry, &read_regular(&config.root.join("run.json"))?)
}

/// `verify_run` on run.json bytes the caller has already read once.
fn verify_run_bytes(config: &RunConfig, entry: &Value, bytes: &[u8]) -> ResultBox<RunConfig> {
    let pin = sha256_hex(bytes);
    let recorded = entry["files"].as_object().is_some_and(|files| {
        files.iter().any(|(path, value)| {
            Path::new(path).file_name().is_some_and(|f| f == "run.json") && value == &pin
        })
    });
    if !recorded
        || entry["prefix_sha256"].as_str() != config.manifest_prefix_sha256.as_deref()
        || entry["tripwire"] != serde_json::to_value(&config.tripwire)?
    {
        return Err("training_run differs from run.json, prefix or tripwire".into());
    }
    // Refinement 6: M5's run.json goes through the one strict reader; D8 is unchanged.
    let saved: RunConfig = if config.m5.is_some() {
        strict_json(bytes)?
    } else {
        serde_json::from_slice(bytes)?
    };
    if saved.pins != config.pins
        || saved.launch_pins != config.launch_pins
        || saved.manifest_prefix_sha256 != config.manifest_prefix_sha256
        || saved.platform != config.platform
        || saved.build_profile != config.build_profile
        || saved.tripwire != config.tripwire
        || saved.host_loss_policy != config.host_loss_policy
        || saved.pod_record_version != config.pod_record_version
        || saved.pilot_sample_denom != config.pilot_sample_denom
        || saved.m5 != config.m5
        || (config.open_intent != OpenIntent::ReadCompletedBuilder
            && (saved.host != config.host || saved.workers != config.workers))
    {
        return Err("run pin, host, worker count or build profile differs from run.json".into());
    }
    Ok(saved)
}

/// A5 (M5 only): the predecessor opens with the plan its verified run.json
/// records, keeping only this process's runtime fields (paths, intent, evidence
/// files, host). D8 keeps its own predecessor rule unchanged.
fn predecessor_plan(previous: RunConfig, mut saved: RunConfig) -> RunConfig {
    // PR5 round 3: assigned field by field (RunConfig has a private runtime field).
    saved.open_intent = previous.open_intent;
    saved.root = previous.root;
    saved.tripwire_files = previous.tripwire_files;
    saved.census_evidence = previous.census_evidence;
    saved.resume = None;
    saved.fill_pod_tails = previous.fill_pod_tails;
    saved.runtime_host = previous.runtime_host;
    saved
}

#[derive(Deserialize)]
struct CheckpointHeader {
    state_sha256: String,
}

fn stored_state_sha256(path: &Path) -> ResultBox<String> {
    Ok(strict_json::<CheckpointHeader>(&read_regular(path)?)?.state_sha256)
}

fn emit(value: Value) -> ResultBox<()> {
    writeln!(io::stdout().lock(), "{value}")?;
    Ok(())
}

#[cfg(test)]
thread_local! {
    /// Tests: `advance` exits cleanly after this many published updates on this
    /// thread, as a stop between updates does (PR5 round 2: a K2 run of one
    /// update, then its reopen).
    pub(crate) static TEST_UPDATE_LIMIT: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

fn advance(
    driver: &mut TrainingDriver,
    run_id: &str,
    pool: &CubePool,
    pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    #[cfg(test)]
    let mut published = 0u64;
    loop {
        let outcome = driver.run_next_update(pool, pilots)?;
        let (status, update, stop) = match &outcome {
            RunOutcome::Published { update } => ("published", *update, None),
            RunOutcome::Stopped { update, kind } => ("stopped", *update, Some(kind.as_str())),
            RunOutcome::Completed => ("complete", driver.next_update(), None),
            RunOutcome::Paused { update } => ("paused", *update, None),
        };
        let mut receipt = json!({"event":"update","run_id":run_id,"update":update,"checkpoint":driver.next_update(),"checkpoint_state_sha256":driver.checkpoint_state_sha256(),"stop_kind":stop});
        if matches!(
            outcome,
            RunOutcome::Published { .. } | RunOutcome::Stopped { .. }
        ) {
            output(receipt.clone())?;
        }
        if matches!(outcome, RunOutcome::Published { .. }) {
            #[cfg(test)]
            {
                published += 1;
                if TEST_UPDATE_LIMIT
                    .get()
                    .is_some_and(|limit| published >= limit)
                {
                    receipt["event"] = json!("exit");
                    receipt["status"] = json!("test-limit");
                    output(receipt)?;
                    return Ok(true);
                }
            }
            continue;
        }
        receipt["event"] = json!("exit");
        receipt["status"] = json!(status);
        output(receipt)?;
        return Ok(!matches!(outcome, RunOutcome::Stopped { .. }));
    }
}

fn launch(args: &Args) -> ResultBox<bool> {
    if args.mode != Mode::D8 {
        return m5::launch(
            args,
            &Supervised {
                typed_uniform_pilot: false,
            },
            emit,
        );
    }
    launch_with_pilots(
        args,
        &Supervised {
            typed_uniform_pilot: args.typed_uniform_pilot,
        },
    )
}

fn launch_with_pilots(args: &Args, pilots: &dyn PilotProvider) -> ResultBox<bool> {
    let inputs: Inputs = serde_json::from_slice(&read_regular(&args.inputs)?)?;
    let data = inputs.load()?;
    let config = inputs.config(args, &data)?;
    execute(args, &inputs, data, config, pilots, emit)
}

fn execute(
    args: &Args,
    inputs: &Inputs,
    data: Data,
    config: RunConfig,
    pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let entry = training_entry(&data.entries, &args.run)?;
    if args.prepare {
        if entry.is_some()
            || inputs.manifest_prefix_sha256 != inputs.manifest.sha256
            || (args.run == "b1" && data.entries.len() != 4)
        {
            return Err(
                "prepare requires the exact manifest prefix before this run's entry".into(),
            );
        }
    } else {
        verify_run(&config, entry.ok_or("missing training_run entry")?)?;
    }
    let run_path = config.root.join("run.json");
    config.preflight_open()?;
    let (_, generation) =
        parse_training_run(&args.run).ok_or("invalid stage, segment or thread count")?;
    let builder_run = format!("b{generation}");
    let is_builder = config.segment == Segment::BuilderOnly;
    let builder_config = if is_builder {
        config.clone()
    } else {
        inputs.config(
            &Args {
                run: builder_run.clone(),
                resume: None,
                ..args.clone()
            },
            &data,
        )?
    };
    let tripwire = serde_json::to_value(&config.tripwire)?;
    let mut driver = if generation == 1 {
        if inputs.initial_checkpoint.is_some() {
            return Err(
                "first-run segment derives checkpoint 0 from i1; omit initial_checkpoint".into(),
            );
        }
        let init = seed(&[
            SeedPart::Str("shakedown-pods"),
            SeedPart::Str("pod"),
            SeedPart::Str("i1"),
            SeedPart::Int(0),
        ])?;
        if TrainingDriver::initial_state_sha256(&builder_config, &data.rows, init)?
            != inputs.initial_state_sha256
        {
            return Err("initial checkpoint state sha256 mismatch".into());
        }
        if (!args.prepare && is_builder) || (args.prepare && !is_builder) {
            let path = builder_config.root.join("initial/checkpoint.json");
            if stored_state_sha256(&path)? != inputs.initial_state_sha256 {
                return Err("stored builder initial checkpoint state sha256 mismatch".into());
            }
        }
        if !is_builder && args.prepare {
            let builder_entry = training_entry(&data.entries, &builder_run)?
                .ok_or_else(|| format!("missing {builder_run} entry"))?;
            let mut previous = builder_config;
            previous.open_intent = OpenIntent::ReadCompletedBuilder;
            previous.manifest_prefix_sha256 = Some(
                builder_entry["prefix_sha256"]
                    .as_str()
                    .ok_or_else(|| format!("missing {builder_run} prefix"))?
                    .to_owned(),
            );
            previous.tripwire = serde_json::from_value(builder_entry["tripwire"].clone())?;
            if let TripwireMode::Full { baseline } = &previous.tripwire {
                let evidence = inputs
                    .builder_baseline
                    .as_ref()
                    .or(inputs.baseline.as_ref())
                    .filter(|b| &b.pin == baseline)
                    .ok_or_else(|| {
                        format!("missing evidence for {builder_run}'s full-mode baseline")
                    })?;
                previous.tripwire_files = Some(evidence.files());
            }
            let saved = verify_run(&previous, builder_entry)?;
            previous.update_range = saved.update_range;
            previous.workers = saved.workers;
            previous.host = saved.host;
            previous.preflight_open()?;
            let builder = TrainingDriver::open(previous, data.rows.clone(), init)?;
            TrainingDriver::start_pick_phase(&builder, config)?
        } else if is_builder {
            TrainingDriver::open(config, data.rows, init)?
        } else {
            TrainingDriver::open_existing_pick_phase(config, data.rows)?
        }
    } else {
        // D0.12 / D0.18: a restart loads the archived pinned initial checkpoint and draws no seed again.
        let archived = inputs
            .initial_checkpoint
            .as_ref()
            .ok_or("restart run requires pinned initial_checkpoint file (D0.12 / D0.18)")?;
        let archived_bytes = archived.read()?;
        let (source_ckpt, _, _) = load_checkpoint_read_only_bytes_v1(&archived_bytes, &data.table)?;
        if source_ckpt.state_sha256 != inputs.initial_state_sha256 {
            return Err("archived initial checkpoint state sha256 mismatch".into());
        }
        if (!args.prepare && is_builder) || (args.prepare && !is_builder) {
            let expected_initial_sha = TrainingDriver::initial_state_sha256_from_checkpoint(
                &builder_config,
                &data.rows,
                &source_ckpt,
                &inputs.initial_state_sha256,
            )?;
            let path = builder_config.root.join("initial/checkpoint.json");
            let stored_bytes = read_regular(&path)?;
            let (stored, _, _) = load_checkpoint_read_only_bytes_v1(&stored_bytes, &data.table)?;
            if stored.state_sha256 != expected_initial_sha {
                return Err("stored builder initial checkpoint state sha256 mismatch".into());
            }
        }
        if is_builder {
            TrainingDriver::open_from_initial_checkpoint(
                config,
                data.rows,
                &source_ckpt,
                &inputs.initial_state_sha256,
            )?
        } else if args.prepare {
            let builder_entry = training_entry(&data.entries, &builder_run)?
                .ok_or_else(|| format!("missing {builder_run} entry"))?;
            let mut previous = builder_config;
            previous.open_intent = OpenIntent::ReadCompletedBuilder;
            previous.manifest_prefix_sha256 = Some(
                builder_entry["prefix_sha256"]
                    .as_str()
                    .ok_or_else(|| format!("missing {builder_run} prefix"))?
                    .to_owned(),
            );
            previous.tripwire = serde_json::from_value(builder_entry["tripwire"].clone())?;
            if let TripwireMode::Full { baseline } = &previous.tripwire {
                let evidence = inputs
                    .builder_baseline
                    .as_ref()
                    .or(inputs.baseline.as_ref())
                    .filter(|b| &b.pin == baseline)
                    .ok_or_else(|| {
                        format!("missing evidence for {builder_run}'s full-mode baseline")
                    })?;
                previous.tripwire_files = Some(evidence.files());
            }
            let saved = verify_run(&previous, builder_entry)?;
            previous.update_range = saved.update_range;
            previous.workers = saved.workers;
            previous.host = saved.host;
            previous.preflight_open()?;
            let builder = TrainingDriver::open_from_initial_checkpoint(
                previous,
                data.rows.clone(),
                &source_ckpt,
                &inputs.initial_state_sha256,
            )?;
            TrainingDriver::start_pick_phase(&builder, config)?
        } else {
            TrainingDriver::open_existing_pick_phase(config, data.rows)?
        }
    };
    if args.prepare {
        if driver.next_update() != 0 {
            return Err("prepare requires checkpoint 0".into());
        }
        output(
            json!({"event":"exit","status":"prepared","run_id":format!("shakedown-pods/{}",args.run),"update":0,"checkpoint_state_sha256":driver.checkpoint_state_sha256(),"stop_kind":null,"run_json_sha256":sha256_hex(&read_regular(&run_path)?),"tripwire":tripwire,"prefix_sha256":inputs.manifest_prefix_sha256}),
        )?;
        Ok(true)
    } else {
        // Bind the entry to the record while this process holds runner.lock.
        let mut persisted: RunConfig = serde_json::from_slice(&read_regular(&run_path)?)?;
        persisted.root = args.root.join(&args.run);
        verify_run(&persisted, entry.ok_or("missing training_run entry")?)?;
        advance(
            &mut driver,
            &format!("shakedown-pods/{}", args.run),
            &data.pool,
            pilots,
            output,
        )
    }
}

fn main() -> ExitCode {
    let argv: Vec<_> = env::args().skip(1).collect();
    // PR4: a dose-m5 read's pod worker, started by its supervisor.
    if let [flag, rest @ ..] = argv.as_slice() {
        if flag == m5::reads::WORKER_FLAG {
            return m5::reads::run_worker(rest);
        }
    }
    if let [flag, path, interval] = argv.as_slice() {
        if flag == d9::D9_FLAG {
            return match interval
                .parse()
                .map_err(|e| format!("{e}"))
                .and_then(|ms| d9::run_d9_worker(path.into(), Duration::from_millis(ms)))
            {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
        }
        if flag == worker::FLAG || flag == worker::TYPED_FLAG {
            return match interval.parse().map_err(|e| format!("{e}")).and_then(|ms| {
                worker::run_worker(
                    path.into(),
                    Duration::from_millis(ms),
                    flag == worker::TYPED_FLAG,
                )
            }) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
        }
    }
    let args = match Args::parse(&argv) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    match launch(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            let mut receipt = failure_receipt(&args, e.as_ref());
            let status = exit_status(e.as_ref());
            if status == m5::K2_PAUSED_EXIT {
                receipt["status"] = json!("paused");
            }
            let _ = emit(receipt);
            eprintln!("{e}");
            ExitCode::from(status)
        }
    }
}

/// The launcher's exit statuses: 0 success; 1 a failure or refusal; 75
/// (`m5::K2_PAUSED_EXIT`) K2 paused at entry for Gate 5 (PR5 rulings Q3), so
/// an orchestrator tells a pause from a failure.
fn exit_status(error: &(dyn std::error::Error + 'static)) -> u8 {
    if error.is::<m5::K2Paused>() {
        m5::K2_PAUSED_EXIT
    } else {
        1
    }
}

fn failure_receipt(args: &Args, error: &dyn std::error::Error) -> Value {
    let root = args.root.join(&args.run);
    let namespace = match args.mode {
        Mode::D8 => "shakedown-pods",
        Mode::M5 => mtg_kernel::cube_training_driver_v1::M5_NAMESPACE,
        Mode::Smoke => mtg_kernel::cube_training_driver_v1::M4_SMOKE_NAMESPACE,
        Mode::Calibrate => mtg_kernel::cube_deck_signal_v1::CALIBRATION_NAMESPACE,
        Mode::Prep | Mode::Read => "dose-m5",
    };
    if matches!(args.mode, Mode::Calibrate | Mode::Prep | Mode::Read) {
        // These stages own no training run directory and no stops/ ledger.
        return json!({"event":"exit","status":"error","error":error.to_string(),"run_id":format!("{namespace}/{}",args.run)});
    }
    let mut receipt = json!({"event":"exit","status":"error","error":error.to_string(),"run_id":format!("{namespace}/{}",args.run),"update":null,"checkpoint_state_sha256":null,"stop_kind":null});
    // D6 may have recorded the cause during open, before returning a driver.
    // Refinement 6: a failed lookup is reported in the receipt, never read as
    // "no stop"; only a missing stops/ directory means there is none.
    let lookup = |receipt: &mut Value, error: &dyn std::fmt::Display| {
        receipt["stop_lookup_error"] = json!(error.to_string());
    };
    // #1161 finding 6: the driver's one stops/ listing, in the mode the run's
    // own run.json gives (strict for v3, today's filter for D8).
    let stops = match mtg_kernel::cube_training_driver_v1::stop_paths(&root) {
        Ok(stops) => stops,
        Err(error) => {
            lookup(&mut receipt, &error);
            return receipt;
        }
    };
    let Some(path) = stops.into_iter().max() else {
        return receipt;
    };
    #[derive(Deserialize)]
    struct Stop {
        kind: String,
        batch_index: u64,
    }
    let stop: Stop = match read_regular(&path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| strict_json(&bytes).map_err(|error| error.to_string()))
    {
        Ok(stop) => stop,
        Err(error) => {
            lookup(&mut receipt, &error);
            return receipt;
        }
    };
    receipt["stop_kind"] = json!(stop.kind);
    receipt["update"] = json!(stop.batch_index);
    let published = |u| root.join(format!("updates/update-{u:04}/checkpoint.json"));
    let current = published(stop.batch_index);
    // The checkpoint digest is informational: a failed lookup leaves it null,
    // as before; stop_lookup_error reports only the stop read (refinement 7).
    let checkpoint = if matches!(current.try_exists(), Ok(true)) {
        current
    } else {
        stop.batch_index
            .checked_sub(1)
            .map(published)
            .unwrap_or(root.join("initial/checkpoint.json"))
    };
    if let Ok(pin) = stored_state_sha256(&checkpoint) {
        receipt["checkpoint_state_sha256"] = json!(pin);
    }
    receipt
}
