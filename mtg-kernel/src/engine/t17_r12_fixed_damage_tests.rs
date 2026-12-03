//! T17 round 12 (PR #1070): the fixed-source damage receipts of Fanatical
//! Firebrand ({T}, sacrifice it: 1 damage to any target) stop at their first
//! crossing.
//!
//! Each test drives the production caller (the target answer of the
//! activation, the driver's resolution, a Ward counter) and puts one receipt
//! at step 65,537 of its decision interval: the receipt is the last history
//! event, nothing is charged or written after it, the named follow-up work
//! does not run, and the next driver call returns the bound halt naming the
//! first source without appending. The same run ending at exactly step
//! 65,536 completes normally, and a run with the receipt at step 65,536
//! commits it.
//!
//! Sites: B64 is the departure receipt (`FixedDamageDepartureV3`, and the
//! tap before it), B65 the paid receipt (`FixedDamagePaidV3`) and B66 the
//! removal receipt (`FixedDamageRemovedV3`) on the resolved, no legal
//! target, countered and resumed resolution paths.

use super::*;
use crate::event::ReplacementEffectKind;
use crate::fixed_source_damage_v3::OutcomeV3;
use crate::policy_observation_v6::tests::{put, ready_state_for};
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1, steps_since_decision_v1, STEP_BOUND_V1,
};

const SEATS: [PlayerId; 2] = [PlayerId::P0, PlayerId::P1];
const BOUND_HALT: UnsupportedMechanic = UnsupportedMechanic::StepBoundExceeded;
/// A loose ceiling on one fixture run's charges: each candidate crossing is
/// one more run of the fixture.
const MAX_COST: u64 = 4096;

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: BOUND_HALT,
        source,
    }
}

/// The interval as if `steps` charges were already taken in it.
fn start_at(state: &mut GameState, steps: u64) {
    state
        .engine
        .event_history
        .set_step_budget_v1(crate::event_history_v1::StepBudgetV1 {
            steps,
            ..Default::default()
        });
}

/// The pilot, the exact fit and the crossing of one receipt.
struct BoundRuns<T> {
    /// The run whose last charge is step 65,536, and its result.
    fit: GameState,
    fit_out: T,
    /// The run whose selected receipt is step 65,537, and its result.
    crossed: GameState,
    crossed_out: T,
}

/// Runs `run` from `origin` three ways: a pilot from step 0 that finds the
/// first new event `receipt` selects; an exact fit whose last charge is step
/// 65,536 (it completes with the pilot's history and no halt); the receipt
/// as step 65,536 (it is committed); and the receipt as step 65,537 (the
/// crossing: it is the last event, and no charge or tracked write follows
/// it). `what` names the case in every failure message.
fn at_receipt<T: std::fmt::Debug>(
    what: &str,
    origin: &GameState,
    run: impl Fn(&mut GameState) -> T,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> BoundRuns<T> {
    let start = origin.engine.event_history.len();
    let find = |state: &GameState| {
        (start..state.engine.event_history.len()).find(|&at| {
            state
                .engine
                .event_history
                .get(at)
                .is_some_and(|event| receipt(event))
        })
    };

    let mut pilot = origin.clone();
    start_at(&mut pilot, 0);
    let pilot_out = run(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!(
        (1..=MAX_COST).contains(&cost),
        "{what}: the pilot run cost {cost} steps (result {pilot_out:?})"
    );
    assert_eq!(
        pilot.engine.halted, None,
        "{what}: the unbounded pilot halted (result {pilot_out:?})"
    );
    let expected = find(&pilot).unwrap_or_else(|| {
        panic!("{what}: the pilot run commits no selected receipt (result {pilot_out:?})")
    });

    let mut fit = origin.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let fit_out = run(&mut fit);
    assert_eq!(
        steps_since_decision_v1(&fit),
        STEP_BOUND_V1,
        "{what}: the exact fit does not end at step 65,536 (result {fit_out:?})"
    );
    assert!(
        crossed_v1(&fit).is_ok(),
        "{what}: the exact fit crossed (result {fit_out:?})"
    );
    assert_eq!(
        fit.engine.halted, None,
        "{what}: the exact fit halted (result {fit_out:?})"
    );
    assert!(
        fit.engine.event_history == pilot.engine.event_history,
        "{what}: the exact fit's history differs from the unbounded pilot's"
    );

    for remaining in 0..cost {
        let mut crossed = origin.clone();
        start_at(&mut crossed, STEP_BOUND_V1 - remaining);
        late_charges_v1::take();
        late_writes_v1::take();
        let crossed_out = run(&mut crossed);
        let late_charges = late_charges_v1::take();
        let late_writes = late_writes_v1::take();
        if find(&crossed) != Some(expected) {
            // An earlier charge crossed: the receipt is not reached.
            continue;
        }
        let after = (expected + 1..crossed.engine.event_history.len())
            .filter_map(|at| crossed.engine.event_history.get(at))
            .collect::<Vec<_>>();
        assert!(
            after.is_empty(),
            "{what}: events after the crossing receipt: {after:?}"
        );
        assert_eq!(
            steps_since_decision_v1(&crossed),
            STEP_BOUND_V1 + 1,
            "{what}: the receipt is not the crossing charge (result {crossed_out:?})"
        );
        assert!(
            crossed.engine.event_history.get(expected) == pilot.engine.event_history.get(expected),
            "{what}: the crossing receipt differs from the pilot's"
        );
        assert!(
            late_charges.is_empty(),
            "{what}: charges after the crossing: {late_charges:?}"
        );
        assert!(
            late_writes.is_empty(),
            "{what}: writes after the crossing: {late_writes:?}"
        );

        let mut below = origin.clone();
        start_at(&mut below, STEP_BOUND_V1 - remaining - 1);
        let below_out = run(&mut below);
        assert_eq!(
            find(&below),
            Some(expected),
            "{what}: the receipt as step 65,536 is not committed (result {below_out:?})"
        );
        assert!(
            below.engine.event_history.get(expected) == pilot.engine.event_history.get(expected),
            "{what}: the receipt as step 65,536 differs from the pilot's"
        );
        return BoundRuns {
            fit,
            fit_out,
            crossed,
            crossed_out,
        };
    }
    panic!("{what}: the selected receipt was never the crossing charge");
}

/// The crossing is settled with `source`, and the next driver call returns
/// the bound halt naming it without appending.
fn assert_bound_halt(what: &str, crossed: &mut GameState, source: ObjectId) {
    assert_ne!(source, ObjectId(0), "{what}: the source is the sentinel");
    assert_eq!(
        crossed.engine.halted,
        Some((BOUND_HALT, source)),
        "{what}: the crossing is not settled with the first source"
    );
    let events = crossed.engine.event_history.len();
    let next = advance_until_decision(crossed);
    assert_eq!(
        next,
        bound_halt(source),
        "{what}: the next driver call is not the bound halt naming the first source"
    );
    assert_eq!(
        crossed.engine.event_history.len(),
        events,
        "{what}: the driver call after the crossing appended"
    );
    assert_eq!(
        crossed.engine.halted,
        Some((BOUND_HALT, source)),
        "{what}: the halt changed after the driver call"
    );
}

fn new_events(origin: &GameState, world: &GameState) -> Vec<CommittedEvent> {
    (origin.engine.event_history.len()..world.engine.event_history.len())
        .filter_map(|at| world.engine.event_history.get(at).cloned())
        .collect()
}

fn fire_item(state: &GameState, fire: ObjectId) -> Option<&StackItem> {
    state.stack.iter().find(|item| item.source == fire)
}

fn targeted(events: &[CommittedEvent], target: ObjectId) -> bool {
    events.iter().any(
        |event| matches!(event, CommittedEvent::Targeted { target: object, .. } if *object == target),
    )
}

/// Fanatical Firebrand's activation waiting for its target answer.
struct Activation {
    state: GameState,
    fire: ObjectId,
    target: ObjectId,
}

/// `caster`'s Firebrand and the opponent's `target_name` creature. `setup`
/// adds what a case needs (it sees the target) before the first decision is
/// issued; its result is returned with the fixture.
fn activation<X>(
    caster: PlayerId,
    target_name: &str,
    setup: impl FnOnce(&mut GameState, ObjectId) -> X,
) -> (Activation, X) {
    let mut state = ready_state_for(caster);
    // Keep every tested object distinct from the no-source sentinel.
    put(&mut state, caster.opponent(), "Forest", Zone::Library);
    let fire = put(&mut state, caster, "Fanatical Firebrand", Zone::Battlefield);
    let target = put(
        &mut state,
        caster.opponent(),
        target_name,
        Zone::Battlefield,
    );
    assert!(![fire, target].contains(&ObjectId(0)));
    let extra = setup(&mut state, target);
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player, .. } if player == caster),
        "{caster:?}: expected the caster's priority, got {decision:?}"
    );
    issue_and_step_for_test(&mut state, Action::ActivateAbility(fire, 0)).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(&decision, Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(target))),
        "{caster:?}: expected the Firebrand target choice, got {decision:?}"
    );
    (
        Activation {
            state,
            fire,
            target,
        },
        extra,
    )
}

/// Answers the issued target choice, then runs the driver's advance after
/// it, where the activation's cost payment and publication finish; returns
/// the answer's result. A crossing in the answer itself leaves no advance.
fn choose(target: ObjectId) -> impl Fn(&mut GameState) -> Result<(), String> {
    move |state| {
        let answered = step(state, Action::ChooseTarget(Target::Object(target)));
        if answered.is_ok() && crossed_v1(state).is_ok() {
            advance_until_decision_in_driver_v1(state);
        }
        answered
    }
}

/// Answers the target and returns the world with the paid activation on the
/// stack and the caster's priority issued.
fn answered(activation: &mut Activation, caster: PlayerId) {
    choose(activation.target)(&mut activation.state).unwrap();
    let decision = advance_until_decision(&mut activation.state);
    assert!(
        matches!(decision, Decision::CastSpellOrPass { player, .. } if player == caster),
        "{caster:?}: expected the caster's priority over the paid activation, got {decision:?}"
    );
    let item = fire_item(&activation.state, activation.fire)
        .unwrap_or_else(|| panic!("{caster:?}: the paid Firebrand activation is on the stack"));
    assert!(item.v4.fixed_damage_paid_v3.0.is_some());
}

/// Both players pass priority, starting with the issued decision. The top
/// of the stack resolves in the next driver call.
fn pass_both(state: &mut GameState, what: &str) {
    for _ in 0..2 {
        let decision = advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{what}: expected a priority decision, got {decision:?}"
        );
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true], "{what}");
}

/// The answered activation completed: the sacrifice was paid, the stack
/// object carries its paid marker, the target was marked and the caster
/// holds priority.
fn assert_activation_completed(what: &str, origin: &Activation, fit: &GameState) {
    assert_eq!(
        fit.objects.get(origin.fire).zone,
        Zone::Graveyard,
        "{what}: the exact fit did not sacrifice Firebrand"
    );
    let item = fire_item(fit, origin.fire)
        .unwrap_or_else(|| panic!("{what}: the exact fit has no Firebrand stack object"));
    assert!(
        item.v4.fixed_damage_paid_v3.0.is_some(),
        "{what}: the exact fit's stack object has no paid marker"
    );
    assert!(
        targeted(&new_events(&origin.state, fit), origin.target),
        "{what}: the exact fit logged no targeting marker"
    );
    assert!(fit.engine.pending_activation.is_none(), "{what}");
}

// ---------------------------------------------------------------------------
// B64: the departure receipt, and the tap before it.
// ---------------------------------------------------------------------------

#[test]
fn firebrand_tap_crossing_stops_before_the_departure_receipt_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand tap");
        let (origin, ()) = activation(caster, "Llanowar Elves", |_, _| ());
        let fire = origin.fire;
        let runs = at_receipt(
            &what,
            &origin.state,
            choose(origin.target),
            |event| matches!(event, CommittedEvent::Tap { object } if *object == fire),
        );
        assert_eq!(runs.fit_out, Ok(()), "{what}");
        assert_activation_completed(&what, &origin, &runs.fit);

        let mut crossed = runs.crossed;
        let events = new_events(&origin.state, &crossed);
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, CommittedEvent::FixedDamageDepartureV3 { .. })),
            "{what}: a departure receipt followed the crossing tap"
        );
        assert_eq!(
            crossed.objects.get(fire).zone,
            Zone::Battlefield,
            "{what}: the sacrifice was paid after the crossing tap"
        );
        assert!(crossed.objects.get(fire).tapped, "{what}: the tap is kept");
        assert!(
            fire_item(&crossed, fire).is_none(),
            "{what}: a stack object was published after the crossing tap"
        );
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

#[test]
fn firebrand_departure_receipt_crossing_stops_before_the_sacrifice_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand departure receipt");
        let (origin, ()) = activation(caster, "Llanowar Elves", |_, _| ());
        let fire = origin.fire;
        let runs = at_receipt(&what, &origin.state, choose(origin.target), |event| {
            matches!(event, CommittedEvent::FixedDamageDepartureV3 { departure }
                if departure.snapshot.card_def == origin.state.objects.get(fire).card_def)
        });
        assert_eq!(runs.fit_out, Ok(()), "{what}");
        assert_activation_completed(&what, &origin, &runs.fit);

        let mut crossed = runs.crossed;
        let events = new_events(&origin.state, &crossed);
        assert!(
            events
                .iter()
                .any(|event| matches!(event, CommittedEvent::Tap { object } if *object == fire)),
            "{what}: the tap before the receipt is kept"
        );
        assert!(
            !events.iter().any(
                |event| matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == fire)
            ),
            "{what}: the sacrifice was paid after the crossing receipt"
        );
        assert_eq!(
            crossed.objects.get(fire).zone,
            Zone::Battlefield,
            "{what}: Firebrand left the battlefield after the crossing receipt"
        );
        assert!(
            fire_item(&crossed, fire).is_none(),
            "{what}: a stack object was published after the crossing receipt"
        );
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

// ---------------------------------------------------------------------------
// B65: the paid receipt.
// ---------------------------------------------------------------------------

#[test]
fn firebrand_paid_receipt_crossing_stops_the_publication_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand paid receipt");
        let (origin, ()) = activation(caster, "Llanowar Elves", |_, _| ());
        let fire = origin.fire;
        let runs = at_receipt(&what, &origin.state, choose(origin.target), |event| {
            matches!(event, CommittedEvent::FixedDamagePaidV3 { payment }
                if payment.item.source == fire)
        });
        assert_eq!(runs.fit_out, Ok(()), "{what}");
        assert_activation_completed(&what, &origin, &runs.fit);

        let mut crossed = runs.crossed;
        // The sacrifice and the stack object come before the receipt.
        assert_eq!(crossed.objects.get(fire).zone, Zone::Graveyard, "{what}");
        let item = fire_item(&crossed, fire)
            .unwrap_or_else(|| panic!("{what}: the stack object precedes the receipt"));
        assert!(item.v4.fixed_damage_paid_v3.0.is_some(), "{what}");
        // No targeting marker follows it; the ability use and priority
        // writes are tracked by `late_writes_v1` ("ability use",
        // "activation priority"), which `at_receipt` found empty.
        assert!(
            !targeted(&new_events(&origin.state, &crossed), origin.target),
            "{what}: a targeting marker followed the crossing receipt"
        );
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

// ---------------------------------------------------------------------------
// B66: the removal receipt.
// ---------------------------------------------------------------------------

fn removed(fire: ObjectId, outcome: OutcomeV3) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::FixedDamageRemovedV3 { removal }
            if removal.outcome == outcome && removal.item.source == fire)
    }
}

/// The resolved path: the driver resolves the activation, then the receipt
/// chain ends with the removal receipt before the finish hooks.
#[test]
fn firebrand_resolved_removal_receipt_crossing_stops_before_the_finish_hooks_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand resolved removal receipt");
        let (mut origin, ()) = activation(caster, "Llanowar Elves", |_, _| ());
        answered(&mut origin, caster);
        pass_both(&mut origin.state, &what);
        let (fire, target) = (origin.fire, origin.target);
        let runs = at_receipt(
            &what,
            &origin.state,
            advance_until_decision_in_driver_v1,
            removed(fire, OutcomeV3::Resolved),
        );
        assert!(
            matches!(runs.fit_out, Decision::CastSpellOrPass { .. }),
            "{what}: the exact fit returned {:?}",
            runs.fit_out
        );
        assert!(runs.fit.stack.is_empty(), "{what}");
        assert_eq!(
            runs.fit.objects.get(target).zone,
            Zone::Graveyard,
            "{what}: the exact fit's target did not die"
        );

        let mut crossed = runs.crossed;
        assert_eq!(runs.crossed_out, bound_halt(fire), "{what}");
        assert!(fire_item(&crossed, fire).is_none(), "{what}");
        // The damage precedes the receipt; the state-based check after the
        // resolution does not run.
        assert_eq!(crossed.objects.get(target).damage, 1, "{what}");
        assert_eq!(
            crossed.objects.get(target).zone,
            Zone::Battlefield,
            "{what}: state-based actions ran after the crossing receipt"
        );
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

/// The no-legal-target path: the caster's own Lightning Bolt kills the
/// target in response, so the activation has no legal target when it
/// resolves.
#[test]
fn firebrand_no_legal_target_removal_receipt_crossing_stops_before_the_finish_hooks_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand no-legal-target removal receipt");
        let (mut origin, bolt) = activation(caster, "Llanowar Elves", |state, _| {
            state.players[caster.index()].mana_pool[ManaColor::R.pool_index()] = 1;
            put(state, caster, "Lightning Bolt", Zone::Hand)
        });
        let (fire, target) = (origin.fire, origin.target);
        answered(&mut origin, caster);
        let state = &mut origin.state;
        issue_and_step_for_test(state, Action::CastSpell(bolt)).unwrap();
        for _ in 0..8 {
            match advance_until_decision(state) {
                Decision::ChooseTargets { legal_targets, .. } => {
                    assert!(legal_targets.contains(&Target::Object(target)), "{what}");
                    issue_and_step_for_test(state, Action::ChooseTarget(Target::Object(target)))
                        .unwrap();
                }
                Decision::CastSpellOrPass { .. } => break,
                other => panic!("{what}: expected the Bolt's target or priority, got {other:?}"),
            }
        }
        assert_eq!(
            state.stack.last().map(|item| item.source),
            Some(bolt),
            "{what}: the Bolt is on top of the Firebrand activation"
        );
        // The Bolt resolves and the target dies; the activation stays.
        pass_both(state, &what);
        let decision = advance_until_decision(state);
        assert!(
            matches!(decision, Decision::CastSpellOrPass { .. }),
            "{what}: expected priority after the Bolt, got {decision:?}"
        );
        assert_eq!(state.objects.get(target).zone, Zone::Graveyard, "{what}");
        assert!(fire_item(state, fire).is_some(), "{what}");
        pass_both(state, &what);

        let runs = at_receipt(
            &what,
            &origin.state,
            advance_until_decision_in_driver_v1,
            removed(fire, OutcomeV3::NoLegalTarget),
        );
        assert!(
            matches!(runs.fit_out, Decision::CastSpellOrPass { .. }),
            "{what}: the exact fit returned {:?}",
            runs.fit_out
        );
        assert!(runs.fit.stack.is_empty(), "{what}");

        let mut crossed = runs.crossed;
        assert_eq!(runs.crossed_out, bound_halt(fire), "{what}");
        assert!(fire_item(&crossed, fire).is_none(), "{what}");
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

/// The countered path through the counter primitive the model test uses
/// (`counter_stack_item_by_id`). The primitive returns the crossing to its
/// caller unsettled; here the test is that caller and settles it with the
/// activation's source.
#[test]
fn firebrand_countered_removal_receipt_crossing_stops_the_counter_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand countered removal receipt");
        let (mut origin, ()) = activation(caster, "Llanowar Elves", |_, _| ());
        answered(&mut origin, caster);
        let (fire, target) = (origin.fire, origin.target);
        let item = fire_item(&origin.state, fire).unwrap().clone();
        let id = item.v4.stack_item_id;
        let runs = at_receipt(
            &what,
            &origin.state,
            |state| counter_stack_item_by_id(state, id),
            removed(fire, OutcomeV3::Countered),
        );
        assert!(
            matches!(&runs.fit_out, Ok(Some(countered)) if *countered == item),
            "{what}: the exact fit returned {:?}",
            runs.fit_out
        );
        assert!(fire_item(&runs.fit, fire).is_none(), "{what}");
        assert_eq!(runs.fit.objects.get(target).damage, 0, "{what}");

        let mut crossed = runs.crossed;
        let crossing = match runs.crossed_out {
            Err(StopV1::Crossed(crossing)) => crossing,
            other => panic!("{what}: the primitive did not return the crossing: {other:?}"),
        };
        assert_eq!(
            crossed.engine.halted, None,
            "{what}: the primitive settled the crossing itself"
        );
        assert!(fire_item(&crossed, fire).is_none(), "{what}");
        assert_eq!(crossed.objects.get(target).damage, 0, "{what}");
        assert_eq!(crossing.settle_at(&mut crossed, fire), Some(fire), "{what}");
        assert_bound_halt(&what, &mut crossed, fire);
    }
}

/// The countered path through a real game answer: the Firebrand targets
/// Cackling Prowler (Ward {2}) and its controller cannot pay, so the
/// resolving Ward trigger counters the activation. The crossing is work of
/// that trigger's resolution, so the bound halt names the Ward trigger's
/// source (Cackling Prowler), not Firebrand.
#[test]
fn firebrand_ward_countered_removal_receipt_crossing_names_the_ward_source_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand Ward-countered removal receipt");
        let (mut origin, ()) = activation(caster, "Cackling Prowler", |_, _| ());
        answered(&mut origin, caster);
        let (fire, prowler) = (origin.fire, origin.target);
        assert_eq!(
            origin
                .state
                .stack
                .last()
                .map(|item| (item.source, item.kind)),
            Some((prowler, StackItemKind::TriggeredAbility)),
            "{what}: the Ward trigger is on top of the Firebrand activation"
        );
        pass_both(&mut origin.state, &what);
        let runs = at_receipt(
            &what,
            &origin.state,
            advance_until_decision_in_driver_v1,
            removed(fire, OutcomeV3::Countered),
        );
        assert!(
            matches!(runs.fit_out, Decision::CastSpellOrPass { .. }),
            "{what}: the exact fit returned {:?}",
            runs.fit_out
        );
        assert!(runs.fit.stack.is_empty(), "{what}");
        assert_eq!(runs.fit.objects.get(prowler).damage, 0, "{what}");

        let mut crossed = runs.crossed;
        assert_eq!(runs.crossed_out, bound_halt(prowler), "{what}");
        assert!(fire_item(&crossed, fire).is_none(), "{what}");
        assert_bound_halt(&what, &mut crossed, prowler);
    }
}

/// The resumed resolution tail: a Crystal Barricade and a prevention shield
/// on the target make the resolution suspend for the target's controller's
/// prevention order (as in the Crystal v22 human-menu fixture). The answer
/// resumes it, and the resumed tail commits the removal receipt before its
/// finish hooks.
#[test]
fn firebrand_resumed_removal_receipt_crossing_stops_the_resumed_tail_both_seats() {
    for caster in SEATS {
        let what = format!("{caster:?} Firebrand resumed removal receipt");
        let chooser = caster.opponent();
        let (mut origin, ()) = activation(caster, "Llanowar Elves", |state, target| {
            let wall = put(state, chooser, "Crystal Barricade", Zone::Battlefield);
            state.engine.next_replacement_id += 1;
            state.engine.active_replacements.push(ActiveReplacement {
                id: state.engine.next_replacement_id,
                source: wall,
                kind: ReplacementEffectKind::PreventNextDamage {
                    target: Target::Object(target),
                    remaining: 1,
                },
            });
        });
        answered(&mut origin, caster);
        let fire = origin.fire;
        let state = &mut origin.state;
        let mut suspended = false;
        for _ in 0..8 {
            match advance_until_decision(state) {
                Decision::ChooseEffectOption { player, .. } if player == chooser => {
                    suspended = true;
                    break;
                }
                Decision::CastSpellOrPass { .. } => {
                    issue_and_step_for_test(state, Action::Pass).unwrap();
                }
                other => panic!("{what}: expected priority or the prevention order, got {other:?}"),
            }
        }
        assert!(suspended, "{what}: the resolution never suspended");
        assert!(state.engine.pending_effect.is_some(), "{what}");

        let runs = at_receipt(
            &what,
            &origin.state,
            |state| {
                let answer = issue_and_step_for_test(state, Action::ChooseEffectOption(0));
                (answer, advance_until_decision_in_driver_v1(state))
            },
            removed(fire, OutcomeV3::Resolved),
        );
        assert_eq!(runs.fit_out.0, Ok(()), "{what}");
        assert!(
            !matches!(runs.fit_out.1, Decision::Halted { .. }),
            "{what}: the exact fit returned {:?}",
            runs.fit_out.1
        );
        assert!(runs.fit.engine.pending_effect.is_none(), "{what}");
        assert!(fire_item(&runs.fit, fire).is_none(), "{what}");

        let mut crossed = runs.crossed;
        assert_eq!(runs.crossed_out.1, bound_halt(fire), "{what}");
        assert!(fire_item(&crossed, fire).is_none(), "{what}");
        assert_bound_halt(&what, &mut crossed, fire);
    }
}
