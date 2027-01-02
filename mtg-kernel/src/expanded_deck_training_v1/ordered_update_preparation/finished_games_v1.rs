//! The replay check of finished games, made while the last games still run.
//!
//! An update replays every stored decision and requires the rollout's bits.
//! That needs only the finished game and the models that played it, so a
//! collection worker with no game left makes the check on its own thread,
//! with the models it holds, and keeps how far the game passed.
//!
//! The update still reads and hashes every file, validates every game, binds
//! its models and plans the same groups. It leaves out only the forwards of
//! decisions that passed under the same file hash and learner state hash. The
//! file records the training math and the opponent's state, and the update
//! refuses a file whose records differ from its own before it replays.
//!
//! Only passes are kept. A check that fails or panics leaves nothing behind
//! and is made again at its usual place, so errors, their texts and which
//! one is reported first stay the update's own.

use super::*;
use std::collections::HashMap;
use std::sync::{MutexGuard, Weak};

/// Passes held at once: two for each game of four of the largest updates. An
/// update takes its own out, so only collections without one leave any.
const HELD_PASSES_V1: usize = 8192;

/// A game's decisions before these indices passed: the other seat's, then
/// the learner's.
pub(in super::super) type PassedGameV1 = [usize; 2];

/// The learner's state hash and the passed decisions, by the game file's
/// hash and whether they are the learner's.
type HeldPassesV1 = HashMap<(String, bool), (String, usize)>;

fn held_v1() -> MutexGuard<'static, HeldPassesV1> {
    static HELD: OnceLock<Mutex<HeldPassesV1>> = OnceLock::new();
    let held = HELD.get_or_init(Mutex::default);
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes the passes of the games `pins`, in order, made under `state_sha256`.
pub(in super::super) fn take_passed_games_v1(
    pins: &[PinnedFileV1],
    state_sha256: &str,
) -> Vec<PassedGameV1> {
    let mut held = held_v1();
    let mut take = |pin: &PinnedFileV1, learner_rows| {
        held.remove(&(pin.sha256.clone(), learner_rows))
            .filter(|(state, _)| state == state_sha256)
            .map_or(0, |(_, decisions)| decisions)
    };
    pins.iter()
        .map(|pin| [take(pin, false), take(pin, true)])
        .collect()
}

/// One seat's rows of a finished game, waiting for a worker. The game is not
/// kept alive: the parse-ahead store alone bounds the held ones.
struct WaitingRowsV1 {
    sha256: String,
    learner_rows: bool,
    game: Weak<ExpandedTrajectoryV1>,
}

/// The finished games of one collection by `learner`.
pub(in super::super) struct FinishedGamesV1<'a> {
    learner: &'a ExpandedSeatBehaviorV1,
    waiting: Mutex<Vec<WaitingRowsV1>>,
    #[cfg(test)]
    hold: Option<tests::HeldGamesV1>,
}

impl<'a> FinishedGamesV1<'a> {
    pub(in super::super) fn new_v1(learner: &'a ExpandedSeatBehaviorV1) -> Self {
        Self {
            learner,
            waiting: Mutex::default(),
            #[cfg(test)]
            hold: tests::HeldGamesV1::requested_v1(),
        }
    }

    /// Adds the game published under `sha256`. Native S and the wide net have
    /// their own updates, which take no passes: their games are left out.
    pub(in super::super) fn add_v1(&self, sha256: &str, game: &Arc<ExpandedTrajectoryV1>) {
        let source = &self.learner.source;
        if source.s_learner.is_none() && source.w_learner.is_none() {
            let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
            waiting.extend([false, true].map(|learner_rows| WaitingRowsV1 {
                sha256: sha256.to_owned(),
                learner_rows,
                game: Arc::downgrade(game),
            }));
        }
        #[cfg(test)]
        if let Some(hold) = &self.hold {
            hold.add_v1(game);
        }
    }

    /// Checks waiting games on this thread while other games are `playing`,
    /// with the learner `policy` and the opponents this worker already holds.
    pub(in super::super) fn check_while_v1(
        &self,
        policy: &FrozenPlayPolicyV1,
        opponents: &OpponentCacheV1,
        playing: &dyn Fn() -> bool,
    ) {
        while playing() {
            let Some((rows, game, acting)) = self.claim_v1(policy, opponents) else {
                #[cfg(test)]
                if let Some(hold) = &self.hold {
                    hold.checked_v1();
                }
                return;
            };
            let passed = catch_unwind(AssertUnwindSafe(|| {
                self.passed_decisions_v1(rows.learner_rows, &game, policy, acting, playing)
            }));
            if let Ok(Ok(decisions)) = passed {
                let mut held = held_v1();
                if held.len() >= HELD_PASSES_V1 {
                    held.clear();
                }
                let state = self.learner.identity.state_sha256.clone();
                held.insert((rows.sha256, rows.learner_rows), (state, decisions));
            }
        }
    }

    /// The next rows whose model this worker holds, with their game and that
    /// model. The other seat's come first: most updates leave the learner's
    /// to the learner step.
    fn claim_v1<'p>(
        &self,
        policy: &'p FrozenPlayPolicyV1,
        opponents: &'p OpponentCacheV1,
    ) -> Option<(
        WaitingRowsV1,
        Arc<ExpandedTrajectoryV1>,
        &'p FrozenPlayPolicyV1,
    )> {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        for learner_rows in [false, true] {
            for index in 0..waiting.len() {
                if waiting[index].learner_rows != learner_rows {
                    continue;
                }
                let Some(game) = waiting[index].game.upgrade() else {
                    continue;
                };
                let acting = match &game.seat_behaviors {
                    Some(recorded) if !learner_rows => opponents
                        .entries
                        .iter()
                        .chain(&opponents.transient)
                        .find(|held| {
                            held.behavior == recorded[1 - game.episode.learner_seat as usize]
                        })
                        .map(|held| &held.policy),
                    _ => Some(policy),
                };
                if let Some(acting) = acting {
                    return Some((waiting.remove(index), game, acting));
                }
            }
        }
        None
    }

    /// Replays one seat's rows in order, as the update would, and returns how
    /// many of the game's decisions it got through while `playing`.
    fn passed_decisions_v1(
        &self,
        learner_rows: bool,
        game: &ExpandedTrajectoryV1,
        policy: &FrozenPlayPolicyV1,
        acting: &FrozenPlayPolicyV1,
        playing: &dyn Fn() -> bool,
    ) -> Result<usize, String> {
        ensure(
            game.behavior_state_sha256 == self.learner.identity.state_sha256
                && game.training_math == acting.training_math_v1()
                && (learner_rows || !game.opponent_tensors_omitted)
                && crate::deterministic_math_v1::verify_pinned_mxcsr_state_v1().is_ok(),
            "no check of this game here",
        )?;
        let contract = trajectory_contract_v1(game)?;
        contract.require_policy_contract_v1(policy)?;
        // As `ReplayRowCacheV1::LearnerRows`: the other seat's rows have no
        // second check and keep the reference forward.
        let mut cache = learner_rows.then(ReplayForwardRowsV1::default);
        for (index, row) in game.decisions.iter().enumerate() {
            if !playing() {
                return Ok(index);
            }
            if (row.actor == game.episode.learner_seat) == learner_rows {
                let output = acting.score_replay_tensor_ref_v1(
                    contract.generation,
                    &row.tensor.tensor(),
                    &row.tensor.pairing_node_indices,
                    cache.as_mut(),
                )?;
                require_rollout_bits_v1(&output, row)?;
            }
        }
        Ok(game.decisions.len())
    }
}

#[cfg(test)]
mod tests;
