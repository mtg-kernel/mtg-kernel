use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state.active_player = PlayerId::P0;
    state.priority_player = PlayerId::P0;
    state
}

#[test]
fn welder_publication_stops_before_priority_writes() {
    let mut state = world();
    let welder = put(&mut state, PlayerId::P0, "Goblin Welder", Zone::Battlefield);
    let rock = put(&mut state, PlayerId::P1, "Mind Stone", Zone::Battlefield);
    let donor = put(&mut state, PlayerId::P1, "Sol Ring", Zone::Graveyard);
    begin_activation(&mut state, PlayerId::P0, welder, 0);
    apply_choose_target(&mut state, Target::Object(rock)).unwrap();
    apply_choose_target(&mut state, Target::Object(donor)).unwrap();
    state.engine.priority_passes = [true, false];

    let ((_, ()), (crossed, ())) = around_receipt(&state, finalize_activation, |event| {
        matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
            if publication.source.source == welder)
    });
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(crossed.stack.last().unwrap().source, welder);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, welder))
    );
}

#[test]
fn oath_publication_stops_before_placing_waiting_triggers() {
    let mut state = world();
    state.step = Step::Upkeep;
    let oath = put(
        &mut state,
        PlayerId::P0,
        "Oath of Druids",
        Zone::Battlefield,
    );
    put(
        &mut state,
        PlayerId::P1,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    let upkeep = CommittedEvent::UpkeepBegan {
        player: PlayerId::P0,
    };
    state.engine.event_history.push(upkeep.clone()).unwrap();
    state.engine.event_log.push(upkeep);
    collect_and_queue_triggers(&mut state);
    assert_eq!(state.engine.pending_triggers.len(), 1);
    state.engine.priority_passes = [true, false];

    let ((below, _), (crossed, halt)) =
        around_receipt(&state, drain_pending_triggers_or_decide, |event| {
            matches!(event, CommittedEvent::CopyProducerAbilityPublishedV1 { publication }
                if publication.source.source == oath)
        });
    assert_eq!(below.engine.priority_passes, [false, false]);
    assert_eq!(crossed.engine.priority_passes, [true, false]);
    assert_eq!(
        halt,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: oath,
        })
    );
}

#[test]
fn spider_man_copy_receipt_stops_before_the_reflexive_trigger() {
    let mut state = world();
    put(&mut state, PlayerId::P1, "Llanowar Elves", Zone::Graveyard);
    let spider = put(&mut state, PlayerId::P0, "Superior Spider-Man", Zone::Hand);
    assert_ne!(spider, ObjectId(0));
    event::try_propose_and_commit(
        &mut state,
        ProposedEvent::zone_change(spider, Zone::Battlefield),
    )
    .unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::ChooseEffectOption { source, .. } if source == spider)
    );

    let ((below, continued), (crossed, stopped)) = around_receipt(
        &state,
        |state| step(state, Action::ChooseEffectOption(1)),
        |event| matches!(event, CommittedEvent::CopyEntryProvenanceV1 { .. }),
    );
    continued.unwrap();
    stopped.unwrap();
    assert!(below
        .engine
        .pending_triggers
        .iter()
        .any(|trigger| trigger.source == spider));
    assert_eq!(
        crossed.engine.pending_triggers,
        state.engine.pending_triggers
    );
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, spider))
    );
}
