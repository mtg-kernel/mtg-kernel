use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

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

    assert_departure_boundary(&state, permanent, Zone::Graveyard, |event| {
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
    let (below, crossed) = assert_departure_boundary(&state, innocence, Zone::Graveyard, |event| {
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
fn bombardment_departure_capture_stops_before_exile() {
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

    assert_departure_boundary(&state, bombardment, Zone::Exile, |event| {
        matches!(event, CommittedEvent::SourceDamageBeforeLeavingV1 { damage_source }
            if damage_source.source.source == bombardment)
    });
}

fn assert_departure_boundary(
    state: &GameState,
    object: ObjectId,
    destination: Zone,
    receipt: impl Fn(&CommittedEvent) -> bool,
) -> (GameState, GameState) {
    let ((below, _), (crossed, stopped)) = around_receipt(
        state,
        |state| {
            event::try_propose_and_commit(state, ProposedEvent::zone_change(object, destination))
        },
        receipt,
    );
    assert_eq!(below.objects.get(object).zone, destination);
    assert!(stopped.is_err());
    assert_eq!(crossed.objects.get(object).zone, Zone::Battlefield);
    assert_eq!(
        crossed.objects.get(object).zone_change_count,
        state.objects.get(object).zone_change_count
    );
    (below, crossed)
}
