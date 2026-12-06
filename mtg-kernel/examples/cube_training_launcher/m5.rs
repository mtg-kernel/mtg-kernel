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
//! - `resume`: only `run_id`, `last_published_update` and `resume_batch` beside
//!   the common fields: no host and no host-naming text such as host-loss
//!   evidence. Each M5 resume has an unhashed sidecar `resume-<seq>.host.json`
//!   beside the manifest with `schema`, `entry_seq`, `host`, `host_loss_evidence`,
//!   `signature_line`, `note_path` and `note_sha256`, signed per D0's note rule.
//!
//! The manifest's bytes are exactly the canonical rendering of its entries (no
//! prose), and `files` keys are the kind's fixed roles (`verify_m5_manifest_bytes`).
//!
//! As D0 requires of restart entries, a signature or sign-off line authorizes
//! only if it begins "Research lead,", has no word "pending", and equals a
//! complete line of the note at `note_path` (relative to the manifest's
//! directory), whose sha256 is `note_sha256`.
//!
//! Ruling 3 with refinements 1 to 3: PR2 refuses any host change. The authorized
//! host is the one the lineage's first preparation committed in
//! `m5-timing/prepare-host-b<n>.json` under ROOT, outside every hash. That
//! preparation writes a provisional record (which never binds) after its
//! read-only checks, and commits it, first writer wins, only once the driver has
//! opened and holds runner.lock. Every preparation, run and resume compares this
//! machine's own name with the authorized host, and a resume's sidecar must name
//! it. No manifest entry names a host, so none enters a hashed byte.

use super::{
    advance, predecessor_plan, refuse_host_bytes, set_table_metadata, strict_json,
    valid_lead_branch, value_names_host, verify_run_bytes, Args, Baseline, Mode, Pinned, ResultBox,
    TablePins, Tables,
};
use mtg_kernel::cube_pod_runner_v1::{seed, PodPins, SeedPart};
use mtg_kernel::cube_read_plan_v1::sha256_hex;
use mtg_kernel::cube_training_driver_v1::{
    load_checkpoint_read_only_bytes_v1, m5_pilot_config_sha256, m5_run_id, m5_run_phase,
    verify_m5_manifest_bytes, CensusBaselinePin, Checkpoint, M5Phase, M5RunBinding, M5Sizing,
    OpenIntent, PilotPin, PilotProvider, ResumeAuthorization, RunConfig, TrainingDriver,
    TrainingDriverError, M4_SMOKE_NAMESPACE, M5_CENSUS_DRAFTED_BLOCKS, M5_CENSUS_DRAFTED_GAMES,
    M5_NAMESPACE,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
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
    /// Each hashed entry's signed note, read once and digest-checked at admission.
    notes: BTreeMap<u64, Vec<u8>>,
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

#[cfg(test)]
thread_local! {
    /// Test builds only: stands in for this machine's name on this test thread.
    pub(super) static TEST_MACHINE_HOST: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Ruling 3: the executing machine's own name, never a value carried by inputs.
pub(super) fn machine_host() -> ResultBox<String> {
    #[cfg(test)]
    if let Some(host) = TEST_MACHINE_HOST.with(|host| host.borrow().clone()) {
        return Ok(host);
    }
    let output = std::process::Command::new("hostname").output()?;
    let name = String::from_utf8(output.stdout)?.trim().to_owned();
    if !output.status.success() || name.is_empty() {
        return Err("cannot read this machine's host name".into());
    }
    Ok(name)
}

/// Reads the note `entry` binds, once, and checks it against `note_sha256`. An
/// absent or mismatched note is refused. Every later check (signature line,
/// host text) uses these same bytes.
fn read_signed_note(entry: &Value, manifest_dir: &Path) -> ResultBox<Vec<u8>> {
    let note = entry["note_path"]
        .as_str()
        .filter(|note| !note.is_empty())
        .ok_or("the entry names no signed note")?;
    let pin = entry["note_sha256"]
        .as_str()
        .ok_or("the entry has no signed note sha256")?;
    let bytes = fs::read(manifest_dir.join(note))
        .map_err(|error| format!("the signed note {note} is absent: {error}"))?;
    if sha256_hex(&bytes) != pin {
        return Err("the signed note's sha256 differs from its entry".into());
    }
    Ok(bytes)
}

/// D0's restart rule on a note already read and digest-checked: `entry[line_field]`
/// begins "Research lead,", has no word "pending", and equals a complete line of
/// `note`.
fn check_lead_signature(entry: &Value, line_field: &str, note: &[u8]) -> ResultBox<()> {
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
    if !std::str::from_utf8(note)?
        .lines()
        .any(|note_line| note_line.trim_end_matches('\r') == line)
    {
        return Err("the signature line is not a complete line of its signed note".into());
    }
    Ok(())
}

/// The note a hashed entry binds, as read and digest-checked at admission.
fn bound_note<'a>(admitted: &'a Admitted, entry: &Value) -> ResultBox<&'a [u8]> {
    let seq = entry["seq"].as_u64().ok_or("manifest entry has no seq")?;
    Ok(admitted
        .notes
        .get(&seq)
        .ok_or_else(|| format!("manifest entry {seq} has no signed note"))?)
}

/// Refinement 4: the fixed note name of hashed manifest entry `seq`, beside the
/// manifest.
pub(super) fn fixed_note_path(seq: u64) -> String {
    format!("entry-{seq}.note.md")
}

/// Refinement 4: this run's own host identity never reaches hashed bytes. Hashed
/// text, meaning every manifest entry field (signature lines included) and every
/// note an entry binds by digest, must not contain the authorized host's name or
/// this machine's, compared case-insensitively. Author text may name other hosts:
/// it is constant content that does not vary with where a job runs.
pub(super) fn refuse_host_text(admitted: &Admitted, hosts: &[&str]) -> ResultBox<()> {
    let needles: Vec<String> = hosts
        .iter()
        .filter(|host| !host.trim().is_empty())
        .map(|host| host.to_ascii_lowercase())
        .collect();
    let names_host = |text: &str| {
        let text = text.to_ascii_lowercase();
        needles.iter().any(|needle| text.contains(needle.as_str()))
    };
    for entry in &admitted.entries {
        let seq = &entry["seq"];
        if needles
            .iter()
            .any(|needle| value_names_host(entry, needle.as_str()))
        {
            return Err(format!(
                "manifest entry {seq} names this run's host; host identity never enters hashed bytes"
            )
            .into());
        }
    }
    for (seq, note) in &admitted.notes {
        if names_host(&String::from_utf8_lossy(note)) {
            return Err(format!(
                "the note entry {seq} binds names this run's host; host identity never enters hashed bytes"
            )
            .into());
        }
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
    // Refinement 4: every input whose digest reaches hashed bytes is scanned for
    // this machine's name on its one read, before anything is written.
    let machine = machine_host()?;
    let build_bytes = inputs.build_record.read()?;
    refuse_host_bytes("the build record", &build_bytes, &machine)?;
    let build: BuildRecord = strict_json(&build_bytes)?;
    // The profile reaches run.json, so it takes a closed format.
    let closed_profile = !build.profile.is_empty()
        && build.profile.len() <= 64
        && build
            .profile
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !closed_profile {
        return Err("the build profile must be 1 to 64 of [A-Za-z0-9._-]".into());
    }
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
        host: Some(&machine),
    }
    .load()?;
    let manifest = inputs.manifest.read()?;
    refuse_host_bytes("M5-MANIFEST.md", &manifest, &machine)?;
    // Prefix digests are over the committed LF bytes.
    if !manifest.ends_with(b"\n") || manifest.contains(&b'\r') {
        return Err("M5-MANIFEST.md must use LF line endings and end with LF".into());
    }
    // Refinement 3: host-free by construction, canonical entries only.
    let entries = verify_m5_manifest_bytes(&manifest)?;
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
    // Ruling 3: no manifest entry names a host, so no host enters hashed bytes.
    if entries.iter().any(|e| e.get("host").is_some()) {
        return Err("no M5-MANIFEST.md entry may name a host; a signed host sidecar does".into());
    }
    // Refinement 2: a resume entry carries no host-naming free text either.
    let resume_fields = [
        "seq",
        "kind",
        "time_et",
        "prefix_sha256",
        "files",
        "run_id",
        "last_published_update",
        "resume_batch",
    ];
    if entries.iter().any(|e| {
        e["kind"] == "resume"
            && e.as_object().is_some_and(|fields| {
                fields
                    .keys()
                    .any(|key| !resume_fields.contains(&key.as_str()))
            })
    }) {
        return Err(
            "an M5 resume entry carries no host or free text; its signed host sidecar does".into(),
        );
    }
    // Refinement 4: a hashed entry names its signed note only by the fixed
    // per-entry name. Each bound note is read once, digest-checked and scanned.
    let manifest_dir = inputs
        .manifest
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let mut notes = BTreeMap::new();
    for entry in &entries {
        if let Some(note) = entry.get("note_path") {
            let seq = entry["seq"].as_u64().ok_or("manifest entry has no seq")?;
            if note.as_str() != Some(fixed_note_path(seq).as_str()) {
                return Err(format!(
                    "manifest entry {seq} must name its note {}",
                    fixed_note_path(seq)
                )
                .into());
            }
            let bytes = read_signed_note(entry, &manifest_dir)?;
            refuse_host_bytes("a signed note", &bytes, &machine)?;
            notes.insert(seq, bytes);
        }
    }
    Ok(Admitted {
        tables,
        entries,
        launcher_sha256,
        profile: build.profile,
        machine_host: machine,
        manifest_dir,
        notes,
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
        &mut |what, bytes| {
            refuse_host_bytes(what, bytes, &admitted.machine_host)
                .map_err(|error| TrainingDriverError::Invalid(error.to_string()))
        },
    )?;
    Ok(baseline.pin.clone())
}

/// Gate 3 and ruling 2: P1's certified pin and its exact `D9PilotConfig` digest.
fn p1(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<(PilotPin, String)> {
    let entry = unique(&admitted.entries, "m5_pilot", |e| e["role"] == "p1")?
        .ok_or("M5-MANIFEST.md has no certified P1 pin (Gate 3)")?;
    let pin: PilotPin = serde_json::from_value(entry["pin"].clone())?;
    let file = inputs
        .pilot_config
        .as_ref()
        .ok_or("M5 needs P1's D9PilotConfig")?;
    let bytes = file.read()?;
    refuse_host_bytes("P1's D9PilotConfig", &bytes, &admitted.machine_host)?;
    let digest = m5_pilot_config_sha256(&bytes, &pin)?;
    if entry["config_sha256"] != digest.as_str() {
        return Err("P1's D9PilotConfig differs from its manifest entry".into());
    }
    Ok((pin, digest))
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
            if entry.get("lead_authorization").is_none() {
                return Err(
                    "the Q8 record needs the research lead's lead_authorization line".into(),
                );
            }
            check_lead_signature(entry, "lead_authorization", bound_note(admitted, entry)?)?;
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
    check_lead_signature(restart, "signature_line", bound_note(admitted, restart)?)?;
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
const HOST_SIDECAR_SCHEMA: &str = "mtg-kernel-m5-resume-host/v1";

/// The unhashed host sidecar of resume entry `seq`, beside the manifest.
pub(super) fn host_sidecar_path(manifest_dir: &Path, seq: u64) -> PathBuf {
    manifest_dir.join(format!("resume-{seq}.host.json"))
}

/// Refinement 3: PR2 refuses any host change. A resume's signed, unhashed
/// sidecar carries the boot or claim evidence; it passes D0's note rule (which
/// reads the note once and checks the line in those bytes) and names its host,
/// which the caller requires to be the lineage's recorded host.
pub(super) fn read_host_sidecar(admitted: &Admitted, seq: u64) -> ResultBox<Option<String>> {
    let path = host_sidecar_path(&admitted.manifest_dir, seq);
    if !path.try_exists()? {
        return Ok(None);
    }
    let sidecar: Value = strict_json(&fs::read(&path)?)?;
    let known = [
        "schema",
        "entry_seq",
        "host",
        "host_loss_evidence",
        "signature_line",
        "note_path",
        "note_sha256",
    ];
    if sidecar["schema"] != HOST_SIDECAR_SCHEMA
        || sidecar["entry_seq"] != seq
        || sidecar
            .as_object()
            .is_none_or(|fields| fields.keys().any(|key| !known.contains(&key.as_str())))
        || sidecar["host_loss_evidence"]
            .as_str()
            .is_none_or(|evidence| evidence.trim().is_empty())
    {
        return Err(format!("invalid host sidecar for resume entry {seq}").into());
    }
    let host = sidecar["host"]
        .as_str()
        .filter(|host| !host.trim().is_empty())
        .ok_or("the host sidecar names no host")?;
    if sidecar.get("signature_line").is_none() {
        return Err("the host sidecar lacks the research lead's signature line".into());
    }
    let note = read_signed_note(&sidecar, &admitted.manifest_dir)?;
    check_lead_signature(&sidecar, "signature_line", &note)?;
    Ok(Some(host.to_owned()))
}

/// The lineage's committed first-preparation host record, under ROOT and outside
/// the run directory and every hash.
pub(super) fn prepare_host_path(root: &Path, lineage: u64) -> PathBuf {
    root.join("m5-timing").join(format!(
        "prepare-host-{}.json",
        m5_run_id(M5Phase::B1, lineage)
    ))
}

/// The provisional record written before the driver opens. It never binds.
pub(super) fn provisional_host_path(root: &Path, lineage: u64) -> PathBuf {
    root.join("m5-timing").join(format!(
        "prepare-host-{}.provisional.json",
        m5_run_id(M5Phase::B1, lineage)
    ))
}

/// The recovery a refused lineage state names (refinement 5). Recovery never
/// deletes, moves or rewrites anything in B1 and never removes a runner marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    /// Rerun the preparation on the named host, whose provisional record is uncommitted.
    RerunOnHost,
    /// The lead clears the run directory and its host records.
    LeadClears,
    /// The run continues only under a signed lead resume entry.
    SignedResume,
    /// Another host is the lineage's authorized host; PR2 refuses any host change.
    AuthorizedElsewhere,
}

/// A lineage state the launcher refuses, typed, naming its recovery.
#[derive(Debug)]
pub(super) struct InterruptedPreparation {
    pub(super) run: String,
    /// The provisional or committed host, when one is recorded.
    pub(super) host: Option<String>,
    /// What the launcher found, for the message.
    pub(super) state: String,
    pub(super) recovery: Recovery,
}

impl std::fmt::Display for InterruptedPreparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (run, state) = (&self.run, &self.state);
        let host = self.host.as_deref().unwrap_or("no recorded host");
        match self.recovery {
            Recovery::RerunOnHost => write!(
                f,
                "{run} {state}; it was prepared on {host}, whose host record is uncommitted: rerun the preparation on {host}, or have the lead clear {run}"
            ),
            Recovery::LeadClears => write!(
                f,
                "{run} {state} (recorded host: {host}): have the lead clear {run}"
            ),
            Recovery::SignedResume => write!(
                f,
                "{run} {state}: it continues only under a signed lead resume entry, or the lead clears {run}"
            ),
            Recovery::AuthorizedElsewhere => write!(
                f,
                "{run} {state}: the lineage's authorized host is {host}; PR2 refuses any host change"
            ),
        }
    }
}

impl std::error::Error for InterruptedPreparation {}

fn refused(
    run: &str,
    host: Option<String>,
    state: &str,
    recovery: Recovery,
) -> Box<dyn std::error::Error> {
    Box::new(InterruptedPreparation {
        run: run.to_owned(),
        host,
        state: state.to_owned(),
        recovery,
    })
}

/// What B1 holds, read without writing or following links (refinement 6).
pub(super) enum B1State {
    Absent,
    /// Exactly the files its own run.json and initial checkpoint call for, each a
    /// regular file, with empty pending/ and updates/ and no runner marker.
    Prepared(Box<PreparedB1>),
    /// A runner marker from an interrupted open.
    Marker,
    /// Anything else, described.
    Other(String),
}

/// A prepared B1's run.json (bytes and strict decode) and checkpoint-0 state.
pub(super) struct PreparedB1 {
    run_json: Vec<u8>,
    saved: RunConfig,
    initial_state: String,
}

#[derive(Deserialize)]
struct LeagueRef {
    pin: String,
    path: String,
}

/// The part of a checkpoint the inventory needs; the whole file is read strictly.
#[derive(Deserialize)]
struct CheckpointHeader {
    state_sha256: String,
    #[serde(default)]
    league: Vec<LeagueRef>,
}

/// The one B1 classifier (refinement 6). Every lookup error becomes a typed
/// refusal that names the run and the lead's recovery.
pub(super) fn classify_b1(root: &Path, run: &str, host: Option<&str>) -> ResultBox<B1State> {
    inventory_b1(&root.join(run)).map_err(|error| {
        refused(
            run,
            host.map(str::to_owned),
            &format!("could not be read ({error})"),
            Recovery::LeadClears,
        )
    })
}

fn inventory_b1(b1: &Path) -> ResultBox<B1State> {
    use B1State::Other;
    let metadata = match fs::symlink_metadata(b1) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(B1State::Absent),
        Err(error) => return Err(error.into()),
    };
    if metadata.file_type().is_symlink() {
        return Ok(Other("is a link, not a directory".into()));
    }
    if !metadata.is_dir() {
        return Ok(Other("is not a directory".into()));
    }
    // Every entry at every level, by its own metadata (links are not followed):
    // relative path -> whether it is a regular file (else a directory).
    let mut found = BTreeMap::<String, bool>::new();
    let mut stack = vec![String::new()];
    while let Some(relative) = stack.pop() {
        for entry in fs::read_dir(b1.join(&relative))? {
            let entry = entry?;
            let name = entry
                .file_name()
                .into_string()
                .map_err(|_| "B1 holds a name that is not UTF-8")?;
            let path = if relative.is_empty() {
                name
            } else {
                format!("{relative}/{name}")
            };
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Ok(Other(format!("holds a link at {path}")));
            } else if kind.is_dir() {
                stack.push(path.clone());
                found.insert(path, false);
            } else if kind.is_file() {
                found.insert(path, true);
            } else {
                return Ok(Other(format!("holds {path}, which is not a regular file")));
            }
        }
    }
    if found.contains_key("runner-active.json") {
        return Ok(B1State::Marker);
    }
    // Names no preparation ever writes are refused first, by name.
    let possible = |path: &str| {
        matches!(
            path,
            "runner.lock"
                | "run.json"
                | "gate-pin.json"
                | "pending"
                | "updates"
                | "initial"
                | "initial/checkpoint.json"
                | "league"
        ) || path
            .strip_prefix("league/")
            .and_then(|name| name.strip_suffix(".json"))
            .is_some_and(|pin| lower_hex(pin, 64))
    };
    if let Some(path) = found.keys().find(|path| !possible(path.as_str())) {
        return Ok(Other(format!(
            "holds {path}, which a preparation does not write"
        )));
    }
    for required in ["run.json", "initial/checkpoint.json"] {
        if found.get(required) != Some(&true) {
            return Ok(Other(format!("has no {required}")));
        }
    }
    let run_json = fs::read(b1.join("run.json"))?;
    let saved: RunConfig = match strict_json(&run_json) {
        Ok(saved) => saved,
        Err(error) => {
            return Ok(Other(format!(
                "holds a run.json that is not strict JSON ({error})"
            )))
        }
    };
    let header: CheckpointHeader = match strict_json(&fs::read(b1.join("initial/checkpoint.json"))?)
    {
        Ok(header) => header,
        Err(error) => {
            return Ok(Other(format!(
                "holds an initial checkpoint that is not strict JSON ({error})"
            )))
        }
    };
    // The exact inventory, from the run's own pins.
    let mut expected = BTreeMap::<String, bool>::new();
    for (path, file) in [
        ("runner.lock", true),
        ("run.json", true),
        ("pending", false),
        ("updates", false),
        ("initial", false),
        ("initial/checkpoint.json", true),
    ] {
        expected.insert(path.to_owned(), file);
    }
    if saved
        .pilot
        .switch
        .as_ref()
        .is_some_and(|switch| switch.gate.is_some())
    {
        expected.insert("gate-pin.json".to_owned(), true);
    }
    for entry in &header.league {
        if entry.path != format!("league/{}.json", entry.pin) || !lower_hex(&entry.pin, 64) {
            return Ok(Other(
                "has an initial checkpoint naming a league snapshot outside league/<pin>.json"
                    .into(),
            ));
        }
        expected.insert("league".to_owned(), false);
        expected.insert(entry.path.clone(), true);
    }
    if let Some((path, _)) = found
        .iter()
        .find(|(path, file)| expected.get(path.as_str()) != Some(*file))
    {
        return Ok(Other(format!(
            "holds {path}, which its preparation does not write"
        )));
    }
    if let Some(path) = expected
        .keys()
        .find(|path| !found.contains_key(path.as_str()))
    {
        return Ok(Other(format!("has no {path}")));
    }
    for entry in &header.league {
        let snapshot: CheckpointHeader = match strict_json(&fs::read(b1.join(&entry.path))?) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                return Ok(Other(format!(
                    "holds a league snapshot that is not strict JSON ({error})"
                )))
            }
        };
        if snapshot.state_sha256 != entry.pin {
            return Ok(Other(format!(
                "holds {}, which differs from its pin",
                entry.path
            )));
        }
    }
    Ok(B1State::Prepared(Box::new(PreparedB1 {
        run_json,
        saved,
        initial_state: header.state_sha256,
    })))
}

/// How the lineage's first preparation stands, read under the lineage lock with
/// no writes (refinements 5 and 6). The table in PR2-REPORT.md lists every state.
pub(super) enum Settled {
    /// No committed host record and no B1: the next B1 preparation is the first.
    /// A provisional record, if any, never bound.
    Fresh,
    /// B1 is prepared, with no runner marker, by this machine, whose provisional
    /// record is uncommitted: commit it idempotently, then reopen.
    Uncommitted(Box<PreparedB1>),
    /// The committed host binds the lineage.
    Committed { host: String },
}

/// The first-preparation state table, without writes:
///
/// | committed | provisional | B1 | outcome |
/// |---|---|---|---|
/// | yes | any | any | `Committed` (B1 is classified by the caller where it matters) |
/// | no | any | absent | `Fresh` |
/// | no | this host | prepared, no marker | `Uncommitted` |
/// | no | other host | prepared | typed: rerun on that host, or the lead clears |
/// | no | none | prepared | typed: the lead clears |
/// | no | any | marker | typed: the lead clears |
/// | no | any | anything else, or unreadable | typed: the lead clears |
pub(super) fn settle_first_preparation(
    root: &Path,
    lineage: u64,
    machine: &str,
) -> ResultBox<Settled> {
    let run = m5_run_id(M5Phase::B1, lineage);
    let unreadable = |error: Box<dyn std::error::Error>| {
        refused(
            &run,
            None,
            &format!("has a host record that could not be read ({error})"),
            Recovery::LeadClears,
        )
    };
    if let Some(host) = recorded_prepare_host(root, lineage).map_err(unreadable)? {
        return Ok(Settled::Committed { host });
    }
    let provisional =
        read_host_record(&provisional_host_path(root, lineage), lineage).map_err(unreadable)?;
    match (
        classify_b1(root, &run, provisional.as_deref())?,
        provisional,
    ) {
        (B1State::Absent, _) => Ok(Settled::Fresh),
        (B1State::Prepared(prepared), Some(host)) if host == machine => {
            Ok(Settled::Uncommitted(prepared))
        }
        (B1State::Prepared(_), Some(host)) => Err(refused(
            &run,
            Some(host),
            "holds a prepared run.json",
            Recovery::RerunOnHost,
        )),
        (B1State::Prepared(_), None) => Err(refused(
            &run,
            None,
            "holds run.json but no host record",
            Recovery::LeadClears,
        )),
        (B1State::Marker, host) => Err(refused(
            &run,
            host,
            "holds a runner marker but no committed host record",
            Recovery::LeadClears,
        )),
        (B1State::Other(state), host) => Err(refused(&run, host, &state, Recovery::LeadClears)),
    }
}

/// A B1 preparation on the committed host reopens only a prepared B1 with no
/// runner marker; anything else is refused, typed, and left as it is.
fn check_reopen(root: &Path, run: &str, host: &str) -> ResultBox<Box<PreparedB1>> {
    match classify_b1(root, run, Some(host))? {
        B1State::Prepared(prepared) => Ok(prepared),
        B1State::Marker => Err(refused(
            run,
            Some(host.to_owned()),
            "holds a runner marker from an interrupted open",
            Recovery::SignedResume,
        )),
        B1State::Absent => Err(refused(
            run,
            Some(host.to_owned()),
            "is absent but its host record is committed",
            Recovery::LeadClears,
        )),
        B1State::Other(state) => Err(refused(
            run,
            Some(host.to_owned()),
            &state,
            Recovery::LeadClears,
        )),
    }
}

fn read_host_record(path: &Path, lineage: u64) -> ResultBox<Option<String>> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Record {
        schema: String,
        run_id: String,
        host: String,
    }
    if !path.try_exists()? {
        return Ok(None);
    }
    let record: Record = strict_json(&fs::read(path)?)?;
    if record.schema != PREPARE_HOST_SCHEMA
        || record.run_id != format!("{M5_NAMESPACE}/{}", m5_run_id(M5Phase::B1, lineage))
        || record.host.trim().is_empty()
    {
        return Err("invalid preparation host record".into());
    }
    Ok(Some(record.host))
}

/// The host the lineage's first preparation committed, outside every hash.
fn recorded_prepare_host(root: &Path, lineage: u64) -> ResultBox<Option<String>> {
    read_host_record(&prepare_host_path(root, lineage), lineage)
}

/// Syncs a directory and its parent where the platform has directory sync
/// (Windows has none), whoever created the directory.
fn sync_directory_and_parent(directory: &Path) -> ResultBox<()> {
    #[cfg(unix)]
    {
        fs::File::open(directory)?.sync_all()?;
        if let Some(parent) = directory.parent() {
            fs::File::open(parent)?.sync_all()?;
        }
    }
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

/// Staging names: process id and a process-wide counter.
fn stage_names(prefix: &str) -> impl Iterator<Item = String> + '_ {
    static STAGE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let pid = std::process::id();
    (0..64).map(move |_| {
        let n = STAGE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        format!(".{prefix}-{pid}-{n}.tmp")
    })
}

/// Writes and syncs `bytes` in a new file under the first free candidate name,
/// created exclusively: a leftover name, which may be a hard link to a published
/// record after a crash, is skipped and never truncated.
pub(super) fn stage_exclusive(
    directory: &Path,
    candidates: impl IntoIterator<Item = String>,
    bytes: &[u8],
) -> ResultBox<PathBuf> {
    for name in candidates {
        let path = directory.join(name);
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                std::io::Write::write_all(&mut file, bytes)?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Err("no free staging name for the preparation host record".into())
}

fn prepare_host_bytes(lineage: u64, host: &str) -> ResultBox<Vec<u8>> {
    let run_id = format!("{M5_NAMESPACE}/{}", m5_run_id(M5Phase::B1, lineage));
    Ok(serde_json::to_vec(
        &json!({"schema":PREPARE_HOST_SCHEMA,"run_id":run_id,"host":host}),
    )?)
}

/// Before the driver opens: the provisional record, which never binds and which
/// any later attempt, on any host, may replace.
pub(super) fn write_provisional_host(root: &Path, lineage: u64, host: &str) -> ResultBox<()> {
    let path = provisional_host_path(root, lineage);
    let directory = path.parent().ok_or("invalid preparation host path")?;
    fs::create_dir_all(directory)?;
    let stage = stage_exclusive(
        directory,
        stage_names("prepare-host"),
        &prepare_host_bytes(lineage, host)?,
    )?;
    fs::rename(&stage, &path)?;
    sync_directory_and_parent(directory)
}

/// Removes the launcher's own provisional record, if present; any other
/// failure is an error.
pub(super) fn discard_provisional_host(root: &Path, lineage: u64) -> ResultBox<()> {
    match fs::remove_file(provisional_host_path(root, lineage)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Commits the record with first-writer-wins semantics: an exclusively created,
/// synced staging file is hard-linked to the record's name, which fails if a
/// record exists, so no record is ever replaced. Then the directory and its
/// parent are synced. Returns the committed host, another writer's if it won.
pub(super) fn record_prepare_host(root: &Path, lineage: u64, host: &str) -> ResultBox<String> {
    let path = prepare_host_path(root, lineage);
    let directory = path.parent().ok_or("invalid preparation host path")?;
    fs::create_dir_all(directory)?;
    let stage = stage_exclusive(
        directory,
        stage_names("prepare-host"),
        &prepare_host_bytes(lineage, host)?,
    )?;
    let linked = fs::hard_link(&stage, &path);
    fs::remove_file(&stage)?;
    match linked {
        Ok(()) => {
            sync_directory_and_parent(directory)?;
            Ok(host.to_owned())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(recorded_prepare_host(root, lineage)?
                .ok_or("the preparation host record vanished")?)
        }
        Err(error) => Err(error.into()),
    }
}

/// The lineage lock: an OS lock on a file under ROOT/m5-timing, taken first by
/// every M5 launch of the lineage and held until it returns, so all validation,
/// every read of B1 and the host records, and every write happen under it.
pub(super) fn lock_preparation(root: &Path, lineage: u64) -> ResultBox<fs::File> {
    let directory = root.join("m5-timing");
    fs::create_dir_all(&directory)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join(format!("prepare-{}.lock", m5_run_id(M5Phase::B1, lineage))))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err("another launch of this lineage is running".into())
        }
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Ruling 3, refinement 3: the authorized host is the host the lineage's first
/// preparation committed. PR2 refuses any host change. None before that commit.
pub(super) fn authorized_host(root: &Path, lineage: u64) -> ResultBox<Option<String>> {
    recorded_prepare_host(root, lineage)
}

/// P1's pin and config digest and the census pin, read once per launch.
pub(super) struct SharedPins {
    pin: PilotPin,
    pilot_config_sha256: String,
    baseline: CensusBaselinePin,
}

impl SharedPins {
    pub(super) fn read(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<Self> {
        let (pin, pilot_config_sha256) = p1(inputs, admitted)?;
        Ok(Self {
            pin,
            pilot_config_sha256,
            baseline: census(inputs, admitted)?,
        })
    }
}

/// One phase configuration from fresh reads of the shared pins (tests; the
/// launch path reads them once and calls `config_with`).
#[cfg(test)]
pub(super) fn config(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    run: &str,
    open_intent: OpenIntent,
) -> ResultBox<RunConfig> {
    let shared = SharedPins::read(inputs, admitted)?;
    config_with(args, inputs, admitted, run, open_intent, &shared)
}

fn config_with(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    run: &str,
    open_intent: OpenIntent,
    shared: &SharedPins,
) -> ResultBox<RunConfig> {
    let (_, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    // Refinement 4, before anything is written and before any receipt.
    let authorized = authorized_host(&args.root, lineage)?;
    refuse_host_text(
        admitted,
        &[
            admitted.machine_host.as_str(),
            authorized.as_deref().unwrap_or(""),
        ],
    )?;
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
        pilot_config_sha256: shared.pilot_config_sha256.clone(),
        gate_config_sha256: None,
        sizing,
        lineage,
    };
    let mut cfg = RunConfig::m5_admitted(
        args.root.join(run),
        run,
        shared.pin.clone(),
        binding,
        shared.baseline.clone(),
    )?;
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
    let bytes = file.read()?;
    refuse_host_bytes(
        "the archived initial checkpoint",
        &bytes,
        &admitted.machine_host,
    )?;
    let (checkpoint, _, _) = load_checkpoint_read_only_bytes_v1(&bytes, &admitted.tables.table)?;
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
    let inputs: M5Inputs = strict_json(&fs::read(&args.inputs)?)?;
    let admitted = admit(&inputs)?;
    match args.mode {
        Mode::Smoke => smoke(args, &inputs, admitted, pilots, output),
        Mode::M5 => execute(args, &inputs, admitted, pilots, output),
        Mode::D8 => Err("the D8 launcher takes D8 inputs".into()),
    }
}

/// `verify_run` on one strict read of run.json (refinement 5).
fn verify_m5_run(config: &RunConfig, entry: &Value) -> ResultBox<RunConfig> {
    let bytes = fs::read(config.root.join("run.json"))?;
    strict_json::<Value>(&bytes)?;
    verify_run_bytes(config, entry, &bytes)
}

/// Run.json bytes that a receipt hashes pass the strict reader and the host
/// scan for this machine and the lineage's host first (refinement 6).
fn check_receipt_bytes(bytes: &[u8], hosts: &[&str]) -> ResultBox<()> {
    strict_json::<Value>(bytes)?;
    for host in hosts {
        refuse_host_bytes("run.json", bytes, host)?;
    }
    Ok(())
}

/// Everything a launch decides read-only (refinement 6). Only `apply` writes.
struct Plan {
    _lineage_lock: fs::File,
    lineage: u64,
    builder_run: String,
    /// Commit this machine's host record after the driver closes.
    commit_host: bool,
    /// B1's first preparation: write a provisional record, open fresh, commit.
    first_preparation: bool,
    is_builder: bool,
    config: RunConfig,
    /// K1 preparation: the predecessor B1, opened with its verified plan.
    predecessor: Option<RunConfig>,
    entry: Option<Value>,
    tripwire: Value,
    init: u64,
    archived: Option<Checkpoint>,
}

pub(super) fn execute(
    args: &Args,
    inputs: &M5Inputs,
    admitted: Admitted,
    pilots: &dyn PilotProvider,
    output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let plan = plan(args, inputs, &admitted)?;
    apply(plan, args, inputs, &admitted, pilots, output)
}

/// Refinement 6, plan: takes the lineage lock, then runs every check that can
/// refuse, the driver's comparisons included, and writes nothing.
fn plan(args: &Args, inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<Plan> {
    let run = args.run.as_str();
    let (phase, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    if phase == M5Phase::K2 {
        return Err(
            "K2 waits for the certified gate pin (Gate 5); this launcher admits B1 and K1".into(),
        );
    }
    let lineage_lock = lock_preparation(&args.root, lineage)?;
    let machine = admitted.machine_host.as_str();
    let builder_run = m5_run_id(M5Phase::B1, lineage);
    let b1_prepare = args.prepare && phase == M5Phase::B1;
    let settled = settle_first_preparation(&args.root, lineage, machine)?;
    // The lineage runs only on the host its first preparation committed, or will
    // commit: an uncommitted B1 prepared here commits after it reopens.
    let authorized = match &settled {
        Settled::Committed { host } => Some(host.clone()),
        Settled::Uncommitted(_) if b1_prepare => Some(machine.to_owned()),
        Settled::Uncommitted(_) => {
            return Err(refused(
                &builder_run,
                Some(machine.to_owned()),
                "holds a prepared run.json",
                Recovery::RerunOnHost,
            ))
        }
        Settled::Fresh => None,
    };
    if let Some((seq, _)) = &args.resume {
        usize::try_from(*seq)
            .ok()
            .and_then(|seq| seq.checked_sub(1))
            .and_then(|index| admitted.entries.get(index))
            .filter(|entry| entry["kind"] == "resume")
            .ok_or("the resume entry is absent from the pinned manifest")?;
        // Refinement 2: an M5 resume's host-loss evidence lives in its signed sidecar,
        // which names the recorded host; PR2 refuses any other host.
        let host = read_host_sidecar(admitted, *seq)?
            .ok_or("an M5 resume needs its signed host sidecar with the host-loss evidence")?;
        if authorized.as_deref() != Some(host.as_str()) {
            return Err(refused(
                &builder_run,
                authorized.clone(),
                "has a resume sidecar naming another host",
                Recovery::AuthorizedElsewhere,
            ));
        }
    }
    match &authorized {
        Some(host) if host != machine => {
            return Err(refused(
                &builder_run,
                Some(host.clone()),
                "is bound to a host other than this machine",
                Recovery::AuthorizedElsewhere,
            ));
        }
        None if !b1_prepare => return Err("the lineage has no recorded preparation host".into()),
        _ => {}
    }
    // A B1 preparation after the first reopens a prepared B1 idempotently and
    // emits the receipt again; any other B1 state is refused and left as it is.
    let first_preparation = b1_prepare && matches!(settled, Settled::Fresh);
    // Apply commits the host record for a first preparation, or for a B1 that
    // this machine prepared and never committed.
    let commit_host = first_preparation || matches!(settled, Settled::Uncommitted(_));
    let reopened = match settled {
        Settled::Uncommitted(prepared) if b1_prepare => Some(prepared),
        Settled::Committed { .. } if b1_prepare => {
            Some(check_reopen(&args.root, &builder_run, machine)?)
        }
        _ => None,
    };
    let intent = if args.prepare && reopened.is_none() {
        OpenIntent::PrepareFresh
    } else {
        OpenIntent::Run
    };
    let shared = SharedPins::read(inputs, admitted)?;
    let config = config_with(args, inputs, admitted, run, intent, &shared)?;
    let entry = training_entry(&admitted.entries, run)?.cloned();
    if args.prepare {
        if entry.is_some() || inputs.manifest_prefix_sha256 != inputs.manifest.sha256 {
            return Err(
                "prepare requires the exact manifest prefix before this run's entry".into(),
            );
        }
    } else {
        verify_m5_run(&config, entry.as_ref().ok_or("missing training_run entry")?)?;
    }
    config.preflight_open()?;
    let tripwire = serde_json::to_value(&config.tripwire)?;
    let is_builder = phase == M5Phase::B1;
    let builder_config = if is_builder {
        config.clone()
    } else {
        let builder_args = Args {
            run: builder_run.clone(),
            resume: None,
            ..args.clone()
        };
        config_with(
            &builder_args,
            inputs,
            admitted,
            &builder_run,
            OpenIntent::ReadCompletedBuilder,
            &shared,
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
    let archived = archived_checkpoint(inputs, admitted)?;
    let rows = &admitted.tables.rows;
    let expected_initial = match &archived {
        None => {
            let state = TrainingDriver::initial_state_sha256(&builder_config, rows, init)?;
            if state != inputs.initial_state_sha256 {
                return Err("initial checkpoint state sha256 mismatch".into());
            }
            state
        }
        Some(source) => TrainingDriver::initial_state_sha256_from_checkpoint(
            &builder_config,
            rows,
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
    // A reopen makes the driver's own comparisons here, read-only: the saved
    // plan (worker count included), checkpoint 0, and the receipt's run.json.
    if let Some(prepared) = &reopened {
        config.check_saved_plan(&prepared.saved)?;
        if prepared.initial_state != expected_initial {
            return Err("stored builder initial checkpoint state sha256 mismatch".into());
        }
        check_receipt_bytes(&prepared.run_json, &[machine])?;
    }
    // K1 preparation: the predecessor's entry, verified run.json and completed
    // state, all before any write.
    let predecessor = if args.prepare && !is_builder {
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
        let saved = verify_m5_run(&previous, builder_entry)?;
        let previous = predecessor_plan(previous, saved);
        previous.preflight_open()?;
        Some(previous)
    } else {
        None
    };
    Ok(Plan {
        _lineage_lock: lineage_lock,
        lineage,
        builder_run,
        first_preparation,
        commit_host,
        is_builder,
        config,
        predecessor,
        entry,
        tripwire,
        init,
        archived,
    })
}

/// Refinement 6, apply: the only step that writes. Driver work first; then
/// the host record commits and the launcher's own provisional record goes.
fn apply(
    plan: Plan,
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let Plan {
        _lineage_lock,
        lineage,
        builder_run,
        commit_host,
        first_preparation,
        is_builder,
        config,
        predecessor,
        entry,
        tripwire,
        init,
        archived,
    } = plan;
    let machine = admitted.machine_host.as_str();
    let run = args.run.as_str();
    let root = config.root.clone();
    let rows = admitted.tables.rows.clone();
    // Refinements 2 and 3: B1's first preparation writes a provisional record,
    // which never binds, before the driver opens; it commits only after the
    // driver has published B1 and released it.
    if first_preparation {
        write_provisional_host(&args.root, lineage, machine)?;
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
    let opened = (|| -> ResultBox<TrainingDriver> {
        Ok(if is_builder {
            open_builder(config)?
        } else if let Some(previous) = predecessor {
            let builder = open_builder(previous)?;
            TrainingDriver::start_pick_phase(&builder, config)?
        } else {
            TrainingDriver::open_existing_pick_phase(config, rows.clone())?
        })
    })();
    let mut driver = match opened {
        Ok(driver) => driver,
        Err(error) => {
            // A refused open removes the provisional record only when B1 was
            // never created; otherwise the record names the host for recovery.
            if first_preparation
                && matches!(fs::symlink_metadata(&root), Err(lookup) if lookup.kind() == std::io::ErrorKind::NotFound)
            {
                discard_provisional_host(&args.root, lineage)?;
            }
            return Err(error);
        }
    };
    let run_id = format!("{M5_NAMESPACE}/{run}");
    let run_path = root.join("run.json");
    if args.prepare {
        if driver.next_update() != 0 {
            return Err("prepare requires checkpoint 0".into());
        }
        let state = driver.checkpoint_state_sha256().to_owned();
        // Closing the driver removes its runner marker, so a crash from here on
        // leaves a prepared B1 that recovers without proof.
        drop(driver);
        let run_json = fs::read(&run_path)?;
        check_receipt_bytes(&run_json, &[machine])?;
        if commit_host && record_prepare_host(&args.root, lineage, machine)? != machine {
            return Err(refused(
                &builder_run,
                authorized_host(&args.root, lineage)?,
                "was committed by another host",
                Recovery::AuthorizedElsewhere,
            ));
        }
        discard_provisional_host(&args.root, lineage)?;
        output(
            json!({"event":"exit","status":"prepared","run_id":run_id,"update":0,"checkpoint_state_sha256":state,"stop_kind":null,"run_json_sha256":sha256_hex(&run_json),"tripwire":tripwire,"prefix_sha256":inputs.manifest_prefix_sha256}),
        )?;
        Ok(true)
    } else {
        discard_provisional_host(&args.root, lineage)?;
        // Bind the entry to the record while this process holds runner.lock, on
        // one read of run.json.
        let bytes = fs::read(&run_path)?;
        let persisted: RunConfig = strict_json(&bytes)?;
        verify_run_bytes(
            &RunConfig { root, ..persisted },
            entry.as_ref().ok_or("missing training_run entry")?,
            &bytes,
        )?;
        advance(&mut driver, &run_id, &admitted.tables.pool, pilots, output)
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
        || inputs.baseline.is_some()
        || inputs.initial_checkpoint.is_some()
        || args.resume.is_some()
    {
        return Err("the smoke takes no pilot, census, checkpoint or resume".into());
    }
    refuse_host_text(&admitted, &[admitted.machine_host.as_str()])?;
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
