//! #1821: Karn, the Great Creator's +1, a Tezzeret, Cruel Captain emblem or The
//! Fantasticar's own trigger animates a permanent under Swift Reconfiguration. All of
//! them change card types, so the later one wins (613.1d, 613.7).

use super::*;
use std::cell::Cell;

const SWIFT: &str = "Swift Reconfiguration";
const CREW_5: u8 = 253;
const ROBOT: &[Subtype] = &[Subtype::Vehicle, Subtype::Robot];

fn start(me: PlayerId) -> GameState {
    let mut state = plains();
    state.active_player = me;
    state.priority_player = me;
    state
}

fn reload(state: &GameState) -> GameState {
    serde_json::from_slice(&serde_json::to_vec(state).unwrap()).unwrap()
}

/// The game itself and its saved copy.
fn both(state: &GameState) -> [GameState; 2] {
    let copy = reload(state);
    assert_eq!(copy.state_hash(), state.state_hash());
    [state.clone(), copy]
}

fn is(state: &GameState, object: ObjectId, card_type: CardType) -> bool {
    engine::object_has_type(state, object, card_type)
}

fn assert_subtypes(state: &GameState, object: ObjectId, subtypes: &[Subtype]) {
    let mut ids: Vec<u16> = subtypes.iter().map(|subtype| subtype.stable_id()).collect();
    ids.sort_unstable();
    assert_eq!(engine::effective_subtype_ids(state, object), ids);
}

/// A Vehicle and nothing else.
fn assert_vehicle(state: &GameState, object: ObjectId) {
    assert!(is(state, object, CardType::Artifact));
    assert!(!is(state, object, CardType::Creature));
    assert!(!is(state, object, CardType::Land));
    assert_subtypes(state, object, &[Subtype::Vehicle]);
}

/// An artifact creature with exactly these subtypes and this size.
fn assert_animated(state: &GameState, object: ObjectId, subtypes: &[Subtype], size: i32) {
    assert!(is(state, object, CardType::Artifact));
    assert!(is(state, object, CardType::Creature));
    assert!(!is(state, object, CardType::Land));
    assert_subtypes(state, object, subtypes);
    assert_eq!(power_toughness(state, object), (size, size));
}

/// `player`, who has priority, casts Swift Reconfiguration on `host`.
fn reconfigure(state: &mut GameState, player: PlayerId, host: ObjectId) -> ObjectId {
    let swift = put(state, player, SWIFT, Zone::Hand);
    pool(state, player, &[ManaColor::W], 0);
    cast(state, swift, &[Target::Object(host)]);
    settled(state);
    assert!(state.objects.get(host).attachments.contains(&swift));
    assert_vehicle(state, host);
    swift
}

/// `player`, who has priority, destroys `target`.
fn disenchant(state: &mut GameState, player: PlayerId, target: ObjectId) {
    let spell = put(state, player, "Disenchant", Zone::Hand);
    pool(state, player, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Object(target)]);
    settled(state);
    assert_eq!(zone(state, target), Zone::Graveyard);
}

/// `player` casts the permanent `name` in a main phase, and it resolves.
fn enter(
    state: &mut GameState,
    player: PlayerId,
    name: &str,
    mana: (&[ManaColor], u8),
    targets: &[Target],
) -> ObjectId {
    let card = put(state, player, name, Zone::Hand);
    pool(state, player, mana.0, mana.1);
    cast(state, card, targets);
    settled(state);
    assert_eq!(zone(state, card), Zone::Battlefield);
    card
}

/// `me` has the emblem from Tezzeret's -7, and three Moxen.
fn emblem(state: &mut GameState, me: PlayerId) {
    let tezzeret = enter(state, me, "Tezzeret, Cruel Captain", (&[], 3), &[]);
    for name in ["Mox Pearl", "Mox Jet", "Mox Ruby"] {
        enter(state, me, name, (&[], 0), &[]);
    }
    activate(state, tezzeret, 2, &[]);
    settled(state);
}

/// Plays on to the emblem's next trigger, which targets `target` and resolves.
fn emblem_targets(state: &mut GameState, target: ObjectId) {
    let chosen = Cell::new(false);
    run_until(
        state,
        |state| chosen.get() && state.stack.is_empty() && state.engine.pending_triggers.is_empty(),
        |_, decision| match decision {
            Decision::ChooseTargets { legal_targets, .. } => {
                assert!(legal_targets.contains(&Target::Object(target)));
                chosen.set(true);
                Some(Action::ChooseTarget(Target::Object(target)))
            }
            _ => None,
        },
    );
}

/// `me` casts Karn, whose +1 animates `target`.
fn karn_animates(state: &mut GameState, me: PlayerId, target: ObjectId) -> ObjectId {
    let karn = enter(state, me, "Karn, the Great Creator", (&[], 4), &[]);
    activate(state, karn, 0, &[Target::Object(target)]);
    settled(state);
    karn
}

/// The green mana that `source` makes, if it can be tapped.
fn tap_for_green(state: &GameState, source: ObjectId) -> Option<u8> {
    let mut state = state.clone();
    let player = state.objects.get(source).controller;
    next(&mut state);
    let before = mana(&state, player, ManaColor::G);
    engine::step(&mut state, Action::ActivateManaAbility(source)).ok()?;
    Some(mana(&state, player, ManaColor::G) - before)
}

/// The Aura first: the Robot is a 0/0 with three counters, keeps crew 5, attacks in
/// the same turn and can block in the next one.
#[test]
fn issue1821_a_later_robot_is_a_creature_and_fights() {
    for me in [P0, P1] {
        let them = me.opponent();
        let mut state = start(me);
        emblem(&mut state, me);
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        for name in ["Questing Beast", "Elvish Mystic"] {
            put(&mut state, me, name, Zone::Battlefield);
        }
        let attacker = put(&mut state, them, "Elvish Mystic", Zone::Battlefield);
        reconfigure(&mut state, me, host);
        for mut state in both(&state) {
            emblem_targets(&mut state, host);
            for mut state in both(&state) {
                assert_animated(&state, host, ROBOT, 3);
                assert!(activatable(&mut state, host, CREW_5));

                let mut attack = state.clone();
                attack_with(&mut attack, vec![host], |_, _| None);
                assert_eq!(life(&attack, them), 17, "{me:?}");

                pass_until(&mut state, |state| {
                    state.active_player == them && state.step == Step::Main1
                });
                for mut state in both(&state) {
                    assert_animated(&state, host, ROBOT, 3);
                    assert!(legal_blockers(&mut state, attacker).contains(&host));
                }
            }
        }
    }
}

/// The Robot first: the Aura makes it a noncreature and takes it out of combat. The
/// emblem's next trigger is later again.
#[test]
fn issue1821_a_later_aura_stops_a_robot_until_the_emblem_triggers_again() {
    for me in [P0, P1] {
        let them = me.opponent();
        let mut state = start(me);
        emblem(&mut state, me);
        let ring = put(&mut state, me, "Sol Ring", Zone::Battlefield);
        emblem_targets(&mut state, ring);
        assert_animated(&state, ring, &[Subtype::Robot], 3);
        pass_until(&mut state, |state| state.step == Step::DeclareAttackers);
        act(&mut state, Action::DeclareAttackers(vec![ring]));
        next(&mut state);
        assert!(state.engine.combat.attackers.contains(&ring));
        act(&mut state, Action::Pass);
        next(&mut state);
        assert_eq!(state.priority_player, them);
        reconfigure(&mut state, them, ring);
        assert!(!state.engine.combat.attackers.contains(&ring));
        // Nothing new is saved for this order.
        let saved = serde_json::to_value(&state).unwrap();
        assert!(saved["eternal_v1"].get("c9b").is_none());
        for mut state in both(&state) {
            assert_vehicle(&state, ring);
            pass_until(&mut state, |state| state.active_player == them);
            assert_eq!(life(&state, them), 20);
            assert_vehicle(&state, ring);
            emblem_targets(&mut state, ring);
            for state in both(&state) {
                assert_animated(&state, ring, ROBOT, 6);
            }
        }
    }
}

/// Karn's animation lasts until `me`'s next turn. Gurmag Angler is a 5/5 with mana
/// value 7.
#[test]
fn issue1821_karn_and_the_aura_apply_in_timestamp_order() {
    for me in [P0, P1] {
        let mut state = start(me);
        let angler = put(&mut state, me, "Gurmag Angler", Zone::Battlefield);
        reconfigure(&mut state, me, angler);
        karn_animates(&mut state, me, angler);
        for mut state in both(&state) {
            assert_animated(&state, angler, &[Subtype::Vehicle], 7);
            let mut covered = state.clone();
            reconfigure(&mut covered, me, angler);
            for covered in both(&covered) {
                assert_vehicle(&covered, angler);
            }

            pass_until(&mut state, |state| state.active_player == me.opponent());
            for mut state in both(&state) {
                assert_animated(&state, angler, &[Subtype::Vehicle], 7);
                pass_until(&mut state, |state| state.active_player == me);
                assert_vehicle(&state, angler);
                let saved = serde_json::to_value(&state).unwrap();
                assert!(saved["eternal_v1"].get("c9b").is_none());
            }
        }

        let mut state = start(me);
        let ring = put(&mut state, me, "Sol Ring", Zone::Battlefield);
        karn_animates(&mut state, me, ring);
        assert_animated(&state, ring, &[], 1);
        reconfigure(&mut state, me, ring);
        for state in both(&state) {
            assert_vehicle(&state, ring);
        }
    }
}

/// A Robot between two Auras is a creature only without the newer one. Karn's effect
/// is newer than both and ends by itself.
#[test]
fn issue1821_each_animation_keeps_its_own_place_between_two_auras() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        let older = reconfigure(&mut state, me, host);
        emblem_targets(&mut state, host);
        let newer = reconfigure(&mut state, me, host);
        for mut state in both(&state) {
            let mut bared = state.clone();
            disenchant(&mut bared, me, newer);
            assert_animated(&bared, host, ROBOT, 3);
            // "Becomes a Robot artifact creature" replaced its own creature types.
            disenchant(&mut bared, me, older);
            assert_animated(&bared, host, &[Subtype::Robot], 3);

            pass_until(&mut state, |state| state.step == Step::Main2);
            karn_animates(&mut state, me, host);
            for mut state in both(&state) {
                assert_animated(&state, host, &[Subtype::Vehicle], 4);
                pass_until(&mut state, |state| state.active_player != me);
                pass_until(&mut state, |state| state.active_player == me);
                assert_vehicle(&state, host);
            }
        }
    }
}

/// Goblin Sharpshooter untaps whenever a creature dies. The Robot was one, the Vehicle
/// before it wasn't. The record of the animation is gone by the next turn.
#[test]
fn issue1821_a_later_robot_dies_as_a_creature() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let sharpshooter = put(&mut state, me, "Goblin Sharpshooter", Zone::Battlefield);
        state.objects.get_mut(sharpshooter).tapped = true;
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        reconfigure(&mut state, me, host);
        let mut vehicle = state.clone();
        disenchant(&mut vehicle, me, host);
        assert!(vehicle.objects.get(sharpshooter).tapped);

        emblem_targets(&mut state, host);
        for mut state in both(&state) {
            disenchant(&mut state, me, host);
            assert!(!state.objects.get(sharpshooter).tapped);
            pass_until(&mut state, |state| state.active_player != me);
            let saved = serde_json::to_value(&state).unwrap();
            assert!(saved["eternal_v1"].get("c9b").is_none());
        }
    }
}

/// The same position as an older program saved it: without the record, and with the
/// timestamp of the record still free. Everything else that is saved stays.
fn older_save(state: &GameState, field: &str) -> GameState {
    let mut saved = serde_json::to_value(state).unwrap();
    let eternal = saved["eternal_v1"].as_object_mut().unwrap();
    let c9b = eternal["c9b"].as_object_mut().unwrap();
    let rows = c9b.remove(field).unwrap();
    if c9b.is_empty() {
        eternal.remove("c9b");
    }
    let row = rows[0].as_array().unwrap();
    let timestamp = row.last().unwrap().as_u64().unwrap();
    assert_eq!(state.engine.next_effect_timestamp, timestamp + 1);
    saved["engine"]["next_effect_timestamp"] = timestamp.into();
    let older: GameState = serde_json::from_value(saved.clone()).unwrap();
    // Loading and saving it again adds nothing, and its hash has no trace of a record.
    assert_eq!(serde_json::to_value(&older).unwrap(), saved);
    let mut cleared = state.clone();
    cleared.engine.next_effect_timestamp = timestamp;
    let c9b = &mut cleared.eternal_v1.as_mut().unwrap().c9b;
    c9b.karn_after_reconfig.clear();
    c9b.robots_after_reconfig.clear();
    assert_eq!(older.state_hash(), cleared.state_hash());
    assert_ne!(older.state_hash(), state.state_hash());
    older
}

/// A save from before these records doesn't say which effect is older. The permanent
/// stays what it was there, a noncreature, until it is animated again.
#[test]
fn issue1821_an_older_save_keeps_the_aura_in_front() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        reconfigure(&mut state, me, host);
        emblem_targets(&mut state, host);
        let mut older = older_save(&state, "robots_after_reconfig");
        assert_vehicle(&older, host);
        emblem_targets(&mut older, host);
        assert_animated(&older, host, ROBOT, 6);

        let mut state = start(me);
        let angler = put(&mut state, me, "Gurmag Angler", Zone::Battlefield);
        reconfigure(&mut state, me, angler);
        let karn = karn_animates(&mut state, me, angler);
        let mut older = older_save(&state, "karn_after_reconfig");
        assert_vehicle(&older, angler);
        pass_until(&mut older, |state| state.active_player != me);
        pass_until(&mut older, |state| {
            state.active_player == me && state.step == Step::Main1
        });
        assert_vehicle(&older, angler);
        // The same Karn again: a second one would meet the legend rule.
        activate(&mut older, karn, 0, &[Target::Object(angler)]);
        settled(&mut older);
        assert_animated(&older, angler, &[Subtype::Vehicle], 7);

        // Figure of Destiny's own record was there before, and stays.
        let mut state = start(me);
        emblem(&mut state, me);
        let figure = put(&mut state, me, "Figure of Destiny", Zone::Battlefield);
        pool(&mut state, me, &[ManaColor::R], 0);
        activate(&mut state, figure, 0, &[]);
        settled(&mut state);
        reconfigure(&mut state, me, figure);
        emblem_targets(&mut state, figure);
        let mut older = older_save(&state, "robots_after_reconfig");
        let c9b = &older.eternal_v1.as_ref().unwrap().c9b;
        assert_eq!(c9b.figure_forms.len(), 1);
        assert_vehicle(&older, figure);
        emblem_targets(&mut older, figure);
        assert_animated(&older, figure, ROBOT, 6);
    }
}

/// A record without the animation that it belongs to can only come from an edited save.
/// It does nothing, with the Aura or without it. Karn's records belong to one player.
#[test]
fn issue1821_a_record_without_its_animation_does_nothing() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        // Printed 5/5, and 7/7 through Karn.
        let angler = put(&mut state, me, "Gurmag Angler", Zone::Battlefield);
        let swift = reconfigure(&mut state, me, angler);
        let mut robot = state.clone();
        emblem_targets(&mut robot, angler);
        robot.eternal_v1.as_mut().unwrap().vintage.robots.clear();
        karn_animates(&mut state, me, angler);
        let mut ended = state.clone();
        let vintage = &mut ended.eternal_v1.as_mut().unwrap().vintage;
        vintage.karn_animated.clear();
        // The other player's Karn has no record here, so the Aura stays in front.
        let mut theirs = state;
        let vintage = &mut theirs.eternal_v1.as_mut().unwrap().vintage;
        vintage.karn_animated[0].1 = me.opponent();
        for (state, bare) in [(robot, 8), (ended, 5), (theirs, 7)] {
            for mut state in both(&state) {
                assert!(serde_json::to_value(&state).unwrap()["eternal_v1"]
                    .get("c9b")
                    .is_some());
                assert_vehicle(&state, angler);
                disenchant(&mut state, me, swift);
                assert!(is(&state, angler, CardType::Creature));
                assert_eq!(power_toughness(&state, angler), (bare, bare));
            }
        }
    }
}

/// The opponent's Karn animates `me`'s Vehicle, which attacks in `me`'s turn. The effect
/// ends as the opponent's next turn begins.
#[test]
fn issue1821_the_opponents_karn_animates_until_their_next_turn() {
    for me in [P0, P1] {
        let them = me.opponent();
        let mut state = start(me);
        let angler = put(&mut state, me, "Gurmag Angler", Zone::Battlefield);
        reconfigure(&mut state, me, angler);
        pass_until(&mut state, |state| {
            state.active_player == them && state.step == Step::Main1
        });
        karn_animates(&mut state, them, angler);
        for mut state in both(&state) {
            assert_animated(&state, angler, &[Subtype::Vehicle], 7);
            pass_until(&mut state, |state| {
                state.active_player == me && state.step == Step::Main1
            });
            for mut state in both(&state) {
                assert_animated(&state, angler, &[Subtype::Vehicle], 7);
                attack_with(&mut state, vec![angler], |_, _| None);
                assert_eq!(life(&state, them), 13);
                pass_until(&mut state, |state| state.active_player == them);
                assert_vehicle(&state, angler);
            }
        }
    }
}

/// The Robot has a record and the Aura is gone. Karn's later +1 still sets the size:
/// Smuggler's Copter has mana value 2 and three counters. Karn needs a noncreature
/// artifact, and no card here stops a Robot from being a creature without the Aura. So
/// the Robot effect is set aside while Karn's ability is used. Its record stays.
#[test]
fn issue1821_karn_after_the_aura_has_left_is_newer_than_the_robot() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let copter = put(&mut state, me, "Smuggler's Copter", Zone::Battlefield);
        let swift = reconfigure(&mut state, me, copter);
        emblem_targets(&mut state, copter);
        disenchant(&mut state, me, swift);
        assert_animated(&state, copter, ROBOT, 3);
        pass_until(&mut state, |state| state.step == Step::Main2);
        let vintage = &mut state.eternal_v1.as_mut().unwrap().vintage;
        let robots = std::mem::take(&mut vintage.robots);
        assert_eq!(robots.len(), 1);
        for mut state in both(&state) {
            assert!(!is(&state, copter, CardType::Creature));
            karn_animates(&mut state, me, copter);
            let vintage = &mut state.eternal_v1.as_mut().unwrap().vintage;
            vintage.robots = robots.clone();
            for mut state in both(&state) {
                assert_animated(&state, copter, ROBOT, 5);
                pass_until(&mut state, |state| state.active_player != me);
                pass_until(&mut state, |state| state.active_player == me);
                assert_animated(&state, copter, ROBOT, 3);
            }
        }
    }
}

/// The other way round: Karn has a record, the Aura is gone, and the emblem comes later.
/// The Robot is a 0/0 with three counters, also while Karn's effect lasts. That effect is
/// set aside while the emblem's ability resolves, or it would only add counters.
#[test]
fn issue1821_a_robot_after_the_aura_has_left_is_newer_than_karn() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let copter = put(&mut state, me, "Smuggler's Copter", Zone::Battlefield);
        let swift = reconfigure(&mut state, me, copter);
        karn_animates(&mut state, me, copter);
        disenchant(&mut state, me, swift);
        assert_animated(&state, copter, &[Subtype::Vehicle], 2);
        let vintage = &mut state.eternal_v1.as_mut().unwrap().vintage;
        let karn_animated = std::mem::take(&mut vintage.karn_animated);
        assert_eq!(karn_animated.len(), 1);
        for mut state in both(&state) {
            assert_vehicle(&state, copter);
            emblem_targets(&mut state, copter);
            assert_eq!(state.active_player, me);
            let vintage = &mut state.eternal_v1.as_mut().unwrap().vintage;
            vintage.karn_animated = karn_animated.clone();
            for mut state in both(&state) {
                assert_animated(&state, copter, ROBOT, 3);
                pass_until(&mut state, |state| state.active_player != me);
                assert_animated(&state, copter, ROBOT, 3);
                pass_until(&mut state, |state| state.active_player == me);
                assert_animated(&state, copter, ROBOT, 3);
            }
        }
    }
}

/// Nissa's +1 made the Forest an Elemental, and that effect lasts. The later Robot
/// replaces this creature type and keeps the land type, also after the Aura has left.
/// The Forest has three counters from each of the two.
#[test]
fn issue1821_a_robot_replaces_an_earlier_elemental() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let forest = put(&mut state, me, "Forest", Zone::Battlefield);
        let nissa = enter(
            &mut state,
            me,
            "Nissa, Who Shakes the World",
            (&[ManaColor::G, ManaColor::G], 3),
            &[],
        );
        activate(&mut state, nissa, 0, &[Target::Object(forest)]);
        settled(&mut state);
        assert_subtypes(&state, forest, &[Subtype::Forest, Subtype::Elemental]);
        let swift = reconfigure(&mut state, me, forest);
        emblem_targets(&mut state, forest);
        for mut state in both(&state) {
            disenchant(&mut state, me, swift);
            for card_type in [CardType::Artifact, CardType::Creature, CardType::Land] {
                assert!(is(&state, forest, card_type));
            }
            assert_subtypes(&state, forest, &[Subtype::Forest, Subtype::Robot]);
            assert_eq!(power_toughness(&state, forest), (6, 6));
        }
    }
}

/// Unable to Scream makes its host a 0/2 Toy artifact creature in addition to its other
/// types, so a Robot stays one.
#[test]
fn issue1821_unable_to_scream_adds_to_a_later_robot() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        reconfigure(&mut state, me, host);
        emblem_targets(&mut state, host);
        pass_until(&mut state, |state| state.step == Step::Main2);
        let target = [Target::Object(host)];
        enter(
            &mut state,
            me,
            "Unable to Scream",
            (&[ManaColor::U], 0),
            &target,
        );
        for state in both(&state) {
            assert!(is(&state, host, CardType::Creature));
            let types = [Subtype::Vehicle, Subtype::Robot, Subtype::Toy];
            assert_subtypes(&state, host, &types);
            assert_eq!(power_toughness(&state, host), (3, 5));
        }
    }
}

/// The Fantasticar becomes a creature until end of turn whenever its controller casts a
/// noncreature spell, Swift Reconfiguration included. That first trigger resolves before
/// the Aura, and the next one after it.
#[test]
fn issue1821_the_fantasticar_animates_itself_again_under_the_aura() {
    for me in [P0, P1] {
        let mut state = start(me);
        let car = put(&mut state, me, "The Fantasticar", Zone::Battlefield);
        let animating = |state: &mut GameState, name: &str, mana: &[ManaColor], on: &[Target]| {
            let card = put(state, me, name, Zone::Hand);
            pool(state, me, mana, 0);
            cast(state, card, on);
            settle_option(state, 0);
            assert_eq!(zone(state, card), Zone::Battlefield);
        };
        animating(&mut state, SWIFT, &[ManaColor::W], &[Target::Object(car)]);
        for mut state in both(&state) {
            assert_vehicle(&state, car);
            animating(&mut state, "Mox Pearl", &[], &[]);
            for mut state in both(&state) {
                assert_animated(&state, car, &[Subtype::Vehicle], 4);
                pass_until(&mut state, |state| state.active_player != me);
                assert_vehicle(&state, car);
            }
        }
    }
}

/// As a creature again, the Mystic counts for Badgermole Cub, and can't tap while it
/// is summoning sick. Dress Down takes its abilities.
#[test]
fn issue1821_a_later_robot_has_a_creatures_mana_rules() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        put(&mut state, me, "Badgermole Cub", Zone::Battlefield);
        let host = put(&mut state, me, "Elvish Mystic", Zone::Battlefield);
        reconfigure(&mut state, me, host);
        let sick = |state: &GameState| {
            let mut state = state.clone();
            state.objects.get_mut(host).summoning_sick = true;
            tap_for_green(&state, host)
        };
        let dressed = |state: &GameState| {
            let mut state = state.clone();
            let dress = put(&mut state, me, "Dress Down", Zone::Hand);
            pool(&mut state, me, &[ManaColor::U], 1);
            cast(&mut state, dress, &[]);
            settled(&mut state);
            tap_for_green(&state, host)
        };
        assert_eq!(tap_for_green(&state, host), Some(1));
        assert_eq!(sick(&state), Some(1));
        assert_eq!(dressed(&state), Some(1));
        emblem_targets(&mut state, host);
        for state in both(&state) {
            assert_eq!(tap_for_green(&state, host), Some(2));
            assert_eq!(sick(&state), None);
            assert_eq!(dressed(&state), None);
        }
    }
}

/// Dryad Arbor is no land under the Aura, so it has no mana there (#1519). The Robot
/// changes nothing about that. Its land types come back when the Aura leaves.
#[test]
fn issue1821_a_land_that_is_a_robot_vehicle_has_no_land_mana() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let arbor = put(&mut state, me, "Dryad Arbor", Zone::Battlefield);
        assert_eq!(tap_for_green(&state, arbor), Some(1));
        let swift = reconfigure(&mut state, me, arbor);
        assert_eq!(tap_for_green(&state, arbor), None);
        emblem_targets(&mut state, arbor);
        for mut state in both(&state) {
            assert_animated(&state, arbor, ROBOT, 3);
            assert_eq!(tap_for_green(&state, arbor), None);
            disenchant(&mut state, me, swift);
            assert!(is(&state, arbor, CardType::Land));
            assert!(is(&state, arbor, CardType::Creature));
            assert_subtypes(&state, arbor, &[Subtype::Forest, Subtype::Robot]);
            assert_eq!(tap_for_green(&state, arbor), Some(1));
        }
    }
}

/// Another pair: Figure of Destiny's first ability and the Robot. The later one sets
/// the base size and the creature types.
#[test]
fn issue1821_a_figure_and_a_robot_apply_in_timestamp_order_under_the_aura() {
    for me in [P0, P1] {
        let mut state = start(me);
        emblem(&mut state, me);
        let figure = put(&mut state, me, "Figure of Destiny", Zone::Battlefield);
        let become_spirit = |state: &mut GameState| {
            pool(state, me, &[ManaColor::R], 0);
            activate(state, figure, 0, &[]);
            settled(state);
        };
        become_spirit(&mut state);
        assert_eq!(power_toughness(&state, figure), (2, 2));
        let swift = reconfigure(&mut state, me, figure);
        emblem_targets(&mut state, figure);
        for mut state in both(&state) {
            assert_animated(&state, figure, ROBOT, 3);
            let mut bared = state.clone();
            disenchant(&mut bared, me, swift);
            assert_animated(&bared, figure, &[Subtype::Robot], 3);

            become_spirit(&mut state);
            let types = [Subtype::Vehicle, Subtype::Kithkin, Subtype::Spirit];
            assert_animated(&state, figure, &types, 5);
        }
    }
}
