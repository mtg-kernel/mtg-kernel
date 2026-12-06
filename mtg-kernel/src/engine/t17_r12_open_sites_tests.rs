//! T17 round 12 (PR #1070): the deferral A1 sites no earlier change
//! converted (deferral study A150, B31-B33 and B35).
//!
//! Each test runs the production caller with the selected receipt at step
//! 65,537 of its decision interval: the receipt is the last event, nothing is
//! charged or written after it, the named follow-up work does not run, and
//! the bound halt names the first source. The same call at an exact fit (its
//! last charge is step 65,536) completes normally.

use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::AbilitySourceContractV4;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1, receipt_tests_v1::start_at,
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    // Keep every tested source distinct from the no-source sentinel.
    put(&mut state, P1, "Island", Zone::Library);
    state
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: BOUND_HALT,
        source,
    }
}

/// Both players pass priority; the next driver pass resolves the top of
/// the stack or, with an empty stack, ends the step.
fn pass_both(state: &mut GameState) {
    for _ in 0..2 {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);
}

/// Runs `run` at an exact fit (its last charge is step 65,536), then with
/// the selected receipt as step 65,537. At the crossing the receipt is the
/// last event, nothing is charged or written after it, and the next driver
/// call returns the bound halt naming `source` without appending. Returns
/// the fit and the crossed runs.
pub(super) fn at_bound<T: std::fmt::Debug>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, T), (GameState, T)) {
    assert_ne!(source, ObjectId(0));
    let start = state.engine.event_history.len();
    let find = |scene: &GameState| {
        scene
            .engine
            .event_history
            .range_v2(start..scene.engine.event_history.len())
            .iter()
            .position(&receipt)
            .map(|at| start + at)
    };
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let piloted = run(&mut pilot);
    let expected = find(&pilot).unwrap_or_else(|| {
        panic!("the fixture commits no selected receipt: {piloted:?}");
    });
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=4096).contains(&cost), "fixture cost: {cost}");
    assert_eq!(pilot.engine.halted, None, "{piloted:?}");

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let completed = run(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None, "{completed:?}");
    assert_eq!(find(&fit), Some(expected));
    let receipts = |scene: &GameState, end: usize| {
        scene
            .engine
            .event_history
            .range_v2(start..end)
            .iter()
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        receipts(&fit, fit.engine.event_history.len()),
        receipts(&pilot, pilot.engine.event_history.len()),
        "the exact fit commits the pilot's receipts"
    );

    for remaining in 0..cost {
        let mut crossed = state.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - remaining);
        late_charges_v1::take();
        late_writes_v1::take();
        let stopped = run(&mut crossed);
        let late_charges = late_charges_v1::take();
        let late_writes = late_writes_v1::take();
        if find(&crossed) != Some(expected) {
            continue;
        }
        assert_eq!(
            crossed.engine.event_history.len(),
            expected + 1,
            "the receipt is not the last event: {stopped:?}"
        );
        assert!(
            late_charges.is_empty(),
            "charges after the crossing: {late_charges:?}"
        );
        assert!(
            late_writes.is_empty(),
            "writes after the crossing: {late_writes:?}"
        );
        assert_eq!(
            receipts(&crossed, expected + 1),
            receipts(&pilot, expected + 1),
            "every receipt up to the crossing one is the pilot's"
        );
        assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
        let events = crossed.engine.event_history.len();
        assert_eq!(advance_until_decision(&mut crossed), bound_halt(source));
        assert_eq!(crossed.engine.event_history.len(), events);
        assert_eq!(crossed.engine.halted, Some((BOUND_HALT, source)));
        return ((fit, completed), (crossed, stopped));
    }
    panic!("the selected receipt was never the crossing");
}

// ---------------------------------------------------------------------------
// B31: the crime marker of an activation that targets an opponent.
// ---------------------------------------------------------------------------

#[test]
fn bombardment_crime_marker_crossing_ends_the_activation() {
    let mut state = world();
    let bombardment = put(&mut state, P0, "Goblin Bombardment", Zone::Battlefield);
    let fodder = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    // Answer the activation's choices through the driver; keep the world
    // before the answer whose interval (the answer and the driver's advance
    // after it) puts the ability on the stack.
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    let mut action = Action::ActivateAbility(bombardment, 0);
    let mut last = None;
    for _ in 0..8 {
        let before = state.clone();
        step(&mut state, action.clone()).unwrap();
        let decision = advance_until_decision(&mut state);
        if state
            .stack
            .last()
            .is_some_and(|item| item.source == bombardment)
        {
            last = Some((before, action));
            break;
        }
        action = match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Player(P1)));
                Action::ChooseTarget(Target::Player(P1))
            }
            Decision::ChooseCostTargets { candidates, .. } => {
                assert!(candidates.contains(&fodder), "{candidates:?}");
                Action::ChooseCostTarget(fodder)
            }
            other => panic!(
                "unexpected decision activating Goblin Bombardment: {other:?}; stack {:?}",
                state.stack
            ),
        };
    }
    assert!(
        state
            .stack
            .last()
            .is_some_and(|item| item.targets.contains(&Target::Player(P1))),
        "the ability targets the opponent: {:?}",
        state.stack.last()
    );
    let (before, action) = last.expect("the activation reached the stack");
    let crime = |event: &CommittedEvent| matches!(event, CommittedEvent::CrimeCommitted { player, .. } if *player == P0);
    let ((fit, done), (crossed, stopped)) = at_bound(
        &before,
        bombardment,
        |s: &mut GameState| {
            let answered = step(s, action.clone());
            (answered, advance_until_decision_in_driver_v1(s))
        },
        crime,
    );
    assert_eq!(done.0, Ok(()));
    assert_eq!(fit.stack.last().unwrap().source, bombardment);
    assert_eq!(fit.objects.get(fodder).zone, Zone::Graveyard);
    // The crossing marker is the activation's last work: the latch after the
    // targeting markers ends its publication (no receipt, ability use, trigger
    // collection or priority write follows it).
    assert_eq!(
        crossed.stack.last().unwrap().source,
        bombardment,
        "{stopped:?}"
    );
}

// ---------------------------------------------------------------------------
// B32: Balance's sacrifice markers and batch.
// ---------------------------------------------------------------------------

#[test]
fn balance_sacrifice_marker_crossing_ends_the_sacrifice_before_its_batch() {
    let mut state = world();
    let balance = put(&mut state, P0, "Balance", Zone::Hand);
    let lands = [
        put(&mut state, P1, "Mountain", Zone::Battlefield),
        put(&mut state, P1, "Mountain", Zone::Battlefield),
    ];
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(balance)).unwrap();
    assert_eq!(state.stack.last().map(|item| item.source), Some(balance));
    pass_both(&mut state);
    let sacrifices = |scene: &GameState| {
        scene
            .engine
            .event_history
            .iter()
            .filter(|event| matches!(event, CommittedEvent::Sacrificed { object, .. } if lands.contains(object)))
            .count()
    };
    let first_marker = |event: &CommittedEvent| matches!(event, CommittedEvent::Sacrificed { object, .. } if lands.contains(object));
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        balance,
        advance_until_decision_in_driver_v1,
        first_marker,
    );
    assert_eq!(sacrifices(&fit), 2);
    for land in lands {
        assert_eq!(fit.objects.get(land).zone, Zone::Graveyard);
    }
    // One marker, no second marker and no batch.
    assert_eq!(sacrifices(&crossed), 1, "{stopped:?}");
    for land in lands {
        assert_eq!(crossed.objects.get(land).zone, Zone::Battlefield);
    }
}

// ---------------------------------------------------------------------------
// B33: the Saga chapter marker at the beginning of the precombat main phase.
// ---------------------------------------------------------------------------

#[test]
fn saga_chapter_marker_crossing_ends_the_precombat_main_entry() {
    let mut state = world();
    state.step = Step::Draw;
    let sagas = [
        put(&mut state, P0, "Urza's Saga", Zone::Battlefield),
        put(&mut state, P0, "Urza's Saga", Zone::Battlefield),
    ];
    for saga in sagas {
        assert_eq!(state.objects.get(saga).counters.lore, 0);
    }
    pass_both(&mut state);
    // The Saga whose chapter marker comes first.
    let mut pilot = state.clone();
    advance_until_decision(&mut pilot);
    let first = pilot
        .engine
        .event_history
        .iter()
        .find_map(|event| match event {
            CommittedEvent::SagaChapter { source, .. } if sagas.contains(source) => Some(*source),
            _ => None,
        })
        .expect("a chapter marker");
    let second = if first == sagas[0] {
        sagas[1]
    } else {
        sagas[0]
    };
    let chapter = |event: &CommittedEvent| matches!(event, CommittedEvent::SagaChapter { source, chapter: 1, .. } if *source == first);
    let ((fit, _), (crossed, stopped)) =
        at_bound(&state, first, advance_until_decision_in_driver_v1, chapter);
    assert_eq!(fit.step, Step::Main1);
    for saga in sagas {
        assert_eq!(fit.objects.get(saga).counters.lore, 1);
    }
    // Both chapter triggers are collected at an exact fit: on the stack, or
    // pending for their controller's order.
    assert!(
        fit.stack.iter().any(|item| item.source == second)
            || fit
                .engine
                .pending_triggers
                .iter()
                .any(|trigger| trigger.source == second),
        "both chapter triggers are collected at an exact fit: stack {:?}, pending {:?}",
        fit.stack,
        fit.engine.pending_triggers
    );
    // The first Saga's counter and marker only: no lore counter for the
    // second, no trigger collection.
    assert_eq!(crossed.objects.get(first).counters.lore, 1, "{stopped:?}");
    assert_eq!(crossed.objects.get(second).counters.lore, 0);
    assert!(crossed.stack.is_empty());
    assert!(crossed.engine.pending_triggers.is_empty());
}

// ---------------------------------------------------------------------------
// B35: the monarch's end step marker.
// ---------------------------------------------------------------------------

#[test]
fn monarch_end_step_marker_crossing_ends_the_step_entry() {
    let mut state = world();
    state.step = Step::Main2;
    let jailer = put(&mut state, P0, "Palace Jailer", Zone::Battlefield);
    // Palace Jailer's designation, as its entry trigger makes it.
    let mut ctx = crate::effect::ExecCtx::no_targets(jailer, P0);
    ctx.ability_source_contract = Some(AbilitySourceContractV4::capture(&state, jailer));
    crate::effect::execute(&crate::effect::EffectOp::BecomeMonarch, &ctx, &mut state);
    assert_eq!(state.monarch, Some(P0));
    assert_eq!(state.engine.halted, None);
    pass_both(&mut state);
    let marker = |event: &CommittedEvent| matches!(event, CommittedEvent::MonarchTrigger { binding } if binding.player == P0);
    let ((fit, _), (crossed, stopped)) =
        at_bound(&state, jailer, advance_until_decision_in_driver_v1, marker);
    assert_eq!(fit.step, Step::End);
    assert!(
        !fit.stack.is_empty() || !fit.engine.pending_triggers.is_empty(),
        "the monarch's draw trigger is collected at an exact fit"
    );
    // No trigger collection after the crossing marker.
    assert_eq!(crossed.step, Step::End, "{stopped:?}");
    assert!(crossed.stack.is_empty());
    assert!(crossed.engine.pending_triggers.is_empty());
}

// ---------------------------------------------------------------------------
// A150: Chain Lightning's copy payment receipt.
// ---------------------------------------------------------------------------

#[test]
fn chain_lightning_copy_payment_receipt_crossing_keeps_the_payment_stage() {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain Lightning", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    // The damaged player can pay {R}{R} to copy it.
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Player(P1))).unwrap();
    let mut offered = false;
    for _ in 0..8 {
        match advance_until_decision(&mut state) {
            Decision::ChooseSpellCopyPayment { player, spell } => {
                assert_eq!((player, spell), (P1, chain));
                offered = true;
                break;
            }
            Decision::CastSpellOrPass { .. } => step(&mut state, Action::Pass).unwrap(),
            other => panic!("unexpected decision resolving Chain Lightning: {other:?}"),
        }
    }
    assert!(offered, "the copy payment was offered");
    let stage = |scene: &GameState| {
        scene
            .engine
            .pending_spell_copy
            .as_ref()
            .map(|pending| pending.stage)
    };
    assert_eq!(stage(&state), Some(SpellCopyStage::Payment));
    let receipt =
        |event: &CommittedEvent| matches!(event, CommittedEvent::SpellCopyCostPaidV1 { .. });
    let ((fit, paid), (crossed, stopped)) = at_bound(
        &state,
        chain,
        |s: &mut GameState| step(s, Action::ChooseSpellCopyPayment(true)),
        receipt,
    );
    assert_eq!(paid, Ok(()));
    assert_eq!(stage(&fit), Some(SpellCopyStage::Copy));
    // The copy stays at its payment stage.
    assert_eq!(
        stage(&crossed),
        Some(SpellCopyStage::Payment),
        "{stopped:?}"
    );
    assert_eq!(crossed.objects.get(chain).zone, Zone::Stack);
}
