//! T17 round 18: the driver's own pass before a decision it is still
//! finishing names the object that owns that decision. A paused resolution
//! keeps its item on the stack while its discard or copy payment waits, and
//! a pending activation waits for its choices; the owner is read from that
//! pending record, never from the stack's top.

use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::STEP_BOUND_V1;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every tested source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

/// Answers `origin`'s issued decision with the interval at `steps`, changing
/// only the step count of its meter, and drives to the next decision.
fn answer_at(origin: &GameState, steps: u64, answer: &Action) -> (GameState, Decision) {
    let mut state = origin.clone();
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
    step(&mut state, answer.clone()).unwrap();
    let decision = advance_until_decision(&mut state);
    (state, decision)
}

/// The answer's work fits at 65,536 and reaches `expected`; with one step
/// less to spare its last charge, the driver's pass before that decision,
/// is step 65,537 and the halt names `owner`. Issuing a decision starts the
/// next interval, so the answer's cost is found from the bound down: the
/// first start that still reaches `expected` ends exactly at 65,536.
/// Returns the crossed world.
fn last_pass_names(
    origin: &GameState,
    answer: Action,
    expected: &Decision,
    owner: ObjectId,
) -> GameState {
    assert_eq!(&answer_at(origin, 0, &answer).1, expected);
    let cost = (1..=256)
        .find(|&cost| answer_at(origin, STEP_BOUND_V1 - cost, &answer).1 == *expected)
        .expect("the answer's work fits within 256 steps");
    let (crossed, stop) = answer_at(origin, STEP_BOUND_V1 - cost + 1, &answer);
    assert_eq!(
        stop,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: owner,
        }
    );
    crossed
}

/// Passes until `player` holds priority with the stack as it is.
fn priority_for(state: &mut GameState, player: PlayerId) {
    for _ in 0..4 {
        match advance_until_decision(state) {
            Decision::CastSpellOrPass { player: holder, .. } if holder == player => return,
            Decision::CastSpellOrPass { .. } => step(state, Action::Pass).unwrap(),
            other => panic!("unexpected decision before {player:?}'s priority: {other:?}"),
        }
    }
    panic!("{player:?} never received priority");
}

#[test]
fn looting_pass_before_its_own_discard_names_the_spell() {
    let mut state = world();
    put(&mut state, P0, "Island", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    let looting = put(&mut state, P0, "Faithless Looting", Zone::Hand);
    put(&mut state, P0, "Mountain", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(looting)).unwrap();
    priority_for(&mut state, P0);
    step(&mut state, Action::Pass).unwrap();
    priority_for(&mut state, P1);

    let (_, expected) = answer_at(&state, 0, &Action::Pass);
    assert!(
        matches!(
            expected,
            Decision::Discard {
                player: P0,
                count: 2,
                ..
            }
        ),
        "{expected:?}"
    );
    let crossed = last_pass_names(&state, Action::Pass, &expected, looting);
    // The resolution paused on its own discard before the crossing pass.
    assert!(matches!(
        crossed.engine.pending_discard.as_ref().map(|pending| &pending.resume),
        Some(DiscardResume::FinishSpellResolution { source, .. }) if *source == looting
    ));
    assert_eq!(crossed.stack.last().map(|item| item.source), Some(looting));
}

#[test]
fn chain_lightning_pass_before_its_copy_payment_names_the_spell() {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain Lightning", Zone::Hand);
    let theirs = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(theirs))).unwrap();
    priority_for(&mut state, P0);
    step(&mut state, Action::Pass).unwrap();
    priority_for(&mut state, P1);

    let expected = Decision::ChooseSpellCopyPayment {
        player: P1,
        spell: chain,
    };
    let crossed = last_pass_names(&state, Action::Pass, &expected, chain);
    // The resolution paused at the copy payment before the crossing pass.
    assert_eq!(
        crossed
            .engine
            .pending_spell_copy
            .as_ref()
            .map(|copy| copy.resolving_source),
        Some(chain)
    );
}

#[test]
fn bombardment_pass_after_activation_names_the_source() {
    let mut state = world();
    let bombardment = put(&mut state, P0, "Goblin Bombardment", Zone::Battlefield);
    put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let Decision::CastSpellOrPass {
        activatable_abilities,
        ..
    } = advance_until_decision(&mut state)
    else {
        panic!("P0 must hold priority");
    };
    let index = activatable_abilities
        .iter()
        .find(|(source, _)| *source == bombardment)
        .map(|(_, index)| *index)
        .expect("Goblin Bombardment's ability is offered");
    let answer = Action::ActivateAbility(bombardment, index);

    let (_, expected) = answer_at(&state, 0, &answer);
    assert!(
        matches!(
            expected,
            Decision::ChooseTargets {
                player: P0,
                spell,
                remaining: 1,
                can_finish: false,
                ..
            } if spell == bombardment
        ),
        "{expected:?}"
    );
    let crossed = last_pass_names(&state, answer, &expected, bombardment);
    // The activation was pending when the driver's pass crossed.
    assert_eq!(
        crossed
            .engine
            .pending_activation
            .as_ref()
            .map(|activation| activation.source),
        Some(bombardment)
    );
}
