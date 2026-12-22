mod trace;

mod abi;

use mtg_kernel::expanded_deck_training_v1::{load_expanded_inference_v1, ExpandedModelSourceV1};
use mtg_kernel::sideboard_play_policy_v1::FrozenPlayPolicyV1;
use serde::Deserialize;
use serde_json::{json, Value};

const KERNEL_COMMIT: &str = "b10699af92d264783ad3d8ecb7188afb8c5f13ce";
const BOT_STATE: &str = "36ac3d34e7a7a87acc1a08193f83e6e94ba741b7908bb1197c1309919d5f0553";

const LEAN_PADDED_WEIGHTS: &str =
    "afa151f2700ad8b047fa61bb71d411256759ca626a617e3b9784896d544627ba";
const FEATURE_SCHEMA: &str = "actor-relative-v10-python-1";

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Load {
        source: ExpandedModelSourceV1,
        #[serde(default)]
        reference_checkpoint: bool,
    },
    Info,
    NewGame {
        seed: String,
        decks: [String; 2],
        starting_seat: u8,
    },
    PlayOut,
}

#[derive(Default)]
struct Engine {
    policy: Option<FrozenPlayPolicyV1>,
    game: Option<trace::Game>,
    reference_sampler: bool,
}

impl Engine {
    fn call(&mut self, request: Request) -> Result<Value, String> {
        match request {
            Request::Load {
                source,
                reference_checkpoint,
            } => {
                if self.policy.is_some() {
                    return Err("Basilisk is already loaded".into());
                }
                if source.checkpoint.is_some() != reference_checkpoint {
                    return Err("unexpected checkpoint mode".into());
                }
                let (policy, identity) = load_expanded_inference_v1(&source)?;
                if reference_checkpoint && identity.state_sha256 != BOT_STATE {
                    return Err("Basilisk checkpoint state SHA-256 differs".into());
                }
                if identity.feature_schema_version != FEATURE_SCHEMA
                    || (!reference_checkpoint
                        && identity.model.weights_sha256 != LEAN_PADDED_WEIGHTS)
                {
                    return Err("Basilisk feature contract or inference weights differ".into());
                }
                self.policy = Some(policy);
                self.reference_sampler = reference_checkpoint;
                trace::info()
            }
            Request::Info => trace::info(),
            Request::NewGame {
                seed,
                decks,
                starting_seat,
            } => {
                if self.policy.is_none() {
                    return Err("load Basilisk first".into());
                }
                if seed.is_empty() || !seed.bytes().all(|byte| byte.is_ascii_digit()) {
                    return Err("seed must be a decimal u64 string".into());
                }
                let seed = seed.parse().map_err(|_| "seed exceeds u64")?;
                self.game = Some(trace::Game::new(seed, decks, starting_seat)?);
                Ok(json!({"ready": true}))
            }
            Request::PlayOut => {
                let policy = self.policy.as_mut().ok_or("load Basilisk first")?;
                let game = self.game.take().ok_or("start a game first")?;
                game.play(policy, self.reference_sampler)
            }
        }
    }
}
