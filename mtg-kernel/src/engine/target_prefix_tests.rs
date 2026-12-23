//! A target list is not built twice to complete a prefix
//! (`legal_target_prefix_can_complete_v1`).

use super::*;
use crate::policy_observation_v6::tests::{put, ready_state};

/// A validation frame on the world takes the full route, which checks every
/// longer prefix from its first target. The answers have to agree, for whole
/// menus, empty menus and prefixes that are no legal choice.
#[test]
fn a_legal_prefix_completes_like_a_fully_checked_one() {
    let specs = [
        TargetSpec::None,
        TargetSpec::AnyTarget,
        TargetSpec::Creature,
        TargetSpec::ControlledCreature,
        TargetSpec::OpponentControlledCreature,
        TargetSpec::UpToTwoCreatures,
        TargetSpec::TwoCreaturesWithDifferentControllers,
        TargetSpec::ControlledCreatureThenOpponentCreature,
        TargetSpec::ArtifactOrEnchantmentThenPlayer,
        TargetSpec::CounterDistribution,
    ];
    let mut completed = [0, 0];
    for owners in [
        &[][..],
        &[PlayerId::P0],
        &[PlayerId::P1],
        &[PlayerId::P0, PlayerId::P1],
        &[PlayerId::P0, PlayerId::P0, PlayerId::P1],
    ] {
        let mut state = ready_state();
        put(&mut state, PlayerId::P1, "Island", Zone::Battlefield);
        let artifact = put(
            &mut state,
            PlayerId::P1,
            "Blood Fountain",
            Zone::Battlefield,
        );
        let artifact = Target::Object(artifact);
        let player = Target::Player(PlayerId::P1);
        let mut targets = vec![player, artifact];
        for &owner in owners {
            let creature = put(&mut state, owner, "Llanowar Elves", Zone::Battlefield);
            targets.push(Target::Object(creature));
        }
        let mut prefixes = vec![vec![]];
        prefixes.extend(targets.iter().map(|&first| vec![first]));
        for &first in &targets {
            prefixes.extend(targets.iter().map(|&second| vec![first, second]));
        }
        for (prefix, completes) in [
            (&[][..], true),
            (&[artifact][..], true),
            (&[artifact, player][..], true),
            (&[player][..], false),
            (&[artifact, artifact][..], false),
        ] {
            let answer = target_prefix_can_complete_for_controller_and_source(
                TargetSpec::ArtifactOrEnchantmentThenPlayer,
                prefix,
                PlayerId::P0,
                None,
                &state,
            );
            assert_eq!(answer, completes, "after {prefix:?}");
        }
        for spec in specs {
            for prefix in &prefixes {
                let ask = |world: &GameState| {
                    target_prefix_can_complete_for_controller_and_source(
                        spec,
                        prefix,
                        PlayerId::P0,
                        None,
                        world,
                    )
                };
                let mut meter = crate::event_history_v1::StepBudgetV1::default();
                let full =
                    crate::step_bound_v1::validate_with_meter_v1(&state, &mut meter, |world| {
                        assert!(crate::step_bound_v1::frame_meter_v1(world).is_some());
                        Ok(ask(world))
                    });
                assert_eq!(full, Ok(ask(&state)), "{spec:?} after {prefix:?}");
                completed[usize::from(ask(&state))] += 1;
            }
        }
    }
    assert!(completed.iter().all(|&count| count > 20), "{completed:?}");
}
