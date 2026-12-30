use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{scoped_watch_move, start_at, MOVE_CHARGE},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 4], &[island; 4], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = P0;
    state.priority_player = P0;
    state
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn foretell_checkpoint_names_delayed_blast_fireball_over_the_waiting_spell() {
    let mut state = world();
    let fireball = put(&mut state, P0, "Delayed Blast Fireball", Zone::Hand);
    let bolt = put(&mut state, P1, "Lightning Bolt", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::C.pool_index()] = 2;
    state.players[P1.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    for action in [
        Action::Pass,
        Action::CastSpell(bolt),
        Action::ChooseTarget(Target::Player(P0)),
        Action::Pass,
    ] {
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    assert_eq!(state.stack.len(), 1);
    assert_eq!(state.stack[0].source, bolt);
    assert_eq!(state.engine.priority_passes, [false, true]);
    let decision = advance_until_decision(&mut state);
    assert!(matches!(
        decision,
        Decision::CastSpellOrPass { player: P0, activatable_abilities, .. }
            if activatable_abilities.contains(&(fireball, 0))
    ));

    let foretell_at = |steps| {
        let mut branch = state.clone();
        start_at(&mut branch, steps);
        let _watch = scoped_watch_move(fireball, Zone::Hand, Zone::Exile);
        step(&mut branch, Action::ActivateAbility(fireball, 0)).unwrap();
        let charge = MOVE_CHARGE.get().expect("Foretell exiles the Fireball");
        (branch, charge)
    };
    let (pilot, (move_step, move_crossed)) = foretell_at(0);
    assert!(!move_crossed);
    let cost = steps_since_decision_v1(&pilot);
    // On this board the SBA sweep immediately follows the last receipt.
    assert_eq!(cost, move_step + 1);
    let (fit, charge) = foretell_at(STEP_BOUND_V1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1 - 1, false));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.stack, state.stack);
    assert_eq!(fit.engine.priority_passes, [false, false]);

    late_charges_v1::take();
    late_writes_v1::take();
    let (mut crossed, charge) = foretell_at(STEP_BOUND_V1 + 1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1, false));
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: fireball,
        }
    );
    assert_eq!(crossed.stack, state.stack);
    assert_eq!(crossed.engine.priority_passes, [false, true]);
    assert!(crossed.objects.get(fireball).v4.face_down_v1.is_some());
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_checkpoint_charge();
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn abort_checkpoint_names_dead_gone_after_it_returns_to_the_graveyard() {
    let mut state = world();
    let split = put(&mut state, P1, "Dead // Gone", Zone::Graveyard);
    let mage = put(&mut state, P1, "Snapcaster Mage", Zone::Hand);
    state.players[P1.index()].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[P1.index()].mana_pool[ManaColor::C.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    issue_and_step_for_test(&mut state, Action::CastSpell(mage)).unwrap();
    for _ in 0..12 {
        let answer = match advance_until_decision(&mut state) {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(split)));
                Action::ChooseTarget(Target::Object(split))
            }
            Decision::CastSpellOrPass { .. } if !state.stack.is_empty() => Action::Pass,
            Decision::CastSpellOrPass { player: P0, .. } => break,
            other => panic!("unexpected decision while resolving Snapcaster Mage: {other:?}"),
        };
        step(&mut state, answer).unwrap();
    }
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(mage).zone, Zone::Battlefield);
    let generation = state.objects.get(split).zone_change_count;
    assert!(crate::eternal_lurrus_v1::flashback_granted(
        &state, split, generation
    ));

    // Snapcaster Mage is a legal target for Dead. The graveyard offer quotes
    // that half, but the announced flashback has no viable pending form.
    state.players[P1.index()].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    let decision = advance_until_decision(&mut state);
    assert!(matches!(
        decision,
        Decision::CastSpellOrPass { player: P1, castable_spells, .. }
            if castable_spells.contains(&split)
    ));
    step(&mut state, Action::CastSpell(split)).unwrap();
    let pending = state.engine.pending_cast.as_ref().unwrap();
    assert_eq!(pending.spell, split);
    assert_eq!(pending.mode_chosen, None);
    assert!(pending.is_flashback);
    assert_eq!(state.stack.last().unwrap().source, split);

    let advance_at = |steps| {
        let mut branch = state.clone();
        let mut budget = branch.engine.event_history.step_budget_v1();
        budget.steps = steps;
        branch.engine.event_history.set_step_budget_v1(budget);
        let decision = advance_until_decision_in_driver_v1(&mut branch);
        (branch, decision)
    };
    let (pilot, decision) = advance_at(0);
    assert!(matches!(
        decision,
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    let cost = steps_since_decision_v1(&pilot);
    let (fit, decision) = advance_at(STEP_BOUND_V1 - cost);
    assert!(matches!(
        decision,
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.objects.get(split).zone, Zone::Graveyard);
    assert_eq!(fit.objects.get(split).zone_change_count, generation + 2);

    // The first driver pass reaches the abort and the second charge is
    // its SBA sweep. With two steps left the sweep fits and resets priority
    // before the next driver pass crosses. With one left it stops at the sweep.
    let (checkpoint_fit, _) = advance_at(STEP_BOUND_V1 - 2);
    assert_eq!(steps_since_decision_v1(&checkpoint_fit), STEP_BOUND_V1 + 1);
    assert_eq!(checkpoint_fit.priority_player, P0);

    late_charges_v1::take();
    late_writes_v1::take();
    let (crossed, terminal) = advance_at(STEP_BOUND_V1 - 1);
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        terminal,
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: split,
        }
    );
    assert!(crossed.engine.pending_cast.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(crossed.objects.get(split).zone, Zone::Graveyard);
    assert_eq!(crossed.objects.get(split).zone_change_count, generation + 2);
    assert_eq!(crossed.priority_player, P1);
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_checkpoint_charge();
}

fn check_land_checkpoint(
    state: &GameState,
    land: ObjectId,
    observer: ObjectId,
    action: Action,
) -> (GameState, GameState) {
    use crate::event_history_v1::ProcessingSourceV1;
    let play = matches!(action, Action::PlayLand(_));
    let (from, to, tail) = if play {
        (Zone::Hand, Zone::Battlefield, 1)
    } else {
        // The mana receipt precedes the first state-based action pass.
        (Zone::Battlefield, Zone::Graveyard, 2)
    };
    let run = |steps| {
        let mut branch = state.clone();
        start_at(&mut branch, steps);
        let _watch = scoped_watch_move(land, from, to);
        if play {
            // The pending land-entry payment already names the right land
            // when there is no outer source. Exercise source precedence too.
            step_bound_v1::with_processing_object_v1(&mut branch, observer, |world| {
                step(world, action.clone()).unwrap();
                assert_eq!(
                    world
                        .engine
                        .event_history
                        .step_budget_v1()
                        .processing_source,
                    Some(ProcessingSourceV1::Known(observer))
                );
            });
        } else {
            step(&mut branch, action.clone()).unwrap();
        }
        assert_eq!(
            branch
                .engine
                .event_history
                .step_budget_v1()
                .processing_source,
            None
        );
        (branch, MOVE_CHARGE.get().expect("the land moved"))
    };
    let (pilot, (move_step, move_crossed)) = run(0);
    assert!(!move_crossed);
    let cost = steps_since_decision_v1(&pilot);
    assert_eq!(cost, move_step + tail);
    let (fit, charge) = run(STEP_BOUND_V1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1 - tail, false));
    assert_eq!(fit.engine.halted, None);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit, pilot);
    assert_eq!(fit.engine.pending_triggers.len(), 1);
    assert_eq!(fit.engine.pending_triggers[0].source, observer);

    late_writes_v1::take();
    late_charges_v1::take();
    let (mut crossed, charge) = run(STEP_BOUND_V1 + 1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1 + 1 - tail, false));
    assert_eq!(steps_since_decision_v1(&crossed), STEP_BOUND_V1 + 1);
    assert_eq!(
        advance_until_decision(&mut crossed),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: land
        }
    );
    assert_eq!(crossed.objects.get(land).zone, to);
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert!(crossed.engine.pending_triggers.is_empty());
    assert_checkpoint_charge();
    (fit, crossed)
}

#[test]
fn land_checkpoint_attributes_back_face_entry_to_the_land_over_an_outer_source() {
    let mut state = world();
    let city = put(&mut state, P0, "City of Traitors", Zone::Battlefield);
    let land = put(&mut state, P0, "Sink into Stupor", Zone::Hand);
    assert!(matches!(advance_until_decision(&mut state),
        Decision::CastSpellOrPass { land_drops, .. } if land_drops.contains(&land)));
    let (fit, crossed) = check_land_checkpoint(&state, land, city, Action::PlayLand(land));
    for branch in [&fit, &crossed] {
        assert_eq!(branch.players[P0.index()].lands_played_this_turn, 1);
        assert_eq!(branch.objects.get(land).v4.face_index, 1);
    }
}

#[test]
fn land_checkpoint_attributes_rain_of_filth_to_the_sacrificed_land() {
    let mut state = world();
    let titania = put(
        &mut state,
        P0,
        "Titania, Protector of Argoth",
        Zone::Battlefield,
    );
    let land = put(&mut state, P0, "Island", Zone::Battlefield);
    let rain = put(&mut state, P0, "Rain of Filth", Zone::Hand);
    state.players[P0.index()].mana_pool[ManaColor::B.pool_index()] = 1;
    for action in [Action::CastSpell(rain), Action::Pass, Action::Pass] {
        issue_and_step_for_test(&mut state, action).unwrap();
    }
    let decision = advance_until_decision(&mut state);
    let index = crate::eternal_legacy_e8a_v1::statics::rain_ability_index(&state, land).unwrap();
    assert!(
        matches!(decision, Decision::CastSpellOrPass { activatable_abilities, .. }
        if activatable_abilities.contains(&(land, index)))
    );
    let action = Action::ActivateAbility(land, index);
    let (fit, crossed) = check_land_checkpoint(&state, land, titania, action.clone());
    let black = ManaColor::B.pool_index();
    for branch in [&fit, &crossed] {
        assert_eq!(branch.players[P0.index()].mana_pool[black], 1);
        assert!(branch.stack.is_empty());
    }
    for marker in [true, false] {
        let (_, stopped) = super::t17_r15_b_tests::at_live_receipt(
            &state,
            land,
            |world| step(world, action.clone()).unwrap(),
            |event| {
                if marker {
                    matches!(event, CommittedEvent::Sacrificed { object, .. } if *object == land)
                } else {
                    matches!(event, CommittedEvent::ZoneChange { object, to: Zone::Graveyard, .. } if *object == land)
                }
            },
        );
        assert_eq!(
            stopped.objects.get(land).zone,
            if marker {
                Zone::Battlefield
            } else {
                Zone::Graveyard
            }
        );
        assert_eq!(stopped.players[P0.index()].mana_pool[black], 0);
    }
}

fn assert_checkpoint_charge() {
    let site = late_charges_v1::crossing_site().expect("the crossing charged a step");
    assert!(site.contains("step_bound_v1.rs:"), "crossed at {site}");
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());
}
