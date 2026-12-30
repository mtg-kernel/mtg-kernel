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
//! Ruling 3 with refinements 1 to 3 (PR4 adds replacement hosts): the authorized
//! host of lineage `n` is the host named by the latest lead-signed host sidecar of
//! one of its resume entries, else the host its first preparation committed in
//! `m5-timing/prepare-host-b<n>.json` under ROOT, outside every hash. That
//! preparation writes a provisional record (which never binds) after its
//! read-only checks, and commits it, first writer wins, only once the driver has
//! opened and holds runner.lock. A sidecar's signed note binds exactly one
//! destination host in its fixed `Destination host: <host>` line, which must
//! equal the sidecar's `host`; hosts named anywhere else in the note authorize
//! nothing (refinement 2). Every preparation, run and resume compares this
//! machine's own name with the authorized host, and a resume's sidecar must name
//! it. One resolver decides the authorized host at every site
//! (`resolve_authorized_host`, round B2): once a host is committed, each resume
//! entry of the lineage needs its valid sidecar, and one without is refused,
//! never skipped. A replacement keeps the platform, binary and worker count
//! `run.json` records. No manifest entry names a host, so none enters a hashed
//! byte, and changing only a sidecar's host changes no pin or receipt.

use super::d9::{D9Binding, SupervisedD9Pilot};

// PR4: D12's ring and the dose-m5 read stages, which reuse this module's
// admission, pins and pilots.
#[path = "calibrate.rs"]
pub(super) mod calibrate;
#[path = "reads.rs"]
pub(super) mod reads;
use super::{
    advance, predecessor_plan, refuse_host_bytes, set_table_metadata, strict_json,
    valid_lead_branch, value_names_host, verify_run_bytes, Args, Baseline, Mode, Pinned, ResultBox,
    TablePins, Tables,
};
pub(super) use calibrate::calibration_run_number;
use mtg_kernel::cube_pilot_adapter_v1::{D9ExportV1, D9PilotConfig};
use mtg_kernel::cube_pod_runner_v1::{seed, PodPins, SeedPart, DEFAULT_WATCHDOG_SECONDS};
use mtg_kernel::cube_read_plan_v1::{sha256_hex, verify_m5_panel_pin};
use mtg_kernel::cube_seat_v1::{GamePilot, HandRule};
use mtg_kernel::cube_training_driver_v1::{
    load_checkpoint_read_only_bytes_v1, m5_panel_digest, m5_pilot_config_sha256, m5_run_id,
    m5_run_phase, verify_m5_manifest_bytes, CensusBaselinePin, CensusEvidence, Checkpoint,
    ContinuationError, M5Phase, M5RunBinding, M5Sizing, OpenIntent, PilotPin, PilotProvider,
    ResumeAuthorization, RunConfig, TrainingDriver, TrainingDriverError, M4_SMOKE_NAMESPACE,
    M5_CENSUS_DRAFTED_BLOCKS, M5_CENSUS_DRAFTED_GAMES, M5_NAMESPACE,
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
    /// PR4, read stages only: the countersigned A6 declaration the dose-m5
    /// set manifests name by `declaration_sha256`.
    #[serde(default)]
    read_declaration: Option<Pinned>,
    /// PR4, read stages only: the dealer pool and constants documents, when
    /// the plans pin them (`inputs.pool_sha256`, `inputs.constants_sha256`).
    #[serde(default)]
    read_pool: Option<Pinned>,
    #[serde(default)]
    read_constants: Option<Pinned>,
    /// PR5 (rulings Q2): the other pilots' inputs by manifest role
    /// (`gate`), each its canonical `D9PilotConfig` and, for play, its certified
    /// export. Inputs never admit a pilot: only its `m5_pilot` entry does, and
    /// no binding hashes this file, so adding an entry here changes no run's
    /// binding or resume check.
    #[serde(default)]
    pilots: BTreeMap<String, RoleInputs>,
}

/// PR5 (rulings Q2): one role's inputs in M5-INPUTS.json's `pilots` map.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RoleInputs {
    config: Pinned,
    #[serde(default)]
    export: Option<Pinned>,
}

/// PR5: the roles the `pilots` map may name (P1 keeps its own fields).
const INPUT_PILOT_ROLES: [&str; 1] = ["gate"];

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

impl Admitted {
    /// Tests: the D15 ordered pool admission loaded.
    #[cfg(test)]
    pub(super) fn pool(&self) -> &mtg_kernel::cube_draft_v1::CubePool {
        &self.tables.pool
    }

    /// Tests: the model card rows admission loaded (PR5 round 2: the driver
    /// trains the short lineage on the launcher's own configs with them).
    #[cfg(test)]
    pub(super) fn rows(&self) -> Arc<mtg_kernel::cube_draft_build_v1::model::ModelCardRowsV1> {
        self.tables.rows.clone()
    }

    /// The admitted manifest's entries and sidecar directory, for the one
    /// resolver of the authorized host (round B2).
    pub(super) fn pinned(&self) -> ManifestView<'_> {
        (&self.manifest_dir, &self.entries)
    }
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn platform() -> String {
    format!("{}-{}", env::consts::ARCH, env::consts::OS)
}

pub(super) fn unique<'a>(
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
    /// Test builds only: the D9 attempt worker command that M5's checkpoint
    /// pilots loaded on this thread start, in place of this executable (a test
    /// binary is no launcher). PR3 carry-over: a stable fake worker.
    #[allow(clippy::type_complexity)]
    pub(super) static TEST_D9_WORKER: std::cell::RefCell<
        Option<Arc<dyn Fn() -> std::process::Command + Send + Sync>>,
    > = const { std::cell::RefCell::new(None) };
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

/// A host name the host scan cannot protect (refinement 7, 15:49Z): shorter
/// than 3 characters, or made only of hex digits, so it could match inside a
/// digest the driver writes. Refused, typed, before any write.
#[derive(Debug)]
pub(super) struct UnsafeHostName {
    pub(super) host: String,
}

impl std::fmt::Display for UnsafeHostName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "host name {:?} is shorter than 3 characters or only hex digits, so the host scan cannot keep it out of hashed bytes; M5 refuses it (rename the host, or have the lead record another)",
            self.host
        )
    }
}

impl std::error::Error for UnsafeHostName {}

/// Refuses a current or authorized host name the host scan cannot protect.
pub(super) fn check_host_name(host: &str) -> ResultBox<()> {
    let host = host.trim();
    if host.chars().count() < 3 || host.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(Box::new(UnsafeHostName {
            host: host.to_owned(),
        }));
    }
    Ok(())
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
    // Round B2: by its own metadata first (a link, a folder or a FIFO is refused).
    let bytes = crate::read_regular(&manifest_dir.join(note)).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            format!("the signed note {note} is absent: {error}")
        } else {
            format!("the signed note {note} cannot be read: {error}")
        }
    })?;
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
fn bound_note_of<'a>(notes: &'a BTreeMap<u64, Vec<u8>>, entry: &Value) -> ResultBox<&'a [u8]> {
    let seq = entry["seq"].as_u64().ok_or("manifest entry has no seq")?;
    Ok(notes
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
    // PR5 (rulings Q2): the pilots map names only the declared roles.
    if let Some(role) = inputs
        .pilots
        .keys()
        .find(|role| !INPUT_PILOT_ROLES.contains(&role.as_str()))
    {
        return Err(format!("M5-INPUTS.json's pilots map names an unknown role {role:?}").into());
    }
    // Refinement 4: every input whose digest reaches hashed bytes is scanned for
    // this machine's name on its one read, before anything is written.
    let machine = machine_host()?;
    check_host_name(&machine)?;
    let build_bytes = inputs.build_record.read()?;
    refuse_host_bytes("the build record", &build_bytes, &machine)?;
    // Round 23 (class B): the build record's contract is its raw-file digest.
    // `inputs.build_record.sha256` pins the exact bytes, and the m5_build
    // entry binds that digest; no canonical re-encoding is required, and any
    // encoding of the same record is a different, separately pinned file.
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
    let manifest_dir = inputs
        .manifest
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let (entries, notes) = admit_manifest_bytes(&manifest, &manifest_dir, &|what, bytes| {
        refuse_host_bytes(what, bytes, &machine)
    })?;
    let record = inputs.build_record.sha256.as_str();
    let build_entry = unique(&entries, "m5_build", |e| e["build_record_sha256"] == record)?
        .ok_or("M5-MANIFEST.md does not pin this build record")?;
    let files_pin_record = build_entry["files"]
        .as_object()
        .is_some_and(|files| files.values().any(|digest| digest.as_str() == Some(record)));
    if build_entry["platform"] != platform().as_str() || !files_pin_record {
        return Err("the build entry's platform or files differ".into());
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

/// Each hashed entry's signed note by the entry's seq, read and digest-checked.
pub(super) type SignedNotes = BTreeMap<u64, Vec<u8>>;

/// The admitted M5-MANIFEST.md as a pure function of its bytes and folder
/// (round A3 item 3: the conformance suite runs exactly this against
/// `read_sets.py`): LF bytes; canonical typed entries (`verify_m5_manifest_bytes`,
/// its panel rules included); `d11_signed` first with a valid lead branch; no
/// host and no resume free text; and each bound note at its fixed name,
/// digest-checked and scanned by `scan`.
pub(super) fn admit_manifest_bytes(
    manifest: &[u8],
    manifest_dir: &Path,
    scan: &dyn Fn(&str, &[u8]) -> ResultBox<()>,
) -> ResultBox<(Vec<Value>, SignedNotes)> {
    // Prefix digests are over the committed LF bytes.
    if !manifest.ends_with(b"\n") || manifest.contains(&b'\r') {
        return Err("M5-MANIFEST.md must use LF line endings and end with LF".into());
    }
    // Refinement 3: host-free by construction, canonical entries only.
    let entries = verify_m5_manifest_bytes(manifest)?;
    if entries[0]["kind"] != "d11_signed"
        || !entries[0]["lead_branch"]
            .as_str()
            .is_some_and(valid_lead_branch)
    {
        return Err("M5-MANIFEST.md must begin with d11_signed and a valid lead_branch".into());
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
            let bytes = read_signed_note(entry, manifest_dir)?;
            scan("a signed note", &bytes)?;
            notes.insert(seq, bytes);
        }
    }
    // PR5 (rulings Q1): Gate 5's gate entry is lead-signed (its K2 launch
    // authorization); an entry whose signature does not hold is refused here,
    // never read as Gate 5 absent.
    for entry in entries
        .iter()
        .filter(|e| e["kind"] == "m5_pilot" && e["role"] == "gate")
    {
        check_lead_signature(entry, "signature_line", bound_note_of(&notes, entry)?)?;
    }
    Ok((entries, notes))
}

/// D11.2 Gate 2: the census the manifest authorizes for this build record and fence.
fn census(
    inputs: &M5Inputs,
    admitted: &Admitted,
) -> ResultBox<(CensusBaselinePin, CensusEvidence)> {
    let baseline = inputs
        .baseline
        .as_ref()
        .ok_or("M5 needs the Gate 2 census evidence (D11.6 item 5)")?;
    let pin = serde_json::to_value(&baseline.pin)?;
    let entry = unique(&admitted.entries, "m5_census", |e| e["census"] == pin)?
        .ok_or("M5-MANIFEST.md does not authorize this census baseline")?;
    census_entry_admits(entry)?;
    let evidence = baseline
        .pin
        .verify_m5(
            &baseline.files(),
            &inputs.build_record.sha256,
            &inputs.fence.sha256,
            &mut |what, bytes| {
                refuse_host_bytes(what, bytes, &admitted.machine_host)
                    .map_err(|error| TrainingDriverError::Invalid(error.to_string()))
            },
        )
        .map_err(|error| external("the census baseline", error.into()))?;
    Ok((baseline.pin.clone(), evidence))
}

/// Gate 2's census entry: a drafted census of 15 blocks and 200,004 games
/// with an accepted summary (round A3 item 3: the conformance suite runs it).
pub(super) fn census_entry_admits(entry: &Value) -> ResultBox<()> {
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
    Ok(())
}

/// Gate 3 and ruling 2: P1's certified pin, its exact `D9PilotConfig` digest and
/// the config itself, which the driver passes to every checkpoint load.
/// Gate 3: the manifest's one P1 entry (a second or none is refused), the check
/// every M5 launch and every read binding makes (PR5 round 3 item 3: a gate read
/// too).
pub(super) fn p1_entry(entries: &[Value]) -> ResultBox<&Value> {
    Ok(unique(entries, "m5_pilot", |e| e["role"] == "p1")?
        .ok_or("M5-MANIFEST.md has no certified P1 pin (Gate 3)")?)
}

fn p1(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<(PilotPin, String, D9PilotConfig)> {
    let entry = p1_entry(&admitted.entries)?;
    let pin: PilotPin = serde_json::from_value(entry["pin"].clone())?;
    let file = inputs
        .pilot_config
        .as_ref()
        .ok_or("M5 needs P1's D9PilotConfig")?;
    let bytes = file
        .read()
        .map_err(|error| external("P1's D9PilotConfig", error))?;
    refuse_host_bytes("P1's D9PilotConfig", &bytes, &admitted.machine_host)?;
    let digest = m5_pilot_config_sha256(&bytes, &pin)?;
    if entry["config_sha256"] != digest.as_str() {
        return Err("P1's D9PilotConfig differs from its manifest entry".into());
    }
    Ok((pin, digest, strict_json(&bytes)?))
}

/// PR5 (rulings Q1, Q2): a signed-off pilot's admitted pins, as `p1` gives
/// P1's: the entry's seven-field pin, its config digest and the config itself.
#[derive(Clone)]
pub(super) struct RolePins {
    pub(super) pin: PilotPin,
    pub(super) config_sha256: String,
    pub(super) config: D9PilotConfig,
}

/// Gate 5 (D11:86; rulings Q1, Q2): the gate's pins, when M5-MANIFEST.md has its
/// signed entry (admission checked the signature); `None` when it has none.
/// The manifest is the authority: an entry without its `pilots.gate.config`
/// input, or with one that differs, is refused here, which only gate work
/// reads.
fn gate(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<Option<RolePins>> {
    let Some(entry) = unique(&admitted.entries, "m5_pilot", |e| e["role"] == "gate")? else {
        return Ok(None);
    };
    let pin: PilotPin = serde_json::from_value(entry["pin"].clone())?;
    let file =
        inputs.pilots.get("gate").map(|role| &role.config).ok_or(
            "gate work needs the gate's D9PilotConfig (M5-INPUTS.json pilots.gate.config)",
        )?;
    let bytes = file.read()?;
    refuse_host_bytes("the gate's D9PilotConfig", &bytes, &admitted.machine_host)?;
    let digest = m5_pilot_config_sha256(&bytes, &pin)?;
    if entry["config_sha256"] != digest.as_str() {
        return Err("the gate's D9PilotConfig differs from its manifest entry".into());
    }
    Ok(Some(RolePins {
        pin,
        config_sha256: digest,
        config: strict_json(&bytes)?,
    }))
}

/// PR3: P1's certified export binding, when given. M2's loader must load
/// exactly the certified pin from it under the certified config (ruling 2).
/// Like P1's config, the pinned bytes are host-scanned before they are parsed,
/// since the export's model paths are host-local (Astra on f8c8564d8). The
/// export is an admitted input, so any failure is external (refinement 8).
pub(super) fn p1_export(
    inputs: &M5Inputs,
    admitted: &Admitted,
    config: D9PilotConfig,
) -> ResultBox<Option<D9Binding>> {
    pilot_export(
        inputs.pilot_export.as_ref(),
        "P1's certified export",
        admitted,
        config,
    )
}

/// PR5: the gate's certified export (`pilots.gate.export`), certified as P1's.
pub(super) fn gate_export(
    inputs: &M5Inputs,
    admitted: &Admitted,
    config: D9PilotConfig,
) -> ResultBox<Option<D9Binding>> {
    let file = inputs
        .pilots
        .get("gate")
        .and_then(|role| role.export.as_ref());
    pilot_export(file, "the gate's certified export", admitted, config)
}

fn pilot_export(
    file: Option<&Pinned>,
    what: &str,
    admitted: &Admitted,
    config: D9PilotConfig,
) -> ResultBox<Option<D9Binding>> {
    let Some(file) = file else {
        return Ok(None);
    };
    let certify = || -> ResultBox<D9Binding> {
        let bytes = file.read()?;
        refuse_host_bytes(what, &bytes, &admitted.machine_host)?;
        let export: D9ExportV1 = strict_json(&bytes)?;
        Ok(D9Binding::certify(config, export)?)
    };
    certify().map(Some).map_err(|error| external(what, error))
}

/// M5's checkpoint pilot is P1's certified export, played in supervised D9
/// workers. Uniform play goes to the launcher's provider, as does a checkpoint
/// load without a certified export (which `m5-run` admission already refuses);
/// that provider refuses checkpoint pilots.
pub(super) struct M5Pilots<'a> {
    pub(super) base: &'a dyn PilotProvider,
    /// The certified export the run plays: P1's, or the gate's in K2 (PR5).
    pub(super) bound: Option<D9Binding>,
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
        let Some(binding) = &self.bound else {
            return self.base.load_checkpoint(pin, config);
        };
        binding.check_load(pin, config)?;
        #[allow(unused_mut)]
        let mut pilot = SupervisedD9Pilot::new(
            Duration::from_secs(DEFAULT_WATCHDOG_SECONDS),
            binding.clone(),
            HandRule::Legacy,
        );
        #[cfg(test)]
        if let Some(command) = TEST_D9_WORKER.with(|worker| worker.borrow().clone()) {
            pilot.worker_command = Some(Box::new(move || command()));
        }
        Ok(Arc::new(pilot))
    }
}

/// The lineage's Q8 sizes, checkpoint-0 state and any recorded checkpoint 0.
fn lineage_plan(
    admitted: &Admitted,
    lineage: u64,
) -> ResultBox<(M5Sizing, String, Option<String>)> {
    lineage_plan_of(&admitted.entries, &admitted.notes, lineage)
}

/// [`lineage_plan`] as a pure function of the admitted entries and their
/// signed notes (round A3 item 3: the conformance suite runs it).
pub(super) fn lineage_plan_of(
    entries: &[Value],
    notes: &BTreeMap<u64, Vec<u8>>,
    lineage: u64,
) -> ResultBox<(M5Sizing, String, Option<String>)> {
    let sizing =
        unique(entries, "m5_sizing", |_| true)?.ok_or("M5-MANIFEST.md has no Gate 4 Q8 record")?;
    // D11.4 cases B2 and C: a flagged record needs the lead's launch authorization.
    let q8 = |entry: &Value| -> ResultBox<M5Sizing> {
        let (sizing, needs_sign_off) = M5Sizing::from_q8_record(&entry["q8"])?;
        if needs_sign_off {
            if entry.get("lead_authorization").is_none() {
                return Err(
                    "the Q8 record needs the research lead's lead_authorization line".into(),
                );
            }
            check_lead_signature(entry, "lead_authorization", bound_note_of(notes, entry)?)?;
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
    let restart = unique(entries, "restart", |e| e["lineage"] == lineage)?
        .ok_or_else(|| format!("restart lineage {lineage} has no restart entry"))?;
    check_lead_signature(restart, "signature_line", bound_note_of(notes, restart)?)?;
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

/// Refinement 2: the fixed field of a sidecar's signed note that binds its one
/// destination host.
pub(super) const DESTINATION_FIELD: &str = "Destination host: ";

/// Refinement 2: the note binds exactly one destination host, in one complete
/// line `Destination host: <host>`. None, or more than one, is refused; hosts
/// named anywhere else in the note are not destinations.
fn destination_host(note: &[u8]) -> ResultBox<String> {
    let text = std::str::from_utf8(note)?;
    let mut lines = text
        .lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter_map(|line| line.strip_prefix(DESTINATION_FIELD));
    let first = lines
        .next()
        .ok_or("the host sidecar's note binds no destination host")?;
    if lines.next().is_some() {
        return Err("the host sidecar's note binds more than one destination host".into());
    }
    Ok(first.trim().to_owned())
}

/// A resume's signed, unhashed host sidecar: it carries the boot or claim
/// evidence, passes D0's note rule (which reads the note once and checks the line
/// in those bytes), and names its host, which its note binds as the one
/// destination (refinement 2). The caller compares it with the lineage's
/// authorized host.
pub(super) fn read_host_sidecar(admitted: &Admitted, seq: u64) -> ResultBox<Option<String>> {
    read_host_sidecar_in(&admitted.manifest_dir, seq)
}

/// [`read_host_sidecar`] beside the manifest at `manifest_dir`.
pub(super) fn read_host_sidecar_in(manifest_dir: &Path, seq: u64) -> ResultBox<Option<String>> {
    let path = host_sidecar_path(manifest_dir, seq);
    // Round B2: present by its own metadata (a dangling link is not absent),
    // and read only as a regular file.
    match fs::symlink_metadata(&path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
        Ok(_) => {}
    }
    let sidecar: Value = strict_json(&crate::read_regular(&path)?)?;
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
    let note = read_signed_note(&sidecar, manifest_dir)?;
    check_lead_signature(&sidecar, "signature_line", &note)?;
    if destination_host(&note)? != host.trim() {
        return Err(format!(
            "the host sidecar of resume entry {seq} names a host its note does not bind as the destination"
        )
        .into());
    }
    Ok(Some(host.to_owned()))
}

/// The pinned manifest's entries and the directory of their host sidecars:
/// what [`resolve_authorized_host`] reads.
pub(super) type ManifestView<'a> = (&'a Path, &'a [Value]);

/// The admitted input a resolution failure names (round B2).
const SIDECARS: &str = "the pinned manifest's resume host sidecars";

/// Ruling 3 with refinements 1 to 3 (PR4), round B2 (Neon findings 1 and 2):
/// the one resolver of a lineage's authorized host, which every site that
/// decides it calls (the report's table). `committed` is the host the
/// lineage's first preparation committed: None before that commit, and then
/// no host is authorized. After it, the authorized host is the host of the
/// latest lead-signed host sidecar of the lineage's resume entries in the
/// pinned manifest, else `committed`. A resume entry belongs to lineage `n` by
/// its run ID (`m5-train/b<n>`, `k1r<n>`, ...). Once a host is committed, every
/// resume entry of the lineage needs its valid sidecar: one without is refused,
/// never skipped, so an earlier host is never authorized past it.
pub(super) fn resolve_authorized_host(
    (manifest_dir, entries): ManifestView<'_>,
    lineage: u64,
    committed: Option<String>,
) -> ResultBox<Option<String>> {
    let Some(mut authorized) = committed else {
        return Ok(None);
    };
    let prefix = format!("{M5_NAMESPACE}/");
    for entry in entries.iter().filter(|entry| entry["kind"] == "resume") {
        let belongs = entry["run_id"]
            .as_str()
            .and_then(|id| id.strip_prefix(&prefix))
            .and_then(m5_run_phase)
            .is_some_and(|(_, n)| n == lineage);
        if !belongs {
            continue;
        }
        let seq = entry["seq"].as_u64().ok_or("manifest entry has no seq")?;
        let host = read_host_sidecar_in(manifest_dir, seq)?.ok_or_else(|| {
            format!(
                "resume entry {seq} of lineage {lineage} needs its signed host sidecar: once a lineage's host is committed, each of its resume entries needs one"
            )
        })?;
        check_host_name(&host)?;
        authorized = host;
    }
    Ok(Some(authorized))
}

/// The pinned manifest of `inputs`, read before admission (round 23, audit
/// #6: a host change is decided before admission's host-dependent scans).
fn pinned_manifest(inputs: &M5Inputs) -> ResultBox<(PathBuf, Vec<Value>)> {
    let manifest = inputs.manifest.read()?;
    let entries = verify_m5_manifest_bytes(&manifest)?;
    let manifest_dir = inputs
        .manifest
        .path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    Ok((manifest_dir, entries))
}

/// [`pinned_manifest`] of the inputs file `args.inputs`, for the admission
/// error site, whose inputs may not have been read.
fn pinned_manifest_of(args: &Args) -> ResultBox<(PathBuf, Vec<Value>)> {
    let inputs: M5Inputs = strict_json(&crate::read_regular(&args.inputs)?)?;
    pinned_manifest(&inputs)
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

/// The kind of a refused lineage state (refinements 5, 7 and 8). Nothing in a
/// run directory is ever deleted, moved or rewritten by the launcher; the
/// advice comes from `recovery_advice`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Recovery {
    /// The lead clears state, then prepare is re-run on the authorized host (it
    /// reproduces the same receipt). What is cleared depends on the phase.
    LeadClears,
    /// The run continues only under a signed lead resume entry.
    SignedResume,
    /// Another host is the lineage's authorized host; a host change needs a
    /// lead-signed resume host sidecar that binds this machine (PR4).
    AuthorizedElsewhere,
    /// The binding is unknown: nothing is cleared until the lead has resolved
    /// the store error.
    ResolveStore,
    /// An input (evidence outside the lineage store) could not be read: the
    /// lead restores it and reruns; nothing is cleared (round 23, audit #8).
    RestoreInput,
    /// A resume entry was given to a run that needs none: rerun without it;
    /// nothing is cleared (round 24 finding 2).
    DropProof,
    /// A resume entry that does not match the run (another batch, used or
    /// stale): supply the matching signed entry; nothing is cleared.
    SupplyProof,
    /// The safe default for every other driver error: the lead inspects and
    /// resolves it, then reruns; nothing is cleared.
    Inspect,
    /// A completed preparation whose receipt could not be written: the files
    /// are healthy; the lead recovers the receipt; nothing is cleared.
    RecoverReceipt,
    /// PR5 (rulings Q3): K2 without Gate 5 waits for the gate's signed entry;
    /// nothing is cleared.
    AwaitGate,
    /// PR5 round 3 (item 1; round 4 finding 1): a prerequisite of K2, its
    /// lineage's completed B1 or K1, does not stand; the lead repairs the run
    /// the refusal names by that run's own recovery; nothing of K2 is cleared
    /// or resumed.
    Prerequisite,
}

/// Refinement 8, 17:26Z: the lineage's binding as actually observed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Binding {
    /// The committed record was read and is confirmed absent.
    Absent,
    /// The committed record was read and names this machine.
    ThisHost,
    /// The committed record was read and names another machine.
    OtherHost(String),
    /// The committed record was unreadable, or not read.
    Unknown,
}

/// The binding as observed now, outside any settlement (the error sites: the
/// lock-failure fallback, admission, and store errors after settlement). Once a
/// host is committed, the authorized host comes from the one resolver on
/// `pinned` (round B2, Neon finding 2), so an authorized replacement is this
/// host and a superseded host is another. When it cannot be resolved (no
/// pinned manifest, or a resume entry without a valid sidecar) the binding is
/// unknown, never the earlier host's: the advice then clears nothing.
fn observe_binding(
    root: &Path,
    lineage: u64,
    machine: &str,
    pinned: Option<ManifestView<'_>>,
) -> Binding {
    let committed = match recorded_prepare_host(root, lineage) {
        Ok(None) => return Binding::Absent,
        Ok(Some(host)) => host,
        Err(_) => return Binding::Unknown,
    };
    let authorized =
        pinned.and_then(|pinned| resolve_authorized_host(pinned, lineage, Some(committed)).ok());
    match authorized.flatten() {
        Some(host) if host == machine => Binding::ThisHost,
        Some(host) => Binding::OtherHost(host),
        None => Binding::Unknown,
    }
}

/// Clearing advice needs a known binding: another host always refuses the
/// host change, an unknown binding always resolves the store first.
pub(super) fn effective_kind(kind: Recovery, binding: &Binding) -> Recovery {
    match binding {
        Binding::OtherHost(_) => Recovery::AuthorizedElsewhere,
        Binding::Unknown => Recovery::ResolveStore,
        Binding::Absent | Binding::ThisHost => kind,
    }
}

/// Refinement 8, the one recovery table, keyed by (requested phase, kind,
/// binding). Only an absent binding or this host may get clearing advice: B1
/// clears b<n> together with B1's host records; K1 and later keep the
/// committed host record (this host) or prepare B1 first (absent).
pub(super) fn recovery_advice(
    requested: &str,
    kind: Recovery,
    binding: &Binding,
    host: Option<&str>,
) -> String {
    let (phase, lineage) = m5_run_phase(requested).unwrap_or((M5Phase::B1, 1));
    let builder = m5_run_id(M5Phase::B1, lineage);
    let b1 = phase == M5Phase::B1;
    let authorized = match binding {
        Binding::OtherHost(other) => other.as_str(),
        _ => host.unwrap_or("no recorded host"),
    };
    match (effective_kind(kind, binding), binding) {
        (Recovery::AuthorizedElsewhere, _) => format!(
            "the lineage's authorized host is {authorized}; another host takes over only under a lead-signed resume host sidecar whose note binds it as the destination"
        ),
        (Recovery::ResolveStore, _) => format!(
            "have the lead resolve the store error, then rerun {requested}; nothing is cleared"
        ),
        (Recovery::RestoreInput, _) => format!(
            "have the lead restore or fix the named input or tool, then rerun {requested}; nothing is cleared"
        ),
        (Recovery::DropProof, _) => format!(
            "rerun {requested} without the resume entry; nothing is cleared"
        ),
        (Recovery::RecoverReceipt, _) => format!(
            "{requested} is prepared and its files are healthy; only writing the receipt failed: have the lead recover the receipt from the prepared files (run.json and checkpoint 0); nothing is cleared"
        ),
        (Recovery::Prerequisite, _) => {
            let earlier = match phase {
                M5Phase::B1 => "no earlier run".to_owned(),
                M5Phase::K1 => format!("its lineage's completed B1 ({builder})"),
                M5Phase::K2 => format!(
                    "its lineage's completed B1 ({builder}) and K1 ({})",
                    m5_run_id(M5Phase::K1, lineage)
                ),
            };
            format!(
                "{requested} stands on {earlier}: have the lead inspect and repair the run this refusal names by that run's own recovery, then rerun {requested}; nothing is cleared"
            )
        }
        (Recovery::AwaitGate, _) => format!(
            "{requested} starts once Gate 5's gate entry is in M5-MANIFEST.md; nothing is cleared"
        ),
        (Recovery::SupplyProof, _) => format!(
            "have the lead supply the signed resume entry that matches {requested}'s next untouched batch, then rerun; nothing is cleared"
        ),
        (Recovery::Inspect, _) => format!(
            "have the lead inspect and resolve it ({} {requested}, binding {}), then rerun {requested}; nothing is cleared",
            phase_name(phase),
            binding_name(binding)
        ),
        (Recovery::LeadClears, _) if b1 => format!(
            "have the lead clear {builder} and B1's host records, then rerun the preparation"
        ),
        (Recovery::SignedResume, _) if b1 => format!(
            "it continues only under a signed lead resume entry; otherwise the lead clears {builder} and B1's host records, then reruns the preparation"
        ),
        (Recovery::LeadClears, Binding::ThisHost) => format!(
            "have the lead clear {requested} only, keeping the lineage's committed host record, then rerun the preparation"
        ),
        (Recovery::SignedResume, Binding::ThisHost) => format!(
            "it continues only under a signed lead resume entry; otherwise the lead clears {requested} only, keeping the lineage's committed host record"
        ),
        (Recovery::LeadClears | Recovery::SignedResume, _) => format!(
            "the lineage has no committed B1 preparation: prepare {builder} first (its own refusal names its recovery), then rerun {requested}; no host record is cleared"
        ),
    }
}

fn phase_name(phase: M5Phase) -> &'static str {
    match phase {
        M5Phase::B1 => "phase B1",
        M5Phase::K1 => "phase K1",
        M5Phase::K2 => "phase K2",
    }
}

fn binding_name(binding: &Binding) -> String {
    match binding {
        Binding::Absent => "absent".to_owned(),
        Binding::ThisHost => "this host".to_owned(),
        Binding::OtherHost(host) => format!("other host {host}"),
        Binding::Unknown => "unknown".to_owned(),
    }
}

/// A lineage state the launcher refuses, typed, naming its recovery.
#[derive(Debug)]
pub(super) struct InterruptedPreparation {
    /// The run directory the state is about (b<n> for settlement refusals).
    pub(super) run: String,
    /// The run this launch requested; its phase picks the advice.
    pub(super) requested: String,
    /// The provisional or committed host, when one is recorded.
    pub(super) host: Option<String>,
    /// What the launcher found, for the message.
    pub(super) state: String,
    /// The effective kind (`effective_kind` of the requested kind and binding).
    pub(super) recovery: Recovery,
    /// The binding as observed.
    pub(super) binding: Binding,
}

impl std::fmt::Display for InterruptedPreparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (run, state) = (&self.run, &self.state);
        let recorded = match (self.recovery, self.host.as_deref()) {
            (Recovery::LeadClears | Recovery::SignedResume, Some(host)) => {
                format!(" (recorded host: {host})")
            }
            _ => String::new(),
        };
        let advice = recovery_advice(
            &self.requested,
            self.recovery,
            &self.binding,
            self.host.as_deref(),
        );
        write!(f, "{run} {state}{recorded}: {advice}")
    }
}

impl std::error::Error for InterruptedPreparation {}

/// A typed refusal of a launch of `requested`, about the run directory `run`,
/// with the binding as observed; the kind is made effective here.
fn refused(
    requested: &str,
    run: &str,
    host: Option<String>,
    state: &str,
    kind: Recovery,
    binding: Binding,
) -> Box<dyn std::error::Error> {
    let host = match &binding {
        Binding::OtherHost(other) => Some(other.clone()),
        _ => host,
    };
    Box::new(InterruptedPreparation {
        run: run.to_owned(),
        requested: requested.to_owned(),
        host,
        state: state.to_owned(),
        recovery: effective_kind(kind, &binding),
        binding,
    })
}

/// Round 19: another host won the first-writer-wins commit; the refusal names
/// the winner `record_prepare_host` returned, with no second read.
pub(super) fn commit_race(
    requested: &str,
    builder_run: &str,
    winner: String,
) -> Box<dyn std::error::Error> {
    refused(
        requested,
        builder_run,
        None,
        "was committed by another host",
        Recovery::AuthorizedElsewhere,
        Binding::OtherHost(winner),
    )
}

/// Refinement 8 ("receipt output"): after a completed preparation only the
/// receipt write failed. That failure is external: the run is prepared and its
/// files are healthy, nothing is cleared, and the lead recovers the receipt
/// from the prepared files.
pub(super) fn receipt_failure(
    run: &str,
    machine: &str,
    error: &dyn std::fmt::Display,
) -> Box<dyn std::error::Error> {
    refused(
        run,
        run,
        Some(machine.to_owned()),
        &format!("was prepared, but only writing its receipt failed ({error})"),
        Recovery::RecoverReceipt,
        Binding::ThisHost,
    )
}

/// What stands at b<n>, by its own metadata (a link is not followed): None when
/// nothing is there; a lookup error is a typed refusal.
fn b1_presence(
    root: &Path,
    requested: &str,
    run: &str,
    host: Option<&str>,
    binding: &Binding,
) -> ResultBox<Option<&'static str>> {
    match fs::symlink_metadata(root.join(run)) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(refused(
            requested,
            run,
            host.map(str::to_owned),
            &format!("could not be read ({error})"),
            Recovery::LeadClears,
            binding.clone(),
        )),
        Ok(metadata) if metadata.file_type().is_symlink() => Ok(Some("is a link")),
        Ok(metadata) if metadata.is_dir() => Ok(Some("already exists")),
        Ok(_) => Ok(Some("is not a directory")),
    }
}

/// How the lineage stands, read under the lineage lock with no writes.
pub(super) enum Settled {
    /// An empty lineage: no B1 and no committed host record. A provisional
    /// record, if any, never bound and is discarded by apply.
    Fresh,
    /// The committed host binds the lineage.
    Committed { host: String },
}

/// Refinement 7: B1 preparation starts only from an empty lineage; every other
/// launch needs the committed host. No automatic reopen or recovery. Each
/// refusal passes the binding it observed (refinement 8, 17:26Z):
///
/// | committed record | b<n> | B1 prepare | any other launch |
/// |---|---|---|---|
/// | unreadable | any | `ResolveStore` | `ResolveStore` |
/// | another host | any | `AuthorizedElsewhere` | `AuthorizedElsewhere` |
/// | absent | absent | `Fresh` (a provisional record is discarded) | "no recorded preparation host" |
/// | absent | present in any form | B1's clearing advice | prepare B1 first |
/// | this host | any | B1's clearing advice ("already prepared") | `Committed` |
///
/// PR4, round B2: once a record is committed, the one resolver
/// ([`resolve_authorized_host`]) reads `pinned` for the lineage's authorized
/// host, its latest signed replacement, which stands in front of the committed
/// record (no replacement: the committed record alone, as in PR2). A resume
/// entry of the lineage without a valid sidecar is refused here, whatever the
/// launch.
pub(super) fn settle_with_replacement(
    root: &Path,
    lineage: u64,
    requested: &str,
    machine: &str,
    b1_prepare: bool,
    pinned: ManifestView<'_>,
) -> ResultBox<Settled> {
    let run = m5_run_id(M5Phase::B1, lineage);
    let unreadable = |binding: Binding| {
        let run = &run;
        move |error: Box<dyn std::error::Error>| {
            refused(
                requested,
                run,
                None,
                &format!("has a host record that could not be read ({error})"),
                Recovery::LeadClears,
                binding.clone(),
            )
        }
    };
    // An unreadable committed record leaves the binding unknown (round 18
    // finding 2): nothing is cleared.
    let committed = recorded_prepare_host(root, lineage).map_err(unreadable(Binding::Unknown))?;
    // PR4: a signed replacement authorizes its destination once B1 is committed.
    let committed = resolve_authorized_host(pinned, lineage, committed)
        .map_err(|error| external(SIDECARS, error))?;
    let binding = match &committed {
        None => Binding::Absent,
        Some(host) => {
            check_host_name(host)?;
            if host == machine {
                Binding::ThisHost
            } else {
                // Rounds 16 to 18: any launch on another machine than the
                // authorized host is a host change, refused before anything else.
                return Err(refused(
                    requested,
                    &run,
                    None,
                    "is bound to a host other than this machine",
                    Recovery::AuthorizedElsewhere,
                    Binding::OtherHost(host.clone()),
                ));
            }
        }
    };
    // PR5 round 5 (finding 1): K2 on its committed, authorized host (the
    // signed resolution and another host's precedence are settled above) is
    // settled here. B1's provisional record and presence decide only B1's
    // preparation and an unprepared lineage; read for K2, their I/O failures
    // would reach K2's classifier with clearing advice for a healthy K2.
    if let Some(host) = &committed {
        if !b1_prepare && m5_run_phase(requested).is_some_and(|(phase, _)| phase == M5Phase::K2) {
            return Ok(Settled::Committed { host: host.clone() });
        }
    }
    let provisional = read_host_record(&provisional_host_path(root, lineage), lineage)
        .map_err(unreadable(binding.clone()))?;
    let recorded = committed.clone().or(provisional);
    let present = b1_presence(root, requested, &run, recorded.as_deref(), &binding)?;
    match (committed, present) {
        (Some(host), _) if b1_prepare => Err(refused(
            requested,
            &run,
            Some(host),
            "was already prepared (its host record is committed)",
            Recovery::LeadClears,
            binding,
        )),
        (Some(host), _) => Ok(Settled::Committed { host }),
        (None, Some(state)) => Err(refused(
            requested,
            &run,
            recorded,
            state,
            Recovery::LeadClears,
            binding,
        )),
        (None, None) if b1_prepare => Ok(Settled::Fresh),
        // Round 23 (audit #7): typed, through the table with an absent
        // binding, so K1 is told to prepare b<n> first.
        (None, None) => Err(refused(
            requested,
            &run,
            None,
            "has no committed host record (the lineage was never prepared)",
            Recovery::LeadClears,
            Binding::Absent,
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
    // Refinement 7: by its own metadata; a link (dangling or not) or anything
    // but a regular file is an error, never "absent".
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(store_io(path)(error).into()),
        Ok(metadata) if !metadata.file_type().is_file() => {
            return Err(format!("{} is a link or not a regular file", path.display()).into());
        }
        Ok(_) => {}
    }
    let record: Record = strict_json(&crate::read_regular(path).map_err(store_io(path))?)?;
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
    #[cfg(test)]
    if TEST_HOST_READS.with(|reads| match reads.get() {
        Some(0) => true,
        Some(left) => {
            reads.set(Some(left - 1));
            false
        }
        None => false,
    }) {
        let path = prepare_host_path(root, lineage);
        return Err(
            store_io(&path)(std::io::Error::other("injected host record read failure")).into(),
        );
    }
    read_host_record(&prepare_host_path(root, lineage), lineage)
}

#[cfg(test)]
thread_local! {
    /// Tests (round 6, item 2): `Some(n)` lets the committed host record be
    /// read `n` more times on this thread; every later read fails as a store
    /// I/O error (a deterministic second-read failure; no record is touched).
    pub(super) static TEST_HOST_READS: std::cell::Cell<Option<u32>> =
        const { std::cell::Cell::new(None) };
}

/// Syncs a directory and its parent where the platform has directory sync
/// (Windows has none), whoever created the directory.
fn sync_directory_and_parent(directory: &Path) -> ResultBox<()> {
    // Round 23 (audit #5): the crate's directory-flush support (fsync on Unix,
    // FlushFileBuffers on qualified Windows volumes), so the new host-record
    // entries and the m5-timing entry in ROOT are durable before preparation
    // is reported. A failure is a store I/O error.
    TrainingDriver::sync_directory_durably(directory)?;
    if let Some(parent) = directory.parent() {
        TrainingDriver::sync_directory_durably(parent)?;
    }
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
                std::io::Write::write_all(&mut file, bytes)
                    .and_then(|()| file.sync_all())
                    .map_err(store_io(&path))?;
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(store_io(&path)(error).into()),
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
    fs::create_dir_all(directory).map_err(store_io(directory))?;
    let stage = stage_exclusive(
        directory,
        stage_names("prepare-host"),
        &prepare_host_bytes(lineage, host)?,
    )?;
    fs::rename(&stage, &path).map_err(store_io(&path))?;
    sync_directory_and_parent(directory)
}

/// Removes the launcher's own provisional record, if present; any other
/// failure is an error.
pub(super) fn discard_provisional_host(root: &Path, lineage: u64) -> ResultBox<()> {
    let path = provisional_host_path(root, lineage);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(store_io(&path)(error).into()),
    }
}

/// Commits the record with first-writer-wins semantics: an exclusively created,
/// synced staging file is hard-linked to the record's name, which fails if a
/// record exists, so no record is ever replaced. Then the directory and its
/// parent are synced. Returns the committed host, another writer's if it won.
pub(super) fn record_prepare_host(root: &Path, lineage: u64, host: &str) -> ResultBox<String> {
    let path = prepare_host_path(root, lineage);
    let directory = path.parent().ok_or("invalid preparation host path")?;
    fs::create_dir_all(directory).map_err(store_io(directory))?;
    let stage = stage_exclusive(
        directory,
        stage_names("prepare-host"),
        &prepare_host_bytes(lineage, host)?,
    )?;
    let linked = fs::hard_link(&stage, &path);
    fs::remove_file(&stage).map_err(store_io(&stage))?;
    match linked {
        Ok(()) => {
            sync_directory_and_parent(directory)?;
            Ok(host.to_owned())
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(recorded_prepare_host(root, lineage)?
                .ok_or("the preparation host record vanished")?)
        }
        Err(error) => Err(store_io(&path)(error).into()),
    }
}

/// The lineage lock file, directly under ROOT (refinement 7: the plan creates
/// nothing else, so the timing directory is created only by apply).
pub(super) fn lineage_lock_path(root: &Path, lineage: u64) -> PathBuf {
    root.join(format!("prepare-{}.lock", m5_run_id(M5Phase::B1, lineage)))
}

/// The lineage lock: an OS lock on `lineage_lock_path`, taken first by every
/// M5 launch of the lineage and held until it returns, so all validation,
/// every read of B1 and the host records, and every write happen under it.
/// ROOT must exist; the lock creates no directory.
pub(super) fn lock_preparation(root: &Path, lineage: u64) -> ResultBox<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lineage_lock_path(root, lineage))
        .map_err(store_io(&lineage_lock_path(root, lineage)))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err("another launch of this lineage is running".into())
        }
        Err(fs::TryLockError::Error(error)) => {
            Err(store_io(&lineage_lock_path(root, lineage))(error).into())
        }
    }
}

/// Ruling 3 with refinements 1 to 3 (PR4): the authorized host is the latest
/// lead-signed replacement of the lineage, else the host its first preparation
/// committed. None before that commit. Through the one resolver (round B2).
pub(super) fn authorized_host(
    root: &Path,
    admitted: &Admitted,
    lineage: u64,
) -> ResultBox<Option<String>> {
    let committed = recorded_prepare_host(root, lineage)?;
    resolve_authorized_host(admitted.pinned(), lineage, committed)
}

/// P1's pin and config digest and the census pin, read once per launch.
pub(super) struct SharedPins {
    pin: PilotPin,
    pilot_config_sha256: String,
    /// PR3: P1's runtime `D9PilotConfig`, whose canonical digest is
    /// `pilot_config_sha256`; the driver passes it to every checkpoint load.
    pilot_config: D9PilotConfig,
    baseline: CensusBaselinePin,
    /// Round 23 (audit #8): the census rates verified here, which the driver's
    /// open uses instead of reopening the census files.
    evidence: CensusEvidence,
    /// PR5 (rulings Q2): Gate 5's pins, read here once but refused only for
    /// gate work: `None` without a gate entry, its error kept for K2 and
    /// K2-phase reads.
    gate: Option<Result<RolePins, String>>,
}

impl SharedPins {
    pub(super) fn read(inputs: &M5Inputs, admitted: &Admitted) -> ResultBox<Self> {
        // Refinement 8 (origin): every failure of these admitted inputs.
        let (pin, pilot_config_sha256, pilot_config) =
            p1(inputs, admitted).map_err(|error| external("P1's D9PilotConfig", error))?;
        let (baseline, evidence) =
            census(inputs, admitted).map_err(|error| external("the census baseline", error))?;
        let gate = gate(inputs, admitted)
            .map_or_else(|error| Some(Err(error.to_string())), |pins| pins.map(Ok));
        Ok(Self {
            pin,
            pilot_config_sha256,
            pilot_config,
            baseline,
            evidence,
            gate,
        })
    }

    /// Gate work's pins: the gate's, or a typed refusal naming why they are
    /// unavailable (no Gate 5 entry, or its inputs).
    pub(super) fn gate(&self) -> ResultBox<&RolePins> {
        match &self.gate {
            Some(Ok(pins)) => Ok(pins),
            Some(Err(error)) => Err(external("the gate's D9PilotConfig", error.clone().into())),
            None => Err(external(
                "M5-MANIFEST.md",
                "it has no signed m5_pilot gate entry (Gate 5)".into(),
            )),
        }
    }
}

/// Refinement 8 (origin): a failure whose origin is outside the lineage store,
/// an admitted input (the M5 inputs and their admission, the manifest and its
/// entries, P1's config, the census files, an archived checkpoint). The
/// classifier gives it restore-or-fix advice, which clears nothing.
#[derive(Debug)]
pub(super) struct ExternalInput {
    pub(super) input: String,
    pub(super) detail: String,
}

impl std::fmt::Display for ExternalInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} could not be used ({})", self.input, self.detail)
    }
}

impl std::error::Error for ExternalInput {}

/// Tags any failure loading the admitted input `input` with the external
/// origin (shared loaders take the origin from their caller). Typed refusals
/// pass through unchanged.
pub(super) fn external(
    input: &str,
    error: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    if error.is::<InterruptedPreparation>()
        || error.is::<UnsafeHostName>()
        || error.is::<ExternalInput>()
    {
        return error;
    }
    Box::new(ExternalInput {
        input: input.to_owned(),
        detail: error.to_string(),
    })
}

/// One phase configuration from fresh reads of the shared pins (tests; the
/// launch path reads them once and calls `config_in_custody`).
#[cfg(test)]
pub(super) fn config(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    run: &str,
    open_intent: OpenIntent,
) -> ResultBox<RunConfig> {
    let shared = SharedPins::read(inputs, admitted)?;
    config_in_custody(args, inputs, admitted, run, open_intent, &shared, None)
}

/// One phase configuration in `custody`. PR5 round 5 (finding 1): a plan
/// passes the authorized host its settlement established under the lineage lock (none for
/// a fresh lineage), so the requested, builder and K1 configurations it derives
/// never reread the host record (a later read failure would reach the
/// requested run's classifier); `None` reads it here.
fn config_in_custody(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    run: &str,
    open_intent: OpenIntent,
    shared: &SharedPins,
    custody: Option<&Option<String>>,
) -> ResultBox<RunConfig> {
    let (phase, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    // Refinement 4, before anything is written and before any receipt.
    let authorized = match custody {
        Some(authorized) => authorized.clone(),
        None => authorized_host(&args.root, admitted, lineage)?,
    };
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
    // PR5 (D11.5 item 3; rulings Q4): K2 plays the gate from update 0, so its
    // run.json names the gate as its initial pilot and binds the gate's config
    // digest beside the lineage's P1 digest.
    let (initial_pin, gate_config_sha256, pilot_config) = if phase == M5Phase::K2 {
        let gate = shared.gate()?;
        (
            gate.pin.clone(),
            Some(gate.config_sha256.clone()),
            gate.config.clone(),
        )
    } else {
        (shared.pin.clone(), None, shared.pilot_config.clone())
    };
    let binding = M5RunBinding {
        build_record_sha256: inputs.build_record.sha256.clone(),
        pilot_config_sha256: shared.pilot_config_sha256.clone(),
        gate_config_sha256,
        sizing,
        lineage,
    };
    let mut cfg = RunConfig::m5_admitted(
        args.root.join(run),
        run,
        initial_pin,
        binding,
        shared.baseline.clone(),
    )?;
    // PR3 (ruling 2): the config whose digest `run.json` binds, for every
    // checkpoint load.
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
    cfg.census_evidence = Some(shared.evidence.clone());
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
    let bytes = file
        .read()
        .map_err(|error| external("the archived initial checkpoint", error))?;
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
    match args.mode {
        Mode::Smoke => {
            let inputs: M5Inputs = strict_json(&crate::read_regular(&args.inputs)?)?;
            smoke(args, &inputs, admit(&inputs)?, pilots, output)
        }
        Mode::M5 => {
            let result = (|| -> ResultBox<bool> {
                // Refinement 8 (origin): the inputs file and admission are
                // external; their failures never get clearing advice.
                let inputs: M5Inputs = crate::read_regular(&args.inputs)
                    .map_err(Into::into)
                    .and_then(|bytes| strict_json(&bytes))
                    .map_err(|error| external("the M5 inputs file", error))?;
                // PR5 (rulings Q3): K2 without Gate 5 pauses at entry before
                // any write, the lineage lock included. When the pinned
                // manifest has no gate entry, K2 is admitted read-only here and
                // `k2_entry` refuses it (K1 not complete, or paused) before the
                // lock below is taken. A gate entry, valid or not, goes on to
                // the lock and admission, which checks its signature.
                if let Some((M5Phase::K2, lineage)) = m5_run_phase(&args.run) {
                    // Round 2 item 2: a manifest that cannot be read is that
                    // failure, refused before the lock, never the lock-taking path.
                    let (dir, entries) = pinned_manifest(&inputs)
                        .map_err(|error| external("M5-MANIFEST.md", error))?;
                    let gated = entries
                        .iter()
                        .any(|e| e["kind"] == "m5_pilot" && e["role"] == "gate");
                    if !gated {
                        // Round 3 item 2: custody first, by the fallible
                        // resolution the locked path uses (no lock on a pause),
                        // before admission's host-dependent scans.
                        let machine = machine_host()?;
                        check_host_name(&machine)?;
                        let binding = custody(args, lineage, &machine, Ok((dir, entries)))?;
                        let admitted = admit(&inputs)
                            .map_err(|error| external("the M5 admitted inputs", error))?;
                        k2_entry(args, &inputs, &admitted, lineage, binding, &machine)?;
                    }
                }
                // Round 23 (audit #6): the requested lineage's binding is checked
                // under its lock before admission's host-dependent scans, so
                // another host is refused as a host change naming the bound host.
                let lock = lock_and_check_binding(args, &inputs)?;
                let admitted =
                    admit(&inputs).map_err(|error| external("the M5 admitted inputs", error))?;
                execute_locked(args, &inputs, admitted, lock, pilots, output)
            })();
            // Every refusal goes through the classifier, whose binding comes
            // from the one resolver on the pinned manifest (round B2).
            result.map_err(|error| {
                if error.is::<InterruptedPreparation>()
                    || error.is::<UnsafeHostName>()
                    || error.is::<PrerequisiteFailure>()
                {
                    return error;
                }
                let pinned = pinned_manifest_of(args).ok();
                let pinned = pinned
                    .as_ref()
                    .map(|(dir, entries)| (dir.as_path(), entries.as_slice()));
                classify_with(args, machine_host().ok().as_deref(), pinned, error)
            })
        }
        // PR4: D12 and the dose-m5 reads have their own plan and apply steps.
        Mode::Calibrate => calibrate::launch(args, pilots, output),
        Mode::Prep | Mode::Read => reads::launch(args, pilots, output),
        Mode::D8 => Err("the D8 launcher takes D8 inputs".into()),
    }
}

/// Round 23 (audit #6): takes the requested lineage's lock and reads its
/// binding before admission. Another host, or an unreadable binding, is
/// refused here through the recovery table. None for an invalid run ID,
/// which the plan refuses.
///
/// Round B2 (Neon finding 2): once a host is committed, the authorized host
/// comes from the one resolver for every binding, this host's included, so a
/// host superseded by a signed replacement is refused here, before admission,
/// and a replacement host is this host.
fn lock_and_check_binding(args: &Args, inputs: &M5Inputs) -> ResultBox<Option<fs::File>> {
    let Some((_, lineage)) = m5_run_phase(&args.run) else {
        return Ok(None);
    };
    let machine = machine_host()?;
    check_host_name(&machine)?;
    let pinned = pinned_manifest(inputs);
    let lock = take_lineage_lock(
        args,
        lineage,
        &machine,
        pinned
            .as_ref()
            .ok()
            .map(|(dir, entries)| (dir.as_path(), entries.as_slice())),
    )?;
    custody(args, lineage, &machine, pinned)?;
    Ok(Some(lock))
}

/// The lineage's custody, fallibly, from its committed host record and the one
/// resolver on the pinned manifest (round 23, audit #6; round B2): another host
/// and an unreadable record are typed refusals, and a resolver failure (a
/// missing or invalid signed sidecar) is that failure, never a reduced
/// binding. Shared by the locked path and, with no lock, by K2's pause at entry
/// (PR5 round 3 item 2). Returns the absent or this-host binding.
fn custody(
    args: &Args,
    lineage: u64,
    machine: &str,
    pinned: ResultBox<(PathBuf, Vec<Value>)>,
) -> ResultBox<Binding> {
    let builder_run = m5_run_id(M5Phase::B1, lineage);
    let binding = match recorded_prepare_host(&args.root, lineage) {
        Ok(None) => Binding::Absent,
        Err(_) => Binding::Unknown,
        Ok(Some(committed)) => {
            let (dir, entries) =
                pinned.map_err(|error| external("the M5 admitted inputs", error))?;
            let authorized = resolve_authorized_host((&dir, &entries), lineage, Some(committed))
                .map_err(|error| external(SIDECARS, error))?
                .ok_or("a committed lineage has an authorized host")?;
            // The authorized name's own rule comes first, as in settlement.
            check_host_name(&authorized)?;
            if authorized == machine {
                Binding::ThisHost
            } else {
                Binding::OtherHost(authorized)
            }
        }
    };
    match binding {
        binding @ Binding::OtherHost(_) => Err(refused(
            &args.run,
            &builder_run,
            None,
            "is bound to a host other than this machine",
            Recovery::AuthorizedElsewhere,
            binding,
        )),
        Binding::Unknown => Err(refused(
            &args.run,
            &builder_run,
            None,
            "has a host record that could not be read",
            Recovery::LeadClears,
            Binding::Unknown,
        )),
        binding @ (Binding::Absent | Binding::ThisHost) => Ok(binding),
    }
}

/// The lineage lock, or a typed refusal when it cannot be taken (round 17
/// advisory and round 18 finding 1: lock I/O comes before settlement, so the
/// advice takes the binding read without the lock, through the one resolver on
/// `pinned`, round B2). "Another launch is running" is not an I/O error and
/// passes through.
fn take_lineage_lock(
    args: &Args,
    lineage: u64,
    machine: &str,
    pinned: Option<ManifestView<'_>>,
) -> ResultBox<fs::File> {
    match lock_preparation(&args.root, lineage) {
        Ok(lock) => Ok(lock),
        Err(error)
            if matches!(
                error.downcast_ref::<TrainingDriverError>(),
                Some(TrainingDriverError::Io(_))
            ) =>
        {
            Err(refused(
                &args.run,
                &args.run,
                None,
                &format!("could not take the lineage lock ({error})"),
                if args.prepare {
                    Recovery::LeadClears
                } else {
                    Recovery::SignedResume
                },
                observe_binding(&args.root, lineage, machine, pinned),
            ))
        }
        Err(error) => Err(error),
    }
}

/// `verify_run` on one strict read of run.json, which must not name this
/// machine (refinements 5 to 7).
fn verify_m5_run(config: &RunConfig, entry: &Value, machine: &str) -> ResultBox<RunConfig> {
    let bytes = store_read(&config.root.join("run.json"))?;
    check_run_json(&bytes, machine)?;
    verify_run_bytes(config, entry, &bytes)
}

/// A generated file a preparation hashes or publishes passes the strict reader
/// and the host scan before any write (round 22 finding 1).
fn check_generated(path: &str, bytes: &[u8], machine: &str) -> ResultBox<()> {
    strict_json::<Value>(bytes)?;
    refuse_host_bytes(path, bytes, machine)
}

/// Run.json bytes pass the strict reader and the host scan.
fn check_run_json(bytes: &[u8], machine: &str) -> ResultBox<()> {
    strict_json::<Value>(bytes)?;
    refuse_host_bytes("run.json", bytes, machine)
}

/// Everything a launch decides read-only (refinements 6 and 7). Only `apply`
/// writes; the plan creates nothing but the lineage lock.
struct Plan {
    _lineage_lock: fs::File,
    lineage: u64,
    builder_run: String,
    /// B1's first preparation: discard a stale provisional record, write this
    /// machine's, open fresh, commit.
    first_preparation: bool,
    is_builder: bool,
    config: RunConfig,
    /// B1 preparation: the exact run.json bytes the driver will publish.
    planned_run_json: Option<Vec<u8>>,
    /// The other generated files a preparation publishes, as planned.
    planned_files: Vec<(String, Vec<u8>)>,
    /// K1 preparation: the predecessor B1, opened with its verified plan.
    predecessor: Option<RunConfig>,
    entry: Option<Value>,
    tripwire: Value,
    init: u64,
    archived: Option<Checkpoint>,
    /// PR3: P1's certified export binding, certified once at the end of the
    /// plan; the run's provider plays exactly this binding (Astra on
    /// f8c8564d8).
    p1: Option<D9Binding>,
}

/// Tests (round 4): K2's checked predecessor, as K2's plan reads it, for the
/// driver's continuation calls on an actual M5 lineage.
#[cfg(test)]
pub(super) fn test_checked_k1(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    lineage: u64,
) -> ResultBox<(RunConfig, TrainingDriver)> {
    let shared = SharedPins::read(inputs, admitted)?;
    checked_k1(args, inputs, admitted, lineage, &shared, None)
}

/// `execute_locked` taking the lineage lock itself (tests; `launch` takes it
/// before admission and calls `execute_locked`).
#[cfg(test)]
pub(super) fn execute(
    args: &Args,
    inputs: &M5Inputs,
    admitted: Admitted,
    pilots: &dyn PilotProvider,
    output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    execute_locked(args, inputs, admitted, None, pilots, output)
}

/// `execute` with the lineage lock already taken (by `launch`), or None to
/// take it in the plan.
fn execute_locked(
    args: &Args,
    inputs: &M5Inputs,
    admitted: Admitted,
    lock: Option<fs::File>,
    pilots: &dyn PilotProvider,
    output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let result = plan(args, inputs, &admitted, lock)
        .and_then(|plan| apply(plan, args, inputs, &admitted, pilots, output));
    // PR4, round B2: the binding observed for the advice comes from the one
    // resolver on the admitted manifest.
    result.map_err(|error| {
        classify_with(
            args,
            Some(admitted.machine_host.as_str()),
            Some(admitted.pinned()),
            error,
        )
    })
}

/// Tests: [`classify_with`] without a pinned manifest (a committed lineage's
/// binding is then unknown). Round B3: test-only since round B2, whose launch
/// paths all pass the manifest (CI's clippy of the example found it unused).
#[cfg(test)]
pub(super) fn classify(
    args: &Args,
    machine: Option<&str>,
    error: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    classify_with(args, machine, None, error)
}

/// Refinement 8, the classifier, through which every M5 refusal passes. By
/// type and origin, never by message text:
/// - typed refusals (`InterruptedPreparation`, `UnsafeHostName`) pass through;
/// - an external origin (`ExternalInput`, the driver's `External`) gets
///   restore-or-fix advice, which clears nothing;
/// - the lineage store's damage or I/O gets the phase's damage advice, the only
///   rows that may clear anything;
/// - a proof mismatch asks for the matching entry, an unneeded proof for none;
/// - everything else, any untyped error included, gets the default row, which
///   names it and clears nothing.
///
/// The binding comes from the pinned manifest, through the one resolver of the
/// lineage's authorized host (PR4, round B2); without it a committed lineage's
/// binding is unknown.
pub(super) fn classify_with(
    args: &Args,
    machine: Option<&str>,
    pinned: Option<ManifestView<'_>>,
    error: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    if error.is::<InterruptedPreparation>()
        || error.is::<UnsafeHostName>()
        || error.is::<K2Paused>()
        || error.is::<PrerequisiteFailure>()
    {
        return error;
    }
    let lineage = m5_run_phase(&args.run).map_or(1, |(_, lineage)| lineage);
    let binding = match machine {
        Some(machine) => observe_binding(&args.root, lineage, machine, pinned),
        None => Binding::Unknown,
    };
    let damage_kind = if args.prepare {
        Recovery::LeadClears
    } else {
        Recovery::SignedResume
    };
    let (state, kind) = if let Some(input) = error.downcast_ref::<ExternalInput>() {
        (
            format!("could not use its input {} ({})", input.input, input.detail),
            Recovery::RestoreInput,
        )
    } else if let Some(driver_error) = error.downcast_ref::<TrainingDriverError>() {
        match driver_error {
            TrainingDriverError::Io(message) => (
                format!(
                    "hit a store I/O error on {} ({message})",
                    machine.unwrap_or("this machine")
                ),
                damage_kind,
            ),
            TrainingDriverError::External(message)
            | TrainingDriverError::ExternalInvalid(message) => (
                format!("hit an external failure ({message})"),
                Recovery::RestoreInput,
            ),
            TrainingDriverError::ResumeAuthorizationRequired => (
                "was interrupted (its runner marker remains)".to_owned(),
                Recovery::SignedResume,
            ),
            TrainingDriverError::Damaged(message) => (
                format!("found damaged store state ({message})"),
                damage_kind,
            ),
            TrainingDriverError::ProofMismatch(message) => (
                format!("has a resume entry that does not match it ({message})"),
                Recovery::SupplyProof,
            ),
            TrainingDriverError::ProofUnneeded(message) => (
                format!("needs no resume entry ({message})"),
                Recovery::DropProof,
            ),
            other => (format!("failed ({other})"), Recovery::Inspect),
        }
    } else {
        (format!("failed ({error})"), Recovery::Inspect)
    };
    refused(&args.run, &args.run, None, &state, kind, binding)
}

/// A store read on an M5 path: a failure is the driver's typed store I/O error,
/// which `execute` turns into a refusal naming the lineage and the recovery.
fn store_read(path: &Path) -> Result<Vec<u8>, TrainingDriverError> {
    // Round B2: a store file is read only as a regular file by its own
    // metadata; anything else is the store's I/O error.
    crate::read_regular(path).map_err(store_io(path))
}

/// Round 14 finding 1: any lineage-store I/O failure (the lock, host records,
/// staging, syncs, run files) becomes the driver's typed store error at its
/// source, so `execute` names the lineage and the phase's recovery.
fn store_io(path: &Path) -> impl Fn(std::io::Error) -> TrainingDriverError + '_ {
    move |error| TrainingDriverError::Io(format!("{}: {error}", path.display()))
}

/// PR5 (rulings Q3): the launcher's exit status for [`K2Paused`], so an
/// orchestrator tells a pause from a failure (sysexits' EX_TEMPFAIL: retry once
/// Gate 5 is recorded). The launcher's statuses: 0 success, 1 failure or
/// refusal, 75 K2 paused at entry.
pub(super) const K2_PAUSED_EXIT: u8 = 75;

/// PR5 (D11:86, D11.5 item 3; rulings Q3): K2 started without Gate 5. It pauses
/// cleanly at entry: nothing is written, the lineage lock included, and its
/// advice clears nothing. B1 and K1 are never blocked by it.
#[derive(Debug)]
pub(super) struct K2Paused(pub(super) InterruptedPreparation);

impl std::fmt::Display for K2Paused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for K2Paused {}

/// PR5 (rulings Q3; rounds 2 and 3, item 2), K2's entry without Gate 5,
/// read-only and before the lineage lock, after `launch` has resolved the
/// lineage's custody (`custody`, the locked path's resolution, so another host,
/// an unreadable record and a resolver failure keep their own refusals). A
/// lineage with no committed host record has no completed K1. On this host, K2
/// pauses ([`K2Paused`]) only when [`checked_k1`] accepts its lineage's K1;
/// anything else is that prerequisite's typed failure ([`PrerequisiteFailure`]),
/// naming K1, K2 and the cause, with advice that clears nothing.
///
/// Round 6 (item 2): `binding` is custody's decision for `machine`, signed
/// replacements resolved; the only successful bindings are absent (refused
/// below) and this host, the authorized host. K1's configuration takes that
/// host, so no second read of the committed builder record can fail and be
/// blamed on K1.
fn k2_entry(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    lineage: u64,
    binding: Binding,
    machine: &str,
) -> ResultBox<()> {
    let k1_run = m5_run_id(M5Phase::K1, lineage);
    if binding == Binding::Absent {
        return Err(prerequisite(
            &args.run,
            &k1_run,
            Binding::Absent,
            "its lineage has no committed host record".into(),
        ));
    }
    let shared = SharedPins::read(inputs, admitted)?;
    let authorized = match &binding {
        Binding::ThisHost => Some(machine.to_owned()),
        _ => return Err("K2's entry needs its lineage's custody on this host".into()),
    };
    if let Err(error) = checked_k1(args, inputs, admitted, lineage, &shared, Some(&authorized)) {
        return Err(prerequisite_failure(&args.run, &k1_run, binding, error));
    }
    Err(Box::new(K2Paused(InterruptedPreparation {
        run: args.run.clone(),
        requested: args.run.clone(),
        host: None,
        state: "waits for Gate 5's signed gate pin".to_owned(),
        recovery: effective_kind(Recovery::AwaitGate, &binding),
        binding,
    })))
}

/// PR5 round 3 (item 1; round 4 finding 1): a K2 launch whose prerequisite,
/// its lineage's completed B1 or K1, does not stand. It names the requested run
/// (K2), the run that failed (B1 or K1, with its restart suffix: the run whose
/// files were read) and the typed cause, which it keeps as its source; its
/// advice sends the lead to that run and clears nothing, on both commands.
/// Damage local to K2 is not this: it keeps K2's own recovery.
#[derive(Debug)]
pub(super) struct PrerequisiteFailure {
    pub(super) refusal: InterruptedPreparation,
    pub(super) cause: Box<dyn std::error::Error>,
}

impl std::fmt::Display for PrerequisiteFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.refusal.fmt(f)
    }
}

impl std::error::Error for PrerequisiteFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

/// The kind of a prerequisite's cause, for its message.
fn cause_kind(cause: &(dyn std::error::Error + 'static)) -> &'static str {
    match cause.downcast_ref::<TrainingDriverError>() {
        Some(TrainingDriverError::Damaged(_)) => "damaged store state",
        Some(TrainingDriverError::Io(_)) => "a store I/O error",
        Some(TrainingDriverError::Invalid(_)) => "an invalid state or plan",
        Some(_) => "a driver refusal",
        None if cause.is::<ExternalInput>() => "an input failure",
        None if cause.is::<InterruptedPreparation>() => "a refusal",
        None => "a failure",
    }
}

/// `cause`, a failure of the prerequisite `run` (B1 or K1) met while launching
/// `requested`, as its typed prerequisite refusal.
fn prerequisite(
    requested: &str,
    run: &str,
    binding: Binding,
    cause: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    let phase = match m5_run_phase(run) {
        Some((M5Phase::B1, _)) => "B1",
        Some((M5Phase::K1, _)) => "K1",
        _ => "earlier run",
    };
    let state = format!(
        "is not a completed {phase} that {requested} stands on ({}: {cause})",
        cause_kind(cause.as_ref())
    );
    Box::new(PrerequisiteFailure {
        refusal: InterruptedPreparation {
            run: run.to_owned(),
            requested: requested.to_owned(),
            host: None,
            state,
            recovery: effective_kind(Recovery::Prerequisite, &binding),
            binding,
        },
        cause,
    })
}

/// Round 4 (finding 1): a continuation's failure met launching `requested`. A
/// predecessor's (the run the driver names: B1 or K1) is the prerequisite
/// refusal naming that run; the continuation's own keeps its type, for K2's
/// own classification.
fn continuation_failure(
    requested: &str,
    binding: &Binding,
    error: ContinuationError,
) -> Box<dyn std::error::Error> {
    match error {
        ContinuationError::Predecessor { run, error } => {
            prerequisite(requested, &run, binding.clone(), Box::new(error))
        }
        ContinuationError::Own(error) => Box::new(error),
    }
}

/// Round 4 (finding 1): a failure of [`checked_k1`] met launching `requested`,
/// as the prerequisite refusal naming the run it read: the run a driver
/// [`ContinuationError`] names (B1 for a roster origin in B1's store), else K1.
fn prerequisite_failure(
    requested: &str,
    k1_run: &str,
    binding: Binding,
    error: Box<dyn std::error::Error>,
) -> Box<dyn std::error::Error> {
    match error.downcast::<ContinuationError>() {
        Ok(failure) => match *failure {
            ContinuationError::Predecessor { run, error } => {
                prerequisite(requested, &run, binding, Box::new(error))
            }
            ContinuationError::Own(error) => {
                prerequisite(requested, k1_run, binding, Box::new(error))
            }
        },
        Err(error) => prerequisite(requested, k1_run, binding, error),
    }
}

/// PR5 round 2 (items 1 to 3): K2's one checked predecessor, read-only, for
/// its pause, its preparation and every reopen. The lineage's K1 has its
/// admitted training entry and prefix, and its run.json is the one that entry
/// pins (stale pins are refused); it is inactive, with a coherent committed
/// prefix to its last update (the driver's read-only open of a completed pick
/// phase), and every league snapshot it carries stands on the run that produced
/// it. Returns K1's verified plan and its read-only driver; the continuation's
/// own checks (`TrainingDriver::check_continuation_store`, the final checkpoint
/// among them) run on that driver.
fn checked_k1(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    lineage: u64,
    shared: &SharedPins,
    custody: Option<&Option<String>>,
) -> ResultBox<(RunConfig, TrainingDriver)> {
    let k1_run = m5_run_id(M5Phase::K1, lineage);
    let k1_entry = training_entry(&admitted.entries, &k1_run)?
        .ok_or_else(|| format!("missing {k1_run} entry"))?;
    let k1_args = Args {
        run: k1_run.clone(),
        resume: None,
        ..args.clone()
    };
    let mut previous = config_in_custody(
        &k1_args,
        inputs,
        admitted,
        &k1_run,
        OpenIntent::ReadCompletedBuilder,
        shared,
        custody,
    )?;
    previous.manifest_prefix_sha256 = Some(
        k1_entry["prefix_sha256"]
            .as_str()
            .ok_or_else(|| format!("missing {k1_run} prefix"))?
            .to_owned(),
    );
    let saved = verify_m5_run(&previous, k1_entry, &admitted.machine_host)?;
    let previous = predecessor_plan(previous, saved);
    previous.preflight_open()?;
    // Round 4 (finding 1): each roster origin's failure names the run read.
    TrainingDriver::check_predecessor_league_by_run(&previous)?;
    let k1 =
        TrainingDriver::open_existing_pick_phase(previous.clone(), admitted.tables.rows.clone())?;
    Ok((previous, k1))
}

/// Refinement 6, plan: takes the lineage lock, then runs every check that can
/// refuse, the driver's derivation of run.json included, and writes nothing.
fn plan(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    lock: Option<fs::File>,
) -> ResultBox<Plan> {
    let run = args.run.as_str();
    let (phase, lineage) = m5_run_phase(run).ok_or("invalid M5 run id")?;
    if phase == M5Phase::K2
        && unique(&admitted.entries, "m5_pilot", |e| e["role"] == "gate")?.is_none()
    {
        // `launch` pauses or refuses K2 without Gate 5 before the lock.
        return Err("K2 without Gate 5 is decided at its entry, before the lineage lock".into());
    }
    let lineage_lock = match lock {
        Some(lock) => lock,
        None => take_lineage_lock(
            args,
            lineage,
            &admitted.machine_host,
            Some(admitted.pinned()),
        )?,
    };
    let machine = admitted.machine_host.as_str();
    let builder_run = m5_run_id(M5Phase::B1, lineage);
    let b1_prepare = args.prepare && phase == M5Phase::B1;
    // Round B2: the one resolver, on the admitted manifest, decides the
    // authorized host inside the settlement.
    let settled = settle_with_replacement(
        &args.root,
        lineage,
        run,
        machine,
        b1_prepare,
        admitted.pinned(),
    )?;
    #[cfg(test)]
    TEST_AFTER_SETTLEMENT.with(|hook| {
        if let Some(hook) = hook.borrow().as_ref() {
            hook(&args.root);
        }
    });
    let authorized = match &settled {
        Settled::Committed { host } => Some(host.clone()),
        Settled::Fresh => None,
    };
    if let Some((seq, _)) = &args.resume {
        usize::try_from(*seq)
            .ok()
            .and_then(|seq| seq.checked_sub(1))
            .and_then(|index| admitted.entries.get(index))
            .filter(|entry| entry["kind"] == "resume")
            .ok_or("the resume entry is absent from the pinned manifest")?;
        // Refinement 2: an M5 resume's host-loss evidence lives in its signed
        // sidecar, which names the lineage's authorized host: the recorded host,
        // or the replacement its signed note binds (PR4).
        let host = read_host_sidecar(admitted, *seq)?
            .ok_or("an M5 resume needs its signed host sidecar with the host-loss evidence")?;
        if authorized.as_deref() != Some(host.as_str()) {
            return Err(refused(
                run,
                &builder_run,
                authorized.clone(),
                "has a resume sidecar naming another host",
                Recovery::AuthorizedElsewhere,
                if authorized.is_some() {
                    Binding::ThisHost
                } else {
                    Binding::Absent
                },
            ));
        }
    }
    if let Some(host) = &authorized {
        if host != machine {
            return Err(refused(
                run,
                &builder_run,
                Some(host.clone()),
                "is bound to a host other than this machine",
                Recovery::AuthorizedElsewhere,
                Binding::OtherHost(host.clone()),
            ));
        }
    }
    let first_preparation = matches!(settled, Settled::Fresh);
    // Round 20 finding 2: like B1, a K1-or-later preparation starts only from
    // an absent run directory; a partial k<n> (any form) is a typed refusal
    // with that phase's advice: clear only k<n>, keep the committed record.
    if args.prepare && phase != M5Phase::B1 {
        let binding = match &authorized {
            Some(_) => Binding::ThisHost,
            None => Binding::Absent,
        };
        if let Some(state) = b1_presence(&args.root, run, run, authorized.as_deref(), &binding)? {
            return Err(refused(
                run,
                run,
                authorized.clone(),
                state,
                Recovery::LeadClears,
                binding,
            ));
        }
    }
    let intent = if args.prepare {
        OpenIntent::PrepareFresh
    } else {
        OpenIntent::Run
    };
    let shared = SharedPins::read(inputs, admitted)?;
    let config = config_in_custody(
        args,
        inputs,
        admitted,
        run,
        intent,
        &shared,
        Some(&authorized),
    )?;
    let entry = training_entry(&admitted.entries, run)?.cloned();
    if args.prepare {
        if entry.is_some() || inputs.manifest_prefix_sha256 != inputs.manifest.sha256 {
            return Err(
                "prepare requires the exact manifest prefix before this run's entry".into(),
            );
        }
    } else {
        verify_m5_run(
            &config,
            entry.as_ref().ok_or("missing training_run entry")?,
            machine,
        )?;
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
        config_in_custody(
            &builder_args,
            inputs,
            admitted,
            &builder_run,
            OpenIntent::ReadCompletedBuilder,
            &shared,
            Some(&authorized),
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
    // Refinement 8 (origin): every failure of the archived checkpoint, an
    // admitted input, is external (the shared loader takes its caller's origin).
    let archived = archived_checkpoint(inputs, admitted)
        .map_err(|error| external("the archived initial checkpoint", error))?;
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
        let check_stored = || -> ResultBox<()> {
            let stored = store_read(&builder_config.root.join("initial/checkpoint.json"))?;
            // Round 24 finding 4: a truncated or damaged stored checkpoint is
            // typed store damage.
            let (stored, _, _) =
                load_checkpoint_read_only_bytes_v1(&stored, &admitted.tables.table)?;
            if stored.state_sha256 != expected_initial {
                return Err("stored builder initial checkpoint state sha256 mismatch".into());
            }
            Ok(())
        };
        match check_stored() {
            // Round 4 (finding 1): for K2, B1's stored checkpoint 0 is a
            // prerequisite read; its failure names B1 and clears nothing.
            Err(error) if phase == M5Phase::K2 => {
                return Err(prerequisite(run, &builder_run, Binding::ThisHost, error));
            }
            checked => checked?,
        }
    }
    // Refinement 7: B1's run.json is built in memory with the driver's own
    // derivation, then strict-parsed and host-scanned, before any write.
    let mut planned_run_json = if first_preparation {
        let bytes = match &archived {
            None => TrainingDriver::planned_run_json(&config, rows, init)?,
            Some(source) => TrainingDriver::planned_run_json_from_checkpoint(
                &config,
                rows,
                source,
                &inputs.initial_state_sha256,
            )?,
        };
        check_run_json(&bytes, machine)?;
        Some(bytes)
    } else {
        None
    };
    // Round 22 finding 1: every other generated file the preparation hashes or
    // publishes (B1: its league snapshot and checkpoint 0), derived in memory
    // and scanned before any write; apply checks the published files equal it.
    let mut planned_files = if first_preparation {
        let files = match &archived {
            None => TrainingDriver::planned_initial_files(&config, rows, init)?,
            Some(source) => TrainingDriver::planned_initial_files_from_checkpoint(
                &config,
                rows,
                source,
                &inputs.initial_state_sha256,
            )?,
        };
        for (path, bytes) in &files {
            check_generated(path, bytes, machine)?;
        }
        files
    } else {
        Vec::new()
    };
    // K1 preparation: the predecessor's entry, verified run.json and completed
    // state, all before any write.
    let predecessor = if phase == M5Phase::K2 {
        // PR5 (rulings Q4; round 2 items 1 to 3): K2's predecessor is its
        // lineage's completed K1, the one checked predecessor of its pause, its
        // preparation and every reopen. A preparation derives K2's generated
        // files from it and scans them before any write; a reopen checks what
        // K2 persisted against it, before any write, a proof-backed recovery's
        // included.
        // Round 3 item 1: every K1 step is K2's prerequisite: its failure names
        // K1 and its cause, with advice that clears nothing; only the checks
        // of what K2 itself persisted keep K2's own recovery.
        // Round 4 (finding 1): each read names the run it reads (B1 or K1,
        // their roster origins, stop records and final endpoints); only what
        // K2 persisted keeps K2's own recovery.
        let k1_run = m5_run_id(M5Phase::K1, lineage);
        let (previous, k1) =
            checked_k1(args, inputs, admitted, lineage, &shared, Some(&authorized))
                .map_err(|error| prerequisite_failure(run, &k1_run, Binding::ThisHost, error))?;
        let failed = |error| continuation_failure(run, &Binding::ThisHost, error);
        if args.prepare {
            let files = TrainingDriver::planned_continuation_files(&k1, &config).map_err(failed)?;
            for (path, bytes) in files {
                check_generated(&path, &bytes, machine)?;
                if path == "run.json" {
                    planned_run_json = Some(bytes);
                } else {
                    planned_files.push((path, bytes));
                }
            }
        } else {
            TrainingDriver::check_continuation_store(&k1, &config).map_err(failed)?;
        }
        drop(k1);
        Some(previous)
    } else if args.prepare && !is_builder {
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
        let saved = verify_m5_run(&previous, builder_entry, machine)?;
        let previous = predecessor_plan(previous, saved);
        previous.preflight_open()?;
        // Round 21 finding 1: every league snapshot K1 inherits is checked
        // against its pin and committed bytes before anything is written; store
        // damage there is a typed refusal (round 22 finding 2).
        TrainingDriver::check_predecessor_league(&previous)?;
        // Refinement 8 and round 22 finding 1: K1's generated files (run.json,
        // checkpoint 0, boundary journal) are derived from the builder, opened
        // read-only (it writes nothing), and scanned before any write; apply
        // checks the published files equal them.
        let builder = match &archived {
            Some(source) => TrainingDriver::open_from_initial_checkpoint(
                previous.clone(),
                rows.clone(),
                source,
                &inputs.initial_state_sha256,
            ),
            None => TrainingDriver::open(previous.clone(), rows.clone(), init),
        }?;
        let files = TrainingDriver::planned_pick_files(&builder, &config)?;
        drop(builder);
        for (path, bytes) in files {
            check_generated(&path, &bytes, machine)?;
            if path == "run.json" {
                planned_run_json = Some(bytes);
            } else {
                planned_files.push((path, bytes));
            }
        }
        Some(previous)
    } else {
        None
    };
    // PR3: P1's certified export comes after every read-only check above, so
    // an export problem never masks a damaged run (Astra on f8c8564d8).
    // m5-run plays P1 only through it (lead, 2026-12-06), so a missing export is
    // refused here, before the run opens, as an admitted input's failure.
    // PR5: K2 plays the gate only through the gate's certified export.
    let p1 = if phase == M5Phase::K2 {
        gate_export(inputs, admitted, shared.gate()?.config.clone())?
    } else {
        p1_export(inputs, admitted, shared.pilot_config.clone())?
    };
    if !args.prepare && p1.is_none() {
        let (what, field) = if phase == M5Phase::K2 {
            ("the gate's certified export", "pilots.gate.export")
        } else {
            ("P1's certified export", "pilot_export")
        };
        return Err(external(
            what,
            format!("m5-run plays its pilot only through it, and inputs give no {field}").into(),
        ));
    }
    // PR4 part B with round A2 finding 6 (lead addendum, 2026-12-08 04:38Z
    // item 1) and round A3 item 4: B<n> trains only once Gate 4 has pinned
    // dose-m5/v<n>'s panel by its one m5_panel entry, on accepted prep-panel
    // evidence. Every B open that trains checks it, fresh or resumed (a resume
    // from checkpoint zero included), as an input refusal after every check
    // above (PR2's precedence).
    let panel_run = format!("v{lineage}");
    if !args.prepare && is_builder {
        let digest = m5_panel_digest(&admitted.entries, &panel_run).ok_or_else(|| {
            external(
                "M5-MANIFEST.md",
                format!(
                    "it has no m5_panel entry for dose-m5/{panel_run}: {run} trains only after Gate 4 pins its panel"
                )
                .into(),
            )
        })?;
        // Round A4 item B: the whole panel, rebuilt from that evidence with the
        // dealer's documents and compared byte for byte.
        let dealer = reads::DealerInputs::load(inputs, admitted, "a B run on Gate 4's panel")?;
        verify_m5_panel_pin(
            &args.root.join(reads::NAMESPACE).join(&panel_run),
            &digest,
            &dealer.dealer(),
        )
        .map_err(|error| {
            external(
                "M5-MANIFEST.md",
                format!(
                    "the m5_panel pin of dose-m5/{panel_run} does not stand on accepted prep-panel evidence: {error}"
                )
                .into(),
            )
        })?;
    }
    Ok(Plan {
        _lineage_lock: lineage_lock,
        lineage,
        builder_run,
        first_preparation,
        is_builder,
        config,
        planned_run_json,
        planned_files,
        predecessor,
        entry,
        tripwire,
        init,
        archived,
        p1,
    })
}

/// Refinement 6, apply: the only step that writes.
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
        first_preparation,
        is_builder,
        config,
        planned_run_json,
        planned_files,
        predecessor,
        entry,
        tripwire,
        init,
        archived,
        p1,
    } = plan;
    let machine = admitted.machine_host.as_str();
    let run = args.run.as_str();
    let root = config.root.clone();
    let rows = admitted.tables.rows.clone();
    // Refinements 2, 3 and 7: B1's first preparation discards a stale
    // provisional record (there is no B1) and writes this machine's, which
    // never binds, before the driver opens; it commits after the driver closes.
    if first_preparation {
        discard_provisional_host(&args.root, lineage)?;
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
            if m5_run_phase(run).is_some_and(|(phase, _)| phase == M5Phase::K2) {
                // PR5: K2 continues its lineage's completed K1, opened read-only:
                // a preparation starts the continuation, and a reopen (round 2
                // item 3) opens only on what that K1 still supports.
                // Round 3 item 1 and round 4 finding 1: K1's open is K2's
                // prerequisite; the start and the reopen check K1 again
                // independently of the plan, each predecessor failure naming
                // the run it read; the continuation's own writes and checks
                // keep K2's recovery.
                let k1_run = previous.run.clone();
                let k1 = TrainingDriver::open_existing_pick_phase(previous, rows.clone())
                    .map_err(|error| prerequisite(run, &k1_run, Binding::ThisHost, error.into()))?;
                let failed = |error| continuation_failure(run, &Binding::ThisHost, error);
                #[cfg(test)]
                TEST_AFTER_PLAN.with(|hook| {
                    if let Some(hook) = hook.borrow().as_ref() {
                        hook(&args.root);
                    }
                });
                if args.prepare {
                    TrainingDriver::start_continuation(&k1, config).map_err(failed)?
                } else {
                    TrainingDriver::open_continuation(&k1, config).map_err(failed)?
                }
            } else {
                let builder = open_builder(previous)?;
                TrainingDriver::start_pick_phase(&builder, config)?
            }
        } else {
            TrainingDriver::open_existing_pick_phase(config, rows.clone())?
        })
    })();
    let mut driver = match opened {
        Ok(driver) => driver,
        Err(error) => {
            // A refused open removes the provisional record only when B1 was
            // never created; otherwise the record names the host for the lead.
            // Round 15 finding 3: a failed lookup is typed and keeps the
            // open's diagnostic.
            if first_preparation {
                match fs::symlink_metadata(&root) {
                    Err(lookup) if lookup.kind() == std::io::ErrorKind::NotFound => {
                        // Keep the open's diagnostic beside a failed removal.
                        discard_provisional_host(&args.root, lineage).map_err(|removal| {
                            refused(
                                run,
                                run,
                                Some(machine.to_owned()),
                                &format!(
                                    "failed to open ({error}), and discarding its provisional record failed ({removal})"
                                ),
                                Recovery::LeadClears,
                                Binding::Absent,
                            )
                        })?;
                    }
                    Err(lookup) => {
                        return Err(refused(
                            run,
                            run,
                            Some(machine.to_owned()),
                            &format!(
                                "failed to open ({error}), and its directory could not be looked up ({lookup})"
                            ),
                            Recovery::LeadClears,
                            Binding::Absent,
                        ));
                    }
                    Ok(_) => {}
                }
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
        // Round 23 (audit #4): an explicit, fallible close under the run lock,
        // before the host commit and the receipt; a failure is typed.
        close_driver(driver, args, admitted, lineage, Recovery::LeadClears)?;
        let run_json = store_read(&run_path)?;
        match &planned_run_json {
            // The receipt hashes exactly the bytes the plan scanned.
            Some(planned) if *planned != run_json => {
                return Err("run.json differs from the planned bytes".into());
            }
            Some(_) => {}
            None => check_run_json(&run_json, machine)?,
        }
        for (path, planned) in &planned_files {
            if store_read(&root.join(path))? != *planned {
                return Err(format!("{path} differs from the planned bytes").into());
            }
        }
        if first_preparation {
            let winner = record_prepare_host(&args.root, lineage, machine)?;
            if winner != machine {
                return Err(commit_race(run, &builder_run, winner));
            }
            discard_provisional_host(&args.root, lineage)?;
        }
        // Round 13 finding 3: preparation has finished; only the receipt write
        // can fail here, and the message says so (not a store failure).
        output(
            json!({"event":"exit","status":"prepared","run_id":run_id,"update":0,"checkpoint_state_sha256":state,"stop_kind":null,"run_json_sha256":sha256_hex(&run_json),"tripwire":tripwire,"prefix_sha256":inputs.manifest_prefix_sha256}),
        )
        .map_err(|error| receipt_failure(run, machine, &error))?;
        Ok(true)
    } else {
        // Bind the entry to the record while this process holds runner.lock, on
        // one read of run.json.
        let bytes = store_read(&run_path)?;
        check_run_json(&bytes, machine)?;
        let mut persisted: RunConfig = strict_json(&bytes)?;
        persisted.root = root;
        verify_run_bytes(
            &persisted,
            entry.as_ref().ok_or("missing training_run entry")?,
            &bytes,
        )?;
        // PR3: P1 plays only through the binding the plan certified, in
        // supervised D9 workers.
        let pilots = M5Pilots {
            base: pilots,
            bound: p1,
        };
        // Round 24 finding 1: update receipts stream as they come; the exit is
        // held until the driver has closed (fallibly, under the run lock).
        let mut exit = None;
        let clean = advance(
            &mut driver,
            &run_id,
            &admitted.tables.pool,
            &pilots,
            |receipt| {
                if receipt["event"] == "exit" {
                    exit = Some(receipt);
                    Ok(())
                } else {
                    output(receipt)
                }
            },
        )?;
        close_driver(driver, args, admitted, lineage, Recovery::SignedResume)?;
        if let Some(receipt) = exit {
            output(receipt)?;
        }
        Ok(clean)
    }
}

#[cfg(test)]
thread_local! {
    /// Tests (round 5, finding 1): runs in a plan right after its settlement,
    /// with the lineage root (a later read after successful resolution).
    #[allow(clippy::type_complexity)]
    pub(super) static TEST_AFTER_SETTLEMENT: std::cell::RefCell<Option<Box<dyn Fn(&Path)>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests (round 4, finding 1): runs on K2's apply, after the plan and K1's
    /// read-only open, before the continuation's start or reopen checks K1
    /// again (a change between plan and apply), with the lineage root.
    #[allow(clippy::type_complexity)]
    pub(super) static TEST_AFTER_PLAN: std::cell::RefCell<Option<Box<dyn Fn(&Path)>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// Tests: the driver's explicit close fails, as a store I/O error, on this
    /// thread (round B2: the close sites' binding).
    pub(super) static TEST_CLOSE_FAILURE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Round 23 (audit #4): the driver's explicit, fallible close under the run
/// lock, the one close site of both apply paths. A failure is typed with
/// `kind`, and its binding comes from the one resolver on the admitted manifest
/// (round B2, Neon finding 2), so an authorized replacement host is this host.
fn close_driver(
    driver: TrainingDriver,
    args: &Args,
    admitted: &Admitted,
    lineage: u64,
    kind: Recovery,
) -> ResultBox<()> {
    #[cfg(test)]
    let closed = if TEST_CLOSE_FAILURE.get() {
        drop(driver);
        Err(TrainingDriverError::Io("injected close failure".into()))
    } else {
        driver.close()
    };
    #[cfg(not(test))]
    let closed = driver.close();
    closed.map_err(|error| {
        refused(
            &args.run,
            &args.run,
            None,
            &format!("could not close its runner marker ({error})"),
            kind,
            observe_binding(
                &args.root,
                lineage,
                &admitted.machine_host,
                Some(admitted.pinned()),
            ),
        )
    })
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
