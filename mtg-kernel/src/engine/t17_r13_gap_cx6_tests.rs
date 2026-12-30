use super::*;
use crate::mana::ManaColor;
use crate::policy_observation_v6::tests::put;
use crate::step_bound_v1::{
    late_charges_v1, late_writes_v1,
    receipt_tests_v1::{around_receipt, start_at},
    steps_since_decision_v1, STEP_BOUND_V1,
};

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

fn cast_and_pass_priority(state: &mut GameState, spell: ObjectId, target: ObjectId) {
    issue_and_step_for_test(state, Action::CastSpell(spell)).unwrap();
    issue_and_step_for_test(state, Action::ChooseTarget(Target::Object(target))).unwrap();
    assert!(matches!(
        advance_until_decision(state),
        Decision::CastSpellOrPass { .. }
    ));
    assert_eq!(state.stack.last().unwrap().source, spell);
    for _ in 0..2 {
        issue_and_step_for_test(state, Action::Pass).unwrap();
    }
}

#[test]
fn fractured_identity_aura_exile_crossing_stops_before_the_host_setup() {
    let plains = card_def::card_id_by_name("Plains").unwrap();
    let mut state =
        GameState::new_from_libraries(&[plains; 2], &[plains; 2], crate::rl::card_name, 17);
    state.step = Step::Main1;
    let mine = put(&mut state, P0, "Jackal Pup", Zone::Battlefield);
    let theirs = put(&mut state, P1, "Jackal Pup", Zone::Battlefield);
    let rancor = put(&mut state, P0, "Rancor", Zone::Hand);
    let identity = put(&mut state, P0, "Fractured Identity", Zone::Hand);

    state.players[0].mana_pool[ManaColor::G.pool_index()] = 1;
    cast_and_pass_priority(&mut state, rancor, mine);
    assert!(matches!(
        advance_until_decision(&mut state),
        Decision::CastSpellOrPass { player: P0, .. }
    ));
    assert_eq!(state.objects.get(rancor).zone, Zone::Battlefield);
    assert_eq!(state.objects.get(mine).attachments, [rancor]);

    state.players[0].mana_pool[ManaColor::W.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::U.pool_index()] = 1;
    state.players[0].mana_pool[ManaColor::C.pool_index()] = 3;
    cast_and_pass_priority(&mut state, identity, rancor);

    let mut pilot = state.clone();
    start_at(&mut pilot, 0);
    let expected = advance_until_decision_in_driver_v1(&mut pilot);
    let cost = steps_since_decision_v1(&pilot);
    assert!((1..=128).contains(&cost));

    let mut fit = state.clone();
    start_at(&mut fit, STEP_BOUND_V1 - cost);
    let choice = advance_until_decision_in_driver_v1(&mut fit);
    assert_eq!(steps_since_decision_v1(&fit), STEP_BOUND_V1);
    assert_eq!(fit.engine.halted, None);
    assert_eq!(fit.engine.event_history, pilot.engine.event_history);
    assert_eq!(choice, expected);
    let Decision::ChooseEffectTargets {
        player,
        source,
        legal_targets,
        min_targets,
        max_targets,
        ..
    } = choice
    else {
        panic!("expected the Aura host choice, got {choice:?}");
    };
    assert_eq!(
        (player, source, min_targets, max_targets),
        (P1, identity, 1, 1)
    );
    assert_eq!(legal_targets.len(), 2);
    assert!(legal_targets.contains(&Target::Object(mine)));
    assert!(legal_targets.contains(&Target::Object(theirs)));

    let (_, (crossed, (stopped, charges, work))) = around_receipt(
        &state,
        |state| {
            late_charges_v1::take();
            late_writes_v1::take();
            let decision = advance_until_decision_in_driver_v1(state);
            (decision, late_charges_v1::take(), late_writes_v1::take())
        },
        |event| {
            matches!(event, CommittedEvent::ZoneChange {
                object, from: Zone::Battlefield, to: Zone::Exile, ..
            } if *object == rancor)
        },
    );
    assert!(charges.is_empty(), "{charges:?}");
    assert!(
        !work.contains(&"Fractured Identity Aura host setup"),
        "{work:?}"
    );
    let mechanic = UnsupportedMechanic::StepBoundExceeded;
    assert_eq!(crossed.engine.halted, Some((mechanic, identity)));
    assert_eq!(
        stopped,
        Decision::Halted {
            mechanic,
            source: identity
        }
    );
}
