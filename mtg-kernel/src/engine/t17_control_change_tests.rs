use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::receipt_tests_v1::around_receipt;

#[test]
fn coveted_jewel_control_receipt_stops_before_attempting_untap() {
    let attacker = PlayerId::P1;
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries_with_graveyard_order_v1(
        &[island; 4],
        &[island; 4],
        crate::rl::card_name,
        17,
        attacker,
    );
    let jewel = put(&mut state, PlayerId::P0, "Coveted Jewel", Zone::Battlefield);
    let elf = put(&mut state, attacker, "Llanowar Elves", Zone::Battlefield);
    state.objects.get_mut(jewel).tapped = true;
    state.objects.get_mut(jewel).counters.stun = 1;
    state.step = Step::DeclareAttackers;
    apply_declare_attackers(&mut state, vec![elf]).unwrap();
    state.step = Step::DeclareBlockers;
    apply_declare_blockers(&mut state, Vec::new()).unwrap();
    assert!(drain_pending_triggers_or_decide(&mut state).is_none());
    assert_eq!(state.stack.last().unwrap().source, jewel);

    let ((below, _), (crossed, stopped)) = around_receipt(&state, resolve_top_of_stack, |event| {
        matches!(event, CommittedEvent::OrderedGraveyardControlGainedV1 { permanent, .. }
                if permanent.object == jewel)
    });
    assert_eq!(below.objects.get(jewel).counters.stun, 0);
    assert_eq!(stopped, ResolutionProgress::Suspended);
    assert_eq!(crossed.objects.get(jewel).controller, attacker);
    assert_eq!(crossed.objects.get(jewel).counters.stun, 1);
    assert!(crossed.objects.get(jewel).tapped);
    assert_eq!(
        crossed.engine.halted,
        Some((UnsupportedMechanic::StepBoundExceeded, jewel))
    );
}
