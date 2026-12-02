//! Step bound (T17) on the two session routes: the flat actor session the
//! trainer collects through and the JSONL session (`RlEpisodeSessionV1`,
//! which `LimitedJsonlServerV1`, the census runners, the cube pod runner and
//! the rules-only mode use). A bound halt is an ordinary halted terminal, the
//! budget is zero at every decision boundary, and a game restored in process
//! at a boundary halts at the same step as the uninterrupted game; one
//! restored through bytes (a legacy checkpoint) pays one metered reissue in
//! its first answer's interval and otherwise plays the same. A constructed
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

/// The charge of a restored (legacy) world's metered reissue: the driver's
/// own advance on a copy, which its first answer runs before admission.
fn legacy_reissue_charge(state: &crate::state::GameState) -> u64 {
    let mut probe = state.clone();
    crate::engine::advance_until_decision_in_driver_v1(&mut probe);
    steps_since_decision_v1(&probe)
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
        let snapshot = with_bound_v1(bound, || {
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

            // Restored with its game state through bytes: a legacy
            // checkpoint (neither the budget nor the issued offer is
            // serialized). Its first answer first reissues the decision
            // through the metered driver, in that answer's interval. That
            // interval halts exactly when the reissue's charge and the
            // answer's own interval together pass the lowered bound;
            // otherwise the game is the uninterrupted one.
            let mut through_bytes = snapshot.0.clone();
            through_bytes.state =
                serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
            let reissue = legacy_reissue_charge(&through_bytes.state);
            // Its first interval, unbounded: the uninterrupted interval plus
            // exactly one reissue.
            let first = with_bound_v1(u64::MAX / 2, || {
                let mut probe = through_bytes.clone();
                take_driver_counts_v1();
                run_fast(&mut probe, Some(snapshot_step + 1))[1]
            });
            assert_eq!(first, reissue + largest[snapshot_step as usize + 1]);
            take_driver_counts_v1();
            run_fast(&mut through_bytes, None);
            let legacy = fast_terminal(&through_bytes);
            if first > bound {
                assert_bound_halt(&legacy);
                assert_eq!(legacy.policy_step_count, snapshot_step + 1);
            } else {
                assert_eq!(legacy, expected);
            }
            snapshot
        });
        // Under the real bound the reissue changes nothing: the legacy
        // restore ends as the natural game, which never crosses.
        let mut through_bytes = snapshot.0.clone();
        through_bytes.state =
            serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
        run_fast(&mut through_bytes, None);
        assert_eq!(fast_terminal(&through_bytes), fast_terminal(&natural));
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
        let snapshot = with_bound_v1(bound, || {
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

            // A legacy checkpoint, exactly as on the flat route.
            let mut through_bytes = snapshot.0.clone();
            through_bytes.state =
                serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
            let reissue = legacy_reissue_charge(&through_bytes.state);
            let first = with_bound_v1(u64::MAX / 2, || {
                let mut probe = through_bytes.clone();
                take_driver_counts_v1();
                run_jsonl(&mut probe, Some(snapshot_step + 1))[1]
            });
            assert_eq!(first, reissue + largest[snapshot_step as usize + 1]);
            take_driver_counts_v1();
            run_jsonl(&mut through_bytes, None);
            let legacy = through_bytes.terminal.clone().unwrap();
            if first > bound {
                assert_bound_halt(&legacy);
                assert_eq!(legacy.policy_step_count, snapshot_step + 1);
            } else {
                assert_eq!(legacy, expected);
            }
            snapshot
        });
        let mut through_bytes = snapshot.0.clone();
        through_bytes.state =
            serde_json::from_slice(&serde_json::to_vec(&through_bytes.state).unwrap()).unwrap();
        run_jsonl(&mut through_bytes, None);
        assert_eq!(through_bytes.terminal, natural.terminal);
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

/// One sweep step's outcome: the charge `k` that crossed, the interval's
/// count at its end, and what was appended to the history after the crossing.
#[derive(Debug)]
#[allow(dead_code)] // Read through `Debug` in the failure message.
struct LateWorkV1 {
    seed: u64,
    step: u64,
    crossing_charge: u64,
    ended_at: u64,
    appended_after: Vec<String>,
    /// `crossing site -> late site` of every charge past the crossing.
    sites: Vec<String>,
    /// World fingerprints taken after the crossing (none may be).
    late_fingerprints: u64,
}

/// The late intervals and where their first late charge came from, most
/// frequent site first.
fn late_report(late: &[LateWorkV1], swept: u64) -> String {
    format!(
        "{} of {swept} crossings ran on after the crossing; first: {:?}\nfirst late sites:\n{}",
        late.len(),
        late.iter().take(5).collect::<Vec<_>>(),
        crate::step_bound_v1::late_charges_v1::histogram(
            late.iter().map(|work| work.sites.as_slice())
        )
    )
}

/// Splits off the intervals that ended before their crossing charge: they
/// did no work past it. The sweep's lowered bound also lowers the fresh
/// budget on which a saved-state validation not yet charged to the interval
/// replays its operation, so such a validation can stop first. Only work
/// after a crossing remains.
fn ran_on_after_the_crossing(late: Vec<LateWorkV1>) -> Vec<LateWorkV1> {
    let (early, late): (Vec<_>, Vec<_>) = late
        .into_iter()
        .partition(|work| work.ended_at < work.crossing_charge);
    assert!(early.iter().all(|work| work.appended_after.is_empty()
        && work.sites.is_empty()
        && work.late_fingerprints == 0));
    late
}

/// The kinds of the last `extra` events of the interval: after a crossing
/// only appends still charge, so these are the appends past the crossing.
fn appended_after(before_len: usize, branch: &crate::state::GameState, extra: u64) -> Vec<String> {
    let history = &branch.engine.event_history;
    let extra = usize::try_from(extra).unwrap_or(usize::MAX);
    let from = history.len().saturating_sub(extra).max(before_len);
    history
        .iter()
        .skip(from)
        .map(|event| format!("{:?}", event.kind_v1()))
        .collect()
}

/// Sweeps a flat actor session: every charge of each of `decisions` played
/// driver intervals is made the crossing in turn (the bound lowered to one
/// below it), and the interval must end at exactly that charge.
fn sweep_fast(
    mut session: FastActorSessionV1,
    seed: u64,
    decisions: u64,
) -> (u64, Vec<LateWorkV1>) {
    let mut late = Vec::new();
    let mut swept = 0u64;
    take_driver_counts_v1();
    for _ in 0..decisions {
        let FastActorResponseV1::Decision(decision) = session.current_response() else {
            break;
        };
        let index = pick(decision.step, decision.legal_action_count as usize) as u32;
        let before = session.clone();
        take_driver_counts_v1();
        session
            .step(decision.episode_id, decision.step, index)
            .unwrap();
        let cost = take_driver_counts_v1().into_iter().sum::<u64>();
        for k in 1..=cost {
            let mut branch = before.clone();
            let before_len = branch.state.engine.event_history.len();
            with_bound_v1(k - 1, || {
                take_driver_counts_v1();
                crate::step_bound_v1::late_charges_v1::take();
                crate::step_bound_v1::late_fingerprints_v1::take();
                let _ = branch.step(decision.episode_id, decision.step, index);
                let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                let sites = crate::step_bound_v1::late_charges_v1::take();
                let late_fingerprints = crate::step_bound_v1::late_fingerprints_v1::take();
                swept += 1;
                if ended_at != k || late_fingerprints != 0 {
                    late.push(LateWorkV1 {
                        seed,
                        step: decision.step,
                        crossing_charge: k,
                        ended_at,
                        appended_after: appended_after(
                            before_len,
                            &branch.state,
                            ended_at.saturating_sub(k),
                        ),
                        sites,
                        late_fingerprints,
                    });
                }
            });
        }
    }
    (swept, late)
}

/// Every charge of every driver interval of a played game is made the
/// crossing in turn (the bound lowered to one below it). The interval must
/// end at exactly that charge: nothing is appended after the crossing, on
/// the flat actor route (whose surface answers forced decisions itself) and
/// on the JSONL route. A bound halt or a terminal that keeps precedence is
/// the result; play before the crossing is the game's own.
#[test]
fn every_charge_of_played_games_ends_its_interval_at_the_crossing() {
    const SEEDS: std::ops::Range<u64> = 1..9;
    const DECISIONS: u64 = 120;
    let mut late = Vec::new();
    let mut swept = 0u64;
    for seed in SEEDS {
        let (count, found) = sweep_fast(
            FastActorSessionV1::reset(1, seed, MAX_DECISIONS),
            seed,
            DECISIONS,
        );
        swept += count;
        late.extend(found);
        // JSONL route.
        let mut session = RlEpisodeSessionV1::reset(1, seed, MAX_DECISIONS);
        take_driver_counts_v1();
        for _ in 0..DECISIONS {
            if session.terminal.is_some() {
                break;
            }
            let step = session.policy_step_count;
            let current = session.current.as_ref().unwrap();
            let index = pick(step, current.candidates.len());
            let id = current.candidates[index].record.stable_id.clone();
            let before = session.clone();
            take_driver_counts_v1();
            session
                .step(session.episode_id, step, index as u32, &id)
                .unwrap();
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            for k in 1..=cost {
                let mut branch = before.clone();
                let before_len = branch.state.engine.event_history.len();
                with_bound_v1(k - 1, || {
                    take_driver_counts_v1();
                    crate::step_bound_v1::late_charges_v1::take();
                    crate::step_bound_v1::late_fingerprints_v1::take();
                    let _ = branch.step(branch.episode_id, step, index as u32, &id);
                    let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                    let sites = crate::step_bound_v1::late_charges_v1::take();
                    let late_fingerprints = crate::step_bound_v1::late_fingerprints_v1::take();
                    swept += 1;
                    if ended_at != k || late_fingerprints != 0 {
                        late.push(LateWorkV1 {
                            seed,
                            step,
                            crossing_charge: k,
                            ended_at,
                            appended_after: appended_after(
                                before_len,
                                &branch.state,
                                ended_at.saturating_sub(k),
                            ),
                            sites,
                            late_fingerprints,
                        });
                    }
                });
            }
        }
    }
    assert!(swept > 1_000, "{swept}");
    println!(
        "deferred_sites_v1 {}",
        crate::step_bound_v1::deferred_sites_v1::take().join(" ")
    );
    let late = ran_on_after_the_crossing(late);
    assert!(late.is_empty(), "{}", late_report(&late, swept));
}

/// The flat-route sweep above over the pauper deck pairs (each deck against
/// the next, one seed each), reaching the deferral sites of more cards.
/// Heavy: `cargo test --lib every_charge_of_pauper_deck_pair_games --
/// --ignored --nocapture`.
#[test]
#[ignore = "heavy crossing sweep over the pauper deck pairs"]
fn every_charge_of_pauper_deck_pair_games_ends_its_interval_at_the_crossing() {
    const DECKS: [&str; 8] = [
        "Wildfire", "Rally", "Affinity", "Elves", "Spy", "Burn", "CawGates", "Faeries",
    ];
    const DECISIONS: u64 = 60;
    let mut late = Vec::new();
    let mut swept = 0u64;
    for (index, deck) in DECKS.iter().enumerate() {
        let seed = 31 + index as u64;
        let decks = [
            (*deck).to_string(),
            DECKS[(index + 1) % DECKS.len()].to_string(),
        ];
        let session = FastActorSessionV1::reset_with_decks_and_limits(
            1,
            seed,
            MAX_DECISIONS,
            MAX_DECISIONS.saturating_mul(128),
            decks,
        )
        .unwrap();
        let (count, found) = sweep_fast(session, seed, DECISIONS);
        swept += count;
        late.extend(found);
    }
    assert!(swept > 1_000, "{swept}");
    println!(
        "deferred_sites_v1 {}",
        crate::step_bound_v1::deferred_sites_v1::take().join(" ")
    );
    let late = ran_on_after_the_crossing(late);
    assert!(late.is_empty(), "{}", late_report(&late, swept));
}

/// A draw-step dredge answer whose replacement or draw crosses: nothing
/// reads the history for a Miracle reveal after the crossing, whether the
/// player dredges (the mill or the return crosses) or declines (the draw
/// crosses), and each interval ends at its crossing charge.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_crossing_draw_step_dredge_answer_scans_nothing_after_the_crossing() {
    use crate::engine::{self, Action, Decision};
    use crate::eternal_vintage_e7b_v1::dredge;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    let mut swept = 0u64;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        for player in [actor, actor.opponent()] {
            for _ in 0..12 {
                put(&mut state, player, "Swamp", Zone::Library);
            }
        }
        put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        // Play to the actor's next draw step, where the draw waits for the
        // dredge choice.
        let mut decision = engine::advance_until_decision(&mut state);
        for _ in 0..64 {
            if dredge::draw_step_pending(&state) {
                break;
            }
            let action = match &decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("unexpected decision before the draw step: {other:?}"),
            };
            engine::step(&mut state, action).unwrap();
            decision = engine::advance_until_decision(&mut state);
        }
        assert!(dredge::draw_step_pending(&state), "{decision:?}");
        assert!(
            matches!(
                decision,
                Decision::ChooseEffectOption {
                    option_count: 2,
                    ..
                }
            ),
            "{decision:?}"
        );
        // Option 1 dredges the Thug; option 0 declines and draws.
        for option in [1u16, 0] {
            let mut answered = state.clone();
            take_driver_counts_v1();
            engine::step(&mut answered, Action::ChooseEffectOption(option)).unwrap();
            engine::advance_until_decision(&mut answered);
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            assert!(cost > 2, "{cost}");
            for k in 1..=cost {
                let mut branch = state.clone();
                with_bound_v1(k - 1, || {
                    take_driver_counts_v1();
                    dredge::late_miracle_scans_v1::take();
                    let _ = engine::step(&mut branch, Action::ChooseEffectOption(option));
                    engine::advance_until_decision(&mut branch);
                    let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                    let scans = dredge::late_miracle_scans_v1::take();
                    swept += 1;
                    if ended_at != k || scans != 0 {
                        late.push((actor, option, k, ended_at, scans));
                    }
                });
            }
        }
    }
    assert!(swept > 10, "{swept}");
    println!(
        "deferred_sites_v1 {}",
        crate::step_bound_v1::deferred_sites_v1::take().join(" ")
    );
    assert!(
        late.is_empty(),
        "(seat, option, crossing charge, ended at, late Miracle scans): {late:?}"
    );
}

/// A land tapped for mana under Contamination: a crossing at the underlying
/// tap or mana stops the activation before the pool is rewritten or the
/// replacement {B} is added. Every charge of the activation's interval, made
/// the crossing, ends the interval at that charge.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn every_charge_of_a_contaminated_mana_activation_ends_its_interval_at_the_crossing() {
    use crate::engine::{self, Action};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        put(&mut state, actor, "Contamination", Zone::Battlefield);
        let forest = put(&mut state, actor, "Forest", Zone::Battlefield);
        engine::advance_until_decision(&mut state);
        let action = Action::ActivateManaAbility(forest);
        let mut answered = state.clone();
        take_driver_counts_v1();
        engine::step(&mut answered, action.clone()).unwrap();
        engine::advance_until_decision(&mut answered);
        let cost = take_driver_counts_v1().into_iter().sum::<u64>();
        assert!(cost >= 2, "{cost}");
        for k in 1..=cost {
            let mut branch = state.clone();
            with_bound_v1(k - 1, || {
                take_driver_counts_v1();
                let _ = engine::step(&mut branch, action.clone());
                engine::advance_until_decision(&mut branch);
                let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                if ended_at != k {
                    late.push((actor, k, ended_at));
                }
            });
        }
    }
    println!(
        "deferred_sites_v1 {}",
        crate::step_bound_v1::deferred_sites_v1::take().join(" ")
    );
    assert!(
        late.is_empty(),
        "(seat, crossing charge, ended at): {late:?}"
    );
}

/// A land tapped for mana with a tap observer (Wild Growth adds {G}): when a
/// charge of the activation up to the observer's is the crossing, no
/// priority, activation or trigger write follows it; and no crossing, the
/// trigger collection's included, has any write after it (`late_writes_v1`
/// notes the priority write after a crossing). Each activation path with an
/// observer: the general path (a Forest), the granted-color path (a Plains
/// that Yavimaya, Cradle of Growth makes a Forest, tapped for {G}) and the
/// restricted-mana path (Plaza of Heroes for {W}). Every charge of the
/// activation's interval is made the crossing in turn, in both seats.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_crossing_at_a_mana_tap_observer_writes_no_activation_after_it() {
    use crate::engine::{self, Action};
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::{ObjectLinkV4, Zone};

    fn attach(
        state: &mut crate::state::GameState,
        aura: crate::ids::ObjectId,
        host: crate::ids::ObjectId,
    ) {
        let link = ObjectLinkV4 {
            object: host,
            zone_change_count: state.objects.get(host).zone_change_count,
        };
        state.objects.get_mut(host).attachments.push(aura);
        state.objects.get_mut(aura).v4.attached_to = Some(link);
    }

    let mut swept = 0u64;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        for (path, land, color) in [
            ("general", "Forest", ManaColor::G),
            ("granted", "Plains", ManaColor::G),
            ("restricted", "Plaza of Heroes", ManaColor::W),
        ] {
            let mut state = ready_state_for(actor);
            if path == "granted" {
                put(
                    &mut state,
                    actor,
                    "Yavimaya, Cradle of Growth",
                    Zone::Battlefield,
                );
            }
            let source = put(&mut state, actor, land, Zone::Battlefield);
            let growth = put(&mut state, actor, "Wild Growth", Zone::Battlefield);
            attach(&mut state, growth, source);
            let decision = engine::advance_until_decision(&mut state);
            // A source with a single mana choice is answered without one.
            let action = [
                Action::ActivateManaAbilityChoice(source, color),
                Action::ActivateManaAbility(source),
            ]
            .into_iter()
            .find(|action| engine::decision_offers_v1(&state, &decision, action))
            .unwrap_or_else(|| panic!("{path}: no mana answer offered: {decision:?}"));
            // The activation's own charges (its tap, its mana and the
            // observer's mana), then the advance after it.
            let mut answered = state.clone();
            take_driver_counts_v1();
            engine::step(&mut answered, action.clone()).unwrap();
            let activation = crate::step_bound_v1::steps_since_decision_v1(&answered);
            engine::advance_until_decision(&mut answered);
            let cost = take_driver_counts_v1().into_iter().sum::<u64>();
            assert!(activation >= 3, "{path}: {activation}");
            assert_eq!(
                answered.players[actor.index()].mana_pool[ManaColor::G.pool_index()]
                    - state.players[actor.index()].mana_pool[ManaColor::G.pool_index()],
                if color == ManaColor::G { 2 } else { 1 },
                "{path}: the observer's {{G}} is added"
            );
            let unchanged = |branch: &crate::state::GameState| {
                branch.engine.mana_ability_activations == state.engine.mana_ability_activations
                    && branch.engine.last_mana_ability_activator
                        == state.engine.last_mana_ability_activator
                    && branch.engine.priority_passes == state.engine.priority_passes
            };
            // The {G} in the pool once the observer's mana is added (a
            // crossing charge stays committed).
            let green = if color == ManaColor::G { 2 } else { 1 };
            let mut runs = Vec::new();
            for k in 1..=cost {
                let mut branch = state.clone();
                with_bound_v1(k - 1, || {
                    take_driver_counts_v1();
                    crate::step_bound_v1::late_writes_v1::take();
                    let _ = engine::step(&mut branch, action.clone());
                    engine::advance_until_decision(&mut branch);
                    let ended_at = take_driver_counts_v1().into_iter().sum::<u64>();
                    let writes = crate::step_bound_v1::late_writes_v1::take();
                    swept += 1;
                    let observed = branch.players[actor.index()].mana_pool
                        [ManaColor::G.pool_index()]
                        - state.players[actor.index()].mana_pool[ManaColor::G.pool_index()]
                        == green;
                    runs.push((
                        k,
                        ended_at,
                        observed,
                        unchanged(&branch),
                        writes,
                        branch.engine.mana_ability_activations,
                    ));
                });
            }
            // The first crossing that keeps the observer's mana is the
            // observer's own charge, one of the activation's.
            let observer = runs
                .iter()
                .find(|run| run.2)
                .map(|run| run.0)
                .unwrap_or_else(|| panic!("{path}: no crossing kept the observer's mana"));
            assert!(observer <= activation, "{path}: {observer} > {activation}");
            for (k, ended_at, _, unchanged, writes, activations) in runs {
                // No crossing runs on or writes after it, and one up to the
                // observer's writes none of the activation.
                if ended_at != k || !writes.is_empty() || (k <= observer && !unchanged) {
                    late.push((actor, path, k, ended_at, activations, writes));
                }
            }
        }
    }
    assert!(swept >= 18, "{swept}");
    assert!(
        late.is_empty(),
        "(seat, path, crossing charge, ended at, activations, late writes): {late:?}"
    );
}

/// The verdict of a scripted sweep: no interval ran on after its crossing.
/// An interval that ended before its crossing charge (a saved-state
/// validation on its own fresh budget stopping first under the lowered
/// bound) did no work past it.
#[allow(dead_code)] // Its users are feature-gated.
fn assert_no_work_after_the_crossing(
    swept: u64,
    late: Vec<crate::step_bound_v1::sweep_v1::LateWorkV1>,
) {
    let (early, late): (Vec<_>, Vec<_>) = late
        .into_iter()
        .partition(|work| work.ended_at < work.crossing_charge);
    assert!(early.iter().all(|work| work.appended_after.is_empty()
        && work.sites.is_empty()
        && work.late_fingerprints == 0
        && work.late_writes.is_empty()));
    assert!(
        late.is_empty(),
        "{} of {swept} crossings ran on after the crossing: {:?}",
        late.len(),
        late.iter().take(5).collect::<Vec<_>>()
    );
}

/// A resolving ability's program may be the crossing (Mogg Fanatic's
/// sacrifice ability, whose resolution records its removal receipt after
/// the damage): the resolution ends there, with no receipt, finish hook,
/// departure or priority reset after it. Every charge of the interval in
/// which the ability resolves is made the crossing in turn, in both seats.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_crossing_in_a_resolving_program_runs_no_resolution_tail_after_it() {
    use crate::engine::{self, Action, Decision};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::{Target, Zone};

    let mut swept = 0u64;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let opponent = actor.opponent();
        let mut state = ready_state_for(actor);
        let fanatic = put(&mut state, actor, "Mogg Fanatic", Zone::Battlefield);
        // Activate, target the opponent and pass: the opponent's pass
        // resolves the ability.
        for action in [
            Action::ActivateAbility(fanatic, 0),
            Action::ChooseTarget(Target::Player(opponent)),
            Action::Pass,
        ] {
            engine::advance_until_decision(&mut state);
            engine::step(&mut state, action).unwrap();
        }
        let decision = engine::advance_until_decision(&mut state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { player, .. } if player == opponent),
            "{decision:?}"
        );
        assert_eq!(state.stack.len(), 1, "the paid ability waits on the stack");
        let life = state.players[opponent.index()].life;
        let mut resolved = state.clone();
        engine::step(&mut resolved, Action::Pass).unwrap();
        engine::advance_until_decision(&mut resolved);
        assert!(resolved.stack.is_empty(), "the ability resolved");
        assert_eq!(resolved.players[opponent.index()].life, life - 1);
        let (count, found) =
            crate::step_bound_v1::sweep_v1::sweep_scripted(state, &[Action::Pass], 1, 0);
        swept += count;
        late.extend(found);
    }
    assert!(swept >= 6, "{swept}");
    assert_no_work_after_the_crossing(swept, late);
}

/// An activated ability's payment may be the crossing (Mogg Fanatic's
/// sacrifice, with its departure capture), and so may its targeting marker:
/// the activation ends there, with no sacrifice planning, stack object,
/// paid receipt, ability use, priority or halt written after it. Every
/// charge of the announcement's interval and of the target answer's (which
/// pays and publishes the ability) is made the crossing in turn, for a
/// player target and for a creature target (which logs a targeting marker),
/// in both seats.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_crossing_in_an_activation_payment_publishes_nothing_after_it() {
    use crate::engine::{self, Action};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::{Target, Zone};

    let mut swept = 0u64;
    let mut late = Vec::new();
    for (actor, creature) in [
        (PlayerId::P0, false),
        (PlayerId::P1, false),
        (PlayerId::P0, true),
        (PlayerId::P1, true),
    ] {
        let mut state = ready_state_for(actor);
        let fanatic = put(&mut state, actor, "Mogg Fanatic", Zone::Battlefield);
        let target = if creature {
            Target::Object(put(
                &mut state,
                actor.opponent(),
                "Wild Mongrel",
                Zone::Battlefield,
            ))
        } else {
            Target::Player(actor.opponent())
        };
        let script = [
            Action::ActivateAbility(fanatic, 0),
            Action::ChooseTarget(target),
        ];
        let mut paid = state.clone();
        for action in script.clone() {
            engine::advance_until_decision(&mut paid);
            engine::step(&mut paid, action).unwrap();
        }
        engine::advance_until_decision(&mut paid);
        assert_eq!(paid.stack.len(), 1, "the paid ability is on the stack");
        assert_eq!(
            paid.objects.get(fanatic).zone,
            Zone::Graveyard,
            "its cost is paid"
        );
        let (count, found) = crate::step_bound_v1::sweep_v1::sweep_scripted(state, &script, 2, 0);
        swept += count;
        late.extend(found);
    }
    assert!(swept >= 12, "{swept}");
    assert_no_work_after_the_crossing(swept, late);
}

/// A combat declaration's capture receipt may be the crossing (the capture
/// Vampire Gourmand records when it is declared, and the two receipts of
/// Ashroot Animist's): no later receipt, capture log, capture, trigger
/// record or priority reset runs after it (`late_writes_v1` notes each such
/// write). Every charge of the declaration's interval is made the crossing
/// in turn, for each card, in both seats.
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn a_crossing_declaration_capture_runs_no_later_capture() {
    use crate::engine::{self, Action, Decision};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::{Step, Zone};

    let mut swept = 0u64;
    let mut late = Vec::new();
    for (actor, name) in [
        (PlayerId::P0, "Vampire Gourmand"),
        (PlayerId::P1, "Vampire Gourmand"),
        (PlayerId::P0, "Ashroot Animist"),
        (PlayerId::P1, "Ashroot Animist"),
    ] {
        let mut state = ready_state_for(actor);
        state.step = Step::DeclareAttackers;
        let attacker = put(&mut state, actor, name, Zone::Battlefield);
        // Another creature the attack triggers can target, so no trigger is
        // dropped at placement: this test is about the declaration's captures.
        put(&mut state, actor, "Llanowar Elves", Zone::Battlefield);
        let decision = engine::advance_until_decision(&mut state);
        assert!(
            matches!(&decision, Decision::DeclareAttackers { eligible, .. } if eligible.contains(&attacker)),
            "{name}: {decision:?}"
        );
        let declare = Action::DeclareAttackers(vec![attacker]);
        let mut declared = state.clone();
        engine::step(&mut declared, declare.clone()).unwrap();
        engine::advance_until_decision(&mut declared);
        assert!(
            declared.engine.event_history.iter().any(|event| matches!(
                event,
                crate::event::CommittedEvent::VampireGourmandAttackCaptureV2 { .. }
                    | crate::event::CommittedEvent::AshrootDispatchV2 { .. }
            )),
            "the declaration records the {name}'s capture"
        );
        let (count, found) =
            crate::step_bound_v1::sweep_v1::sweep_scripted(state, &[declare], 1, 0);
        swept += count;
        late.extend(found);
    }
    assert!(swept >= 8, "{swept}");
    assert_no_work_after_the_crossing(swept, late);
}

/// Trigger placement drops a trigger whose targets cannot be chosen
/// (603.3d), with its receipt. Two Banishing Lights enter together with no
/// nonland permanent to exile, so both triggers are dropped: when the first
/// drop receipt is the crossing, the second trigger is not visited at all
/// (`late_writes_v1` notes a visit after a crossing), checked or dropped,
/// and placement keeps nothing. Both seats.
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn a_crossing_drop_receipt_ends_trigger_placement() {
    use crate::event::{self, CommittedEvent, ProposedEvent};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    fn dropped(state: &crate::state::GameState) -> usize {
        state
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::BanishingNoTargetsV1 { .. }))
            .count()
    }

    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        for _ in 0..2 {
            let light = put(&mut state, actor, "Banishing Light", Zone::Hand);
            event::propose_and_commit(
                &mut state,
                ProposedEvent::zone_change(light, Zone::Battlefield),
            );
        }
        let before = steps_since_decision_v1(&state);
        let mut control = state.clone();
        assert!(crate::trigger::collect_and_process(&mut control).is_empty());
        assert!(control.engine.halted.is_none());
        assert_eq!(
            dropped(&control),
            2,
            "both triggers are dropped with receipts"
        );
        // The two drop receipts are the placement's last charges.
        let after = steps_since_decision_v1(&control);
        assert!(after >= before + 2, "{before} {after}");
        assert!(control
            .engine
            .event_history
            .iter()
            .rev()
            .take(2)
            .all(|event| matches!(event, CommittedEvent::BanishingNoTargetsV1 { .. })));
        // The first receipt is made the crossing.
        let mut branch = state.clone();
        crate::step_bound_v1::late_writes_v1::take();
        with_bound_v1(after - 2, || {
            assert!(crate::trigger::collect_and_process(&mut branch).is_empty());
        });
        let visits = crate::step_bound_v1::late_writes_v1::take();
        assert!(visits.is_empty(), "work after the crossing: {visits:?}");
        assert_eq!(dropped(&branch), 1, "nothing is dropped after the crossing");
        assert_eq!(steps_since_decision_v1(&branch), after - 1);
    }
}

/// Gemstone Mine's last mining counter: the mana ability's observer removes
/// it and sacrifices the land. The sacrifice marker may be the crossing:
/// then the land does not move, and nothing else runs after it. Every
/// charge of the activation's interval is made the crossing in turn, in
/// both seats.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn a_crossing_gemstone_mine_sacrifice_marker_moves_nothing_after_it() {
    use crate::engine::{self, Action};
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    let mut swept = 0u64;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        let mine = put(&mut state, actor, "Gemstone Mine", Zone::Battlefield);
        crate::eternal_premodern_p1a_v1::statics::apply_entry_counters(&mut state, mine);
        for entry in crate::eternal_premodern_p1a_v1::p1a_state(&mut state)
            .mining
            .iter_mut()
        {
            entry.1 = 1;
        }
        let decision = engine::advance_until_decision(&mut state);
        let action = [
            Action::ActivateManaAbilityChoice(mine, ManaColor::R),
            Action::ActivateManaAbility(mine),
        ]
        .into_iter()
        .find(|action| engine::decision_offers_v1(&state, &decision, action))
        .unwrap_or_else(|| panic!("no mana answer offered: {decision:?}"));
        let mut tapped = state.clone();
        engine::step(&mut tapped, action.clone()).unwrap();
        engine::advance_until_decision(&mut tapped);
        assert_eq!(
            tapped.objects.get(mine).zone,
            Zone::Graveyard,
            "the last counter sacrifices the mine"
        );
        let (count, found) = crate::step_bound_v1::sweep_v1::sweep_scripted(state, &[action], 1, 0);
        swept += count;
        late.extend(found);
    }
    assert!(swept >= 6, "{swept}");
    assert_no_work_after_the_crossing(swept, late);
}

/// Drakuseth, Maw of Flames' attack trigger deals its damage as one batch:
/// a crossing in the batch ends the resolution there, with no
/// removal-history scan (`late_writes_v1` notes one after a crossing),
/// receipt, restore or push-back after it. The declaration, the trigger's
/// targets and its resolution are swept, every charge made the crossing in
/// turn, in both seats. Drakuseth is an FDN card, so this runs in the
/// limited build.
#[cfg(all(
    feature = "limited-fdn-fixtures",
    not(feature = "standard-magezero-fixtures")
))]
#[test]
fn a_crossing_drakuseth_damage_batch_scans_no_removal_history() {
    use crate::engine::{self, Action, Decision};
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::{Step, Zone};

    let mut swept = 0u64;
    let mut late = Vec::new();
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        state.step = Step::DeclareAttackers;
        let drakuseth = put(
            &mut state,
            actor,
            "Drakuseth, Maw of Flames",
            Zone::Battlefield,
        );
        put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Battlefield,
        );
        let decision = engine::advance_until_decision(&mut state);
        assert!(
            matches!(&decision, Decision::DeclareAttackers { eligible, .. } if eligible.contains(&drakuseth)),
            "{decision:?}"
        );
        let (count, found) = crate::step_bound_v1::sweep_v1::sweep_scripted(
            state,
            &[Action::DeclareAttackers(vec![drakuseth])],
            8,
            u64::from(actor.0),
        );
        swept += count;
        late.extend(found);
    }
    assert!(swept >= 10, "{swept}");
    assert_no_work_after_the_crossing(swept, late);
}

/// The same sweep through dredge: a draw instruction whose draws a
/// graveyard card may replace (the dredge choice, its mill and return, the
/// draws that follow) and the turn after it, in both seats. Every charge of
/// each interval, made the crossing, ends that interval there.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn every_charge_of_eternal_dredge_games_ends_its_interval_at_the_crossing() {
    use crate::engine::Action;
    use crate::mana::ManaColor;
    use crate::policy_observation_v6::tests::{put, ready_state_for};
    use crate::state::Zone;

    let mut late = Vec::new();
    let mut swept = 0u64;
    for actor in [PlayerId::P0, PlayerId::P1] {
        let mut state = ready_state_for(actor);
        for player in [actor, actor.opponent()] {
            for _ in 0..12 {
                put(&mut state, player, "Swamp", Zone::Library);
            }
        }
        put(&mut state, actor, "Golgari Thug", Zone::Graveyard);
        put(&mut state, actor, "Stinkweed Imp", Zone::Graveyard);
        let whisper = put(&mut state, actor, "Night's Whisper", Zone::Hand);
        state.players[actor.index()].mana_pool[ManaColor::B.pool_index()] = 2;
        for seed in 0..3 {
            let (count, found) = crate::step_bound_v1::sweep_v1::sweep_scripted(
                state.clone(),
                &[Action::CastSpell(whisper)],
                30,
                seed,
            );
            swept += count;
            late.extend(found);
        }
    }
    assert!(swept > 50, "{swept}");
    // As in the other sweeps, an interval that ended before its crossing
    // charge (a saved-state validation on its own fresh budget stopping
    // first under the lowered bound) did no work past it.
    let (early, late): (Vec<_>, Vec<_>) = late
        .into_iter()
        .partition(|work| work.ended_at < work.crossing_charge);
    assert!(early.iter().all(|work| work.appended_after.is_empty()
        && work.sites.is_empty()
        && work.late_fingerprints == 0));
    assert!(
        late.is_empty(),
        "{} late ({} ended early): {:?}",
        late.len(),
        early.len(),
        late.iter().take(5).collect::<Vec<_>>()
    );
}
