//! Private hand-rule evidence for one client Swiss round. The pilot and the
//! completion hook share this ledger only for the duration of that dispatch.
use crate::cube_draft_v1::{
    drive_client_swiss_attempt_v2, game_seed, CubeDealtResetV2, Deck, GameCaps, GameEnd, SEATS,
};
use crate::cube_pod_runner_v1::client_swiss::{SwissRound, SwissTable};
use crate::cube_pod_runner_v1::{
    attempt_seeds, is_halted, is_watchdog_end, pod_play_seed, stop_kind, AttemptRecord,
    PodGameRecord, A2_GAME_CAPS, ATTEMPT_PROCESS_DEATH, ATTEMPT_WORKER_IO, CLIENT_NAMESPACE,
    TRAINING_MAX_REPLAYS,
};
use crate::cube_seat_v1::{AttemptOutcome, AttemptSpec, GamePilot, HandRule};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;

const MISSING: &str = "Missing or mismatched Swiss bot attempt evidence.";
const INVALID: &str = "Invalid private Swiss bot game.";

struct Played {
    reset: CubeDealtResetV2,
    outcome: AttemptOutcome,
}

impl Played {
    fn matches(&self, row: &AttemptRecord) -> bool {
        let result = &self.outcome;
        if !row.v3 || row.decisions != result.decisions {
            return false;
        }
        // The in-process watchdog can replace a returned end and clear its
        // attribution. It cannot establish a reset or turn a halt into a win.
        if is_watchdog_end(&row.end) {
            return row.first_player_seat.is_none()
                && row.last_acting_seat.is_none()
                && row.last_acting_arm.is_none()
                && row.last_action_source.is_none()
                && row.physical_decisions.is_none()
                && row.policy_steps.is_none();
        }
        row.end == result.end
            && row.physical_decisions == result.physical_decisions
            && row.policy_steps == result.policy_steps
            && row.last_action_source == result.last_action_source
            && row.first_player_seat.map(usize::from) == result.first_player_seat
            && row.last_acting_seat.map(usize::from) == result.last_acting_seat
            && row.last_acting_arm.as_deref() == result.last_acting_seat.map(|_| "bot")
    }
}

type Pending = BTreeMap<u64, Vec<Played>>;

pub(super) struct RoundPilot<'a> {
    plan: Plan<'a>,
    decks: &'a [Deck; SEATS],
    // One slot per scheduled bot episode. Removing a slot consumes it once.
    // None latches an invalid pilot call, even if a later retry succeeds.
    pending: Mutex<Option<Pending>>,
}

impl<'a> RoundPilot<'a> {
    pub(super) fn new(
        run: &'a str,
        pod_index: u64,
        human_chair: usize,
        round: &'a SwissRound,
        decks: &'a [Deck; SEATS],
    ) -> Self {
        let plan = Plan {
            run,
            pod_index,
            human_chair,
            round,
        };
        let pending = plan
            .bots()
            .map(|table| (u64::from(table.game), Vec::new()))
            .collect();
        Self {
            plan,
            decks,
            pending: Mutex::new(Some(pending)),
        }
    }

    pub(super) fn round_payload(&self) -> Value {
        self.plan.round_payload(Required::ByNameV2)
    }

    fn observe(&self, spec: &AttemptSpec<'_>, caps: &GameCaps, played: Played) {
        let Ok(mut pending) = self.pending.lock() else {
            return;
        };
        let slot = pending
            .as_mut()
            .and_then(|games| games.get_mut(&spec.episode));
        if let (Some(attempts), Some(table)) = (slot, self.plan.bot(spec.episode)) {
            // AttemptSpec has no retry number. Require a unique match to the
            // actual streams, in sequence for this table alone.
            let mut matching = (0..=TRAINING_MAX_REPLAYS).filter(|&index| {
                let (_, env, action) = attempt_seeds(table.game_seed, index);
                (env, action) == (spec.env_seed, spec.action_seed)
            });
            if *caps == A2_GAME_CAPS
                && spec.seats == table.chairs
                && (0..2).all(|i| std::ptr::eq(spec.decks[i], &self.decks[table.chairs[i]]))
                && matching.next().map(usize::from) == Some(attempts.len())
                && matching.next().is_none()
            {
                attempts.push(played);
                return;
            }
        }
        *pending = None;
    }

    pub(super) fn game_payload(&self, game: &PodGameRecord) -> Result<Value, String> {
        let table = self.plan.bot(game.episode).ok_or(MISSING)?;
        let played = self
            .pending
            .lock()
            .map_err(|_| MISSING)?
            .as_mut()
            .and_then(|games| games.remove(&game.episode))
            .ok_or(MISSING)?;
        if played.len() != game.attempts.len() {
            return Err(MISSING.into());
        }
        let mut receipts = Vec::with_capacity(played.len());
        for (actual, row) in played.iter().zip(&game.attempts) {
            if !actual.matches(row) {
                return Err(MISSING.into());
            }
            receipts.push(receipt(
                table,
                row.attempt,
                actual.reset,
                row.decisions,
                &row.end,
            ));
        }
        let mut payload = json!(game);
        payload["bot_hand_evidence"] = self.plan.evidence(table, receipts);
        self.plan.check_game(&payload, Required::ByNameV2)?;
        Ok(payload)
    }

    pub(super) fn finish(&self) -> Result<(), String> {
        let pending = self.pending.lock().map_err(|_| MISSING)?;
        if pending.as_ref().is_some_and(BTreeMap::is_empty) {
            Ok(())
        } else {
            Err(MISSING.into())
        }
    }
}

impl GamePilot for RoundPilot<'_> {
    fn hand_rule(&self) -> HandRule {
        HandRule::ByNameV2
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let (outcome, reset) = drive_client_swiss_attempt_v2(spec, caps);
        self.observe(
            spec,
            caps,
            Played {
                reset,
                outcome: outcome.clone(),
            },
        );
        outcome
    }
}

// The caller selects the generation. Absent evidence never selects history.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Required {
    ByNameV2,
    #[cfg(test)]
    HistoricalHumanOnly,
    #[cfg(test)]
    HistoricalCopies,
}

struct Plan<'a> {
    run: &'a str,
    pod_index: u64,
    human_chair: usize,
    round: &'a SwissRound,
}

impl Plan<'_> {
    fn bots(&self) -> impl Iterator<Item = &SwissTable> {
        let human = self.human_chair;
        self.round
            .tables
            .iter()
            .filter(move |table| !table.chairs.contains(&human))
    }

    fn bot(&self, episode: u64) -> Option<&SwissTable> {
        self.bots().find(|table| u64::from(table.game) == episode)
    }

    fn binding(&self) -> Value {
        json!({
            "generation": "swiss_bot_hands_v1",
            "namespace": CLIENT_NAMESPACE,
            "run": self.run,
            "pod_index": self.pod_index,
            "human_chair": self.human_chair,
            "round": self.round.round,
        })
    }

    fn round_payload(&self, required: Required) -> Value {
        let mut payload = json!(self.round);
        if required == Required::ByNameV2 {
            payload["bot_hand_intent"] = json!({
                "binding": self.binding(),
                "hand_knowledge_by_name_v2": true,
                "hand_departures_by_name_v1": false,
            });
        }
        payload
    }

    fn evidence(&self, table: &SwissTable, receipts: Vec<Value>) -> Value {
        json!({
            "binding": self.binding(),
            "game": table.game,
            "episode": table.game,
            "chairs": table.chairs,
            "decks": table.chairs,
            "game_seed": table.game_seed,
            "attempts": receipts,
        })
    }

    // A complete halt ledger is journalable. Only a natural last attempt
    // returns true. The runner alone scores and decides whether to advance.
    fn check_game(&self, payload: &Value, required: Required) -> Result<bool, String> {
        let episode = payload["episode"].as_u64().ok_or(INVALID)?;
        let table = self.bot(episode).ok_or(INVALID)?;
        let pod = pod_play_seed(CLIENT_NAMESPACE, self.run, self.pod_index).map_err(|_| INVALID)?;
        if table.game_seed != game_seed(pod, table.game as usize) {
            return Err(INVALID.into());
        }
        let rows = payload["attempts"].as_array().ok_or(INVALID)?;
        if rows.is_empty() || rows.len() > usize::from(TRAINING_MAX_REPLAYS) + 1 {
            return Err(INVALID.into());
        }
        let mut receipts = Vec::with_capacity(rows.len());
        let mut scores = Value::Null;
        for (i, row) in rows.iter().enumerate() {
            check_attempt_fields(row, table)?;
            let index = i as u8;
            let (deal, env, action) = attempt_seeds(table.game_seed, index);
            let end: GameEnd = serde_json::from_value(row["end"].clone()).map_err(|_| INVALID)?;
            let decisions = row["decisions"].as_u64().ok_or(INVALID)?;
            let last = i + 1 == rows.len();
            let stopped =
                !is_halted(&end) || is_watchdog_end(&end) || index == TRAINING_MAX_REPLAYS;
            if decisions > A2_GAME_CAPS.max_decisions
                || row["attempt"] != index
                || row["deal_seed"] != deal
                || row["env_seed"] != env
                || row["action_seed"] != action
                || row["end"] != json!(end)
                || row["halted"] != is_halted(&end)
                || row.get("stop_kind") != Some(&json!(stop_kind(&end)))
                || last != stopped
                || matches!(&end, GameEnd::SessionError { code, .. }
                    if matches!(code.as_str(), ATTEMPT_PROCESS_DEATH | ATTEMPT_WORKER_IO))
            {
                return Err(INVALID.into());
            }
            if required == Required::ByNameV2 {
                let entry = &payload["bot_hand_evidence"]["attempts"][i];
                let reset = check_reset(entry, row, &end, decisions, table.chairs[0])?;
                receipts.push(receipt(table, index, reset, decisions, &end));
            }
            if let GameEnd::Natural { winner_seat, .. } = end {
                scores = match winner_seat {
                    None => json!([0, 0]),
                    Some(seat) if seat == table.chairs[0] => json!([1, -1]),
                    Some(seat) if seat == table.chairs[1] => json!([-1, 1]),
                    Some(_) => return Err(INVALID.into()),
                };
            }
        }
        let mut expected = json!({
            "game": table.game, "group": self.round.round, "role": "reference",
            "pairing": null, "decks": table.chairs, "chairs": table.chairs,
            "seat_rule": "schedule", "game_seed": table.game_seed, "episode": table.game,
            "attempts": rows, "scores": scores,
        });
        if required == Required::ByNameV2 {
            expected["bot_hand_evidence"] = self.evidence(table, receipts);
        }
        if *payload != expected {
            return Err(INVALID.into());
        }
        Ok(!scores.is_null())
    }
}

// Keep the existing v3 attempt object intact. Unknown markers tucked into a
// legacy attempt must not be silently interpreted as an old journal.
fn check_attempt_fields(row: &Value, table: &SwissTable) -> Result<(), String> {
    let keys = [
        "attempt",
        "deal_seed",
        "env_seed",
        "action_seed",
        "decisions",
        "physical_decisions",
        "policy_steps",
        "end",
        "halted",
        "stop_kind",
        "last_action_source",
        "first_player_seat",
        "last_acting_seat",
        "last_acting_arm",
    ];
    let fields = row.as_object().ok_or(INVALID)?;
    let first = &row["first_player_seat"];
    let last = &row["last_acting_seat"];
    if fields.len() != keys.len()
        || !keys.iter().all(|key| fields.contains_key(*key))
        || (!first.is_null() && *first != table.chairs[0])
        || (!last.is_null() && !table.chairs.iter().any(|&chair| *last == chair))
        || (last.is_null() && !row["last_acting_arm"].is_null())
        || (!last.is_null() && (row["last_acting_arm"] != "bot" || row["decisions"] == 0))
        || ["physical_decisions", "policy_steps", "last_action_source"]
            .iter()
            .any(|&key| !row[key].is_null() && !row[key].is_u64())
    {
        return Err(INVALID.into());
    }
    Ok(())
}

fn receipt(
    table: &SwissTable,
    attempt: u8,
    reset: CubeDealtResetV2,
    decisions: u64,
    end: &GameEnd,
) -> Value {
    let (deal, env, action) = attempt_seeds(table.game_seed, attempt);
    let applied = match reset {
        CubeDealtResetV2::ConfirmedByNameV2 => json!({
            "status": "confirmed_by_name_v2",
            "hand_knowledge_by_name_v2": true, "hand_departures_by_name_v1": false,
        }),
        CubeDealtResetV2::OpeningWorkBound => json!({
            "status": "opening_work_bound",
            "hand_knowledge_by_name_v2": false, "hand_departures_by_name_v1": false,
        }),
        CubeDealtResetV2::Unconfirmed => json!({"status": "unconfirmed"}),
    };
    json!({
        "attempt": attempt, "deal_seed": deal, "env_seed": env, "action_seed": action,
        "reset": applied, "decisions": decisions, "end": end,
    })
}

fn check_reset(
    entry: &Value,
    row: &Value,
    end: &GameEnd,
    decisions: u64,
    first: usize,
) -> Result<CubeDealtResetV2, String> {
    let seat = row.get("first_player_seat").ok_or(INVALID)?;
    let watchdog = is_watchdog_end(end);
    // The client pilot never reports a watchdog itself. The runner masks
    // these fields on a stall. A caught panic retains the first seat if
    // the typed reset returned successfully, even before a single decision.
    if watchdog
        && [
            "first_player_seat",
            "last_acting_seat",
            "last_acting_arm",
            "last_action_source",
            "physical_decisions",
            "policy_steps",
        ]
        .iter()
        .any(|&key| !row[key].is_null())
    {
        return Err(INVALID.into());
    }
    let bound = matches!(end, GameEnd::Terminal { code, classification, reason }
        if code == "fail_closed" && classification == "halted"
            && reason.starts_with("engine_halted:StepBoundExceeded:source:"));
    let failure = matches!(end, GameEnd::SessionError { .. } | GameEnd::Panic { .. });
    let status = match entry["reset"]["status"].as_str() {
        Some("confirmed_by_name_v2") if *seat == first || watchdog => {
            CubeDealtResetV2::ConfirmedByNameV2
        }
        Some("opening_work_bound") if decisions == 0 && (watchdog || (*seat == first && bound)) => {
            CubeDealtResetV2::OpeningWorkBound
        }
        Some("unconfirmed") if decisions == 0 && seat.is_null() && (watchdog || failure) => {
            CubeDealtResetV2::Unconfirmed
        }
        _ => return Err(MISSING.into()),
    };
    Ok(status)
}

#[cfg(test)]
#[path = "bot_hand_tests.rs"]
mod tests;

#[cfg(test)]
pub(super) use tests::check_stand_in;

#[cfg(test)]
#[path = "island_tests.rs"]
mod island_tests;
