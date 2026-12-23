//! The proof that replaces a repeated power and toughness check
//! ([`BattlefieldPtCheckedV1`]). Test builds also run every replaced repeat,
//! so each driver test compares it with the full check.

use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};

fn world_with_creature() -> (GameState, ObjectId) {
    let mut state = ready_state();
    for seat in [PlayerId::P0, PlayerId::P1] {
        for _ in 0..4 {
            put(&mut state, seat, "Island", Zone::Library);
        }
        put(&mut state, seat, "Island", Zone::Hand);
    }
    let creature = put(
        &mut state,
        PlayerId::P0,
        "Llanowar Elves",
        Zone::Battlefield,
    );
    (state, creature)
}

fn refused(source: ObjectId) -> Decision {
    Decision::Halted {
        mechanic: UnsupportedMechanic::InvalidEffectContinuation,
        source,
    }
}

#[test]
#[should_panic(expected = "a skipped power and toughness check would have failed")]
fn a_proof_used_after_a_change_of_the_state_fails() {
    let (mut state, creature) = world_with_creature();
    let checked = check_battlefield_pt_v1(&state).expect("valid creature");
    state.objects.get_mut(creature).counters.plus1_plus1 = i32::MAX;
    checked.use_up(&state);
}

#[test]
fn an_advance_and_a_step_each_leave_repeats_out() {
    let (mut state, creature) = world_with_creature();
    let skipped = PT_REPEATS_SKIPPED.get();
    let decision = advance_until_decision(&mut state);
    assert!(matches!(decision, Decision::CastSpellOrPass { .. }));
    let after_advance = PT_REPEATS_SKIPPED.get();
    assert!(after_advance > skipped);
    step(&mut state, Action::Pass).unwrap();
    assert!(PT_REPEATS_SKIPPED.get() > after_advance);

    // Each call makes its own first check: a change between two calls is
    // refused at that check, with the same source as ever.
    state.objects.get_mut(creature).counters.plus1_plus1 = i32::MAX;
    assert_eq!(advance_until_decision(&mut state), refused(creature));
}

#[test]
fn a_halted_state_keeps_its_own_halt_with_a_proof() {
    let (mut state, _) = world_with_creature();
    let checked = check_battlefield_pt_v1(&state).ok();
    let source = ObjectId(1);
    state.engine.halted = Some((UnsupportedMechanic::InvalidEffectContinuation, source));
    assert_eq!(
        advance_without_linked_aura_checked_v1(&mut state, checked),
        refused(source)
    );
}
