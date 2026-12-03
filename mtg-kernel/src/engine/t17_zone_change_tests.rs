use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{late_writes_v1, receipt_tests_v1::around_receipt};

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    state
}

#[test]
fn elk_departure_marker_stops_before_moving_the_permanent() {
    let (state, elk) = elk_fixture();
    assert_get_lost_boundary(state, elk, |event| {
        matches!(event, CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { object, .. }
            if *object == elk)
    });
}

fn elk_fixture() -> (GameState, ObjectId) {
    let mut state = world();
    let oko = put(
        &mut state,
        PlayerId::P0,
        "Oko, Thief of Crowns",
        Zone::Battlefield,
    );
    let permanent = put(&mut state, PlayerId::P1, "Mox Ruby", Zone::Battlefield);
    let mut ctx = ExecCtx::no_targets(oko, PlayerId::P0);
    ctx.targets.push(Target::Object(permanent));
    ctx.target_contracts.push(StackTargetContractV4::capture(
        &state,
        Target::Object(permanent),
    ));
    crate::eternal_e5a_v1::execute(&crate::eternal_e5a_v1::E5aOpV1::OkoElkV1, &ctx, &mut state);
    assert!(!crate::continuous_characteristics_v1::printed_abilities_active(&state, permanent));

    (state, permanent)
}

#[test]
fn oust_stops_at_elk_departure_before_life_gain() {
    let (mut state, elk) = elk_fixture();
    let life = state.players[1].life;
    let oust = put(&mut state, PlayerId::P0, "Oust", Zone::Hand);
    assert_ne!(oust, ObjectId(0));
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, oust);
    apply_choose_target(&mut state, Target::Object(elk)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    let mut control = state.clone();
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Complete
    );
    assert_eq!(control.players[1].life, life + 3);
    late_writes_v1::take();
    let ((_, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { object, .. }
            if *object == elk)
    });
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(elk).zone, Zone::Battlefield);
    assert_eq!(crossed.players[1].life, life);
    assert!(!late_writes_v1::take().contains(&"Oust life gain"));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, oust))
    );
}

#[test]
fn goblin_engineer_return_stops_in_the_resolving_ability_scope() {
    let mut state = world();
    let engineer = put(
        &mut state,
        PlayerId::P0,
        "Goblin Engineer",
        Zone::Battlefield,
    );
    let fodder = put(&mut state, PlayerId::P0, "Sol Ring", Zone::Battlefield);
    let target = put(&mut state, PlayerId::P0, "Mind Stone", Zone::Graveyard);
    assert_ne!(engineer, ObjectId(0));
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    begin_activation(&mut state, PlayerId::P0, engineer, 0);
    apply_choose_target(&mut state, Target::Object(target)).unwrap();
    apply_choose_cost_target(&mut state, fodder).unwrap();
    finalize_activation(&mut state);
    assert_eq!(state.stack.last().unwrap().source, engineer);

    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Graveyard, to: Zone::Battlefield, .. }
            if *object == target)
    });
    assert!(crate::eternal_premodern_p3d_v1::resolving_ability_source(&below).is_none());
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(target).zone, Zone::Battlefield);
    assert_eq!(
        crate::eternal_premodern_p3d_v1::resolving_ability_source(&crossed)
            .unwrap()
            .source,
        engineer
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, engineer))
    );
}

#[test]
fn oko_exchange_stops_after_first_ordered_control_receipt() {
    let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
        &[],
        &[],
        crate::rl::card_name,
        17,
        PlayerId::P0,
    );
    state.step = Step::Main1;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    let oko = put(
        &mut state,
        PlayerId::P0,
        "Oko, Thief of Crowns",
        Zone::Battlefield,
    );
    let ruby = put(&mut state, PlayerId::P0, "Mox Ruby", Zone::Battlefield);
    let elf = put(
        &mut state,
        PlayerId::P1,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    assert_ne!(oko, ObjectId(0));
    crate::planeswalker_v1::add_loyalty_counters(&mut state, oko, 6);
    begin_activation(&mut state, PlayerId::P0, oko, 2);
    apply_choose_target(&mut state, Target::Object(ruby)).unwrap();
    apply_choose_target(&mut state, Target::Object(elf)).unwrap();
    finalize_activation(&mut state);
    assert_eq!(state.stack.last().unwrap().source, oko);

    let mut control = state.clone();
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Complete
    );
    assert_eq!(control.objects.get(elf).controller, PlayerId::P0);

    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::OrderedGraveyardControlGainedV1 { permanent, .. }
            if permanent.object == ruby)
    });
    assert_eq!(below.objects.get(elf).controller, PlayerId::P0);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(ruby).controller, PlayerId::P1);
    assert_eq!(crossed.objects.get(elf).controller, PlayerId::P1);
    assert!(crossed.players[1].battlefield.contains(&elf));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, oko))
    );
}

#[test]
fn enduring_innocence_marker_stops_before_descend_and_zone_move() {
    let mut state = world();
    let innocence = put(
        &mut state,
        PlayerId::P0,
        "Enduring Innocence",
        Zone::Battlefield,
    );
    let (below, crossed) = assert_get_lost_boundary(state, innocence, |event| {
        matches!(event, CommittedEvent::WasCreatureBeforeLeavingBattlefield { object, .. }
            if *object == innocence)
    });
    assert!(crate::standard_keywords_v1::descended_this_turn(
        &below,
        PlayerId::P0
    ));
    assert!(!crate::standard_keywords_v1::descended_this_turn(
        &crossed,
        PlayerId::P0
    ));
}

#[test]
fn bombardment_departure_capture_stops_get_lost_before_the_move_and_maps() {
    let (state, bombardment) = bombardment_fixture();
    assert_get_lost_boundary(state, bombardment, |event| {
        matches!(event, CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
            if damage_source.source.source == bombardment)
    });
}

fn bombardment_fixture() -> (GameState, ObjectId) {
    let mut state = world();
    let bombardment = put(
        &mut state,
        PlayerId::P0,
        "Goblin Bombardment",
        Zone::Battlefield,
    );
    let fodder = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    begin_activation(&mut state, PlayerId::P0, bombardment, 0);
    apply_choose_target(&mut state, Target::Player(PlayerId::P1)).unwrap();
    apply_choose_cost_target(&mut state, fodder).unwrap();
    finalize_activation(&mut state);
    assert!(!state.stack.last().unwrap().v4.bombardment_lki_v1.is_empty());

    (state, bombardment)
}

#[test]
fn pest_infestation_batch_stops_on_sol_ring_receipt() {
    use crate::eternal_premodern_p3d_v1::departure_batch_sizes;
    use crate::step_bound_v1::{
        crossed_v1, late_charges_v1,
        receipt_tests_v1::{start_at, watch_move, MOVE_CHARGE},
        steps_since_decision_v1, STEP_BOUND_V1,
    };

    let mut state = world();
    let ring = put(&mut state, PlayerId::P0, "Sol Ring", Zone::Battlefield);
    let ruby = put(&mut state, PlayerId::P1, "Mox Ruby", Zone::Battlefield);
    let infestation = put(&mut state, PlayerId::P0, "Pest Infestation", Zone::Hand);
    assert_ne!(infestation, ObjectId(0));
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 4;
    cast_pest_infestation(&mut state, infestation, &[ring, ruby]);
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    assert_eq!(state.engine.priority_passes, [true, true]);
    assert_eq!(departure_batch_sizes(&state), None);

    let run = |prior| {
        let mut branch = state.clone();
        start_at(&mut branch, prior);
        watch_move(ring, Zone::Battlefield, Zone::Graveyard);
        late_charges_v1::take();
        let decision = advance_until_decision_in_driver_v1(&mut branch);
        let receipt = MOVE_CHARGE.take().expect("live Sol Ring departure");
        assert!(late_charges_v1::take().is_empty());
        (branch, decision, receipt)
    };
    let pest_token = card_def::card_id_by_name("Pest Token").unwrap();
    let pests = |state: &GameState| {
        state
            .objects
            .iter()
            .filter(|(_, live)| live.card_def == pest_token && live.zone == Zone::Battlefield)
            .count()
    };

    let (control, priority, (ring_step, crossed)) = run(0);
    assert!(matches!(priority, Decision::CastSpellOrPass { .. }));
    assert!(!crossed);
    let total = steps_since_decision_v1(&control);
    assert!((1..total).contains(&ring_step));
    let (fit, finished, receipt) = run(STEP_BOUND_V1 - total);
    assert_eq!(finished, priority);
    assert_eq!(receipt, (STEP_BOUND_V1 - total + ring_step, false));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert!(crossed_v1(&fit).is_ok());
    assert_eq!(fit.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(fit.objects.get(ruby).zone, Zone::Graveyard);
    assert_eq!(pests(&fit), 4);
    assert_eq!(departure_batch_sizes(&fit), None);

    // The receipt fits at the limit even though later charges in the interval cross.
    let (_, _, receipt) = run(STEP_BOUND_V1 - ring_step);
    assert_eq!(receipt, (STEP_BOUND_V1, false));
    let (mut stopped, decision, receipt) = run(STEP_BOUND_V1 + 1 - ring_step);
    assert_eq!(receipt, (STEP_BOUND_V1 + 1, true));
    assert_eq!(steps_since_decision_v1(&stopped), STEP_BOUND_V1 + 1);
    assert_eq!(stopped.objects.get(ring).zone, Zone::Graveyard);
    assert_eq!(stopped.objects.get(ruby).zone, Zone::Battlefield);
    assert_eq!(
        stopped.objects.get(ruby).zone_change_count,
        state.objects.get(ruby).zone_change_count
    );
    assert_eq!(pests(&stopped), 0);
    assert_eq!(departure_batch_sizes(&stopped), Some((0, 0)));
    assert!(matches!(stopped.engine.event_history.last(),
        Some(CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Graveyard, .. })
        if *object == ring));
    let terminal = Decision::Halted {
        mechanic: UnsupportedMechanic::StepBoundExceeded,
        source: infestation,
    };
    assert_eq!(decision, terminal);
    assert_eq!(
        stopped.engine.event_history.step_budget_v1().halt_source,
        Some(infestation)
    );
    let history_len = stopped.engine.event_history.len();
    assert_eq!(advance_until_decision(&mut stopped), terminal);
    assert_eq!(stopped.engine.event_history.len(), history_len);
    assert!(late_charges_v1::take().is_empty());
}

#[test]
fn hallow_keeps_nishobas_damage_batch_open_at_a_member_crossing() {
    use crate::eternal_pauper_pf1c_v1::{self as pf1c, Pf1cOpV1};
    use crate::event::{self, ProposedEvent};
    let mut state = world();
    let ring = put(&mut state, PlayerId::P0, "Sol Ring", Zone::Battlefield);
    let nishoba = put(
        &mut state,
        PlayerId::P1,
        "Phantom Nishoba",
        Zone::Battlefield,
    );
    state.objects.get_mut(nishoba).counters.plus1_plus1 = 7;
    let bolt = put(&mut state, PlayerId::P0, "Lightning Bolt", Zone::Hand);
    let hallow = put(&mut state, PlayerId::P1, "Hallow", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, bolt);
    apply_choose_target(&mut state, Target::Player(PlayerId::P1)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
    let mut ctx = ExecCtx::no_targets(hallow, PlayerId::P1);
    ctx.targets.push(Target::Object(bolt));
    ctx.target_contracts
        .push(StackTargetContractV4::capture(&state, Target::Object(bolt)));
    pf1c::execute(&Pf1cOpV1::HallowShieldV1, &ctx, &mut state);
    assert_eq!(pf1c::hallow_shield_count(&state), 1);

    let events = vec![
        ProposedEvent::damage(bolt, Target::Player(PlayerId::P1), 1),
        ProposedEvent::damage(ring, Target::Object(nishoba), 1),
        ProposedEvent::zone_change(ring, Zone::Graveyard),
    ];
    assert!(pf1c::batch_has_covered_damage(&state, &events));
    let apply = |world: &mut GameState| event::try_propose_and_commit_batch(world, events.clone());
    let mut control = state.clone();
    apply(&mut control).unwrap();
    assert_eq!(control.objects.get(nishoba).counters.plus1_plus1, 6);
    assert!(control
        .eternal_v1
        .as_ref()
        .unwrap()
        .p2c
        .nishoba_batch
        .is_none());
    assert_eq!(control.players[1].life, state.players[1].life + 1);

    let (_, (stopped, charge)) = around_receipt(
        &state,
        apply,
        |event| matches!(event, CommittedEvent::ZoneChange { object, from: Zone::Battlefield, to: Zone::Graveyard, .. } if *object == ring),
    );
    assert!(charge.is_err());
    let batch = stopped
        .eternal_v1
        .as_ref()
        .unwrap()
        .p2c
        .nishoba_batch
        .as_ref()
        .unwrap();
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].object, nishoba);
    assert_eq!(stopped.players[1].life, state.players[1].life);
}

#[test]
fn pest_infestation_stops_at_bombardment_departure_before_tokens() {
    let (state, bombardment) = bombardment_fixture();
    assert_pest_boundary(state, bombardment, |event| {
        matches!(event, CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
            if damage_source.source.source == bombardment)
    });
}

#[test]
fn pest_infestation_stops_at_innocence_departure_before_tokens() {
    let mut state = world();
    let innocence = put(
        &mut state,
        PlayerId::P1,
        "Enduring Innocence",
        Zone::Battlefield,
    );
    assert_pest_boundary(state, innocence, |event| {
        matches!(event, CommittedEvent::WasCreatureBeforeLeavingBattlefield { object, .. }
            if *object == innocence)
    });
}

/// Casts Pest Infestation through the driver with `targets` chosen in order
/// and X equal to their number, and returns with the spell on the stack.
///
/// With an empty stack the cast is the driver's `CastSpell` answer. Above
/// Goblin Bombardment's waiting ability the sorcery is not castable, so that
/// fixture starts the cast with `begin_cast` (Sol's probe: the departure of
/// a source whose ability waits below the resolving spell; the driver then
/// issues and checks every later answer).
fn cast_pest_infestation(state: &mut GameState, spell: ObjectId, targets: &[ObjectId]) {
    if state.stack.is_empty() {
        issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    } else {
        begin_cast(state, PlayerId::P0, spell);
    }
    let mut picked = 0;
    for _ in 0..16 {
        // The driver finishes the cast once its last choice is answered.
        let decision = advance_until_decision(state);
        if state.engine.pending_cast.is_none() {
            let item = state.stack.last().expect("the cast finished");
            assert_eq!(item.source, spell);
            assert_eq!(usize::from(item.v4.x_value), targets.len());
            return;
        }
        let action = match &decision {
            Decision::ChooseTargets { legal_targets, .. } if picked < targets.len() => {
                let target = Target::Object(targets[picked]);
                assert!(legal_targets.contains(&target), "{decision:?}");
                picked += 1;
                Action::ChooseTarget(target)
            }
            Decision::ChooseTargets {
                can_finish: true, ..
            } => Action::FinishEffectSelection,
            // Option i announces X = minimum + i, and the minimum is the
            // number of chosen targets: option 0 is X equal to it.
            Decision::ChooseEffectOption { source, .. } if *source == spell => {
                Action::ChooseEffectOption(0)
            }
            _ => panic!(
                "unexpected decision casting Pest Infestation after {picked} targets: {decision:?}"
            ),
        };
        step(state, action).unwrap();
    }
    panic!("Pest Infestation's cast did not finish");
}

fn assert_pest_boundary(
    mut state: GameState,
    object: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) {
    let pest = put(&mut state, PlayerId::P0, "Pest Infestation", Zone::Hand);
    assert_ne!(pest, ObjectId(0));
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    cast_pest_infestation(&mut state, pest, &[object]);
    let pest_token = card_def::card_id_by_name("Pest Token").unwrap();
    let tokens = |state: &GameState| {
        state
            .objects
            .iter()
            .filter(|(_, object)| object.zone == Zone::Battlefield && object.card_def == pest_token)
            .count()
    };
    let mut control = state.clone();
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Complete
    );
    assert_eq!(tokens(&control), 2);
    late_writes_v1::take();
    let ((_, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, receipt);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(object).zone, Zone::Battlefield);
    assert_eq!(tokens(&crossed), 0);
    assert!(!late_writes_v1::take().contains(&"Pest Infestation token setup"));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, pest))
    );
}

fn assert_get_lost_boundary(
    mut state: GameState,
    object: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let get_lost = put(&mut state, PlayerId::P0, "Get Lost", Zone::Hand);
    assert_ne!(get_lost, ObjectId(0));
    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    begin_cast(&mut state, PlayerId::P0, get_lost);
    apply_choose_target(&mut state, Target::Object(object)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();

    let maps = |state: &GameState| {
        state
            .objects
            .iter()
            .filter(|(_, object)| object.zone == Zone::Battlefield && object.name == "Map Token")
            .count()
    };
    let mut control = state.clone();
    assert_eq!(
        resolve_top_of_stack(&mut control),
        ResolutionProgress::Complete
    );
    assert_eq!(maps(&control), 2);

    late_writes_v1::take();
    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, receipt);
    assert_eq!(below.objects.get(object).zone, Zone::Graveyard);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(object).zone, Zone::Battlefield);
    assert_eq!(maps(&crossed), 0);
    assert!(!late_writes_v1::take().contains(&"Get Lost token setup"));
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, get_lost))
    );
    assert_eq!(
        crossed.objects.get(object).zone_change_count,
        state.objects.get(object).zone_change_count
    );
    (below, crossed)
}
