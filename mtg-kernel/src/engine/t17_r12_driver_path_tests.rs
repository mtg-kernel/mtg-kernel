//! T17 round 12 (PR #1070): one end-to-end test per driver path that
//! invokes the card executor arms the A1 boundary tests call directly.
//!
//! Each test casts or activates a pool card from those rows through the
//! production entry, resolves it with the driver's advance (or answers its
//! issued decision with `step`), and puts the row's receipt at step 65,537
//! of the decision interval: the receipt's charge crosses, nothing is
//! charged or written after it, and the driver's bound halt names the first
//! source without appending. The same run at an exact fit (its last charge
//! is step 65,536) completes normally. The measured runs use
//! `advance_until_decision_in_driver_v1`, the public driver's body without
//! its final budget handoff, so the interval's step count stays readable;
//! the next public driver call then returns the bound halt.
//!
//! Paths: spell resolution (Sunfall), activated-ability resolution (Chandra,
//! Torch of Defiance's loyalty ability; Memory Jar's sacrifice ability),
//! triggered-ability resolution (Endurance's entry trigger; Memory Jar's
//! delayed end step trigger), resumed continuation after an answered choice
//! (Expressive Iteration), a staged commit whose crossing discards the
//! transaction (Entomb), and special actions (foretelling Delayed Blast
//! Fireball; putting Lutri, the Spellchaser into hand as a companion).

use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::state::StackItemKind;
use crate::step_bound_v1::{
    crossed_v1, late_charges_v1, late_writes_v1,
    receipt_tests_v1::{start_at, watch_move, MOVE_CHARGE},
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

/// Runs the driver and answers its decisions until `ready` accepts one,
/// which it returns unanswered. Targets go to `target` when given, else to
/// the first legal one (an "up to" target choice takes `target` once, then
/// finishes); attacks are declined; priority is passed.
fn drive(
    state: &mut GameState,
    target: Option<Target>,
    ready: impl Fn(&GameState, &Decision) -> bool,
) -> Decision {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        if ready(state, &decision) {
            return decision;
        }
        let action = match &decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                let chosen = target.unwrap_or(legal_targets[0]);
                assert!(legal_targets.contains(&chosen), "{legal_targets:?}");
                Action::ChooseTarget(chosen)
            }
            Decision::ChooseEffectTargets {
                selected_count: 0,
                legal_targets,
                ..
            } if target.is_some_and(|chosen| legal_targets.contains(&chosen)) => {
                Action::ChooseEffectTarget(target.unwrap())
            }
            Decision::ChooseEffectTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
            Decision::CastSpellOrPass { .. } => Action::Pass,
            other => panic!("unexpected decision on the way to the fixture: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture never reached its decision");
}

/// Drives until `source`'s stack item of `kind` is on top with priority,
/// then both players pass: the next driver pass resolves that item.
fn on_top(state: &mut GameState, source: ObjectId, kind: StackItemKind, target: Option<Target>) {
    on_top_where(state, target, |item| {
        item.source == source && item.kind == kind
    });
}

/// Drives until a stack item `pick` accepts is on top with priority, then
/// both players pass: the next driver pass resolves that item.
fn on_top_where(state: &mut GameState, target: Option<Target>, pick: impl Fn(&StackItem) -> bool) {
    drive(state, target, |scene, decision| {
        matches!(decision, Decision::CastSpellOrPass { .. })
            && scene.stack.last().is_some_and(&pick)
    });
    pass_both(state);
    assert!(state.stack.last().is_some_and(pick));
}

/// Drives until `source` offers its resolution-time selection, which it
/// returns unanswered with its legal targets.
fn offered_selection(
    state: &mut GameState,
    source: ObjectId,
    target: Option<Target>,
) -> Vec<Target> {
    let decision = drive(
        state,
        target,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source: offering, .. } if *offering == source),
    );
    let Decision::ChooseEffectTargets { legal_targets, .. } = decision else {
        unreachable!()
    };
    legal_targets
}

/// Answers the issued selection with `card`, then lets the driver resume the
/// continuation to its next decision.
fn answer_with(card: ObjectId) -> impl Fn(&mut GameState) -> (Result<(), String>, Decision) {
    move |s: &mut GameState| {
        let answered = step(s, Action::ChooseEffectTarget(Target::Object(card)));
        (answered, advance_until_decision_in_driver_v1(s))
    }
}

/// Where the crossing receipt lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Commit {
    /// A published receipt: at the crossing it is the last event.
    Published,
    /// A staged transaction's receipt: the crossing discards the
    /// transaction, so the receipt is never published.
    Staged,
}

struct Bound<T> {
    /// The run from step 0.
    pilot: (GameState, T),
    /// The run whose last charge is step 65,536.
    fit: (GameState, T),
    /// The run whose selected move is charged as step 65,537.
    crossed: (GameState, T),
}

/// Runs `run` from step 0, at an exact fit, and with the move of `object`
/// from `from` to `to` charged as step 65,537. At the crossing the move's
/// charge is the last charge, nothing is written after it, the receipt is
/// last (or, staged, unpublished), and the next driver call returns the
/// bound halt naming `source` without appending.
fn at_move_bound<T: std::fmt::Debug + PartialEq>(
    state: &GameState,
    source: ObjectId,
    run: impl Fn(&mut GameState) -> T,
    (object, from, to): (ObjectId, Zone, Zone),
    commit: Commit,
) -> Bound<T> {
    assert_ne!(source, ObjectId(0));
    let start = state.engine.event_history.len();
    let metered = |prior: u64| {
        let mut scene = state.clone();
        start_at(&mut scene, prior);
        late_charges_v1::take();
        late_writes_v1::take();
        watch_move(object, from, to);
        let result = run(&mut scene);
        let charge = MOVE_CHARGE.take();
        let late = (late_charges_v1::take(), late_writes_v1::take());
        (scene, result, charge, late)
    };

    let (pilot, piloted, charge, _) = metered(0);
    let (receipt, crossed_in_pilot) =
        charge.unwrap_or_else(|| panic!("the fixture makes no selected move: {piloted:?}"));
    assert!(!crossed_in_pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!(
        (1..=4096).contains(&cost) && (1..=cost).contains(&receipt),
        "receipt {receipt}, cost {cost}"
    );
    assert_eq!(pilot.engine.halted, None, "{piloted:?}");

    let (fit, completed, charge, _) = metered(STEP_BOUND_V1 - cost);
    assert_eq!(charge, Some((STEP_BOUND_V1 - cost + receipt, false)));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.engine.halted, None, "{completed:?}");
    assert_eq!(completed, piloted);

    let (mut crossed, stopped, charge, (late_charges, late_writes)) =
        metered(STEP_BOUND_V1 + 1 - receipt);
    assert_eq!(charge, Some((STEP_BOUND_V1 + 1, true)), "{stopped:?}");
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert!(
        late_charges.is_empty(),
        "charges after the crossing: {late_charges:?}"
    );
    assert!(
        late_writes.is_empty(),
        "writes after the crossing: {late_writes:?}"
    );
    let is_move = |event: &CommittedEvent| {
        matches!(event, CommittedEvent::ZoneChange { object: id, from: old, to: new, .. }
            if (*id, *old, *new) == (object, from, to))
    };
    let history = &crossed.engine.event_history;
    match commit {
        Commit::Published => assert!(
            history.last().is_some_and(&is_move),
            "the receipt is not the last event: {stopped:?}"
        ),
        Commit::Staged => assert!(
            !history.range_v2(start..history.len()).iter().any(is_move),
            "the crossed transaction published its receipt: {stopped:?}"
        ),
    }
    let events = crossed.engine.event_history.len();
    assert_eq!(
        advance_until_decision(&mut crossed),
        bound_halt(source),
        "{stopped:?}"
    );
    assert_eq!(crossed.engine.event_history.len(), events);
    assert_eq!(
        crossed.engine.halted,
        Some((BOUND_HALT, source)),
        "{stopped:?}"
    );
    Bound {
        pilot: (pilot, piloted),
        fit: (fit, completed),
        crossed: (crossed, stopped),
    }
}

// ---------------------------------------------------------------------------
// Spell resolution: Sunfall (A1 rows B138 and A19).
// ---------------------------------------------------------------------------

#[test]
fn spell_resolution_sunfall_exile_crossing_stops_before_incubating() {
    let mut state = world();
    let sunfall = put(&mut state, P0, "Sunfall", Zone::Hand);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 2;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    issue_and_step_for_test(&mut state, Action::CastSpell(sunfall)).unwrap();
    on_top(&mut state, sunfall, StackItemKind::Spell, None);
    let bound = at_move_bound(
        &state,
        sunfall,
        advance_until_decision_in_driver_v1,
        (elf, Zone::Battlefield, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(elf).zone, Zone::Exile);
    // The Incubator token.
    assert_eq!(fit.players[0].battlefield.len(), 1);
    assert!(crossed.players[0].battlefield.is_empty(), "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Activated-ability resolution: a loyalty ability (A1 row B31).
// ---------------------------------------------------------------------------

#[test]
fn loyalty_ability_resolution_chandra_exile_crossing_stops_before_the_burn() {
    let mut state = world();
    let chandra = put(
        &mut state,
        P0,
        "Chandra, Torch of Defiance",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, chandra, 4);
    let land = put(&mut state, P0, "Mountain", Zone::Library);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(chandra, 0)).unwrap();
    on_top(&mut state, chandra, StackItemKind::ActivatedAbility, None);
    let life = state.players[1].life;
    let bound = at_move_bound(
        &state,
        chandra,
        advance_until_decision_in_driver_v1,
        (land, Zone::Library, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.players[1].life, life - 2);
    assert_eq!(crossed.players[1].life, life, "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Activated-ability resolution with a sacrifice cost, then the delayed
// triggered ability it creates: Memory Jar (A1 rows B26 and B139).
// ---------------------------------------------------------------------------

#[test]
fn memory_jar_activation_and_delayed_return_crossings_stop_their_batches() {
    let mut state = world();
    let jar = put(&mut state, P0, "Memory Jar", Zone::Battlefield);
    let island = put(&mut state, P0, "Island", Zone::Hand);
    let swamp = put(&mut state, P1, "Swamp", Zone::Hand);
    // Each player draws seven.
    for player in [P0, P1] {
        for _ in 0..8 {
            put(&mut state, player, "Island", Zone::Library);
        }
    }
    issue_and_step_for_test(&mut state, Action::ActivateAbility(jar, 0)).unwrap();
    on_top(&mut state, jar, StackItemKind::ActivatedAbility, None);
    let exiled = at_move_bound(
        &state,
        jar,
        advance_until_decision_in_driver_v1,
        (island, Zone::Hand, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &exiled.fit;
    let (crossed, stopped) = &exiled.crossed;
    assert_eq!(fit.objects.get(swamp).zone, Zone::Exile);
    assert_eq!(fit.players[0].hand.len(), 7);
    // No second exile and no draw.
    assert_eq!(crossed.objects.get(swamp).zone, Zone::Hand, "{stopped:?}");
    assert!(crossed.players[0].hand.is_empty());

    // The delayed return at the beginning of the next end step.
    let mut state = exiled.pilot.0.clone();
    on_top(&mut state, jar, StackItemKind::TriggeredAbility, None);
    assert_eq!(state.step, Step::End);
    let returned = at_move_bound(
        &state,
        jar,
        advance_until_decision_in_driver_v1,
        (island, Zone::Exile, Zone::Hand),
        Commit::Published,
    );
    let (fit, _) = &returned.fit;
    let (crossed, stopped) = &returned.crossed;
    assert_eq!(fit.objects.get(island).zone, Zone::Hand);
    assert_eq!(fit.objects.get(swamp).zone, Zone::Hand);
    // The other player's card stays exiled.
    assert_eq!(crossed.objects.get(swamp).zone, Zone::Exile, "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Triggered-ability resolution: an entry trigger (A1 row B152).
// ---------------------------------------------------------------------------

#[test]
fn entry_trigger_resolution_endurance_crossing_stops_before_randomizing() {
    let mut state = world();
    let endurance = put(&mut state, P0, "Endurance", Zone::Hand);
    let first = put(&mut state, P1, "Island", Zone::Graveyard);
    let second = put(&mut state, P1, "Mountain", Zone::Graveyard);
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 3;
    issue_and_step_for_test(&mut state, Action::CastSpell(endurance)).unwrap();
    on_top(
        &mut state,
        endurance,
        StackItemKind::TriggeredAbility,
        Some(Target::Player(P1)),
    );
    let bound = at_move_bound(
        &state,
        endurance,
        advance_until_decision_in_driver_v1,
        (second, Zone::Graveyard, Zone::Library),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    for card in [first, second] {
        assert_eq!(fit.objects.get(card).zone, Zone::Library);
    }
    assert_ne!(fit.legacy_rng(), state.legacy_rng());
    assert_eq!(crossed.legacy_rng(), state.legacy_rng(), "{stopped:?}");
}

// ---------------------------------------------------------------------------
// Resumed continuation after an answered choice (A1 rows B16 and B15).
// ---------------------------------------------------------------------------

#[test]
fn resumed_choice_expressive_iteration_hand_crossing_stops_before_the_bottom_choice() {
    let mut state = world();
    let iteration = put(&mut state, P0, "Expressive Iteration", Zone::Hand);
    let cards = ["Forest", "Island", "Swamp"].map(|name| put(&mut state, P0, name, Zone::Library));
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(iteration)).unwrap();
    let offered = |_: &GameState, decision: &Decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == iteration);
    let Decision::ChooseEffectTargets { legal_targets, .. } = drive(&mut state, None, offered)
    else {
        unreachable!()
    };
    let Target::Object(card) = legal_targets[0] else {
        panic!("Expressive Iteration offers library cards: {legal_targets:?}");
    };
    assert!(cards.contains(&card));
    let answer = Action::ChooseEffectTarget(Target::Object(card));
    let run = |s: &mut GameState| {
        let answered = step(s, answer.clone());
        (answered, advance_until_decision_in_driver_v1(s))
    };
    let bound = at_move_bound(
        &state,
        iteration,
        run,
        (card, Zone::Library, Zone::Hand),
        Commit::Published,
    );
    let (fit, (_, next)) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert!(offered(fit, next), "{next:?}");
    assert!(fit.engine.pending_effect.is_some());
    assert!(crossed.engine.pending_effect.is_none(), "{stopped:?}");
    for other in cards.into_iter().filter(|&other| other != card) {
        assert_eq!(crossed.objects.get(other).zone, Zone::Library);
    }
}

// ---------------------------------------------------------------------------
// Staged commit: a library search whose crossing discards the transaction
// (A1 row A110).
// ---------------------------------------------------------------------------

#[test]
fn staged_search_entomb_crossing_discards_the_move_and_the_shuffle() {
    let mut state = world();
    let entomb = put(&mut state, P0, "Entomb", Zone::Hand);
    let card = put(&mut state, P0, "Sol Ring", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    state.players[0].mana_pool[ManaColor::B.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(entomb)).unwrap();
    let Decision::ChooseEffectTargets { legal_targets, .. } = drive(
        &mut state,
        None,
        |_, decision| matches!(decision, Decision::ChooseEffectTargets { source, .. } if *source == entomb),
    ) else {
        unreachable!()
    };
    assert!(
        legal_targets.contains(&Target::Object(card)),
        "{legal_targets:?}"
    );
    let run = |s: &mut GameState| {
        let answered = step(s, Action::ChooseEffectTarget(Target::Object(card)));
        (answered, advance_until_decision_in_driver_v1(s))
    };
    let bound = at_move_bound(
        &state,
        entomb,
        run,
        (card, Zone::Library, Zone::Graveyard),
        Commit::Staged,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(card).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(card).zone, Zone::Library, "{stopped:?}");
    assert_eq!(crossed.players[0].library, state.players[0].library);
}

// ---------------------------------------------------------------------------
// Special actions: foretell and the companion action (A1 rows B77 and B71).
// ---------------------------------------------------------------------------

#[test]
fn special_action_foretell_crossing_stops_before_concealment() {
    let mut state = world();
    let card = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let bound = at_move_bound(
        &state,
        card,
        |s: &mut GameState| step(s, Action::ActivateAbility(card, 0)),
        (card, Zone::Hand, Zone::Exile),
        Commit::Published,
    );
    let (fit, done) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(*done, Ok(()));
    assert!(fit.objects.get(card).v4.face_down_v1.is_some());
    assert!(
        crossed.objects.get(card).v4.face_down_v1.is_none(),
        "{stopped:?}"
    );
    assert!(crossed.engine.exile_play_permissions.is_empty());
}

#[test]
fn special_action_companion_crossing_stops_at_the_move_to_hand() {
    let mut state = world();
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    crate::eternal_lurrus_v1::add_companions(
        &mut state,
        [
            crate::card_def::card_id_by_name("Lutri, the Spellchaser"),
            None,
        ],
    );
    let companion = state.exile[0];
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let bound = at_move_bound(
        &state,
        companion,
        |s: &mut GameState| step(s, Action::ActivateAbility(companion, 0)),
        (companion, Zone::Exile, Zone::Hand),
        Commit::Published,
    );
    let (fit, done) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(*done, Ok(()));
    assert_eq!(fit.objects.get(companion).zone, Zone::Hand);
    // The receipt is the action's last event: no trigger collection or
    // priority write follows it.
    assert_eq!(
        crossed.objects.get(companion).zone,
        Zone::Hand,
        "{stopped:?}"
    );
}

/// Plot (a special action; Slickshot Show-Off is in the pool): every charge
/// of the answer (its admission, then the plot action's payment, the move to
/// exile and the trigger collection that 4c24d1d7d stops after) is made the
/// crossing in turn. Nothing is charged or written after it, and the next
/// driver call returns the bound halt without appending. A crossing in the
/// plot action names the plotted card; one in the answer's own admission,
/// before the action starts, leaves the card and the pool untouched.
#[test]
fn special_action_plot_every_crossing_stops_before_the_priority_writes() {
    let mut state = world();
    let card = put(&mut state, P0, "Slickshot Show-Off", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    let decision = advance_until_decision(&mut state);
    assert!(
        matches!(&decision, Decision::CastSpellOrPass { plot_actions, .. } if plot_actions.contains(&card)),
        "{decision:?}"
    );
    let run = |s: &mut GameState| step(s, Action::PlotSpell(card));
    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    assert_eq!(run(&mut pilot), Ok(()));
    assert_eq!(pilot.objects.get(card).zone, Zone::Exile);
    assert!(pilot.objects.get(card).plotted_turn.is_some());
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=4096).contains(&cost), "plot cost {cost}");
    let mut named = 0;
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
            "crossing {spare}: charges after it: {late_charges:?}"
        );
        assert!(
            late_writes.is_empty(),
            "crossing {spare}: writes after it: {late_writes:?}"
        );
        assert_eq!(
            steps_since_decision_v1(&crossed),
            STEP_BOUND_V1 + 1,
            "crossing {spare}: {stopped:?}"
        );
        let events = crossed.engine.event_history.len();
        let next = advance_until_decision(&mut crossed);
        assert_eq!(crossed.engine.event_history.len(), events);
        if next == bound_halt(card) {
            named += 1;
            continue;
        }
        // Only the answer's own admission, before the plot action starts,
        // crosses with no source of its own.
        assert_eq!(
            next,
            bound_halt(ObjectId(0)),
            "crossing {spare}: {stopped:?}"
        );
        assert_eq!(
            crossed.objects.get(card).zone,
            Zone::Hand,
            "crossing {spare}"
        );
        assert_eq!(
            crossed.players[0].mana_pool, state.players[0].mana_pool,
            "crossing {spare}"
        );
    }
    assert!(named >= 1, "no crossing fell in the plot action");
}

// ---------------------------------------------------------------------------
// Row-level driver tests: A1 rows whose boundary test calls the executor arm
// with a hand-built context, run here from a legal cast or activation.
// Mana pools are generous; unspent mana is harmless.
// ---------------------------------------------------------------------------

fn mana(state: &mut GameState, colors: &[(ManaColor, u8)]) {
    for &(color, amount) in colors {
        state.players[0].mana_pool[color.pool_index()] = amount;
    }
}

/// A1 row B25.
#[test]
fn fractured_identity_exile_crossing_stops_before_the_copy() {
    let mut state = world();
    let spell = put(&mut state, P0, "Fractured Identity", Zone::Hand);
    let ring = put(&mut state, P1, "Sol Ring", Zone::Battlefield);
    mana(
        &mut state,
        &[(ManaColor::W, 1), (ManaColor::U, 1), (ManaColor::C, 3)],
    );
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    on_top(
        &mut state,
        spell,
        StackItemKind::Spell,
        Some(Target::Object(ring)),
    );
    let bound = at_move_bound(
        &state,
        spell,
        advance_until_decision_in_driver_v1,
        (ring, Zone::Battlefield, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.players[0].battlefield.len(), 1);
    assert!(crossed.players[0].battlefield.is_empty(), "{stopped:?}");
}

/// A1 row B51.
#[test]
fn boomerang_basics_return_crossing_stops_before_the_draw() {
    let mut state = world();
    let spell = put(&mut state, P0, "Boomerang Basics", Zone::Hand);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let draw = put(&mut state, P0, "Forest", Zone::Library);
    mana(&mut state, &[(ManaColor::U, 2), (ManaColor::C, 2)]);
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    on_top(
        &mut state,
        spell,
        StackItemKind::Spell,
        Some(Target::Object(ring)),
    );
    let bound = at_move_bound(
        &state,
        spell,
        advance_until_decision_in_driver_v1,
        (ring, Zone::Battlefield, Zone::Hand),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(draw).zone, Zone::Hand);
    assert_eq!(crossed.objects.get(draw).zone, Zone::Library, "{stopped:?}");
}

/// A1 row B22.
#[test]
fn keen_eyed_curator_exile_crossing_ends_the_activation() {
    let mut state = world();
    let curator = put(&mut state, P0, "Keen-Eyed Curator", Zone::Battlefield);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Graveyard);
    mana(&mut state, &[(ManaColor::C, 2)]);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(curator, 0)).unwrap();
    on_top(
        &mut state,
        curator,
        StackItemKind::ActivatedAbility,
        Some(Target::Object(bolt)),
    );
    let bound = at_move_bound(
        &state,
        curator,
        advance_until_decision_in_driver_v1,
        (bolt, Zone::Graveyard, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    assert_eq!(fit.objects.get(bolt).zone, Zone::Exile);
}

/// A1 rows B141 and B142.
#[test]
fn jace_ultimate_library_crossing_stops_before_the_hand_batch() {
    let mut state = world();
    let jace = put(&mut state, P0, "Jace, the Mind Sculptor", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 13);
    let library = put(&mut state, P1, "Plains", Zone::Library);
    let hand = put(&mut state, P1, "Island", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(jace, 3)).unwrap();
    on_top(
        &mut state,
        jace,
        StackItemKind::ActivatedAbility,
        Some(Target::Player(P1)),
    );
    let bound = at_move_bound(
        &state,
        jace,
        advance_until_decision_in_driver_v1,
        (library, Zone::Library, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(hand).zone, Zone::Library);
    assert_eq!(crossed.objects.get(hand).zone, Zone::Hand, "{stopped:?}");
}

/// A1 row B45 (the Insect mill; row B44's token receipt is not a move).
#[test]
fn grist_insect_mill_crossing_stops_before_the_loyalty_and_the_repeat() {
    let mut state = world();
    let grist = put(&mut state, P0, "Grist, the Hunger Tide", Zone::Battlefield);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, grist, 3);
    let insect = put(&mut state, P0, "Grist, the Hunger Tide", Zone::Library);
    let next = put(&mut state, P0, "Forest", Zone::Library);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(grist, 0)).unwrap();
    on_top(&mut state, grist, StackItemKind::ActivatedAbility, None);
    let bound = at_move_bound(
        &state,
        grist,
        advance_until_decision_in_driver_v1,
        (insect, Zone::Library, Zone::Graveyard),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(next).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(next).zone, Zone::Library, "{stopped:?}");
}

/// A1 row B33.
#[test]
fn palace_jailer_exile_crossing_stops_before_recording_the_incarnation() {
    let mut state = world();
    let jailer = put(&mut state, P0, "Palace Jailer", Zone::Hand);
    let elf = put(&mut state, P1, "Llanowar Elves", Zone::Battlefield);
    mana(&mut state, &[(ManaColor::W, 2), (ManaColor::C, 2)]);
    issue_and_step_for_test(&mut state, Action::CastSpell(jailer)).unwrap();
    // The exile trigger is the one with a target.
    on_top_where(&mut state, Some(Target::Object(elf)), |item| {
        item.source == jailer
            && item.kind == StackItemKind::TriggeredAbility
            && !item.targets.is_empty()
    });
    let bound = at_move_bound(
        &state,
        jailer,
        advance_until_decision_in_driver_v1,
        (elf, Zone::Battlefield, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    assert_eq!(fit.objects.get(elf).zone, Zone::Exile);
}

/// A1 row B19.
#[test]
fn displacer_kitten_exile_crossing_stops_before_the_return() {
    let mut state = world();
    let kitten = put(&mut state, P0, "Displacer Kitten", Zone::Battlefield);
    let ring = put(&mut state, P0, "Sol Ring", Zone::Battlefield);
    let cast = put(&mut state, P0, "Sol Ring", Zone::Hand);
    mana(&mut state, &[(ManaColor::C, 1)]);
    issue_and_step_for_test(&mut state, Action::CastSpell(cast)).unwrap();
    on_top(
        &mut state,
        kitten,
        StackItemKind::TriggeredAbility,
        Some(Target::Object(ring)),
    );
    let bound = at_move_bound(
        &state,
        kitten,
        advance_until_decision_in_driver_v1,
        (ring, Zone::Battlefield, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.objects.get(ring).zone, Zone::Battlefield);
    assert_eq!(crossed.objects.get(ring).zone, Zone::Exile, "{stopped:?}");
}

/// A1 row B38: an entry trigger whose selection is answered, then resumed.
#[test]
fn elite_spellbinder_exile_crossing_stops_before_permission_and_the_link() {
    let mut state = world();
    let spellbinder = put(&mut state, P0, "Elite Spellbinder", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    mana(&mut state, &[(ManaColor::W, 1), (ManaColor::C, 2)]);
    issue_and_step_for_test(&mut state, Action::CastSpell(spellbinder)).unwrap();
    let offered = offered_selection(&mut state, spellbinder, Some(Target::Player(P1)));
    assert!(offered.contains(&Target::Object(bolt)), "{offered:?}");
    let bound = at_move_bound(
        &state,
        spellbinder,
        answer_with(bolt),
        (bolt, Zone::Hand, Zone::Exile),
        Commit::Published,
    );
    let (fit, _) = &bound.fit;
    let (crossed, stopped) = &bound.crossed;
    assert_eq!(fit.engine.exile_play_permissions.len(), 1);
    assert!(
        crossed.engine.exile_play_permissions.is_empty(),
        "{stopped:?}"
    );
}

/// A1 rows B47 and B43: a spell whose selection is answered, then resumed.
#[test]
fn flash_and_breach_entry_crossings_stop_at_the_creature_entry() {
    for (name, colors) in [
        ("Flash", [(ManaColor::U, 1u8), (ManaColor::C, 1)]),
        ("Through the Breach", [(ManaColor::R, 1), (ManaColor::C, 4)]),
    ] {
        let mut state = world();
        let spell = put(&mut state, P0, name, Zone::Hand);
        let creature = put(&mut state, P0, "Llanowar Elves", Zone::Hand);
        mana(&mut state, &colors);
        issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
        let offered = offered_selection(&mut state, spell, None);
        assert!(offered.contains(&Target::Object(creature)), "{offered:?}");
        let bound = at_move_bound(
            &state,
            spell,
            answer_with(creature),
            (creature, Zone::Hand, Zone::Battlefield),
            Commit::Published,
        );
        let (fit, _) = &bound.fit;
        let (crossed, stopped) = &bound.crossed;
        assert_eq!(fit.objects.get(creature).zone, Zone::Battlefield, "{name}");
        assert!(
            crossed.engine.pending_effect.is_none(),
            "{name}: {stopped:?}"
        );
    }
}
