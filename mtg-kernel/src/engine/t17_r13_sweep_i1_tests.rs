//! T17 round 13 (PR #1070): the pre-round-13 sweep's N1, Chain Lightning's
//! copy answers after the copy payment (A150's later stages).
//!
//! Each test answers a live copy decision through `step` with the selected
//! receipt at step 65,537 of the answer's interval: the copy's targeting
//! marker after a kept target or a new one, or the resolving spell's own
//! departure after a declined copy. The receipt is the last event, nothing
//! is charged or written after it (no publication, parent lookup, departure
//! or stack scan), the pending copy keeps its stage where its marker
//! crossed, and the bound halt names the resolving Chain Lightning. The same
//! answer at an exact fit (its last charge is step 65,536) completes
//! normally.

use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_reads_v1, late_writes_v1, receipt_tests_v1::start_at,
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

/// Runs `run` at an exact fit (its last charge is step 65,536), then with
/// the selected receipt as step 65,537. At the crossing the receipt is the
/// last event, nothing is charged or written after it, and the next driver
/// call returns the bound halt naming `source` without appending. Returns
/// the fit and the crossed runs. (As in `t17_r12_open_sites_tests`.)
fn at_bound<T: std::fmt::Debug>(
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

fn stage(scene: &GameState) -> Option<SpellCopyStage> {
    scene
        .engine
        .pending_spell_copy
        .as_ref()
        .map(|pending| pending.stage)
}

/// Chain Lightning's objects: the spell, the opponent's creature it targets
/// and the caster's own creature (a new target for the copy).
struct ChainV1 {
    chain: ObjectId,
    theirs: ObjectId,
    mine: ObjectId,
}

/// P0's Chain Lightning targets P1's creature and resolves to its copy
/// payment offer (A150's fixture with a permanent target, so the copy's
/// final targets log a marker). P1 has {R}{R} floating for the copy. The
/// offer is issued on the returned world.
fn chain_at_payment() -> (GameState, ChainV1) {
    let mut state = world();
    let chain = put(&mut state, P0, "Chain Lightning", Zone::Hand);
    let theirs = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let mine = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[1].mana_pool[ManaColor::R.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(chain)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseTarget(Target::Object(theirs))).unwrap();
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
    assert_eq!(stage(&state), Some(SpellCopyStage::Payment));
    assert_eq!(state.objects.get(theirs).zone, Zone::Battlefield);
    let objects = ChainV1 {
        chain,
        theirs,
        mine,
    };
    (state, objects)
}

/// The copy paid for and created: its retarget decision is issued on the
/// returned world. Returns the copy's source and stack incarnation.
fn chain_at_retarget() -> (GameState, ChainV1, ObjectId, StackItemId) {
    let (mut state, objects) = chain_at_payment();
    step(&mut state, Action::ChooseSpellCopyPayment(true)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectOption { player: PlayerId::P1, source, option_count: 2 }
            if source == objects.chain
    ));
    step(&mut state, Action::ChooseEffectOption(1)).unwrap();
    let copy = match advance_until_decision(&mut state) {
        Decision::ChooseSpellCopyRetarget { player, copy } => {
            assert_eq!(player, P1);
            copy
        }
        other => panic!("expected the copy retarget decision: {other:?}"),
    };
    assert_eq!(stage(&state), Some(SpellCopyStage::Retarget));
    let top = state.stack.last().expect("the copy is on the stack");
    assert_eq!(top.source, copy);
    assert!(top.is_copy);
    assert_eq!(top.targets, vec![Target::Object(objects.theirs)]);
    let copy_item = top.v4.stack_item_id;
    (state, objects, copy, copy_item)
}

/// The copy's final targeting marker for `target`.
fn copy_marker(target: ObjectId, copy_item: StackItemId) -> impl Fn(&CommittedEvent) -> bool {
    move |event: &CommittedEvent| {
        matches!(event, CommittedEvent::Targeted { target: marked, targeting_stack_item, .. }
            if *marked == target && *targeting_stack_item == copy_item)
    }
}

// ---------------------------------------------------------------------------
// N1: the copy's targeting marker after a kept target.
// ---------------------------------------------------------------------------

#[test]
fn chain_lightning_copy_marker_crossing_after_a_kept_target_keeps_the_retarget_stage() {
    let (state, objects, copy, copy_item) = chain_at_retarget();
    let ((fit, kept), (crossed, stopped)) = at_bound(
        &state,
        objects.chain,
        |s: &mut GameState| step(s, Action::ChooseSpellCopyRetarget(false)),
        copy_marker(objects.theirs, copy_item),
    );
    assert_eq!(kept, Ok(()));
    // At an exact fit the parent finishes: it leaves the stack, and the copy
    // stays on it.
    assert_eq!(stage(&fit), None);
    assert_eq!(fit.objects.get(objects.chain).zone, Zone::Graveyard);
    assert_eq!(fit.stack.len(), 1);
    assert_eq!(fit.stack[0].source, copy);
    // The crossing marker ends the answer: the copy keeps its retarget stage,
    // and the parent stays on the stack under it.
    assert_eq!(stopped, Ok(()));
    assert_eq!(stage(&crossed), Some(SpellCopyStage::Retarget));
    assert_eq!(crossed.objects.get(objects.chain).zone, Zone::Stack);
    assert_eq!(crossed.stack.len(), 2);
    assert_eq!(crossed.stack.last().unwrap().source, copy);
}

// ---------------------------------------------------------------------------
// N1: the copy's targeting marker after a new target.
// ---------------------------------------------------------------------------

#[test]
fn chain_lightning_copy_marker_crossing_after_a_new_target_keeps_the_target_stage() {
    let (mut state, objects, copy, copy_item) = chain_at_retarget();
    step(&mut state, Action::ChooseSpellCopyRetarget(true)).unwrap();
    match advance_until_decision(&mut state) {
        Decision::ChooseTargets {
            player,
            spell,
            legal_targets,
            ..
        } => {
            assert_eq!((player, spell), (P1, copy));
            assert!(legal_targets.contains(&Target::Object(objects.mine)));
        }
        other => panic!("expected the copy's target selection: {other:?}"),
    }
    assert_eq!(stage(&state), Some(SpellCopyStage::Target));
    let ((fit, chosen), (crossed, stopped)) = at_bound(
        &state,
        objects.chain,
        |s: &mut GameState| step(s, Action::ChooseTarget(Target::Object(objects.mine))),
        copy_marker(objects.mine, copy_item),
    );
    assert_eq!(chosen, Ok(()));
    assert_eq!(stage(&fit), None);
    assert_eq!(fit.objects.get(objects.chain).zone, Zone::Graveyard);
    assert_eq!(fit.stack.len(), 1);
    assert_eq!(fit.stack[0].source, copy);
    assert_eq!(fit.stack[0].targets, vec![Target::Object(objects.mine)]);
    // The crossing marker ends the answer: the copy keeps its target stage,
    // and the parent stays on the stack under it.
    assert_eq!(stopped, Ok(()));
    assert_eq!(stage(&crossed), Some(SpellCopyStage::Target));
    assert_eq!(crossed.objects.get(objects.chain).zone, Zone::Stack);
    assert_eq!(crossed.stack.len(), 2);
    assert_eq!(crossed.stack.last().unwrap().source, copy);
}

// ---------------------------------------------------------------------------
// N1: the resolving spell's departure after a declined copy.
// ---------------------------------------------------------------------------

#[test]
fn chain_lightning_departure_crossing_after_a_declined_copy_names_the_spell() {
    let (state, objects) = chain_at_payment();
    let chain = objects.chain;
    let departure = move |event: &CommittedEvent| {
        matches!(
            event,
            CommittedEvent::ZoneChange { object, from: Zone::Stack, to: Zone::Graveyard, .. }
                if *object == chain
        )
    };
    let ((fit, declined), (crossed, stopped)) = at_bound(
        &state,
        chain,
        |s| {
            late_reads_v1::take();
            let result = step(s, Action::ChooseSpellCopyPayment(false));
            let late_reads = late_reads_v1::take();
            assert!(
                late_reads.is_empty(),
                "size-dependent reads after the crossing: {late_reads:?}"
            );
            result
        },
        departure,
    );
    assert_eq!(declined, Ok(()));
    assert_eq!(stage(&fit), None);
    assert_eq!(fit.objects.get(chain).zone, Zone::Graveyard);
    assert!(fit.stack.is_empty());
    assert!(
        fit.engine.priority_round > state.engine.priority_round,
        "the exact fit opens priority"
    );
    // The departure removes the spell from the stack. The halt still names
    // the spell, and the crossing leaves the priority round untouched.
    assert_eq!(stopped, Ok(()));
    assert_eq!(stage(&crossed), None);
    assert_eq!(crossed.objects.get(chain).zone, Zone::Graveyard);
    assert!(crossed.stack.is_empty());
    assert_eq!(crossed.engine.priority_round, state.engine.priority_round);
}
