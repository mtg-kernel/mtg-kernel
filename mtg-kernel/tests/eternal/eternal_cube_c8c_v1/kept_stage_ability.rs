//! Absorbing Man copies a Thespian's Stage that is already a copy (#1557).
//! Stage's copy has "except it has this ability", and another copy effect
//! copies that too (CR 707.9a).

use super::*;
use mtg_kernel::eternal_cube_c8c_v1::AbsorbingCopyV1;
use serde_json::json;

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

/// The opponent's turn before Absorbing Man copies `actor`'s land: their Stage
/// as a Volcanic Island, or a plain Volcanic Island. The opponent has an
/// Underground Sea. Returns him, that land and the Sea.
fn man_beside_the_land(actor: PlayerId, stage: bool) -> (GameState, [ObjectId; 3]) {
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
    (state, [man, land, sea])
}

/// As [`man_beside_the_land`], in `actor`'s next main phase, after he has
/// copied the land.
fn man_copies_the_land(actor: PlayerId, stage: bool) -> (GameState, [ObjectId; 3]) {
    let (mut state, objects) = man_beside_the_land(actor, stage);
    let [man, land, _] = objects;
    assert_eq!(precombat_main_choices(&mut state, actor, land), [man]);
    is_the_man_as_volcanic(&state, man);
    (state, objects)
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

const MARK: &str = "copied_stage_ability";

/// Takes the entry out of `save` that says Absorbing Man had Stage's ability.
fn forget_stage(save: &mut Value, state: &GameState, man: ObjectId) {
    let entry = json!([man.0, state.objects.get(man).zone_change_count, id(STAGE)]);
    let entries = save["standard_v1"]["copied_card_defs"].as_array_mut();
    let entries = entries.unwrap();
    let before = entries.len();
    entries.retain(|row| *row != entry);
    assert_eq!(entries.len(), before - 1);
}

/// `state` as an older program saved it. It wrote neither the mark nor the
/// entry for Stage.
fn older_save(state: &GameState, man: ObjectId) -> Value {
    let mut save = serde_json::to_value(state).unwrap();
    assert_eq!(saved_copy(&mut save).remove(MARK), Some(Value::Bool(true)));
    forget_stage(&mut save, state, man);
    save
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
        assert!(!saved_copy(&mut save).contains_key(MARK));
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
        let save = older_save(&state, man);
        assert!(loads(&save));
        let old: GameState = serde_json::from_value(save.clone()).unwrap();
        assert_eq!(serde_json::to_value(&old).unwrap(), save);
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
        next(&mut state);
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

/// A save without the mark and one that says `false` are the same game. It is
/// saved without the mark again.
#[test]
fn issue1557_a_mark_left_out_is_the_same_as_false() {
    for actor in [P0, P1] {
        for stage in [true, false] {
            let (state, _) = man_copies_the_land(actor, stage);
            let mut left_out = serde_json::to_value(&state).unwrap();
            let mark = saved_copy(&mut left_out).remove(MARK);
            assert_eq!(mark, stage.then_some(Value::Bool(true)));
            let mut written = left_out.clone();
            saved_copy(&mut written).insert(MARK.to_owned(), Value::Bool(false));
            let [left_out, written] =
                [left_out, written].map(|save| serde_json::from_value::<GameState>(save).unwrap());
            assert_eq!(left_out.state_hash(), written.state_hash());
            let saved = serde_json::to_string(&left_out).unwrap();
            assert_eq!(saved, serde_json::to_string(&written).unwrap());
            assert!(!saved.contains(MARK));
            if !stage {
                assert_eq!(saved, serde_json::to_string(&state).unwrap());
                assert_eq!(left_out.state_hash(), state.state_hash());
            }
        }
    }
}

/// Without the mark his copy hashes only the fields that it had before.
#[test]
fn issue1557_the_hash_counts_the_mark_only_if_it_is_set() {
    fn hashed(value: &impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }
    for actor in [P0, P1] {
        let (state, _) = man_copies_the_land(actor, true);
        let mut save = serde_json::to_value(&state).unwrap();
        let copy = Value::Object(saved_copy(&mut save).clone());
        let mut copy: AbsorbingCopyV1 = serde_json::from_value(copy).unwrap();
        assert!(copy.copied_stage_ability && !copy.copied_prototype && !copy.copied_haste);
        let before = hashed(&(
            copy.host,
            copy.until_turn_of,
            copy.orig_card_def,
            &copy.orig_name,
            copy.orig_color_mask,
            &copy.orig_subtype_ids,
            copy.orig_face_index,
            copy.orig_ward_generic,
            copy.added_artifact,
        ));
        assert_ne!(hashed(&copy), before);
        copy.copied_stage_ability = false;
        assert_eq!(hashed(&copy), before);
    }
}

/// One game is saved and loaded before every decision, from the choice what he
/// copies to the end of the ability that he got from it. It stays the same as
/// the game that is never saved.
#[test]
fn issue1557_the_mark_survives_a_save_at_every_decision() {
    for actor in [P0, P1] {
        let (mut live, [man, stage, sea]) = man_beside_the_land(actor, true);
        let mut loaded = reload(&live);
        let mut chosen = Vec::new();
        let mut used = false;
        for _ in 0..200 {
            loaded = reload(&loaded);
            let decision = next(&mut live);
            assert_eq!(
                format!("{:?}", next(&mut loaded)),
                format!("{decision:?}"),
                "{actor:?}"
            );
            assert_eq!(loaded.state_hash(), live.state_hash(), "{actor:?}");
            let shown = live.objects.get(man).card_def;
            if shown == id(SEA)
                && !live.objects.get(man).tapped
                && live.active_player == actor
                && live.step == Step::Main1
            {
                break;
            }
            let action = match decision {
                Decision::ChooseTargets { .. } => {
                    let land = if shown == id(MAN) { stage } else { sea };
                    chosen.push(land);
                    Action::ChooseTarget(Target::Object(land))
                }
                Decision::CastSpellOrPass { .. } if shown == id(VOLCANIC) && !used => {
                    used = true;
                    for state in [&mut live, &mut loaded] {
                        pool(state, actor, &[], 2);
                    }
                    Action::ActivateAbility(man, kept(VOLCANIC))
                }
                Decision::CastSpellOrPass { .. } => Action::Pass,
                Decision::DeclareAttackers { .. } => Action::DeclareAttackers(Vec::new()),
                Decision::DeclareBlockers { .. } => Action::DeclareBlockers(Vec::new()),
                other => panic!("unexpected decision {other:?}"),
            };
            act(&mut live, action.clone());
            act(&mut loaded, action);
        }
        assert_eq!(chosen, [stage, sea], "{actor:?}");
        for state in [&live, &loaded] {
            is_a(state, man, SEA);
            assert!(!state.objects.get(man).tapped);
            assert!(offers_kept(state, man, SEA));
        }
    }
}

/// A mark needs the entry that lets the ability resolve. The game always writes
/// both, so a save with the mark alone is refused, on a copy of a Stage as on a
/// copy of a plain land. A mark from an earlier stay on the battlefield does
/// nothing.
#[test]
fn issue1557_load_refuses_a_mark_that_does_not_fit() {
    for actor in [P0, P1] {
        let (mut state, [man, _, _]) = man_copies_the_land(actor, true);
        let save = serde_json::to_value(&state).unwrap();
        assert!(loads(&save));
        let mut alone = save.clone();
        forget_stage(&mut alone, &state, man);
        assert!(!loads(&alone));

        let (plain, _) = man_copies_the_land(actor, false);
        let mut plain = serde_json::to_value(&plain).unwrap();
        assert!(loads(&plain));
        saved_copy(&mut plain).insert(MARK.to_owned(), Value::Bool(true));
        assert!(!loads(&plain));

        die(&mut state, man);
        let mut stale = serde_json::to_value(&state).unwrap();
        stale["eternal_v1"]["c8c"]["absorbing_copies"] =
            save["eternal_v1"]["c8c"]["absorbing_copies"].clone();
        assert_eq!(saved_copy(&mut stale)[MARK], true);
        assert!(loads(&stale));
    }
}

/// While Absorbing Man is tapped, the kept Stage ability stays on his copy but
/// is not offered in the menu until he untaps. The same holds after he pays to
/// copy another land and untaps on his next turn.
#[test]
fn issue1557_tapped_absorbing_man_keeps_the_ability_until_untap() {
    for actor in [P0, P1] {
        let (mut state, [man, stage, sea]) = man_copies_the_land(actor, true);
        act(
            &mut state,
            Action::ActivateManaAbilityChoice(man, ManaColor::U),
        );
        for state in [reload(&state), state.clone()] {
            assert!(state.objects.get(man).tapped);
            let mut save = serde_json::to_value(&state).unwrap();
            assert_eq!(saved_copy(&mut save)[MARK], Value::Bool(true));
            assert!(!offers_kept(&state, man, VOLCANIC));
        }

        let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
        let key = put(&mut state, actor, "Voltaic Key", Zone::Battlefield);
        activate(&mut state, coating, 0, &[Target::Object(man)]);
        settled(&mut state);
        pool(&mut state, actor, &[], 1);
        activate(&mut state, key, 0, &[Target::Object(man)]);
        settled(&mut state);
        for state in [reload(&state), state.clone()] {
            assert!(!state.objects.get(man).tapped);
            assert!(offers_kept(&state, man, VOLCANIC));
        }

        pool(&mut state, actor, &[], 2);
        activate(&mut state, man, kept(VOLCANIC), &[Target::Object(sea)]);
        settled(&mut state);
        for state in [reload(&state), state.clone()] {
            assert!(state.objects.get(man).tapped);
            is_a(&state, man, SEA);
            assert!(!offers_kept(&state, man, SEA));
        }
        live_and_reloaded(state, actor, |state| {
            let sources = precombat_main_choices(state, actor, stage);
            assert!(sources.is_empty(), "{actor:?}: {sources:?}");
            assert!(!state.objects.get(man).tapped);
            is_a(state, man, SEA);
            assert!(offers_kept(state, man, SEA));
        });
    }
}

/// If Absorbing Man leaves the battlefield and returns as a new incarnation,
/// he has no kept Stage ability on his own and gets none from copying a plain
/// land.
#[test]
fn issue1557_new_incarnation_of_absorbing_man_does_not_keep_the_ability() {
    for actor in [P0, P1] {
        let (mut state, [man, _, sea]) = man_copies_the_land(actor, true);
        assert!(offers_kept(&state, man, VOLCANIC));
        let old_stay = state.objects.get(man).zone_change_count;
        die(&mut state, man);
        let reanimate = put(&mut state, actor, "Reanimate", Zone::Hand);
        pool(&mut state, actor, &[ManaColor::B], 0);
        cast(&mut state, reanimate, &[Target::Object(man)]);
        settled(&mut state);
        assert_eq!(zone(&state, man), Zone::Battlefield);
        assert_eq!(state.objects.get(man).zone_change_count, old_stay + 2);
        for state in [reload(&state), state.clone()] {
            is_a(&state, man, MAN);
            assert!(!offers_kept(&state, man, MAN));
        }
        live_and_reloaded(state, actor, |state| {
            assert_eq!(precombat_main_choices(state, actor, sea), [man]);
            assert_eq!(state.objects.get(man).card_def, id(SEA));
            assert!(!offers_kept(state, man, SEA));
            let mut save = serde_json::to_value(state).unwrap();
            assert!(!saved_copy(&mut save).contains_key(MARK));
        });
    }
}
