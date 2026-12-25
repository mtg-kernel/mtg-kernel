//! Absorbing Man copies a Thespian's Stage that is already a copy (#1557).
//! Stage's copy has "except it has this ability", and another copy effect
//! copies that too (CR 707.9a).

use super::*;

const MAN: &str = "Absorbing Man";
const STAGE: &str = "Thespian's Stage";
const VOLCANIC: &str = "Volcanic Island";
const SEA: &str = "Underground Sea";

/// The index of the kept ability on a permanent that shows `name`: the one
/// after that card's own abilities.
fn kept(name: &str) -> u8 {
    u8::try_from(def(name).activated_abilities.len()).unwrap()
}

/// Whether the menu offers the kept ability of `object`, a copy of `name`,
/// with {2} to pay for it. It must be the last one there.
fn offers_kept(state: &GameState, object: ObjectId, name: &str) -> bool {
    let mut probe = state.clone();
    let player = probe.objects.get(object).controller;
    assert_eq!(probe.priority_player, player);
    pool(&mut probe, player, &[], 2);
    let offered: Vec<u8> = priority(&mut probe)
        .1
        .into_iter()
        .filter_map(|(source, index)| (source == object).then_some(index))
        .collect();
    assert!(offered.iter().all(|&index| index <= kept(name)));
    offered.contains(&kept(name))
}

/// `actor`'s first main phase after Absorbing Man has copied `actor`'s land:
/// their Stage as a Volcanic Island, or a plain Volcanic Island. The opponent
/// has an Underground Sea. Returns him, the copied land and the Sea.
fn man_copies_the_land(actor: PlayerId, stage: bool) -> (GameState, [ObjectId; 3]) {
    let opponent = actor.opponent();
    let mut state = plains();
    state.active_player = actor;
    state.priority_player = actor;
    let volcanic = put(&mut state, opponent, VOLCANIC, Zone::Battlefield);
    let sea = put(&mut state, opponent, SEA, Zone::Battlefield);
    let land = if stage {
        let land = put(&mut state, actor, STAGE, Zone::Battlefield);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, land, 0, &[Target::Object(volcanic)]);
        settled(&mut state);
        land
    } else {
        put(&mut state, actor, VOLCANIC, Zone::Battlefield)
    };
    assert_eq!(state.objects.get(land).card_def, id(VOLCANIC));
    let man = put(&mut state, actor, MAN, Zone::Battlefield);
    pass_until(&mut state, |s| s.active_player == opponent);
    assert_eq!(precombat_main_choices(&mut state, actor, land), [man]);
    is_the_man_as_volcanic(&state, man);
    (state, [man, land, sea])
}

/// `man` is a Volcanic Island with his own name.
fn is_the_man_as_volcanic(state: &GameState, man: ObjectId) {
    assert_eq!(state.objects.get(man).card_def, id(VOLCANIC));
    assert_eq!(engine::effective_name(state, man), MAN);
}

fn is_a(state: &GameState, object: ObjectId, name: &str) {
    assert_eq!(state.objects.get(object).card_def, id(name));
    assert_eq!(engine::effective_name(state, object), name);
}

/// The saved record of Absorbing Man's only copy.
fn saved_copy(save: &mut Value) -> &mut serde_json::Map<String, Value> {
    let copies = &mut save["eternal_v1"]["c8c"]["absorbing_copies"];
    assert_eq!(copies.as_array().unwrap().len(), 1);
    copies[0].as_object_mut().unwrap()
}

#[test]
fn issue1557_absorbing_man_uses_the_ability_that_a_stage_copy_kept() {
    for actor in [P0, P1] {
        let (state, [man, stage, sea]) = man_copies_the_land(actor, true);
        for mut state in [reload(&state), state] {
            assert!(offers_kept(&state, stage, VOLCANIC));
            assert!(offers_kept(&state, man, VOLCANIC));
            pool(&mut state, actor, &[], 2);
            activate(&mut state, man, kept(VOLCANIC), &[Target::Object(sea)]);
            // Also loaded with the ability on the stack.
            let mut waiting = reload(&state);
            for state in [&mut waiting, &mut state] {
                settled(state);
                is_a(state, man, SEA);
                assert!(!engine::object_has_type(state, man, CardType::Creature));
            }
            // Stage's copy has no end, so his next turn changes nothing.
            live_and_reloaded(state, actor, |state| {
                let sources = precombat_main_choices(state, actor, stage);
                assert!(sources.is_empty(), "{actor:?}: {sources:?}");
                is_a(state, man, SEA);
                assert!(offers_kept(state, man, SEA));
                pool(state, actor, &[], 2);
                activate(state, man, kept(SEA), &[Target::Object(stage)]);
                settled(state);
                is_a(state, man, VOLCANIC);
                die(state, man);
                assert_eq!(state.objects.get(man).card_def, id(MAN));
            });
        }
    }
}

#[test]
fn issue1557_the_kept_ability_ends_with_absorbing_mans_copy() {
    for actor in [P0, P1] {
        let (state, [man, stage, sea]) = man_copies_the_land(actor, true);
        assert!(offers_kept(&state, man, VOLCANIC));
        live_and_reloaded(state, actor, |state| {
            pass_until(state, |s| {
                s.step == Step::Main1 && s.priority_player == actor
            });
            assert_eq!(state.active_player, actor.opponent());
            assert!(offers_kept(state, man, VOLCANIC));
            // On his next turn he is himself again and copies a plain land.
            assert_eq!(precombat_main_choices(state, actor, sea), [man]);
            assert_eq!(state.objects.get(man).card_def, id(SEA));
            assert!(!offers_kept(state, man, SEA));
            assert!(offers_kept(state, stage, VOLCANIC));
        });
    }
}

#[test]
fn issue1557_absorbing_man_gets_no_ability_from_a_plain_land() {
    for actor in [P0, P1] {
        let (state, [man, land, _]) = man_copies_the_land(actor, false);
        let mut save = serde_json::to_value(&state).unwrap();
        assert!(!saved_copy(&mut save).contains_key("copied_stage_ability"));
        for state in [reload(&state), state] {
            assert!(!offers_kept(&state, man, VOLCANIC));
            assert!(!offers_kept(&state, land, VOLCANIC));
        }
    }
}

/// An older save doesn't say that the land he copied was a Stage. It loads and
/// he plays on without the ability. The state hash tells the two games apart.
#[test]
fn issue1557_older_save_plays_on_without_the_kept_ability() {
    for actor in [P0, P1] {
        let (state, [man, stage, _]) = man_copies_the_land(actor, true);
        assert_eq!(reload(&state).state_hash(), state.state_hash());
        let mut save = serde_json::to_value(&state).unwrap();
        let mark = saved_copy(&mut save).remove("copied_stage_ability");
        assert_eq!(mark, Some(Value::Bool(true)));
        let old: GameState = serde_json::from_value(save).unwrap();
        assert_ne!(old.state_hash(), state.state_hash());
        assert!(!offers_kept(&old, man, VOLCANIC));
        live_and_reloaded(old, actor, |state| {
            is_the_man_as_volcanic(state, man);
            // He copies the Stage again and has it now.
            assert_eq!(precombat_main_choices(state, actor, stage), [man]);
            assert!(offers_kept(state, man, VOLCANIC));
        });
    }
}

/// He leaves while his ability is on the stack. It resolves without an effect.
#[test]
fn issue1557_kept_ability_resolves_after_absorbing_man_has_left() {
    for actor in [P0, P1] {
        let (mut state, [man, _, sea]) = man_copies_the_land(actor, true);
        pool(&mut state, actor, &[], 2);
        activate(&mut state, man, kept(VOLCANIC), &[Target::Object(sea)]);
        assert_eq!(state.stack.len(), 1);
        die(&mut state, man);
        let mut loaded = reload(&state);
        for state in [&mut state, &mut loaded] {
            assert_eq!(state.stack.len(), 1);
            settled(state);
            assert_eq!(zone(state, man), Zone::Graveyard);
            assert_eq!(state.objects.get(man).card_def, id(MAN));
            is_a(state, sea, SEA);
        }
        assert_eq!(loaded.state_hash(), state.state_hash());
    }
}

/// The opponent's Absorbing Man copies him, and with him the ability.
#[test]
fn issue1557_another_absorbing_man_copies_the_kept_ability_too() {
    for actor in [P0, P1] {
        let opponent = actor.opponent();
        let (mut state, [man, _, sea]) = man_copies_the_land(actor, true);
        let other = put(&mut state, opponent, MAN, Zone::Battlefield);
        assert_eq!(precombat_main_choices(&mut state, opponent, man), [other]);
        for mut state in [reload(&state), state] {
            is_the_man_as_volcanic(&state, man);
            is_the_man_as_volcanic(&state, other);
            assert!(offers_kept(&state, other, VOLCANIC));
            pool(&mut state, opponent, &[], 2);
            activate(&mut state, other, kept(VOLCANIC), &[Target::Object(sea)]);
            settled(&mut state);
            is_a(&state, other, SEA);
            is_the_man_as_volcanic(&state, man);
        }
    }
}
