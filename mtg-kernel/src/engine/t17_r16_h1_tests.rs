use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    receipt_tests_v1::{scoped_watch_move, start_at, MOVE_CHARGE},
    steps_since_decision_v1, STEP_BOUND_V1,
};

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state =
        GameState::new_from_libraries(&[island; 16], &[island; 16], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn discard_at(
    origin: &GameState,
    starting_steps: u64,
    cards: &[ObjectId],
    moved: ObjectId,
    from: Zone,
) -> (GameState, (u64, bool)) {
    let mut state = origin.clone();
    start_at(&mut state, starting_steps);
    let _watch = scoped_watch_move(moved, from, Zone::Graveyard);
    step(&mut state, Action::Discard(cards.to_vec())).unwrap();
    let charge = MOVE_CHARGE.get().expect("the watched move committed");
    (state, charge)
}

fn assert_bound_halt(state: &mut GameState, source: ObjectId, point: &str) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1, "{point}");
    assert_eq!(
        advance_until_decision(state),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        },
        "{point}"
    );
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn psychic_frog_discard_and_sba_crossings_name_the_activation_source() {
    let mut state = world();
    let frog = put(&mut state, PlayerId::P0, "Psychic Frog", Zone::Battlefield);
    let card = put(&mut state, PlayerId::P0, "Island", Zone::Hand);
    put(&mut state, PlayerId::P0, "Swamp", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(frog, 0)).unwrap();
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::Discard { count: 1, choices, .. } if choices.contains(&card)
    ));
    assert!(state.stack.is_empty());

    let run = |starting_steps| discard_at(&state, starting_steps, &[card], card, Zone::Hand);
    let (_, (discard_step, pilot_crossed)) = run(0);
    assert!(!pilot_crossed);

    let (mut crossed, charge) = run(STEP_BOUND_V1 + 1 - discard_step);
    assert_eq!(charge, (STEP_BOUND_V1 + 1, true));
    assert!(crossed.stack.is_empty());
    assert_bound_halt(&mut crossed, frog, "discard receipt");

    // Frog has only the discard cost, so the first SBA sweep is the next charge.
    let (mut crossed, charge) = run(STEP_BOUND_V1 - discard_step);
    assert_eq!(charge, (STEP_BOUND_V1, false));
    assert!(crossed.stack.is_empty());
    assert!(crossed.engine.pending_activation.is_some());
    assert_bound_halt(&mut crossed, frog, "activation SBA sweep");

    let (fit, charge) = run(STEP_BOUND_V1 - discard_step - 1);
    assert_eq!(charge, (STEP_BOUND_V1 - 1, false));
    assert_eq!(fit.stack.last().map(|item| item.source), Some(frog));
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn faithless_looting_departure_crossing_names_the_resolving_spell() {
    let (state, looting, choices) = faithless_looting_discard();

    let run =
        |starting_steps| discard_at(&state, starting_steps, &choices[..2], looting, Zone::Stack);
    let (_, (departure_step, pilot_crossed)) = run(0);
    assert!(!pilot_crossed);

    let (_, charge) = run(STEP_BOUND_V1 - departure_step);
    assert_eq!(charge, (STEP_BOUND_V1, false));

    let (mut crossed, charge) = run(STEP_BOUND_V1 + 1 - departure_step);
    assert_eq!(charge, (STEP_BOUND_V1 + 1, true));
    assert!(crossed.stack.is_empty());
    assert_eq!(crossed.objects.get(looting).zone, Zone::Graveyard);
    assert_bound_halt(&mut crossed, looting, "spell departure receipt");
}

/// The trigger checkpoint after Faithless Looting's departure still belongs
/// to the spell: with the departure at 65,536, its first SBA sweep is the
/// crossing, and the halt names Looting, not a fallback source.
#[cfg(feature = "eternal-fixtures")]
#[test]
fn faithless_looting_post_departure_checkpoint_names_the_resolving_spell() {
    let (state, looting, choices) = faithless_looting_discard();
    let run =
        |starting_steps| discard_at(&state, starting_steps, &choices[..2], looting, Zone::Stack);
    let (_, (departure_step, _)) = run(0);
    let (mut crossed, charge) = run(STEP_BOUND_V1 - departure_step);
    assert_eq!(charge, (STEP_BOUND_V1, false));
    assert!(crossed.stack.is_empty());
    assert_eq!(crossed.objects.get(looting).zone, Zone::Graveyard);
    assert_bound_halt(&mut crossed, looting, "post-departure checkpoint");
}

#[cfg(feature = "eternal-fixtures")]
fn faithless_looting_discard() -> (GameState, ObjectId, Vec<ObjectId>) {
    let mut state = world();
    let looting = put(&mut state, PlayerId::P0, "Faithless Looting", Zone::Hand);
    put(&mut state, PlayerId::P0, "Mountain", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    issue_and_step_for_test(&mut state, Action::CastSpell(looting)).unwrap();
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    let Decision::Discard {
        count: 2, choices, ..
    } = advance_until_decision(&mut state)
    else {
        panic!("Faithless Looting must offer a discard choice");
    };
    assert!(matches!(
        state.engine.pending_discard.as_ref().map(|pending| &pending.resume),
        Some(DiscardResume::FinishSpellResolution { source, to_zone: Zone::Graveyard })
            if *source == looting
    ));
    assert_eq!(state.stack.last().map(|item| item.source), Some(looting));
    (state, looting, choices)
}
