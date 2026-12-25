//! Codegen: `data/cards_v1.json` -> `$OUT_DIR/card_defs.rs`, included
//! verbatim by `src/card_def.rs`.
//!
//! Fails the build on:
//! - schema version mismatch (`cards_v1.json`'s `"version"` != what this
//!   codegen understands)
//! - duplicate card names
//! - a card with empty deck coverage (`"decks": []`)
//! - a Kindred card with no other card type
//!
//! `u16` ids are assigned in JSON array order (stable: the file is a
//! checked-in fixed pool, not regenerated per build). Executability and
//! full-support status come from each record's fail-closed
//! `engine_capability`; ordinary supported permanents and intrinsic basic-
//! land mana are generated from metadata, while exceptional rules text is
//! still composed explicitly below.
//!
//! The build also embeds a Git commit-tree integrity proof: build HEAD, its
//! exact Git tree object, clean/dirty status, and a deterministic SHA-256 over
//! every tracked path, mode, type, and Git blob (or gitlink id). This is not a sealed-builder or
//! complete rustc-input attestation; it does not claim to capture toolchain,
//! environment, proc-macro, generated, or every dependency byte consumed by
//! compilation.

mod build_eternal_c1a_v1;
mod build_eternal_c1b_v1;
mod build_eternal_c1c_v1;
mod build_eternal_c2a_v1;
mod build_eternal_c2b_v1;
mod build_eternal_c2c_v1;
mod build_eternal_c3a_v1;
mod build_eternal_c3b_v1;
mod build_eternal_c3c_v1;
mod build_eternal_c4a_v1;
mod build_eternal_c4b_v1;
mod build_eternal_c4c_v1;
mod build_eternal_c5a_v1;
mod build_eternal_c5b_v1;
mod build_eternal_c5c_v1;
mod build_eternal_c5d_v1;
mod build_eternal_c6a_v1;
mod build_eternal_c6b_v1;
mod build_eternal_c6c_v1;
mod build_eternal_c7a_v1;
mod build_eternal_c7b_v1;
mod build_eternal_c7c_v1;
mod build_eternal_c8a_v1;
mod build_eternal_c8b_v1;
mod build_eternal_c8c_v1;
mod build_eternal_c9a_v1;
mod build_eternal_c9b_v1;
mod build_eternal_c9c_v1;
mod build_eternal_e5a_v1;
mod build_eternal_e5b_v1;
mod build_eternal_e6a_v1;
mod build_eternal_e6b_v1;
mod build_eternal_e7a_v1;
mod build_eternal_e7b_v1;
mod build_eternal_e8a_v1;
mod build_eternal_e8b_v1;
mod build_eternal_e9a_v1;
mod build_eternal_e9b_v1;
mod build_eternal_lurrus_v1;
mod build_eternal_p1a_v1;
mod build_eternal_p1b_v1;
mod build_eternal_p2a_v1;
mod build_eternal_p2b_v1;
mod build_eternal_p2c_v1;
mod build_eternal_p2d_v1;
mod build_eternal_p3a_v1;
mod build_eternal_p3b_v1;
mod build_eternal_p3c_v1;
mod build_eternal_p3d_v1;
mod build_eternal_p3e_v1;
mod build_eternal_p3f_v1;
mod build_eternal_p3g_v1;
mod build_eternal_p3h_v1;
mod build_eternal_p3i_v1;
mod build_eternal_pf1a_v1;
mod build_eternal_pf1b_v1;
mod build_eternal_pf1c_v1;
mod build_eternal_pf2a_v1;
mod build_eternal_pf2b_v1;
mod build_eternal_pf2c_v1;
mod build_eternal_s1a_v1;
mod build_eternal_s1b_v1;
mod build_eternal_s1c_v1;
mod build_eternal_s1d_v1;
mod build_eternal_s1e_v1;
mod build_eternal_s1f_v1;
mod build_eternal_s1g_v1;
mod build_eternal_s1j_v1;
mod build_eternal_s1l_v1;
mod build_eternal_s1m_v1;
mod build_eternal_s1n_v1;
mod build_eternal_s1o_v1;
mod build_eternal_s1q_v1;
mod build_eternal_v1;
mod build_eternal_vintage_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w01_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w02_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w03_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w04_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w05_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w06_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w07_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w08_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w09_v1;
#[cfg(feature = "popular-202612-fixtures")]
mod build_popular_w10_v1;
mod build_standard_v1;
#[allow(dead_code)]
#[path = "../build_support/native_store_build_capture_v1.rs"]
mod native_store_build_capture_v1;
#[path = "../build_support/standard_lands_v1.rs"]
mod standard_lands;
#[cfg(feature = "popular-202612-fixtures")]
use build_popular_w05_v1::land_fields;
#[cfg(not(feature = "popular-202612-fixtures"))]
use standard_lands::fields as land_fields;
#[allow(dead_code)]
#[path = "src/strict_source_tree_attestation_v1.rs"]
mod strict_source_tree_attestation_v1;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const EXPECTED_SCHEMA_VERSION: u32 = 2;
const TRACKED_TREE_HASH_CONTRACT: &str =
    "git-ls-tree-r-z-path-mode-type-framed-blob-content-or-gitlink-oid-sha256/v1";

#[derive(Debug, Deserialize)]
struct CardJson {
    name: String,
    /// Absent means `no_effect`: adding a registry record can never make a
    /// card playable accidentally. `partial` is executable but is rejected
    /// by the full-deck preflight; `full` is both executable and accepted.
    #[serde(default)]
    engine_capability: EngineCapabilityJson,
    mana_cost: String,
    mana_value: u16,
    #[serde(default)]
    types: Vec<String>,
    #[serde(default)]
    subtypes: Vec<String>,
    #[serde(default)]
    supertypes: Vec<String>,
    power: Option<i32>,
    toughness: Option<i32>,
    #[serde(default)]
    starting_loyalty: Option<u16>,
    is_land: bool,
    #[serde(default)]
    produces_mana: Vec<String>,
    #[serde(default)]
    colors: Vec<String>,
    #[serde(default)]
    mechanics: Vec<String>,
    decks: Vec<String>,
    /// A permanent token (e.g. Blood), not itself a deck card: exempt from
    /// the empty-deck-coverage check (see `main`'s validation loop) and
    /// never castable (its `Special` falls through to `Special::None`,
    /// giving it `no_effect`/`no_effect`/`TargetSpec::None` -- correct,
    /// since tokens are never cast, only created by another card's effect).
    #[serde(default)]
    is_token: bool,
    #[serde(default)]
    other_controlled_nontoken_death_v1: Option<OtherControlledNontokenDeathJsonV1>,
    #[serde(default)]
    intrinsic_keywords_v1: Vec<IntrinsicKeywordJsonV1>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OtherControlledNontokenDeathJsonV1 {
    MayRevealCreatureToHandRandomBottom,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum IntrinsicKeywordJsonV1 {
    Reach,
}

fn other_controlled_nontoken_death_v1(card: &CardJson) -> &'static str {
    if card.engine_capability == EngineCapabilityJson::NoEffect {
        return "None";
    }
    match card.other_controlled_nontoken_death_v1 {
        Some(OtherControlledNontokenDeathJsonV1::MayRevealCreatureToHandRandomBottom) => {
            "Some(OtherControlledNontokenDeathDefV1::MayRevealCreatureToHandRandomBottom)"
        }
        None => "None",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum EngineCapabilityJson {
    #[default]
    NoEffect,
    Partial,
    Full,
}

#[derive(Debug, Deserialize)]
struct CardsFile {
    version: u32,
    cards: Vec<CardJson>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeDeckCatalogJson {
    schema: String,
    protocol: String,
    source_hash_normalization: String,
    materialization: RuntimeDeckMaterializationJson,
    card_ids: RuntimeDeckCardIdsJson,
    decks: Vec<RuntimeDeckJson>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeDeckMaterializationJson {
    order: String,
    source_row_ordinal_base: u32,
    copy_ordinal_base: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeDeckCardIdsJson {
    assignment: String,
    deck_hash_algorithm: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeDeckJson {
    canonical_pool_order: u32,
    id: String,
    source_path: String,
    source_sha256: String,
    mainboard_copy_count: usize,
    unique_mainboard_cards: usize,
    runtime_deck_hash: String,
    materialized_mainboard: Vec<RuntimeDeckCopyJson>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeDeckCopyJson {
    source_row_ordinal: u32,
    copy_ordinal: u32,
    name: String,
    card_id: u16,
}

#[derive(Debug)]
struct GitTreeEntry {
    mode: Vec<u8>,
    kind: Vec<u8>,
    object_id: String,
    path: Vec<u8>,
}

fn git_output(repo_root: &Path, args: &[&str], operation: &str) -> Vec<u8> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo_root)
        .output()
        .unwrap_or_else(|error| panic!("failed to execute git for {operation}: {error}"));
    if !output.status.success() {
        panic!("git failed while resolving {operation}");
    }
    output.stdout
}

fn git_text(repo_root: &Path, args: &[&str], operation: &str) -> String {
    let bytes = git_output(repo_root, args, operation);
    std::str::from_utf8(&bytes)
        .unwrap_or_else(|_| panic!("git returned non-UTF-8 data for {operation}"))
        .trim()
        .to_string()
}

fn parse_tree_entries(bytes: &[u8]) -> Vec<GitTreeEntry> {
    let mut entries = Vec::new();
    for record in bytes
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let tab = record
            .iter()
            .position(|byte| *byte == b'\t')
            .expect("git ls-tree record contains a path separator");
        let mut metadata = record[..tab].split(|byte| *byte == b' ');
        let mode = metadata.next().expect("git ls-tree record contains a mode");
        let kind = metadata.next().expect("git ls-tree record contains a type");
        let object_id = metadata
            .next()
            .expect("git ls-tree record contains an object id");
        if metadata.next().is_some()
            || mode.is_empty()
            || kind.is_empty()
            || object_id.is_empty()
            || record[tab + 1..].is_empty()
        {
            panic!("git ls-tree returned malformed tracked-tree metadata");
        }
        let object_id = std::str::from_utf8(object_id)
            .expect("git object id is ASCII")
            .to_string();
        if !object_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            panic!("git ls-tree returned a malformed object id");
        }
        entries.push(GitTreeEntry {
            mode: mode.to_vec(),
            kind: kind.to_vec(),
            object_id,
            path: record[tab + 1..].to_vec(),
        });
    }
    entries.sort_by(|left, right| left.path.cmp(&right.path));
    if entries.windows(2).any(|pair| pair[0].path == pair[1].path) {
        panic!("git ls-tree returned duplicate tracked paths");
    }
    entries
}

fn git_blob_contents(repo_root: &Path, entries: &[GitTreeEntry]) -> Vec<Option<Vec<u8>>> {
    let mut child = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("git cat-file starts for tracked-tree binding");
    let mut stdin = child.stdin.take().expect("git cat-file stdin is piped");
    // Drain responses while submitting requests: either pipe can fill first.
    let (output, write_result) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || -> std::io::Result<()> {
            for entry in entries.iter().filter(|entry| entry.kind == b"blob") {
                writeln!(stdin, "{}", entry.object_id)?;
            }
            drop(stdin);
            Ok(())
        });
        let output = child.wait_with_output();
        (output, writer.join())
    });
    write_result
        .expect("git cat-file request writer completes")
        .expect("git cat-file accepts tracked blob ids");
    let output = output.expect("git cat-file completes for tracked-tree binding");
    if !output.status.success() {
        panic!("git cat-file failed for tracked-tree binding");
    }

    let mut cursor = 0usize;
    let mut contents = Vec::with_capacity(entries.len());
    for entry in entries {
        if entry.kind == b"commit" {
            if entry.mode != b"160000" {
                panic!("tracked commit entry is not a gitlink");
            }
            contents.push(None);
            continue;
        }
        if entry.kind != b"blob" || entry.mode == b"160000" {
            panic!("tracked tree contains an unsupported entry type");
        }
        let relative_newline = output.stdout[cursor..]
            .iter()
            .position(|byte| *byte == b'\n')
            .expect("git cat-file response contains a header terminator");
        let header_end = cursor + relative_newline;
        let header = std::str::from_utf8(&output.stdout[cursor..header_end])
            .expect("git cat-file header is ASCII");
        let mut fields = header.split(' ');
        let returned_id = fields.next().expect("git cat-file header has object id");
        let returned_kind = fields.next().expect("git cat-file header has type");
        let size = fields
            .next()
            .expect("git cat-file header has size")
            .parse::<usize>()
            .expect("git cat-file blob size fits usize");
        if fields.next().is_some() || returned_id != entry.object_id || returned_kind != "blob" {
            panic!("git cat-file returned unexpected tracked blob metadata");
        }
        let content_start = header_end + 1;
        let content_end = content_start
            .checked_add(size)
            .expect("tracked blob bounds fit usize");
        if content_end >= output.stdout.len() || output.stdout[content_end] != b'\n' {
            panic!("git cat-file returned a truncated tracked blob");
        }
        contents.push(Some(output.stdout[content_start..content_end].to_vec()));
        cursor = content_end + 1;
    }
    if cursor != output.stdout.len() {
        panic!("git cat-file returned unconsumed tracked blob bytes");
    }
    contents
}

fn hash_frame(hasher: &mut Sha256, bytes: &[u8]) {
    hasher.update((bytes.len() as u64).to_be_bytes());
    hasher.update(bytes);
}

fn tracked_tree_sha256(repo_root: &Path, commit: &str) -> String {
    let listing = git_output(
        repo_root,
        &["ls-tree", "-r", "-z", "--full-tree", commit],
        "tracked tree listing",
    );
    let entries = parse_tree_entries(&listing);
    let contents = git_blob_contents(repo_root, &entries);
    let mut hasher = Sha256::new();
    hasher.update(TRACKED_TREE_HASH_CONTRACT.as_bytes());
    hasher.update([0]);
    hasher.update((entries.len() as u64).to_be_bytes());
    for (entry, content) in entries.iter().zip(contents.iter()) {
        hash_frame(&mut hasher, &entry.path);
        hash_frame(&mut hasher, &entry.mode);
        hash_frame(&mut hasher, &entry.kind);
        match content {
            Some(bytes) => hash_frame(&mut hasher, bytes),
            None => hash_frame(&mut hasher, entry.object_id.as_bytes()),
        }
    }
    format!("{:x}", hasher.finalize())
}

fn resolve_git_path(repo_root: &Path, name: &str) -> PathBuf {
    let resolved = git_text(
        repo_root,
        &["rev-parse", "--git-path", name],
        "git metadata path",
    );
    let path = PathBuf::from(resolved);
    if path.is_absolute() {
        path
    } else {
        repo_root.join(path)
    }
}

/// Cargo treats a rerun-if-changed path that does not exist as changed on
/// every build, so a missing Git metadata file (a fresh `actions/checkout`
/// has no packed-refs, and a packed branch has no loose ref) would rerun this
/// script and rebuild the crate and every test binary on each cargo command.
/// Skipping one is safe because every commit, checkout or reset that could
/// create it also appends to logs/HEAD (the HEAD reflog), watched below.
fn emit_git_path_rerun_input(repo_root: &Path, name: &str) {
    let path = resolve_git_path(repo_root, name);
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn emit_commit_tree_rerun_inputs(repo_root: &Path) {
    for name in ["HEAD", "logs/HEAD", "index", "packed-refs"] {
        emit_git_path_rerun_input(repo_root, name);
    }
    let symbolic_ref = Command::new("git")
        .args(["symbolic-ref", "-q", "HEAD"])
        .current_dir(repo_root)
        .output()
        .expect("git symbolic-ref executes for commit-tree binding");
    if symbolic_ref.status.success() {
        let reference = std::str::from_utf8(&symbolic_ref.stdout)
            .expect("git symbolic ref is UTF-8")
            .trim();
        emit_git_path_rerun_input(repo_root, reference);
    }
    let tracked = git_output(
        repo_root,
        &["ls-files", "-z"],
        "tracked worktree rerun inputs",
    );
    for path in tracked
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        let path =
            std::str::from_utf8(path).expect("tracked paths must be UTF-8 for Cargo rerun binding");
        println!("cargo:rerun-if-changed={}", repo_root.join(path).display());
    }
    for name in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
}

fn configure_commit_tree_binding(repo_root: &Path) {
    emit_commit_tree_rerun_inputs(repo_root);
    let head = git_text(repo_root, &["rev-parse", "HEAD"], "build HEAD binding");
    if head.len() != 40
        || !head
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        panic!("build HEAD binding is not a lowercase SHA-1 commit id");
    }
    let treeish = format!("{head}^{{tree}}");
    let tree = git_text(
        repo_root,
        &["rev-parse", "--verify", &treeish],
        "build Git tree binding",
    );
    if tree.len() != 40
        || !tree
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        panic!("build Git tree binding is not a lowercase SHA-1 tree id");
    }
    let status = git_output(
        repo_root,
        // --no-optional-locks: refreshing the index here would change a
        // watched file and rerun this script on the next cargo command.
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=all",
        ],
        "build source status",
    );
    let clean = status.is_empty();
    let tree_sha256 = tracked_tree_sha256(repo_root, &head);
    println!("cargo:rustc-env=MTG_KERNEL_BUILD_GIT_HEAD={head}");
    println!("cargo:rustc-env=MTG_KERNEL_BUILD_GIT_TREE={tree}");
    println!("cargo:rustc-env=MTG_KERNEL_BUILD_GIT_CLEAN={clean}");
    println!("cargo:rustc-env=MTG_KERNEL_BUILD_TRACKED_TREE_SHA256={tree_sha256}");
    println!("cargo:rustc-env=MTG_KERNEL_BUILD_TRACKED_TREE_CONTRACT={TRACKED_TREE_HASH_CONTRACT}");
}

/// The build-override variables re-exported to the crate so
/// `model_guided_search_contract_digests_v1` can certify (or refuse to
/// certify) the build it is compiled into.
///
/// `option_env!` inside the crate is NOT sufficient on its own, which is
/// the whole reason this function exists. Flags configured in a
/// `.cargo/config.toml` `[build] rustflags` key or a
/// `[target.<triple>] rustflags` table are applied by Cargo to the rustc
/// invocation WITHOUT ever appearing in an environment variable the
/// compiled crate can observe, so a configured
/// `-C llvm-args=-fp-contract=fast` used to pass certification untouched.
///
/// A build script sees the resolved picture: Cargo sets
/// `CARGO_ENCODED_RUSTFLAGS` for build scripts, and that value already
/// includes config-derived flags. Re-exporting it with
/// `cargo:rustc-env` puts the effective flag set where `option_env!` can
/// read it at crate-compile time.
///
/// The pair `(source variable, re-exported name)`. Plain `RUSTC` is
/// deliberately absent: Cargo always sets it for build scripts (to the
/// rustc it is driving), so its mere presence is not evidence of an
/// override, and its value is an absolute path that would make any digest
/// binding it host-specific. The crate keeps its own compile-time
/// `option_env!("RUSTC")` check for that variable instead.
const EFFECTIVE_BUILD_FLAG_VARIABLES: &[(&str, &str)] = &[
    (
        "CARGO_ENCODED_RUSTFLAGS",
        "MTG_KERNEL_EFFECTIVE_ENCODED_RUSTFLAGS",
    ),
    ("RUSTFLAGS", "MTG_KERNEL_EFFECTIVE_RUSTFLAGS"),
    (
        "CARGO_BUILD_RUSTFLAGS",
        "MTG_KERNEL_EFFECTIVE_BUILD_RUSTFLAGS",
    ),
    ("RUSTC_WRAPPER", "MTG_KERNEL_EFFECTIVE_RUSTC_WRAPPER"),
    (
        "RUSTC_WORKSPACE_WRAPPER",
        "MTG_KERNEL_EFFECTIVE_RUSTC_WORKSPACE_WRAPPER",
    ),
    ("CARGO_BUILD_TARGET", "MTG_KERNEL_EFFECTIVE_BUILD_TARGET"),
];

/// Flattens a build-flag value into something safe to carry through
/// `cargo:rustc-env`, WITHOUT destroying the substrings the crate scans
/// for.
///
/// `CARGO_ENCODED_RUSTFLAGS` separates flags with `\x1f`, and any control
/// character (a newline above all) would corrupt the one-line
/// `cargo:` directive protocol. Every control character therefore becomes
/// a space: flags stay individually readable and every forbidden fragment
/// (`fp-contract`, `+fma`, ...) survives intact, because none of them
/// contains a control character. Hex- or base64-encoding the value would
/// have been safe too, but would have made the crate's substring scan
/// impossible without a decoder.
fn flatten_build_flag_value(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

/// Re-exports the effective build-flag environment to the crate.
///
/// Every variable is emitted unconditionally, empty when unset, so the
/// crate can distinguish "the build script reported no override" from
/// "the build script never ran". The latter is treated as a violation on
/// the crate side, because a certification that silently degrades to
/// "no evidence" is not a certification.
fn configure_effective_build_flags() {
    for (source, exported) in EFFECTIVE_BUILD_FLAG_VARIABLES {
        println!("cargo:rerun-if-env-changed={source}");
        let value = env::var(source).unwrap_or_default();
        println!(
            "cargo:rustc-env={exported}={}",
            flatten_build_flag_value(&value)
        );
    }
    // The target-specific table, which only exists once the triple is
    // known. `TARGET` is always set for build scripts; the variable name
    // Cargo honours is the upper-cased triple with `-` mapped to `_`.
    let target = env::var("TARGET").unwrap_or_default();
    let target_variable = format!(
        "CARGO_TARGET_{}_RUSTFLAGS",
        target.to_uppercase().replace('-', "_")
    );
    println!("cargo:rerun-if-env-changed={target_variable}");
    let target_value = env::var(&target_variable).unwrap_or_default();
    println!(
        "cargo:rustc-env=MTG_KERNEL_EFFECTIVE_TARGET_RUSTFLAGS={}",
        flatten_build_flag_value(&target_value)
    );
    // Recorded so a violation report can name the table it came from.
    println!("cargo:rustc-env=MTG_KERNEL_EFFECTIVE_TARGET_RUSTFLAGS_VARIABLE={target_variable}");
}

fn canonical_json(value: &Value, output: &mut String) {
    match value {
        Value::Null => output.push_str("null"),
        Value::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
        Value::Number(value) => output.push_str(&value.to_string()),
        Value::String(value) => output
            .push_str(&serde_json::to_string(value).expect("JSON strings serialize canonically")),
        Value::Array(values) => {
            output.push('[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                canonical_json(value, output);
            }
            output.push(']');
        }
        Value::Object(values) => {
            output.push('{');
            let mut keys: Vec<_> = values.keys().collect();
            keys.sort_unstable();
            for (index, key) in keys.into_iter().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                output.push_str(
                    &serde_json::to_string(key).expect("JSON object keys serialize canonically"),
                );
                output.push(':');
                canonical_json(&values[key], output);
            }
            output.push('}');
        }
    }
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn canonical_json_sha256(value: &Value) -> [u8; 32] {
    let mut canonical = String::new();
    canonical_json(value, &mut canonical);
    sha256_bytes(canonical.as_bytes())
}

fn sha256_hex(bytes: [u8; 32]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn json_string<'a>(value: &'a Value, field: &str, source: &Path) -> &'a str {
    value
        .get(field)
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{}: {field} must be a string", source.display()))
}

fn json_u64(value: &Value, field: &str, source: &Path) -> u64 {
    value
        .get(field)
        .and_then(Value::as_u64)
        .unwrap_or_else(|| panic!("{}: {field} must be an unsigned integer", source.display()))
}

fn require_exact_object_keys(value: &Value, expected: &[&str], label: &str, source: &Path) {
    let object = value
        .as_object()
        .unwrap_or_else(|| panic!("{}: {label} must be an object", source.display()));
    let mut actual = object.keys().map(String::as_str).collect::<Vec<_>>();
    let mut expected = expected.to_vec();
    actual.sort_unstable();
    expected.sort_unstable();
    if actual != expected {
        panic!(
            "{}: {label} keys drift: expected {expected:?}, found {actual:?}",
            source.display()
        );
    }
}

fn require_exact_string_pairs(
    value: &Value,
    expected: &[(&str, &str)],
    label: &str,
    source: &Path,
) {
    let rows = value
        .as_array()
        .unwrap_or_else(|| panic!("{}: {label} must be an array", source.display()));
    if rows.len() != expected.len() {
        panic!(
            "{}: {label} width drift: expected {}, found {}",
            source.display(),
            expected.len(),
            rows.len()
        );
    }
    for (index, ((expected_name, expected_encoding), row)) in expected.iter().zip(rows).enumerate()
    {
        let pair = row.as_array().unwrap_or_else(|| {
            panic!(
                "{}: {label}[{index}] must be a two-string array",
                source.display()
            )
        });
        if pair.len() != 2
            || pair[0].as_str() != Some(expected_name)
            || pair[1].as_str() != Some(expected_encoding)
        {
            panic!(
                "{}: {label}[{index}] drift: expected [{expected_name:?}, {expected_encoding:?}], found {row}",
                source.display()
            );
        }
    }
}

fn parse_sha256(value: &str, label: &str) -> [u8; 32] {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        panic!("{label} must be a 64-character lowercase SHA-256");
    }
    let mut digest = [0_u8; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
            .expect("validated SHA-256 pairs parse as hexadecimal");
    }
    digest
}

fn require_digest(actual: [u8; 32], expected: [u8; 32], label: &str) {
    if actual != expected {
        panic!(
            "flat-policy-v1 {label} mismatch: generated {}, recomputed {}",
            sha256_hex(expected),
            sha256_hex(actual)
        );
    }
}

fn require_digest_v2(actual: [u8; 32], expected: [u8; 32], label: &str) {
    if actual != expected {
        panic!(
            "flat-policy-v2 {label} mismatch: generated {}, recomputed {}",
            sha256_hex(expected),
            sha256_hex(actual)
        );
    }
}

fn rust_byte_array(bytes: [u8; 32]) -> String {
    let mut output = String::from("[");
    for (index, byte) in bytes.iter().enumerate() {
        if index != 0 {
            output.push_str(", ");
        }
        write!(output, "0x{byte:02x}").expect("writing generated Rust to a String cannot fail");
    }
    output.push(']');
    output
}

fn flat_policy_contract_codegen(repo_root: &Path) -> String {
    const INVENTORY_SCHEMA: &str = "flat-policy-feature-inventory-v1";
    const GOLDENS_SCHEMA: &str = "flat-policy-v1-independent-goldens-v1";
    const CROSSWALK_SCHEMA: &str = "flat-policy-action-ref-role-crosswalk-v1";
    const CROSSWALK_VERSION: u64 = 1;
    const INTERNAL_ROLES: [(&str, u64, u64); 8] = [
        ("source", 0, 0),
        ("candidate", 1, 1),
        ("card", 2, 2),
        ("attacker", 3, 3),
        ("blocker", 4, 4),
        ("target_object", 5, 5),
        ("cards", 6, 6),
        ("pending_sources", 7, 9),
    ];
    const PROJECTION_ROLES: [(&str, u64); 10] = [
        ("source", 0),
        ("candidate", 1),
        ("card", 2),
        ("attacker", 3),
        ("blocker", 4),
        ("target_object", 5),
        ("cards", 6),
        ("attackers", 7),
        ("blockers", 8),
        ("pending_sources", 9),
    ];
    const PROJECTION_ONLY: [(&str, u64); 2] = [("attackers", 7), ("blockers", 8)];

    let inventory_path = repo_root.join("data/flat_policy_v1/feature_inventory_v1.json");
    let goldens_path = repo_root.join("data/flat_policy_v1/goldens_v1.json");
    let typed_layout_path = repo_root.join("mtg-kernel/src/flat_policy_v1.rs");
    let features_path = repo_root.join("python/mtg_kernel_rl/features.py");
    let cards_path = repo_root.join("data/cards_v1.json");
    for path in [
        &inventory_path,
        &goldens_path,
        &typed_layout_path,
        &features_path,
        &cards_path,
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let inventory_bytes = fs::read(&inventory_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", inventory_path.display()));
    let inventory: Value = serde_json::from_slice(&inventory_bytes)
        .unwrap_or_else(|error| panic!("failed to parse {}: {error}", inventory_path.display()));
    let goldens_bytes = fs::read(&goldens_path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", goldens_path.display()));
    let goldens: Value = serde_json::from_slice(&goldens_bytes)
        .unwrap_or_else(|error| panic!("failed to parse {}: {error}", goldens_path.display()));

    if json_string(&inventory, "schema", &inventory_path) != INVENTORY_SCHEMA {
        panic!("{}: unsupported schema", inventory_path.display());
    }
    if json_string(&goldens, "schema", &goldens_path) != GOLDENS_SCHEMA {
        panic!("{}: unsupported schema", goldens_path.display());
    }

    let inventory_digest = canonical_json_sha256(&inventory);
    require_digest(
        inventory_digest,
        parse_sha256(
            json_string(&goldens, "inventory_sha256", &goldens_path),
            "goldens inventory_sha256",
        ),
        "canonical inventory digest",
    );

    let typed_layout_digest = parse_sha256(
        json_string(&inventory, "rust_typed_layout_sha256", &inventory_path),
        "inventory rust_typed_layout_sha256",
    );
    require_digest(
        sha256_bytes(&fs::read(&typed_layout_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", typed_layout_path.display())
        })),
        typed_layout_digest,
        "Rust typed-layout source digest",
    );
    require_digest(
        sha256_bytes(
            &fs::read(&features_path).unwrap_or_else(|error| {
                panic!("failed to read {}: {error}", features_path.display())
            }),
        ),
        parse_sha256(
            json_string(&inventory, "authoritative_features_sha256", &inventory_path),
            "inventory authoritative_features_sha256",
        ),
        "authoritative Python features source digest",
    );
    require_digest(
        sha256_bytes(
            &fs::read(&cards_path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", cards_path.display())),
        ),
        parse_sha256(
            json_string(&goldens, "card_catalog_sha256", &goldens_path),
            "goldens card_catalog_sha256",
        ),
        "card catalog source digest",
    );
    for field in ["feature_contract_digest", "encoding_contract_digest"] {
        let inventory_value = parse_sha256(
            json_string(&inventory, field, &inventory_path),
            &format!("inventory {field}"),
        );
        let golden_value = parse_sha256(
            json_string(&goldens, field, &goldens_path),
            &format!("goldens {field}"),
        );
        require_digest(inventory_value, golden_value, field);
    }

    let enum_maps = goldens
        .get("enum_maps")
        .and_then(Value::as_object)
        .unwrap_or_else(|| panic!("{}: enum_maps must be an object", goldens_path.display()));
    let projection_map = enum_maps
        .get("action_ref_role")
        .and_then(Value::as_object)
        .unwrap_or_else(|| {
            panic!(
                "{}: enum_maps.action_ref_role must be an object",
                goldens_path.display()
            )
        });
    if projection_map.len() != PROJECTION_ROLES.len() {
        panic!("flat-policy-v1 projection action-ref role width changed without a V1 update");
    }
    for (role, expected_id) in PROJECTION_ROLES {
        if projection_map.get(role).and_then(Value::as_u64) != Some(expected_id) {
            panic!("flat-policy-v1 projection role {role:?} changed without a V1 update");
        }
    }

    let crosswalk = goldens.get("action_ref_role_crosswalk").unwrap_or_else(|| {
        panic!(
            "{}: missing action_ref_role_crosswalk",
            goldens_path.display()
        )
    });
    let crosswalk_object = crosswalk.as_object().unwrap_or_else(|| {
        panic!(
            "{}: action_ref_role_crosswalk must be an object",
            goldens_path.display()
        )
    });
    if crosswalk_object.len() != 6
        || json_string(crosswalk, "schema", &goldens_path) != CROSSWALK_SCHEMA
        || json_u64(crosswalk, "mapping_version", &goldens_path) != CROSSWALK_VERSION
        || json_u64(crosswalk, "rust_internal_width", &goldens_path) != INTERNAL_ROLES.len() as u64
        || json_u64(crosswalk, "python_projection_width", &goldens_path)
            != PROJECTION_ROLES.len() as u64
    {
        panic!("flat-policy-v1 action-ref role crosswalk envelope changed without a V1 update");
    }
    let entries = crosswalk
        .get("entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "{}: crosswalk entries must be an array",
                goldens_path.display()
            )
        });
    if entries.len() != INTERNAL_ROLES.len() {
        panic!("flat-policy-v1 internal action-ref role width changed without a V1 update");
    }
    for (entry, (role, internal_id, projection_id)) in entries.iter().zip(INTERNAL_ROLES) {
        if entry.as_object().is_none_or(|entry| entry.len() != 3)
            || json_string(entry, "role", &goldens_path) != role
            || json_u64(entry, "rust_internal_id", &goldens_path) != internal_id
            || json_u64(entry, "python_projection_id", &goldens_path) != projection_id
        {
            panic!("flat-policy-v1 internal role {role:?} crosswalk changed without a V1 update");
        }
    }
    let projection_only = crosswalk
        .get("projection_only")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "{}: crosswalk projection_only must be an array",
                goldens_path.display()
            )
        });
    if projection_only.len() != PROJECTION_ONLY.len() {
        panic!("flat-policy-v1 projection-only action-ref roles changed without a V1 update");
    }
    for (entry, (role, projection_id)) in projection_only.iter().zip(PROJECTION_ONLY) {
        if entry.as_object().is_none_or(|entry| entry.len() != 2)
            || json_string(entry, "role", &goldens_path) != role
            || json_u64(entry, "python_projection_id", &goldens_path) != projection_id
        {
            panic!("flat-policy-v1 projection-only role {role:?} changed without a V1 update");
        }
    }

    let mapping_contract = serde_json::json!({
        "action_ref_role_crosswalk": crosswalk,
        "enum_maps": Value::Object(enum_maps.clone()),
    });
    let mapping_digest = canonical_json_sha256(&mapping_contract);
    require_digest(
        mapping_digest,
        parse_sha256(
            json_string(&goldens, "mapping_sha256", &goldens_path),
            "goldens mapping_sha256",
        ),
        "mapping digest",
    );

    let payload_digest = parse_sha256(
        json_string(&goldens, "payload_sha256", &goldens_path),
        "goldens payload_sha256",
    );
    let mut payload_without_digest = goldens.clone();
    payload_without_digest
        .as_object_mut()
        .expect("goldens root was validated as an object")
        .remove("payload_sha256");
    require_digest(
        canonical_json_sha256(&payload_without_digest),
        payload_digest,
        "goldens payload digest",
    );

    let internal_to_projection = INTERNAL_ROLES
        .iter()
        .map(|(_, _, projection_id)| projection_id.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "// @generated by mtg-kernel/build.rs from data/flat_policy_v1; do not edit.\n\
pub const FLAT_POLICY_MAPPING_SHA256_V1: [u8; 32] = {};\n\
pub const FLAT_POLICY_FEATURE_INVENTORY_SHA256_V1: [u8; 32] = {};\n\
pub const FLAT_POLICY_TYPED_LAYOUT_SHA256_V1: [u8; 32] = {};\n\
pub const FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V1: u32 = {CROSSWALK_VERSION};\n\
pub const FLAT_ACTION_REF_INTERNAL_ROLE_WIDTH_V1: u8 = {};\n\
pub const FLAT_ACTION_REF_PROJECTION_ROLE_WIDTH_V1: u8 = {};\n\
pub const FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V1: [u8; {}] = [{}];\n",
        rust_byte_array(mapping_digest),
        rust_byte_array(inventory_digest),
        rust_byte_array(typed_layout_digest),
        INTERNAL_ROLES.len(),
        PROJECTION_ROLES.len(),
        INTERNAL_ROLES.len(),
        internal_to_projection,
    )
}

fn flat_policy_contract_v2_codegen(repo_root: &Path) -> (String, String) {
    const INVENTORY_SCHEMA: &str = "flat-policy-feature-inventory-v2";
    const GOLDENS_SCHEMA: &str = "flat-policy-v2-independent-goldens-v1";
    const ACTION_CONTRACT_SCHEMA: &str = "flat-action-contract-v2";
    const BASE_INVENTORY_SCHEMA: &str = "flat-policy-feature-inventory-v1";
    const CROSSWALK_SCHEMA: &str = "flat-policy-action-ref-role-crosswalk-v1";
    const TYPED_LAYOUT_DOMAIN: &[u8] = b"mtg-kernel-flat-policy-typed-layout-v2\0";
    const VISIBLE_MANIFEST: &str = "globals,objects,relations,object_subtypes,ability_uses,goads,completed_dungeons,effect_subtype_changes,context_path_elements,actions,action_refs";
    const INTERNAL_ROLES: [(&str, u64, u64); 8] = [
        ("source", 0, 0),
        ("candidate", 1, 1),
        ("card", 2, 2),
        ("attacker", 3, 3),
        ("blocker", 4, 4),
        ("target_object", 5, 5),
        ("cards", 6, 6),
        ("pending_sources", 7, 9),
    ];
    const PROJECTION_ONLY: [(&str, u64); 2] = [("attackers", 7), ("blockers", 8)];

    let inventory_path = repo_root.join("data/flat_policy_v2/feature_inventory_v2.json");
    let goldens_path = repo_root.join("data/flat_policy_v2/goldens_v2.json");
    let action_contract_path = repo_root.join("data/flat_policy_v2/action_contract_v2.json");
    let base_inventory_path = repo_root.join("data/flat_policy_v1/feature_inventory_v1.json");
    let base_goldens_path = repo_root.join("data/flat_policy_v1/goldens_v1.json");
    let base_layout_path = repo_root.join("mtg-kernel/src/flat_policy_v1.rs");
    let overlay_layout_path = repo_root.join("mtg-kernel/src/flat_policy_v2.rs");
    let features_path = repo_root.join("python/mtg_kernel_rl/features.py");
    let topology_audit_path = repo_root.join("data/flat_policy_v2/ordered_topology_audit_v2.md");
    for path in [
        &inventory_path,
        &goldens_path,
        &action_contract_path,
        &base_inventory_path,
        &base_goldens_path,
        &base_layout_path,
        &overlay_layout_path,
        &features_path,
        &topology_audit_path,
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }

    let read_json = |path: &Path| {
        let bytes = fs::read(path)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
        let value = serde_json::from_slice(&bytes)
            .unwrap_or_else(|error| panic!("failed to parse {}: {error}", path.display()));
        (bytes, value)
    };
    let (_inventory_bytes, inventory): (Vec<u8>, Value) = read_json(&inventory_path);
    let (_, goldens): (Vec<u8>, Value) = read_json(&goldens_path);
    let (action_contract_bytes, action_contract): (Vec<u8>, Value) =
        read_json(&action_contract_path);
    let (base_inventory_bytes, base_inventory): (Vec<u8>, Value) = read_json(&base_inventory_path);
    let (_, base_goldens): (Vec<u8>, Value) = read_json(&base_goldens_path);

    if json_string(&inventory, "schema", &inventory_path) != INVENTORY_SCHEMA {
        panic!("{}: unsupported schema", inventory_path.display());
    }
    if json_string(&goldens, "schema", &goldens_path) != GOLDENS_SCHEMA {
        panic!("{}: unsupported schema", goldens_path.display());
    }
    if json_string(&action_contract, "schema", &action_contract_path) != ACTION_CONTRACT_SCHEMA {
        panic!("{}: unsupported schema", action_contract_path.display());
    }
    if json_string(&base_inventory, "schema", &base_inventory_path) != BASE_INVENTORY_SCHEMA {
        panic!("{}: unsupported base schema", base_inventory_path.display());
    }

    require_exact_object_keys(
        &action_contract,
        &[
            "schema",
            "source_digest_semantics",
            "semantic_digest_semantics",
            "type_identities",
            "typed_layouts",
            "versions",
            "reference_role_mapping",
            "candidate_commitment",
            "card_token_contract",
        ],
        "action contract root",
        &action_contract_path,
    );
    if json_string(
        &action_contract,
        "source_digest_semantics",
        &action_contract_path,
    ) != "raw_utf8_file_bytes_sha256"
        || json_string(
            &action_contract,
            "semantic_digest_semantics",
            &action_contract_path,
        ) != "canonical_json_utf8_sha256"
    {
        panic!(
            "{}: action-contract digest semantics drift",
            action_contract_path.display()
        );
    }
    let type_identities = action_contract.get("type_identities").unwrap_or_else(|| {
        panic!(
            "{}: missing type_identities",
            action_contract_path.display()
        )
    });
    require_exact_object_keys(
        type_identities,
        &[
            "action_row",
            "object_row",
            "reference_row",
            "binding",
            "slice",
            "buffers",
        ],
        "action contract type_identities",
        &action_contract_path,
    );
    for (field, expected) in [
        ("action_row", "FlatActionCoreV1_shared_by_v2"),
        ("object_row", "FlatActionObjectV2"),
        ("reference_row", "FlatActionRefV2"),
        ("binding", "FlatActionDecisionBindingV2"),
        ("slice", "FlatActionDecisionSliceV2"),
        ("buffers", "FlatActionDecisionSliceBuffersV2"),
    ] {
        if json_string(type_identities, field, &action_contract_path) != expected {
            panic!(
                "{}: action-contract type identity {field} drift",
                action_contract_path.display()
            );
        }
    }
    let action_typed_layouts = action_contract
        .get("typed_layouts")
        .unwrap_or_else(|| panic!("{}: missing typed_layouts", action_contract_path.display()));
    require_exact_object_keys(
        action_typed_layouts,
        &[
            "FlatActionDecisionBindingV2",
            "FlatActionDecisionSliceV2",
            "FlatActionDecisionSliceBuffersV2",
        ],
        "action contract typed_layouts",
        &action_contract_path,
    );
    require_exact_string_pairs(
        action_typed_layouts
            .get("FlatActionDecisionBindingV2")
            .unwrap_or_else(|| {
                panic!(
                    "{}: missing FlatActionDecisionBindingV2 layout",
                    action_contract_path.display()
                )
            }),
        &[
            ("slice_version", "u32"),
            ("ref_role_mapping_version", "u32"),
            ("card_token_mapping_version", "u32"),
            ("candidate_commitment_version", "u32"),
            ("card_db_hash", "u64"),
            ("episode_id", "u64"),
            ("environment_revision", "u64"),
            ("bound_policy_step_count", "u64"),
            ("physical_decision_id", "u64"),
            ("bound_physical_decision_count", "u64"),
            ("substep_index", "u32"),
            ("substep_count", "u32"),
            ("acting_player", "u8"),
            ("decision_kind", "u8"),
            ("legal_action_count", "u32"),
            ("candidate_order_commitment", "[u8;16]"),
        ],
        "FlatActionDecisionBindingV2 layout",
        &action_contract_path,
    );
    require_exact_string_pairs(
        action_typed_layouts
            .get("FlatActionDecisionSliceV2")
            .unwrap_or_else(|| {
                panic!(
                    "{}: missing FlatActionDecisionSliceV2 layout",
                    action_contract_path.display()
                )
            }),
        &[
            ("binding", "FlatActionDecisionBindingV2"),
            ("active_action_count", "u32"),
            ("active_ref_count", "u32"),
            ("active_object_count", "u16"),
        ],
        "FlatActionDecisionSliceV2 layout",
        &action_contract_path,
    );
    require_exact_string_pairs(
        action_typed_layouts
            .get("FlatActionDecisionSliceBuffersV2")
            .unwrap_or_else(|| {
                panic!(
                    "{}: missing FlatActionDecisionSliceBuffersV2 layout",
                    action_contract_path.display()
                )
            }),
        &[
            ("actions", "&mut[FlatActionCoreV1]"),
            ("refs", "&mut[FlatActionRefV2]"),
            ("objects", "&mut[FlatActionObjectV2]"),
        ],
        "FlatActionDecisionSliceBuffersV2 layout",
        &action_contract_path,
    );
    let action_versions = action_contract
        .get("versions")
        .unwrap_or_else(|| panic!("{}: missing versions", action_contract_path.display()));
    require_exact_object_keys(
        action_versions,
        &[
            "slice",
            "reference_role_mapping",
            "card_token_mapping",
            "candidate_commitment",
        ],
        "action contract versions",
        &action_contract_path,
    );
    for (field, expected) in [
        ("slice", 2),
        ("reference_role_mapping", 1),
        ("card_token_mapping", 2),
        ("candidate_commitment", 2),
    ] {
        if json_u64(action_versions, field, &action_contract_path) != expected {
            panic!(
                "{}: action-contract version {field} drift",
                action_contract_path.display()
            );
        }
    }

    let reference_role_mapping = action_contract
        .get("reference_role_mapping")
        .unwrap_or_else(|| {
            panic!(
                "{}: missing reference_role_mapping",
                action_contract_path.display()
            )
        });
    require_exact_object_keys(
        reference_role_mapping,
        &[
            "authority_path",
            "authority_schema",
            "mapping_version",
            "canonical_sha256",
            "compatibility",
        ],
        "action contract reference_role_mapping",
        &action_contract_path,
    );
    if json_string(
        reference_role_mapping,
        "authority_path",
        &action_contract_path,
    ) != "data/flat_policy_v1/goldens_v1.json#action_ref_role_crosswalk"
        || json_string(
            reference_role_mapping,
            "authority_schema",
            &action_contract_path,
        ) != CROSSWALK_SCHEMA
        || json_string(
            reference_role_mapping,
            "compatibility",
            &action_contract_path,
        ) != "v2_exactly_reuses_all_v1_internal_and_projection_role_ids"
    {
        panic!(
            "{}: reference-role authority identity drift",
            action_contract_path.display()
        );
    }

    let base_crosswalk = base_goldens
        .get("action_ref_role_crosswalk")
        .unwrap_or_else(|| {
            panic!(
                "{}: missing action_ref_role_crosswalk",
                base_goldens_path.display()
            )
        });
    require_exact_object_keys(
        base_crosswalk,
        &[
            "entries",
            "mapping_version",
            "projection_only",
            "python_projection_width",
            "rust_internal_width",
            "schema",
        ],
        "V1 action-ref role crosswalk authority",
        &base_goldens_path,
    );
    let crosswalk_version = json_u64(base_crosswalk, "mapping_version", &base_goldens_path);
    let internal_role_width = json_u64(base_crosswalk, "rust_internal_width", &base_goldens_path);
    let projection_role_width = json_u64(
        base_crosswalk,
        "python_projection_width",
        &base_goldens_path,
    );
    if json_string(base_crosswalk, "schema", &base_goldens_path) != CROSSWALK_SCHEMA
        || crosswalk_version != 1
        || internal_role_width != INTERNAL_ROLES.len() as u64
        || projection_role_width != 10
        || json_u64(
            reference_role_mapping,
            "mapping_version",
            &action_contract_path,
        ) != crosswalk_version
        || json_u64(
            action_versions,
            "reference_role_mapping",
            &action_contract_path,
        ) != crosswalk_version
    {
        panic!("V2 action-ref role mapping identity diverged from its V1 authority");
    }
    let entries = base_crosswalk
        .get("entries")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "{}: crosswalk entries must be an array",
                base_goldens_path.display()
            )
        });
    if entries.len() != INTERNAL_ROLES.len() {
        panic!("V2 action-ref internal role width diverged from its V1 authority");
    }
    let mut internal_to_projection = Vec::with_capacity(INTERNAL_ROLES.len());
    for (entry, (role, internal_id, projection_id)) in entries.iter().zip(INTERNAL_ROLES) {
        if entry.as_object().is_none_or(|entry| entry.len() != 3)
            || json_string(entry, "role", &base_goldens_path) != role
            || json_u64(entry, "rust_internal_id", &base_goldens_path) != internal_id
            || json_u64(entry, "python_projection_id", &base_goldens_path) != projection_id
        {
            panic!(
                "V2 action-ref role {role:?} diverged from the validated V1 crosswalk authority"
            );
        }
        internal_to_projection.push(
            u8::try_from(projection_id)
                .expect("validated V1 action-ref projection ids must fit in u8"),
        );
    }
    let projection_only = base_crosswalk
        .get("projection_only")
        .and_then(Value::as_array)
        .unwrap_or_else(|| {
            panic!(
                "{}: crosswalk projection_only must be an array",
                base_goldens_path.display()
            )
        });
    if projection_only.len() != PROJECTION_ONLY.len() {
        panic!("V2 projection-only role width diverged from its V1 authority");
    }
    for (entry, (role, projection_id)) in projection_only.iter().zip(PROJECTION_ONLY) {
        if entry.as_object().is_none_or(|entry| entry.len() != 2)
            || json_string(entry, "role", &base_goldens_path) != role
            || json_u64(entry, "python_projection_id", &base_goldens_path) != projection_id
        {
            panic!(
                "V2 projection-only role {role:?} diverged from the validated V1 crosswalk authority"
            );
        }
    }
    let action_ref_role_crosswalk_digest = canonical_json_sha256(base_crosswalk);
    require_digest_v2(
        action_ref_role_crosswalk_digest,
        parse_sha256(
            json_string(
                reference_role_mapping,
                "canonical_sha256",
                &action_contract_path,
            ),
            "V2 reference-role authority canonical_sha256",
        ),
        "V1 action-reference crosswalk authority digest",
    );

    let commitment_contract = action_contract
        .get("candidate_commitment")
        .unwrap_or_else(|| {
            panic!(
                "{}: missing candidate_commitment",
                action_contract_path.display()
            )
        });
    require_exact_object_keys(
        commitment_contract,
        &[
            "domain_utf8",
            "stream_order",
            "digest",
            "published_bytes",
            "header_fields",
            "object_row",
            "action_row",
            "reference_row",
        ],
        "action contract candidate_commitment",
        &action_contract_path,
    );
    let action_commitment_domain =
        json_string(commitment_contract, "domain_utf8", &action_contract_path);
    if action_commitment_domain != "mtg-kernel-flat-action-candidate-order-v2\0"
        || json_string(commitment_contract, "stream_order", &action_contract_path)
            != "header_then_objects_by_object_index_then_each_actions_refs_in_slice_order_then_action"
        || json_string(commitment_contract, "digest", &action_contract_path) != "sha256"
        || json_string(
            commitment_contract,
            "published_bytes",
            &action_contract_path,
        ) != "first_16"
    {
        panic!(
            "{}: candidate commitment identity drift",
            action_contract_path.display()
        );
    }
    require_exact_string_pairs(
        commitment_contract
            .get("header_fields")
            .unwrap_or_else(|| panic!("{}: missing header_fields", action_contract_path.display())),
        &[
            ("slice_version", "u32_le"),
            ("reference_role_mapping_version", "u32_le"),
            ("card_token_mapping_version", "u32_le"),
            ("candidate_commitment_version", "u32_le"),
            ("card_db_hash", "u64_le"),
            ("actor_seat", "u8_p0_0_p1_1"),
            ("action_count", "u32_le"),
            ("reference_count", "u32_le"),
            ("object_count", "u16_le"),
        ],
        "action contract header_fields",
        &action_contract_path,
    );
    let object_row = commitment_contract
        .get("object_row")
        .unwrap_or_else(|| panic!("{}: missing object_row", action_contract_path.display()));
    require_exact_object_keys(
        object_row,
        &["marker_ascii", "fields"],
        "action contract object_row",
        &action_contract_path,
    );
    if json_string(object_row, "marker_ascii", &action_contract_path) != "O" {
        panic!("{}: object marker drift", action_contract_path.display());
    }
    require_exact_string_pairs(
        object_row
            .get("fields")
            .unwrap_or_else(|| panic!("{}: missing object fields", action_contract_path.display())),
        &[
            ("object_index", "u16_le"),
            ("card_token", "u32_le"),
            ("group", "u8_discriminant"),
            ("actor_visible_ordinal", "u16_le"),
            ("owner_relative", "u8"),
            ("controller_relative", "u8"),
            ("zone", "u8"),
            ("zone_change_count", "u32_le"),
        ],
        "action contract object fields",
        &action_contract_path,
    );
    let action_row = commitment_contract
        .get("action_row")
        .unwrap_or_else(|| panic!("{}: missing action_row", action_contract_path.display()));
    require_exact_object_keys(
        action_row,
        &["marker_ascii", "fields"],
        "action contract action_row",
        &action_contract_path,
    );
    if json_string(action_row, "marker_ascii", &action_contract_path) != "A" {
        panic!("{}: action marker drift", action_contract_path.display());
    }
    require_exact_string_pairs(
        action_row
            .get("fields")
            .unwrap_or_else(|| panic!("{}: missing action fields", action_contract_path.display())),
        &[
            ("action_index", "u32_le"),
            ("kind", "u8_discriminant"),
            ("flags", "u16_le"),
            ("ability_index", "u8"),
            ("remaining", "u8"),
            ("mode_index", "u8"),
            ("mode_count", "u8"),
            ("option_index", "u16_le"),
            ("option_count", "u16_le"),
            ("selected_count", "u16_le"),
            ("min_targets", "u16_le"),
            ("max_targets", "u16_le"),
            ("number", "i32_le_twos_complement"),
            ("minimum", "i32_le_twos_complement"),
            ("maximum", "i32_le_twos_complement"),
            ("mana_choice", "u8"),
            ("color", "u8"),
            ("cast_mode", "u8"),
            ("cost_kind", "u8"),
            ("optional_cost_choice", "u8"),
            ("target_kind", "u8"),
            ("target_player", "u8"),
            ("ref_start", "u32_le"),
            ("ref_len", "u16_le"),
        ],
        "action contract action fields",
        &action_contract_path,
    );
    let reference_row = commitment_contract
        .get("reference_row")
        .unwrap_or_else(|| panic!("{}: missing reference_row", action_contract_path.display()));
    require_exact_object_keys(
        reference_row,
        &["marker_ascii", "fields"],
        "action contract reference_row",
        &action_contract_path,
    );
    if json_string(reference_row, "marker_ascii", &action_contract_path) != "R" {
        panic!("{}: reference marker drift", action_contract_path.display());
    }
    require_exact_string_pairs(
        reference_row.get("fields").unwrap_or_else(|| {
            panic!(
                "{}: missing reference fields",
                action_contract_path.display()
            )
        }),
        &[
            ("action_index", "u32_le"),
            ("role", "u8_discriminant"),
            ("order_index", "u16_le"),
            ("associated_order", "u16_le"),
            ("card_token", "u32_le"),
            ("object_index", "u16_le"),
            ("bound_object.card_token", "u32_le"),
            ("bound_object.group", "u8_discriminant"),
            ("bound_object.actor_visible_ordinal", "u16_le"),
            ("bound_object.owner_relative", "u8"),
            ("bound_object.controller_relative", "u8"),
            ("bound_object.zone", "u8"),
            ("bound_object.zone_change_count", "u32_le"),
        ],
        "action contract reference fields",
        &action_contract_path,
    );
    let action_token_contract = action_contract
        .get("card_token_contract")
        .unwrap_or_else(|| {
            panic!(
                "{}: missing card_token_contract",
                action_contract_path.display()
            )
        });
    require_exact_object_keys(
        action_token_contract,
        &[
            "minimum",
            "maximum",
            "encoding",
            "wire_encoding",
            "zero_reserved_for_padding",
        ],
        "action contract card_token_contract",
        &action_contract_path,
    );
    if json_u64(action_token_contract, "minimum", &action_contract_path) != 1
        || json_u64(action_token_contract, "maximum", &action_contract_path) != 65_536
        || json_string(action_token_contract, "encoding", &action_contract_path)
            != "card_db_id_plus_one_u32"
        || json_string(
            action_token_contract,
            "wire_encoding",
            &action_contract_path,
        ) != "u32_le"
        || action_token_contract
            .get("zero_reserved_for_padding")
            .and_then(Value::as_bool)
            != Some(true)
    {
        panic!(
            "{}: card-token contract drift",
            action_contract_path.display()
        );
    }

    let action_contract_source_digest = sha256_bytes(&action_contract_bytes);
    let action_contract_semantic_digest = canonical_json_sha256(&action_contract);
    let action_inventory = inventory.get("action_contract").unwrap_or_else(|| {
        panic!(
            "{}: missing action_contract binding",
            inventory_path.display()
        )
    });
    require_exact_object_keys(
        action_inventory,
        &["path", "schema", "source_sha256", "canonical_sha256"],
        "inventory action_contract",
        &inventory_path,
    );
    if json_string(action_inventory, "path", &inventory_path)
        != "data/flat_policy_v2/action_contract_v2.json"
        || json_string(action_inventory, "schema", &inventory_path) != ACTION_CONTRACT_SCHEMA
    {
        panic!(
            "{}: action-contract inventory identity drift",
            inventory_path.display()
        );
    }
    require_digest_v2(
        action_contract_source_digest,
        parse_sha256(
            json_string(action_inventory, "source_sha256", &inventory_path),
            "V2 action-contract source_sha256",
        ),
        "action-contract raw source digest",
    );
    require_digest_v2(
        action_contract_semantic_digest,
        parse_sha256(
            json_string(action_inventory, "canonical_sha256", &inventory_path),
            "V2 action-contract canonical_sha256",
        ),
        "action-contract canonical semantic digest",
    );

    let inventory_digest = canonical_json_sha256(&inventory);
    require_digest_v2(
        inventory_digest,
        parse_sha256(
            json_string(&goldens, "inventory_sha256", &goldens_path),
            "V2 goldens inventory_sha256",
        ),
        "canonical inventory digest",
    );
    let payload_digest = parse_sha256(
        json_string(&goldens, "payload_sha256", &goldens_path),
        "V2 goldens payload_sha256",
    );
    let mut payload_without_digest = goldens.clone();
    payload_without_digest
        .as_object_mut()
        .expect("V2 goldens root was validated as an object")
        .remove("payload_sha256");
    require_digest_v2(
        canonical_json_sha256(&payload_without_digest),
        payload_digest,
        "goldens payload digest",
    );

    let base = inventory
        .get("base_inventory")
        .unwrap_or_else(|| panic!("{}: missing base_inventory", inventory_path.display()));
    if json_string(base, "schema", &inventory_path) != BASE_INVENTORY_SCHEMA {
        panic!("{}: base inventory schema drift", inventory_path.display());
    }
    require_digest_v2(
        sha256_bytes(&base_inventory_bytes),
        parse_sha256(
            json_string(base, "source_sha256", &inventory_path),
            "V2 base inventory source_sha256",
        ),
        "base inventory source digest",
    );
    require_digest_v2(
        canonical_json_sha256(&base_inventory),
        parse_sha256(
            json_string(base, "canonical_sha256", &inventory_path),
            "V2 base inventory canonical_sha256",
        ),
        "base inventory canonical digest",
    );

    let typed_layout = inventory
        .get("typed_layout")
        .unwrap_or_else(|| panic!("{}: missing typed_layout", inventory_path.display()));
    if json_string(typed_layout, "domain", &inventory_path).as_bytes() != TYPED_LAYOUT_DOMAIN {
        panic!("{}: typed-layout domain drift", inventory_path.display());
    }
    let base_typed_layout_digest = parse_sha256(
        json_string(typed_layout, "base_sha256", &inventory_path),
        "V2 typed-layout base_sha256",
    );
    require_digest_v2(
        base_typed_layout_digest,
        parse_sha256(
            json_string(
                &base_inventory,
                "rust_typed_layout_sha256",
                &base_inventory_path,
            ),
            "V1 inventory rust_typed_layout_sha256",
        ),
        "base typed-layout inventory binding",
    );
    require_digest_v2(
        sha256_bytes(&fs::read(&base_layout_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", base_layout_path.display())
        })),
        base_typed_layout_digest,
        "base typed-layout source digest",
    );
    let overlay_typed_layout_digest = parse_sha256(
        json_string(typed_layout, "overlay_sha256", &inventory_path),
        "V2 typed-layout overlay_sha256",
    );
    require_digest_v2(
        sha256_bytes(&fs::read(&overlay_layout_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", overlay_layout_path.display())
        })),
        overlay_typed_layout_digest,
        "overlay typed-layout source digest",
    );
    let mut composite_hasher = Sha256::new();
    composite_hasher.update(TYPED_LAYOUT_DOMAIN);
    composite_hasher.update(base_typed_layout_digest);
    composite_hasher.update(overlay_typed_layout_digest);
    let composite_typed_layout_digest: [u8; 32] = composite_hasher.finalize().into();
    require_digest_v2(
        composite_typed_layout_digest,
        parse_sha256(
            json_string(typed_layout, "composite_sha256", &inventory_path),
            "V2 typed-layout composite_sha256",
        ),
        "composite typed-layout digest",
    );

    let unchanged = inventory
        .get("unchanged_contracts")
        .unwrap_or_else(|| panic!("{}: missing unchanged_contracts", inventory_path.display()));
    require_exact_object_keys(
        unchanged,
        &[
            "mapping_sha256",
            "action_ref_role_crosswalk_sha256",
            "authoritative_features_sha256",
            "feature_contract_digest",
            "encoding_contract_digest",
        ],
        "V2 unchanged_contracts",
        &inventory_path,
    );
    let mapping_digest = parse_sha256(
        json_string(unchanged, "mapping_sha256", &inventory_path),
        "V2 unchanged mapping_sha256",
    );
    require_digest_v2(
        mapping_digest,
        parse_sha256(
            json_string(&base_goldens, "mapping_sha256", &base_goldens_path),
            "V1 goldens mapping_sha256",
        ),
        "unchanged enum and projection mapping digest",
    );
    require_digest_v2(
        parse_sha256(
            json_string(
                unchanged,
                "action_ref_role_crosswalk_sha256",
                &inventory_path,
            ),
            "V2 unchanged action_ref_role_crosswalk_sha256",
        ),
        action_ref_role_crosswalk_digest,
        "unchanged action-reference role crosswalk digest",
    );
    for field in [
        "authoritative_features_sha256",
        "feature_contract_digest",
        "encoding_contract_digest",
    ] {
        let base_value = parse_sha256(
            json_string(&base_inventory, field, &base_inventory_path),
            &format!("V1 inventory {field}"),
        );
        require_digest_v2(
            parse_sha256(
                json_string(unchanged, field, &inventory_path),
                &format!("V2 unchanged {field}"),
            ),
            base_value,
            &format!("unchanged {field}"),
        );
    }
    require_digest_v2(
        sha256_bytes(
            &fs::read(&features_path).unwrap_or_else(|error| {
                panic!("failed to read {}: {error}", features_path.display())
            }),
        ),
        parse_sha256(
            json_string(unchanged, "authoritative_features_sha256", &inventory_path),
            "V2 unchanged authoritative_features_sha256",
        ),
        "authoritative Python features source digest",
    );

    let versions = inventory
        .get("versions")
        .unwrap_or_else(|| panic!("{}: missing versions", inventory_path.display()));
    for (field, expected) in [
        ("typed_layout", 2),
        ("feature_inventory", 2),
        ("enum_mapping", 1),
        ("object_group_mapping", 1),
        ("relation_role_mapping", 1),
        ("context_subrole_mapping", 1),
        ("scorer_packet", 2),
        ("scorer_action_ref", 2),
        ("scorer_visible_manifest", 2),
        ("action_decision_slice", 2),
        ("action_card_token_mapping", 2),
        ("action_candidate_commitment", 2),
    ] {
        if json_u64(versions, field, &inventory_path) != expected {
            panic!("{}: {field} version drift", inventory_path.display());
        }
    }
    if json_string(&inventory, "visible_manifest", &inventory_path) != VISIBLE_MANIFEST {
        panic!("{}: visible manifest drift", inventory_path.display());
    }
    let blocked_order = inventory.get("blocked_order_contract").unwrap_or_else(|| {
        panic!(
            "{}: missing blocked_order_contract",
            inventory_path.display()
        )
    });
    require_exact_object_keys(
        blocked_order,
        &[
            "type",
            "none",
            "some",
            "invariant",
            "v1_redundant_field_removed",
        ],
        "V2 blocked_order_contract",
        &inventory_path,
    );
    if json_string(blocked_order, "type", &inventory_path) != "Option<u32>"
        || json_string(blocked_order, "none", &inventory_path)
            != "attacker absent from attacker_to_ordered_blockers"
        || json_string(blocked_order, "some", &inventory_path)
            != "exact zero-based mapping index including present-empty"
        || json_string(blocked_order, "invariant", &inventory_path)
            != "present indices unique and contiguous"
        || json_string(blocked_order, "v1_redundant_field_removed", &inventory_path)
            != "was_blocked"
    {
        panic!("{}: blocked_order contract drift", inventory_path.display());
    }

    let topology_audit = inventory
        .get("topology_audit")
        .unwrap_or_else(|| panic!("{}: missing topology_audit", inventory_path.display()));
    if json_string(topology_audit, "path", &inventory_path)
        != "data/flat_policy_v2/ordered_topology_audit_v2.md"
    {
        panic!("{}: topology audit path drift", inventory_path.display());
    }
    require_digest_v2(
        sha256_bytes(&fs::read(&topology_audit_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", topology_audit_path.display())
        })),
        parse_sha256(
            json_string(topology_audit, "source_sha256", &inventory_path),
            "V2 topology audit source_sha256",
        ),
        "ordered topology audit source digest",
    );

    let internal_to_projection = internal_to_projection
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let flat_policy_contract = format!(
        "// @generated by mtg-kernel/build.rs from data/flat_policy_v2; do not edit.\n\
pub const FLAT_POLICY_MAPPING_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_POLICY_FEATURE_INVENTORY_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_POLICY_BASE_TYPED_LAYOUT_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_POLICY_OVERLAY_TYPED_LAYOUT_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_POLICY_TYPED_LAYOUT_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_ACTION_REF_PROJECTION_ROLE_MAPPING_VERSION_V2: u32 = {crosswalk_version};\n\
pub const FLAT_ACTION_REF_INTERNAL_ROLE_WIDTH_V2: u8 = {internal_role_width};\n\
pub const FLAT_ACTION_REF_PROJECTION_ROLE_WIDTH_V2: u8 = {projection_role_width};\n\
pub const FLAT_ACTION_REF_INTERNAL_TO_PROJECTION_V2: [u8; {internal_role_width}] = [{internal_to_projection}];\n",
        rust_byte_array(mapping_digest),
        rust_byte_array(inventory_digest),
        rust_byte_array(base_typed_layout_digest),
        rust_byte_array(overlay_typed_layout_digest),
        rust_byte_array(composite_typed_layout_digest),
    );
    let action_domain_bytes = action_commitment_domain.as_bytes();
    let action_domain = action_domain_bytes
        .iter()
        .map(|byte| format!("0x{byte:02x}"))
        .collect::<Vec<_>>()
        .join(", ");
    let flat_action_contract = format!(
        "// @generated by mtg-kernel/build.rs from data/flat_policy_v2/action_contract_v2.json; do not edit.\n\
pub const FLAT_ACTION_CONTRACT_SOURCE_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_ACTION_CONTRACT_SEMANTIC_SHA256_V2: [u8; 32] = {};\n\
pub const FLAT_ACTION_CANDIDATE_COMMITMENT_DOMAIN_V2: &[u8; {}] = &[{}];\n",
        rust_byte_array(action_contract_source_digest),
        rust_byte_array(action_contract_semantic_digest),
        action_domain_bytes.len(),
        action_domain,
    );
    (flat_policy_contract, flat_action_contract)
}

/// True for `standard-magezero-fixtures` builds, which also enable
/// `limited-fdn-fixtures` but append the Standard registry instead of FDN's.
fn standard_magezero_fixtures() -> bool {
    env::var_os("CARGO_FEATURE_STANDARD_MAGEZERO_FIXTURES").is_some()
}

/// True for `eternal-fixtures` builds, which also enable the Standard feature
/// and append `data/eternal_v1/cards_v1.json` after the Standard registry.
fn eternal_fixtures() -> bool {
    env::var_os("CARGO_FEATURE_ETERNAL_FIXTURES").is_some()
}

fn main() {
    let manifest_dir = env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR set by cargo");
    let repo_root = Path::new(&manifest_dir).join("..");
    let out_dir = env::var("OUT_DIR").expect("OUT_DIR set by cargo");
    native_store_build_capture_v1::configure_native_store_build_capture_v1(
        Path::new(&manifest_dir),
        Path::new(&out_dir),
    );
    configure_commit_tree_binding(&repo_root);
    configure_effective_build_flags();
    let json_path = Path::new(&manifest_dir)
        .join("..")
        .join("data")
        .join("cards_v1.json");
    let runtime_decks_path = Path::new(&manifest_dir)
        .join("..")
        .join("data")
        .join("runtime_decks_v1.json");
    println!("cargo:rerun-if-changed={}", json_path.display());
    println!("cargo:rerun-if-changed={}", runtime_decks_path.display());
    println!("cargo:rerun-if-changed=build.rs");

    let text = fs::read_to_string(&json_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", json_path.display()));
    let mut data: CardsFile = serde_json::from_str(&text)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", json_path.display()));

    if data.version != EXPECTED_SCHEMA_VERSION {
        panic!(
            "cards_v1.json schema version mismatch: codegen expects version {EXPECTED_SCHEMA_VERSION}, \
             file has version {}. Update build.rs's CardJson/codegen for the new schema before building.",
            data.version
        );
    }

    let fdn_path = repo_root.join("data/limited/fdn_v1/cards_v1.json");
    println!("cargo:rerun-if-changed={}", fdn_path.display());
    let standard_path = repo_root.join("data/standard/magezero_v1/cards_v1.json");
    println!("cargo:rerun-if-changed={}", standard_path.display());
    let eternal_path = repo_root.join("data/eternal_v1/cards_v1.json");
    println!("cargo:rerun-if-changed={}", eternal_path.display());
    if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some() {
        assert_eq!(
            data.cards.len(),
            192,
            "Limited and Standard extensions require the frozen Pauper ID prefix"
        );
        // The Standard feature turns on `limited-fdn-fixtures` for its rules
        // behavior but appends its own registry, so FDN batches never shift
        // Standard card ids or identity.
        let extension_path = if standard_magezero_fixtures() {
            &standard_path
        } else {
            &fdn_path
        };
        let extension_text = fs::read_to_string(extension_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", extension_path.display()));
        let extension: CardsFile = serde_json::from_str(&extension_text)
            .unwrap_or_else(|e| panic!("failed to parse {}: {e}", extension_path.display()));
        assert_eq!(
            extension.version, EXPECTED_SCHEMA_VERSION,
            "extension registry schema mismatch"
        );
        data.cards.extend(extension.cards);
        if eternal_fixtures() {
            let eternal_text = fs::read_to_string(&eternal_path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", eternal_path.display()));
            let eternal: CardsFile = serde_json::from_str(&eternal_text)
                .unwrap_or_else(|e| panic!("failed to parse {}: {e}", eternal_path.display()));
            assert_eq!(
                eternal.version, EXPECTED_SCHEMA_VERSION,
                "eternal registry schema mismatch"
            );
            data.cards.extend(eternal.cards);
            #[cfg(feature = "popular-202612-fixtures")]
            build_popular_v1::append(&repo_root, &mut data.cards);
            #[cfg(feature = "eternal-anonymous-copy-fixtures")]
            {
                // Keep both older ID spaces intact, including Popular's tokens.
                let path = repo_root.join("data/eternal_v1/anonymous_copy_v1.json");
                println!("cargo:rerun-if-changed={}", path.display());
                let forms: CardsFile = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
                assert_eq!(forms.version, EXPECTED_SCHEMA_VERSION);
                data.cards.extend(forms.cards);
            }
        }
    }

    let mut seen_names = HashSet::new();
    for c in &data.cards {
        if !seen_names.insert(c.name.clone()) {
            panic!("cards_v1.json: duplicate card name {:?}", c.name);
        }
        if c.decks.is_empty() && !c.is_token && !build_eternal_e7b_v1::is_prepare_spell(&c.name) {
            panic!("cards_v1.json: card {:?} has empty deck coverage", c.name);
        }
        // 308.1: a kindred card always has another card type, whose rules
        // its casting and resolution follow.
        if !c.types.is_empty() && c.types.iter().all(|card_type| card_type == "Kindred") {
            panic!(
                "cards_v1.json: Kindred card {:?} needs another card type",
                c.name
            );
        }
        if c.is_token
            && c.engine_capability != EngineCapabilityJson::Full
            && !(env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some()
                && !standard_magezero_fixtures()
                && c.engine_capability == EngineCapabilityJson::Partial
                && c.mana_cost.is_empty()
                && c.mana_value == 0
                && c.types == ["Creature"]
                && c.supertypes.is_empty()
                && !c.is_land
                && c.produces_mana.is_empty()
                && ((c.name == "Kykar Spirit Token"
                    && c.colors == ["W"]
                    && c.subtypes == ["Spirit"]
                    && c.power == Some(1)
                    && c.toughness == Some(1)
                    && c.mechanics == ["flying"])
                    || (c.name == "Zombie Token"
                        && c.colors == ["B"]
                        && c.subtypes == ["Zombie"]
                        && c.power == Some(2)
                        && c.toughness == Some(2)
                        && c.mechanics.is_empty())
                    || (c.name == "Ninja Token"
                        && c.colors == ["U"]
                        && c.subtypes == ["Ninja"]
                        && c.power == Some(2)
                        && c.toughness == Some(1)
                        && c.mechanics.is_empty())))
        {
            panic!(
                "cards_v1.json: token {:?} must be explicitly full so CreateToken cannot materialize unsupported behavior",
                c.name
            );
        }
    }

    let runtime_decks_text = fs::read_to_string(&runtime_decks_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", runtime_decks_path.display()));
    let runtime_decks: RuntimeDeckCatalogJson = serde_json::from_str(&runtime_decks_text)
        .unwrap_or_else(|e| panic!("failed to parse {}: {e}", runtime_decks_path.display()));
    let runtime_decks_file_sha256 = sha256_hex(sha256_bytes(runtime_decks_text.as_bytes()));

    let out = codegen(&data.cards);
    let runtime_decks_out =
        runtime_decks_codegen(&runtime_decks, &data.cards, &runtime_decks_file_sha256);
    let flat_policy_contract_out = flat_policy_contract_codegen(&repo_root);
    let (flat_policy_contract_v2_out, flat_action_contract_v2_out) =
        flat_policy_contract_v2_codegen(&repo_root);

    let dest = Path::new(&out_dir).join("card_defs.rs");
    fs::write(&dest, out).unwrap_or_else(|e| panic!("failed to write {}: {e}", dest.display()));
    let runtime_decks_dest = Path::new(&out_dir).join("runtime_decks.rs");
    fs::write(&runtime_decks_dest, runtime_decks_out)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", runtime_decks_dest.display()));
    let flat_policy_contract_dest = Path::new(&out_dir).join("flat_policy_contract_v1.rs");
    fs::write(&flat_policy_contract_dest, flat_policy_contract_out).unwrap_or_else(|error| {
        panic!(
            "failed to write {}: {error}",
            flat_policy_contract_dest.display()
        )
    });
    let flat_policy_contract_v2_dest = Path::new(&out_dir).join("flat_policy_contract_v2.rs");
    fs::write(&flat_policy_contract_v2_dest, flat_policy_contract_v2_out).unwrap_or_else(|error| {
        panic!(
            "failed to write {}: {error}",
            flat_policy_contract_v2_dest.display()
        )
    });
    let flat_action_contract_v2_dest = Path::new(&out_dir).join("flat_action_contract_v2.rs");
    fs::write(&flat_action_contract_v2_dest, flat_action_contract_v2_out).unwrap_or_else(|error| {
        panic!(
            "failed to write {}: {error}",
            flat_action_contract_v2_dest.display()
        )
    });
}

fn runtime_decks_codegen(
    catalog: &RuntimeDeckCatalogJson,
    cards: &[CardJson],
    catalog_file_sha256: &str,
) -> String {
    const EXPECTED_SCHEMA: &str = "kernel_runtime_decks/v1";
    const EXPECTED_PROTOCOL: &str = "canonical-mainboard-bo1/v1";
    const EXPECTED_SOURCE_HASH_NORMALIZATION: &str = "utf8_text_crlf_v1";
    const EXPECTED_MATERIALIZATION: &str = "xmage_xml_row_then_copy_ordinal/v1";
    const EXPECTED_CARD_ID_ASSIGNMENT: &str = "zero_based_data_cards_v1_json_cards_array_index/v1";
    const EXPECTED_DECK_HASH_ALGORITHM: &str = "fnv1a64-serde-json-u16-array/v1";
    const EXPECTED_DECKS: [(&str, u32, &str, &str, usize, u64); 9] = [
        (
            "Wildfire",
            1,
            "oracle/xmage/decks/Pauper/Deck - Jund Wildfire.dek",
            "cff35798ff724888a9e5a4520dd55e70b0c628a55908697aa116089d8fd980a5",
            22,
            0x552acb5fc9631d3b,
        ),
        (
            "Rally",
            2,
            "oracle/xmage/decks/Pauper/Deck - Mono Red Rally.dek",
            "4b5019bd08f9387aeabebdca0d90aaa10dfd75fc75ed3a87c95a2fabf4dba834",
            14,
            0x0c9f01c2544412bf,
        ),
        (
            "Affinity",
            3,
            "oracle/xmage/decks/Pauper/Deck - Grixis Affinity.dek",
            "4a41135ac6d14960e75ddce8e9980c0505c0b71a9c08a2e10578a10d2fcf8801",
            22,
            0xff4bf00deadf8821,
        ),
        (
            "Elves",
            4,
            "oracle/xmage/decks/Pauper/Deck - Elves.dek",
            "6b040933c9b3506536e7dc71c94dcaf5f16c7ade43a3d0f7f9b240be6deb0d87",
            14,
            0x6a187257d6d37346,
        ),
        (
            "Spy",
            5,
            "oracle/xmage/decks/Pauper/Deck - Spy Combo.dek",
            "f08177d5ed133b18312f59649d1155e15b5074ababeaabcdf3f31ded650308ba",
            21,
            0xcd2afdfee3573675,
        ),
        (
            "Burn",
            6,
            "oracle/xmage/decks/Pauper/Deck - Mono-Red Burn.dek",
            "4ebba6b42bb27a0ea55001cee133aada81f0dffd8661b46b012fc5026675aa32",
            12,
            0x5fdb7b92986b6fc1,
        ),
        (
            "Terror",
            7,
            "oracle/xmage/decks/Pauper/Deck - Mono-Blue Terror.dek",
            "8ba22b67b843bc49a421e1c2814c4dd24a04ab2b45131ec7876a8312115a9fda",
            14,
            0xfd6f1a4aceaa157b,
        ),
        (
            "CawGates",
            8,
            "oracle/xmage/decks/Pauper/Deck - Caw-Gates.dek",
            "72c2bbf76a7fd219349a0ad81c44dc6166b4a797a1f66fe9b5a5de79aa6cdc14",
            20,
            0x25c1916a4d20c08e,
        ),
        (
            "Faeries",
            9,
            "oracle/xmage/decks/Pauper/Deck - Mono-Blue Faeries.dek",
            "8cb962c4ccee6a5f8c0c70fc27c17d13323d13606c82b9b12b8985aa87e0f344",
            14,
            0xd7a47ab2fa78dbaa,
        ),
    ];

    if catalog.schema != EXPECTED_SCHEMA {
        panic!(
            "runtime_decks_v1.json: schema mismatch: expected {EXPECTED_SCHEMA:?}, got {:?}",
            catalog.schema
        );
    }
    if catalog.protocol != EXPECTED_PROTOCOL {
        panic!(
            "runtime_decks_v1.json: protocol mismatch: expected {EXPECTED_PROTOCOL:?}, got {:?}",
            catalog.protocol
        );
    }
    if catalog.source_hash_normalization != EXPECTED_SOURCE_HASH_NORMALIZATION {
        panic!(
            "runtime_decks_v1.json: source hash normalization mismatch: expected {EXPECTED_SOURCE_HASH_NORMALIZATION:?}, got {:?}",
            catalog.source_hash_normalization
        );
    }
    if catalog.materialization.order != EXPECTED_MATERIALIZATION
        || catalog.materialization.source_row_ordinal_base != 1
        || catalog.materialization.copy_ordinal_base != 1
    {
        panic!(
            "runtime_decks_v1.json: unsupported materialization contract {:?} with row/copy bases {}/{}",
            catalog.materialization.order,
            catalog.materialization.source_row_ordinal_base,
            catalog.materialization.copy_ordinal_base
        );
    }
    if catalog.card_ids.assignment != EXPECTED_CARD_ID_ASSIGNMENT
        || catalog.card_ids.deck_hash_algorithm != EXPECTED_DECK_HASH_ALGORITHM
    {
        panic!(
            "runtime_decks_v1.json: unsupported card-id/hash contract {:?} / {:?}",
            catalog.card_ids.assignment, catalog.card_ids.deck_hash_algorithm
        );
    }
    if catalog.decks.len() != EXPECTED_DECKS.len() {
        panic!(
            "runtime_decks_v1.json: expected exactly {} runnable decks, got {}",
            EXPECTED_DECKS.len(),
            catalog.decks.len()
        );
    }

    let mut generated_decks = Vec::with_capacity(catalog.decks.len());
    let mut seen_ids = HashSet::new();
    for (
        deck,
        &(
            expected_id,
            expected_pool_order,
            expected_path,
            expected_sha,
            expected_unique_count,
            expected_hash,
        ),
    ) in catalog.decks.iter().zip(EXPECTED_DECKS.iter())
    {
        if !seen_ids.insert(deck.id.as_str()) {
            panic!("runtime_decks_v1.json: duplicate deck id {:?}", deck.id);
        }
        if deck.id != expected_id
            || deck.canonical_pool_order != expected_pool_order
            || deck.source_path != expected_path
            || deck.source_sha256 != expected_sha
        {
            panic!(
                "runtime_decks_v1.json: deck slot for {expected_id:?} does not match its frozen id/order/source provenance"
            );
        }
        if deck.source_sha256.len() != 64
            || !deck
                .source_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            panic!(
                "runtime_decks_v1.json: deck {:?} source_sha256 is not 64 lowercase hexadecimal characters",
                deck.id
            );
        }
        if deck.mainboard_copy_count != 60
            || deck.materialized_mainboard.len() != deck.mainboard_copy_count
        {
            panic!(
                "runtime_decks_v1.json: deck {:?} must materialize exactly 60 mainboard copies, declared {}, found {}",
                deck.id,
                deck.mainboard_copy_count,
                deck.materialized_mainboard.len()
            );
        }

        let mut last_row = 0u32;
        let mut expected_copy_ordinal = 0u32;
        let mut current_row_identity: Option<(&str, u16)> = None;
        let mut unique_names = HashSet::new();
        let mut card_ids = Vec::with_capacity(deck.mainboard_copy_count);
        for (materialized_index, copy) in deck.materialized_mainboard.iter().enumerate() {
            if copy.source_row_ordinal == 0 || copy.copy_ordinal == 0 {
                panic!(
                    "runtime_decks_v1.json: deck {:?} materialized copy {materialized_index} uses a zero ordinal",
                    deck.id
                );
            }
            if copy.source_row_ordinal == last_row {
                expected_copy_ordinal += 1;
                let (row_name, row_card_id) = current_row_identity
                    .expect("a repeated materialized row has a first copy identity");
                if copy.name != row_name || copy.card_id != row_card_id {
                    panic!(
                        "runtime_decks_v1.json: deck {:?} row {} changes card identity from {:?}/{} to {:?}/{}",
                        deck.id,
                        copy.source_row_ordinal,
                        row_name,
                        row_card_id,
                        copy.name,
                        copy.card_id
                    );
                }
            } else {
                if copy.source_row_ordinal <= last_row {
                    panic!(
                        "runtime_decks_v1.json: deck {:?} materialized rows are not strictly ordered at copy {materialized_index}",
                        deck.id
                    );
                }
                last_row = copy.source_row_ordinal;
                expected_copy_ordinal = 1;
                current_row_identity = Some((copy.name.as_str(), copy.card_id));
            }
            if copy.copy_ordinal != expected_copy_ordinal {
                panic!(
                    "runtime_decks_v1.json: deck {:?} row {} copy ordinal {}, expected {}",
                    deck.id, copy.source_row_ordinal, copy.copy_ordinal, expected_copy_ordinal
                );
            }

            let card_index = usize::from(copy.card_id);
            let Some(card) = cards.get(card_index) else {
                panic!(
                    "runtime_decks_v1.json: deck {:?} materialized copy {materialized_index} references unknown card id {}",
                    deck.id, copy.card_id
                );
            };
            if card.name != copy.name {
                panic!(
                    "runtime_decks_v1.json: deck {:?} materialized copy {materialized_index} card id {} resolves to {:?}, not {:?}",
                    deck.id, copy.card_id, card.name, copy.name
                );
            }
            if card.is_token || card.engine_capability != EngineCapabilityJson::Full {
                panic!(
                    "runtime_decks_v1.json: deck {:?} materialized copy {materialized_index} ({:?}) is not a full, non-token card definition",
                    deck.id, copy.name
                );
            }
            unique_names.insert(copy.name.as_str());
            card_ids.push(copy.card_id);
        }
        if deck.unique_mainboard_cards != expected_unique_count
            || unique_names.len() != expected_unique_count
        {
            panic!(
                "runtime_decks_v1.json: deck {:?} must have exactly {} unique mainboard cards, declared {}, materialization has {}",
                deck.id,
                expected_unique_count,
                deck.unique_mainboard_cards,
                unique_names.len()
            );
        }

        let declared_hash = parse_runtime_deck_hash(&deck.id, &deck.runtime_deck_hash);
        let serialized_ids = serde_json::to_vec(&card_ids)
            .expect("runtime deck card-id sequence serializes as JSON");
        let computed_hash = fnv1a64(&serialized_ids);
        if declared_hash != expected_hash || computed_hash != expected_hash {
            panic!(
                "runtime_decks_v1.json: deck {:?} hash mismatch: declared {declared_hash:#018x}, computed {computed_hash:#018x}, expected {expected_hash:#018x}",
                deck.id
            );
        }
        generated_decks.push((deck, card_ids, declared_hash));
    }

    let mut out = String::new();
    writeln!(
        out,
        "// GENERATED by build.rs from data/runtime_decks_v1.json. Do not edit by hand."
    )
    .unwrap();
    writeln!(out).unwrap();
    for (name, value) in [
        ("RUNTIME_DECK_CATALOG_SCHEMA", catalog.schema.as_str()),
        ("RUNTIME_DECK_PROTOCOL", catalog.protocol.as_str()),
        (
            "RUNTIME_DECK_SOURCE_HASH_NORMALIZATION",
            catalog.source_hash_normalization.as_str(),
        ),
        (
            "RUNTIME_DECK_MATERIALIZATION_PROTOCOL",
            catalog.materialization.order.as_str(),
        ),
        (
            "RUNTIME_CARD_ID_ASSIGNMENT",
            catalog.card_ids.assignment.as_str(),
        ),
        (
            "RUNTIME_DECK_HASH_ALGORITHM",
            catalog.card_ids.deck_hash_algorithm.as_str(),
        ),
    ] {
        writeln!(out, "pub const {name}: &str = {value:?};").unwrap();
    }
    writeln!(
        out,
        "pub const RUNTIME_DECK_CATALOG_FILE_SHA256: &str = {catalog_file_sha256:?};"
    )
    .unwrap();
    writeln!(
        out,
        "pub const RUNTIME_DECK_SOURCE_ROW_ORDINAL_BASE: u32 = {};",
        catalog.materialization.source_row_ordinal_base
    )
    .unwrap();
    writeln!(
        out,
        "pub const RUNTIME_DECK_COPY_ORDINAL_BASE: u32 = {};",
        catalog.materialization.copy_ordinal_base
    )
    .unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "pub static RUNTIME_DECKS: &[RuntimeDeckDefinition] = &["
    )
    .unwrap();
    for (deck, card_ids, runtime_deck_hash) in generated_decks {
        writeln!(out, "    RuntimeDeckDefinition {{").unwrap();
        writeln!(
            out,
            "        canonical_pool_order: {},",
            deck.canonical_pool_order
        )
        .unwrap();
        writeln!(out, "        id: {:?},", deck.id).unwrap();
        writeln!(out, "        source_path: {:?},", deck.source_path).unwrap();
        writeln!(out, "        source_sha256: {:?},", deck.source_sha256).unwrap();
        writeln!(
            out,
            "        mainboard_count: {},",
            deck.mainboard_copy_count
        )
        .unwrap();
        writeln!(out, "        runtime_deck_hash: {runtime_deck_hash:#018x},").unwrap();
        write!(out, "        card_ids: &[").unwrap();
        for (index, card_id) in card_ids.iter().enumerate() {
            if index != 0 {
                write!(out, ", ").unwrap();
            }
            write!(out, "{card_id}u16").unwrap();
        }
        writeln!(out, "],").unwrap();
        writeln!(out, "    }},").unwrap();
    }
    writeln!(out, "];").unwrap();
    out
}

fn parse_runtime_deck_hash(deck_id: &str, value: &str) -> u64 {
    let Some(digits) = value.strip_prefix("0x") else {
        panic!("runtime_decks_v1.json: deck {deck_id:?} hash must start with 0x");
    };
    if digits.len() != 16
        || !digits
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        panic!(
            "runtime_decks_v1.json: deck {deck_id:?} hash must contain exactly 16 lowercase hexadecimal digits"
        );
    }
    u64::from_str_radix(digits, 16)
        .unwrap_or_else(|_| panic!("runtime_decks_v1.json: deck {deck_id:?} hash is invalid"))
}

/// Generated special-case recipes shared by the fully supported nine-deck
/// Pauper pool. Cards without a special recipe are still admitted only through
/// their explicit full-capability registry metadata and generated definitions.
#[derive(Clone, Copy)]
enum Special {
    None,
    /// A Standard-catalog spell whose whole program is a named runtime
    /// function in `standard_cards_v1` (see `build_standard_v1`).
    StandardProgram {
        target_spec: &'static str,
        program: &'static str,
    },
    /// Great Furnace's explicit `{T}: Add {R}` program. Basic-land mana is
    /// not a name special: it is derived from Basic + Land + one
    /// `produces_mana` color in `codegen`.
    GreatFurnace,
    /// A plain "draw N cards" spell. Lorien Revealed is the first consumer;
    /// keeping the generated recipe parameterized avoids a runtime card-name
    /// special while leaving room for later draw spells to share it.
    DrawCards(u8),
    /// A targeted creature stat change until end of turn (Giant Growth,
    /// Stab).
    PumpCreature {
        power: i32,
        toughness: i32,
    },
    /// A targeted creature stat change until end of turn followed by a draw.
    PumpCreatureThenDraw {
        power: i32,
        toughness: i32,
        draw: u8,
    },
    /// Deals `amount` damage to any target (Lightning Bolt, Fiery Temper,
    /// Fireblast, Lava Dart). Fireblast's/Lava Dart's real alt cost /
    /// flashback, and Fiery Temper's Madness, are modeled via the separate
    /// `alt_cost_for`/`flashback_for`/`madness_cost_for` tables below
    /// (independent of `Special`, since a card's targeting/damage shape and
    /// its cost shape are orthogonal).
    BurnAnyTarget(i32),
    /// "Deals 3 damage to any target. Then that player or that permanent's
    /// controller may pay {R}{R}. If the player does, they may copy this
    /// spell and may choose a new target for that copy." (Chain Lightning,
    /// Rally-only). The mandatory damage is byte-for-byte
    /// `BurnAnyTarget(3)`'s shape; the optional-copy continuation suspends
    /// resolution in the engine's dedicated payment/copy/retarget state
    /// machine -- see `effect::EffectOp::OfferAffectedPlayerSpellCopy`.
    ChainLightning,
    /// Target player draws `draw` cards. Deep Analysis is the first consumer;
    /// `PlayerRef::Target(0)` keeps self- and opponent-targeting on the same
    /// generic effect path.
    TargetPlayerDraw {
        draw: u8,
    },
    /// "Draw `draw` cards, then discard `discard` cards" (Faithless
    /// Looting: 2 and 2). The discard is a resolution effect (not a cost),
    /// so it's `EffectOp::DiscardCards`, staged via
    /// `engine::EngineState::pending_discard` same as cleanup.
    DrawThenDiscard {
        draw: i32,
        discard: i32,
    },
    /// Each opponent sacrifices a creature, restricted to greatest power
    /// when this exact cast collected evidence.
    ExtractAConfession,
    /// Grab the Prize: draw two cards, then (if the card discarded to pay
    /// the mandatory additional cost -- see `additional_cost_for` --
    /// wasn't a land) deal 2 damage to the opponent.
    GrabThePrize,
    /// "You may discard a card or sacrifice a land. If you do, draw two
    /// cards." (Highway Robbery's resolution effect; its Plot ability is
    /// modeled separately via `plot_cost_for`, since Plot is a cast-time
    /// alternative, not a resolution effect).
    HighwayRobbery,
    /// 1 damage to target player/planeswalker's controller and 1 damage to
    /// a creature that player controls; 3/3 instead with landfall this
    /// turn (Searing Blaze).
    SearingBlaze,
    /// Counter target spell, with the target pool selected independently
    /// from the shared generated counter effect.
    CounterTarget(StackSpellFilter),
    /// Counter target spell, then draw a card and discard a card (Refute).
    CounterTargetThenLoot,
    /// Return up to two target creature cards from your graveyard to your
    /// hand, then discard a card (Macabre Waltz).
    ReturnCreatureCardsThenDiscard,
    /// Counter a target spell unless its controller pays a fixed generic
    /// amount. Target eligibility remains definition data rather than a
    /// runtime card-name branch.
    CounterUnlessPaysGeneric {
        filter: StackSpellFilter,
        generic: u8,
    },
    /// Choose one: counter target artifact spell, or return target artifact
    /// permanent to its owner's hand.
    SteelSabotage,
    /// Choose one: grant target creature islandwalk; give target creature
    /// +2/-1; or have target player discard a card.
    PiracyCharm,
    /// Choose one: deal one damage to each of up to two target creatures, or
    /// exile target artifact.
    CastIntoTheFire,
    /// Exile exactly two target artifact permanents.
    DustToDust,
    /// Choose one: dynamic creature-count damage, destroy an enchantment, or
    /// exile any number of target players' graveyards.
    ThrabenCharm,
    /// Spree as three printed modes (Spirit only, counter only, both); the
    /// per-mode `+{N}` costs live in `standard_keywords_v1::spree_extra_generic`.
    PhantomInterference,
    /// Symmetric Elemental Blast recipe. `checked_color` is the color the
    /// target must have; `filter_timing` distinguishes the Elemental Blasts'
    /// targeting restriction from Pyroblast/Hydroblast's resolution-time
    /// "if it's [color]" check without introducing card-named runtime logic.
    ColorBlast {
        checked_color: BlastColor,
        filter_timing: BlastFilterTiming,
    },
    /// "Deals 1 damage to each opponent and each creature and planeswalker
    /// they control." (End the Festivities, Rally-only). No planeswalker
    /// card exists in this 132-card pool, so the planeswalker half of the
    /// text is vacuously satisfied by construction, not modeled separately
    /// -- see `EffectOp::DamageOpponentAndTheirCreatures`.
    EndTheFestivities,
    /// "Deals 2 damage to any target. Metalcraft -- 4 instead if you
    /// control three or more artifacts." (Galvanic Blast, Rally-only).
    GalvanicBlast,
    /// "Kicker {4}. Burst Lightning deals 2 damage to any target. If this
    /// spell was kicked, it deals 4 damage instead." (FDN Burst Lightning).
    BurstLightning,
    /// "Create a tapped 1/1 black Rat creature token for each creature card
    /// in your graveyard. Flashback {2}{B}{B}" (FDN Revenge of the Rats).
    RevengeOfTheRats,
    /// "Kicker {2}. Search your library for a basic land card, put it onto
    /// the battlefield, then shuffle. If this spell was kicked, instead
    /// search for two basic land cards" (FDN Grow from the Ashes).
    GrowFromTheAshes,
    /// "Create two 1/1 white Human Soldier creature tokens. Humans you
    /// control gain haste until end of turn." (Rally at the Hornburg,
    /// Rally-only -- the card the deck is named for).
    RallyAtTheHornburg,
    /// "Exile the top two cards of your library. Until the end of your next
    /// turn, you may play those cards." (Reckless Impulse, Rally-only).
    RecklessImpulse,
    /// "Choose creature or land. Reveal the top four cards of your
    /// library. Put all cards of the chosen type revealed this way into
    /// your hand and the rest into your graveyard." The choice happens
    /// during resolution, so it is the first real consumer of the generic
    /// resumable `EffectOp::Choice` interpreter.
    WindingWay,
    /// Privately look at the top `look` cards, choose any number of cards of
    /// `card_type` for hand, and put the rest on the bottom in any order.
    LookTopSelectByTypeToHandBottomRest {
        look: u8,
        card_type: &'static str,
    },
    /// Mill `mill` cards from `player`'s library, then draw `draw` cards.
    /// Mental Note mills its controller without targeting; Thought Scour
    /// mills its chosen player in target slot zero. Both use the same
    /// generated recipe so the runtime behavior is not card-name-specific.
    MillThenDraw {
        player: MillPlayer,
        mill: u8,
        draw: u8,
    },
    /// Privately look at and reorder the top `look` cards of the controller's
    /// library, optionally shuffle that library, then draw `draw` cards.
    /// Ponder is the first consumer; keeping this as a parameterized recipe
    /// prevents card-name behavior from leaking into the runtime engine.
    LookReorderMayShuffleThenDraw {
        look: u8,
        draw: u8,
    },
    /// Draw `draw` cards, then put up to `put` cards from the controller's
    /// hand on top of their library through sequential private choices.
    /// Brainstorm is the first consumer; the engine owns the generic hand and
    /// library semantics rather than branching on the printed card name.
    DrawThenPutHandOnLibraryTop {
        draw: u8,
        put: u8,
    },
    /// Privately scry `scry`, then draw `draw` cards. Preordain is the first
    /// consumer; the engine owns subset selection, both ordering directions,
    /// hidden information, and the atomic final library transition.
    ScryThenDraw {
        scry: u8,
        draw: u8,
    },
    /// Target nonland permanent; its owner chooses whether the exact bound
    /// incarnation goes second from top or on the bottom of their library.
    DeemInferior,
    UnchartedVoyage,
    /// Tap target creature and mark that exact battlefield incarnation to
    /// skip its current controller's next untap. Sleep of the Dead is the
    /// first consumer.
    TapAndSkipNextUntap,
    /// Destroy target nonlegendary creature. Cast Down is the first
    /// consumer of the append-only target filter and shared destroy leaf.
    DestroyNonlegendaryCreature,
    /// Destroy target creature. Terminate is the first consumer; its "it
    /// can't be regenerated" clause has no kernel equivalent (the engine
    /// has no regeneration substrate), so this is a plain destroy.
    DestroyCreature,
    /// Destroy target creature whose printed colors do not include black.
    /// Snuff Out is the sole consumer; its conditional alternative cost is
    /// modeled independently in `alt_cost_for`.
    DestroyNonblackCreature,
    /// Destroy target artifact. Ancient Grudge is the first consumer;
    /// flashback {G} is modeled independently in `flashback_for`.
    DestroyArtifact,
    /// Target creature can't be blocked this turn. Artful Dodge is the
    /// first consumer; flashback {U} is modeled independently in
    /// `flashback_for`.
    GrantCantBeBlockedUntilEndOfTurn,
    /// "You may discard a card. If you do, draw `draw` cards." Abandon
    /// Attachments is the first consumer; shares the same
    /// `EffectOp::MayPayCostThen` substrate as Highway Robbery, minus the
    /// sacrifice-a-land alternative (`sacrifice_lands: 0`).
    MayDiscardThenDraw {
        draw: u8,
    },
    /// Create `count` copies of `token` on the battlefield under the
    /// controller's control. Acorn Harvest is the first consumer (two
    /// Squirrel Tokens); flashback {1}{G} plus pay 3 life is modeled
    /// independently in `flashback_for`.
    CreateTokens {
        token: &'static str,
        count: u8,
    },
    /// Return target creature or land card from a graveyard to its owner's
    /// hand, then the controller gains a fixed amount of life. Pulse of
    /// Murasa is the first consumer.
    ReturnCreatureOrLandFromGraveyardAndGainLife {
        amount: u8,
    },
    /// Deal one simultaneous damage batch to every creature other than the
    /// excluded subtype. Breath Weapon excludes Dragons and deals two.
    DamageEachCreatureWithoutSubtype {
        amount: i32,
        excluded_subtype: &'static str,
    },
    /// Draw cards, then create one named token.
    DrawThenCreateToken {
        draw: u8,
        token: &'static str,
    },
    /// Gain life equal to the frozen mana value of the paid sacrifice, then
    /// draw cards.
    GainPaidCostManaValueThenDraw {
        draw: u8,
    },
    /// Return target creature card from the controller's graveyard to the
    /// battlefield. Dread Return's flashback cost is modeled independently.
    ReturnOwnGraveyardCreatureToBattlefield,
    /// Search the controller's library for a Forest card, reveal it, put it
    /// into hand, then shuffle. Land Grant's conditional hand-reveal
    /// alternative cost is modeled independently.
    SearchForestToHand,
    /// "Search your library for a card, put that card into your hand, then
    /// shuffle. You lose 3 life." (Grim Tutor). The found card is not
    /// revealed.
    GrimTutor,
    /// Put one +1/+1 counter and one lifelink keyword counter on target
    /// creature. Unexpected Fangs is the first consumer.
    AddPlusOnePlusOneAndLifelinkCounters,
    /// Aura permanent spell that enters attached to its creature target.
    BindTheMonster,
    /// Return target creature, then choose up to two controlled lands to
    /// untap during the same resolution.
    Snap,
    /// Damage cannot be prevented this turn. Flaring Pain's flashback cost
    /// is modeled independently by `flashback_for`.
    DamageCannotBePreventedThisTurn,
    /// Choose a color, then prevent all damage from sources of that color
    /// this turn. Its flashback tap cost is modeled independently.
    PrismaticStrands,
    /// Destroy target land, offer its resolution-time controller an optional
    /// basic-land search to the battlefield tapped, then draw a card.
    CleansingWildfire,
    /// Reveal target opponent's hand and choose a noncreature, nonland card
    /// from it for that player to discard.
    Duress,
    /// Target creature gains deathtouch and lifelink until end of turn, then
    /// the controller investigates.
    ToxinAnalysis,
    /// "Target creature you control gets +3/+2 until end of turn. If that
    /// creature was cast for its warp cost, it also gains trample and haste
    /// until end of turn." (Full Bore).
    FullBore,
    /// Gain three life. The card's CastSelf Storm trigger is defined in the
    /// shared trigger table.
    WeatherTheStorm,
    /// Deal damage to target creature equal to the resolution-time power,
    /// or last known battlefield power, of the creature chosen or revealed
    /// for the spell's mandatory additional cost.
    MonstrousEmergence,
    /// An X creature that enters with X counters. Bestow is modeled by the
    /// independently generated `CardDef::bestow` characteristics.
    NyxbornHydra,
    /// "Creatures your opponents control get `power`/`toughness` until end
    /// of turn." Suffocating Fumes is the first consumer (-1/-1); no
    /// target is announced (the kernel only ever simulates 1v1 games, so
    /// "opponents" is always exactly `ctx.controller.opponent()`).
    PumpOpponentsCreatures {
        power: i16,
        toughness: i16,
    },
    /// "Creatures target player controls get `power`/`toughness` until end
    /// of turn." Arms of Hadar is the first consumer (-2/-2); the player is
    /// announced as the spell's own single target.
    PumpTargetPlayersCreatures {
        power: i16,
        toughness: i16,
    },
    /// Destroy target artifact, then deal 3 damage to that artifact's
    /// controller, reading its last known controller so the damage still
    /// lands if the destroy step's own `Conditional` guard already found
    /// the target gone earlier in this same resolution. Smash to
    /// Smithereens is the sole consumer.
    SmashToSmithereens,
    /// Destroy target land. Raze is the sole consumer; its "sacrifice a
    /// land" additional cost is modeled independently in
    /// `additional_cost_for`.
    DestroyLand,
    BiteDown,
    FellingBlow,
    FleetingFlight,
    JoustThrough,
    BoostControlledCreatures {
        power: i32,
        toughness: i32,
        keyword: &'static str,
    },
    /// Creates `count` copies of `token`, then boosts every creature the
    /// controller controls at that point (the new tokens included) until
    /// end of turn. Heroic Reinforcements is the sole consumer.
    CreateTokensThenBoostControlled {
        token: &'static str,
        count: u8,
        power: i32,
        toughness: i32,
        keyword: &'static str,
    },
    /// Two printed modes: creatures you control get `power`/`toughness`
    /// until end of turn, or create `count` copies of `token`. Goblin
    /// Surprise is the sole consumer.
    BoostControlledOrCreateTokens {
        power: i32,
        toughness: i32,
        token: &'static str,
        count: u8,
    },
    /// A spell program composed only from existing generic `EffectOp`s.
    /// `recipe` is the stable semantic token hashed into the card database;
    /// `effect` and the optional second mode's effect are the emitted Rust
    /// expressions, which are not hashed. FDN removal and combat-trick
    /// batches add their cards through `fdn_program_for`, and MageZero
    /// Standard batches through `standard_program_for`, so each card is one
    /// table row rather than a new enum variant and four codegen sites.
    Program {
        target: &'static str,
        recipe: &'static str,
        effect: &'static str,
        mode2: Option<ProgramMode>,
    },
    // Unregistered source preparation. Variable kicked targets are not supported yet.
    DivineResiliencePrepared,
}

#[derive(Clone, Copy)]
struct ProgramMode {
    target: &'static str,
    recipe: &'static str,
    effect: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum MillPlayer {
    Controller,
    Target0,
}

#[derive(Clone, Copy)]
enum StackSpellFilter {
    Any,
    Instant,
    ArtifactOrEnchantment,
    Sorcery,
    Noncreature,
    Artifact,
    Creature,
    /// "Target spell with mana value 1" (Mental Misstep).
    ManaValueOneV1,
    /// "Target spell with mana value 2" (Spell Snare).
    ManaValueTwoV1,
}

impl MillPlayer {
    fn canonical_token(self) -> &'static str {
        match self {
            MillPlayer::Controller => "controller",
            MillPlayer::Target0 => "target0",
        }
    }
}

impl StackSpellFilter {
    fn canonical_token(self) -> &'static str {
        match self {
            StackSpellFilter::Any => "any",
            StackSpellFilter::Instant => "instant",
            StackSpellFilter::ArtifactOrEnchantment => "artifact_or_enchantment",
            StackSpellFilter::Sorcery => "sorcery",
            StackSpellFilter::Noncreature => "noncreature",
            StackSpellFilter::Artifact => "artifact",
            StackSpellFilter::Creature => "creature",
            StackSpellFilter::ManaValueOneV1 => "mana_value_1",
            StackSpellFilter::ManaValueTwoV1 => "mana_value_2",
        }
    }

    fn target_spec(self) -> &'static str {
        match self {
            StackSpellFilter::Any => "TargetSpec::AnySpellOnStack",
            StackSpellFilter::Instant => "TargetSpec::InstantSpellOnStack",
            StackSpellFilter::ArtifactOrEnchantment => {
                "TargetSpec::ArtifactOrEnchantmentSpellOnStack"
            }
            StackSpellFilter::Sorcery => "TargetSpec::SorcerySpellOnStack",
            StackSpellFilter::Noncreature => "TargetSpec::NoncreatureSpellOnStack",
            StackSpellFilter::Artifact => "TargetSpec::ArtifactSpellOnStack",
            StackSpellFilter::Creature => "TargetSpec::CreatureSpellOnStack",
            StackSpellFilter::ManaValueOneV1 => "TargetSpec::SpellWithManaValueV1(1)",
            StackSpellFilter::ManaValueTwoV1 => "TargetSpec::SpellWithManaValueV1(2)",
        }
    }
}

#[derive(Clone, Copy)]
enum BlastColor {
    Blue,
    Red,
}

impl BlastColor {
    fn mana_variant(self) -> &'static str {
        match self {
            BlastColor::Blue => "ManaColor::U",
            BlastColor::Red => "ManaColor::R",
        }
    }

    fn suffix(self) -> &'static str {
        match self {
            BlastColor::Blue => "blue",
            BlastColor::Red => "red",
        }
    }

    fn symbol(self) -> &'static str {
        match self {
            BlastColor::Blue => "U",
            BlastColor::Red => "R",
        }
    }

    fn filtered_spell_target_spec(self) -> &'static str {
        match self {
            BlastColor::Blue => "TargetSpec::BlueSpellOnStack",
            BlastColor::Red => "TargetSpec::RedSpellOnStack",
        }
    }

    fn filtered_permanent_target_spec(self) -> &'static str {
        match self {
            BlastColor::Blue => "TargetSpec::BluePermanent",
            BlastColor::Red => "TargetSpec::RedPermanent",
        }
    }
}

#[derive(Clone, Copy)]
enum BlastFilterTiming {
    Targeting,
    Resolution,
}

impl BlastFilterTiming {
    fn canonical_token(self) -> &'static str {
        match self {
            BlastFilterTiming::Targeting => "targeting",
            BlastFilterTiming::Resolution => "resolution",
        }
    }
}

impl Special {
    /// Stable semantic token derived from the same recipe enum that drives
    /// code generation. This deliberately avoids hashing emitted Rust text:
    /// formatting-only codegen edits must not churn the card-database hash.
    fn canonical_token(self) -> String {
        match self {
            Special::DivineResiliencePrepared => "divine_resilience:variable_target_successor_v1:base_W:kicker_2W:unkicked_one_controlled_creature:kicked_any_number_distinct_controlled_creatures:grant_indestructible_to_each_legal_incarnation_until_cleanup".to_string(),
            Special::None => "none".to_string(),
            Special::StandardProgram {
                target_spec,
                program,
            } => format!("standard_program:{target_spec}:{program}"),
            Special::GreatFurnace => "great_furnace:add_r".to_string(),
            Special::DrawCards(count) => format!("draw_cards:{count}"),
            Special::PumpCreature { power, toughness } => {
                format!("pump_creature:{power}:{toughness}")
            }
            Special::PumpCreatureThenDraw { power, toughness, draw } => {
                format!("pump_creature_then_draw:{power}:{toughness}:{draw}")
            }
            Special::BurnAnyTarget(amount) => format!("burn_any_target:{amount}"),
            Special::ChainLightning => "chain_lightning".to_string(),
            Special::TargetPlayerDraw { draw } => format!("target_player_draw:{draw}"),
            Special::DrawThenDiscard { draw, discard } => {
                format!("draw_then_discard:{draw}:{discard}")
            }
            Special::ExtractAConfession => "extract_a_confession".to_string(),
            Special::GrabThePrize => "grab_the_prize".to_string(),
            Special::HighwayRobbery => "highway_robbery".to_string(),
            Special::SearingBlaze => "searing_blaze".to_string(),
            Special::CounterTarget(filter) => {
                format!("counter_target:{}", filter.canonical_token())
            }
            Special::CounterTargetThenLoot => "counter_target_then_draw_discard:any:1:1".to_string(),
            Special::ReturnCreatureCardsThenDiscard => {
                "return_up_to_two_own_graveyard_creature_cards_to_hand_then_discard:1".to_string()
            }
            Special::CounterUnlessPaysGeneric { filter, generic } => format!(
                "counter_unless_pays_generic:{}:{generic}",
                filter.canonical_token()
            ),
            Special::SteelSabotage => "steel_sabotage:counter_or_bounce_artifact".to_string(),
            Special::PiracyCharm => "piracy_charm:islandwalk_or_pump_or_discard".to_string(),
            Special::CastIntoTheFire => {
                "cast_into_the_fire:damage_up_to_two_creatures_or_exile_artifact".to_string()
            }
            Special::DustToDust => "dust_to_dust:exile_exactly_two_artifacts".to_string(),
            Special::PhantomInterference => {
                "phantom_interference:spree_spirit_or_counter_unless_pays_2".to_string()
            }
            Special::ThrabenCharm => {
                "thraben_charm:creature_count_damage_or_destroy_enchantment_or_exile_target_graveyards".to_string()
            }
            Special::ColorBlast {
                checked_color,
                filter_timing,
            } => format!(
                "color_blast:{}:{}",
                checked_color.suffix(),
                filter_timing.canonical_token()
            ),
            Special::EndTheFestivities => "end_the_festivities".to_string(),
            Special::GalvanicBlast => "galvanic_blast".to_string(),
            Special::BurstLightning => "burst_lightning".to_string(),
            Special::RallyAtTheHornburg => "rally_at_the_hornburg".to_string(),
            Special::RecklessImpulse => "reckless_impulse".to_string(),
            Special::WindingWay => "winding_way".to_string(),
            Special::LookTopSelectByTypeToHandBottomRest { look, card_type } => {
                format!("look_top_select_by_type_to_hand_bottom_rest:{look}:{card_type}")
            }
            Special::MillThenDraw { player, mill, draw } => {
                format!("mill_then_draw:{}:{mill}:{draw}", player.canonical_token())
            }
            Special::LookReorderMayShuffleThenDraw { look, draw } => {
                format!("look_reorder_may_shuffle_then_draw:{look}:{draw}")
            }
            Special::DrawThenPutHandOnLibraryTop { draw, put } => {
                format!("draw_then_put_hand_on_library_top:{draw}:{put}")
            }
            Special::ScryThenDraw { scry, draw } => {
                format!("scry_then_draw:{scry}:{draw}")
            }
            Special::DeemInferior => "deem_inferior".to_string(),
            Special::UnchartedVoyage => "uncharted_voyage".to_string(),
            Special::TapAndSkipNextUntap => "tap_and_skip_next_untap".to_string(),
            Special::DestroyNonlegendaryCreature => "destroy_nonlegendary_creature".to_string(),
            Special::DestroyCreature => "destroy_creature".to_string(),
            Special::DestroyNonblackCreature => "destroy_nonblack_creature".to_string(),
            Special::DestroyArtifact => "destroy_artifact".to_string(),
            Special::GrantCantBeBlockedUntilEndOfTurn => {
                "grant_cant_be_blocked_until_end_of_turn".to_string()
            }
            Special::MayDiscardThenDraw { draw } => format!("may_discard_then_draw:{draw}"),
            Special::CreateTokens { token, count } => {
                format!("create_tokens:{token}:{count}")
            }
            Special::ReturnCreatureOrLandFromGraveyardAndGainLife { amount } => {
                format!("return_creature_or_land_from_graveyard_and_gain_life:{amount}")
            }
            Special::DamageEachCreatureWithoutSubtype {
                amount,
                excluded_subtype,
            } => format!("damage_each_creature_without_subtype:{amount}:{excluded_subtype}"),
            Special::DrawThenCreateToken { draw, token } => {
                format!("draw_then_create_token:{draw}:{token}")
            }
            Special::GainPaidCostManaValueThenDraw { draw } => {
                format!("gain_paid_cost_mana_value_then_draw:{draw}")
            }
            Special::ReturnOwnGraveyardCreatureToBattlefield => {
                "return_own_graveyard_creature_to_battlefield".to_string()
            }
            Special::SearchForestToHand => "search_forest_to_hand".to_string(),
            Special::GrimTutor => "grim_tutor".to_string(),
            Special::RevengeOfTheRats => "revenge_of_the_rats".to_string(),
            Special::GrowFromTheAshes => "grow_from_the_ashes".to_string(),
            Special::AddPlusOnePlusOneAndLifelinkCounters => {
                "add_plus_one_plus_one_and_lifelink_counters".to_string()
            }
            Special::BindTheMonster => "bind_the_monster:aura_creature".to_string(),
            Special::Snap => "snap:bounce_then_untap_up_to_two_lands".to_string(),
            Special::DamageCannotBePreventedThisTurn => {
                "damage_cannot_be_prevented_this_turn".to_string()
            }
            Special::PrismaticStrands => {
                "prismatic_strands:choose_color_prevent_source_damage_this_turn".to_string()
            }
            Special::CleansingWildfire => {
                "cleansing_wildfire:destroy_land_optional_basic_tapped_draw".to_string()
            }
            Special::Duress => "duress:reveal_opponent_hand_choose_noncreature_nonland_discard"
                .to_string(),
            Special::ToxinAnalysis => {
                "toxin_analysis:deathtouch_lifelink_eot_investigate".to_string()
            }
            Special::FullBore => "full_bore:pump_3_2:if_warped_trample_haste".to_string(),
            Special::WeatherTheStorm => "weather_the_storm:gain_three:storm".to_string(),
            Special::MonstrousEmergence => {
                "monstrous_emergence:chosen_creature_power_damage".to_string()
            }
            Special::NyxbornHydra => "nyxborn_hydra:x_counters_bestow".to_string(),
            Special::PumpOpponentsCreatures { power, toughness } => {
                format!("pump_opponents_creatures:{power}:{toughness}")
            }
            Special::PumpTargetPlayersCreatures { power, toughness } => {
                format!("pump_target_players_creatures:{power}:{toughness}")
            }
            Special::SmashToSmithereens => "smash_to_smithereens".to_string(),
            Special::DestroyLand => "destroy_land".to_string(),
            Special::BiteDown => "bite_down:controlled_creature_power_to_opponent_creature_or_planeswalker".to_string(),
            Special::FellingBlow => "felling_blow:counter_then_controlled_creature_power_to_opponent_creature".to_string(),
            Special::FleetingFlight => "fleeting_flight:counter_flying_and_incarnation_bound_combat_prevention".to_string(),
            Special::JoustThrough => "joust_through:attacking_or_blocking_creature_damage_and_life".to_string(),
            Special::BoostControlledCreatures { power, toughness, keyword } => {
                format!("boost_controlled_creatures:{power}:{toughness}:{keyword}:exact_incarnations")
            }
            Special::CreateTokensThenBoostControlled { token, count, power, toughness, keyword } => {
                format!("create_tokens_then_boost_controlled:{token}:{count}:{power}:{toughness}:{keyword}:exact_incarnations")
            }
            Special::BoostControlledOrCreateTokens { power, toughness, token, count } => {
                format!("boost_controlled_or_create_tokens:{power}:{toughness}:exact_incarnations|{token}:{count}")
            }
            Special::Program { recipe, mode2, .. } => match mode2 {
                Some(mode) => format!("program:{recipe}:mode2:{}", mode.recipe),
                None => format!("program:{recipe}"),
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AbilityCostRecipe {
    Mana {
        colored: Option<&'static str>,
        generic: u8,
    },
    VariableMana {
        generic: u8,
        x_count: u8,
    },
    Tap,
    DiscardCards(u8),
    DiscardSelf,
    SacrificeSelf,
    ReturnControlledLandWithSubtype(&'static str),
    /// A controlled permanent with this subtype returned to its owner's hand
    /// (Wirewood Symbiote's "Return an Elf you control").
    ReturnControlledPermanentWithSubtype(&'static str),
    ExileSelf,
    TapOtherUntappedControlledPermanentWithSubtype(&'static str),
    SacrificeControlled {
        count: u8,
        filter: PermanentFilterRecipe,
    },
    TapControlled {
        count: u8,
        filter: PermanentFilterRecipe,
    },
    ReturnControlledUnblockedAttacker,
    /// An arbitrary printed mana cost parsed by the same canonical cost
    /// grammar as spell costs. Twisted Landscape's Cycling is the first
    /// multicolor consumer.
    ManaCost(&'static str),
    RemovePlusOneCountersFromControlledCreatures(u8),
    SacrificeOtherControlledCreatures(u8),
    /// A planeswalker loyalty cost (`CostComponent::Loyalty`).
    Loyalty(i32),
    LoyaltyX,
    Crew(u8),
    /// "Pay N life" (`CostComponent::PayLife`).
    PayLife(u8),
    /// Craft with artifact's material
    /// (`CostComponent::ExileCraftArtifactMaterial`).
    ExileCraftArtifactMaterial,
    /// "Remove a net counter from this"
    /// (`CostComponent::RemoveNetCounterFromSelf`).
    RemoveNetCounterFromSelf,
    RemoveChargeCounterFromSelf,
    RemoveSourceIncubationCounters(u16),
    /// "Pay {E}..." (`CostComponent::PayEnergyV1`).
    PayEnergy(u8),
    /// "Exile N cards from your graveyard"
    /// (`CostComponent::ExileOtherCardsFromOwnGraveyard`).
    ExileGraveyardCards(u8),
    /// "Remove a +1/+1 counter from this creature"
    /// (`CostComponent::RemovePlusOneCounterFromSelfV1`).
    RemovePlusOneCounterFromSelf,
    /// "Exile the top card of your library"
    /// (`CostComponent::ExileTopCardOfLibraryV1`).
    ExileTopCardOfLibrary,
    /// "Put N cards from your graveyard on the bottom of your library"
    /// (`CostComponent::PutOtherCardsFromOwnGraveyardOnLibraryBottomV1`).
    PutGraveyardCardsOnLibraryBottom(u8),
    /// Station's "Tap another untapped creature you control"
    /// (`CostComponent::TapOtherUntappedControlledCreatureV1`).
    TapOtherUntappedControlledCreature,
    /// Recurring Nightmare's "Return this enchantment to its owner's hand"
    /// (`CostComponent::ReturnSelfToOwnersHandV1`).
    ReturnSelfToOwnersHand,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AbilityEffectRecipe {
    Program {
        name: &'static str,
        effect: &'static str,
    },
    CounterThenPlayHideaway,
    DrawCards(u8),
    PumpSourceUntilEndOfTurn {
        power: i32,
        toughness: i32,
    },
    GrantTargetKeywordUntilEndOfTurn(&'static str),
    GainLife(u8),
    CreateToken(&'static str),
    CreateTokens {
        token: &'static str,
        count: u8,
    },
    DamageTarget(u8),
    MoveAllTargetsToHand,
    ExploreTarget,
    DealDamageAnyTarget(i32),
    DamageAllCreatures {
        amount: i32,
        filter: CreatureEffectFilterRecipe,
    },
    ExileTargetPlayersGraveyard,
    ExileOneFromTargetPlayersGraveyard,
    ExileAllGraveyardsThenDraw(u8),
    /// The interpreter currently supports exactly this typecycling search
    /// contract. Keeping all semantic knobs in the recipe makes codegen fail
    /// closed if a future caller asks for a different cardinality/reveal/
    /// shuffle shape without first extending `EffectOp`.
    SearchLibraryToHand {
        filter: LibrarySearchFilterRecipe,
        min_targets: u8,
        max_targets: u8,
        reveal_selected: bool,
        shuffle: bool,
    },
    UntapTarget,
    GainLifeBattlefieldSubtypeCount(&'static str),
    PumpTargetBattlefieldSubtypeCount(&'static str),
    PumpTargetByControlledSubtypeCount(&'static str),
    AttachSourceToTarget,
    AddStunCounterToOptionalTarget,
    DestroyTarget,
    DrawThenDiscard {
        draw: u8,
        discard: u8,
    },
    PutSourceOntoBattlefieldTappedAndAttacking,
    MoveAllTargetsToExile,
    AddMinusOneMinusOneCounter,
    AddPlusOnePlusOneCounters(u8),
    SearchLibraryToBattlefieldTapped {
        filter: LibrarySearchFilterRecipe,
    },
    /// Search for up to `max` matching cards and put them onto the
    /// battlefield (Burnished Hart: two basic lands, tapped).
    SearchLibraryUpToToBattlefield {
        filter: LibrarySearchFilterRecipe,
        max: u8,
        tapped: bool,
    },
    /// Each player who controls a permanent with this exact printed name
    /// draws a card (Bonder's Ornament). The printed name is fixed at
    /// codegen time; the generated function resolves it to this card's own
    /// numeric definition id at runtime via a generated `card_id_by_name`
    /// call.
    EachPlayerControllingNamedPermanentDrawsCard(&'static str),
    /// Transform this permanent (the Incubator token's `{2}`).
    TransformSource,
    /// Unearth: return the source from its graveyard; it gains haste.
    Unearth,
    ReturnSourceFromGraveyard {
        tapped: bool,
    },
    /// The controller surveils this many cards (Rune-Sealed Wall).
    Surveil(u8),
    /// One +1/+1 counter on the ability's own source while it remains the
    /// same battlefield incarnation (Hired Claw).
    PutPlusOneCounterOnSource,
    /// The same counter, then the controller scries this many (Warden of
    /// the Inner Sky).
    PutPlusOneCounterOnSourceThenScry(u8),
    /// Look at the top `count` cards, may put one creature card with mana
    /// value at most `max_mana_value` from among them into hand, the rest on
    /// the bottom (Recruitment Officer).
    LookTopMayTakeCreatureToHandBottomRest {
        count: u8,
        max_mana_value: u16,
    },
    /// The source becomes its `CardDef::animation` creature (Mishra's
    /// Foundry and the Restless lands).
    AnimateSource,
    CreatureUpgrade(&'static str),
    DrawThenLoseLife {
        draw: u8,
        life: u8,
    },
    ImpulseDraw {
        count: u8,
        duration: &'static str,
    },
    /// Target(0) gets a fixed +power/+toughness until end of turn.
    PumpTargetUntilEndOfTurn {
        power: i8,
        toughness: i8,
    },
    /// Target(0) gets a fixed +power/+toughness and gains a keyword until
    /// end of turn (Rockface Village).
    PumpTargetAndGrantKeyword {
        power: i8,
        toughness: i8,
        keyword: &'static str,
    },
    /// A hand-written runtime program, named by its `crate::` path. Used for
    /// card-specific abilities whose shape no structured recipe covers; the
    /// path is part of the card-database token.
    StandardProgram(&'static str),
    PreventTargetBlockingUntilEndOfTurn,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PermanentFilterRecipe {
    Token,
    Artifact,
    ArtifactOrCreature,
    AnotherArtifact,
    Creature,
    AnotherElf,
    /// A controlled land (Edge of Autumn's "Cycling--Sacrifice a land").
    Land,
    /// A controlled Desert (Lazotep Quarry's "Sacrifice a Desert").
    Desert,
    /// A controlled nonland permanent (Bolas's Citadel).
    Nonland,
    /// A controlled Food other than the source (Cauldron Familiar's
    /// "Sacrifice a Food", activated from its graveyard).
    AnotherFood,
    /// Another controlled artifact or creature (Broadside Bombardiers'
    /// boast).
    AnotherArtifactOrCreature,
    /// A controlled Forest or Plains (Knight of the Reliquary).
    ForestOrPlains,
    /// A controlled Goblin, the cost's source included (Siege-Gang
    /// Commander's "Sacrifice a Goblin").
    Goblin,
    /// A controlled Beast, the cost's source included (Ravenous Baloth's
    /// "Sacrifice a Beast").
    Beast,
    /// A controlled Servo (Retrofitter Foundry's "Sacrifice a Servo").
    Servo,
    /// A controlled Thopter (Retrofitter Foundry's "Sacrifice a Thopter").
    Thopter,
    /// A controlled nontoken artifact (Thopter Foundry).
    NontokenArtifact,
    #[cfg(feature = "popular-202612-fixtures")]
    Any,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CreatureEffectFilterRecipe {
    WithoutKeyword(&'static str),
    /// Creatures controlled by the effect's controller's one opponent
    /// (Forktail Sweep's "each creature you don't control").
    OpponentControlled,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibrarySearchFilterRecipe {
    LandWithSubtype(&'static str),
    BasicLand,
    BasicLandWithAnySubtype([&'static str; 3]),
    /// Any land card, basic or not. Expedition Map's fetch is unrestricted
    /// by subtype.
    AnyLand,
}

#[derive(Clone, Copy)]
struct ActivatedAbilityRecipe {
    cost: &'static [AbilityCostRecipe],
    effect: AbilityEffectRecipe,
    activation_zone: &'static str,
    sorcery_speed_only: bool,
    target_spec: &'static str,
    activation_target_filter: &'static str,
    max_activations_per_turn: Option<u8>,
}

/// The generated spell-effect function for a `Special::StandardProgram` card.
fn standard_program_function(name: &str) -> String {
    let slug = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() {
                ch.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>();
    let slug = slug
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    format!("spell_effect_standard_{slug}")
}

fn special_for(name: &str) -> Special {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w07_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w04_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w03_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w09_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w10_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w01_v1::special_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(program) =
        build_popular_w02_v1::special_for(name).or_else(|| build_popular_w06_v1::special_for(name))
    {
        return program;
    }
    match name {
        "Divine Resilience" => Special::DivineResiliencePrepared,
        // Great Furnace is intentionally explicit: unlike a basic land, its
        // mana ability is rules text, not intrinsic to a basic land type.
        "Great Furnace" => Special::GreatFurnace,
        "Lorien Revealed" | "Arcane Epiphany" => Special::DrawCards(3),
        "Fleeting Distraction" => Special::PumpCreatureThenDraw {
            power: -1,
            toughness: 0,
            draw: 1,
        },
        "Thoughtcast" => Special::DrawCards(2),
        "Think Twice" => Special::DrawCards(1),
        "Thrill of Possibility" => Special::DrawCards(2),
        "Giant Growth" => Special::PumpCreature {
            power: 3,
            toughness: 3,
        },
        "Stab" => Special::PumpCreature {
            power: -2,
            toughness: -2,
        },
        "Of One Mind" => Special::DrawCards(2),
        "Eviscerator's Insight" => Special::DrawCards(2),
        "Fanatical Offering" => Special::DrawThenCreateToken {
            draw: 2,
            token: "Map Token",
        },
        "Reckoner's Bargain" => Special::GainPaidCostManaValueThenDraw { draw: 2 },
        "Lightning Bolt" => Special::BurnAnyTarget(3),
        "Fiery Temper" => Special::BurnAnyTarget(3),
        "Fireblast" => Special::BurnAnyTarget(4),
        "Lava Dart" => Special::BurnAnyTarget(1),
        "Gut Shot" => Special::BurnAnyTarget(1),
        "Chain Lightning" => Special::ChainLightning,
        "Deep Analysis" => Special::TargetPlayerDraw { draw: 2 },
        "Faithless Looting" => Special::DrawThenDiscard {
            draw: 2,
            discard: 2,
        },
        "Extract a Confession" => Special::ExtractAConfession,
        "Grab the Prize" => Special::GrabThePrize,
        "Highway Robbery" => Special::HighwayRobbery,
        "Searing Blaze" => Special::SearingBlaze,
        "Counterspell" => Special::CounterTarget(StackSpellFilter::Any),
        "Dispel" => Special::CounterTarget(StackSpellFilter::Instant),
        "Annul" => Special::CounterTarget(StackSpellFilter::ArtifactOrEnchantment),
        "Envelop" => Special::CounterTarget(StackSpellFilter::Sorcery),
        "Essence Scatter" => Special::CounterTarget(StackSpellFilter::Creature),
        "Refute" => Special::CounterTargetThenLoot,
        "Macabre Waltz" => Special::ReturnCreatureCardsThenDiscard,
        "Force Spike" => Special::CounterUnlessPaysGeneric {
            filter: StackSpellFilter::Any,
            generic: 1,
        },
        "Spell Pierce" => Special::CounterUnlessPaysGeneric {
            filter: StackSpellFilter::Noncreature,
            generic: 2,
        },
        "Make Disappear" => Special::CounterUnlessPaysGeneric {
            filter: StackSpellFilter::Any,
            generic: 2,
        },
        "Steel Sabotage" => Special::SteelSabotage,
        "Piracy Charm" => Special::PiracyCharm,
        "Cast into the Fire" => Special::CastIntoTheFire,
        "Dust to Dust" => Special::DustToDust,
        "Thraben Charm" => Special::ThrabenCharm,
        "Phantom Interference" => Special::PhantomInterference,
        "Blue Elemental Blast" => Special::ColorBlast {
            checked_color: BlastColor::Red,
            filter_timing: BlastFilterTiming::Targeting,
        },
        "Hydroblast" => Special::ColorBlast {
            checked_color: BlastColor::Red,
            filter_timing: BlastFilterTiming::Resolution,
        },
        "Pyroblast" => Special::ColorBlast {
            checked_color: BlastColor::Blue,
            filter_timing: BlastFilterTiming::Resolution,
        },
        "Red Elemental Blast" => Special::ColorBlast {
            checked_color: BlastColor::Blue,
            filter_timing: BlastFilterTiming::Targeting,
        },
        "End the Festivities" => Special::EndTheFestivities,
        "Galvanic Blast" => Special::GalvanicBlast,
        "Burst Lightning" => Special::BurstLightning,
        "Rally at the Hornburg" => Special::RallyAtTheHornburg,
        "Reckless Impulse" => Special::RecklessImpulse,
        "Winding Way" => Special::WindingWay,
        "Lead the Stampede" => Special::LookTopSelectByTypeToHandBottomRest {
            look: 5,
            card_type: "Creature",
        },
        "Mental Note" => Special::MillThenDraw {
            player: MillPlayer::Controller,
            mill: 2,
            draw: 1,
        },
        "Thought Scour" => Special::MillThenDraw {
            player: MillPlayer::Target0,
            mill: 2,
            draw: 1,
        },
        "Ponder" => Special::LookReorderMayShuffleThenDraw { look: 3, draw: 1 },
        "Brainstorm" => Special::DrawThenPutHandOnLibraryTop { draw: 3, put: 2 },
        "Preordain" => Special::ScryThenDraw { scry: 2, draw: 1 },
        "Deem Inferior" => Special::DeemInferior,
        "Uncharted Voyage" => Special::UnchartedVoyage,
        "Sleep of the Dead" => Special::TapAndSkipNextUntap,
        "Cast Down" => Special::DestroyNonlegendaryCreature,
        "Luminous Rebuke" => Special::DestroyCreature,
        "Terminate" => Special::DestroyCreature,
        "Snuff Out" => Special::DestroyNonblackCreature,
        "Ancient Grudge" => Special::DestroyArtifact,
        "Artful Dodge" => Special::GrantCantBeBlockedUntilEndOfTurn,
        "Abandon Attachments" => Special::MayDiscardThenDraw { draw: 2 },
        "Acorn Harvest" => Special::CreateTokens {
            token: "Squirrel Token",
            count: 2,
        },
        "Suffocating Fumes" => Special::PumpOpponentsCreatures {
            power: -1,
            toughness: -1,
        },
        "Arms of Hadar" => Special::PumpTargetPlayersCreatures {
            power: -2,
            toughness: -2,
        },
        "Smash to Smithereens" => Special::SmashToSmithereens,
        "Raze" => Special::DestroyLand,
        "Pulse of Murasa" => Special::ReturnCreatureOrLandFromGraveyardAndGainLife { amount: 6 },
        "Breath Weapon" => Special::DamageEachCreatureWithoutSubtype {
            amount: 2,
            excluded_subtype: "Dragon",
        },
        "Dread Return" | "Zombify" => Special::ReturnOwnGraveyardCreatureToBattlefield,
        "Land Grant" => Special::SearchForestToHand,
        "Grim Tutor" => Special::GrimTutor,
        "Revenge of the Rats" => Special::RevengeOfTheRats,
        "Grow from the Ashes" => Special::GrowFromTheAshes,
        "Unexpected Fangs" => Special::AddPlusOnePlusOneAndLifelinkCounters,
        "Bind the Monster" | "Witness Protection" | "Twinblade Blessing" | "Blanchwood Armor" => {
            Special::BindTheMonster
        }
        "Zoetic Glyph" => Special::Program { target:"ArtifactPermanent",recipe:"PutSourceOntoBattlefieldAttachedToTarget(Target0)",effect:"EffectOp::PutSourceOntoBattlefieldAttachedToTarget { target: ObjectRef::Target(0) }",mode2:None },
        "Imprisoned in the Moon" => Special::Program { target:"StandardV1(crate::standard_cards_v1::StandardTargetV1::CreatureLandOrPlaneswalkerV1)",recipe:"PutSourceOntoBattlefieldAttachedToTarget(Target0)",effect:"EffectOp::PutSourceOntoBattlefieldAttachedToTarget { target: ObjectRef::Target(0) }",mode2:None },
        "Snap" => Special::Snap,
        "Flaring Pain" => Special::DamageCannotBePreventedThisTurn,
        "Prismatic Strands" => Special::PrismaticStrands,
        "Cleansing Wildfire" => Special::CleansingWildfire,
        "Duress" => Special::Duress,
        "Toxin Analysis" => Special::ToxinAnalysis,
        "Full Bore" => Special::FullBore,
        "Weather the Storm" => Special::WeatherTheStorm,
        "Monstrous Emergence" => Special::MonstrousEmergence,
        "Bite Down" => Special::BiteDown,
        "Felling Blow" => Special::FellingBlow,
        "Fleeting Flight" => Special::FleetingFlight,
        "Joust Through" => Special::JoustThrough,
        "Wildwood Scourge" => Special::StandardProgram {
            program: "crate::wildwood_scourge_v1::spell_program_v1",
            target_spec: "TargetSpec::None",
        },
        "Nyxborn Hydra" => Special::NyxbornHydra,
        "Heroic Reinforcements" => Special::CreateTokensThenBoostControlled {
            token: "Soldier Token",
            count: 2,
            power: 1,
            toughness: 1,
            keyword: "HASTE",
        },
        "Goblin Surprise" => Special::BoostControlledOrCreateTokens {
            power: 2,
            toughness: 0,
            token: "Goblin Token",
            count: 2,
        },
        "Overrun" => Special::BoostControlledCreatures {
            power: 3,
            toughness: 3,
            keyword: "TRAMPLE",
        },
        _ => fdn_program_for(name)
            .or_else(|| standard_program_for(name))
            .or_else(|| build_standard_v1::special_for(name))
            .or_else(|| build_eternal_p2c_v1::special_for(name))
            .unwrap_or(Special::None),
    }
}

/// FDN removal, damage and combat-trick spells that compose existing
/// generic effect operations. Characteristics and rules text were read from
/// the XMage card files named in each `cards_v1.json` entry.
fn fdn_program_for(name: &str) -> Option<Special> {
    let program = |target, recipe, effect| Special::Program {
        target,
        recipe,
        effect,
        mode2: None,
    };
    Some(match name {
        "Lathril, Blade of the Elves" => program("None", "MoveObject(ThisSource,Battlefield);positive_final_combat_damage_to_player:captured_original_source_controller:that_many_elf_warrior_tokens;tap_source_and_ten_other_untapped_controlled_elves:opponent_loses10_controller_gains10", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Blasphemous Edict" => program("None", "BlasphemousEdictV1(active_nonactive_choose_thirteen_or_all_controlled_effective_creatures;physical_owners_order_actual_graveyard_destinations;one_simultaneous_sacrifice_batch)", "EffectOp::BlasphemousEdictV1"),
        // Genuine FDN129 native Partial482.
        "Fiend Artisan" => program("None", "MoveObject(ThisSource,Battlefield);whileBattlefield:printedAbilitiesActive:layer7c:plusControllerGraveyardCreatureCards;activation:sorcery:chooseManaX:u8:Mana(X,B/G),Tap,SacrificeOtherControlledCreature:originalSourceAndPaidX:maySearchCreatureMVAtMostXToBattlefieldUntappedThenShuffle", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Leyline Axe" => program("None", "openingHand:optional_actual_kept_source_to_battlefield_before_turn_one;MoveObject(ThisSource,Battlefield);equipped:+1/+1,doubleStrike,trample;equip:3", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        // Genuine FDN194 native Partial481.
        "Etali, Primal Storm" => program("None", "MoveObject(ThisSource,Battlefield);attacks:original_source_controller:each_player_simultaneous_top_library_to_public_exile:optional_nonland_free_casts_any_order_during_resolution:original_exile_incarnations:normal_targets_and_additional_costs:XZero:lands_stay_exiled", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Tinybones, Bauble Burglar" => program("None", "MoveObject(ThisSource,Battlefield);opponentActualDiscard:originalObserverControllerAndDiscardedIncarnation:exileFromGraveyardWithStash;ownTurn:playUnownedStashedExile:ordinaryTimingAllCostsAndLandQuota:anyCurrentTinybonesIndependentOfStashIssuer;anyTypeManaMatchesOriginalPipsWithoutChangingConvoke;activation3B_T_sorcery:opponentDiscardsOne", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Kaito, Cunning Infiltrator" => program("None", "MoveObject(ThisSource,Battlefield);loyaltyStart3;controlledCreatureFinalCombatDamageToPlayer:capturedOriginalKaitoControllerAndGeneration:addOneLoyalty;+1optionalControlledCreatureExactIncarnationCannotBeBlockedThisTurnThenDrawThenBoundDiscard;-2exactBlue2x1Ninja;-9persistentSourceIndependentAnyPlayerActualCastNinjaEmblem:noSpellCopies", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Chandra, Flameshaper" => program("None", "MoveObject(ThisSource,Battlefield);loyaltyStart6;+2addRedThreeThenSimultaneousTopThreeExileChooseOneOrdinaryPlayThisTurn;+1TargetControlledCreatureCopyWithCopiableHasteAndAtBeginningOfEndStepSacrifice;-4OriginalPrepaymentPositiveDivideEightZeroToEightCreatureOrPlaneswalkerTargets:OneReplacementOwnedSimultaneousDamageBatch", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Liliana, Dreadhorde General" => program("None", "MoveObject(ThisSource,Battlefield);loyaltyStart6;controlledCreatureDies:prebatchSourceControllerIncludingTokenAndCreatureSelf:drawOne;+1exactBlack2x2Zombie;-4APNAPChooseTwoCreaturesThenOneSacrificeBatch;-9OpponentChoosesOneEachEffectivePermanentTypeMayReuseOnePermanentThenSacrificeRest:nontargeting:originalController:ownerOrdersGraveyard", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Muldrotha, the Gravetide" => program("None", "MoveObject(ThisSource,Battlefield);static:ownTurn:ownGraveyard:ordinaryTimingAndCosts:explicitOriginalSourceIncarnationAndFinalPermanentSpellType:oneEachPerTurn:multipleSourcesIndependent:landUsesOnlyLand:normalLandAllowance:BestowEnchantmentOnly:noNonpermanentAdventureOrOmen", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        // Eternal builds keep their own Omniscience (`eternal_cards_v1::e3`).
        "Omniscience" if !eternal_fixtures() => program("None", "MoveObject(ThisSource,Battlefield);static:originalControllerMayCastNonlandFromOwnHandWithoutManaCost:optionalDistinctPaidRoute:exactActiveSourceAndHandIncarnation:XZero:ordinaryTimingTargetsAndAllAdditionalCosts:noGraveyardOrExilePermission", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Thousand-Year Storm" => program("None", "MoveObject(ThisSource,Battlefield);ownInstantSorceryCast:copyFrozenSpellForEachEarlierOwnInstantSorceryCastThisTurn;eachCopyMayRetargetEachSlot", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Genesis Wave" => program("None", "GenesisWaveV1:paidX_u16:revealTopX:mayChooseAnyNumberPermanentMVAtMostX:preentryAuraHosts:oneSimultaneousEntryBatch:asEntersReplay:ownerOrdersActualRemainingGraveyardEntrants:ordinaryReplacementAndTriggerCheckpoint", "EffectOp::GenesisWaveV1"),
        "Time Stop" => program("None", "EndTurn:exileAllStackObjectsIncludingResolver;removeCombat;skipToCleanup;discardThenExpire;nativeSBATriggerPriorityAndRepeatedCleanup", "EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::EndTurnV1)"),
        "Sphinx of Forgotten Lore" => program("None", "MoveObject(ThisSource,Battlefield);attacks:targetOwnGraveyardInstantOrSorcery:flashbackAtCardManaCost:exactIncarnation:untilActualCleanup:printedAndGrantedRoutesDistinct", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Quilled Greatwurm" => program("None", "MoveObject(ThisSource,Battlefield);controlledCreature:ownTurn:finalCombatWaveSumByOriginalSource:plusOneCountersOnSameIncarnation;graveyardCast:distinctPermission:4GG:additionalSixCounterUnits:allNativeCounterKinds:atomicPayment", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Kykar, Zephyr Awakener" => program("None", "MoveObject(ThisSource,Battlefield);castNoncreature:modeBeforeTargets:exileAnotherControlledCreature:exactExileIncarnation:nextAnyEndStep:ownerControl:oneShot|createWhiteFlyingSpirit1/1:replacementBatch", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Loot, Exuberant Explorer" => program("None", "MoveObject(ThisSource,Battlefield);effectiveActivePrintedSource:oneAdditionalLandOwnTurn:currentController:stackingAllowanceNoCountRefund;activated4GGT:privateTop6:optionalRevealCreatureMvAtMostResolutionControlledLandsToBattlefield:randomBottomRest", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Curator of Destinies" => program("None", "MoveObject(ThisSource,Battlefield);etb:event_time_original_source_controller:lookTop5Private:controllerSeparatesFaceDownAndFaceUp:revealOnlyFaceUp:opponentChoosesHandPile:ownerOrdersOtherGraveyardPile:originalTopIncarnations:checkedNativeMoves;cannotBeCountered;flying", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Electroduplicate" => program("ControlledCreature", "copyTargetControlledCreature:currentCopiableFace:permanentCopiableHaste:appendOneRecurringAnyEndStepSelfSacrificeAbility:checkedMultiplicity:beforeEntryObservers:replacementBatch;flashback:2RR", "EffectOp::ElectroduplicateCopyV1"),
        "Consuming Aberration" => program("None", "MoveObject(ThisSource,Battlefield);cda_all_zones:power_and_toughness_equal_all_opponents_graveyard_physical_cards;controller_cast_spell:each_opponent_reveal_through_first_land_then_owner_ordered_graveyard", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Sphinx's Tutelage" => program("None", "MoveObject(ThisSource,Battlefield);own_successful_draw:captured_original_source_controller:target_opponent:mill2_repeat_iff_two_nonland_cards_share_color;5U:draw1_then_discard1", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Drakuseth, Maw of Flames" => program("None", "MoveObject(ThisSource,Battlefield);attacks:mandatory_first_any_target_four:zero_to_two_other_distinct_any_targets_three_each:original_positional_contracts:one_damage_batch", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        // Unregistered source recipe. No catalog slot is allocated here.
        "Embercleave" => program("None", "MoveObject(ThisSource,Battlefield);etb:attachExactSourceToTargetControlledCreature;equipped:+1/+1,doubleStrike,trample;equip:3;flash;genericReduction:currentControlledAttackingCreatures", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Temporal Manipulation" => program(
            "None",
            "TakeExtraTurnAfterThisOneV1(Controller,lastCreatedFirst,nextRegularTurnPreserved,distinctOccurrence)",
            "EffectOp::TakeExtraTurnAfterThisOneV1",
        ),
        "Goblin Negotiation" => program(
            "Creature",
            "DealXDamageThenCreateTokensForExcess(Target0,GoblinToken,actualCommittedDamage,currentEffectiveToughnessMinusMarkedDamage,deathtouchLethalOne,oneTokenBatch)",
            "EffectOp::DealXDamageThenCreateTokensForExcess { target_index: 0, token_def: crate::card_def::card_id_by_name(\"Goblin Token\").expect(\"Goblin Token in CARD_DEFS\") }",
        ),
        "Giada, Font of Hope" => program("None", "MoveObject(ThisSource,Battlefield);otherControlledAngelEntersWithCountersPerAlreadyControlledAngel;tapWhiteOnlyAngelSpell", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Infernal Vessel" => program("None", "MoveObject(ThisSource,Battlefield);diesUnlessSubtype:Demon:returnExactGraveyardIncarnationUnderOwnerWithCounters:2:addSubtype:Demon", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Extravagant Replication" => program("None", "MoveObject(ThisSource,Battlefield);controllerUpkeep:CreateAnotherControlledNonlandTargetCopyV1(exactOriginalSourceAndTargetIncarnations,currentCopiableValues,untargetedAuraAttachmentBeforeEntry,replacementsApply)", "EffectOp::MoveObject { object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }"),
        "Self-Reflection" => program(
            "ControlledCreature",
            "CreateControlledCreatureTargetCopyV1(Target0,currentController,exactPhysicalIncarnation,currentCopiableDefinitionAndFace,tokenOwnerController=spellController,ordinaryETB,noHasteOrDelayedSacrifice)",
            "EffectOp::CreateControlledCreatureTargetCopyV1",
        ),
        "Fiery Annihilation" => program(
            "CreatureThenUpToOneAttachedEquipment",
            "FieryAnnihilation(5Damage,CreatureMandatory,AttachedEquipmentOptionalTarget,IndependentExactIncarnationRecheck,EquipmentExile,CommittedThisTurnExactCreatureDeathExileReplacement)",
            "EffectOp::FieryAnnihilation",
        ),
        "Run Away Together" => program(
            "TwoCreaturesWithDifferentControllers",
            "ReturnTwoDifferentControllerCreaturesToOwnersHands(exactlyTwo,distinctObjects,currentDifferentControllers,exactIncarnations,simultaneousLegalitySnapshot,batchOwnerHandMove,partialLegalTargets)",
            "EffectOp::ReturnTwoDifferentControllerCreaturesToOwnersHands",
        ),
        "Condemn" => program(
            "AttackingCreature",
            "PutTargetCreatureOnOwnersLibraryBottomThenControllerGainsToughness(Target0,currentAttacker,exactIncarnation,captureCurrentControllerAndEffectiveToughnessBeforeMove,publicBottomInsert,positiveLifeGain)",
            "EffectOp::PutTargetCreatureOnOwnersLibraryBottomThenControllerGainsToughness { target_index: 0 }",
        ),
        "Stroke of Midnight" => program(
            "NonlandPermanent",
            "DestroyObjectThenCreateTokens(Target0,currentTargetController,captureBeforeDestruction,HumanToken,1,createEvenIfIndestructible,exactIncarnation)",
            "EffectOp::DestroyObjectThenCreateTokens { object: ObjectRef::Target(0), token_def: crate::card_def::card_id_by_name(\"Human Token\").expect(\"Human Token in CARD_DEFS\"), count: 1 }",
        ),
        "Rise of the Dark Realms" => program(
            "None",
            "ReturnAllGraveyardCreaturesUnderController(allGraveyards,cardsOnly,simultaneous,retainOwners)",
            "EffectOp::ReturnAllGraveyardCreaturesUnderController",
        ),
        "Raise the Past" => program(
            "None",
            "ReturnOwnGraveyardCreaturesManaValueAtMost(2,currentGraveyard,cardsOnly,simultaneous)",
            "EffectOp::ReturnOwnGraveyardCreaturesManaValueAtMost { max_mana_value: 2 }",
        ),
        "Bushwhack" => Special::Program {
            target: "None",
            recipe: "SearchLibraryToHand(Controller,BasicLand,reveal,shuffle)",
            effect: "EffectOp::SearchLibraryToHand { player: PlayerRef::Controller, filter: LibraryCardFilter::BasicLand }",
            mode2: Some(ProgramMode {
                target: "ControlledCreatureThenOpponentCreature",
                recipe: "FightObjects(Target0,Target1,currentPowers,simultaneousNoncombatDamage,exactIncarnations)",
                effect: "EffectOp::FightObjects { first: ObjectRef::Target(0), second: ObjectRef::Target(1), target_spec: TargetSpec::ControlledCreatureThenOpponentCreature }",
            }),
        },
        "Pilfer" => program(
            "TargetOpponent",
            "RevealTargetHandChooseNonlandDiscard(Target0,publicHand,exactIncarnations)",
            "EffectOp::RevealTargetHandChooseNonlandDiscard { player: PlayerRef::Target(0) }",
        ),
        "Seeker's Folly" => Special::Program {
            target: "TargetOpponent",
            recipe: "DiscardCards(Target0,2)",
            effect: "EffectOp::DiscardCards { player: PlayerRef::Target(0), count: 2 }",
            mode2: Some(ProgramMode {
                target: "None",
                recipe: "BoostPlayerCreaturesUntilEndOfTurn(Opponent,-1,-1,None,currentIncarnations)",
                effect: "EffectOp::BoostPlayerCreaturesUntilEndOfTurn { player: PlayerRef::Opponent, power: -1, toughness: -1, keywords: Keywords::NONE }",
            }),
        },
        "An Offer You Can't Refuse" => program(
            "NoncreatureSpellOnStack",
            "CounterTargetSpellThenCreateTokens(Target0,Treasure Token,2,currentSpellController,independentOfCounterSuccess)",
            "EffectOp::CounterTargetSpellThenCreateTokens { target_index: 0, token_def: crate::card_def::card_id_by_name(\"Treasure Token\").expect(\"Treasure Token in CARD_DEFS\"), count: 2 }",
        ),
        "Aetherize" => program(
            "None",
            "ReturnAttackingCreaturesToOwnersHands(currentCombat,currentCreatureType,simultaneous)",
            "EffectOp::ReturnAttackingCreaturesToOwnersHands",
        ),
        "Bulk Up" => program(
            "Creature",
            "DoubleTargetPowerUntilEndOfTurn(Target0,signedCurrentPowerSample,exactIncarnation,layer7c,zeroNoEffect)",
            "EffectOp::DoubleTargetPowerUntilEndOfTurn { target_index: 0 }",
        ),
        "Exsanguinate" => program(
            "None",
            "LoseOpponentsLifeXThenGainLifeLost(announcedX,actualCommittedLoss)",
            "EffectOp::LoseOpponentsLifeXThenGainLifeLost",
        ),
        "Hidetsugu's Second Rite" => program(
            "AnyPlayer",
            "Conditional(TargetPlayerLifeTotalEquals(Target0,10),DealDamage(Target0,10),Sequence())",
            "EffectOp::Conditional { cond: EffectCond::TargetPlayerLifeTotalEquals { index: 0, life: 10 }, then: Box::new(EffectOp::DealDamage { target: TargetRef::Target(0), amount: 10 }), else_: Box::new(EffectOp::Sequence(vec![])) }",
        ),
        "Lunar Insight" => program(
            "None",
            "DrawCardsDynamic(Controller,DistinctManaValuesAmongControlledNonlandPermanents,resolutionSample)",
            "EffectOp::DrawCardsDynamic { player: PlayerRef::Controller, count: DynamicValueDef::DistinctManaValuesAmongControlledNonlandPermanents }",
        ),
        "Involuntary Employment" => program(
            "Creature",
            "Sequence(GainControlTargetCreatureUntilEndOfTurn(Target0,Controller,exactIncarnation,reverseCleanup),Untap(Target0),GrantKeywordTargetUntilEndOfTurn(Target0,Haste),CreateToken(Treasure Token,Controller))",
            "EffectOp::Sequence(vec![EffectOp::GainControlOfTargetCreatureUntilEndOfTurn { target_index: 0 }, EffectOp::UntapObject { object: ObjectRef::Target(0) }, EffectOp::GrantKeywordTargetUntilEndOfTurn { object: ObjectRef::Target(0), keyword: Keywords::HASTE }, EffectOp::CreateToken { token_def: crate::card_def::card_id_by_name(\"Treasure Token\").expect(\"Treasure Token in CARD_DEFS\"), controller: PlayerRef::Controller }])",
        ),
        "Inspiring Call" => program(
            "None",
            "DrawForCounteredCreaturesThenGrantKeywordUntilEndOfTurn(Controller,Creature,PlusOneCounterCountGreaterThanZero,oneDrawPerCreature,Indestructible,exactIncarnations,resolutionSnapshot)",
            "EffectOp::DrawForCounteredCreaturesThenGrantKeywordUntilEndOfTurn { keyword: Keywords::INDESTRUCTIBLE }",
        ),
        "Brass's Bounty" => program(
            "None",
            "CreateTokensDynamic(Treasure Token,Controller,ControlledPermanentsWithType(Land),untapped)",
            "EffectOp::CreateTokensDynamic { token_def: crate::card_def::card_id_by_name(\"Treasure Token\").expect(\"Treasure Token in CARD_DEFS\"), controller: PlayerRef::Controller, count: DynamicValueDef::ControlledPermanentsWithType(CardType::Land), tapped: false }",
        ),
        // Target creature gets +3/+0 and gains first strike until end of turn.
        "Sure Strike" => program(
            "Creature",
            "Sequence(PumpTargetUntilEndOfTurn(3,0),GrantKeywordTargetUntilEndOfTurn(Target0,FirstStrike))",
            "EffectOp::Sequence(vec![EffectOp::PumpTargetUntilEndOfTurnDynamic { target: TargetRef::Target(0), power: DynamicValueDef::Fixed(3), toughness: DynamicValueDef::Fixed(0) }, EffectOp::GrantKeywordTargetUntilEndOfTurn { object: ObjectRef::Target(0), keyword: Keywords::FIRST_STRIKE }])",
        ),
        "Monstrous Rage" => program(
            "Creature",
            "Sequence(PumpTargetUntilEndOfTurn(2,0),CreateRoleAttachedToTarget(Monster Role Token))",
            "EffectOp::Sequence(vec![EffectOp::PumpTargetUntilEndOfTurnDynamic { target: TargetRef::Target(0), power: DynamicValueDef::Fixed(2), toughness: DynamicValueDef::Fixed(0) }, EffectOp::CreateRoleAttachedToTarget { target_index: 0, token_def: crate::card_def::card_id_by_name(\"Monster Role Token\").expect(\"Monster Role Token in CARD_DEFS\") }])",
        ),
        // Put a +1/+1 counter on target creature you control. It gains
        // hexproof until end of turn.
        "Snakeskin Veil" => program(
            "ControlledCreature",
            "Sequence(AddCounters(Target0,PlusOnePlusOne,1),GrantKeywordTargetUntilEndOfTurn(Target0,Hexproof))",
            "EffectOp::Sequence(vec![EffectOp::AddCountersToTarget { target_index: 0, optional: false, plus1_plus1: 1, lifelink: 0, stun: 0 }, EffectOp::GrantKeywordTargetUntilEndOfTurn { object: ObjectRef::Target(0), keyword: Keywords::HEXPROOF }])",
        ),
        // Deals 2 damage to each creature without flying.
        "Seismic Rupture" => program(
            "None",
            "DamageAllCreatures(WithoutKeyword(Flying),2)",
            "EffectOp::DamageAllCreatures { filter: CreatureFilter::WithoutKeyword(Keywords::FLYING), amount: 2 }",
        ),
        // Deals 3 damage to each opponent.
        "Boltwave" => program(
            "None",
            "DealDamage(Opponent,3)",
            "EffectOp::DealDamage { target: TargetRef::Opponent, amount: 3 }",
        ),
        // Destroy all creatures.
        "Day of Judgment" => program(
            "None",
            "DestroyAllCreatures",
            "EffectOp::DestroyAllCreatures",
        ),
        // Deals 6 damage to target creature. You may discard a card. If you
        // do, draw a card.
        "Incinerating Blast" => program(
            "Creature",
            "Sequence(DealDamage(Target0,6),MayPayCostThen(Discard1,DrawCards(Controller,1)))",
            "EffectOp::Sequence(vec![EffectOp::DealDamage { target: TargetRef::Target(0), amount: 6 }, EffectOp::MayPayCostThen { discard: 1, sacrifice_lands: 0, return_permanent: None, then: Box::new(EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }), otherwise: None }])",
        ),
        // Choose one -- 3 damage to each creature; or 3 damage to each player.
        "Slagstorm" => Special::Program {
            target: "None",
            recipe: "DamageAllCreatures(All,3)",
            effect: "EffectOp::DamageAllCreatures { filter: CreatureFilter::All, amount: 3 }",
            mode2: Some(ProgramMode {
                target: "None",
                recipe: "Sequence(DealDamage(Controller,3),DealDamage(Opponent,3))",
                effect: "EffectOp::Sequence(vec![EffectOp::DealDamage { target: TargetRef::Controller, amount: 3 }, EffectOp::DealDamage { target: TargetRef::Opponent, amount: 3 }])",
            }),
        },
        // Choose one -- 3 damage to target creature; or destroy target artifact.
        "Abrade" => Special::Program {
            target: "Creature",
            recipe: "DealDamage(Target0,3)",
            effect: "EffectOp::DealDamage { target: TargetRef::Target(0), amount: 3 }",
            mode2: Some(ProgramMode {
                target: "ArtifactPermanent",
                recipe: "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))",
                effect: "EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }",
            }),
        },
        // Creatures you control get +10/+10 and gain vigilance until end of turn.
        "Preposterous Proportions" => program(
            "None",
            "BoostControlledCreatures(10,10,VIGILANCE,exact_incarnations)",
            "EffectOp::BoostControlledCreaturesUntilEndOfTurn { power: 10, toughness: 10, keywords: Keywords::VIGILANCE }",
        ),
        "Claws Out" => program(
            "None",
            "BoostControlledCreatures(2,2,NONE,exact_incarnations)",
            "EffectOp::BoostControlledCreaturesUntilEndOfTurn { power: 2, toughness: 2, keywords: Keywords::NONE }",
        ),
        // Destroy target creature. Create a Food token.
        "Bake into a Pie" => program(
            "Creature",
            "Sequence(Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0)),CreateToken(FoodToken,Controller))",
            "EffectOp::Sequence(vec![EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }, EffectOp::CreateToken { token_def: crate::card_def::card_id_by_name(\"Food Token\").expect(\"Food Token in CARD_DEFS\"), controller: PlayerRef::Controller }])",
        ),
        // Destroy target creature or planeswalker.
        "Hero's Downfall" => program("CreatureOrPlaneswalker", "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))", "EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }"),
        // Destroy target artifact, enchantment, or creature with flying.
        "Broken Wings" => program("ArtifactEnchantmentOrFlyingCreature", "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))", "EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }"),
        // Destroy target artifact, enchantment, or creature with power 4 or greater.
        "Make Your Move" => program("ArtifactEnchantmentOrCreaturePowerAtLeastFour", "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))", "EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }"),
        _ => return None,
    })
}

const DESTROY_TARGET0_ON_BATTLEFIELD: &str = "EffectOp::Conditional { cond: EffectCond::TargetInZone(0, Zone::Battlefield), then: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }), else_: Box::new(EffectOp::Sequence(vec![])) }";

/// MageZero Standard spells that compose generic effect operations.
/// Characteristics and rules text were read from the XMage card files named
/// in each `data/standard/magezero_v1/cards_v1.json` entry. These names do
/// not occur in the Pauper or FDN registries, so those catalogs never select
/// a row here.
fn standard_program_for(name: &str) -> Option<Special> {
    let program = |target, recipe, effect| Special::Program {
        target,
        recipe,
        effect,
        mode2: None,
    };
    Some(match name {
        // Shock and Lightning Strike deal 2 and 3 damage to any target;
        // Negate counters target noncreature spell; Opt is scry 1, then draw
        // a card. Each reuses the Pauper recipe of the same shape.
        "Shock" => Special::BurnAnyTarget(2),
        "Lightning Strike" => Special::BurnAnyTarget(3),
        "Negate" => Special::CounterTarget(StackSpellFilter::Noncreature),
        "Opt" => Special::ScryThenDraw { scry: 1, draw: 1 },
        "United Battlefront" => program("None", "EffectOp::LookTopSelectV1 { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(7), rule: crate::effect::LibraryPickRule { pick: 2, choose_rest_order: false, selection: Some(crate::effect::LibraryPickSelectionV1 { without_mana_cost: crate::engine::FreeCastV1(false), filter: crate::effect::LibraryPickFilterV1::NoncreatureNonlandPermanentManaValueAtMost(3), optional: true, destination: Zone::Battlefield, reveal_selected: false }) }, pick_x: false }", "EffectOp::LookTopSelectV1 { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(7), rule: crate::effect::LibraryPickRule { pick: 2, choose_rest_order: false, selection: Some(crate::effect::LibraryPickSelectionV1 { without_mana_cost: crate::engine::FreeCastV1(false), filter: crate::effect::LibraryPickFilterV1::NoncreatureNonlandPermanentManaValueAtMost(3), optional: true, destination: Zone::Battlefield, reveal_selected: false }) }, pick_x: false }"),
        "Kayla's Reconstruction" => program("None", "EffectOp::LookTopSelectV1 { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(7), rule: crate::effect::LibraryPickRule { pick: 0, choose_rest_order: false, selection: Some(crate::effect::LibraryPickSelectionV1 { without_mana_cost: crate::engine::FreeCastV1(false), filter: crate::effect::LibraryPickFilterV1::ArtifactOrCreatureManaValueAtMost(3), optional: true, destination: Zone::Battlefield, reveal_selected: false }) }, pick_x: true }", "EffectOp::LookTopSelectV1 { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(7), rule: crate::effect::LibraryPickRule { pick: 0, choose_rest_order: false, selection: Some(crate::effect::LibraryPickSelectionV1 { without_mana_cost: crate::engine::FreeCastV1(false), filter: crate::effect::LibraryPickFilterV1::ArtifactOrCreatureManaValueAtMost(3), optional: true, destination: Zone::Battlefield, reveal_selected: false }) }, pick_x: true }"),
        "Witchstalker Frenzy" => program("Creature", "DealDamage(Target(0),5);GenericReduction=CreaturesAttackedThisTurn", "EffectOp::DealDamage { target: TargetRef::Target(0), amount: 5 }"),
        "Maelstrom Pulse" => program("NonlandPermanent", "DestroyPermanentsSharingTargetName(0)", "EffectOp::DestroyPermanentsSharingTargetNameV1 { index: 0 }"),
        "Gix's Command" => program("None", "ChooseTwoOfFour:GixCommand", "crate::effect::standard_selection_v1::gix_command_pair(0)"),
        "Tear Asunder" => program("ArtifactOrEnchantmentPermanent", "ExileTarget;KickerTarget=NonlandPermanent", "EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Exile }"),
        "Sheoldred's Edict" => Special::Program {
            target: "None",
            recipe: "SacrificeOpponent(NontokenCreature);mode3=SacrificeOpponent(Planeswalker)",
            effect: "EffectOp::SacrificeCreature { player: PlayerRef::Opponent, filter: crate::effect::CreatureSacrificeFilter::Nontoken }",
            mode2: Some(ProgramMode {
                target: "None",
                recipe: "SacrificeOpponent(TokenCreature)",
                effect: "EffectOp::SacrificeCreature { player: PlayerRef::Opponent, filter: crate::effect::CreatureSacrificeFilter::Token }",
            }),
        },
        "Invoke Despair" => program("TargetOpponent", "Sequence(SacrificeCreatureElseLoseTwoDrawOne,SacrificeEnchantmentElseLoseTwoDrawOne,SacrificePlaneswalkerElseLoseTwoDrawOne)", "EffectOp::Sequence(vec![EffectOp::Conditional { cond: EffectCond::PlayerControlsPermanentType { player: PlayerRef::Target(0), card_type: CardType::Creature }, then: Box::new(EffectOp::SacrificeCreature { player: PlayerRef::Target(0), filter: crate::effect::CreatureSacrificeFilter::PermanentType(CardType::Creature) }), else_: Box::new(EffectOp::Sequence(vec![EffectOp::LoseLife { player: PlayerRef::Target(0), amount: 2 }, EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }])) }, EffectOp::Conditional { cond: EffectCond::PlayerControlsPermanentType { player: PlayerRef::Target(0), card_type: CardType::Enchantment }, then: Box::new(EffectOp::SacrificeCreature { player: PlayerRef::Target(0), filter: crate::effect::CreatureSacrificeFilter::PermanentType(CardType::Enchantment) }), else_: Box::new(EffectOp::Sequence(vec![EffectOp::LoseLife { player: PlayerRef::Target(0), amount: 2 }, EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }])) }, EffectOp::Conditional { cond: EffectCond::PlayerControlsPermanentType { player: PlayerRef::Target(0), card_type: CardType::Planeswalker }, then: Box::new(EffectOp::SacrificeCreature { player: PlayerRef::Target(0), filter: crate::effect::CreatureSacrificeFilter::PermanentType(CardType::Planeswalker) }), else_: Box::new(EffectOp::Sequence(vec![EffectOp::LoseLife { player: PlayerRef::Target(0), amount: 2 }, EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }])) }])"),
        "Cut Down" => program("CreaturePowerPlusToughnessAtMostFive", "DestroyTargetCreaturePowerPlusToughnessAtMostFive", DESTROY_TARGET0_ON_BATTLEFIELD),
        "Go for the Throat" => program("NonartifactCreature", "DestroyTargetNonartifactCreature", DESTROY_TARGET0_ON_BATTLEFIELD),
        "Anoint with Affliction" => program(
            "Creature",
            "Conditional(TargetManaValueAtMost(0,3),ExileTarget,Conditional(TargetControllerPoisonAtLeast(0,3),ExileTarget,NoOp))",
            "EffectOp::Conditional { cond: EffectCond::TargetManaValueAtMost(0, 3), then: Box::new(EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Exile }), else_: Box::new(EffectOp::Conditional { cond: EffectCond::TargetControllerPoisonAtLeast(0, 3), then: Box::new(EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Exile }), else_: Box::new(EffectOp::Sequence(vec![])) }) }",
        ),
        "Gleeful Demolition" => program(
            "ArtifactPermanent",
            "Conditional(TargetControlledByController(0),Sequence(DestroyTarget,CreateThreePhyrexianGoblins),DestroyTarget)",
            "EffectOp::Conditional { cond: EffectCond::TargetControlledByController(0), then: Box::new(EffectOp::Sequence(vec![EffectOp::DestroyObject { object: ObjectRef::Target(0) }, EffectOp::CreateTokensDynamic { token_def: crate::card_def::card_id_by_name(\"Phyrexian Goblin Token\").expect(\"Phyrexian Goblin Token in CARD_DEFS\"), controller: PlayerRef::Controller, count: DynamicValueDef::Fixed(3), tapped: false }])), else_: Box::new(EffectOp::DestroyObject { object: ObjectRef::Target(0) }) }",
        ),
        "Sleight of Hand" => program(
            "None",
            "LookTopPickToHandBottomRest(Controller,Fixed(2),pick=1,rest=Chosen)",
            "EffectOp::LookTopPickToHandBottomRest { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(2), pick: 1, choose_rest_order: true }",
        ),
        "Stock Up" => program(
            "None",
            "LookTopPickToHandBottomRest(Controller,Fixed(5),pick=2,rest=Chosen)",
            "EffectOp::LookTopPickToHandBottomRest { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(5), pick: 2, choose_rest_order: true }",
        ),
        "Shore Up" => program(
            "ControlledCreature",
            "Sequence(PumpTarget(1,1),GrantHexproofTarget,UntapTarget)",
            "EffectOp::Sequence(vec![EffectOp::PumpTargetUntilEndOfTurnDynamic { target: TargetRef::Target(0), power: DynamicValueDef::Fixed(1), toughness: DynamicValueDef::Fixed(1) }, EffectOp::GrantKeywordTargetUntilEndOfTurn { object: ObjectRef::Target(0), keyword: Keywords::HEXPROOF }, EffectOp::UntapObject { object: ObjectRef::Target(0) }])",
        ),
        "Big Score" => program(
            "None",
            "Sequence(DrawCards(Controller,2),CreateTokens(Treasure,2))",
            "EffectOp::Sequence(vec![EffectOp::DrawCards { player: PlayerRef::Controller, count: 2 }, EffectOp::CreateTokensDynamic { token_def: crate::card_def::card_id_by_name(\"Treasure Token\").expect(\"Treasure Token in CARD_DEFS\"), controller: PlayerRef::Controller, count: DynamicValueDef::Fixed(2), tapped: false }])",
        ),
        // Counter target spell. If that spell is countered this way, exile it
        // instead of putting it into its owner's graveyard.
        "Dissipate" => program(
            "AnySpellOnStack",
            "Conditional(TargetSpellCanBeCountered(0),MoveObject(Target0,Exile))",
            "EffectOp::Conditional { cond: EffectCond::TargetSpellCanBeCountered(0), then: Box::new(EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Exile }), else_: Box::new(EffectOp::Sequence(vec![])) }",
        ),
        // Look at the top card of your library. You may put that card into
        // your graveyard. Draw a card.
        "Consider" => program(
            "None",
            "Sequence(Surveil(Controller,1),DrawCards(Controller,1))",
            "EffectOp::Sequence(vec![EffectOp::Surveil { player: PlayerRef::Controller, count: 1 }, EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }])",
        ),
        // Target creature you control deals damage equal to its power to
        // target creature or planeswalker you don't control.
        "Hard-Hitting Question" => program(
            "ControlledCreatureThenOpponentCreatureOrPlaneswalker",
            "CreatureTargetPowerDamage(0,1,counter=0)",
            "EffectOp::CreatureTargetPowerDamage { source_index: 0, target_index: 1, plus1_plus1: 0, target_spec: TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker }",
        ),
        // Destroy target non-outlaw creature.
        "Shoot the Sheriff" => program(
            "NonOutlawCreature",
            "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))",
            DESTROY_TARGET0_ON_BATTLEFIELD,
        ),
        // Choose one -- Destroy target creature with toughness 4 or greater;
        // or destroy target enchantment.
        "Destroy Evil" => Special::Program {
            target: "CreatureToughnessAtLeastFour",
            recipe: "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))",
            effect: DESTROY_TARGET0_ON_BATTLEFIELD,
            mode2: Some(ProgramMode {
                target: "EnchantmentPermanent",
                recipe: "Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0))",
                effect: DESTROY_TARGET0_ON_BATTLEFIELD,
            }),
        },
        // Destroy target creature, enchantment, or planeswalker. Its
        // controller creates two Map tokens.
        "Get Lost" => program(
            "CreatureEnchantmentOrPlaneswalker",
            "Sequence(Conditional(TargetInZone(0,Battlefield),DestroyObject(Target0)),CreateToken(MapToken,ObjectController(Target0)),CreateToken(MapToken,ObjectController(Target0)))",
            "EffectOp::DestroyObjectThenCreateTokens { object: ObjectRef::Target(0), token_def: crate::card_def::card_id_by_name(\"Map Token\").expect(\"Map Token in CARD_DEFS\"), count: 2 }",
        ),
        // Return target creature to its owner's hand. If its mana value was
        // 3 or less, scry 1. The mana value is read before the move.
        "Fading Hope" => program(
            "Creature",
            "Conditional(TargetManaValueAtMost(0,3),Sequence(MoveObject(Target0,Hand),Scry(Controller,1)),MoveObject(Target0,Hand))",
            "EffectOp::Conditional { cond: EffectCond::TargetManaValueAtMost(0, 3), then: Box::new(EffectOp::Sequence(vec![EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Hand }, EffectOp::Scry { player: PlayerRef::Controller, count: 1 }])), else_: Box::new(EffectOp::MoveObject { object: ObjectRef::Target(0), to_zone: Zone::Hand }) }",
        ),
        // Draw a card for each Island you control, then discard two cards.
        "Flow of Knowledge" => program(
            "None",
            "Sequence(DrawCardsDynamic(Controller,ControlledPermanentsWithSubtype(Island)),DiscardCards(Controller,2))",
            "EffectOp::Sequence(vec![EffectOp::DrawCardsDynamic { player: PlayerRef::Controller, count: DynamicValueDef::ControlledPermanentsWithSubtype(Subtype::Island) }, EffectOp::DiscardCards { player: PlayerRef::Controller, count: 2 }])",
        ),
        // Draw three cards. Then discard two cards unless you discard a basic
        // land card.
        "Thirst for Discovery" => program(
            "None",
            "Sequence(DrawCards(Controller,3),DiscardBasicLandOrCards(Controller,2))",
            "EffectOp::Sequence(vec![EffectOp::DrawCards { player: PlayerRef::Controller, count: 3 }, EffectOp::DiscardBasicLandOrCards { player: PlayerRef::Controller, otherwise: 2 }])",
        ),
        // Look at the top four cards of your library. Put one of them into
        // your hand and the rest on the bottom of your library in any order.
        "Impulse" => program(
            "None",
            "LookTopPickToHandBottomRest(Controller,Fixed(4),pick=1,rest=Chosen)",
            "EffectOp::LookTopPickToHandBottomRest { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(4), pick: 1, choose_rest_order: true }",
        ),
        // Mill three, then make a mandatory non-targeted own-graveyard choice.
        // Flashback {5}{U}{U} is modeled in `flashback_for`.
        "Faebloom Trick" if cfg!(all(feature="limited-fdn-fixtures",not(feature="standard-magezero-fixtures"))) => program(
            "None", "FaebloomCreateFaeriesV43", "EffectOp::FaebloomCreateFaeriesV43",
        ),
        "Fake Your Own Death" if cfg!(all(feature="limited-fdn-fixtures",not(feature="standard-magezero-fixtures"))) => program(
            "Creature", "FakeInstallGrantV50", "crate::fake_your_own_death_v50::spell_custody::recipe()",
        ),
        "Eaten Alive" if cfg!(all(feature="limited-fdn-fixtures",not(feature="standard-magezero-fixtures"))) => program(
            "CreatureOrPlaneswalker", "MoveObject(Target0,Exile)",
            "crate::eaten_alive_v1::program()",
        ),
        "Inspiration from Beyond" => program(
            "None",
            "Sequence(MillCards(Controller,3),SelectObjectsV1(Controller,Graveyard,InstantOrSorcery,1,1,Hand))",
            "EffectOp::Sequence(vec![EffectOp::MillCards { player: PlayerRef::Controller, count: 3 }, EffectOp::SelectObjectsV1 { rule:crate::effect::ObjectSelectionRuleV1 { player:PlayerRef::Controller, zone:Zone::Graveyard, any_player:false, filter:crate::effect::ObjectSelectionFilterV1::InstantOrSorcery, min:1, max:1, action:crate::effect::ObjectSelectionActionV1::MoveTo(Zone::Hand) } }])",
        ),
        // Look at the top X cards of your library, where X is the amount of
        // mana spent to cast this spell. Put two into hand, rest randomly below.
        // Flashback {5}{U}{U} is modeled in `flashback_for`.
        "Memory Deluge" => program(
            "None",
            "LookTopPickToHandBottomRest(Controller,ManaSpentToCast,pick=2,rest=LookedAt)",
            "EffectOp::LookTopPickToHandBottomRest { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::ManaSpentToCast, pick: 2, choose_rest_order: false }",
        ),
        _ => return None,
    })
}

fn program_target_spec_src(target: &str) -> &'static str {
    match target {
        "None" => "TargetSpec::None",
        "AnyPlayer" => "TargetSpec::AnyPlayer",
        "TargetOpponent" => "TargetSpec::TargetOpponent",
        "Creature" => "TargetSpec::Creature",
        "ControlledCreature" => "TargetSpec::ControlledCreature",
        "NonlandPermanent" => "TargetSpec::NonlandPermanent",
        "ArtifactOrEnchantmentPermanent" => "TargetSpec::ArtifactOrEnchantmentPermanent",
        "ArtifactPermanent" => "TargetSpec::ArtifactPermanent",
        "CreatureOrPlaneswalker" => "TargetSpec::CreatureOrPlaneswalker",
        "ArtifactEnchantmentOrFlyingCreature" => "TargetSpec::ArtifactEnchantmentOrFlyingCreature",
        "ArtifactEnchantmentOrCreaturePowerAtLeastFour" => {
            "TargetSpec::ArtifactEnchantmentOrCreaturePowerAtLeastFour"
        }
        "AnySpellOnStack" => "TargetSpec::AnySpellOnStack",
        "NoncreatureSpellOnStack" => "TargetSpec::NoncreatureSpellOnStack",
        "EnchantmentPermanent" => "TargetSpec::EnchantmentPermanent",
        "ControlledCreatureThenOpponentCreatureOrPlaneswalker" => {
            "TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker"
        }
        "ControlledCreatureThenOpponentCreature" => {
            "TargetSpec::ControlledCreatureThenOpponentCreature"
        }
        "NonOutlawCreature" => "TargetSpec::NonOutlawCreature",
        "CreaturePowerPlusToughnessAtMostFive" => {
            "TargetSpec::CreaturePowerPlusToughnessAtMostFive"
        }
        "NonartifactCreature" => "TargetSpec::NonartifactCreature",
        "CreatureToughnessAtLeastFour" => "TargetSpec::CreatureToughnessAtLeastFour",
        "AttackingCreature" => "TargetSpec::AttackingCreature",
        "CreatureThenUpToOneAttachedEquipment" => {
            "TargetSpec::CreatureThenUpToOneAttachedEquipment"
        }
        "TwoCreaturesWithDifferentControllers" => {
            "TargetSpec::TwoCreaturesWithDifferentControllers"
        }
        "CreatureEnchantmentOrPlaneswalker" => "TargetSpec::CreatureEnchantmentOrPlaneswalker",
        "StandardV1(crate::standard_cards_v1::StandardTargetV1::CreatureLandOrPlaneswalkerV1)" => {
            "TargetSpec::StandardV1(crate::standard_cards_v1::StandardTargetV1::CreatureLandOrPlaneswalkerV1)"
        }
        other => panic!("unsupported program target spec {other}"),
    }
}

fn program_function_suffix(name: &str) -> String {
    name.to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_")
}

/// Stable, gameplay-semantic description of the generated spell target,
/// effect, and mana-ability recipe selected for a card. The card-database hash
/// includes this alongside every other generated gameplay selector below.
/// Runtime implementation changes remain source/version gated; these tokens
/// bind the per-card program selection that was previously absent from the
/// data hash.
fn effect_recipe_for(card: &CardJson) -> String {
    match special_for(&card.name) {
        Special::DivineResiliencePrepared => "target=KickerControlledCreatures;spell=GrantKeywordToDeclaredTargetsUntilEndOfTurn(Indestructible,eachLegalExactIncarnation,usizeSlots);mana=None;kicker=2W;cardinality=unkickedExactlyOne,kickedAnyFiniteNumberIncludingZero;consumer=explicitSuccessorRequired".to_string(),
        Special::None => {
            let executable = card.engine_capability != EngineCapabilityJson::NoEffect;
            let spell = if executable && is_ordinary_permanent(card) {
                "MoveObject(Battlefield)"
            } else {
                "None"
            };
            let mana = if executable {
                intrinsic_basic_mana_color(card)
                    .map(|color| format!("AddMana({color})"))
                    .unwrap_or_else(|| "None".to_string())
            } else {
                "None".to_string()
            };
            let static_bonus = match card.name.as_str() {
                "Dwynen, Gilt-Leaf Daen" | "Elvish Archdruid" => ";static=boost_other_controlled_elf_creatures:1:1",
                "Anthem of Champions" => ";static=boost_live_controlled_creatures:1:1:layer7c:printed_source_abilities",
                "Mocking Sprite" | "Archmage of Runes" => ";static=controller_instant_or_sorcery_spells_cost_generic_less:1:total_cost_after_additional_and_x_before_one_floor:printed_source_abilities",
                "Empyrean Eagle" => ";static=boost_other_live_controlled_creatures_with_effective_flying:1:1:layer7c:printed_source_abilities",
                "High Fae Trickster" => ";static=controller_casts_nonland_spells_as_though_flash:while_live_battlefield_printed_abilities:does_not_grant_keyword_or_activate_or_play_lands",
                "Paradise Druid" => ";static=source_has_hexproof_while_untapped:live_battlefield_front_face_printed_source_abilities",
                "Inspiring Paladin" => ";static=controller_turn:first_strike_on_source_and_live_controlled_creatures_with_positive_plus_one_counters:front_face_printed_source_abilities:layer6_timestamps",
                "Skyknight Squire" => ";static=source_positive_plus_one_counters_at_least:3:flying_and_additional_Knight_subtype:live_battlefield_front_face_printed_abilities",
                "Billowing Shriekmass" => ";static=controller_graveyard_cards_at_least:7:boost_source:2:1:layer7c:printed_source_abilities",
                "Dreadwing Scavenger" => ";static=controller_graveyard_cards_at_least:7:boost_source:1:1:layer7c:deathtouch:printed_source_abilities",
                _ => "",
            };
            format!("target=None;spell={spell};mana={mana}{static_bonus}")
        }
        Special::BoostControlledCreatures { power, toughness, keyword } => {
            format!("target=None;spell=BoostControlledCreatures({power},{toughness},{keyword},exact_incarnations);mana=None")
        }
        Special::CreateTokensThenBoostControlled { token, count, power, toughness, keyword } => {
            format!("target=None;spell=Sequence(CreateToken({token},{count}),BoostControlledCreatures({power},{toughness},{keyword},exact_incarnations));mana=None")
        }
        Special::BoostControlledOrCreateTokens { power, toughness, token, count } => {
            format!("target=None;spell=BoostControlledCreatures({power},{toughness},NONE,exact_incarnations);mode2=CreateToken({token},{count});mana=None")
        }
        Special::GreatFurnace => "target=None;spell=None;mana=AddMana(R)".to_string(),
        Special::DrawCards(count) => {
            format!("target=None;spell=DrawCards(Controller,{count});mana=None")
        }
        Special::BurnAnyTarget(amount) => {
            format!("target=AnyTarget;spell=DealDamage({amount});mana=None")
        }
        Special::PumpCreature { power, toughness } => format!(
            "target=Creature;spell=PumpTargetUntilEndOfTurn({power},{toughness});mana=None"
        ),
        Special::PumpCreatureThenDraw { power, toughness, draw } => format!(
            "target=Creature;spell=Sequence(PumpTargetUntilEndOfTurn({power},{toughness}),DrawCards(Controller,{draw}));mana=None"
        ),
        Special::ChainLightning => "target=AnyTarget;spell=ChainLightning;mana=None".to_string(),
        Special::TargetPlayerDraw { draw } => {
            format!("target=AnyPlayer;spell=DrawCards(Target0,{draw});mana=None")
        }
        Special::DrawThenDiscard { draw, discard } => {
            format!("target=None;spell=DrawThenDiscard(Controller,{draw},{discard});mana=None")
        }
        Special::ExtractAConfession => {
            "target=None;spell=SacrificeCreature(Opponent,GreatestPowerIfCollectEvidence6);mana=None"
                .to_string()
        }
        Special::GrabThePrize => "target=None;spell=GrabThePrize;mana=None".to_string(),
        Special::HighwayRobbery => "target=None;spell=HighwayRobbery;mana=None".to_string(),
        Special::SearingBlaze => {
            "target=PlayerThenTheirCreature;spell=SearingBlaze;mana=None".to_string()
        }
        Special::CounterTarget(filter) => format!(
            "target={};spell=CounterTarget;mana=None",
            filter
                .target_spec()
                .trim_start_matches("TargetSpec::")
        ),
        Special::CounterTargetThenLoot => "target=AnySpellOnStack;spell=Sequence(CounterTarget,DrawCards(Controller,1),DiscardCards(Controller,1));mana=None".to_string(),
        Special::ReturnCreatureCardsThenDiscard => "target=UpToTwoCreatureCardsInOwnGraveyard;spell=Sequence(MoveAllTargets(Hand),DiscardCards(Controller,1));mana=None".to_string(),
        Special::CounterUnlessPaysGeneric { filter, generic } => format!(
            "target={};spell=CounterTargetUnlessPaysGeneric({generic});mana=None",
            filter
                .target_spec()
                .trim_start_matches("TargetSpec::")
        ),
        Special::SteelSabotage => {
            "target=ArtifactSpellOnStack;spell=CounterTarget;mode2=ReturnArtifactPermanentToOwnersHand;mana=None".to_string()
        }
        Special::PiracyCharm => "target=Creature;spell=GrantIslandwalk;mode2=PumpTarget(2,-1);mode3=DiscardCards(Target0,1);mana=None".to_string(),
        Special::CastIntoTheFire => "target=UpToTwoCreatures;spell=DamageAllTargets(1);mode2=MoveAllTargets(Exile);mana=None".to_string(),
        Special::DustToDust => "target=ExactlyTwoArtifactPermanents;spell=ExileAllArtifactTargets;mana=None".to_string(),
        Special::ThrabenCharm => "target=Creature;spell=DealDamageByControlledCreatureCount(2);mode2=DestroyEnchantment;mode3=ExileTargetPlayersGraveyards;mana=None".to_string(),
        Special::PhantomInterference => "target=None;spell=CreateToken(Spirit Token);mode2=CounterTargetUnlessPaysGeneric(2);mode3=CounterTargetUnlessPaysGeneric(2)+prelude(CreateToken(Spirit Token));spree=3,1,4;mana=None".to_string(),
        Special::ColorBlast {
            checked_color,
            filter_timing: BlastFilterTiming::Targeting,
        } => format!(
            "target={};spell=CounterTarget;mana=None",
            checked_color
                .filtered_spell_target_spec()
                .trim_start_matches("TargetSpec::")
        ),
        Special::ColorBlast {
            checked_color,
            filter_timing: BlastFilterTiming::Resolution,
        } => format!(
            "target=AnySpellOnStack;spell=CounterTargetIfColor({});mana=None",
            checked_color.symbol()
        ),
        Special::EndTheFestivities => {
            "target=None;spell=DamageOpponentAndTheirCreatures(1);mana=None".to_string()
        }
        Special::GalvanicBlast => "target=AnyTarget;spell=GalvanicBlast;mana=None".to_string(),
        Special::BurstLightning => "target=AnyTarget;spell=Conditional(WasKicked,DealDamage(4),DealDamage(2));mana=None".to_string(),
        Special::RallyAtTheHornburg => "target=None;spell=RallyAtTheHornburg;mana=None".to_string(),
        Special::RecklessImpulse => "target=None;spell=RecklessImpulse;mana=None".to_string(),
        Special::WindingWay => "target=None;spell=WindingWay;mana=None".to_string(),
        Special::LookTopSelectByTypeToHandBottomRest { look, card_type } => format!(
            "target=None;spell=LookTopSelectByTypeToHandBottomRest(Controller,{look},{card_type});mana=None"
        ),
        Special::MillThenDraw { player, mill, draw } => {
            let (target, player) = match player {
                MillPlayer::Controller => ("None", "Controller"),
                MillPlayer::Target0 => ("AnyPlayer", "Target0"),
            };
            format!("target={target};spell=MillThenDraw({player},{mill},{draw});mana=None")
        }
        Special::LookReorderMayShuffleThenDraw { look, draw } => format!(
            "target=None;spell=LookReorderMayShuffleThenDraw(Controller,{look},{draw});mana=None"
        ),
        Special::DrawThenPutHandOnLibraryTop { draw, put } => format!(
            "target=None;spell=DrawThenPutHandOnLibraryTop(Controller,{draw},{put});mana=None"
        ),
        Special::ScryThenDraw { scry, draw } => {
            format!("target=None;spell=ScryThenDraw(Controller,{scry},{draw});mana=None")
        }
        Special::DeemInferior => "target=NonlandPermanent;spell=PutObjectInOwnersLibrarySecondOrBottom(Target0);mana=None".to_string(),
        Special::UnchartedVoyage => "target=Creature;spell=Sequence(PutObjectInOwnersLibraryTopOrBottom(Target0),SurveilOne(Controller));mana=None".to_string(),
        Special::TapAndSkipNextUntap => {
            "target=Creature;spell=Sequence(TapObject(Target0),SkipNextUntap(Target0));mana=None"
                .to_string()
        }
        Special::DestroyNonlegendaryCreature => {
            "target=NonlegendaryCreature;spell=DestroyObject(Target0);mana=None".to_string()
        }
        Special::StandardProgram {
            target_spec,
            program,
        } => format!("target={target_spec};spell=Program({program});mana=None"),
        Special::DestroyCreature => {
            "target=Creature;spell=DestroyObject(Target0);mana=None".to_string()
        }
        Special::DestroyNonblackCreature => {
            "target=NonblackCreature;spell=DestroyObject(Target0);mana=None".to_string()
        }
        Special::DestroyArtifact => {
            "target=ArtifactPermanent;spell=DestroyObject(Target0);mana=None".to_string()
        }
        Special::GrantCantBeBlockedUntilEndOfTurn => {
            "target=Creature;spell=GrantKeywordTargetUntilEndOfTurn(Target0,CANT_BE_BLOCKED);mana=None".to_string()
        }
        Special::MayDiscardThenDraw { draw } => format!(
            "target=None;spell=MayPayCostThen(DiscardCards(1),DrawCards(Controller,{draw}));mana=None"
        ),
        Special::CreateTokens { token, count } => format!(
            "target=None;spell=CreateToken({token},{count});mana=None"
        ),
        Special::ReturnCreatureOrLandFromGraveyardAndGainLife { amount } => format!(
            "target=CreatureOrLandCardInGraveyard;spell=ReturnTargetToOwnersHandThenGainLife({amount});mana=None"
        ),
        Special::DamageEachCreatureWithoutSubtype {
            amount,
            excluded_subtype,
        } => format!(
            "target=None;spell=DamageEachCreatureWithoutSubtype({amount},{excluded_subtype});mana=None"
        ),
        Special::DrawThenCreateToken { draw, token } => {
            format!("target=None;spell=DrawThenCreateToken(Controller,{draw},{token});mana=None")
        }
        Special::GainPaidCostManaValueThenDraw { draw } => {
            format!("target=None;spell=GainPaidCostManaValueThenDraw(Controller,{draw});mana=None")
        }
        Special::ReturnOwnGraveyardCreatureToBattlefield => "target=CreatureCardInOwnGraveyard;spell=MoveObject(Target0,Battlefield);mana=None".to_string(),
        Special::SearchForestToHand => "target=None;spell=SearchLibraryToHand(Controller,LandWithSubtype(Forest));mana=None".to_string(),
        Special::GrimTutor => "target=None;spell=Sequence(SearchLibraryToHand(Controller,AnyCard,unrevealed),LoseLife(Controller,3));mana=None".to_string(),
        Special::RevengeOfTheRats => "target=None;spell=CreateTokensDynamic(Rat Token,Controller,ControllerGraveyardCardsWithType(Creature),tapped);mana=None".to_string(),
        Special::GrowFromTheAshes => "target=None;spell=Conditional(WasKicked,SearchLibraryCardsToDestination(Controller,BasicLand,2,battlefield_untapped),SearchLibraryCardsToDestination(Controller,BasicLand,1,battlefield_untapped));mana=None".to_string(),
        Special::AddPlusOnePlusOneAndLifelinkCounters => "target=Creature;spell=AddCounters(Target0,+1/+1=1,lifelink=1);mana=None".to_string(),
        Special::BindTheMonster => {
            "target=Creature;spell=PutSourceOntoBattlefieldAttachedToTarget(Target0);mana=None"
                .to_string()
        }
        Special::Snap => {
            "target=Creature;spell=Sequence(ReturnTargetToOwnersHand,UntapUpToLands(Controller,2));mana=None"
                .to_string()
        }
        Special::DamageCannotBePreventedThisTurn => {
            "target=None;spell=DamageCannotBePreventedThisTurn;mana=None".to_string()
        }
        Special::PrismaticStrands => "target=None;spell=PreventDamageFromChosenColorUntilEndOfTurn;mana=None".to_string(),
        Special::CleansingWildfire => "target=Land;spell=Sequence(DestroyTargetLandThenMaySearchBasicTapped(Target0),DrawCards(Controller,1));mana=None".to_string(),
        Special::Duress => "target=TargetOpponent;spell=RevealTargetHandChooseNoncreatureNonlandDiscard(Target0);mana=None".to_string(),
        Special::ToxinAnalysis => "target=Creature;spell=Sequence(GrantKeywordsTargetUntilEndOfTurn(Target0,Deathtouch|Lifelink),CreateToken(ClueToken));mana=None".to_string(),
        Special::FullBore => "target=ControlledCreature;spell=Sequence(PumpTargetUntilEndOfTurn(3,2),If(TargetWasCastForWarp(0),GrantKeywordsTargetUntilEndOfTurn(Target0,Trample|Haste)));mana=None".to_string(),
        Special::WeatherTheStorm => {
            "target=None;spell=GainLife(Controller,3);trigger=CastSelf:Storm;mana=None".to_string()
        }
        Special::MonstrousEmergence => "target=Creature;spell=DealDamageToTargetEqualToChosenCostCreaturePower;mana=None".to_string(),
        Special::BiteDown => "target=ControlledCreatureThenOpponentCreatureOrPlaneswalker;spell=CreatureTargetPowerDamage(0,1,counter=0);mana=None".to_string(),
        Special::FellingBlow => "target=ControlledCreatureThenOpponentCreature;spell=CreatureTargetPowerDamage(0,1,counter=1);mana=None".to_string(),
        Special::FleetingFlight => "target=Creature;spell=Sequence(AddCounter(Target0),GrantFlying(Target0),PreventCombatDamage(Target0));mana=None".to_string(),
        Special::JoustThrough => "target=AttackingOrBlockingCreature;spell=Sequence(Damage(Target0,3),GainLife(Controller,1));mana=None".to_string(),
        Special::NyxbornHydra => "target=None;spell=PutSourceOntoBattlefieldWithXPlusOneCounters;bestow=Creature:XGG;mana=None".to_string(),
        Special::PumpOpponentsCreatures { power, toughness } => format!(
            "target=None;spell=PumpAllUntilEndOfTurn(Creature,Opponents,{power},{toughness});mana=None"
        ),
        Special::PumpTargetPlayersCreatures { power, toughness } => format!(
            "target=AnyPlayer;spell=PumpAllUntilEndOfTurn(Creature,TargetPlayer0,{power},{toughness});mana=None"
        ),
        Special::SmashToSmithereens => "target=ArtifactPermanent;spell=Sequence[DestroyObject(Target0),DealDamageToControllerOfTarget(0,3)];mana=None".to_string(),
        // `target=Land` (not a hypothetical `LandPermanent`) matches the
        // established recipe token for `TargetSpec::Land` -- see
        // `Special::CleansingWildfire`'s own recipe two lines above, the
        // first and (until Raze) only consumer of that same target spec.
        Special::DestroyLand => "target=Land;spell=DestroyObject(Target0);mana=None".to_string(),
        Special::Program { target, recipe, mode2, .. } => match mode2 {
            Some(mode) => format!(
                "target={target};spell={recipe};mode2_target={};mode2={};mana=None",
                mode.target, mode.recipe
            ),
            None => format!("target={target};spell={recipe};mana=None"),
        },
    }
}

/// Static combat/summoning-sickness keywords, verified against each card's
/// Java source (see the increment-3 report for the exact files read).
/// Masked Meower/Sneaky Snacker (Burn) and Clockwork Percussionist/Samurai
/// Token (Rally) carry an *unconditional* static keyword this way. Goblin
/// Bushwhacker's/Goblin Tomb Raider's haste is conditional (Kicker-gated,
/// or "as long as you control an artifact") and temporary/derived, so it is
/// deliberately NOT here -- see `engine::static_self_boost_for` and
/// `EffectOp::PumpControlled`'s `grant_haste` instead.
fn keywords_for(card: &CardJson) -> String {
    let mut keywords = Vec::new();
    for keyword in &card.intrinsic_keywords_v1 {
        match keyword {
            IntrinsicKeywordJsonV1::Reach => keywords.push("Keywords::REACH"),
        }
    }
    if card
        .mechanics
        .iter()
        .any(|mechanic| mechanic == "indestructible")
    {
        keywords.push("Keywords::INDESTRUCTIBLE");
    }
    if card.mechanics.iter().any(|mechanic| mechanic == "defender") {
        keywords.push("Keywords::DEFENDER");
    }
    match card.name.as_str() {
        "Alesha, Who Laughs at Fate" => keywords.push("Keywords::FIRST_STRIKE"),
        "Flamewake Phoenix" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::HASTE");
        }
        "Niv-Mizzet, Visionary" | "Curator of Destinies" => keywords.push("Keywords::FLYING"),
        "Lathril, Blade of the Elves" => keywords.push("Keywords::MENACE"),
        "Herald of Eternal Dawn"
            if cfg!(all(
                feature = "limited-fdn-fixtures",
                not(feature = "standard-magezero-fixtures")
            )) =>
        {
            keywords.push("Keywords::FLASH");
            keywords.push("Keywords::FLYING");
        }
        "Bloodthirsty Conqueror"
            if cfg!(all(
                feature = "limited-fdn-fixtures",
                not(feature = "standard-magezero-fixtures")
            )) =>
        {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::DEATHTOUCH");
        }
        "Faerie Dreamthief" => keywords.push("Keywords::FLYING"),
        "Surrak, Elusive Hunter" | "Etali, Primal Conqueror" | "Ashroot Animist" => {
            keywords.push("Keywords::TRAMPLE")
        }
        "Preacher of the Schism" | "Gutless Plunderer" | "Perforating Artist" => {
            keywords.push("Keywords::DEATHTOUCH")
        }
        "Vampire Token" => keywords.push("Keywords::LIFELINK"),
        "Knight Vigilance Token" | "Drake Hatcher" => keywords.push("Keywords::VIGILANCE"),
        "Drake Token" => keywords.push("Keywords::FLYING"),
        "Mosswood Dreadknight" => keywords.push("Keywords::TRAMPLE"),
        "Tishana's Tidebinder" => keywords.push("Keywords::FLASH"),
        "Brightglass Gearhulk" => {
            keywords.push("Keywords::FIRST_STRIKE");
            keywords.push("Keywords::TRAMPLE");
        }
        "Floodpits Drowner" => {
            keywords.push("Keywords::FLASH");
            keywords.push("Keywords::VIGILANCE");
        }
        "Glissa Sunslayer" => {
            keywords.push("Keywords::FIRST_STRIKE");
            keywords.push("Keywords::DEATHTOUCH");
        }
        "Zoraline, Cosmos Caller" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::VIGILANCE");
        }
        "Gingerbrute" => keywords.push("Keywords::HASTE"),
        "Spyglass Siren" => keywords.push("Keywords::FLYING"),
        "Sheoldred, the Apocalypse" => keywords.push("Keywords::DEATHTOUCH"),
        "Masked Meower" | "Clockwork Percussionist" => keywords.push("Keywords::HASTE"),
        "Balmor, Battlemage Captain"
        | "Mocking Sprite"
        | "Firespitter Whelp"
        | "Sneaky Snacker"
        | "Healer's Hawk"
        | "Spectral Sailor"
        | "Dazzling Angel"
        | "Clinquant Skymage"
        | "Youthful Valkyrie"
        | "Exemplar of Light"
        | "Strix Lookout"
        | "Mischievous Mystic"
        | "Faerie Token"
        | "Bird Illusion Token"
        | "Faerie Miscreant"
        | "Faerie Seer"
        | "Faerie Macabre"
        | "Harrier Strix"
        | "Refurbished Familiar"
        | "Sagu Wildling"
        | "Squadron Hawk"
        | "Empyrean Eagle"
        | "Balustrade Spy"
        | "Spellstutter Sprite"
        | "Glint Hawk"
        | "Fang Dragon"
        | "Shivan Dragon"
        | "Vanguard Seraph"
        | "Vampire Soulcaller"
        | "Billowing Shriekmass"
        | "Dreadwing Scavenger"
        | "Arbiter of Woe"
        | "High-Society Hunter"
        | "Skyship Buccaneer" => keywords.push("Keywords::FLYING"),
        "Generous Ent"
        | "Writhing Chrysalis"
        | "Vitu-Ghazi Inspector"
        | "Webweaver Changeling"
        | "Dwynen, Gilt-Leaf Daen" => keywords.push("Keywords::REACH"),
        "Spinewoods Paladin"
        | "Avenging Hunter"
        | "Beast-Kin Ranger"
        | "Mossborn Hydra"
        | "Koma, World-Eater"
        | "Ghalta, Primal Hunger" => keywords.push("Keywords::TRAMPLE"),
        "Outlaw Medic"
        | "Sacred Cat"
        | "Sacred Cat Embalmed Token"
        | "Guarded Heir"
        | "Felidar Savior"
        | "Sun-Blessed Healer"
        | "Elenda, Saint of Dusk" => keywords.push("Keywords::LIFELINK"),
        "Guardian of the Guildpact" => keywords.push("Keywords::PROTECTION_FROM_MONOCOLORED"),
        "Progenitus" => keywords.push("Keywords::PROTECTION_FROM_EVERYTHING"),
        "Brazen Scourge" | "Fanatical Firebrand" | "Ruby, Daring Tracker" => {
            keywords.push("Keywords::HASTE")
        }
        "Samurai Token" | "Apothecary Stomper" | "Armasaur Guide" => {
            keywords.push("Keywords::VIGILANCE")
        }
        "Dragon Token" | "Dragon 5/5 Token" => keywords.push("Keywords::FLYING"),
        "Resolute Reinforcements" | "Twinblade Blessing" | "Ambush Wolf" => {
            keywords.push("Keywords::FLASH")
        }
        "Mischievous Pup" | "Brineborn Cutthroat" => keywords.push("Keywords::FLASH"),
        "High Fae Trickster" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::FLASH");
        }
        "Sire of Seven Deaths" => {
            keywords.extend([
                "Keywords::FIRST_STRIKE",
                "Keywords::VIGILANCE",
                "Keywords::MENACE",
                "Keywords::TRAMPLE",
                "Keywords::REACH",
                "Keywords::LIFELINK",
            ]);
        }
        "Twinflame Tyrant" => keywords.push("Keywords::FLYING"),
        "Elfsworn Giant" => keywords.push("Keywords::REACH"),
        "Eager Trufflesnout" => keywords.push("Keywords::TRAMPLE"),
        _ => {}
    }
    if card.name == "Nyxborn Hydra" {
        keywords.push("Keywords::REACH");
        keywords.push("Keywords::TRAMPLE");
    }
    if card.name == "Strix Lookout" {
        keywords.push("Keywords::VIGILANCE");
    }
    if card.name == "Skeleton Token" {
        keywords.push("Keywords::MENACE");
    }
    if matches!(
        card.name.as_str(),
        "Humbling Elder" | "Saiba Cryptomancer" | "Spellstutter Sprite"
    ) {
        keywords.push("Keywords::FLASH");
    }
    if card.name == "Saiba Cryptomancer" {
        keywords.push("Keywords::HEXPROOF");
    }
    if card.name == "Healer's Hawk" {
        keywords.push("Keywords::LIFELINK");
    }
    if matches!(
        card.name.as_str(),
        "Cathar Commando" | "Spectral Sailor" | "Celestial Armor" | "Embercleave"
    ) {
        keywords.push("Keywords::FLASH");
    }
    // FDN keyword-only creatures, in printed keyword order.
    match card.name.as_str() {
        "Serra Angel" | "Giada, Font of Hope" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::VIGILANCE");
        }
        "Drakuseth, Maw of Flames" => keywords.push("Keywords::FLYING"),
        "Swiftblade Vindicator" => {
            keywords.push("Keywords::DOUBLE_STRIKE");
            keywords.push("Keywords::VIGILANCE");
            keywords.push("Keywords::TRAMPLE");
        }
        "Vampire Nighthawk" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::DEATHTOUCH");
            keywords.push("Keywords::LIFELINK");
        }
        "Icewind Elemental" | "Insect Token" | "Angel of Finality" | "Rune-Scarred Demon" => {
            keywords.push("Keywords::FLYING")
        }
        "Elementalist Adept" => keywords.push("Keywords::FLASH"),
        "Crypt Feaster" => keywords.push("Keywords::MENACE"),
        "Prideful Parent" => keywords.push("Keywords::VIGILANCE"),
        _ => {}
    }
    // MageZero Standard family G, in printed keyword order.
    match card.name.as_str() {
        "Sentinel of the Nameless City" | "Sharp-Eyed Rookie" => {
            keywords.push("Keywords::VIGILANCE")
        }
        "Deep-Cavern Bat" => {
            keywords.push("Keywords::FLYING");
            keywords.push("Keywords::LIFELINK");
        }
        "Unstoppable Slasher" => keywords.push("Keywords::DEATHTOUCH"),
        "Extraction Specialist" => keywords.push("Keywords::LIFELINK"),
        "Adeline, Resplendent Cathar" => keywords.push("Keywords::VIGILANCE"),
        "Bloodletter of Aclazotz" | "Haughty Djinn" => keywords.push("Keywords::FLYING"),
        "Thalia, Guardian of Thraben" => keywords.push("Keywords::FIRST_STRIKE"),
        "Hullbreaker Horror" => keywords.push("Keywords::FLASH"),
        _ => {}
    }
    if card.name == "Treetop Snarespinner" {
        keywords.push("Keywords::REACH");
        keywords.push("Keywords::DEATHTOUCH");
    }
    keywords.extend_from_slice(standard_keywords_for(&card.name));
    if card.name == "Phyrexian Mite Token" {
        keywords.push("Keywords::TOXIC_1");
    }
    keywords.extend(build_standard_v1::keywords_for(&card.name));
    keywords.extend(build_eternal_p2c_v1::keywords_for(&card.name));
    #[cfg(feature = "popular-202612-fixtures")]
    keywords.extend(build_popular_w07_v1::keywords_for(&card.name));
    #[cfg(feature = "popular-202612-fixtures")]
    keywords.extend(build_popular_w03_v1::keywords_for(&card.name));
    #[cfg(feature = "popular-202612-fixtures")]
    keywords.extend(build_popular_w08_v1::keywords_for(&card.name));
    #[cfg(feature = "popular-202612-fixtures")]
    keywords.extend(build_popular_w01_v1::keywords_for(&card.name));
    if keywords.is_empty() {
        "Keywords::NONE".to_string()
    } else if keywords.len() == 1 {
        keywords[0].to_string()
    } else {
        format!(
            "Keywords({})",
            keywords
                .iter()
                .map(|keyword| format!("{keyword}.0"))
                .collect::<Vec<_>>()
                .join(" | ")
        )
    }
}

/// Printed evergreen keywords of MageZero Standard cards, in printed order.
/// Names are disjoint from the Pauper and FDN tables above.
fn standard_keywords_for(name: &str) -> &'static [&'static str] {
    match name {
        "Halana and Alena, Partners" => &["Keywords::FIRST_STRIKE", "Keywords::REACH"],
        "Shanna, Purifying Blade" => &["Keywords::LIFELINK"],
        "Ertai Resurrected" => &["Keywords::FLASH"],
        "Skrelv, Defector Mite" => &["Keywords::TOXIC_1"],
        "Tersa Lightshatter" | "Emberheart Challenger" => &["Keywords::HASTE"],
        "Burnout Bashtronaut" => &["Keywords::MENACE"],
        "Nova Hellkite" => &["Keywords::FLYING", "Keywords::HASTE"],
        "Sphinx of Forgotten Lore" => &["Keywords::FLASH", "Keywords::FLYING"],
        "Aloe Alchemist" | "Quilled Greatwurm" => &["Keywords::TRAMPLE"],
        "Axebane Ferox" => &["Keywords::DEATHTOUCH", "Keywords::HASTE"],
        "Chrome Host Seedshark" => &["Keywords::FLYING"],
        "Monastery Swiftspear" => &["Keywords::HASTE"],
        "Slickshot Show-Off" => &["Keywords::FLYING", "Keywords::HASTE"],
        "Bat Token" => &["Keywords::FLYING"],
        "Ruin-Lurker Bat" => &["Keywords::FLYING", "Keywords::LIFELINK"],
        "White Insect Token" => &["Keywords::FLYING"],
        "Spirit Token" | "Kykar Spirit Token" | "Kykar, Zephyr Awakener" => &["Keywords::FLYING"],
        "Enduring Curiosity" => &["Keywords::FLASH"],
        "Enduring Innocence" => &["Keywords::LIFELINK"],
        "Pawpatch Recruit" | "Pawpatch Recruit Offspring Token" => &["Keywords::TRAMPLE"],
        "Darkstar Augur" | "Darkstar Augur Offspring Token" => &["Keywords::FLYING"],
        _ => &[],
    }
}

/// Whether the registry describes an activated mana ability rather than
/// one-shot production such as Burning-Tree Emissary's ETB trigger. Richer
/// activated costs are carried by `mana_ability_def_for`; ordinary sources
/// continue to use the legacy tap-and-add-one substrate.
fn has_activated_mana_ability(card: &CardJson) -> bool {
    card.mechanics
        .iter()
        .any(|mechanic| mechanic == "mana_ability")
        // Burning-Tree Emissary's produced mana belongs to its ETB trigger,
        // not an activated mana ability. Other permanents can legitimately
        // have both an ETB trigger and a printed mana ability.
        && card.name != "Burning-Tree Emissary"
}

/// Fixed colors of the primary printed mana ability. Chosen-color Gates
/// expose only their fixed white/blue option here; the chosen option is
/// materialized from object state. Heap Gate's paid any-color ability is an
/// additional rich definition, leaving its free colorless ability primary.
fn primary_mana_ability_colors(card: &CardJson) -> Vec<&str> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(colors) = build_popular_w05_v1::primary_mana_ability_colors(&card.name) {
        return colors;
    }
    match card.name.as_str() {
        // One action identifies the whole simultaneous bundle, not a color choice.
        "Bloom Tender" => vec!["G"],
        "Citadel Gate" => vec!["W"],
        "Sea Gate" => vec!["U"],
        "Heap Gate" => vec!["C"],
        // Planar Nexus and Talon Gates of Madara: Heap Gate's shape.
        "Planar Nexus" | "Talon Gates of Madara" => vec!["C"],
        // Conduit Pylons' free printed ability is colorless-only; its paid
        // any-color ability is the additional rich definition below, same
        // shape as Heap Gate.
        "Conduit Pylons" => vec!["C"],
        // Barrels of Blasting Jelly's only printed mana ability is the
        // tapless, once-per-turn additional definition below. An empty
        // primary color list excludes it from
        // `is_automatic_payment_mana_source`, matching a card whose sole
        // mana ability the automatic payment planner must never assume is
        // always available.
        "Barrels of Blasting Jelly" => vec![],
        // Giant's Boulder's only mana ability is its paid any-color one
        // below, never an automatic payment source. The same holds for
        // Prophetic Prism and Energy Refractor.
        "Giant's Boulder" | "Prophetic Prism" | "Energy Refractor" => vec![],
        // Dimir Aqueduct's one action identifies the whole {U}{B} bundle.
        "Dimir Aqueduct" => vec!["U"],
        // Vivi Ornitier's one action opens its {U}/{R} split choice.
        "Vivi Ornitier" => vec!["U"],
        name if build_eternal_e6b_v1::primary_mana_ability_colors(name).is_some() => {
            build_eternal_e6b_v1::primary_mana_ability_colors(name).unwrap_or_default()
        }
        _ if standard_lands::overrides_primary_mana(&card.name) => {
            standard_lands::primary_mana_ability_colors(&card.name)
        }
        _ => card.produces_mana.iter().map(String::as_str).collect(),
    }
}

fn mana_ability_includes_chosen_color(name: &str) -> bool {
    matches!(name, "Citadel Gate" | "Sea Gate")
        || build_eternal_e6b_v1::mana_ability_includes_chosen_color(name)
        || (cfg!(all(
            feature = "limited-fdn-fixtures",
            not(feature = "standard-magezero-fixtures")
        )) && name == "Heraldic Banner")
}

fn as_enters_color_choice_v1(name: &str) -> &'static str {
    if cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) && name == "Heraldic Banner"
    {
        "Some(AsEntersColorChoiceDefV1::AnyWubrg)"
    } else {
        "None"
    }
}
fn damage_replacement_v1(name: &str) -> &'static str {
    if cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) && name == "Twinflame Tyrant"
    {
        "Some(DamageReplacementDefV1::DoubleControlledSourceToOpponent)"
    } else {
        "None"
    }
}

fn chosen_color_creature_boost_v1(name: &str) -> &'static str {
    if as_enters_color_choice_v1(name) != "None" {
        "Some(ChosenColorCreatureBoostDefV1 { power: 1, toughness: 0 })"
    } else {
        "None"
    }
}

/// Source preparation only: Elenda remains absent from the registry until its
/// separate instant-source targeting contract has a complete executable recipe.
fn starting_life_self_bonuses_v1(name: &str) -> &'static str {
    if cfg!(all(
        feature = "limited-fdn-fixtures",
        not(feature = "standard-magezero-fixtures")
    )) && name == "Elenda, Saint of Dusk"
    {
        "&[StartingLifeSelfBonusDefV1 { minimum_above_start: 1, power: 1, toughness: 1, keywords: Keywords::MENACE }, StartingLifeSelfBonusDefV1 { minimum_above_start: 10, power: 5, toughness: 5, keywords: Keywords::NONE }]"
    } else {
        "&[]"
    }
}

fn source_type_hexproof_v1(name: &str) -> &'static str {
    if starting_life_self_bonuses_v1(name) != "&[]" {
        "Some(SourceTypeHexproofDefV1::Instants)"
    } else {
        "None"
    }
}

fn as_enters_choose_color_other_than(name: &str) -> &'static str {
    match name {
        "Citadel Gate" => "Some(ManaColor::W)",
        "Sea Gate" => "Some(ManaColor::U)",
        _ => build_eternal_e6b_v1::as_enters_choose_color_other_than(name),
    }
}

fn additional_mana_abilities_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        if let Some(abilities) = build_popular_w05_v1::additional_mana_abilities(name) {
            return abilities;
        }
        let abilities = build_popular_w02_v1::additional_mana_abilities_for(name);
        if !abilities.is_empty() {
            return abilities.to_owned();
        }
    }
    if let Some(src) = standard_lands::additional_mana_abilities(name) {
        return src;
    }
    match name {
        "Heap Gate" => "&[AdditionalManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], mana_cost: Cost { pips: &[], generic: 1, x_count: 0 }, ability: ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None } }]",
        // Conduit Pylons' "{1}, {T}: Add one mana of any color" is Heap
        // Gate's paid any-color ability verbatim.
        "Conduit Pylons" => "&[AdditionalManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], mana_cost: Cost { pips: &[], generic: 1, x_count: 0 }, ability: ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None } }]",
        // Giant's Boulder's "{1}, {T}: Add one mana of any color."
        "Giant's Boulder" => "&[AdditionalManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], mana_cost: Cost { pips: &[], generic: 1, x_count: 0 }, ability: ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None } }]",
        // Barrels of Blasting Jelly's "{1}: Add one mana of any color.
        // Activate only once each turn." has no tap symbol at all
        // (`ManaAbilityCostDef::None`); the per-turn cap reuses Wall of
        // Roots' existing `max_activations_per_turn` enforcement.
        "Barrels of Blasting Jelly" => "&[AdditionalManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], mana_cost: Cost { pips: &[], generic: 1, x_count: 0 }, ability: ManaAbilityDef { cost: ManaAbilityCostDef::None, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: Some(1) } }]",
        _ => build_eternal_e5a_v1::additional_mana_abilities_for(name)
            .unwrap_or_else(|| build_eternal_e5b_v1::additional_mana_abilities_for(name)),
    }
    .to_string()
}

fn object_name_for(name: &str) -> &str {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w04_v1::object_name_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w08_v1::object_name_for(name) {
        return value;
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w03_v1::object_name_for(name) {
        return value;
    }
    match name {
        "Nameless Creature Copy Token" | "Nameless Metamorph Copy" => "",
        "Ajani Cat Token" => "Cat Token",
        "Kykar Spirit Token" => "Spirit Token",
        "Dragon 5/5 Token" => "Dragon Token",
        "Monster Role Token" => "Monster",
        "Sacred Cat Embalmed Token" => "Sacred Cat",
        "Homunculus Horde Token" => "Homunculus Horde",
        "Iridescent Vinelasher Offspring Token" => "Iridescent Vinelasher",
        "Darkstar Augur Offspring Token" => "Darkstar Augur",
        "Pawpatch Recruit Offspring Token" => "Pawpatch Recruit",
        "Manifold Mouse Offspring Token" => "Manifold Mouse",
        "Koma's Coil Token" => "Koma's Coil",
        "Scion of the Deep Token" => "Scion of the Deep",
        "Knight Vigilance Token" => "Knight Token",
        "Blue Thopter Token" => "Thopter Token",
        "Green Cat Token" => "Cat Token",
        "Moloid Token" => "Moloid",
        "Green Wurm Token" => "Wurm Token",
        "Green Elemental Token" => "Elemental Token",
        // Vintage Cube wave C5a: the printed names of its tokens.
        "Baloth Beast Token" => "Beast Token",
        "Gingerbrute Token" => "Gingerbrute",
        "Fanatic of Rhonas Eternalized Token" => "Fanatic of Rhonas",
        // Vintage Cube waves C8b/C8c/C9c: printed names of their tokens.
        "Green Insect Token" => "Insect Token",
        "Wan Shi Tong Spirit Token" => "Spirit Token",
        "Black Green Insect Token" => "Insect Token",
        _ => build_standard_v1::object_name_for(name)
            .or_else(|| build_eternal_lurrus_v1::object_name_for(name))
            .unwrap_or(name),
    }
}

fn transform_face_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w03_v1::transform_face_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w05_v1::transform_face_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "The Modern Age" => "Some(TransformFaceDef { name: \"Vector Glider\", types: &[CardType::Enchantment, CardType::Creature], subtypes: &[Subtype::Spirit], colors: &[ManaColor::U], power: Some(2), toughness: Some(3), keywords: Keywords::FLYING })",
        "Delver of Secrets" => "Some(TransformFaceDef { name: \"Insectile Aberration\", types: &[CardType::Creature], subtypes: &[Subtype::Human, Subtype::Insect], colors: &[ManaColor::U], power: Some(3), toughness: Some(2), keywords: Keywords::FLYING })",
        "Graveyard Trespasser" => "Some(TransformFaceDef { name: \"Graveyard Glutton\", types: &[CardType::Creature], subtypes: &[Subtype::Werewolf], colors: &[ManaColor::B], power: Some(4), toughness: Some(4), keywords: Keywords::NONE })",
        "Brutal Cathar" => "Some(TransformFaceDef { name: \"Moonrage Brute\", types: &[CardType::Creature], subtypes: &[Subtype::Werewolf], colors: &[ManaColor::R], power: Some(3), toughness: Some(3), keywords: Keywords::FIRST_STRIKE })",
        "Incubator Token" => "Some(TransformFaceDef { name: \"Phyrexian Token\", types: &[CardType::Artifact, CardType::Creature], subtypes: &[Subtype::Phyrexian], colors: &[], power: Some(0), toughness: Some(0), keywords: Keywords::NONE })",
        _ => match build_standard_v1::transform_face_for(name) {
            "None" => build_eternal_v1::transform_face_for(name),
            face => face,
        },
    }
}

/// The visible back-face name for a transforming card, if any. Feeds only
/// `card_id_by_visible_name`'s generated match; kept in sync by hand with
/// the `name:` field `transform_face_for` embeds for the same card (the
/// pool's transform cards are few enough that a small hand-kept table is
/// simpler than parsing the generated struct-literal string back apart).
fn transform_face_name_for(name: &str) -> Option<&'static str> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w03_v1::transform_face_name_for(name) {
        return Some(value);
    }
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w05_v1::transform_face_name_for(name) {
        return Some(value);
    }
    match name {
        "The Modern Age" => Some("Vector Glider"),
        "Delver of Secrets" => Some("Insectile Aberration"),
        "Incubator Token" => Some("Phyrexian Token"),
        "Brutal Cathar" => Some("Moonrage Brute"),
        "Graveyard Trespasser" => Some("Graveyard Glutton"),
        _ => build_standard_v1::transform_face_name_for(name)
            .or_else(|| build_eternal_v1::transform_face_name_for(name)),
    }
}

fn saga_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w03_v1::saga_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "The Modern Age" => "Some(SagaDef { chapter_effects: &[saga_chapter_modern_age_loot, saga_chapter_modern_age_loot, saga_chapter_modern_age_transform] })",
        _ => match build_standard_v1::saga_for(name) {
            "None" => build_eternal_vintage_v1::saga_for(name),
            saga => saga,
        },
    }
}

/// `CardDef::conditional_tap_yield` source text: the board-dependent amount
/// one activation of the card's primary printed mana ability adds. Verified
/// against the Mage fork at `72a08a3b`
/// (`UrzaTerrainValue.java` blob `57fa2b3f0ce2f8c8e60d68e2dfe9561e2578d71d`,
/// whose TOWER/MINE/POWER_PLANT constants carry the values 3/2/2 and whose
/// `calculate` requires one controlled permanent of each of the two *other*
/// pieces). `None` leaves the legacy one-per-tap contract untouched, which
/// is every other card in the pool.
fn conditional_tap_yield_for(name: &str) -> &'static str {
    match name {
        "Urza's Tower" => "Some(DynamicValueDef::AmountIfControllerControlsEach { required: [SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::Mine }, SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::PowerPlant }], amount_when_met: 3, amount_otherwise: 1 })",
        "Urza's Mine" => "Some(DynamicValueDef::AmountIfControllerControlsEach { required: [SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::Tower }, SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::PowerPlant }], amount_when_met: 2, amount_otherwise: 1 })",
        "Urza's Power Plant" => "Some(DynamicValueDef::AmountIfControllerControlsEach { required: [SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::Mine }, SubtypeConjunctionDef { first: Subtype::Urzas, second: Subtype::Tower }], amount_when_met: 2, amount_otherwise: 1 })",
        _ => build_eternal_vintage_v1::conditional_tap_yield_for(name),
    }
}

/// The generated `mana_ability` program function name for a card whose
/// primary mana ability has a conditional yield. Kept as its own table so
/// the generated function is emitted exactly once per such card and the
/// name is derived in one place.
fn conditional_tap_yield_program_for(name: &str) -> Option<&'static str> {
    match name {
        "Urza's Tower" => Some("mana_ability_add_urzas_tower"),
        "Urza's Mine" => Some("mana_ability_add_urzas_mine"),
        "Urza's Power Plant" => Some("mana_ability_add_urzas_power_plant"),
        _ => build_eternal_vintage_v1::conditional_tap_yield_program_for(name),
    }
}

/// Source for a single printed mana ability that is not exactly tap-and-add
/// one. The runtime interprets these definitions generically and the same
/// source fragment is included in the card-database identity below.
fn mana_ability_def_for(name: &str) -> &'static str {
    match name {
        "Bloom Tender" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::EachControlledPermanentColor, controller_damage: 0, max_activations_per_turn: None })",
        "Elves of Deep Shadow" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 1, max_activations_per_turn: None })",
        "Birchlore Rangers" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapTwoControlledPermanentsWithSubtypeV1(Subtype::Elf), amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None })",
        "Lotus Petal" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::SacrificeSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None })",
        "Overgrown Battlement" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::ControlledCreaturesWithKeyword(Keywords::DEFENDER), controller_damage: 0, max_activations_per_turn: None })",
        "Priest of Titania" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Dynamic(DynamicValueDef::BattlefieldPermanentsWithSubtype(Subtype::Elf)), controller_damage: 0, max_activations_per_turn: None })",
        "Elvish Archdruid" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelf, amount: ManaAbilityAmountDef::Dynamic(DynamicValueDef::ControlledPermanentsWithSubtype(Subtype::Elf)), controller_damage: 0, max_activations_per_turn: None })",
        "Saruli Caretaker" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapSelfAndOtherUntappedControlledCreature, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None })",
        "Tinder Wall" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::SacrificeSelf, amount: ManaAbilityAmountDef::Fixed(2), controller_damage: 0, max_activations_per_turn: None })",
        "Wall of Roots" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::PutMinus0Minus1CounterOnSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: Some(1) })",
        "Treasure Token" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::TapAndSacrificeSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None })",
        "Eldrazi Spawn Token" => "Some(ManaAbilityDef { cost: ManaAbilityCostDef::SacrificeSelf, amount: ManaAbilityAmountDef::Fixed(1), controller_damage: 0, max_activations_per_turn: None })",
        _ => build_eternal_v1::mana_ability_def_for(name),
    }
}

fn enters_battlefield_tapped(card: &CardJson) -> bool {
    card.mechanics
        .iter()
        .any(|mechanic| mechanic == "enters_tapped")
        && !matches!(card.name.as_str(), "Gingerbread Cabin" | "Sneaky Snacker")
}

fn enters_battlefield_tapped_unless_for(name: &str) -> &'static str {
    match name {
        "Gingerbread Cabin" => "Some(EntersBattlefieldTappedUnlessDef { controller_controls_other_subtype: Subtype::Forest, minimum_count: 3 })",
        // Eternal catalog: "This land enters tapped unless you control a
        // Mountain."
        "Arena of Glory" => "Some(EntersBattlefieldTappedUnlessDef { controller_controls_other_subtype: Subtype::Mountain, minimum_count: 1 })",
        _ => build_eternal_e6b_v1::enters_battlefield_tapped_unless_for(name),
    }
}

/// `Some` Kicker cost source text (`CardDef::kicker_cost`), verified against
/// Java (`KickerAbility`). Only Goblin Bushwhacker has one this increment
/// ("Kicker {R}").
fn kicker_cost_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(cost) = build_popular_w06_v1::kicker_cost_for(name) {
        return cost_src(cost);
    }
    match name {
        "Divine Resilience" => cost_src("{2}{W}"),
        "Goblin Bushwhacker" => cost_src("{R}"),
        "Thornscape Battlemage" => cost_src("{R}"),
        // Offspring {2} reuses kicker's optional additional cost.
        "Iridescent Vinelasher" => cost_src("{2}"),
        "Darkstar Augur" => cost_src("{B}"),
        "Pawpatch Recruit" | "Manifold Mouse" => cost_src("{2}"),
        "Gnarlid Colony" => cost_src("{2}{G}"),
        "Sun-Blessed Healer" => cost_src("{1}{W}"),
        "Burst Lightning" => cost_src("{4}"),
        "Tear Asunder" => cost_src("{1}{B}"),
        "Grow from the Ashes" => cost_src("{2}"),
        "Gatekeeper of Malakir" => cost_src("{B}"),
        _ => build_eternal_lurrus_v1::kicker_cost_for(name)
            .map_or_else(|| "None".to_string(), cost_src),
    }
}

fn enters_with_plus_one_counters_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w03_v1::enters_with_plus_one_counters_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Gnarlid Colony" => "Some(EntersWithPlusOneCountersDef { count: 2, if_kicked: true })",
        "Mossborn Hydra" => "Some(EntersWithPlusOneCountersDef { count: 1, if_kicked: false })",
        _ => "None",
    }
}

fn controlled_creature_grant_for(name: &str) -> &'static str {
    if cfg!(feature = "standard-magezero-fixtures") || !cfg!(feature = "limited-fdn-fixtures") {
        return "None";
    }
    match name {
        "Akroma's Memorial" => {
            "Some(ControlledCreatureGrantDef { keywords: Keywords(61), protection_color_mask: 12 })"
        }
        _ => "None",
    }
}
fn controlled_counter_keyword_for(name: &str) -> &'static str {
    match name {
        "Gnarlid Colony" => "Some(Keywords::TRAMPLE)",
        "Inspiring Paladin" => "Some(Keywords::FIRST_STRIKE)",
        _ => "None",
    }
}

fn game_outcome_protection_for(name: &str) -> &'static str {
    if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some()
        && !standard_magezero_fixtures()
        && name == "Herald of Eternal Dawn"
    {
        "Some(GameOutcomeProtectionDefV1::ControllerCannotLoseAndOpponentsCannotWin)"
    } else {
        "None"
    }
}

/// `Some` alternative cost source text (`CardDef::alt_cost`), verified
/// against Java. Fireblast and Land Grant's alternative costs are always
/// offerable (`AltCostCondition::Always`); Snuff Out is the first consumer
/// whose alternative cost is conditioned on the caster's own battlefield
/// ("If you control a Swamp, you may pay 4 life rather than pay Snuff
/// Out's mana cost.").
fn alt_cost_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w07_v1::alt_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w04_v1::alt_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w03_v1::alt_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::alt_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w01_v1::alt_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Blasphemous Edict" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::B)], generic: 0, x_count: 0 })], condition: AltCostCondition::BattlefieldCreatureCountAtLeast(13) })",
        "Flourishing Bloom-Kin" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips:&[], generic:3, x_count:0 })], condition:AltCostCondition::DisguiseFromHand })",
        "Fireblast" => "Some(AltCostDef { components: &[CostComponent::SacrificeControlled { count: 2, filter: PermanentFilter::WithSubtypeV1(Subtype::Mountain) }], condition: AltCostCondition::Always })",
        "Land Grant" => "Some(AltCostDef { components: &[CostComponent::RevealHandIfNoCardsWithType(CardType::Land)], condition: AltCostCondition::Always })",
        "Snuff Out" => "Some(AltCostDef { components: &[CostComponent::PayLife(4)], condition: AltCostCondition::ControlsPermanentWithSubtype(Subtype::Swamp) })",
        "Knight-Errant of Eos" => "Some(AltCostDef { components: &[CostComponent::ConvokeMana(Cost { pips: &[Pip::Colored(ManaColor::W)], generic: 4, x_count: 0 })], condition: AltCostCondition::Always })",
        "Overlord of the Mistmoors" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::W), Pip::Colored(ManaColor::W)], generic: 2, x_count: 0 })], condition: AltCostCondition::ImpendingFromHand { time_counters: 4 } })",
        "Nova Hellkite" => "Some(AltCostDef { components: &[CostComponent::Mana(Cost { pips: &[Pip::Colored(ManaColor::R)], generic: 2, x_count: 0 })], condition: AltCostCondition::WarpFromHand })",
        _ => match build_standard_v1::alt_cost_for(name) {
            "None" => match build_eternal_s1d_v1::alt_cost_for(name) {
                "None" => build_eternal_v1::alt_cost_for(name),
                alt => alt,
            },
            alt => alt,
        },
    }
}

/// `Some` mandatory additional cost text (`CardDef::additional_cost`).
/// Only Grab the Prize has one this increment ("As an additional cost to
/// cast this spell, discard a card.").
fn additional_cost_for(name: &str) -> &'static str {
    match name {
        "Eaten Alive" if cfg!(all(feature="limited-fdn-fixtures",not(feature="standard-magezero-fixtures"))) => "Some(crate::eaten_alive_v1::ADDITIONAL)",
        "Grab the Prize" | "Thrill of Possibility" | "Big Score" => "Some(&[CostComponent::DiscardCards(1)])",
        "Arbiter of Woe" => "Some(&[CostComponent::SacrificeControlled { count: 1, filter: PermanentFilter::Creature }])",
        "Fanatical Offering" | "Reckoner's Bargain" | "Eviscerator's Insight" => {
            "Some(&[CostComponent::SacrificeControlled { count: 1, filter: PermanentFilter::ArtifactOrCreature }])"
        }
        "Monstrous Emergence" => {
            "Some(&[CostComponent::ChooseControlledCreatureOrRevealCreatureCardFromHand])"
        }
        "Raze" => {
            "Some(&[CostComponent::SacrificeControlled { count: 1, filter: PermanentFilter::Land }])"
        }
        _ => match build_standard_v1::additional_cost_for(name) {
            "None" => build_eternal_vintage_v1::additional_cost_for(name),
            cost => cost,
        },
    }
}

fn bestow_for(name: &str) -> String {
    match name {
        "Nyxborn Hydra" => {
            let (pips, generic, x_count) = parse_cost("{X}{G}{G}");
            format!(
                "Some(BestowDef {{ cost: Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }}, target_spec: TargetSpec::Creature }})",
                pips.join(", ")
            )
        }
        _ => build_eternal_c8b_v1::bestow_for(name),
    }
}

/// `Some` ordered flashback-cost definition, verified against Java. Faithless
/// Looting ("Flashback {2}{R}") pays mana; Lava Dart ("Flashback --
/// Sacrifice a Mountain.") sacrifices a land; Deep Analysis pays `{1}{U}`
/// followed by 3 life. All three use the same composable `CostComponent`
/// substrate as alternative, additional, and activated-ability costs.
fn flashback_for(name: &str) -> String {
    match name {
        "Electroduplicate" => {
            let (pips,generic,x_count)=parse_cost("{2}{R}{R}");
            format!("Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",pips.join(", "))
        }
        "Bulk Up" => {
            let (pips, generic, x_count) = parse_cost("{4}{R}{R}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Faithless Looting" => {
            let (pips, generic, x_count) = parse_cost("{2}{R}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Lava Dart" => {
            "Some(FlashbackDef { cost: &[CostComponent::SacrificeControlled { count: 1, filter: PermanentFilter::WithSubtypeV1(Subtype::Mountain) }] })".to_string()
        }
        "Deep Analysis" => {
            let (pips, generic, x_count) = parse_cost("{1}{U}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }}), CostComponent::PayLife(3)] }})",
                pips.join(", ")
            )
        }
        "Revenge of the Rats" => {
            let (pips, generic, x_count) = parse_cost("{2}{B}{B}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Memory Deluge" | "Inspiration from Beyond" => {
            let (pips, generic, x_count) = parse_cost("{5}{U}{U}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Think Twice" => {
            let (pips, generic, x_count) = parse_cost("{2}{U}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Self-Reflection" => {
            let (pips, generic, x_count) = parse_cost("{3}{U}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Eviscerator's Insight" => {
            let (pips, generic, x_count) = parse_cost("{4}{B}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Dread Return" => "Some(FlashbackDef { cost: &[CostComponent::SacrificeControlled { count: 3, filter: PermanentFilter::Creature }] })".to_string(),
        "Plunder the Trollshaws" => build_eternal_v1::flashback_for(name),
        "Flaring Pain" => {
            let (pips, generic, x_count) = parse_cost("{R}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Prismatic Strands" => "Some(FlashbackDef { cost: &[CostComponent::TapUntappedControlledPermanent(PermanentFilterDef::CreatureWithColor(ManaColor::W))] })".to_string(),
        "Ancient Grudge" => {
            let (pips, generic, x_count) = parse_cost("{G}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Artful Dodge" => {
            let (pips, generic, x_count) = parse_cost("{U}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})] }})",
                pips.join(", ")
            )
        }
        "Acorn Harvest" => {
            let (pips, generic, x_count) = parse_cost("{1}{G}");
            format!(
                "Some(FlashbackDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }}), CostComponent::PayLife(3)] }})",
                pips.join(", ")
            )
        }
        _ => build_eternal_p2c_v1::flashback_for(name),
    }
}

/// `Some` ordered escape-cost definition. Sleep of the Dead pays `{2}{U}`
/// and exiles three other cards from its owner's graveyard. The source is
/// excluded by the shared cast-cost candidate contract, not by a card-name
/// branch in the engine.
fn escape_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::escape_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w01_v1::escape_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Sleep of the Dead" => {
            let (pips, generic, x_count) = parse_cost("{2}{U}");
            format!(
                "Some(EscapeDef {{ cost: &[CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }}), CostComponent::ExileOtherCardsFromOwnGraveyard(3)] }})",
                pips.join(", ")
            )
        }
        _ => {
            let s1d = build_eternal_s1d_v1::escape_for(name);
            if s1d == "None" {
                build_eternal_v1::escape_for(name)
            } else {
                s1d
            }
        }
    }
}

/// Non-mana activated abilities, verified against Java. Masked Meower
/// ("Discard a card, Sacrifice this creature: Draw a card.") and the Blood
/// token ("{1}, {T}, Discard a card, Sacrifice this artifact: Draw a
/// card.") both reduce to "discard/sacrifice/[cost]: draw a card", so both
/// share `ability_effect_draw_one`. Experimental Synthesizer's ("{2}{R},
/// Sacrifice Experimental Synthesizer: Create a 2/2 white Samurai creature
/// token with vigilance. Activate only as a sorcery.") is Rally's only
/// activated ability and the only one so far with `sorcery_speed_only:
/// true` -- see that field's doc in `card_def.rs`. Lorien Revealed adds the
/// hand-zone Islandcycling `{1}` shape: pay mana, discard the exact source,
/// then resolve the reusable typed library search.
fn activated_ability_recipes_for(name: &str) -> &'static [ActivatedAbilityRecipe] {
    #[cfg(feature = "popular-202612-fixtures")]
    for lookup in [
        build_popular_w02_v1::activated_ability_recipes_for,
        build_popular_w07_v1::activated_ability_recipes_for,
        build_popular_w04_v1::activated_ability_recipes_for,
        build_popular_w08_v1::activated_ability_recipes_for,
        build_popular_w03_v1::activated_ability_recipes_for,
        build_popular_w05_v1::activated_ability_recipes_for,
        build_popular_w01_v1::activated_ability_recipes_for,
        build_popular_w09_v1::activated_ability_recipes_for,
        build_popular_w10_v1::activated_ability_recipes_for,
    ] {
        let recipe = lookup(name);
        if !recipe.is_empty() {
            return recipe;
        }
    }
    if let Some(recipes) = standard_lands::activated_ability_recipes(name) {
        return recipes;
    }
    match name {
        "Liliana, Dreadhorde General" => &[
            ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Loyalty(1)], effect:AbilityEffectRecipe::StandardProgram("crate::effect::liliana_dreadhorde_v1::zombie"), activation_zone:"Battlefield", sorcery_speed_only:true, target_spec:"None", activation_target_filter:"TargetSpecOnly", max_activations_per_turn:None },
            ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Loyalty(-4)], effect:AbilityEffectRecipe::StandardProgram("crate::effect::liliana_dreadhorde_v1::sacrifice_two"), activation_zone:"Battlefield", sorcery_speed_only:true, target_spec:"None", activation_target_filter:"TargetSpecOnly", max_activations_per_turn:None },
            ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Loyalty(-9)], effect:AbilityEffectRecipe::StandardProgram("crate::effect::liliana_dreadhorde_v1::ultimate"), activation_zone:"Battlefield", sorcery_speed_only:true, target_spec:"None", activation_target_filter:"TargetSpecOnly", max_activations_per_turn:None },
        ],
        "AjaniFullV42" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::Loyalty(1)],
                effect: AbilityEffectRecipe::StandardProgram("crate::ajani_full_v42::counter_program"),
                activation_zone: "Battlefield",
                sorcery_speed_only: true,
                target_spec: "StandardV1(crate::standard_cards_v1::StandardTargetV1::UpToOneCreature)",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::Loyalty(-3)],
                effect: AbilityEffectRecipe::StandardProgram("crate::ajani_full_v42::strike_program"),
                activation_zone: "Battlefield",
                sorcery_speed_only: true,
                target_spec: "Creature",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::Loyalty(-8)],
                effect: AbilityEffectRecipe::StandardProgram("crate::ajani_full_v42::cats_program"),
                activation_zone: "Battlefield",
                sorcery_speed_only: true,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        "Krenko, Mob Boss" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::StandardProgram("crate::krenko_v1::program"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Zul Ashur, Lich Lord" => &[ActivatedAbilityRecipe { cost: &[AbilityCostRecipe::Tap], effect: AbilityEffectRecipe::StandardProgram("crate::zul_ashur_v1::recipe"), activation_zone: "Battlefield", sorcery_speed_only: false, target_spec: "CreatureCardInOwnGraveyard", activation_target_filter: "CreatureSubtype(Subtype::Zombie)", max_activations_per_turn: None }],
        "Mild-Mannered Librarian" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{3}{G}")],
            effect: AbilityEffectRecipe::StandardProgram("crate::mild_mannered_librarian_v1::program_v1"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Scavenging Ooze" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana { colored: Some("G"), generic: 0 }],
            effect: AbilityEffectRecipe::Program {
                name: "scavenging_ooze_exile_grow",
                effect: "EffectOp::ExileGraveyardTargetThenGrowSourceIfCreature",
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "CardInGraveyards",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Loot, Exuberant Explorer" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{4}{G}{G}"), AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::StandardProgram("crate::effect::loot_v1::program"),
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "None", activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Squad Rallier" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{2}{W}")],
            effect: AbilityEffectRecipe::Program {
                name: "squad_rallier_look_four",
                effect: "EffectOp::LookTopSelectV1 { player: PlayerRef::Controller, count: crate::effect::LibraryLookCount::Fixed(4), rule: crate::effect::LibraryPickRule { pick: 1, choose_rest_order: false, selection: Some(crate::effect::LibraryPickSelectionV1 { without_mana_cost: crate::engine::FreeCastV1(false), filter: crate::effect::LibraryPickFilterV1::CreaturePowerAtMost(2), optional: true, destination: Zone::Hand, reveal_selected: true }) }, pick_x: false }",
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Sower of Chaos" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("R"),
                generic: 2,
            }],
            effect: AbilityEffectRecipe::PreventTargetBlockingUntilEndOfTurn,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Reassembling Skeleton" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("B"),
                generic: 1,
            }],
            effect: AbilityEffectRecipe::ReturnSourceFromGraveyard { tapped: true },
            activation_zone: "Graveyard",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Hungry Ghoul" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::SacrificeOtherControlledCreatures(1),
            ],
            effect: AbilityEffectRecipe::PutPlusOneCounterOnSource,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Shivan Dragon" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("R"),
                generic: 0,
            }],
            effect: AbilityEffectRecipe::PumpSourceUntilEndOfTurn {
                power: 1,
                toughness: 0,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Tinybones, Bauble Burglar" => &[ActivatedAbilityRecipe {
            cost:&[AbilityCostRecipe::Mana{colored:Some("B"),generic:3},AbilityCostRecipe::Tap],
            effect:AbilityEffectRecipe::Program{name:"tinybones_opponent_discard_v72",effect:"crate::engine::tinybones_v72::activation()"},
            activation_zone:"Battlefield",sorcery_speed_only:true,target_spec:"None",
            activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None,
        }],
        "Fiend Artisan" => &[ActivatedAbilityRecipe {
            cost:&[AbilityCostRecipe::ManaCost("{X}{B/G}"),AbilityCostRecipe::Tap,AbilityCostRecipe::SacrificeOtherControlledCreatures(1)],
            effect:AbilityEffectRecipe::Program{name:"fiend_artisan_paid_x_search_v1",effect:"EffectOp::FiendArtisanSearchV1"},
            activation_zone:"Battlefield",sorcery_speed_only:true,target_spec:"None",
            activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None,
        }],
        "Axgard Cavalry" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::GrantTargetKeywordUntilEndOfTurn("HASTE"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Rogue's Passage" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 4,
                },
                AbilityCostRecipe::Tap,
            ],
            effect: AbilityEffectRecipe::GrantTargetKeywordUntilEndOfTurn("CANT_BE_BLOCKED"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Cathar Commando" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DestroyTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "ArtifactOrEnchantmentPermanent",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Rune-Sealed Wall" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::Surveil(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Spectral Sailor" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("U"),
                generic: 3,
            }],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Yotian Frontliner" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("W"),
                generic: 0,
            }],
            effect: AbilityEffectRecipe::Unearth,
            activation_zone: "Graveyard",
            sorcery_speed_only: true,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Incubator Token" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 2,
            }],
            effect: AbilityEffectRecipe::TransformSource,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Collector's Cage" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::Tap,
            ],
            effect: AbilityEffectRecipe::CounterThenPlayHideaway,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Gwenna, Eyes of Gaea" => &[ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_ww",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::W,ManaColor::W))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_wu",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::W,ManaColor::U))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_wb",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::W,ManaColor::B))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_wr",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::W,ManaColor::R))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_wg",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::W,ManaColor::G))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_uu",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::U,ManaColor::U))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_ub",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::U,ManaColor::B))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_ur",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::U,ManaColor::R))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_ug",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::U,ManaColor::G))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_bb",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::B,ManaColor::B))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_br",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::B,ManaColor::R))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_bg",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::B,ManaColor::G))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_rr",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::R,ManaColor::R))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_rg",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::R,ManaColor::G))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None },ActivatedAbilityRecipe { cost:&[AbilityCostRecipe::Tap],effect:AbilityEffectRecipe::Program{name:"gwenna_gg",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::GwennaMana(ManaColor::G,ManaColor::G))"},activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"None",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None }],
        "Melira, the Living Cure" => &[ActivatedAbilityRecipe {
            cost:&[AbilityCostRecipe::ExileSelf],
            effect: AbilityEffectRecipe::Program{name:"melira_protection",effect:"EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::ProtectTargetFromDeath)"},
            activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"AnotherArtifactOrCreature",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None,
        }],
        "Skrelv, Defector Mite" => &[ActivatedAbilityRecipe {
            cost:&[AbilityCostRecipe::ManaCost("{W/P}"),AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::Program{name:"skrelv_choice",effect:"crate::standard_legends_v1::skrelv_choice()"},
            activation_zone:"Battlefield",sorcery_speed_only:false,target_spec:"AnotherControlledCreature",activation_target_filter:"TargetSpecOnly",max_activations_per_turn:None,
        }],
        "Hajar, Loyal Bodyguard" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::Program { name: "hajar_protection", effect: "EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::ProtectControlledLegendaryCreatures)" },
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "None", activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Katilda, Dawnhart Prime" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana { colored: Some("G"), generic: 4 }, AbilityCostRecipe::Mana { colored: Some("W"), generic: 0 }, AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::Program { name: "katilda_counters", effect: "EffectOp::StandardLegendV1(crate::standard_legends_v1::LegendEffectV1::CountersOnControlledCreatures)" },
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "None", activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Hopeful Initiate" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("W"),
                    generic: 2,
                },
                AbilityCostRecipe::RemovePlusOneCountersFromControlledCreatures(2),
            ],
            effect: AbilityEffectRecipe::DestroyTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "ArtifactOrEnchantmentPermanent",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Burnout Bashtronaut" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 2,
            }],
            effect: AbilityEffectRecipe::PumpSourceUntilEndOfTurn {
                power: 1,
                toughness: 0,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Treetop Snarespinner" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("G"),
                generic: 2,
            }],
            effect: AbilityEffectRecipe::AddPlusOnePlusOneCounters(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Faerie Macabre" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::DiscardSelf],
            effect: AbilityEffectRecipe::MoveAllTargetsToExile,
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "UpToTwoCardsInGraveyards",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Fume Spitter" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::AddMinusOneMinusOneCounter,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Krark-Clan Shaman" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::SacrificeControlled {
                count: 1,
                filter: PermanentFilterRecipe::Artifact,
            }],
            effect: AbilityEffectRecipe::DamageAllCreatures {
                amount: 1,
                filter: CreatureEffectFilterRecipe::WithoutKeyword("FLYING"),
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Makeshift Munitions" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::SacrificeControlled {
                    count: 1,
                    filter: PermanentFilterRecipe::ArtifactOrCreature,
                },
            ],
            effect: AbilityEffectRecipe::DealDamageAnyTarget(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "AnyTarget",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        // {T}, Sacrifice this creature: It deals 1 damage to any target.
        "Fanatical Firebrand" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::DealDamageAnyTarget(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "AnyTarget",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Nihil Spellbomb" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::ExileTargetPlayersGraveyard,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "AnyPlayer",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Expedition Map" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::SearchLibraryToHand {
                filter: LibrarySearchFilterRecipe::AnyLand,
                min_targets: 0,
                max_targets: 1,
                reveal_selected: true,
                shuffle: true,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Bonder's Ornament" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 4,
                },
                AbilityCostRecipe::Tap,
            ],
            effect: AbilityEffectRecipe::EachPlayerControllingNamedPermanentDrawsCard(
                "Bonder's Ornament",
            ),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Barrels of Blasting Jelly" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 5,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DamageTarget(5),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Relic of Progenitus" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::Tap],
                effect: AbilityEffectRecipe::ExileOneFromTargetPlayersGraveyard,
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "AnyPlayer",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::Mana {
                        colored: None,
                        generic: 1,
                    },
                    AbilityCostRecipe::ExileSelf,
                ],
                effect: AbilityEffectRecipe::ExileAllGraveyardsThenDraw(1),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        "Masked Meower" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::DiscardCards(1),
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Blood Token" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::DiscardCards(1),
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Food Token" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::GainLife(3),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Lembas" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::GainLife(3),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Clue Token" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Map Token" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::ExploreTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Blood Fountain" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("B"),
                    generic: 3,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::MoveAllTargetsToHand,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "UpToTwoCreatureCardsInOwnGraveyard",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Experimental Synthesizer" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("R"),
                    generic: 2,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::CreateToken("Samurai Token"),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Lorien Revealed" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::DiscardSelf,
            ],
            effect: AbilityEffectRecipe::SearchLibraryToHand {
                filter: LibrarySearchFilterRecipe::LandWithSubtype("Island"),
                min_targets: 0,
                max_targets: 1,
                reveal_selected: true,
                shuffle: true,
            },
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        // Ordinary Cycling {2}: same discard-self-from-hand shape as Lorien
        // Revealed's Islandcycling above, minus the search (a plain draw).
        "Suffocating Fumes" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::DiscardSelf,
            ],
            effect: AbilityEffectRecipe::DrawCards(1),
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Generous Ent" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::DiscardSelf,
            ],
            effect: AbilityEffectRecipe::SearchLibraryToHand {
                filter: LibrarySearchFilterRecipe::LandWithSubtype("Forest"),
                min_targets: 0,
                max_targets: 1,
                reveal_selected: true,
                shuffle: true,
            },
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Troll of Khazad-dum" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::DiscardSelf,
            ],
            effect: AbilityEffectRecipe::SearchLibraryToHand {
                filter: LibrarySearchFilterRecipe::LandWithSubtype("Swamp"),
                min_targets: 0,
                max_targets: 1,
                reveal_selected: true,
                shuffle: true,
            },
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Heartfire Immolator" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana { colored: Some("R"), generic: 0 },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::Program {
                name: "source_last_power_damage_v1",
                effect: "EffectOp::StandardV1(crate::standard_cards_v1::StandardOpV1::SourceLastPowerDamageV1)",
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "CreatureOrPlaneswalker",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Tinder Wall" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("R"),
                    generic: 0,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::DamageTarget(2),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "CreatureBlockedBySource",
            max_activations_per_turn: None,
        }],
        "Quirion Ranger" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ReturnControlledLandWithSubtype("Forest")],
            effect: AbilityEffectRecipe::UntapTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: Some(1),
        }],
        "Timberwatch Elf" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::PumpTargetBattlefieldSubtypeCount("Elf"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Wellwisher" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::GainLifeBattlefieldSubtypeCount("Elf"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Basilisk Gate" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 2,
                },
                AbilityCostRecipe::Tap,
            ],
            effect: AbilityEffectRecipe::PumpTargetByControlledSubtypeCount("Gate"),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Heap Gate" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 1,
                },
                AbilityCostRecipe::Tap,
                AbilityCostRecipe::TapOtherUntappedControlledPermanentWithSubtype("Gate"),
            ],
            effect: AbilityEffectRecipe::CreateToken("Treasure Token"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Sacred Cat" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("W"),
                    generic: 0,
                },
                AbilityCostRecipe::ExileSelf,
            ],
            effect: AbilityEffectRecipe::CreateToken("Sacred Cat Embalmed Token"),
            activation_zone: "Graveyard",
            sorcery_speed_only: true,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Black Mage's Rod" | "Embercleave" | "Leyline Axe" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 3,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Celestial Armor" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("W"),
                generic: 3,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Adventuring Gear" | "Goldvein Pick" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 1,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Cori-Steel Cutter" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("R"),
                generic: 1,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Quick-Draw Katana" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 2,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Swiftfoot Boots" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 1,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Burnished Hart" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: None,
                    generic: 3,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::SearchLibraryUpToToBattlefield {
                filter: LibrarySearchFilterRecipe::BasicLand,
                max: 2,
                tapped: true,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Evolving Wilds" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::SearchLibraryToBattlefieldTapped {
                filter: LibrarySearchFilterRecipe::BasicLand,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Hunter's Blowgun" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 2,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Midnight Snack" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana { colored: Some("B"), generic: 2 }, AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::Program { name: "midnight_snack_turn_gain_loss_v1", effect: "crate::midnight_snack_v1::activation()" },
            activation_zone: "Battlefield", sorcery_speed_only: false, target_spec: "TargetOpponent",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Lathril, Blade of the Elves" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::TapControlled { count: 10, filter: PermanentFilterRecipe::AnotherElf }],
            effect: AbilityEffectRecipe::Program {
                name: "lathril_tap_ten_other_elves_drain_v1",
                effect: "EffectOp::Sequence(vec![EffectOp::LoseLife { player: PlayerRef::Opponent, amount: 10 }, EffectOp::GainLife { player: PlayerRef::Controller, amount: 10 }])",
            },
            activation_zone: "Battlefield", sorcery_speed_only: false, target_spec: "None",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Abyssal Harvester" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::Program {
                name: "harvester_exile_copy_nightmare_then_other_nightmare_tokens_v1",
                effect: "crate::effect::harvester_v1::marker()",
            },
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "StandardV1(crate::standard_cards_v1::StandardTargetV1::CreatureCardPutIntoGraveyardThisTurnV1)",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Sphinx's Tutelage" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana { colored: Some("U"), generic: 5 }],
            effect: AbilityEffectRecipe::Program {
                name: "sphinxs_tutelage_draw_one_then_discard_one_v1",
                effect: "EffectOp::Sequence(vec![EffectOp::DrawCards { player: PlayerRef::Controller, count: 1 }, EffectOp::DiscardCards { player: PlayerRef::Controller, count: 1 }])",
            },
            activation_zone: "Battlefield", sorcery_speed_only: false, target_spec: "None",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Zimone, Paradox Sculptor" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{G}{U}"), AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::Program {
                name: "zimone_double_all_counter_kinds_v1",
                effect: "crate::zimone_paradox_sculptor_v1::double_counters()",
            },
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "StandardV1(crate::standard_cards_v1::StandardTargetV1::UpToTwoControlledArtifactsOrCreatures)",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Drake Hatcher" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::RemoveSourceIncubationCounters(3)],
            effect: AbilityEffectRecipe::Program { name: "drake_hatcher_create_drake_v1", effect: "crate::drake_hatcher_v1::create_drake()" },
            activation_zone: "Battlefield", sorcery_speed_only: false, target_spec: "None",
            activation_target_filter: "TargetSpecOnly", max_activations_per_turn: None,
        }],
        "Ravenous Amulet" => &[
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::Mana { colored: None, generic: 1 },
                    AbilityCostRecipe::Tap,
                    AbilityCostRecipe::SacrificeControlled {
                        count: 1,
                        filter: PermanentFilterRecipe::Creature,
                    },
                ],
                effect: AbilityEffectRecipe::Program {
                    name: "ravenous_amulet_draw_then_soul_v1",
                    effect: "crate::ravenous_amulet_v1::draw_program()",
                },
                activation_zone: "Battlefield",
                sorcery_speed_only: true,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::Mana { colored: None, generic: 4 },
                    AbilityCostRecipe::Tap,
                    AbilityCostRecipe::SacrificeSelf,
                ],
                effect: AbilityEffectRecipe::Program {
                    name: "ravenous_amulet_original_soul_loss_v1",
                    effect: "crate::ravenous_amulet_v1::loss_program()",
                },
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        "Fishing Pole" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 2,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Viridian Longbow" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: None,
                generic: 3,
            }],
            effect: AbilityEffectRecipe::AttachSourceToTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "ControlledCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Cryogen Relic" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("U"),
                    generic: 1,
                },
                AbilityCostRecipe::SacrificeSelf,
            ],
            effect: AbilityEffectRecipe::AddStunCounterToOptionalTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "UpToOneTappedCreature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Gorilla Shaman" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::VariableMana {
                generic: 1,
                x_count: 2,
            }],
            effect: AbilityEffectRecipe::DestroyTarget,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "NoncreatureArtifactPermanent",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Harrier Strix" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Mana {
                colored: Some("U"),
                generic: 2,
            }],
            effect: AbilityEffectRecipe::DrawThenDiscard {
                draw: 1,
                discard: 1,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Strix Lookout" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("U"),
                    generic: 1,
                },
                AbilityCostRecipe::Tap,
            ],
            effect: AbilityEffectRecipe::DrawThenDiscard {
                draw: 1,
                discard: 1,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Moon-Circuit Hacker" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("U"),
                    generic: 0,
                },
                AbilityCostRecipe::ReturnControlledUnblockedAttacker,
            ],
            effect: AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking,
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Ninja of the Deep Hours" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::Mana {
                    colored: Some("U"),
                    generic: 1,
                },
                AbilityCostRecipe::ReturnControlledUnblockedAttacker,
            ],
            effect: AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking,
            activation_zone: "Hand",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Twisted Landscape" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::SacrificeSelf],
                effect: AbilityEffectRecipe::SearchLibraryToBattlefieldTapped {
                    filter: LibrarySearchFilterRecipe::BasicLandWithAnySubtype([
                        "Swamp", "Mountain", "Forest",
                    ]),
                },
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::ManaCost("{B}{R}{G}"),
                    AbilityCostRecipe::DiscardSelf,
                ],
                effect: AbilityEffectRecipe::DrawCards(1),
                activation_zone: "Hand",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        // MageZero Standard family G.
        "Floodpits Drowner" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{1}{U}"), AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::CreatureUpgrade("FloodpitsShuffle"),
            activation_zone: "Battlefield", sorcery_speed_only: false,
            target_spec: "CreatureWithStunCounter", activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Bloodtithe Harvester" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::Tap, AbilityCostRecipe::SacrificeSelf],
            effect: AbilityEffectRecipe::CreatureUpgrade("HarvesterWeakening"),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "Creature",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Sandstorm Salvager" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{2}"), AbilityCostRecipe::Tap],
            effect: AbilityEffectRecipe::CreatureUpgrade("SalvagerBoostTokens"),
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Faerie Dreamthief" => &[ActivatedAbilityRecipe {
            cost: &[
                AbilityCostRecipe::ManaCost("{2}{B}"),
                AbilityCostRecipe::ExileSelf,
            ],
            effect: AbilityEffectRecipe::DrawThenLoseLife { draw: 1, life: 1 },
            activation_zone: "Graveyard",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Gingerbrute" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{1}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("GingerEvasion"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::ManaCost("{2}"),
                    AbilityCostRecipe::Tap,
                    AbilityCostRecipe::SacrificeSelf,
                ],
                effect: AbilityEffectRecipe::GainLife(3),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        "Tough Cookie" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{2}{G}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("ToughCookieAnimate"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "ControlledNoncreatureArtifactPermanent",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[
                    AbilityCostRecipe::ManaCost("{2}"),
                    AbilityCostRecipe::Tap,
                    AbilityCostRecipe::SacrificeSelf,
                ],
                effect: AbilityEffectRecipe::GainLife(3),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],

        "Kellan, Planar Trailblazer" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{1}{R}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("KellanDetective"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{2}{R}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("KellanRogue"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],
        "Surge Engine" => &[
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{U}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("SurgeUnblockable"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{2}{U}")],
                effect: AbilityEffectRecipe::CreatureUpgrade("SurgeBlue"),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
            ActivatedAbilityRecipe {
                cost: &[AbilityCostRecipe::ManaCost("{4}{U}{U}")],
                effect: AbilityEffectRecipe::DrawCards(3),
                activation_zone: "Battlefield",
                sorcery_speed_only: false,
                target_spec: "None",
                activation_target_filter: "TargetSpecOnly",
                max_activations_per_turn: None,
            },
        ],

        "Hired Claw" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{1}{R}")],
            effect: AbilityEffectRecipe::PutPlusOneCounterOnSource,
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: Some(1),
        }],
        "Warden of the Inner Sky" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::TapControlled {
                count: 3,
                filter: PermanentFilterRecipe::ArtifactOrCreature,
            }],
            effect: AbilityEffectRecipe::PutPlusOneCounterOnSourceThenScry(1),
            activation_zone: "Battlefield",
            sorcery_speed_only: true,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        "Recruitment Officer" => &[ActivatedAbilityRecipe {
            cost: &[AbilityCostRecipe::ManaCost("{3}{W}")],
            effect: AbilityEffectRecipe::LookTopMayTakeCreatureToHandBottomRest {
                count: 4,
                max_mana_value: 3,
            },
            activation_zone: "Battlefield",
            sorcery_speed_only: false,
            target_spec: "None",
            activation_target_filter: "TargetSpecOnly",
            max_activations_per_turn: None,
        }],
        _ => match build_standard_v1::activated_ability_recipes_for(name) {
            [] => build_eternal_p2c_v1::activated_ability_recipes_for(name),
            recipes => recipes,
        },
    }
}

fn ability_cost_src(cost: AbilityCostRecipe) -> String {
    match cost {
        AbilityCostRecipe::Mana { colored, generic } => {
            let pips = colored
                .map(|color| format!("Pip::Colored(ManaColor::{color})"))
                .unwrap_or_default();
            format!(
                "CostComponent::Mana(Cost {{ pips: &[{pips}], generic: {generic}, x_count: 0 }})"
            )
        }
        AbilityCostRecipe::VariableMana { generic, x_count } => format!(
            "CostComponent::Mana(Cost {{ pips: &[], generic: {generic}, x_count: {x_count} }})"
        ),
        AbilityCostRecipe::Tap => "CostComponent::Tap".to_string(),
        AbilityCostRecipe::DiscardCards(count) => {
            format!("CostComponent::DiscardCards({count})")
        }
        AbilityCostRecipe::DiscardSelf => "CostComponent::DiscardSelf".to_string(),
        AbilityCostRecipe::SacrificeSelf => "CostComponent::SacrificeSelf".to_string(),
        AbilityCostRecipe::SacrificeOtherControlledCreatures(count) => {
            format!("CostComponent::SacrificeOtherControlledCreatures({count})")
        }
        AbilityCostRecipe::ReturnControlledLandWithSubtype(subtype) => format!(
            "CostComponent::ReturnControlledPermanentToOwnersHand(PermanentFilterDef::LandWithSubtype(Subtype::{subtype}))"
        ),
        AbilityCostRecipe::ReturnControlledPermanentWithSubtype(subtype) => format!(
            "CostComponent::ReturnControlledPermanentToOwnersHand(PermanentFilterDef::WithSubtypeV1(Subtype::{subtype}))"
        ),
        AbilityCostRecipe::ExileSelf => "CostComponent::ExileSelf".to_string(),
        AbilityCostRecipe::TapOtherUntappedControlledPermanentWithSubtype(subtype) => format!(
            "CostComponent::TapOtherUntappedControlledPermanentWithSubtype({})",
            subtype_variant(subtype)
        ),
        AbilityCostRecipe::SacrificeControlled { count, filter } => format!(
            "CostComponent::SacrificeControlled {{ count: {count}, filter: {} }}",
            permanent_filter_src(filter)
        ),
        AbilityCostRecipe::TapControlled { count, filter } => format!(
            "CostComponent::TapControlled {{ count: {count}, filter: {} }}",
            permanent_filter_src(filter)
        ),
        AbilityCostRecipe::ReturnControlledUnblockedAttacker => {
            "CostComponent::ReturnControlledUnblockedAttackerToOwnersHand".to_string()
        }
        AbilityCostRecipe::RemovePlusOneCountersFromControlledCreatures(count) => {
            format!("CostComponent::RemovePlusOneCountersFromControlledCreatures({count})")
        }
        AbilityCostRecipe::ManaCost(cost) => {
            let (pips, generic, x_count) = parse_cost(cost);
            format!(
                "CostComponent::Mana(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})",
                pips.join(", ")
            )
        }
        AbilityCostRecipe::Loyalty(delta) => format!("CostComponent::Loyalty({delta})"),
        AbilityCostRecipe::RemoveChargeCounterFromSelf => "CostComponent::RemoveChargeCounterFromSelf".into(),
        AbilityCostRecipe::RemoveSourceIncubationCounters(count) => format!("CostComponent::RemoveSourceCountersV1 {{ kind: crate::drake_hatcher_v1::SourceCounterKindV1::Incubation, count: {count} }}"),
        AbilityCostRecipe::LoyaltyX => "CostComponent::LoyaltyX".into(),
        AbilityCostRecipe::Crew(power) => format!("CostComponent::Crew({power})"),
        AbilityCostRecipe::PayLife(amount) => format!("CostComponent::PayLife({amount})"),
        AbilityCostRecipe::ExileCraftArtifactMaterial => {
            "CostComponent::ExileCraftArtifactMaterial".to_string()
        }
        AbilityCostRecipe::RemoveNetCounterFromSelf => {
            "CostComponent::RemoveNetCounterFromSelf".to_string()
        }
        AbilityCostRecipe::PayEnergy(amount) => format!("CostComponent::PayEnergyV1({amount})"),
        AbilityCostRecipe::ExileGraveyardCards(count) => {
            format!("CostComponent::ExileOtherCardsFromOwnGraveyard({count})")
        }
        AbilityCostRecipe::RemovePlusOneCounterFromSelf => {
            "CostComponent::RemovePlusOneCounterFromSelfV1".to_string()
        }
        AbilityCostRecipe::ExileTopCardOfLibrary => {
            "CostComponent::ExileTopCardOfLibraryV1".to_string()
        }
        AbilityCostRecipe::PutGraveyardCardsOnLibraryBottom(count) => {
            format!("CostComponent::PutOtherCardsFromOwnGraveyardOnLibraryBottomV1({count})")
        }
        AbilityCostRecipe::TapOtherUntappedControlledCreature => {
            "CostComponent::TapOtherUntappedControlledCreatureV1".to_string()
        }
        AbilityCostRecipe::ReturnSelfToOwnersHand => {
            "CostComponent::ReturnSelfToOwnersHandV1".to_string()
        }
    }
}

fn ability_cost_token(cost: AbilityCostRecipe) -> String {
    match cost {
        AbilityCostRecipe::Mana { colored, generic } => {
            format!("mana:{}:{generic}:0", colored.unwrap_or("-"))
        }
        AbilityCostRecipe::VariableMana { generic, x_count } => {
            format!("mana:-:{generic}:{x_count}")
        }
        AbilityCostRecipe::Tap => "tap".to_string(),
        AbilityCostRecipe::DiscardCards(count) => format!("discard_cards:{count}"),
        AbilityCostRecipe::DiscardSelf => "discard_self".to_string(),
        AbilityCostRecipe::SacrificeSelf => "sacrifice_self".to_string(),
        AbilityCostRecipe::SacrificeOtherControlledCreatures(count) => {
            format!("sacrifice_other_controlled_creatures:{count}")
        }
        AbilityCostRecipe::ReturnControlledLandWithSubtype(subtype) => {
            format!("return_controlled_land_with_subtype:{subtype}")
        }
        AbilityCostRecipe::ReturnControlledPermanentWithSubtype(subtype) => {
            format!("return_controlled_permanent_with_subtype:{subtype}")
        }
        AbilityCostRecipe::ExileSelf => "exile_self".to_string(),
        AbilityCostRecipe::TapOtherUntappedControlledPermanentWithSubtype(subtype) => {
            format!("tap_other_untapped_controlled_subtype:{subtype}")
        }
        AbilityCostRecipe::SacrificeControlled { count, filter } => {
            format!(
                "sacrifice_controlled:{count}:{}",
                permanent_filter_token(filter)
            )
        }
        AbilityCostRecipe::TapControlled { count, filter } => {
            format!("tap_controlled:{count}:{}", permanent_filter_token(filter))
        }
        AbilityCostRecipe::ReturnControlledUnblockedAttacker => {
            "return_controlled_unblocked_attacker".to_string()
        }
        AbilityCostRecipe::ManaCost(cost) => format!("mana_cost:{cost}"),
        AbilityCostRecipe::RemovePlusOneCountersFromControlledCreatures(count) => {
            format!("remove_controlled_plus_one_counters:{count}")
        }
        AbilityCostRecipe::Loyalty(delta) => format!("loyalty:{delta}"),
        AbilityCostRecipe::RemoveChargeCounterFromSelf => "remove_charge:1".into(),
        AbilityCostRecipe::RemoveSourceIncubationCounters(count) => {
            format!("remove_source:incubation:{count}")
        }
        AbilityCostRecipe::LoyaltyX => "loyalty:x".into(),
        AbilityCostRecipe::Crew(power) => format!("crew:{power}"),
        AbilityCostRecipe::PayLife(amount) => format!("pay_life:{amount}"),
        AbilityCostRecipe::ExileCraftArtifactMaterial => {
            "exile_craft_artifact_material".to_string()
        }
        AbilityCostRecipe::RemoveNetCounterFromSelf => "remove_net_counter_from_self".to_string(),
        AbilityCostRecipe::PayEnergy(amount) => format!("pay_energy:{amount}"),
        AbilityCostRecipe::ExileGraveyardCards(count) => format!("exile_graveyard_cards:{count}"),
        AbilityCostRecipe::RemovePlusOneCounterFromSelf => {
            "remove_plus_one_from_self:1".to_string()
        }
        AbilityCostRecipe::ExileTopCardOfLibrary => "exile_top_card_of_library".to_string(),
        AbilityCostRecipe::PutGraveyardCardsOnLibraryBottom(count) => {
            format!("put_graveyard_cards_on_library_bottom:{count}")
        }
        AbilityCostRecipe::TapOtherUntappedControlledCreature => {
            "tap_other_untapped_controlled_creature".to_string()
        }
        AbilityCostRecipe::ReturnSelfToOwnersHand => "return_self_to_owners_hand".to_string(),
    }
}

fn permanent_filter_src(filter: PermanentFilterRecipe) -> &'static str {
    match filter {
        PermanentFilterRecipe::Artifact => "PermanentFilter::Artifact",
        PermanentFilterRecipe::AnotherElf => "PermanentFilter::AnotherWithSubtype(Subtype::Elf)",
        PermanentFilterRecipe::Token => "PermanentFilter::Token",
        PermanentFilterRecipe::ArtifactOrCreature => "PermanentFilter::ArtifactOrCreature",
        PermanentFilterRecipe::AnotherArtifact => "PermanentFilter::AnotherArtifact",
        PermanentFilterRecipe::Creature => "PermanentFilter::Creature",
        PermanentFilterRecipe::Land => "PermanentFilter::Land",
        PermanentFilterRecipe::Desert => "PermanentFilter::DesertV1",
        PermanentFilterRecipe::Nonland => "PermanentFilter::NonlandV1",
        PermanentFilterRecipe::AnotherFood => "PermanentFilter::AnotherWithSubtype(Subtype::Food)",
        PermanentFilterRecipe::AnotherArtifactOrCreature => {
            "PermanentFilter::AnotherArtifactOrCreatureV1"
        }
        PermanentFilterRecipe::ForestOrPlains => "PermanentFilter::ForestOrPlainsV1",
        PermanentFilterRecipe::Goblin => "PermanentFilter::WithSubtypeV1(Subtype::Goblin)",
        PermanentFilterRecipe::Beast => "PermanentFilter::WithSubtypeV1(Subtype::Beast)",
        PermanentFilterRecipe::Servo => "PermanentFilter::WithSubtypeV1(Subtype::Servo)",
        PermanentFilterRecipe::Thopter => "PermanentFilter::WithSubtypeV1(Subtype::Thopter)",
        PermanentFilterRecipe::NontokenArtifact => "PermanentFilter::NontokenArtifactV1",
        #[cfg(feature = "popular-202612-fixtures")]
        PermanentFilterRecipe::Any => "PermanentFilter::AnyV1",
    }
}

fn permanent_filter_token(filter: PermanentFilterRecipe) -> &'static str {
    match filter {
        PermanentFilterRecipe::Artifact => "artifact",
        PermanentFilterRecipe::AnotherElf => "another_with_subtype:Elf",
        PermanentFilterRecipe::Token => "token",
        PermanentFilterRecipe::ArtifactOrCreature => "artifact_or_creature",
        PermanentFilterRecipe::AnotherArtifact => "another_artifact",
        PermanentFilterRecipe::Creature => "creature",
        PermanentFilterRecipe::Land => "land",
        PermanentFilterRecipe::Desert => "desert",
        PermanentFilterRecipe::Nonland => "nonland",
        PermanentFilterRecipe::AnotherFood => "another_with_subtype:Food",
        PermanentFilterRecipe::AnotherArtifactOrCreature => "another_artifact_or_creature",
        PermanentFilterRecipe::ForestOrPlains => "forest_or_plains",
        PermanentFilterRecipe::Goblin => "with_subtype:Goblin",
        PermanentFilterRecipe::Beast => "with_subtype:Beast",
        PermanentFilterRecipe::Servo => "with_subtype:Servo",
        PermanentFilterRecipe::Thopter => "with_subtype:Thopter",
        PermanentFilterRecipe::NontokenArtifact => "nontoken_artifact",
        #[cfg(feature = "popular-202612-fixtures")]
        PermanentFilterRecipe::Any => "any",
    }
}

fn ability_effect_token(effect: AbilityEffectRecipe) -> String {
    match effect {
        AbilityEffectRecipe::Program { name, effect } => format!("program:{name}:{effect}"),
        AbilityEffectRecipe::CounterThenPlayHideaway => "counter_then_play_hideaway_if_three_distinct_powers".to_string(),
        AbilityEffectRecipe::PumpSourceUntilEndOfTurn { power, toughness } => format!("pump_source_until_end_of_turn:{power}:{toughness}:exact_incarnation"),
        AbilityEffectRecipe::GrantTargetKeywordUntilEndOfTurn(keyword) => format!("grant_target_keyword_until_end_of_turn:{keyword}:exact_incarnation"),
        AbilityEffectRecipe::DrawCards(count) => format!("draw_cards:{count}"),
        AbilityEffectRecipe::Surveil(count) => format!("surveil:{count}"),
        AbilityEffectRecipe::GainLife(amount) => format!("gain_life:{amount}"),
        AbilityEffectRecipe::CreateToken(name) => format!("create_token:{name}"),
        AbilityEffectRecipe::CreateTokens { token, count } => format!("create_tokens:{token}:{count}"),
        AbilityEffectRecipe::DamageTarget(amount) => format!("damage_target:{amount}"),
        AbilityEffectRecipe::MoveAllTargetsToHand => "move_all_targets_to_hand".to_string(),
        AbilityEffectRecipe::ExploreTarget => "explore_target".to_string(),
        AbilityEffectRecipe::DealDamageAnyTarget(amount) => {
            format!("deal_damage_any_target:{amount}")
        }
        AbilityEffectRecipe::DamageAllCreatures { amount, filter } => format!(
            "damage_all_creatures:{amount}:{}",
            creature_effect_filter_token(filter)
        ),
        AbilityEffectRecipe::ExileTargetPlayersGraveyard => {
            "exile_target_players_graveyard".to_string()
        }
        AbilityEffectRecipe::ExileOneFromTargetPlayersGraveyard => {
            "exile_one_from_target_players_graveyard".to_string()
        }
        AbilityEffectRecipe::ExileAllGraveyardsThenDraw(draw) => {
            format!("exile_all_graveyards_then_draw:{draw}")
        }
        AbilityEffectRecipe::SearchLibraryToHand {
            filter,
            min_targets,
            max_targets,
            reveal_selected,
            shuffle,
        } => format!(
            "search_library_to_hand:{}:min={min_targets}:max={max_targets}:reveal={reveal_selected}:shuffle={shuffle}",
            library_search_filter_token(filter)
        ),
        AbilityEffectRecipe::UntapTarget => "untap_target".to_string(),
        AbilityEffectRecipe::GainLifeBattlefieldSubtypeCount(subtype) => {
            format!("gain_life:battlefield_subtype_count:{subtype}")
        }
        AbilityEffectRecipe::PumpTargetBattlefieldSubtypeCount(subtype) => {
            format!("pump_target:battlefield_subtype_count:{subtype}")
        }
        AbilityEffectRecipe::PumpTargetByControlledSubtypeCount(subtype) => {
            format!("pump_target_by_controlled_subtype_count:{subtype}")
        }
        AbilityEffectRecipe::AttachSourceToTarget => "attach_source_to_target".to_string(),
        AbilityEffectRecipe::AddStunCounterToOptionalTarget => {
            "add_stun_counter_to_optional_target".to_string()
        }
        AbilityEffectRecipe::DestroyTarget => "destroy_target".to_string(),
        AbilityEffectRecipe::DrawThenDiscard { draw, discard } => {
            format!("draw_then_discard:{draw}:{discard}")
        }
        AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking => {
            "put_source_onto_battlefield_tapped_and_attacking".to_string()
        }
        AbilityEffectRecipe::MoveAllTargetsToExile => {
            "move_all_targets_to_exile".to_string()
        }
        AbilityEffectRecipe::AddMinusOneMinusOneCounter => {
            "add_minus_one_minus_one_counter".to_string()
        }
        AbilityEffectRecipe::TransformSource => "transform_source".to_string(),
        AbilityEffectRecipe::Unearth => "unearth".to_string(),
        AbilityEffectRecipe::ReturnSourceFromGraveyard { tapped } =>
            format!("return_ability_source_from_graveyard:exact_incarnation:tapped={tapped}:owners_control"),
        AbilityEffectRecipe::PreventTargetBlockingUntilEndOfTurn => {
            "prevent_target_blocking_until_end_of_turn:exact_incarnation:rule_changing_not_ability:cleanup".to_string()
        }
        AbilityEffectRecipe::PutPlusOneCounterOnSource => {
            "put_plus_one_counter_on_source".to_string()
        }
        AbilityEffectRecipe::PutPlusOneCounterOnSourceThenScry(count) => {
            format!("put_plus_one_counter_on_source_then_scry:{count}")
        }
        AbilityEffectRecipe::LookTopMayTakeCreatureToHandBottomRest {
            count,
            max_mana_value,
        } => format!(
            "look_top_may_take_creature_mv_at_most_to_hand_bottom_rest:{count}:{max_mana_value}"
        ),
        AbilityEffectRecipe::AddPlusOnePlusOneCounters(count) => format!("add_plus_one_plus_one_counters:{count}"),
        AbilityEffectRecipe::SearchLibraryToBattlefieldTapped { filter } => format!(
            "search_library_to_battlefield_tapped:{}",
            library_search_filter_token(filter)
        ),
        AbilityEffectRecipe::SearchLibraryUpToToBattlefield { filter, max, tapped } => format!(
            "search_library_up_to_to_battlefield:{}:{max}:{}",
            library_search_filter_token(filter),
            if tapped { "tapped" } else { "untapped" }
        ),
        AbilityEffectRecipe::EachPlayerControllingNamedPermanentDrawsCard(name) => {
            format!("each_player_controlling_named_permanent_draws_card:{name}")
        }
        AbilityEffectRecipe::DrawThenLoseLife { draw, life } => format!("draw_then_lose_life:{draw}:{life}"),
        AbilityEffectRecipe::ImpulseDraw { count, duration } => format!("impulse_draw:{count}:{duration}"),
        AbilityEffectRecipe::CreatureUpgrade(kind) => format!("creature_upgrade:{kind}"),
        AbilityEffectRecipe::AnimateSource => "animate_source".to_string(),
        AbilityEffectRecipe::PumpTargetUntilEndOfTurn { power, toughness } => {
            format!("pump_target_until_end_of_turn:{power}:{toughness}")
        }
        AbilityEffectRecipe::PumpTargetAndGrantKeyword {
            power,
            toughness,
            keyword,
        } => format!(
            "pump_target_and_grant_keyword_until_end_of_turn:{power}:{toughness}:{}",
            keyword.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::StandardProgram(path) => format!("program:{path}"),
    }
}

fn creature_effect_filter_token(filter: CreatureEffectFilterRecipe) -> String {
    match filter {
        CreatureEffectFilterRecipe::WithoutKeyword(keyword) => {
            format!("without_keyword:{}", keyword.to_ascii_lowercase())
        }
        CreatureEffectFilterRecipe::OpponentControlled => "opponent_controlled".to_string(),
    }
}

fn library_search_filter_token(filter: LibrarySearchFilterRecipe) -> String {
    match filter {
        LibrarySearchFilterRecipe::LandWithSubtype(subtype) => {
            format!("land_with_subtype:{subtype}")
        }
        LibrarySearchFilterRecipe::BasicLand => "basic_land".to_string(),
        LibrarySearchFilterRecipe::BasicLandWithAnySubtype(subtypes) => {
            format!("basic_land_with_any_subtype:{}", subtypes.join("|"))
        }
        LibrarySearchFilterRecipe::AnyLand => "any_land".to_string(),
    }
}

fn library_search_filter_src(filter: LibrarySearchFilterRecipe) -> String {
    match filter {
        LibrarySearchFilterRecipe::LandWithSubtype(subtype) => {
            format!("LibraryCardFilter::LandWithSubtype(Subtype::{subtype})")
        }
        LibrarySearchFilterRecipe::BasicLand => "LibraryCardFilter::BasicLand".to_string(),
        LibrarySearchFilterRecipe::BasicLandWithAnySubtype(subtypes) => format!(
            "LibraryCardFilter::BasicLandWithAnySubtype([{}])",
            subtypes
                .iter()
                .map(|subtype| subtype_variant(subtype))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        LibrarySearchFilterRecipe::AnyLand => "LibraryCardFilter::AnyLand".to_string(),
    }
}

fn ability_effect_fn_name(effect: AbilityEffectRecipe) -> String {
    match effect {
        AbilityEffectRecipe::Program { name, .. } => format!("ability_effect_{name}"),
        AbilityEffectRecipe::CounterThenPlayHideaway => {
            "ability_effect_counter_then_play_hideaway".to_string()
        }
        AbilityEffectRecipe::PumpSourceUntilEndOfTurn { power, toughness } => {
            format!("ability_effect_pump_source_{power}_{toughness}")
        }
        AbilityEffectRecipe::GrantTargetKeywordUntilEndOfTurn(keyword) => format!(
            "ability_effect_grant_target_{}",
            keyword.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::DrawCards(count) => format!("ability_effect_draw_{count}"),
        AbilityEffectRecipe::Surveil(count) => format!("ability_effect_surveil_{count}"),
        AbilityEffectRecipe::GainLife(amount) => format!("ability_effect_gain_life_{amount}"),
        AbilityEffectRecipe::CreateTokens { token, count } => format!(
            "ability_effect_create_{}_{}",
            token.replace(' ', "_").to_lowercase(),
            count
        ),
        AbilityEffectRecipe::CreateToken("Samurai Token") => {
            "ability_effect_create_samurai_token".to_string()
        }
        AbilityEffectRecipe::CreateToken("Treasure Token") => {
            "ability_effect_create_treasure_token".to_string()
        }
        AbilityEffectRecipe::CreateToken("Sacred Cat Embalmed Token") => {
            "ability_effect_create_sacred_cat_embalmed_token".to_string()
        }
        AbilityEffectRecipe::CreateToken("Phyrexian Mite Token") => {
            "ability_effect_create_phyrexian_mite_token".to_string()
        }
        AbilityEffectRecipe::CreateToken(name) => {
            format!(
                "ability_effect_create_{}",
                name.replace(' ', "_").to_lowercase()
            )
        }
        AbilityEffectRecipe::DamageTarget(amount) => {
            format!("ability_effect_damage_target_{amount}")
        }
        AbilityEffectRecipe::MoveAllTargetsToHand => {
            "ability_effect_move_all_targets_to_hand".to_string()
        }
        AbilityEffectRecipe::ExploreTarget => "ability_effect_explore_target".to_string(),
        AbilityEffectRecipe::DealDamageAnyTarget(amount) => {
            format!("ability_effect_deal_damage_any_target_{amount}")
        }
        AbilityEffectRecipe::DamageAllCreatures {
            amount,
            filter: CreatureEffectFilterRecipe::WithoutKeyword(keyword),
        } => format!(
            "ability_effect_damage_all_creatures_without_{}_{}",
            keyword.to_ascii_lowercase(),
            amount
        ),
        AbilityEffectRecipe::DamageAllCreatures {
            amount,
            filter: CreatureEffectFilterRecipe::OpponentControlled,
        } => format!("ability_effect_damage_all_creatures_opponent_controlled_{amount}"),
        AbilityEffectRecipe::ExileTargetPlayersGraveyard => {
            "ability_effect_exile_target_players_graveyard".to_string()
        }
        AbilityEffectRecipe::ExileOneFromTargetPlayersGraveyard => {
            "ability_effect_exile_one_from_target_players_graveyard".to_string()
        }
        AbilityEffectRecipe::ExileAllGraveyardsThenDraw(draw) => {
            format!("ability_effect_exile_all_graveyards_then_draw_{draw}")
        }
        AbilityEffectRecipe::SearchLibraryToHand {
            filter: LibrarySearchFilterRecipe::LandWithSubtype(subtype),
            min_targets: 0,
            max_targets: 1,
            reveal_selected: true,
            shuffle: true,
        } => format!("ability_effect_{}cycle", subtype.to_ascii_lowercase()),
        AbilityEffectRecipe::SearchLibraryToHand {
            filter: LibrarySearchFilterRecipe::BasicLand,
            min_targets: 0,
            max_targets: 1,
            reveal_selected: true,
            shuffle: true,
        } => "omen_effect_search_basic_land".to_string(),
        AbilityEffectRecipe::SearchLibraryToHand {
            filter: LibrarySearchFilterRecipe::AnyLand,
            min_targets: 0,
            max_targets: 1,
            reveal_selected: true,
            shuffle: true,
        } => "ability_effect_search_any_land_to_hand".to_string(),
        AbilityEffectRecipe::SearchLibraryToHand { .. } => panic!(
            "SearchLibraryToHand currently supports only optional single-card reveal+shuffle"
        ),
        AbilityEffectRecipe::UntapTarget => "ability_effect_untap_target".to_string(),
        AbilityEffectRecipe::GainLifeBattlefieldSubtypeCount(subtype) => format!(
            "ability_effect_gain_life_battlefield_{}_count",
            subtype.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::PumpTargetBattlefieldSubtypeCount(subtype) => format!(
            "ability_effect_pump_target_battlefield_{}_count",
            subtype.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::PumpTargetByControlledSubtypeCount(subtype) => format!(
            "ability_effect_pump_target_by_controlled_{}_count",
            subtype.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::AttachSourceToTarget => {
            "ability_effect_attach_source_to_target".to_string()
        }
        AbilityEffectRecipe::AddStunCounterToOptionalTarget => {
            "ability_effect_add_stun_counter_to_optional_target".to_string()
        }
        AbilityEffectRecipe::DestroyTarget => "ability_effect_destroy_target".to_string(),
        AbilityEffectRecipe::DrawThenDiscard { draw, discard } => {
            format!("ability_effect_draw_{draw}_then_discard_{discard}")
        }
        AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking => {
            "ability_effect_put_source_onto_battlefield_tapped_and_attacking".to_string()
        }
        AbilityEffectRecipe::MoveAllTargetsToExile => {
            "ability_effect_move_all_targets_to_exile".to_string()
        }
        AbilityEffectRecipe::AddMinusOneMinusOneCounter => {
            "ability_effect_add_minus_one_minus_one_counter".to_string()
        }
        AbilityEffectRecipe::TransformSource => "ability_effect_transform_source".to_string(),
        AbilityEffectRecipe::Unearth => "ability_effect_unearth".to_string(),
        AbilityEffectRecipe::ReturnSourceFromGraveyard { tapped } => {
            format!("ability_effect_return_source_from_graveyard_tapped_{tapped}")
        }
        AbilityEffectRecipe::PreventTargetBlockingUntilEndOfTurn => {
            "ability_effect_prevent_target_blocking_until_end_of_turn".to_string()
        }
        AbilityEffectRecipe::PutPlusOneCounterOnSource => {
            "ability_effect_put_plus_one_counter_on_source".to_string()
        }
        AbilityEffectRecipe::PutPlusOneCounterOnSourceThenScry(count) => {
            format!("ability_effect_put_plus_one_counter_on_source_then_scry_{count}")
        }
        AbilityEffectRecipe::LookTopMayTakeCreatureToHandBottomRest {
            count,
            max_mana_value,
        } => format!("ability_effect_look_top_{count}_may_take_creature_mv_{max_mana_value}"),
        AbilityEffectRecipe::AddPlusOnePlusOneCounters(count) => {
            format!("ability_effect_add_plus_one_plus_one_counters_{count}")
        }
        AbilityEffectRecipe::SearchLibraryToBattlefieldTapped { filter } => format!(
            "ability_effect_search_{}_to_battlefield_tapped",
            library_search_filter_token(filter)
                .replace([':', '|'], "_")
                .to_ascii_lowercase()
        ),
        AbilityEffectRecipe::SearchLibraryUpToToBattlefield {
            filter,
            max,
            tapped,
        } => format!(
            "ability_effect_search_up_to_{max}_{}_to_battlefield_{}",
            library_search_filter_token(filter)
                .replace([':', '|'], "_")
                .to_ascii_lowercase(),
            if tapped { "tapped" } else { "untapped" }
        ),
        AbilityEffectRecipe::EachPlayerControllingNamedPermanentDrawsCard(name) => {
            format!(
                "ability_effect_each_player_controlling_{}_draws_card",
                name.chars()
                    .map(|c| if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    })
                    .collect::<String>()
            )
        }
        AbilityEffectRecipe::DrawThenLoseLife { draw, life } => {
            format!("ability_effect_draw_{draw}_lose_life_{life}")
        }
        AbilityEffectRecipe::ImpulseDraw { count, duration } => {
            format!(
                "ability_effect_impulse_{count}_{}",
                duration.to_ascii_lowercase()
            )
        }
        AbilityEffectRecipe::CreatureUpgrade(kind) => {
            format!(
                "ability_effect_creature_upgrade_{}",
                kind.to_ascii_lowercase()
            )
        }
        AbilityEffectRecipe::AnimateSource => "ability_effect_animate_source".to_string(),
        AbilityEffectRecipe::PumpTargetUntilEndOfTurn { power, toughness } => format!(
            "ability_effect_pump_target_{}_{}",
            signed_fn_token(power),
            signed_fn_token(toughness)
        ),
        AbilityEffectRecipe::PumpTargetAndGrantKeyword {
            power,
            toughness,
            keyword,
        } => format!(
            "ability_effect_pump_target_{}_{}_grant_{}",
            signed_fn_token(power),
            signed_fn_token(toughness),
            keyword.to_ascii_lowercase()
        ),
        AbilityEffectRecipe::StandardProgram(path) => format!(
            "ability_effect_program_{}",
            path.trim_start_matches("crate::").replace("::", "_")
        ),
    }
}

/// Function-name-safe spelling of a signed pump amount (`2`, `m1`).
fn signed_fn_token(value: i8) -> String {
    if value < 0 {
        format!("m{}", value.unsigned_abs())
    } else {
        value.to_string()
    }
}

fn activated_ability_face_for(name: &str, index: usize) -> Option<u8> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w03_v1::activated_ability_face_for(name, index) {
        return Some(value);
    }
    build_standard_v1::activated_ability_face_for(name, index)
        .or_else(|| build_eternal_v1::activated_ability_face_for(name, index))
}

/// Rust source for a card's activated abilities. `canonical` omits the
/// face of single-faced abilities so earlier catalogs keep their card
/// database identity byte for byte.
// Only an explicitly admitted full record selects this preparation. The
// historical Partial record still passes its original name and emits &[];
// no active metadata, numeric ID or catalog capability is changed here.
fn activated_recipe_key(card: &CardJson) -> &str {
    if card.name == "Ajani, Caller of the Pride"
        && card.engine_capability == EngineCapabilityJson::Full
    {
        "AjaniFullV42"
    } else {
        &card.name
    }
}

fn activated_abilities_src(name: &str, canonical: bool) -> String {
    let recipes = activated_ability_recipes_for(name);
    if recipes.is_empty() {
        return "&[]".to_string();
    }
    let abilities = recipes
        .iter()
        .enumerate()
        .map(|(index, recipe)| {
            let costs = recipe
                .cost
                .iter()
                .copied()
                .map(ability_cost_src)
                .collect::<Vec<_>>()
                .join(", ");
            let effect = ability_effect_fn_name(recipe.effect);
            let zone = recipe.activation_zone;
            let sorcery = recipe.sorcery_speed_only;
            let target_spec = recipe.target_spec;
            let activation_target_filter = recipe.activation_target_filter;
            let max_activations_per_turn = match recipe.max_activations_per_turn {
                Some(limit) => format!("Some({limit})"),
                None => "None".to_string(),
            };
            let face = match activated_ability_face_for(name, index) {
                Some(face) => format!(", face: Some({face})"),
                None if canonical => String::new(),
                None => ", face: None".to_string(),
            };
            format!(
                "ActivatedAbilityDef {{ cost: &[{costs}], target_spec: TargetSpec::{target_spec}, effect: {effect}, activation_zone: Zone::{zone}, sorcery_speed_only: {sorcery}, activation_target_filter: ActivationTargetFilter::{activation_target_filter}, max_activations_per_turn: {max_activations_per_turn}{face} }}"
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    format!("&[{abilities}]")
}

fn activated_abilities_for(name: &str) -> String {
    activated_abilities_src(name, false)
}

fn activated_abilities_token(name: &str) -> String {
    activated_ability_recipes_for(name)
        .iter()
        .enumerate()
        .map(|(index, recipe)| {
            let costs = recipe
                .cost
                .iter()
                .copied()
                .map(ability_cost_token)
                .collect::<Vec<_>>()
                .join(",");
            // Single-faced abilities omit the face so earlier catalogs keep
            // their tokens byte for byte.
            let face = activated_ability_face_for(name, index)
                .map_or_else(String::new, |face| format!(";face={face}"));
            format!(
                "zone={};sorcery={};target={};activation_filter={};max_per_turn={};cost=[{}];effect={}{face}",
                recipe.activation_zone.to_ascii_lowercase(),
                recipe.sorcery_speed_only,
                recipe.target_spec.to_ascii_lowercase(),
                recipe.activation_target_filter.to_ascii_lowercase(),
                recipe
                    .max_activations_per_turn
                    .map_or_else(|| "-".to_string(), |limit| limit.to_string()),
                costs,
                ability_effect_token(recipe.effect)
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// `Some` Plot cost source text (`CardDef::plot_cost`), verified against
/// Java (`PlotAbility`). Only Highway Robbery has one this increment
/// ("Plot {1}{R}").
fn plot_cost_for(name: &str) -> String {
    match name {
        "Highway Robbery" => cost_src("{1}{R}"),
        "Spinewoods Paladin" => cost_src("{3}{G}"),
        "Aloe Alchemist" => cost_src("{1}{G}"),
        "Slickshot Show-Off" => cost_src("{1}{R}"),
        // Pillage the Bog (Vintage Cube wave C1c): "Plot {1}{B}{G}".
        "Pillage the Bog" => cost_src("{1}{B}{G}"),
        _ => "None".to_string(),
    }
}

/// `Some` Madness cost source text (`CardDef::madness_cost`), verified
/// against Java (`MadnessAbility`). Only Fiery Temper has one this
/// increment ("Madness {R}").
fn madness_cost_for(name: &str) -> String {
    match name {
        "Fiery Temper" => cost_src("{R}"),
        _ => build_eternal_e6b_v1::madness_cost_for(name)
            .map_or_else(|| "None".to_string(), cost_src),
    }
}

/// `Some` second-mode source text (`CardDef::mode2`) for the symmetric
/// Elemental Blast/Pyroblast/Hydroblast family.
fn mode2_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w04_v1::mode2_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w06_v1::mode2_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::mode2_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    if name == "Gix's Command" {
        return "Some(ModeDef { target_spec: TargetSpec::None, effect: crate::effect::standard_selection_v1::gix_pair_1 })".into();
    }
    match special_for(name) {
        Special::ColorBlast {
            checked_color,
            filter_timing: BlastFilterTiming::Targeting,
        } => format!(
            "Some(ModeDef {{ target_spec: {}, effect: mode2_effect_destroy_target_permanent }})",
            checked_color.filtered_permanent_target_spec()
        ),
        Special::ColorBlast {
            checked_color,
            filter_timing: BlastFilterTiming::Resolution,
        } => format!(
            "Some(ModeDef {{ target_spec: TargetSpec::AnyPermanent, effect: mode2_effect_destroy_target_permanent_if_{} }})",
            checked_color.suffix()
        ),
        Special::SteelSabotage => "Some(ModeDef { target_spec: TargetSpec::ArtifactPermanent, effect: mode2_effect_return_target_permanent_to_owners_hand })".to_string(),
        Special::PiracyCharm => "Some(ModeDef { target_spec: TargetSpec::Creature, effect: mode2_effect_piracy_charm_pump })".to_string(),
        Special::CastIntoTheFire => "Some(ModeDef { target_spec: TargetSpec::ArtifactPermanent, effect: mode2_effect_cast_into_the_fire_exile_artifact })".to_string(),
        Special::ThrabenCharm => "Some(ModeDef { target_spec: TargetSpec::EnchantmentPermanent, effect: mode2_effect_thraben_charm_destroy_enchantment })".to_string(),
        Special::PhantomInterference => "Some(ModeDef { target_spec: TargetSpec::AnySpellOnStack, effect: mode2_effect_phantom_interference_counter })".to_string(),
        Special::BoostControlledOrCreateTokens { .. } => format!(
            "Some(ModeDef {{ target_spec: TargetSpec::None, effect: mode2_effect_create_tokens_{} }})",
            name.to_ascii_lowercase().replace([' ', '\''], "_")
        ),
        Special::Program { mode2: Some(mode), .. } => format!(
            "Some(ModeDef {{ target_spec: {}, effect: mode2_effect_program_{} }})",
            program_target_spec_src(mode.target),
            program_function_suffix(name)
        ),
        _ => build_eternal_v1::mode2_for(name).to_string(),
    }
}

/// Optional third printed mode, using the same stable mode index carried by
/// pending casts and stack items.
/// Phantom Interference's "both" mode shares the counter program; its Spirit
/// half runs first from `standard_keywords_v1::spree_mode_prelude`, since a
/// counter-unless-pays program must stay rooted.
fn mode3_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w04_v1::mode3_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w06_v1::mode3_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::mode3_for(name);
        if value != "None" {
            return value.to_string();
        }
    }
    if name == "Gix's Command" {
        return "Some(ModeDef { target_spec: TargetSpec::None, effect: crate::effect::standard_selection_v1::gix_pair_2 })".into();
    }
    if name == "Sheoldred's Edict" {
        return "Some(ModeDef { target_spec: TargetSpec::None, effect: mode3_effect_sheoldreds_edict })".to_string();
    }
    match special_for(name) {
        Special::PiracyCharm => "Some(ModeDef { target_spec: TargetSpec::AnyPlayer, effect: mode3_effect_piracy_charm_discard })".to_string(),
        Special::ThrabenCharm => "Some(ModeDef { target_spec: TargetSpec::UpToTwoPlayers, effect: mode3_effect_thraben_charm_exile_graveyards })".to_string(),
        Special::PhantomInterference => "Some(ModeDef { target_spec: TargetSpec::AnySpellOnStack, effect: mode2_effect_phantom_interference_counter })".to_string(),
        _ => build_eternal_v1::mode3_for(name).to_string(),
    }
}

/// Alternative spell characteristics for Omen cards. Sagu Wildling's
/// Roost Seek half is a green sorcery that searches for a basic land; the
/// shared engine cast-method path owns its successful source shuffle.
fn omen_for(name: &str) -> String {
    match name {
        "Sagu Wildling" => {
            "Some(OmenDef { cost: Cost { pips: &[Pip::Colored(ManaColor::G)], generic: 0, x_count: 0 }, types: &[CardType::Sorcery], target_spec: TargetSpec::None, effect: omen_effect_search_basic_land })".to_string()
        }
        "Stormshriek Feral" => {
            "Some(OmenDef { cost: Cost { pips: &[Pip::Colored(ManaColor::R)], generic: 1, x_count: 0 }, types: &[CardType::Sorcery], target_spec: TargetSpec::None, effect: ability_effect_program_eternal_pauper_pf2b_v1_flush_out })".to_string()
        }
        _ => "None".to_string(),
    }
}

fn omen_effect_recipe_for(name: &str) -> Option<AbilityEffectRecipe> {
    match name {
        "Sagu Wildling" => Some(AbilityEffectRecipe::SearchLibraryToHand {
            filter: LibrarySearchFilterRecipe::BasicLand,
            min_targets: 0,
            max_targets: 1,
            reveal_selected: true,
            shuffle: true,
        }),
        "Stormshriek Feral" => Some(AbilityEffectRecipe::StandardProgram(
            "crate::eternal_pauper_pf2b_v1::flush_out",
        )),
        _ => None,
    }
}

/// Alternative spell characteristics for Adventure cards. Fang Dragon's
/// Forktail Sweep half is a red sorcery dealing 1 damage to each creature its
/// controller doesn't control -- the shared engine cast-method path owns
/// exiling the physical card (with `ObjectStateV4::on_adventure = true`)
/// instead of its ordinary graveyard departure.
fn adventure_for(name: &str) -> String {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::adventure_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Questing Druid" => "Some(AdventureDef { name: \"Seek the Beast\", cost: Cost { pips: &[Pip::Colored(ManaColor::R)], generic: 1, x_count: 0 }, types: &[CardType::Instant], target_spec: TargetSpec::None, effect: ability_effect_impulse_2_untilownersnextendstep })".to_string(),
        "Mosswood Dreadknight" => "Some(AdventureDef { name: \"Dread Whispers\", cost: Cost { pips: &[Pip::Colored(ManaColor::B)], generic: 1, x_count: 0 }, types: &[CardType::Sorcery], target_spec: TargetSpec::None, effect: ability_effect_draw_1_lose_life_1 })".to_string(),
        "Imodane's Recruiter" => "Some(AdventureDef { name: \"Train Troops\", cost: Cost { pips: &[Pip::Colored(ManaColor::W)], generic: 4, x_count: 0 }, types: &[CardType::Sorcery], target_spec: TargetSpec::None, effect: ability_effect_create_knight_vigilance_token_2 })".to_string(),
        "Virtue of Loyalty" => "Some(AdventureDef { name: \"Ardenvale Fealty\", cost: Cost { pips: &[Pip::Colored(ManaColor::W)], generic: 1, x_count: 0 }, types: &[CardType::Instant], target_spec: TargetSpec::None, effect: ability_effect_create_knight_vigilance_token_1 })".to_string(),
        "Fang Dragon" => {
            "Some(AdventureDef { name: \"Forktail Sweep\", cost: Cost { pips: &[Pip::Colored(ManaColor::R)], generic: 1, x_count: 0 }, types: &[CardType::Sorcery], target_spec: TargetSpec::None, effect: ability_effect_damage_all_creatures_opponent_controlled_1 })".to_string()
        }
        _ => match build_eternal_s1d_v1::adventure_for(name) {
            "None" => build_eternal_p2c_v1::adventure_for(name),
            adventure => adventure.to_string(),
        },
    }
}

fn adventure_effect_recipe_for(name: &str) -> Option<AbilityEffectRecipe> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w02_v1::adventure_effect_recipe_for(name) {
        return Some(value);
    }
    match name {
        "Questing Druid" => Some(AbilityEffectRecipe::ImpulseDraw {
            count: 2,
            duration: "UntilOwnersNextEndStep",
        }),
        "Mosswood Dreadknight" => Some(AbilityEffectRecipe::DrawThenLoseLife { draw: 1, life: 1 }),
        "Imodane's Recruiter" => Some(AbilityEffectRecipe::CreateTokens {
            token: "Knight Vigilance Token",
            count: 2,
        }),
        "Virtue of Loyalty" => Some(AbilityEffectRecipe::CreateTokens {
            token: "Knight Vigilance Token",
            count: 1,
        }),
        "Fang Dragon" => Some(AbilityEffectRecipe::DamageAllCreatures {
            amount: 1,
            filter: CreatureEffectFilterRecipe::OpponentControlled,
        }),
        _ => build_eternal_s1d_v1::adventure_effect_recipe_for(name)
            .or_else(|| build_eternal_p2c_v1::adventure_effect_recipe_for(name)),
    }
}

/// Card names whose Adventure creature face has its own visible name
/// distinct from the front (physical) card's own name -- see
/// `card_id_by_visible_name`'s face-2 arm.
fn adventure_face_name_for(name: &str) -> Option<&'static str> {
    #[cfg(feature = "popular-202612-fixtures")]
    if let Some(value) = build_popular_w02_v1::adventure_face_name_for(name) {
        return Some(value);
    }
    match name {
        "Questing Druid" => Some("Seek the Beast"),
        "Mosswood Dreadknight" => Some("Dread Whispers"),
        "Imodane's Recruiter" => Some("Train Troops"),
        "Virtue of Loyalty" => Some("Ardenvale Fealty"),
        "Fang Dragon" => Some("Forktail Sweep"),
        _ => build_eternal_s1d_v1::adventure_face_name_for(name)
            .or_else(|| build_eternal_p2c_v1::adventure_face_name_for(name)),
    }
}

/// True iff this permanent can't be blocked by creatures controlled by
/// whoever currently holds the monarchy -- see
/// `CardDef::cant_be_blocked_by_monarchs_creatures`'s doc.
fn cant_be_blocked_by_monarchs_creatures_for(name: &str) -> bool {
    name == "Azure Fleet Admiral"
}

/// Minimum number of creatures required to block one attacker. The engine
/// treats zero/one as ordinary blocking and enforces larger values against
/// the complete declaration, with Troll of Khazad-dum requiring three.
fn minimum_blockers_for(name: &str) -> u8 {
    match name {
        "Troll of Khazad-dum" => 3,
        _ => 1,
    }
}

/// Renders a mana cost string straight to a `Cost { .. }` literal wrapped in
/// `Some(..)`, for the one-off cost tables above (`plot_cost_for`/
/// `madness_cost_for`) that aren't full `CardJson` records.
fn cost_src(mana_cost: &str) -> String {
    let (pips, generic, x_count) = parse_cost(mana_cost);
    format!(
        "Some(Cost {{ pips: &[{}], generic: {generic}, x_count: {x_count} }})",
        pips.join(", ")
    )
}

fn generic_cost_reduction_for(name: &str) -> &'static str {
    match name {
        "Embercleave" => "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerAttackingCreatures })",
        "Witchstalker Frenzy" => "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::CreaturesAttackedThisTurn })",
        "Ghalta, Primal Hunger" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerCreatureTotalPower })"
        }
        "Arcane Epiphany" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerHasPermanentSubtype(Subtype::Wizard) })"
        }
        "Claws Out" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerBattlefieldSubtype(Subtype::Cat) })"
        }
        "Luminous Rebuke" => {
            "Some(GenericCostReductionDef { generic_per_count: 3, count: DynamicCountDef::SpellTargetsTappedCreature })"
        }
        "Myr Enforcer"
        | "Thoughtcast"
        | "Refurbished Familiar"
        | "Utrom Monitor"
        | "Gearseeker Serpent"
        | "Emry, Lurker of the Loch"
        | "Memory Guardian" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerBattlefieldAnyType(&[CardType::Artifact]) })"
        }
        "Cryptic Serpent" | "Tolarian Terror" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerGraveyardAnyType(&[CardType::Instant, CardType::Sorcery]) })"
        }
        "Deem Inferior" => {
            "Some(GenericCostReductionDef { generic_per_count: 1, count: DynamicCountDef::ControllerDrawsThisTurn })"
        }
        "Of One Mind" => {
            "Some(GenericCostReductionDef { generic_per_count: 2, count: DynamicCountDef::ControllerHasCreatureWithAndWithoutSubtype(Subtype::Human) })"
        }
        _ => build_eternal_p2c_v1::generic_cost_reduction_for(name),
    }
}

/// Whether the spell program reads "the amount of mana spent to cast this
/// spell". Derived from the hashed program recipe, so it needs no separate
/// canonical token.
fn records_mana_spent_for(name: &str) -> bool {
    matches!(special_for(name), Special::Program { recipe, .. } if recipe.contains("ManaSpentToCast"))
}

fn spell_cannot_be_countered_for(card: &CardJson) -> bool {
    card.mechanics
        .iter()
        .any(|mechanic| mechanic == "cant_be_countered")
}

fn ward_cost_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w08_v1::ward_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Tolarian Terror" | "Cackling Prowler" => "Some(WardCostDef::Generic(2))",
        "Koma, World-Eater" => "Some(WardCostDef::Generic(4))",
        "Axebane Ferox" => "Some(WardCostDef::CollectEvidence(4))",
        "Brutal Cathar" => "Some(WardCostDef::BackFacePayLife(3))",
        "Sire of Seven Deaths" => "Some(WardCostDef::PayLife(7))",
        "Zul Ashur, Lich Lord" => "Some(WardCostDef::PayLife(2))",
        "Graveyard Trespasser" => "Some(WardCostDef::DiscardCard)",
        _ => match build_standard_v1::ward_cost_for(name) {
            "None" => build_eternal_lurrus_v1::ward_cost_for(name),
            ward => ward,
        },
    }
}

/// Rust source for an `equipment_for` profile. Profiles written before
/// `EquipmentDef::pt_controller_turn_only` existed omit the field, so their
/// card-database canon (which hashes the `equipment_for` text) is unchanged;
/// the omitted field defaults to `false` here.
fn equipment_src(profile: &str) -> String {
    if profile == "None" || profile.contains("pt_controller_turn_only") {
        profile.to_string()
    } else {
        profile.replacen(
            "granted_activated_ability:",
            "pt_controller_turn_only: false, granted_activated_ability:",
            1,
        )
    }
}

fn equipment_for(name: &str) -> &'static str {
    match name {
        "Embercleave" | "Leyline Axe" => "Some(EquipmentDef { power_delta: 1, toughness_delta: 1, add_subtype: None, controller_turn_keywords: Keywords(Keywords::DOUBLE_STRIKE.0 | Keywords::TRAMPLE.0), other_turn_keywords: Keywords(Keywords::DOUBLE_STRIKE.0 | Keywords::TRAMPLE.0), noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Celestial Armor" => "Some(EquipmentDef { power_delta: 2, toughness_delta: 0, add_subtype: None, controller_turn_keywords: Keywords::FLYING, other_turn_keywords: Keywords::FLYING, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Black Mage's Rod" => "Some(EquipmentDef { power_delta: 1, toughness_delta: 0, add_subtype: Some(Subtype::Wizard), controller_turn_keywords: Keywords::NONE, other_turn_keywords: Keywords::NONE, noncreature_spell_damage_to_each_opponent: 1, job_select: true, granted_activated_ability: None })",
        "Hunter's Blowgun" => "Some(EquipmentDef { power_delta: 1, toughness_delta: 1, add_subtype: None, controller_turn_keywords: Keywords::DEATHTOUCH, other_turn_keywords: Keywords::REACH, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Adventuring Gear" => "Some(EquipmentDef { power_delta: 0, toughness_delta: 0, add_subtype: None, controller_turn_keywords: Keywords::NONE, other_turn_keywords: Keywords::NONE, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Goldvein Pick" => "Some(EquipmentDef { power_delta: 1, toughness_delta: 1, add_subtype: None, controller_turn_keywords: Keywords::NONE, other_turn_keywords: Keywords::NONE, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Quick-Draw Katana" => "Some(EquipmentDef { power_delta: 2, toughness_delta: 0, add_subtype: None, controller_turn_keywords: Keywords::FIRST_STRIKE, other_turn_keywords: Keywords::NONE, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None, pt_controller_turn_only: true })",
        "Swiftfoot Boots" => "Some(EquipmentDef { power_delta: 0, toughness_delta: 0, add_subtype: None, controller_turn_keywords: Keywords(Keywords::HEXPROOF.0 | Keywords::HASTE.0), other_turn_keywords: Keywords(Keywords::HEXPROOF.0 | Keywords::HASTE.0), noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Cori-Steel Cutter" => "Some(EquipmentDef { power_delta: 1, toughness_delta: 1, add_subtype: None, controller_turn_keywords: Keywords(Keywords::TRAMPLE.0 | Keywords::HASTE.0), other_turn_keywords: Keywords(Keywords::TRAMPLE.0 | Keywords::HASTE.0), noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: None })",
        "Viridian Longbow" => "Some(EquipmentDef { power_delta: 0, toughness_delta: 0, add_subtype: None, controller_turn_keywords: Keywords::NONE, other_turn_keywords: Keywords::NONE, noncreature_spell_damage_to_each_opponent: 0, job_select: false, granted_activated_ability: Some(GrantedActivatedAbilityDef { cost: &[CostComponent::Tap], target_spec: TargetSpec::AnyTarget, effect: longbow_ping }) })",
        "Fishing Pole" => "Some(crate::fishing_pole_v39::profile())",
        _ => match build_standard_v1::equipment_for(name) {
            "None" => build_eternal_v1::equipment_for(name),
            profile => profile,
        },
    }
}

fn attachment_for(name: &str) -> &'static str {
    match name {
        "Bind the Monster" => "Some(AttachmentDef::AuraCreature { prevents_untap: true })",
        "Witness Protection" => "Some(AttachmentDef::AuraCreatureOverride(CreatureCharacteristicsOverrideDef { name: \"Legitimate Businessperson\", subtype: Subtype::Citizen, colors: &[ManaColor::G, ManaColor::W], power: 1, toughness: 1, loses_abilities: true }))",
        "Imprisoned in the Moon" => "Some(AttachmentDef::AuraLandOverride)",
        "Twinblade Blessing" => "Some(AttachmentDef::AuraCreatureStatic(AuraCreatureStaticDef { power: 0, toughness: 0, keywords: Keywords::DOUBLE_STRIKE, per_controlled_subtype: None }))",
        "Monster Role Token" => "Some(AttachmentDef::AuraCreatureStatic(AuraCreatureStaticDef { power: 1, toughness: 1, keywords: Keywords::TRAMPLE, per_controlled_subtype: None }))",
        "Zoetic Glyph" => "Some(AttachmentDef::AuraArtifactAnimation(AnimationDef { power:5, toughness:4, artifact:false, colors:&[], subtypes:&[Subtype::Golem], keywords:Keywords::NONE, until_end_of_turn:false }))",
        "Blanchwood Armor" => "Some(AttachmentDef::AuraCreatureStatic(AuraCreatureStaticDef { power: 1, toughness: 1, keywords: Keywords::NONE, per_controlled_subtype: Some(Subtype::Forest) }))",
        _ => match build_eternal_s1d_v1::attachment_for(name) {
            "None" => build_eternal_e6a_v1::attachment_for(name),
            attachment => attachment,
        },
    }
}

fn optional_additional_cost_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w07_v1::optional_additional_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w04_v1::optional_additional_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w02_v1::optional_additional_cost_for(name);
        if value != "None" {
            return value;
        }
    }
    match name {
        "Extract a Confession" | "Vitu-Ghazi Inspector" => {
            "Some(OptionalAdditionalCostDef::CollectEvidence { minimum_mana_value: 6 })"
        }
        "Troublemaker Ouphe" => "Some(OptionalAdditionalCostDef::Bargain)",
        "Make Disappear" => "Some(OptionalAdditionalCostDef::Casualty(1))",
        _ => build_eternal_e5a_v1::optional_additional_cost_for(name),
    }
}

fn changeling_for(name: &str) -> bool {
    name == "Masked Vandal"
        || name == "Webweaver Changeling"
        || name == "Rooftop Percher"
        || build_eternal_e5b_v1::changeling_for(name)
}

/// True iff this card has Delve (702.65) -- see `CardDef::delve`'s doc.
fn delve_for(name: &str) -> bool {
    name == "Gurmag Angler" || build_eternal_v1::delve_for(name)
}

/// Stable semantic binding for definition-owned triggered abilities. Runtime
/// construction lives in trigger.rs, while this token makes each selected
/// event, target, and effect part of the generated card database identity.
fn trigger_recipe_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    for lookup in [
        build_popular_w02_v1::trigger_recipe_for,
        build_popular_w07_v1::trigger_recipe_for,
        build_popular_w04_v1::trigger_recipe_for,
        build_popular_w03_v1::trigger_recipe_for,
        build_popular_w08_v1::trigger_recipe_for,
        build_popular_w05_v1::trigger_recipe_for,
        build_popular_w01_v1::trigger_recipe_for,
        build_popular_w06_v1::trigger_recipe_for,
        build_popular_w09_v1::trigger_recipe_for,
        build_popular_w10_v1::trigger_recipe_for,
    ] {
        let recipe = lookup(name);
        if !recipe.is_empty() {
            return recipe;
        }
    }
    match name {
        "Etali, Primal Storm" => "actual_source_attacks:captured_source_incarnation_controller:non_target:simultaneous_top_card_of_each_player_library_to_exile:empty_library_no_move:lands_remain_exiled:optional_nonland_casts_in_any_order_during_same_resolution:exact_exile_incarnations:free_base_cost_XZero_all_additional_costs_and_targets:decline_leaves_rest_exiled",
        "Thousand-Year Storm" => "ownInstantOrSorceryCast:capturedOriginalSpellAndObserverController:priorOwnCastsThisTurnExcludeCurrentAndCopies:mandatoryCopies:optionalEachTargetSlot",
        "Sphinx of Forgotten Lore" => "attacks:original_source_controller_and_incarnation:target_instant_or_sorcery_card_in_own_graveyard:until_actual_cleanup_flashback_equal_card_mana_cost:distinct_native_granted_cost_selection:normal_additional_costs_and_flashback_departure",
        "Quilled Greatwurm" => "controlled_creature_combat_damage_during_own_turn:actual_native_wave_completion:sum_final_positive_damage_by_original_creature:each_effective_observer:untargeted_same_incarnation_counters:current_recipient_controller_placement_replacements",
        "Lathril, Blade of the Elves" => "actual_positive_final_combat_damage_to_player:original_source_incarnation_controller:mandatory_untargeted:that_many_elf_warrior_tokens:single_original_batch_with_placement_replacements",
        "Consuming Aberration" => "controller_cast_spell:mandatory:untargeted_each_opponent:reveal_library_through_first_land_or_entire_remaining_library:owner_orders_revealed_cards_into_graveyard:original_source_controller_incarnation:copies_are_not_casts",
        "Curator of Destinies" => "actual_entry_capture:original_controller_and_incarnation:source_need_not_survive:private_look_top5:separate_face_down_up:reveal_only_up:opponent_non_target_choice:chosen_pile_hand_then_owner_ordered_other_graveyard",
        "Sphinx's Tutelage" => "successful_controller_draw:one_event_time_observer_roster_per_actual_card:original_source_incarnation_controller:target_opponent_at_announcement:response_window:mill2_as_one_original_pair:owner_ordered_graveyard:repeat_iff_exactly_two_nonland_cards_share_at_least_one_color:zero_one_colorless_land_disjoint_stop:source_departure_or_later_control_does_not_change_captured_trigger",
        "Zimone, Paradox Sculptor" => "beginning_captured_controller_combat:captured_source_incarnation_controller:zero_to_two_distinct_controlled_effective_creature_targets:original_target_slots_and_current_exact_incarnation_legality:put_one_plus_one_counter_on_each_legal_target:normal_counter_placement_replacements:checked_widths",
        "Tinybones, Bauble Burglar" => "actual_opponent_discard:captured_original_observer_source_controller_and_physical_discard_incarnation:untargeted_original_graveyard_only_to_exile_with_stash:any_current_source_grants_own_turn_unowned_exile_play_and_original_pip_any_type_mana:3B_T_sorcery_opponent_discard",
        "Drakuseth, Maw of Flames" => "source_attacks:captured_source_incarnation_controller:mandatory_first_any_target_four:zero_to_two_other_distinct_any_targets_three_each:original_positional_target_contracts:individual_legality:one_damage_batch_before_sba",
        "Alesha, Who Laughs at Fate" => "source_attacks:plus_one_counter_exact_source:1;beginning_captured_controller_end_step:intervening_raid_declaration_this_turn:target_own_graveyard_creature_mana_value_at_most_original_source_current_power_or_lki:mandatory_target_before_response_window:captured_controller_costless_may_return_at_resolution:decline_no_zone_change:return_exact_target_graveyard_incarnation_to_owner_battlefield",
        "Nine-Lives Familiar" => "genuine_cast_entry_eight_revival_counters;dies_if_exact_departure_lki_revival_positive;death_trigger_resolution_schedules_one_future_any_end_step;return_exact_graveyard_incarnation_under_captured_ability_controller_with_one_fewer_revival_counter_and_entry_replacements_once",
        "Valkyrie's Call" => "controlled_nontoken_nonangel_effective_creature_dies:capture_source_controller_and_exact_departure:resolve_return_exact_graveyard_incarnation_under_physical_owner:plus_one_counter_replacements_once:additive_angel_and_flying_to_new_incarnation_until_zone_change",
        "Perforating Artist" => "beginning_captured_controller_end_step:intervening_raid_actual_declaration_turn_history:resolution_recheck:opponent_non_target_exact_incarnation_controlled_nonland_sacrifice_otherwise_private_discard_otherwise_lose_life:3:definition_owned_branch_and_closed_stage:actual_sacrifice_and_discard_replacements",
        "Niv-Mizzet, Visionary" => "source_you_control_deals_final_positive_noncombat_damage_to_opponent:draw_original_trigger_controller_exact_committed_full_width_amount:receipt_bound_to_damage_and_stack_item:control_changes_after_trigger_do_not_retarget:you_have_no_maximum_hand_size_while_currently_controlled_and_abilities_active",
        "Midnight Snack" => "beginning_original_controller_end_step:intervening_raid_actual_declaration_turn_history:capture_and_resolution_recheck:create_food_token_for_original_controller:1",
        "Restless Prairie" => "attacks:other_controlled_creatures_plus_one_one_eot",
        "Restless Vinestalk" => "attacks:up_to_one_other_creature_base_three_three_eot",
        "Restless Bivouac" => "attacks:controlled_creature_plus_one_counter:1",
        "Restless Cottage" => "attacks:create_food:exile_up_to_one_target_graveyard_card",
        "Restless Fortress" => "attacks:defending_player_loses_two:gain_two",
        "Restless Reef" => "attacks:target_player_mills_four",
        "Restless Ridgeline" => "attacks:another_attacker_plus_two_zero:untap",
        "Skyknight Squire" => "other_controlled_effective_creature_enters:token_or_nontoken:plus_one_counter_on_exact_bound_source:1:untargeted",
        "Brineborn Cutthroat" => "controller_cast_spell_during_opponent_turn:plus_one_counter_on_bound_source:1",
        "Nessian Hornbeetle" => "beginning_controller_combat_if_other_creature_effective_power_at_least:4:recheck_at_resolution:plus_one_counter_on_bound_source:1",
        "Micromancer" => "etb:may_search_library:instant_or_sorcery_mana_value:1:reveal_to_hand:shuffle:fail_to_find_allowed",
        "Skyship Buccaneer" => "self_etb:intervening_if_captured_controller_declared_attackers_this_turn:declaration_history_round_and_active_seat:recheck_at_resolution:draw_controller:1",
        "Gorehorn Raider" => "self_etb:independent_original_entry_controller:raid_capture_and_recheck:any_target_player_creature_planeswalker:damage2",
        "Gutless Plunderer" => "self_etb:independent_original_entry_controller:raid_capture_and_recheck:private_look3:keep0_or1_top:rest_ordered_graveyard:exact_committed_library",
        "Arahbo, the First Fang" => "self_or_other_controlled_nontoken_effective_cat_permanent_enters:original_beneficiary:create_white_cat_creature_token:1/1:other_controlled_cat_creatures_plus1_plus1",
        "Strongbox Raider" => "self_etb:original_controller:raid_capture_and_recheck:exile_top2:choose_exact_one_new_exile:ordinary_play_until_holder_next_cleanup",
        "Stromkirk Bloodthief" => "controller_end_step:intervening_opponent_actual_life_loss_this_turn:target_controlled_vampire_permanent:counter:plus1_plus1:1:captured_controller_recheck",
        "Authority of the Consuls" => "opponent_creature_entry:actual_zonechange_or_create_token:captured_controller:gain_life_1;static:opponent_creatures_enter_tapped:active_printed_ability",
        "Searslicer Goblin" => "beginning_captured_controller_end_step:intervening_if_captured_controller_declared_attackers_this_turn:declaration_history_round_and_active_seat:recheck_at_resolution:create_goblin_token_for_captured_controller:1:untapped:nonattacking:no_haste",
        "Ruby, Daring Tracker" => "source_attacks_while_controller_has_effective_power_at_least:4:bound_source_pump_until_end_of_turn:2:2",
        "Courageous Goblin" => "source_attacks_while_controller_has_effective_power_at_least:4:bound_source_pump_until_end_of_turn:1:0:menace_on_exact_trigger_source",
        "Ashroot Animist" => "attack:another_controlled_creature:trample_and_boost_until_cleanup:power_sample_once_resolution:same_source_or_actual_departure_lki:nonnegative:exact_source_target_incarnations",
        "Frenzied Goblin" => "source_declared_attacker:target_creature_at_placement:may_pay_R_at_resolution:if_paid_exact_target_cannot_block_until_cleanup:captured_controller:full_target_recheck",
        "Vampire Gourmand" => "source_declared_attacker:untargeted:captured_controller_may_sacrifice_another_creature_at_resolution:if_successful_draw_controller:1_and_exact_source_cannot_be_blocked_until_cleanup",
        "Bloodthirsty Conqueror" => "actual_opponent_positive_life_loss_operation:sum_by_player:post_event_active_source_before_SBA:mandatory_saved_amount_gain_original_controller:exact_occurrence_publication_removal_gain_completion",
        "Drake Hatcher" => "cast_noncreature:source_gets_+1/+1_until_end_of_turn;source_combat_damage_to_player:save_actual_final_damage_amount:put_that_many_incubation_on_same_source_incarnation",
        "High-Society Hunter" => "source_declared_attacker:untargeted:captured_controller_may_sacrifice_another_creature_at_resolution:if_successful_counter_exact_original_source:+1/+1;prebatch_each_other_nontoken_creature_dies:any_controller:draw_captured_source_controller:1:including_simultaneous_source_death",
        "Wardens of the Cycle" => "controller_end_step:intervening_if_creature_died_this_turn:mode_at_placement:gain_controller_life:2|draw_controller:1_then_lose_controller_life:1:recheck_morbid_in_each_branch:untargeted",
        "Archmage of Runes" => "cast_instant_or_sorcery:draw_controller:1",
        "Billowing Shriekmass" => "etb:mill_controller_library:3:private_ordering_exact_incarnations",
        "Dreadwing Scavenger" => "etb_or_source_declared_attacker:draw_controller:1:then_discard_controller:1",
        "Mischievous Pup" => "etb:return_up_to_one_other_controlled_permanent_to_owners_hand:source_incarnation_exclusion",
        "Felidar Savior" => "etb:up_to_two_other_controlled_creatures:one_plus_one_counter_each:captured_source_incarnation:individual_full_target_legality",
        "Armasaur Guide" => "controller_declares_at_least_three_attackers:one_trigger:target_controlled_creature:one_plus_one_counter",
        "Arbiter of Woe" => "etb:discard_opponent:1:lose_life_opponent:2:draw_controller:1:gain_life_controller:2:ordered_sequence",
        "Apothecary Stomper" => "etb:mode_before_targets:controlled_creature_plus_one_counters:2|gain_controller_life:4",
        "Embercleave" => "etb:mandatory_target_controlled_creature:attach_exact_source_incarnation:full_target_recheck",
        "Celestial Armor" => "etb:target_controlled_creature:attach_exact_source:then_grant_hexproof_indestructible_until_end_of_turn",
        "Wildwood Scourge" => "xg_zero_zero_hydra:enters_with_paid_x_plus_one_counters:counter_event_time:another_controlled_creature:exclude_effective_hydra:one_or_more_counters_one_trigger:regardless_counter_placing_player:one_counter_exact_bound_source_incarnation",
        "Mossborn Hydra" => "controlled_land_enters:double_plus_one_counters_on_bound_source",
        "Exemplar of Light" => "controller_gains_positive_life:counter_on_bound_source:1;controller_places_plus_one_counters_on_source:draw:1:limit_per_turn:1",
        "Vanguard Seraph" => "controller_first_positive_life_gain_each_turn:anchored_history:event_time_source_controller_incarnation_capture:unprocessed_positive_gain_suffix:after_resolution_apnap:surveil:1",
        "Cat Collector" => "etb:create_food:1;controller_first_positive_life_gain_own_turn:anchored_history:event_time_source_controller_incarnation_capture:unprocessed_positive_gain_suffix:after_resolution_apnap:create_white_1_1_cat:1",
        "Mischievous Mystic" => "controller_draws_nth_card_this_turn:2:create_faerie_token:1",
        "Homunculus Horde" | "Homunculus Horde Token" => "controller_draws_nth_card_this_turn:2:copy_source_current_copiable_values_or_original_battlefield_departure_lki:captured_trigger_controller:replacement_batch",
        "Koma, World-Eater" => "source_combat_damage_to_player:create_blue_3_3_serpent_coil_tokens:4:one_simultaneous_entry_batch",
        "Slumbering Cerberus" => "printed_active:does_not_untap_during_current_controller_untap_step:beginning_each_end_step:intervening_if_creature_died_this_turn:recheck_morbid:untap_captured_source_owner_battlefield_incarnation:stun_replacement:untargeted",
        "Cackling Prowler" => "beginning_controller_end_step_if_creature_died_this_turn:recheck_morbid:plus_one_counter_on_bound_source:1",
        "Needletooth Pack" => "beginning_controller_end_step_if_creature_died_this_turn:recheck_morbid:mandatory_controlled_creature_target:exact_incarnation:plus_one_counters:2",
        "Hare Apparent" => "etb:captured_controller:resolution_count_other_controlled_creatures_effective_name:Hare Apparent:exclude_captured_source_incarnation:create_white_1_1_Rabbit_Token:snapshot_once:one_simultaneous_entry_batch:untargeted:any_number_in_limited_deck",
        "Sylvan Scavenging" => "beginning_controller_end_step:mode_before_targets:controlled_creature_plus_one_counter:1|resolution_controls_creature_power_at_least:4:create_green_3_3_raccoon_token:1",
        "Kiora, the Rising Tide" => "etb:draw:2:then_discard:2;attacks_if_controller_graveyard_cards_at_least:7:recheck_threshold:optional_create_legendary_blue_8_8_octopus_scion:1",
        "Sun-Blessed Healer" => "etb_if_kicked:recheck_kicked:return_own_graveyard_nonland_permanent_mana_value_at_most:2",
        "Blossoming Sands"
        | "Thornwood Falls"
        | "Bloodfell Caves"
        | "Dismal Backwater"
        | "Jungle Hollow"
        | "Rugged Highlands"
        | "Scoured Barrens"
        | "Swiftwater Cliffs"
        | "Tranquil Cove"
        | "Wind-Scarred Crag" => "etb:gain_life:1",
        "Ajani's Pridemate" => "controller_gains_positive_life:counter_on_bound_source:1",
        "Marauding Blight-Priest" => "controller_gains_positive_life:opponent_loses_life:1",
        "Sanguine Syphoner" => "source_declared_attacker:opponent_loses_life:1:then_controller_gains_life:1",
        "Helpful Hunter" => "etb:draw:1",
        "Prideful Parent" => "etb:create_white_1_1_cat_token:1",
        "Icewind Elemental" => "etb:draw:1:then_discard:1",
        "Burglar Rat" => "etb:opponent_discards:1",
        "Infestation Sage" => "dies:create_black_green_1_1_flying_insect_token:1",
        "Wary Thespian" => "etb_and_dies:surveil:1",
        "Firebrand Archer" => "cast_noncreature:damage_opponent:1",
        "Balmor, Battlemage Captain" => "cast_instant_or_sorcery:boost_controlled_creatures:1:0:trample:end_of_turn",
        "Firespitter Whelp" => "cast_noncreature_or_dragon:damage_opponent:1",
        "Spitfire Lagac" => "controlled_land_enters:damage_opponent:1",
        "Dragon Trainer" => "etb:create_red_4_4_flying_dragon:1",
        "Resolute Reinforcements" => "etb:create_white_1_1_soldier:1",
        "Faerie Dreamthief" => "etb:surveil:1",
        "Teething Wurmlet" => "controlled_artifact_enters:gain_life:1;first_resolution_each_turn:source_counter:1",
        "Surrak, Elusive Hunter" => "opponent_targets_controlled_creature_or_creature_spell:draw:1",
        "Bloodtithe Harvester" => "etb:create_blood_token:1",
        "Imodane's Recruiter" => "etb:boost_controlled_creatures:1:0:haste:end_of_turn",
        "Virtue of Loyalty" => "beginning_controller_end_step:counter_controlled_creatures_then_untap_them",
        "Mosswood Dreadknight" => "dies:exact_graveyard_adventure_permission:until_end_controller_next_turn",
        "Questing Druid" => "cast_spell_with_color:white_blue_black_or_red:counter_source:1",
        "Floodpits Drowner" => "etb:target_opponent_creature:tap:stun_counter:1",
        "Essence Channeler" => "gain_life:counter_source:1;dies:transfer_all_source_counters:target_controlled_creature",
        "Brightglass Gearhulk" => "etb:may_search_library:up_to_two:artifact_creature_enchantment_mv_at_most_one:reveal_hand_shuffle",
        "Tishana's Tidebinder" => "etb:counter_up_to_one_stack_ability:source_permanent_loses_abilities_while_tidebinder_remains",
        "Sandstorm Salvager" => "etb:create_golem_token:1",
        "Glissa Sunslayer" => "combat_damage_player:choose_one:draw_lose_one:destroy_enchantment:remove_up_to_three_counters",
        "Tranquil Frillback" => "etb:pay_green_up_to_three:reflexive_choose_up_to_paid_modes:destroy_artifact_enchantment:exile_player_graveyard:gain_four_life",
        "Zoraline, Cosmos Caller" => "controlled_bat_attacks:gain_one;etb_or_attacks:may_pay_white_black_two_life:reflexive_reanimate_nonland_permanent_mv_at_most_three_with_finality",
        "Preacher of the Schism" => "attacks_player_with_most_life:create_white_vampire_token;attacks_while_controller_most_life:draw:1:lose_life:1",
        "Tough Cookie" => "etb:create_food_token:1",
        "Kellan, Planar Trailblazer" => "granted_combat_damage_player:impulse:1:end_of_turn",
        "Spyglass Siren" => "etb:create_map_token:1",
        "Dark Confidant" => "beginning_controller_upkeep:reveal_top_to_hand:lose_life_equal_mana_value",
        "Sheoldred, the Apocalypse" => "controller_draws:gain_life:2;opponent_draws:lose_life:2",
        "Elfsworn Giant" => "controlled_land_enters:create_elf_warrior:1",
        "Eager Trufflesnout" => "source_combat_damage_to_player:create_food:1",
        "Rite of the Dragoncaller" => "cast_instant_or_sorcery:create_red_5_5_flying_dragon:1",
        "Elementalist Adept" => "cast_noncreature:pump_bound_source:1:1:end_of_turn",
        "Lightshell Duo" => "etb:surveil:2;cast_noncreature:pump_bound_source:1:1:end_of_turn",
        "Cephalid Inkmage" => "etb:surveil:3;static:controller_graveyard_cards_at_least:7:source_cant_be_blocked",
        "Crypt Feaster" => "attacks_if_controller_graveyard_cards_at_least:7:recheck_threshold:pump_bound_source:2:0:end_of_turn",
        "Erudite Wizard" => "controller_draws_nth_card_this_turn:2:counter_on_bound_source:1",
        "Phyrexian Arena" => "beginning_controller_upkeep:draw:1:then_controller_loses_life:1",
        "Gleaming Barrier" => "dies:create_treasure_token:1",
        "Angel of Finality" => "etb:target_player:exile_graveyard",
        "Bigfin Bouncer" => "etb:target_opponent_controlled_creature:return_to_owners_hand",
        "Tragic Banshee" => "etb:target_opponent_controlled_creature:resolution_morbid:pump_target:-13:-13_else:-1:-1:exact_incarnation_until_cleanup",
        "Battlesong Berserker" => "controller_declares_at_least_one_attacker:once_per_declaration:target_controlled_creature:pump:1:0_then_grant_menace:exact_incarnation_until_cleanup",
        "Scrawling Crawler" => "beginning_controller_upkeep:draw_controller:1_then_opponent:1;successful_opponent_draw:untargeted_opponent_loses_life:1",
        "Vengeful Bloodwitch" => "self_or_other_controlled_effective_creature_dies:precommit_and_simultaneous_batch_captured_controller_and_source_incarnation:target_opponent_loses_life:1_then_captured_controller_gains_life:1",
        "Grappling Kraken" => "controlled_land_enters:target_opponent_controlled_creature:tap_then_stun_counter:1:exact_incarnation",
        "Rune-Scarred Demon" => "etb:search_library_any_card_to_hand_unrevealed",
        "Elvish Regrower" => "etb:return_target_own_graveyard_permanent_card_to_hand",
        "Fiendish Panda" => "positive_controller_life_gain_event:counter_exact_original_source:1;self_creature_death:return_another_target_non_bear_own_graveyard_creature_card_mv_at_most_original_last_battlefield_signed_power",
        "Vampire Soulcaller" => "etb:return_target_own_graveyard_creature_card_to_hand;static:cant_block:printed_source_abilities",
        "Soul-Shackled Zombie" => "etb:exile_up_to_two_targets_from_single_graveyard:if_creature_actually_exiled_each_opponent_loses_two_controller_gains_two",
        "Ambush Wolf" => "etb:exile_up_to_one_target_graveyard_card",
        "Affectionate Indrik" => "etb:target_opponent_creature:may_fight_bound_source:current_powers:simultaneous_noncombat_damage",
        "Tatyova, Benthic Druid" => "controlled_land_enters:gain_life:1:then_draw:1",
        "Dazzling Angel" => "other_controlled_creature_enters:gain_life:1",
        "Beast-Kin Ranger" => "other_controlled_creature_enters:pump_bound_source:1:0:end_of_turn",
        "Dwynen, Gilt-Leaf Daen" => "source_declared_attacker:gain_life_current_attacking_elf_count",
        "Clinquant Skymage" => "each_controller_draw:counter_on_bound_source:1",
        "Dwynen's Elite" => "etb_if_another_elf:recheck_other_source_incarnation:create_elf_warrior",
        "Good-Fortune Unicorn" => "other_controlled_creature_enters:counter_on_bound_event_object:1",
        "Guarded Heir" => "etb:create_two_3_3_white_knights",
        "Youthful Valkyrie" => "other_controlled_angel_enters:counter_on_bound_source:1",
        "Guttersnipe" => "cast_instant_or_sorcery:damage_opponent:2",
        "Murmuring Mystic" => "cast_instant_or_sorcery:create_bird_illusion",
        "Voldaren Epicure" => "etb:damage_opponent:1:create_blood",
        "Generous Ent" => "etb:create_food",
        "Blood Fountain" => "etb:create_blood",
        "Sagu Wildling" | "Healer of the Glade" | "Spinewoods Paladin" => "etb:gain_life:3",
        "Kessig Flamebreather" => "cast_noncreature:damage_opponent:1",
        "Gixian Infiltrator" => "sacrifice_another_controlled_permanent:plus_one_counter_on_source",
        "Webweaver Changeling" => "etb_if_graveyard_creature_cards_at_least_3:gain_life:5",
        "Glint Hawk" => "etb:unless_return_controlled_artifact_to_hand:sacrifice_source",
        "Gatecreeper Vine" => "etb:search_basic_land_or_gate_to_hand",
        "Sneaky Snacker" => "third_draw:return_source_to_battlefield_tapped",
        "Burning-Tree Emissary" => "etb:add_r_g",
        "Clockwork Percussionist" => "dies:impulse_top_one_until_owners_next_turn",
        "Ichor Wellspring" => "etb_and_dies:draw:1",
        "Experimental Synthesizer" => "etb_and_leaves:impulse_top_one_end_of_turn",
        "Infernal Vessel" => "actual_creature_death:departed_effective_subtypes_not_demon:captured_original_controller:exact_successor_graveyard_incarnation:return_owner_with_two_plus_one_counters:replacement_aware_entry:add_demon_preserve_other_subtypes:new_incarnation_only",
        "Extravagant Replication" => "controller_upkeep:target_another_controlled_nonland_permanent:create_token_copy:current_copiable_face:untargeted_aura_host_choice_before_entry",
        "Goblin Bushwhacker" => "etb_if_kicked:pump_controlled_creatures:1:0:haste",
        "Faerie Miscreant" => "etb_if_another_same_definition:draw:1",
        "Faerie Seer" => "etb:scry:2",
        "Outlaw Medic" => "dies:draw:1",
        "Solemn Simulacrum" => "etb:search_basic_land_to_battlefield_tapped;dies:may_draw:1",
        "Campus Guide" => "etb:may_search_basic_land_reveal_shuffle_put_on_top",
        "Adventuring Gear" => "controlled_land_enters:boost_attached_creature:2:2:end_of_turn",
        "Goldvein Pick" => "equipped_creature_combat_damage_player:create_treasure_token:1",
        "Refurbished Familiar" => "etb:opponent_discard_else_draw",
        "Squadron Hawk" => "etb:search_up_to_three_same_definition_reveal_shuffle",
        "Bind the Monster" => "etb:tap_attached_then_attached_deals_power_to_aura_controller",
        "Harrier Strix" => "etb:target_any_permanent:tap",
        "Bojuka Bog" => "etb:target_player:exile_graveyard",
        "Conduit Pylons" => "etb:surveil:1",
        "Elegant Parlor"
        | "Lush Portico"
        | "Underground Mortuary"
        | "Undercity Sewers"
        | "Meticulous Archive"
        | "Hedge Maze"
        | "Thundering Falls"
        | "Raucous Theater"
        | "Shadowy Backstreet" => "etb:surveil:1",
        "Humbling Elder" => "etb:target_opponent_creature:pump:-2:0:eot",
        "Meteor Golem" => "etb:target_opponent_nonland_permanent:destroy",
        "Banishing Light" => "self_etb:target_opponent_nonland_permanent:exile_until_exact_source_incarnation_leaves:no_exile_if_source_already_left:immediate_return_exact_exile_incarnation_under_owner:independent_of_removed_source_abilities",
        "Dauntless Veteran" => "source_declared_attacker:boost_controlled_creatures:1:1:none:end_of_turn",
        "Kykar, Zephyr Awakener" => "cast_noncreature:captured_original_controller_source:mode_at_announcement:mandatory_target_another_controlled_creature_exile:one_shot_next_any_end_step_return_exact_exiled_card_under_physical_owner|create_one_white_1/1_flying_spirit:normal_token_replacements",
        "Crackling Cyclops" => "cast_noncreature:pump_bound_source:3:0:end_of_turn",
        "Reclamation Sage" => "etb:target_artifact_or_enchantment:may_destroy",
        "Moon-Circuit Hacker" => {
            "combat_damage_player:may_draw:discard_unless_source_entered_this_turn:lki"
        }
        "Ninja of the Deep Hours" => "combat_damage_player:may_draw:1",
        "Saiba Cryptomancer" => "etb:target_creature:backup_1:hexproof",
        "Spellstutter Sprite" => "etb:target_spell_mv_at_most_controlled_faerie_count:counter",
        "Lembas" => {
            "etb:scry:1:draw:1;left_battlefield_to_graveyard:shuffle_source_into_owners_library"
        }
        "Weather the Storm" => "cast_self:storm_copies:frozen_turn_cast_count",
        "Masked Vandal" => {
            "etb:target_opponent_artifact_or_enchantment:may_exile_controller_creature_card_then_exile_target"
        }
        "Troublemaker Ouphe" => {
            "etb_if_bargained:target_opponent_artifact_or_enchantment:exile_target"
        }
        "Vitu-Ghazi Inspector" => {
            "etb_if_collect_evidence_6:target_creature:plus_one_counter:gain_life_2"
        }
        "Avenging Hunter" => "etb:take_initiative:undercity",
        "Azure Fleet Admiral" => "etb:become_monarch",
        "Delver of Secrets" => {
            "upkeep_controller:look_top_may_reveal_instant_or_sorcery:transform_source_in_place"
        }
        "Emberheart Challenger" => {
            "prowess;valiant_first_target_each_turn:impulse_top_one_end_of_turn"
        }
        "Burnout Bashtronaut" => "start_your_engines;max_speed:double_strike",
        "Nova Hellkite" => "etb:target_opponent_creature:damage:1;warp_next_end_step:exile_cast_later_turn",
        "Aloe Alchemist" => "becomes_plotted:target_creature:pump:3:2:trample",
        "Hopeful Initiate" => "training",
        "Chrome Host Seedshark" => "cast_noncreature_spell:incubate_spell_mana_value",
        "Monastery Swiftspear" | "Heartfire Immolator" => "prowess",
        "Heartfire Hero" => "valiant:plus_one_counter_on_source;dies:damage_opponent_equal_to_last_power",
        "Slickshot Show-Off" => "cast_noncreature_spell:pump_source:2:0",
        "Sanguine Evangelist" => "battle_cry;etb:create_bat_token;dies:create_bat_token",
        "Darkstar Augur" | "Darkstar Augur Offspring Token" => "etb_if_offspring_paid:create_one_one_token_copy;controller_upkeep:reveal_top_to_hand_lose_life_mana_value",
        "Ruin-Lurker Bat" => "controller_end_step_if_descended:scry:1",
        "Pawpatch Recruit" | "Pawpatch Recruit Offspring Token" => "etb_if_offspring_paid:create_one_one_token_copy;controlled_creature_targeted_by_opponent:target_another_controlled_creature:plus_one_counter",
        "Manifold Mouse" | "Manifold Mouse Offspring Token" => "etb_if_offspring_paid:create_one_one_token_copy;controller_beginning_of_combat:target_controlled_mouse:choose_double_strike_or_trample",
        "Cori-Steel Cutter" => "flurry:create_monk_prowess_token:may_attach_source",
        "Monk Token" => "prowess",
        "Yotian Frontliner" => "attacks:target_another_controlled_creature:pump:1:1;unearth_next_end_step:exile",
        "Knight-Errant of Eos" => "convoke;etb:look_top:6:take_creatures_mana_value_at_most_convoked:2:shuffle",
        "Enduring Curiosity" => "controlled_creature_combat_damage_to_player:draw:1;dies_if_creature:return_as_enchantment",
        "Enduring Innocence" => "other_controlled_power_at_most_2_enters_once_each_turn:draw:1;dies_if_creature:return_as_enchantment",
        "Overlord of the Mistmoors" => "impending:4;etb_or_attacks:create_two_white_insect_tokens;controller_end_step_with_time_counter:remove_time_counter",
        "Graveyard Trespasser" => "etb_or_attacks:target_up_to_one_graveyard_card:exile_drain_1_if_creature;ward_discard;daybound;back_face_nightbound_etb_or_attacks:target_up_to_two_graveyard_cards:exile_drain_1_per_creature",
        "Brutal Cathar" => "etb_or_transforms_into_front:target_opponent_creature:exile_until_source_leaves;daybound;back_face_nightbound_first_strike_ward_pay_life:3",
        "Forsaken Miner" => "cant_block;graveyard:controller_commits_crime:may_pay:B:return_source_to_battlefield",
        "Iridescent Vinelasher" | "Iridescent Vinelasher Offspring Token" => "etb_if_offspring_paid:create_one_one_token_copy;landfall:target_opponent:damage:1",
        // MageZero Standard family G.
        "Novice Inspector" => "etb:investigate:1",
        "Sentinel of the Nameless City" => "etb_and_attacks:create_map_token:1",
        "Cenote Scout" => "etb:source_explores",
        "Gatekeeper of Malakir" => "etb_if_kicked:target_player:sacrifice_creature",
        "Deep-Cavern Bat" => {
            "etb:target_opponent:look_at_hand:may_exile_nonland_until_source_leaves"
        }
        "Razorkin Needlehead" => "opponent_draws:damage_that_player:1",
        "Quirion Beastcaller" => {
            "cast_creature_spell:plus_one_counter_on_source:1;dies:announce_source_plus_one_counter_distribution_among_any_number_target_controlled_creatures"
        }
        "Ascendant Packleader" => "cast_spell_mv_at_least_4:plus_one_counter_on_source:1",
        "Sharp-Eyed Rookie" => {
            "controlled_creature_enters_if_greater_power_or_toughness:plus_one_counter_on_source:1:investigate:1"
        }
        "Evolving Adaptive" => {
            "another_controlled_creature_enters_if_greater_power_or_toughness:oil_counter_on_source:1"
        }
        "Unstoppable Slasher" => {
            "combat_damage_player:that_player_loses_half_life_rounded_up;dies_if_no_counters:return_source_tapped_with_stun:2"
        }
        "Adeline, Resplendent Cathar" => "controller_attacks:create_token_tapped_attacking:Human Token:1",
        "Hired Claw" => "controller_attacks_with_subtype:Lizard:target_opponent:damage:1",
        "Extraction Specialist" => {
            "etb:target_own_graveyard_creature_card_mv_at_most_2:return_to_battlefield:cant_attack_or_block_while_source_controlled"
        }
        "Hullbreaker Horror" => {
            "cast_spell:mode_before_targets:spell_you_dont_control_to_owners_hand|nonland_permanent_to_owners_hand|no_mode"
        }
        _ => match build_standard_v1::trigger_recipe_for(name) {
            "none" => build_eternal_p2c_v1::trigger_recipe_for(name),
            recipe => recipe,
        },
    }
}

/// Static abilities implemented in `standard_statics_v1` (and the lord and
/// ward tables they feed), named here so the Standard catalog identity covers
/// them. Pauper and FDN canon never include this field.
fn standard_static_recipe_for(name: &str) -> &'static str {
    match name {
        "Razorkin Needlehead" => "self_keyword:first_strike:controller_turn",
        "Ascendant Packleader" => {
            "enters_with_plus_one_counter_if_controls_permanent_mv_at_least_4"
        }
        "Evolving Adaptive" => "enters_with_oil_counter:1;self_boost_per_oil_counter:1:1",
        "Coppercoat Vanguard" => "other_controlled_humans:boost:1:0;ward_generic:1",
        "Adeline, Resplendent Cathar" => "cda_power:controlled_creatures",
        "Regal Bunnicorn" => "cda_power_toughness:controlled_nonland_permanents",
        "Bloodletter of Aclazotz" => "opponent_life_loss_doubled_during_controller_turn",
        "Thalia, Guardian of Thraben" => "noncreature_spells_cost_generic_more:1",
        "Hired Claw" => "activation_0_only_if_opponent_lost_life_this_turn",
        "Warden of the Inner Sky" => "self_keywords:flying+vigilance:three_or_more_counters",
        "Haughty Djinn" => {
            "cda_power:controller_graveyard_instant_sorcery_cards;controller_instant_sorcery_spells_cost_generic_less:1"
        }
        _ => "none",
    }
}

fn combat_static_rules_for(name: &str) -> &'static str {
    #[cfg(feature = "popular-202612-fixtures")]
    {
        let value = build_popular_w01_v1::combat_static_rules_for(name);
        if value != "CombatStaticRulesDef::NONE" {
            return value;
        }
    }
    match name {
        "Flamewake Phoenix" => "CombatStaticRulesDef { must_attack_each_combat: true, cant_be_blocked_by_subtype: None }",
        "Juggernaut" => "CombatStaticRulesDef { must_attack_each_combat: true, cant_be_blocked_by_subtype: Some(Subtype::Wall) }",
        _ => "CombatStaticRulesDef::NONE",
    }
}

fn intrinsic_basic_mana_color(card: &CardJson) -> Option<&'static str> {
    let is_basic_land = card.is_land
        && card.types.iter().any(|card_type| card_type == "Land")
        && card.supertypes.iter().any(|supertype| supertype == "Basic");
    if !is_basic_land {
        return None;
    }

    let intrinsic: Vec<&'static str> = card
        .subtypes
        .iter()
        .filter_map(|subtype| match subtype.as_str() {
            "Plains" => Some("W"),
            "Island" => Some("U"),
            "Swamp" => Some("B"),
            "Mountain" => Some("R"),
            "Forest" => Some("G"),
            _ => None,
        })
        .collect();
    if intrinsic.len() != 1 {
        panic!(
            "cards_v1.json: intrinsic basic land {:?} must have exactly one basic land subtype, got {:?}",
            card.name, card.subtypes
        );
    }
    let expected = intrinsic[0];
    if card.produces_mana.len() != 1 || card.produces_mana[0] != expected {
        panic!(
            "cards_v1.json: intrinsic basic land {:?} subtype requires produces_mana {:?}, got {:?}",
            card.name, expected, card.produces_mana
        );
    }
    Some(expected)
}

fn is_ordinary_permanent(card: &CardJson) -> bool {
    !card.is_land
        && !card.is_token
        && card.types.iter().any(|card_type| {
            matches!(
                card_type.as_str(),
                "Artifact" | "Creature" | "Enchantment" | "Planeswalker"
            )
        })
}

fn capability_src(capability: EngineCapabilityJson) -> &'static str {
    match capability {
        EngineCapabilityJson::NoEffect => "CardCapability::NoEffect",
        EngineCapabilityJson::Partial => "CardCapability::Partial",
        EngineCapabilityJson::Full => "CardCapability::Full",
    }
}

fn codegen(cards: &[CardJson]) -> String {
    let mut out = String::new();
    writeln!(
        out,
        "// GENERATED by build.rs from data/cards_v1.json. Do not edit by hand."
    )
    .unwrap();
    writeln!(out).unwrap();

    let mut draw_card_counts = Vec::new();
    for card in cards {
        if let Special::DrawCards(count) = special_for(&card.name) {
            if !draw_card_counts.contains(&count) {
                draw_card_counts.push(count);
            }
        }
    }
    for count in draw_card_counts {
        writeln!(out, "fn spell_effect_draw_{count}() -> Option<EffectOp> {{").unwrap();
        writeln!(
            out,
            "    Some(EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {count} }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    for card in cards {
        match special_for(&card.name) {
            Special::StandardProgram { program, .. } => {
                let function = standard_program_function(&card.name);
                writeln!(out, "fn {function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    Some({program}())").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::DrawThenCreateToken { draw, token } => {
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    let token = crate::card_def::card_id_by_name({token:?}).expect(\"{token} in CARD_DEFS\");").unwrap();
                writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},").unwrap();
                writeln!(out, "        EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }},").unwrap();
                writeln!(out, "    ]))").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::GainPaidCostManaValueThenDraw { draw } => {
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::GainLifeEqualToPaidCostManaValue {{ player: PlayerRef::Controller }},").unwrap();
                writeln!(out, "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},").unwrap();
                writeln!(out, "    ]))").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::MayDiscardThenDraw { draw } => {
                // "You may discard a card. If you do, draw `draw` cards" --
                // DoIfCostPaid(DrawCardSourceControllerEffect, DiscardCardCost).
                // Byte-for-byte Highway Robbery's `MayPayCostThen` shape
                // with `sacrifice_lands: 0` (no land-sacrifice alternative).
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    Some(EffectOp::MayPayCostThen {{").unwrap();
                writeln!(out, "        discard: 1,").unwrap();
                writeln!(out, "        sacrifice_lands: 0,").unwrap();
                writeln!(out, "        return_permanent: None,").unwrap();
                writeln!(out, "        then: Box::new(EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }}),").unwrap();
                writeln!(out, "        otherwise: None,").unwrap();
                writeln!(out, "    }})").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::CreateTokens { token, count } => {
                // Create `count` copies of the same named token. The
                // primitive `EffectOp::CreateToken` creates exactly one
                // token per call (see its doc), so this repeats it `count`
                // times inside one `Sequence` -- the same shape Rally at
                // the Hornburg already uses for its own two Human Soldier
                // tokens, just generalized over `count` here since Acorn
                // Harvest is a second consumer of the identical shape.
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    let token = crate::card_def::card_id_by_name({token:?}).expect(\"{token} in CARD_DEFS\");").unwrap();
                writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
                for _ in 0..count {
                    writeln!(out, "        EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }},").unwrap();
                }
                writeln!(out, "    ]))").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::PumpOpponentsCreatures { power, toughness } => {
                // "Creatures your opponents control get power/toughness
                // until end of turn" -- no target, so `PumpControllerScope`
                // always reads the effect controller's one opponent.
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    Some(EffectOp::PumpAllUntilEndOfTurn {{").unwrap();
                writeln!(out, "        filter: PermanentFilter::Creature,").unwrap();
                writeln!(out, "        controller: PumpControllerScope::Opponents,").unwrap();
                writeln!(out, "        power: {power},").unwrap();
                writeln!(out, "        toughness: {toughness},").unwrap();
                writeln!(out, "    }})").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            Special::PumpTargetPlayersCreatures { power, toughness } => {
                // "Creatures target player controls get power/toughness
                // until end of turn" -- the player is target index 0.
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
                writeln!(out, "    Some(EffectOp::PumpAllUntilEndOfTurn {{").unwrap();
                writeln!(out, "        filter: PermanentFilter::Creature,").unwrap();
                writeln!(
                    out,
                    "        controller: PumpControllerScope::TargetPlayer(0),"
                )
                .unwrap();
                writeln!(out, "        power: {power},").unwrap();
                writeln!(out, "        toughness: {toughness},").unwrap();
                writeln!(out, "    }})").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(out).unwrap();
            }
            _ => {}
        }
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::AddPlusOnePlusOneAndLifelinkCounters
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_add_plus_one_plus_one_and_lifelink_counters() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::AddCountersToTarget {{ target_index: 0, optional: false, plus1_plus1: 1, lifelink: 1, stun: 0 }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    for card in cards {
        if let Special::PumpCreature { power, toughness } = special_for(&card.name) {
            let function = card
                .name
                .to_ascii_lowercase()
                .replace([' ', '\'', '-'], "_");
            writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
            writeln!(out, "    Some(EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed({power}), toughness: DynamicValueDef::Fixed({toughness}) }})").unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();
        }
    }

    for card in cards {
        if let Special::PumpCreatureThenDraw {
            power,
            toughness,
            draw,
        } = special_for(&card.name)
        {
            let function = card
                .name
                .to_ascii_lowercase()
                .replace([' ', '\'', '-'], "_");
            writeln!(out, "fn spell_effect_{function}() -> Option<EffectOp> {{").unwrap();
            writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
            writeln!(out, "        EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed({power}), toughness: DynamicValueDef::Fixed({toughness}) }},").unwrap();
            writeln!(
                out,
                "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
            )
            .unwrap();
            writeln!(out, "    ]))").unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();
        }
    }

    // Shared/one-off effect-program functions. Function *pointers* (not
    // owned EffectOp values) are what make a `static [CardDef; N]` array
    // possible: EffectOp contains Vec/Box and can't live in a const
    // initializer directly, but a `fn() -> Option<EffectOp>` can, and it
    // builds the (small) tree fresh each call.
    for (suffix, color) in [
        ("w", "W"),
        ("u", "U"),
        ("b", "B"),
        ("r", "R"),
        ("g", "G"),
        ("c", "C"),
    ] {
        let used = cards.iter().any(|card| {
            card.engine_capability != EngineCapabilityJson::NoEffect
                && has_activated_mana_ability(card)
                && card.produces_mana.iter().any(|produced| produced == color)
        });
        if !used {
            continue;
        }
        writeln!(out, "fn mana_ability_add_{suffix}() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::TapObject {{ object: ObjectRef::ThisSource }},"
        )
        .unwrap();
        writeln!(out, "        EffectOp::AddMana {{ player: PlayerRef::Controller, colors: vec![ManaColor::{color}] }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    // Conditional-yield mana programs (the three Urza lands). Same shape as
    // the fixed programs above with the amount left to the evaluator, so a
    // hand-activated piece adds exactly what the payment planner would have
    // taken from it.
    for card in cards.iter() {
        if card.engine_capability == EngineCapabilityJson::NoEffect {
            continue;
        }
        let Some(function) = conditional_tap_yield_program_for(&card.name) else {
            continue;
        };
        let colors = primary_mana_ability_colors(card);
        assert_eq!(
            colors.len(),
            1,
            "cards_v1.json: conditional-yield card {:?} must have exactly one primary mana color",
            card.name
        );
        let color = color_variant(colors[0]);
        let amount = conditional_tap_yield_for(&card.name);
        let amount = amount
            .strip_prefix("Some(")
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or_else(|| {
                panic!(
                    "conditional_tap_yield_for({:?}) must be a Some(...) literal",
                    card.name
                )
            });
        writeln!(out, "fn {function}() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::TapObject {{ object: ObjectRef::ThisSource }},"
        )
        .unwrap();
        writeln!(out, "        EffectOp::AddManaDynamic {{ player: PlayerRef::Controller, color: ManaColor::{color}, amount: {amount} }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    writeln!(
        out,
        "fn spell_effect_ordinary_permanent() -> Option<EffectOp> {{"
    )
    .unwrap();
    writeln!(out, "    Some(EffectOp::MoveObject {{ object: ObjectRef::ThisSource, to_zone: Zone::Battlefield }})").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::ExtractAConfession))
    {
        writeln!(
            out,
            "fn spell_effect_extract_a_confession() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::OptionalAdditionalCostPaid(OptionalAdditionalCostDef::CollectEvidence {{ minimum_mana_value: 6 }}),").unwrap();
        writeln!(out, "        then: Box::new(EffectOp::SacrificeCreature {{ player: PlayerRef::Opponent, filter: CreatureSacrificeFilter::GreatestPower }}),").unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::SacrificeCreature {{ player: PlayerRef::Opponent, filter: CreatureSacrificeFilter::Any }}),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::BindTheMonster))
    {
        writeln!(
            out,
            "fn spell_effect_bind_the_monster() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::PutSourceOntoBattlefieldAttachedToTarget {{ target: ObjectRef::Target(0) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::Snap))
    {
        writeln!(out, "fn spell_effect_snap() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::MoveObject {{ object: ObjectRef::Target(0), to_zone: Zone::Hand }},"
        )
        .unwrap();
        writeln!(out, "        EffectOp::UntapUpToLands {{ chooser: PlayerRef::Controller, max_targets: 2 }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::CleansingWildfire))
    {
        writeln!(
            out,
            "fn spell_effect_cleansing_wildfire() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::DestroyTargetLandThenMaySearchBasicTapped {{ object: ObjectRef::Target(0) }},").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::Duress))
    {
        writeln!(out, "fn spell_effect_duress() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::RevealTargetHandChooseNoncreatureNonlandDiscard {{ player: PlayerRef::Target(0) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::FullBore))
    {
        writeln!(out, "fn spell_effect_full_bore() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed(3), toughness: DynamicValueDef::Fixed(2) }},").unwrap();
        writeln!(out, "        EffectOp::Conditional {{ cond: EffectCond::TargetWasCastForWarp(0), then: Box::new(EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords(Keywords::TRAMPLE.0 | Keywords::HASTE.0) }}), else_: Box::new(EffectOp::Sequence(vec![])) }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::ToxinAnalysis))
    {
        writeln!(
            out,
            "fn spell_effect_toxin_analysis() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    let clue = crate::card_def::card_id_by_name(\"Clue Token\").expect(\"Clue Token in CARD_DEFS\");").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::DEATHTOUCH | Keywords::LIFELINK }},").unwrap();
        writeln!(out, "        EffectOp::CreateToken {{ token_def: clue, controller: PlayerRef::Controller }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::WeatherTheStorm))
    {
        writeln!(
            out,
            "fn spell_effect_weather_the_storm() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::GainLife {{ player: PlayerRef::Controller, amount: 3 }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    // Emit each structured activated-ability effect once. These are the same
    // recipes used for CardDef source and the v3 card-database hash tokens,
    // so a cost/zone/effect change cannot update one surface and leave the
    // others silently stale.
    let mut activated_effects = Vec::new();
    for card in cards {
        for recipe in activated_ability_recipes_for(activated_recipe_key(card)) {
            if !activated_effects.contains(&recipe.effect) {
                activated_effects.push(recipe.effect);
            }
        }
        if let Some(effect) = omen_effect_recipe_for(&card.name) {
            if !activated_effects.contains(&effect) {
                activated_effects.push(effect);
            }
        }
        if let Some(effect) = adventure_effect_recipe_for(&card.name) {
            if !activated_effects.contains(&effect) {
                activated_effects.push(effect);
            }
        }
    }
    for effect in activated_effects {
        let function_name = ability_effect_fn_name(effect);
        writeln!(out, "fn {function_name}() -> EffectOp {{").unwrap();
        match effect {
            AbilityEffectRecipe::Program { effect, .. } => {
                writeln!(out, "    {effect}").unwrap();
            }
            AbilityEffectRecipe::PumpSourceUntilEndOfTurn { power, toughness } => {
                writeln!(out, "    EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::ThisSource, power: DynamicValueDef::Fixed({power}), toughness: DynamicValueDef::Fixed({toughness}) }}").unwrap();
            }
            AbilityEffectRecipe::GrantTargetKeywordUntilEndOfTurn(keyword) => {
                writeln!(out, "    EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::{keyword} }}").unwrap();
            }
            AbilityEffectRecipe::DrawCards(count) => {
                writeln!(
                    out,
                    "    EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {count} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::GainLife(amount) => {
                writeln!(
                    out,
                    "    EffectOp::GainLife {{ player: PlayerRef::Controller, amount: {amount} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::Surveil(count) => {
                writeln!(
                    out,
                    "    EffectOp::Surveil {{ player: PlayerRef::Controller, count: {count} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::CreateTokens { token, count } => {
                writeln!(out, "    let token = crate::card_def::card_id_by_name({token:?}).expect(\"token in CARD_DEFS\");").unwrap();
                writeln!(out, "    EffectOp::Sequence((0..{count}).map(|_| EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }}).collect())").unwrap();
            }
            AbilityEffectRecipe::CreateToken(name) => {
                writeln!(out, "    let token = crate::card_def::card_id_by_name({name:?}).expect(\"{name} in CARD_DEFS\");").unwrap();
                writeln!(out, "    EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }}").unwrap();
            }
            AbilityEffectRecipe::DamageTarget(amount) => {
                writeln!(
                    out,
                    "    EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: {amount} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::MoveAllTargetsToHand => {
                writeln!(
                    out,
                    "    EffectOp::MoveAllTargets {{ to_zone: Zone::Hand }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::ExploreTarget => {
                writeln!(
                    out,
                    "    EffectOp::ExploreTarget {{ object: ObjectRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::DealDamageAnyTarget(amount) => {
                writeln!(
                    out,
                    "    EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: {amount} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::DamageAllCreatures {
                amount,
                filter: CreatureEffectFilterRecipe::WithoutKeyword(keyword),
            } => {
                writeln!(out, "    EffectOp::DamageAllCreatures {{ filter: CreatureFilter::WithoutKeyword(Keywords::{keyword}), amount: {amount} }}").unwrap();
            }
            AbilityEffectRecipe::DamageAllCreatures {
                amount,
                filter: CreatureEffectFilterRecipe::OpponentControlled,
            } => {
                writeln!(out, "    EffectOp::DamageAllCreatures {{ filter: CreatureFilter::OpponentControlled, amount: {amount} }}").unwrap();
            }
            AbilityEffectRecipe::ExileTargetPlayersGraveyard => {
                writeln!(
                    out,
                    "    EffectOp::ExilePlayersGraveyard {{ player: PlayerRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::ExileOneFromTargetPlayersGraveyard => {
                writeln!(
                    out,
                    "    EffectOp::ExileOneFromPlayersGraveyard {{ player: PlayerRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::ExileAllGraveyardsThenDraw(draw) => {
                writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::ExileAllGraveyards,").unwrap();
                writeln!(out, "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},").unwrap();
                writeln!(out, "    ])").unwrap();
            }
            AbilityEffectRecipe::SearchLibraryToHand {
                filter,
                min_targets: 0,
                max_targets: 1,
                reveal_selected: true,
                shuffle: true,
            } => {
                let filter = library_search_filter_src(filter);
                writeln!(out, "    EffectOp::SearchLibraryToHand {{ player: PlayerRef::Controller, filter: {filter} }}").unwrap();
            }
            AbilityEffectRecipe::SearchLibraryToHand { .. } => {
                unreachable!("ability_effect_fn_name rejects unsupported search recipes")
            }
            AbilityEffectRecipe::UntapTarget => {
                writeln!(
                    out,
                    "    EffectOp::UntapObject {{ object: ObjectRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::GainLifeBattlefieldSubtypeCount(subtype) => {
                writeln!(out, "    EffectOp::GainLifeDynamic {{ player: PlayerRef::Controller, amount: DynamicValueDef::BattlefieldPermanentsWithSubtype(Subtype::{subtype}) }}").unwrap();
            }
            AbilityEffectRecipe::PumpTargetBattlefieldSubtypeCount(subtype) => {
                writeln!(out, "    EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::BattlefieldPermanentsWithSubtype(Subtype::{subtype}), toughness: DynamicValueDef::BattlefieldPermanentsWithSubtype(Subtype::{subtype}) }}").unwrap();
            }
            AbilityEffectRecipe::PumpTargetByControlledSubtypeCount(subtype) => {
                writeln!(
                    out,
                    "    EffectOp::PumpTargetByControlledSubtypeCount {{ target: ObjectRef::Target(0), subtype: {} }}",
                    subtype_variant(subtype)
                )
                .unwrap();
            }
            AbilityEffectRecipe::AttachSourceToTarget => {
                writeln!(
                    out,
                    "    EffectOp::AttachSourceToTarget {{ object: ObjectRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::AddStunCounterToOptionalTarget => {
                writeln!(out, "    EffectOp::AddCountersToTarget {{ target_index: 0, optional: true, plus1_plus1: 0, lifelink: 0, stun: 1 }}").unwrap();
            }
            AbilityEffectRecipe::DestroyTarget => {
                writeln!(
                    out,
                    "    EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::TransformSource => {
                writeln!(out, "    EffectOp::TransformSourceInPlace").unwrap();
            }
            AbilityEffectRecipe::Unearth => {
                writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::ReturnSourceFromGraveyardUnearthed,").unwrap();
                writeln!(out, "        EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::ThisSource, keyword: Keywords::HASTE }},").unwrap();
                writeln!(out, "    ])").unwrap();
            }
            AbilityEffectRecipe::ReturnSourceFromGraveyard { tapped } => {
                writeln!(
                    out,
                    "    EffectOp::ReturnAbilitySourceFromGraveyard {{ tapped: {tapped} }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::CounterThenPlayHideaway => {
                writeln!(out,"    EffectOp::Sequence(vec![EffectOp::AddCountersToTarget {{target_index:0,optional:false,plus1_plus1:1,lifelink:0,stun:0}},EffectOp::PlayHideawayIfThreeDistinctPowers])").unwrap();
            }
            AbilityEffectRecipe::AddPlusOnePlusOneCounters(count) => {
                writeln!(out, "    EffectOp::AddCountersToTarget {{ target_index: 0, optional: false, plus1_plus1: {count}, lifelink: 0, stun: 0 }}").unwrap();
            }
            AbilityEffectRecipe::DrawThenDiscard { draw, discard } => {
                writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},").unwrap();
                writeln!(out, "        EffectOp::DiscardCards {{ player: PlayerRef::Controller, count: {discard} }},").unwrap();
                writeln!(out, "    ])").unwrap();
            }
            AbilityEffectRecipe::PutSourceOntoBattlefieldTappedAndAttacking => {
                writeln!(
                    out,
                    "    EffectOp::PutSourceOntoBattlefieldTappedAndAttacking"
                )
                .unwrap();
            }
            AbilityEffectRecipe::MoveAllTargetsToExile => {
                writeln!(
                    out,
                    "    EffectOp::MoveAllTargets {{ to_zone: Zone::Exile }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::AddMinusOneMinusOneCounter => {
                writeln!(
                    out,
                    "    EffectOp::AddMinusOneMinusOneCounter {{ object: ObjectRef::Target(0) }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::PreventTargetBlockingUntilEndOfTurn => {
                writeln!(
                    out,
                    "    EffectOp::PreventTargetBlockingUntilEndOfTurn {{ target_index: 0 }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::PutPlusOneCounterOnSource => {
                writeln!(out, "    EffectOp::AddPlusOneCounterToAbilitySource").unwrap();
            }
            AbilityEffectRecipe::PutPlusOneCounterOnSourceThenScry(count) => {
                writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::AddPlusOneCounterToAbilitySource,").unwrap();
                writeln!(
                    out,
                    "        EffectOp::Scry {{ player: PlayerRef::Controller, count: {count} }},"
                )
                .unwrap();
                writeln!(out, "    ])").unwrap();
            }
            AbilityEffectRecipe::LookTopMayTakeCreatureToHandBottomRest {
                count,
                max_mana_value,
            } => {
                writeln!(out, "    EffectOp::LookTopMayTakeCreatureManaValueAtMostToHandBottomRest {{ player: PlayerRef::Controller, count: {count}, max_mana_value: {max_mana_value} }}").unwrap();
            }
            AbilityEffectRecipe::SearchLibraryToBattlefieldTapped { filter } => {
                let filter = library_search_filter_src(filter);
                writeln!(out, "    EffectOp::SearchLibraryToBattlefieldTapped {{ player: PlayerRef::Controller, filter: {filter} }}").unwrap();
            }
            AbilityEffectRecipe::SearchLibraryUpToToBattlefield {
                filter,
                max,
                tapped,
            } => {
                let filter = library_search_filter_src(filter);
                writeln!(out, "    EffectOp::SearchLibraryCardsToDestination {{ player: PlayerRef::Controller, filter: {filter}, max_targets: {max}, destination: crate::effect::LibrarySearchDestinationV1::Battlefield {{ tapped: {tapped} }} }}").unwrap();
            }
            AbilityEffectRecipe::EachPlayerControllingNamedPermanentDrawsCard(name) => {
                writeln!(out, "    let named = crate::card_def::card_id_by_name({name:?}).expect(\"{name} in CARD_DEFS\");").unwrap();
                writeln!(
                    out,
                    "    EffectOp::EachPlayerControllingDefinitionDrawsCard {{ card_def: named }}"
                )
                .unwrap();
            }
            AbilityEffectRecipe::ImpulseDraw { count, duration } => {
                writeln!(out, "    EffectOp::ImpulseDraw {{ count: {count}, duration: crate::effect::ImpulseDuration::{duration} }}").unwrap();
            }
            AbilityEffectRecipe::DrawThenLoseLife { draw, life } => {
                writeln!(out, "    EffectOp::Sequence(vec![EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }}, EffectOp::LoseLife {{ player: PlayerRef::Controller, amount: {life} }}])").unwrap();
            }
            AbilityEffectRecipe::CreatureUpgrade(kind) => {
                writeln!(out, "    EffectOp::CreatureUpgrade(crate::standard_creatures_v1::CreatureEffectV1::{kind})").unwrap();
            }
            AbilityEffectRecipe::AnimateSource => {
                writeln!(out, "    EffectOp::AnimateSource").unwrap();
            }
            AbilityEffectRecipe::PumpTargetUntilEndOfTurn { power, toughness } => {
                writeln!(out, "    EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed({power}), toughness: DynamicValueDef::Fixed({toughness}) }}").unwrap();
            }
            AbilityEffectRecipe::PumpTargetAndGrantKeyword {
                power,
                toughness,
                keyword,
            } => {
                writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
                writeln!(out, "        EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed({power}), toughness: DynamicValueDef::Fixed({toughness}) }},").unwrap();
                writeln!(out, "        EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::{keyword} }},").unwrap();
                writeln!(out, "    ])").unwrap();
            }
            AbilityEffectRecipe::StandardProgram(path) => {
                writeln!(out, "    {path}()").unwrap();
            }
        }
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::ChainLightning))
    {
        // "Deals 3 damage to any target. Then that player or that
        // permanent's controller may pay {R}{R}. If the player does, they
        // may copy this spell...": mandatory damage first (identical shape
        // to `BurnAnyTarget(3)`), then the resolution-suspending copy offer
        // -- see `EffectOp::OfferAffectedPlayerSpellCopy`'s doc.
        writeln!(
            out,
            "fn spell_effect_chain_lightning() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 3 }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::OfferAffectedPlayerSpellCopy {{ affected: TargetRef::Target(0) }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut target_player_draw_shapes = Vec::new();
    for card in cards {
        if let Special::TargetPlayerDraw { draw } = special_for(&card.name) {
            if !target_player_draw_shapes.contains(&draw) {
                target_player_draw_shapes.push(draw);
            }
        }
    }
    for draw in target_player_draw_shapes {
        writeln!(
            out,
            "fn spell_effect_target_player_draw_{draw}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::DrawCards {{ player: PlayerRef::Target(0), count: {draw} }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::EndTheFestivities))
    {
        // "Deals 1 damage to each opponent and each creature and
        // planeswalker they control." No planeswalker exists in this pool,
        // so `DamageOpponentAndTheirCreatures` (which only hits the
        // opponent + their creatures) already covers 100% of the reachable
        // text -- see `EffectOp::DamageOpponentAndTheirCreatures`'s doc.
        writeln!(
            out,
            "fn spell_effect_end_the_festivities() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::DamageOpponentAndTheirCreatures {{ amount: 1 }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::GalvanicBlast))
    {
        // Metalcraft -- 4 damage instead of 2 if you control 3+ artifacts.
        writeln!(
            out,
            "fn spell_effect_galvanic_blast() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::ControlsArtifactCount(3),").unwrap();
        writeln!(out, "        then: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 4 }}),").unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 2 }}),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::BurstLightning))
    {
        // Kicker {4} -- 4 damage instead of 2 if this spell was kicked.
        writeln!(
            out,
            "fn spell_effect_burst_lightning() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::WasKicked,").unwrap();
        writeln!(out, "        then: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 4 }}),").unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 2 }}),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::RallyAtTheHornburg))
    {
        // "Create two 1/1 white Human Soldier creature tokens. Humans you
        // control gain haste until end of turn." The two just-created
        // tokens are themselves Human, so they're inside the "Humans you
        // control" set the pump snapshots -- see `EffectOp::PumpControlled`'s
        // doc for why sequencing (create both tokens, *then* pump) is what
        // makes that true.
        writeln!(
            out,
            "fn spell_effect_rally_at_the_hornburg() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    let human_soldier = crate::card_def::card_id_by_name(\"Human Soldier Token\").expect(\"Human Soldier Token in CARD_DEFS\");").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::CreateToken {{ token_def: human_soldier, controller: PlayerRef::Controller }},").unwrap();
        writeln!(out, "        EffectOp::CreateToken {{ token_def: human_soldier, controller: PlayerRef::Controller }},").unwrap();
        writeln!(
            out,
            "        EffectOp::PumpControlled {{ filter: CreatureFilter::ControlledWithSubtype(Subtype::Human), power: 0, toughness: 0, grant_haste: true }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::RecklessImpulse))
    {
        // "Exile the top two cards of your library. Until the end of your
        // next turn, you may play those cards."
        writeln!(
            out,
            "fn spell_effect_reckless_impulse() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::ImpulseDraw {{ count: 2, duration: ImpulseDuration::UntilOwnersNextTurn }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::WindingWay))
    {
        // Printed order is policy semantics: zero is Creature, one is Land.
        // The choice is made during resolution before the public reveal.
        writeln!(out, "fn spell_effect_winding_way() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Choice {{").unwrap();
        writeln!(out, "        controller: PlayerRef::Controller,").unwrap();
        writeln!(out, "        options: vec![").unwrap();
        for card_type in ["Creature", "Land"] {
            writeln!(out, "            EffectOp::RevealTopAndPartitionByType {{").unwrap();
            writeln!(out, "                player: PlayerRef::Controller,").unwrap();
            writeln!(out, "                count: 4,").unwrap();
            writeln!(out, "                card_type: CardType::{card_type},").unwrap();
            writeln!(out, "                matching_to: Zone::Hand,").unwrap();
            writeln!(out, "                rest_to: Zone::Graveyard,").unwrap();
            writeln!(out, "            }},").unwrap();
        }
        writeln!(out, "        ],").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut typed_top_partition_shapes = Vec::new();
    for card in cards {
        if let Special::LookTopSelectByTypeToHandBottomRest { look, card_type } =
            special_for(&card.name)
        {
            let shape = (look, card_type);
            if !typed_top_partition_shapes.contains(&shape) {
                typed_top_partition_shapes.push(shape);
            }
        }
    }
    for (look, card_type) in typed_top_partition_shapes {
        let suffix = card_type.to_ascii_lowercase();
        writeln!(
            out,
            "fn spell_effect_look_top_{look}_select_{suffix}_to_hand_bottom_rest() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::LookTopSelectByTypeToHandBottomRest {{ player: PlayerRef::Controller, count: {look}, card_type: CardType::{card_type} }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut look_reorder_may_shuffle_then_draw_shapes = Vec::new();
    for card in cards {
        if let Special::LookReorderMayShuffleThenDraw { look, draw } = special_for(&card.name) {
            let shape = (look, draw);
            if !look_reorder_may_shuffle_then_draw_shapes.contains(&shape) {
                look_reorder_may_shuffle_then_draw_shapes.push(shape);
            }
        }
    }
    for (look, draw) in look_reorder_may_shuffle_then_draw_shapes {
        writeln!(
            out,
            "fn spell_effect_look_reorder_may_shuffle_then_draw_{look}_{draw}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::LookAtLibraryTopAndReorder {{ player: PlayerRef::Controller, count: {look} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::MayShuffleLibrary {{ player: PlayerRef::Controller }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut draw_then_put_hand_on_library_top_shapes = Vec::new();
    for card in cards {
        if let Special::DrawThenPutHandOnLibraryTop { draw, put } = special_for(&card.name) {
            let shape = (draw, put);
            if !draw_then_put_hand_on_library_top_shapes.contains(&shape) {
                draw_then_put_hand_on_library_top_shapes.push(shape);
            }
        }
    }
    for (draw, put) in draw_then_put_hand_on_library_top_shapes {
        writeln!(
            out,
            "fn spell_effect_draw_then_put_hand_on_library_top_{draw}_{put}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::PutCardsFromHandOnLibraryTop {{ player: PlayerRef::Controller, count: {put} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut scry_then_draw_shapes = Vec::new();
    for card in cards {
        if let Special::ScryThenDraw { scry, draw } = special_for(&card.name) {
            let shape = (scry, draw);
            if !scry_then_draw_shapes.contains(&shape) {
                scry_then_draw_shapes.push(shape);
            }
        }
    }
    for (scry, draw) in scry_then_draw_shapes {
        writeln!(
            out,
            "fn spell_effect_scry_then_draw_{scry}_{draw}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::Scry {{ player: PlayerRef::Controller, count: {scry} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::UnchartedVoyage))
    {
        writeln!(
            out,
            "fn spell_effect_uncharted_voyage() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![EffectOp::PutObjectInOwnersLibraryTopOrBottom {{ object: ObjectRef::Target(0) }}, EffectOp::SurveilOne {{ player: PlayerRef::Controller }}]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DeemInferior))
    {
        writeln!(
            out,
            "fn spell_effect_deem_inferior() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::PutObjectInOwnersLibrarySecondOrBottom {{ object: ObjectRef::Target(0) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::TapAndSkipNextUntap))
    {
        writeln!(
            out,
            "fn spell_effect_tap_and_skip_next_untap() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::TapObject {{ object: ObjectRef::Target(0) }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::SkipNextUntap {{ object: ObjectRef::Target(0) }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::DestroyNonlegendaryCreature
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_destroy_nonlegendary_creature() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DestroyCreature))
    {
        writeln!(
            out,
            "fn spell_effect_destroy_creature() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DestroyNonblackCreature))
    {
        writeln!(
            out,
            "fn spell_effect_destroy_nonblack_creature() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DestroyArtifact))
    {
        writeln!(
            out,
            "fn spell_effect_destroy_artifact() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::GrantCantBeBlockedUntilEndOfTurn
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_grant_cant_be_blocked_until_end_of_turn() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::CANT_BE_BLOCKED }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DestroyLand))
    {
        writeln!(out, "fn spell_effect_destroy_land() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::SmashToSmithereens))
    {
        // Destroy target artifact (fizzle-safe, same as every other
        // `DestroyObject` spell in this pool), then unconditionally deal 3
        // damage to that artifact's controller -- `DealDamageToControllerOfTarget`
        // reads the historical target contract, so it still finds the
        // right player even if the destroy above was skipped because the
        // artifact already left the battlefield.
        writeln!(
            out,
            "fn spell_effect_smash_to_smithereens() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "            cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "            then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(
            out,
            "            else_: Box::new(EffectOp::Sequence(vec![])),"
        )
        .unwrap();
        writeln!(out, "        }},").unwrap();
        writeln!(
            out,
            "        EffectOp::DealDamageToControllerOfTarget {{ target: 0, amount: 3 }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut graveyard_return_life_amounts = Vec::new();
    for card in cards {
        if let Special::ReturnCreatureOrLandFromGraveyardAndGainLife { amount } =
            special_for(&card.name)
        {
            if !graveyard_return_life_amounts.contains(&amount) {
                graveyard_return_life_amounts.push(amount);
            }
        }
    }
    for amount in graveyard_return_life_amounts {
        writeln!(
            out,
            "fn spell_effect_return_creature_or_land_from_graveyard_and_gain_life_{amount}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::MoveObject {{ object: ObjectRef::Target(0), to_zone: Zone::Hand }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::GainLife {{ player: PlayerRef::Controller, amount: {amount} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut damage_without_subtype_shapes = Vec::new();
    for card in cards {
        if let Special::DamageEachCreatureWithoutSubtype {
            amount,
            excluded_subtype,
        } = special_for(&card.name)
        {
            let shape = (amount, excluded_subtype);
            if !damage_without_subtype_shapes.contains(&shape) {
                damage_without_subtype_shapes.push(shape);
            }
        }
    }
    for (amount, excluded_subtype) in damage_without_subtype_shapes {
        let subtype = subtype_variant(excluded_subtype);
        let suffix = excluded_subtype.to_ascii_lowercase();
        writeln!(out, "fn spell_effect_damage_each_creature_without_{suffix}_{amount}() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::DamageEachCreatureWithoutSubtype {{ amount: {amount}, excluded_subtype: {subtype} }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut mill_then_draw_shapes = Vec::new();
    for card in cards {
        if let Special::MillThenDraw { player, mill, draw } = special_for(&card.name) {
            let shape = (player, mill, draw);
            if !mill_then_draw_shapes.contains(&shape) {
                mill_then_draw_shapes.push(shape);
            }
        }
    }
    for (player, mill, draw) in mill_then_draw_shapes {
        let (player_suffix, player_src) = match player {
            MillPlayer::Controller => ("controller", "PlayerRef::Controller"),
            MillPlayer::Target0 => ("target_0", "PlayerRef::Target(0)"),
        };
        writeln!(
            out,
            "fn spell_effect_mill_then_draw_{player_suffix}_{mill}_{draw}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::MillCards {{ player: {player_src}, count: {mill} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let draw_then_discard_shapes: Vec<(i32, i32)> = cards
        .iter()
        .filter_map(|c| match special_for(&c.name) {
            Special::DrawThenDiscard { draw, discard } => Some((draw, discard)),
            _ => None,
        })
        .collect();
    for (draw, discard) in draw_then_discard_shapes {
        writeln!(
            out,
            "fn spell_effect_draw_then_discard_{draw}_{discard}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: {draw} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DiscardCards {{ player: PlayerRef::Controller, count: {discard} }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::GrabThePrize))
    {
        writeln!(
            out,
            "fn spell_effect_grab_the_prize() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: 2 }},"
        )
        .unwrap();
        writeln!(out, "        EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "            cond: EffectCond::DiscardedNonLandForCost,"
        )
        .unwrap();
        writeln!(out, "            then: Box::new(EffectOp::DealDamage {{ target: TargetRef::Opponent, amount: 2 }}),").unwrap();
        writeln!(
            out,
            "            else_: Box::new(EffectOp::Sequence(vec![])),"
        )
        .unwrap();
        writeln!(out, "        }},").unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::HighwayRobbery))
    {
        // "You may discard a card or sacrifice a land. If you do, draw two
        // cards." -- DoIfCostPaid(OrCost(DiscardCardCost, SacrificeTargetCost)).
        writeln!(
            out,
            "fn spell_effect_highway_robbery() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::MayPayCostThen {{").unwrap();
        writeln!(out, "        discard: 1,").unwrap();
        writeln!(out, "        sacrifice_lands: 1,").unwrap();
        writeln!(out, "        return_permanent: None,").unwrap();
        writeln!(out, "        then: Box::new(EffectOp::DrawCards {{ player: PlayerRef::Controller, count: 2 }}),").unwrap();
        writeln!(out, "        otherwise: None,").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::SearingBlaze))
    {
        // 1 damage to target player + 1 damage to target creature that
        // player controls; landfall bumps both to 3. The creature-damage
        // leaf is individually fizzle-guarded (608.2b: Searing Blaze still
        // hits the player even if the creature target became illegal --
        // the player target can't, so the whole spell can never fully
        // fizzle in this pool).
        writeln!(
            out,
            "fn spell_effect_searing_blaze() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::LandfallThisTurn,").unwrap();
        writeln!(out, "        then: Box::new(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "            EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 3 }},"
        )
        .unwrap();
        writeln!(out, "            EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "                cond: EffectCond::TargetInZone(1, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(out, "                then: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(1), amount: 3 }}),").unwrap();
        writeln!(
            out,
            "                else_: Box::new(EffectOp::Sequence(vec![])),"
        )
        .unwrap();
        writeln!(out, "            }},").unwrap();
        writeln!(out, "        ])),").unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "            EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 1 }},"
        )
        .unwrap();
        writeln!(out, "            EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "                cond: EffectCond::TargetInZone(1, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(out, "                then: Box::new(EffectOp::DealDamage {{ target: TargetRef::Target(1), amount: 1 }}),").unwrap();
        writeln!(
            out,
            "                else_: Box::new(EffectOp::Sequence(vec![])),"
        )
        .unwrap();
        writeln!(out, "            }},").unwrap();
        writeln!(out, "        ])),").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    // Reusable "counter target spell" resolution program. Target filters
    // belong to `TargetSpec`; the effect itself is identical for
    // Counterspell, Dispel, and both Elemental Blasts, and is nested under
    // Pyroblast/Hydroblast's resolution-time color check. The zone guard
    // makes a stale target a no-op, while `EffectOp::MoveObject` owns
    // physical-card, flashback, and virtual-copy departure semantics.
    writeln!(out, "fn counter_target_spell_effect() -> EffectOp {{").unwrap();
    writeln!(out, "    EffectOp::Conditional {{").unwrap();
    if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some() {
        writeln!(
            out,
            "        cond: EffectCond::TargetSpellCanBeCountered(0),"
        )
        .unwrap();
    } else {
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Stack),"
        )
        .unwrap();
    }
    writeln!(out, "        then: Box::new(EffectOp::MoveObject {{ object: ObjectRef::Target(0), to_zone: Zone::Graveyard }}),").unwrap();
    writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "fn spell_effect_counter_target() -> Option<EffectOp> {{"
    )
    .unwrap();
    writeln!(out, "    Some(counter_target_spell_effect())").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::CounterTargetThenLoot))
    {
        writeln!(
            out,
            "fn spell_effect_counter_target_then_loot() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        counter_target_spell_effect(),").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DiscardCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::ReturnCreatureCardsThenDiscard
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_return_creature_cards_then_discard() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::MoveAllTargets {{ to_zone: Zone::Hand }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DiscardCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    let mut counter_unless_generics = cards
        .iter()
        .filter_map(|card| match special_for(&card.name) {
            Special::CounterUnlessPaysGeneric { generic, .. } => Some(generic),
            _ => None,
        })
        .collect::<Vec<_>>();
    counter_unless_generics.sort_unstable();
    counter_unless_generics.dedup();
    for generic in counter_unless_generics {
        writeln!(
            out,
            "fn spell_effect_counter_target_unless_pays_generic_{generic}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::CounterTargetUnlessPaysGeneric {{ target: TargetRef::Target(0), generic: {generic} }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::SteelSabotage))
    {
        writeln!(
            out,
            "fn mode2_effect_return_target_permanent_to_owners_hand() -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(out, "        then: Box::new(EffectOp::MoveObject {{ object: ObjectRef::Target(0), to_zone: Zone::Hand }}),").unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::PiracyCharm))
    {
        writeln!(
            out,
            "fn spell_effect_piracy_charm_islandwalk() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::ISLANDWALK }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(out, "fn mode2_effect_piracy_charm_pump() -> EffectOp {{").unwrap();
        writeln!(out, "    EffectOp::PumpTargetUntilEndOfTurnDynamic {{ target: TargetRef::Target(0), power: DynamicValueDef::Fixed(2), toughness: DynamicValueDef::Fixed(-1) }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(out, "fn mode3_effect_piracy_charm_discard() -> EffectOp {{").unwrap();
        writeln!(
            out,
            "    EffectOp::DiscardCards {{ player: PlayerRef::Target(0), count: 1 }}"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::CastIntoTheFire))
    {
        writeln!(
            out,
            "fn spell_effect_cast_into_the_fire_damage() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::DamageAllTargets {{ amount: 1 }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(
            out,
            "fn mode2_effect_cast_into_the_fire_exile_artifact() -> EffectOp {{"
        )
        .unwrap();
        writeln!(
            out,
            "    EffectOp::MoveAllTargets {{ to_zone: Zone::Exile }}"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::DustToDust))
    {
        writeln!(out, "fn spell_effect_dust_to_dust() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::ExileAllArtifactTargets)").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::PhantomInterference))
    {
        writeln!(
            out,
            "fn spell_effect_phantom_interference_spirit() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    let token = crate::card_def::card_id_by_name(\"Spirit Token\").expect(\"Spirit Token in CARD_DEFS\");").unwrap();
        writeln!(out, "    Some(EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(
            out,
            "fn mode2_effect_phantom_interference_counter() -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::CounterTargetUnlessPaysGeneric {{ target: TargetRef::Target(0), generic: 2 }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::ThrabenCharm))
    {
        writeln!(
            out,
            "fn spell_effect_thraben_charm_damage() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::DealDamageByControlledCreatureCount {{ target: TargetRef::Target(0), multiplier: 2 }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(
            out,
            "fn mode2_effect_thraben_charm_destroy_enchantment() -> EffectOp {{"
        )
        .unwrap();
        writeln!(
            out,
            "    EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(
            out,
            "fn mode3_effect_thraben_charm_exile_graveyards() -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::ExileTargetPlayersGraveyards").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|c| matches!(special_for(&c.name), Special::ColorBlast { .. }))
    {
        // The "if it's [color]" half used by Pyroblast/Hydroblast. Color is
        // evaluated during resolution; their TargetSpec remains permissive.
        writeln!(
            out,
            "fn counter_target_spell_if_color_effect(color: ManaColor) -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::TargetIsColor(0, color),").unwrap();
        writeln!(
            out,
            "        then: Box::new(counter_target_spell_effect()),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        for color in [BlastColor::Blue, BlastColor::Red] {
            writeln!(
                out,
                "fn spell_effect_counter_target_if_{}() -> Option<EffectOp> {{",
                color.suffix()
            )
            .unwrap();
            writeln!(
                out,
                "    Some(counter_target_spell_if_color_effect({}))",
                color.mana_variant()
            )
            .unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();
        }

        // Shared destroy program for the Elemental Blasts, whose color is a
        // targeting restriction and therefore already revalidated by the
        // engine before resolution.
        writeln!(
            out,
            "fn mode2_effect_destroy_target_permanent() -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::Conditional {{").unwrap();
        writeln!(
            out,
            "        cond: EffectCond::TargetInZone(0, Zone::Battlefield),"
        )
        .unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        writeln!(
            out,
            "fn destroy_target_permanent_if_color_effect(color: ManaColor) -> EffectOp {{"
        )
        .unwrap();
        writeln!(out, "    EffectOp::Conditional {{").unwrap();
        writeln!(out, "        cond: EffectCond::And(").unwrap();
        writeln!(
            out,
            "            Box::new(EffectCond::TargetInZone(0, Zone::Battlefield)),"
        )
        .unwrap();
        writeln!(
            out,
            "            Box::new(EffectCond::TargetIsColor(0, color)),"
        )
        .unwrap();
        writeln!(out, "        ),").unwrap();
        writeln!(
            out,
            "        then: Box::new(EffectOp::DestroyObject {{ object: ObjectRef::Target(0) }}),"
        )
        .unwrap();
        writeln!(out, "        else_: Box::new(EffectOp::Sequence(vec![])),").unwrap();
        writeln!(out, "    }}").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();

        for color in [BlastColor::Blue, BlastColor::Red] {
            writeln!(
                out,
                "fn mode2_effect_destroy_target_permanent_if_{}() -> EffectOp {{",
                color.suffix()
            )
            .unwrap();
            writeln!(
                out,
                "    destroy_target_permanent_if_color_effect({})",
                color.mana_variant()
            )
            .unwrap();
            writeln!(out, "}}").unwrap();
            writeln!(out).unwrap();
        }
    }

    let burn_amounts: BTreeSetLike = cards
        .iter()
        .filter_map(|c| match special_for(&c.name) {
            Special::BurnAnyTarget(a) => Some(a),
            _ => None,
        })
        .collect();
    for amount in burn_amounts.values() {
        writeln!(
            out,
            "fn spell_effect_burn_any_target_{amount}() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: {amount} }})"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::ReturnOwnGraveyardCreatureToBattlefield
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_return_own_graveyard_creature_to_battlefield() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::MoveObject {{ object: ObjectRef::Target(0), to_zone: Zone::Battlefield }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::RevengeOfTheRats))
    {
        writeln!(
            out,
            "fn spell_effect_revenge_of_the_rats() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    let token = crate::card_def::card_id_by_name(\"Rat Token\").expect(\"Rat Token in CARD_DEFS\");").unwrap();
        writeln!(out, "    Some(EffectOp::CreateTokensDynamic {{ token_def: token, controller: PlayerRef::Controller, count: DynamicValueDef::ControllerGraveyardCardsWithType(CardType::Creature), tapped: true }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::GrowFromTheAshes))
    {
        writeln!(
            out,
            "fn spell_effect_grow_from_the_ashes() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    let search = |max_targets| EffectOp::SearchLibraryCardsToDestination {{ player: PlayerRef::Controller, filter: LibraryCardFilter::BasicLand, max_targets, destination: crate::effect::LibrarySearchDestinationV1::Battlefield {{ tapped: false }} }};").unwrap();
        writeln!(out, "    Some(EffectOp::Conditional {{ cond: EffectCond::WasKicked, then: Box::new(search(2)), else_: Box::new(search(1)) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::GrimTutor))
    {
        writeln!(out, "fn spell_effect_grim_tutor() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![").unwrap();
        writeln!(out, "        EffectOp::SearchLibraryToHand {{ player: PlayerRef::Controller, filter: LibraryCardFilter::AnyCard }},").unwrap();
        writeln!(
            out,
            "        EffectOp::LoseLife {{ player: PlayerRef::Controller, amount: 3 }},"
        )
        .unwrap();
        writeln!(out, "    ]))").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::SearchForestToHand))
    {
        writeln!(
            out,
            "fn spell_effect_search_forest_to_hand() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::SearchLibraryToHand {{ player: PlayerRef::Controller, filter: LibraryCardFilter::LandWithSubtype(Subtype::Forest) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        matches!(
            special_for(&card.name),
            Special::DamageCannotBePreventedThisTurn
        )
    }) {
        writeln!(
            out,
            "fn spell_effect_damage_cannot_be_prevented_this_turn() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::DamageCannotBePreventedThisTurn)").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::PrismaticStrands))
    {
        writeln!(
            out,
            "fn spell_effect_prismatic_strands() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::PreventDamageFromChosenColorUntilEndOfTurn {{ player: PlayerRef::Controller }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::MonstrousEmergence))
    {
        writeln!(
            out,
            "fn spell_effect_monstrous_emergence() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::DealDamageToTargetEqualToChosenCostCreaturePower {{ target: TargetRef::Target(0) }})").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::BiteDown))
    {
        writeln!(out, "fn spell_effect_bite_down() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::CreatureTargetPowerDamage {{ source_index: 0, target_index: 1, plus1_plus1: 0, target_spec: TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker }})").unwrap();
        writeln!(out, "}}").unwrap();
    }
    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::FellingBlow))
    {
        writeln!(out, "fn spell_effect_felling_blow() -> Option<EffectOp> {{").unwrap();
        writeln!(out, "    Some(EffectOp::CreatureTargetPowerDamage {{ source_index: 0, target_index: 1, plus1_plus1: 1, target_spec: TargetSpec::ControlledCreatureThenOpponentCreature }})").unwrap();
        writeln!(out, "}}").unwrap();
    }
    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::FleetingFlight))
    {
        writeln!(
            out,
            "fn spell_effect_fleeting_flight() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![EffectOp::AddCountersToTarget {{ target_index: 0, optional: false, plus1_plus1: 1, lifelink: 0, stun: 0 }}, EffectOp::GrantKeywordTargetUntilEndOfTurn {{ object: ObjectRef::Target(0), keyword: Keywords::FLYING }}, EffectOp::PreventCombatDamageToTargetThisTurn {{ target_index: 0 }}]))").unwrap();
        writeln!(out, "}}").unwrap();
    }
    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::JoustThrough))
    {
        writeln!(
            out,
            "fn spell_effect_joust_through() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(out, "    Some(EffectOp::Sequence(vec![EffectOp::DealDamage {{ target: TargetRef::Target(0), amount: 3 }}, EffectOp::GainLife {{ player: PlayerRef::Controller, amount: 1 }}]))").unwrap();
        writeln!(out, "}}").unwrap();
    }

    if cards
        .iter()
        .any(|card| matches!(special_for(&card.name), Special::NyxbornHydra))
    {
        writeln!(
            out,
            "fn spell_effect_nyxborn_hydra() -> Option<EffectOp> {{"
        )
        .unwrap();
        writeln!(
            out,
            "    Some(EffectOp::PutSourceOntoBattlefieldWithXPlusOneCounters)"
        )
        .unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    if cards.iter().any(|card| {
        card.name == "The Modern Age" && card.engine_capability != EngineCapabilityJson::NoEffect
    }) {
        writeln!(out, "fn saga_chapter_modern_age_loot() -> EffectOp {{").unwrap();
        writeln!(out, "    EffectOp::Sequence(vec![").unwrap();
        writeln!(
            out,
            "        EffectOp::DrawCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(
            out,
            "        EffectOp::DiscardCards {{ player: PlayerRef::Controller, count: 1 }},"
        )
        .unwrap();
        writeln!(out, "    ])").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
        writeln!(out, "fn saga_chapter_modern_age_transform() -> EffectOp {{").unwrap();
        writeln!(out, "    EffectOp::TransformSagaSource").unwrap();
        writeln!(out, "}}").unwrap();
        writeln!(out).unwrap();
    }

    for (card_index, card) in cards.iter().enumerate() {
        match special_for(&card.name) {
            Special::CreateTokensThenBoostControlled {
                token,
                count,
                power,
                toughness,
                keyword,
            } => {
                // Tokens first, so the resolution-time snapshot of
                // controlled creatures includes them.
                writeln!(
                    out,
                    "fn spell_effect_controlled_boost_{card_index}() -> Option<EffectOp> {{"
                )
                .unwrap();
                writeln!(out, "    let token = crate::card_def::card_id_by_name({token:?}).expect(\"{token} in CARD_DEFS\");").unwrap();
                writeln!(out, "    let mut ops = vec![EffectOp::CreateToken {{ token_def: token, controller: PlayerRef::Controller }}; {count}];").unwrap();
                writeln!(out, "    ops.push(EffectOp::BoostControlledCreaturesUntilEndOfTurn {{ power: {power}, toughness: {toughness}, keywords: Keywords::{keyword} }});").unwrap();
                writeln!(out, "    Some(EffectOp::Sequence(ops))").unwrap();
                writeln!(out, "}}").unwrap();
            }
            Special::BoostControlledOrCreateTokens {
                power,
                toughness,
                token,
                count,
            } => {
                let function = card.name.to_ascii_lowercase().replace([' ', '\''], "_");
                writeln!(
                    out,
                    "fn spell_effect_controlled_boost_{card_index}() -> Option<EffectOp> {{"
                )
                .unwrap();
                writeln!(out, "    Some(EffectOp::BoostControlledCreaturesUntilEndOfTurn {{ power: {power}, toughness: {toughness}, keywords: Keywords::NONE }})").unwrap();
                writeln!(out, "}}").unwrap();
                writeln!(
                    out,
                    "fn mode2_effect_create_tokens_{function}() -> EffectOp {{"
                )
                .unwrap();
                writeln!(out, "    let token = crate::card_def::card_id_by_name({token:?}).expect(\"{token} in CARD_DEFS\");").unwrap();
                writeln!(out, "    EffectOp::CreateTokensDynamic {{ token_def: token, controller: PlayerRef::Controller, count: crate::card_def::DynamicValueDef::Fixed({count}), tapped: false }}").unwrap();
                writeln!(out, "}}").unwrap();
            }
            _ => {}
        }
        if let Special::BoostControlledCreatures {
            power,
            toughness,
            keyword,
        } = special_for(&card.name)
        {
            writeln!(
                out,
                "fn spell_effect_controlled_boost_{card_index}() -> Option<EffectOp> {{"
            )
            .unwrap();
            writeln!(out, "    Some(EffectOp::BoostControlledCreaturesUntilEndOfTurn {{ power: {power}, toughness: {toughness}, keywords: Keywords::{keyword} }})").unwrap();
            writeln!(out, "}}").unwrap();
        }
    }

    for card in cards {
        if let Special::DivineResiliencePrepared = special_for(&card.name) {
            writeln!(out, "fn spell_effect_divine_resilience_variable_v1() -> Option<EffectOp> {{ Some(EffectOp::GrantKeywordToDeclaredTargetsUntilEndOfTurn {{ target_spec: TargetSpec::KickerControlledCreatures, keyword: Keywords::INDESTRUCTIBLE }}) }}").unwrap();
        }
        if let Special::Program { effect, mode2, .. } = special_for(&card.name) {
            let suffix = program_function_suffix(&card.name);
            writeln!(
                out,
                "fn spell_effect_program_{suffix}() -> Option<EffectOp> {{"
            )
            .unwrap();
            writeln!(out, "    Some({effect})").unwrap();
            writeln!(out, "}}").unwrap();
            if card.name == "Sheoldred's Edict" {
                writeln!(out, "fn mode3_effect_sheoldreds_edict() -> EffectOp {{ EffectOp::SacrificeCreature {{ player: PlayerRef::Opponent, filter: crate::effect::CreatureSacrificeFilter::PermanentType(CardType::Planeswalker) }} }}").unwrap();
            }
            if let Some(mode) = mode2 {
                writeln!(out, "fn mode2_effect_program_{suffix}() -> EffectOp {{").unwrap();
                writeln!(out, "    {}", mode.effect).unwrap();
                writeln!(out, "}}").unwrap();
            }
            writeln!(out).unwrap();
        }
    }

    // ---- CARD_DEFS -------------------------------------------------
    writeln!(out, "pub static CARD_DEFS: [CardDef; {}] = [", cards.len()).unwrap();
    for (card_index, c) in cards.iter().enumerate() {
        let (pips, generic, x_count) = parse_cost(&c.mana_cost);
        let special = special_for(&c.name);

        let types_src = c
            .types
            .iter()
            .map(|t| format!("CardType::{}", card_type_variant(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let subtypes_src = c
            .subtypes
            .iter()
            .map(|s| subtype_variant(s))
            .collect::<Vec<_>>()
            .join(", ");
        let supertypes_src = c
            .supertypes
            .iter()
            .map(|t| format!("Supertype::{}", supertype_variant(t)))
            .collect::<Vec<_>>()
            .join(", ");
        let produces_src = c
            .produces_mana
            .iter()
            .map(|m| format!("ManaColor::{}", color_variant(m)))
            .collect::<Vec<_>>()
            .join(", ");
        let colors_src = c
            .colors
            .iter()
            .map(|m| format!("ManaColor::{}", color_variant(m)))
            .collect::<Vec<_>>()
            .join(", ");
        let pips_src = pips.join(", ");
        let power_src = match c.power {
            Some(p) => format!("Some({p})"),
            None => "None".to_string(),
        };
        let toughness_src = match c.toughness {
            Some(t) => format!("Some({t})"),
            None => "None".to_string(),
        };

        let (target_spec_src, mut spell_effect_src, mut mana_ability_src) = match special {
            Special::DivineResiliencePrepared => (
                "TargetSpec::KickerControlledCreatures",
                "spell_effect_divine_resilience_variable_v1".to_string(),
                "no_effect".to_string(),
            ),
            Special::None => (
                "TargetSpec::None",
                "no_effect".to_string(),
                "no_effect".to_string(),
            ),
            Special::GreatFurnace => (
                "TargetSpec::None",
                "no_effect".to_string(),
                "mana_ability_add_r".to_string(),
            ),
            Special::DrawCards(count) => (
                "TargetSpec::None",
                format!("spell_effect_draw_{count}"),
                "no_effect".to_string(),
            ),
            Special::PumpCreature { .. } | Special::PumpCreatureThenDraw { .. } => (
                "TargetSpec::Creature",
                format!(
                    "spell_effect_{}",
                    c.name.to_ascii_lowercase().replace([' ', '\'', '-'], "_")
                ),
                "no_effect".to_string(),
            ),
            Special::BurnAnyTarget(amount) => (
                "TargetSpec::AnyTarget",
                format!("spell_effect_burn_any_target_{amount}"),
                "no_effect".to_string(),
            ),
            Special::ChainLightning => (
                "TargetSpec::AnyTarget",
                "spell_effect_chain_lightning".to_string(),
                "no_effect".to_string(),
            ),
            Special::TargetPlayerDraw { draw } => (
                "TargetSpec::AnyPlayer",
                format!("spell_effect_target_player_draw_{draw}"),
                "no_effect".to_string(),
            ),
            Special::DrawThenDiscard { draw, discard } => (
                "TargetSpec::None",
                format!("spell_effect_draw_then_discard_{draw}_{discard}"),
                "no_effect".to_string(),
            ),
            Special::ExtractAConfession => (
                "TargetSpec::None",
                "spell_effect_extract_a_confession".to_string(),
                "no_effect".to_string(),
            ),
            Special::GrabThePrize => (
                "TargetSpec::None",
                "spell_effect_grab_the_prize".to_string(),
                "no_effect".to_string(),
            ),
            Special::HighwayRobbery => (
                "TargetSpec::None",
                "spell_effect_highway_robbery".to_string(),
                "no_effect".to_string(),
            ),
            Special::SearingBlaze => (
                "TargetSpec::PlayerThenTheirCreature",
                "spell_effect_searing_blaze".to_string(),
                "no_effect".to_string(),
            ),
            Special::CounterTarget(filter) => (
                filter.target_spec(),
                "spell_effect_counter_target".to_string(),
                "no_effect".to_string(),
            ),
            Special::SteelSabotage => (
                StackSpellFilter::Artifact.target_spec(),
                "spell_effect_counter_target".to_string(),
                "no_effect".to_string(),
            ),
            Special::PiracyCharm => (
                "TargetSpec::Creature",
                "spell_effect_piracy_charm_islandwalk".to_string(),
                "no_effect".to_string(),
            ),
            Special::CastIntoTheFire => (
                "TargetSpec::UpToTwoCreatures",
                "spell_effect_cast_into_the_fire_damage".to_string(),
                "no_effect".to_string(),
            ),
            Special::DustToDust => (
                "TargetSpec::ExactlyTwoArtifactPermanents",
                "spell_effect_dust_to_dust".to_string(),
                "no_effect".to_string(),
            ),
            Special::PhantomInterference => (
                "TargetSpec::None",
                "spell_effect_phantom_interference_spirit".to_string(),
                "no_effect".to_string(),
            ),
            Special::ThrabenCharm => (
                "TargetSpec::Creature",
                "spell_effect_thraben_charm_damage".to_string(),
                "no_effect".to_string(),
            ),
            Special::CounterUnlessPaysGeneric { filter, generic } => (
                filter.target_spec(),
                format!("spell_effect_counter_target_unless_pays_generic_{generic}"),
                "no_effect".to_string(),
            ),
            Special::CounterTargetThenLoot => (
                StackSpellFilter::Any.target_spec(),
                "spell_effect_counter_target_then_loot".to_string(),
                "no_effect".to_string(),
            ),
            Special::ReturnCreatureCardsThenDiscard => (
                "TargetSpec::UpToTwoCreatureCardsInOwnGraveyard",
                "spell_effect_return_creature_cards_then_discard".to_string(),
                "no_effect".to_string(),
            ),
            Special::ColorBlast {
                checked_color,
                filter_timing: BlastFilterTiming::Targeting,
            } => (
                checked_color.filtered_spell_target_spec(),
                "spell_effect_counter_target".to_string(),
                "no_effect".to_string(),
            ),
            Special::ColorBlast {
                checked_color,
                filter_timing: BlastFilterTiming::Resolution,
            } => (
                "TargetSpec::AnySpellOnStack",
                format!("spell_effect_counter_target_if_{}", checked_color.suffix()),
                "no_effect".to_string(),
            ),
            Special::EndTheFestivities => (
                "TargetSpec::None",
                "spell_effect_end_the_festivities".to_string(),
                "no_effect".to_string(),
            ),
            Special::GalvanicBlast => (
                "TargetSpec::AnyTarget",
                "spell_effect_galvanic_blast".to_string(),
                "no_effect".to_string(),
            ),
            Special::BurstLightning => (
                "TargetSpec::AnyTarget",
                "spell_effect_burst_lightning".to_string(),
                "no_effect".to_string(),
            ),
            Special::RallyAtTheHornburg => (
                "TargetSpec::None",
                "spell_effect_rally_at_the_hornburg".to_string(),
                "no_effect".to_string(),
            ),
            Special::RecklessImpulse => (
                "TargetSpec::None",
                "spell_effect_reckless_impulse".to_string(),
                "no_effect".to_string(),
            ),
            Special::WindingWay => (
                "TargetSpec::None",
                "spell_effect_winding_way".to_string(),
                "no_effect".to_string(),
            ),
            Special::LookTopSelectByTypeToHandBottomRest { look, card_type } => (
                "TargetSpec::None",
                format!(
                    "spell_effect_look_top_{look}_select_{}_to_hand_bottom_rest",
                    card_type.to_ascii_lowercase()
                ),
                "no_effect".to_string(),
            ),
            Special::LookReorderMayShuffleThenDraw { look, draw } => (
                "TargetSpec::None",
                format!("spell_effect_look_reorder_may_shuffle_then_draw_{look}_{draw}"),
                "no_effect".to_string(),
            ),
            Special::DrawThenPutHandOnLibraryTop { draw, put } => (
                "TargetSpec::None",
                format!("spell_effect_draw_then_put_hand_on_library_top_{draw}_{put}"),
                "no_effect".to_string(),
            ),
            Special::ScryThenDraw { scry, draw } => (
                "TargetSpec::None",
                format!("spell_effect_scry_then_draw_{scry}_{draw}"),
                "no_effect".to_string(),
            ),
            Special::DeemInferior => (
                "TargetSpec::NonlandPermanent",
                "spell_effect_deem_inferior".to_string(),
                "no_effect".to_string(),
            ),
            Special::UnchartedVoyage => (
                "TargetSpec::Creature",
                "spell_effect_uncharted_voyage".to_string(),
                "no_effect".to_string(),
            ),
            Special::TapAndSkipNextUntap => (
                "TargetSpec::Creature",
                "spell_effect_tap_and_skip_next_untap".to_string(),
                "no_effect".to_string(),
            ),
            Special::DestroyNonlegendaryCreature => (
                "TargetSpec::NonlegendaryCreature",
                "spell_effect_destroy_nonlegendary_creature".to_string(),
                "no_effect".to_string(),
            ),
            Special::StandardProgram { target_spec, .. } => (
                target_spec,
                standard_program_function(&c.name),
                "no_effect".to_string(),
            ),
            Special::DestroyCreature => (
                "TargetSpec::Creature",
                "spell_effect_destroy_creature".to_string(),
                "no_effect".to_string(),
            ),
            Special::DestroyNonblackCreature => (
                "TargetSpec::NonblackCreature",
                "spell_effect_destroy_nonblack_creature".to_string(),
                "no_effect".to_string(),
            ),
            Special::DestroyArtifact => (
                "TargetSpec::ArtifactPermanent",
                "spell_effect_destroy_artifact".to_string(),
                "no_effect".to_string(),
            ),
            Special::GrantCantBeBlockedUntilEndOfTurn => (
                "TargetSpec::Creature",
                "spell_effect_grant_cant_be_blocked_until_end_of_turn".to_string(),
                "no_effect".to_string(),
            ),
            Special::MayDiscardThenDraw { .. }
            | Special::CreateTokens { .. }
            | Special::PumpOpponentsCreatures { .. } => (
                "TargetSpec::None",
                format!(
                    "spell_effect_{}",
                    c.name.to_ascii_lowercase().replace([' ', '\''], "_")
                ),
                "no_effect".to_string(),
            ),
            Special::PumpTargetPlayersCreatures { .. } => (
                "TargetSpec::AnyPlayer",
                format!(
                    "spell_effect_{}",
                    c.name.to_ascii_lowercase().replace([' ', '\''], "_")
                ),
                "no_effect".to_string(),
            ),
            Special::SmashToSmithereens => (
                "TargetSpec::ArtifactPermanent",
                "spell_effect_smash_to_smithereens".to_string(),
                "no_effect".to_string(),
            ),
            Special::DestroyLand => (
                "TargetSpec::Land",
                "spell_effect_destroy_land".to_string(),
                "no_effect".to_string(),
            ),
            Special::ReturnCreatureOrLandFromGraveyardAndGainLife { amount } => (
                "TargetSpec::CreatureOrLandCardInGraveyard",
                format!(
                    "spell_effect_return_creature_or_land_from_graveyard_and_gain_life_{amount}"
                ),
                "no_effect".to_string(),
            ),
            Special::DamageEachCreatureWithoutSubtype {
                amount,
                excluded_subtype,
            } => (
                "TargetSpec::None",
                format!(
                    "spell_effect_damage_each_creature_without_{}_{}",
                    excluded_subtype.to_ascii_lowercase(),
                    amount
                ),
                "no_effect".to_string(),
            ),
            Special::DrawThenCreateToken { .. } | Special::GainPaidCostManaValueThenDraw { .. } => {
                (
                    "TargetSpec::None",
                    format!(
                        "spell_effect_{}",
                        c.name.to_ascii_lowercase().replace([' ', '\''], "_")
                    ),
                    "no_effect".to_string(),
                )
            }
            Special::MillThenDraw { player, mill, draw } => {
                let (target_spec, player_suffix) = match player {
                    MillPlayer::Controller => ("TargetSpec::None", "controller"),
                    MillPlayer::Target0 => ("TargetSpec::AnyPlayer", "target_0"),
                };
                (
                    target_spec,
                    format!("spell_effect_mill_then_draw_{player_suffix}_{mill}_{draw}"),
                    "no_effect".to_string(),
                )
            }
            Special::ReturnOwnGraveyardCreatureToBattlefield => (
                "TargetSpec::CreatureCardInOwnGraveyard",
                "spell_effect_return_own_graveyard_creature_to_battlefield".to_string(),
                "no_effect".to_string(),
            ),
            Special::SearchForestToHand => (
                "TargetSpec::None",
                "spell_effect_search_forest_to_hand".to_string(),
                "no_effect".to_string(),
            ),
            Special::GrimTutor => (
                "TargetSpec::None",
                "spell_effect_grim_tutor".to_string(),
                "no_effect".to_string(),
            ),
            Special::RevengeOfTheRats => (
                "TargetSpec::None",
                "spell_effect_revenge_of_the_rats".to_string(),
                "no_effect".to_string(),
            ),
            Special::GrowFromTheAshes => (
                "TargetSpec::None",
                "spell_effect_grow_from_the_ashes".to_string(),
                "no_effect".to_string(),
            ),
            Special::AddPlusOnePlusOneAndLifelinkCounters => (
                "TargetSpec::Creature",
                "spell_effect_add_plus_one_plus_one_and_lifelink_counters".to_string(),
                "no_effect".to_string(),
            ),
            Special::BindTheMonster => (
                "TargetSpec::Creature",
                "spell_effect_bind_the_monster".to_string(),
                "no_effect".to_string(),
            ),
            Special::Snap => (
                "TargetSpec::Creature",
                "spell_effect_snap".to_string(),
                "no_effect".to_string(),
            ),
            Special::DamageCannotBePreventedThisTurn => (
                "TargetSpec::None",
                "spell_effect_damage_cannot_be_prevented_this_turn".to_string(),
                "no_effect".to_string(),
            ),
            Special::PrismaticStrands => (
                "TargetSpec::None",
                "spell_effect_prismatic_strands".to_string(),
                "no_effect".to_string(),
            ),
            Special::CleansingWildfire => (
                "TargetSpec::Land",
                "spell_effect_cleansing_wildfire".to_string(),
                "no_effect".to_string(),
            ),
            Special::Duress => (
                "TargetSpec::TargetOpponent",
                "spell_effect_duress".to_string(),
                "no_effect".to_string(),
            ),
            Special::ToxinAnalysis => (
                "TargetSpec::Creature",
                "spell_effect_toxin_analysis".to_string(),
                "no_effect".to_string(),
            ),
            Special::FullBore => (
                "TargetSpec::ControlledCreature",
                "spell_effect_full_bore".to_string(),
                "no_effect".to_string(),
            ),
            Special::WeatherTheStorm => (
                "TargetSpec::None",
                "spell_effect_weather_the_storm".to_string(),
                "no_effect".to_string(),
            ),
            Special::MonstrousEmergence => (
                "TargetSpec::Creature",
                "spell_effect_monstrous_emergence".to_string(),
                "no_effect".to_string(),
            ),
            Special::BiteDown => (
                "TargetSpec::ControlledCreatureThenOpponentCreatureOrPlaneswalker",
                "spell_effect_bite_down".to_string(),
                "no_effect".to_string(),
            ),
            Special::FellingBlow => (
                "TargetSpec::ControlledCreatureThenOpponentCreature",
                "spell_effect_felling_blow".to_string(),
                "no_effect".to_string(),
            ),
            Special::FleetingFlight => (
                "TargetSpec::Creature",
                "spell_effect_fleeting_flight".to_string(),
                "no_effect".to_string(),
            ),
            Special::JoustThrough => (
                "TargetSpec::AttackingOrBlockingCreature",
                "spell_effect_joust_through".to_string(),
                "no_effect".to_string(),
            ),
            Special::BoostControlledCreatures { .. }
            | Special::CreateTokensThenBoostControlled { .. }
            | Special::BoostControlledOrCreateTokens { .. } => (
                "TargetSpec::None",
                format!("spell_effect_controlled_boost_{card_index}"),
                "no_effect".to_string(),
            ),
            Special::NyxbornHydra => (
                "TargetSpec::None",
                "spell_effect_nyxborn_hydra".to_string(),
                "no_effect".to_string(),
            ),
            Special::Program { target, .. } => (
                program_target_spec_src(target),
                format!("spell_effect_program_{}", program_function_suffix(&c.name)),
                "no_effect".to_string(),
            ),
        };

        let executable = c.engine_capability != EngineCapabilityJson::NoEffect;
        if executable && matches!(special, Special::None) && is_ordinary_permanent(c) {
            spell_effect_src = "spell_effect_ordinary_permanent".to_string();
        }

        // Keep the historical function-pointer program for single-color
        // sources. Multi-color sources expose one action per printed mana
        // ability through `CardDef::mana_ability_choices` below.
        let mana_ability_colors = if executable && has_activated_mana_ability(c) {
            primary_mana_ability_colors(c)
        } else {
            Vec::new()
        };
        if mana_ability_colors.len() == 1 {
            let color = mana_ability_colors[0];
            let suffix = color.to_ascii_lowercase();
            color_variant(color);
            mana_ability_src = format!("mana_ability_add_{suffix}");
        }
        // A conditional yield replaces the fixed single-color program with
        // the evaluator-backed one emitted above.
        if executable {
            if let Some(function) = conditional_tap_yield_program_for(&c.name) {
                mana_ability_src = function.to_string();
            }
        }

        let has_spell_program = spell_effect_src != "no_effect";
        let has_mana_program = !mana_ability_colors.is_empty();
        if executable && !c.is_token {
            // A land without a mana ability must still have printed rules
            // text the kernel executes (Evolving Wilds' fetch ability).
            if c.is_land
                && !has_mana_program
                && activated_ability_recipes_for(activated_recipe_key(c)).is_empty()
                && !build_eternal_e7a_v1::static_only_land(&c.name)
                && !build_eternal_p2c_v1::static_only_land(&c.name)
            {
                panic!(
                    "cards_v1.json: executable land {:?} has no generated mana program",
                    c.name
                );
            }
            if !c.is_land && !has_spell_program {
                panic!(
                    "cards_v1.json: executable nonland {:?} has no generated spell program",
                    c.name
                );
            }
        }
        if !executable && (has_spell_program || has_mana_program) {
            panic!(
                "cards_v1.json: no-effect card {:?} unexpectedly received an executable program",
                c.name
            );
        }

        writeln!(out, "    CardDef {{").unwrap();
        writeln!(out, "        name: {:?},", c.name).unwrap();
        writeln!(
            out,
            "        capability: {},",
            capability_src(c.engine_capability)
        )
        .unwrap();
        writeln!(
            out,
            "        cost: Cost {{ pips: &[{pips_src}], generic: {generic}, x_count: {x_count} }},"
        )
        .unwrap();
        writeln!(
            out,
            "        generic_cost_reduction: {},",
            generic_cost_reduction_for(&c.name)
        )
        .unwrap();
        writeln!(out, "        ward_cost: {},", ward_cost_for(&c.name)).unwrap();
        writeln!(
            out,
            "        spell_cannot_be_countered: {},",
            spell_cannot_be_countered_for(c)
        )
        .unwrap();
        writeln!(
            out,
            "        records_mana_spent: {},",
            records_mana_spent_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        equipment: {},",
            equipment_src(equipment_for(&c.name))
        )
        .unwrap();
        writeln!(out, "        types: &[{types_src}],").unwrap();
        writeln!(out, "        subtypes: &[{subtypes_src}],").unwrap();
        writeln!(out, "        supertypes: &[{supertypes_src}],").unwrap();
        writeln!(out, "        power: {power_src},").unwrap();
        writeln!(out, "        toughness: {toughness_src},").unwrap();
        writeln!(out, "        is_land: {},", c.is_land).unwrap();
        writeln!(out, "        produces_mana: &[{produces_src}],").unwrap();
        writeln!(out, "        colors: &[{colors_src}],").unwrap();
        writeln!(out, "        target_spec: {target_spec_src},").unwrap();
        writeln!(out, "        starting_loyalty: {:?},", c.starting_loyalty).unwrap();
        writeln!(
            out,
            "        enters_with_plus_one_counters: {},",
            enters_with_plus_one_counters_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        controlled_counter_keyword: {},",
            controlled_counter_keyword_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        controlled_creature_grant: {},",
            controlled_creature_grant_for(&c.name)
        )
        .unwrap();
        writeln!(out, "        keywords: {},", keywords_for(c)).unwrap();
        writeln!(
            out,
            "        game_outcome_protection_v1: {},",
            game_outcome_protection_for(&c.name)
        )
        .unwrap();
        writeln!(out, "        spell_effect: {spell_effect_src},").unwrap();
        writeln!(out, "        mana_ability: {mana_ability_src},").unwrap();
        writeln!(out, "        alt_cost: {},", alt_cost_for(&c.name)).unwrap();
        writeln!(out, "        kicker_cost: {},", kicker_cost_for(&c.name)).unwrap();
        writeln!(
            out,
            "        additional_cost: {},",
            additional_cost_for(&c.name)
        )
        .unwrap();
        writeln!(out, "        flashback: {},", flashback_for(&c.name)).unwrap();
        writeln!(
            out,
            "        activated_abilities: {},",
            activated_abilities_for(activated_recipe_key(c))
        )
        .unwrap();
        writeln!(out, "        plot_cost: {},", plot_cost_for(&c.name)).unwrap();
        writeln!(out, "        madness_cost: {},", madness_cost_for(&c.name)).unwrap();
        writeln!(out, "        mode2: {},", mode2_for(&c.name)).unwrap();
        writeln!(out, "        mode3: {},", mode3_for(&c.name)).unwrap();
        let extra_modes = if c.name == "Gix's Command" {
            "&[ModeDef { target_spec: TargetSpec::None, effect: crate::effect::standard_selection_v1::gix_pair_3 }, ModeDef { target_spec: TargetSpec::None, effect: crate::effect::standard_selection_v1::gix_pair_4 }, ModeDef { target_spec: TargetSpec::None, effect: crate::effect::standard_selection_v1::gix_pair_5 }]"
        } else {
            build_eternal_lurrus_v1::additional_modes_for(&c.name)
        };
        #[cfg(feature = "popular-202612-fixtures")]
        let extra_modes = match build_popular_w06_v1::additional_modes_for(&c.name) {
            "&[]" => extra_modes,
            modes => modes,
        };
        writeln!(out, "        additional_modes: {extra_modes},").unwrap();
        let kicked_target = if c.name == "Tear Asunder" {
            "Some(TargetSpec::NonlandPermanent)"
        } else if c.name == "Bloodchief's Thirst" {
            "Some(TargetSpec::CreatureOrPlaneswalker)"
        } else {
            "None"
        };
        writeln!(out, "        kicked_target_spec: {kicked_target},").unwrap();
        writeln!(out, "        is_token: {},", c.is_token).unwrap();
        writeln!(out, "        escape: {},", escape_for(&c.name)).unwrap();
        let mana_ability_choices_src = mana_ability_colors
            .iter()
            .map(|color| format!("ManaColor::{}", color_variant(color)))
            .collect::<Vec<_>>()
            .join(", ");
        writeln!(
            out,
            "        mana_ability_choices: &[{mana_ability_choices_src}],"
        )
        .unwrap();
        writeln!(
            out,
            "        enters_battlefield_tapped: {},",
            executable && enters_battlefield_tapped(c)
        )
        .unwrap();
        writeln!(
            out,
            "        mana_ability_def: {},",
            if executable {
                mana_ability_def_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        minimum_blockers: {},",
            minimum_blockers_for(&c.name)
        )
        .unwrap();
        writeln!(out, "        omen: {},", omen_for(&c.name)).unwrap();
        writeln!(out, "        mana_value: {},", c.mana_value).unwrap();
        writeln!(
            out,
            "        mana_ability_includes_chosen_color: {},",
            executable && mana_ability_includes_chosen_color(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        as_enters_choose_color_other_than: {},",
            if executable {
                as_enters_choose_color_other_than(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        additional_mana_abilities: {},",
            if executable {
                additional_mana_abilities_for(&c.name)
            } else {
                "&[]".to_string()
            }
        )
        .unwrap();
        writeln!(out, "        object_name: {:?},", object_name_for(&c.name)).unwrap();
        writeln!(
            out,
            "        enters_battlefield_tapped_unless: {},",
            if executable {
                enters_battlefield_tapped_unless_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(out, "        attachment: {},", attachment_for(&c.name)).unwrap();
        writeln!(
            out,
            "        transform_face: {},",
            if executable {
                transform_face_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        saga: {},",
            if executable {
                saga_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        optional_additional_cost: {},",
            if executable {
                optional_additional_cost_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        changeling: {},",
            executable && changeling_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        bestow: {},",
            if executable {
                bestow_for(&c.name)
            } else {
                "None".to_string()
            }
        )
        .unwrap();
        writeln!(out, "        delve: {},", executable && delve_for(&c.name)).unwrap();
        writeln!(
            out,
            "        adventure: {},",
            if executable {
                adventure_for(&c.name)
            } else {
                "None".to_string()
            }
        )
        .unwrap();
        writeln!(
            out,
            "        cant_be_blocked_by_monarchs_creatures: {},",
            executable && cant_be_blocked_by_monarchs_creatures_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        conditional_tap_yield: {},",
            if executable {
                conditional_tap_yield_for(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        let standard = land_fields(&c.name, executable);
        writeln!(
            out,
            "        enters_tapped_unless_controller: {},",
            standard.enters_tapped_unless_controller
        )
        .unwrap();
        writeln!(
            out,
            "        additional_mana_ability_conditions: {},",
            standard.additional_mana_ability_conditions
        )
        .unwrap();
        writeln!(
            out,
            "        restricted_mana_abilities: {},",
            if executable && c.name == "Secluded Courtyard" && !eternal_fixtures() {
                "&[RestrictedManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], restriction: ManaSpendRestrictionDef::ChosenCreatureTypeV60(None) }]"
            } else if executable && c.name == "Secluded Courtyard" {
                // The eternal catalog's copy chooses its type as Cavern of
                // Souls does; its creature-ability spending is
                // `eternal_e9b_v1::courtyard_permits_ability`.
                "&[RestrictedManaAbilityDef { colors: &[ManaColor::W, ManaColor::U, ManaColor::B, ManaColor::R, ManaColor::G], restriction: ManaSpendRestrictionDef::CreatureSpellOfChosenTypeV1 }]"
            } else { standard.restricted_mana_abilities.as_str() }
        )
        .unwrap();
        writeln!(out, "        animation: {},", standard.animation).unwrap();
        writeln!(
            out,
            "        activated_ability_generic_reductions: {},",
            standard.activated_ability_generic_reductions
        )
        .unwrap();
        writeln!(
            out,
            "        combat_static_rules: {},",
            combat_static_rules_for(&c.name)
        )
        .unwrap();
        writeln!(
            out,
            "        as_enters_color_choice_v1: {},",
            if executable {
                as_enters_color_choice_v1(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        creature_type_entry_v1: {},",
            if executable && c.name == "Banner of Kinship" {
                "Some(CreatureTypeEntryDefV1::FellowshipAndChosenTypeAnthem)"
            } else if executable && c.name == "Secluded Courtyard" && !eternal_fixtures() {
                "Some(CreatureTypeEntryDefV1::ChosenTypeCreatureSpellOrAbilityMana)"
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        chosen_color_creature_boost_v1: {},",
            if executable {
                chosen_color_creature_boost_v1(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        damage_replacement_v1: {},",
            if executable {
                damage_replacement_v1(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        token_counter_replacement_v48: {},",
            if executable && c.name == "Doubling Season" {
                "Some(TokenCounterReplacementDefV48::DoubleEffectTokensAndControlledPermanentCounters)"
            } else if executable && c.name == "Giada, Font of Hope" {
                "Some(TokenCounterReplacementDefV48::OtherControlledSubtypeEntry(Subtype::Angel))"
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        starting_life_self_bonuses_v1: {},",
            if executable {
                starting_life_self_bonuses_v1(&c.name)
            } else {
                "&[]"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        source_type_hexproof_v1: {},",
            if executable {
                source_type_hexproof_v1(&c.name)
            } else {
                "None"
            }
        )
        .unwrap();
        writeln!(
            out,
            "        other_controlled_nontoken_death_v1: {},",
            other_controlled_nontoken_death_v1(c)
        )
        .unwrap();
        writeln!(out, "    }},").unwrap();
    }
    writeln!(out, "];").unwrap();
    writeln!(out).unwrap();

    // ---- name -> id --------------------------------------------------
    // Stable sorting keeps the first definition for each exact spelling.
    let mut by_name: Vec<_> = cards
        .iter()
        .enumerate()
        .map(|(id, card)| (card.name.as_str(), id))
        .collect();
    by_name.sort_by_key(|&(name, _)| (name.len(), name));
    by_name.dedup_by_key(|entry| entry.0);
    writeln!(out, "pub fn card_id_by_name(name: &str) -> Option<u16> {{").unwrap();
    writeln!(out, "    static BY_NAME: &[(&str, u16)] = &[").unwrap();
    for (name, id) in by_name {
        writeln!(out, "        ({name:?}, {id}),").unwrap();
    }
    writeln!(out, "    ];").unwrap();
    writeln!(
        out,
        "    BY_NAME.binary_search_by_key(&(name.len(), name), |&(key, _)| (key.len(), key))"
    )
    .unwrap();
    writeln!(out, "        .ok().map(|index| BY_NAME[index].1)").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    #[cfg(feature = "popular-202612-fixtures")]
    let deck_aliases = build_popular_v1::deck_aliases(cards);
    #[cfg(feature = "popular-202612-fixtures")]
    {
        writeln!(
            out,
            "pub(crate) fn imported_deck_card_id(name: &str) -> Option<u16> {{"
        )
        .unwrap();
        writeln!(out, "    card_id_by_name(match name {{").unwrap();
        for (alias, canonical) in &deck_aliases {
            writeln!(out, "        {alias:?} => {canonical:?},").unwrap();
        }
        writeln!(out, "        _ => name,").unwrap();
        writeln!(out, "    }})").unwrap();
        writeln!(out, "}}").unwrap();
    }

    // ---- visible name (front/transform-back/adventure face) -> (id, face) --
    // Front names always resolve to face 0; a transforming card's back-face
    // name resolves to face 1 (`ObjectStateV4::face_index`'s meaning). An
    // Adventure card's spell-side name (Fang Dragon's "Forktail Sweep")
    // resolves to face 2 -- purely a lookup convention for name resolution,
    // unrelated to `ObjectStateV4::face_index`/`on_adventure`, which never
    // takes the value 2 (face_index is reserved for transform). Tokens are
    // not included here: they already resolve by their registry name
    // through `card_id_by_name`, and a token has no alternate face.
    writeln!(
        out,
        "pub fn card_id_by_visible_name(name: &str) -> Option<(u16, u8)> {{"
    )
    .unwrap();
    writeln!(out, "    match name {{").unwrap();
    for (i, c) in cards.iter().enumerate() {
        writeln!(out, "        {:?} => Some(({i}, 0)),", c.name).unwrap();
    }
    for (i, c) in cards.iter().enumerate() {
        if let Some(back_name) = transform_face_name_for(&c.name) {
            writeln!(out, "        {back_name:?} => Some(({i}, 1)),").unwrap();
        }
    }
    for (i, c) in cards.iter().enumerate() {
        if let Some(adventure_name) = adventure_face_name_for(&c.name) {
            writeln!(out, "        {adventure_name:?} => Some(({i}, 2)),").unwrap();
        }
    }
    writeln!(out, "        _ => None,").unwrap();
    writeln!(out, "    }}").unwrap();
    writeln!(out, "}}").unwrap();
    writeln!(out).unwrap();

    // ---- content + executable-recipe hash ------------------------------
    // v35 (`limited-fdn-fixtures` builds only) appends the first six FDN
    // fixture definitions to the v34 registry. The contract hashes
    // every generated CardDef selector plus semantic tokens from
    // the same `Special` and structured activated-ability recipes that emit
    // executable definitions. Lorien's Draw3/search and Deep Analysis's
    // target-player draw/ordered flashback and Sleep's ordered Escape cost
    // remain bound alongside each Blast's checked color and
    // targeting-versus-resolution filter timing. Wildfire utility effects,
    // typed battlefield searches, Storm, and Clue remain bound too.
    // v33 adds Fang Dragon's Adventure characteristics/effect (Forktail
    // Sweep) and Azure Fleet Admiral's `cant_be_blocked_by_monarchs_creatures`
    // static flag; the monarch draw/combat-transfer triggers themselves are
    // engine-owned, not per-card recipes, so they add no new canon token
    // (Azure Fleet Admiral's ETB grant is already covered by the existing
    // `trigger=` token via `etb:become_monarch`).
    // v34 adds `conditional_tap_yield`, the board-dependent per-tap mana
    // amount of the three Urza lands, appended after
    // `cant_be_blocked_by_monarchs_creatures` without renumbering prior
    // definitions.
    // Metadata-only registry fields (timestamps, java_file paths, complexity
    // tags) remain intentionally outside the contract.
    let mut canon = String::from(
        if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some() {
            "kernel_carddb/v70\n"
        } else {
            "kernel_carddb/v34\n"
        },
    );
    if standard_magezero_fixtures() {
        // `standard-magezero-fixtures` builds: the Pauper prefix plus
        // `data/standard/magezero_v1/cards_v1.json`, versioned separately
        // from the FDN Limited catalog.
        canon = String::from("kernel_carddb_standard/v7\n");
    }
    if eternal_fixtures() {
        // `eternal-fixtures` builds: the Standard catalog plus
        // `data/eternal_v1/cards_v1.json`, versioned separately.
        canon = String::from(
            match (
                cfg!(feature = "popular-202612-fixtures"),
                cfg!(feature = "eternal-anonymous-copy-fixtures"),
            ) {
                (true, true) => "kernel_carddb_popular_202612/v2\n",
                (false, true) => "kernel_carddb_eternal/v2\n",
                (true, false) => "kernel_carddb_popular_202612/v1\n",
                (false, false) => "kernel_carddb_eternal/v1\n",
            },
        );
    }
    if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some() {
        canon.push_str("counter_target_spell_guard=bound_stack_spell_can_be_countered\n");
    }
    #[cfg(feature = "popular-202612-fixtures")]
    for (alias, canonical) in &deck_aliases {
        canon.push_str(&format!("deck_alias={alias:?}|{canonical:?}\n"));
    }
    for c in cards {
        canon.push_str(&c.name);
        canon.push('|');
        canon.push_str(&c.mana_cost);
        canon.push('|');
        canon.push_str(&c.mana_value.to_string());
        canon.push('|');
        canon.push_str(&c.types.join(","));
        canon.push('|');
        canon.push_str(&c.subtypes.join(","));
        canon.push('|');
        canon.push_str(&c.supertypes.join(","));
        canon.push('|');
        canon.push_str(&c.power.map(|p| p.to_string()).unwrap_or_default());
        canon.push('|');
        canon.push_str(&c.toughness.map(|t| t.to_string()).unwrap_or_default());
        if let Some(loyalty) = c.starting_loyalty {
            canon.push_str(&format!(";starting_loyalty={loyalty}"));
        }
        let entry_counters = enters_with_plus_one_counters_for(&c.name);
        let combat_rules = combat_static_rules_for(&c.name);
        if combat_rules != "CombatStaticRulesDef::NONE" {
            canon.push_str(&format!(";combat_static_rules={combat_rules}"));
        }
        if entry_counters != "None" {
            canon.push_str(&format!(";entry_counters={entry_counters}"));
        }
        if c.name == "Goblin Boarders" {
            canon.push_str(";raid_entry_counters=controller_declared_attackers_this_turn:round_and_active_seat:printed_abilities_active:plus_one_counter:1:before_entry_events_and_sbas");
        }
        let creature_grant = controlled_creature_grant_for(&c.name);
        if creature_grant != "None" {
            canon.push_str(&format!(";controlled_creature_grant={creature_grant}"));
        }
        let counter_keyword = controlled_counter_keyword_for(&c.name);
        if counter_keyword != "None" {
            canon.push_str(&format!(";controlled_counter_keyword={counter_keyword}"));
        }
        let outcome_protection = game_outcome_protection_for(&c.name);
        if outcome_protection != "None" {
            canon.push_str(&format!(";game_outcome_protection_v1={outcome_protection}"));
        }
        canon.push('|');
        canon.push_str(if c.is_land { "L" } else { "-" });
        canon.push('|');
        canon.push_str(&c.produces_mana.join(","));
        canon.push('|');
        canon.push_str(&c.colors.join(","));
        canon.push('|');
        canon.push_str(if c.is_token { "T" } else { "-" });
        canon.push('|');
        canon.push_str(match c.engine_capability {
            EngineCapabilityJson::NoEffect => "no_effect",
            EngineCapabilityJson::Partial => "partial",
            EngineCapabilityJson::Full => "full",
        });
        canon.push('|');
        // Reuse the exact source fragment that generates CardDef so a change
        // to the generated reducer definition necessarily changes the frozen
        // database identity. Evaluator semantics remain source/version gated.
        // `None` is included too, preserving positional separation and making
        // addition/removal equally visible.
        canon.push_str(generic_cost_reduction_for(&c.name));
        canon.push('|');
        canon.push_str(ward_cost_for(&c.name));
        canon.push('|');
        if env::var_os("CARGO_FEATURE_LIMITED_FDN_FIXTURES").is_some() {
            canon.push_str("spell_cannot_be_countered=");
            canon.push_str(if spell_cannot_be_countered_for(c) {
                "true"
            } else {
                "false"
            });
            canon.push('|');
        }
        canon.push_str("equipment=");
        canon.push_str(equipment_for(&c.name));
        canon.push('|');
        // Reuse the exact generated source fragments plus the stable spell
        // recipe token. This covers every field selected by the generator for
        // `CardDef`; runtime primitive implementation changes remain pinned
        // separately by the source revision.
        // Surge Engine historically contributed Defender twice to this exact
        // catalog token. Its deduplicated generated expression has the same bits,
        // while the frozen Standard identity must retain the original token.
        if c.name == "Surge Engine" && c.mechanics.iter().any(|m| m == "defender") {
            canon.push_str("Keywords(Keywords::DEFENDER.0 | Keywords::DEFENDER.0)");
        } else {
            canon.push_str(&keywords_for(c));
        }
        canon.push('|');
        canon.push_str("mana_ability_choices=");
        if c.engine_capability != EngineCapabilityJson::NoEffect && has_activated_mana_ability(c) {
            canon.push_str(&primary_mana_ability_colors(c).join(","));
        }
        canon.push('|');
        canon.push_str("enters_battlefield_tapped=");
        canon.push_str(
            if c.engine_capability != EngineCapabilityJson::NoEffect && enters_battlefield_tapped(c)
            {
                "true"
            } else {
                "false"
            },
        );
        canon.push('|');
        canon.push_str("mana_ability_def=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            mana_ability_def_for(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("mana_ability_includes_chosen_color=");
        canon.push_str(
            if c.engine_capability != EngineCapabilityJson::NoEffect
                && mana_ability_includes_chosen_color(&c.name)
            {
                "true"
            } else {
                "false"
            },
        );
        canon.push('|');
        // Absent new descriptors add no semantic token to any predecessor.
        if c.engine_capability != EngineCapabilityJson::NoEffect
            && source_type_hexproof_v1(&c.name) != "None"
        {
            canon.push_str("source_type_hexproof_v1=Instants|");
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect
            && starting_life_self_bonuses_v1(&c.name) != "&[]"
        {
            canon.push_str("starting_life_self_bonuses_v1=");
            canon.push_str(starting_life_self_bonuses_v1(&c.name));
            canon.push('|');
        }
        if other_controlled_nontoken_death_v1(c) != "None" {
            canon.push_str(
                "other_controlled_nontoken_death_v1=MayRevealCreatureToHandRandomBottom|",
            );
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect && c.name == "Giada, Font of Hope"
        {
            canon.push_str("token_counter_replacement_v48=OtherControlledSubtypeEntry(Angel):preentry_sources_and_count:excludes_entrant:simultaneous_batch_snapshot|" );
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect && c.name == "Doubling Season" {
            canon.push_str(
                "token_counter_replacement_v48=DoubleEffectTokensAndControlledPermanentCounters|",
            );
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect
            && as_enters_color_choice_v1(&c.name) != "None"
        {
            canon
                .push_str("as_enters_color_choice_v1=AnyWubrg|chosen_color_creature_boost_v1=1,0|");
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect
            && c.name == "Secluded Courtyard"
            && eternal_fixtures()
        {
            canon.push_str("restricted_mana_abilities=WUBRG:CreatureSpellOfChosenTypeV1:or_chosen_type_creature_source_ability|");
        } else if c.engine_capability != EngineCapabilityJson::NoEffect
            && c.name == "Secluded Courtyard"
        {
            canon.push_str("creature_type_entry_v1=ChosenTypeCreatureSpellOrAbilityMana:domain324:original_entry_incarnation|tap:C_unrestricted_or_WUBRG_chosen_type_creature_spell_or_creature_card_activation|floating_restriction_retains_original_choice|");
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect && c.name == "Banner of Kinship" {
            canon.push_str("creature_type_entry_v1=FellowshipAndChosenTypeAnthem:domain324:preentry_scene:checked_replacements:current_counter_controller_anthem|");
        }
        if c.engine_capability != EngineCapabilityJson::NoEffect
            && damage_replacement_v1(&c.name) != "None"
        {
            canon.push_str("damage_replacement_v1=DoubleControlledSourceToOpponent|");
        }
        canon.push_str("as_enters_choose_color_other_than=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            as_enters_choose_color_other_than(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("additional_mana_abilities=");
        canon.push_str(&if c.engine_capability != EngineCapabilityJson::NoEffect {
            additional_mana_abilities_for(&c.name)
        } else {
            "&[]".to_string()
        });
        canon.push('|');
        canon.push_str("object_name=");
        canon.push_str(object_name_for(&c.name));
        canon.push('|');
        canon.push_str("enters_battlefield_tapped_unless=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            enters_battlefield_tapped_unless_for(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("attachment=");
        canon.push_str(attachment_for(&c.name));
        canon.push('|');
        canon.push_str("transform_face=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            transform_face_for(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("saga=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            saga_for(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("optional_additional_cost=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            optional_additional_cost_for(&c.name)
        } else {
            "None"
        });
        canon.push('|');
        canon.push_str("changeling=");
        canon.push_str(
            if c.engine_capability != EngineCapabilityJson::NoEffect && changeling_for(&c.name) {
                "true"
            } else {
                "false"
            },
        );
        canon.push('|');
        canon.push_str("bestow=");
        let bestow = if c.engine_capability != EngineCapabilityJson::NoEffect {
            bestow_for(&c.name)
        } else {
            "None".to_string()
        };
        canon.push_str(&bestow);
        canon.push('|');
        if standard_magezero_fixtures() {
            canon.push_str("standard_static=");
            canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
                standard_static_recipe_for(&c.name)
            } else {
                "none"
            });
            canon.push('|');
        }
        if c.name == "Consuming Aberration" && c.engine_capability != EngineCapabilityJson::NoEffect
        {
            canon.push_str("fdn_static=characteristic_defining_power_and_toughness:all_zones:all_opponents_graveyard_physical_cards:owner_when_no_controller:effective_copied_definition:layer7a_before_base_settings:printed_ability_suppression:checked_native_i32|" );
        }
        if c.name == "Crystal Barricade" && c.engine_capability != EngineCapabilityJson::NoEffect {
            canon.push_str("fdn_static=controller_hexproof;prevent_all_noncombat_damage_to_other_controlled_effective_creatures:current_battlefield_source_and_abilities;cannot_prevent_overrides|");
        }
        canon.push_str("trigger=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            trigger_recipe_for(&c.name)
        } else {
            "none"
        });
        canon.push('|');
        canon.push_str(alt_cost_for(&c.name));
        canon.push('|');
        canon.push_str(&kicker_cost_for(&c.name));
        canon.push('|');
        canon.push_str(additional_cost_for(&c.name));
        canon.push('|');
        canon.push_str(&flashback_for(&c.name));
        canon.push('|');
        canon.push_str(&activated_abilities_src(&c.name, true));
        canon.push('|');
        canon.push_str(&plot_cost_for(&c.name));
        canon.push('|');
        canon.push_str(&madness_cost_for(&c.name));
        canon.push('|');
        canon.push_str(&mode2_for(&c.name));
        canon.push('|');
        canon.push_str(&mode3_for(&c.name));
        #[cfg(feature = "popular-202612-fixtures")]
        {
            let modes = build_popular_w06_v1::additional_modes_for(&c.name);
            if modes != "&[]" {
                canon.push_str("|additional_modes=");
                canon.push_str(modes);
            }
        }
        canon.push('|');
        canon.push_str("minimum_blockers=");
        canon.push_str(&minimum_blockers_for(&c.name).to_string());
        canon.push('|');
        canon.push_str("omen=");
        canon.push_str(&omen_for(&c.name));
        canon.push('|');
        canon.push_str("omen_effect=");
        if let Some(effect) = omen_effect_recipe_for(&c.name) {
            canon.push_str(&ability_effect_token(effect));
        } else {
            canon.push_str("none");
        }
        canon.push('|');
        canon.push_str(&effect_recipe_for(c));
        canon.push('|');
        canon.push_str(&c.decks.join(","));
        canon.push('|');
        canon.push_str("special=");
        canon.push_str(&special_for(&c.name).canonical_token());
        canon.push('|');
        canon.push_str("activated=");
        canon.push_str(&activated_abilities_token(activated_recipe_key(c)));
        canon.push('|');
        canon.push_str("escape=");
        canon.push_str(&escape_for(&c.name));
        canon.push('|');
        canon.push_str("delve=");
        canon.push_str(&delve_for(&c.name).to_string());
        canon.push('|');
        canon.push_str("adventure=");
        canon.push_str(&adventure_for(&c.name));
        canon.push('|');
        canon.push_str("adventure_effect=");
        if let Some(effect) = adventure_effect_recipe_for(&c.name) {
            canon.push_str(&ability_effect_token(effect));
        } else {
            canon.push_str("none");
        }
        canon.push('|');
        canon.push_str("cant_be_blocked_by_monarchs_creatures=");
        canon.push_str(&cant_be_blocked_by_monarchs_creatures_for(&c.name).to_string());
        canon.push('|');
        canon.push_str("conditional_tap_yield=");
        canon.push_str(if c.engine_capability != EngineCapabilityJson::NoEffect {
            conditional_tap_yield_for(&c.name)
        } else {
            "None"
        });
        // Fields appended for the Standard lands enter the contract only for
        // a card that sets one, so every earlier catalog line is unchanged.
        let standard = land_fields(
            &c.name,
            c.engine_capability != EngineCapabilityJson::NoEffect,
        );
        if !standard.is_empty() {
            canon.push_str(&format!("|standard_lands={}", standard.canonical_token()));
        }
        canon.push('\n');
    }
    let hash = fnv1a64(canon.as_bytes());
    writeln!(out, "pub const KERNEL_CARDDB_HASH: u64 = 0x{hash:016x};").unwrap();

    out
}

/// Minimal ordered-unique-values collection so this file doesn't need a
/// `BTreeSet` import just for one dedup+sort of a handful of i32s.
struct BTreeSetLike(Vec<i32>);
impl FromIterator<i32> for BTreeSetLike {
    fn from_iter<T: IntoIterator<Item = i32>>(iter: T) -> Self {
        let mut v: Vec<i32> = iter.into_iter().collect();
        v.sort_unstable();
        v.dedup();
        BTreeSetLike(v)
    }
}
impl BTreeSetLike {
    fn values(&self) -> &[i32] {
        &self.0
    }
}

fn card_type_variant(t: &str) -> &'static str {
    match t {
        "Land" => "Land",
        "Creature" => "Creature",
        "Instant" => "Instant",
        "Sorcery" => "Sorcery",
        "Artifact" => "Artifact",
        "Enchantment" => "Enchantment",
        "Planeswalker" => "Planeswalker",
        "Kindred" => "Kindred",
        other => panic!("cards_v1.json: unknown card type {other:?}"),
    }
}

fn supertype_variant(t: &str) -> &'static str {
    match t {
        "Basic" => "Basic",
        "Snow" => "Snow",
        "Legendary" => "Legendary",
        other => panic!("cards_v1.json: unknown supertype {other:?}"),
    }
}

/// Maps a `cards_v1.json` subtype string to a `card_def::Subtype` variant --
/// a fully closed set (one variant per distinct string across the whole
/// 136-definition pool this increment's data covers), so this panics on an
/// unrecognized value same as `card_type_variant`/`supertype_variant`/
/// `color_variant` -- see `Subtype`'s own doc for why it's closed rather
/// than named-variants-plus-string-fallback (a `&'static str` payload can't
/// derive `Deserialize`, and `Subtype` is embedded in `effect::EffectOp`,
/// which needs to).
fn subtype_variant(t: &str) -> &'static str {
    match t {
        "Angel" => "Subtype::Angel",
        "Noble" => "Subtype::Noble",
        "Unicorn" => "Subtype::Unicorn",
        "Ajani" => "Subtype::Ajani",
        "Vivien" => "Subtype::Vivien",
        "Beast" => "Subtype::Beast",
        "Cleric" => "Subtype::Cleric",
        "Homunculus" => "Subtype::Homunculus",
        "Ape" => "Subtype::Ape",
        "Aura" => "Subtype::Aura",
        "BIRD" => "Subtype::BirdAllCaps",
        "Bird" => "Subtype::Bird",
        "Blood" => "Subtype::Blood",
        "Cat" => "Subtype::Cat",
        "Detective" => "Subtype::Detective",
        "Dragon" => "Subtype::Dragon",
        "Dwarf" => "Subtype::Dwarf",
        "Berserker" => "Subtype::Berserker",
        "Drone" => "Subtype::Drone",
        "Druid" => "Subtype::Druid",
        "Eldrazi" => "Subtype::Eldrazi",
        "Elf" => "Subtype::Elf",
        "Equipment" => "Subtype::Equipment",
        "FAERIE" => "Subtype::FaerieAllCaps",
        "Faerie" => "Subtype::Faerie",
        "Food" => "Subtype::Food",
        "Forest" => "Subtype::Forest",
        "Gate" => "Subtype::Gate",
        "Goblin" => "Subtype::Goblin",
        "HUMAN" => "Subtype::HumanAllCaps",
        "Hero" => "Subtype::Hero",
        "Human" => "Subtype::Human",
        "Hydra" => "Subtype::Hydra",
        "Island" => "Subtype::Island",
        "Knight" => "Subtype::Knight",
        "MONK" => "Subtype::Monk",
        "Merfolk" => "Subtype::Merfolk",
        "MOONFOLK" => "Subtype::Moonfolk",
        "Monkey" => "Subtype::Monkey",
        "Mountain" => "Subtype::Mountain",
        "Myr" => "Subtype::Myr",
        "NINJA" => "Subtype::NinjaAllCaps",
        "Ninja" => "Subtype::Ninja",
        "Ouphe" => "Subtype::Ouphe",
        "Octopus" => "Subtype::Octopus",
        "Otter" => "Subtype::Otter",
        "Elephant" => "Subtype::Elephant",
        "Hyena" => "Subtype::Hyena",
        "Raccoon" => "Subtype::Raccoon",
        "Citizen" => "Subtype::Citizen",
        "Turtle" => "Subtype::Turtle",
        "Gremlin" => "Subtype::Gremlin",
        "Dinosaur" => "Subtype::Dinosaur",
        "Elder" => "Subtype::Elder",
        "Ooze" => "Subtype::Ooze",
        "Warlock" => "Subtype::Warlock",
        "Insect" => "Subtype::Insect",
        "Archer" => "Subtype::Archer",
        "Lizard" => "Subtype::Lizard",
        "Assembly-Worker" => "Subtype::AssemblyWorker",
        "Mite" => "Subtype::Mite",
        "Sphere" => "Subtype::Sphere",
        "Town" => "Subtype::Town",
        "Role" => "Subtype::Role",
        "Kaito" => "Subtype::Kaito",
        "Golem" => "Subtype::Golem",
        "Boar" => "Subtype::Boar",
        "Cyclops" => "Subtype::Cyclops",
        "Shark" => "Subtype::Shark",
        "Elk" => "Subtype::Elk",
        "Demon" => "Subtype::Demon",
        "Bear" => "Subtype::Bear",
        "Phoenix" => "Subtype::Phoenix",
        "Scout" => "Subtype::Scout",
        "Bat" => "Subtype::Bat",
        "Mercenary" => "Subtype::Mercenary",
        "Assassin" => "Subtype::Assassin",
        "Wolf" => "Subtype::Wolf",
        "Kraken" => "Subtype::Kraken",
        "Djinn" => "Subtype::Djinn",
        "Drake" => "Subtype::Drake",
        "Sphinx" => "Subtype::Sphinx",
        "Mouse" => "Subtype::Mouse",
        "Werewolf" => "Subtype::Werewolf",
        "Rabbit" => "Subtype::Rabbit",
        "Siren" => "Subtype::Siren",
        "Praetor" => "Subtype::Praetor",
        "Avatar" => "Subtype::Avatar",
        "Glimmer" => "Subtype::Glimmer",
        "Sheep" => "Subtype::Sheep",
        "Monk" => "Subtype::Monk",
        "Incubator" => "Subtype::Incubator",
        "Pirate" => "Subtype::Pirate",
        "Plains" => "Subtype::Plains",
        "ROGUE" => "Subtype::RogueAllCaps",
        "Ranger" => "Subtype::Ranger",
        "Rat" => "Subtype::Rat",
        "Rogue" => "Subtype::Rogue",
        "SERPENT" | "Serpent" => "Subtype::Serpent",
        "Saga" => "Subtype::Saga",
        "Samurai" => "Subtype::Samurai",
        "Shaman" => "Subtype::Shaman",
        "Shapeshifter" => "Subtype::Shapeshifter",
        "Soldier" => "Subtype::Soldier",
        "Spider" => "Subtype::Spider",
        "Spirit" => "Subtype::Spirit",
        "Swamp" => "Subtype::Swamp",
        "Toy" => "Subtype::Toy",
        "Treefolk" => "Subtype::Treefolk",
        "Vampire" => "Subtype::Vampire",
        "WIZARD" => "Subtype::WizardAllCaps",
        "Warrior" => "Subtype::Warrior",
        "Wizard" => "Subtype::Wizard",
        "Zombie" => "Subtype::Zombie",
        "Illusion" => "Subtype::Illusion",
        "Dryad" => "Subtype::Dryad",
        "Plant" => "Subtype::Plant",
        "Wall" => "Subtype::Wall",
        "Troll" => "Subtype::Troll",
        "Elemental" => "Subtype::Elemental",
        "Map" => "Subtype::Map",
        "Treasure" => "Subtype::Treasure",
        "Giant" => "Subtype::Giant",
        "Spawn" => "Subtype::Spawn",
        "Phyrexian" => "Subtype::Phyrexian",
        "Construct" => "Subtype::Construct",
        "Dog" => "Subtype::Dog",
        "Ox" => "Subtype::Ox",
        "Llama" => "Subtype::Llama",
        "Wurm" => "Subtype::Wurm",
        "Artificer" => "Subtype::Artificer",
        "Orc" => "Subtype::Orc",
        "Juggernaut" => "Subtype::Juggernaut",
        "Minotaur" => "Subtype::Minotaur",
        "Devil" => "Subtype::Devil",
        "Horror" => "Subtype::Horror",
        "Nightmare" => "Subtype::Nightmare",
        "Clue" => "Subtype::Clue",
        "Skeleton" => "Subtype::Skeleton",
        "Squirrel" => "Subtype::Squirrel",
        "Lesson" => "Subtype::Lesson",
        "Fish" => "Subtype::Fish",
        "Urza's" => "Subtype::Urzas",
        "Tower" => "Subtype::Tower",
        "Power-Plant" => "Subtype::PowerPlant",
        "Mine" => "Subtype::Mine",
        "Desert" => "Subtype::Desert",
        "Teferi" => "Subtype::Teferi",
        "God" => "Subtype::God",
        "Room" => "Subtype::Room",
        "Case" => "Subtype::Case",
        "Class" => "Subtype::Class",
        "Liliana" => "Subtype::Liliana",
        "Gnome" => "Subtype::Gnome",
        "Chandra" => "Subtype::Chandra",
        "Vehicle" => "Subtype::Vehicle",
        "Pilot" => "Subtype::Pilot",
        "Utrom" => "Subtype::Utrom",
        "Scientist" => "Subtype::Scientist",
        "Robot" => "Subtype::Robot",
        "Wraith" => "Subtype::Wraith",
        "Army" => "Subtype::Army",
        "Lhurgoyf" => "Subtype::Lhurgoyf",
        "Halfling" => "Subtype::Halfling",
        "Tamiyo" => "Subtype::Tamiyo",
        "Mutant" => "Subtype::Mutant",
        "Jace" => "Subtype::Jace",
        "Archon" => "Subtype::Archon",
        "Karn" => "Subtype::Karn",
        "Tezzeret" => "Subtype::Tezzeret",
        "Frog" => "Subtype::Frog",
        "Sorcerer" => "Subtype::Sorcerer",
        "Bard" => "Subtype::Bard",
        "Sand" => "Subtype::Sand",
        "Scion" => "Subtype::Scion",
        "Crab" => "Subtype::Crab",
        "Kor" => "Subtype::Kor",
        "Arcane" => "Subtype::Arcane",
        "Eye" => "Subtype::Eye",
        "Dreadnought" => "Subtype::Dreadnought",
        "Ogre" => "Subtype::Ogre",
        "Dauthi" => "Subtype::Dauthi",
        "Ally" => "Subtype::Ally",
        "Fungus" => "Subtype::Fungus",
        "Barbarian" => "Subtype::Barbarian",
        "Villain" => "Subtype::Villain",
        "Nomad" => "Subtype::Nomad",
        "Scarecrow" => "Subtype::Scarecrow",
        "Peasant" => "Subtype::Peasant",
        "Atog" => "Subtype::Atog",
        "Jackal" => "Subtype::Jackal",
        "Specter" => "Subtype::Specter",
        "Shade" => "Subtype::Shade",
        "Mystic" => "Subtype::Mystic",
        "Soltari" => "Subtype::Soltari",
        "Masticore" => "Subtype::Masticore",
        "Saproling" => "Subtype::Saproling",
        "Centaur" => "Subtype::Centaur",
        "Kithkin" => "Subtype::Kithkin",
        "Advisor" => "Subtype::Advisor",
        "Rhino" => "Subtype::Rhino",
        "Flagbearer" => "Subtype::Flagbearer",
        "Spike" => "Subtype::Spike",
        "Minion" => "Subtype::Minion",
        "Junk" => "Subtype::Junk",
        "Spacecraft" => "Subtype::Spacecraft",
        "Thrull" => "Subtype::Thrull",
        "Pest" => "Subtype::Pest",
        "Servo" => "Subtype::Servo",
        "Thopter" => "Subtype::Thopter",
        "Powerstone" => "Subtype::Powerstone",
        "Germ" => "Subtype::Germ",
        "Rebel" => "Subtype::Rebel",
        "Vedalken" => "Subtype::Vedalken",
        "Horse" => "Subtype::Horse",
        "Mount" => "Subtype::Mount",
        "Oko" => "Subtype::Oko",
        "Ugin" => "Subtype::Ugin",
        "Cave" => "Subtype::Cave",
        "Cloud" => "Subtype::Cloud",
        "Lair" => "Subtype::Lair",
        "Locus" => "Subtype::Locus",
        "Planet" => "Subtype::Planet",
        "Imp" => "Subtype::Imp",
        "Cartouche" => "Subtype::Cartouche",
        "Dack" => "Subtype::Dack",
        "Incarnation" => "Subtype::Incarnation",
        "Trap" => "Subtype::Trap",
        "Minsc" => "Subtype::Minsc",
        "Snake" => "Subtype::Snake",
        "Wrenn" => "Subtype::Wrenn",
        "Hamster" => "Subtype::Hamster",
        "Doctor" => "Subtype::Doctor",
        "Narset" => "Subtype::Narset",
        "Garruk" => "Subtype::Garruk",
        "Klingon" => "Subtype::Klingon",
        "Spy" => "Subtype::Spy",
        "Fox" => "Subtype::Fox",
        "Gamma" => "Subtype::Gamma",
        "Saheeli" => "Subtype::Saheeli",
        "Badger" => "Subtype::Badger",
        "Mole" => "Subtype::Mole",
        "Elspeth" => "Subtype::Elspeth",
        "Grist" => "Subtype::Grist",
        "Nissa" => "Subtype::Nissa",
        "Pegasus" => "Subtype::Pegasus",
        #[cfg(feature = "popular-202612-fixtures")]
        "Beaver" => "Subtype::Beaver",
        #[cfg(feature = "popular-202612-fixtures")]
        "Nixilis" => "Subtype::Nixilis",
        #[cfg(feature = "popular-202612-fixtures")]
        "Kree" => "Subtype::Kree",
        #[cfg(feature = "popular-202612-fixtures")]
        "Dellian" => "Subtype::Dellian",
        #[cfg(feature = "popular-202612-fixtures")]
        "Ashiok" => "Subtype::Ashiok",
        #[cfg(feature = "popular-202612-fixtures")]
        "Officer" => "Subtype::Officer",
        other => panic!("cards_v1.json: unknown subtype {other:?}"),
    }
}

fn color_variant(c: &str) -> &'static str {
    match c {
        "W" => "W",
        "U" => "U",
        "B" => "B",
        "R" => "R",
        "G" => "G",
        "C" => "C",
        other => panic!("cards_v1.json: unknown mana color {other:?}"),
    }
}

/// Parses a mana cost string like `"{1}{R}{R}"` into (pip expressions,
/// generic amount, X count). Pip expressions are emitted as literal Rust
/// source (e.g. `"Pip::Colored(ManaColor::R)"`) ready to splice into a
/// `&[...]` slice literal.
fn parse_cost(mana_cost: &str) -> (Vec<String>, u8, u8) {
    let mut pips = Vec::new();
    let mut generic: u32 = 0;
    let mut x_count: u8 = 0;

    let mut chars = mana_cost.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '{' {
            continue;
        }
        let mut tok = String::new();
        for c2 in chars.by_ref() {
            if c2 == '}' {
                break;
            }
            tok.push(c2);
        }

        if let Ok(n) = tok.parse::<u32>() {
            generic += n;
            continue;
        }
        if tok.eq_ignore_ascii_case("X") {
            x_count += 1;
            continue;
        }
        if let Some((a, b)) = tok.split_once('/') {
            if b.eq_ignore_ascii_case("P") {
                let color = color_variant(a);
                pips.push(format!("Pip::Phyrexian(ManaColor::{color})"));
            } else if a.chars().all(|ch| ch.is_ascii_digit()) {
                // Twobrid ({2/R}): not in the current pool. Approximate as
                // a colored pip; a future increment that needs twobrid
                // costs should give this its own Pip variant instead.
                let color = color_variant(b);
                pips.push(format!("Pip::Colored(ManaColor::{color})"));
            } else {
                let ca = color_variant(a);
                let cb = color_variant(b);
                pips.push(format!("Pip::Hybrid(ManaColor::{ca}, ManaColor::{cb})"));
            }
            continue;
        }
        let color = color_variant(tok.as_str());
        pips.push(format!("Pip::Colored(ManaColor::{color})"));
    }

    if generic > u8::MAX as u32 {
        panic!("cards_v1.json: generic cost {generic} overflows u8 in {mana_cost:?}");
    }
    (pips, generic as u8, x_count)
}

fn fnv1a64(data: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}
