//! The paired check by name (issue #1342): the games of the older check in the
//! parent module, with the same numbers, decks, starters, limits and picks. One
//! side is the game server of the by-name dealt census, the other the session
//! that the trainer opens for an episode. Both have the by-name hand rule on
//! from their reset.
//!
//! A pair first shows that it is these two paths (`expected_paths`). Then both
//! sides have to agree on `AT_EACH_DECISION` at every decision, and on
//! `AT_THE_END` after the last one. A field that a side lacks is a difference.
//!
//! The settings are the older check's: `MTG_KERNEL_CUBE_PARITY_*` and
//! `MTG_KERNEL_CUBE_FENCE`. With `MTG_KERNEL_CUBE_PARITY_OUT`, a plan is
//! written beside that file (`.plan.json`) before the first game: the program,
//! its inputs, every deal, how choices are made and what is compared. The
//! report names the plan's digest.

mod tests;

use super::engine_windows_pair_v1::{divergence, parse_reply, stopped, LIMIT, PICK_STREAM};
use super::*;
use crate::card_def::{CARD_DEFS, KERNEL_CARDDB_HASH};
use crate::cube_b_census_v1::deck_from_sorted;
use crate::ids::PlayerId;
use crate::limited_session_v1::{
    LimitedJsonlServerV1, LimitedReplyBodyV1, LimitedReplyV1, LIMITED_LONDON_HANDOFF_SCHEMA_V1,
};
use crate::rl::{card_name, make_legal_action_v5, PlayerSeatV1};
use crate::rl_session::{
    FastActorResponseV1, FastActorSessionV1, RlSessionDecisionV1, RlSessionTerminalV1,
};
use crate::state::GameState;

/// `physical_decision` is the decision's number and which part of it this is,
/// `legal_actions` the index, id and meaning of each row in order,
/// `known_hand_cards` what the acting player is shown of the hands, and
/// `hand_knowledge` what the game holds as known for both players.
const AT_EACH_DECISION: [&str; 6] = [
    "step",
    "acting_player",
    "physical_decision",
    "legal_actions",
    "known_hand_cards",
    "hand_knowledge",
];
const AT_THE_END: [&str; 9] = [
    "policy_step_count",
    "physical_decision_count",
    "episode_id",
    "terminal_outcome",
    "terminal_classification",
    "terminal_code",
    "winner",
    "terminal_reward",
    "terminal_reason",
];
/// The trainer gives each of its sessions this episode id.
const EPISODE: u64 = 1;

/// The side a game stopped on, and why.
type Stop = (&'static str, String);

/// One deal.
struct Game {
    index: usize,
    seed: u64,
    decks: [ExpandedDeckListV1; 2],
}

impl Game {
    fn deal(pool: &CubePoolV1, index: usize, seed: AdmittedSeed) -> Result<Self, String> {
        let dealt = deal_pair_v1(pool, seed)?;
        let seed = seed.get();
        check_deal_v1(pool, &dealt).map_err(|error| format!("seed {seed}: {error}"))?;
        let decks = [0, 1].map(|seat| deck_list(&dealt[seat], pool, seed, seat));
        Ok(Self { index, seed, decks })
    }

    /// The older check's rule.
    fn starter(&self) -> usize {
        self.index % 2
    }

    /// Both decks as the census sends them.
    fn deck_rows(&self) -> [Value; 2] {
        let decks = self.decks.each_ref();
        decks.map(|deck| deck_from_sorted(&deck.mainboard).to_session_json())
    }

    /// The census's reset request with this check's starter and limits.
    fn request(&self, schema: u32) -> Value {
        let starter = [PlayerSeatV1::P0, PlayerSeatV1::P1][self.starter()];
        json!({
            "schema_version": schema,
            "request_type": "reset",
            "request_id": "reset",
            "decks": self.deck_rows(),
            "episode_id": EPISODE,
            "env_seed": self.seed,
            "starting_player": starter,
            "max_physical_decisions": LIMIT,
            "max_policy_steps": LIMIT,
        })
    }

    /// The trainer's episode for the same deal, for FlatV9 and by name.
    fn episode(&self) -> Value {
        let mut episode = census_episode_json_v1(self.seed, self.decks.each_ref(), None);
        episode["starting_player"] = json!(self.starter());
        episode["max_physical_decisions"] = json!(LIMIT);
        episode["max_policy_steps"] = json!(LIMIT);
        episode["priority_windows"] = json!(["engine-windows-v1", "engine-windows-v1"]);
        for option in [
            "cube_flat_action_contract",
            "flat_v9",
            "hand_knowledge_by_name_v2",
        ] {
            episode[option] = json!(true);
        }
        episode
    }
}

/// One game on both sides.
struct Pair {
    schema: u32,
    server: LimitedJsonlServerV1,
    reply: LimitedReplyV1,
    episode: ExpandedEpisodeV1,
    trainer: FastActorSessionV1,
}

impl Pair {
    /// The census's own server against the trainer's own session.
    fn open(game: &Game) -> Result<Self, Stop> {
        let server = LimitedJsonlServerV1::new_for_dealt_census_v3();
        let request = game.request(LIMITED_LONDON_HANDOFF_SCHEMA_V1);
        Self::open_on(server, &request, game.episode())?.checked()
    }

    fn open_on(
        mut server: LimitedJsonlServerV1,
        request: &Value,
        episode: Value,
    ) -> Result<Self, Stop> {
        let reply = parse_reply(&server.handle_line(&request.to_string()))
            .map_err(|error| ("json", error))?;
        if let LimitedReplyBodyV1::Error { error } = &reply.body {
            return Err(("json", format!("{}: {}", error.code, error.message)));
        }
        let episode: ExpandedEpisodeV1 =
            serde_json::from_value(episode).map_err(|error| ("fast", error.to_string()))?;
        let trainer = episode_session_for_test_v1(&episode).map_err(|error| ("fast", error))?;
        Ok(Self {
            schema: reply.schema_version,
            server,
            reply,
            episode,
            trainer,
        })
    }

    fn census_state(&self) -> &GameState {
        self.server.game_state_for_test().expect("a game was reset")
    }

    /// What both sides say about their opening, before the first choice. The
    /// census's `reset` is confirmed only if the server saw the hand rule in
    /// the game both before and after its first advance. In test builds the
    /// trainer's reset checks the rule before its first advance too.
    fn paths(&self) -> Value {
        let reply = &self.reply;
        let census = self.census_state();
        let trainer = self.trainer.game_state();
        let episode = &self.episode;
        let first_step = match &reply.body {
            LimitedReplyBodyV1::Decision { decision } => Some(decision.step),
            _ => None,
        };
        json!({
            "census": {
                "schema_version": reply.schema_version,
                "priority_mode": reply.priority_mode,
                "combat_rules": reply.combat_rules,
                "mulligan_rules": reply.mulligan_rules,
                "observation_rules": reply.observation_rules,
                "effect_rows": reply.effect_rows,
                "reset": format!("{:?}", self.server.cube_dealt_reset_v2()),
                "hand_knowledge_by_name_v2": census.hand_knowledge_by_name_v2,
                "hand_departures_by_name_v1": census.hand_departures_by_name_v1,
                "london_handoff_v1": census.london_handoff_v1,
                "first_step": first_step,
            },
            "trainer": {
                "episode": {
                    "opening": episode.opening,
                    "mulligan_modes": episode.mulligan_modes,
                    "priority_windows": episode.priority_windows,
                    "deck_format": episode.deck_format,
                    "runtime_rules": episode.runtime_rules,
                    "cube_flat_action_contract": episode.cube_flat_action_contract,
                    "flat_v9": episode.flat_v9,
                    "hand_knowledge_by_name_v2": episode.hand_knowledge_by_name_v2,
                },
                "cube_actions": self.trainer.is_cube_v1(),
                "mulligan_modes": self.trainer.pauper_london_modes_v1(),
                "flat_v9_history": trainer.flat_v9_history_v1.is_some(),
                "hand_knowledge_by_name_v2": trainer.hand_knowledge_by_name_v2,
                "hand_departures_by_name_v1": trainer.hand_departures_by_name_v1,
                "first_step": self.trainer.policy_step_count(),
            },
        })
    }

    fn checked(self) -> Result<Self, Stop> {
        let (found, expected) = (self.paths(), expected_paths());
        if found != expected {
            return Err(("paths", format!("{found} instead of {expected}")));
        }
        Ok(self)
    }

    /// Both sides take row `index`. The census also gets the row's id.
    fn step(&mut self, index: usize) -> Result<(), Stop> {
        let LimitedReplyBodyV1::Decision { decision } = &self.reply.body else {
            return Err(("json", "there is no decision to answer".to_owned()));
        };
        let (step, row) = (decision.step, &decision.legal_actions[index]);
        let request = json!({
            "schema_version": self.schema,
            "request_type": "step",
            "request_id": format!("step-{step}"),
            "episode_id": decision.episode_id,
            "expected_step": step,
            "selected_index": row.selected_index,
            "selected_action_id": row.stable_id,
        });
        let response = self.server.handle_line(&request.to_string());
        self.trainer
            .step(EPISODE, step, index as u32)
            .map_err(|error| ("fast", error.to_string()))?;
        self.reply = parse_reply(&response).map_err(|error| ("json", error))?;
        Ok(())
    }
}

/// `Pair::paths` of the census's server and the trainer's session.
fn expected_paths() -> Value {
    json!({
        "census": {
            "schema_version": 7,
            "priority_mode": "engine_windows_v1",
            "combat_rules": "foundations_v1",
            "mulligan_rules": "london_v1",
            "observation_rules": "public_shroud_v1",
            "effect_rows": "canonical_v1",
            "reset": "ConfirmedByNameV2",
            "hand_knowledge_by_name_v2": true,
            "hand_departures_by_name_v1": false,
            "london_handoff_v1": true,
            "first_step": 0,
        },
        "trainer": {
            "episode": {
                "opening": "london-v1",
                "mulligan_modes": ["learned", "learned"],
                "priority_windows": ["engine-windows-v1", "engine-windows-v1"],
                "deck_format": "limited40-v1",
                "runtime_rules": null,
                "cube_flat_action_contract": true,
                "flat_v9": true,
                "hand_knowledge_by_name_v2": true,
            },
            "cube_actions": true,
            "mulligan_modes": ["learned", "learned"],
            "flat_v9_history": true,
            "hand_knowledge_by_name_v2": true,
            "hand_departures_by_name_v1": false,
            "first_step": 0,
        },
    })
}

/// For each observer and each owner the known cards in order: object, zone
/// change count and name. Two known copies of a card are two entries.
fn hand_knowledge(state: &GameState) -> Value {
    let known = |observer, owner| -> Vec<Value> {
        let entries = state.known_hand_cards(observer, owner).iter();
        entries
            .map(|entry| {
                let card = state.objects.try_get(entry.object);
                let name = card.map(|card| CARD_DEFS[usize::from(card.card_def)].name);
                json!([entry.object.0, entry.zone_change_count, name])
            })
            .collect()
    };
    let seats = [PlayerId::P0, PlayerId::P1];
    json!(seats.map(|observer| seats.map(|owner| known(observer, owner))))
}

fn census_view(decision: &RlSessionDecisionV1, state: &GameState) -> Value {
    json!({
        "step": decision.step,
        "acting_player": decision.acting_player,
        "physical_decision": {
            "id": decision.physical_decision_id,
            "part": decision.substep_index,
            "parts": decision.substep_count,
        },
        "legal_actions": decision.legal_actions,
        "known_hand_cards": decision.observation.known_hand_cards,
        "hand_knowledge": hand_knowledge(state),
    })
}

/// The known cards come from the view that FlatV9's encoder starts from. It
/// shows a card by its number and leaves the name empty, so the number's name
/// is added here. The rows get their ids from the function that the JSON
/// interface uses.
fn trainer_view(session: &FastActorSessionV1, d: FastActorDecisionV1) -> Result<Value, String> {
    let _scope = crate::flat_policy_v6::v9_scope_v1();
    let mut view = session
        .flat_policy_observation_raw_v4(d)
        .map_err(|error| format!("the trainer's view is refused: {error:?}"))?;
    for card in view.known_hand_cards.iter_mut().flatten() {
        if card.card_name.is_empty() {
            card.card_name = card_name(card.stable.card_db_id);
        }
    }
    let rows = session
        .diagnostic_current_action_semantics()
        .ok_or("the trainer's decision has no rows")?
        .into_iter()
        .enumerate()
        .map(|(index, meaning)| make_legal_action_v5(index as u32, meaning, None))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("a row of the trainer has no id: {error}"))?;
    if rows.len() != d.legal_action_count as usize {
        return Err(format!("{} rows of {}", rows.len(), d.legal_action_count));
    }
    Ok(json!({
        "step": d.step,
        "acting_player": d.acting_player,
        "physical_decision": {
            "id": d.physical_decision_id,
            "part": d.substep_index,
            "parts": d.substep_count,
        },
        "legal_actions": rows,
        "known_hand_cards": view.known_hand_cards,
        "hand_knowledge": hand_knowledge(session.game_state()),
    }))
}

/// The first of `names` on which the sides differ or that a side lacks.
fn difference<'a>(names: &[&'a str], census: &Value, trainer: &Value) -> Option<&'a str> {
    let same = |name: &str| match (census.get(name), trainer.get(name)) {
        (Some(census), Some(trainer)) => census == trainer,
        _ => false,
    };
    names.iter().copied().find(|name| !same(name))
}

/// Plays one game on both sides and gives its row. `pick` chooses the row that
/// both sides take. It can also end the game there, with the result `prefix`.
fn play(
    game: &Game,
    pair: Result<Pair, Stop>,
    pick: impl FnMut(&Pair, &RlSessionDecisionV1) -> Option<usize>,
) -> Value {
    match pair {
        Ok(pair) => {
            let paths = pair.paths();
            let mut row = play_on(game, pair, pick);
            row["paths"] = paths;
            row
        }
        Err(stop) => error_row(game, 0, None, stop),
    }
}

fn play_on(
    game: &Game,
    mut pair: Pair,
    mut pick: impl FnMut(&Pair, &RlSessionDecisionV1) -> Option<usize>,
) -> Value {
    let mut decisions = 0;
    let mut with_known_cards = [0u64; 2];
    loop {
        let (step, index) = match (&pair.reply.body, pair.trainer.current_response()) {
            (LimitedReplyBodyV1::Decision { decision }, FastActorResponseV1::Decision(d)) => {
                let step = decision.step;
                let census = census_view(decision, pair.census_state());
                let trainer = match trainer_view(&pair.trainer, d) {
                    Ok(view) => view,
                    Err(error) => return error_row(game, decisions, Some(step), ("fast", error)),
                };
                if let Some(field) = difference(&AT_EACH_DECISION, &census, &trainer) {
                    let sides = [&census[field], &trainer[field]];
                    return differing_row(game, decisions, step, field, sides);
                }
                if decision.legal_actions.is_empty() {
                    let stop = ("panel", "decision has no legal actions".to_owned());
                    return error_row(game, decisions, Some(step), stop);
                }
                let known = &decision.observation.known_hand_cards;
                if known.iter().any(|cards| !cards.is_empty()) {
                    with_known_cards[usize::from(d.acting_player == PlayerSeatV1::P1)] += 1;
                }
                match pick(&pair, decision) {
                    Some(index) => (step, index),
                    None => return json!({"result": "prefix", "decisions_compared": decisions}),
                }
            }
            (LimitedReplyBodyV1::Terminal { terminal }, FastActorResponseV1::Terminal(d)) => {
                let step = terminal.policy_step_count;
                let [census, trainer] =
                    [terminal, &d].map(|terminal| serde_json::to_value(terminal).unwrap());
                if let Some(field) = difference(&AT_THE_END, &census, &trainer) {
                    let sides = [&census[field], &trainer[field]];
                    return differing_row(game, decisions, step, field, sides);
                }
                let end = AT_THE_END.map(|name| (name.to_owned(), census[name].clone()));
                return json!({
                    "index": game.index,
                    "seed": game.seed,
                    "starting_player": game.starter(),
                    "result": "match",
                    "decisions_compared": decisions,
                    "decisions_with_known_cards": with_known_cards,
                    "terminal": Value::Object(end.into_iter().collect()),
                });
            }
            (LimitedReplyBodyV1::Error { error }, _) => {
                let stop = ("json", format!("{}: {}", error.code, error.message));
                return error_row(game, decisions, Some(decisions), stop);
            }
            (LimitedReplyBodyV1::Decision { decision }, FastActorResponseV1::Terminal(d)) => {
                let sides = [&json!("decision"), &ended(&d)];
                return differing_row(game, decisions, decision.step, "response_kind", sides);
            }
            (LimitedReplyBodyV1::Terminal { terminal }, FastActorResponseV1::Decision(d)) => {
                let sides = [&ended(terminal), &json!("decision")];
                return differing_row(game, decisions, d.step, "response_kind", sides);
            }
        };
        decisions += 1;
        if let Err(stop) = pair.step(index) {
            return error_row(game, decisions, Some(step), stop);
        }
    }
}

fn ended(terminal: &RlSessionTerminalV1) -> Value {
    json!(format!(
        "terminal at step {}: {:?} {:?}",
        terminal.policy_step_count, terminal.terminal_code, terminal.terminal_reason
    ))
}

fn error_row(game: &Game, decisions: u64, step: Option<u64>, (side, text): Stop) -> Value {
    let (index, starter) = (game.index, game.starter());
    stopped(
        index, game.seed, starter, "error", decisions, step, side, text,
    )
}

/// The row of a difference. For a list it also says where the sides part, and
/// whether both hold the same meanings in another order.
fn differing_row(
    game: &Game,
    decisions: u64,
    step: u64,
    field: &str,
    [census, trainer]: [&Value; 2],
) -> Value {
    let texts = [census, trainer].map(Value::to_string);
    let [json, fast] = texts;
    let (index, starter) = (game.index, game.starter());
    let mut row = divergence(
        index, game.seed, starter, decisions, step, field, json, fast,
    );
    if let (Value::Array(census), Value::Array(trainer)) = (census, trainer) {
        let meanings = |rows: &[Value]| {
            let meaning = |row: &Value| row.get("semantic").unwrap_or(row).to_string();
            let mut meanings: Vec<String> = rows.iter().map(meaning).collect();
            meanings.sort();
            meanings
        };
        let mut both = census.iter().zip(trainer);
        let at = both
            .position(|(census, trainer)| census != trainer)
            .unwrap_or(census.len().min(trainer.len()));
        row["json_rows"] = json!(census.len());
        row["fast_rows"] = json!(trainer.len());
        row["same_multiset"] = json!(meanings(census) == meanings(trainer));
        row["first_differing_row"] = json!(at);
        row["json_row"] = json!(census.get(at));
        row["fast_row"] = json!(trainer.get(at));
    }
    row
}

/// The older check's picks: one word for each decision, even for a single row.
fn panel_picks(seed: u64) -> impl FnMut(&Pair, &RlSessionDecisionV1) -> Option<usize> {
    let mut words = SplitMix64::seed(seed ^ PICK_STREAM);
    move |_, decision| Some((words.next_u64() % decision.legal_actions.len() as u64) as usize)
}

/// All that is settled before the first game.
fn plan(inputs: &Value, pool: &CubePoolV1, games: &[Game]) -> Value {
    use crate::native_expanded_training_run_v1::trajectory_archive_v1::running_executable_sha256_v1;

    let mut program = crate::engine_identity_v1::engine_identity_v1();
    program["executable_sha256"] = json!(running_executable_sha256_v1().unwrap());
    program["card_db_hash"] = json!(format!("{KERNEL_CARDDB_HASH:016x}"));
    let deals = games.iter().map(|game| {
        json!({
            "index": game.index,
            "seed": game.seed,
            "starting_player": game.starter(),
            "decks": game.deck_rows(),
        })
    });
    json!({
        "schema": "cube_limited_fast_parity_plan/v1",
        "test": "cube_json_limited_fast_engine_windows_parity_by_name_v1",
        "program": program,
        "inputs": inputs,
        "pool": pool.report,
        "paths": expected_paths(),
        "limits": {
            "max_physical_decisions": LIMIT,
            "max_policy_steps": LIMIT,
            "max_stack_objects": null,
        },
        "choices": format!(
            "SplitMix64 from the game's seed XOR {PICK_STREAM:#018x}, one word for each \
             decision. The word modulo the number of rows is the row that both sides take."
        ),
        "compared_at_each_decision": AT_EACH_DECISION,
        "compared_at_the_end": AT_THE_END,
        "names_of_known_hand_cards": "The census's view gives the number and the name of each \
             card. The trainer's view gives the number, and the check adds the number's name.",
        "games": deals.collect::<Vec<_>>(),
    })
}

#[test]
fn cube_json_limited_fast_engine_windows_parity_by_name_v1() {
    let run = PairedRunV1::from_env();
    let (pool, inputs) = load_cube_pool_v1();
    let deal = |(index, &seed): (usize, &AdmittedSeed)| {
        Game::deal(&pool, index, seed).unwrap_or_else(|error| panic!("deal: {error}"))
    };
    let games: Vec<Game> = run.seeds.iter().enumerate().map(deal).collect();
    let plan = plan(&inputs, &pool, &games);
    let plan_sha256 = run.out.as_ref().map(|out| {
        let path = out.with_extension("plan.json");
        write_census_v1(&path, &plan).expect("write the parity plan");
        let written = std::fs::read(&path).expect("read the parity plan");
        hex(&Sha256::digest(written))
    });
    let mut rows = run.rows(|index| {
        let game = &games[index];
        play(game, Pair::open(game), panel_picks(game.seed))
    });

    // The report counts the paths that the games showed, and names them once.
    let paths = expected_paths();
    let mut on_these_paths = 0;
    let mut with_known_cards = [0u64; 2];
    for row in &mut rows {
        let shown = row.as_object_mut().unwrap().remove("paths");
        on_these_paths += usize::from(shown.as_ref() == Some(&paths));
        for (seat, total) in with_known_cards.iter_mut().enumerate() {
            let seen = &row["decisions_with_known_cards"][seat];
            *total += seen.as_u64().unwrap_or(0);
        }
    }
    let mut summary = run.summary("cube_limited_fast_parity/v2", &rows);
    summary["program"] = plan["program"].clone();
    summary["inputs"] = inputs;
    summary["plan_sha256"] = json!(plan_sha256);
    summary["paths"] = paths;
    summary["games_on_these_paths"] = json!(on_these_paths);
    summary["decisions_with_known_cards"] = json!(with_known_cards);
    let mut record = summary.clone();
    record["rows"] = json!(rows);
    run.finish(&summary, &record);
}
