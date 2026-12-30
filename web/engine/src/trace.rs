mod labels;

use std::collections::BTreeMap;

use mtg_kernel::card_def::{card_id_by_name, CardType, CARD_DEFS};
use mtg_kernel::engine::{effective_power, effective_toughness, object_has_type};
use mtg_kernel::fast_sampler::splitmix64_first;
use mtg_kernel::ids::{ObjectId, PlayerId};
use mtg_kernel::mana::Pip;
use mtg_kernel::priority_action_windows_v1::SeatPriorityWindowsV1;
use mtg_kernel::rl::PlayerSeatV1;
use mtg_kernel::rl_session::{FastActorResponseV1, FastActorSessionV1};
use mtg_kernel::sideboard::checked_in_pauper_registered_deck_by_id_v1;
use mtg_kernel::sideboard_play_policy_v1::FrozenPlayPolicyV1;
use mtg_kernel::state::{GameState, StackItemKind, Step};
use serde_json::{json, Value};

use crate::{BOT_STATE, KERNEL_COMMIT};

const DECKS: [(&str, &str); 8] = [
    ("Wildfire", "Wildfire"),
    ("Rally", "Rally"),
    ("Affinity", "Affinity"),
    ("Elves", "Elves"),
    ("Spy", "Spy"),
    ("Burn", "Burn"),
    ("CawGates", "Caw Gates"),
    ("Faeries", "Faeries"),
];

fn identity() -> Value {
    json!({"kernel_commit": KERNEL_COMMIT, "bot": "Basilisk 3", "bot_state_sha256": BOT_STATE})
}

fn mainboard(id: &str) -> Result<Vec<u16>, String> {
    if !DECKS.iter().any(|&(deck, _)| deck == id) {
        return Err(format!("unknown deck: {id}"));
    }
    let deck = checked_in_pauper_registered_deck_by_id_v1(id)
        .map_err(|error| format!("deck {id}: {error:?}"))?;
    Ok(deck.registered_configuration().mainboard().to_vec())
}

pub fn info() -> Result<Value, String> {
    let mut decks = Vec::new();
    for (id, name) in DECKS {
        let mut counts = BTreeMap::new();
        for card in mainboard(id)? {
            *counts.entry(card_name(card)).or_insert(0u32) += 1;
        }
        let list: Vec<_> = counts
            .into_iter()
            .map(|(card, count)| json!({"card":card,"count":count}))
            .collect();
        decks.push(json!({"id":id,"name":name,"mainboard":list}));
    }
    Ok(json!({"engine":identity(),"decks":decks}))
}

pub struct Game {
    seed: u64,
    decks: [String; 2],
    starting_seat: u8,
    session: FastActorSessionV1,
}

impl Game {
    pub fn new(seed: u64, decks: [String; 2], starting_seat: u8) -> Result<Self, String> {
        if starting_seat > 1 {
            return Err("starting_seat must be 0 or 1".into());
        }
        let mainboards = [mainboard(&decks[0])?, mainboard(&decks[1])?];
        let session = FastActorSessionV1::reset_with_explicit_decks_and_limits_flat_action_v3_environment_v2_with_starting_player_and_windows_v1(
            1,
            seed,
            100_000,
            1_000_000,
            decks.clone(),
            mainboards,
            PlayerId(starting_seat),
            [SeatPriorityWindowsV1::HarnessV2; 2],
        )
        .map_err(|error| format!("reset: {error:?}"))?;
        Ok(Self {
            seed,
            decks,
            starting_seat,
            session,
        })
    }

    pub fn play(
        mut self,
        policy: &mut FrozenPlayPolicyV1,
        reference_sampler: bool,
    ) -> Result<Value, String> {
        use mtg_kernel::state::SplitMix64;

        let seeds = [
            self.seed ^ 0xD3A0_7A9E_0000_0001,
            self.seed ^ 0xD3A0_7A9E_0000_0002,
        ];
        policy.reset_sampling_v1(seeds);
        let mut rng = seeds.map(SplitMix64::seed);
        let mut cards = Cards::default();
        let mut frames = Vec::new();
        let terminal = loop {
            let decision = match self.session.current_response() {
                FastActorResponseV1::Decision(decision) => decision,
                FastActorResponseV1::Terminal(terminal) => break terminal,
            };
            let menu = self
                .session
                .diagnostic_current_action_semantics()
                .ok_or("missing menu")?;
            let scores = policy.score_fast_session_v1(&self.session)?;
            let masses = policy.deployed_masses_v1(&scores.logits)?;
            if masses.len() != menu.len() || masses.len() != decision.legal_action_count as usize {
                return Err("candidate and sampler counts differ".into());
            }
            let actor = seat(decision.acting_player);
            // This is the deployed sampler's two SplitMix64 calls and its strict
            // inverse CDF. Even a one-action decision advances the seat stream.
            let draw = u128::from(splitmix64_first(rng[usize::from(actor)].next_u64()));
            let mut cumulative = 0;
            let index = masses
                .iter()
                .position(|mass| {
                    cumulative += mass;
                    draw < cumulative
                })
                .ok_or("empty deployed distribution")?;
            if reference_sampler && policy.select_fast_session_v1(&self.session)? as usize != index
            {
                return Err("mass-based selection differs from the pinned policy sampler".into());
            }

            let before = self.session.game_state();
            let (phase, step) = phase_step(before.step);
            let forced = menu.len() == 1;
            let choice = labels::describe(&menu[index], before, &mut cards, index);
            let mut frame = json!({
                "turn": before.turn,
                "phase": phase,
                "step": step,
                "active_seat": before.active_player.0,
                "actor": actor,
                "forced": forced,
                "choice": choice,
            });
            if !forced {
                let mut order: Vec<_> = (0..masses.len()).collect();
                order.sort_unstable_by_key(|&i| (std::cmp::Reverse(masses[i]), i));
                frame["candidates"] = Value::Array(order.into_iter().take(5).map(|i| {
                    let action = labels::describe(&menu[i], before, &mut cards, i);
                    let mut candidate = json!({"index":i,"label":action["label"],"p":masses[i] as f64 / 18_446_744_073_709_551_616.0});
                    if let Some(targets) = action.get("targets") {
                        candidate["targets"] = targets.clone();
                    }
                    candidate
                }).collect());
            }
            self.session
                .step(decision.episode_id, decision.step, index as u32)
                .map_err(|error| format!("step: {error:?}"))?;
            frame["state"] = visible_state(self.session.game_state(), &mut cards);
            frames.push(frame);
        };
        let state = self.session.game_state();
        Ok(json!({
            "schema": "mtgk-live-trace/1",
            "engine": identity(),
            "seed": self.seed.to_string(),
            "decks": self.decks,
            "starting_seat": self.starting_seat,
            "cards": cards.0,
            "frames": frames,
            "result": {
                "winner": terminal.winner.map(seat),
                "reason": terminal.terminal_reason,
                "turn": state.turn,
                "life": [state.players[0].life, state.players[1].life],
                "decisions": terminal.policy_step_count,
                "physical_decisions": terminal.physical_decision_count,
                "compute_ms": 0,
            }
        }))
    }
}

pub(super) fn seat(seat: PlayerSeatV1) -> u8 {
    match seat {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}

fn phase_step(step: Step) -> (&'static str, &'static str) {
    match step {
        Step::Untap => ("beginning", "untap"),
        Step::Upkeep => ("beginning", "upkeep"),
        Step::Draw => ("beginning", "draw"),
        Step::Main1 => ("precombat_main", "main1"),
        Step::BeginCombat => ("combat", "begin_combat"),
        Step::DeclareAttackers => ("combat", "declare_attackers"),
        Step::DeclareBlockers => ("combat", "declare_blockers"),
        Step::CombatDamage => ("combat", "combat_damage"),
        Step::EndCombat => ("combat", "end_combat"),
        Step::Main2 => ("postcombat_main", "main2"),
        Step::End => ("ending", "end"),
        Step::Cleanup => ("ending", "cleanup"),
    }
}

fn card_name(id: u16) -> &'static str {
    let card = &CARD_DEFS[usize::from(id)];
    if card.name == "Sacred Cat Embalmed Token" {
        "Sacred Cat"
    } else if card.is_token {
        card.name.strip_suffix(" Token").unwrap_or(card.name)
    } else {
        card.name
    }
}

#[derive(Default)]
struct Cards(BTreeMap<&'static str, Value>);

impl Cards {
    fn printed(&mut self, id: u16) -> &'static str {
        let name = card_name(id);
        self.0.entry(name).or_insert_with(|| {
            let card = &CARD_DEFS[usize::from(card_id_by_name(name).unwrap_or(id))];
            let types: Vec<_> = card.types.iter().map(|kind| format!("{kind:?}")).collect();
            let mut row = json!({"name":name,"types":types});
            if card.is_token {
                row["token"] = json!(true);
            } else if !card.is_land {
                let mut mana = "{X}".repeat(usize::from(card.cost.x_count));
                if card.cost.generic != 0 {
                    mana.push_str(&format!("{{{}}}", card.cost.generic));
                }
                for pip in card.cost.pips {
                    let symbol = match pip {
                        Pip::Colored(color) => format!("{{{color:?}}}"),
                        Pip::Hybrid(a, b) => format!("{{{a:?}/{b:?}}}"),
                        Pip::Phyrexian(color) | Pip::PhyrexianAnyColor(color) => {
                            format!("{{{color:?}/P}}")
                        }
                    };
                    mana.push_str(&symbol);
                }
                row["mana_cost"] = json!(if mana.is_empty() { "{0}" } else { &mana });
            }
            if let Some(power) = card.power {
                row["power"] = json!(power);
            }
            if let Some(toughness) = card.toughness {
                row["toughness"] = json!(toughness);
            }
            row
        });
        name
    }

    fn face_down(&mut self) -> &'static str {
        const NAME: &str = "Face-down card";
        self.0
            .entry(NAME)
            .or_insert_with(|| json!({"name":NAME,"types":[]}));
        NAME
    }

    fn visible(&mut self, state: &GameState, id: ObjectId) -> &'static str {
        let object = &state.objects[id];
        if object.v4.face_down_v1.is_some() {
            self.face_down()
        } else {
            self.printed(object.card_def)
        }
    }

    fn object(&mut self, state: &GameState, id: ObjectId) -> Value {
        let object = &state.objects[id];
        let mut row = json!({"id":id.0,"card":self.visible(state,id)});
        if CARD_DEFS[usize::from(object.card_def)].is_token {
            row["token"] = json!(true);
        } else if object.spell_copy_origin.is_none() {
            row["uid"] = json!(id.0);
        }
        row
    }
}

fn visible_state(state: &GameState, cards: &mut Cards) -> Value {
    let combat = &state.engine.combat;
    let players = std::array::from_fn::<_, 2, _>(|seat| {
        let player = &state.players[seat];
        let hand: Vec<_> = player
            .hand
            .iter()
            .map(|&id| cards.object(state, id))
            .collect();
        let battlefield: Vec<_> = player
            .battlefield
            .iter()
            .map(|&id| {
                let object = &state.objects[id];
                let mut row = cards.object(state, id);
                row["tapped"] = json!(object.tapped);
                if combat.attackers.contains(&id) {
                    row["attacking"] = json!(true);
                }
                if let Some((attacker, _)) = combat
                    .blocked_by
                    .iter()
                    .find(|(_, blockers)| blockers.contains(&id))
                {
                    row["blocking"] = json!(attacker.0);
                }
                if object_has_type(state, id, CardType::Creature) {
                    row["power"] = json!(effective_power(state, id));
                    row["toughness"] = json!(effective_toughness(state, id));
                    row["summoning_sick"] = json!(object.summoning_sick);
                }
                if object.damage != 0 {
                    row["damage"] = json!(object.damage);
                }
                if object.counters.any() {
                    let mut counters = json!(object.counters);
                    counters
                        .as_object_mut()
                        .expect("counter record")
                        .retain(|_, count| count.as_i64() != Some(0));
                    row["counters"] = counters;
                }
                row
            })
            .collect();
        let graveyard: Vec<_> = player
            .graveyard
            .iter()
            .map(|&id| cards.object(state, id))
            .collect();
        let exile: Vec<_> = state
            .exile
            .iter()
            .filter(|&&id| state.objects[id].owner.0 as usize == seat)
            .map(|&id| cards.object(state, id))
            .collect();
        let mut row = json!({
            "life":player.life, "library":player.library.len(),
            "hand":hand, "battlefield":battlefield, "graveyard":graveyard, "exile":exile,
        });
        if player.poison_counters.0 != 0 {
            row["poison"] = json!(player.poison_counters.0);
        }
        row
    });
    let stack: Vec<_> = state.stack.iter().map(|item| {
        let card = cards.visible(state,item.source);
        let label = match item.kind {
            StackItemKind::Spell => card.to_owned(),
            StackItemKind::ActivatedAbility => format!("{card} ability"),
            StackItemKind::TriggeredAbility => format!("{card} trigger"),
            StackItemKind::MadnessOffer => format!("{card} madness"),
        };
        json!({"id":item.v4.stack_item_id.0,"label":label,"controller":item.controller.0,"card":card})
    }).collect();
    json!({"players":players,"stack":stack})
}
