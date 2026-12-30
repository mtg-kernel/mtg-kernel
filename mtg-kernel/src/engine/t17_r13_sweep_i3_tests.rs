//! T17 round 13 (PR #1070): the pre-round-13 sweep's N3, B-1 and B-3.
//!
//! Each test runs the production caller with the selected receipt at step
//! 65,537 of its decision interval: the receipt is the last event, nothing is
//! charged or written after it, the named follow-up work does not run, and
//! the bound halt names the first source. The same call at an exact fit (its
//! last charge is step 65,536) completes normally.

use super::*;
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
/// the fit and the crossed runs.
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

fn moved(object: ObjectId, from: Zone, to: Zone) -> impl Fn(&CommittedEvent) -> bool {
    move |event| {
        matches!(event, CommittedEvent::ZoneChange { object: id, from: origin, to: destination, .. }
            if *id == object && *origin == from && *destination == to)
    }
}

/// Plays on until `stop` holds for the issued decision: passes priority
/// while the stack holds something and orders triggers as given.
fn play_until(state: &mut GameState, stop: impl Fn(&GameState, &Decision) -> bool) {
    for _ in 0..64 {
        let decision = advance_until_decision(state);
        if stop(state, &decision) {
            return;
        }
        let action = match &decision {
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            Decision::OrderTriggers { pending, .. } => {
                Action::OrderTriggers((0..pending.len()).collect())
            }
            other => panic!("unexpected fixture decision: {other:?}"),
        };
        step(state, action).unwrap();
    }
    panic!("the fixture did not reach its decision");
}

// ---------------------------------------------------------------------------
// N3: turning a manifested card face up, a crossing in its land payment.
// ---------------------------------------------------------------------------

/// Abhorrent Oculus manifests Llanowar Elves at the opponent's upkeep
/// (manifest dread); the opponent passes, and the Oculus' controller holds
/// priority with a Forest that pays the Elves' mana cost. Returns that
/// world, the manifested card and the Forest.
fn manifested_elves() -> (GameState, ObjectId, ObjectId) {
    let mut state = world();
    state.step = Step::Upkeep;
    state.active_player = P1;
    state.priority_player = P1;
    let oculus = put(&mut state, P0, "Abhorrent Oculus", Zone::Battlefield);
    let forest = put(&mut state, P0, "Forest", Zone::Battlefield);
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    let other = put(&mut state, P0, "Island", Zone::Library);
    let upkeep = CommittedEvent::UpkeepBegan { player: P1 };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    play_until(&mut state, |_, decision| {
        matches!(decision, Decision::ChooseEffectTargets { source, legal_targets, .. }
            if *source == oculus
                && legal_targets.contains(&Target::Object(elves))
                && legal_targets.contains(&Target::Object(other)))
    });
    step(
        &mut state,
        Action::ChooseEffectTarget(Target::Object(elves)),
    )
    .unwrap();
    for _ in 0..8 {
        match advance_until_decision(&mut state) {
            Decision::CastSpellOrPass {
                player,
                activatable_abilities,
                ..
            } if player == P0 && state.stack.is_empty() => {
                assert!(
                    activatable_abilities.contains(&(elves, 255)),
                    "the manifested Elves can turn face up: {activatable_abilities:?}"
                );
                assert!(crate::eternal_legacy_e7a_v1::manifested(&state, elves));
                assert!(!state.objects.get(forest).tapped);
                return (state, elves, forest);
            }
            Decision::CastSpellOrPass { .. } => step(&mut state, Action::Pass).unwrap(),
            other => panic!("unexpected decision after manifest dread: {other:?}"),
        }
    }
    panic!("the Oculus' controller never held priority with an empty stack");
}

#[test]
fn turn_face_up_land_payment_crossing_names_the_permanent() {
    let (state, elves, forest) = manifested_elves();
    let passes = state.engine.priority_passes;
    let pool = state.players[0].mana_pool;
    let tap = move |event: &CommittedEvent| *event == CommittedEvent::Tap { object: forest };
    let ((fit, turned), (crossed, stopped)) = at_bound(
        &state,
        elves,
        |s: &mut GameState| step(s, Action::ActivateAbility(elves, 255)),
        tap,
    );
    assert_eq!(turned, Ok(()));
    assert!(fit.objects.get(elves).v4.face_down_v1.is_none());
    assert_eq!(fit.engine.priority_passes, [false, false]);
    // The Forest's tap is the action's last work: no mana is added, the
    // card stays face down and priority is not reset. The halt names the
    // permanent (in `at_bound`), not the empty stack's sentinel.
    assert_eq!(stopped, Ok(()));
    assert!(crossed.objects.get(forest).tapped);
    assert_eq!(crossed.players[0].mana_pool, pool);
    assert!(crate::eternal_legacy_e7a_v1::manifested(&crossed, elves));
    assert_eq!(crossed.engine.priority_passes, passes);
}

/// The other payment arm: a disguised Flourishing Bloom-Kin turns face up
/// for {4}{G} through the effect-mana payment.
#[test]
fn bloom_kin_face_up_land_payment_crossing_names_the_permanent() {
    let mut state = world();
    let kin = put(&mut state, P0, "Flourishing Bloom-Kin", Zone::Battlefield);
    state.objects.get_mut(kin).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
        disguised: true,
        lookers: 1,
        hidden_by: None,
        hidden_by_source: None,
    });
    let mut lands = vec![put(&mut state, P0, "Forest", Zone::Battlefield)];
    for _ in 0..4 {
        lands.push(put(&mut state, P0, "Island", Zone::Battlefield));
    }
    match advance_until_decision(&mut state) {
        Decision::CastSpellOrPass {
            activatable_abilities,
            ..
        } => {
            assert!(
                activatable_abilities.contains(&(kin, 255)),
                "the disguised Bloom-Kin can turn face up: {activatable_abilities:?}"
            );
        }
        other => panic!("unexpected decision before turning face up: {other:?}"),
    }
    let tapped = |scene: &GameState| {
        lands
            .iter()
            .filter(|&&land| scene.objects.get(land).tapped)
            .count()
    };
    let pool = state.players[0].mana_pool;
    let tap = |e: &CommittedEvent| matches!(e, CommittedEvent::Tap { .. });
    let ((fit, turned), (crossed, stopped)) = at_bound(
        &state,
        kin,
        |s: &mut GameState| step(s, Action::ActivateAbility(kin, 255)),
        tap,
    );
    assert_eq!(turned, Ok(()));
    assert!(fit.objects.get(kin).v4.face_down_v1.is_none());
    assert_eq!(tapped(&fit), lands.len());
    // The first land's tap is the action's last work: no mana is added and
    // the permanent stays face down. The halt names it (in `at_bound`).
    assert_eq!(stopped, Ok(()));
    assert_eq!(tapped(&crossed), 1);
    assert_eq!(crossed.players[0].mana_pool, pool);
    assert!(crossed.objects.get(kin).v4.face_down_v1.is_some());
}

// ---------------------------------------------------------------------------
// B-1: Bolas's Citadel's life payment, then cast finalization.
// ---------------------------------------------------------------------------

/// The spell's finalized cast method, and whether its finalized cast
/// binding is written.
fn finalized(state: &GameState, spell: ObjectId) -> (Option<CastMethodV4>, bool) {
    let v4 = &state.objects.get(spell).v4;
    let origin = v4.spell_cast_origin.as_ref();
    let method = origin.and_then(|origin| origin.finalized_method);
    (method, v4.finalized_cast_binding.is_some())
}

#[test]
fn citadel_life_payment_crossing_leaves_the_cast_unfinalized() {
    let mut state = world();
    put(&mut state, P0, "Bolas's Citadel", Zone::Battlefield);
    let ritual = put(&mut state, P0, "Dark Ritual", Zone::Library);
    put(&mut state, P0, "Island", Zone::Library);
    match advance_until_decision(&mut state) {
        Decision::CastSpellOrPass {
            player,
            castable_spells,
            ..
        } => {
            assert_eq!(player, P0);
            assert!(
                castable_spells.contains(&ritual),
                "the library top is castable through the Citadel: {castable_spells:?}"
            );
        }
        other => panic!("unexpected decision before the cast: {other:?}"),
    }
    let life = state.players[0].life;
    let payment = |e: &CommittedEvent| matches!(e, CommittedEvent::LifeLoss { player: P0, .. });
    let ((fit, cast), (crossed, stopped)) = at_bound(
        &state,
        ritual,
        |s: &mut GameState| {
            let cast = step(s, Action::CastSpell(ritual));
            (cast, advance_until_decision_in_driver_v1(s))
        },
        payment,
    );
    assert_eq!(cast.0, Ok(()));
    assert_eq!(
        fit.players[0].life,
        life - 1,
        "life equal to its mana value"
    );
    assert!(matches!(finalized(&fit, ritual), (Some(_), true)));
    assert!(fit.stack.last().unwrap().v4.target_spec.is_some());
    // The payment is the cast's last work: no finalized method, binding or
    // finalized stack contract follows it.
    assert_eq!(crossed.players[0].life, life - 1, "{stopped:?}");
    assert_eq!(finalized(&crossed, ritual), (None, false));
    let item = crossed.stack.last().unwrap();
    assert_eq!(item.source, ritual);
    assert_eq!(item.v4.target_spec, None);
}

// ---------------------------------------------------------------------------
// B-3: Green Sun's Zenith's entry, then the shuffle.
// ---------------------------------------------------------------------------

#[test]
fn green_suns_zenith_entry_crossing_does_not_shuffle() {
    let mut state = world();
    let elves = put(&mut state, P0, "Llanowar Elves", Zone::Library);
    for _ in 0..3 {
        put(&mut state, P0, "Island", Zone::Library);
    }
    let zenith = put(&mut state, P0, "Green Sun's Zenith", Zone::Hand);
    let pool = &mut state.players[0].mana_pool;
    pool[ManaColor::G.pool_index()] = 1;
    pool[ManaColor::C.pool_index()] = 1;
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    step(&mut state, Action::CastSpell(zenith)).unwrap();
    let mut searched = false;
    for _ in 0..16 {
        let action = match advance_until_decision(&mut state) {
            Decision::ChooseEffectTargets {
                source,
                legal_targets,
                ..
            } if source == zenith => {
                assert_eq!(legal_targets, vec![Target::Object(elves)]);
                searched = true;
                break;
            }
            // X: the largest the pool pays (1).
            Decision::ChooseEffectOption { option_count, .. } => {
                Action::ChooseEffectOption(option_count - 1)
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            other => panic!("unexpected decision casting Green Sun's Zenith: {other:?}"),
        };
        step(&mut state, action).unwrap();
    }
    assert!(searched, "the search was offered");
    let library = state.players[0].library.clone();
    let rng = state.legacy_rng().copied();
    assert!(rng.is_some());
    let ((fit, _), (crossed, stopped)) = at_bound(
        &state,
        zenith,
        // The answer resumes the effect in the driver's advance after it.
        |s: &mut GameState| {
            let answered = step(s, Action::ChooseEffectTarget(Target::Object(elves)));
            (answered, advance_until_decision_in_driver_v1(s))
        },
        moved(elves, Zone::Library, Zone::Battlefield),
    );
    assert_eq!(fit.objects.get(elves).zone, Zone::Battlefield);
    assert_eq!(fit.objects.get(zenith).zone, Zone::Library);
    assert_ne!(fit.legacy_rng().copied(), rng, "the fit run shuffles");
    // The entry is the search's last work: no shuffle (the generator keeps
    // its state and the library its order), and the Zenith is not shuffled
    // into its owner's library.
    assert_eq!(
        crossed.objects.get(elves).zone,
        Zone::Battlefield,
        "{stopped:?}"
    );
    assert_eq!(crossed.legacy_rng().copied(), rng);
    let rest = library
        .iter()
        .copied()
        .filter(|&card| card != elves)
        .collect::<Vec<_>>();
    assert_eq!(crossed.players[0].library, rest);
    assert_ne!(crossed.objects.get(zenith).zone, Zone::Library);
}
