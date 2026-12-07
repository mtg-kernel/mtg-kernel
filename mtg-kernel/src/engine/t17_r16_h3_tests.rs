use super::*;
use crate::engine::t17_r12_open_sites_tests::at_bound;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_writes_v1, receipt_tests_v1::start_at, steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;

fn world() -> GameState {
    let island = card_def::card_id_by_name("Island").unwrap();
    let mut state = GameState::new_from_libraries(&[island], &[island], crate::rl::card_name, 17);
    state.step = Step::Main1;
    state
}

fn expect_entry_choice(state: &mut GameState, entering: ObjectId) {
    assert_eq!(
        advance_until_decision(state),
        Decision::ChooseEffectOption {
            player: P0,
            source: entering,
            option_count: 2,
        }
    );
    assert!(state.stack.is_empty());
}

fn choose_entry_option(state: &mut GameState) {
    step(state, Action::ChooseEffectOption(1)).unwrap();
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn steam_vents_entry_crossings_name_the_land() {
    let mut state = world();
    let land = put(&mut state, P0, "Steam Vents", Zone::Hand);
    issue_and_step_for_test(&mut state, Action::PlayLand(land)).unwrap();
    expect_entry_choice(&mut state, land);

    let life_after_payment = state.players[P0.index()].life - 2;
    let ((fit, ()), _) = at_bound(&state, land, choose_entry_option, |event| {
        matches!(
            event,
            CommittedEvent::LifeLoss {
                player: P0,
                amount: 2
            }
        )
    });
    assert_eq!(fit.players[P0.index()].life, life_after_payment);
    assert!(!fit.objects.get(land).tapped);

    // Let the payment fit so the trigger checkpoint's SBA pass crosses.
    start_at(&mut state, STEP_BOUND_V1 - 1);
    late_writes_v1::take();
    choose_entry_option(&mut state);
    assert_eq!(steps_since_decision_v1(&state), STEP_BOUND_V1 + 1);
    assert_eq!(state.players[P0.index()].life, life_after_payment);
    assert!(state.engine.event_log.is_empty());
    assert!(late_writes_v1::take().is_empty());
    assert_eq!(
        advance_until_decision(&mut state),
        Decision::Halted {
            mechanic: UnsupportedMechanic::StepBoundExceeded,
            source: land,
        }
    );
}

fn pass_on_stack_item(state: &mut GameState, source: ObjectId) {
    for _ in 0..2 {
        assert!(matches!(
            advance_until_decision(state),
            Decision::CastSpellOrPass { .. }
        ));
        assert_eq!(state.stack.last().map(|item| item.source), Some(source));
        step(state, Action::Pass).unwrap();
    }
}

#[cfg(feature = "eternal-fixtures")]
#[test]
fn phantasmal_image_saga_chapter_crossing_names_the_copy() {
    let mut state = world();
    let saga = put(&mut state, P0, "Urza's Saga", Zone::Hand);
    let nissa = put(
        &mut state,
        P0,
        "Nissa, Who Shakes the World",
        Zone::Battlefield,
    );
    let image = put(&mut state, P0, "Phantasmal Image", Zone::Hand);
    crate::planeswalker_v1::add_loyalty_counters(&mut state, nissa, 5);

    issue_and_step_for_test(&mut state, Action::PlayLand(saga)).unwrap();
    pass_on_stack_item(&mut state, saga);
    issue_and_step_for_test(&mut state, Action::ActivateAbility(nissa, 0)).unwrap();
    issue_and_step_for_test(&mut state, Action::ChooseEffectTarget(Target::Object(saga))).unwrap();
    pass_on_stack_item(&mut state, nissa);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { .. }
    ));
    assert!(object_has_type(&state, saga, CardType::Creature));

    state.players[P0.index()].mana_pool[ManaColor::U.pool_index()] = 2;
    issue_and_step_for_test(&mut state, Action::CastSpell(image)).unwrap();
    pass_on_stack_item(&mut state, image);
    expect_entry_choice(&mut state, image);

    let ((fit, ()), _) = at_bound(
        &state,
        image,
        choose_entry_option,
        |event| matches!(event, CommittedEvent::SagaChapter { source, chapter: 1, .. } if *source == image),
    );
    assert_eq!(
        fit.objects.get(image).card_def,
        fit.objects.get(saga).card_def
    );
    assert_eq!(fit.objects.get(image).counters.lore, 1);
}
