//! Engine work bound (T17): a deterministic budget of internal engine steps
//! between two exposed decisions, including the preceding answer.
//!
//! Every consumer reaches its next decision through one driver: the harness
//! surfaces' `next_decision` (`surface_v2.rs`, `surface.rs`), which loop over
//! the engine's advance loop, or a direct call of
//! `engine::advance_until_decision`. The engine runs turn-based actions,
//! state-based actions, trigger placement and resolution until a player must
//! choose. A rules defect that repeats work without ever reaching a choice
//! would spin there forever, below every decision cap. The census runner, the
//! cube pod runner and trainer collection all reach the engine through these
//! drivers, so they all inherit the bound.
//!
//! **What counts.** One step is any of:
//!
//! - a pass of the advance loop (`engine::advance_without_linked_aura_v1`);
//! - an event committed to the history (`EventHistoryV1::push` and `insert`,
//!   the sink of every commit entry point);
//! - a pass of an inner loop that can repeat without returning to the advance
//!   loop ([`inner_pass`] or [`pass`]): the state-based-action sweep
//!   (`trigger::sba_fixed_point_with_protected_triggers`), trigger placement
//!   (`engine::drain_pending_triggers_or_decide`), effect-continuation frames
//!   (`effect::drive_resumable_in_departure_scope_v1`) and the Twinflame
//!   Tyrant combat menu (`twinflame_tyrant_v1::combat::drive`).
//!
//! Past [`STEP_BOUND_V1`] the engine records an ordinary halt,
//! `UnsupportedMechanic::StepBoundExceeded`, with the source of the item being
//! processed, and sessions report `engine_halted:StepBoundExceeded:source:N`.
//! The halt stands for the rest of the call: an error path that runs after an
//! inner loop stops and records another reason is overruled, and the driver
//! returns the bound halt.
//!
//! **Transient.** The budget lives in `EventHistoryV1`, whose equality, hash,
//! debug output and serialization read only the events, so no state bytes,
//! snapshot, state hash or golden change. A clone copies it, so a staged world
//! that replaces the live state carries the work it did. Deserialization
//! starts it empty. The driver clears it when it exposes a decision or
//! terminal. Answer application and the following automatic work share one
//! budget. Nothing here reads a clock or a thread in production.
//!
//! **Mandatory loops.** A mandatory loop that is real under the rules is a
//! draw (rule 104.4b). The surface's detector (#957) tracks consecutive
//! forced transitions across surface calls. An engine-legal alternative
//! resets the proof, even if the harness suppresses that option. A loop
//! that keeps doing work within one decision interval without a proved
//! draw can exhaust the T17 budget.

use crate::engine::{Decision, UnsupportedMechanic};
use crate::ids::ObjectId;
use crate::state::GameState;

/// Largest number of internal steps one driver call may take before the
/// engine halts: 2^16 = 65,536.
///
/// **Basis.** Measured on the Vintage Cube census (byte-check-1 drafts 50 to
/// 99 and fence-trial-1 draft 706, 1,428 games, 1,443,534 driver calls, with
/// full histograms; maxima only for all 2,385 games played): the largest
/// count of one call was 66, p99.99 29, p99.9 15, p99 7, median 1. The long
/// legal games (a 16,384-decision Zirda and Basalt Monolith game with a
/// roughly 1,700-item stack) stay at or below 66, since each priority pass
/// returns a decision. 2^16 is about 1,000 times the observed maximum.
/// The inner-loop passes counted since that measurement add at most a few
/// steps per call (at most 3 SBA sweeps and 2 trigger collections per call
/// were measured).
///
/// **Mandatory-loop draws.** The forced-loop detector (#957) hashes nothing
/// for its first 1,024 consecutive forced transitions, then finds a loop
/// of period `p` within about `4p` more. The detector preserves its proof
/// across exposed pass-only windows. T17 meters each decision interval
/// separately.
pub const STEP_BOUND_V1: u64 = 1 << 16;

#[cfg(test)]
thread_local! {
    static BOUND_OVERRIDE_V1: std::cell::Cell<Option<u64>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f` with a lower bound on this thread (tests only).
#[cfg(test)]
pub(crate) fn with_bound_v1<T>(bound: u64, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<u64>);
    impl Drop for Restore {
        fn drop(&mut self) {
            BOUND_OVERRIDE_V1.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(BOUND_OVERRIDE_V1.with(|cell| cell.replace(Some(bound))));
    f()
}

#[inline]
fn bound() -> u64 {
    #[cfg(test)]
    if let Some(bound) = BOUND_OVERRIDE_V1.with(std::cell::Cell::get) {
        return bound;
    }
    STEP_BOUND_V1
}

/// A site where a test injects a loop that never reaches a decision.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InjectedLoopV1 {
    /// The advance loop restarts without doing anything, every pass: a step
    /// that re-triggers itself and never reaches priority.
    AdvancePass,
    /// The state-based-action sweep reports a change it did not make, every
    /// sweep: an inner fixed point that never commits and never returns to
    /// the advance loop.
    SbaFixedPoint,
}

#[cfg(test)]
thread_local! {
    static INJECTED_LOOP_V1: std::cell::Cell<Option<(InjectedLoopV1, u32)>> =
        const { std::cell::Cell::new(None) };
}

/// Runs `f` with a loop injected at `site` from turn `from_turn` on, on
/// this thread (tests only). The trigger reads only the game state, so a
/// restored game loops at the same point.
#[cfg(test)]
pub(crate) fn with_injected_loop_v1<T>(
    site: InjectedLoopV1,
    from_turn: u32,
    f: impl FnOnce() -> T,
) -> T {
    struct Restore(Option<(InjectedLoopV1, u32)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            INJECTED_LOOP_V1.with(|cell| cell.set(self.0));
        }
    }
    let _restore = Restore(INJECTED_LOOP_V1.with(|cell| cell.replace(Some((site, from_turn)))));
    f()
}

/// Whether a test loop is injected at `site` in this state (tests only).
#[cfg(test)]
pub(crate) fn injected_loop_v1(state: &GameState, site: InjectedLoopV1) -> bool {
    INJECTED_LOOP_V1
        .with(std::cell::Cell::get)
        .is_some_and(|(armed, from_turn)| {
            armed == site
                && state.turn >= from_turn
                && state.engine.halted.is_none()
                && !state.players.iter().any(|player| player.has_lost)
        })
}

#[cfg(test)]
thread_local! {
    static DRIVER_COUNTS_V1: std::cell::RefCell<Vec<u64>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The step count of every driver call returned on this thread since the
/// last take, in order (tests only).
#[cfg(test)]
pub(crate) fn take_driver_counts_v1() -> Vec<u64> {
    DRIVER_COUNTS_V1.with(|counts| std::mem::take(&mut *counts.borrow_mut()))
}

/// What a driver returns when its call exhausted the budget.
pub(crate) trait BoundHaltV1 {
    fn terminal_v1(decision: Decision) -> Self;
}

impl BoundHaltV1 for Decision {
    fn terminal_v1(decision: Decision) -> Self {
        decision
    }
}

impl BoundHaltV1 for crate::surface::SurfaceDecision {
    fn terminal_v1(decision: Decision) -> Self {
        Self::Decision(decision)
    }
}

/// Records an overrun even when the last charged operation was a history
/// append and the caller is about to return without another loop pass.
pub(crate) fn record_overrun_v1(state: &mut GameState) -> Option<ObjectId> {
    record_overrun_at(state, None)
}

/// Charge staged native work even if its proposed game changes are discarded.
pub(crate) fn carry_replay_budget_v1(
    state: &mut GameState,
    budget: crate::event_history_v1::StepBudgetV1,
) -> Option<ObjectId> {
    state.engine.event_history.set_step_budget_v1(budget);
    record_overrun_v1(state)
}

/// A native transaction may discard the staged changes on refusal. Carry
/// its charged work either way, with terminal precedence checked on the
/// world where the work actually ran.
pub(crate) fn carry_staged_work_v1(state: &mut GameState, staged: &mut GameState) -> bool {
    // A staged transaction may already have removed the resolving object
    // when its append crosses the bound. The live origin still names it.
    let overrun = if work_exceeded_v1(staged) {
        let source = halt_source(staged).or_else(|| halt_source(state));
        record_overrun_at(staged, source)
    } else {
        record_overrun_v1(staged)
    };
    let budget = staged.engine.event_history.step_budget_v1();
    if overrun.is_some() {
        carry_replay_budget_v1(state, budget);
        return true;
    }
    state.engine.event_history.set_step_budget_v1(budget);
    false
}

/// Set a mechanic halt in a path that may still do metered cleanup. Record
/// its precedence before a later append can cross the limit.
pub(crate) fn establish_halt_v1(
    state: &mut GameState,
    halt: (UnsupportedMechanic, ObjectId),
) -> (UnsupportedMechanic, ObjectId) {
    if let Some(source) = record_overrun_v1(state) {
        return (UnsupportedMechanic::StepBoundExceeded, source);
    }
    let mut budget = state.engine.event_history.step_budget_v1();
    if budget.steps <= bound() {
        budget.halt_before_overrun = Some(halt);
        state.engine.event_history.set_step_budget_v1(budget);
    } else if let Some(previous) = budget.halt_before_overrun {
        return previous;
    }
    state.engine.halted = Some(halt);
    halt
}

fn record_overrun_at(state: &mut GameState, active_source: Option<ObjectId>) -> Option<ObjectId> {
    let budget = state.engine.event_history.step_budget_v1();
    let previous = budget.halt_source.or(match state.engine.halted {
        Some((UnsupportedMechanic::StepBoundExceeded, source)) => Some(source),
        _ => None,
    });
    let source = match previous {
        Some(source) => source,
        None if budget.steps > bound() => {
            if let Some(halt) = budget.halt_before_overrun {
                state.engine.halted = Some(halt);
                return None;
            }
            if crate::engine::check_game_over(state).is_some() {
                return None;
            }
            active_source
                .or_else(|| halt_source(state))
                .unwrap_or(ObjectId(0))
        }
        None => {
            // At a state-aware boundary we can still observe a halt which
            // happened before any subsequent append crosses the limit.
            if let Some(halt) = state.engine.halted {
                let mut budget = budget;
                budget.halt_before_overrun.get_or_insert(halt);
                state.engine.event_history.set_step_budget_v1(budget);
            }
            return None;
        }
    };
    state.engine.event_history.record_step_bound_halt_v1(source);
    state.engine.halted = Some((UnsupportedMechanic::StepBoundExceeded, source));
    Some(source)
}

/// Event appends may cross the budget between two metered loop passes.
#[inline]
pub(crate) fn work_exceeded_v1(state: &GameState) -> bool {
    let budget = state.engine.event_history.step_budget_v1();
    budget.steps > bound() || budget.halt_source.is_some()
}

/// Whether the next charge (an append or a loop pass) is past the bound.
#[inline]
pub(crate) fn next_charge_crosses_v1(state: &GameState) -> bool {
    let budget = state.engine.event_history.step_budget_v1();
    budget.steps >= bound() || budget.halt_source.is_some()
}

/// A budget with room for exactly one more charge: an admission probe of an
/// answer whose first charge is a fixed preamble crosses at the answer's own
/// first charge, never at the preamble.
pub(crate) fn room_for_one_charge_v1() -> crate::event_history_v1::StepBudgetV1 {
    crate::event_history_v1::StepBudgetV1 {
        steps: bound() - 1,
        ..Default::default()
    }
}

/// Outcome mutations must stop once an earlier charge crossed the bound.
/// The driver then settles against the terminal flags as they stood at the
/// crossing, including when the charge came from a history append.
pub(crate) fn allow_natural_terminal_v1(state: &mut GameState) -> bool {
    if work_exceeded_v1(state)
        || matches!(
            state.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, _))
        )
    {
        record_overrun_v1(state);
        return false;
    }
    true
}

/// An answer might stop inside an automatic routine after consuming its menu.
pub(crate) fn answer_reached_terminal_v1(state: &mut GameState) -> bool {
    record_overrun_v1(state).is_some()
        || (state.engine.event_history.step_budget_v1().steps > bound()
            && crate::engine::check_game_over(state).is_some())
}

fn finish(state: &mut GameState) {
    let _budget = state.engine.event_history.take_step_budget_v1();
    #[cfg(test)]
    DRIVER_COUNTS_V1.with(|counts| counts.borrow_mut().push(_budget.steps));
}

/// Preserve work carried from the previous action until this call exposes
/// its next decision. A natural result already established at the bound
/// takes precedence over an administrative stop.
#[inline]
pub(crate) fn drive<T: BoundHaltV1>(
    state: &mut GameState,
    run: impl FnOnce(&mut GameState) -> T,
) -> T {
    let decision = match bound_terminal(state) {
        Some(terminal) => terminal,
        None => {
            let decision = run(state);
            bound_terminal(state).unwrap_or(decision)
        }
    };
    finish(state);
    decision
}

fn bound_terminal<T: BoundHaltV1>(state: &mut GameState) -> Option<T> {
    if let Some(source) = record_overrun_v1(state) {
        return Some(T::terminal_v1(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }));
    }
    if work_exceeded_v1(state) {
        if let Some((mechanic, source)) = state
            .engine
            .event_history
            .step_budget_v1()
            .halt_before_overrun
        {
            return Some(T::terminal_v1(Decision::Halted { mechanic, source }));
        }
        return crate::engine::check_game_over(state).map(T::terminal_v1);
    }
    None
}

/// Snapshot an established halt at the actual crossing. If the counter is
/// already above the limit, an earlier history append crossed it, so a
/// different halt currently on the state cannot claim that boundary.
#[inline]
fn charge_pass(state: &mut GameState) -> u64 {
    let steps = state.engine.event_history.note_step_v1();
    if steps == bound() + 1 {
        if let Some(halt) = state.engine.halted {
            let mut budget = state.engine.event_history.step_budget_v1();
            budget.halt_before_overrun.get_or_insert(halt);
            state.engine.event_history.set_step_budget_v1(budget);
        }
    }
    steps
}

/// Counts one step and reports whether the budget is exhausted. The first
/// step past the bound records the halt, unless the state already halted for
/// another reason; once the bound halt is recorded, every later check
/// restores it.
#[inline]
fn exhausted(state: &mut GameState, active_source: Option<ObjectId>) -> bool {
    let steps = charge_pass(state);
    if steps <= bound() {
        return false;
    }
    record_overrun_at(state, active_source);
    true
}

/// Counts one pass of the advance loop (or of trigger placement). Past the
/// bound, returns the state's halt, which is the bound halt unless the state
/// had already halted for another reason.
#[inline]
pub(crate) fn pass(state: &mut GameState) -> Option<Decision> {
    if charge_pass(state) <= bound() {
        return None;
    }
    if let Some(terminal) = bound_terminal(state) {
        return Some(terminal);
    }
    let (mechanic, source) = state.engine.halted?;
    Some(Decision::Halted { mechanic, source })
}

/// Counts one pass of an inner loop that does not return to the advance loop
/// on its own. True past the bound, with the halt recorded: the caller stops
/// its loop, and the advance loop returns the halt at its next pass.
#[inline]
pub(crate) fn inner_pass(state: &mut GameState) -> bool {
    exhausted(state, None)
}

/// The resumable interpreter temporarily holds its continuation outside state.
#[inline]
pub(crate) fn effect_frame(state: &mut GameState, source: ObjectId) -> bool {
    exhausted(state, Some(source))
}

/// The item being processed: a suspended effect's source, else the top of
/// the stack, else the first trigger waiting to be placed.
fn halt_source(state: &GameState) -> Option<ObjectId> {
    state
        .engine
        .pending_effect
        .as_ref()
        .map(|pending| pending.ctx.source)
        .or_else(|| state.stack.last().map(|item| item.source))
        .or_else(|| {
            state
                .engine
                .pending_triggers
                .first()
                .map(|trigger| trigger.source)
        })
}

/// Steps taken so far in the current driver call (zero at a boundary).
pub fn steps_since_decision_v1(state: &GameState) -> u64 {
    state.engine.event_history.step_budget_v1().steps
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{self, Action};
    use crate::rl_session::RlEpisodeSessionV1;

    fn opening_state() -> GameState {
        RlEpisodeSessionV1::reset(1, 7, 4096).game_state().clone()
    }

    /// Answers every engine decision with its first legal choice (pass when
    /// priority is offered) until `limit` decisions or a terminal, returning
    /// the terminal decision if one was reached.
    fn play_engine(state: &mut GameState, limit: usize) -> Option<Decision> {
        for _ in 0..limit {
            let decision = engine::advance_until_decision(state);
            assert_eq!(steps_since_decision_v1(state), 0, "zero at the boundary");
            let action = match &decision {
                Decision::GameOver { .. } | Decision::Halted { .. } => return Some(decision),
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                _ => return None,
            };
            if engine::step(state, action).is_err() {
                return None;
            }
        }
        None
    }

    #[test]
    fn transient_budget_changes_no_bytes_hash_or_equality() {
        let mut state = opening_state();
        let bytes = serde_json::to_vec(&state).unwrap();
        let hash = state.state_hash();
        let before = state.clone();
        for _ in 0..5 {
            state.engine.event_history.note_step_v1();
        }
        assert_eq!(steps_since_decision_v1(&state), 5);
        assert_eq!(serde_json::to_vec(&state).unwrap(), bytes);
        assert_eq!(state.state_hash(), hash);
        assert_eq!(state, before);
        // A clone carries the work; deserialization starts at zero.
        assert_eq!(steps_since_decision_v1(&state.clone()), 5);
        let restored: GameState = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(steps_since_decision_v1(&restored), 0);
    }

    #[test]
    fn every_driver_call_counts_and_returns_to_zero() {
        let mut state = opening_state();
        take_driver_counts_v1();
        play_engine(&mut state, 40);
        let counts = take_driver_counts_v1();
        assert!(!counts.is_empty());
        assert!(counts.iter().all(|&count| count >= 1), "{counts:?}");
        assert!(counts.iter().all(|&count| count <= STEP_BOUND_V1));
        assert!(state.engine.halted.is_none());
    }

    #[test]
    fn a_bound_halt_stands_over_a_later_halt_reason() {
        let mut state = opening_state();
        let other = UnsupportedMechanic::InvalidEffectContinuation;
        let decision = with_bound_v1(3, || {
            drive(&mut state, |state| {
                // An inner loop passes the bound and stops; an error path
                // then records another reason and returns it.
                while !inner_pass(state) {}
                assert_eq!(
                    state.engine.halted.map(|(mechanic, _)| mechanic),
                    Some(UnsupportedMechanic::StepBoundExceeded)
                );
                state.engine.halted = Some((other, ObjectId(0)));
                // The next pass of the advance loop restores the bound halt.
                assert!(matches!(
                    pass(state),
                    Some(Decision::Halted {
                        mechanic: UnsupportedMechanic::StepBoundExceeded,
                        ..
                    })
                ));
                state.engine.halted = Some((other, ObjectId(0)));
                Decision::Halted {
                    mechanic: other,
                    source: ObjectId(0),
                }
            })
        });
        let Decision::Halted { mechanic, source } = decision else {
            panic!("expected a halt, got {decision:?}");
        };
        assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded);
        assert_eq!(state.engine.halted, Some((mechanic, source)));
        assert_eq!(steps_since_decision_v1(&state), 0);
        // A halt recorded before the bound is kept.
        let mut earlier = opening_state();
        let decision = with_bound_v1(3, || {
            drive(&mut earlier, |state| {
                state.engine.halted = Some((other, ObjectId(0)));
                while !inner_pass(state) {}
                Decision::Halted {
                    mechanic: other,
                    source: ObjectId(0),
                }
            })
        });
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: other,
                source: ObjectId(0)
            }
        );
        assert_eq!(earlier.engine.halted, Some((other, ObjectId(0))));
    }

    #[test]
    fn answer_and_final_history_event_share_one_budget() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let completed = with_bound_v1(3, || {
            state.engine.event_history.note_step_v1();
            drive(&mut state, |state| {
                for _ in 0..2 {
                    state
                        .engine
                        .event_history
                        .push(crate::event::CommittedEvent::LifeGain {
                            player: crate::ids::PlayerId::P0,
                            amount: 1,
                        });
                }
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(completed, Decision::GameOver { .. }));
        assert_eq!(steps_since_decision_v1(&state), 0);
        let stopped = with_bound_v1(3, || {
            for _ in 0..2 {
                state.engine.event_history.note_step_v1();
            }
            drive(&mut state, |state| {
                for _ in 0..2 {
                    state
                        .engine
                        .event_history
                        .push(crate::event::CommittedEvent::LifeGain {
                            player: crate::ids::PlayerId::P0,
                            amount: 1,
                        });
                }
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(
            stopped,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                ..
            }
        ));
    }

    #[test]
    fn continuation_frames_keep_their_own_source() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let source = ObjectId(17);
        let stopped = with_bound_v1(0, || {
            drive(&mut state, |state| {
                assert!(effect_frame(state, source));
                Decision::GameOver { winner: None }
            })
        });
        assert!(matches!(stopped, Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: actual,
        } if actual == source));
    }

    #[test]
    fn the_bound_preserves_an_established_natural_terminal() {
        let mut state = opening_state();
        state.engine.event_history.take_step_budget_v1();
        let finished = with_bound_v1(1, || {
            drive(&mut state, |state| {
                state.engine.event_history.note_step_v1();
                state.players[0].has_lost = true;
                pass(state).expect("the natural terminal is established")
            })
        });
        assert_eq!(
            finished,
            Decision::GameOver {
                winner: Some(crate::ids::PlayerId::P1)
            }
        );
        assert!(state.engine.halted.is_none());
    }

    #[cfg(feature = "eternal-fixtures")]
    #[test]
    fn a_draw_instruction_cannot_win_after_a_history_append_crosses_the_bound() {
        use crate::ids::PlayerId;
        use crate::policy_observation_v6::tests::put;
        use crate::state::{Step, Zone};

        let player = PlayerId::P0;
        let mut initial = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
        initial.step = Step::Main1;
        initial.engine.event_history.take_step_budget_v1();
        put(
            &mut initial,
            player,
            "Jace, Wielder of Mysteries",
            Zone::Battlefield,
        );
        put(&mut initial, player, "Island", Zone::Library);

        let mut control = initial.clone();
        assert!(!crate::event::draw_instruction(&mut control, player, 2));
        assert_eq!(
            engine::check_game_over(&control),
            Some(Decision::GameOver {
                winner: Some(player)
            })
        );

        let mut single_draw = initial.clone();
        assert!(crate::event::draw_instruction(&mut single_draw, player, 1));
        let first_draw_cost = steps_since_decision_v1(&single_draw);
        assert!((1..STEP_BOUND_V1).contains(&first_draw_cost));

        for _ in 0..(STEP_BOUND_V1 + 1 - first_draw_cost) {
            initial.engine.event_history.note_step_v1();
        }
        take_driver_counts_v1();
        let decision = drive(&mut initial, |state| {
            assert!(!crate::event::draw_instruction(state, player, 2));
            assert!(state.players[player.index()].library.is_empty());
            assert!(!state.players[player.opponent().index()].has_lost);
            // A separate replacement callback reached after this boundary
            // cannot write a natural result over the first overrun either.
            crate::eternal_cards_v1::e3::replace_empty_library_draw(state, player);
            assert_eq!(engine::check_game_over(state), None);
            Decision::GameOver {
                winner: Some(player),
            }
        });
        assert_eq!(
            decision,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source: ObjectId(0),
            }
        );
        assert_eq!(take_driver_counts_v1(), [65_537]);
        assert_eq!(engine::advance_until_decision(&mut initial), decision);
    }

    /// Deterministic receipt for the signed production bound. Run on each
    /// build of a matched pair with this test name and `--nocapture`.
    #[test]
    fn step_bound_production_edge_fixture_v1() {
        use crate::ids::PlayerId;

        assert_eq!(bound(), 65_536);
        let mut control = opening_state();
        let mut allowed = control.clone();
        take_driver_counts_v1();
        let expected = engine::advance_until_decision(&mut control);
        assert!(!matches!(
            expected,
            Decision::GameOver { .. } | Decision::Halted { .. }
        ));
        let ordinary = take_driver_counts_v1();
        assert_eq!(ordinary.len(), 1);
        assert!((1..STEP_BOUND_V1).contains(&ordinary[0]));

        // Answer-side work carries into the ordinary engine driver. Its last
        // step lands exactly at the bound and still exposes the same decision.
        for _ in 0..STEP_BOUND_V1 - ordinary[0] {
            allowed.engine.event_history.note_step_v1();
        }
        assert_eq!(engine::advance_until_decision(&mut allowed), expected);
        assert_eq!(allowed, control);
        let allowed_steps = take_driver_counts_v1();
        assert_eq!(allowed_steps, [65_536]);

        let source = ObjectId(17);
        let mut over = allowed.clone();
        for _ in 0..STEP_BOUND_V1 {
            assert!(!effect_frame(&mut over, source));
        }
        let mut terminal = over.clone();
        let halted = drive(&mut over, |state| {
            assert!(effect_frame(state, source));
            expected
        });
        assert_eq!(
            halted,
            Decision::Halted {
                mechanic: UnsupportedMechanic::StepBoundExceeded,
                source,
            }
        );
        assert_eq!(
            over.engine.halted,
            Some((UnsupportedMechanic::StepBoundExceeded, source))
        );
        let halt_steps = take_driver_counts_v1();
        assert_eq!(halt_steps, [65_537]);

        // At the same edge a natural outcome is already established before
        // the next charged pass. The administrative halt cannot replace it.
        terminal.players[0].has_lost = true;
        let finished = drive(&mut terminal, |state| {
            pass(state).expect("natural terminal")
        });
        assert_eq!(
            finished,
            Decision::GameOver {
                winner: Some(PlayerId::P1)
            }
        );
        assert_eq!(terminal.engine.halted, None);
        let terminal_steps = take_driver_counts_v1();
        assert_eq!(terminal_steps, [65_537]);
        assert!([&allowed, &over, &terminal]
            .into_iter()
            .all(|state| steps_since_decision_v1(state) == 0));

        println!(
            "T17_BOUNDARY_FIXTURE {}",
            serde_json::json!({
                "allowed": {"steps": allowed_steps[0], "outcome": "decision"},
                "crossed": {"steps": halt_steps[0], "outcome": "StepBoundExceeded", "source": source.0},
                "established_terminal": {"steps": terminal_steps[0], "outcome": "natural", "winner_seat": PlayerId::P1.0},
            })
        );
    }

    #[test]
    fn a_driver_call_past_the_bound_records_an_ordinary_halt() {
        let mut ordinary = opening_state();
        take_driver_counts_v1();
        let natural = play_engine(&mut ordinary, 400);
        let counts = take_driver_counts_v1();
        let largest = *counts.iter().max().unwrap();
        assert!(largest >= 4, "{counts:?}");
        // Under a lower bound the run is unchanged up to a call whose
        // ordinary count exceeds the bound, and halts inside that call.
        let bound = largest / 2;
        let mut bounded = opening_state();
        take_driver_counts_v1();
        let halt = with_bound_v1(bound, || play_engine(&mut bounded, 400));
        let Some(Decision::Halted { mechanic, source }) = halt else {
            panic!("expected a step-bound halt, got {halt:?} (natural run {natural:?})");
        };
        assert_eq!(mechanic, UnsupportedMechanic::StepBoundExceeded);
        assert_eq!(bounded.engine.halted, Some((mechanic, source)));
        let bounded_counts = take_driver_counts_v1();
        let at = bounded_counts.len() - 1;
        assert_eq!(bounded_counts[..at], counts[..at]);
        assert!(counts[at] > bound && bounded_counts[at] > bound);
        assert!(bounded_counts[at] <= counts[at]);
        // The halt is final: the next call returns it without more work.
        assert_eq!(
            engine::advance_until_decision(&mut bounded),
            Decision::Halted { mechanic, source }
        );
    }
}
