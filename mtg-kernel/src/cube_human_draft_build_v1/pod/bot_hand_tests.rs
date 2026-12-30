use super::*;
use crate::card_def::card_id_by_name;
use crate::cube_pod_runner_v1::client_swiss::{
    ClientSwiss, CLIENT_SWISS_ROUNDS, CLIENT_SWISS_TABLES,
};
use crate::cube_pod_runner_v1::{pod_draft_seed, watchdog_game_end};
use crate::cube_seat_v1::TypedUniformPilot;
use crate::rl::parse_strict_json_value;

fn decks() -> [Deck; SEATS] {
    std::array::from_fn(|_| {
        let mut deck = Deck::default();
        deck.push(card_id_by_name("Island").unwrap(), 40);
        deck
    })
}

fn first_round() -> SwissRound {
    ClientSwiss::new("fixture", 1, 0)
        .unwrap()
        .next_round()
        .unwrap()
        .unwrap()
}

fn spec<'a>(decks: &'a [Deck; SEATS], table: SwissTable, index: u8) -> AttemptSpec<'a> {
    let (_, env_seed, action_seed) = attempt_seeds(table.game_seed, index);
    AttemptSpec {
        decks: table.chairs.map(|chair| &decks[chair]),
        seats: table.chairs,
        episode: u64::from(table.game),
        env_seed,
        action_seed,
    }
}

#[test]
fn issue1342_swiss_typed_attempt_preserves_chairs_streams_and_tallies() {
    let mut decks = decks();
    let table = first_round().tables[3];
    assert!(table.chairs.iter().all(|&chair| chair > 1));
    let attempt = spec(&decks, table, 2);
    for caps in [
        A2_GAME_CAPS,
        GameCaps {
            max_decisions: 0,
            ..A2_GAME_CAPS
        },
        GameCaps {
            max_physical_decisions: 0,
            ..A2_GAME_CAPS
        },
    ] {
        let (actual, reset) = drive_client_swiss_attempt_v2(&attempt, &caps);
        assert_eq!(actual, TypedUniformPilot.play(&attempt, &caps));
        assert_eq!(reset, CubeDealtResetV2::ConfirmedByNameV2);
        assert_eq!(actual.first_player_seat, Some(table.chairs[0]));
        if actual.decisions == 0 {
            assert_eq!(actual.last_acting_seat, None);
        }
    }
    crate::step_bound_v1::with_bound_v1(0, || {
        let (actual, reset) = drive_client_swiss_attempt_v2(&attempt, &A2_GAME_CAPS);
        assert_eq!(actual, TypedUniformPilot.play(&attempt, &A2_GAME_CAPS));
        assert_eq!(reset, CubeDealtResetV2::OpeningWorkBound);
        assert!(matches!(actual.end, GameEnd::Terminal { .. }));
        assert_eq!(actual.decisions, 0);
    });
    decks[table.chairs[1]].entries[0].count = 39;
    let bad = spec(&decks, table, 3);
    let (actual, reset) = drive_client_swiss_attempt_v2(&bad, &A2_GAME_CAPS);
    assert_eq!(actual, TypedUniformPilot.play(&bad, &A2_GAME_CAPS));
    assert_eq!(reset, CubeDealtResetV2::Unconfirmed);
    assert!(matches!(actual.end, GameEnd::SessionError { .. }));
    assert_eq!(actual.first_player_seat, None);
}

// Let the real Swiss runner order retries and build the v3 terminal records.
// Force different first-attempt stops, then play the actual typed retry.
struct Retry<'a>(&'a RoundPilot<'a>);

impl GamePilot for Retry<'_> {
    fn hand_rule(&self) -> HandRule {
        self.0.hand_rule()
    }

    fn play(&self, spec: &AttemptSpec<'_>, caps: &GameCaps) -> AttemptOutcome {
        let table = self.0.plan.bot(spec.episode).unwrap();
        if spec.env_seed != attempt_seeds(table.game_seed, 0).1 {
            assert_eq!(spec.env_seed, attempt_seeds(table.game_seed, 1).1);
            return self.0.play(spec, caps);
        }
        if table.game == 3 {
            return crate::step_bound_v1::with_bound_v1(0, || self.0.play(spec, caps));
        }
        let before = table.game == 1;
        let outcome = AttemptOutcome {
            decisions: 0,
            physical_decisions: None,
            policy_steps: None,
            end: if before {
                GameEnd::SessionError {
                    code: "unsupported_deck".into(),
                    message: "fixture".into(),
                }
            } else {
                GameEnd::Panic {
                    message: "after reset".into(),
                }
            },
            last_action_source: None,
            first_player_seat: (!before).then_some(spec.seats[0]),
            last_acting_seat: None,
            pilot_sample: None,
        };
        self.0.observe(
            spec,
            caps,
            Played {
                outcome: outcome.clone(),
                reset: if before {
                    CubeDealtResetV2::Unconfirmed
                } else {
                    CubeDealtResetV2::ConfirmedByNameV2
                },
            },
        );
        outcome
    }
}

#[test]
fn issue1342_swiss_retries_join_once_even_with_reversed_finishes() {
    let round = first_round();
    let decks = decks();
    let pilot = RoundPilot::new("fixture", 1, 0, &round, &decks);
    let mut swiss = ClientSwiss::new("fixture", 1, 0).unwrap();
    let games = swiss
        .play_bot_tables(&round, &decks, &Retry(&pilot), &|_, _| Ok(()))
        .unwrap();
    assert_eq!(games.len(), 3);
    let mut payloads = Vec::new();
    for game in games.iter().rev() {
        assert!(pilot.finish().is_err());
        let payload = pilot.game_payload(game).unwrap();
        assert!(pilot.game_payload(game).is_err());
        assert!(pilot.plan.check_game(&payload, Required::ByNameV2).unwrap());
        assert_eq!(payload["attempts"], json!(game.attempts));
        assert_eq!(payload["scores"], json!(game.scores));
        let receipts = payload["bot_hand_evidence"]["attempts"].as_array().unwrap();
        assert_eq!(receipts.len(), 2);
        let expected = match game.game {
            1 => "unconfirmed",
            2 => "confirmed_by_name_v2",
            3 => "opening_work_bound",
            _ => unreachable!(),
        };
        assert_eq!(receipts[0]["reset"]["status"], expected);
        assert!(game.attempts[0].halted);
        assert_eq!(receipts[1]["reset"]["status"], "confirmed_by_name_v2");
        assert!(!game.attempts[1].halted);
        let (deal, env, action) = attempt_seeds(game.game_seed, 1);
        assert_eq!(receipts[1]["deal_seed"], deal);
        assert_eq!(receipts[1]["env_seed"], env);
        assert_eq!(receipts[1]["action_seed"], action);
        payloads.push(payload);
    }
    pilot.finish().unwrap();
    let valid = &payloads[2];
    let mut stripped = valid.clone();
    stripped
        .as_object_mut()
        .unwrap()
        .remove("bot_hand_evidence");
    for old in [Required::HistoricalHumanOnly, Required::HistoricalCopies] {
        assert!(pilot.plan.check_game(valid, old).is_err());
        assert!(pilot.plan.check_game(&stripped, old).unwrap());
    }
    assert!(pilot
        .plan
        .check_game(&stripped, Required::ByNameV2)
        .is_err());
    let rejects = |game: Value| assert!(pilot.plan.check_game(&game, Required::ByNameV2).is_err());
    for (path, bad) in [
        ("/episode", json!(99)),
        ("/game_seed", json!(0)),
        ("/group", json!(1)),
        ("/decks/0", json!(0)),
        ("/chairs/1", json!(0)),
        ("/scores", Value::Null),
        ("/attempts/0/attempt", json!(1)),
        ("/attempts/1/deal_seed", json!(0)),
        ("/attempts/1/action_seed", json!(0)),
        ("/attempts/1/env_seed", json!(0)),
        ("/attempts/1/end/reason", json!("changed")),
        ("/bot_hand_evidence/binding/run", json!("other")),
        ("/bot_hand_evidence/binding/pod_index", json!(2)),
        ("/bot_hand_evidence/binding/namespace", json!("other")),
        ("/bot_hand_evidence/binding/round", json!(1)),
        ("/bot_hand_evidence/binding/generation", json!(false)),
        (
            "/bot_hand_evidence/attempts/1/reset/status",
            json!("unknown"),
        ),
        ("/bot_hand_evidence/attempts/1/reset", Value::Null),
        (
            "/bot_hand_evidence",
            payloads[1]["bot_hand_evidence"].clone(),
        ),
    ] {
        let mut damaged = valid.clone();
        *damaged.pointer_mut(path).unwrap() = bad;
        rejects(damaged);
    }
    for key in ["attempts", "bot_hand_evidence"] {
        let mut damaged = valid.clone();
        damaged.as_object_mut().unwrap().remove(key);
        rejects(damaged);
    }
    for key in ["hand_knowledge_by_name_v2", "hand_departures_by_name_v1"] {
        for bad in [
            Value::Null,
            json!("true"),
            json!(key == "hand_departures_by_name_v1"),
        ] {
            let mut damaged = valid.clone();
            damaged["bot_hand_evidence"]["attempts"][1]["reset"][key] = bad;
            rejects(damaged);
        }
    }
    let mut swapped = valid.clone();
    swapped["bot_hand_evidence"]["attempts"]
        .as_array_mut()
        .unwrap()
        .swap(0, 1);
    rejects(swapped);
    let mut missing = valid.clone();
    missing["bot_hand_evidence"]["attempts"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    rejects(missing);
    let mut extra = valid.clone();
    extra["attempts"][0]["hand_knowledge_by_name_v2"] = json!(true);
    rejects(extra);
    let mut forged = valid.clone();
    forged["bot_hand_evidence"]["attempts"][0]["reset"] =
        valid["bot_hand_evidence"]["attempts"][1]["reset"].clone();
    rejects(forged);
    // A panic on the initial reset has no first seat. Both the genuine
    // zero-decision post-reset panic and the unconfirmed one can retry.
    let mut panic = payloads[1].clone();
    assert_eq!(panic["attempts"][0]["stop_kind"], "panic");
    assert_eq!(panic["attempts"][0]["decisions"], 0);
    assert_eq!(
        panic["attempts"][0]["first_player_seat"],
        panic["chairs"][0]
    );
    panic["attempts"][0]["first_player_seat"] = Value::Null;
    rejects(panic.clone());
    panic["bot_hand_evidence"]["attempts"][0]["reset"] = json!({"status": "unconfirmed"});
    assert!(pilot.plan.check_game(&panic, Required::ByNameV2).unwrap());
    let mut skipped = valid.clone();
    skipped["bot_hand_evidence"]["attempts"][1]["reset"] =
        valid["bot_hand_evidence"]["attempts"][0]["reset"].clone();
    rejects(skipped);
}

#[test]
fn issue1342_swiss_loss_is_neither_a_reset_nor_a_score() {
    use crate::cube_pod_runner_v1::{GameRole, SeatRule};

    let round = first_round();
    let decks = decks();
    let table = round.tables[1];
    let attempt = spec(&decks, table, 0);
    let (outcome, reset) = drive_client_swiss_attempt_v2(&attempt, &A2_GAME_CAPS);
    assert!(matches!(outcome.end, GameEnd::Natural { .. }));
    let end = watchdog_game_end();
    let game = PodGameRecord {
        game: table.game,
        group: 0,
        role: GameRole::Reference,
        pairing: None,
        decks: table.chairs.map(|c| c as u32),
        chairs: table.chairs.map(|c| Some(c as u8)),
        seat_rule: SeatRule::Schedule,
        game_seed: table.game_seed,
        episode: attempt.episode,
        attempts: vec![AttemptRecord {
            attempt: 0,
            deal_seed: table.game_seed,
            env_seed: attempt.env_seed,
            action_seed: attempt.action_seed,
            decisions: outcome.decisions,
            physical_decisions: None,
            policy_steps: None,
            halted: true,
            stop_kind: stop_kind(&end),
            end,
            last_action_source: None,
            first_player_seat: None,
            last_acting_seat: None,
            last_acting_arm: None,
            v3: true,
        }],
        scores: None,
        hand_rule: HandRule::ByNameV2,
    };
    let new = || RoundPilot::new("fixture", 1, 0, &round, &decks);
    let played = || Played {
        reset,
        outcome: outcome.clone(),
    };
    // A missing completion hook loses even a real reset held in memory.
    let lost = new();
    lost.observe(&attempt, &A2_GAME_CAPS, played());
    assert!(lost.finish().is_err());
    let replacement = new();
    assert!(replacement.game_payload(&game).is_err());
    assert!(replacement.finish().is_err());

    let live = new();
    live.observe(&attempt, &A2_GAME_CAPS, played());
    let value = live.game_payload(&game).unwrap();
    assert!(!live.plan.check_game(&value, Required::ByNameV2).unwrap());
    assert_eq!(
        value["bot_hand_evidence"]["attempts"][0]["reset"]["status"],
        "confirmed_by_name_v2"
    );
    assert_eq!(value["scores"], Value::Null);
    for (key, field) in [
        ("first_player_seat", json!(table.chairs[0])),
        ("physical_decisions", json!(0)),
        ("policy_steps", json!(0)),
        ("last_action_source", json!(1)),
    ] {
        let mut stale = value.clone();
        stale["attempts"][0][key] = field;
        assert!(live.plan.check_game(&stale, Required::ByNameV2).is_err());
    }
    let mut stale = value.clone();
    stale["attempts"][0]["last_acting_seat"] = json!(table.chairs[1]);
    stale["attempts"][0]["last_acting_arm"] = json!("bot");
    assert!(live.plan.check_game(&stale, Required::ByNameV2).is_err());
    let mut forged = value;
    forged["scores"] = json!([1, -1]);
    assert!(live.plan.check_game(&forged, Required::ByNameV2).is_err());

    let mut wrong = attempt;
    wrong.decks.swap(0, 1);
    let mut chairs = attempt;
    chairs.seats.swap(0, 1);
    for bad in [wrong, chairs, spec(&decks, table, 1), attempt] {
        let pilot = new();
        pilot.observe(&bad, &A2_GAME_CAPS, played());
        pilot.observe(&attempt, &A2_GAME_CAPS, played());
        assert!(pilot.game_payload(&game).is_err());
    }
    let stale = new();
    stale.observe(&attempt, &A2_GAME_CAPS, played());
    let mut wrong_end = game;
    wrong_end.attempts[0].end = GameEnd::SessionError {
        code: ATTEMPT_PROCESS_DEATH.into(),
        message: "no worker reply".into(),
    };
    assert!(stale.game_payload(&wrong_end).is_err());
}

#[test]
fn issue1342_swiss_exhausted_resets_keep_every_failure_and_no_score() {
    let round = first_round();
    let mut decks = decks();
    for deck in &mut decks {
        deck.entries[0].count = 39;
    }
    let pilot = RoundPilot::new("fixture", 1, 0, &round, &decks);
    let mut swiss = ClientSwiss::new("fixture", 1, 0).unwrap();
    let before = swiss.standings();
    let records = Mutex::new(Vec::new());
    let result = swiss.play_bot_tables(&round, &decks, &pilot, &|game, _| {
        let payload = pilot.game_payload(game)?;
        records.lock().unwrap().push(payload);
        Ok(())
    });
    assert!(result.is_err());
    assert_eq!(swiss.standings(), before);
    assert!(swiss.next_round().is_err());
    let records = records.into_inner().unwrap();
    assert_eq!(records.len(), CLIENT_SWISS_TABLES - 1);
    for game in records {
        assert!(!pilot.plan.check_game(&game, Required::ByNameV2).unwrap());
        assert_eq!(game["scores"], Value::Null);
        let ledger = game["bot_hand_evidence"]["attempts"].as_array().unwrap();
        assert_eq!(ledger.len(), usize::from(TRAINING_MAX_REPLAYS) + 1);
        for (index, entry) in ledger.iter().enumerate() {
            assert_eq!(entry["attempt"], index);
            assert_eq!(entry["reset"], json!({"status": "unconfirmed"}));
            assert_eq!(entry["end"]["kind"], "session_error");
        }
        // A worker loss has no completed attempt. Even internally matching
        // copies of that reserved failure cannot act as a normal callback.
        let mut lost = game;
        let end = GameEnd::SessionError {
            code: ATTEMPT_PROCESS_DEATH.into(),
            message: "gone".into(),
        };
        lost["attempts"][0]["end"] = json!(end);
        lost["attempts"][0]["stop_kind"] = json!(stop_kind(&end));
        lost["bot_hand_evidence"]["attempts"][0]["end"] = json!(end);
        assert!(pilot.plan.check_game(&lost, Required::ByNameV2).is_err());
    }
}

// The stand-in fixture supplies an independent, unmodified schedule for every
// mutation. Never choose the expected profile by inspecting the candidate.
fn complete(text: &str, rounds: &[SwissRound], required: Required) -> Result<Vec<Value>, String> {
    if !text.ends_with('\n') || rounds.len() != usize::from(CLIENT_SWISS_ROUNDS) {
        return Err(MISSING.into());
    }
    let records = text
        .lines()
        .map(parse_strict_json_value)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| INVALID)?;
    let session = records.first().ok_or(MISSING)?;
    let meta = &session["payload"];
    if session["event"] != "session"
        || meta["namespace"] != CLIENT_NAMESPACE
        || meta["use"] != "client"
        || meta["run"] != "fixture"
        || meta["pod_index"] != 1
        || meta["human_chair"] != 3
        || meta["draft_seed"] != pod_draft_seed(CLIENT_NAMESPACE, "fixture", 1).unwrap()
    {
        return Err(INVALID.into());
    }
    let mut next = 0;
    let mut active = false;
    let mut human = false;
    let mut result = false;
    let mut bots = std::collections::BTreeSet::new();
    for (i, record) in records.iter().enumerate().skip(1) {
        let event = record["event"].as_str().ok_or(INVALID)?;
        let payload = record.get("payload").ok_or(MISSING)?;
        if record.as_object().ok_or(INVALID)?.len() != 2 {
            return Err(INVALID.into());
        }
        if i + 1 == records.len() {
            if event != "pod_complete" || active || next != rounds.len() {
                return Err(MISSING.into());
            }
            return Ok(records);
        }
        let round = rounds.get(next).ok_or(INVALID)?;
        let plan = Plan {
            run: "fixture",
            pod_index: 1,
            human_chair: 3,
            round,
        };
        let table = round
            .tables
            .iter()
            .find(|t| t.chairs.contains(&3))
            .ok_or(INVALID)?;
        match event {
            "human_pick" | "draft" | "decks" if !active && next == 0 => {}
            "round_started" if !active && *payload == plan.round_payload(required) => {
                active = true;
                human = false;
                result = false;
                bots.clear();
            }
            "bot_game" if active => {
                if !plan.check_game(payload, required)?
                    || !bots.insert(payload["game"].as_u64().ok_or(INVALID)?)
                {
                    return Err(INVALID.into());
                }
            }
            "game_started" if active && !human => {
                let (_, env, action) = attempt_seeds(table.game_seed, 0);
                let mut start = json!({
                    "episode": table.game, "environment_seed": env, "action_seed": action,
                    "human_seat": if table.chairs[0] == 3 { "p0" } else { "p1" },
                    "policy": "Uniform stand-in",
                });
                if required != Required::HistoricalCopies {
                    start["hand_knowledge_by_name_v2"] = json!(true);
                }
                if *payload != start {
                    return Err(INVALID.into());
                }
                human = true;
            }
            "human_opening" | "human_action" | "bot_action"
                if active && human && !result && payload["episode"] == table.game => {}
            "game_result" if active && human && !result && payload["episode"] == table.game => {
                result = true;
            }
            "round_complete"
                if active
                    && result
                    && bots.len() == CLIENT_SWISS_TABLES - 1
                    && payload["round"] == round.round =>
            {
                active = false;
                next += 1;
            }
            _ => return Err(INVALID.into()),
        }
    }
    Err(MISSING.into())
}

fn lines(values: &[Value]) -> String {
    let mut text = String::new();
    for value in values {
        text.push_str(&value.to_string());
        text.push('\n');
    }
    text
}

pub(crate) fn check_stand_in(raw: &str, published: &[Value]) -> Vec<Value> {
    let public = json!(published).to_string();
    for marker in [
        "bot_hand_intent",
        "bot_hand_evidence",
        "hand_knowledge_by_name_v2",
        "hand_departures_by_name_v1",
        "swiss_bot_hands_v1",
    ] {
        assert!(!public.contains(marker));
    }
    let seed = pod_play_seed(CLIENT_NAMESPACE, "fixture", 1).unwrap();
    let rounds: Vec<_> = raw
        .lines()
        .map(|line| parse_strict_json_value(line).unwrap())
        .filter(|row| row["event"] == "round_started")
        .enumerate()
        .map(|(r, row)| {
            let payload = &row["payload"];
            let intent = &payload["bot_hand_intent"];
            assert_eq!(intent["binding"]["generation"], "swiss_bot_hands_v1");
            assert_eq!(intent["hand_knowledge_by_name_v2"], true);
            assert_eq!(intent["hand_departures_by_name_v1"], false);
            SwissRound {
                round: r as u8,
                tables: std::array::from_fn(|t| {
                    let game = r * CLIENT_SWISS_TABLES + t;
                    SwissTable {
                        game: game as u32,
                        game_seed: game_seed(seed, game),
                        chairs: serde_json::from_value(payload["tables"][t]["chairs"].clone())
                            .unwrap(),
                    }
                }),
            }
        })
        .collect();
    let fresh = |text: &str| complete(text, &rounds, Required::ByNameV2);
    let original = fresh(raw).unwrap();
    let mut old = original.clone();
    for row in &mut old {
        if let Some(map) = row["payload"].as_object_mut() {
            map.remove("bot_hand_intent");
            map.remove("bot_hand_evidence");
        }
    }
    let historical = lines(&old);
    assert!(fresh(&historical).is_err());
    assert!(complete(raw, &rounds, Required::HistoricalHumanOnly).is_err());
    complete(&historical, &rounds, Required::HistoricalHumanOnly).unwrap();
    assert!(complete(&historical, &rounds, Required::HistoricalCopies).is_err());
    for row in old.iter_mut().filter(|row| row["event"] == "game_started") {
        row["payload"]
            .as_object_mut()
            .unwrap()
            .remove("hand_knowledge_by_name_v2");
    }
    complete(&lines(&old), &rounds, Required::HistoricalCopies).unwrap();
    assert!(fresh(&lines(&old)).is_err());
    assert!(complete(&lines(&old), &rounds, Required::HistoricalHumanOnly).is_err());

    for (event, key) in [
        ("round_started", "bot_hand_intent"),
        ("game_started", "hand_knowledge_by_name_v2"),
        ("bot_game", "bot_hand_evidence"),
    ] {
        let i = original
            .iter()
            .position(|row| row["event"] == event)
            .unwrap();
        let mut bad = original.clone();
        bad[i]["payload"].as_object_mut().unwrap().remove(key);
        assert!(fresh(&lines(&bad)).is_err());
        bad.remove(i);
        assert!(fresh(&lines(&bad)).is_err());
        bad.insert(i, original[i].clone());
        bad.insert(i, original[i].clone());
        assert!(fresh(&lines(&bad)).is_err());
    }
    let mut mixed = original.clone();
    let intent = mixed
        .iter_mut()
        .find(|record| record["event"] == "round_started")
        .unwrap();
    intent["payload"]["bot_hand_intent"]["hand_departures_by_name_v1"] = json!(true);
    assert!(fresh(&lines(&mixed)).is_err());
    let duplicate = raw.replacen(
        "\"bot_hand_evidence\":",
        "\"bot_hand_evidence\":null,\"bot_hand_evidence\":",
        1,
    );
    assert!(fresh(&duplicate).is_err());
    assert!(fresh(raw.trim_end()).is_err());
    assert!(fresh(&raw[..raw.find("\"bot_hand_evidence\"").unwrap()]).is_err());
    original
}
