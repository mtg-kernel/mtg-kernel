//! Untimed paired search for a human playing P0 against Basilisk on P1.
//! Adapted from Spellbench play-v1.2.1, tools/basilisk/fast/{fast.rs,install.py}.
//! The same MIT notice covers the accompanying public-prior and test adaptations.

// MIT License
//
// Copyright (c) 2026 the maintainer Maiorino
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.

use super::play::{self, acting, decision, Counters, End, Meter, PlayErr};
use super::seeds::{Purpose, RootSeeds};
use super::value_leaf::{units, UNIT};
use super::world::{apply_fast_prior, DeckPrior};
use crate::ids::PlayerId;
use crate::rl::ActionSemanticV1 as Action;
use crate::rl_session::{FastActorSessionV1 as Session, V4SearchSampleMode, V4SearchStateErrorV1};
use crate::sideboard_play_policy_v1::{FrozenPlayPolicyV1 as Policy, FRESH_FEATURE_IDENTITY_V7};

const WIN: i32 = 1000;
const CAP: u64 = 16_000;
const CHECKS: u64 = 4;

const MODEL: &str = "basilisk-fast-v1";
const BOT: PlayerId = PlayerId::P1;

#[derive(Clone, Copy)]
struct Search {
    proposal: u32,
    check: u32,
    cap: u64,
}

const FAST: Search = Search {
    proposal: 8,
    check: 16,
    cap: CAP,
};
const DEEP: Search = Search {
    proposal: 16,
    check: 32,
    cap: CAP * 2,
};

/// One untimed game. Use the same loaded policy for all live decisions.
/// Only speculative branches run on the two independent sampling forks.
pub struct PauperPlaySearchV1 {
    stream: String,
    eligible: u64,
    switches: u64,
    us: Policy,
    them: Policy,
    prior: DeckPrior,
    search: Search,
    meter: Meter,
}

impl PauperPlaySearchV1 {
    /// Initialize the policy streams from the saved bot seed, independent of
    /// the deal. Search has a deterministic transition budget per game.
    pub fn new(live: &mut Policy, bot_seed: u64, deep: bool) -> Result<Self, String> {
        if live.feature_identity_v1() != FRESH_FEATURE_IDENTITY_V7
            || live.runtime_sampler_identity_v1()
                != crate::fast_sampler::WIDE_CATEGORICAL_SAMPLER_VERSION_V1
        {
            return Err("Pauper search requires a sampled-wide London policy".into());
        }
        // Native sampler diagnostics can write private game states.
        #[cfg(not(target_arch = "wasm32"))]
        if std::env::var_os("MTG_V4_SEARCH_FAILURE_STATE").is_some()
            || std::env::var_os("MTG_V4_SEARCH_BOUNDARY_FAILURE_STATE").is_some()
        {
            return Err("Pauper search requires state dumps to be disabled".into());
        }
        let us = live.fork_for_search_v1()?;
        let them = live.fork_for_search_v1()?;
        let seeds = RootSeeds {
            model: MODEL.into(),
            root: format!("human/{bot_seed:016x}/{}", BOT.0),
        };
        live.reset_sampling_v1(seeds.policy("live", 0, "actor"));
        let search = if deep { DEEP } else { FAST };
        Ok(Self {
            stream: seeds.root,
            eligible: 0,
            switches: 0,
            us,
            them,
            // All nine public registered main decks, independent of the match.
            prior: DeckPrior::new(&(0..9).collect::<Vec<_>>()),
            search,
            meter: Meter::new(search.cap),
        })
    }

    /// Number of simulated steps charged in this game.
    pub fn transitions(&self) -> u64 {
        self.meter.spent
    }

    /// Number of alternatives chosen after all confirmation pairs.
    pub fn switches(&self) -> u64 {
        self.switches
    }

    /// Select one native action at the current bot decision. Call once per
    /// decision. Internal errors must not disclose a sampled world's details.
    pub fn select(&mut self, live: &mut Policy, root: &Session) -> Result<u32, String> {
        let d = decision(root).ok_or("No active decision")?;
        if acting(&d) != BOT || !root.game_state().hand_knowledge_by_name_v2 {
            return Err("Pauper search requires P1 and name-level hand knowledge".into());
        }
        self.pick(live, root, d.legal_action_count)
            .map_err(|_| "Pauper search failed".into())
    }

    fn pick(&mut self, live: &mut Policy, root: &Session, count: u32) -> Result<u32, PlayErr> {
        if count < 2 {
            return Ok(0);
        }
        if root.pauper_london_pending_v1() || self.meter.spent >= self.meter.cap {
            return live.select_fast_session_v1(root).map_err(PlayErr::Fault);
        }
        // Take the deployed draw and its raw scores without cloning the tensor.
        let (raw, scores) = live
            .select_training_offset_typed_v4(root, None)
            .map_err(|e| PlayErr::Fault(e.into()))?;
        self.eligible += 1;
        let menu = root
            .diagnostic_current_action_semantics()
            .ok_or_else(|| PlayErr::Fault("missing menu".into()))?;
        if menu.len() != count as usize
            || scores.logits.len() != menu.len()
            || raw >= count
            || !scores.value.is_finite()
            || !scores.logits.iter().all(|v| v.is_finite())
        {
            return Err(PlayErr::Fault("invalid live scores".into()));
        }
        let Some(tactical) = tactical(&menu) else {
            return Ok(raw);
        };
        let Some(other) = alternative(raw, &scores.logits, scores.value, tactical) else {
            return Ok(raw);
        };
        // A sampler refusal must not reveal which of two interchangeable
        // cards activated ninjutsu. Follow the policy for either copy.
        if opponent_hand_ability(root.game_state(), BOT) {
            return Ok(raw);
        }
        let seeds = RootSeeds {
            model: MODEL.into(),
            root: format!("{}/{}", self.stream, self.eligible),
        };
        match self.confirm(root, &seeds, [raw, other]) {
            Ok(true) => {
                self.switches += 1;
                Ok(other)
            }
            Ok(_) | Err(PlayErr::Truncated) => Ok(raw),
            Err(e) => Err(e),
        }
    }

    fn confirm(
        &mut self,
        root: &Session,
        seeds: &RootSeeds,
        moves: [u32; 2],
    ) -> Result<bool, PlayErr> {
        let Some(delta) = self.pair(root, seeds, moves, "proposal", 0, self.search.proposal)?
        else {
            return Ok(false);
        };
        if delta < 30 {
            return Ok(false);
        }
        let (mut gain, mut loss) = (0, 0);
        for i in 0..CHECKS {
            let Some(delta) = self.pair(root, seeds, moves, "check", i, self.search.check)? else {
                return Ok(false);
            };
            gain += delta.max(0);
            loss += (-delta).max(0);
            let left = (CHECKS - i - 1) as i32;
            if (i == 1 && gain <= loss) || !accepts(gain + WIN * left, loss) {
                return Ok(false);
            }
        }
        Ok(accepts(gain, loss))
    }

    fn pair(
        &mut self,
        root: &Session,
        seeds: &RootSeeds,
        moves: [u32; 2],
        phase: &str,
        index: u64,
        horizon: u32,
    ) -> Result<Option<i32>, PlayErr> {
        let seed = seeds.get(Purpose::Select, phase, index, b"world");
        let Ok(mut world) = root.kernel_search_redeterminized_clone_hooked_v4(
            seed,
            V4SearchSampleMode::FutureChanceV3,
            |state, actor| {
                apply_fast_prior(state, actor, &self.prior, seed)
                    .map(|_| ())
                    .map_err(|_| V4SearchStateErrorV1::SampleHookRejected)
            },
            &mut None,
        ) else {
            return Ok(None);
        };
        if decision(&world) != decision(root) {
            return Err(PlayErr::Fault("sample changed decision".into()));
        }
        // Only the synthetic continuation switches the human seat to the
        // model's priority windows.
        world
            .pauper_play_continuation_v1()
            .map_err(PlayErr::Fault)?;
        // Give both moves the same hidden cards, future randomness and
        // per-seat policy draws. Consume the original sample on the second arm.
        let mut scores = [0; 2];
        for (j, branch) in [world.clone(), world].into_iter().enumerate() {
            self.us.reset_sampling_v1(seeds.policy(phase, index, "us"));
            self.them
                .reset_sampling_v1(seeds.policy(phase, index, "them"));
            let Some(score) = self.rollout(branch, moves[j], horizon)? else {
                return Ok(None);
            };
            scores[j] = score;
        }
        Ok(Some(scores[1] - scores[0]))
    }

    fn rollout(
        &mut self,
        mut session: Session,
        mut action: u32,
        horizon: u32,
    ) -> Result<Option<i32>, PlayErr> {
        let mut depth = 0;
        let mut d = decision(&session).ok_or_else(|| PlayErr::Fault("missing decision".into()))?;
        loop {
            self.meter.charge()?;
            session
                .step(d.episode_id, d.step, action)
                .map_err(|_| PlayErr::Fault("invalid continuation".into()))?;
            depth += 1;
            if let Some(end) = play::terminal(&session, BOT) {
                return match end {
                    End::Natural { win, draw } => Ok(Some(if win {
                        WIN
                    } else if draw {
                        WIN / 2
                    } else {
                        0
                    })),
                    End::NonNatural => Ok(None),
                };
            }
            d = decision(&session).ok_or_else(|| PlayErr::Fault("missing continuation".into()))?;
            let ours = acting(&d) == BOT;
            if depth >= horizon && ours && d.legal_action_count >= 2 {
                let v = self
                    .us
                    .score_fast_session_v1(&session)
                    .map_err(PlayErr::Fault)?
                    .value;
                let value = units(v).map_err(PlayErr::Fault)? as u64;
                return Ok(Some(((value * WIN as u64 + UNIT / 2) / UNIT) as i32));
            }
            let policy = if ours { &mut self.us } else { &mut self.them };
            action = play::act(policy, &session, &d, &mut Counters::default())?;
        }
    }
}

pub(crate) fn opponent_hand_ability(state: &crate::state::GameState, actor: PlayerId) -> bool {
    state
        .stack
        .iter()
        .chain(
            state
                .engine
                .pending_effect
                .as_ref()
                .map(|p| &p.resolving_item),
        )
        .any(|item| {
            item.v4.ability_source_contract.is_some_and(|source| {
                source.owner != actor && source.zone == crate::state::Zone::Hand
            })
        })
}

fn accepts(gain: i32, loss: i32) -> bool {
    gain - loss >= 90 && gain >= 2 * loss + 45
}

// The first non-mana, non-land, non-pass row determines the menu class.
fn tactical(menu: &[Action]) -> Option<bool> {
    for action in menu {
        match action {
            Action::Pass { .. } | Action::PlayLand { .. } | Action::ActivateManaAbility { .. } => {
                continue
            }
            Action::ChooseLondonMulligan { .. } | Action::ChooseLondonBottom { .. } => return None,
            Action::ChooseBlockerInclusion { .. }
            | Action::DeclareBlockersForAttacker { .. }
            | Action::ChooseAttackerInclusion { .. }
            | Action::DeclareAttackers { .. }
            | Action::ChooseTarget { .. }
            | Action::FinishTargetSelection { .. } => return Some(true),
            _ => return Some(false),
        }
    }
    None
}

fn alternative(raw: u32, logits: &[f32], value: f32, tactical: bool) -> Option<u32> {
    if value.abs() > 0.85 {
        return None;
    }
    let a = raw as usize;
    // Stable descending rank, excluding the sampled move.
    let b = (0..logits.len())
        .filter(|&i| i != a)
        .min_by(|&i, &j| logits[j].total_cmp(&logits[i]))?;
    (tactical || logits[a] - logits[b] <= 4.).then_some(b as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_work_limits() {
        assert_eq!((FAST.proposal, FAST.check, FAST.cap), (8, 16, 16_000));
        assert_eq!((DEEP.proposal, DEEP.check, DEEP.cap), (16, 32, 32_000));
    }

    #[test]
    fn unknown_opponent_registration_is_replaced_by_the_public_prior() {
        let mut worlds = ["Burn", "Elves"].map(|other| {
            Session::reset_with_decks_and_limits_flat_action_v3(
                1,
                52,
                4096,
                4096,
                ["Burn".into(), other.into()],
            )
            .unwrap()
        });
        let hidden = |session: &Session| {
            let state = session.game_state();
            let player = &state.players[1];
            player
                .hand
                .iter()
                .chain(&player.library)
                .map(|&id| state.objects.get(id).card_def)
                .collect::<Vec<_>>()
        };
        assert_ne!(hidden(&worlds[0]), hidden(&worlds[1]));
        let prior = DeckPrior::new(&(0..9).collect::<Vec<_>>());
        for session in &mut worlds {
            apply_fast_prior(
                session.kernel_search_state_mut_for_test_v1(),
                PlayerId::P0,
                &prior,
                72,
            )
            .unwrap();
        }
        assert_eq!(hidden(&worlds[0]), hidden(&worlds[1]));
    }

    #[test]
    fn ranking_ties_and_strict_skip_gates() {
        let scores = [5., 1., 1.];
        assert_eq!(alternative(0, &scores, 0.85, false), Some(1));
        assert_eq!(alternative(0, &scores, -0.851, true), None);
        assert_eq!(alternative(0, &[6., 1.], 0., false), None);
        assert_eq!(alternative(0, &[6., 1.], 0., true), Some(1));
        assert_eq!(alternative(1, &scores, -0.85, false), Some(0));
    }

    #[test]
    fn switch_needs_both_margins() {
        assert!(!accepts(89, 0));
        assert!(accepts(90, 0));
        assert!(!accepts(244, 100));
        assert!(accepts(245, 100));
    }
}
