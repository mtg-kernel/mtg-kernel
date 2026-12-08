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
    execute_ring_games, AttemptTiming, FinalizedRingGame, PilotInfo, PilotKind, PodPilotSample,
    RingGame, PILOT_PATH_SCHEMA_V1,
};
use mtg_kernel::cube_read_plan_v1::{
    sha256_hex, to_canonical_compact_json, to_canonical_pretty_json,
};
use mtg_kernel::cube_seat_v1::GamePilot;
use mtg_kernel::cube_training_driver_v1::{
    host_free_end_v1, strict_from_slice, CensusEvidence, PilotPin, PilotProvider, ReadWindow,
    TrainingDriverError, TripwireFiring, TripwireMode, M5_PILOT_SAMPLE_DENOM,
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

/// Reads and checks an earlier execution's receipt: strict, canonical, and
/// every pinned file matching its digest.
pub(crate) fn read_execution(exec_dir: &Path) -> ResultBox<CalibrationExecution> {
    let path = exec_dir.join("execution.json");
    let bytes = fs::read(&path).map_err(store_io(&path))?;
    let receipt: CalibrationExecution = strict_from_slice(&bytes)?;
    if receipt.schema != EXECUTION_SCHEMA
        || to_canonical_pretty_json(&receipt)?.as_bytes() != bytes.as_slice()
    {
        return Err(format!("{} is not a calibration receipt", path.display()).into());
    }
    for (name, digest) in &receipt.files {
        let file = exec_dir.join(name);
        if sha256_hex(&fs::read(&file).map_err(store_io(&file))?) != *digest {
            return Err(format!("{} differs from its receipt", file.display()).into());
        }
    }
    Ok(receipt)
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
    let dir = run_dir(&args.root, &run);
    let exec0 = dir.join("exec-0");
    let exec1 = dir.join("exec-1");
    let (execution, first_expired) = if !present(&exec0)? {
        (0, Vec::new())
    } else {
        if !present(&exec0.join("execution.json"))? {
            return Err(format!(
                "{run}'s execution 0 has no receipt, so it was interrupted: the ring is void; the lead authorizes a fresh run with its own m5_calibration entry"
            )
            .into());
        }
        let receipt = read_execution(&exec0)?;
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
    let inputs: M5Inputs = fs::read(&args.inputs)
        .map_err(Into::into)
        .and_then(|bytes| strict_json(&bytes))
        .map_err(|error| external("the M5 inputs file", error))?;
    calibration_run_number(&args.run).ok_or("the calibration run must be v<n>")?;
    let lock = take_lock(&args.root, &args.run)?;
    let admitted = admit(&inputs).map_err(|error| external("the M5 admitted inputs", error))?;
    let plan = plan(args, &inputs, &admitted, lock)?;
    let provider = M5Pilots {
        base: pilots,
        p1: plan.p1.clone(),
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

/// Plays the ring and writes the execution (apply: the only step that writes).
pub(crate) fn apply(
    plan: &CalibrationPlan,
    root: &Path,
    threads: usize,
    host: &str,
    pilot: &(dyn GamePilot + Sync),
) -> ResultBox<CalibrationExecution> {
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
    let prefix: Vec<&FinalizedRingGame> =
        outcome.finalized.iter().map_while(Option::as_ref).collect();
    let observed = prefix.len() as u64;
    let lines = lines(&plan.run, plan.execution, &plan.ring, &prefix)?;
    let watchdog_halts: Vec<u64> = lines
        .iter()
        .filter(|line| line.stop_kind.as_deref() == Some(WATCHDOG_STOP_KIND))
        .map(|line| line.index)
        .collect();
    let (ended, mut stop) = if let Some((game, _)) = &outcome.process_death {
        (
            Ended::Interrupted,
            Some(("process_death", u64::from(*game), None)),
        )
    } else if let Some(expired) = outcome.first_watchdog_stop {
        let game = expired as u64;
        let kind = if plan.first_expired.contains(&game) {
            "hang"
        } else {
            "watchdog_stop"
        };
        (Ended::WatchdogStop, Some((kind, game, None)))
    } else {
        (Ended::Complete, None)
    };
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
        if let Some((_, exit)) = &outcome.process_death {
            // #1161 finding 5: the worker's exit text only in the unhashed sidecar.
            let _ = write_new(&exec_dir.join("stop.error.txt"), exit.as_bytes());
        }
    }
    let receipt = CalibrationExecution {
        schema: EXECUTION_SCHEMA.to_owned(),
        namespace: CALIBRATION_NAMESPACE.to_owned(),
        run: plan.run.clone(),
        execution: plan.execution,
        planned_games: PLANNED_GAMES,
        observed_games: observed,
        ended,
        stop: stop.as_ref().map(|(kind, _, _)| (*kind).to_owned()),
        watchdog_halts,
        binary: plan.binary.clone(),
        pilot: pilot_info(&plan.pin),
        files,
    };
    mtg_kernel::cube_training_driver_v1::sync_store_directory(exec_dir)?;
    write_new(
        &exec_dir.join("execution.json"),
        to_canonical_pretty_json(&receipt)?.as_bytes(),
    )?;
    mtg_kernel::cube_training_driver_v1::sync_store_directory(exec_dir)?;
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
