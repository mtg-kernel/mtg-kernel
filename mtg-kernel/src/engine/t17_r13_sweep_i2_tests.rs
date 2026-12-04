//! T17 round 13 (PR #1070): the pre-round-13 sweep's N2, B-2 and B-4.
//!
//! - N2: Minsc & Boo's reflexive trigger records its target publication
//!   before the targeting markers; a crossing record logs no marker.
//! - B-2: Necromancy's entry trigger puts the creature onto the battlefield,
//!   then attaches and records the link; a crossing move does neither.
//! - B-4: a sacrifice loop logs one marker per permanent, then moves them
//!   as a batch (Portal to Phyrexia); after a crossing marker no later
//!   marker reads the permanent or appends.
//!
//! Each test casts or activates the card through the driver, then puts the
//! selected receipt at step 65,537 of its decision interval: the receipt is
//! the last event, nothing is charged or written after it, the named
//! follow-up work does not run, and the bound halt names the source. The
//! same run at an exact fit (its last charge is step 65,536) completes
//! normally. (The harness of `t17_r12_open_sites_tests` and
//! `t17_r12_shim_tests`.)

use super::*;
use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
use crate::eternal_cards_v1::EternalStateV1;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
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
    for _ in 0..4 {
        put(&mut state, P0, "Plains", Zone::Library);
    }
    state
}

fn bound_halt(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: BOUND_HALT,
        source,
    }
}

fn pool(state: &mut GameState, player: PlayerId, colored: &[ManaColor], colorless: u8) {
    let pool = &mut state.players[player.index()].mana_pool;
    for color in colored {
        pool[color.pool_index()] += 1;
    }
    pool[ManaColor::C.pool_index()] += colorless;
}

/// A count read from the eternal card state (zero when it is absent).
fn records(state: &GameState, read: impl Fn(&EternalStateV1) -> usize) -> usize {
    state.eternal_v1.as_ref().map_or(0, read)
}

fn moved(object: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object: id, from: origin, to: destination, .. }
            if *id == object && *origin == from && *destination == to)
    }
}

fn top_is(state: &GameState, source: ObjectId, kind: StackItemKind) -> bool {
    state
        .stack
        .last()
        .is_some_and(|item| item.source == source && item.kind == kind)
}

fn at_priority(decision: &Decision) -> bool {
    matches!(decision, Decision::CastSpellOrPass { .. })
}

/// The fixture's answer to a target or effect-target choice.
#[derive(Default)]
struct Answers {
    target: Option<Target>,
}

impl Answers {
    fn answer(&self, decision: &Decision) -> Option<Action> {
        match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                let target = self.target?;
                assert!(
                    legal_targets.contains(&target),
                    "{target:?} in {legal_targets:?}"
                );
                Some(Action::ChooseTarget(target))
            }
            Decision::ChooseEffectTargets { legal_targets, .. }
                if self
                    .target
                    .is_some_and(|target| legal_targets.contains(&target)) =>
            {
                Some(Action::ChooseEffectTarget(self.target?))
            }
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Some(Action::FinishEffectSelection),
            _ => None,
        }
    }
}

/// Plays on until `stop` holds for the issued decision. `answers` answers
/// the fixture's choices; otherwise priority passes while the stack holds
/// something and triggers are ordered as given.
fn play_until(
    state: &mut GameState,
    stop: impl Fn(&GameState, &Decision) -> bool,
    answers: &Answers,
) -> Decision {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        // Shown only when the test fails.
        eprintln!(
            "play_until: {decision:?}; stack {:?}",
            state
                .stack
                .iter()
                .map(|item| (item.source, item.kind, item.targets.clone()))
                .collect::<Vec<_>>()
        );
        if stop(state, &decision) {
            return decision;
        }
        let action = answers
            .answer(&decision)
            .unwrap_or_else(|| match &decision {
                Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                other => panic!(
                    "unexpected fixture decision: {other:?}; stack {:?}",
                    state.stack
                ),
            });
        issue_and_step_for_test(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

/// P0 casts `card`, answering its choices, and stops with the spell on top
/// of the stack and P0 holding priority.
fn cast(state: &mut GameState, card: ObjectId, answers: &Answers) {
    assert!(at_priority(&advance_until_decision(state)));
    issue_and_step_for_test(state, Action::CastSpell(card)).unwrap();
    play_until(
        state,
        |state, decision| at_priority(decision) && top_is(state, card, StackItemKind::Spell),
        answers,
    );
}

/// Plays on, answering with `answers`, until `source`'s triggered ability is
/// on top of the stack and a player holds priority.
fn trigger_on_top(state: &mut GameState, source: ObjectId, answers: &Answers) {
    play_until(
        state,
        |state, decision| {
            at_priority(decision) && top_is(state, source, StackItemKind::TriggeredAbility)
        },
        answers,
    );
}

/// Both players pass priority; the next driver pass resolves the top of
/// the stack.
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
/// the fit and the crossed runs. (The harness of `t17_r12_open_sites_tests`.)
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

/// Both players pass with `source`'s item on top; the resolution in the
/// next driver pass runs at the bound.
fn resolve_at_bound(
    state: &mut GameState,
    source: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> ((GameState, Decision), (GameState, Decision)) {
    pass_both(state);
    at_bound(state, source, advance_until_decision_in_driver_v1, receipt)
}

/// Answers the issued decision with `action`, then runs the driver's advance
/// after it unless the answer crossed.
fn answer_and_advance(
    state: &mut GameState,
    action: Action,
) -> (Result<(), String>, Option<Decision>) {
    let answered = step(state, action);
    let next = (answered.is_ok() && crossed_v1(state).is_ok())
        .then(|| advance_until_decision_in_driver_v1(state));
    (answered, next)
}

// ---------------------------------------------------------------------------
// N2: Minsc & Boo's reflexive trigger, its target record, then the
// targeting marker.
// ---------------------------------------------------------------------------

#[test]
fn minsc_target_record_crossing_logs_no_targeting_marker() {
    let mut state = world();
    let minsc = put(
        &mut state,
        P0,
        "Minsc & Boo, Timeless Heroes",
        Zone::Battlefield,
    );
    // Its starting loyalty, as its entry gives it (no entry trigger).
    crate::planeswalker_v1::after_zone_change(&mut state, minsc, None);
    assert!(crate::planeswalker_v1::loyalty(&state, minsc).is_some_and(|loyalty| loyalty >= 2));
    let boo = put(&mut state, P0, "Boo Token", Zone::Battlefield);
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    assert!(at_priority(&advance_until_decision(&mut state)));
    // -2: sacrifice Boo, a Hamster; its reflexive trigger asks for a target.
    issue_and_step_for_test(&mut state, Action::ActivateAbility(minsc, 1)).unwrap();
    let decision = play_until(
        &mut state,
        |_, decision| matches!(decision, Decision::ChooseTargets { .. }),
        &Answers {
            target: Some(Target::Object(boo)),
        },
    );
    assert!(
        matches!(&decision, Decision::ChooseTargets { legal_targets, .. }
            if legal_targets.contains(&Target::Object(elves))),
        "{decision:?}"
    );
    let target_record = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(**journal, JournalV1::MinscTarget(_)))
    };
    let targeted = |scene: &GameState| {
        scene.engine.event_history.iter().any(
            |event| matches!(event, CommittedEvent::Targeted { target, .. } if *target == elves),
        )
    };
    assert!(!targeted(&state));
    let ((fit, (answered, _)), (crossed, stopped)) = at_bound(
        &state,
        minsc,
        |s: &mut GameState| answer_and_advance(s, Action::ChooseTarget(Target::Object(elves))),
        target_record,
    );
    assert_eq!(answered, Ok(()));
    assert!(top_is(&fit, minsc, StackItemKind::TriggeredAbility));
    assert!(targeted(&fit), "the exact fit logs the targeting marker");
    // The crossing record ends the publication: no targeting marker.
    assert!(!targeted(&crossed), "{stopped:?}");
}

// ---------------------------------------------------------------------------
// B-2: Necromancy's entry trigger, the creature's move, then the attachment
// and the link record.
// ---------------------------------------------------------------------------

#[test]
fn necromancy_entry_move_crossing_attaches_nothing_and_records_no_link() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    let necromancy = put(&mut state, P0, "Necromancy", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 2);
    let take_elves = Answers {
        target: Some(Target::Object(elves)),
    };
    cast(&mut state, necromancy, &take_elves);
    // Necromancy resolves and enters; its entry trigger targets the Elves.
    trigger_on_top(&mut state, necromancy, &take_elves);
    assert_eq!(state.objects.get(necromancy).zone, Zone::Battlefield);
    let host = |scene: &GameState| {
        scene
            .objects
            .get(necromancy)
            .v4
            .attached_to
            .map(|link| link.object)
    };
    let links = |scene: &GameState| records(scene, |e| e.c5c.necromancies.len());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        necromancy,
        moved(elves, Zone::Graveyard, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(elves).zone, Zone::Battlefield);
    assert_eq!(fit.objects.get(elves).controller, P0);
    assert_eq!(host(&fit), Some(elves));
    assert!(fit.objects.get(elves).attachments.contains(&necromancy));
    assert_eq!(links(&fit), 1);
    // The crossing move is the ability's last work.
    assert_eq!(
        crossed.objects.get(elves).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(host(&crossed), None);
    assert!(crossed.objects.get(elves).attachments.is_empty());
    assert_eq!(links(&crossed), 0);
}

// ---------------------------------------------------------------------------
// B-4: Portal to Phyrexia's sacrifice markers, then the batch.
// ---------------------------------------------------------------------------

#[test]
fn portal_to_phyrexia_sacrifice_marker_crossing_logs_no_later_marker() {
    let mut state = world();
    // Two creatures: both are sacrificed, with no choice.
    let victims = [
        put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
        put(&mut state, P1, "Llanowar Elves", Zone::Battlefield),
    ];
    let portal = put(&mut state, P0, "Portal to Phyrexia", Zone::Hand);
    pool(&mut state, P0, &[], 9);
    cast(&mut state, portal, &Answers::default());
    // Portal resolves and enters; its entry trigger goes on the stack.
    trigger_on_top(&mut state, portal, &Answers::default());
    let sacrificed = |event: &CommittedEvent| matches!(event, CommittedEvent::Sacrificed { object, .. } if victims.contains(object));
    let markers = |scene: &GameState| {
        scene
            .engine
            .event_history
            .iter()
            .filter(|event| sacrificed(event))
            .count()
    };
    assert_eq!(markers(&state), 0);
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, portal, sacrificed);
    assert_eq!(markers(&fit), 2);
    for victim in victims {
        assert_eq!(fit.objects.get(victim).zone, Zone::Graveyard);
    }
    // One marker: no later marker and no batch.
    assert_eq!(markers(&crossed), 1, "{stopped:?}");
    for victim in victims {
        assert_eq!(crossed.objects.get(victim).zone, Zone::Battlefield);
    }
}
