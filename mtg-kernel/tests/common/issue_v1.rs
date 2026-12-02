//! Answers as driver callers do (T17). The driver issues the decision a world
//! stands at before `engine::step` admits an answer to it, so a test that
//! builds a world by hand, or answers twice without advancing in between,
//! lets the driver issue that decision first.
use mtg_kernel::engine::{self, Action, Decision};
use mtg_kernel::state::GameState;

/// The driver first advances this world to the decision it issues, and the
/// world keeps exactly what the driver left, whatever it returns. A terminal
/// (a halt or the end of the game) is offered to no answer: the world stays
/// at that terminal and the answer is refused, as no driver caller answers
/// one. Otherwise `engine::step` admits the answer only if the issued
/// decision offers it. Tests of refusals on altered or restored worlds keep
/// calling `engine::step` directly.
pub fn step(state: &mut GameState, action: Action) -> Result<(), String> {
    match engine::advance_until_decision(state) {
        terminal @ (Decision::Halted { .. } | Decision::GameOver { .. }) => Err(format!(
            "the driver returned a terminal, which admits no answer: {terminal:?}"
        )),
        _ => engine::step(state, action),
    }
}
