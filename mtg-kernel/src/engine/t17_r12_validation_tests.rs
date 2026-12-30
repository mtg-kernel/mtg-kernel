//! T17 round 12 (PR #1070): the pending cast's compound-cost validation
//! charges its interval (STANDARD criterion 5; d438626d6). A cast whose cost
//! has two groups (retrace's land discard from Wrenn and Six's emblem with
//! the spell's alternative cost) validates its compound payment on a scratch
//! copy at the decision builder and at each cast answer. Every charge of
//! those calls is made the crossing in turn: a crossing that leaves the live
//! history as it was (a preview charge) settles at the spell, and nothing
//! is charged or written after any crossing.

use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1,
    STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    put(&mut state, P1, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    crate::eternal_vintage_e7b_v1::e7b_state(&mut state).wrenn_emblems[0] = 1;
    state
}

/// Sweeps every charge of `run` from `state` and returns how many of its
/// crossings left the live history as it was (preview charges), and how
/// many of those also left the pending cast as it was. At each crossing
/// nothing is charged or written after it and the step count is 65,537; a
/// preview crossing settles at `spell`.
fn sweep<T: std::fmt::Debug>(
    state: &GameState,
    spell: ObjectId,
    what: &str,
    run: impl Fn(&mut GameState) -> T,
) -> (usize, usize) {
    let history = state.engine.event_history.len();
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let piloted = run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!(cost <= 4096, "{what}: fixture cost {cost}");
    assert_eq!(pilot.engine.halted, None, "{what}: {piloted:?}");
    let mut previews = 0;
    let mut staged = 0;
    for spare in 0..cost {
        let mut crossed = state.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - spare);
        late_charges_v1::take();
        late_writes_v1::take();
        let stopped = run(&mut crossed);
        let late_charges = late_charges_v1::take();
        let late_writes = late_writes_v1::take();
        assert!(
            late_charges.is_empty(),
            "{what}, crossing {spare}: charges after it: {late_charges:?}"
        );
        assert!(
            late_writes.is_empty(),
            "{what}, crossing {spare}: writes after it: {late_writes:?}"
        );
        assert_eq!(
            steps_since_decision_v1(&crossed),
            STEP_BOUND_V1 + 1,
            "{what}, crossing {spare}: {stopped:?}"
        );
        if crossed.engine.event_history.len() == history {
            previews += 1;
            assert_eq!(
                crossed.engine.halted,
                Some((BOUND_HALT, spell)),
                "{what}, preview crossing {spare}: {stopped:?}"
            );
            if crossed.engine.pending_cast == state.engine.pending_cast {
                staged += 1;
            }
        }
    }
    (previews, staged)
}

/// Whether `state`'s pending compound cast has its order and every pick.
fn finishing_ready(state: &GameState) -> bool {
    let Some(pending) = state.engine.pending_cast.as_ref() else {
        return false;
    };
    let def = &card_def::CARD_DEFS[state.objects.get(pending.spell).card_def as usize];
    pending.graveyard_cost_first_v1.is_some()
        && compound_cast_cost_v1::Costs::pending(state, pending, def)
            .is_some_and(|costs| pending.sacrifice_chosen.len() == costs.count())
}

/// Casts `spell` from the graveyard with retrace and its alternative cost,
/// answering targets with `target`, the cast mode with the alternative cost,
/// the payment order with its first option and each cost pick from
/// `picks` in order. Before each answer after the cast starts, and at each
/// cast decision, sweeps the call. Returns the preview crossings found, and
/// those of the decision call that finishes the cast which left its pending
/// cast in place, with that call's exact count from the payment's own
/// pieces. That call comes after the last cost pick: the compound block's
/// payment preview runs only while picks remain, so its previews are the
/// pending cast validations (the drain's own and `finalize_cast`'s) and the
/// payment preparation (its quote and its projected commits); before the
/// cast is taken nothing else charges.
fn retrace_with_alternative_cost(
    state: &mut GameState,
    spell: ObjectId,
    target: Option<Target>,
    picks: &[ObjectId],
) -> (usize, usize, u64) {
    let mut previews = 0;
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    let mut picked = 0;
    let mut used = Vec::new();
    for round in 0..16 {
        if state.engine.pending_cast.is_none() {
            assert_eq!(state.stack.last().map(|item| item.source), Some(spell));
            assert!(picked <= picks.len());
            return (previews, 0, 0);
        }
        // With every pick made, this call finishes the cast; its preview
        // count comes from the payment's own pieces (both validations, then
        // the preparation's quote and projected commits).
        let finishing = finishing_ready(state)
            .then(|| super::t17_r13_preview_tests::finishing_call_previews(state));
        let (found, staged) = sweep(state, spell, &format!("decision {round}"), |s| {
            drain_pending_cast_or_decide(s)
        });
        previews += found;
        let decision = advance_until_decision(state);
        // The driver finishes the cast once its last choice is answered.
        if state.engine.pending_cast.is_none() {
            assert_eq!(state.stack.last().map(|item| item.source), Some(spell));
            assert!(picked <= picks.len());
            return (
                previews,
                staged,
                finishing.expect("the finishing call's count"),
            );
        }
        let action = match &decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = target.expect("the spell targets");
                assert!(legal_targets.contains(&target), "{decision:?}");
                Action::ChooseTarget(target)
            }
            Decision::ChooseCastMode { options, .. } => {
                assert!(options.contains(&CastMode::Alternative), "{decision:?}");
                Action::ChooseCastMode(CastMode::Alternative)
            }
            Decision::ChooseEffectOption { source, .. } if *source == spell => {
                Action::ChooseEffectOption(0)
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                let pick = picks
                    .iter()
                    .copied()
                    .find(|pick| candidates.contains(pick) && !used.contains(pick))
                    .unwrap_or_else(|| panic!("no listed pick is offered: {decision:?}"));
                used.push(pick);
                picked += 1;
                Action::ChooseCostTarget(pick)
            }
            _ => panic!("unexpected decision after {picked} picks: {decision:?}"),
        };
        previews += sweep(state, spell, &format!("answer {round} {action:?}"), |s| {
            step(s, action.clone())
        })
        .0;
        if let Err(error) = step(state, action.clone()) {
            panic!("answer {round} {action:?} to {decision:?}: {error}");
        }
    }
    panic!("the cast did not finish");
}

#[test]
fn gush_retrace_validation_previews_settle_at_gush() {
    let mut state = world();
    let islands = [
        put(&mut state, P0, "Island", Zone::Battlefield),
        put(&mut state, P0, "Island", Zone::Battlefield),
    ];
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    let gush = put(&mut state, P0, "Gush", Zone::Graveyard);
    let (previews, finishing, expected) =
        retrace_with_alternative_cost(&mut state, gush, None, &[land, islands[0], islands[1]]);
    assert!(previews >= 1, "no validation preview charged");
    // Each finishing validation's charges, and the preparation's, are
    // crossings of that call: detaching either validation fails the count.
    assert_eq!(
        finishing as u64, expected,
        "the finishing call's preview crossings"
    );
}

#[test]
fn force_of_will_retrace_validation_previews_settle_at_force_of_will() {
    let mut state = world();
    // P1's spell on the stack is the target (a spell target is its object).
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
    state.priority_player = P1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P0))).unwrap();
    assert_eq!(state.stack.last().map(|item| item.source), Some(bolt));
    // P0 answers with Force of Will from the graveyard.
    for _ in 0..4 {
        if matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == P0
        ) {
            break;
        }
        step(&mut state, Action::Pass).unwrap();
    }
    let blue = put(&mut state, P0, "Brainstorm", Zone::Hand);
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    let force = put(&mut state, P0, "Force of Will", Zone::Graveyard);
    let (previews, finishing, expected) =
        retrace_with_alternative_cost(&mut state, force, Some(Target::Object(bolt)), &[land, blue]);
    assert!(previews >= 1, "no validation preview charged");
    // Each finishing validation's charges, and the preparation's, are
    // crossings of that call: detaching either validation fails the count.
    assert_eq!(
        finishing as u64, expected,
        "the finishing call's preview crossings"
    );
}

#[test]
fn daze_retrace_validation_previews_settle_at_daze() {
    let mut state = world();
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 1;
    state.priority_player = P1;
    issue_and_step_for_test(&mut state, Action::CastSpell(bolt)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P0))).unwrap();
    for _ in 0..4 {
        if matches!(
            advance_until_decision(&mut state),
            Decision::CastSpellOrPass { player, .. } if player == P0
        ) {
            break;
        }
        step(&mut state, Action::Pass).unwrap();
    }
    let island = put(&mut state, P0, "Island", Zone::Battlefield);
    let land = put(&mut state, P0, "Forest", Zone::Hand);
    let daze = put(&mut state, P0, "Daze", Zone::Graveyard);
    let (previews, finishing, expected) = retrace_with_alternative_cost(
        &mut state,
        daze,
        Some(Target::Object(bolt)),
        &[land, island],
    );
    assert!(previews >= 1, "no validation preview charged");
    // Each finishing validation's charges, and the preparation's, are
    // crossings of that call: detaching either validation fails the count.
    assert_eq!(
        finishing as u64, expected,
        "the finishing call's preview crossings"
    );
}
