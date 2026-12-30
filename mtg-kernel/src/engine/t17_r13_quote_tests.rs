//! T17 round 13: crossings inside `event::run_batch_quote` and the departure
//! scope a nested batch restores (PR #1070 round-12 review B3; R11 map rows
//! 40 to 42 and 44). Lines cited are at `0a334f1a6`.
//!
//! The fixture is Goblin Welder's swap, one simultaneous batch: the
//! sacrificed Mind Stone goes to its owner's graveyard while Sol Ring returns
//! from it (eternal_legacy_e7a_v1.rs `goblin_welder_effect`). In the
//! owner-ordered graveyard profile, with Volrath's Shapeshifter on the
//! battlefield, the batch needs its ordered entry scene, so
//! `commit_batch_survivors_ordered` first commits it on a private quote
//! (`run_batch_quote` called at event.rs:8308) and only then commits it live.
//! The quote moves Mind Stone first, so the first Mind Stone zone-change
//! receipt of the interval is the quote's own charge. The tests find that
//! charge's step with `receipt_tests_v1::scoped_watch_move` and start the interval
//! so that it is step 65,537.
//!
//! The Welder's ability resolves above a Lightning Bolt. The resolving item
//! is held outside the stack (engine.rs:27335), so a source read from the
//! stack's top would name the Bolt, not the Welder. Karmic Justice watches
//! the batch's departures, so the departure scope the batch opens
//! (eternal_premodern_p3d_v1.rs:305) holds one watcher and one departing
//! permanent; sacrificing is not destroying, so it never triggers.

use super::*;
use crate::eternal_premodern_p3d_v1::{
    begin_departure_batch, departure_batch_sizes, enter_resolution, resolving_ability_source,
    resolving_source,
};
use crate::event::ProposedEvent;
use crate::graveyard_order_v1::quoting_entry_scene;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{scoped_watch_move, start_at, MOVE_CHARGE},
    steps_since_decision_v1, STEP_BOUND_V1,
};

/// Goblin Welder's ability on the stack above a Lightning Bolt, with both
/// players passed: the next resolution swaps `rock` (Mind Stone, sacrificed)
/// for `donor` (Sol Ring, returned).
struct WelderSwapV1 {
    state: GameState,
    welder: ObjectId,
    rock: ObjectId,
    donor: ObjectId,
    bolt: ObjectId,
}

/// The Welder fixture, in the owner-ordered graveyard profile with Volrath's
/// Shapeshifter on the battlefield when `ordered`, else in the default
/// profile. The cast, the activation and both passes are the engine's own.
fn welder_swap_above_bolt(ordered: bool) -> WelderSwapV1 {
    let mut state = if ordered {
        GameState::new_from_libraries_with_graveyard_order_v1(
            &[],
            &[],
            crate::rl::card_name,
            17,
            PlayerId::P0,
        )
    } else {
        GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17)
    };
    state.step = Step::Main1;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    if ordered {
        put(
            &mut state,
            PlayerId::P0,
            "Volrath's Shapeshifter",
            Zone::Battlefield,
        );
    }
    put(
        &mut state,
        PlayerId::P1,
        "Karmic Justice",
        Zone::Battlefield,
    );
    let welder = put(&mut state, PlayerId::P0, "Goblin Welder", Zone::Battlefield);
    let rock = put(&mut state, PlayerId::P1, "Mind Stone", Zone::Battlefield);
    let donor = put(&mut state, PlayerId::P1, "Sol Ring", Zone::Graveyard);
    let bolt = put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, bolt);
    apply_choose_target(&mut state, Target::Player(PlayerId::P1)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    begin_activation(&mut state, PlayerId::P0, welder, 0);
    apply_choose_target(&mut state, Target::Object(rock)).unwrap();
    apply_choose_target(&mut state, Target::Object(donor)).unwrap();
    finalize_activation(&mut state);
    let stack = state
        .stack
        .iter()
        .map(|item| item.source)
        .collect::<Vec<_>>();
    assert_eq!(stack, [bolt, welder]);
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);
    assert_eq!(departure_batch_sizes(&state), None);
    WelderSwapV1 {
        state,
        welder,
        rock,
        donor,
        bolt,
    }
}

/// The zone-change receipts of `object` in `world`'s history after `start`.
fn moves_of(world: &GameState, start: usize, object: ObjectId) -> usize {
    world
        .engine
        .event_history
        .iter()
        .skip(start)
        .filter(|event| {
            matches!(event, CommittedEvent::ZoneChange { object: moved, .. } if *moved == object)
        })
        .count()
}

/// Rows 40 and 41: the quote's own Mind Stone receipt is the crossing
/// (event.rs:8308, `run_batch_quote` at :8176). The driver's resolution
/// stops there with the departure scope as the batch opened it, writes
/// nothing after it, and names the held Welder, not the Bolt on top of the
/// stack. A fit at the bound is the ordinary resolution.
#[test]
fn welder_swap_crossing_inside_the_entry_quote_keeps_the_raw_scope_and_the_held_source() {
    let WelderSwapV1 {
        state,
        welder,
        rock,
        donor,
        bolt,
    } = welder_swap_above_bolt(true);
    let history_start = state.engine.event_history.len();
    let run = |prior: u64| {
        let mut branch = state.clone();
        start_at(&mut branch, prior);
        let _watch = scoped_watch_move(rock, Zone::Battlefield, Zone::Graveyard);
        late_charges_v1::take();
        late_writes_v1::take();
        let decision = advance_until_decision_in_driver_v1(&mut branch);
        let receipt = MOVE_CHARGE.take().expect("the swap moves Mind Stone");
        assert!(late_charges_v1::take().is_empty());
        assert!(late_writes_v1::take().is_empty());
        (branch, decision, receipt)
    };

    // The whole interval: the first Mind Stone receipt is the quote's, and
    // the live commit records the move once.
    let (control, priority, (quote_step, crossed)) = run(0);
    assert!(matches!(priority, Decision::CastSpellOrPass { .. }));
    assert!(!crossed);
    let total = steps_since_decision_v1(&control);
    assert!((1..total).contains(&quote_step));
    assert_eq!(control.objects.get(rock).zone, Zone::Graveyard);
    assert_eq!(control.objects.get(donor).zone, Zone::Battlefield);
    assert_eq!(moves_of(&control, history_start, rock), 1);
    assert_eq!(control.stack.last().map(|item| item.source), Some(bolt));
    assert_eq!(departure_batch_sizes(&control), None);

    // An exact fit: the same decision, and the batch restored its scope.
    let (fit, finished, _) = run(STEP_BOUND_V1 - total);
    assert_eq!(finished, priority);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.objects.get(donor).zone, Zone::Battlefield);
    assert_eq!(departure_batch_sizes(&fit), None);

    // The quote's receipt is step 65,537.
    let (mut stopped, decision, receipt) = run(STEP_BOUND_V1 + 1 - quote_step);
    assert_eq!(receipt, (STEP_BOUND_V1 + 1, true));
    assert_eq!(steps_since_decision_v1(&stopped), STEP_BOUND_V1 + 1);
    // The receipt went to the private quote: the live world never moved
    // either card and is not the quote.
    assert_eq!(moves_of(&stopped, history_start, rock), 0);
    for object in [rock, donor] {
        let (live, before) = (stopped.objects.get(object), state.objects.get(object));
        assert_eq!(live.zone, before.zone);
        assert_eq!(live.zone_change_count, before.zone_change_count);
    }
    assert!(!quoting_entry_scene(&stopped));
    assert!(stopped.engine.graveyard_order_v1.is_empty());
    // Row 40: the departure scope stays as the batch opened it (Karmic
    // Justice and the departing Mind Stone); no restore follows the crossing.
    assert_eq!(departure_batch_sizes(&stopped), Some((1, 1)));
    // Row 41: the first source is the held resolution. The Bolt is the
    // stack's top and the Welder's item is not pushed back.
    let terminal = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: welder,
    };
    assert_eq!(decision, terminal);
    assert_eq!(
        stopped.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, welder))
    );
    assert_eq!(
        stopped.engine.event_history.step_budget_v1().halt_source,
        Some(welder)
    );
    assert_eq!(stopped.stack.last().map(|item| item.source), Some(bolt));
    assert!(stopped.stack.iter().all(|item| item.source != welder));
    // The terminal admits no further work.
    let history_len = stopped.engine.event_history.len();
    assert_eq!(advance_until_decision(&mut stopped), terminal);
    assert_eq!(stopped.engine.event_history.len(), history_len);
    assert!(late_charges_v1::take().is_empty());
}

/// Row 42: an earlier natural result (the opponent lost to a state-based
/// action, 704.5a) and then the quote's own charge as the crossing.
/// `carry_staged_work_v1` swaps the private quote in as the live world
/// (step_bound_v1.rs:452-455): the live world is the quote world at its
/// crossing, with nothing written after it, and the natural result keeps
/// precedence. The driver returns that result at the top of its loop
/// (engine.rs:18035) before it would resolve anything, so the interval runs
/// the driver's own resolution step, `resolve_top_of_stack`, on the real
/// stack item; its batch reaches the quote through the ordered profile's
/// effect-batch replay (`graveyard_order_v1::effect_batch`).
#[test]
fn welder_quote_crossing_after_an_earlier_loss_leaves_the_quote_world_live() {
    let WelderSwapV1 {
        mut state,
        welder,
        rock,
        donor,
        bolt,
    } = welder_swap_above_bolt(true);
    state.players[1].life = 0;
    crate::trigger::sba_fixed_point(&mut state);
    let terminal = crate::engine::check_game_over(&state).expect("the opponent lost");
    assert_eq!(
        terminal,
        Decision::GameOver {
            winner: Some(PlayerId::P0)
        }
    );
    assert_eq!(state.stack.last().map(|item| item.source), Some(welder));
    let history_start = state.engine.event_history.len();
    let run = |prior: u64| {
        let mut branch = state.clone();
        start_at(&mut branch, prior);
        let _watch = scoped_watch_move(rock, Zone::Battlefield, Zone::Graveyard);
        late_charges_v1::take();
        late_writes_v1::take();
        let progress = resolve_top_of_stack(&mut branch);
        let receipt = MOVE_CHARGE.take().expect("the swap moves Mind Stone");
        assert!(late_charges_v1::take().is_empty());
        assert!(late_writes_v1::take().is_empty());
        (branch, progress, receipt)
    };

    let (control, progress, (quote_step, crossed)) = run(0);
    assert_eq!(progress, ResolutionProgress::Complete);
    assert!(!crossed);
    let total = steps_since_decision_v1(&control);
    assert!((1..total).contains(&quote_step));
    assert_eq!(control.objects.get(rock).zone, Zone::Graveyard);
    assert_eq!(control.objects.get(donor).zone, Zone::Battlefield);
    assert_eq!(moves_of(&control, history_start, rock), 1);
    assert!(!quoting_entry_scene(&control));

    // At the whole-resolution exact fit, the live batch completes and the
    // earlier game result is still the next exposed decision.
    let (mut fit, progress, (_, crossed)) = run(STEP_BOUND_V1 - total);
    assert_eq!(progress, ResolutionProgress::Complete);
    assert!(!crossed);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit, control);
    assert_eq!(departure_batch_sizes(&fit), None);
    assert_eq!(advance_until_decision(&mut fit), terminal);
    assert_eq!(fit.engine.event_history, control.engine.event_history);

    // The quote's receipt is step 65,537.
    let (mut swapped, progress, receipt) = run(STEP_BOUND_V1 + 1 - quote_step);
    assert_eq!(progress, ResolutionProgress::Suspended);
    assert_eq!(receipt, (STEP_BOUND_V1 + 1, true));
    // No charge follows the crossing.
    assert_eq!(steps_since_decision_v1(&swapped), STEP_BOUND_V1 + 1);
    // The live world is the private quote (its runner quotes) as it stood
    // at the crossing: the crossing receipt is its last event, Mind Stone
    // moved there and Sol Ring did not, and the departure scope the batch
    // opened before the quote is still open.
    assert!(quoting_entry_scene(&swapped));
    assert!(matches!(swapped.engine.event_history.last(),
        Some(CommittedEvent::ZoneChange {
            object, from: Zone::Battlefield, to: Zone::Graveyard, ..
        }) if *object == rock));
    assert_eq!(moves_of(&swapped, history_start, rock), 1);
    assert_eq!(swapped.objects.get(rock).zone, Zone::Graveyard);
    assert_eq!(swapped.objects.get(donor).zone, Zone::Graveyard);
    assert_eq!(
        swapped.objects.get(donor).zone_change_count,
        state.objects.get(donor).zone_change_count
    );
    assert_eq!(departure_batch_sizes(&swapped), Some((1, 1)));
    assert_eq!(swapped.stack.last().map(|item| item.source), Some(bolt));
    assert!(swapped.stack.iter().all(|item| item.source != welder));
    // The earlier natural result keeps precedence: no bound halt is
    // recorded on the live world.
    assert_eq!(swapped.engine.halted, None);
    assert_eq!(
        swapped.engine.event_history.step_budget_v1().halt_source,
        None
    );
    assert!(swapped.engine.graveyard_order_v1.is_empty());
    let history_len = swapped.engine.event_history.len();
    assert_eq!(advance_until_decision(&mut swapped), terminal);
    assert_eq!(swapped.engine.event_history.len(), history_len);
    assert!(late_charges_v1::take().is_empty());
}

/// Row 44: nested batches that return without crossing restore the
/// enclosing departure batch scope they found (`end_departure_batch`,
/// eternal_premodern_p3d_v1.rs:334), here a non-empty one: Karmic Justice
/// watching Mind Stone's departure inside the Welder's resolution.
///
/// No in-scope card nests one batch inside another's open scope (the only
/// writer, `begin_departure_batch`, is called only at event.rs:8276, and the
/// quote at :8308 runs `commit_batch_survivors_native` directly), so the
/// enclosing scope is opened by that writer itself, inside the resolution
/// scope of the real stack item's context (`resolution_exec_ctx_v1`). The
/// nested batches go through the production entry
/// `event::try_propose_and_commit_batch`:
/// - default profile: the batch runs natively on this world (:8276 to :8285);
/// - owner-ordered profile: the batch runs in the effect-batch replay; a
///   one-card batch completes (success) and a two-card batch suspends for
///   its owner's order, which publishes the scope after it unwound
///   (graveyard_order_v1.rs:317).
///
/// The nested scope differs from the enclosing one (no departing
/// permanent), so a cleared scope and a scope left as the nested batch set
/// it both fail. A refusal inside an open scope is not reachable through
/// this entry (it runs the batch's wide-life preflight, event.rs:7811,
/// before any scope opens); see the event.rs patch for that case.
#[test]
fn nested_batches_restore_a_non_empty_enclosing_departure_scope() {
    for ordered in [false, true] {
        let WelderSwapV1 {
            mut state,
            welder,
            rock,
            ..
        } = welder_swap_above_bolt(ordered);
        let item = state.stack.last().cloned().expect("the Welder's ability");
        assert_eq!(item.source, welder);
        let ctx = resolution_exec_ctx_v1(&state, &item, None, Vec::new());
        enter_resolution(&mut state, &ctx);
        let outer = begin_departure_batch(
            &mut state,
            &[ProposedEvent::zone_change(rock, Zone::Graveyard)],
        );
        assert!(outer.is_none());
        assert_eq!(departure_batch_sizes(&state), Some((1, 1)));

        // Success: one card is milled.
        let card = put(&mut state, PlayerId::P0, "Forest", Zone::Library);
        crate::event::try_propose_and_commit_batch(
            &mut state,
            vec![ProposedEvent::zone_change(card, Zone::Graveyard)],
        )
        .unwrap();
        assert_eq!(state.objects.get(card).zone, Zone::Graveyard);
        assert_eq!(state.engine.halted, None);
        assert!(state.engine.graveyard_order_v1.is_empty());
        assert_eq!(
            departure_batch_sizes(&state),
            Some((1, 1)),
            "ordered: {ordered}"
        );
        assert_eq!(resolving_source(&state), Some(welder));

        // Two cards: the owner-ordered profile suspends for their order.
        let first = put(&mut state, PlayerId::P0, "Island", Zone::Library);
        let second = put(&mut state, PlayerId::P0, "Swamp", Zone::Library);
        crate::event::try_propose_and_commit_batch(
            &mut state,
            vec![
                ProposedEvent::zone_change(first, Zone::Graveyard),
                ProposedEvent::zone_change(second, Zone::Graveyard),
            ],
        )
        .unwrap();
        assert_eq!(state.engine.halted, None);
        assert_eq!(state.engine.graveyard_order_v1.is_empty(), !ordered);
        assert_eq!(
            departure_batch_sizes(&state),
            Some((1, 1)),
            "ordered: {ordered}"
        );
        assert_eq!(resolving_source(&state), Some(welder));
    }
}

/// Row 44, the resolution scope this round changed (`enter_resolution` and
/// `leave_resolution`, eternal_premodern_p3d_v1.rs:240 and :284-286): an
/// effect run for another real stack item (the Bolt) inside the Welder's
/// resolution returns without crossing and leaves the enclosing resolution
/// and its open departure batch as they were. A `leave_resolution` that
/// cleared the scope fails here.
#[test]
fn nested_effect_return_restores_the_enclosing_resolution_scope() {
    let WelderSwapV1 {
        mut state,
        welder,
        rock,
        bolt,
        ..
    } = welder_swap_above_bolt(false);
    let welder_item = state.stack.last().cloned().expect("the Welder's ability");
    let bolt_item = state.stack.first().cloned().expect("the Bolt");
    assert_eq!((welder_item.source, bolt_item.source), (welder, bolt));
    let outer_ctx = resolution_exec_ctx_v1(&state, &welder_item, None, Vec::new());
    enter_resolution(&mut state, &outer_ctx);
    begin_departure_batch(
        &mut state,
        &[ProposedEvent::zone_change(rock, Zone::Graveyard)],
    );
    let ability_source = resolving_ability_source(&state);
    assert_eq!(ability_source, outer_ctx.ability_source_contract);
    assert_eq!(departure_batch_sizes(&state), Some((1, 1)));

    let inner_ctx = resolution_exec_ctx_v1(&state, &bolt_item, None, Vec::new());
    let life = state.players[0].life;
    crate::effect::try_execute_v1(
        &crate::effect::EffectOp::GainLife {
            player: crate::effect::PlayerRef::Controller,
            amount: 1,
        },
        &inner_ctx,
        &mut state,
    )
    .unwrap();
    assert_eq!(state.players[0].life, life + 1);
    assert_eq!(state.engine.halted, None);
    assert_eq!(resolving_source(&state), Some(welder));
    assert_eq!(resolving_ability_source(&state), ability_source);
    assert_eq!(departure_batch_sizes(&state), Some((1, 1)));
}
