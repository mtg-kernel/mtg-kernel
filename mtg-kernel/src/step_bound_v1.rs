//! Engine work bound (T17): a deterministic budget of internal engine steps
//! for one call of the decision driver.
//!
//! Every consumer reaches its next decision through one driver: the harness
//! surfaces' `next_decision` (`surface_v2.rs`, `surface.rs`), which loop over
//! `engine::advance_until_decision`, or a direct call of that engine function.
//! The engine runs turn-based actions, state-based actions, trigger placement
//! and resolution until a player must choose. A rules defect that repeats work
//! without ever reaching a choice would spin there forever, below every
//! decision cap.
//!
//! The budget counts two kinds of internal step since the driver call began:
//! each pass of the advance loop (`engine::advance_without_linked_aura_v1`)
//! and each event committed to the history (`EventHistoryV1::push` and
//! `insert`, the sink of every commit entry point). Past [`STEP_BOUND_V1`]
//! the loop records an ordinary halt, `UnsupportedMechanic::StepBoundExceeded`,
//! with the source of the item being processed.
//!
//! The counter is transient: it lives in `EventHistoryV1`, whose equality,
//! hash, debug output and serialization read only the events, so no state
//! bytes, snapshot, state hash or golden change. A clone copies it, so a
//! staged world that replaces the live state carries the work it did.
//! Deserialization starts it at zero. `drive` resets it when a driver
//! call begins and again when it returns, so the counter is zero at every
//! decision boundary, where consumers snapshot. Nothing here reads a clock or
//! a thread: the same game halts at the same step on every build.
//!
//! A mandatory loop that is real under the rules is a draw (rule 104.4b).
//! This guard reports it as a halt; detecting rules draws is separate work.

use crate::engine::{Decision, UnsupportedMechanic};
use crate::ids::ObjectId;
use crate::state::GameState;

/// Largest number of internal steps (advance-loop passes plus committed
/// events) one driver call may take before the engine halts. A power of two
/// at least 64 times the largest count measured in ordinary play.
pub const STEP_BOUND_V1: u64 = 1 << 20;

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

/// One driver call: the budget starts at zero and is zero again when the
/// decision (or terminal) is returned.
#[inline]
pub(crate) fn drive<T>(state: &mut GameState, run: impl FnOnce(&mut GameState) -> T) -> T {
    state.engine.event_history.reset_steps_v1();
    let decision = run(state);
    #[cfg(test)]
    DRIVER_COUNTS_V1.with(|counts| {
        counts
            .borrow_mut()
            .push(state.engine.event_history.steps_since_decision_v1())
    });
    state.engine.event_history.reset_steps_v1();
    decision
}

/// Counts one pass of the advance loop. Past the bound, records the halt and
/// returns it. A state already halted is left to the loop's own halt check.
#[inline]
pub(crate) fn pass(state: &mut GameState) -> Option<Decision> {
    let steps = state.engine.event_history.note_step_v1();
    if steps <= bound() || state.engine.halted.is_some() {
        return None;
    }
    let mechanic = UnsupportedMechanic::StepBoundExceeded;
    let source = halt_source(state);
    state.engine.halted = Some((mechanic, source));
    Some(Decision::Halted { mechanic, source })
}

/// The item being processed: a suspended effect's source, else the top of
/// the stack, else the first trigger waiting to be placed.
fn halt_source(state: &GameState) -> ObjectId {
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
        .unwrap_or(ObjectId(0))
}

/// Steps taken so far in the current driver call (zero at a boundary).
pub fn steps_since_decision_v1(state: &GameState) -> u64 {
    state.engine.event_history.steps_since_decision_v1()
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
