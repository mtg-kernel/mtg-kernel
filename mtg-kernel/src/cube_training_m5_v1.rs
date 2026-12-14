//! M5 run binding: run IDs, Q8 sizes, checkpoint marks and the build, pilot and
//! census pins fixed in `run.json` (D11.2 item 5, D11.4, D11.5, D11.8; lead
//! rulings 1 to 3 of 2026-12-05).

use super::{
    invalid, CensusBaselinePin, CheckpointMarks, HostLossPolicy, PilotPin, PilotSchedule,
    RunConfig, Segment, TrainingDriverError, TripwireMode,
};
use crate::cube_pilot_adapter_v1::D9PilotConfig;
use crate::cube_pod_runner_v1::{is_sha256_hex, PodRecordVersion};
use crate::cube_read_plan_v1::{sha256_hex, shakedown_entry_values, to_canonical_compact_json};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// D11.5 item 1: the M5 training namespace.
pub const M5_NAMESPACE: &str = "m5-train";
pub const M5_LABEL: &str = "m5";
/// D11.7 item 3: logical-ID sampling denominator.
pub const M5_PILOT_SAMPLE_DENOM: u64 = 16;
/// D11.4 item 2: `U_K2 = 256` updates.
pub const M5_K2_UPDATES: u64 = 256;
/// The fixed `files` roles each M5 manifest entry kind may pin. No other key, and
/// so no arbitrary file name, enters the pinned bytes. Refinement 5: every role
/// names a file the launcher reads (the build record input, B1's run.json), and
/// a file has one digest: `files.build_record` must equal `build_record_sha256`;
/// P1's config is bound only by `config_sha256`.
fn m5_file_roles(kind: &str) -> &'static [&'static str] {
    match kind {
        "m5_build" => &["build_record"],
        "training_run" => &["run.json"],
        _ => &[],
    }
}

/// Refinements 5 and 6: the one strict reader, decoded as a JSON value.
pub fn m5_strict_json(bytes: &[u8]) -> Result<Value, TrainingDriverError> {
    strict_from_slice(bytes)
}

/// Refinement 6: the one strict reader. `bytes` must have no duplicate member
/// names anywhere; then they decode as `T`.
pub fn strict_from_slice<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
) -> Result<T, TrainingDriverError> {
    struct Unique;
    impl<'de> Deserialize<'de> for Unique {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            use serde::de::{Error, MapAccess, SeqAccess, Visitor};
            struct Strict;
            impl<'de> Visitor<'de> for Strict {
                type Value = Unique;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("JSON without duplicate member names")
                }
                fn visit_bool<E: Error>(self, _: bool) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_i64<E: Error>(self, _: i64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_u64<E: Error>(self, _: u64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_f64<E: Error>(self, _: f64) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_str<E: Error>(self, _: &str) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_unit<E: Error>(self) -> Result<Unique, E> {
                    Ok(Unique)
                }
                fn visit_seq<S: SeqAccess<'de>>(self, mut seq: S) -> Result<Unique, S::Error> {
                    while seq.next_element::<Unique>()?.is_some() {}
                    Ok(Unique)
                }
                fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Unique, M::Error> {
                    let mut seen = std::collections::BTreeSet::new();
                    while let Some(key) = map.next_key::<String>()? {
                        if !seen.insert(key.clone()) {
                            return Err(M::Error::custom(format!(
                                "duplicate JSON member name {key:?}"
                            )));
                        }
                        map.next_value::<Unique>()?;
                    }
                    Ok(Unique)
                }
            }
            deserializer.deserialize_any(Strict)
        }
    }
    serde_json::from_slice::<Unique>(bytes)
        .map_err(|error| invalid(format!("invalid JSON: {error}")))?;
    serde_json::from_slice(bytes).map_err(TrainingDriverError::from)
}

/// The common header every M5 manifest entry carries, repeated per kind because
/// serde refuses `deny_unknown_fields` with a flattened header.
macro_rules! m5_entry {
    ($name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty,)* }) => {
        #[derive(Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)]
        struct $name {
            seq: u64,
            kind: String,
            time_et: String,
            prefix_sha256: String,
            files: std::collections::BTreeMap<String, String>,
            $($(#[$attr])* $field: $ty,)*
        }
    };
}

m5_entry!(D11SignedEntry {
    lead_branch: String,
});
m5_entry!(BuildEntry {
    build_record_sha256: String,
    platform: String,
});
m5_entry!(CensusEntry {
    census: CensusBaselinePin,
    scope: String,
    drafted_blocks: u64,
    drafted_games: u64,
    accepted: bool,
});
// PR5 (PR5 rulings Q1): Gate 5's `role: "gate"` entry is lead-signed by D0's
// signature-and-note fields, which are the K2 launch authorization; P1's stays
// unsigned.
m5_entry!(PilotEntry {
    role: String,
    pin: PilotPin,
    config_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    signature_line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note_sha256: Option<String>,
});

/// The roles an `m5_pilot` entry may name: P1 (Gate 3) and the gate (Gate 5).
pub const M5_PILOT_ROLES: [&str; 2] = ["p1", "gate"];
/// The roles whose `m5_pilot` entry carries the lead's signature.
pub const M5_SIGNED_PILOT_ROLES: [&str; 1] = ["gate"];
m5_entry!(SizingEntry {
    q8: Q8Record,
    initial_state_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lead_authorization: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    note_sha256: Option<String>,
});
m5_entry!(RestartEntry {
    lineage: u64,
    signature_line: String,
    note_path: String,
    note_sha256: String,
    initial_state_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    initial_checkpoint_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    q8: Option<Q8Record>,
    /// The research lead's sign-off line when the restart's own Q8 record is
    /// flagged; it must be a complete line of the entry's signed note.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lead_authorization: Option<String>,
});
m5_entry!(TrainingRunEntry {
    run_id: String,
    tripwire: TripwireMode,
});
m5_entry!(ResumeEntry {
    run_id: String,
    last_published_update: u64,
    resume_batch: u64,
});
// PR4 (M5 rulings, 2026-12-08 02:11Z item 3): D12 run `v<n>` and its Full-mode
// binding, before the ring's execution 0. Round A2 finding 1 (ruling 2): it
// binds the seven-field pin and config digest of the pilot that plays it.
m5_entry!(CalibrationEntry {
    run: String,
    tripwire: TripwireMode,
    pilot: PilotPin,
    config_sha256: String,
});
// PR4 (item 5): a dose-m5 read set's binding, before its execution 0 (D0.3b
// entry 6's analogue): the set, its plan_set_sha256, units, reservation,
// predecessor, retired ranges, panel digest and Full-mode binding. Round A2
// finding 1 (ruling 2): and the seven-field pin and config digest of the
// pilot that plays the read.
m5_entry!(ReadSetEntry {
    namespace: String,
    run: String,
    set: String,
    plan_set_sha256: String,
    units: [u64; 2],
    reserved: [u64; 2],
    replaces: Option<String>,
    retired: Vec<[u64; 2]>,
    panel_sha256: Option<String>,
    tripwire: TripwireMode,
    pilot: PilotPin,
    config_sha256: String,
});
// PR4 part B (lead addendum, 2026-12-08 04:38Z item 1), with round A2 finding
// 6: Gate 4's frozen panel of `dose-m5/v<n>`, pinned once when its prep-panel
// completes, before `b<n>` trains.
m5_entry!(PanelEntry {
    run: String,
    panel_sha256: String,
});

/// Decodes `entry` with its kind's `deny_unknown_fields` schema and renders only
/// those known fields as canonical compact JSON (sorted keys).
fn canonical_m5_entry(kind: &str, entry: &Value) -> Result<String, TrainingDriverError> {
    fn render<T: Serialize + serde::de::DeserializeOwned>(
        entry: &Value,
    ) -> Result<String, TrainingDriverError> {
        render_checked::<T>(entry, |_| Ok(()))
    }
    fn render_checked<T: Serialize + serde::de::DeserializeOwned>(
        entry: &Value,
        check: impl Fn(&T) -> Result<(), TrainingDriverError>,
    ) -> Result<String, TrainingDriverError> {
        let typed: T = serde_json::from_value(entry.clone()).map_err(|error| {
            invalid(format!(
                "invalid M5 manifest entry {} ({}): {error}",
                entry["seq"], entry["kind"]
            ))
        })?;
        check(&typed)?;
        Ok(to_canonical_compact_json(&serde_json::to_value(&typed)?)?)
    }
    match kind {
        "d11_signed" => render::<D11SignedEntry>(entry),
        // One digest per file: the files map repeats build_record_sha256 exactly.
        "m5_build" => render_checked::<BuildEntry>(entry, |build| {
            if build.files.len() != 1
                || build.files.get("build_record") != Some(&build.build_record_sha256)
            {
                return Err(invalid(
                    "an M5 build entry pins its record once: files.build_record equals build_record_sha256",
                ));
            }
            Ok(())
        }),
        "m5_census" => render::<CensusEntry>(entry),
        // PR5 (rulings Q1): the role is one of the declared roles, and the
        // gate's entry carries its signature fields whole, P1's none, so an
        // unsigned gate entry is refused here, never read as Gate 5 absent.
        "m5_pilot" => render_checked::<PilotEntry>(entry, |pilot| {
            if !M5_PILOT_ROLES.contains(&pilot.role.as_str()) {
                return Err(invalid(format!(
                    "an m5_pilot entry's role is one of {M5_PILOT_ROLES:?}"
                )));
            }
            let fields = [&pilot.signature_line, &pilot.note_path, &pilot.note_sha256];
            let signed = M5_SIGNED_PILOT_ROLES.contains(&pilot.role.as_str());
            if signed && fields.iter().any(|field| field.is_none()) {
                return Err(invalid(
                    "Gate 5's m5_pilot entry is lead-signed: signature_line, note_path and note_sha256",
                ));
            }
            if !signed && fields.iter().any(|field| field.is_some()) {
                return Err(invalid(format!(
                    "the {} m5_pilot entry carries no signature fields",
                    pilot.role
                )));
            }
            Ok(())
        }),
        // A digest field requires its path field: note_path and note_sha256 come
        // together or not at all, and a sign-off line needs that note.
        "m5_sizing" => render_checked::<SizingEntry>(entry, |sizing| {
            if sizing.note_path.is_some() != sizing.note_sha256.is_some()
                || (sizing.lead_authorization.is_some() && sizing.note_path.is_none())
            {
                return Err(invalid(
                    "an M5 sizing entry binds a note only by both note_path and note_sha256",
                ));
            }
            Ok(())
        }),
        "restart" => render::<RestartEntry>(entry),
        "training_run" => render::<TrainingRunEntry>(entry),
        "resume" => render::<ResumeEntry>(entry),
        "m5_calibration" => render_checked::<CalibrationEntry>(entry, |binding| {
            check_digest(
                &binding.config_sha256,
                "an m5_calibration entry's config_sha256",
            )
        }),
        "m5_read_set" => render_checked::<ReadSetEntry>(entry, |binding| {
            check_digest(
                &binding.config_sha256,
                "an m5_read_set entry's config_sha256",
            )
        }),
        "m5_panel" => render_checked::<PanelEntry>(entry, |panel| {
            if m5_lineage_run(&panel.run).is_none() {
                return Err(invalid("an m5_panel entry names a dose-m5 run v<n>"));
            }
            check_digest(&panel.panel_sha256, "an m5_panel entry's panel_sha256")
        }),
        _ => Err(invalid(format!("unknown M5 manifest entry kind {kind}"))),
    }
}

/// A 64-digit lowercase hex digest field.
fn check_digest(digest: &str, what: &str) -> Result<(), TrainingDriverError> {
    if is_sha256_hex(digest) {
        Ok(())
    } else {
        Err(invalid(format!("{what} is not a sha256 digest")))
    }
}

/// Lineage `n` of a dose-m5 or calibration run `v<n>`, n >= 1.
pub fn m5_lineage_run(run: &str) -> Option<u64> {
    let digits = run.strip_prefix('v')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n: &u64| n >= 1)
}

/// The panel digest Gate 4 pinned for `dose-m5/<run>` (its one `m5_panel`
/// entry), if any.
pub fn m5_panel_digest(entries: &[Value], run: &str) -> Option<String> {
    entries
        .iter()
        .find(|entry| entry["kind"] == "m5_panel" && entry["run"] == run)
        .and_then(|entry| entry["panel_sha256"].as_str())
        .map(str::to_owned)
}

/// The 04:38Z addendum item 1 and round A2 finding 6: a dose-m5 run's panel is
/// pinned once, by one `m5_panel` entry, and every `m5_read_set` entry of that
/// run that carries a panel digest comes after that entry and carries exactly
/// its digest.
fn check_m5_panels(entries: &[Value]) -> Result<(), TrainingDriverError> {
    let mut panels: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for entry in entries {
        let run = entry["run"].as_str().unwrap_or_default();
        match entry["kind"].as_str() {
            Some("m5_panel") => {
                let digest = entry["panel_sha256"].as_str().unwrap_or_default();
                if panels.insert(run.to_owned(), digest.to_owned()).is_some() {
                    return Err(invalid(format!(
                        "dose-m5/{run}'s panel is pinned twice; one m5_panel entry pins it once"
                    )));
                }
            }
            Some("m5_read_set") => {
                if let Some(digest) = entry["panel_sha256"].as_str() {
                    if panels.get(run).map(String::as_str) != Some(digest) {
                        return Err(invalid(format!(
                            "m5_read_set entry {} carries a panel digest that no earlier m5_panel entry of dose-m5/{run} pins",
                            entry["seq"]
                        )));
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// Ruling 3, refinement 3: an M5 manifest's pinned bytes are host-free by
/// construction. They must be exactly the canonical rendering of its entries,
/// `## Entry <seq>: <kind>`, a blank line and one fenced canonical compact JSON
/// block each, with no prose anywhere, and each entry pins files only by its
/// kind's fixed roles. Returns the entries.
pub fn verify_m5_manifest_bytes(bytes: &[u8]) -> Result<Vec<Value>, TrainingDriverError> {
    let entries = shakedown_entry_values(bytes)?;
    let mut rendered = String::new();
    for (index, entry) in entries.iter().enumerate() {
        let kind = entry["kind"]
            .as_str()
            .ok_or_else(|| invalid("M5 manifest entry has no kind"))?;
        // Refinements 2 and 4: no entry names a host, and a resume entry carries
        // no host-naming text (the signed host sidecar does).
        if entry.get("host").is_some() {
            return Err(invalid(
                "no M5-MANIFEST.md entry may name a host (no host or host-naming text in hashed bytes)",
            ));
        }
        if kind == "resume" && entry.get("host_loss_evidence").is_some() {
            return Err(invalid(
                "an M5 resume entry carries no host or free text (no host or host-naming text in hashed bytes)",
            ));
        }
        let files = entry["files"]
            .as_object()
            .ok_or_else(|| invalid("M5 manifest entry has no files map"))?;
        if files
            .keys()
            .any(|key| !m5_file_roles(kind).contains(&key.as_str()))
        {
            return Err(invalid(
                "an M5 manifest entry pins a file outside its kind's fixed roles",
            ));
        }
        // Only the kind's known fields are rendered, so an unknown field anywhere
        // makes the bytes differ and is refused.
        rendered.push_str(&format!(
            "## Entry {}: {kind}\n\n```json\n{}\n```\n",
            index + 1,
            canonical_m5_entry(kind, entry)?
        ));
    }
    if rendered.as_bytes() != bytes {
        return Err(invalid(
            "an M5 manifest holds only canonical entries, with no prose",
        ));
    }
    check_m5_panels(&entries)?;
    Ok(entries)
}

/// D11.2 Gate 1 item 3: the isolated D15 uniform smoke, whose weights are discarded.
pub const M4_SMOKE_NAMESPACE: &str = "m4-smoke";
pub const M4_SMOKE_LABEL: &str = "smoke";
/// 32 pods at 16 pods per update.
pub const M4_SMOKE_UPDATES: u64 = 2;

/// Ruling 2: check a `D9PilotConfig` file against its manifest `PilotPin` and
/// return the digest every run and read binding carries. The file must be the
/// canonical compact JSON of the struct, so its sha256 is the config hash. M3 fixes
/// the London keep offset at positive zero: bits `0x00000000`, never negative zero.
pub fn m5_pilot_config_sha256(bytes: &[u8], pin: &PilotPin) -> Result<String, TrainingDriverError> {
    let config: D9PilotConfig = strict_from_slice(bytes)
        .map_err(|error| invalid(format!("invalid D9PilotConfig: {error}")))?;
    config.validate()?;
    if config.london_keep_offset_bits != 0 {
        return Err(invalid(
            "the London keep offset must be exactly +0.0 (bits 0x00000000)",
        ));
    }
    if &config.pin != pin {
        return Err(invalid(
            "D9PilotConfig pin differs from the manifest PilotPin",
        ));
    }
    if to_canonical_compact_json(&config)?.as_bytes() != bytes {
        return Err(invalid("D9PilotConfig is not canonical compact JSON"));
    }
    Ok(sha256_hex(bytes))
}

impl RunConfig {
    /// Ruling 2 (PR3): the runtime `D9PilotConfig` that checkpoint pilot `pin`
    /// loads under in `role`, which the driver passes to
    /// `PilotProvider::load_checkpoint`. In an M5 run the schedule must give
    /// `pin` that role, and the config's canonical digest must be the one the
    /// binding records for that role alone: `pilot_config_sha256` for the
    /// initial pilot, `gate_config_sha256` for the switch's gate pilot. Each
    /// role is checked independently, so when both roles share a pin a missing
    /// or different gate digest is refused even though the initial digest
    /// matches (Astra on PR3).
    pub fn checkpoint_pilot_config(
        &self,
        pin: &PilotPin,
        role: super::PilotRole,
    ) -> Result<&D9PilotConfig, TrainingDriverError> {
        let mut configs = self
            .pilot_configs
            .iter()
            .filter(|config| &config.pin == pin)
            .peekable();
        let Some(&first) = configs.peek() else {
            return Err(invalid(
                "a checkpoint pilot needs its D9PilotConfig (lead ruling 2)",
            ));
        };
        let Some(binding) = &self.m5 else {
            return Ok(first);
        };
        // PR5 (rulings Q4): K2's initial pilot is the gate, whose config digest
        // the binding records as gate_config_sha256; P1's stays the lineage's.
        let k2 = m5_run_phase(&self.run).is_some_and(|(phase, _)| phase == M5Phase::K2);
        let (scheduled, bound) = match role {
            super::PilotRole::Initial => (
                matches!(
                    &self.pilot.initial,
                    super::PilotSelection::Checkpoint { pin: initial } if initial == pin
                ),
                if k2 {
                    binding.gate_config_sha256.as_deref()
                } else {
                    Some(binding.pilot_config_sha256.as_str())
                },
            ),
            super::PilotRole::Gate => (
                self.pilot
                    .switch
                    .as_ref()
                    .and_then(|switch| switch.gate.as_ref())
                    == Some(pin),
                binding.gate_config_sha256.as_deref(),
            ),
        };
        let Some(bound) = bound.filter(|_| scheduled) else {
            return Err(invalid(
                "run.json binds no D9PilotConfig digest for this pilot's role",
            ));
        };
        for config in configs {
            if config.canonical_sha256()? == bound {
                return Ok(config);
            }
        }
        Err(invalid(
            "the D9PilotConfig differs from the digest run.json binds for its pilot's role",
        ))
    }
}

impl RunConfig {
    /// D11.2 Gate 1 item 3: the labelled two-update uniform smoke on the frozen D15
    /// pins, in its own namespace. Every `m5-train` run refuses its weights, since
    /// their lineage holds a uniform-pilot segment.
    pub fn m4_smoke(root: impl Into<std::path::PathBuf>, run: impl Into<String>) -> Self {
        let mut cfg = Self::m5(
            root,
            run,
            Segment::BuilderOnly,
            M4_SMOKE_UPDATES,
            PilotSchedule::uniform(),
        );
        cfg.label = M4_SMOKE_LABEL.to_owned();
        cfg.namespace = M4_SMOKE_NAMESPACE.to_owned();
        // D11.7 item 3 samples M5 training updates and reads. The smoke is neither,
        // so it keeps v3 records without the sampled sidecar.
        cfg.pilot_sample_denom = 0;
        cfg
    }
}

/// The smoke label, namespace and plan agree, and only the smoke may use the
/// uniform pilot outside the D8 shakedown.
pub(super) fn validate_smoke(config: &RunConfig) -> Result<(), TrainingDriverError> {
    let smoke = config.namespace == M4_SMOKE_NAMESPACE;
    if smoke != (config.label == M4_SMOKE_LABEL) {
        return Err(invalid("the smoke label and namespace must agree"));
    }
    if smoke
        && (config.update_range != [0, M4_SMOKE_UPDATES]
            || config.segment != Segment::BuilderOnly
            || config.pilot != PilotSchedule::uniform()
            || config.m5.is_some())
    {
        return Err(invalid("the D15 smoke is two uniform builder updates"));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum M5Phase {
    B1,
    K1,
    K2,
}

impl M5Phase {
    pub fn segment(self) -> Segment {
        match self {
            Self::B1 => Segment::BuilderOnly,
            Self::K1 | Self::K2 => Segment::PickPhase,
        }
    }
}

fn positive_decimal(digits: &str) -> Option<u64> {
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// D11.5 item 1 run IDs: `b<n>` (n >= 1), and `k1`, `k2` with their restarts
/// `k1r<n>`, `k2r<n>` (n >= 2). Returns the phase and restart lineage `n`. `k2` is
/// reserved for the initial K2 segment and never names a K1 restart.
pub fn m5_run_phase(run: &str) -> Option<(M5Phase, u64)> {
    if let Some(rest) = run.strip_prefix('b') {
        return positive_decimal(rest).map(|n| (M5Phase::B1, n));
    }
    let (phase, rest) = if let Some(rest) = run.strip_prefix("k1") {
        (M5Phase::K1, rest)
    } else if let Some(rest) = run.strip_prefix("k2") {
        (M5Phase::K2, rest)
    } else {
        return None;
    };
    if rest.is_empty() {
        return Some((phase, 1));
    }
    positive_decimal(rest.strip_prefix('r')?)
        .filter(|&n| n >= 2)
        .map(|n| (phase, n))
}

/// The single-use run ID of a phase in restart lineage `n`.
pub fn m5_run_id(phase: M5Phase, lineage: u64) -> String {
    match (phase, lineage) {
        (M5Phase::B1, n) => format!("b{n}"),
        (M5Phase::K1, 1) => "k1".to_owned(),
        (M5Phase::K1, n) => format!("k1r{n}"),
        (M5Phase::K2, 1) => "k2".to_owned(),
        (M5Phase::K2, n) => format!("k2r{n}"),
    }
}

/// D11.4 Q8 sizes and dose steps, fixed in `run.json` before B1 update 0 (Gate 4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct M5Sizing {
    /// Exact clamped `f` as a reduced rational, `"p/q"` or `"p"`.
    pub f: String,
    pub b1_updates: u64,
    pub k1_updates: u64,
    pub switch_update: u64,
    pub k2_updates: u64,
    pub b1_dose_step: u64,
    pub k1_dose_step: u64,
}

/// `deck_signal_summary.Q8Sizing.to_record()`, every field required and typed.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Q8Record {
    spread: String,
    f_raw: String,
    f: String,
    b1_updates: u64,
    k1_updates: u64,
    switch_update: u64,
    k2_updates: u64,
    b1_dose_step: u64,
    k1_dose_step: u64,
    halt_share: String,
    requires_spread_sign_off: bool,
    requires_halt_authorization: bool,
    marks: Q8Marks,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Q8Marks {
    b1: CheckpointMarks,
    k1: CheckpointMarks,
    k2: CheckpointMarks,
}

/// Unsigned integers as little-endian 32-bit limbs: enough for the exact Q8 check,
/// whose binary64 spreads can have denominators far beyond `u128`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Big(Vec<u32>);

impl Big {
    fn small(value: u32) -> Self {
        Big(vec![value]).trimmed()
    }

    fn trimmed(mut self) -> Self {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        self
    }

    fn decimal(text: &str) -> Option<Self> {
        if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let mut limbs: Vec<u32> = Vec::new();
        for digit in text.bytes() {
            let mut carry = u64::from(digit - b'0');
            for limb in &mut limbs {
                let value = u64::from(*limb) * 10 + carry;
                *limb = value as u32;
                carry = value >> 32;
            }
            if carry > 0 {
                limbs.push(carry as u32);
            }
        }
        Some(Big(limbs).trimmed())
    }

    fn mul(&self, other: &Self) -> Self {
        let mut out = vec![0u32; self.0.len() + other.0.len()];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in other.0.iter().enumerate() {
                let value = u64::from(out[i + j]) + u64::from(a) * u64::from(b) + carry;
                out[i + j] = value as u32;
                carry = value >> 32;
            }
            let mut k = i + other.0.len();
            while carry > 0 {
                let value = u64::from(out[k]) + carry;
                out[k] = value as u32;
                carry = value >> 32;
                k += 1;
            }
        }
        Big(out).trimmed()
    }
}

impl Ord for Big {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }
}

impl PartialOrd for Big {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

fn big_ratio(text: &str) -> Option<(Big, Big)> {
    if !is_positive_ratio_text(text) {
        return None;
    }
    let (p, q) = text.split_once('/').unwrap_or((text, "1"));
    Some((Big::decimal(p)?, Big::decimal(q)?))
}

/// D11.4 item 2, exactly: `f_raw = (1/10 / s)^2 = sq^2 / (100 sp^2)` for
/// `s = sp/sq`, and `f = clamp(f_raw, 1/2, 4)`.
fn exact_factor(spread: &str, f_raw: &str, f: &str) -> bool {
    let (Some((sp, sq)), Some((ap, aq)), Some((fp, fq))) =
        (big_ratio(spread), big_ratio(f_raw), big_ratio(f))
    else {
        return false;
    };
    let (one, two, four) = (Big::small(1), Big::small(2), Big::small(4));
    if ap.mul(&Big::small(100)).mul(&sp).mul(&sp) != aq.mul(&sq).mul(&sq) {
        return false;
    }
    if ap >= aq.mul(&four) {
        fp == four && fq == one
    } else if ap.mul(&two) <= aq {
        fp == one && fq == two
    } else {
        fp.mul(&aq) == fq.mul(&ap)
    }
}

/// An exact positive rational as Python's `str(Fraction)` writes it.
fn is_positive_ratio_text(text: &str) -> bool {
    let digits = |part: &str| {
        !part.is_empty() && !part.starts_with('0') && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    match text.split_once('/') {
        Some((p, q)) => digits(p) && digits(q) && q != "1",
        None => digits(text),
    }
}

fn parse_ratio(text: &str) -> Option<(u128, u128)> {
    let digits = |part: &str| -> Option<u128> {
        if part.is_empty()
            || part.starts_with('0')
            || !part.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        part.parse().ok()
    };
    let (p, q) = match text.split_once('/') {
        // Python's str(Fraction) writes an integer without "/1".
        Some((p, q)) => (digits(p)?, digits(q).filter(|&q| q > 1)?),
        None => (digits(text)?, 1),
    };
    let (mut a, mut b) = (p, q);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    (a == 1).then_some((p, q))
}

fn mark_steps(end: u64, step: u64) -> Vec<u64> {
    let step = step.max(1);
    (1..)
        .map(|i: u64| i * step)
        .take_while(|&mark| mark < end)
        .chain([end])
        .collect()
}

#[cfg(feature = "m5-driver-fixtures")]
thread_local! {
    static FIXTURE_PHASES: std::cell::Cell<Option<(u64, u64)>> =
        const { std::cell::Cell::new(None) };
}

/// Launcher and driver fixtures only (the test-only `m5-driver-fixtures`
/// feature, never an M5 build; PR5 round 2): on this thread, a Q8 record sizes
/// B1 and K1 at `phases` updates, each with one dose mark at its end, instead
/// of from its `f`, so a test can complete B1 and K1 through the launcher's
/// own checks. The record's exact spread, `f_raw`, `f`, flags and marks are
/// checked as before; K2 keeps its 256 updates. `None` restores the rule.
#[cfg(feature = "m5-driver-fixtures")]
#[doc(hidden)]
pub fn set_fixture_m5_phases(phases: Option<(u64, u64)>) {
    FIXTURE_PHASES.with(|cell| cell.set(phases));
}

impl M5Sizing {
    /// Read the Gate 4 Q8 record. Every integer must match its exact `f`, the
    /// sign-off flags must match the recorded spread and halt share, and the
    /// recorded marks of all three phases must match the sizes. Returns the sizes
    /// and whether the record needs the research lead's sign-off.
    pub fn from_q8_record(record: &Value) -> Result<(Self, bool), TrainingDriverError> {
        let record: Q8Record = serde_json::from_value(record.clone())
            .map_err(|error| invalid(format!("invalid Q8 record: {error}")))?;
        let sizing = Self {
            f: record.f.clone(),
            b1_updates: record.b1_updates,
            k1_updates: record.k1_updates,
            switch_update: record.switch_update,
            k2_updates: record.k2_updates,
            b1_dose_step: record.b1_dose_step,
            k1_dose_step: record.k1_dose_step,
        };
        sizing.verify()?;
        // D11.4 case C: an undefined spread records its reason, sizes at the cap and
        // needs sign-off. Case B: a defined spread records exact rationals.
        let defined = !record.spread.starts_with("undefined: ");
        if defined && !exact_factor(&record.spread, &record.f_raw, &record.f) {
            return Err(invalid(
                "the Q8 record's f_raw or f differs from its exact spread",
            ));
        }
        let spread_consistent = if defined {
            !record.requires_spread_sign_off
        } else {
            record.f_raw == record.spread && record.f == "4" && record.requires_spread_sign_off
        };
        // D11.4 case B2: halts above 5% of the 1,024 planned games need a decision.
        let halts_over = match record.halt_share.as_str() {
            "0" => Some(false),
            share => parse_ratio(share)
                .filter(|&(p, q)| q <= 1024 && 1024 % q == 0 && p <= q)
                .map(|(p, q)| p * 20 > q),
        };
        if !spread_consistent || halts_over != Some(record.requires_halt_authorization) {
            return Err(invalid(
                "the Q8 record's sign-off flags differ from its spread or halt share",
            ));
        }
        if record.marks.b1 != sizing.marks(M5Phase::B1)
            || record.marks.k1 != sizing.marks(M5Phase::K1)
            || record.marks.k2 != sizing.marks(M5Phase::K2)
        {
            return Err(invalid(
                "the Q8 record's checkpoint marks differ from its sizes",
            ));
        }
        let needs_sign_off = record.requires_spread_sign_off || record.requires_halt_authorization;
        Ok((sizing, needs_sign_off))
    }

    /// D11.4 item 2: `f = clamp(f_raw, 0.5, 4.0)`, `U_B1 = ceil(128 f)`,
    /// `U_K1 = ceil(256 f)`, switch `U_B1 + U_K1`, `U_K2 = 256`; D11.8 item 1 dose
    /// steps `ceil(32 f)` and `ceil(64 f)`. All in exact integer arithmetic.
    pub fn verify(&self) -> Result<(), TrainingDriverError> {
        let (p, q) =
            parse_ratio(&self.f).ok_or_else(|| invalid("Q8 f is not an exact reduced rational"))?;
        let in_range = p.checked_mul(2).is_some_and(|twice| twice >= q)
            && q.checked_mul(4).is_some_and(|four| p <= four);
        let ceil = |n: u128| -> Option<u64> {
            let product = p.checked_mul(n)?;
            u64::try_from(product.div_ceil(q)).ok()
        };
        #[cfg(feature = "m5-driver-fixtures")]
        if let Some((b1, k1)) = FIXTURE_PHASES.with(std::cell::Cell::get) {
            if !in_range
                || self.b1_updates != b1
                || self.k1_updates != k1
                || self.b1_dose_step != b1
                || self.k1_dose_step != k1
                || self.k2_updates != M5_K2_UPDATES
                || b1.checked_add(k1) != Some(self.switch_update)
            {
                return Err(invalid("Q8 sizes differ from the fixture's short phases"));
            }
            return Ok(());
        }
        if !in_range
            || Some(self.b1_updates) != ceil(128)
            || Some(self.k1_updates) != ceil(256)
            || Some(self.b1_dose_step) != ceil(32)
            || Some(self.k1_dose_step) != ceil(64)
            || self.k2_updates != M5_K2_UPDATES
            || self.b1_updates.checked_add(self.k1_updates) != Some(self.switch_update)
        {
            return Err(invalid("Q8 sizes differ from their exact f"));
        }
        Ok(())
    }

    pub fn updates(&self, phase: M5Phase) -> u64 {
        match phase {
            M5Phase::B1 => self.b1_updates,
            M5Phase::K1 => self.k1_updates,
            M5Phase::K2 => self.k2_updates,
        }
    }

    /// Checkpoints a phase pins so that pruning never removes them: dose reads
    /// (D11.8 item 1, each step below the end plus the end), owner views (item 5:
    /// `U_B1`; `floor(U_K1 / 2)` and `U_K1`; K2 128 and 256) and the predeclared
    /// candidates (item 2: `U_K1` and K2's 256).
    pub fn marks(&self, phase: M5Phase) -> CheckpointMarks {
        match phase {
            M5Phase::B1 => CheckpointMarks {
                dose_reads: mark_steps(self.b1_updates, self.b1_dose_step),
                owner_views: vec![self.b1_updates],
                read_candidates: Vec::new(),
            },
            M5Phase::K1 => CheckpointMarks {
                dose_reads: mark_steps(self.k1_updates, self.k1_dose_step),
                owner_views: vec![self.k1_updates / 2, self.k1_updates],
                read_candidates: vec![self.k1_updates],
            },
            M5Phase::K2 => CheckpointMarks {
                dose_reads: mark_steps(self.k2_updates, 64),
                owner_views: vec![self.k2_updates / 2, self.k2_updates],
                read_candidates: vec![self.k2_updates],
            },
        }
    }

    /// Rulings 4 and 6: the lineage's dose ordinal map, a pure function of its
    /// pinned Q8 record. Ordinals are zero-based within the lineage's
    /// `dose-m5/v<n>`, in B1, K1, K2 order and by checkpoint within each phase,
    /// each endpoint once, labelled `b1-<u>`, `k1-<u>` and `k2-<u>`. Seeds never
    /// depend on an ordinal.
    pub fn dose_ordinals(&self) -> Vec<DoseMark> {
        [M5Phase::B1, M5Phase::K1, M5Phase::K2]
            .into_iter()
            .flat_map(|phase| {
                self.marks(phase)
                    .dose_reads
                    .into_iter()
                    .map(move |update| (phase, update))
            })
            .enumerate()
            .map(|(ordinal, (phase, update))| DoseMark {
                ordinal: ordinal as u64,
                phase,
                update,
            })
            .collect()
    }

    /// Ruling 6 and D11.5 item 2: the B1 referral is reported on B1's last
    /// ordinal, the read of checkpoint `U_B1`.
    pub fn b1_referral_ordinal(&self) -> u64 {
        self.dose_ordinals()
            .iter()
            .filter(|mark| mark.phase == M5Phase::B1)
            .map(|mark| mark.ordinal)
            .max()
            .expect("B1 always has its endpoint mark")
    }
}

/// One dose mark of a lineage (rulings 4 and 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoseMark {
    pub ordinal: u64,
    pub phase: M5Phase,
    /// The phase's checkpoint (its update count) the mark reads.
    pub update: u64,
}

impl DoseMark {
    /// The read plan's mark label: `b1-<u>`, `k1-<u>` or `k2-<u>`.
    pub fn label(&self) -> String {
        let phase = match self.phase {
            M5Phase::B1 => "b1",
            M5Phase::K1 => "k1",
            M5Phase::K2 => "k2",
        };
        format!("{phase}-{}", self.update)
    }
}

/// Pins every M5 `run.json` carries beside the PodPins, pilot schedule and census
/// baseline. Its schema is fixed once here, ahead of the D9 provider (review P2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct M5RunBinding {
    /// Ruling 1: digest of the canonical build record; D11.2 item 5's build field.
    pub build_record_sha256: String,
    /// Ruling 2: digest of the canonical `D9PilotConfig` JSON of the initial pilot.
    pub pilot_config_sha256: String,
    /// The gate pilot's `D9PilotConfig` digest, fixed with the gate pin (Gate 5).
    pub gate_config_sha256: Option<String>,
    pub sizing: M5Sizing,
    /// D11.5 item 4: restart lineage `n`.
    pub lineage: u64,
}

impl M5RunBinding {
    /// A resume or later open may add the gate config once; nothing else changes.
    pub(super) fn compatible_resume(&self, proposed: &Self) -> bool {
        self.build_record_sha256 == proposed.build_record_sha256
            && self.pilot_config_sha256 == proposed.pilot_config_sha256
            && self.sizing == proposed.sizing
            && self.lineage == proposed.lineage
            && (self.gate_config_sha256.is_none()
                || proposed.gate_config_sha256.is_none()
                || self.gate_config_sha256 == proposed.gate_config_sha256)
    }
}

pub(super) fn compatible_binding(
    saved: &Option<M5RunBinding>,
    proposed: &Option<M5RunBinding>,
) -> bool {
    match (saved, proposed) {
        (None, None) => true,
        (Some(saved), Some(proposed)) => saved.compatible_resume(proposed),
        _ => false,
    }
}

/// D11.2 item 5 / D11.6 item 5: an M5 Full baseline binds the build record and fence.
pub(super) fn m5_baseline_matches(config: &RunConfig, baseline: &CensusBaselinePin) -> bool {
    config
        .m5
        .as_ref()
        .is_some_and(|binding| binding.build_record_sha256 == baseline.build_sha256)
        && config.pins.fence_record.as_deref() == Some(baseline.fence_sha256.as_str())
}

/// Checks every M5 configuration. Ruling 3 keeps the host out of `run.json`. With
/// its binding, the run admits only the signed M5 plan.
pub(super) fn validate_m5(config: &RunConfig) -> Result<(), TrainingDriverError> {
    if config.host.is_some() {
        return Err(invalid("an M5 run.json never records a host"));
    }
    let Some(binding) = &config.m5 else {
        // Only test builds' driver fixtures open an M5 plan without its binding.
        #[cfg(feature = "m5-driver-fixtures")]
        if config.unbound_m5_fixture {
            return Ok(());
        }
        return Err(invalid(
            "an M5 run needs its binding of build, pilot config, Q8 sizes and lineage",
        ));
    };
    let (phase, lineage) = m5_run_phase(&config.run).ok_or_else(|| invalid("invalid M5 run id"))?;
    binding.sizing.verify()?;
    if [&binding.build_record_sha256, &binding.pilot_config_sha256]
        .into_iter()
        .chain(binding.gate_config_sha256.as_ref())
        .any(|pin| !is_sha256_hex(pin))
    {
        return Err(invalid("invalid M5 build or pilot config pin"));
    }
    if config.label != M5_LABEL
        || config.segment != phase.segment()
        || binding.lineage != lineage
        || config.update_range != [0, binding.sizing.updates(phase)]
        || config.marks != binding.sizing.marks(phase)
    {
        return Err(invalid("M5 run plan differs from its run id or Q8 record"));
    }
    // PR5 (D11.5 item 3; rulings Q4): no M5 run switches pilots inside itself.
    // K2 is the gate's run from update 0 and the only one that binds the gate's
    // config digest; it continues K1 of its own lineage (`continues`), never a
    // builder, and no other run carries `continues`.
    let k2 = phase == M5Phase::K2;
    let continues_ok = match &config.continues {
        Some(continues) => {
            k2 && continues.run == m5_run_id(M5Phase::K1, lineage)
                && is_sha256_hex(&continues.final_state_sha256)
        }
        None => true,
    };
    if config.pilot.switch.is_some()
        || k2 != binding.gate_config_sha256.is_some()
        || !continues_ok
        || (k2 && config.boundary.is_some())
        || !matches!(
            config.pilot.initial,
            super::PilotSelection::Checkpoint { .. }
        )
    {
        return Err(invalid(
            "an M5 run plays one checkpoint pilot; only K2, which continues its lineage's K1, binds the gate's",
        ));
    }
    if config.pod_record_version != PodRecordVersion::V3
        || config.pilot_sample_denom != M5_PILOT_SAMPLE_DENOM
        || config.host_loss_policy != HostLossPolicy::ReplayInterruptedBatch
        || config.fill_pod_tails
        || !matches!(config.tripwire, TripwireMode::Full { .. })
    {
        return Err(invalid(
            "M5 requires v3 records, 1/16 sampling, L3 recovery, Full mode and no tail filling",
        ));
    }
    Ok(())
}
