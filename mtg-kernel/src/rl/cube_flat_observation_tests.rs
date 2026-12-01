//! The Cube flat observation (`ObservationTextModeV2::CubeFlatV1`) reports
//! public shroud, chosen-type restricted mana and the extra-turn schedule
//! that the generic flat observation refuses or omits.

use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};

fn cube(state: &GameState) -> Result<ObservationV6> {
    observe_policy_v6_unhashed_for_cube_flat_policy(
        state,
        &PolicySurfaceV5::new(),
        PlayerId::P0,
        0,
        0,
        0,
        1,
    )
}

fn flat(state: &GameState) -> Result<ObservationV6> {
    observe_policy_v6_unhashed_for_flat_policy(
        state,
        &PolicySurfaceV5::new(),
        PlayerId::P0,
        0,
        0,
        0,
        1,
    )
}

#[test]
fn cube_flat_observation_reports_public_shroud() {
    let mut state = ready_state();
    // No shroud: the field stays absent.
    assert!(cube(&state).unwrap().projection.public_shroud.is_none());
    put(&mut state, PlayerId::P0, "True Believer", Zone::Battlefield);
    let enchantress = put(
        &mut state,
        PlayerId::P1,
        "Argothian Enchantress",
        Zone::Battlefield,
    );
    let refused = flat(&state).unwrap_err().0;
    assert!(refused.contains("shroud"), "{refused}");
    let observation = cube(&state).unwrap();
    let shroud = observation.projection.public_shroud.unwrap();
    assert_eq!(shroud.players, [true, false]);
    assert_eq!(
        shroud
            .permanents
            .iter()
            .map(|card| card.arena_id)
            .collect::<Vec<_>>(),
        [enchantress.0]
    );
    // Text stays elided as in the generic flat observation.
    assert!(observation.kernel_version.is_empty());
}

#[test]
fn cube_flat_observation_reports_chosen_type_restricted_mana() {
    let mut state = ready_state();
    let land = put(&mut state, PlayerId::P0, "Forest", Zone::Battlefield);
    let restriction = crate::card_def::ManaSpendRestrictionDef::ChosenCreatureTypeV60(Some(
        crate::creature_types_v60::CreatureTypeV60::ALL[0],
    ));
    state.players[0]
        .restricted_mana_pool
        .0
        .push(crate::mana::RestrictedManaUnitV1 {
            color: crate::mana::ManaColor::G,
            restriction,
            source: crate::state::ObjectLinkV4 {
                object: land,
                zone_change_count: state.objects.get(land).zone_change_count,
            },
            source_card_def: state.objects.get(land).card_def,
        });
    let refused = flat(&state).unwrap_err().0;
    assert!(refused.contains("chosen-type"), "{refused}");
    let pools = cube(&state).unwrap().projection.restricted_mana.unwrap();
    assert_eq!(pools[0].len(), 1);
    assert_eq!(pools[0][0].restriction, restriction);
    assert_eq!(pools[0][0].source.as_ref().unwrap().arena_id, land.0);
    assert!(pools[1].is_empty());
}

#[test]
fn cube_flat_observation_reports_the_extra_turn_schedule() {
    use crate::engine::{self, Action, Decision};
    let mut state = ready_state();
    assert!(cube(&state).unwrap().projection.turn_schedule.is_none());
    let walk = put(&mut state, PlayerId::P0, "Time Walk", Zone::Hand);
    state.players[0].mana_pool[crate::mana::ManaColor::U.pool_index()] = 2;
    engine::issue_and_step_for_test(&mut state, Action::CastSpell(walk)).unwrap();
    for _ in 0..32 {
        if state.extra_turn_v1.is_some() && state.stack.is_empty() {
            break;
        }
        match engine::advance_until_decision(&mut state) {
            Decision::CastSpellOrPass { .. } => {
                engine::issue_and_step_for_test(&mut state, Action::Pass).unwrap()
            }
            other => panic!("expected Time Walk to resolve, got {other:?}"),
        }
    }
    assert!(
        state.extra_turn_v1.is_some(),
        "Time Walk did not schedule a turn"
    );
    let Decision::CastSpellOrPass { .. } = engine::advance_until_decision(&mut state) else {
        panic!("expected a priority decision after Time Walk");
    };
    let schedule = cube(&state).unwrap().projection.turn_schedule;
    assert_eq!(
        schedule,
        crate::extra_turn_public_v1::schedule(&state).unwrap()
    );
    assert!(schedule.is_some());
    assert!(flat(&state).is_err());
}
