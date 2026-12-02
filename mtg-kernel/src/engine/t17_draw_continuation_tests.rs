use super::*;
use crate::effect::{EffectContinuation, EffectTargetSelectionPurpose, PendingEffectChoice};
use crate::eternal_cards_v1::e3::{E3ChoiceKindV1, E3ChoiceV1};
use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
use crate::eternal_vintage_e7b_v1::{dredge, E7bChoiceV1};
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn cast(state: &mut GameState, spell: ObjectId, color: ManaColor, generic: u8) {
    state.players[0].mana_pool[color.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
    begin_cast(state, PlayerId::P0, spell);
    finalize_cast(state, Vec::new()).unwrap();
}

fn jace_choice(state: &mut GameState) -> (EffectContinuation, E3ChoiceV1) {
    let mut pending = state
        .engine
        .pending_effect
        .take()
        .expect("draw is suspended");
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.take()
    else {
        panic!("draw is waiting for its replacement choice");
    };
    assert!(matches!(
        choice.kind,
        E3ChoiceKindV1::E7bV1(E7bChoiceV1::JaceOrHullbreacherV1)
    ));
    (pending, *choice)
}

fn replacement_world() -> GameState {
    let mut state = world();
    put(
        &mut state,
        PlayerId::P0,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    put(&mut state, PlayerId::P1, "Hullbreacher", Zone::Battlefield);
    state
}

#[test]
fn fear_draw_answer_receipt_stops_before_jace_draw_commit() {
    let mut state = replacement_world();
    let fear = put(&mut state, PlayerId::P0, "Fear of Missing Out", Zone::Hand);
    let discard = put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    cast(&mut state, fear, ManaColor::R, 1);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );
    collect_and_queue_triggers(&mut state);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    issue_and_step_for_test(&mut state, Action::Discard(vec![discard])).unwrap();
    let (pending, choice) = jace_choice(&mut state);

    let ((below, _), (crossed, stopped)) = around_receipt(
        &state,
        |state| {
            dredge::finish_jace_or_hullbreacher(
                state,
                &mut pending.clone(),
                &choice,
                choice.bindings.first().copied(),
            )
        },
        |event| matches!(event, CommittedEvent::ResolutionDrawChoiceAnsweredV1 { .. }),
    );
    assert!(below.players[1].has_lost);
    assert!(stopped.is_err());
    assert!(!crossed.players[1].has_lost);
}

#[test]
fn legacy_brainstorm_offer_stops_before_recording_draw_attempt() {
    let mut state = replacement_world();
    put(
        &mut state,
        PlayerId::P0,
        "Quantum Riddler",
        Zone::Battlefield,
    );
    for _ in 0..2 {
        put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    }
    let brainstorm = put(&mut state, PlayerId::P0, "Brainstorm", Zone::Hand);
    cast(&mut state, brainstorm, ManaColor::U, 0);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    // Released saves used the same offer without its generated-draw journal.
    state.engine.event_history.retain(|event| {
        !matches!(event,
        CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::GeneratedDrawV1 { .. }))
    });
    let (pending, choice) = jace_choice(&mut state);

    let ((below, _), (crossed, stopped)) = around_receipt(
        &state,
        |state| dredge::finish_jace_or_hullbreacher(state, &mut pending.clone(), &choice, None),
        |event| matches!(event, CommittedEvent::ResolutionDrawChoiceOfferedV1 { .. }),
    );
    let attempted = |state: &GameState| {
        state.engine.event_history.iter().any(|event| {
            matches!(event,
        CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::DrawAttemptV1 { .. }))
        })
    };
    assert!(attempted(&below));
    assert!(stopped.is_err());
    assert!(!attempted(&crossed));
}

#[test]
fn copter_wait_receipt_stops_before_installing_discard() {
    let mut state = world();
    let copter = put(
        &mut state,
        PlayerId::P0,
        "Smuggler's Copter",
        Zone::Battlefield,
    );
    let elf = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    let fanatic = put(
        &mut state,
        PlayerId::P0,
        "Metamorphosis Fanatic",
        Zone::Library,
    );
    begin_activation(&mut state, PlayerId::P0, copter, 0);
    choose_crew_member(&mut state, Target::Object(elf)).unwrap();
    finish_crew(&mut state).unwrap();
    finalize_activation(&mut state);
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Complete
    );

    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![copter]).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(1)).unwrap();
    assert!(
        matches!(advance_until_decision(&mut state), Decision::ChooseEffectOption { source, .. } if source == fanatic)
    );
    issue_and_step_for_test(&mut state, Action::ChooseEffectOption(0)).unwrap();

    let ((below, _), (crossed, _)) = around_receipt(&state, resume_owned_pending_effect, |event| {
        matches!(event, CommittedEvent::ResolutionDiscardWaitsV1 { .. })
    });
    assert!(below.engine.pending_discard.is_some());
    assert!(crossed.engine.pending_discard.is_none());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
}
