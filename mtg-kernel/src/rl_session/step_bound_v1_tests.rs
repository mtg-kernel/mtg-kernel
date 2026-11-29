//! Step bound (T17) on the two session routes: the flat actor session the
//! trainer collects through and the JSONL session (`RlEpisodeSessionV1`,
//! which `LimitedJsonlServerV1`, the census runners, the cube pod runner and
//! the rules-only mode use). A bound halt is an ordinary halted terminal, the
//! budget is zero at every decision boundary, and a game restored at a
//! boundary halts at the same step as the uninterrupted game. A constructed
//! loop injected into the engine (a step that re-triggers itself without
//! reaching priority, and a state-based-action sweep that never settles)
//! halts under the real bound on both routes.

use super::*;
use crate::step_bound_v1::{
    steps_since_decision_v1, take_driver_counts_v1, with_bound_v1, with_injected_loop_v1,
    InjectedLoopV1, STEP_BOUND_V1,
};

const MAX_DECISIONS: u64 = 4096;

/// A fixed pseudo-random choice among `count` legal actions at `step`.
fn pick(step: u64, count: usize) -> usize {
    let mixed = (step.wrapping_add(1))
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .rotate_left(29);
    usize::try_from(mixed % count as u64).unwrap()
}

/// Steps a flat session until a terminal or `until`, returning, per boundary
/// reached, the largest step count of the driver calls that led to it. Every
/// boundary has a zero budget.
fn run_fast(session: &mut FastActorSessionV1, until: Option<u64>) -> Vec<u64> {
    let mut largest = Vec::new();
    loop {
        assert_eq!(steps_since_decision_v1(&session.state), 0);
        largest.push(take_driver_counts_v1().into_iter().max().unwrap_or(0));
        match session.current_response() {
            FastActorResponseV1::Terminal(_) => return largest,
            FastActorResponseV1::Decision(decision) => {
                if until == Some(decision.step) {
                    return largest;
                }
                let index = pick(decision.step, decision.legal_action_count as usize);
                session
                    .step(decision.episode_id, decision.step, index as u32)
                    .unwrap();
            }
        }
    }
}

fn run_jsonl(session: &mut RlEpisodeSessionV1, until: Option<u64>) -> Vec<u64> {
    let mut largest = Vec::new();
    loop {
        assert_eq!(steps_since_decision_v1(&session.state), 0);
        largest.push(take_driver_counts_v1().into_iter().max().unwrap_or(0));
        if session.terminal.is_some() {
            return largest;
        }
        let step = session.policy_step_count;
        if until == Some(step) {
            return largest;
        }
        let current = session.current.as_ref().unwrap();
        let index = pick(step, current.candidates.len());
        let id = current.candidates[index].record.stable_id.clone();
        session
            .step(session.episode_id, step, index as u32, &id)
            .unwrap();
    }
}

/// A boundary whose driver calls set a new record after the opening, and the
/// bound just below that record: the game is unchanged until that boundary's
/// work and halts inside it.
fn record_after_opening(largest: &[u64]) -> Option<(usize, u64)> {
    let mut previous = largest.first().copied()?;
    let mut found = None;
    for (at, &count) in largest.iter().enumerate().skip(1) {
        if count > previous {
            if at >= 4 {
                found = Some((at, previous));
            }
            previous = count;
        }
    }
    found
}

fn assert_bound_halt(terminal: &RlSessionTerminalV1) {
    assert_eq!(
        terminal.terminal_classification,
        TerminalClassificationV1::Halted
    );
    assert!(
        terminal
            .terminal_reason
            .starts_with("engine_halted:StepBoundExceeded:source:"),
        "{}",
        terminal.terminal_reason
    );
}

fn fast_terminal(session: &FastActorSessionV1) -> RlSessionTerminalV1 {
    match session.current_response() {
        FastActorResponseV1::Terminal(terminal) => terminal,
        FastActorResponseV1::Decision(decision) => panic!("not terminal: {decision:?}"),
    }
}

#[test]
fn flat_route_reports_a_bound_halt_as_an_ordinary_halt_and_restores_at_a_boundary() {
    for seed in 1..40 {
        take_driver_counts_v1();
        let mut natural = FastActorSessionV1::reset(1, seed, MAX_DECISIONS);
        let largest = run_fast(&mut natural, None);
        let Some((at, bound)) = record_after_opening(&largest) else {
            continue;
        };
        with_bound_v1(bound, || {
            take_driver_counts_v1();
            let mut uninterrupted = FastActorSessionV1::reset(1, seed, MAX_DECISIONS);
            run_fast(&mut uninterrupted, None);
            let expected = fast_terminal(&uninterrupted);
            assert_bound_halt(&expected);
            // The halt comes from the work of the record boundary's step.
            assert_eq!(expected.policy_step_count, at as u64);

            let snapshot_step = (at / 2) as u64;
            let mut before = FastActorSessionV1::reset(1, seed, MAX_DECISIONS);
            run_fast(&mut before, Some(snapshot_step));
            let snapshot = before.snapshot_v1();
            run_fast(&mut before, None);
            assert_eq!(fast_terminal(&before), expected);

            // Restored into another session object.
            let mut restored = FastActorSessionV1::reset(2, seed + 1, MAX_DECISIONS);
            restored.restore_v1(&snapshot);
            assert_eq!(restored.policy_step_count, snapshot_step);
            run_fast(&mut restored, None);
            assert_eq!(fast_terminal(&restored), expected);

            // Restored with its game state through bytes (the budget is not
            // serialized, so it restarts at zero, which it is at a boundary).
            let mut through_bytes = snapshot.0.clone();
            through_bytes.state =
                serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
            run_fast(&mut through_bytes, None);
            assert_eq!(fast_terminal(&through_bytes), expected);
        });
        return;
    }
    panic!("no seed produced a record boundary after the opening");
}

#[test]
fn jsonl_route_reports_a_bound_halt_and_restores_at_a_boundary() {
    for seed in 1..40 {
        take_driver_counts_v1();
        let mut natural = RlEpisodeSessionV1::reset(1, seed, MAX_DECISIONS);
        let largest = run_jsonl(&mut natural, None);
        let Some((at, bound)) = record_after_opening(&largest) else {
            continue;
        };
        with_bound_v1(bound, || {
            take_driver_counts_v1();
            let mut uninterrupted = RlEpisodeSessionV1::reset(1, seed, MAX_DECISIONS);
            run_jsonl(&mut uninterrupted, None);
            let expected = uninterrupted.terminal.clone().unwrap();
            assert_bound_halt(&expected);
            assert_eq!(expected.policy_step_count, at as u64);

            let snapshot_step = (at / 2) as u64;
            let mut before = RlEpisodeSessionV1::reset(1, seed, MAX_DECISIONS);
            run_jsonl(&mut before, Some(snapshot_step));
            let snapshot = before.snapshot_v5();
            run_jsonl(&mut before, None);
            assert_eq!(before.terminal.clone().unwrap(), expected);

            let mut restored = RlEpisodeSessionV1::reset(2, seed + 1, MAX_DECISIONS);
            restored.restore_v5(&snapshot);
            assert_eq!(restored.policy_step_count, snapshot_step);
            run_jsonl(&mut restored, None);
            assert_eq!(restored.terminal.clone().unwrap(), expected);

            let mut through_bytes = snapshot.0.clone();
            through_bytes.state =
                serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
            run_jsonl(&mut through_bytes, None);
            assert_eq!(through_bytes.terminal.clone().unwrap(), expected);
        });
        return;
    }
    panic!("no seed produced a record boundary after the opening");
}

#[test]
fn ordinary_games_never_reach_the_bound_and_keep_their_terminals() {
    // The same games with and without a bound far above their counts end
    // identically, and no driver call comes near the real bound.
    for seed in 1..6 {
        take_driver_counts_v1();
        let mut natural = FastActorSessionV1::reset(1, seed, MAX_DECISIONS);
        let largest = run_fast(&mut natural, None);
        let peak = *largest.iter().max().unwrap();
        assert!(peak * 64 <= STEP_BOUND_V1, "{peak}");
        let natural = fast_terminal(&natural);
        assert_ne!(
            natural.terminal_classification,
            TerminalClassificationV1::Halted,
            "{}",
            natural.terminal_reason
        );
        let bounded = with_bound_v1(peak, || {
            let mut session = FastActorSessionV1::reset(1, seed, MAX_DECISIONS);
            run_fast(&mut session, None);
            fast_terminal(&session)
        });
        assert_eq!(bounded, natural);
    }
}

/// The injected loop starts on this turn, after the opening.
const INJECTED_FROM_TURN: u32 = 3;
const INJECTED_SEED: u64 = 3;

/// The work of the call that halted: past the bound, and not much further
/// (the halt stops the loop at its next check).
fn assert_halting_call(largest: &[u64]) {
    let last = *largest.last().unwrap();
    assert!(
        last > STEP_BOUND_V1 && last <= STEP_BOUND_V1 + 64,
        "halting call took {last} steps"
    );
    let before = &largest[..largest.len() - 1];
    assert!(
        before.iter().all(|&count| count * 64 <= STEP_BOUND_V1),
        "{before:?}"
    );
}

fn injected_flat(site: InjectedLoopV1) {
    // Without the injection the game ends naturally.
    take_driver_counts_v1();
    let mut control = FastActorSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
    run_fast(&mut control, None);
    let control = fast_terminal(&control);
    assert_ne!(
        control.terminal_classification,
        TerminalClassificationV1::Halted,
        "{}",
        control.terminal_reason
    );
    with_injected_loop_v1(site, INJECTED_FROM_TURN, || {
        take_driver_counts_v1();
        let mut looping = FastActorSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        let largest = run_fast(&mut looping, None);
        let expected = fast_terminal(&looping);
        assert_bound_halt(&expected);
        assert!(looping.state.turn >= INJECTED_FROM_TURN);
        assert_halting_call(&largest);
        assert!(expected.policy_step_count < control.policy_step_count);

        // The same game halts at the same step with the same source again,
        // and after a restore from a boundary before the loop.
        take_driver_counts_v1();
        let mut again = FastActorSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        run_fast(&mut again, None);
        assert_eq!(fast_terminal(&again), expected);
        let mut before = FastActorSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        run_fast(&mut before, Some(2));
        assert!(before.state.turn < INJECTED_FROM_TURN);
        let snapshot = before.snapshot_v1();
        let mut restored = FastActorSessionV1::reset(2, INJECTED_SEED + 1, MAX_DECISIONS);
        restored.restore_v1(&snapshot);
        run_fast(&mut restored, None);
        assert_eq!(fast_terminal(&restored), expected);
    });
}

fn injected_jsonl(site: InjectedLoopV1) {
    take_driver_counts_v1();
    let mut control = RlEpisodeSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
    run_jsonl(&mut control, None);
    let control = control.terminal.clone().unwrap();
    assert_ne!(
        control.terminal_classification,
        TerminalClassificationV1::Halted,
        "{}",
        control.terminal_reason
    );
    with_injected_loop_v1(site, INJECTED_FROM_TURN, || {
        take_driver_counts_v1();
        let mut looping = RlEpisodeSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        let largest = run_jsonl(&mut looping, None);
        let expected = looping.terminal.clone().unwrap();
        assert_bound_halt(&expected);
        assert!(looping.state.turn >= INJECTED_FROM_TURN);
        assert_halting_call(&largest);
        assert!(expected.policy_step_count < control.policy_step_count);

        take_driver_counts_v1();
        let mut again = RlEpisodeSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        run_jsonl(&mut again, None);
        assert_eq!(again.terminal.clone().unwrap(), expected);
        let mut before = RlEpisodeSessionV1::reset(1, INJECTED_SEED, MAX_DECISIONS);
        run_jsonl(&mut before, Some(2));
        assert!(before.state.turn < INJECTED_FROM_TURN);
        let snapshot = before.snapshot_v5();
        let mut restored = RlEpisodeSessionV1::reset(2, INJECTED_SEED + 1, MAX_DECISIONS);
        restored.restore_v5(&snapshot);
        run_jsonl(&mut restored, None);
        assert_eq!(restored.terminal.clone().unwrap(), expected);
    });
}

#[test]
fn an_injected_self_retriggering_loop_halts_on_the_flat_route() {
    injected_flat(InjectedLoopV1::AdvancePass);
}

#[test]
fn an_injected_self_retriggering_loop_halts_on_the_jsonl_route() {
    injected_jsonl(InjectedLoopV1::AdvancePass);
}

#[test]
fn an_injected_unsettled_sba_sweep_halts_on_the_flat_route() {
    injected_flat(InjectedLoopV1::SbaFixedPoint);
}

#[test]
fn an_injected_unsettled_sba_sweep_halts_on_the_jsonl_route() {
    injected_jsonl(InjectedLoopV1::SbaFixedPoint);
}
