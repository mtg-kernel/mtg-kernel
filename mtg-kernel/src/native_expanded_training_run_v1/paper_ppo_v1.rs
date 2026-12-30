//! Opt-in synchronized collection for the two paper learners. One invocation
//! owns one complete schedule. The trainer serves frozen weights until the
//! terminal frame, which carries the whole block's GAE targets in game order.
//! This private pipe and its opening receipts must never reach a policy.
//! See docs/research/paper_ppo_trainer_v1.md.

mod flat;
mod schedule;
mod wire;

use crate::expanded_deck_training_v1::{opening_receipt_v1::OpeningReceiptV1, paper_gae_v1};
use crate::fast_sampler::WideCategoricalScratchV1;
use crate::paired_bo1_harness_v1::paired_policy_seeds_v1;
use crate::rl::{PlayerSeatV1, TerminalClassificationV1};
use crate::rl_session::{FastActorDecisionV1, FastActorResponseV1, FastActorSessionV1};
use crate::state::SplitMix64;
use schedule::{Config, Entry, Job};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

#[derive(Serialize)]
struct GameReceipt {
    opening: OpeningReceiptV1,
    steps: [u64; 2],
    decisions: [u64; 2],
    reward: i8,
}

struct ResultRow {
    receipt: GameReceipt,
    values: Vec<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Score {
    logits: Vec<f32>,
    value: f32,
}

struct Game {
    ordinal: usize,
    session: FastActorSessionV1,
    rng: [SplitMix64; 2],
    receipt: GameReceipt,
    values: Vec<f32>,
}

fn seat(d: FastActorDecisionV1) -> u8 {
    match d.acting_player {
        PlayerSeatV1::P0 => 0,
        PlayerSeatV1::P1 => 1,
    }
}

impl Game {
    fn start(ordinal: usize, entry: &Entry) -> Result<Self, String> {
        let (mut session, opening) = entry.episode.start_with_opening_receipt_v1()?;
        session.enable_hand_knowledge_by_name_v2()?;
        session.set_combat_decisions_by_player_v1(entry.combat)?;
        Ok(Self {
            ordinal,
            session,
            rng: paired_policy_seeds_v1(opening.deal_seed).map(SplitMix64::seed),
            receipt: GameReceipt {
                opening,
                steps: [0; 2],
                decisions: [0; 2],
                reward: 0,
            },
            values: Vec::new(),
        })
    }

    fn decision(&self) -> Result<FastActorDecisionV1, String> {
        match self.session.current_response() {
            FastActorResponseV1::Decision(d) => Ok(d),
            FastActorResponseV1::Terminal(_) => Err(format!(
                "unexpected terminal before prompt in game {}",
                self.ordinal
            )),
        }
    }

    fn answer(
        &mut self,
        score: Score,
        sampler: &mut WideCategoricalScratchV1,
    ) -> Result<(u32, bool), String> {
        let d = self.decision()?;
        let actor = seat(d);
        let index = usize::from(actor);
        if score.logits.len() != d.legal_action_count as usize
            || !score.value.is_finite()
            || !score.logits.iter().all(|l| l.is_finite())
        {
            return Err("invalid paper score or legal width".into());
        }
        // The legacy V4 sampler draws once from the physical seat, even
        // for a singleton menu. A self-play opponent never owns learner rows.
        let selected = sampler
            .sample(&score.logits, self.rng[index].next_u64())
            .map_err(|e| e.to_string())? as u32;
        self.receipt.steps[index] += 1;
        if d.substep_index == 0 {
            self.receipt.decisions[index] += 1;
            if actor == self.receipt.opening.learner_seat {
                self.values.push(score.value);
            }
        }
        let next = self
            .session
            .step(d.episode_id, d.step, selected)
            .map_err(|e| e.to_string())?;
        let done = if let FastActorResponseV1::Terminal(end) = next {
            let rewards = match end.winner {
                Some(PlayerSeatV1::P0) => [1, -1],
                Some(PlayerSeatV1::P1) => [-1, 1],
                None => [0, 0],
            };
            if end.terminal_classification != TerminalClassificationV1::Natural
                || end.terminal_reward != rewards
                || end.policy_step_count != self.receipt.steps.iter().sum::<u64>()
                || end.physical_decision_count != self.receipt.decisions.iter().sum::<u64>()
            {
                return Err(format!(
                    "incomplete or inconsistent paper game {} at step {} ({:?})",
                    self.ordinal, d.step, end.terminal_classification
                ));
            }
            self.receipt.reward = rewards[usize::from(self.receipt.opening.learner_seat)] as i8;
            true
        } else {
            false
        };
        Ok((selected, done))
    }
}

/// The order of completion need not be the order of the schedule. Only
/// learner groups are normalized. Even a development panel with all
/// natural endings may never manufacture training targets.
fn finish(
    job: Job,
    results: Vec<Option<ResultRow>>,
) -> Result<(Vec<GameReceipt>, Vec<[f32; 2]>), String> {
    let expected = match job {
        Job::Training { .. } => schedule::GAMES,
        Job::Development { .. } => 972,
    };
    if results.len() != expected {
        return Err("incomplete paper schedule".into());
    }
    let mut games = Vec::with_capacity(expected);
    let mut values = Vec::new();
    let mut rewards = Vec::new();
    let mut ordinals = Vec::new();
    for (i, result) in results.into_iter().enumerate() {
        let result = result.ok_or("missing paper game")?;
        let seat = usize::from(result.receipt.opening.learner_seat);
        if result.receipt.decisions[seat] != result.values.len() as u64 {
            return Err("physical decision count disagrees with the learner values".into());
        }
        if matches!(job, Job::Training { .. }) {
            rewards.extend(std::iter::repeat_n(
                result.receipt.reward,
                result.values.len(),
            ));
            ordinals.extend(std::iter::repeat_n(i, result.values.len()));
            values.extend(result.values);
        }
        games.push(result.receipt);
    }
    let targets = match job {
        Job::Training { .. } => paper_gae_v1(&values, &rewards, &ordinals)?,
        Job::Development { .. } => Vec::new(),
    };
    Ok((games, targets))
}

/// The caller owns the model and is the only writer of a checkpoint.
/// Check mode emits one real batch of first menus and never answers one.
pub fn serve(mut input: impl Read, mut output: impl Write, check_only: bool) -> Result<(), String> {
    let config: Config = wire::read(&mut input)?;
    let schedule = config.checked()?;
    let mut games = Vec::with_capacity(config.width);
    let mut results: Vec<Option<ResultRow>> = (0..schedule.len()).map(|_| None).collect();
    let mut next = 0;
    let mut sampler = WideCategoricalScratchV1::default();
    let mut batch = wire::Batch::default();
    let mut selected = Vec::new();
    let mut round = 0u64;
    loop {
        while games.len() < config.width && next < schedule.len() {
            games.push(Game::start(next, &schedule[next])?);
            next += 1;
        }
        if games.is_empty() {
            break;
        }
        let request = batch.send(&mut output, &games, &schedule, round, &selected)?;
        if check_only {
            return Ok(());
        }
        let scores = wire::scores(&mut input, &request, games.len())?;
        selected.clear();
        // Apply in issue order and retain that order as slots become free.
        let mut pending = Vec::with_capacity(config.width);
        for (mut game, score) in games.into_iter().zip(scores) {
            let (pick, done) = game.answer(score, &mut sampler)?;
            selected.push(pick);
            if done {
                results[game.ordinal] = Some(ResultRow {
                    receipt: game.receipt,
                    values: game.values,
                });
            } else {
                pending.push(game);
            }
        }
        games = pending;
        round += 1;
    }
    let (receipts, targets) = finish(config.job, results)?;
    wire::complete(
        &mut output,
        round,
        &selected,
        &config.schedule_sha256,
        receipts,
        targets,
    )
}

#[cfg(all(test, not(feature = "limited-fdn-fixtures")))]
mod tests;
