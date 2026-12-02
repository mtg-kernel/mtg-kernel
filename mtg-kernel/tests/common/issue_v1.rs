//! Answers as driver callers do (T17). The driver issues the decision a world
//! stands at before `engine::step` admits an answer to it, so a test that
//! builds a world by hand, or answers twice without advancing in between,
//! lets the driver issue that decision first.
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::state::GameState;

/// The driver first issues the decision this world stands at (its advance is
/// adopted unless the driver refuses the world with a halt, which leaves the
/// world as it is); `engine::step` then admits the answer only if that
/// decision offers it. Tests of refusals on altered or restored worlds keep
/// calling `engine::step` directly.
pub fn step(state: &mut GameState, action: Action) -> Result<(), String> {
    let mut issued = state.clone();
    if !matches!(
        engine::advance_until_decision(&mut issued),
        Decision::Halted { .. }
    ) {
        *state = issued;
    }
    engine::step(state, action)
}
