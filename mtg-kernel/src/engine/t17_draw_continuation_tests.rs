use super::*;
use crate::effect::{EffectFrame, EffectTargetSelectionPurpose, PendingEffectChoice};
use crate::eternal_cards_v1::e3::E3ChoiceKindV1;
use crate::eternal_cards_v1::owned_draws_v1::JournalV1;
use crate::eternal_vintage_e7b_v1::E7bChoiceV1;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

fn world() -> GameState {
    let mut state = GameState::new_from_libraries(&[], &[], crate::rl::card_name, 17);
    state.step = Step::Main1;
    put(&mut state, PlayerId::P1, "Island", Zone::Library);
    state
}

fn cast(state: &mut GameState, spell: ObjectId, color: ManaColor, generic: u8) {
    state.players[0].mana_pool[color.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = generic;
    begin_cast(state, PlayerId::P0, spell);
    finalize_cast(state, Vec::new()).unwrap();
}

fn answer_jace_choice(state: &mut GameState, choose_jace: bool) {
    let pending = state
        .engine
        .pending_effect
        .as_ref()
        .expect("draw is suspended");
    let Some(PendingEffectChoice::SelectTargets {
        purpose: EffectTargetSelectionPurpose::EternalV1 { choice },
        ..
    }) = pending.choice.as_ref()
    else {
        panic!("draw is waiting for its replacement choice");
    };
    assert!(matches!(
        choice.kind,
        E3ChoiceKindV1::E7bV1(E7bChoiceV1::JaceOrHullbreacherV1)
    ));
    if choose_jace {
        let target = choice.candidates[0];
        effect::choose_resumable_target(state, target).unwrap();
    } else {
        effect::finish_resumable_target_selection(state).unwrap();
    }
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
fn brainstorm_miracle_receipt_stops_before_staging_its_remainder() {
    let mut state = world();
    let brain = put(&mut state, PlayerId::P0, "Brainstorm", Zone::Hand);
    assert_ne!(brain, ObjectId(0));
    let fanatic = put(
        &mut state,
        PlayerId::P0,
        "Metamorphosis Fanatic",
        Zone::Library,
    );
    cast(&mut state, brain, ManaColor::U, 0);

    crate::step_bound_v1::late_writes_v1::take();
    let ((below, continued), (crossed, stopped)) =
        around_receipt(&state, resolve_top_of_stack, |event| {
            matches!(event, CommittedEvent::MiracleDrawSuspendedV1 { drawn, remaining: 2, .. }
                if drawn.object == fanatic)
        });
    assert_eq!(continued, ResolutionProgress::Suspended);
    assert!(matches!(
        below.engine.pending_effect.unwrap().frames.last(),
        Some(EffectFrame::MiracleDrawRemainderV1 { remaining: 2, .. })
    ));
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert!(!crate::step_bound_v1::late_writes_v1::take().contains(&"miracle remainder frame"));
    assert_eq!(crossed.objects.get(fanatic).zone, Zone::Hand);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, brain))
    );
}

#[test]
fn frog_owned_draw_start_stops_before_progress_and_choice() {
    let (state, frog) = frog_trigger();

    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
                if matches!(journal.as_ref(), JournalV1::Started(_)))
    });
    assert!(below.eternal_owned_draw_progress_v1.is_some());
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert!(crossed.eternal_owned_draw_progress_v1.is_none());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, frog))
    );
}

#[test]
fn frog_owned_draw_completion_keeps_progress_when_its_receipt_crosses() {
    let (mut state, frog) = frog_trigger();
    assert_eq!(
        resolve_top_of_stack(&mut state),
        ResolutionProgress::Suspended
    );
    answer_jace_choice(&mut state, false);
    let initial_progress = state.eternal_owned_draw_progress_v1.expect("started draw");
    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::Completed { ordinal: 0, .. }))
        });
    assert!(below.eternal_owned_draw_progress_v1.is_none());
    assert_eq!(
        crossed.eternal_owned_draw_progress_v1,
        Some(initial_progress)
    );
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: frog
        })
    );
}

fn frog_trigger() -> (GameState, ObjectId) {
    let mut state = replacement_world();
    let frog = put(&mut state, PlayerId::P0, "Psychic Frog", Zone::Battlefield);
    assert_ne!(frog, ObjectId(0));
    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![frog]).unwrap();
    state.step = Step::CombatDamage;
    deal_combat_damage(&mut state);
    collect_and_queue_triggers(&mut state);
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(state.stack.last().unwrap().source, frog);
    (state, frog)
}

#[test]
fn fear_draw_answer_receipt_stops_before_jace_draw_commit() {
    let mut state = replacement_world();
    let fear = put(&mut state, PlayerId::P0, "Fear of Missing Out", Zone::Hand);
    let discard = put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    put(&mut state, PlayerId::P0, "Island", Zone::Hand);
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
    answer_jace_choice(&mut state, true);

    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::ResolutionDrawChoiceAnsweredV1 { .. })
        });
    assert!(below.players[1].has_lost);
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: fear
        })
    );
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
    answer_jace_choice(&mut state, false);

    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::ResolutionDrawChoiceOfferedV1 { .. })
        });
    let attempted = |state: &GameState| {
        state.engine.event_history.iter().any(|event| {
            matches!(event,
        CommittedEvent::EternalOwnedDrawV1 { journal }
            if matches!(journal.as_ref(), JournalV1::DrawAttemptV1 { .. }))
        })
    };
    assert!(attempted(&below));
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: brainstorm
        })
    );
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

    let ((below, _), (crossed, stopped)) =
        around_receipt(&state, resume_owned_pending_effect, |event| {
            matches!(event, CommittedEvent::ResolutionDiscardWaitsV1 { .. })
        });
    assert!(below.engine.pending_discard.is_some());
    assert!(crossed.engine.pending_discard.is_none());
    assert!(crossed.engine.pending_effect.is_none());
    assert!(crossed.stack.is_empty());
    assert_eq!(
        stopped,
        Some(Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: copter
        })
    );
}
