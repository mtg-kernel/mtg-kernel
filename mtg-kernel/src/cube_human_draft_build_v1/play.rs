//! Interactive half of a client Swiss table, using the human match's London
//! opening and fixed-seat projector. Stand-ins keep seven and play uniformly.

use super::{journal, DraftTransport, LocalCardText, PodJournal};
use crate::cube_draft_v1::{uniform_index, Deck, GameCaps};
use crate::human_bo3_v1::{HumanActionRequestV1, HumanDecisionErrorV1, HumanDecisionProjectorV1};
use crate::human_opening_v1::{HumanOpeningErrorV1, HumanOpeningPhaseV1, HumanOpeningV1};
use crate::ids::PlayerId;
use crate::rl::{PlayerSeatV1, TerminalClassificationV1};
use crate::rl_session::FastActorResponseV1;
use crate::state::SplitMix64;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::{BufRead, Write};

const PLAY_SCHEMA: &str = "mtg-kernel-cube-client-play-response/v1";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Keep {
        episode: u64,
        prompt_seq: u64,
    },
    Mulligan {
        episode: u64,
        prompt_seq: u64,
    },
    Bottom {
        episode: u64,
        prompt_seq: u64,
        order: Vec<u32>,
    },
    Action {
        episode: u64,
        prompt_seq: u64,
        action_index: u32,
    },
    Concede {
        episode: u64,
        prompt_seq: u64,
    },
}

impl Command {
    fn binding(&self) -> (u64, u64) {
        match *self {
            Self::Keep {
                episode,
                prompt_seq,
            }
            | Self::Mulligan {
                episode,
                prompt_seq,
            }
            | Self::Bottom {
                episode,
                prompt_seq,
                ..
            }
            | Self::Action {
                episode,
                prompt_seq,
                ..
            }
            | Self::Concede {
                episode,
                prompt_seq,
            } => (episode, prompt_seq),
        }
    }
}

fn bound_command(
    transport: &mut DraftTransport<impl BufRead, impl Write>,
    episode: u64,
    prompt_seq: u64,
) -> Result<Command, String> {
    loop {
        if let Some(command) = transport.command::<Command>()? {
            if command.binding() == (episode, prompt_seq) {
                return Ok(command);
            }
            transport.error("Choose a command for the current game and prompt.")?;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum HumanGameResult {
    Win { winner: PlayerSeatV1 },
    Draw,
}

pub struct HumanGameConfig {
    pub episode: u64,
    pub environment_seed: u64,
    pub action_seed: u64,
    pub human_seat: PlayerSeatV1,
    pub caps: GameCaps,
}

/// Private `game_started` payload. Earlier journals used copy-level knowledge.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanGameStart {
    pub episode: u64,
    pub human_seat: PlayerSeatV1,
    pub environment_seed: u64,
    pub action_seed: u64,
    policy: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    hand_knowledge_by_name_v2: bool,
}

impl HumanGameStart {
    fn human(&self) -> PlayerId {
        match self.human_seat {
            PlayerSeatV1::P0 => PlayerId::P0,
            PlayerSeatV1::P1 => PlayerId::P1,
        }
    }

    /// Recreate the deal before applying the journal's opening choices.
    pub fn opening(&self, decks: [&Deck; 2], caps: GameCaps) -> Result<HumanOpeningV1, String> {
        if self.policy != "Uniform stand-in" {
            return Err("Unknown Cube stand-in policy.".into());
        }
        HumanOpeningV1::cube_limited_with_hand_knowledge(
            self.episode,
            self.environment_seed,
            caps,
            decks.map(Deck::card_ids),
            self.human(),
            self.hand_knowledge_by_name_v2,
        )
    }
}

fn decision_view(
    episode: u64,
    prompt_seq: u64,
    card_text: &LocalCardText,
    mut visible: crate::human_bo3_v1::HumanDecisionV1,
) -> serde_json::Value {
    visible.prompt_seq = prompt_seq;
    json!({
        "episode": episode,
        "prompt_seq": prompt_seq,
        "card_text": card_text.render_decision(&visible.state),
        "decision": visible,
    })
}

pub fn serve_uniform_human_game(
    config: HumanGameConfig,
    decks: [&Deck; 2],
    card_text: &LocalCardText,
    private: &PodJournal,
    input: impl BufRead,
    output: impl Write,
) -> Result<HumanGameResult, String> {
    let start = HumanGameStart {
        episode: config.episode,
        human_seat: config.human_seat,
        environment_seed: config.environment_seed,
        action_seed: config.action_seed,
        policy: "Uniform stand-in".into(),
        hand_knowledge_by_name_v2: true,
    };
    let mut opening = start.opening(decks, config.caps)?;
    journal(private, "game_started", json!(start))?;

    let mut transport = DraftTransport {
        schema: PLAY_SCHEMA,
        input,
        output,
        line: Vec::new(),
    };
    let conceded = HumanGameResult::Win {
        winner: start.human().opponent().into(),
    };
    let mut prompt_seq = 0u64;
    while opening.view().phase != HumanOpeningPhaseV1::Ready {
        prompt_seq += 1;
        let view = opening.view();
        let ids: Vec<_> = view.hand.iter().map(|card| card.card_id).collect();
        transport.send(
            "opening",
            json!({
                "episode": config.episode,
                "prompt_seq": prompt_seq,
                "opening": view,
                "card_text": card_text.render(&ids),
            }),
        )?;
        loop {
            let (accepted, payload) =
                match bound_command(&mut transport, config.episode, prompt_seq)? {
                    Command::Keep { .. } => (opening.keep_checked(), json!({"kind": "keep"})),
                    Command::Mulligan { .. } => {
                        (opening.mulligan_checked(), json!({"kind": "mulligan"}))
                    }
                    Command::Bottom { order, .. } => (
                        opening.bottom_checked(&order),
                        json!({"kind": "bottom", "order": order}),
                    ),
                    Command::Concede { .. } => {
                        return finish(
                            &mut transport,
                            private,
                            config.episode,
                            conceded,
                            "conceded",
                        );
                    }
                    Command::Action { .. } => (
                        Err(HumanOpeningErrorV1::InvalidChoice(
                            "Complete the opening before playing an action.",
                        )),
                        json!(null),
                    ),
                };
            match accepted {
                Ok(()) => {}
                Err(HumanOpeningErrorV1::InvalidChoice(message)) => {
                    transport.error(message)?;
                    continue;
                }
                Err(HumanOpeningErrorV1::Engine(message)) => return Err(message),
            }
            journal(
                private,
                "human_opening",
                json!({
                    "episode": config.episode,
                    "choice": payload,
                }),
            )?;
            break;
        }
    }

    let mut game = opening.into_session()?;
    let mut projector = HumanDecisionProjectorV1::new_v4(config.human_seat);
    let mut rng = SplitMix64::seed(config.action_seed);
    let mut decisions = 0u64;
    loop {
        match game.current_response() {
            FastActorResponseV1::Terminal(terminal)
                if terminal.terminal_classification == TerminalClassificationV1::Natural =>
            {
                let result =
                    terminal
                        .winner
                        .map_or(HumanGameResult::Draw, |winner| HumanGameResult::Win {
                            winner,
                        });
                return finish(&mut transport, private, config.episode, result, "natural");
            }
            FastActorResponseV1::Terminal(terminal) => {
                journal(
                    private,
                    "game_stopped",
                    json!({
                        "episode": config.episode,
                        "terminal": terminal,
                    }),
                )?;
                return Err("The engine stopped this game without a result.".into());
            }
            FastActorResponseV1::Decision(decision) => {
                if decisions >= config.caps.max_decisions {
                    journal(
                        private,
                        "game_stopped",
                        json!({
                            "episode": config.episode, "reason": "driver decision cap",
                        }),
                    )?;
                    return Err("The game reached its decision limit without a result.".into());
                }
                if decision.acting_player != config.human_seat {
                    if decision.legal_action_count == 0 {
                        return Err("The stand-in has no legal action.".into());
                    }
                    let selected =
                        uniform_index(&mut rng, decision.legal_action_count as usize) as u32;
                    journal(
                        private,
                        "bot_action",
                        json!({
                            "episode": config.episode, "step": decision.step, "selected": selected,
                        }),
                    )?;
                    game.step(decision.episode_id, decision.step, selected)
                        .map_err(|_| "The stand-in action could not be applied.")?;
                } else {
                    prompt_seq += 1;
                    let visible = projector
                        .project_current(&game, decision)
                        .map_err(|error| error.to_string())?;
                    let projector_prompt = visible.prompt_seq;
                    transport.send(
                        "decision",
                        decision_view(config.episode, prompt_seq, card_text, visible),
                    )?;
                    loop {
                        match bound_command(&mut transport, config.episode, prompt_seq)? {
                            Command::Action { action_index, .. } => {
                                let request = HumanActionRequestV1 {
                                    prompt_seq: projector_prompt,
                                    action_index,
                                };
                                match projector.submit(&mut game, request) {
                                    Ok(receipt) => {
                                        journal(
                                            private,
                                            "human_action",
                                            json!({
                                                "episode": config.episode, "prompt_seq": prompt_seq,
                                                "receipt": receipt,
                                            }),
                                        )?;
                                        break;
                                    }
                                    Err(
                                        error @ (HumanDecisionErrorV1::InvalidAction
                                        | HumanDecisionErrorV1::ConflictingRetry),
                                    ) => {
                                        transport.error(&error.to_string())?;
                                    }
                                    Err(error) => return Err(error.to_string()),
                                }
                            }
                            Command::Concede { .. } => {
                                return finish(
                                    &mut transport,
                                    private,
                                    config.episode,
                                    conceded,
                                    "conceded",
                                );
                            }
                            _ => transport.error("Choose an action from the current prompt.")?,
                        }
                    }
                }
                decisions += 1;
            }
        }
    }
}

fn finish(
    transport: &mut DraftTransport<impl BufRead, impl Write>,
    private: &PodJournal,
    episode: u64,
    result: HumanGameResult,
    reason: &'static str,
) -> Result<HumanGameResult, String> {
    let view = json!({"episode": episode, "result": result, "reason": reason});
    journal(private, "game_result", view.clone())?;
    transport.send("game_result", view)?;
    Ok(result)
}

#[cfg(test)]
mod cube_client_session_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::card_def::card_id_by_name;
    use crate::cube_draft_v1::DECK_CARDS;
    use crate::cube_pod_runner_v1::A2_GAME_CAPS;
    use crate::cube_seat_package_v1::tests::test_directory;
    use crate::cube_seat_v1::canonical_deck;
    use serde_json::Value;
    use std::collections::BTreeMap;
    use std::fs::File;
    use std::io::Cursor;
    use std::sync::Mutex;

    #[test]
    fn limited_london_and_fixed_view_keep_the_bot_hand_private() {
        let dir = test_directory();
        let island = card_id_by_name("Island").unwrap();
        let mountain = card_id_by_name("Mountain").unwrap();
        let human_deck = canonical_deck(&[island; DECK_CARDS as usize]);
        let bot_deck = canonical_deck(&[mountain; DECK_CARDS as usize]);
        let card_text = LocalCardText(BTreeMap::from([
            (island, "own card text".into()),
            (mountain, "opponent card text".into()),
        ]));
        let input = concat!(
            "{\"kind\":\"mulligan\",\"episode\":1,\"prompt_seq\":1}\n",
            "{\"kind\":\"mulligan\",\"episode\":1,\"prompt_seq\":1}\n",
            "{\"kind\":\"keep\",\"episode\":1,\"prompt_seq\":2}\n",
            "{\"kind\":\"bottom\",\"episode\":1,\"prompt_seq\":3,\"order\":[0]}\n",
            "{\"kind\":\"action\",\"episode\":0,\"prompt_seq\":4,\"action_index\":0}\n",
            "{\"kind\":\"action\",\"episode\":1,\"prompt_seq\":4,\"action_index\":0}\n",
            "{\"kind\":\"action\",\"episode\":1,\"prompt_seq\":4,\"action_index\":0}\n",
            "{\"kind\":\"concede\",\"episode\":1,\"prompt_seq\":5}\n",
        );
        let journal = PodJournal(Mutex::new(File::create(dir.join("private.jsonl")).unwrap()));
        let mut output = Vec::new();
        let result = serve_uniform_human_game(
            HumanGameConfig {
                episode: 1,
                environment_seed: 2,
                action_seed: 3,
                human_seat: PlayerSeatV1::P0,
                caps: A2_GAME_CAPS,
            },
            [&human_deck, &bot_deck],
            &card_text,
            &journal,
            Cursor::new(input),
            &mut output,
        )
        .unwrap();
        assert_eq!(
            result,
            HumanGameResult::Win {
                winner: PlayerSeatV1::P1
            }
        );
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("own card text"));
        assert!(!output.contains("opponent card text"));
        let frames: Vec<Value> = output
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let openings: Vec<_> = frames
            .iter()
            .filter(|frame| frame["event"] == "opening")
            .collect();
        assert_eq!(openings.len(), 3);
        for (index, frame) in openings.iter().enumerate() {
            assert_eq!(frame["view"]["episode"], 1);
            assert_eq!(frame["view"]["prompt_seq"], index + 1);
            assert!(!frame.to_string().contains("Mountain"));
        }
        assert_eq!(openings[1]["view"]["opening"]["mulligans_taken"], 1);
        assert_eq!(openings[2]["view"]["opening"]["required_bottom"], 1);
        assert_eq!(openings[2]["view"]["opening"]["opponent_hand_count"], 7);
        let first = frames
            .iter()
            .find(|frame| frame["event"] == "decision")
            .unwrap();
        assert_eq!(first["view"]["episode"], 1);
        assert_eq!(first["view"]["prompt_seq"], 4);
        assert_eq!(first["view"]["decision"]["prompt_seq"], 4);
        assert!(!first.to_string().contains("Mountain"));
        assert_eq!(
            first["view"]["card_text"],
            json!({"Island": "own card text"})
        );
        assert_eq!(
            first["view"]["decision"]["state"]["own_hand"]
                .as_array()
                .unwrap()
                .len(),
            6
        );
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["event"] == "error")
                .count(),
            3
        );
        assert_eq!(frames.last().unwrap()["view"]["reason"], "conceded");
        drop(journal);
        let private = std::fs::read_to_string(dir.join("private.jsonl")).unwrap();
        assert!(!private.contains("own card text"));
        assert!(!private.contains("opponent card text"));
        let private: Vec<Value> = private
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            private
                .iter()
                .filter(|frame| frame["event"] == "human_action")
                .count(),
            1
        );
        assert_eq!(
            private
                .iter()
                .filter(|frame| frame["event"] == "human_opening"
                    && frame["payload"]["choice"]["kind"] == "mulligan")
                .count(),
            1
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
