//! T17 round 12 (PR #1070): the callers of the public executor shim
//! `effect::execute`, which defers a crossing, now run the typed executor
//! and stop at its crossing (9a4b8c61a); the Adventure and Omen spell
//! departures stop at the latch after the departure.
//!
//! Each test casts or activates the card through the driver, then puts the
//! receipt the typed call commits (the zone move, the token, the damage, the
//! counter) at step 65,537 of the resolution's decision interval: the
//! receipt is the last event, nothing is charged or written after it, the
//! named follow-up work does not run, and the bound halt names the resolving
//! item's source. The same run at an exact fit (its last charge is step
//! 65,536) does the follow-up work.

use super::*;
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

fn token_def(name: &str) -> u16 {
    card_def::card_id_by_name(name).unwrap_or_else(|| panic!("fixture token: {name}"))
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

fn token_for(token: u16, player: PlayerId) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::CreateToken { token_def, controller, .. }
            if *token_def == token && *controller == player)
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

/// The fixture's answers to a cast's or trigger's choices.
#[derive(Default)]
struct Answers {
    /// The announced X, or the multikicker count.
    x: Option<u16>,
    /// The spell mode (an Adventure or Omen half is mode 1).
    mode: Option<u8>,
    kick: Option<bool>,
    target: Option<Target>,
}

impl Answers {
    fn answer(&self, decision: &Decision) -> Option<Action> {
        match decision {
            Decision::ChooseEffectOption { option_count, .. } => {
                let x = self.x?;
                assert!(x < *option_count, "X {x} not in 0..{option_count}");
                Some(Action::ChooseEffectOption(x))
            }
            Decision::ChooseSpellMode { legal_modes, .. } => {
                let mode = self.mode?;
                assert!(legal_modes.contains(&mode), "{mode} not in {legal_modes:?}");
                Some(Action::ChooseSpellMode(mode))
            }
            Decision::ChooseCastMode { options, .. } => {
                let mode = usize::from(self.mode?);
                Some(Action::ChooseCastMode(options[mode.min(options.len() - 1)]))
            }
            Decision::ChooseKicker { .. } => Some(Action::ChooseKicker(self.kick?)),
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
/// after it (where a resumed program finishes) unless the answer crossed.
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
// Pentad Prism and Everflowing Chalice: the entry, then the charge counters.
// ---------------------------------------------------------------------------

#[test]
fn pentad_prism_entry_crossing_puts_no_charge_counters() {
    let mut state = world();
    let prism = put(&mut state, P0, "Pentad Prism", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::U], 0);
    cast(&mut state, prism, &Answers::default());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        prism,
        moved(prism, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(prism).counters.charge, 2, "two colors");
    assert_eq!(
        crossed.objects.get(prism).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(crossed.objects.get(prism).counters.charge, 0);
}

#[test]
fn everflowing_chalice_entry_crossing_puts_no_charge_counters() {
    let mut state = world();
    let chalice = put(&mut state, P0, "Everflowing Chalice", Zone::Hand);
    pool(&mut state, P0, &[], 2);
    // One kick.
    cast(
        &mut state,
        chalice,
        &Answers {
            x: Some(1),
            ..Answers::default()
        },
    );
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        chalice,
        moved(chalice, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(chalice).counters.charge, 1, "one kick");
    assert_eq!(
        crossed.objects.get(chalice).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(crossed.objects.get(chalice).counters.charge, 0);
}

// ---------------------------------------------------------------------------
// Jacked Rabbit: the X entry through the typed adapter, then the ravenous
// record.
// ---------------------------------------------------------------------------

#[test]
fn jacked_rabbit_entry_crossing_leaves_no_ravenous_record() {
    let mut state = world();
    let rabbit = put(&mut state, P0, "Jacked Rabbit", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 6);
    cast(
        &mut state,
        rabbit,
        &Answers {
            x: Some(5),
            ..Answers::default()
        },
    );
    let ravenous = |scene: &GameState| records(scene, |e| e.c4a.ravenous_entries.len());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        rabbit,
        moved(rabbit, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(ravenous(&fit), 1, "X is 5");
    assert_eq!(fit.objects.get(rabbit).counters.plus1_plus1, 5);
    assert_eq!(
        crossed.objects.get(rabbit).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(ravenous(&crossed), 0);
}

// ---------------------------------------------------------------------------
// Screaming Nemesis: the damage, then the history scan and the lifegain lock.
// ---------------------------------------------------------------------------

#[test]
fn screaming_nemesis_damage_crossing_locks_no_lifegain() {
    let mut state = world();
    let nemesis = put(&mut state, P0, "Screaming Nemesis", Zone::Battlefield);
    // A 5/5 survives the Bolt.
    state.objects.get_mut(nemesis).counters.plus1_plus1 = 2;
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(
        &mut state,
        bolt,
        &Answers {
            target: Some(Target::Object(nemesis)),
            ..Answers::default()
        },
    );
    trigger_on_top(
        &mut state,
        nemesis,
        &Answers {
            target: Some(Target::Player(P1)),
            ..Answers::default()
        },
    );
    let locked = |scene: &GameState| {
        records(scene, |e| {
            e.c4b.lifegain_locked.iter().filter(|&&p| p == P1).count()
        })
    };
    let damage = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::Damage { source, target, amount: 3 }
            if *source == nemesis && *target == Target::Player(P1))
    };
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, nemesis, damage);
    assert_eq!(locked(&fit), 1);
    assert_eq!(fit.players[1].life, 17);
    assert_eq!(locked(&crossed), 0, "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Generous Plunderer: the Treasure, then the gift trigger.
// ---------------------------------------------------------------------------

#[test]
fn generous_plunderer_treasure_crossing_queues_no_gift_trigger() {
    let mut state = world();
    state.step = Step::Upkeep;
    let plunderer = put(&mut state, P0, "Generous Plunderer", Zone::Battlefield);
    let upkeep = CommittedEvent::UpkeepBegan { player: P0 };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    play_until(
        &mut state,
        |_, decision| {
            matches!(decision, Decision::ChooseEffectOption { source, option_count: 2, .. }
                if *source == plunderer)
        },
        &Answers::default(),
    );
    let treasure = token_def("Treasure Token");
    // Accept: create a Treasure, then the driver goes on to the gift.
    let run = |s: &mut GameState| {
        let answered = step(s, Action::ChooseEffectOption(0));
        let next = crossed_v1(s)
            .is_ok()
            .then(|| advance_until_decision_in_driver_v1(s));
        (answered, next)
    };
    let gift_queued = |scene: &GameState| {
        !scene.engine.pending_triggers.is_empty()
            || scene.stack.iter().any(|item| {
                item.source == plunderer && item.kind == StackItemKind::TriggeredAbility
            })
    };
    let ((fit, completed), (crossed, stopped)) =
        at_bound(&state, plunderer, run, token_for(treasure, P0));
    assert_eq!(completed.0, Ok(()));
    assert!(
        matches!(&completed.1, Some(Decision::ChooseTargets { legal_targets, .. })
            if *legal_targets == vec![Target::Player(P1)])
            || gift_queued(&fit),
        "the gift is offered at an exact fit: {completed:?}"
    );
    assert!(!gift_queued(&crossed), "{stopped:?}");
    // The Treasure is made in the driver's advance after the answer (the
    // resumed continuation): that advance returns the bound halt at the
    // Plunderer, with no gift trigger queued.
    assert_eq!(stopped.1, Some(bound_halt(plunderer)), "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Guardian Scalelord: the backup counter, then the granted abilities.
// ---------------------------------------------------------------------------

#[test]
fn guardian_scalelord_backup_counter_crossing_grants_nothing() {
    let mut state = world();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Battlefield);
    let scalelord = put(&mut state, P0, "Guardian Scalelord", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 4);
    cast(&mut state, scalelord, &Answers::default());
    pass_both(&mut state);
    trigger_on_top(
        &mut state,
        scalelord,
        &Answers {
            target: Some(Target::Object(elves)),
            ..Answers::default()
        },
    );
    let effects = state.engine.until_end_of_turn.len();
    let backups = |scene: &GameState| records(scene, |e| e.c7c.scalelord_backups.len());
    let counter = |event: &CommittedEvent| matches!(event, CommittedEvent::PlusOneCountersAdded { object, .. } if *object == elves);
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, scalelord, counter);
    assert_eq!(backups(&fit), 1);
    assert!(fit.engine.until_end_of_turn.len() > effects);
    assert_eq!(fit.objects.get(elves).counters.plus1_plus1, 1);
    assert_eq!(backups(&crossed), 0, "{stopped:?}");
    assert_eq!(crossed.engine.until_end_of_turn.len(), effects);
}

// ---------------------------------------------------------------------------
// Wan Shi Tong, Librarian and Thieving Skydiver: the entry, then the X record.
// ---------------------------------------------------------------------------

fn cast_x_records(state: &GameState) -> usize {
    records(state, |e| e.c8c.cast_x_entries.len())
}

#[test]
fn wan_shi_tong_librarian_entry_crossing_leaves_no_x_record() {
    let mut state = world();
    let librarian = put(&mut state, P0, "Wan Shi Tong, Librarian", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U, ManaColor::U], 1);
    cast(
        &mut state,
        librarian,
        &Answers {
            x: Some(1),
            ..Answers::default()
        },
    );
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        librarian,
        moved(librarian, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(cast_x_records(&fit), 1);
    assert_eq!(
        crossed.objects.get(librarian).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(cast_x_records(&crossed), 0);
}

#[test]
fn thieving_skydiver_entry_crossing_leaves_no_x_record() {
    let mut state = world();
    let skydiver = put(&mut state, P0, "Thieving Skydiver", Zone::Hand);
    // {1}{U} and a kicker of X = 1.
    pool(&mut state, P0, &[ManaColor::U], 2);
    cast(
        &mut state,
        skydiver,
        &Answers {
            kick: Some(true),
            x: Some(0),
            ..Answers::default()
        },
    );
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        skydiver,
        moved(skydiver, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(cast_x_records(&fit), 1, "kicked with X = 1");
    assert_eq!(
        crossed.objects.get(skydiver).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(cast_x_records(&crossed), 0);
}

// ---------------------------------------------------------------------------
// Voice of Victory: the first mobilize token, then the second and the record.
// ---------------------------------------------------------------------------

#[test]
fn voice_of_victory_first_token_crossing_makes_no_second_token_or_record() {
    let mut state = world();
    let voice = put(&mut state, P0, "Voice of Victory", Zone::Battlefield);
    // Pass to combat and attack with the Voice.
    let mut declared = false;
    for _ in 0..8 {
        match advance_until_decision(&mut state) {
            Decision::DeclareAttackers { eligible, .. } => {
                assert!(eligible.contains(&voice), "{eligible:?}");
                issue_and_step_for_test(&mut state, Action::DeclareAttackers(vec![voice])).unwrap();
                declared = true;
                break;
            }
            Decision::CastSpellOrPass { .. } => {
                issue_and_step_for_test(&mut state, Action::Pass).unwrap();
            }
            other => panic!("unexpected decision before attacks: {other:?}"),
        }
    }
    assert!(declared, "the Voice attacks");
    trigger_on_top(&mut state, voice, &Answers::default());
    let warrior = token_def("Warrior Token");
    let is_warrior = token_for(warrior, P0);
    let warriors = |scene: &GameState| {
        scene
            .engine
            .event_history
            .iter()
            .filter(|&event| is_warrior(event))
            .count()
    };
    let mobilized = |scene: &GameState| records(scene, |e| e.e5b.mobilized.len());
    let before = warriors(&state);
    let ((fit, _), (crossed, stopped)) =
        resolve_at_bound(&mut state, voice, token_for(warrior, P0));
    assert_eq!(warriors(&fit), before + 2);
    assert_eq!(mobilized(&fit), 1);
    assert_eq!(warriors(&crossed), before + 1, "{stopped:?}");
    assert_eq!(mobilized(&crossed), 0);
}

// ---------------------------------------------------------------------------
// Animate Dead: the Aura's entry, then the animating record.
// ---------------------------------------------------------------------------

#[test]
fn animate_dead_entry_crossing_leaves_no_animating_record() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    let animate = put(&mut state, P0, "Animate Dead", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(
        &mut state,
        animate,
        &Answers {
            target: Some(Target::Object(elves)),
            ..Answers::default()
        },
    );
    let animating = |scene: &GameState| records(scene, |e| e.e7a.animating.len());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        animate,
        moved(animate, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(animating(&fit), 1);
    assert_eq!(
        crossed.objects.get(animate).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(animating(&crossed), 0);
    assert_eq!(crossed.objects.get(elves).zone, Zone::Graveyard);
}

#[test]
fn animate_dead_confluence_crossings_stop_at_exile_return_and_first_scion() {
    let mut state = world();
    let angler = put(&mut state, P1, "Gurmag Angler", Zone::Graveyard);
    let aura = put(&mut state, P0, "Animate Dead", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::B], 1);
    cast(
        &mut state,
        aura,
        &Answers {
            target: Some(Target::Object(angler)),
            ..Answers::default()
        },
    );
    play_until(
        &mut state,
        |s, decision| at_priority(decision) && s.stack.is_empty(),
        &Answers::default(),
    );
    assert_eq!(state.objects.get(angler).zone, Zone::Battlefield);
    let host = put(&mut state, P1, "Llanowar Elves", Zone::Graveyard);
    let spell = put(&mut state, P0, "Eldrazi Confluence", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::C, ManaColor::C], 2);
    cast(
        &mut state,
        spell,
        &Answers {
            mode: Some(8),
            target: Some(Target::Object(aura)),
            ..Answers::default()
        },
    );
    let ((_, prompt), (exiled, _)) = resolve_at_bound(
        &mut state,
        spell,
        moved(aura, Zone::Battlefield, Zone::Exile),
    );
    assert!(matches!(prompt, Decision::ChooseEffectTargets { .. }));
    assert_eq!(exiled.objects.get(aura).zone, Zone::Exile);
    assert_eq!(records(&exiled, |e| e.e7a.animating.len()), 0);

    // Issue the same prompt in a fresh interval before answering it.
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::ChooseEffectTargets { .. }
    ));
    let answer =
        |s: &mut GameState| answer_and_advance(s, Action::ChooseEffectTarget(Target::Object(host)));
    let scion = token_def("Eldrazi Scion Token");
    let count = |s: &GameState| {
        s.engine
            .event_history
            .iter()
            .filter(|event| token_for(scion, P0)(event))
            .count()
    };
    let ((fit, done), (returned, _)) = at_bound(
        &state,
        spell,
        answer,
        moved(aura, Zone::Exile, Zone::Battlefield),
    );
    assert_eq!(done.0, Ok(()));
    assert_eq!(records(&fit, |e| e.e7a.animating.len()), 1);
    assert_eq!(count(&fit), 2);
    assert_eq!(returned.objects.get(aura).zone, Zone::Battlefield);
    assert_eq!(records(&returned, |e| e.e7a.animating.len()), 0);
    assert_eq!(count(&returned), 0);
    let (_, (once, _)) = at_bound(&state, spell, answer, token_for(scion, P0));
    assert_eq!(records(&once, |e| e.e7a.animating.len()), 1);
    assert_eq!(count(&once), 1);
}

// ---------------------------------------------------------------------------
// Skyclave Apparition: the Illusion, then the scan and the Illusion record.
// ---------------------------------------------------------------------------

#[test]
fn skyclave_apparition_illusion_crossing_leaves_no_illusion_record() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let skyclave = put(&mut state, P0, "Skyclave Apparition", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W, ManaColor::W], 1);
    let exile_elves = Answers {
        target: Some(Target::Object(elves)),
        ..Answers::default()
    };
    cast(&mut state, skyclave, &exile_elves);
    // The entry trigger exiles the Elves.
    play_until(
        &mut state,
        |state, decision| {
            at_priority(decision)
                && state.stack.is_empty()
                && state.objects.get(elves).zone == Zone::Exile
        },
        &exile_elves,
    );
    assert_eq!(records(&state, |e| e.e8a.skyclave_exiles.len()), 1);
    // A Bolt kills the Apparition; its leave trigger goes on the stack.
    let bolt = put(&mut state, P0, "Lightning Bolt", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 0);
    cast(
        &mut state,
        bolt,
        &Answers {
            target: Some(Target::Object(skyclave)),
            ..Answers::default()
        },
    );
    trigger_on_top(&mut state, skyclave, &Answers::default());
    assert_eq!(state.objects.get(skyclave).zone, Zone::Graveyard);
    let illusions = |scene: &GameState| records(scene, |e| e.e8a.illusions.len());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        skyclave,
        token_for(token_def("Illusion Token"), P1),
    );
    assert_eq!(illusions(&fit), 1);
    assert_eq!(illusions(&crossed), 0, "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Forth Eorlingas!: the Knight, then the monarch watch.
// ---------------------------------------------------------------------------

#[test]
fn forth_eorlingas_token_crossing_sets_no_monarch_watch() {
    let mut state = world();
    let forth = put(&mut state, P0, "Forth Eorlingas!", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::W], 1);
    cast(
        &mut state,
        forth,
        &Answers {
            x: Some(1),
            ..Answers::default()
        },
    );
    let watches = |scene: &GameState| records(scene, |e| e.lurrus.monarch_watches.len());
    let knight = |event: &CommittedEvent| matches!(event, CommittedEvent::CreateToken { controller, .. } if *controller == P0);
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, forth, knight);
    assert_eq!(watches(&fit), 1);
    assert_eq!(watches(&crossed), 0, "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Engineered Explosives: the entry, then the sunburst counters and record.
// ---------------------------------------------------------------------------

#[test]
fn engineered_explosives_entry_crossing_leaves_no_sunburst_record() {
    let mut state = world();
    let explosives = put(&mut state, P0, "Engineered Explosives", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R, ManaColor::G], 0);
    cast(
        &mut state,
        explosives,
        &Answers {
            x: Some(2),
            ..Answers::default()
        },
    );
    let sunburst = |scene: &GameState| records(scene, |e| e.s1b.explosives.len());
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        explosives,
        moved(explosives, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(sunburst(&fit), 1);
    assert_eq!(fit.objects.get(explosives).counters.charge, 2, "two colors");
    assert_eq!(
        crossed.objects.get(explosives).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(sunburst(&crossed), 0);
    assert_eq!(crossed.objects.get(explosives).counters.charge, 0);
}

// ---------------------------------------------------------------------------
// The Adventure and Omen departures: the departure, then the Adventure's
// exile permission or the Omen's shuffle.
// ---------------------------------------------------------------------------

#[test]
fn stomp_adventure_departure_crossing_grants_no_adventure_permission() {
    let mut state = world();
    let giant = put(&mut state, P0, "Bonecrusher Giant", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(
        &mut state,
        giant,
        &Answers {
            mode: Some(1),
            target: Some(Target::Player(P1)),
            ..Answers::default()
        },
    );
    let ((fit, _), (crossed, stopped)) =
        resolve_at_bound(&mut state, giant, moved(giant, Zone::Stack, Zone::Exile));
    assert_eq!(fit.players[1].life, 18);
    assert!(fit.objects.get(giant).v4.on_adventure);
    assert_eq!(crossed.objects.get(giant).zone, Zone::Exile, "{stopped:?}");
    assert!(!crossed.objects.get(giant).v4.on_adventure);
}

#[test]
fn petty_theft_adventure_departure_crossing_grants_no_adventure_permission() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let borrower = put(&mut state, P0, "Brazen Borrower", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::U], 1);
    cast(
        &mut state,
        borrower,
        &Answers {
            mode: Some(1),
            target: Some(Target::Object(elves)),
            ..Answers::default()
        },
    );
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(
        &mut state,
        borrower,
        moved(borrower, Zone::Stack, Zone::Exile),
    );
    assert_eq!(fit.objects.get(elves).zone, Zone::Hand);
    assert!(fit.objects.get(borrower).v4.on_adventure);
    assert_eq!(
        crossed.objects.get(borrower).zone,
        Zone::Exile,
        "{stopped:?}"
    );
    assert!(!crossed.objects.get(borrower).v4.on_adventure);
}

/// Not a Cube pool card: Stormshriek Feral is the eternal fixture with an
/// Omen half (Flush Out), so it covers the Omen departure's latch.
#[test]
fn flush_out_omen_departure_crossing_does_not_shuffle() {
    let mut state = world();
    let feral = put(&mut state, P0, "Stormshriek Feral", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::R], 1);
    cast(
        &mut state,
        feral,
        &Answers {
            mode: Some(1),
            ..Answers::default()
        },
    );
    let before = state.clone();
    let ((fit, _), (crossed, stopped)) =
        resolve_at_bound(&mut state, feral, moved(feral, Zone::Stack, Zone::Library));
    assert_ne!(
        fit.legacy_rng(),
        before.legacy_rng(),
        "the exact fit shuffles"
    );
    assert_eq!(
        crossed.objects.get(feral).zone,
        Zone::Library,
        "{stopped:?}"
    );
    assert_eq!(
        crossed.legacy_rng(),
        before.legacy_rng(),
        "no shuffle after the crossing"
    );
}

// ---------------------------------------------------------------------------
// Round 12 audit, 1bed2a050: Guide of Souls, Phyrexian Metamorph (the copy
// entry), Anointed Peacekeeper (the naming entry) and Avatar of Burgeoning
// Echoes.
// ---------------------------------------------------------------------------

/// Passes priority to the declare attackers step and attacks with
/// `attackers`.
fn declare_attack(state: &mut GameState, attackers: Vec<ObjectId>) {
    for _ in 0..8 {
        match advance_until_decision(state) {
            Decision::DeclareAttackers { eligible, .. } => {
                assert!(
                    attackers.iter().all(|attacker| eligible.contains(attacker)),
                    "{eligible:?}"
                );
                issue_and_step_for_test(state, Action::DeclareAttackers(attackers)).unwrap();
                return;
            }
            Decision::CastSpellOrPass { .. } => {
                issue_and_step_for_test(state, Action::Pass).unwrap();
            }
            other => panic!("unexpected decision before attacks: {other:?}"),
        }
    }
    panic!("the fixture did not reach the declare attackers step");
}

#[test]
fn guide_of_souls_counter_crossing_grants_no_flying_or_angel_type() {
    let mut state = world();
    let guide = put(&mut state, P0, "Guide of Souls", Zone::Battlefield);
    let angler = put(&mut state, P0, "Gurmag Angler", Zone::Battlefield);
    // Three energy to pay for the attack trigger.
    state.eternal_v1.get_or_insert_with(Default::default).energy[0] = 3;
    declare_attack(&mut state, vec![angler]);
    // Pay {E}{E}{E}; the reflexive trigger targets the attacking Angler.
    // The engine places the queued reflexive trigger at its next trigger
    // collection (the payment commits no event of its own), so the players
    // pass and declare no blockers until it is on the stack.
    let answers = Answers {
        x: Some(0),
        target: Some(Target::Object(angler)),
        ..Answers::default()
    };
    let mut reached = false;
    for _ in 0..24 {
        let decision = advance_until_decision(&mut state);
        if at_priority(&decision)
            && state.stack.last().is_some_and(|item| {
                item.source == guide
                    && item.kind == StackItemKind::TriggeredAbility
                    && item.targets == vec![Target::Object(angler)]
            })
        {
            reached = true;
            break;
        }
        let action = answers
            .answer(&decision)
            .unwrap_or_else(|| match &decision {
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                Decision::OrderTriggers { pending, .. } => {
                    Action::OrderTriggers((0..pending.len()).collect())
                }
                other => panic!(
                    "unexpected fixture decision: {other:?}; energy {}, queued {:?}, step {:?}",
                    crate::eternal_cards_v1::energy(&state, P0),
                    state
                        .eternal_v1
                        .as_ref()
                        .map(|e| e.e5b.queued_triggers.len()),
                    state.step
                ),
            });
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert!(reached, "the reflexive trigger never reached the stack");
    assert!(state.engine.combat.attackers.contains(&angler));
    let counter = |event: &CommittedEvent| matches!(event, CommittedEvent::PlusOneCountersAdded { object, .. } if *object == angler);
    let angel = |scene: &GameState| {
        (
            has_effective_keyword(scene, angler, crate::card_def::Keywords::FLYING),
            has_effective_subtype(scene, angler, crate::card_def::Subtype::Angel),
        )
    };
    assert_eq!(angel(&state), (false, false));
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, guide, counter);
    assert_eq!(fit.objects.get(angler).counters.plus1_plus1, 2);
    assert_eq!(angel(&fit), (true, true));
    // The first counter crosses: no second counter, no flying, no Angel.
    assert!(
        crossed.objects.get(angler).counters.plus1_plus1 < 2,
        "{stopped:?}"
    );
    assert_eq!(angel(&crossed), (false, false));
}

#[test]
fn phyrexian_metamorph_copy_entry_crossing_leaves_no_copy_record() {
    let mut state = world();
    let elves = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    let metamorph = put(&mut state, P0, "Phyrexian Metamorph", Zone::Hand);
    let own_def = state.objects.get(metamorph).card_def;
    pool(&mut state, P0, &[ManaColor::U], 3);
    cast(&mut state, metamorph, &Answers::default());
    play_until(
        &mut state,
        |_, decision| {
            matches!(decision, Decision::ChooseEffectTargets { source, legal_targets, .. }
                if *source == metamorph && legal_targets.contains(&Target::Object(elves)))
        },
        &Answers::default(),
    );
    // The answer that completes the selection (choosing the Elves, or
    // finishing after choosing them) lets the driver's advance after it run
    // the entry.
    let choose = Action::ChooseEffectTarget(Target::Object(elves));
    let mut probe = state.clone();
    step(&mut probe, choose.clone()).unwrap();
    let next = advance_until_decision(&mut probe);
    let action = if probe.objects.get(metamorph).zone == Zone::Battlefield {
        choose
    } else {
        assert!(
            matches!(
                next,
                Decision::ChooseEffectTargets {
                    can_finish: true,
                    ..
                }
            ),
            "{next:?}"
        );
        issue_and_step_for_test(&mut state, choose).unwrap();
        assert!(matches!(
            advance_until_decision(&mut state),
            Decision::ChooseEffectTargets {
                can_finish: true,
                ..
            }
        ));
        Action::FinishEffectSelection
    };
    let copies = |scene: &GameState| records(scene, |e| e.vintage.copies.len());
    let ((fit, done), (crossed, stopped)) = at_bound(
        &state,
        metamorph,
        |s: &mut GameState| answer_and_advance(s, action.clone()),
        moved(metamorph, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(done.0, Ok(()));
    assert_eq!(copies(&fit), 1);
    assert_eq!(
        fit.objects.get(metamorph).card_def,
        fit.objects.get(elves).card_def
    );
    assert_eq!(
        crossed.objects.get(metamorph).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(copies(&crossed), 0);
    assert_eq!(crossed.objects.get(metamorph).card_def, own_def);
}

#[test]
fn anointed_peacekeeper_naming_entry_crossing_leaves_no_naming_record() {
    let mut state = world();
    let keeper = put(&mut state, P0, "Anointed Peacekeeper", Zone::Hand);
    pool(&mut state, P0, &[ManaColor::W], 2);
    cast(&mut state, keeper, &Answers::default());
    // A letter with at least two names, so the name is its own answer.
    let (group, names) = crate::eternal_vintage_v1::nameable_definitions()
        .iter()
        .enumerate()
        .find(|(_, names)| names.len() >= 2)
        .expect("a letter with two names");
    let is_keeper_option = |decision: &Decision| matches!(decision, Decision::ChooseEffectOption { source, .. } if *source == keeper);
    play_until(
        &mut state,
        |_, decision| is_keeper_option(decision),
        &Answers::default(),
    );
    issue_and_step_for_test(
        &mut state,
        Action::ChooseEffectOption(u16::try_from(group).unwrap()),
    )
    .unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(is_keeper_option(&decision), "{decision:?}");
    let named = |scene: &GameState| {
        scene
            .eternal_v1
            .as_ref()
            .map(|e| e.vintage.chosen_names.clone())
            .unwrap_or_default()
    };
    let ((fit, done), (crossed, stopped)) = at_bound(
        &state,
        keeper,
        |s: &mut GameState| answer_and_advance(s, Action::ChooseEffectOption(0)),
        moved(keeper, Zone::Stack, Zone::Battlefield),
    );
    assert_eq!(done.0, Ok(()));
    let chosen = named(&fit);
    assert_eq!(chosen.len(), 1);
    assert_eq!(chosen[0].1, names[0]);
    assert_eq!(
        crossed.objects.get(keeper).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert!(named(&crossed).is_empty());
}

#[test]
fn avatar_of_burgeoning_echoes_jace_token_crossing_puts_no_loyalty() {
    let mut state = world();
    let avatar = put(
        &mut state,
        P0,
        "Avatar of Burgeoning Echoes",
        Zone::Battlefield,
    );
    let land = put(&mut state, P0, "Island", Zone::Hand);
    assert!(at_priority(&advance_until_decision(&mut state)));
    issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
    trigger_on_top(&mut state, avatar, &Answers::default());
    let jace = token_def("Jace Token");
    let created = |scene: &GameState| {
        scene
            .engine
            .event_history
            .iter()
            .filter_map(|event| match event {
                CommittedEvent::CreateToken {
                    object, token_def, ..
                } if *token_def == jace => Some(*object),
                _ => None,
            })
            .last()
            .expect("a Jace token")
    };
    let ((fit, _), (crossed, stopped)) = resolve_at_bound(&mut state, avatar, token_for(jace, P0));
    let token = created(&fit);
    assert_eq!(crate::planeswalker_v1::loyalty(&fit, token), Some(2));
    let token = created(&crossed);
    assert_eq!(
        crate::planeswalker_v1::loyalty(&crossed, token).unwrap_or(0),
        0,
        "{stopped:?}"
    );
}
