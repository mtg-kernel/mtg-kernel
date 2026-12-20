//! Swift replaces an earlier animation's creature types. Crew adds no subtype.

use super::*;

const TAR_PIT: &str = "Creeping Tar Pit";
const COLONNADE: &str = "Celestial Colonnade";
const ENCAMPMENT: &str = "Ghitu Encampment";
const CREW_5: u8 = 253;

fn replay(state: &mut GameState, play: impl Fn(&mut GameState)) {
    let decision = next(state);
    let saved = serde_json::to_vec(state).unwrap();
    let mut copy = serde_json::from_slice(&saved).unwrap();
    assert_eq!(next(&mut copy), decision);
    play(state);
    play(&mut copy);
    assert_eq!(next(state), next(&mut copy));
    assert_eq!(state.state_hash(), copy.state_hash());
}

fn assert_vehicle(state: &GameState, land: ObjectId, swift: ObjectId, creature: bool) {
    assert_eq!(zone(state, land), Zone::Battlefield);
    assert_eq!(zone(state, swift), Zone::Battlefield);
    assert!(state.objects.get(land).attachments.contains(&swift));
    assert!(engine::object_has_type(state, land, CardType::Artifact));
    assert!(!engine::object_has_type(state, land, CardType::Land));
    assert_eq!(
        engine::object_has_type(state, land, CardType::Creature),
        creature
    );
    assert_eq!(
        engine::effective_subtype_ids(state, land),
        vec![Subtype::Vehicle.stable_id()]
    );
}

fn crew_pending(player: PlayerId, name: &str) -> (GameState, ObjectId, ObjectId) {
    let mut state = plains();
    state.active_player = player;
    state.priority_player = player;
    let land = put(&mut state, player, name, Zone::Battlefield);
    let angler = put(&mut state, player, "Gurmag Angler", Zone::Battlefield);
    let swift = put(&mut state, player, "Swift Reconfiguration", Zone::Hand);
    match name {
        TAR_PIT => pool(&mut state, player, &[ManaColor::U, ManaColor::B], 1),
        COLONNADE => pool(&mut state, player, &[ManaColor::W, ManaColor::U], 3),
        ENCAMPMENT => pool(&mut state, player, &[ManaColor::R], 1),
        _ => panic!("unexpected land {name}"),
    }
    activate(&mut state, land, 0, &[]);
    settled(&mut state);
    assert!(engine::object_has_type(&state, land, CardType::Land));
    assert!(engine::object_has_type(&state, land, CardType::Creature));
    let subtype = if name == ENCAMPMENT {
        Subtype::Warrior
    } else {
        Subtype::Elemental
    };
    assert_eq!(
        engine::effective_subtype_ids(&state, land),
        vec![subtype.stable_id()]
    );

    pool(&mut state, player, &[ManaColor::W], 0);
    cast(&mut state, swift, &[Target::Object(land)]);
    settled(&mut state);
    assert_vehicle(&state, land, swift, false);
    activate(&mut state, land, CREW_5, &[]);
    replay(&mut state, |game| {
        assert!(matches!(
            next(game),
            Decision::ChooseEffectTargets {
                player: chooser,
                source,
                legal_targets,
                can_finish: false,
                ..
            } if chooser == player && source == land && legal_targets == [Target::Object(angler)]
        ));
        act(game, Action::ChooseEffectTarget(Target::Object(angler)));
        assert!(matches!(
            next(game),
            Decision::ChooseEffectTargets {
                selected_count: 1,
                can_finish: true,
                ..
            }
        ));
        act(game, Action::FinishEffectSelection);
        assert!(matches!(
            next(game),
            Decision::CastSpellOrPass { player: actor, .. } if actor == player
        ));
        assert!(game.objects.get(angler).tapped);
        assert_eq!(game.stack.len(), 1);
        assert_eq!(game.stack[0].source, land);
        assert_vehicle(game, land, swift, false);
    });
    (state, land, swift)
}

#[test]
fn crew_does_not_restore_an_older_animated_subtype_or_remove_keywords() {
    for player in [P0, P1] {
        for (name, ability) in [
            (TAR_PIT, Keywords::CANT_BE_BLOCKED),
            (COLONNADE, Keywords::FLYING),
            (ENCAMPMENT, Keywords::FIRST_STRIKE),
        ] {
            let (mut state, land, swift) = crew_pending(player, name);
            replay(&mut state, |game| {
                assert!(keyword(game, land, ability));
                settled(game);
                assert_vehicle(game, land, swift, true);
                assert!(keyword(game, land, ability));
                if name == COLONNADE {
                    assert!(keyword(game, land, Keywords::VIGILANCE));
                }
            });
            replay(&mut state, |game| {
                assert_vehicle(game, land, swift, true);
                pass_until(game, |s| s.active_player == player.opponent());
                assert_vehicle(game, land, swift, false);
                assert!(!keyword(game, land, ability));
                assert!(game.objects.get(land).v4.animation_timestamp.is_none());
            });
        }
    }
}

#[test]
fn removing_swift_before_or_after_crew_reveals_tar_pit_only_until_cleanup() {
    for player in [P0, P1] {
        for in_response in [true, false] {
            let (mut state, land, swift) = crew_pending(player, TAR_PIT);
            if !in_response {
                settled(&mut state);
                assert_vehicle(&state, land, swift, true);
            }
            let remove = put(&mut state, player, "Disenchant", Zone::Hand);
            pool(&mut state, player, &[ManaColor::W], 1);
            cast(&mut state, remove, &[Target::Object(swift)]);
            replay(&mut state, |game| {
                pass_until(game, |s| zone(s, swift) == Zone::Graveyard);
                assert_eq!(game.stack.len(), usize::from(in_response));
                assert!(!game.objects.get(land).attachments.contains(&swift));
                assert!(engine::has_effective_subtype(
                    game,
                    land,
                    Subtype::Elemental
                ));
                settled(game);
                // Crew's artifact grant with Swift gone is separate (#1114).
                assert!(engine::object_has_type(game, land, CardType::Land));
                assert!(engine::object_has_type(game, land, CardType::Creature));
                assert_eq!(
                    engine::effective_subtype_ids(game, land),
                    vec![Subtype::Elemental.stable_id()]
                );
                assert!(keyword(game, land, Keywords::CANT_BE_BLOCKED));
                pass_until(game, |s| s.active_player == player.opponent());
                assert!(engine::object_has_type(game, land, CardType::Land));
                assert!(!engine::object_has_type(game, land, CardType::Creature));
                assert!(!engine::object_has_type(game, land, CardType::Artifact));
                assert!(engine::effective_subtype_ids(game, land).is_empty());
                assert!(!keyword(game, land, Keywords::CANT_BE_BLOCKED));
            });
        }
    }
}

#[test]
fn a_fresh_animation_after_swift_grants_elemental_even_when_crew_resolves_last() {
    for player in [P0, P1] {
        let (mut state, land, swift) = crew_pending(player, TAR_PIT);
        // Swift leaves the printed animation ability intact.
        pool(&mut state, player, &[ManaColor::U, ManaColor::B], 1);
        activate(&mut state, land, 0, &[]);
        replay(&mut state, |game| {
            assert_eq!(game.stack.len(), 2);
            pass_until(game, |s| s.stack.len() == 1);
            assert!(game.objects.get(land).attachments.contains(&swift));
            assert!(engine::object_has_type(game, land, CardType::Creature));
            assert!(engine::object_has_type(game, land, CardType::Artifact));
            assert!(!engine::object_has_type(game, land, CardType::Land));
            let mut expected = vec![Subtype::Vehicle.stable_id(), Subtype::Elemental.stable_id()];
            expected.sort_unstable();
            assert_eq!(engine::effective_subtype_ids(game, land), expected);
            settled(game);
            assert_eq!(engine::effective_subtype_ids(game, land), expected);
            pass_until(game, |s| s.active_player == player.opponent());
            assert_vehicle(game, land, swift, false);
        });
    }
}
