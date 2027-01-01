//! #1821: Karn, the Great Creator's +1 or a Tezzeret, Cruel Captain emblem animates a
//! permanent under Swift Reconfiguration. Both change card types, so the later one
//! wins (613.1d, 613.7).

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

/// `me` has the emblem from Tezzeret's -7, and three Moxen.
fn emblem(state: &mut GameState, me: PlayerId) {
    let tezzeret = put(state, me, "Tezzeret, Cruel Captain", Zone::Hand);
    pool(state, me, &[], 3);
    cast(state, tezzeret, &[]);
    settled(state);
    for name in ["Mox Pearl", "Mox Jet", "Mox Ruby"] {
        let mox = put(state, me, name, Zone::Hand);
        cast(state, mox, &[]);
        settled(state);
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
fn karn_animates(state: &mut GameState, me: PlayerId, target: ObjectId) {
    let karn = put(state, me, "Karn, the Great Creator", Zone::Hand);
    pool(state, me, &[], 4);
    cast(state, karn, &[]);
    settled(state);
    activate(state, karn, 0, &[Target::Object(target)]);
    settled(state);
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
            // Without any Aura it has its own creature types again.
            disenchant(&mut bared, me, older);
            let types = [Subtype::Elf, Subtype::Druid, Subtype::Robot];
            assert_animated(&bared, host, &types, 3);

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
        let mut saved = serde_json::to_value(&state).unwrap();
        let c9b = saved["eternal_v1"]["c9b"].as_object_mut().unwrap();
        assert!(c9b.remove("robots_after_reconfig").is_some());
        let mut older: GameState = serde_json::from_value(saved).unwrap();
        assert_vehicle(&older, host);
        emblem_targets(&mut older, host);
        assert_animated(&older, host, ROBOT, 6);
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
            let types = [Subtype::Forest, Subtype::Dryad, Subtype::Robot];
            assert_subtypes(&state, arbor, &types);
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
        reconfigure(&mut state, me, figure);
        emblem_targets(&mut state, figure);
        for mut state in both(&state) {
            assert_animated(&state, figure, ROBOT, 3);
            become_spirit(&mut state);
            let types = [Subtype::Vehicle, Subtype::Kithkin, Subtype::Spirit];
            assert_animated(&state, figure, &types, 5);
        }
    }
}
