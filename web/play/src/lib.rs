//! One unrated, local Pauper game. The web worker is the only consumer of
//! this ABI. No spectator trace, hidden state or bot menu crosses the ABI.
#[path = "../../engine/src/abi.rs"]
mod abi;

use mtg_kernel::expanded_deck_training_v1::{
    load_expanded_inference_v1, EpisodeRuntimeRulesV1, ExpandedDeckListV1, ExpandedEpisodeV1,
    ExpandedModelSourceV1,
};
use mtg_kernel::human_bo3_v1::{HumanActionRequestV1, HumanDecisionProjectorV1, HumanDecisionV1};
use mtg_kernel::priority_action_windows_v1::{
    pauper_full_v1::PauperPriorityEpisodeV1, SeatPriorityWindowsV1,
};
use mtg_kernel::regret_census_v1::PauperPlaySearchV1;
use mtg_kernel::rl::{ActionSemanticV1 as Action, PlayerSeatV1, TerminalClassificationV1};
use mtg_kernel::rl_session::{
    pauper_london_v1::{PauperMulliganModeV1, PauperOpeningV1},
    FastActorResponseV1, FastActorSessionV1, RlSessionTerminalV1,
};
use mtg_kernel::sideboard::checked_in_pauper_registered_deck_by_id_v1;
use mtg_kernel::sideboard_play_policy_v1::FrozenPlayPolicyV1;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

// play-v1.2.1, Basilisk 4, after reconstructing unregistered embeddings as zeros.
const WEIGHTS: &str = "e6cd0c311055b87a0b02de5b9a5dd510b78be386cb6eb563c4385e690ee1d305";
const DECKS: [&str; 6] = ["Affinity", "Burn", "CawGates", "Faeries", "Rally", "Spy"];
const HUMAN: PlayerSeatV1 = PlayerSeatV1::P0;

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Search {
    #[default]
    Off,
    Fast,
    Deep,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Load {
        source: Box<ExpandedModelSourceV1>,
    },
    NewGame {
        decks: [String; 2],
        starting_seat: u8,
        seed: String,
        bot_seed: String,
        #[serde(default)]
        search: Search,
        #[serde(default)]
        timed: bool,
    },
    Answer {
        prompt_seq: u64,
        action_index: u32,
    },
}

#[derive(Default)]
struct Engine {
    policy: Option<FrozenPlayPolicyV1>,
    game: Option<Game>,
}

struct Game {
    session: FastActorSessionV1,
    human: HumanDecisionProjectorV1,
    pending: Option<u64>,
    search: Option<Box<PauperPlaySearchV1>>,
    timed: bool,
}

fn deck(name: &str) -> Result<ExpandedDeckListV1, String> {
    if !DECKS.contains(&name) {
        return Err("Select one of the six supported decks.".into());
    }
    let registered = checked_in_pauper_registered_deck_by_id_v1(name)
        .map_err(|_| "Could not load the registered deck.")?;
    let cards = registered.registered_configuration();
    Ok(ExpandedDeckListV1 {
        label: name.into(),
        mainboard: cards.mainboard().to_vec(),
        sideboard: cards.sideboard().to_vec(),
    })
}

impl Game {
    fn new(decks: [String; 2], starting_seat: u8, seed: u64) -> Result<Self, String> {
        if starting_seat > 1 {
            return Err("Invalid starting player.".into());
        }
        let registered = [deck(&decks[0])?, deck(&decks[1])?];
        let setup = PauperPriorityEpisodeV1 {
            full_priority: [true, false],
            episode: ExpandedEpisodeV1 {
                id: "basilisk-4-play".into(),
                seed,
                starting_player: starting_seat,
                learner_seat: 1,
                opponent: None,
                opponent_kind: None,
                opponent_search: None,
                selected: registered.clone(),
                registered,
                postboard: false,
                max_physical_decisions: 100_000,
                max_policy_steps: 1_000_000,
                runtime_rules: Some(EpisodeRuntimeRulesV1::ResolutionBoundaryLossTerminalV1),
                reset: None,
                opening: Some(PauperOpeningV1::LondonV1),
                mulligan_modes: Some([PauperMulliganModeV1::Learned; 2]),
                priority_windows: Some([
                    SeatPriorityWindowsV1::HarnessV2,
                    SeatPriorityWindowsV1::ActionWindowsV1,
                ]),
                london_keep_offset: None,
                deck_format: None,
                max_stack_objects: None,
                cube_flat_action_contract: false,
                flat_v9: false,
                hand_knowledge_by_name_v2: false,
            },
        };
        // Start with the kernel's validated full-priority surface. The human
        // projector owns subsequent step binding and action index translation.
        let mut session = setup.start()?.session().clone();
        session.enable_hand_knowledge_by_name_v2()?;
        Ok(Self {
            session,
            human: HumanDecisionProjectorV1::new_pauper_v4(HUMAN),
            pending: None,
            search: None,
            timed: false,
        })
    }

    fn answer(&mut self, prompt_seq: u64, action_index: u32) -> Result<(), String> {
        if self.pending != Some(prompt_seq) {
            return Err("This choice has already changed.".into());
        }
        self.human
            .submit(
                &mut self.session,
                HumanActionRequestV1 {
                    prompt_seq,
                    action_index,
                },
            )
            .map_err(|error| error.to_string())?;
        self.pending = None;
        Ok(())
    }

    fn finished(&self, terminal: RlSessionTerminalV1) -> Value {
        let state = self.session.game_state();
        let result = match terminal.terminal_classification {
            TerminalClassificationV1::Natural => match terminal.winner {
                Some(PlayerSeatV1::P0) => "win",
                Some(PlayerSeatV1::P1) => "loss",
                None => "draw",
            },
            TerminalClassificationV1::Halted => "halted",
            TerminalClassificationV1::Truncated => "limit",
        };
        let mut frame = json!({"result":result, "turn":state.turn,
              "life":[state.players[0].life, state.players[1].life]});
        // Only aggregate work after the game. Never expose a search tree,
        // candidate, sampled world or per-decision score.
        if let Some(search) = &self.search {
            frame["searchWork"] = json!({
                "transitions": search.transitions(),
                "switches": search.switches(),
            });
        }
        frame
    }

    fn prompt(&mut self, decision: HumanDecisionV1) -> Result<Value, String> {
        let actions = self
            .session
            .diagnostic_current_action_semantics()
            .ok_or("No actions available.")?;
        // Only this boolean leaves the module. Indices in the projected menu
        // can differ from the order in which the engine offered the actions.
        let can_auto_pass = actions.iter().any(|a| matches!(a, Action::Pass { .. }))
            && actions.iter().all(|a| {
                matches!(
                    a,
                    Action::Pass { .. }
                        | Action::ActivateManaAbility { .. }
                        | Action::ActivateLandTypeManaV1 { .. }
                        | Action::ActivateManaAbilityWithTwoCostTargetsV1 { .. }
                )
            });
        let opening = self
            .session
            .game_state()
            .london_mulligans_v1
            .as_ref()
            .filter(|opening| !opening.is_complete())
            .map(|opening| json!({"counts":opening.counts(), "kept":opening.kept()}));
        self.pending = Some(decision.prompt_seq);
        Ok(json!({"prompt":decision,"opening":opening,"canAutoPass":can_auto_pass}))
    }

    fn advance(&mut self, bot: &mut FrozenPlayPolicyV1) -> Result<Value, String> {
        let mut thinking = Duration::ZERO;
        let mut frame = loop {
            let decision = match self.session.current_response() {
                FastActorResponseV1::Terminal(t) => break self.finished(t),
                FastActorResponseV1::Decision(d) => d,
            };
            let index = if decision.acting_player == HUMAN {
                if decision.legal_action_count != 1 {
                    let visible = self
                        .human
                        .project_current(&self.session, decision)
                        .map_err(|e| e.to_string())?;
                    break self.prompt(visible)?;
                }
                0 // Sole legal human reply, including forced passes.
            } else {
                // Time only actual policy work. Loading, UI and forced human
                // replies are outside the bot clock. Search uses fixed work
                // so a different device speed cannot change a restored move.
                let start = self.timed.then(Instant::now);
                let selected = match &mut self.search {
                    Some(search) => search.select(bot, &self.session),
                    None => bot.select_fast_session_v1(&self.session),
                }
                .map_err(|_| "Basilisk could not select a legal action.")?;
                if let Some(start) = start {
                    thinking += start.elapsed();
                }
                selected
            };
            self.session
                .step(decision.episode_id, decision.step, index)
                .map_err(|_| "The game could not advance.")?;
        };
        if self.timed {
            frame["botMillis"] = json!(thinking.as_secs_f64() * 1000.0);
        }
        Ok(frame)
    }
}

impl Engine {
    fn call(&mut self, request: Request) -> Result<Value, String> {
        if let Request::Load { source } = request {
            if self.policy.is_some() || source.checkpoint.is_some() {
                return Err("Unexpected policy request.".into());
            }
            let (policy, identity) = load_expanded_inference_v1(&source)?;
            if identity.feature_schema_version != "actor-relative-v10-python-1"
                || identity.model.weights_sha256 != WEIGHTS
            {
                return Err("Basilisk 4 weights or features differ.".into());
            }
            self.policy = Some(policy);
            return Ok(json!({"bot":"Basilisk 4","decks":DECKS}));
        }
        let bot = self.policy.as_mut().ok_or("Load Basilisk first.")?;
        match request {
            Request::NewGame {
                decks,
                starting_seat,
                seed,
                bot_seed,
                search,
                timed,
            } => {
                let seed = seed.parse().map_err(|_| "Invalid deal.")?;
                let bot_seed = bot_seed.parse().map_err(|_| "Invalid policy seed.")?;
                let mut game = Game::new(decks, starting_seat, seed)?;
                game.timed = timed;
                match search {
                    Search::Off => bot.reset_sampling_v1([0, bot_seed]),
                    Search::Fast | Search::Deep => {
                        game.search = Some(Box::new(
                            PauperPlaySearchV1::new(bot, bot_seed, matches!(search, Search::Deep))
                                .map_err(|_| "Could not start Basilisk search.")?,
                        ));
                    }
                }
                self.game = Some(game);
            }
            Request::Answer {
                prompt_seq,
                action_index,
            } => {
                self.game
                    .as_mut()
                    .ok_or("Start a game first.")?
                    .answer(prompt_seq, action_index)?;
            }
            Request::Load { .. } => unreachable!(),
        }
        self.game
            .as_mut()
            .ok_or("Start a game first.")?
            .advance(bot)
    }
}
