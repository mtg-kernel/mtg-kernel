use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};
use Zone::Battlefield;

const P0: PlayerId = PlayerId::P0;
const P1: PlayerId = PlayerId::P1;

// Original eager evaluation through the Construct check. These boards
// contain no sources of the additional Eternal bonuses.
fn eager_boost(state: &GameState, object: ObjectId) -> (i128, i128) {
    let live = state.objects.get(object);
    if live.zone != Zone::Battlefield
        || !crate::engine::object_has_type(state, object, CardType::Creature)
    {
        return (0, 0);
    }
    let controller = live.controller;
    let emblem_boost = if crate::engine::has_effective_subtype(state, object, Subtype::Ninja)
        || crate::engine::has_effective_subtype(state, object, Subtype::NinjaAllCaps)
    {
        i128::from(ninja_emblems(state).map_or(0, |counts| counts[controller.index()]))
    } else {
        0
    };
    let mut boost = (emblem_boost, emblem_boost);
    let mut artifacts = 0_i128;
    for &id in &state.players[controller.index()].battlefield {
        if crate::engine::object_has_type(state, id, CardType::Artifact) {
            artifacts += 1;
        }
        let name = CARD_DEFS[state.objects.get(id).card_def as usize].name;
        if !matches!(
            name,
            WARLEADERS_CALL | CASE_OF_THE_GATEWAY_EXPRESS | CLAY_FIRED_BRICKS
        ) || !crate::continuous_characteristics_v1::printed_abilities_active(state, id)
        {
            continue;
        }
        if name == CLAY_FIRED_BRICKS {
            // Cosmium Kiln: "Creatures you control get +1/+1."
            if state.objects.get(id).v4.face_index == 1 {
                boost.0 += 1;
                boost.1 += 1;
            }
        } else if name == WARLEADERS_CALL {
            boost.0 += 1;
            boost.1 += 1;
        } else if case_solved(state, id) {
            boost.0 += 1;
        }
    }
    if CARD_DEFS[live.card_def as usize].name == KARN_CONSTRUCT_TOKEN
        && crate::continuous_characteristics_v1::printed_abilities_active(state, object)
    {
        boost.0 += artifacts;
        boost.1 += artifacts;
    }
    boost
}

fn check(state: &GameState, object: ObjectId) -> (i128, i128) {
    let boost = controlled_boost(state, object);
    assert_eq!(boost, eager_boost(state, object));
    boost
}

#[test]
fn emblems_use_effective_subtypes_and_the_recipients_controller() {
    let mut state = ready_state();
    let creature = put(&mut state, P0, "Llanowar Elves", Battlefield);
    let changeling = put(&mut state, P1, "Masked Vandal", Battlefield);
    for counts in [None, Some([0, 2]), Some([3, 2])] {
        state.standard_v1.get_or_insert_default().ninja_emblems = counts;
        for subtype in [Subtype::Ninja, Subtype::NinjaAllCaps] {
            state.objects.get_mut(creature).v4.added_subtype_v1 = Some((subtype, 1));
            let n = i128::from(counts.unwrap_or_default()[0]);
            assert_eq!(check(&state, creature), (n, n));
        }
        state.objects.get_mut(creature).v4.added_subtype_v1 = None;
        assert_eq!(check(&state, creature), (0, 0));
        let n = i128::from(counts.unwrap_or_default()[1]);
        assert_eq!(check(&state, changeling), (n, n));
    }
}

#[test]
fn copies_transform_and_ability_loss_keep_both_axes() {
    let mut state = ready_state();
    let construct = put(&mut state, P0, KARN_CONSTRUCT_TOKEN, Battlefield);
    let copy = create_token_copy(&mut state, construct, P0).unwrap();
    let bricks = put(&mut state, P0, CLAY_FIRED_BRICKS, Battlefield);
    let call = put(&mut state, P0, WARLEADERS_CALL, Battlefield);
    let case = put(&mut state, P0, CASE_OF_THE_GATEWAY_EXPRESS, Battlefield);
    let elf = put(&mut state, P0, "Llanowar Elves", Battlefield);
    assert_eq!(check(&state, elf), (1, 1));
    assert_eq!(check(&state, copy), (4, 4));
    state
        .standard_v1
        .get_or_insert_default()
        .solved_cases
        .push((case, 0));
    state.objects.get_mut(bricks).v4.face_index = 1;
    assert_eq!(check(&state, elf), (3, 2));
    assert_eq!(check(&state, copy), check(&state, construct));
    #[cfg(feature = "eternal-fixtures")]
    {
        let lattice = put(&mut state, P1, "Mycosynth Lattice", Battlefield);
        state.objects.get_mut(lattice).v4.layer_timestamp = Some(10);
        assert_eq!(check(&state, copy), (9, 8));
    }
    for id in [call, construct] {
        state.objects.get_mut(id).v4.face_down_v1 = Some(crate::state::FaceDownV1 {
            disguised: true,
            lookers: 1,
            hidden_by: None,
            hidden_by_source: None,
        });
    }
    assert_eq!(check(&state, construct), (2, 1));
    assert_eq!(check(&state, elf), (2, 1));
    assert!(check(&state, copy).0 > 2);
}

#[test]
fn malformed_attachments_subtypes_and_battlefield_entries() {
    let mut state = ready_state();
    let elf = put(&mut state, P0, "Llanowar Elves", Battlefield);
    let missing = ObjectId(9999);
    state.objects.get_mut(elf).attachments.push(missing);
    state
        .objects
        .get_mut(elf)
        .v4
        .effective_subtype_ids
        .push(u16::MAX);
    state.players[0].battlefield.push(elf);
    assert_eq!(check(&state, elf), (0, 0));
    state.players[0].battlefield.push(missing);
    for query in [eager_boost, controlled_boost] {
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| query(&state, elf))).is_err()
        );
    }
}
