//! Stage 4a: qualify persistent sequence search for Spy (collab
//! LANES/spy-discovery-plan-20261009, DESIGN.md and RUNNER.md).
//!
//! Diagnostic only: no training, store records or gates. Modes:
//! - `s4a-corpus`: plain development games (focal model against the
//!   `OPPONENTS` models under the nine-deck setup). One row per game; for
//!   Spy-focal games, the earliest cast-Spy and Spy-self-target-available
//!   decisions before any Spy self-target, with replay keys. Rows carry no
//!   outcome. `tools/stage4a/freeze_roots.py` freezes the roots.
//! - `s4a-wm-dump`: the same plain games, one row per game with the exact
//!   game facts at every decision and the outcome (`stage4a/wm_dump.rs`;
//!   collab LANES/world-model-probe-20261020).
//! - `s4a-tensor-dump` and `s4a-tensor-replay`: plain games, or recorded
//!   evaluator games, with every scored V4 input tensor (`stage4a/tensor_dump.rs`;
//!   collab LANES/bignet-pilot-20261031).
//! - `s4a-run`: for each frozen root in `ROOTS`, selection by E, A and D
//!   under the transition ceiling, then 16 paired evaluation worlds per arm.
//!   One row per root; a root already present in `out` is skipped (resume).
//! - `s4a-diag`: E only for each frozen root, unchanged selection from
//!   simulation zero and the same evaluation worlds, for the Spy execution
//!   diagnosis (collab LANES/spy-execution-diagnosis-plan-20261010). With
//!   `S4A_TRACE=<dir>`, writes a passive decision trace per root there
//!   (`diag.rs`); the row's E fields are identical with or without it.
//!
//! Settings: `S4A_MODEL` (seed namespace model label, e.g. r1), `ROOTS`,
//! `OPPONENTS` (`label=source,...`, in game-setup order), and optionally
//! `S4A_LIMITS=select_cap,eval_worlds,eval_cap` for cost-only engineering
//! checks (rows record the limits and whether they are formal).
//! In `s4a-budget`, `S4A_INTERCHANGE=1` merges interchangeable choices
//! (`stage4a/interchange.rs`); unset or `0` leaves the search unchanged, and
//! rows carry `"interchange"` only when it is on.
//! `S4A_EXECUTOR=root-only-v1` in searched `s4a-budget` executes only new-root
//! tree choices; supported would-be reuse uses one ordinary live-policy draw.
//! It requires repaired keys, mean backup, no interchange or witness recording.
//! Alternate rows carry arm `search-root-only-v1`; defaults remain unchanged.
//! `BUDGET_ARM=plain-v1` selects an explicit ordinary-opening plain control
//! in `s4a-budget`, with `BUDGET_TOTAL=0`, mean backup and no interchange.
//! It uses the case's guide policy seeds and never constructs a search.
//! Unset or `search-v1` preserves the existing search and row format.
//! `s4a-root-rebuild` replays recorded `s4a-budget` search games without
//! search (`BUDGET_ROWS`, as `s4a-budget-replay`), checks each record (and,
//! with `S4A_ROOT_SCHEDULE`, every case field it carries against that frozen
//! schedule) and rebuilds every new-root decision's map from storage edges
//! to live actions along the executor's own keying
//! (`stage4a/root_rebuild.rs`).
//! In `s4a-budget` and `s4a-diag`, `S4A_BACKUP=bestline-m<m>` (m = 3 or 8)
//! uses the opt-in best-line backup (`stage4a/tree.rs` `BestLine`); unset or
//! `mean` is the formal backup, and rows carry `"backup"` only when it is on.
//! `S4A_REUSE_WITNESS=1` in searched `s4a-budget` records passive witnesses
//! at every executed reused decision; unset or `0` leaves rows unchanged.
//! `s4a-reuse-prefix` captures the first witnessed later-physical-decision
//! reuse under a separate acquisition ceiling. `s4a-reused-action` consumes
//! that prefix and compares its action with one isolated ordinary-policy
//! draw or an explicit same-action control (utility_root/reused.rs).
//! `s4a-root-actions` authenticates one recorded new-root decision at any
//! step of a search game and forces each requested action under fresh named
//! continuation streams (utility_root/root_actions.rs).

mod allocation_experiment;
mod arms;
mod bank;
mod bank_trace;
mod branch;
mod canon2;
mod diag;
pub(crate) mod e_supported;
pub(crate) mod e_teacher_diagnostic;
mod ex1_search;
mod head_compare;
mod identity;
mod interchange;
mod labels;
mod pathlog;
mod play;
mod policy_ensemble;
pub(crate) mod process_cpu;
mod profile_roots;
mod reach;
mod refresh;
mod replay_labels;
mod reuse_witness;
mod root_allocation;
mod root_rebuild;
mod sbroot;
mod seeds;
mod serve;
#[cfg(test)]
pub(crate) use serve::worker_answer_v4 as qualify_worker_request_v4;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
mod blunder_census;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
mod blunder_price;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
mod search_probe;
mod serve_ac2;
mod sharing;
mod tensor_dump;
mod tree;
mod utility_root;
pub(crate) mod value_leaf;
#[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
mod w4_combat;
mod win_check;
mod wm_dump;
pub(crate) use ex1_search::{
    ex1_node_covers_v1, ex1_search_identity_v1, ex1_self_target_v1, Ex1LookupV1, Ex1NodeV1,
    Ex1SearcherV1,
};
pub(crate) use head_compare::{HeadCompareKeyV1, HEAD_COMPARE_SCHEMA_V1};
#[cfg(feature = "gameplay-decision-trace-v1")]
pub(crate) use utility_root::{authenticated_roots_v1, validate_searched_game_v1, SearchedRootV1};
#[cfg(feature = "viewer-recording-v1")]
pub(super) mod viewer_replay;
#[cfg(feature = "viewer-recording-v1")]
pub(super) mod viewer_uct;
pub(crate) mod world;

use super::search::{game_setup, new_session, new_session_with_limits, GameSetup};
use super::{load_policy_v1, CensusConfigV1};
use crate::paired_bo1_harness_v1::paired_policy_seeds_v1;
use crate::runtime_decks::RUNTIME_DECKS;
use crate::sideboard_play_policy_v1::FrozenPlayPolicyV1;
use arms::{Limits, Roles, RootCtx, SamplerStats, ARMS};
use labels::{root_strata, spy_defs};
use play::{act, acting, apply, decision, Counters, Meter};
use seeds::{Purpose, RootSeeds};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// `s4a-win-check` needs no policy, so `run_v1` calls it before loading one.
pub(super) fn run_win_check(cfg: &super::CensusConfigV1) -> Result<(), String> {
    win_check::run(cfg)
}

/// `s4a-w4` loads its own policies from the panel sources, so `run_v1`
/// calls it before loading one. It needs the evaluator's loader, which the
/// `experimental-burn-net8-packed-cuda-v1` feature builds.
pub(super) fn run_w4(cfg: &super::CensusConfigV1) -> Result<(), String> {
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    return w4_combat::run(cfg);
    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
    {
        let _ = cfg;
        Err("s4a-w4 requires the experimental-burn-net8-packed-cuda-v1 feature".into())
    }
}

/// `s4a-blunder-census` loads the candidate from its model source, so
/// `run_v1` calls it before loading a policy (needs the evaluator's loader).
pub(super) fn run_blunder_census(cfg: &super::CensusConfigV1) -> Result<(), String> {
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    return blunder_census::run(cfg);
    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
    {
        let _ = cfg;
        Err("s4a-blunder-census requires the experimental-burn-net8-packed-cuda-v1 feature".into())
    }
}

/// `s4a-blunder-price` loads its own policies, so `run_v1` calls it before
/// loading a policy (needs the evaluator's loader).
pub(super) fn run_blunder_price(cfg: &super::CensusConfigV1) -> Result<(), String> {
    #[cfg(feature = "experimental-burn-net8-packed-cuda-v1")]
    return blunder_price::run(cfg);
    #[cfg(not(feature = "experimental-burn-net8-packed-cuda-v1"))]
    {
        let _ = cfg;
        Err("s4a-blunder-price requires the experimental-burn-net8-packed-cuda-v1 feature".into())
    }
}

pub(super) fn is_mode(mode: &str) -> bool {
    matches!(
        mode,
        "s4a-corpus"
            | "s4a-wm-dump"
            | "s4a-tensor-dump"
            | "s4a-tensor-replay"
            | "s4a-run"
            | "s4a-diag"
            | "s4a-bank"
            | "s4a-bank-parity"
            | "s4a-label-replay"
            | "s4a-win-check"
            | "s4a-w4"
            | "s4a-blunder-census"
            | "s4a-blunder-price"
            | "s4a-bank-trace"
            | "s4a-refresh"
            | "s4a-branch"
            | "s4a-canon-offline"
            | "s4a-budget"
            | "s4a-budget-replay"
            | "s4a-root-rebuild"
            | "s4a-search-profile"
            | "s4a-utility-root"
            | "s4a-utility-root-inspect"
            | "s4a-root-actions"
            | "s4a-reuse-prefix"
            | "s4a-reused-action"
            | "s4a-policy-ensemble"
            | "s4a-reach"
            | "s4a-sbroot"
            | "s4a-serve"
            | "s4a-serve-worker"
            | "s4a-serve-reveal-v4"
            | "s4a-serve-reveal-v4-worker"
            | "s4a-serve-ac2"
    )
}

/// Per-thread digest memo budget (MiB) that the fixed-work play modes use
/// when `MTG_KERNEL_TENSORIZE_DIGEST_MEMO_MIB` is unset.
const DIGEST_MEMO_DEFAULT_MIB: usize = 64;

/// The fixed-work play modes that get the exact cost defaults: the searched
/// budget player (the seat-clock games) and the two paths that check its
/// records. Their searches stop on transitions, never on CPU time. Every
/// other mode, the profile modes included, runs exactly as before.
const EXACT_COST_DEFAULT_MODES: [&str; 3] = ["s4a-budget", "s4a-budget-replay", "s4a-root-rebuild"];

/// Whether `mode` gets the exact cost defaults.
pub(super) fn exact_cost_defaults_apply_v1(mode: &str) -> bool {
    EXACT_COST_DEFAULT_MODES.contains(&mode)
}

/// Exact cost defaults for the fixed-work play modes, set before the policy
/// loads: the tensorizer's whole-message digest memo and the quiet key memo
/// are on unless their variables say otherwise, and the vector tanh proof
/// is settled now (its record read, or the proof run), so it never lands
/// inside a timed search. None changes a result bit or a record field.
pub(super) fn exact_cost_defaults_v1(mode: &str) {
    if !exact_cost_defaults_apply_v1(mode) {
        return;
    }
    crate::native_flat_tensorizer_v2::set_default_digest_memo_mib_v1(DIGEST_MEMO_DEFAULT_MIB);
    arms::set_key_memo_default_on();
    crate::vector_tanh_v1::prepare_v1();
}

const SPY_DECK: &str = "Spy";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn sha(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

/// Replay key of a decision for callers outside Stage 4a (the reset
/// collector verifies its cut with it): canonical actor-view observation and
/// menu hashes.
pub(crate) fn decision_replay_key(
    s: &crate::rl_session::FastActorSessionV1,
    d: crate::rl_session::FastActorDecisionV1,
) -> Result<(String, String), String> {
    replay_key(s, d)
}

/// Spy line flags of every legal action of the current menu, as (casts
/// Spy, Spy targets `focal`, Dread Return targets Lotleth Giant): the same
/// classifier and missing-semantics rule as the archive games' decision
/// records, for archive distillation's binding checks and probes.
pub(crate) fn spy_menu_flags_v1(
    s: &crate::rl_session::FastActorSessionV1,
    focal: u8,
) -> Vec<(bool, bool, bool)> {
    let defs = spy_defs();
    s.diagnostic_current_action_semantics()
        .unwrap_or_default()
        .iter()
        .map(|x| labels::classify(x, s.game_state(), crate::ids::PlayerId(focal), &defs))
        .collect()
}

/// Replay key of a focal decision: canonical observation and menu hashes.
fn replay_key(
    s: &crate::rl_session::FastActorSessionV1,
    d: crate::rl_session::FastActorDecisionV1,
) -> Result<(String, String), String> {
    let c = tree::canon(s, d).map_err(|e| format!("{e:?}"))?;
    let mut menu = Vec::new();
    for m in &c.menu {
        menu.extend_from_slice(&(m.len() as u64).to_le_bytes());
        menu.extend_from_slice(m);
    }
    Ok((sha(&c.obs), sha(&menu)))
}

struct Shared {
    labels: Vec<String>,
    opponents: Vec<FrozenPlayPolicyV1>,
    roots: Vec<Value>,
    model: String,
    limits: Limits,
    prior: world::DeckPrior,
    /// Explicit search-only activation, recorded in rows.
    fast_forward: bool,
    runtime_rules: Option<crate::engine::RuntimeRulesV1>,
    /// `S4A_GAME_LIMITS` (s4a-tensor-dump only): the game's physical-decision
    /// and policy-step limits in place of the census defaults, so a recording
    /// can run a training runtime's limits. None keeps the defaults.
    game_limits: Option<(u64, u64)>,
    /// E's selection rule (`S4A_SELECT`): None is the formal untried-first
    /// rule; `fpu-1.5` the finite-urgency candidate.
    select_urgency: Option<f64>,
    /// E's backup (`S4A_BACKUP`): None is the formal mean backup.
    bestline: Option<u64>,
}

fn load_shared(cfg: &CensusConfigV1) -> Result<Shared, String> {
    let fast_forward = match std::env::var("S4A_FAST_FORWARD").as_deref() {
        Ok("1") => true,
        Ok("0") | Err(_) => false,
        Ok(v) => return Err(format!("S4A_FAST_FORWARD must be 0 or 1, not {v}")),
    };
    validate_fast_forward_mode(&cfg.mode, fast_forward)?;
    let runtime_setting = match std::env::var("S4A_RUNTIME") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(error) => return Err(format!("invalid S4A_RUNTIME: {error}")),
    };
    let runtime_rules = parse_runtime_rules(&cfg.mode, runtime_setting.as_deref())?;
    let game_limits = parse_game_limits(&cfg.mode, std::env::var("S4A_GAME_LIMITS"))?;
    let select_urgency = parse_select_rule(&cfg.mode, std::env::var("S4A_SELECT"))?;
    let bestline = parse_backup(&cfg.mode, std::env::var("S4A_BACKUP"))?;
    let entries: Vec<(String, String)> = std::env::var("OPPONENTS")
        .map_err(|_| "OPPONENTS is required")?
        .split(',')
        .filter(|x| !x.trim().is_empty())
        .map(|x| {
            x.split_once('=')
                .map(|(l, p)| (l.trim().to_owned(), p.trim().to_owned()))
                .ok_or_else(|| format!("OPPONENTS entry {x} needs label=path"))
        })
        .collect::<Result<_, _>>()?;
    let mut labels = Vec::new();
    let mut opponents = Vec::new();
    for (l, p) in entries {
        opponents.push(load_policy_v1(&p)?);
        labels.push(l);
    }
    let model = std::env::var("S4A_MODEL").map_err(|_| "S4A_MODEL is required")?;
    let limits = match std::env::var("S4A_LIMITS") {
        Ok(v) => {
            let x: Vec<u64> = v
                .split(',')
                .map(|t| t.trim().parse().map_err(|_| format!("bad S4A_LIMITS {v}")))
                .collect::<Result<_, _>>()?;
            if x.len() != 3 {
                return Err("S4A_LIMITS needs select_cap,eval_worlds,eval_cap".into());
            }
            Limits {
                select_cap: x[0],
                eval_worlds: x[1],
                eval_cap: x[2],
            }
        }
        Err(_) => Limits::FORMAL,
    };
    let roots = if !plain_games(&cfg.mode) {
        let path = std::env::var("ROOTS").map_err(|_| "ROOTS names no roots file")?;
        std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
            .collect::<Result<Vec<Value>, _>>()?
    } else {
        Vec::new()
    };
    Ok(Shared {
        labels,
        opponents,
        roots,
        model,
        limits,
        prior: world::DeckPrior::new(&cfg.decks),
        fast_forward,
        runtime_rules,
        game_limits,
        select_urgency,
        bestline,
    })
}

fn parse_select_rule(
    mode: &str,
    setting: Result<String, std::env::VarError>,
) -> Result<Option<f64>, String> {
    let value = match setting {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(format!("invalid S4A_SELECT: {error}")),
    };
    match value.as_str() {
        "" | "untried-first" => Ok(None),
        "fpu-1.5" if mode == "s4a-diag" || mode == "s4a-bank-parity" => Ok(Some(1.5)),
        other => Err(format!("unsupported S4A_SELECT {other} for {mode}")),
    }
}

/// `S4A_BACKUP`: `bestline-m3` or `bestline-m8` in the modes that support it;
/// `mean` or unset is the formal mean backup.
fn parse_backup(
    mode: &str,
    setting: Result<String, std::env::VarError>,
) -> Result<Option<u64>, String> {
    let value = match setting {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(format!("invalid S4A_BACKUP: {error}")),
    };
    let supported = mode == "s4a-budget" || mode == "s4a-diag";
    match value.as_str() {
        "mean" => Ok(None),
        "bestline-m3" if supported => Ok(Some(3)),
        "bestline-m8" if supported => Ok(Some(8)),
        other => Err(format!("unsupported S4A_BACKUP {other:?} for {mode}")),
    }
}

/// `S4A_INTERCHANGE`: `1` merges interchangeable choices; `0` or unset is
/// the unchanged search.
fn parse_interchange(setting: Result<String, std::env::VarError>) -> Result<bool, String> {
    match setting.as_deref() {
        Ok("1") => Ok(true),
        Ok("0") | Err(std::env::VarError::NotPresent) => Ok(false),
        Ok(v) => Err(format!("S4A_INTERCHANGE must be 0 or 1, not {v}")),
        Err(e) => Err(format!("invalid S4A_INTERCHANGE: {e}")),
    }
}

fn parse_runtime_rules(
    mode: &str,
    setting: Option<&str>,
) -> Result<Option<crate::engine::RuntimeRulesV1>, String> {
    match setting {
        None | Some("") | Some("historical") => Ok(None),
        Some("resolution-boundary-v1")
            if mode == "s4a-diag" || mode == "s4a-bank-parity" || mode == "s4a-tensor-dump" =>
        {
            Ok(Some(crate::engine::RuntimeRulesV1::RESOLUTION_BOUNDARY_V1))
        }
        Some("resolution-boundary-v1") => Err(
            "S4A_RUNTIME=resolution-boundary-v1 is supported only for s4a-diag, s4a-bank-parity and s4a-tensor-dump"
                .into(),
        ),
        Some(other) => Err(format!("unknown S4A_RUNTIME {other}")),
    }
}

/// `S4A_GAME_LIMITS=<max physical decisions>,<max policy steps>`: the
/// game limits of an `s4a-tensor-dump` recording (W5 S0 records under the
/// training runtime's limits). Unset keeps the census defaults; other modes
/// refuse it.
fn parse_game_limits(
    mode: &str,
    setting: Result<String, std::env::VarError>,
) -> Result<Option<(u64, u64)>, String> {
    let value = match setting {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(error) => return Err(format!("invalid S4A_GAME_LIMITS: {error}")),
    };
    if mode != "s4a-tensor-dump" {
        return Err(format!(
            "S4A_GAME_LIMITS is supported only for s4a-tensor-dump, not {mode}"
        ));
    }
    let parts: Vec<&str> = value.split(',').map(str::trim).collect();
    let parsed: Vec<u64> = parts
        .iter()
        .map(|t| {
            t.parse::<u64>()
                .map_err(|_| format!("bad S4A_GAME_LIMITS {value}"))
        })
        .collect::<Result<_, _>>()?;
    match parsed.as_slice() {
        [physical, steps] if *physical > 0 && *steps > 0 => Ok(Some((*physical, *steps))),
        _ => Err(format!(
            "S4A_GAME_LIMITS needs two positive numbers <max physical decisions>,<max policy steps>, not {value}"
        )),
    }
}

/// Admit only completed rows of this runtime before truncation or append.
/// Missing/null identity is historical; an interrupted final row is disposable.
#[cfg(test)]
fn completed_runtime_roots(
    bytes: &[u8],
    row_kind: &str,
    runtime_rules: Option<crate::engine::RuntimeRulesV1>,
) -> Result<HashSet<String>, String> {
    completed_identity_roots(bytes, row_kind, runtime_rules, None)
}

/// `completed_runtime_roots` that also binds the selection rule identity.
fn completed_identity_roots(
    bytes: &[u8],
    row_kind: &str,
    runtime_rules: Option<crate::engine::RuntimeRulesV1>,
    select_rule: Option<&str>,
) -> Result<HashSet<String>, String> {
    let keep = bytes
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |i| i + 1);
    let rows = std::str::from_utf8(&bytes[..keep])
        .map_err(|error| format!("invalid retained Stage4a UTF8: {error}"))?;
    let mut done = HashSet::new();
    for line in rows.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let row = serde_json::from_str::<Value>(line)
            .map_err(|error| format!("invalid retained Stage4a JSON: {error}"))?;
        if row["kind"] != row_kind {
            continue;
        }
        let recorded = match row.get("runtime_rules") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if value == "resolution-boundary-v1" => {
                Some(crate::engine::RuntimeRulesV1::RESOLUTION_BOUNDARY_V1)
            }
            _ => return Err("invalid resumed runtime rules identity".into()),
        };
        if recorded != runtime_rules {
            return Err("resume refused: runtime rules identity differs; preserve output and use a fresh path".into());
        }
        let recorded_select = match row.get("select_rule") {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) if value == "fpu-1.5" => Some("fpu-1.5"),
            _ => return Err("invalid resumed selection rule identity".into()),
        };
        if recorded_select != select_rule {
            return Err(
                "resume refused: selection rule differs; preserve output and use a fresh path"
                    .into(),
            );
        }
        if let Some(id) = row["root_id"].as_str() {
            done.insert(id.to_owned());
        }
    }
    Ok(done)
}

fn validate_fast_forward_mode(mode: &str, fast_forward: bool) -> Result<(), String> {
    if fast_forward && mode != "s4a-run" {
        return Err(
            "S4A_FAST_FORWARD=1 is supported only for s4a-run; corpus and replay remain ordinary"
                .into(),
        );
    }
    Ok(())
}

/// Only newline-terminated rows survive partial-tail recovery. Bind resumed
/// results to the declared activation mode before truncating or opening output.
fn completed_roots(
    rows: &str,
    fast_forward: bool,
    row_kind: &str,
) -> Result<HashSet<String>, String> {
    let mut done = HashSet::new();
    for line in rows
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
    {
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["kind"] != row_kind {
            continue;
        }
        let recorded = match row["config"].get("fast_search_forward") {
            None => false, // Historical ordinary rows omit the field.
            Some(value) => value
                .as_bool()
                .ok_or("invalid resumed forward activation mode")?,
        };
        if recorded != fast_forward {
            return Err("resume refused: forward activation mode differs; preserve output and use a fresh path".into());
        }
        if let Some(id) = row["root_id"].as_str() {
            done.insert(id.to_owned());
        }
    }
    Ok(done)
}

fn completed_roots_from_bytes(
    bytes: &[u8],
    fast_forward: bool,
    row_kind: &str,
    runtime_rules: Option<crate::engine::RuntimeRulesV1>,
    select_rule: Option<&str>,
) -> Result<HashSet<String>, String> {
    // An interrupted UTF-8 character in the disposable last line must not
    // hide completed rows from activation-mode validation.
    let keep = bytes
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(0, |index| index + 1);
    let retained = std::str::from_utf8(&bytes[..keep]).map_err(|error| error.to_string())?;
    let done = completed_identity_roots(bytes, row_kind, runtime_rules, select_rule)?;
    completed_roots(retained, fast_forward, row_kind)?;
    Ok(done)
}

fn set_replay_forward(roles: &mut Roles, fast_forward: bool) {
    roles.focal.set_fast_search_forward_v1(fast_forward);
    for opponent in &mut roles.opps {
        opponent.set_fast_search_forward_v1(fast_forward);
    }
}

/// Modes that play numbered plain games (`first_game`, `games`) instead of
/// frozen roots.
fn plain_games(mode: &str) -> bool {
    mode == "s4a-corpus" || mode == "s4a-wm-dump" || mode == "s4a-tensor-dump"
}

fn write_line(sink: &Mutex<std::fs::File>, row: &Value) -> Result<(), String> {
    let mut f = sink.lock().map_err(|_| "sink poisoned")?;
    writeln!(f, "{row}").map_err(|e| e.to_string())?;
    f.flush().map_err(|e| e.to_string())
}

/// Plays a game with the plain policy (`act`), calling `visit` at every
/// decision with the action about to be applied; `visit` returning true
/// stops before applying it. Corpus and replay share this loop.
fn drive(
    setup: &GameSetup,
    focal: &mut FrozenPlayPolicyV1,
    opp: &mut FrozenPlayPolicyV1,
    mut visit: impl FnMut(
        &crate::rl_session::FastActorSessionV1,
        &crate::rl_session::FastActorDecisionV1,
        u32,
    ) -> Result<bool, String>,
) -> Result<(crate::rl_session::FastActorSessionV1, bool), String> {
    let mut s = new_session(setup)?;
    let seeds = paired_policy_seeds_v1(setup.seed);
    focal.reset_sampling_v1(seeds);
    opp.reset_sampling_v1(seeds);
    let focal_id = crate::ids::PlayerId(setup.focal as u8);
    let defs = spy_defs();
    let mut c = Counters::default();
    let mut meter = Meter::new(u64::MAX);
    loop {
        let Some(d) = decision(&s) else {
            return Ok((s, true));
        };
        let a = if acting(&d) == focal_id {
            act(focal, &s, &d, &mut c)
        } else {
            act(opp, &s, &d, &mut c)
        }
        .map_err(|e| {
            #[cfg(test)]
            {
                let state = s.game_state();
                let actions = s.diagnostic_current_action_semantics().unwrap_or_default();
                let projected_attacks = s
                    .flat_policy_observation_raw_v4(d)
                    .map(|observation| observation.projection.creatures_attacked_this_turn);
                eprintln!(
                    "stage4a fixture game={} decks={:?} seed={} turn={} phase={:?} step={} attacked={} projected_attacks={:?} actions={:?}",
                    setup.game,
                    setup.decks,
                    setup.seed,
                    state.turn,
                    state.step,
                    d.step,
                    state.creatures_attacked_this_turn_v1(),
                    projected_attacks,
                    &actions[..actions.len().min(4)],
                );
            }
            format!("{e:?}")
        })?;
        if visit(&s, &d, a)? {
            return Ok((s, false));
        }
        apply(&mut s, &d, a, &mut meter, focal_id, None, &defs).map_err(|e| format!("{e:?}"))?;
    }
}

fn root_record(
    s: &crate::rl_session::FastActorSessionV1,
    d: &crate::rl_session::FastActorDecisionV1,
    a: u32,
) -> Result<Value, String> {
    let (obs, menu) = replay_key(s, *d)?;
    let st = s.game_state();
    Ok(
        json!({"step":d.step,"turn":st.turn,"phase":format!("{:?}",st.step),
        "k":d.legal_action_count,"physical_decision_id":d.physical_decision_id,
        "substep":[d.substep_index,d.substep_count],"obs_hash":obs,"menu_hash":menu,"plain_action":a}),
    )
}

/// `s4a-corpus`: one game.
fn corpus_game(
    cfg: &CensusConfigV1,
    shared: &Shared,
    focal: &mut FrozenPlayPolicyV1,
    opps: &mut [FrozenPlayPolicyV1],
    game: u64,
    sink: &Mutex<std::fs::File>,
) -> Result<(), String> {
    let setup = game_setup(cfg, shared.labels.len(), game);
    let deck = RUNTIME_DECKS[setup.decks[setup.focal]].id;
    let spy = deck == SPY_DECK;
    let focal_id = crate::ids::PlayerId(setup.focal as u8);
    let defs = spy_defs();
    let mut self_targeted = false;
    let (mut cast_root, mut target_root) = (Value::Null, Value::Null);
    let mut decisions = 0u64;
    let (_, finished) = drive(&setup, focal, &mut opps[setup.model], |s, d, a| {
        decisions += 1;
        if spy && acting(d) == focal_id && d.legal_action_count >= 2 && !self_targeted {
            let sem = s
                .diagnostic_current_action_semantics()
                .ok_or("missing semantics")?;
            let (cast, target) = root_strata(&sem, s.game_state(), focal_id, &defs);
            if cast && cast_root.is_null() {
                cast_root = root_record(s, d, a)?;
            }
            if target && target_root.is_null() {
                target_root = root_record(s, d, a)?;
            }
            if labels::classify(&sem[a as usize], s.game_state(), focal_id, &defs).1 {
                self_targeted = true;
            }
        }
        Ok(false)
    })?;
    let row = json!({"kind":"s4a_game","game":game,"seed":setup.seed,"deck":deck,
        "opp_deck":RUNTIME_DECKS[setup.decks[1-setup.focal]].id,"opp_model":shared.labels[setup.model],
        "opp_model_index":setup.model,"focal_seat":setup.focal,"starting_player":setup.starting,
        "decisions":decisions,"finished":finished,"spy_focal":spy,
        "cast_root":cast_root,"target_root":target_root});
    write_line(sink, &row)
}

/// Replays a frozen root's game to its step and checks every replay key.
fn replay(
    cfg: &CensusConfigV1,
    shared: &Shared,
    roles: &mut Roles,
    root: &Value,
) -> Result<(GameSetup, crate::rl_session::FastActorSessionV1), String> {
    let game = root["game"].as_u64().ok_or("root has no game")?;
    let step = root["step"].as_u64().ok_or("root has no step")?;
    let setup = game_setup(cfg, shared.labels.len(), game);
    for (name, got, want) in [
        ("seed", json!(setup.seed), root["seed"].clone()),
        ("focal_seat", json!(setup.focal), root["focal_seat"].clone()),
        (
            "opp_model",
            json!(shared.labels[setup.model]),
            root["opp_model"].clone(),
        ),
        (
            "deck",
            json!(RUNTIME_DECKS[setup.decks[setup.focal]].id),
            root["deck"].clone(),
        ),
    ] {
        if got != want {
            return Err(format!("replay mismatch: {name} {got} != {want}"));
        }
    }
    let mut found = None;
    let (s, finished) = drive(
        &setup,
        &mut roles.focal,
        &mut roles.opps[setup.model],
        |s, d, a| {
            if d.step > step {
                return Err(format!("replay passed step {step}"));
            }
            if d.step == step {
                found = Some(root_record(s, d, a)?);
                return Ok(true);
            }
            Ok(false)
        },
    )?;
    if finished {
        return Err("replay reached the end before the root".into());
    }
    let got = found.ok_or("replay stopped without a root")?;
    for key in [
        "turn",
        "k",
        "physical_decision_id",
        "obs_hash",
        "menu_hash",
        "plain_action",
    ] {
        if got[key] != root[key] {
            return Err(format!(
                "replay mismatch: {key} {} != {}",
                got[key], root[key]
            ));
        }
    }
    Ok((setup, s))
}

fn primary_hash(row: &Value) -> String {
    let mut r = row.clone();
    if let Value::Object(m) = &mut r {
        m.remove("timing");
        m.remove("primary_sha256");
    }
    sha(r.to_string().as_bytes())
}

/// `s4a-run`: one frozen root, all arms.
fn run_root(
    cfg: &CensusConfigV1,
    shared: &Shared,
    roles: &mut Roles,
    root: &Value,
) -> Result<Value, String> {
    let started = Instant::now();
    let root_id = root["root_id"]
        .as_str()
        .ok_or("root has no root_id")?
        .to_owned();
    // Frozen roots were captured with ordinary play. Restore their trajectory
    // with that mode on every root, then use the declared mode for search.
    set_replay_forward(roles, false);
    let replayed = replay(cfg, shared, roles, root);
    set_replay_forward(roles, shared.fast_forward);
    let (setup, session) = replayed?;
    let replay_secs = started.elapsed().as_secs_f64();
    let d = decision(&session).ok_or("root is terminal")?;
    let seeds = RootSeeds {
        model: shared.model.clone(),
        root: root_id.clone(),
    };
    let probs = arms::softmax(&roles.scorer.score_fast_session_v1(&session)?.logits);
    let cast_root = match root["stratum"].as_str() {
        Some("cast") => true,
        Some("target") => false,
        other => return Err(format!("root stratum {other:?}")),
    };
    let ctx = RootCtx {
        visible_history: &[],
        root: &session,
        d,
        focal: crate::ids::PlayerId(setup.focal as u8),
        opp: setup.model,
        seeds: &seeds,
        prior: &shared.prior,
        defs: spy_defs(),
        cast_root,
        probs: probs.clone(),
        limits: shared.limits,
        urgency: None,
        key_mode: canon2::KeyMode::Legacy,
        interchange: false,
        bestline: None,
    };
    let (e_sel, e_tree) = roles.select_e(&ctx);
    let a_cands = arms::a_candidates(&probs);
    let a_sel = roles.select_rounds(&ctx, "A", &a_cands);
    let d_cands = arms::d_candidates(&probs, &seeds);
    let d_sel = roles.select_rounds(&ctx, "D", &d_cands);
    let eval_started = Instant::now();
    let mut eval_sampler = SamplerStats::default();
    let mut worlds = Vec::new();
    let mut rejected_worlds = Vec::new();
    let mut per_arm: Vec<Vec<Value>> = vec![Vec::new(); ARMS.len()];
    let mut summary = vec![(0u64, 0u64, 0u64, 0u64, 0u64); ARMS.len()];
    for e in 0..shared.limits.eval_worlds {
        let seed = seeds.get(Purpose::EvalWorld, "", e, b"world");
        let world = match world::sample(&session, seed, &shared.prior) {
            Ok(w) => w,
            Err(err) => {
                rejected_worlds
                    .push(json!({"world":e,"error":err.chars().take(300).collect::<String>()}));
                continue;
            }
        };
        worlds.push(json!({"world":e,"prior_deck":shared.prior.ids()[world.prior_deck]}));
        for (i, arm) in ARMS.iter().enumerate() {
            let out = match *arm {
                "E" => roles.evaluate(
                    &ctx,
                    arm,
                    &world.world,
                    e,
                    None,
                    Some(&e_tree),
                    &mut eval_sampler,
                ),
                "A" => roles.evaluate(
                    &ctx,
                    arm,
                    &world.world,
                    e,
                    a_sel.choice.as_ref(),
                    None,
                    &mut eval_sampler,
                ),
                _ => roles.evaluate(
                    &ctx,
                    arm,
                    &world.world,
                    e,
                    d_sel.choice.as_ref(),
                    None,
                    &mut eval_sampler,
                ),
            };
            let s = &mut summary[i];
            s.0 += u64::from(out.w);
            s.1 += u64::from(out.j);
            s.2 += u64::from(out.unknown);
            s.3 += u64::from(out.fault.is_some());
            s.4 += out.transitions;
            let mut v = out.json();
            v["world"] = json!(e);
            per_arm[i].push(v);
        }
    }
    let eval_wall = eval_started.elapsed().as_secs_f64();
    let sel = [&e_sel, &a_sel, &d_sel];
    let mut arms_json = serde_json::Map::new();
    for (i, arm) in ARMS.iter().enumerate() {
        let j_any = per_arm[i].iter().any(|v| v["j"] == json!(true));
        arms_json.insert(
            (*arm).into(),
            json!({"selection":sel[i].json(),"eval":per_arm[i],
                "summary":{"w":summary[i].0,"j":summary[i].1,"unknown":summary[i].2,"faults":summary[i].3,
                    "eval_transitions":summary[i].4,"j_any":j_any}}),
        );
    }
    let invalid = !rejected_worlds.is_empty()
        || summary.iter().any(|s| s.3 > 0)
        || sel.iter().any(|s| !s.faults.is_empty())
        || sel.iter().any(|s| s.incomplete);
    let mut row = json!({"kind":"s4a_root","root_id":root_id,"model":shared.model,
        "cell":root["cell"],"stratum":root["stratum"],"game":root["game"],"seed":root["seed"],
        "step":root["step"],"opp_model":root["opp_model"],"focal_seat":setup.focal,
        "starting_player":setup.starting,"opp_deck":RUNTIME_DECKS[setup.decks[1-setup.focal]].id,
        "probs":probs,"k":d.legal_action_count,
        "config":{"limits":shared.limits.json(),"sampler":world::SAMPLER_VERSION,
            "prior_decks":shared.prior.ids(),"opponents":shared.labels,"seed_namespace":seeds::NAMESPACE},
        "arms":arms_json,"eval_worlds":worlds,"rejected_eval_worlds":rejected_worlds,
        "eval_sampler":eval_sampler.json(),"invalid":invalid,
        "cost":{"selection_transitions":sel.iter().map(|s| s.transitions).sum::<u64>(),
            "selection_inference_calls":sel.iter().map(|s| s.inference).sum::<u64>(),
            "eval_transitions":summary.iter().map(|s| s.4).sum::<u64>()},
        "timing":{"replay":replay_secs,"selection_wall":{"E":e_sel.wall,"A":a_sel.wall,"D":d_sel.wall},
            "selection_sampler_seconds":{"E":e_sel.sampler.seconds,"A":a_sel.sampler.seconds,"D":d_sel.sampler.seconds},
            "eval_wall":eval_wall,"eval_sampler_seconds":eval_sampler.seconds,
            "root_wall":started.elapsed().as_secs_f64()}});
    if shared.fast_forward {
        row["config"]["fast_search_forward"] = json!(true);
    }
    row["primary_sha256"] = json!(primary_hash(&row));
    Ok(row)
}

/// `s4a-diag`: one frozen root, E only. Selection, worlds and execution are
/// those of `run_root`; the E fields of the row equal the archived E
/// projection. With `S4A_TRACE=<dir>` a passive trace is written to
/// `<dir>/<root_id>.trace.jsonl`; its hash goes under `diag`, outside the
/// E fields.
fn run_root_diag(
    cfg: &CensusConfigV1,
    shared: &Shared,
    roles: &mut Roles,
    root: &Value,
) -> Result<Value, String> {
    let started = Instant::now();
    let root_id = root["root_id"]
        .as_str()
        .ok_or("root has no root_id")?
        .to_owned();
    let (setup, mut session) = replay(cfg, shared, roles, root)?;
    // `S4A_RUNTIME=resolution-boundary-v1`: continue from the replayed root
    // under the opt-in rules profile (a new runtime identity).
    let runtime = shared.runtime_rules;
    if let Some(r) = runtime {
        session.set_runtime_rules_v1(r)?;
    }
    let replay_secs = started.elapsed().as_secs_f64();
    let d = decision(&session).ok_or("root is terminal")?;
    let seeds = RootSeeds {
        model: shared.model.clone(),
        root: root_id.clone(),
    };
    let probs = arms::softmax(&roles.scorer.score_fast_session_v1(&session)?.logits);
    let cast_root = match root["stratum"].as_str() {
        Some("cast") => true,
        Some("target") => false,
        other => return Err(format!("root stratum {other:?}")),
    };
    let ctx = RootCtx {
        visible_history: &[],
        root: &session,
        d,
        focal: crate::ids::PlayerId(setup.focal as u8),
        opp: setup.model,
        seeds: &seeds,
        prior: &shared.prior,
        defs: spy_defs(),
        cast_root,
        probs: probs.clone(),
        limits: shared.limits,
        urgency: shared.select_urgency,
        key_mode: canon2::KeyMode::Legacy,
        interchange: false,
        bestline: shared.bestline,
    };
    let trace_dir = std::env::var("S4A_TRACE").ok();
    let mut trace = trace_dir.as_ref().map(|_| diag::Trace::default());
    if let (Some(t), Ok(n)) = (trace.as_mut(), std::env::var("S4A_MILLOBS")) {
        t.millobs = Some(diag::MillObs::new(
            n.parse().map_err(|_| format!("bad S4A_MILLOBS {n}"))?,
        ));
    }
    if let Some(t) = trace.as_mut() {
        t.meta_line(json!({"r":"meta","schema":"s4a-diag-trace/v1","root_id":root_id,
            "model":shared.model,"stratum":root["stratum"],"cast_root":cast_root,"focal_seat":setup.focal,
            "opp_model":root["opp_model"],"limits":shared.limits.json(),"k":d.legal_action_count,
            "event_bits":"1 spy resolved, 2 self-target resolved, 4 DR->Giant resolved, 8 DR->Giant on stack",
            "action_bits":"1 cast Spy, 2 Spy targets focal, 4 DR targets Giant, 8 Spy targets other, 16 DR targets other"}));
    }
    let (e_sel, e_tree) = roles.select_e_traced(&ctx, trace.as_mut());
    let eval_started = Instant::now();
    let mut eval_sampler = SamplerStats::default();
    let mut worlds = Vec::new();
    let mut rejected_worlds = Vec::new();
    let mut per_world: Vec<Value> = Vec::new();
    let mut summary = (0u64, 0u64, 0u64, 0u64, 0u64);
    for e in 0..shared.limits.eval_worlds {
        let seed = seeds.get(Purpose::EvalWorld, "", e, b"world");
        let world = match world::sample(&session, seed, &shared.prior) {
            Ok(w) => w,
            Err(err) => {
                rejected_worlds
                    .push(json!({"world":e,"error":err.chars().take(300).collect::<String>()}));
                continue;
            }
        };
        worlds.push(json!({"world":e,"prior_deck":shared.prior.ids()[world.prior_deck]}));
        if let Some(t) = trace.as_mut() {
            t.world_begin(e);
        }
        let out = roles.evaluate_traced(
            &ctx,
            "E",
            &world.world,
            e,
            None,
            Some(&e_tree),
            &mut eval_sampler,
            trace.as_mut(),
        );
        summary.0 += u64::from(out.w);
        summary.1 += u64::from(out.j);
        summary.2 += u64::from(out.unknown);
        summary.3 += u64::from(out.fault.is_some());
        summary.4 += out.transitions;
        let mut v = out.json();
        v["world"] = json!(e);
        if let Some(t) = trace.as_mut() {
            t.world_end(v.clone());
        }
        per_world.push(v);
    }
    let eval_wall = eval_started.elapsed().as_secs_f64();
    let j_any = per_world.iter().any(|v| v["j"] == json!(true));
    let mut arms_json = serde_json::Map::new();
    arms_json.insert(
        "E".into(),
        json!({"selection":e_sel.json(),"eval":per_world,
            "summary":{"w":summary.0,"j":summary.1,"unknown":summary.2,"faults":summary.3,
                "eval_transitions":summary.4,"j_any":j_any}}),
    );
    let invalid = !rejected_worlds.is_empty()
        || summary.3 > 0
        || !e_sel.faults.is_empty()
        || e_sel.incomplete;
    let mut row = json!({"kind":"s4a_diag_root","root_id":root_id,"model":shared.model,
        "cell":root["cell"],"stratum":root["stratum"],"game":root["game"],"seed":root["seed"],
        "step":root["step"],"opp_model":root["opp_model"],"focal_seat":setup.focal,
        "starting_player":setup.starting,"opp_deck":RUNTIME_DECKS[setup.decks[1-setup.focal]].id,
        "probs":probs,"k":d.legal_action_count,
        "config":{"limits":shared.limits.json(),"sampler":world::SAMPLER_VERSION,
            "prior_decks":shared.prior.ids(),"opponents":shared.labels,"seed_namespace":seeds::NAMESPACE},
        "arms":arms_json,"eval_worlds":worlds,"rejected_eval_worlds":rejected_worlds,
        "eval_sampler":eval_sampler.json(),"invalid":invalid,"runtime_rules":runtime.map(|_| "resolution-boundary-v1"),"select_rule":shared.select_urgency.map(|_| "fpu-1.5"),
        "cost":{"selection_transitions":e_sel.transitions,"selection_inference_calls":e_sel.inference,
            "eval_transitions":summary.4},
        "timing":{"replay":replay_secs,"selection_wall":{"E":e_sel.wall},
            "selection_sampler_seconds":{"E":e_sel.sampler.seconds},
            "eval_wall":eval_wall,"root_wall":started.elapsed().as_secs_f64()}});
    let mut diag_info = json!({"trace":null});
    if let (Some(dir), Some(t)) = (trace_dir, trace) {
        let mut bytes = t.lines.join("\n").into_bytes();
        bytes.push(b'\n');
        let path = std::path::Path::new(&dir).join(format!("{root_id}.trace.jsonl"));
        std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        diag_info = json!({"trace":{"path":path.display().to_string(),"sha256":sha(&bytes),
            "lines":t.lines.len(),"bytes":bytes.len()}});
    }
    diag_info["root_wall_with_trace_io"] = json!(started.elapsed().as_secs_f64());
    row["diag"] = diag_info;
    // Present only when the best-line backup was on, so default rows are unchanged.
    if let Some(m) = shared.bestline {
        row["backup"] = json!(refresh::bestline_rule(m));
    }
    Ok(row)
}

fn fork_roles(policy: &FrozenPlayPolicyV1, shared: &Shared) -> Result<Roles, String> {
    let mut roles = plain_roles(policy, shared)?;
    if shared.fast_forward {
        for p in [&mut roles.focal, &mut roles.scorer, &mut roles.inner_focal]
            .into_iter()
            .chain(roles.opps.iter_mut())
            .chain(roles.inner_opps.iter_mut())
        {
            p.enable_fast_search_forward_v1();
        }
    }
    Ok(roles)
}

fn plain_roles(policy: &FrozenPlayPolicyV1, shared: &Shared) -> Result<Roles, String> {
    Ok(Roles {
        focal: policy.fork_for_collection_v3()?,
        opps: shared
            .opponents
            .iter()
            .map(FrozenPlayPolicyV1::fork_for_collection_v3)
            .collect::<Result<_, _>>()?,
        scorer: policy.fork_for_collection_v3()?,
        inner_focal: policy.fork_for_collection_v3()?,
        inner_opps: shared
            .opponents
            .iter()
            .map(FrozenPlayPolicyV1::fork_for_collection_v3)
            .collect::<Result<_, _>>()?,
    })
}

fn parse_limits() -> Result<Limits, String> {
    match std::env::var("S4A_LIMITS") {
        Ok(v) => {
            let x: Vec<u64> = v
                .split(',')
                .map(|t| t.trim().parse().map_err(|_| format!("bad S4A_LIMITS {v}")))
                .collect::<Result<_, _>>()?;
            if x.len() != 3 {
                return Err("S4A_LIMITS needs select_cap,eval_worlds,eval_cap".into());
            }
            Ok(Limits {
                select_cap: x[0],
                eval_worlds: x[1],
                eval_cap: x[2],
            })
        }
        Err(_) => Ok(Limits::FORMAL),
    }
}

/// `s4a-bank`: guide banks for the reset curriculum pilot (`bank.rs`).
fn run_bank_mode(cfg: &CensusConfigV1, policy: &FrozenPlayPolicyV1) -> Result<(), String> {
    if cfg.mode == "s4a-canon-offline" {
        // Repaired keys of captured nodes (CANON_OFFLINE_DUMP), offline.
        let path =
            std::env::var("CANON_OFFLINE_DUMP").map_err(|_| "CANON_OFFLINE_DUMP is required")?;
        let dump = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        let rows = branch::offline_keys(&dump)?;
        let out: String = rows
            .iter()
            .map(|r| {
                format!(
                    "{r}
"
                )
            })
            .collect();
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    let path = std::env::var("BANK_SPEC").map_err(|_| "BANK_SPEC is required")?;
    let spec_bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let spec: bank::BankSpec =
        serde_json::from_slice(&spec_bytes).map_err(|e| format!("{path}: {e}"))?;
    if cfg.decks != (0..RUNTIME_DECKS.len()).collect::<Vec<_>>()
        || spec.decks.len() != cfg.decks.len()
    {
        return Err("s4a-bank needs decks=all registered decks in runtime order".into());
    }
    let mut labels = Vec::new();
    let mut opponents = Vec::new();
    for entry in std::env::var("OPPONENTS")
        .map_err(|_| "OPPONENTS is required")?
        .split(',')
        .filter(|x| !x.trim().is_empty())
    {
        let (l, p) = entry
            .split_once('=')
            .ok_or_else(|| format!("OPPONENTS entry {entry} needs label=path"))?;
        opponents.push(load_policy_v1(p.trim())?);
        labels.push(l.trim().to_owned());
    }
    let sh = bank::BankShared {
        spec,
        labels,
        opponents,
        prior: world::DeckPrior::new(&cfg.decks),
        limits: parse_limits()?,
    };
    if cfg.mode == policy_ensemble::MODE {
        return policy_ensemble::run(cfg, policy, &sh, &spec_bytes);
    }
    validate_rollout_mode(&cfg.mode, std::env::var_os(ROLLOUT_OPPONENT).is_some())?;
    validate_world_mode(&cfg.mode, std::env::var_os(world::WORLD_ENV).is_some())?;
    validate_flat_root_mode(&cfg.mode, std::env::var_os(FLAT_ROOT_ENV).is_some())?;
    validate_game_test_mode(&cfg.mode, |name| std::env::var_os(name).is_some())?;
    let rollout = refresh::parse_rollout_opponent(std::env::var(ROLLOUT_OPPONENT), &sh.labels)?;
    let rollout_label = rollout.map(|r| sh.labels[r].clone());
    if cfg.mode == "s4a-utility-root" {
        return utility_root::run(cfg, policy, &sh, &spec_bytes);
    }
    if cfg.mode == "s4a-utility-root-inspect" {
        return utility_root::run_inspect(cfg, policy, &sh, &spec_bytes);
    }
    if cfg.mode == "s4a-root-actions" {
        return utility_root::run_root_actions(cfg, policy, &sh, &spec_bytes);
    }
    if cfg.mode == "s4a-reuse-prefix" {
        return utility_root::run_acquisition(cfg, policy, &sh, &spec_bytes);
    }
    if cfg.mode == "s4a-reused-action" {
        return utility_root::run_comparison(cfg, policy, &sh, &spec_bytes);
    }
    if cfg.mode == "s4a-branch" {
        // Roots: BRANCH_ROOTS (JSONL of branch::RootSpec); this process plays
        // roots [first_game, first_game + games) for arm BRANCH_ARM (B1 or D8).
        sh.spec.validate()?;
        let binding = bank::bank_binding(policy, &sh)?;
        let path = std::env::var("BRANCH_ROOTS").map_err(|_| "BRANCH_ROOTS is required")?;
        let specs: Vec<branch::RootSpec> = std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| format!("{path}: {e}")))
            .collect::<Result<_, _>>()?;
        let retain = match std::env::var("BRANCH_ARM").as_deref() {
            Ok("B1") => 1,
            Ok("D8") => 8,
            _ => return Err("BRANCH_ARM must be B1 or D8".into()),
        };
        // Diagnostics (collab LANES/search-identity-audit-plan-20261011):
        // BRANCH_EVAL=0 skips the frozen evaluation; BRANCH_GROUPS=n dumps
        // the n largest child groups and BRANCH_CAPTURE_KEYS (hex keys, one
        // per line) captures raw views, both to BRANCH_DUMP.
        let opts = branch::RunOpts {
            evaluate: std::env::var("BRANCH_EVAL").as_deref() != Ok("0"),
            groups: std::env::var("BRANCH_GROUPS")
                .ok()
                .map(|v| v.parse().map_err(|_| "BRANCH_GROUPS must be a count"))
                .transpose()?
                .unwrap_or(0),
            capture_keys: match std::env::var("BRANCH_CAPTURE_KEYS") {
                Err(_) => Vec::new(),
                Ok(path) => std::fs::read_to_string(&path)
                    .map_err(|e| format!("{path}: {e}"))?
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .map(|l| {
                        let l = l.trim();
                        let mut k = [0u8; 32];
                        if l.len() != 64 {
                            return Err(format!("bad key {l}"));
                        }
                        for (i, b) in k.iter_mut().enumerate() {
                            *b = u8::from_str_radix(&l[2 * i..2 * i + 2], 16)
                                .map_err(|_| format!("bad key {l}"))?;
                        }
                        Ok(k)
                    })
                    .collect::<Result<_, String>>()?,
            },
            ..branch::RunOpts::default()
        };
        // BRANCH_PROBE: lines "KEY_A KEY_B SIM_A" (captured siblings and A's
        // creating simulation, whose opponent decisions keep private
        // snapshots for the paired engine probe).
        let mut opts = opts;
        opts.key_mode = match std::env::var("BRANCH_KEY_MODE").as_deref() {
            Err(_) | Ok("legacy") => None,
            Ok("shadow") => Some(canon2::KeyMode::Shadow),
            Ok("repaired") => Some(canon2::KeyMode::Repaired),
            Ok(other) => return Err(format!("BRANCH_KEY_MODE {other}")),
        };
        opts.capture_up_to = match std::env::var("BRANCH_CAPTURE_UP_TO") {
            Ok(v) => v
                .parse()
                .map_err(|_| "BRANCH_CAPTURE_UP_TO must be a depth")?,
            Err(_) => 0,
        };
        if let Ok(path) = std::env::var("BRANCH_PROBE") {
            let parse_key = |l: &str| -> Result<[u8; 32], String> {
                let mut k = [0u8; 32];
                if l.len() != 64 {
                    return Err(format!("bad key {l}"));
                }
                for (i, b) in k.iter_mut().enumerate() {
                    *b = u8::from_str_radix(&l[2 * i..2 * i + 2], 16)
                        .map_err(|_| format!("bad key {l}"))?;
                }
                Ok(k)
            };
            for line in std::fs::read_to_string(&path)
                .map_err(|e| format!("{path}: {e}"))?
                .lines()
                .filter(|l| !l.trim().is_empty())
            {
                let f: Vec<&str> = line.split_whitespace().collect();
                let [ka, kb, sim] = f[..] else {
                    return Err(format!("{path}: bad line {line}"));
                };
                opts.probe_pairs.push((parse_key(ka)?, parse_key(kb)?));
                opts.snapshot_sims
                    .push(sim.parse().map_err(|_| format!("bad sim {sim}"))?);
            }
        }
        let dump_path = std::env::var("BRANCH_DUMP").ok();
        if (opts.groups > 0 || !opts.capture_keys.is_empty() || opts.capture_up_to > 0)
            && dump_path.is_none()
        {
            return Err("BRANCH_DUMP is required with BRANCH_GROUPS or BRANCH_CAPTURE_KEYS".into());
        }
        let first = cfg.first_game as usize;
        let end = (first + cfg.games as usize).min(specs.len());
        let (mut out, mut dump) = (String::new(), String::new());
        let mut probe_budget = identity::Budget {
            pairs: branch::PROBE_PAIRS,
            transitions: branch::PROBE_TRANSITIONS,
        };
        for spec in &specs[first..end] {
            let r = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn_scoped(scope, || {
                        branch::root_arm(
                            &sh,
                            policy,
                            spec,
                            retain,
                            &binding,
                            &opts,
                            &mut probe_budget,
                        )
                    })
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| "branch worker panicked".to_owned())?
            });
            let row = match r {
                Ok((row, lines)) => {
                    for l in lines {
                        let mut l = l;
                        l["root_id"] = json!(spec.root_id);
                        dump.push_str(&format!(
                            "{l}
"
                        ));
                    }
                    row
                }
                Err(e) => json!({"kind":"error","root_id":spec.root_id,"error":e}),
            };
            out.push_str(&format!(
                "{row}
"
            ));
        }
        if let Some(p) = dump_path {
            std::fs::write(&p, dump).map_err(|e| format!("{p}: {e}"))?;
        }
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-budget-replay" {
        // Analysis: BUDGET_ROWS lists recorded s4a-budget rows (JSONL, one
        // file per line); each is replayed from its own case fields.
        let path = std::env::var("BUDGET_ROWS").map_err(|_| "BUDGET_ROWS is required")?;
        let mut out = String::new();
        for file in std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let row: Value = serde_json::from_str(
                std::fs::read_to_string(file.trim())
                    .map_err(|e| format!("{file}: {e}"))?
                    .lines()
                    .next()
                    .ok_or("empty row")?,
            )
            .map_err(|e| e.to_string())?;
            if row["lineage"] != sh.spec.lineage {
                continue;
            }
            let src = bank::SourceSpec {
                id: row["id"].as_str().unwrap_or_default().to_owned(),
                own: row["own"].as_u64().unwrap_or(0) as usize,
                other: row["other"].as_u64().unwrap_or(0) as usize,
                seat: row["seat"].as_u64().unwrap_or(0) as u8,
                opp: row["opp"].as_str().unwrap_or_default().to_owned(),
                seed: row["seed"].as_u64().unwrap_or(0),
                starting_player: row["starting_player"].as_u64().unwrap_or(0) as u8,
                source_policy_seeds: [0, 0],
                anchor_draw: 0,
                guide_policy_seeds: [0, 0],
                search_root: String::new(),
            };
            let actions: Vec<u32> = serde_json::from_value(row["game"]["actions"].clone())
                .map_err(|e| e.to_string())?;
            let rep = validate_budget_replay_row(&row, rollout_label.as_deref())
                .and_then(|()| {
                    std::thread::scope(|scope| {
                        std::thread::Builder::new()
                            .stack_size(256 << 20)
                            .spawn_scoped(scope, || refresh::budget_replay(&sh, &src, &actions))
                            .map_err(|e| e.to_string())?
                            .join()
                            .map_err(|_| "replay worker panicked".to_owned())?
                    })
                })
                .unwrap_or_else(|e| json!({"error":e}));
            // An error (a refused record, a failed replay) never matches.
            let ok = rep.get("error").is_none()
                && rep["end"] == row["game"]["end"]
                && rep["sequence"] == row["game"]["sequence"];
            out.push_str(&format!(
                "{}
",
                json!({"file":file.trim(),"id":src.id,"replay":rep,"matches_live":ok})
            ));
        }
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-root-rebuild" {
        // Search-evidence distillation (SD1) stage 1: BUDGET_ROWS lists
        // recorded s4a-budget search-arm files (one path per line). Every
        // budget_game row of the spec's lineage in each file is replayed
        // without search, checked, and its new_root maps rebuilt
        // (`stage4a/root_rebuild.rs`); one root_rebuild row per game, with
        // `void` null or the reason the game is void. A listed file that
        // cannot be read, or a line of one that is not JSON, writes a void
        // row and the run continues; a missing or unreadable list and every
        // schedule error stop the run.
        let path = std::env::var("BUDGET_ROWS").map_err(|_| "BUDGET_ROWS is required")?;
        // Optional: the frozen schedule (JSONL of cases, as BUDGET_CASES)
        // whose case each record's carried case fields must equal.
        let schedule = match std::env::var("S4A_ROOT_SCHEDULE") {
            Ok(p) => {
                use sha2::{Digest, Sha256};
                let bytes = std::fs::read(&p).map_err(|e| format!("{p}: {e}"))?;
                let sha256 = format!("{:x}", Sha256::digest(&bytes));
                let text = String::from_utf8(bytes).map_err(|e| format!("{p}: {e}"))?;
                Some(root_rebuild::Schedule::parse(&text, sha256)?)
            }
            Err(_) => None,
        };
        let list = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        let out = root_rebuild::rows(&sh.spec, &list, schedule.as_ref(), rollout_label.as_deref());
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-budget" {
        // Total-budget screen (collab LANES/search-budget-discovery-plan-20261011):
        // BUDGET_CASES is JSONL of source cases (ordinary openings); this
        // process plays cases [first_game, first_game + games) at ceiling
        // BUDGET_TOTAL with BUDGET_KEY_MODE keys.
        sh.spec.validate()?;
        let binding = bank::bank_binding(policy, &sh)?;
        let path = std::env::var("BUDGET_CASES").map_err(|_| "BUDGET_CASES is required")?;
        let cases: Vec<bank::SourceSpec> = std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| format!("{path}: {e}")))
            .collect::<Result<_, _>>()?;
        let total: u64 = std::env::var("BUDGET_TOTAL")
            .map_err(|_| "BUDGET_TOTAL is required")?
            .parse()
            .map_err(|_| "BUDGET_TOTAL must be a count")?;
        let mode = match std::env::var("BUDGET_KEY_MODE").as_deref() {
            Ok("repaired") => canon2::KeyMode::Repaired,
            Ok("legacy") => canon2::KeyMode::Legacy,
            _ => return Err("BUDGET_KEY_MODE must be repaired or legacy".into()),
        };
        // Opt-in interchangeable-choice merging (`stage4a/interchange.rs`);
        // off unless set, so existing budget runs are unchanged.
        let interchange = parse_interchange(std::env::var("S4A_INTERCHANGE"))?;
        let bestline = parse_backup(&cfg.mode, std::env::var("S4A_BACKUP"))?;
        let reuse_witnesses = reuse_witness::Recording::parse(std::env::var("S4A_REUSE_WITNESS"))?;
        let arm = std::env::var("BUDGET_ARM");
        let (plain, replay) = parse_budget_arm(arm.as_deref(), total, interchange, bestline)?;
        // The game test's opt-in switches (bank::LondonOpening); unset, every
        // row keeps its bytes.
        let london = parse_london(
            std::env::var(OPENING_ENV),
            std::env::var(MULLIGAN_ENV),
            std::env::var(WINDOWS_ENV),
        )?;
        require_london_identity(london, policy, &sh.opponents)?;
        let (payment, trace_path) = parse_payment(
            std::env::var(PAYMENT_ORDER_ENV),
            std::env::var(PAYMENT_TRACE_ENV),
            plain && !replay,
        )?;
        let trace_lines = std::sync::Mutex::new(Vec::<String>::new());
        let max_searches = parse_max_searches(std::env::var(MAX_SEARCHES_ENV))?;
        let replay_actions = budget_replay_path(
            plain,
            replay,
            max_searches,
            std::env::var(REPLAY_ACTIONS_ENV),
        )?
        .map(|p| {
            parse_replay_actions(&std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))?)
        })
        .transpose()?;
        if plain && reuse_witnesses == reuse_witness::Recording::Enabled {
            return Err("S4A_REUSE_WITNESS=1 requires BUDGET_ARM=search-v1".into());
        }
        let executor = refresh::ExecutionMode::parse(&cfg.mode, std::env::var("S4A_EXECUTOR"))?;
        executor.validate_budget(plain, mode, interchange, bestline, reuse_witnesses)?;
        let extras = refresh::BudgetExtras::parse(
            std::env::var("S4A_ALLOCATION"),
            std::env::var("S4A_NODE_STATS"),
        )?;
        if plain && extras != refresh::BudgetExtras::default() {
            return Err("S4A_ALLOCATION and S4A_NODE_STATS require BUDGET_ARM=search-v1".into());
        }
        if plain && rollout.is_some() {
            return Err(format!("{ROLLOUT_OPPONENT} requires BUDGET_ARM=search-v1"));
        }
        let world = world::WorldMode::from_env()?;
        if plain && world != world::WorldMode::Fresh {
            return Err(format!(
                "{} requires BUDGET_ARM=search-v1",
                world::WORLD_ENV
            ));
        }
        let flat_root = parse_flat_root(std::env::var(FLAT_ROOT_ENV))?;
        if plain && flat_root {
            return Err(format!("{FLAT_ROOT_ENV} requires BUDGET_ARM=search-v1"));
        }
        let extras = refresh::BudgetExtras {
            rollout,
            world,
            flat_root,
            london,
            max_searches,
            ..extras
        };
        let first = cfg.first_game as usize;
        let end = (first + cfg.games as usize).min(cases.len());
        let mut out = String::new();
        for src in &cases[first..end] {
            let row = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn_scoped(scope, || {
                        if let Some(replays) = &replay_actions {
                            let actions = replays
                                .get(&src.id)
                                .ok_or_else(|| format!("no replay actions for case {}", src.id))?;
                            return refresh::budget_parity_replay(
                                &sh, policy, src, actions, &binding, london,
                            );
                        }
                        if plain {
                            if payment.is_some() {
                                let (row, lines) = refresh::budget_plain_case_payment(
                                    &sh, policy, src, &binding, london, payment,
                                )?;
                                trace_lines
                                    .lock()
                                    .map_err(|_| "payment trace lock poisoned")?
                                    .extend(lines);
                                return Ok(row);
                            }
                            return refresh::budget_plain_case_opening(
                                &sh, policy, src, &binding, london,
                            );
                        }
                        if executor == refresh::ExecutionMode::Persistent
                            && extras == refresh::BudgetExtras::default()
                        {
                            return refresh::budget_case(
                                &sh,
                                policy,
                                src,
                                total,
                                mode,
                                interchange,
                                bestline,
                                reuse_witnesses,
                                &binding,
                            );
                        }
                        refresh::budget_case_with_executor(
                            &sh,
                            policy,
                            src,
                            total,
                            mode,
                            interchange,
                            bestline,
                            reuse_witnesses,
                            &binding,
                            executor,
                            extras,
                        )
                    })
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| "budget worker panicked".to_owned())?
            })
            .unwrap_or_else(|e| {
                let mut row = json!({"kind":"error","id":src.id,"error":e});
                if replay {
                    row["decisions"] = json!([]);
                }
                row
            });
            out.push_str(&format!(
                "{row}
"
            ));
        }
        // The payment trace sidecar, written whole (temporary file, then
        // rename) before the rows, so no partial trace is ever read.
        if let Some(path) = &trace_path {
            let lines = trace_lines
                .into_inner()
                .map_err(|_| "payment trace lock poisoned")?;
            let mut body = lines.join("\n");
            if !body.is_empty() {
                body.push('\n');
            }
            let tmp = format!("{path}.tmp");
            std::fs::write(&tmp, body).map_err(|e| format!("{tmp}: {e}"))?;
            std::fs::rename(&tmp, path).map_err(|e| format!("{path}: {e}"))?;
        }
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-search-profile" {
        // Search cost microchecks (collab LANES/search-efficiency-plan-20261012):
        // PROFILE_CASES is JSONL of source cases; this process profiles cases
        // [first_game, first_game + games), one search of BUDGET_TOTAL
        // selection transitions at each PROFILE_POSITIONS root
        // (`label=fraction,...` of the case's eligible focal decisions).
        sh.spec.validate()?;
        let binding = bank::bank_binding(policy, &sh)?;
        let path = std::env::var("PROFILE_CASES").map_err(|_| "PROFILE_CASES is required")?;
        let cases: Vec<bank::SourceSpec> = std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| serde_json::from_str(l).map_err(|e| format!("{path}: {e}")))
            .collect::<Result<_, _>>()?;
        let positions: Vec<(String, f64)> = std::env::var("PROFILE_POSITIONS")
            .map_err(|_| "PROFILE_POSITIONS is required")?
            .split(',')
            .filter(|x| !x.trim().is_empty())
            .map(|x| {
                let (l, f) = x
                    .split_once('=')
                    .ok_or_else(|| format!("position {x} needs label=fraction"))?;
                let f: f64 = f
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad fraction in {x}"))?;
                if !(0.0..1.0).contains(&f) {
                    return Err(format!("fraction in {x} must be in [0, 1)"));
                }
                Ok((l.trim().to_owned(), f))
            })
            .collect::<Result<_, String>>()?;
        let budget: u64 = std::env::var("BUDGET_TOTAL")
            .map_err(|_| "BUDGET_TOTAL is required")?
            .parse()
            .map_err(|_| "BUDGET_TOTAL must be a count")?;
        let mode = match std::env::var("BUDGET_KEY_MODE").as_deref() {
            Ok("repaired") => canon2::KeyMode::Repaired,
            Ok("legacy") => canon2::KeyMode::Legacy,
            _ => return Err("BUDGET_KEY_MODE must be repaired or legacy".into()),
        };
        let first = cfg.first_game as usize;
        let end = (first + cfg.games as usize).min(cases.len());
        let mut out = String::new();
        for src in &cases[first..end] {
            let rows = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn_scoped(scope, || {
                        profile_roots::profile_case(
                            &sh, policy, src, &positions, budget, mode, &binding,
                        )
                    })
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| "profile worker panicked".to_owned())?
            })
            .unwrap_or_else(|e| vec![json!({"kind":"error","id":src.id,"error":e})]);
            for row in rows {
                out.push_str(&format!("{row}\n"));
            }
        }
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-refresh" {
        sh.spec.validate()?;
        let binding = bank::bank_binding(policy, &sh)?;
        // Cases: REFRESH_CASES lists source ids; this process plays cases
        // [first_game, first_game + games). REFRESH_PARITY=1 plays the
        // 512,000-at-anchor parity arm instead of R and S128.
        let path = std::env::var("REFRESH_CASES").map_err(|_| "REFRESH_CASES is required")?;
        let ids: Vec<String> = std::fs::read_to_string(&path)
            .map_err(|e| format!("{path}: {e}"))?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        let parity = std::env::var("REFRESH_PARITY").is_ok_and(|v| v == "1");
        let first = cfg.first_game as usize;
        let end = (first + cfg.games as usize).min(ids.len());
        let mut out = String::new();
        for id in &ids[first..end] {
            let src = sh
                .spec
                .sources
                .iter()
                .find(|s| &s.id == id)
                .ok_or_else(|| format!("unknown case {id}"))?;
            // A worker thread with a large stack, as the bank's workers run
            // (the main thread's default stack overflowed here).
            let row = std::thread::scope(|scope| {
                std::thread::Builder::new()
                    .stack_size(256 << 20)
                    .spawn_scoped(scope, || {
                        refresh::source_arms(&sh, policy, src, parity, &binding)
                    })
                    .map_err(|e| e.to_string())?
                    .join()
                    .map_err(|_| "refresh worker panicked".to_owned())?
            })
            .unwrap_or_else(|e| json!({"kind":"error","id":id,"error":e}));
            out.push_str(&format!(
                "{row}
"
            ));
        }
        return std::fs::write(&cfg.out, out).map_err(|e| e.to_string());
    }
    if cfg.mode == "s4a-bank-trace" {
        sh.spec.validate()?;
        let binding = bank::bank_binding(policy, &sh)?;
        let id = std::env::var("BANK_TRACE_ID").map_err(|_| "BANK_TRACE_ID is required")?;
        let src = sh
            .spec
            .sources
            .iter()
            .find(|s| s.id == id)
            .ok_or("unknown BANK_TRACE_ID")?
            .clone();
        let mut roles = bank::bank_roles(policy, &sh.opponents)?;
        let row = bank_trace::trace_source(&sh, &mut roles, &src, &binding)?;
        return std::fs::write(
            &cfg.out,
            format!(
                "{row}
"
            ),
        )
        .map_err(|e| e.to_string());
    }
    bank::run_bank(cfg, policy, sh)
}

/// `s4a-bank-parity`: the generic guide search context on frozen Stage 4a
/// roots (`ROOTS`, `S4A_RUNTIME`, `S4A_SELECT=fpu-1.5`), selection only, to
/// reproduce an archived search before the adapter meets new roots.
fn run_bank_parity(cfg: &CensusConfigV1, policy: &FrozenPlayPolicyV1) -> Result<(), String> {
    let shared = load_shared(cfg)?;
    if shared.select_urgency != Some(bank::URGENCY) {
        return Err("s4a-bank-parity needs S4A_SELECT=fpu-1.5".into());
    }
    let mut out = std::fs::File::create(&cfg.out).map_err(|e| e.to_string())?;
    let mut roles = fork_roles(policy, &shared)?;
    for root in &shared.roots {
        let root_id = root["root_id"].as_str().ok_or("root has no root_id")?;
        let (setup, mut session) = replay(cfg, &shared, &mut roles, root)?;
        if let Some(r) = shared.runtime_rules {
            session.set_runtime_rules_v1(r)?;
        }
        let seeds = RootSeeds {
            model: shared.model.clone(),
            root: root_id.to_owned(),
        };
        let ctx = bank::guide_ctx(
            &session,
            crate::ids::PlayerId(setup.focal as u8),
            setup.model,
            &seeds,
            &shared.prior,
            shared.limits,
        )?;
        let (sel, _) = roles.select_e(&ctx);
        writeln!(
            out,
            "{}",
            json!({"kind":"bank_parity","root_id":root_id,"selection":sel.json()})
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Validate even non-Stage4a modes before loading their source policy.
pub(super) fn validate_executor_mode(
    mode: &str,
    set: impl Fn(&str) -> bool,
    executor: Result<String, std::env::VarError>,
) -> Result<(), String> {
    if mode != policy_ensemble::MODE && set("POLICY_ENSEMBLE_MEMBERS") {
        return Err("POLICY_ENSEMBLE_MEMBERS is supported only for s4a-policy-ensemble".into());
    }
    validate_rollout_mode(mode, set(ROLLOUT_OPPONENT))?;
    validate_world_mode(mode, set(world::WORLD_ENV))?;
    validate_flat_root_mode(mode, set(FLAT_ROOT_ENV))?;
    validate_game_test_mode(mode, set)?;
    refresh::ExecutionMode::parse(mode, executor).map(|_| ())
}

fn validate_budget_replay_row(row: &Value, rollout: Option<&str>) -> Result<(), String> {
    if row["opening"] == "london-v1"
        || !row["game"]["opening_record"].is_null()
        || !row["opening_record"].is_null()
    {
        return Err("s4a-budget-replay refuses London opening records".into());
    }
    refresh::check_rollout(row, rollout)
}

/// The game test's switches (collab LANES/speed-lead/gametest-20261125,
/// EXECUTOR-SUPPORT.md revision 2, section 5.1), honoured by `s4a-budget`
/// only: the London v1 opening, its per-seat mulligan modes and priority
/// windows, the search-count ceiling and the parity replay's action lists.
const OPENING_ENV: &str = "S4A_OPENING";
const MULLIGAN_ENV: &str = "S4A_MULLIGAN";
const WINDOWS_ENV: &str = "S4A_PRIORITY_WINDOWS";
const MAX_SEARCHES_ENV: &str = "S4A_MAX_SEARCHES";
const REPLAY_ACTIONS_ENV: &str = "BUDGET_REPLAY_ACTIONS";
/// The payment measurement's switches (collab LANES/payment-20261128,
/// DECLARATION.md section 3), `BUDGET_ARM=plain-v1` only.
const PAYMENT_ORDER_ENV: &str = "S4A_PAYMENT_ORDER";
const PAYMENT_TRACE_ENV: &str = "S4A_PAYMENT_TRACE";
const GAME_TEST_ENVS: [&str; 7] = [
    OPENING_ENV,
    MULLIGAN_ENV,
    WINDOWS_ENV,
    MAX_SEARCHES_ENV,
    REPLAY_ACTIONS_ENV,
    PAYMENT_ORDER_ENV,
    PAYMENT_TRACE_ENV,
];

/// Strict parsing of `S4A_PAYMENT_ORDER=<seat0>,<seat1>` (each
/// `battlefield-v1` or `least-flexible-v1`) and `S4A_PAYMENT_TRACE=<path>`.
/// Both unset is None. Either set is refused with any arm but `plain-v1`.
fn parse_payment(
    order: Result<String, std::env::VarError>,
    trace: Result<String, std::env::VarError>,
    plain_v1: bool,
) -> Result<(Option<refresh::PaymentSwitch>, Option<String>), String> {
    use std::env::VarError::NotPresent;
    let order = match order {
        Err(NotPresent) => None,
        Ok(v) => Some(per_seat::<crate::payment_order_v1::PaymentOrderV1>(
            PAYMENT_ORDER_ENV,
            &v,
        )?),
        Err(e) => return Err(format!("invalid {PAYMENT_ORDER_ENV}: {e}")),
    };
    let trace = match trace {
        Err(NotPresent) => None,
        Ok(v) if !v.is_empty() => Some(v),
        Ok(_) => return Err(format!("{PAYMENT_TRACE_ENV} must be a path")),
        Err(e) => return Err(format!("invalid {PAYMENT_TRACE_ENV}: {e}")),
    };
    if order.is_none() && trace.is_none() {
        return Ok((None, None));
    }
    if !plain_v1 {
        return Err(format!(
            "{PAYMENT_ORDER_ENV} and {PAYMENT_TRACE_ENV} require BUDGET_ARM=plain-v1"
        ));
    }
    let switch = refresh::PaymentSwitch {
        order,
        trace: trace.is_some(),
    };
    Ok((Some(switch), trace))
}

fn validate_game_test_mode(mode: &str, set: impl Fn(&str) -> bool) -> Result<(), String> {
    match GAME_TEST_ENVS.iter().find(|name| set(name)) {
        Some(name) if mode != "s4a-budget" => {
            Err(format!("{name} is supported only for s4a-budget"))
        }
        _ => Ok(()),
    }
}

fn parse_budget_arm(
    arm: Result<&str, &std::env::VarError>,
    total: u64,
    interchange: bool,
    bestline: Option<u64>,
) -> Result<(bool, bool), String> {
    match arm {
        Ok(arm @ ("plain-v1" | "replay-v1")) => {
            if total != 0 || interchange || bestline.is_some() {
                return Err(format!(
                    "BUDGET_ARM={arm} requires BUDGET_TOTAL=0, mean backup and no interchange"
                ));
            }
            Ok((true, arm == "replay-v1"))
        }
        Ok("search-v1") | Err(std::env::VarError::NotPresent) => Ok((false, false)),
        _ => Err("BUDGET_ARM must be plain-v1, search-v1 or replay-v1".into()),
    }
}

fn budget_replay_path(
    plain: bool,
    replay: bool,
    max_searches: Option<u64>,
    path: Result<String, std::env::VarError>,
) -> Result<Option<String>, String> {
    if plain && max_searches.is_some() {
        return Err(format!("{MAX_SEARCHES_ENV} requires BUDGET_ARM=search-v1"));
    }
    match path {
        Ok(path) if replay => Ok(Some(path)),
        Err(std::env::VarError::NotPresent) if !replay => Ok(None),
        _ => Err(format!(
            "{REPLAY_ACTIONS_ENV} is required by, and only by, BUDGET_ARM=replay-v1"
        )),
    }
}

/// Two comma-separated per-seat values, each a serde label of `T`.
fn per_seat<T: serde::de::DeserializeOwned>(name: &str, value: &str) -> Result<[T; 2], String> {
    let parsed = value
        .split(',')
        .map(|x| serde_json::from_value(json!(x)).map_err(|_| ()))
        .collect::<Result<Vec<T>, _>>()
        .and_then(|v| <[T; 2]>::try_from(v).map_err(|_| ()));
    parsed.map_err(|()| format!("{name} must be two per-seat labels seat0,seat1, not {value}"))
}

/// Strict parsing of `S4A_OPENING=london-v1` with `S4A_MULLIGAN` (required)
/// and `S4A_PRIORITY_WINDOWS` (unset is `harness-v2` for both seats, the
/// London reset's own surface). All unset is the keep-seven game; a mode or
/// window setting without the opening is refused.
fn parse_london(
    opening: Result<String, std::env::VarError>,
    mulligan: Result<String, std::env::VarError>,
    windows: Result<String, std::env::VarError>,
) -> Result<Option<bank::LondonOpening>, String> {
    use std::env::VarError::NotPresent;
    let present = |v: &Result<String, std::env::VarError>, name: &str| match v {
        Ok(x) => Ok(Some(x.clone())),
        Err(NotPresent) => Ok(None),
        Err(e) => Err(format!("invalid {name}: {e}")),
    };
    let (opening, mulligan, windows) = (
        present(&opening, OPENING_ENV)?,
        present(&mulligan, MULLIGAN_ENV)?,
        present(&windows, WINDOWS_ENV)?,
    );
    match opening.as_deref() {
        None if mulligan.is_some() || windows.is_some() => Err(format!(
            "{MULLIGAN_ENV} and {WINDOWS_ENV} require {OPENING_ENV}=london-v1"
        )),
        None => Ok(None),
        Some("london-v1") => Ok(Some(bank::LondonOpening {
            modes: per_seat(
                MULLIGAN_ENV,
                &mulligan.ok_or(format!("{OPENING_ENV}=london-v1 requires {MULLIGAN_ENV}"))?,
            )?,
            windows: match windows {
                None => [crate::priority_action_windows_v1::SeatPriorityWindowsV1::HarnessV2; 2],
                Some(w) => per_seat(WINDOWS_ENV, &w)?,
            },
        })),
        Some(other) => Err(format!("{OPENING_ENV} must be london-v1, not {other}")),
    }
}

/// With a London opening, every loaded policy (the focal source and every
/// OPPONENTS entry) must carry the FlatV7 or FlatV8 identity, by the
/// trainer's own rule.
fn require_london_identity(
    london: Option<bank::LondonOpening>,
    policy: &FrozenPlayPolicyV1,
    opponents: &[FrozenPlayPolicyV1],
) -> Result<(), String> {
    if london.is_none() {
        return Ok(());
    }
    let seats: Vec<_> = std::iter::once(policy).chain(opponents).map(Some).collect();
    crate::expanded_deck_training_v1::require_london_feature_identity_v1(&seats)
}

/// Strict parsing of `S4A_MAX_SEARCHES=<positive count>`; unset is None.
fn parse_max_searches(value: Result<String, std::env::VarError>) -> Result<Option<u64>, String> {
    match value {
        Err(std::env::VarError::NotPresent) => Ok(None),
        Ok(v) => match v.parse::<u64>() {
            Ok(n) if n > 0 && v == n.to_string() => Ok(Some(n)),
            _ => Err(format!(
                "{MAX_SEARCHES_ENV} must be a positive count, not {v}"
            )),
        },
        Err(e) => Err(format!("invalid {MAX_SEARCHES_ENV}: {e}")),
    }
}

/// One line of `BUDGET_REPLAY_ACTIONS`: a case id and the actions of both
/// seats in play order (one trainer episode).
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplayActions {
    id: String,
    actions: Vec<u32>,
}

/// JSONL of [`ReplayActions`], one line per case id.
fn parse_replay_actions(text: &str) -> Result<HashMap<String, Vec<u32>>, String> {
    let mut out = HashMap::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let r: ReplayActions =
            serde_json::from_str(line).map_err(|e| format!("{REPLAY_ACTIONS_ENV}: {e}"))?;
        if out.insert(r.id.clone(), r.actions).is_some() {
            return Err(format!("{REPLAY_ACTIONS_ENV}: case {} appears twice", r.id));
        }
    }
    Ok(out)
}

/// Opt-in flat-root searches (`root_allocation::SearchOptions::flat_root`,
/// collab LANES/searchpm-20261116): honoured by the searched budget player
/// only, like the diagnostic world switch; every other mode refuses it.
const FLAT_ROOT_ENV: &str = "S4A_FLAT_ROOT";

fn validate_flat_root_mode(mode: &str, set: bool) -> Result<(), String> {
    if set && mode != "s4a-budget" {
        return Err(format!("{FLAT_ROOT_ENV} is supported only for s4a-budget"));
    }
    Ok(())
}

/// Strict parsing of `S4A_FLAT_ROOT=0|1`; unset is off.
fn parse_flat_root(value: Result<String, std::env::VarError>) -> Result<bool, String> {
    match value.as_deref() {
        Ok("1") => Ok(true),
        Ok("0") | Err(std::env::VarError::NotPresent) => Ok(false),
        Ok(other) => Err(format!("{FLAT_ROOT_ENV} must be 0 or 1, not {other}")),
        Err(error) => Err(format!("invalid {FLAT_ROOT_ENV}: {error}")),
    }
}

/// Opt-in rollout opponent (`refresh::BudgetExtras::rollout`): the label of
/// the OPPONENTS policy that plays the opponent inside searches, while the
/// live opponent stays the case's scheduled one.
const ROLLOUT_OPPONENT: &str = "S4A_ROLLOUT_OPPONENT";
/// Modes that honour `S4A_ROLLOUT_OPPONENT`: the searched budget player and
/// the two paths that check its records.
const ROLLOUT_MODES: [&str; 3] = ["s4a-budget", "s4a-budget-replay", "s4a-root-rebuild"];

/// SD1's diagnostic world switch (`world::WORLD_ENV`) is honoured by the
/// searched budget player only; every other mode refuses it, so ordinary
/// collection, training and deployment never search a diagnostic world.
fn validate_world_mode(mode: &str, set: bool) -> Result<(), String> {
    if set && mode != "s4a-budget" {
        return Err(format!(
            "{} is supported only for s4a-budget",
            world::WORLD_ENV
        ));
    }
    Ok(())
}

fn validate_rollout_mode(mode: &str, set: bool) -> Result<(), String> {
    if set && !ROLLOUT_MODES.contains(&mode) {
        return Err(format!(
            "{ROLLOUT_OPPONENT} is supported only for {}",
            ROLLOUT_MODES.join(", ")
        ));
    }
    Ok(())
}

pub(super) fn run(cfg: &CensusConfigV1, policy: &FrozenPlayPolicyV1) -> Result<(), String> {
    if cfg.mode == "s4a-utility-root-inspect" && !cfg!(feature = "gameplay-decision-trace-v1") {
        return Err("s4a-utility-root-inspect requires gameplay-decision-trace-v1".into());
    }
    if cfg.mode == "s4a-root-actions" && !cfg!(feature = "gameplay-decision-trace-v1") {
        return Err("s4a-root-actions requires gameplay-decision-trace-v1".into());
    }
    // Every mode refuses a best-line `S4A_BACKUP` it would not use.
    parse_backup(&cfg.mode, std::env::var("S4A_BACKUP"))?;
    if matches!(cfg.mode.as_str(), "s4a-reuse-prefix" | "s4a-reused-action")
        && parse_interchange(std::env::var("S4A_INTERCHANGE"))?
    {
        return Err("reused-action modes require interchange off".into());
    }
    if matches!(
        cfg.mode.as_str(),
        serve::SERVE_MODE | serve::REVEAL_SERVE_MODE
    ) {
        return serve::run_pool(cfg);
    }
    if matches!(
        cfg.mode.as_str(),
        serve::WORKER_MODE | serve::REVEAL_WORKER_MODE
    ) {
        return serve::run_worker(policy, cfg.mode == serve::REVEAL_WORKER_MODE);
    }
    if cfg.mode == serve_ac2::AC2_MODE {
        return serve_ac2::run(cfg, policy);
    }
    match cfg.mode.as_str() {
        "s4a-bank"
        | "s4a-bank-trace"
        | "s4a-refresh"
        | "s4a-branch"
        | "s4a-canon-offline"
        | "s4a-budget"
        | "s4a-budget-replay"
        | "s4a-root-rebuild"
        | "s4a-search-profile"
        | "s4a-utility-root"
        | "s4a-reuse-prefix"
        | "s4a-reused-action"
        | "s4a-policy-ensemble"
        | "s4a-utility-root-inspect"
        | "s4a-root-actions" => return run_bank_mode(cfg, policy),
        "s4a-bank-parity" => return run_bank_parity(cfg, policy),
        "s4a-label-replay" => return replay_labels::run(cfg),
        "s4a-tensor-replay" => return tensor_dump::replay(cfg, policy),
        "s4a-reach" => return reach::run(cfg, policy),
        "s4a-sbroot" => return sbroot::run(cfg, policy),
        _ => {}
    }
    let shared = load_shared(cfg)?;
    let row_kind = if cfg.mode == "s4a-diag" {
        "s4a_diag_root"
    } else {
        "s4a_root"
    };
    let done: HashSet<String> = if !plain_games(&cfg.mode) {
        let bytes = match std::fs::read(&cfg.out) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.to_string()),
        };
        completed_roots_from_bytes(
            &bytes,
            shared.fast_forward,
            row_kind,
            shared.runtime_rules,
            shared.select_urgency.map(|_| "fpu-1.5"),
        )?
    } else {
        HashSet::new()
    };
    // A kill can leave a partial last line; cut it so the next row starts
    // on its own line (its root is simply rerun).
    if let Ok(bytes) = std::fs::read(&cfg.out) {
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            let keep = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
            std::fs::write(&cfg.out, &bytes[..keep]).map_err(|e| e.to_string())?;
            eprintln!(
                "cut a partial last line ({} bytes) from {}",
                bytes.len() - keep,
                cfg.out
            );
        }
    }
    let sink = Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&cfg.out)
            .map_err(|e| e.to_string())?,
    );
    let (first, end) = if !plain_games(&cfg.mode) {
        (0, shared.roots.len() as u64)
    } else {
        (cfg.first_game, cfg.first_game + cfg.games)
    };
    eprintln!(
        "stage4a {}: model {}, opponents {:?}, items {first}..{end}, limits {}, fast forward {}, {} already done",
        cfg.mode,
        shared.model,
        shared.labels,
        shared.limits.json(),
        shared.fast_forward,
        done.len()
    );
    let next = AtomicU64::new(first);
    let started = Instant::now();
    std::thread::scope(|scope| -> Result<(), String> {
        let mut handles = Vec::new();
        for _ in 0..cfg.workers {
            let mut roles = fork_roles(policy, &shared)?;
            let (shared, sink, next, done) = (&shared, &sink, &next, &done);
            handles.push(scope.spawn(move || -> Result<(), String> {
                loop {
                    let item = next.fetch_add(1, Ordering::SeqCst);
                    if item >= end {
                        return Ok(());
                    }
                    let result = if cfg.mode == "s4a-corpus" {
                        corpus_game(cfg, shared, &mut roles.focal, &mut roles.opps, item, sink)
                    } else if cfg.mode == "s4a-tensor-dump" {
                        tensor_dump::dump_game(
                            cfg,
                            shared,
                            &mut roles.focal,
                            &mut roles.opps,
                            item,
                            sink,
                        )
                    } else if cfg.mode == "s4a-wm-dump" {
                        wm_dump::wm_dump_game(
                            cfg,
                            shared,
                            &mut roles.focal,
                            &mut roles.opps,
                            item,
                            sink,
                        )
                    } else {
                        let root = &shared.roots[item as usize];
                        let id = root["root_id"].as_str().unwrap_or("").to_owned();
                        if done.contains(&id) {
                            continue;
                        }
                        let row = if cfg.mode == "s4a-diag" {
                            run_root_diag(cfg, shared, &mut roles, root)
                        } else {
                            run_root(cfg, shared, &mut roles, root)
                        };
                        row.and_then(|row| write_line(sink, &row))
                    };
                    if let Err(e) = result {
                        eprintln!("item {item} failed: {e}");
                        let id = shared
                            .roots
                            .get(item as usize)
                            .map(|r| r["root_id"].clone());
                        write_line(
                            sink,
                            &json!({"kind":"error","item":item,"root_id":id,"error":e}),
                        )?;
                    }
                    eprintln!(
                        "item {item} done at {:.1}s",
                        started.elapsed().as_secs_f64()
                    );
                }
            }));
        }
        for h in handles {
            h.join().map_err(|_| "worker panicked")??;
        }
        Ok(())
    })
}

#[cfg(test)]
mod gametest_default_rows;
#[cfg(test)]
mod gametest_tests;
#[cfg(test)]
mod history_guard_tests;
#[cfg(test)]
mod paycheck_tests;
#[cfg(test)]
mod tests;
