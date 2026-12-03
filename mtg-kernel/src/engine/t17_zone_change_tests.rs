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

fn assert_pest_boundary(
    mut state: GameState,
    object: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) {
    let pest = put(&mut state, PlayerId::P0, "Pest Infestation", Zone::Hand);
    assert_ne!(pest, ObjectId(0));
    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 2;
    begin_cast(&mut state, PlayerId::P0, pest);
    apply_pending_cast_effect_option(&mut state, 1).unwrap();
    apply_choose_target(&mut state, Target::Object(object)).unwrap();
    finalize_cast(&mut state, Vec::new()).unwrap();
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
