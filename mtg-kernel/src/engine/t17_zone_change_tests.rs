use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{late_writes_v1, receipt_tests_v1::around_receipt};

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

#[test]
fn elk_departure_marker_stops_before_moving_the_permanent() {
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

    assert_get_lost_boundary(state, permanent, |event| {
        matches!(event, CommittedEvent::PrintedAbilitiesRemovedBeforeZoneChange { object, .. }
            if *object == permanent)
    });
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

    assert_get_lost_boundary(state, bombardment, |event| {
        matches!(event, CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
            if damage_source.source.source == bombardment)
    });
}

fn assert_get_lost_boundary(
    mut state: GameState,
    object: ObjectId,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let get_lost = put(&mut state, PlayerId::P0, "Get Lost", Zone::Hand);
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
