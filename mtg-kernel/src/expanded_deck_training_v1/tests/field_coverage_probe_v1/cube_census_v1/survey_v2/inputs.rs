//! The permit, its input files and the checks before the first reset.
//!
//! [`start`] is the only way to a [`Started`], and `run.rs` plays nothing
//! else. Its order is fixed. Digests and formats come first, then what the
//! permit may do (the rules file, the lock on the whole range, then the card
//! list), the deck rows, the policy, the card database with its names, the
//! executable and the pool. Until then nothing exists on disk and no deck was
//! made. After that come the run folder with `started.json`, the decks, the
//! comparison with the given files and `start_checks.json`.
//!
//! Section numbers are those of `tools/cube_v1/SURVEY_FORMATS.md`.

use super::run::{measure, Folder};
use super::*;
use crate::card_def::CARD_DEFS;
use serde::de::DeserializeOwned;

const REAL_LIST: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../data/cube_v1/mtgo_vintage_cube_20261007.json"
));

/// Every class of section 5.3 except `natural`, ascending.
const STOP_CLASSES: [&str; 10] = [
    "broken_check",
    "panic",
    "refusal_encoding",
    "refusal_other",
    "refused_configuration",
    "refused_session",
    "step_error",
    "terminal_before_menu",
    "terminal_halted",
    "terminal_limit",
];

/// What a permit's approvals say about the hand profile (section 2.5). The
/// first digest is that of the option's text, and a test computes it. The other
/// two are digests of files that are not public.
const HAND_PROFILE: [(&str, &str); 3] = [
    (
        "hand-option",
        "40e6d22b0d1c535c75ad4f63cd630ba237ec8e3d4c07a1a82d4de3981c0a5588",
    ),
    (
        "hand-profile",
        "78e89d96791381c9b0737e6824f32e3533d1fa28b1f3b58cc1ff4432aa969296",
    ),
    (
        "hand-profile-signature",
        "2a4a106db58e0672e7f3bb8ccfb13bee3603f76a0fe9672c34ef7b197d24daf9",
    ),
];

/// What the permit of a crash check names besides the hand profile. Its files
/// can change from round to round, so only the names are fixed.
pub(super) const CRASH_CHECK_APPROVALS: [&str; 3] =
    ["crash-check-review", "crash-check-rules", "owner-answer"];

/// A file, named from the folder of the file that holds this.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRef {
    path: String,
    sha256: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Approval {
    name: String,
    sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Purpose {
    Rehearsal,
    Survey,
    Confirmation,
    CrashCheck,
    CrashCheckRehearsal,
}

impl Purpose {
    fn is_rehearsal(self) -> bool {
        matches!(self, Self::Rehearsal | Self::CrashCheckRehearsal)
    }

    fn is_crash_check(self) -> bool {
        matches!(self, Self::CrashCheck | Self::CrashCheckRehearsal)
    }

    /// What a refusal calls a run that is no rehearsal.
    fn real_run(self) -> &'static str {
        if self.is_crash_check() {
            "a crash check"
        } else {
            "a survey or confirmation"
        }
    }
}

/// Section 2.2.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Deal {
    schema: String,
    purpose: Purpose,
    first: u64,
    count: u64,
    max_physical_decisions: u64,
    max_policy_steps: u64,
    cube_list: FileRef,
    gaps: FileRef,
    removals: FileRef,
    card_ids: FileRef,
    reference_card_ids: Option<FileRef>,
    approvals: Vec<Approval>,
}

/// Section 2.3.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolFile {
    schema: String,
    kernel_carddb_hash: String,
    rows: Vec<PoolRow>,
    basics: Vec<BasicRow>,
    omitted: Vec<OmittedRow>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PoolRow {
    name: String,
    id: u16,
    colours: String,
    land: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BasicRow {
    name: String,
    id: u16,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OmittedRow {
    name: String,
    reasons: Vec<Reason>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Reason {
    Gap,
    Removal,
    Multicolor,
}

/// In the order of section 2.6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Screen,
    Repeat,
    Final,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Policy {
    feature_contract_digest: String,
    parameters_sha256: String,
}

/// Section 2.5.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Permit {
    schema: String,
    deal: FileRef,
    pool: FileRef,
    decks: FileRef,
    rules: FileRef,
    phase: Phase,
    workers: u64,
    source_commit: Option<String>,
    executable_sha256: Option<String>,
    policy: Policy,
    approvals: Vec<Approval>,
    out_dir: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    Draft,
    Signed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Treatment {
    Stop,
    Void,
}

/// In the order of section 2.6.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum NameField {
    Cards,
    LastApplied,
    LastSourced,
}

/// Section 2.6.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Rules {
    schema: String,
    status: Status,
    approval_sha256: Option<String>,
    classes: BTreeMap<String, Treatment>,
    name_fields: Vec<NameField>,
    name_phases: Vec<Phase>,
    screen_workers: Vec<u64>,
    repeats: u64,
    screen_count: u64,
    final_count: u64,
}

fn is_hex(text: &str, digits: usize) -> bool {
    text.len() == digits
        && text
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// Ascending, with nothing twice.
fn ascending<T: PartialOrd>(items: &[T]) -> bool {
    items.windows(2).all(|pair| pair[0] < pair[1])
}

/// The path that `text` names in `file`. Section 1: `/` between parts, none of
/// them empty, `.` or `..`, no backslash and no colon.
fn beside(file: &Path, text: &str) -> Result<PathBuf, String> {
    let plain =
        !text.contains(['\\', ':']) && text.split('/').all(|part| !matches!(part, "" | "." | ".."));
    ensure(plain, &format!("{text:?} is not a path by section 1"))?;
    Ok(file.parent().unwrap_or(Path::new("")).join(text))
}

/// The bytes that are checked are the bytes that are used: no file is read
/// twice.
fn read_pinned(path: &Path, sha256: &str, what: &str) -> Result<Vec<u8>, String> {
    let bytes = fs::read(path).map_err(|error| format!("{what}: {error}"))?;
    let actual = sha(&bytes);
    ensure(
        actual == sha256,
        &format!("{what}: the digest is {actual}, not {sha256}"),
    )?;
    Ok(bytes)
}

impl FileRef {
    /// `holder` is the file that names this one.
    fn read(&self, holder: &Path, what: &str) -> Result<Vec<u8>, String> {
        read_pinned(&beside(holder, &self.path)?, &self.sha256, what)
    }
}

/// Reads a file of sections 2.2 to 2.6. A repeated or missing key, another
/// layout, or an array in place of an object, does not give the same bytes
/// again.
fn parse<T: DeserializeOwned + Serialize>(
    bytes: &[u8],
    schema: &str,
    what: &str,
) -> Result<T, String> {
    let value: T = serde_json::from_slice(bytes).map_err(|error| format!("{what}: {error}"))?;
    let again = serde_json::to_value(&value).map_err(err)?;
    ensure(
        canonical(&again) == bytes,
        &format!("{what} is not in canonical form"),
    )?;
    ensure(
        again["schema"] == schema,
        &format!("{what}: the schema is not {schema}"),
    )?;
    Ok(value)
}

/// Reads a file of section 2.1: any layout and extra keys, but no key twice.
fn parse_existing(bytes: &[u8], what: &str) -> Result<Value, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("{what}: {error}"))?;
    crate::rl::parse_strict_json_value(text).map_err(|error| format!("{what}: {error}"))
}

fn check_approvals(approvals: &[Approval], what: &str) -> Result<(), String> {
    let names: Vec<&str> = approvals.iter().map(|row| row.name.as_str()).collect();
    ensure(
        ascending(&names) && approvals.iter().all(|row| is_hex(&row.sha256, 64)),
        &format!("{what}: approvals are not names in ascending order with digests"),
    )
}

/// A real permit names the hand profile, and that of a crash check three more
/// files. A rehearsal may leave these rows out, but it cannot give a row of the
/// hand profile another digest.
fn check_permit_approvals(approvals: &[Approval], purpose: Purpose) -> Result<(), String> {
    let find = |name: &str| approvals.iter().find(|row| row.name == name);
    let more = CRASH_CHECK_APPROVALS
        .iter()
        .filter(|_| purpose.is_crash_check());
    let run = purpose.real_run();
    for name in HAND_PROFILE.iter().map(|(name, _)| name).chain(more) {
        ensure(
            purpose.is_rehearsal() || find(name).is_some(),
            &format!("{run} needs {name} in the permit's approvals"),
        )?;
    }
    for (name, sha256) in HAND_PROFILE {
        ensure(
            find(name).is_none_or(|row| row.sha256 == sha256),
            &format!("permit: the digest of {name} in approvals is not {sha256}"),
        )?;
    }
    Ok(())
}

/// Only the reader applies the rules to a result. The permit binds them, so a
/// run must not start with a file that the reader will refuse. Whether they ask
/// for this run, and whether a draft is enough, is up to [`allow`].
fn check_rules(bytes: &[u8]) -> Result<Rules, String> {
    let rules: Rules = parse(bytes, "cube_survey_rules/v1", "rules")?;
    ensure(
        match rules.approval_sha256.as_deref() {
            Some(sha256) => rules.status == Status::Signed && is_hex(sha256, 64),
            None => rules.status == Status::Draft,
        },
        "rules: approval_sha256 does not fit the status",
    )?;
    ensure(
        rules.classes.keys().eq(STOP_CLASSES),
        "rules: classes are not the ten classes of a stop",
    )?;
    for class in ["panic", "broken_check"] {
        ensure(
            rules.classes[class] == Treatment::Void,
            &format!("rules: {class} is not void"),
        )?;
    }
    ensure(
        !rules.name_fields.is_empty() && ascending(&rules.name_fields),
        "rules: name_fields",
    )?;
    ensure(
        !rules.name_phases.is_empty()
            && ascending(&rules.name_phases)
            && !rules.name_phases.contains(&Phase::Repeat),
        "rules: name_phases",
    )?;
    ensure(
        !rules.screen_workers.is_empty()
            && ascending(&rules.screen_workers)
            && rules.screen_workers.iter().all(|n| (1..=64).contains(n)),
        "rules: screen_workers",
    )?;
    for (count, bounds, name) in [
        (rules.repeats, 0..=64, "repeats"),
        (rules.screen_count, 1..=100_000, "screen_count"),
        (rules.final_count, 1..=100_000, "final_count"),
    ] {
        ensure(
            bounds.contains(&count),
            &format!("rules: {name} is not in {bounds:?}"),
        )?;
    }
    Ok(rules)
}

/// `(name, group)` in list order.
fn list_rows(list: &Value) -> Result<Vec<(String, String)>, String> {
    ensure(
        list["schema"] == "cube_list/v1",
        "cube_list: the schema is not cube_list/v1",
    )?;
    // A basic land counts as a name that is already taken.
    let mut names = BTreeSet::from(BASIC_NAMES.map(str::to_owned));
    list["cards"]
        .as_array()
        .ok_or("cube_list: there are no cards")?
        .iter()
        .map(|row| {
            let text = |key: &str| {
                row[key]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("cube_list: a card has no {key}"))
            };
            let (name, group) = (text("name")?, text("group")?);
            ensure(
                names.insert(name.clone()),
                &format!("cube_list: {name:?} is there twice, or is a basic land"),
            )?;
            Ok((name, group))
        })
        .collect()
}

/// The real Cube list, only to recognize it.
pub(super) fn real_rows() -> Result<BTreeSet<(String, String)>, String> {
    let rows = list_rows(&parse_existing(REAL_LIST, "the real list")?)?;
    Ok(rows.into_iter().collect())
}

struct IdRow {
    name: String,
    /// `None` exactly when the build that made the file has no definition.
    id: Option<u16>,
    land: bool,
}

struct CardIds {
    kernel_carddb_hash: String,
    /// The list in its order, then the five basics.
    rows: Vec<IdRow>,
}

impl CardIds {
    fn new(file: &Value, list: &[(String, String)], what: &str) -> Result<Self, String> {
        ensure(
            file["schema"] == "cube_card_ids/v1",
            &format!("{what}: the schema is not cube_card_ids/v1"),
        )?;
        let hash = file["kernel_carddb_hash"]
            .as_str()
            .filter(|hash| is_hex(hash, 16))
            .ok_or_else(|| format!("{what}: kernel_carddb_hash is not 16 hexadecimal digits"))?;
        let cards = file["cards"]
            .as_array()
            .ok_or_else(|| format!("{what}: there are no cards"))?;
        ensure(
            cards.len() == list.len() + BASIC_NAMES.len(),
            &format!("{what}: {} rows for {} cards", cards.len(), list.len()),
        )?;
        let names = list.iter().map(|row| row.0.as_str()).chain(BASIC_NAMES);
        let rows = cards
            .iter()
            .zip(names)
            .map(|(row, name)| {
                // `Some(None)` is a null. A key that is missing is refused.
                let id = match row.get("card_id") {
                    Some(Value::Null) => Some(None),
                    Some(id) => id.as_u64().and_then(|id| u16::try_from(id).ok()).map(Some),
                    None => None,
                };
                match (
                    id,
                    row["is_land"].as_bool(),
                    row["has_definition"].as_bool(),
                ) {
                    (Some(id), Some(land), Some(defined))
                        if row["name"] == name && id.is_some() == defined =>
                    {
                        Ok(IdRow {
                            name: name.to_owned(),
                            id,
                            land,
                        })
                    }
                    _ => Err(format!("{what}: {row} is not a row for {name:?}")),
                }
            })
            .collect::<Result<Vec<_>, String>>()?;
        let mut seen = BTreeSet::new();
        for id in rows.iter().filter_map(|row| row.id) {
            ensure(
                seen.insert(id),
                &format!("{what}: two names have the card ID {id}"),
            )?;
        }
        Ok(Self {
            kernel_carddb_hash: hash.to_owned(),
            rows,
        })
    }
}

/// A deal and the files it names, with every digest and format checked.
struct DealFiles {
    deal: Deal,
    /// As given, for `cube_pool_v1`.
    list: Value,
    gaps: Value,
    /// `(name, group)` in list order.
    rows: Vec<(String, String)>,
    gap_names: BTreeSet<String>,
    removals: BTreeSet<String>,
    ids: CardIds,
}

impl DealFiles {
    fn read(path: &Path, sha256: &str) -> Result<Self, String> {
        let deal: Deal = parse(
            &read_pinned(path, sha256, "deal")?,
            "cube_survey_deal/v1",
            "deal",
        )?;
        ensure(
            (1..=100_000).contains(&deal.count),
            "deal: count is not 1 to 100,000",
        )?;
        ensure(
            deal.max_physical_decisions > 0 && deal.max_policy_steps > 0,
            "deal: a limit is 0",
        )?;
        check_approvals(&deal.approvals, "deal")?;
        let existing = |file: &FileRef, what: &str| parse_existing(&file.read(path, what)?, what);

        let list = existing(&deal.cube_list, "cube_list")?;
        let rows = list_rows(&list)?;
        let names: BTreeSet<&str> = rows.iter().map(|row| row.0.as_str()).collect();

        let gaps = existing(&deal.gaps, "gaps")?;
        ensure(
            gaps["schema"] == "cube_coverage_gaps/v1",
            "gaps: the schema is not cube_coverage_gaps/v1",
        )?;
        let mut gap_names = BTreeSet::new();
        for key in GAP_KEYS {
            gap_names.extend(string_list(&gaps[key], &format!("gaps: {key}"))?);
        }
        for name in &gap_names {
            ensure(
                names.contains(name.as_str()),
                &format!("gaps: {name:?} is not on the list"),
            )?;
        }

        let removals = string_list(&existing(&deal.removals, "removals")?, "removals")?;
        // Each one is looked for behind the one before it.
        let mut rest = rows.iter();
        for name in &removals {
            ensure(
                rest.any(|row| row.0 == *name),
                &format!("removals: {name:?} is not on the list, or not in its order"),
            )?;
        }

        let ids = existing(&deal.card_ids, "card_ids")?;
        let ids = CardIds::new(&ids, &rows, "card_ids")?;
        // Only the rebuild uses the second file.
        if let Some(file) = &deal.reference_card_ids {
            let what = "reference_card_ids";
            CardIds::new(&existing(file, what)?, &rows, what)?;
        }
        Ok(Self {
            deal,
            list,
            gaps,
            rows,
            gap_names,
            removals: removals.into_iter().collect(),
            ids,
        })
    }
}

/// A permit and everything it names. The rows of the deck file are not read
/// yet: section 3 comes first.
struct PermitFiles {
    permit: Permit,
    /// Where the run folder goes.
    out_dir: PathBuf,
    files: DealFiles,
    rules: Rules,
    pool: Value,
    decks: Vec<u8>,
}

impl PermitFiles {
    fn read(path: &Path, sha256: &str) -> Result<Self, String> {
        let permit: Permit = parse(
            &read_pinned(path, sha256, "permit")?,
            "cube_survey_permit/v1",
            "permit",
        )?;
        ensure(
            (1..=64).contains(&permit.workers),
            "permit: workers is not 1 to 64",
        )?;
        ensure(
            permit
                .source_commit
                .as_deref()
                .is_none_or(|commit| is_hex(commit, 40)),
            "permit: source_commit is not 40 hexadecimal digits",
        )?;
        check_approvals(&permit.approvals, "permit")?;
        let out_dir = beside(path, &permit.out_dir)?;
        let files = DealFiles::read(&beside(path, &permit.deal.path)?, &permit.deal.sha256)?;
        let pool: PoolFile = parse(
            &permit.pool.read(path, "pool")?,
            "cube_survey_pool/v1",
            "pool",
        )?;
        let rules = check_rules(&permit.rules.read(path, "rules")?)?;
        let decks = permit.decks.read(path, "decks")?;
        Ok(Self {
            out_dir,
            files,
            rules,
            pool: serde_json::to_value(pool).map_err(err)?,
            decks,
            permit,
        })
    }
}

/// The one place that decides what a permit may do. It gives the numbers of
/// the deal's games, or a refusal for the whole deal.
fn allow(
    program: &Program<'_>,
    permit: &Permit,
    rules: &Rules,
    files: &DealFiles,
) -> Result<Vec<AdmittedSeed>, String> {
    let deal = &files.deal;
    let purpose = deal.purpose;
    let pipes = program.pipes.borrow().len() as u64;
    if purpose.is_crash_check() {
        ensure(
            pipes == permit.workers,
            "a crash check needs its start script, tools/cube_v1/crash_check.py, \
             and a pipe for each worker",
        )?;
        ensure(permit.phase != Phase::Repeat, "a crash check has no repeat")?;
    } else {
        ensure(pipes == 0, "only a crash check hands its rows to pipes")?;
    }
    ensure(
        permit.phase != Phase::Repeat || permit.workers == 1,
        "a repeat has exactly one worker",
    )?;
    // The reader refuses a run that the rules do not ask for, but only when it
    // is over.
    let (count, run) = match permit.phase {
        Phase::Screen | Phase::Repeat => (rules.screen_count, "a screen or repeat"),
        Phase::Final => (rules.final_count, "a final run"),
    };
    ensure(
        deal.count == count,
        &format!(
            "the deal's count is {}, but the rules want {count} for {run}",
            deal.count
        ),
    )?;
    ensure(
        permit.phase != Phase::Screen || rules.screen_workers.contains(&permit.workers),
        &format!("the rules list no screen with {} workers", permit.workers),
    )?;
    ensure(
        permit.phase != Phase::Repeat || rules.repeats > 0,
        "the rules want no repeat",
    )?;
    check_permit_approvals(&permit.approvals, purpose)?;
    if !purpose.is_rehearsal() {
        let run = purpose.real_run();
        ensure(
            !program.hosted,
            &format!("{run} never runs where CI or GITHUB_ACTIONS is set"),
        )?;
        ensure(
            purpose != Purpose::Confirmation || permit.phase == Phase::Final,
            "a confirmation is always final",
        )?;
        ensure(
            !deal.approvals.is_empty(),
            &format!("{run} needs approvals in the deal"),
        )?;
        ensure(
            permit.source_commit.is_some() && permit.executable_sha256.is_some(),
            &format!("{run} names its commit and its executable"),
        )?;
        // The reader never accepts such a run, and its numbers would be spent.
        ensure(
            rules.status == Status::Signed,
            &format!("{run} needs signed rules, not a draft"),
        )?;
        if purpose.is_crash_check() {
            // No name is on a list twice, so these are the same rows.
            let rows = &files.rows;
            ensure(
                rows.len() == program.real_rows.len()
                    && rows.iter().all(|row| program.real_rows.contains(row)),
                "a crash check uses the real Cube list and no other",
            )?;
            return program.lock.admit_crash_check(deal.first, deal.count);
        }
        return program.lock.admit_reserved(deal.first, deal.count);
    }
    let seeds = program.lock.admit_rehearsal(deal.first, deal.count)?;
    if purpose == Purpose::CrashCheckRehearsal {
        let names: BTreeSet<&String> = program.real_rows.iter().map(|(name, _)| name).collect();
        let found = files.rows.iter().find(|(name, _)| names.contains(name));
        if let Some((name, _)) = found {
            return Err(format!(
                "{name:?} is on the real Cube list, so no rehearsal of a crash check may use it"
            ));
        }
    }
    let real = files
        .rows
        .iter()
        .filter(|row| program.real_rows.contains(*row))
        .count();
    ensure(
        2 * real <= files.rows.len(),
        &format!(
            "a rehearsal never uses the real Cube list: {real} of {} rows are on it",
            files.rows.len()
        ),
    )?;
    Ok(seeds)
}

/// What the kernel reports for the scoring policy. The contract is the one it
/// scores under, not the one its weights were imported with.
pub(super) fn measured_policy(base: &FrozenPlayPolicyV1) -> Policy {
    Policy {
        feature_contract_digest: base
            .feature_identity_v1()
            .feature_contract_digest
            .to_owned(),
        parameters_sha256: base.actual_model_identity_v1().model_parameter_sha256,
    }
}

/// The program's own pool, for the dealer and as section 2.3 records it.
fn own_pool(files: &DealFiles) -> Result<(CubePoolV1, Value), String> {
    let ids: BTreeMap<&str, &IdRow> = files
        .ids
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row))
        .collect();
    let lookup = |name: &str| {
        let row = ids.get(name)?;
        Some((row.id?, row.land))
    };
    let pool = cube_pool_v1(&files.list, &files.gaps, &files.removals, &lookup)?;
    let omitted: Vec<OmittedRow> = files
        .rows
        .iter()
        .filter_map(|(name, group)| {
            let reasons: Vec<Reason> = [
                (files.gap_names.contains(name), Reason::Gap),
                (files.removals.contains(name), Reason::Removal),
                (group == "Multicolor", Reason::Multicolor),
            ]
            .into_iter()
            .filter_map(|(applies, reason)| applies.then_some(reason))
            .collect();
            (!reasons.is_empty()).then(|| OmittedRow {
                name: name.clone(),
                reasons,
            })
        })
        .collect();
    // The record is made here and the pool in `cube_pool_v1`. Both must leave
    // out the same cards.
    let left_out: BTreeSet<&str> = omitted.iter().map(|row| row.name.as_str()).collect();
    ensure(
        files
            .rows
            .iter()
            .map(|row| row.0.as_str())
            .filter(|name| !left_out.contains(name))
            .eq(pool.cards.iter().map(|card| card.name.as_str())),
        "the pool does not hold exactly the cards that are not omitted",
    )?;
    let record = PoolFile {
        schema: "cube_survey_pool/v1".to_owned(),
        kernel_carddb_hash: files.ids.kernel_carddb_hash.clone(),
        rows: pool
            .cards
            .iter()
            .map(|card| PoolRow {
                name: card.name.clone(),
                id: card.id,
                colours: colour_letters(card.colours),
                land: card.land,
            })
            .collect(),
        basics: BASIC_NAMES
            .iter()
            .zip(pool.basics)
            .map(|(name, id)| BasicRow {
                name: (*name).to_owned(),
                id,
            })
            .collect(),
        omitted,
    };
    Ok((pool, serde_json::to_value(record).map_err(err)?))
}

/// The row of `decks.jsonl` for one game with these two decks.
fn deck_row(deal: &Deal, index: usize, seed: u64, decks: &[ExpandedDeckListV1; 2]) -> Value {
    json!({"profile": "cube-hand/v2", "index": index, "episode": {
        "id": format!("cube-census-{seed:016x}"),
        "seed": seed, "starting_player": seed & 1, "learner_seat": 0,
        "registered": decks, "selected": decks, "postboard": false,
        "max_physical_decisions": deal.max_physical_decisions,
        "max_policy_steps": deal.max_policy_steps,
        "max_stack_objects": MAX_STACK_OBJECTS,
        "opening": "london-v1", "mulligan_modes": ["learned", "learned"],
        "deck_format": "limited40-v1",
        "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
        "cube_flat_action_contract": true, "flat_v9": true,
        "hand_knowledge_by_name_v2": true
    }})
}

/// The same row with the decks that the program deals.
fn own_row(
    deal: &Deal,
    pool: &CubePoolV1,
    index: usize,
    seed: AdmittedSeed,
) -> Result<Value, String> {
    let pair = deal_pair_v1(pool, seed)?;
    check_deal_v1(pool, &pair)?;
    let seed = seed.get();
    let decks = [0, 1].map(|seat| deck_list(&pair[seat], pool, seed, seat));
    Ok(deck_row(deal, index, seed, &decks))
}

/// Splits the given `decks.jsonl` and checks each row. What the two decks hold
/// is compared later, when a difference can be recorded. Everything else in a
/// row follows from the deal, so another value there is a broken format.
fn deck_lines<'a>(
    deal: &Deal,
    seeds: &[AdmittedSeed],
    decks: &'a [u8],
) -> Result<Vec<&'a [u8]>, String> {
    let lines: Vec<&[u8]> = decks.split(|byte| *byte == b'\n').collect();
    ensure(
        lines.len() == seeds.len(),
        &format!("decks: {} rows for {} games", lines.len(), seeds.len()),
    )?;
    for (index, (line, seed)) in lines.iter().zip(seeds).enumerate() {
        let place = format!("decks[{index}]");
        let given: Value =
            serde_json::from_slice(line).map_err(|error| format!("{place}: {error}"))?;
        let held: [ExpandedDeckListV1; 2] =
            serde_json::from_value(given["episode"]["registered"].clone())
                .map_err(|error| format!("{place}.episode.registered: {error}"))?;
        let row = deck_row(deal, index, seed.get(), &held);
        if let Some(difference) = first_difference(&place, Some(&given), Some(&row)) {
            return Err(difference);
        }
        ensure(
            canonical(&row) == *line,
            &format!("{place} is not in canonical form"),
        )?;
    }
    Ok(lines)
}

/// The first place where two values differ, in the order of the canonical text.
fn first_difference(place: &str, given: Option<&Value>, own: Option<&Value>) -> Option<String> {
    if given == own {
        return None;
    }
    match (given, own) {
        (Some(Value::Object(given)), Some(Value::Object(own))) => {
            let keys: BTreeSet<&String> = given.keys().chain(own.keys()).collect();
            keys.into_iter().find_map(|key| {
                first_difference(&format!("{place}.{key}"), given.get(key), own.get(key))
            })
        }
        (Some(Value::Array(given)), Some(Value::Array(own))) => (0..given.len().max(own.len()))
            .find_map(|at| first_difference(&format!("{place}[{at}]"), given.get(at), own.get(at))),
        _ => {
            let [given, own] = [given, own]
                .map(|value| value.map_or_else(|| "nothing".to_owned(), Value::to_string));
            Some(format!("{place}: given {given}, own {own}"))
        }
    }
}

/// Stop rows name a card by its ID, from the same table. The reader compares
/// those names with the card ID file, so with another name there the run would
/// be for nothing.
fn check_names(ids: &CardIds) -> Result<(), String> {
    for (row, id) in ids.rows.iter().filter_map(|row| Some((row, row.id?))) {
        let own = CARD_DEFS.get(usize::from(id)).map(|def| def.name);
        ensure(
            own == Some(row.name.as_str()),
            &format!(
                "card_ids: the ID {id} of {:?} is {own:?} in this build",
                row.name
            ),
        )?;
    }
    Ok(())
}

/// The first card that this build knows and the card ID file does not, or that
/// has another land flag there. The equal database hash alone does not show
/// that nobody changed a row.
fn first_other_card(ids: &CardIds) -> Option<String> {
    let columns = |id: Option<u16>, land: bool| json!({"card_id": id, "is_land": land});
    ids.rows.iter().enumerate().find_map(|(at, row)| {
        let own = build_lookup(&row.name);
        first_difference(
            &format!("card_ids.cards[{at}]"),
            Some(&columns(row.id, row.land)),
            Some(&columns(own.map(|own| own.0), own.is_some_and(|own| own.1))),
        )
    })
}

/// A permit that passed every check, with its open run folder. The fields are
/// private to this file, so only [`start`] makes one.
#[derive(Debug)]
pub(super) struct Started {
    folder: Folder,
    workers: usize,
    games: Vec<Game>,
}

impl Started {
    pub(super) fn into_parts(self) -> (Folder, usize, Vec<Game>) {
        (self.folder, self.workers, self.games)
    }
}

/// Everything before the first reset.
pub(super) fn start(program: &Program<'_>, path: &Path, sha256: &str) -> Result<Started, String> {
    let PermitFiles {
        permit,
        out_dir,
        files,
        rules,
        pool: given_pool,
        decks,
    } = PermitFiles::read(path, sha256)?;
    let deal = &files.deal;
    let seeds = allow(program, &permit, &rules, &files)?;
    let lines = deck_lines(deal, &seeds, &decks)?;
    let policy = measured_policy(program.base);
    ensure(
        policy == permit.policy,
        &format!("the scoring policy is {policy:?}, not {:?}", permit.policy),
    )?;
    let carddb = format!("{KERNEL_CARDDB_HASH:016x}");
    ensure(
        files.ids.kernel_carddb_hash == carddb,
        &format!(
            "the card database of this build is {carddb}, not {}",
            files.ids.kernel_carddb_hash
        ),
    )?;
    check_names(&files.ids)?;
    let (_, executable) = measure(&program.executable)?;
    ensure(
        permit
            .executable_sha256
            .as_ref()
            .is_none_or(|sha256| *sha256 == executable),
        &format!("the digest of this executable is {executable}"),
    )?;
    let (pool, record) = own_pool(&files)?;

    let mut folder = Folder::create(out_dir)?;
    folder.write(
        "started.json",
        &json!({
            "schema": "cube_survey_started/v1",
            "permit_sha256": sha256,
            "executable_sha256": executable,
            "kernel_carddb_hash": carddb,
            "policy": policy,
            "inputs": {
                "deal": permit.deal.sha256,
                "pool": permit.pool.sha256,
                "decks": permit.decks.sha256,
                "rules": permit.rules.sha256,
                "cube_list": deal.cube_list.sha256,
                "gaps": deal.gaps.sha256,
                "removals": deal.removals.sha256,
                "card_ids": deal.card_ids.sha256,
                "reference_card_ids": deal.reference_card_ids.as_ref().map(|file| &file.sha256),
            },
        }),
    )?;

    let mut difference = first_other_card(&files.ids)
        .or_else(|| first_difference("pool", Some(&given_pool), Some(&record)));
    let mut digest = Sha256::new();
    let mut games = Vec::with_capacity(lines.len());
    for (index, (seed, line)) in seeds.into_iter().zip(lines).enumerate() {
        program.dealt.set(program.dealt.get() + 1);
        let mut row = own_row(deal, &pool, index, seed)?;
        let bytes = canonical(&row);
        if index > 0 {
            digest.update(b"\n");
        }
        digest.update(&bytes);
        if difference.is_none() && bytes != line {
            let given: Value = serde_json::from_slice(line).map_err(err)?;
            difference = first_difference(&format!("decks[{index}]"), Some(&given), Some(&row));
        }
        games.push(Game {
            index: index as u64,
            episode: serde_json::from_value(row["episode"].take()).map_err(err)?,
        });
    }
    let pool_sha256 = sha(&canonical(&record));
    let decks_sha256 = hex(&digest.finalize());
    // Equal rows have equal digests. This only says that the rows above were
    // compared with the files that the permit names.
    for (file, given, own) in [
        ("pool", &permit.pool.sha256, &pool_sha256),
        ("decks", &permit.decks.sha256, &decks_sha256),
    ] {
        if difference.is_none() && given != own {
            difference = Some(format!("{file}: given digest {given}, own {own}"));
        }
    }
    let compared = || match &difference {
        Some(difference) => Err(format!("the given files differ: {difference}")),
        None => Ok(()),
    };
    // The start script of a crash check learns of a difference only from the
    // program's last line. That line must not depend on room for a file.
    if deal.purpose.is_crash_check() {
        compared()?;
    }
    folder.write(
        "start_checks.json",
        &json!({
            "schema": "cube_survey_start_checks/v1",
            "pool": record,
            "pool_sha256": pool_sha256,
            "decks_sha256": decks_sha256,
            "games": deal.count,
            "difference": difference,
        }),
    )?;
    compared()?;
    // A repeat checks the whole deal and plays only its first game.
    if permit.phase == Phase::Repeat {
        games.truncate(1);
    }
    Ok(Started {
        folder,
        workers: usize::try_from(permit.workers).map_err(err)?,
        games,
    })
}

/// The pool and deck files that the program would write for a rehearsal deal.
/// The tests use them in place of the rebuild's, and check them against the
/// committed sample.
pub(super) fn own_files(path: &Path) -> (Vec<u8>, Vec<u8>) {
    let files = DealFiles::read(path, &sha(&fs::read(path).unwrap())).unwrap();
    let (pool, record) = own_pool(&files).unwrap();
    let deal = &files.deal;
    let rows: Vec<Vec<u8>> = CUBE_SEED_LOCK_V1
        .admit_rehearsal(deal.first, deal.count)
        .unwrap()
        .into_iter()
        .enumerate()
        .map(|(index, seed)| canonical(&own_row(deal, &pool, index, seed).unwrap()))
        .collect();
    (canonical(&record), rows.join(&b'\n'))
}

mod tests {
    use super::super::rehearsal::{names_in, program, read_json, unchanged, Case, Kit};
    use super::*;
    use crate::cube_seed_guard_v1::CUBE_CRASH_CHECK_SEEDS_V1;

    const SAMPLE: &str = "tools/cube_v1/tests/fixtures/survey_deal_v1";

    /// Stands in for the play loop where no game may be reached.
    fn no_game(
        _: &FrozenPlayPolicyV1,
        game: &Game,
        _: &mut LedgerSink<'_>,
    ) -> Result<Played, String> {
        panic!("game {} was played", game.index)
    }

    /// What the program says when it refuses this case. It made no deck, no run
    /// folder and so no game.
    fn refusal(program: &Program<'_>, case: &Case) -> String {
        let dealt = program.dealt.get();
        let refusal = execute(program, &case.permit, &case.sha256).unwrap_err();
        assert_eq!(program.dealt.get(), dealt, "{refusal}");
        assert!(!case.run.exists(), "{refusal}");
        refusal
    }

    /// The games of a case that passes every start check.
    fn accepted(program: &Program<'_>, case: &Case) -> Vec<Game> {
        let (_, _, games) = start(program, &case.permit, &case.sha256)
            .unwrap()
            .into_parts();
        games
    }

    /// Here a JSON Lines file is the array of its rows.
    fn decode(name: &str, bytes: &[u8]) -> Value {
        if name.ends_with(".jsonl") {
            bytes
                .split(|byte| *byte == b'\n')
                .map(|row| serde_json::from_slice::<Value>(row).unwrap())
                .collect()
        } else {
            serde_json::from_slice(bytes).unwrap()
        }
    }

    fn encode(name: &str, value: &Value) -> Vec<u8> {
        match value {
            Value::Array(rows) if name.ends_with(".jsonl") => {
                rows.iter().map(canonical).collect::<Vec<_>>().join(&b'\n')
            }
            _ => canonical(value),
        }
    }

    /// Puts `new` at a JSON pointer, also where nothing is yet. `None` takes
    /// away what is there.
    fn set(value: &mut Value, place: &str, new: Option<Value>) {
        let (holder, last) = place.rsplit_once('/').unwrap();
        match (value.pointer_mut(holder).unwrap(), new) {
            (Value::Object(fields), Some(new)) => {
                fields.insert(last.to_owned(), new);
            }
            (Value::Object(fields), None) => {
                fields.remove(last).unwrap();
            }
            (Value::Array(rows), Some(new)) => rows[last.parse::<usize>().unwrap()] = new,
            (Value::Array(rows), None) => {
                rows.remove(last.parse::<usize>().unwrap());
            }
            _ => panic!("{place} is in no object or array"),
        }
    }

    /// An edit of single files for [`Kit::write`]. The files stay canonical.
    type Edit = Box<dyn Fn(&str, &mut Vec<u8>)>;

    fn at(file: &'static str, place: &str, new: Option<Value>) -> Edit {
        let place = place.to_owned();
        Box::new(move |name, bytes| {
            if name == file {
                let mut value = decode(name, bytes);
                set(&mut value, &place, new.clone());
                *bytes = encode(name, &value);
            }
        })
    }

    fn swap(file: &'static str, places: [&'static str; 2]) -> Edit {
        Box::new(move |name, bytes| {
            if name == file {
                let mut value = decode(name, bytes);
                let [first, second] = places.map(|place| value.pointer(place).unwrap().clone());
                set(&mut value, places[0], Some(second));
                set(&mut value, places[1], Some(first));
                *bytes = encode(name, &value);
            }
        })
    }

    fn all(edits: Vec<Edit>) -> Edit {
        Box::new(move |name, bytes| {
            for edit in &edits {
                edit(name, bytes);
            }
        })
    }

    /// The same edit in both lists of a game, which must stay equal.
    fn in_both(game: usize, place: &str, new: &Value) -> Edit {
        let edits = ["registered", "selected"].map(|list| {
            let place = format!("/{game}/episode/{list}/{place}");
            at("decks.jsonl", &place, Some(new.clone()))
        });
        all(edits.into())
    }

    fn approval(name: &str) -> Value {
        json!({"name": name, "sha256": "0".repeat(64)})
    }

    /// The rows that a real permit needs.
    fn hand_profile() -> Vec<Value> {
        HAND_PROFILE
            .iter()
            .map(|(name, sha256)| json!({"name": name, "sha256": sha256}))
            .collect()
    }

    /// What the start script of a crash check does, for this number of workers.
    fn give_pipes(program: &Program<'_>, workers: usize) {
        let pipes = (0..workers).map(|_| Box::new(std::io::sink()) as crash_check::Pipe);
        *program.pipes.borrow_mut() = pipes.collect();
    }

    #[test]
    fn issue1342_survey_inputs_remake_the_sample_deal() {
        let deal = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(SAMPLE)
            .join("deal.json");
        let (pool, decks) = own_files(&deal);
        assert!(pool == repo_file(&format!("{SAMPLE}/pool.json")));
        assert!(decks == repo_file(&format!("{SAMPLE}/decks.jsonl")));
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_changed_byte_in_every_file() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let kit = Kit::sample(&base);
        let names = names_in(&kit.write(&unchanged).folder);
        assert_eq!(names.len(), 9);
        for name in names {
            let case = kit.write(&unchanged);
            let path = case.folder.join(&name);
            let mut bytes = fs::read(&path).unwrap();
            *bytes.last_mut().unwrap() ^= 1;
            fs::write(&path, bytes).unwrap();
            let refusal = refusal(&program, &case);
            assert!(refusal.contains(": the digest is "), "{name}: {refusal}");
        }
    }

    #[test]
    fn issue1342_survey_inputs_refuse_unknown_missing_and_repeated_keys() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::sample(&base);
        kit.permit["approvals"] = json!([approval("a")]);
        kit.deal["approvals"] = json!([approval("a")]);
        // The sample passes every format. The first thing that this build cannot
        // accept is its invented card database.
        let sample = kit.write(&unchanged);
        assert!(refusal(&program, &sample).starts_with("the card database "));

        for (file, holder) in [
            ("permit.json", ""),
            ("permit.json", "/deal"),
            ("permit.json", "/policy"),
            ("permit.json", "/approvals/0"),
            ("deal.json", ""),
            ("deal.json", "/gaps"),
            ("deal.json", "/approvals/0"),
            ("pool.json", ""),
            ("pool.json", "/rows/0"),
            ("pool.json", "/basics/0"),
            ("pool.json", "/omitted/0"),
            ("rules.json", ""),
            ("rules.json", "/classes"),
            ("decks.jsonl", "/7"),
            ("decks.jsonl", "/7/episode"),
            ("decks.jsonl", "/7/episode/registered/1"),
        ] {
            let value = decode(file, &fs::read(sample.folder.join(file)).unwrap());
            let keys = value.pointer(holder).unwrap().as_object().unwrap().keys();
            let edits = keys
                .map(|key| at(file, &format!("{holder}/{key}"), None))
                .chain([at(file, &format!("{holder}/unknown"), Some(json!(1)))]);
            let says = file.split_once('.').unwrap().0;
            for edit in edits {
                let refusal = refusal(&program, &kit.write(&*edit));
                assert!(refusal.starts_with(says), "{file} {holder}: {refusal}");
            }
        }

        for (file, says) in [
            ("permit.json", "permit"),
            ("deal.json", "deal"),
            ("pool.json", "pool"),
            ("rules.json", "rules"),
            ("decks.jsonl", "decks[0]"),
            ("list.json", "cube_list"),
            ("gaps.json", "gaps"),
            ("ids.json", "card_ids"),
        ] {
            // The first key and its value once more, in front.
            let case = kit.write(&|name, bytes| {
                if name == file {
                    let row = bytes.split(|byte| *byte == b'\n').next().unwrap();
                    let row: Value = serde_json::from_slice(row).unwrap();
                    let (key, held) = row.as_object().unwrap().iter().next().unwrap();
                    let again = format!("{{{}:{held},", json!(key));
                    *bytes = [again.as_bytes(), &bytes[1..]].concat();
                }
            });
            let refusal = refusal(&program, &case);
            assert!(refusal.starts_with(says), "{file}: {refusal}");
        }
        // The parser itself takes a class that is there twice.
        let case = kit.write(&|name, bytes| {
            if name == "rules.json" {
                let [once, twice] = [r#""classes":{"#, r#""classes":{"panic":"void","#];
                let text = std::str::from_utf8(bytes).unwrap();
                assert!(text.contains(once));
                *bytes = text.replace(once, twice).into_bytes();
            }
        });
        let refused = refusal(&program, &case);
        assert_eq!(refused, "rules is not in canonical form");
    }

    #[test]
    fn issue1342_survey_inputs_accept_only_canonical_files_of_our_own() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let kit = Kit::sample(&base);
        let edits: [fn(&mut Vec<u8>); 3] = [
            |bytes| bytes.push(b'\n'),
            |bytes| bytes.insert(1, b' '),
            |bytes| *bytes = [&b"\xef\xbb\xbf"[..], bytes.as_slice()].concat(),
        ];
        for (file, says) in [
            ("permit.json", "permit"),
            ("deal.json", "deal"),
            ("pool.json", "pool"),
            ("rules.json", "rules"),
            ("decks.jsonl", "decks"),
        ] {
            for edit in edits {
                let case = kit.write(&|name, bytes| {
                    if name == file {
                        edit(bytes);
                    }
                });
                let refusal = refusal(&program, &case);
                assert!(refusal.starts_with(says), "{file}: {refusal}");
            }
        }
        // Files of other tools may have any layout and further keys.
        let case = kit.write(&|name, bytes| {
            if ["list.json", "gaps.json", "ids.json"].contains(&name) {
                let mut value = decode(name, bytes);
                value["note"] = json!("any text");
                *bytes = serde_json::to_vec_pretty(&value).unwrap();
            }
        });
        assert!(refusal(&program, &case).starts_with("the card database "));
    }

    #[test]
    fn issue1342_survey_inputs_refuse_every_wrong_value() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::sample(&base);
        let digest = "0".repeat(64);
        let upper = "F".repeat(40);
        let [a, b] = ["a", "b"].map(approval);
        let permit = [
            ("/schema", json!("v2"), "the schema"),
            ("/workers", json!(0), "workers is not"),
            ("/workers", json!(65), "workers is not"),
            ("/workers", json!(true), "invalid type"),
            ("/phase", json!("trial"), "unknown variant"),
            ("/source_commit", json!(upper), "source_commit"),
            ("/approvals", json!([b, a]), "approvals"),
            ("/approvals", json!([a, a]), "approvals"),
        ];
        let deal = [
            ("/count", json!(0), "count is not"),
            ("/count", json!(100_001), "count is not"),
            ("/count", json!("8"), "invalid type"),
            ("/count", json!(8.5), "invalid type"),
            ("/first", json!(-1), "invalid value"),
            ("/first", json!(false), "invalid type"),
            ("/max_policy_steps", json!(0), "a limit is 0"),
            ("/max_physical_decisions", json!(0), "a limit is 0"),
            ("/purpose", json!("trial"), "unknown variant"),
            (
                "/approvals",
                json!([{"name": "a", "sha256": "0"}]),
                "approvals",
            ),
        ];
        let pool = [
            ("/rows/0/id", json!(65_536), "invalid value"),
            ("/rows/0/land", json!(0), "invalid type"),
            ("/omitted/0/reasons/0", json!("banned"), "unknown variant"),
        ];
        let rules = [
            ("/status", json!("signed"), "approval_sha256"),
            ("/approval_sha256", json!(digest), "approval_sha256"),
            ("/classes/natural", json!("stop"), "classes"),
            ("/classes/panic", json!("skip"), "unknown variant"),
            ("/classes/panic", json!("stop"), "panic"),
            ("/classes/broken_check", json!("stop"), "broken_check"),
            ("/name_fields", json!([]), "name_fields"),
            (
                "/name_fields",
                json!(["last_applied", "cards"]),
                "name_fields",
            ),
            ("/name_phases", json!([]), "name_phases"),
            ("/name_phases", json!(["repeat"]), "name_phases"),
            ("/name_phases", json!(["final", "screen"]), "name_phases"),
            ("/screen_workers", json!([2, 1]), "screen_workers"),
            ("/screen_workers", json!([1, 1]), "screen_workers"),
            ("/screen_workers", json!([]), "screen_workers"),
            ("/screen_workers", json!([0, 1]), "screen_workers"),
            ("/screen_workers", json!([1, 65]), "screen_workers"),
            ("/repeats", json!(-1), "invalid value"),
            ("/repeats", json!(65), "repeats"),
            ("/screen_count", json!(0), "screen_count"),
            ("/screen_count", json!(100_001), "screen_count"),
            ("/final_count", json!(0), "final_count"),
            ("/final_count", json!(100_001), "final_count"),
        ];
        let list = [
            ("/schema", json!("v2"), "the schema"),
            ("/cards/0/group", json!(5), "a card has no group"),
            // The name of the second card, and a basic land.
            (
                "/cards/0/name",
                json!("Survey Black Spell 10"),
                "\"Survey Black Spell 10\" is there twice",
            ),
            ("/cards/0/name", json!("Forest"), "\"Forest\" is there"),
        ];
        let gaps = [
            ("/schema", json!("v2"), "the schema"),
            ("/partial", json!(["No Card"]), "\"No Card\" is not on"),
            ("/fdn_only", json!("No Card"), "fdn_only must be a list"),
        ];
        let removals = [
            ("/0", json!("No Card"), "\"No Card\" is not on"),
            // The third name in front of the second, then the first one twice.
            (
                "/0",
                json!("Survey Red Spell 03"),
                "\"Survey Blue Land 02\" is not on",
            ),
            (
                "/1",
                json!("Survey Multicolor Land 01"),
                "\"Survey Multicolor Land 01\" is not on",
            ),
        ];
        let ids = [
            ("/schema", json!("v2"), "the schema"),
            (
                "/kernel_carddb_hash",
                json!("00000000000000A1"),
                "kernel_carddb_hash",
            ),
            ("/cards/0/card_id", Value::Null, "{"),
            ("/cards/0/card_id", json!(65_536), "{"),
            ("/cards/0/is_land", json!(1), "{"),
            ("/cards/0/has_definition", json!(false), "{"),
            ("/cards/0/name", json!("No Card"), "{"),
            // The ID of the first card also for the last one, a basic land.
            (
                "/cards/119/card_id",
                json!(100),
                "two names have the card ID 100",
            ),
        ];
        for (file, what, rows) in [
            ("permit.json", "permit", &permit[..]),
            ("deal.json", "deal", &deal),
            ("pool.json", "pool", &pool),
            ("rules.json", "rules", &rules),
            ("list.json", "cube_list", &list),
            ("gaps.json", "gaps", &gaps),
            ("removals.json", "removals", &removals),
            ("ids.json", "card_ids", &ids),
        ] {
            for (place, new, says) in rows {
                let case = kit.write(&*at(file, place, Some(new.clone())));
                let refusal = refusal(&program, &case);
                assert!(
                    refusal.starts_with(&format!("{what}: {says}")),
                    "{file} {place}: {refusal}"
                );
            }
        }
        let signed = |sha256: String| {
            all(vec![
                at("rules.json", "/status", Some(json!("signed"))),
                at("rules.json", "/approval_sha256", Some(json!(sha256))),
            ])
        };
        // A null says that a build has no definition. A missing key says nothing.
        let undefined = |id: Option<Value>| {
            all(vec![
                at("ids.json", "/cards/0/card_id", id),
                at("ids.json", "/cards/0/has_definition", Some(json!(false))),
            ])
        };
        for (edit, says) in [
            (signed("0".repeat(64)), "the card database "),
            (signed("g".repeat(64)), "rules: approval_sha256"),
            (undefined(Some(Value::Null)), "the card database "),
            (undefined(None), "card_ids: {"),
            (at("ids.json", "/cards/0", None), "card_ids: 119 rows for "),
            (at("ids.json", "/cards", None), "card_ids: there are no "),
            (at("list.json", "/cards", None), "cube_list: there are no "),
        ] {
            let refusal = refusal(&program, &kit.write(&*edit));
            assert!(refusal.starts_with(says), "{says}: {refusal}");
        }
        // The outermost values that the rules may have. What stops the program
        // then is the card database, as with the untouched sample, or that this
        // deal has 8 games.
        for (place, new, says) in [
            ("/screen_workers", json!([1, 64]), "the card database "),
            ("/repeats", json!(0), "the card database "),
            ("/repeats", json!(64), "the card database "),
            ("/screen_count", json!(1), "the deal's count is 8, "),
            ("/final_count", json!(100_000), "the card database "),
        ] {
            let refusal = refusal(&program, &kit.write(&*at("rules.json", place, Some(new))));
            assert!(refusal.starts_with(says), "{place}: {refusal}");
        }

        for (file, place) in [
            ("permit.json", "/out_dir"),
            ("permit.json", "/deal/path"),
            ("permit.json", "/decks/path"),
            ("deal.json", "/removals/path"),
        ] {
            for path in ["", "/run", "run/", "a//b", "./a", "a/../b", "a\\b", "c:a"] {
                let case = kit.write(&*at(file, place, Some(json!(path))));
                let refusal = refusal(&program, &case);
                assert!(
                    refusal.ends_with(" is not a path by section 1"),
                    "{place} {path}: {refusal}"
                );
            }
        }

        // The second card ID file has the same format as the first.
        let ids = decode("ids.json", &kit.files["ids.json"]);
        let mut shared = ids.clone();
        shared["cards"][1]["card_id"] = json!(100);
        for (file, says) in [
            (ids, "the card database "),
            (json!({}), "reference_card_ids: the schema"),
            (shared, "reference_card_ids: two names have the card ID 100"),
        ] {
            let bytes = canonical(&file);
            kit.deal["reference_card_ids"] = json!({"path": "second.json", "sha256": sha(&bytes)});
            let case = kit.write(&unchanged);
            fs::write(case.folder.join("second.json"), bytes).unwrap();
            let refusal = refusal(&program, &case);
            assert!(refusal.starts_with(says), "{refusal}");
        }
    }

    #[test]
    fn issue1342_survey_inputs_refuse_the_deal_for_one_wrong_game() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let kit = Kit::sample(&base);
        for (key, wrong) in [
            ("hand_knowledge_by_name_v2", json!([false, 1, "true", null])),
            ("max_stack_objects", json!([127, 129, "128", null])),
        ] {
            let wrong = wrong.as_array().unwrap().iter().cloned();
            for new in wrong.map(Some).chain([None]) {
                let edit = at("decks.jsonl", &format!("/3/episode/{key}"), new);
                let refusal = refusal(&program, &kit.write(&*edit));
                let due = format!("decks[3].episode.{key}: given ");
                assert!(refusal.starts_with(&due), "{refusal}");
            }
        }
        for (place, new, says) in [
            ("index", json!(4), "index"),
            ("profile", json!("cube-hand/v1"), "profile"),
            ("episode/seed", json!(1004), "episode.seed"),
            (
                "episode/starting_player",
                json!(0),
                "episode.starting_player",
            ),
            (
                "episode/max_policy_steps",
                json!(1),
                "episode.max_policy_steps",
            ),
            (
                "episode/selected/0/mainboard/0",
                json!(1),
                "episode.selected[0].mainboard[0]",
            ),
            (
                "episode/registered/0/mainboard/0",
                json!(true),
                "episode.registered: invalid type",
            ),
        ] {
            let edit = at("decks.jsonl", &format!("/3/{place}"), Some(new));
            let refusal = refusal(&program, &kit.write(&*edit));
            assert!(
                refusal.starts_with(&format!("decks[3].{says}")),
                "{place}: {refusal}"
            );
        }
        for (edit, says) in [
            (at("decks.jsonl", "/7", None), "decks: 7 rows for 8 games"),
            (swap("decks.jsonl", ["/6", "/7"]), "decks[6].episode.id"),
        ] {
            let refusal = refusal(&program, &kit.write(&*edit));
            assert!(refusal.starts_with(says), "{refusal}");
        }
    }

    /// Makes a rehearsal from game 1000 up into a real run behind a made-up
    /// boundary, with everything that it needs. For a crash check the numbers
    /// 1000 to 1099 are its own, and the made-up list is the real one.
    fn make_real(program: &mut Program<'_>, kit: &mut Kit, purpose: &str) {
        program.hosted = false;
        program.lock = CubeSeedLockV1::for_test(1000, &[]);
        kit.deal["purpose"] = json!(purpose);
        // The two need not be the same, and other rows are allowed.
        kit.deal["approvals"] = json!([approval("made up")]);
        let mut approvals = vec![approval("also made up")];
        approvals.extend(hand_profile());
        if purpose == "crash_check" {
            program.lock = CubeSeedLockV1::for_test(5000, &[]).with_crash_check(1000, 1099);
            let rows = list_rows(&decode("list.json", &kit.files["list.json"]));
            program.real_rows = rows.unwrap().into_iter().collect();
            give_pipes(program, 1);
            approvals.extend(CRASH_CHECK_APPROVALS.map(approval));
            approvals.sort_by_key(|row| row["name"].as_str().map(str::to_owned));
        }
        kit.permit["approvals"] = json!(approvals);
        kit.permit["phase"] = json!("final");
        kit.permit["source_commit"] = json!("0".repeat(40));
        kit.permit["executable_sha256"] = json!(measure(&program.executable).unwrap().1);
        let mut rules = decode("rules.json", &kit.files["rules.json"]);
        rules["status"] = json!("signed");
        rules["approval_sha256"] = json!("0".repeat(64));
        kit.files.insert("rules.json", canonical(&rules));
    }

    /// The same run is accepted with signed rules and refused with a draft.
    fn needs_signed_rules(purpose: &str) {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 1);
        make_real(&mut program, &mut kit, purpose);
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
        let draft = all(vec![
            at("rules.json", "/status", Some(json!("draft"))),
            at("rules.json", "/approval_sha256", Some(Value::Null)),
        ]);
        let refused = refusal(&program, &kit.write(&*draft));
        assert_eq!(
            refused,
            "a survey or confirmation needs signed rules, not a draft"
        );
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_survey_with_draft_rules() {
        needs_signed_rules("survey");
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_confirmation_with_draft_rules() {
        needs_signed_rules("confirmation");
    }

    /// Each row alone is missing, and each one alone has another digest.
    #[test]
    fn issue1342_survey_inputs_want_the_hand_profile_in_a_real_permit() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 1);
        for purpose in ["rehearsal", "survey", "confirmation"] {
            let rehearsal = purpose == "rehearsal";
            let first = if rehearsal {
                kit.permit["approvals"] = json!(hand_profile());
                0
            } else {
                make_real(&mut program, &mut kit, purpose);
                1
            };
            assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
            for (row, (name, sha256)) in HAND_PROFILE.iter().enumerate() {
                let row = format!("/approvals/{}", first + row);
                let other = Some(json!("0".repeat(64)));
                let other = at("permit.json", &format!("{row}/sha256"), other);
                assert_eq!(
                    refusal(&program, &kit.write(&*other)),
                    format!("permit: the digest of {name} in approvals is not {sha256}")
                );
                let missing = kit.write(&*at("permit.json", &row, None));
                if rehearsal {
                    assert_eq!(accepted(&program, &missing).len(), 1);
                } else {
                    assert_eq!(
                        refusal(&program, &missing),
                        format!("a survey or confirmation needs {name} in the permit's approvals")
                    );
                }
            }
        }
    }

    /// The option that a permit names is the one in every deck row.
    #[test]
    fn issue1342_survey_inputs_compute_the_digest_of_the_hand_option() {
        let option = r#"{"cube_hand_profile":"cube-hand/v2","hand_knowledge_by_name_v2":true}"#;
        let (name, sha256) = HAND_PROFILE[0];
        assert_eq!(name, "hand-option");
        assert_eq!(sha(option.as_bytes()), sha256);
        let rows = decode("decks.jsonl", &repo_file(&format!("{SAMPLE}/decks.jsonl")));
        for row in rows.as_array().unwrap() {
            let own = json!({
                "cube_hand_profile": row["profile"],
                "hand_knowledge_by_name_v2": row["episode"]["hand_knowledge_by_name_v2"],
            });
            assert_eq!(canonical(&own), option.as_bytes());
        }
    }

    #[test]
    fn issue1342_survey_inputs_rehearse_with_draft_rules() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let kit = Kit::made_up(&base, 1000, 1);
        let rules = decode("rules.json", &kit.files["rules.json"]);
        assert_eq!(rules["status"], "draft");
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
    }

    /// Every phase with the numbers of `screen_count`, `final_count` and
    /// `repeats` that fit it, and with one of them wrong. The deal has 2 games.
    fn starts_only_what_the_rules_want(program: &Program<'_>, kit: &mut Kit) {
        let screens = "the deal's count is 2, but the rules want 3 for a screen or repeat";
        let last = "the deal's count is 2, but the rules want 3 for a final run";
        let mut rules = decode("rules.json", &kit.files["rules.json"]);
        rules["screen_workers"] = json!([1, 4]);
        for (phase, workers, [screen_count, final_count, repeats], says) in [
            ("screen", 4, [2, 3, 0], None),
            ("screen", 4, [3, 2, 1], Some(screens)),
            (
                "screen",
                2,
                [2, 3, 0],
                Some("the rules list no screen with 2 workers"),
            ),
            ("repeat", 1, [2, 3, 1], None),
            ("repeat", 1, [3, 2, 1], Some(screens)),
            ("repeat", 1, [2, 3, 0], Some("the rules want no repeat")),
            // Only the screens can say which worker count a final run must have.
            ("final", 2, [3, 2, 0], None),
            ("final", 2, [2, 3, 1], Some(last)),
        ] {
            rules["screen_count"] = json!(screen_count);
            rules["final_count"] = json!(final_count);
            rules["repeats"] = json!(repeats);
            kit.files.insert("rules.json", canonical(&rules));
            kit.permit["phase"] = json!(phase);
            kit.permit["workers"] = json!(workers);
            let case = kit.write(&unchanged);
            match says {
                Some(says) => assert_eq!(refusal(program, &case), says),
                None => assert!(!accepted(program, &case).is_empty(), "{phase}"),
            }
        }
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_run_that_the_rules_do_not_want() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 2);
        starts_only_what_the_rules_want(&program, &mut kit);
        make_real(&mut program, &mut kit, "survey");
        starts_only_what_the_rules_want(&program, &mut kit);
    }

    #[test]
    fn issue1342_survey_inputs_keep_every_game_on_its_side_of_the_lock() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 4);
        program.lock = CubeSeedLockV1::for_test(1004, &[]);
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 4);
        program.lock = CubeSeedLockV1::for_test(1003, &[]);
        refusal(&program, &kit.write(&unchanged));
        // The lock comes before the first row of the deck file.
        let edit = at("decks.jsonl", "/0/index", None);
        let refused = refusal(&program, &kit.write(&*edit));
        assert!(!refused.starts_with("decks"), "{refused}");

        make_real(&mut program, &mut kit, "survey");
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 4);
        for (file, place, new) in [
            ("deal.json", "/approvals", json!([])),
            ("permit.json", "/approvals", json!([])),
            ("permit.json", "/source_commit", Value::Null),
            ("permit.json", "/executable_sha256", Value::Null),
        ] {
            let refusal = refusal(&program, &kit.write(&*at(file, place, Some(new))));
            assert!(
                refusal.starts_with("a survey or confirmation "),
                "{refusal}"
            );
        }
        program.hosted = true;
        let refused = refusal(&program, &kit.write(&unchanged));
        assert!(refused.contains("GITHUB_ACTIONS"), "{refused}");
        program.hosted = false;
        program.lock = CubeSeedLockV1::for_test(1001, &[]);
        refusal(&program, &kit.write(&unchanged));
        program.lock = CubeSeedLockV1::for_test(1000, &[(1003, 1003)]);
        refusal(&program, &kit.write(&unchanged));

        program.lock = CubeSeedLockV1::for_test(1000, &[]);
        kit.deal["purpose"] = json!("confirmation");
        for phase in ["screen", "repeat"] {
            kit.permit["phase"] = json!(phase);
            let refusal = refusal(&program, &kit.write(&unchanged));
            assert_eq!(refusal, "a confirmation is always final");
        }
        kit.permit["phase"] = json!("final");
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 4);
    }

    #[test]
    fn issue1342_survey_inputs_start_a_crash_check_only_from_its_script() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 1);
        give_pipes(&program, 1);
        assert_eq!(
            refusal(&program, &kit.write(&unchanged)),
            "only a crash check hands its rows to pipes"
        );
        kit.deal["purpose"] = json!("crash_check_rehearsal");
        kit.permit["workers"] = json!(2);
        for pipes in 0..4 {
            give_pipes(&program, pipes);
            let case = kit.write(&unchanged);
            if pipes == 2 {
                assert_eq!(accepted(&program, &case).len(), 1);
            } else {
                let refused = refusal(&program, &case);
                assert!(
                    refused.starts_with("a crash check needs its start script, "),
                    "{refused}"
                );
            }
        }
        give_pipes(&program, 1);
        kit.permit["workers"] = json!(1);
        kit.permit["phase"] = json!("repeat");
        let refused = refusal(&program, &kit.write(&unchanged));
        assert_eq!(refused, "a crash check has no repeat");
    }

    /// Each time one thing is missing or wrong.
    #[test]
    fn issue1342_survey_inputs_want_everything_that_a_crash_check_needs() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 4);
        make_real(&mut program, &mut kit, "crash_check");
        for phase in ["screen", "final"] {
            kit.permit["phase"] = json!(phase);
            assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 4);
        }

        // The first row is one that nobody asks for.
        let rows = kit.permit["approvals"].as_array().unwrap().clone();
        assert_eq!(rows.len(), 1 + HAND_PROFILE.len() + 3);
        for (row, held) in rows.iter().enumerate().skip(1) {
            let name = held["name"].as_str().unwrap();
            let missing = at("permit.json", &format!("/approvals/{row}"), None);
            assert_eq!(
                refusal(&program, &kit.write(&*missing)),
                format!("a crash check needs {name} in the permit's approvals")
            );
        }
        let draft = all(vec![
            at("rules.json", "/status", Some(json!("draft"))),
            at("rules.json", "/approval_sha256", Some(Value::Null)),
        ]);
        for (edit, says) in [
            (
                at("deal.json", "/approvals", Some(json!([]))),
                "a crash check needs approvals in the deal",
            ),
            (
                at("permit.json", "/source_commit", Some(Value::Null)),
                "a crash check names its commit and its executable",
            ),
            (
                at("permit.json", "/executable_sha256", Some(Value::Null)),
                "a crash check names its commit and its executable",
            ),
            (draft, "a crash check needs signed rules, not a draft"),
        ] {
            assert_eq!(refusal(&program, &kit.write(&*edit)), says);
        }
        program.hosted = true;
        assert_eq!(
            refusal(&program, &kit.write(&unchanged)),
            "a crash check never runs where CI or GITHUB_ACTIONS is set"
        );
        program.hosted = false;

        // One number less at each end of its range. The deal has 1000 to 1003.
        for (from, to, held) in [(1000, 1003, true), (1001, 1003, false), (1000, 1002, false)] {
            program.lock = CubeSeedLockV1::for_test(5000, &[]).with_crash_check(from, to);
            let case = kit.write(&unchanged);
            if held {
                assert_eq!(accepted(&program, &case).len(), 4);
            } else {
                let refused = refusal(&program, &case);
                let says = format!("a crash check only uses numbers from {from} to {to}");
                assert!(refused.contains(&says), "{refused}");
            }
        }
        program.lock = CubeSeedLockV1::for_test(5000, &[]).with_crash_check(1000, 1003);

        // The real list has a card less, a card more, or a card in another group.
        let rows = program.real_rows.clone();
        let mut fewer = rows.clone();
        let (name, group) = fewer.pop_first().unwrap();
        let (mut more, mut moved) = (rows, fewer.clone());
        more.insert(("Another Card".to_owned(), group));
        moved.insert((name, "another group".to_owned()));
        for real_rows in [fewer, more, moved] {
            program.real_rows = real_rows;
            assert_eq!(
                refusal(&program, &kit.write(&unchanged)),
                "a crash check uses the real Cube list and no other"
            );
        }
    }

    /// The real lock with the real range of the crash check. No deal here gets
    /// as far as its first deck.
    #[test]
    fn issue1342_survey_inputs_keep_the_real_range_for_the_crash_check() {
        let base = flat_v9_policy();
        let (from, to) = CUBE_CRASH_CHECK_SEEDS_V1;
        for (purpose, says) in [
            ("rehearsal", "a rehearsal only uses numbers "),
            ("crash_check_rehearsal", "a rehearsal only uses numbers "),
            ("survey", "a real run only uses numbers "),
            ("confirmation", "a real run only uses numbers "),
            ("crash_check", "a crash check only uses numbers "),
        ] {
            let mut program = program(&base, &no_game);
            let mut kit = Kit::made_up(&base, 1000, 2);
            match purpose {
                "rehearsal" => {}
                "crash_check_rehearsal" => {
                    kit.deal["purpose"] = json!(purpose);
                    give_pipes(&program, 1);
                }
                _ => make_real(&mut program, &mut kit, purpose),
            }
            program.lock = CUBE_SEED_LOCK_V1;
            // Two games each. The first deal has one number outside the range,
            // and so has the last. Only a crash check may have the one between.
            for first in [from - 1, from, to] {
                if purpose == "crash_check" && first == from {
                    continue;
                }
                kit.deal["first"] = json!(first);
                let refused = refusal(&program, &kit.write(&unchanged));
                assert!(refused.contains(says), "{purpose} {first}: {refused}");
            }
        }

        // And it may not with a made-up list.
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 2);
        make_real(&mut program, &mut kit, "crash_check");
        program.lock = CUBE_SEED_LOCK_V1;
        program.real_rows = real_rows().unwrap();
        kit.deal["first"] = json!(from);
        assert_eq!(
            refusal(&program, &kit.write(&unchanged)),
            "a crash check uses the real Cube list and no other"
        );
    }

    /// One name is enough, also in another group and in the gap file.
    #[test]
    fn issue1342_survey_inputs_rehearse_a_crash_check_without_a_real_card() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 1);
        let real = |name: &str| BTreeSet::from([(name.to_owned(), "another group".to_owned())]);
        program.real_rows = real("Lembas");
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
        kit.deal["purpose"] = json!("crash_check_rehearsal");
        give_pipes(&program, 1);
        assert_eq!(
            refusal(&program, &kit.write(&unchanged)),
            "\"Lembas\" is on the real Cube list, so no rehearsal of a crash check may use it"
        );
        program.real_rows = real("Another Card");
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_list_that_is_mostly_real() {
        let base = flat_v9_policy();
        let mut program = program(&base, &no_game);
        let kit = Kit::made_up(&base, 1000, 1);
        let rows = list_rows(&decode("list.json", &kit.files["list.json"])).unwrap();
        // Half of the rows is allowed. The same card in another group is
        // another row.
        let half = rows.len() / 2;
        program.real_rows = rows[..half].iter().cloned().collect();
        for (name, _) in &rows[half..] {
            let other = (name.clone(), "another group".to_owned());
            program.real_rows.insert(other);
        }
        assert_eq!(accepted(&program, &kit.write(&unchanged)).len(), 1);
        program.real_rows.insert(rows[half].clone());
        let refused = refusal(&program, &kit.write(&unchanged));
        assert!(refused.starts_with("a rehearsal never uses "), "{refused}");
    }

    #[test]
    fn issue1342_survey_inputs_refuse_another_build_and_an_old_folder() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let kit = Kit::made_up(&base, 1000, 1);
        for (file, place, new, says) in [
            (
                "ids.json",
                "/kernel_carddb_hash",
                json!("0".repeat(16)),
                "the card database of this build is ",
            ),
            (
                "permit.json",
                "/policy/feature_contract_digest",
                json!("another contract"),
                "the scoring policy is ",
            ),
            (
                "permit.json",
                "/policy/parameters_sha256",
                json!("0".repeat(64)),
                "the scoring policy is ",
            ),
            (
                "permit.json",
                "/executable_sha256",
                json!("0".repeat(64)),
                "the digest of this executable is ",
            ),
        ] {
            let refusal = refusal(&program, &kit.write(&*at(file, place, Some(new))));
            assert!(refusal.starts_with(says), "{place}: {refusal}");
        }
        let list = decode("list.json", &kit.files["list.json"]);
        let [first, second] = [0_usize, 1].map(|row| list["cards"][row]["name"].clone());
        for (edit, says) in [
            // The IDs of two cards the other way round, and an ID of no card.
            (
                swap("ids.json", ["/cards/0/card_id", "/cards/1/card_id"]),
                format!(" of {first} is Some({second}) in this build"),
            ),
            (
                at("ids.json", "/cards/0/card_id", Some(json!(65_535))),
                format!("card_ids: the ID 65535 of {first} is None in this build"),
            ),
        ] {
            let refusal = refusal(&program, &kit.write(&*edit));
            assert!(refusal.ends_with(&says), "{refusal}");
        }
        let two_workers = all(vec![
            at("permit.json", "/phase", Some(json!("repeat"))),
            at("permit.json", "/workers", Some(json!(2))),
        ]);
        let refused = refusal(&program, &kit.write(&*two_workers));
        assert_eq!(refused, "a repeat has exactly one worker");

        let case = kit.write(&unchanged);
        fs::create_dir(&case.run).unwrap();
        fs::write(case.run.join("kept"), b"old").unwrap();
        let refused = execute(&program, &case.permit, &case.sha256).unwrap_err();
        assert!(refused.starts_with("run folder "), "{refused}");
        assert_eq!(names_in(&case.run), ["kept"]);
        assert_eq!(fs::read(case.run.join("kept")).unwrap(), b"old");
        assert_eq!(program.dealt.get(), 0);
    }

    #[test]
    fn issue1342_survey_inputs_refuse_a_pool_that_cannot_be_dealt() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 2);
        let ids = decode("ids.json", &kit.files["ids.json"]);
        let rows = ids["cards"].as_array().unwrap();
        let forest = rows.len() - 1;
        let edit = |row: usize, key: &str, new: Value| {
            at("ids.json", &format!("/cards/{row}/{key}"), Some(new))
        };
        let undefined = |row: usize| {
            all(vec![
                edit(row, "card_id", Value::Null),
                edit(row, "has_definition", json!(false)),
            ])
        };
        for (edit, says) in [
            (
                at("list.json", "/cards/0/group", Some(json!("Purple"))),
                "unknown cube group",
            ),
            (undefined(0), "have no id in this build"),
            (undefined(forest), "basic land Forest"),
            (edit(forest, "is_land", json!(false)), "basic land Forest"),
        ] {
            let refusal = refusal(&program, &kit.write(&*edit));
            assert!(refusal.contains(says), "{says}: {refusal}");
        }

        // Only a deal can show that no pair of colours has enough cards. Then
        // the folder says that the run was started, and nothing more.
        let list = decode("list.json", &kit.files["list.json"]);
        let lands: Vec<&Value> = list["cards"]
            .as_array()
            .unwrap()
            .iter()
            .zip(rows)
            .filter(|(_, row)| row["is_land"] == true)
            .map(|(card, _)| &card["name"])
            .collect();
        kit.files.insert("removals.json", canonical(&json!(lands)));
        let case = kit.write(&unchanged);
        let refused = execute(&program, &case.permit, &case.sha256).unwrap_err();
        assert!(refused.contains("no colour pair has enough"), "{refused}");
        assert_eq!(names_in(&case.run), ["started.json"]);
        assert_eq!(program.dealt.get(), 1);
    }

    #[test]
    fn issue1342_survey_inputs_name_the_first_difference_and_play_nothing() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 4);
        let decks = decode("decks.jsonl", &kit.files["decks.jsonl"]);
        let mut reversed = decks[1]["episode"]["registered"][0]["mainboard"].clone();
        reversed.as_array_mut().unwrap().reverse();
        // A removed card, which the pool does without. The made-up card has no ID
        // either, so this also shows that two names may both have none.
        let list = decode("list.json", &kit.files["list.json"]);
        let mut cards = list["cards"].as_array().unwrap().iter();
        let removed = cards.position(|card| card["name"] == "Glint Hawk").unwrap();
        let removed_card =
            |key: &str, new: Value| at("ids.json", &format!("/cards/{removed}/{key}"), Some(new));
        let no_id = format!("card_ids.cards[{removed}].card_id: given null, own ");
        for (edit, says) in [
            (swap("pool.json", ["/rows/0", "/rows/1"]), "pool.rows[0].id"),
            (
                swap("pool.json", ["/rows/0/id", "/rows/1/id"]),
                "pool.rows[0].id",
            ),
            (
                at("pool.json", "/rows/0/colours", Some(json!("U"))),
                "pool.rows[0].colours: given \"U\", own \"W\"",
            ),
            (
                at("pool.json", "/rows/0/land", Some(json!(true))),
                "pool.rows[0].land: given true, own false",
            ),
            (
                at("pool.json", "/basics/4", None),
                "pool.basics[4]: given nothing, own {",
            ),
            (
                at("pool.json", "/omitted/0/reasons/0", Some(json!("removal"))),
                "pool.omitted[0].reasons[0]: given \"removal\", own \"gap\"",
            ),
            (
                at("pool.json", "/kernel_carddb_hash", Some(json!("0"))),
                "pool.kernel_carddb_hash: given \"0\", own ",
            ),
            (
                at("list.json", "/cards/0/group", Some(json!("Blue"))),
                "pool.rows[0].colours: given \"W\", own \"U\"",
            ),
            // Another list order, with the card ID file in the same new order.
            (
                all(vec![
                    swap("list.json", ["/cards/0", "/cards/1"]),
                    swap("ids.json", ["/cards/0", "/cards/1"]),
                ]),
                "pool.rows[0].id",
            ),
            (
                all(vec![
                    removed_card("card_id", Value::Null),
                    removed_card("has_definition", json!(false)),
                ]),
                no_id.as_str(),
            ),
            (
                at("ids.json", "/cards/0/is_land", Some(json!(true))),
                "card_ids.cards[0].is_land: given true, own false",
            ),
            // The last card of the last deck, then the same deck in another
            // order.
            (
                in_both(3, "1/mainboard/39", &json!(65_535)),
                "decks[3].episode.registered[1].mainboard[39]: given 65535, own ",
            ),
            (
                in_both(1, "0/mainboard", &reversed),
                "decks[1].episode.registered[0].mainboard[0]",
            ),
            (
                in_both(2, "0/label", &json!("cube")),
                "decks[2].episode.registered[0].label: given \"cube\", own ",
            ),
            (
                in_both(0, "0/sideboard", &json!([5])),
                "decks[0].episode.registered[0].sideboard[0]: given 5, own nothing",
            ),
        ] {
            let dealt = program.dealt.get();
            let case = kit.write(&*edit);
            let refused = execute(&program, &case.permit, &case.sha256).unwrap_err();
            assert_eq!(program.dealt.get(), dealt + 4, "{refused}");
            assert_eq!(names_in(&case.run), ["start_checks.json", "started.json"]);
            let checks = read_json(&case.run.join("start_checks.json"));
            let difference = checks["difference"].as_str().unwrap();
            assert!(difference.starts_with(says), "{difference}");
            assert_eq!(refused, format!("the given files differ: {difference}"));
        }

        // A crash check says it before it writes the file.
        kit.deal["purpose"] = json!("crash_check_rehearsal");
        give_pipes(&program, 1);
        let case = kit.write(&*in_both(0, "0/sideboard", &json!([5])));
        let refused = execute(&program, &case.permit, &case.sha256).unwrap_err();
        let says = "the given files differ: decks[0].episode.registered[0].sideboard[0]: ";
        assert!(refused.starts_with(says), "{refused}");
        assert_eq!(names_in(&case.run), ["started.json"]);
    }

    #[test]
    fn issue1342_survey_inputs_record_what_was_started() {
        let base = flat_v9_policy();
        let program = program(&base, &no_game);
        let mut kit = Kit::made_up(&base, 1000, 4);
        let (_, executable) = measure(&program.executable).unwrap();
        kit.permit["executable_sha256"] = json!(executable);
        let ids = sha(&kit.files["ids.json"]);
        kit.deal["reference_card_ids"] = json!({"path": "ids.json", "sha256": ids});
        let case = kit.write(&unchanged);
        let games = accepted(&program, &case);
        assert_eq!(program.dealt.get(), 4);

        // Each game is its deck row, with every field that the row names.
        let rows = decode("decks.jsonl", &kit.files["decks.jsonl"]);
        assert_eq!(games.len(), 4);
        for (index, game) in games.iter().enumerate() {
            let row = &rows[index];
            assert_eq!(row["index"], game.index);
            assert_eq!(row["episode"], serde_json::to_value(&game.episode).unwrap());
            assert!(game.episode.hand_knowledge_by_name_v2);
        }

        assert_eq!(names_in(&case.run), ["start_checks.json", "started.json"]);
        let digest = |name: &str| sha(&fs::read(case.folder.join(name)).unwrap());
        let started = json!({
            "schema": "cube_survey_started/v1",
            "permit_sha256": digest("permit.json"),
            "executable_sha256": executable,
            "kernel_carddb_hash": format!("{KERNEL_CARDDB_HASH:016x}"),
            "policy": kit.permit["policy"],
            "inputs": {
                "deal": digest("deal.json"),
                "pool": digest("pool.json"),
                "decks": digest("decks.jsonl"),
                "rules": digest("rules.json"),
                "cube_list": digest("list.json"),
                "gaps": digest("gaps.json"),
                "removals": digest("removals.json"),
                "card_ids": digest("ids.json"),
                "reference_card_ids": digest("ids.json"),
            },
        });
        assert!(fs::read(case.run.join("started.json")).unwrap() == canonical(&started));
        let checks = json!({
            "schema": "cube_survey_start_checks/v1",
            "pool": decode("pool.json", &kit.files["pool.json"]),
            "pool_sha256": digest("pool.json"),
            "decks_sha256": digest("decks.jsonl"),
            "games": 4,
            "difference": null,
        });
        assert_eq!(checks["pool"]["schema"], "cube_survey_pool/v1");
        let checks = canonical(&checks);
        assert!(fs::read(case.run.join("start_checks.json")).unwrap() == checks);

        // A repeat checks the same deal and gets only its first game.
        kit.permit["phase"] = json!("repeat");
        let case = kit.write(&unchanged);
        let games = accepted(&program, &case);
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].index, 0);
        assert!(fs::read(case.run.join("start_checks.json")).unwrap() == checks);
    }
}
