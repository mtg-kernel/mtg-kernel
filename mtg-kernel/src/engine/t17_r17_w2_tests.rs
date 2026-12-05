use super::*;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{scoped_watch_move, MOVE_CHARGE},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn resumed_discard(name: &str, count: u32) -> (GameState, ObjectId, Vec<ObjectId>) {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries(&[], &[island; 16], crate::rl::card_name, 17);
    state.turn = 8;
    state.step = Step::Main1;

    // With an empty library, each draw offers a choice between Jace and
    // Hullbreacher. Both replacements can be answered without a miracle pause.
    let jace = put(
        &mut state,
        P0,
        "Jace, Wielder of Mysteries",
        Zone::Battlefield,
    );
    crate::planeswalker_v1::add_loyalty_counters(&mut state, jace, 4);
    put(&mut state, P1, "Hullbreacher", Zone::Battlefield);
    let spell = put(&mut state, P0, name, Zone::Hand);
    let mountain = put(&mut state, P0, "Mountain", Zone::Hand);
    let swamp = put(&mut state, P0, "Swamp", Zone::Hand);
    put(&mut state, P0, "Island", Zone::Hand);
    state.players[0].mana_pool[ManaColor::R.pool_index()] = 1;
    if name == "Traumatic Critique" {
        state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
        state.players[0].mana_pool[ManaColor::C.pool_index()] = 1;
    }
    issue_and_step_for_test(&mut state, Action::CastSpell(spell)).unwrap();
    if name == "Traumatic Critique" {
        // Pay X = 1 and target the opponent. The damage leaf precedes the draws.
        for _ in 0..2 {
            let decision = advance_until_decision(&mut state);
            let action = match decision {
                Decision::ChooseEffectOption { source, .. } if source == spell => {
                    Action::ChooseEffectOption(1)
                }
                Decision::ChooseTargets { .. } => Action::ChooseTarget(Target::Player(P1)),
                other => panic!("unexpected Critique cast decision: {other:?}"),
            };
            step(&mut state, action).unwrap();
        }
    }
    for _ in 0..2 {
        issue_and_step_for_test(&mut state, Action::Pass).unwrap();
    }
    for _ in 0..2 {
        let decision = advance_until_decision(&mut state);
        assert!(matches!(
            decision,
            Decision::ChooseEffectTargets {
                player: P0, source, can_finish: true, legal_targets, ..
            } if source == spell && legal_targets == [Target::Object(jace)]
        ));
        assert_eq!(state.stack.last().map(|item| item.source), Some(spell));
        step(&mut state, Action::FinishEffectSelection).unwrap();
    }

    let selected = [mountain, swamp][..count as usize].to_vec();
    let decision = advance_until_decision(&mut state);
    assert!(matches!(
        decision,
        Decision::Discard { player: P0, count: offered, choices }
            if offered == count && selected.iter().all(|card| choices.contains(card))
    ));
    assert!(state.engine.pending_effect.is_none());
    assert!(state.engine.pending_triggers.is_empty());
    assert!(!crate::eternal_vintage_e7b_v1::dredge::deferring_captures(
        &state
    ));
    assert!(state.stack.is_empty());
    assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
    assert_eq!(state.players[0].draws_this_turn, 0);
    assert_eq!(
        state.players[1]
            .battlefield
            .iter()
            .filter(|&&object| state.objects.get(object).v4.is_token)
            .count(),
        2,
    );
    if name == "Traumatic Critique" {
        assert_eq!(state.players[1].life, crate::state::STARTING_LIFE - 1);
    }
    (state, spell, selected)
}

fn discard_at(
    paused: &GameState,
    cards: &[ObjectId],
    watched: ObjectId,
    steps: u64,
) -> (GameState, (u64, bool)) {
    let mut state = paused.clone();
    let mut budget = state.engine.event_history.step_budget_v1();
    budget.steps = steps;
    state.engine.event_history.set_step_budget_v1(budget);
    late_charges_v1::take();
    late_writes_v1::take();
    let _watch = scoped_watch_move(watched, Zone::Hand, Zone::Graveyard);
    step(&mut state, Action::Discard(cards.to_vec())).unwrap();
    let charge = MOVE_CHARGE.get().expect("the selected discard committed");
    (state, charge)
}

fn assert_halt(state: &mut GameState, source: ObjectId) {
    assert_eq!(steps_since_decision_v1(state), STEP_BOUND_V1 + 1);
    assert!(late_charges_v1::take().is_empty());
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(
        advance_until_decision(state),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source,
        }
    );
}

fn discard_receipt_boundary(name: &str, count: u32) {
    let (paused, spell, cards) = resumed_discard(name, count);
    let watched = cards[0];
    let run = |steps| discard_at(&paused, &cards, watched, steps);
    let (_, (move_step, pilot_crossed)) = run(0);
    assert!(!pilot_crossed);

    let (_, fit) = run(STEP_BOUND_V1 - move_step);
    assert_eq!(fit, (STEP_BOUND_V1, false));

    let (mut crossed, charge) = run(STEP_BOUND_V1 + 1 - move_step);
    assert_eq!(charge, (STEP_BOUND_V1 + 1, true));
    assert!(matches!(
        crossed.engine.event_history.last(),
        Some(CommittedEvent::ZoneChange { object, from: Zone::Hand, to: Zone::Graveyard, .. })
            if *object == watched
    ));
    assert_halt(&mut crossed, spell);
}

fn discard_checkpoint_boundary(name: &str, count: u32) {
    let (paused, spell, cards) = resumed_discard(name, count);
    let watched = *cards.last().unwrap();
    let run = |steps| discard_at(&paused, &cards, watched, steps);
    let (pilot, (move_step, pilot_crossed)) = run(0);
    assert!(!pilot_crossed);
    // On this board the checkpoint is a single SBA pass after the discard.
    let cost = steps_since_decision_v1(&pilot);
    assert_eq!(cost, move_step + 1);

    let (fit, charge) = run(STEP_BOUND_V1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1 - 1, false));
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);

    let (mut crossed, charge) = run(STEP_BOUND_V1 + 1 - cost);
    assert_eq!(charge, (STEP_BOUND_V1, false));
    let site = late_charges_v1::crossing_site().expect("the SBA pass charged a step");
    assert!(site.contains("step_bound_v1.rs:"), "crossing at {site}");
    assert_eq!(crossed.engine.event_history, fit.engine.event_history);
    assert_halt(&mut crossed, spell);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn faithless_looting_resumed_discard_receipt_names_the_spell() {
    discard_receipt_boundary("Faithless Looting", 2);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn faithless_looting_resumed_discard_checkpoint_names_the_spell() {
    discard_checkpoint_boundary("Faithless Looting", 2);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn traumatic_critique_resumed_discard_receipt_names_the_spell() {
    discard_receipt_boundary("Traumatic Critique", 1);
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn traumatic_critique_resumed_discard_checkpoint_names_the_spell() {
    discard_checkpoint_boundary("Traumatic Critique", 1);
}
