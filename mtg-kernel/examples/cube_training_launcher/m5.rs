//! M5 admission for `m5-prepare`, `m5-run` and the D15 `m4-smoke` (D11.2, D11.4,
//! D11.5, D11.6; lead rulings 1 to 3 of 2026-12-05).
//!
//! The runtime host is this machine's own name (`hostname`), never an input
//! (ruling 3); it reaches only the timing sidecar. INPUTS.json holds the D15 pins `cube_table`, `cube_list`, `ordered_pool`,
//! `card_database`, `fence` and `read_plan`, `card_index_sha256`,
//! `initial_state_sha256`, `manifest` (`M5-MANIFEST.md`) with
//! `manifest_prefix_sha256`, and `build_record`. M5 runs also give `pilot_config`
//! (P1's canonical `D9PilotConfig`) and `baseline` (the Gate 2 census evidence);
//! a restart lineage whose restart entry names a recorded checkpoint 0 gives
//! `initial_checkpoint`. Pinned files are `{"path":"...","sha256":"..."}`. No input
//! may override the record version, sampling, L3 policy or tail filling.
//!
//! PR3: `pilot_export` is P1's certified export binding (`D9ExportV1`: the M2
//! model source of the certified checkpoint, Arm E's table if any, and the
//! producer binary from M3 custody). It is a host-local locator, never hashed
//! into `run.json`: when given, M2's loader must load exactly the manifest's pin
//! from it under the certified config before the run opens, and `m5-run` plays
//! P1 only through it, in supervised D9 workers (`d9.rs`). `m5-run` requires it
//! (lead, 2026-12-06), so a run without one is refused before it opens;
//! `m5-prepare` plays no game and takes it optionally. The runtime config
//! reaches the driver's load (`RunConfig::pilot_configs`), whose canonical
//! digest `run.json` binds.
//!
//! `M5-MANIFEST.md` uses D0's entry syntax. Entry 1 is `d11_signed` with
//! `lead_branch`. The launcher reads these kinds:
//! - `m5_build` (Gate 1): `build_record_sha256`, `platform`, and the record in
//!   `files`.
//! - `m5_census` (Gate 2): `census` (the `CensusBaselinePin`), `scope: "drafted"`,
//!   `drafted_blocks: 15`, `drafted_games: 200004`, `accepted: true`.
//! - `m5_pilot` (Gate 3): `role: "p1"`, `pin` (the seven-field `PilotPin`) and
//!   `config_sha256`.
//! - `m5_sizing` (Gate 4): `q8` (`deck_signal_summary.Q8Sizing.to_record()`),
//!   `initial_state_sha256` of lineage 1, and, when the record needs sign-off,
//!   `lead_authorization` with `note_path` and `note_sha256`.
//! - `restart` (D11.5 item 4): `lineage`, `signature_line`, `note_path`,
//!   `note_sha256`, `initial_state_sha256`, and optionally
//!   `initial_checkpoint_sha256` and the lineage's own `q8`. A restart entry
//!   never names a host.
//! - `training_run`: `run_id` `m5-train/<run>`, `tripwire` and `run.json` in `files`.
//! - `resume`: as D0's, plus `host` (ruling 3). A resume entry that also carries
//!   `signature_line`, `note_path` and `note_sha256` is lead-signed.
//!
//! As D0 requires of restart entries, a signature or sign-off line authorizes
//! only if it begins "Research lead,", has no word "pending", and equals a
//! complete line of the note at `note_path` (relative to the manifest's
//! directory), whose sha256 is `note_sha256`.
//!
//! Ruling 3: the authorized host is the host named by the latest lead-signed
//! resume entry, if any; otherwise the runtime host the lineage's first
//! preparation recorded in `b<n>/timing/prepare-host.json`. Neither is hashed.
//! Every preparation, run and resume compares this machine's own name with it; a
//! resume entry naming any other host is refused, signed or not. Only resume
//! entries may name a host: no host enters a pinned manifest entry, the pre-run
//! prefix, `run.json` or any hashed file.

use super::d9::{D9Binding, SupervisedD9Pilot};
use super::{
    advance, predecessor_plan, set_table_metadata, valid_lead_branch, verify_run, Args, Baseline,
    Mode, Pinned, ResultBox, TablePins, Tables,
};
use mtg_kernel::cube_pilot_adapter_v1::{D9ExportV1, D9PilotConfig};
use mtg_kernel::cube_pod_runner_v1::{seed, PodPins, SeedPart, DEFAULT_WATCHDOG_SECONDS};
use mtg_kernel::cube_read_plan_v1::{sha256_hex, shakedown_entry_values};
use mtg_kernel::cube_seat_v1::GamePilot;
use mtg_kernel::cube_training_driver_v1::{
    load_checkpoint_read_only_bytes_v1, m5_pilot_config_sha256, m5_run_id, m5_run_phase,
    CensusBaselinePin, Checkpoint, M5Phase, M5RunBinding, M5Sizing, OpenIntent, PilotPin,
    PilotProvider, ResumeAuthorization, RunConfig, TrainingDriver, TrainingDriverError,
    M4_SMOKE_NAMESPACE, M5_CENSUS_DRAFTED_BLOCKS, M5_CENSUS_DRAFTED_GAMES, M5_NAMESPACE,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{env, fs};

/// Ruling 1: this executable's role in the build record.
pub(super) const LAUNCHER_ROLE: &str = "training_launcher";
pub(super) const BUILD_RECORD_SCHEMA: &str = "mtg-kernel-m5-build-record/v1";
const LEAD_SIGNATURE: &str = "Research lead,";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct M5Inputs {
    cube_table: Pinned,
    cube_list: Pinned,
    ordered_pool: Pinned,
    card_database: Pinned,
    fence: Pinned,
    read_plan: Pinned,
    manifest: Pinned,
    manifest_prefix_sha256: String,
    card_index_sha256: String,
    initial_state_sha256: String,
    build_record: Pinned,
    #[serde(default)]
    pilot_config: Option<Pinned>,
    /// PR3: P1's certified export binding (`D9ExportV1`).
    #[serde(default)]
    pilot_export: Option<Pinned>,
    #[serde(default)]
    baseline: Option<Baseline>,
    #[serde(default)]
    initial_checkpoint: Option<Pinned>,
}

/// Ruling 1: one record binds the source commit, crate tree, profile, fence and
/// each executable's digest by role.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BuildRecord {
    schema: String,
    source_commit: String,
    crate_tree: String,
    profile: String,
    fence_sha256: String,
    executables: BTreeMap<String, String>,
}

/// Inputs and manifest facts established before any run is opened.
pub(super) struct Admitted {
    tables: Tables,
    entries: Vec<Value>,
    launcher_sha256: String,
    profile: String,
    /// Ruling 3: this machine's own name, read from the operating system.
    machine_host: String,
    /// Signed notes are named relative to the manifest's directory.
    manifest_dir: PathBuf,
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn platform() -> String {
    format!("{}-{}", env::consts::ARCH, env::consts::OS)
}

fn unique<'a>(
    entries: &'a [Value],
    kind: &str,
    keep: impl Fn(&Value) -> bool,
) -> ResultBox<Option<&'a Value>> {
    let mut found = entries.iter().filter(|e| e["kind"] == kind && keep(e));
    let first = found.next();
    if found.next().is_some() {
        return Err(format!("duplicate {kind} entry in M5-MANIFEST.md").into());
    }
    Ok(first)
}

/// Ruling 3: the executing machine's own name, never a value carried by inputs.
pub(super) fn machine_host() -> ResultBox<String> {
    let output = std::process::Command::new("hostname").output()?;
    let name = String::from_utf8(output.stdout)?.trim().to_owned();
    if !output.status.success() || name.is_empty() {
        return Err("cannot read this machine's host name".into());
    }
    Ok(name)
}

/// D0's restart rule: `entry[line_field]` begins "Research lead,", is not a
/// pending placeholder, and equals a complete line of the note at `note_path`,
/// whose sha256 equals `note_sha256`.
fn check_lead_signature(entry: &Value, line_field: &str, manifest_dir: &Path) -> ResultBox<()> {
    let line = entry[line_field]
        .as_str()
        .filter(|line| {
            line.starts_with(LEAD_SIGNATURE)
                && !line[LEAD_SIGNATURE.len()..].trim().is_empty()
                && !line
                    .split(|c: char| !c.is_ascii_alphanumeric())
                    .any(|word| word.eq_ignore_ascii_case("pending"))
        })
        .ok_or_else(|| format!("{line_field} lacks the research lead's signature line"))?;
    let note = entry["note_path"]
        .as_str()
        .filter(|note| !note.is_empty())
        .ok_or_else(|| format!("{line_field} names no signed note"))?;
    let pin = entry["note_sha256"]
        .as_str()
        .ok_or_else(|| format!("{line_field} has no signed note sha256"))?;
    let bytes = fs::read(manifest_dir.join(note))?;
    if sha256_hex(&bytes) != pin {
        return Err("the signed note's sha256 differs from its entry".into());
    }
    if !std::str::from_utf8(&bytes)?
        .lines()
        .any(|note_line| note_line.trim_end_matches('\r') == line)
    {
        return Err("the signature line is not a complete line of its signed note".into());
    }
    Ok(())
}

pub(super) fn training_entry<'a>(entries: &'a [Value], run: &str) -> ResultBox<Option<&'a Value>> {
    let run_id = format!("{M5_NAMESPACE}/{run}");
    unique(entries, "training_run", |e| e["run_id"] == run_id.as_str())
}

pub(super) fn admit(inputs: &M5Inputs) -> ResultBox<Admitted> {
    // D11.2 [LA5]: M5 runs on x86-64 until a pinned arm64 byte check admits a Mac.
    if env::consts::ARCH != "x86_64" {
        return Err("M5 runs on x86-64 hosts (D11.2, LA5)".into());
    }
    let build: BuildRecord = serde_json::from_slice(&inputs.build_record.read()?)?;
    if build.schema != BUILD_RECORD_SCHEMA
        || !lower_hex(&build.source_commit, 40)
        || !(lower_hex(&build.crate_tree, 40) || lower_hex(&build.crate_tree, 64))
        || build.profile.trim().is_empty()
        || build
            .executables
            .values()
            .any(|digest| !lower_hex(digest, 64))
    {
        return Err("invalid M5 build record".into());
    }
    if build.fence_sha256 != inputs.fence.sha256 {
        return Err("the build record binds another fence".into());
    }
    let launcher_sha256 = sha256_hex(&fs::read(env::current_exe()?)?);
    if build.executables.get(LAUNCHER_ROLE) != Some(&launcher_sha256) {
        return Err("launcher binary sha256 differs from the build record".into());
    }
    let tables = TablePins {
        cube_table: &inputs.cube_table,
        cube_list: &inputs.cube_list,
        ordered_pool: &inputs.ordered_pool,
        card_database: &inputs.card_database,
        fence: &inputs.fence,
        read_plan: &inputs.read_plan,
        card_index_sha256: &inputs.card_index_sha256,
    }
    .load()?;
    let manifest = inputs.manifest.read()?;
    // Prefix digests are over the committed LF bytes.
    if !manifest.ends_with(b"\n") || manifest.contains(&b'\r') {
        return Err("M5-MANIFEST.md must use LF line endings and end with LF".into());
    }
    let entries = shakedown_entry_values(&manifest)?;
    if entries[0]["kind"] != "d11_signed"
        || !entries[0]["lead_branch"]
            .as_str()
            .is_some_and(valid_lead_branch)
    {
        return Err("M5-MANIFEST.md must begin with d11_signed and a valid lead_branch".into());
    }
    let record = inputs.build_record.sha256.as_str();
    let build_entry = unique(&entries, "m5_build", |e| e["build_record_sha256"] == record)?
        .ok_or("M5-MANIFEST.md does not pin this build record")?;
    let files_pin_record = build_entry["files"]
        .as_object()
        .is_some_and(|files| files.values().any(|digest| digest.as_str() == Some(record)));
    if build_entry["platform"] != platform().as_str() || !files_pin_record {
        return Err("the build entry's platform or files differ".into());
    }
    // Ruling 3: only a resume entry may name a host, so no host enters a pinned
    // pre-run entry.
    if entries
        .iter()
        .any(|e| e["kind"] != "resume" && e.get("host").is_some())
    {
        return Err("only a resume entry may name a host in M5-MANIFEST.md".into());
    }
    Ok(Admitted {
        tables,
        entries,
        launcher_sha256,
        profile: build.profile,
        machine_host: machine_host()?,
        manifest_dir: inputs
            .manifest
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default(),
    })
}

/// D11.2 Gate 2: the census the manifest authorizes for this build record and fence.
fn census(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<CensusBaselinePin> {
    let baseline = inputs
        .baseline
        .as_ref()
        .ok_or("M5 needs the Gate 2 census evidence (D11.6 item 5)")?;
    let pin = serde_json::to_value(&baseline.pin)?;
    let entry = unique(&admitted.entries, "m5_census", |e| e["census"] == pin)?
        .ok_or("M5-MANIFEST.md does not authorize this census baseline")?;
    if entry["scope"] != "drafted" {
        return Err("a dealt census never serves as an M5 tripwire baseline".into());
    }
    if entry["drafted_blocks"] != M5_CENSUS_DRAFTED_BLOCKS
        || entry["drafted_games"] != M5_CENSUS_DRAFTED_GAMES
        || entry["accepted"] != true
    {
        return Err(
            "the census is incomplete: Gate 2 needs 15 drafted blocks, 200,004 games and an accepted summary"
                .into(),
        );
    }
    baseline.pin.verify_m5(
        &baseline.files(),
        &inputs.build_record.sha256,
        &inputs.fence.sha256,
    )?;
    Ok(baseline.pin.clone())
}

/// Gate 3 and ruling 2: P1's certified pin, its exact `D9PilotConfig` digest and
/// the config itself, which the driver passes to every checkpoint load.
fn p1(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<(PilotPin, String, D9PilotConfig)> {
    let entry = unique(&admitted.entries, "m5_pilot", |e| e["role"] == "p1")?
        .ok_or("M5-MANIFEST.md has no certified P1 pin (Gate 3)")?;
    let pin: PilotPin = serde_json::from_value(entry["pin"].clone())?;
    let file = inputs
        .pilot_config
        .as_ref()
        .ok_or("M5 needs P1's D9PilotConfig")?;
    let bytes = file.read()?;
    let digest = m5_pilot_config_sha256(&bytes, &pin)?;
    if entry["config_sha256"] != digest.as_str() {
        return Err("P1's D9PilotConfig differs from its manifest entry".into());
    }
    Ok((pin, digest, serde_json::from_slice(&bytes)?))
}

/// PR3: P1's certified export binding, when given. M2's loader must load
/// exactly the certified pin from it under the certified config (ruling 2).
fn p1_export(inputs: &M5Inputs, config: D9PilotConfig) -> ResultBox<Option<D9Binding>> {
    let Some(file) = &inputs.pilot_export else {
        return Ok(None);
    };
    let export: D9ExportV1 = serde_json::from_slice(&file.read()?)?;
    Ok(Some(D9Binding::certify(config, export)?))
}

/// M5's checkpoint pilot is P1's certified export, played in supervised D9
/// workers. Uniform play goes to the launcher's provider, as does a checkpoint
/// load without a certified export (which `m5-run` admission already refuses);
/// that provider refuses checkpoint pilots.
pub(super) struct M5Pilots<'a> {
    pub(super) base: &'a dyn PilotProvider,
    pub(super) p1: Option<D9Binding>,
}

impl PilotProvider for M5Pilots<'_> {
    fn uniform_pilot(&self) -> Arc<dyn GamePilot + Sync> {
        self.base.uniform_pilot()
    }

    fn load_checkpoint(
        &self,
        pin: &PilotPin,
        config: &D9PilotConfig,
    ) -> Result<Arc<dyn GamePilot + Sync>, TrainingDriverError> {
        let Some(binding) = &self.p1 else {
            return self.base.load_checkpoint(pin, config);
        };
        binding.check_load(pin, config)?;
        Ok(Arc::new(SupervisedD9Pilot::new(
            Duration::from_secs(DEFAULT_WATCHDOG_SECONDS),
            binding.clone(),
        )))
    }
}

/// The lineage's Q8 sizes, checkpoint-0 state and any recorded checkpoint 0.
fn lineage_plan(
    admitted: &Admitted,
    lineage: u64,
) -> ResultBox<(M5Sizing, String, Option<String>)> {
    let sizing = unique(&admitted.entries, "m5_sizing", |_| true)?
        .ok_or("M5-MANIFEST.md has no Gate 4 Q8 record")?;
    // D11.4 cases B2 and C: a flagged record needs the lead's launch authorization.
    let q8 = |entry: &Value| -> ResultBox<M5Sizing> {
        let (sizing, needs_sign_off) = M5Sizing::from_q8_record(&entry["q8"])?;
        if needs_sign_off {
            check_lead_signature(entry, "lead_authorization", &admitted.manifest_dir)?;
        }
        Ok(sizing)
    };
    if lineage == 1 {
        let state = sizing["initial_state_sha256"]
            .as_str()
            .ok_or("the Q8 entry lacks lineage 1's checkpoint-0 state")?;
        return Ok((q8(sizing)?, state.to_owned(), None));
    }
    // D11.5 item 4: a restart lineage starts only under the lead's restart entry.
    let restart = unique(&admitted.entries, "restart", |e| e["lineage"] == lineage)?
        .ok_or_else(|| format!("restart lineage {lineage} has no restart entry"))?;
    check_lead_signature(restart, "signature_line", &admitted.manifest_dir)?;
    if restart.get("host").is_some() {
        return Err(
            "a restart entry never names a host; a replacement host needs a lead resume entry"
                .into(),
        );
    }
    let plan = if restart.get("q8").is_some() {
        q8(restart)?
    } else {
        q8(sizing)?
    };
    let state = restart["initial_state_sha256"]
        .as_str()
        .ok_or("the restart entry lacks its checkpoint-0 state")?;
    // A present pin must be a sha256; it never falls back to fresh genesis.
    let checkpoint = match restart.get("initial_checkpoint_sha256") {
        None => None,
        Some(pin) => Some(
            pin.as_str()
                .filter(|pin| lower_hex(pin, 64))
                .ok_or("the restart entry's initial_checkpoint_sha256 is not a sha256")?
                .to_owned(),
        ),
    };
    Ok((plan, state.to_owned(), checkpoint))
}

const PREPARE_HOST_SCHEMA: &str = "mtg-kernel-m5-prepare-host/v1";
const PREPARE_HOST_FILE: &str = "timing/prepare-host.json";

/// The host named by the latest lead-signed resume entry (one carrying a
/// signature line, which must then verify against its note).
fn latest_signed_host(admitted: &Admitted) -> ResultBox<Option<String>> {
    let latest = admitted
        .entries
        .iter()
        .rev()
        .find(|e| e["kind"] == "resume" && e.get("signature_line").is_some());
    let Some(entry) = latest else {
        return Ok(None);
    };
    check_lead_signature(entry, "signature_line", &admitted.manifest_dir)?;
    Ok(Some(
        entry["host"]
            .as_str()
            .filter(|host| !host.trim().is_empty())
            .ok_or("the signed resume entry names no host")?
            .to_owned(),
    ))
}

/// The runtime host the lineage's first preparation recorded, outside every hash.
fn recorded_prepare_host(root: &Path, lineage: u64) -> ResultBox<Option<String>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Record {
        schema: String,
        run_id: String,
        host: String,
    }
    let builder = m5_run_id(M5Phase::B1, lineage);
    let path = root.join(&builder).join(PREPARE_HOST_FILE);
    if !path.try_exists()? {
        return Ok(None);
    }
    let record: Record = serde_json::from_slice(&fs::read(&path)?)?;
    if record.schema != PREPARE_HOST_SCHEMA
        || record.run_id != format!("{M5_NAMESPACE}/{builder}")
        || record.host.trim().is_empty()
    {
        return Err("invalid recorded preparation host".into());
    }
    Ok(Some(record.host))
}

fn record_prepare_host(root: &Path, run: &str, host: &str) -> ResultBox<()> {
    let path = root.join(PREPARE_HOST_FILE);
    let directory = path.parent().ok_or("invalid preparation host path")?;
    fs::create_dir_all(directory)?;
    let record =
        json!({"schema":PREPARE_HOST_SCHEMA,"run_id":format!("{M5_NAMESPACE}/{run}"),"host":host});
    let stage = directory.join(".prepare-host.json.tmp");
    fs::write(&stage, serde_json::to_vec(&record)?)?;
    fs::rename(&stage, &path)?;
    Ok(())
}

/// Ruling 3: the latest lead-signed resume entry's host, else the runtime host
/// recorded by lineage `lineage`'s first preparation. None before that first
/// preparation when no signed entry names a host.
pub(super) fn authorized_host(
    admitted: &Admitted,
    root: &Path,
    lineage: u64,
) -> ResultBox<Option<String>> {
    if let Some(host) = latest_signed_host(admitted)? {
        return Ok(Some(host));
    }
    recorded_prepare_host(root, lineage)
}

pub(super) fn config(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    run: &str,
    open_intent: OpenIntent,
) -> ResultBox<RunConfig> {
    let (_, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    let (pin, pilot_config_sha256, pilot_config) = p1(inputs, admitted)?;
    let baseline = census(inputs, admitted)?;
    let (sizing, initial_state, initial_checkpoint) = lineage_plan(admitted, lineage)?;
    if initial_state != inputs.initial_state_sha256 {
        return Err("initial_state_sha256 differs from the lineage's manifest pin".into());
    }
    if initial_checkpoint.as_deref()
        != inputs
            .initial_checkpoint
            .as_ref()
            .map(|p| p.sha256.as_str())
    {
        return Err("initial_checkpoint differs from the lineage's restart entry".into());
    }
    let binding = M5RunBinding {
        build_record_sha256: inputs.build_record.sha256.clone(),
        pilot_config_sha256,
        gate_config_sha256: None,
        sizing,
        lineage,
    };
    let mut cfg = RunConfig::m5_admitted(args.root.join(run), run, pin, binding, baseline)?;
    cfg.pilot_configs = vec![pilot_config];
    cfg.workers = args.threads;
    cfg.runtime_host = Some(admitted.machine_host.clone());
    cfg.build_profile = Some(admitted.profile.clone());
    cfg.open_intent = open_intent;
    set_pins(&mut cfg, inputs, admitted);
    cfg.manifest_prefix_sha256 = Some(inputs.manifest_prefix_sha256.clone());
    if let Some(ic) = &inputs.initial_checkpoint {
        cfg.launch_pins
            .insert("initial_checkpoint".to_owned(), ic.sha256.clone());
    }
    cfg.tripwire_files = inputs.baseline.as_ref().map(Baseline::files);
    cfg.resume = args.resume.as_ref().map(|(seq, repo)| ResumeAuthorization {
        entry_seq: *seq,
        records_repository: repo.clone(),
        manifest: inputs.manifest.path.clone(),
        manifest_sha256: inputs.manifest.sha256.clone(),
    });
    Ok(cfg)
}

fn set_pins(cfg: &mut RunConfig, inputs: &M5Inputs, admitted: &Admitted) {
    cfg.pins = PodPins {
        binary: Some(admitted.launcher_sha256.clone()),
        cube_table: Some(inputs.cube_table.sha256.clone()),
        cube_list: Some(inputs.cube_list.sha256.clone()),
        card_index: Some(inputs.card_index_sha256.clone()),
        fence_record: Some(inputs.fence.sha256.clone()),
    };
    cfg.platform = Some(platform());
    cfg.launch_pins = [
        ("ordered_pool", &inputs.ordered_pool.sha256),
        ("card_database_export", &inputs.card_database.sha256),
        ("read_plan", &inputs.read_plan.sha256),
        ("initial_state", &inputs.initial_state_sha256),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.clone()))
    .collect();
    set_table_metadata(cfg, &admitted.tables.table);
}

fn archived_checkpoint(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<Option<Checkpoint>> {
    let Some(file) = &inputs.initial_checkpoint else {
        return Ok(None);
    };
    let (checkpoint, _, _) =
        load_checkpoint_read_only_bytes_v1(&file.read()?, &admitted.tables.table)?;
    if checkpoint.state_sha256 != inputs.initial_state_sha256 {
        return Err("archived initial checkpoint state sha256 mismatch".into());
    }
    Ok(Some(checkpoint))
}

pub(super) fn launch(
    args: &Args,
    pilots: &dyn PilotProvider,
    output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let inputs: M5Inputs = serde_json::from_slice(&fs::read(&args.inputs)?)?;
    let admitted = admit(&inputs)?;
    match args.mode {
        Mode::Smoke => smoke(args, &inputs, admitted, pilots, output),
        Mode::M5 => execute(args, &inputs, admitted, pilots, output),
        Mode::D8 => Err("the D8 launcher takes D8 inputs".into()),
    }
}

pub(super) fn execute(
    args: &Args,
    inputs: &M5Inputs,
    admitted: Admitted,
    pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let run = args.run.as_str();
    let (phase, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    if phase == M5Phase::K2 {
        return Err(
            "K2 waits for the certified gate pin (Gate 5); this launcher admits B1 and K1".into(),
        );
    }
    // Ruling 3, on every path, proof-backed resumes included.
    let authorized = authorized_host(&admitted, &args.root, lineage)?;
    if let Some((seq, _)) = &args.resume {
        let entry = usize::try_from(*seq)
            .ok()
            .and_then(|seq| seq.checked_sub(1))
            .and_then(|index| admitted.entries.get(index))
            .filter(|entry| entry["kind"] == "resume")
            .ok_or("the resume entry is absent from the pinned manifest")?;
        if entry["host"].as_str() != authorized.as_deref() {
            return Err(if entry.get("signature_line").is_none() {
                "an unsigned resume entry cannot name a replacement host"
            } else {
                "the resume entry's host is not the latest lead-signed host"
            }
            .into());
        }
    }
    match &authorized {
        Some(host) if *host != admitted.machine_host => {
            return Err(
                "this machine is not the authorized host; a replacement host needs a lead-signed resume entry"
                    .into(),
            );
        }
        None if !(args.prepare && phase == M5Phase::B1) => {
            return Err("the lineage has no recorded preparation host".into());
        }
        _ => {}
    }
    let intent = if args.prepare {
        OpenIntent::PrepareFresh
    } else {
        OpenIntent::Run
    };
    let config = config(args, inputs, &admitted, run, intent)?;
    // PR3: P1's certified export is checked before the run opens.
    let p1_binding = p1_export(
        inputs,
        config
            .pilot_configs
            .first()
            .cloned()
            .ok_or("M5 needs P1's D9PilotConfig")?,
    )?;
    let root = config.root.clone();
    let entry = training_entry(&admitted.entries, run)?;
    if args.prepare {
        if entry.is_some() || inputs.manifest_prefix_sha256 != inputs.manifest.sha256 {
            return Err(
                "prepare requires the exact manifest prefix before this run's entry".into(),
            );
        }
    } else {
        verify_run(&config, entry.ok_or("missing training_run entry")?)?;
        // Lead, 2026-12-06: m5-run plays P1 only through its certified export, so a
        // run without one is refused here, before it opens.
        if p1_binding.is_none() {
            return Err("m5-run needs P1's certified export (inputs pilot_export)".into());
        }
    }
    config.preflight_open()?;
    let tripwire = serde_json::to_value(&config.tripwire)?;
    let is_builder = phase == M5Phase::B1;
    let builder_run = m5_run_id(M5Phase::B1, lineage);
    let builder_config = if is_builder {
        config.clone()
    } else {
        let builder_args = Args {
            run: builder_run.clone(),
            resume: None,
            ..args.clone()
        };
        self::config(
            &builder_args,
            inputs,
            &admitted,
            &builder_run,
            OpenIntent::ReadCompletedBuilder,
        )?
    };
    // D11.5 items 1 and 4: checkpoint 0 is seed(["m5-train","pod","i<n>",0]), or
    // the recorded checkpoint 0 that the lineage's restart entry names.
    let genesis = format!("i{lineage}");
    let init = seed(&[
        SeedPart::Str(M5_NAMESPACE),
        SeedPart::Str("pod"),
        SeedPart::Str(&genesis),
        SeedPart::Int(0),
    ])?;
    let archived = archived_checkpoint(inputs, &admitted)?;
    let rows = admitted.tables.rows.clone();
    let expected_initial = match &archived {
        None => {
            let state = TrainingDriver::initial_state_sha256(&builder_config, &rows, init)?;
            if state != inputs.initial_state_sha256 {
                return Err("initial checkpoint state sha256 mismatch".into());
            }
            state
        }
        Some(source) => TrainingDriver::initial_state_sha256_from_checkpoint(
            &builder_config,
            &rows,
            source,
            &inputs.initial_state_sha256,
        )?,
    };
    if (!args.prepare && is_builder) || (args.prepare && !is_builder) {
        let stored = fs::read(builder_config.root.join("initial/checkpoint.json"))?;
        let (stored, _, _) = load_checkpoint_read_only_bytes_v1(&stored, &admitted.tables.table)?;
        if stored.state_sha256 != expected_initial {
            return Err("stored builder initial checkpoint state sha256 mismatch".into());
        }
    }
    let open_builder = |cfg: RunConfig| -> ResultBox<TrainingDriver> {
        Ok(match &archived {
            Some(source) => TrainingDriver::open_from_initial_checkpoint(
                cfg,
                rows.clone(),
                source,
                &inputs.initial_state_sha256,
            )?,
            None => TrainingDriver::open(cfg, rows.clone(), init)?,
        })
    };
    let mut driver = if is_builder {
        open_builder(config)?
    } else if args.prepare {
        let builder_entry = training_entry(&admitted.entries, &builder_run)?
            .ok_or_else(|| format!("missing {builder_run} entry"))?;
        let mut previous = builder_config;
        previous.manifest_prefix_sha256 = Some(
            builder_entry["prefix_sha256"]
                .as_str()
                .ok_or_else(|| format!("missing {builder_run} prefix"))?
                .to_owned(),
        );
        // A5: open the predecessor with the plan its verified run.json records.
        let saved = verify_run(&previous, builder_entry)?;
        let previous = predecessor_plan(previous, saved);
        previous.preflight_open()?;
        let builder = open_builder(previous)?;
        TrainingDriver::start_pick_phase(&builder, config)?
    } else {
        TrainingDriver::open_existing_pick_phase(config, rows.clone())?
    };
    let run_id = format!("{M5_NAMESPACE}/{run}");
    let run_path = root.join("run.json");
    if args.prepare {
        if driver.next_update() != 0 {
            return Err("prepare requires checkpoint 0".into());
        }
        // The lineage's first preparation records its runtime host, unhashed.
        if is_builder {
            record_prepare_host(&root, run, &admitted.machine_host)?;
        }
        output(
            json!({"event":"exit","status":"prepared","run_id":run_id,"update":0,"checkpoint_state_sha256":driver.checkpoint_state_sha256(),"stop_kind":null,"run_json_sha256":sha256_hex(&fs::read(&run_path)?),"tripwire":tripwire,"prefix_sha256":inputs.manifest_prefix_sha256}),
        )?;
        Ok(true)
    } else {
        // Bind the entry to the record while this process holds runner.lock.
        let persisted: RunConfig = serde_json::from_slice(&fs::read(&run_path)?)?;
        verify_run(
            &RunConfig { root, ..persisted },
            entry.ok_or("missing training_run entry")?,
        )?;
        let pilots = M5Pilots {
            base: pilots,
            p1: p1_binding,
        };
        advance(&mut driver, &run_id, &admitted.tables.pool, &pilots, output)
    }
}

/// D11.2 Gate 1 item 3: two uniform updates in `m4-smoke` on the frozen pins. Its
/// weights are discarded; any `m5-train` run refuses its uniform-pilot lineage.
fn smoke(
    args: &Args,
    inputs: &M5Inputs,
    admitted: Admitted,
    pilots: &dyn PilotProvider,
    output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    if inputs.pilot_config.is_some()
        || inputs.pilot_export.is_some()
        || inputs.baseline.is_some()
        || inputs.initial_checkpoint.is_some()
        || args.resume.is_some()
    {
        return Err("the smoke takes no pilot, census, checkpoint or resume".into());
    }
    if latest_signed_host(&admitted)?.is_some_and(|host| host != admitted.machine_host) {
        return Err("the smoke runs on the authorized host".into());
    }
    let mut cfg = RunConfig::m4_smoke(args.root.join(&args.run), args.run.as_str());
    cfg.workers = args.threads;
    cfg.runtime_host = Some(admitted.machine_host.clone());
    cfg.build_profile = Some(admitted.profile.clone());
    cfg.open_intent = OpenIntent::PrepareFresh;
    set_pins(&mut cfg, inputs, &admitted);
    cfg.launch_pins.remove("initial_state");
    let init = seed(&[
        SeedPart::Str(M4_SMOKE_NAMESPACE),
        SeedPart::Str("pod"),
        SeedPart::Str("i1"),
        SeedPart::Int(0),
    ])?;
    let run_id = format!("{M4_SMOKE_NAMESPACE}/{}", args.run);
    let mut driver = TrainingDriver::open(cfg, admitted.tables.rows.clone(), init)?;
    advance(&mut driver, &run_id, &admitted.tables.pool, pilots, output)
}
