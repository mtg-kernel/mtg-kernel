use super::{external_io, invalid, sha256_hex, TrainingDriverError};
use crate::cube_pod_runner_v1::is_sha256_hex;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::Write;
use std::ops::Range;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const MANIFEST_PATH: &str =
    "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d0/SHAKEDOWN-MANIFEST.md";
/// Lead ruling 1: `M5-MANIFEST.md` sits beside D11 and uses D0's entry format.
const M5_MANIFEST_PATH: &str =
    "LANES/lead/reviews/cube-briefs-20261122/decl-20261124/d11/M5-MANIFEST.md";

/// Which append-only records manifest authorizes a resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecordsManifest {
    /// D0.3b's `SHAKEDOWN-MANIFEST.md`, opened by entry 1 `d0_signed`.
    Shakedown,
    /// D11's `M5-MANIFEST.md`, opened by entry 1 `d11_signed`.
    M5,
}

impl RecordsManifest {
    fn file_name(self) -> &'static str {
        match self {
            Self::Shakedown => "SHAKEDOWN-MANIFEST.md",
            Self::M5 => "M5-MANIFEST.md",
        }
    }

    fn repository_path(self) -> &'static str {
        match self {
            Self::Shakedown => MANIFEST_PATH,
            Self::M5 => M5_MANIFEST_PATH,
        }
    }

    fn first_kind(self) -> &'static str {
        match self {
            Self::Shakedown => "d0_signed",
            Self::M5 => "d11_signed",
        }
    }
}

#[derive(Deserialize)]
struct CommonEntry {
    seq: u64,
    kind: String,
    time_et: String,
    prefix_sha256: String,
    files: BTreeMap<String, String>,
}

#[derive(Deserialize)]
pub(super) struct ResumeFields {
    pub(super) run_id: String,
    pub(super) host_loss_evidence: String,
    pub(super) last_published_update: u64,
    pub(super) resume_batch: u64,
    /// Lead ruling 3: an M5 resume entry names the host that resumes, either the
    /// pinned host after a new boot or claim, or a same-platform replacement.
    #[serde(default)]
    pub(super) host: Option<String>,
}

pub(super) struct EntryProof {
    pub(super) start: usize,
    range: Range<usize>,
    entry_one: Range<usize>,
    seq: u64,
    lead_branch: String,
    records: RecordsManifest,
    pub(super) resume: ResumeFields,
}

struct Section<'a> {
    seq: u64,
    kind: &'a str,
    start: usize,
    has_json: bool,
}

pub(super) fn read_resume_entry(
    manifest: &[u8],
    seq: u64,
    records: RecordsManifest,
) -> Result<EntryProof, TrainingDriverError> {
    if records == RecordsManifest::M5 {
        crate::cube_training_driver_v1::verify_m5_manifest_bytes(manifest)?;
    }
    let entries = parse_entries(manifest)?;
    let first = &entries[0];
    let selected = seq
        .checked_sub(1)
        .and_then(|index| usize::try_from(index).ok())
        .and_then(|index| entries.get(index))
        .filter(|entry| entry.common.kind == "resume")
        .ok_or_else(|| invalid("resume entry is absent from the pinned manifest"))?;
    #[derive(Deserialize)]
    struct D0Signed {
        lead_branch: String,
    }
    if first.common.kind != records.first_kind() {
        return Err(invalid(format!(
            "manifest entry 1 must be {}",
            records.first_kind()
        )));
    }
    let D0Signed { lead_branch } = decode_entry(first.body)?;
    if lead_branch.is_empty()
        || lead_branch.starts_with('-')
        || lead_branch
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(invalid("manifest entry 1 has an invalid lead_branch"));
    }
    Ok(EntryProof {
        start: selected.range.start,
        range: selected.range.clone(),
        entry_one: first.range.clone(),
        seq,
        lead_branch,
        records,
        resume: match records {
            RecordsManifest::Shakedown => decode_entry(selected.body)?,
            RecordsManifest::M5 => decode_m5_resume(selected.body)?,
        },
    })
}

/// Ruling 3, refinement 2: a hashed M5 resume entry carries no host and no
/// host-naming free text. Host-loss evidence and the host live only in the
/// signed, unhashed host sidecar beside the manifest.
fn decode_m5_resume(body: &[u8]) -> Result<ResumeFields, TrainingDriverError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct M5Resume {
        seq: u64,
        kind: String,
        time_et: String,
        prefix_sha256: String,
        files: BTreeMap<String, String>,
        run_id: String,
        last_published_update: u64,
        resume_batch: u64,
    }
    let value: serde_json::Value = decode_entry(body)?;
    if value.get("host").is_some() || value.get("host_loss_evidence").is_some() {
        return Err(invalid(
            "an M5 resume entry carries no host or host-naming text; its signed host sidecar does",
        ));
    }
    let entry: M5Resume = decode_entry(body)?;
    Ok(ResumeFields {
        run_id: entry.run_id,
        host_loss_evidence: String::new(),
        last_published_update: entry.last_published_update,
        resume_batch: entry.resume_batch,
        host: None,
    })
}

struct ParsedEntry<'a> {
    common: CommonEntry,
    body: &'a [u8],
    range: Range<usize>,
}

fn decode_entry<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, TrainingDriverError> {
    // Refinement 6: the one strict reader.
    crate::cube_training_driver_v1::strict_from_slice(body)
        .map_err(|error| invalid(format!("invalid manifest entry JSON: {error}")))
}

fn parse_entries(manifest: &[u8]) -> Result<Vec<ParsedEntry<'_>>, TrainingDriverError> {
    let text = std::str::from_utf8(manifest).map_err(|_| invalid("manifest is not UTF-8"))?;
    let lines = text.split_inclusive('\n').scan(0, |offset, line| {
        let start = *offset;
        *offset += line.len();
        Some((start, line.trim_end_matches(['\r', '\n'])))
    });
    let mut lines = lines.peekable();
    let mut current: Option<Section<'_>> = None;
    let mut next_seq = 1;
    let mut parsed = Vec::new();
    while let Some((start, line)) = lines.next() {
        if let Some(heading) = line.strip_prefix("## ") {
            require_entry_block(current.take())?;
            if heading == "Entry" || heading.starts_with("Entry ") || heading.starts_with("Entry:")
            {
                let (number, kind) = heading
                    .strip_prefix("Entry ")
                    .and_then(|entry| entry.trim_end_matches([' ', '\t']).split_once(": "))
                    .ok_or_else(|| invalid("invalid manifest entry heading"))?;
                if number != next_seq.to_string() || !valid_kind_token(kind) {
                    return Err(invalid("invalid manifest entry sequence or kind"));
                }
                current = Some(Section {
                    seq: next_seq,
                    kind,
                    start,
                    has_json: false,
                });
            }
        } else if let Some(language) = line.strip_prefix("```") {
            let body_start = lines.peek().map_or(manifest.len(), |&(offset, _)| offset);
            let (body_end, _) = lines
                .by_ref()
                .find(|&(_, text)| text.trim_end_matches([' ', '\t']) == "```")
                .ok_or_else(|| invalid("unterminated fenced block in manifest"))?;
            if language.trim() == "json" {
                if let Some(section) = current.as_mut() {
                    if section.has_json {
                        return Err(invalid("manifest entry has multiple JSON blocks"));
                    }
                    let body = &manifest[body_start..body_end];
                    let common: CommonEntry = decode_entry(body)?;
                    if common.seq != section.seq
                        || common.kind != section.kind
                        || common.prefix_sha256 != sha256_hex(&manifest[..section.start])
                        || !valid_time(&common.time_et)
                        || common
                            .files
                            .iter()
                            .any(|(name, pin)| name.is_empty() || !is_sha256_hex(pin))
                    {
                        return Err(invalid("manifest entry header or prefix sha256 differs"));
                    }
                    section.has_json = true;
                    next_seq += 1;
                    let end = lines.peek().map_or(manifest.len(), |&(offset, _)| offset);
                    parsed.push(ParsedEntry {
                        common,
                        body,
                        range: section.start..end,
                    });
                }
            }
        }
    }
    require_entry_block(current)?;
    if parsed.is_empty() {
        return Err(invalid("manifest contains no structured entries"));
    }
    Ok(parsed)
}

fn require_entry_block(section: Option<Section<'_>>) -> Result<(), TrainingDriverError> {
    if section.is_some_and(|section| !section.has_json) {
        return Err(invalid("manifest entry is missing its JSON block"));
    }
    Ok(())
}

fn valid_kind_token(kind: &str) -> bool {
    !kind.is_empty()
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_time(time: &str) -> bool {
    let shape = b"0000-00-00 00:00 ET";
    time.len() == shape.len()
        && time
            .bytes()
            .zip(shape.iter().copied())
            .all(|(got, expected)| {
                if expected == b'0' {
                    got.is_ascii_digit()
                } else {
                    got == expected
                }
            })
}

// The first-parent chain proves ancestry and append-only bytes. In unsigned
// history, another author's commit placed on that chain by a fast-forward or
// rebase is indistinguishable from a direct lead commit.
pub(super) fn verify_entry_commit(
    repository: &Path,
    manifest_path: &Path,
    manifest: &[u8],
    entry: &EntryProof,
) -> Result<(), TrainingDriverError> {
    if manifest_path.file_name().and_then(|name| name.to_str()) != Some(entry.records.file_name()) {
        return Err(invalid(format!(
            "resume must use the fixed {} path",
            entry.records.file_name()
        )));
    }
    let top = git(repository, &["rev-parse", "--show-toplevel"])?;
    let top = std::str::from_utf8(&top).map_err(|_| invalid("invalid records repository root"))?;
    let root = Path::new(top.trim_end_matches(['\r', '\n']));
    let canonical_root = root.canonicalize()?;
    let canonical_path = manifest_path.canonicalize()?;
    let relative = canonical_path
        .strip_prefix(canonical_root)
        .map_err(|_| invalid("resume manifest is outside the records repository"))?;
    let relative = git_path(relative)?;
    if relative != entry.records.repository_path() {
        return Err(invalid(
            "resume manifest is not at its fixed repository path",
        ));
    }
    let lead_ref = resolve_lead_ref(root, &entry.lead_branch)?;
    let history = git(
        root,
        &["rev-list", "--first-parent", "--parents", &lead_ref, "--"],
    )?;
    let history =
        std::str::from_utf8(&history).map_err(|_| invalid("invalid lead branch history"))?;
    let chain: Vec<_> = history
        .lines()
        .map(|line| line.split_ascii_whitespace().collect::<Vec<_>>())
        .collect();
    if chain.is_empty() || chain.iter().any(Vec::is_empty) {
        return Err(invalid("lead branch has no usable history"));
    }
    let mut queries = String::new();
    for commit in &chain {
        use std::fmt::Write as _;
        writeln!(queries, "{}:{relative}", commit[0]).expect("write to String");
    }
    let objects = git_with_input(
        root,
        &["cat-file", "--batch-check=%(objecttype) %(objectname)"],
        &queries,
    )?;
    let objects =
        std::str::from_utf8(&objects).map_err(|_| invalid("invalid manifest blob inventory"))?;
    let objects: Vec<_> = objects.lines().collect();
    if objects.len() != chain.len() {
        return Err(invalid("incomplete manifest blob inventory"));
    }

    let mut previous_oid = None;
    let mut previous = Vec::new();
    let mut introduced = false;
    let index = usize::try_from(entry.seq - 1).map_err(|_| invalid("invalid resume sequence"))?;
    for (commit, object) in chain.iter().zip(objects).rev() {
        let Some(oid) = object.strip_prefix("blob ") else {
            if previous_oid.is_some() {
                return Err(invalid(
                    "lead branch removed or renamed the manifest (append-only violation)",
                ));
            }
            continue;
        };
        if previous_oid == Some(oid) {
            continue;
        }
        let bytes = git(root, &["cat-file", "blob", oid])?;
        if !bytes.starts_with(&previous) {
            return Err(invalid(
                "lead branch rewrote or truncated the manifest (append-only violation)",
            ));
        }
        let parsed = parse_entries(&bytes)?;
        let matching = parsed.get(index);
        if previous_oid.is_none() {
            check_creation(root, &relative, commit)?;
            if matching.is_some() {
                return Err(invalid(
                    "resume entry must be appended after manifest creation",
                ));
            }
        } else if matching.is_some() && !introduced {
            if commit.len() != 2 {
                return Err(invalid(
                    "resume entry must be introduced by a non-merge commit on the lead branch",
                ));
            }
            introduced = true;
        }
        if introduced
            && matching
                .is_none_or(|found| bytes[found.range.clone()] != manifest[entry.range.clone()])
        {
            return Err(invalid("resume entry bytes differ on the lead branch"));
        }
        previous_oid = Some(oid);
        previous = bytes;
    }
    if !introduced {
        return Err(invalid(
            "resume entry is absent from the lead branch's first-parent history",
        ));
    }
    let tip_entries = parse_entries(&previous)?;
    if !previous.starts_with(manifest)
        || (previous.len() > manifest.len() && !manifest.ends_with(b"\n"))
        || previous[tip_entries[0].range.clone()] != manifest[entry.entry_one.clone()]
    {
        return Err(invalid(
            "pinned manifest is not an exact byte prefix of the lead branch tip",
        ));
    }
    Ok(())
}

fn resolve_lead_ref(repository: &Path, branch: &str) -> Result<String, TrainingDriverError> {
    let candidates = if branch.starts_with("refs/heads/") || branch.starts_with("refs/remotes/") {
        vec![branch.to_owned()]
    } else {
        vec![
            format!("refs/heads/{branch}"),
            format!("refs/remotes/{branch}"),
        ]
    };
    for candidate in candidates {
        if git_command(repository, &["show-ref", "--verify", "--quiet", &candidate])
            .output()?
            .status
            .success()
        {
            return Ok(candidate);
        }
    }
    Err(invalid("manifest entry 1 lead_branch was not found"))
}

fn check_creation(
    repository: &Path,
    path: &str,
    commit: &[&str],
) -> Result<(), TrainingDriverError> {
    if commit.len() > 2 {
        return Err(invalid("manifest was created by a merge commit"));
    }
    if let Some(&parent) = commit.get(1) {
        let diff = git(
            repository,
            &[
                "diff-tree",
                "-r",
                "-M",
                "-C",
                "--find-copies-harder",
                "--name-status",
                "--no-commit-id",
                "-z",
                parent,
                commit[0],
            ],
        )?;
        let mut fields = diff.split(|&byte| byte == 0);
        while let Some(status) = fields.next().filter(|field| !field.is_empty()) {
            let _from = fields.next();
            if (status.starts_with(b"R") || status.starts_with(b"C"))
                && fields.next() == Some(path.as_bytes())
            {
                return Err(invalid("manifest was created by rename or copy"));
            }
        }
    }
    Ok(())
}

fn git_path(path: &Path) -> Result<String, TrainingDriverError> {
    let name = path
        .to_str()
        .filter(|name| !name.is_empty() && !name.contains(['\r', '\n']))
        .ok_or_else(|| invalid("invalid resume manifest path"))?;
    Ok(name.replace(std::path::MAIN_SEPARATOR, "/"))
}

fn git(repository: &Path, args: &[&str]) -> Result<Vec<u8>, TrainingDriverError> {
    // Refinement 8 (origin): git is an external tool.
    git_output(
        git_command(repository, args)
            .output()
            .map_err(external_io)?,
        args[0],
    )
}

fn git_with_input(
    repository: &Path,
    args: &[&str],
    input: &str,
) -> Result<Vec<u8>, TrainingDriverError> {
    let mut process = git_command(repository, args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(external_io)?;
    let mut stdin = process.stdin.take().expect("git stdin pipe");
    let output = std::thread::scope(|scope| {
        let write = scope.spawn(move || stdin.write_all(input.as_bytes()));
        let output = process.wait_with_output();
        write.join().expect("git input writer")?;
        output
    })
    .map_err(external_io)?;
    git_output(output, args[0])
}

fn git_command(repository: &Path, args: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("--no-replace-objects")
        .arg("--literal-pathspecs")
        .arg("-C")
        .arg(repository)
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR");
    command
}

fn git_output(output: Output, subcommand: &str) -> Result<Vec<u8>, TrainingDriverError> {
    if !output.status.success() {
        return Err(invalid(format!(
            "cannot verify resume commit using git {subcommand}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}
