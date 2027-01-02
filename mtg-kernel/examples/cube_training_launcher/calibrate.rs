//! D12, the M5 calibration ring (D11.4; M5 rulings, 2026-12-08 02:11Z items 2
//! to 4): `m5-calibrate ROOT v<n> M5-INPUTS.json --threads N`.
//!
//! DN part B's 32 coherent decks on their fixed ring (128 matchups, each deal
//! played from both seats: 1,024 planned games), dealt from the D15 ordered
//! pool with run-keyed seeds (`seed(["m5-calibration","deck",run,d])` and
//! `seed(["m5-calibration","game",run,m,r])`), played under P1 in supervised
//! D9 workers with read rules: `max_replays` 0, the A2.1 caps, the
//! per-decision watchdog and pilot-path sample denominator 16.
//!
//! - Admission is M5's own (build record, D15 pins, P1's pin, config and
//!   certified export, the Gate 2 census). The run needs an `m5_calibration`
//!   manifest entry for `v<n>` whose tripwire is Full mode on that census
//!   (D11.2 item 5), before its execution 0.
//! - Execution 0 plays every game; a watchdog halt voids it and allows one
//!   execution 1 on the run's own seeds, which stops at its first expiry: on
//!   a game that expired in execution 0 that is a hang, on another game a
//!   watchdog_stop. An attempt worker's death stops the ring. A Full-mode
//!   A2.5 firing is decided after a standing execution's games end, with the
//!   training update's tracker ([`ReadWindow`]), and voids the ring.
//! - Output in `ROOT/m5-calibration/v<n>/exec-<e>/`: `games.jsonl` (the
//!   finalized prefix in logical order, DN part B's line fields plus v3
//!   attribution, ends reduced by `host_free_end_v1`), `pilot_path.json`,
//!   `timing.jsonl`, `stop.json` when the ring stopped, the unhashed
//!   `diagnostics.jsonl` and `stop.error.txt`, and `execution.json` last,
//!   which pins the hashed files. A3: `deck_signal_summary.py --calibration`
//!   takes the interruption only from this execution's own stop record.
//! - The plan step reads and decides everything and creates only the run's
//!   lock (`ROOT/calibrate-v<n>.lock`); apply writes.

use super::{
    admit, external, p1_export, refuse_host_text, unique, Admitted, M5Inputs, M5Pilots, SharedPins,
};
use crate::{strict_json, Args, ResultBox};
use mtg_kernel::cube_deck_signal_v1::{
    calibration_game_seed, deal_calibration_ring, part_b_position, SmokePool,
    CALIBRATION_NAMESPACE, PART_B_DEALS,
};
use mtg_kernel::cube_draft_v1::GameEnd;
use mtg_kernel::cube_pilot_adapter_v1::D9PilotConfig;
use mtg_kernel::cube_pod_runner_v1::{
    execute_ring_games, refuse_by_name_storage, AttemptTiming, FinalizedRingGame, PilotInfo,
    PilotKind, PodPilotSample, RingGame, PILOT_PATH_SCHEMA_V1,
};
use mtg_kernel::cube_read_plan_v1::{
    sha256_hex, to_canonical_compact_json, to_canonical_pretty_json,
};
use mtg_kernel::cube_seat_v1::GamePilot;
use mtg_kernel::cube_training_driver_v1::{
    host_free_end_v1, published_stage_target, strict_from_slice, CensusEvidence, PilotPin,
    PilotProvider, ReadWindow, TrainingDriverError, TripwireFiring, TripwireMode,
    M5_PILOT_SAMPLE_DENOM,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const LINE_SCHEMA: &str = "mtg-kernel-m5-calibration-game/v1";
pub(crate) const EXECUTION_SCHEMA: &str = "mtg-kernel-m5-calibration-execution/v1";
pub(crate) const STOP_SCHEMA: &str = "mtg-kernel-m5-calibration-stop/v1";
pub(crate) const DIAGNOSTICS_SCHEMA: &str = "mtg-kernel-m5-calibration-diagnostics/v1";
/// D11.4 item 1: 1,024 planned games.
pub(crate) const PLANNED_GAMES: u64 = 1024;
/// The watchdog's census stop kind (`cube_b_census_v1::stop_kind` of a
/// watchdog end), which the lines carry for an expired game.
const WATCHDOG_STOP_KIND: &str = "watchdog_seconds";

/// `v<n>` with `n >= 1` and no leading zero.
pub(crate) fn calibration_run_number(run: &str) -> Option<u64> {
    let digits = run.strip_prefix('v')?;
    if digits.is_empty() || digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|&n: &u64| n >= 1)
}

/// The run's directory under ROOT.
pub(crate) fn run_dir(root: &Path, run: &str) -> PathBuf {
    root.join(CALIBRATION_NAMESPACE).join(run)
}

/// The run's lock, directly under ROOT (the plan creates nothing else).
pub(crate) fn lock_path(root: &Path, run: &str) -> PathBuf {
    root.join(format!("calibrate-{run}.lock"))
}

/// One finalized ring game as `games.jsonl` holds it: DN part B's fields
/// (read by `deck_signal_summary.py`), with the reduced end, plus v3
/// attribution. `stop_kind` is the census kind of the reduced end.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CalibrationLine {
    pub schema: String,
    pub part: String,
    pub run: String,
    pub execution: u64,
    pub index: u64,
    pub matchup: u64,
    pub matchup_decks: [usize; 2],
    pub deal: u64,
    pub seat: u64,
    pub seat_decks: [usize; 2],
    pub kinds: [String; 2],
    pub colours: [Option<String>; 2],
    pub game_seed: u64,
    pub env_seed: u64,
    pub episode: u64,
    pub decks: [Vec<u16>; 2],
    pub end: GameEnd,
    pub completed: bool,
    pub stop_kind: Option<String>,
    pub driver_decisions: u64,
    pub physical_decisions: Option<u64>,
    pub policy_steps: Option<u64>,
    pub last_action_source: Option<u16>,
    pub recent_action_source: Option<u16>,
    pub winner_player: Option<usize>,
    pub draw: bool,
    pub score: Option<[f64; 2]>,
    pub first_player_seat: Option<u8>,
    pub last_acting_seat: Option<u8>,
    pub last_acting_arm: Option<String>,
}

/// How an execution ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Ended {
    Complete,
    Interrupted,
    WatchdogStop,
}

/// `exec-<e>/execution.json`, written last: what the execution observed and
/// the digests of its hashed files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct CalibrationExecution {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub execution: u64,
    pub planned_games: u64,
    pub observed_games: u64,
    pub ended: Ended,
    /// The stop record's kind, when the ring stopped.
    pub stop: Option<String>,
    /// Games of this execution with a watchdog halt (execution 0 only: one
    /// voids it until its rerun).
    pub watchdog_halts: Vec<u64>,
    /// Round A2 finding 8: the watchdog outcome, explicit: `none`;
    /// `rerun_pending` (a complete execution 0 whose halts void it until its
    /// one rerun); or the rerun's stop, `hang` or `watchdog_stop`, which its
    /// stop record also names.
    pub watchdog: String,
    /// The launcher binary's digest (ruling 1's `training_launcher` role).
    pub binary: String,
    pub pilot: PilotInfo,
    /// `games.jsonl`, `pilot_path.json` and, when present, `stop.json`.
    pub files: BTreeMap<String, String>,
}

/// `exec-<e>/stop.json`: why the ring stopped, with no free text (an attempt
/// worker's exit goes to the unhashed `stop.error.txt`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CalibrationStop {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub execution: u64,
    /// `process_death`, `watchdog_stop`, `hang` or `tripwire`.
    pub kind: String,
    /// The logical game the stop names.
    pub game: u64,
    pub observed_games: u64,
    pub firing: Option<TripwireFiring>,
}

/// The pilot-path sidecar of the ring (`m4-interfaces/v3` section 4), one
/// "pod" of 1,024 games: pod index 0, game = logical index.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CalibrationPilotPath {
    pub schema: String,
    pub namespace: String,
    pub run: String,
    pub segment: Option<String>,
    pub update: Option<u64>,
    pub pilot: PilotInfo,
    pub sample_denom: u64,
    pub total_games: u64,
    pub sampled_games: u64,
    pub sampled_attempts: u64,
    pub sampled_decisions: u64,
    pub sampled_refused_decisions: u64,
    pub offered_decisions_null: u64,
    pub offered_actions_null: u64,
    pub chosen_null: u64,
    pub offered_decisions_by_card: BTreeMap<String, u64>,
    pub offered_actions_by_card: BTreeMap<String, u64>,
    pub chosen_by_card: BTreeMap<String, u64>,
}

/// What the plan decided, read-only.
pub(crate) struct CalibrationPlan {
    _lock: fs::File,
    pub run: String,
    pub execution: u64,
    /// Execution 1: the games that expired in execution 0.
    pub first_expired: Vec<u64>,
    pub exec_dir: PathBuf,
    pub ring: Ring,
    pub pin: PilotPin,
    pub config: D9PilotConfig,
    pub evidence: CensusEvidence,
    pub binary: String,
    /// P1's certified export, certified once at the end of the plan (PR3).
    pub p1: Option<crate::d9::D9Binding>,
}

/// The dealt ring and its 1,024 games.
pub(crate) struct Ring {
    pub decks: Vec<mtg_kernel::cube_deck_signal_v1::DealtDeck>,
    pub games: Vec<RingGame>,
}

impl Ring {
    /// D11.4 item 1 and ruling 2: DN part B's ring on `pool`, seeded by `run`.
    pub(crate) fn deal(pool: &mtg_kernel::cube_draft_v1::CubePool, run: &str) -> ResultBox<Self> {
        let smoke = SmokePool::from_pool(pool)?;
        let decks = deal_calibration_ring(&smoke, run)?;
        let games = (0..PLANNED_GAMES)
            .map(|index| {
                let (matchup, deal, seat, _, seat_decks) = part_b_position(index);
                let arms = if seat == 0 {
                    ["anchor".to_owned(), "other".to_owned()]
                } else {
                    ["other".to_owned(), "anchor".to_owned()]
                };
                RingGame {
                    game: index as u32,
                    decks: [seat_decks[0] as u32, seat_decks[1] as u32],
                    game_seed: calibration_game_seed(run, matchup, deal),
                    episode: matchup * PART_B_DEALS + deal,
                    arms,
                }
            })
            .collect();
        Ok(Ring { decks, games })
    }
}

/// The pilot info every ring record names: P1's checkpoint and decoding.
pub(crate) fn pilot_info(pin: &PilotPin) -> PilotInfo {
    PilotInfo {
        kind: PilotKind::Checkpoint,
        pin: Some(pin.checkpoint_sha256.clone()),
        decoding: pin.decoding.clone(),
    }
}

fn store_io(path: &Path) -> impl Fn(std::io::Error) -> TrainingDriverError + '_ {
    move |error| TrainingDriverError::Io(format!("{}: {error}", path.display()))
}

/// Whether `path` exists, by its own metadata; a failed lookup is an error.
fn present(path: &Path) -> ResultBox<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(store_io(path)(error).into()),
    }
}

/// PR4 round B2 (Neon finding 5): an execution directory by its own metadata
/// (a regular file, a link or a FIFO at `exec-<e>` is refused).
fn require_directory(path: &Path) -> ResultBox<()> {
    if fs::symlink_metadata(path)
        .map_err(store_io(path))?
        .file_type()
        .is_dir()
    {
        Ok(())
    } else {
        Err(format!("{} is not a directory", path.display()).into())
    }
}

/// What an execution of the run must be, for [`read_execution`].
pub(crate) struct ExecutionExpectation<'a> {
    pub run: &'a str,
    pub execution: u64,
    /// P1's pilot info, as every ring record names it.
    pub pilot: &'a PilotInfo,
    /// The launcher binary's digest.
    pub binary: &'a str,
    /// Round A3 item 5: for execution 1, execution 0's watchdog halts, which
    /// decide its first expiry (`None` for execution 0).
    pub first_expired: Option<&'a [u64]>,
}

/// The watchdog disposition an execution's outcome gives.
fn watchdog_disposition(
    execution: u64,
    ended: Ended,
    stop: Option<&str>,
    halts: &[u64],
) -> &'static str {
    match stop {
        Some("hang") => "hang",
        Some("watchdog_stop") => "watchdog_stop",
        _ if execution == 0 && ended == Ended::Complete && !halts.is_empty() => "rerun_pending",
        _ => "none",
    }
}

/// Round A4 item A, the harness's Linux finding at `2c52a24ec`: every file the
/// calibration reader opens is a regular file by its own metadata first, so a
/// link, a folder or a FIFO in an execution is refused before any open (a FIFO
/// would block the open). A missing file is the same store error as before.
fn require_regular_file(path: &Path) -> ResultBox<()> {
    if !fs::symlink_metadata(path)
        .map_err(store_io(path))?
        .is_file()
    {
        return Err(format!("{} is not a regular file", path.display()).into());
    }
    Ok(())
}

/// PR4 round B3: a store file through the one read path, with this module's
/// errors: a failed lookup or read is the store's I/O error, anything but a
/// regular file by its own metadata a refusal.
fn read_store_file(path: &Path) -> ResultBox<Vec<u8>> {
    require_regular_file(path)?;
    Ok(crate::read_regular(path).map_err(store_io(path))?)
}

/// Reads and validates an earlier execution whole (round A2 finding 8),
/// before it can authorize a rerun: the exact listing, a strict canonical
/// receipt naming this run, execution, pilot (P1) and binary, every pinned
/// file at its digest, `games.jsonl`'s rows in logical order with the
/// receipt's counts and expired games, the explicit watchdog disposition, the
/// stop record (when there is one) against the rows, and the pilot-path
/// sidecar against the rows' preselection.
pub(crate) fn read_execution(
    exec_dir: &Path,
    expect: &ExecutionExpectation<'_>,
) -> ResultBox<CalibrationExecution> {
    let invalid = |what: &str| -> Box<dyn std::error::Error> {
        format!("{}: {what}", exec_dir.display()).into()
    };
    // PR4 round B3 (Neon finding 4): the execution slot is a directory by its
    // own metadata, so a link there is never followed.
    require_directory(exec_dir)?;
    let path = exec_dir.join("execution.json");
    let bytes = read_store_file(&path)?;
    let receipt: CalibrationExecution = strict_from_slice(&bytes)?;
    if receipt.schema != EXECUTION_SCHEMA
        || to_canonical_pretty_json(&receipt)?.as_bytes() != bytes.as_slice()
    {
        return Err(format!("{} is not a calibration receipt", path.display()).into());
    }
    if receipt.namespace != CALIBRATION_NAMESPACE
        || receipt.run != expect.run
        || receipt.execution != expect.execution
        || receipt.planned_games != PLANNED_GAMES
        || receipt.observed_games > PLANNED_GAMES
        || receipt.binary != expect.binary
        || receipt.pilot != *expect.pilot
    {
        return Err(invalid(
            "the receipt names another run, execution, pilot or binary",
        ));
    }
    // The exact listing: the receipt, the hashed files, the timing file, and
    // only the unhashed sidecars that may accompany them.
    let mut names = BTreeMap::new();
    for entry in fs::read_dir(exec_dir).map_err(store_io(exec_dir))? {
        let entry = entry.map_err(store_io(exec_dir))?;
        let kind = entry.file_type().map_err(store_io(exec_dir))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| invalid("a name is not UTF-8"))?;
        if !kind.is_file() {
            return Err(invalid(&format!("{name:?} is not a file")));
        }
        // Round A3 item 6: the shared publisher's known debris, its staging
        // name for the receipt beside the complete receipt verified above
        // (#1162's rule); any other name is still refused below.
        if published_stage_target(&name) == Some("execution.json") {
            continue;
        }
        names.insert(name, ());
    }
    let mut hashed: Vec<&str> = vec!["games.jsonl", "pilot_path.json"];
    if receipt.stop.is_some() {
        hashed.push("stop.json");
    }
    let mut allowed: Vec<&str> = hashed.clone();
    allowed.extend(["execution.json", "timing.jsonl", "diagnostics.jsonl"]);
    if receipt.stop.as_deref() == Some("process_death") {
        allowed.push("stop.error.txt");
    }
    let mut required = vec!["execution.json", "timing.jsonl"];
    required.extend(hashed.iter().copied());
    if names.keys().any(|name| !allowed.contains(&name.as_str()))
        || required.iter().any(|name| !names.contains_key(*name))
        || receipt.files.len() != hashed.len()
        || hashed.iter().any(|name| !receipt.files.contains_key(*name))
    {
        return Err(invalid("its listing differs from the receipt's files"));
    }
    for (name, digest) in &receipt.files {
        let file = exec_dir.join(name);
        if sha256_hex(&read_store_file(&file)?) != *digest {
            return Err(format!("{} differs from its receipt", file.display()).into());
        }
    }
    // The rows: this execution's games, contiguous from 0.
    let games_path = exec_dir.join("games.jsonl");
    let games = read_store_file(&games_path)?;
    let mut rows = Vec::new();
    for (index, line) in games.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let line = line
            .strip_suffix(b"\n")
            .ok_or_else(|| invalid("games.jsonl ends inside a row"))?;
        let row: CalibrationLine = strict_from_slice(line)?;
        if row.schema != LINE_SCHEMA
            || row.run != expect.run
            || row.execution != expect.execution
            || row.index != index as u64
        {
            return Err(invalid(&format!(
                "games.jsonl row {index} is not this execution's game {index}"
            )));
        }
        rows.push(row);
    }
    let observed = rows.len() as u64;
    let halts: Vec<u64> = rows
        .iter()
        .filter(|row| row.stop_kind.as_deref() == Some(WATCHDOG_STOP_KIND))
        .map(|row| row.index)
        .collect();
    let disposition = watchdog_disposition(
        receipt.execution,
        receipt.ended,
        receipt.stop.as_deref(),
        &halts,
    );
    if receipt.observed_games != observed
        || receipt.watchdog_halts != halts
        || receipt.watchdog != disposition
    {
        return Err(invalid(
            "the receipt's counts, expired games or watchdog disposition differ from its rows",
        ));
    }
    // Round A3 item 5: execution 0 plays through its expiries; the rerun stops
    // at its first, which its stop record names and execution 0's halts decide
    // (a hang on one of them, else watchdog_stop). A complete rerun therefore
    // has no halt, and an unresolved halt is refused, never reported. Round A4
    // item D (table (a)): a concurrent expiry and process death are ordered by
    // logical game and the first decides, so a rerun holding an expiry ends at
    // it and never at a later death (review item 7); a same-game tie resolves
    // to the death, whose game is never a row.
    let stop_kind = receipt.stop.as_deref();
    let watchdog_stop = matches!(stop_kind, Some("hang" | "watchdog_stop"));
    match (receipt.execution, expect.first_expired) {
        (0, None) if !watchdog_stop => {}
        (0, None) => return Err(invalid("execution 0 never stops on a watchdog expiry")),
        (1, Some(first)) => {
            let resolved = match halts.as_slice() {
                [] => !watchdog_stop,
                [halt] if watchdog_stop => {
                    observed > 0
                        && *halt == observed - 1
                        && stop_kind
                            == Some(if first.contains(halt) {
                                "hang"
                            } else {
                                "watchdog_stop"
                            })
                }
                // Several expiries, or an expiry beside another stop: the
                // rerun did not end at its first expiry.
                _ => false,
            };
            if !resolved {
                return Err(invalid(
                    "execution 1's watchdog expiry is not resolved by its stop record against execution 0's halts",
                ));
            }
        }
        _ => {
            return Err(invalid(
                "execution 1 is read with execution 0's halts, and execution 0 without",
            ))
        }
    }
    if let Some(kind) = &receipt.stop {
        let stop_path = exec_dir.join("stop.json");
        let stop_bytes = read_store_file(&stop_path)?;
        let stop: CalibrationStop = strict_from_slice(&stop_bytes)?;
        let placed = match kind.as_str() {
            "process_death" => stop.game >= observed && stop.game < PLANNED_GAMES,
            "hang" | "watchdog_stop" => observed > 0 && stop.game == observed - 1,
            "tripwire" => stop.game < observed && observed == PLANNED_GAMES,
            _ => false,
        };
        let ended = match kind.as_str() {
            "hang" | "watchdog_stop" => Ended::WatchdogStop,
            _ => Ended::Interrupted,
        };
        if stop.schema != STOP_SCHEMA
            || to_canonical_pretty_json(&stop)?.as_bytes() != stop_bytes.as_slice()
            || stop.namespace != CALIBRATION_NAMESPACE
            || stop.run != expect.run
            || stop.execution != expect.execution
            || stop.kind != *kind
            || stop.observed_games != observed
            || stop.firing.is_some() != (kind == "tripwire")
            || receipt.ended != ended
            || !placed
        {
            return Err(invalid(
                "stop.json does not belong to this execution's rows",
            ));
        }
    } else if receipt.ended != Ended::Complete || observed != PLANNED_GAMES {
        return Err(invalid(
            "an execution without a stop record plays every game",
        ));
    }
    // The pilot-path sidecar: the rows' own preselected sample.
    let sidecar_path = exec_dir.join("pilot_path.json");
    let sidecar_bytes = read_store_file(&sidecar_path)?;
    let sidecar: CalibrationPilotPath = strict_from_slice(&sidecar_bytes)?;
    let mut sampled = 0u64;
    for row in &rows {
        if mtg_kernel::cube_pod_runner_v1::is_pilot_sample_game(
            CALIBRATION_NAMESPACE,
            expect.run,
            0,
            u32::try_from(row.index)?,
            M5_PILOT_SAMPLE_DENOM,
        )? {
            sampled += 1;
        }
    }
    // Round A3 item 5: checked accumulation; an overflow disagrees.
    let chosen = sidecar
        .chosen_by_card
        .values()
        .try_fold(0u64, |sum, &count| sum.checked_add(count));
    if sidecar.schema != PILOT_PATH_SCHEMA_V1
        || to_canonical_pretty_json(&sidecar)?.as_bytes() != sidecar_bytes.as_slice()
        || sidecar.namespace != CALIBRATION_NAMESPACE
        || sidecar.run != expect.run
        || sidecar.pilot != *expect.pilot
        || sidecar.sample_denom != M5_PILOT_SAMPLE_DENOM
        || sidecar.total_games != observed
        || sidecar.sampled_games != sampled
        || chosen.and_then(|chosen| chosen.checked_add(sidecar.chosen_null))
            != Some(sidecar.sampled_decisions)
    {
        return Err(invalid("pilot_path.json disagrees with the rows"));
    }
    Ok(receipt)
}

/// Round A3 item 5: reads execution `execution` of the ring in `run_dir`
/// whole, as reporting does: execution 1 only after execution 0, read first,
/// completed with the watchdog halts that decide its rerun.
pub(crate) fn read_ring_execution(
    run_dir: &Path,
    run: &str,
    execution: u64,
    pilot: &PilotInfo,
    binary: &str,
) -> ResultBox<CalibrationExecution> {
    let expect = |execution, first_expired| ExecutionExpectation {
        run,
        execution,
        pilot,
        binary,
        first_expired,
    };
    let first = read_execution(&run_dir.join("exec-0"), &expect(0, None))?;
    match execution {
        0 => Ok(first),
        1 if first.ended == Ended::Complete && !first.watchdog_halts.is_empty() => read_execution(
            &run_dir.join("exec-1"),
            &expect(1, Some(&first.watchdog_halts)),
        ),
        1 => Err(format!(
            "{run}'s execution 1 follows only a complete execution 0 with a watchdog halt"
        )
        .into()),
        _ => Err(format!("{run} has no execution {execution} (never e >= 2)").into()),
    }
}

/// Read-only: refusals come before any write, and the lock is the plan's only
/// creation.
pub(crate) fn plan(
    args: &Args,
    inputs: &M5Inputs,
    admitted: &Admitted,
    lock: fs::File,
) -> ResultBox<CalibrationPlan> {
    let run = args.run.clone();
    calibration_run_number(&run).ok_or("the calibration run must be v<n>")?;
    // Refinement 4: hashed text never names this machine.
    refuse_host_text(admitted, &[admitted.machine_host.as_str()])?;
    let shared = SharedPins::read(inputs, admitted)?;
    // D11.2 item 5: Full mode on the Gate 2 census, bound before execution 0.
    let entry = unique(&admitted.entries, "m5_calibration", |e| {
        e["run"] == run.as_str()
    })?
    .ok_or_else(|| {
        external(
            "M5-MANIFEST.md",
            format!("it has no m5_calibration entry for {run}").into(),
        )
    })?;
    let full = TripwireMode::Full {
        baseline: shared.baseline.clone(),
    };
    if entry["tripwire"] != serde_json::to_value(&full)? {
        return Err(external(
            "M5-MANIFEST.md",
            format!("the m5_calibration entry for {run} must bind Full mode on the Gate 2 census")
                .into(),
        ));
    }
    // Round A2 finding 1 (ruling 2): the ring plays P1, which the binding
    // names by its seven-field pin and config digest.
    if entry["pilot"] != serde_json::to_value(&shared.pin)?
        || entry["config_sha256"] != shared.pilot_config_sha256.as_str()
    {
        return Err(external(
            "M5-MANIFEST.md",
            format!("the m5_calibration entry for {run} must bind P1's pin and config digest")
                .into(),
        ));
    }
    let dir = run_dir(&args.root, &run);
    let exec0 = dir.join("exec-0");
    let exec1 = dir.join("exec-1");
    let (execution, first_expired) = if !present(&exec0)? {
        (0, Vec::new())
    } else {
        // Round B2 (Neon finding 5): its receipt is probed only once exec-0
        // is a directory by its own metadata, alike on every platform.
        require_directory(&exec0)?;
        if !present(&exec0.join("execution.json"))? {
            return Err(format!(
                "{run}'s execution 0 has no receipt, so it was interrupted: the ring is void; the lead authorizes a fresh run with its own m5_calibration entry"
            )
            .into());
        }
        // Round A3 item 5: through the ring's one reader, whose twin reporting uses.
        let receipt = read_ring_execution(
            &dir,
            &run,
            0,
            &pilot_info(&shared.pin),
            &admitted.launcher_sha256,
        )?;
        if receipt.ended != Ended::Complete || receipt.watchdog_halts.is_empty() {
            return Err(format!(
                "{run}'s execution 0 is final ({:?}); only a watchdog halt allows a rerun",
                receipt.ended
            )
            .into());
        }
        if present(&exec1)? {
            return Err(format!(
                "{run} already ran its one watchdog rerun; a further attempt is a fresh run"
            )
            .into());
        }
        (1, receipt.watchdog_halts)
    };
    let ring = Ring::deal(&admitted.tables.pool, &run)?;
    // PR3: P1 plays only through its certified export, certified last so an
    // export problem never masks a refusal above.
    let binding = p1_export(inputs, admitted, shared.pilot_config.clone())?;
    if binding.is_none() {
        return Err(external(
            "P1's certified export",
            "m5-calibrate plays P1 only through it, and inputs give no pilot_export".into(),
        ));
    }
    Ok(CalibrationPlan {
        _lock: lock,
        exec_dir: dir.join(format!("exec-{execution}")),
        run,
        execution,
        first_expired,
        ring,
        pin: shared.pin.clone(),
        config: shared.pilot_config.clone(),
        evidence: shared.evidence.clone(),
        binary: admitted.launcher_sha256.clone(),
        p1: binding,
    })
}

/// The stage: admission, the read-only plan, then the ring. The receipt line is
/// the execution's `execution.json` value.
pub(crate) fn launch(
    args: &Args,
    pilots: &dyn PilotProvider,
    mut output: impl FnMut(Value) -> ResultBox<()>,
) -> ResultBox<bool> {
    let inputs: M5Inputs = crate::read_regular(&args.inputs)
        .map_err(Into::into)
        .and_then(|bytes| strict_json(&bytes))
        .map_err(|error| external("the M5 inputs file", error))?;
    calibration_run_number(&args.run).ok_or("the calibration run must be v<n>")?;
    let lock = take_lock(&args.root, &args.run)?;
    let admitted = admit(&inputs).map_err(|error| external("the M5 admitted inputs", error))?;
    let plan = plan(args, &inputs, &admitted, lock)?;
    let provider = M5Pilots {
        base: pilots,
        bound: plan.p1.clone(),
    };
    let pilot = provider.load_checkpoint(&plan.pin, &plan.config)?;
    let receipt = apply(
        &plan,
        &args.root,
        args.threads,
        &admitted.machine_host,
        pilot.as_ref(),
    )?;
    output(json!({"event":"exit","status":"calibrated","receipt":receipt}))?;
    Ok(receipt.ended == Ended::Complete
        && receipt.stop.is_none()
        && receipt.watchdog_halts.is_empty())
}

/// The run's OS lock, taken before admission.
fn take_lock(root: &Path, run: &str) -> ResultBox<fs::File> {
    let path = lock_path(root, run);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(store_io(&path))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => {
            Err(format!("another m5-calibrate of {run} is running").into())
        }
        Err(fs::TryLockError::Error(error)) => Err(store_io(&path)(error).into()),
    }
}

/// The census stop kind of an attempt's reduced end.
fn census_kind(end: &GameEnd) -> Option<String> {
    mtg_kernel::cube_b_census_v1::stop_kind(end)
}

/// The finalized prefix's lines, in logical order, ends reduced.
pub(crate) fn lines(
    plan_run: &str,
    execution: u64,
    ring: &Ring,
    prefix: &[&FinalizedRingGame],
) -> ResultBox<Vec<CalibrationLine>> {
    let mut out = Vec::with_capacity(prefix.len());
    for (index, (record, _, _)) in prefix.iter().enumerate() {
        let index = index as u64;
        let attempt = record
            .attempts
            .last()
            .ok_or("a finalized ring game has no attempt")?;
        let (matchup, deal, seat, matchup_decks, seat_decks) = part_b_position(index);
        let end = host_free_end_v1(&attempt.end);
        let completed = matches!(end, GameEnd::Natural { .. });
        let winner = match &end {
            GameEnd::Natural { winner_seat, .. } => *winner_seat,
            _ => None,
        };
        let score = completed.then_some(match winner {
            Some(0) => [1.0, 0.0],
            Some(_) => [0.0, 1.0],
            None => [0.5, 0.5],
        });
        let sorted = |deck: usize| {
            let mut ids = ring.decks[deck].deck.card_ids();
            ids.sort_unstable();
            ids
        };
        out.push(CalibrationLine {
            schema: LINE_SCHEMA.to_owned(),
            part: "B".to_owned(),
            run: plan_run.to_owned(),
            execution,
            index,
            matchup,
            matchup_decks,
            deal,
            seat,
            seat_decks,
            kinds: ["C".to_owned(), "C".to_owned()],
            colours: [
                ring.decks[seat_decks[0]].colour_letters(),
                ring.decks[seat_decks[1]].colour_letters(),
            ],
            game_seed: record.game_seed,
            env_seed: attempt.env_seed,
            episode: record.episode,
            decks: [sorted(seat_decks[0]), sorted(seat_decks[1])],
            stop_kind: census_kind(&end),
            end,
            completed,
            driver_decisions: attempt.decisions,
            physical_decisions: attempt.physical_decisions,
            policy_steps: attempt.policy_steps,
            last_action_source: attempt.last_action_source,
            recent_action_source: None,
            winner_player: winner,
            draw: completed && winner.is_none(),
            score,
            first_player_seat: attempt.first_player_seat,
            last_acting_seat: attempt.last_acting_seat,
            last_acting_arm: attempt.last_acting_arm.clone(),
        });
    }
    Ok(out)
}

#[derive(Serialize)]
struct DiagnosticLine<'a> {
    schema: &'static str,
    execution: u64,
    game: u32,
    attempt: u8,
    end: &'a GameEnd,
}

/// Round A4 item D (table (a)): how a ring execution ends, from its rows (the
/// finalized prefix's lines, in logical order), the game a process death
/// interrupted, if any, and execution 0's expired games. Execution 0 plays
/// through its expiries. The rerun (execution 1) stops at its first expiry,
/// and an expiry and a death are ordered by logical game: the first decides.
/// An expiry at game h before a death at game g > h ends the rerun at h (a
/// `hang` when execution 0 expired on h, else `watchdog_stop`), its rows cut
/// after h; the death decides when it comes first, and a same-game tie is
/// resolved to the death, its rows cut before g (a dying game never
/// finalizes, so a reader never sees the tie as a row). Returns the rows
/// kept, how the execution ended and its stop (kind and game); a firing is
/// decided after this, on a complete execution only.
pub(crate) fn ring_end(
    execution: u64,
    rows: &[CalibrationLine],
    death: Option<u64>,
    first_expired: &[u64],
) -> (usize, Ended, Option<(&'static str, u64)>) {
    let first_halt = if execution == 1 {
        rows.iter()
            .position(|row| row.stop_kind.as_deref() == Some(WATCHDOG_STOP_KIND))
    } else {
        None
    };
    let expiry = |halt: usize| {
        let game = halt as u64;
        let kind = if first_expired.contains(&game) {
            "hang"
        } else {
            "watchdog_stop"
        };
        (halt + 1, Ended::WatchdogStop, Some((kind, game)))
    };
    match (first_halt, death) {
        (Some(halt), Some(game)) if (halt as u64) < game => expiry(halt),
        (_, Some(game)) => (
            rows.len().min(usize::try_from(game).unwrap_or(usize::MAX)),
            Ended::Interrupted,
            Some(("process_death", game)),
        ),
        (Some(halt), None) => expiry(halt),
        (None, None) => (rows.len(), Ended::Complete, None),
    }
}

/// Plays the ring and writes the execution (apply: the only step that writes).
pub(crate) fn apply(
    plan: &CalibrationPlan,
    root: &Path,
    threads: usize,
    host: &str,
    pilot: &(dyn GamePilot + Sync),
) -> ResultBox<CalibrationExecution> {
    refuse_by_name_storage([pilot.hand_rule()])?;
    let decks: Vec<_> = plan
        .ring
        .decks
        .iter()
        .map(|dealt| dealt.deck.clone())
        .collect();
    mtg_kernel::cube_training_driver_v1::create_store_directory_durably(root, &plan.exec_dir)?;
    let outcome = execute_ring_games(
        CALIBRATION_NAMESPACE,
        &plan.run,
        &plan.ring.games,
        &decks,
        pilot,
        threads,
        host,
        plan.execution == 1,
        M5_PILOT_SAMPLE_DENOM,
        None,
    )?;
    // The longest contiguous prefix of finalized games, in logical order.
    let mut prefix: Vec<&FinalizedRingGame> =
        outcome.finalized.iter().map_while(Option::as_ref).collect();
    let mut lines = lines(&plan.run, plan.execution, &plan.ring, &prefix)?;
    let first_halt = if plan.execution == 1 {
        lines
            .iter()
            .position(|line| line.stop_kind.as_deref() == Some(WATCHDOG_STOP_KIND))
    } else {
        None
    };
    if outcome.process_death.is_none() && outcome.first_watchdog_stop != first_halt {
        return Err("the ring's first expiry differs from its finalized games'".into());
    }
    let death = outcome
        .process_death
        .as_ref()
        .map(|(game, _)| u64::from(*game));
    let (kept, ended, decided) = ring_end(plan.execution, &lines, death, &plan.first_expired);
    prefix.truncate(kept);
    lines.truncate(kept);
    let observed = prefix.len() as u64;
    let watchdog_halts: Vec<u64> = lines
        .iter()
        .filter(|line| line.stop_kind.as_deref() == Some(WATCHDOG_STOP_KIND))
        .map(|line| line.index)
        .collect();
    let mut stop = decided.map(|(kind, game)| (kind, game, None));
    // Item 4: a standing execution's Full-mode window, after its games end.
    if stop.is_none() && watchdog_halts.is_empty() {
        let mut window = ReadWindow::full(&plan.evidence, PLANNED_GAMES)?;
        for (record, _, _) in &prefix {
            let mut cards = Vec::new();
            for &deck in &record.decks {
                cards.extend(plan.ring.decks[deck as usize].deck.card_ids());
            }
            window.add_game(
                cards,
                record
                    .attempts
                    .iter()
                    .filter(|attempt| attempt.halted)
                    .map(|attempt| (&attempt.end, attempt.last_action_source)),
            )?;
        }
        if let Some(firing) = window.firing() {
            stop = Some(("tripwire", firing.game, Some(firing.firing)));
        }
    }
    // A firing voids the ring, which ends "interrupted" like a dose execution
    // (item 4); its games were all played.
    let ended = if stop
        .as_ref()
        .is_some_and(|(kind, _, _)| *kind == "tripwire")
    {
        Ended::Interrupted
    } else {
        ended
    };
    let exec_dir = &plan.exec_dir;
    // #1161: optional unhashed diagnostics first; a failure keeps the outcome.
    let mut diagnostics = String::new();
    for (record, _, _) in &prefix {
        for attempt in &record.attempts {
            if host_free_end_v1(&attempt.end) != attempt.end {
                diagnostics.push_str(&to_canonical_compact_json(&DiagnosticLine {
                    schema: DIAGNOSTICS_SCHEMA,
                    execution: plan.execution,
                    game: record.game,
                    attempt: attempt.attempt,
                    end: &attempt.end,
                })?);
                diagnostics.push('\n');
            }
        }
    }
    if !diagnostics.is_empty() {
        let _ = write_new(&exec_dir.join("diagnostics.jsonl"), diagnostics.as_bytes());
    }
    let mut files = BTreeMap::new();
    let mut games_text = String::new();
    for line in &lines {
        games_text.push_str(&to_canonical_compact_json(line)?);
        games_text.push('\n');
    }
    write_new(&exec_dir.join("games.jsonl"), games_text.as_bytes())?;
    files.insert("games.jsonl".to_owned(), sha256_hex(games_text.as_bytes()));
    let mut timing = String::new();
    for (_, timings, _) in &prefix {
        for entry in timings.iter() {
            timing.push_str(&to_canonical_compact_json::<AttemptTiming>(entry)?);
            timing.push('\n');
        }
    }
    write_new(&exec_dir.join("timing.jsonl"), timing.as_bytes())?;
    let pilot_path = pilot_path_text(&plan.run, &plan.pin, &prefix)?;
    write_new(&exec_dir.join("pilot_path.json"), pilot_path.as_bytes())?;
    files.insert(
        "pilot_path.json".to_owned(),
        sha256_hex(pilot_path.as_bytes()),
    );
    if let Some((kind, game, firing)) = &stop {
        let record = CalibrationStop {
            schema: STOP_SCHEMA.to_owned(),
            namespace: CALIBRATION_NAMESPACE.to_owned(),
            run: plan.run.clone(),
            execution: plan.execution,
            kind: (*kind).to_owned(),
            game: *game,
            observed_games: observed,
            firing: firing.clone(),
        };
        let text = to_canonical_pretty_json(&record)?;
        write_new(&exec_dir.join("stop.json"), text.as_bytes())?;
        files.insert("stop.json".to_owned(), sha256_hex(text.as_bytes()));
        match &outcome.process_death {
            // #1161 finding 5: the worker's exit text only in the unhashed
            // sidecar, and only beside the death that decided (round A4 item D).
            Some((_, exit)) if *kind == "process_death" => {
                let _ = write_new(&exec_dir.join("stop.error.txt"), exit.as_bytes());
            }
            _ => {}
        }
    }
    let stop_kind = stop.as_ref().map(|(kind, _, _)| (*kind).to_owned());
    let watchdog =
        watchdog_disposition(plan.execution, ended, stop_kind.as_deref(), &watchdog_halts);
    let receipt = CalibrationExecution {
        schema: EXECUTION_SCHEMA.to_owned(),
        namespace: CALIBRATION_NAMESPACE.to_owned(),
        run: plan.run.clone(),
        execution: plan.execution,
        planned_games: PLANNED_GAMES,
        observed_games: observed,
        ended,
        stop: stop_kind,
        watchdog_halts,
        watchdog: watchdog.to_owned(),
        binary: plan.binary.clone(),
        pilot: pilot_info(&plan.pin),
        files,
    };
    mtg_kernel::cube_training_driver_v1::sync_store_directory(exec_dir)?;
    // Round A2 finding 9: staged, then linked under its final name.
    mtg_kernel::cube_read_plan_v1::publish_receipt_atomically(
        &exec_dir.join("execution.json"),
        to_canonical_pretty_json(&receipt)?.as_bytes(),
    )?;
    Ok(receipt)
}

/// The ring's pilot-path sidecar from exactly its finalized prefix.
fn pilot_path_text(run: &str, pin: &PilotPin, prefix: &[&FinalizedRingGame]) -> ResultBox<String> {
    let mut sample = PodPilotSample::default();
    for (_, _, contribution) in prefix {
        sample.add_game(contribution.as_ref());
    }
    let keyed = |map: &BTreeMap<u16, u64>| -> BTreeMap<String, u64> {
        map.iter()
            .map(|(card, count)| (card.to_string(), *count))
            .collect()
    };
    let sidecar = CalibrationPilotPath {
        schema: PILOT_PATH_SCHEMA_V1.to_owned(),
        namespace: CALIBRATION_NAMESPACE.to_owned(),
        run: run.to_owned(),
        segment: None,
        update: None,
        pilot: pilot_info(pin),
        sample_denom: M5_PILOT_SAMPLE_DENOM,
        total_games: sample.total_games,
        sampled_games: sample.sampled_games,
        sampled_attempts: sample.sampled_attempts,
        sampled_decisions: sample.counts.decisions,
        sampled_refused_decisions: sample.counts.refused_decisions,
        offered_decisions_null: sample.counts.offered_decisions_null,
        offered_actions_null: sample.counts.offered_actions_null,
        chosen_null: sample.counts.chosen_null,
        offered_decisions_by_card: keyed(&sample.counts.offered_decisions_by_card),
        offered_actions_by_card: keyed(&sample.counts.offered_actions_by_card),
        chosen_by_card: keyed(&sample.counts.chosen_by_card),
    };
    Ok(to_canonical_pretty_json(&sidecar)?)
}

/// Creates `path` new, writes and syncs it.
fn write_new(path: &Path, bytes: &[u8]) -> ResultBox<()> {
    let mut file = fs::File::create_new(path).map_err(store_io(path))?;
    std::io::Write::write_all(&mut file, bytes)
        .and_then(|()| file.sync_all())
        .map_err(store_io(path))?;
    Ok(())
}
