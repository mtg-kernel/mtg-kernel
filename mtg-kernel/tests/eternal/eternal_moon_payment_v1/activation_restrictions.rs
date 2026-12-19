//! Activation restrictions apply to the source and the selected ability.
//! The same creature can have both a mana tap and a nonmana tap.

use super::saga_slots as slots;
use super::*;
use mtg_kernel::card_def::ManaSpendRestrictionDef::CreatureSpellOrCreatureAbility;

const GWENNA: &str = "Gwenna, Eyes of Gaea";
const ARBOR: &str = "Dryad Arbor";
const NEEDLE: &str = "Pithing Needle";
const FLUTE: &str = "Disruptor Flute";
const PEACEKEEPER: &str = "Anointed Peacekeeper";
const REVOKER: &str = "Phyrexian Revoker";
const ZIRDA: &str = "Zirda, the Dawnwaker";

fn remove(state: &mut GameState, permanent: ObjectId) {
    event::propose_and_commit(
        state,
        ProposedEvent::zone_change(permanent, Zone::Graveyard),
    );
    settled(state);
}

fn gwenna_taps(actor: PlayerId, borrowed: bool) -> (GameState, ObjectId, u8) {
    let mut state = game(actor);
    if borrowed {
        let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
        equip_longbow(&mut state, actor, host);
        borrow_abilities(&mut state, actor, host, GWENNA);
        (state, host, 1)
    } else {
        let host = put(&mut state, actor, GWENNA, Zone::Battlefield);
        (state, host, 0)
    }
}

fn tap_gwenna(state: &mut GameState, actor: PlayerId, host: ObjectId, slot: u8) {
    let pool = state.players[actor.index()].mana_pool;
    let stack = state.stack.len();
    act(state, Action::ActivateAbility(host, slot));
    assert_eq!(state.stack.len(), stack);
    assert_eq!(state.priority_player, actor);
    assert!(state.objects.get(host).tapped);
    let player = &state.players[actor.index()];
    assert_eq!(player.mana_pool, pool);
    assert_eq!(player.restricted_mana_pool.0.len(), 2);
    assert!(player.restricted_mana_pool.0.iter().all(|unit| {
        unit.source.object == host
            && unit.color == ManaColor::G
            && unit.restriction == CreatureSpellOrCreatureAbility
    }));
}

#[test]
fn named_gwenna_and_her_borrowers_keep_all_fifteen_restricted_pairs() {
    for actor in [P0, P1] {
        for borrowed in [false, true] {
            let (state, host, first) = gwenna_taps(actor, borrowed);
            let name = if borrowed { ARBOR } else { GWENNA };
            for effect in [NEEDLE, FLUTE, PEACEKEEPER] {
                let mut named = state.clone();
                name_source(&mut named, actor, effect, name);
                let mut loaded = reload_mana_game(&named);
                assert_eq!(
                    slots(&mut loaded, host),
                    (first..first + 15).collect::<Vec<_>>(),
                    "{effect} on {name}"
                );
                if borrowed {
                    reject_tap(&loaded, Action::ActivateAbility(host, 0));
                }
                let mut full = loaded.clone();
                full.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 255;
                tap_gwenna(&mut full, actor, host, first + 14);
                tap_gwenna(&mut loaded, actor, host, first + 14);

                let mut spent = reload_mana_game(&loaded);
                put(&mut spent, actor.opponent(), "Island", Zone::Battlefield);
                let aura = put(&mut spent, actor, "Wild Growth", Zone::Hand);
                assert!(!castable(&mut spent, aura));
                let elf = put(&mut spent, actor, "Llanowar Elves", Zone::Hand);
                cast(&mut spent, elf, &[]);
                settled(&mut spent);
                assert_eq!(spent.objects.get(elf).zone, Zone::Battlefield);
                assert_eq!(spent.players[actor.index()].restricted_mana_pool.0.len(), 1);
            }
        }
    }
}

#[test]
fn mana_inclusive_locks_and_full_pools_still_prevent_the_tap() {
    for actor in [P0, P1] {
        let (mut state, gwenna, _) = gwenna_taps(actor, false);
        let revoker = name_source(&mut state, actor, REVOKER, GWENNA);
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, gwenna).is_empty());
        reject_tap(&loaded, Action::ActivateAbility(gwenna, 14));
        remove(&mut loaded, revoker);
        tap_gwenna(&mut loaded, actor, gwenna, 14);

        let mut state = game(actor);
        let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
        equip_longbow(&mut state, actor, host);
        borrow_elf_tap(&mut state, actor, host);
        let totem = put(
            &mut state,
            actor.opponent(),
            "Cursed Totem",
            Zone::Battlefield,
        );
        assert!(slots(&mut state, host).is_empty());
        reject_tap(&state, Action::ActivateAbility(host, 1));
        remove(&mut state, totem);
        state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 255;
        assert_eq!(slots(&mut state, host), [0]);
        reject_tap(&state, Action::ActivateAbility(host, 1));
        state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = 254;
        assert_eq!(slots(&mut state, host), [0, 1]);
        act(&mut state, Action::ActivateAbility(host, 1));
        assert_eq!(mana(&state, actor, ManaColor::G), 255);
        assert!(state.stack.is_empty());
    }
}

fn abeyance(state: &mut GameState, actor: PlayerId) {
    let spell = put(state, actor, "Abeyance", Zone::Hand);
    pool(state, actor, &[ManaColor::W], 1);
    cast(state, spell, &[Target::Player(actor)]);
    settled(state);
    assert_eq!(state.objects.get(spell).zone, Zone::Graveyard);
}

fn extirpate(state: &mut GameState, actor: PlayerId) {
    let target = put(state, actor.opponent(), "Lightning Bolt", Zone::Graveyard);
    let spell = put(state, actor, "Extirpate", Zone::Hand);
    pool(state, actor, &[ManaColor::B], 0);
    cast(state, spell, &[Target::Object(target)]);
    assert!(matches!(next(state), Decision::CastSpellOrPass { player, .. } if player == actor));
    assert_eq!(state.objects.get(spell).zone, Zone::Stack);
}

#[test]
fn abeyance_and_split_second_keep_the_mana_tap_and_hide_only_the_shot() {
    for actor in [P0, P1] {
        for split in [false, true] {
            let mut state = game(actor);
            let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
            equip_longbow(&mut state, actor, host);
            borrow_elf_tap(&mut state, actor, host);
            assert_eq!(slots(&mut state, host), [0, 1]);
            if split {
                extirpate(&mut state, actor);
            } else {
                abeyance(&mut state, actor);
            }
            let mut loaded = reload_mana_game(&state);
            assert_eq!(slots(&mut loaded, host), [1]);
            reject_tap(&loaded, Action::ActivateAbility(host, 0));
            let depth = loaded.stack.len();
            act(&mut loaded, Action::ActivateAbility(host, 1));
            assert!(loaded.objects.get(host).tapped);
            assert_eq!(loaded.stack.len(), depth);
            assert_eq!(loaded.priority_player, actor);
            assert_eq!(mana(&loaded, actor, ManaColor::G), 1);

            if split {
                settled_choosing_first(&mut state);
            } else {
                next_own_upkeep(&mut state, actor);
            }
            assert_eq!(slots(&mut state, host), [0, 1]);

            for borrowed in [false, true] {
                let (mut state, gwenna, first) = gwenna_taps(actor, borrowed);
                if split {
                    extirpate(&mut state, actor);
                } else {
                    abeyance(&mut state, actor);
                }
                let mut game = reload_mana_game(&state);
                assert_eq!(
                    slots(&mut game, gwenna),
                    (first..first + 15).collect::<Vec<_>>()
                );
                tap_gwenna(&mut game, actor, gwenna, first + 14);
            }
        }
    }
}

#[test]
fn a_named_arbor_loses_the_shot_but_keeps_the_donors_mana() {
    for actor in [P0, P1] {
        for effect in [NEEDLE, FLUTE, "Petrified Hamlet"] {
            let mut state = game(actor);
            let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
            let bow = equip_longbow(&mut state, actor, host);
            borrow_elf_tap(&mut state, actor, host);
            assert_eq!(slots(&mut state, host), [0, 1]);
            let lock = name_source(&mut state, actor, effect, ARBOR);
            let mut loaded = reload_mana_game(&state);
            assert_eq!(slots(&mut loaded, host), [1]);
            reject_tap(&loaded, Action::ActivateAbility(host, 0));
            act(&mut loaded, Action::ActivateAbility(host, 1));
            assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
            assert!(loaded.stack.is_empty());

            remove(&mut state, lock);
            pool(&mut state, actor, &[], 3);
            assert_eq!(slots(&mut state, bow), [0]);
            name_source(&mut state, actor, FLUTE, "Viridian Longbow");
            assert_eq!(slots(&mut state, host), [0, 1]);
            assert!(slots(&mut state, bow).is_empty());
            reject_tap(&state, Action::ActivateAbility(bow, 0));
            act(&mut state, Action::ActivateAbility(host, 0));
            act(
                &mut state,
                Action::ChooseTarget(Target::Player(actor.opponent())),
            );
            settled(&mut state);
            assert_eq!(state.players[actor.opponent().index()].life, 19);
        }
    }
}

#[test]
fn peacekeeper_and_zirda_charge_only_the_nonmana_tap_on_the_same_host() {
    for actor in [P0, P1] {
        for zirda in [false, true] {
            let mut state = game(actor);
            let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
            equip_longbow(&mut state, actor, host);
            borrow_elf_tap(&mut state, actor, host);
            name_source(&mut state, actor, PEACEKEEPER, ARBOR);
            if zirda {
                put(&mut state, actor, ZIRDA, Zone::Battlefield);
            }
            let price = if zirda { 1 } else { 2 };
            let mut tap = reload_mana_game(&state);
            assert_eq!(slots(&mut tap, host), [1]);
            act(&mut tap, Action::ActivateAbility(host, 1));
            assert_eq!(mana(&tap, actor, ManaColor::G), 1);
            assert!(tap.stack.is_empty());

            pool(&mut state, actor, &[], price - 1);
            assert_eq!(slots(&mut state, host), [1]);
            reject_tap(&state, Action::ActivateAbility(host, 0));
            pool(&mut state, actor, &[], 1);
            let mut loaded = reload_mana_game(&state);
            assert_eq!(slots(&mut loaded, host), [0, 1]);
            act(&mut loaded, Action::ActivateAbility(host, 0));
            act(
                &mut loaded,
                Action::ChooseTarget(Target::Player(actor.opponent())),
            );
            settled(&mut loaded);
            assert_eq!(loaded.players[actor.opponent().index()].life, 19);
            assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
        }
    }
}

// The borrowed ability is a mana ability of a white enchantment. Gloom
// includes it, Peacekeeper and Zirda exempt it, and making the enchantment
// an artifact lets each Gadgeteer reduce the tax down to a one-mana floor.
#[test]
fn gloom_taxes_borrowed_mana_and_only_gadgeteer_reduces_that_tax() {
    for actor in [P0, P1] {
        for (donor, slot) in [("Llanowar Elves", 1), (GWENNA, 15)] {
            let mut state = game(actor);
            let host = put(&mut state, actor, "Enduring Innocence", Zone::Battlefield);
            borrow_abilities(&mut state, actor, host, donor);
            name_source(&mut state, actor, PEACEKEEPER, "Enduring Innocence");
            put(&mut state, actor, ZIRDA, Zone::Battlefield);
            assert!(slots(&mut state, host).contains(&slot));
            put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
            let coating = put(&mut state, actor, "Liquimetal Coating", Zone::Battlefield);
            for (count, price) in [(0, 3), (1, 2), (3, 1)] {
                let mut game = state.clone();
                if count != 0 {
                    act(&mut game, Action::ActivateAbility(coating, 0));
                    act(&mut game, Action::ChooseTarget(Target::Object(host)));
                    settled(&mut game);
                }
                for _ in 0..count {
                    put(&mut game, actor, "Forensic Gadgeteer", Zone::Battlefield);
                }
                pool(&mut game, actor, &[], price - 1);
                assert!(slots(&mut game, host).is_empty());
                reject_tap(&game, Action::ActivateAbility(host, slot));
                pool(&mut game, actor, &[], 1);
                let mut loaded = reload_mana_game(&game);
                assert!(slots(&mut loaded, host).contains(&slot));
                act(&mut loaded, Action::ActivateAbility(host, slot));
                assert!(loaded.stack.is_empty());
                assert!(loaded.objects.get(host).tapped);
                assert_eq!(mana(&loaded, actor, ManaColor::C), 0);
                let units = &loaded.players[actor.index()].restricted_mana_pool.0;
                if donor == GWENNA {
                    assert_eq!(mana(&loaded, actor, ManaColor::G), 0);
                    assert_eq!(units.len(), 2);
                    assert!(units.iter().all(|unit| unit.source.object == host
                        && unit.restriction == CreatureSpellOrCreatureAbility
                        && unit.color == ManaColor::G));
                } else {
                    assert_eq!(mana(&loaded, actor, ManaColor::G), 1);
                    assert!(units.is_empty());
                }
            }
        }
    }
}

#[test]
fn borrowed_mana_checks_room_after_paying_gloom() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let host = put(&mut state, actor, "Enduring Innocence", Zone::Battlefield);
        borrow_elf_tap(&mut state, actor, host);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        pool(&mut state, actor, &[], 3);
        for (green, final_green, kept_colorless) in [(254, 255, 0), (255, 253, 3)] {
            let mut game = state.clone();
            game.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = green;
            assert_eq!(slots(&mut game, host), [1]);
            act(&mut game, Action::ActivateAbility(host, 1));
            assert_eq!(mana(&game, actor, ManaColor::G), final_green);
            assert_eq!(mana(&game, actor, ManaColor::C), kept_colorless);
            assert!(game.objects.get(host).tapped);
        }
    }
}

#[test]
fn stage_checks_its_current_name_without_reassigning_its_retained_slot() {
    for actor in [P0, P1] {
        for effect in [NEEDLE, FLUTE, "Petrified Hamlet"] {
            let (mut state, stage) = stage_copy_in_main(actor, "Arena of Glory");
            let island = put(&mut state, actor.opponent(), "Island", Zone::Battlefield);
            let lock = name_source(&mut state, actor, effect, "Arena of Glory");
            pool(&mut state, actor, &[ManaColor::R], 2);
            let mut loaded = reload_mana_game(&state);
            assert_eq!(slots(&mut loaded, stage), [0]);
            reject_tap(&loaded, Action::ActivateAbility(stage, 1));
            act(&mut loaded, Action::ActivateAbility(stage, 0));
            check_arena_mana(&loaded, actor, stage, ManaColor::R, 2);
            assert_eq!(mana(&loaded, actor, ManaColor::C), 2);

            remove(&mut state, lock);
            assert_eq!(slots(&mut state, stage), [0, 1]);
            copy_land_with_stage(&mut state, stage, 1, island);
            settled(&mut state);
            assert_eq!(engine::effective_name(&state, stage), "Island");
            assert_eq!(mana(&state, actor, ManaColor::C), 0);
        }
    }
}

#[test]
fn suspend_and_foretell_pay_only_the_special_action_cost() {
    for actor in [P0, P1] {
        for effect in [NEEDLE, FLUTE, PEACEKEEPER, REVOKER] {
            for (name, counters) in [
                ("Gaea's Will", 4),
                ("Rift Sower", 2),
                ("Behold the Multiverse", 0),
                ("Delayed Blast Fireball", 0),
            ] {
                let mut state = game(actor);
                let card = put(&mut state, actor, name, Zone::Hand);
                name_source(&mut state, actor, effect, name);
                put(&mut state, actor, ZIRDA, Zone::Battlefield);
                if counters == 0 {
                    pool(&mut state, actor, &[], 1);
                }
                assert!(slots(&mut state, card).is_empty());
                reject_tap(&state, Action::ActivateAbility(card, 0));
                if counters == 0 {
                    pool(&mut state, actor, &[], 1);
                } else {
                    pool(&mut state, actor, &[ManaColor::G], 0);
                }
                let mut loaded = reload_mana_game(&state);
                assert_eq!(slots(&mut loaded, card), [0], "{effect} on {name}");
                act(&mut loaded, Action::ActivateAbility(card, 0));
                assert!(loaded.stack.is_empty());
                assert_eq!(loaded.priority_player, actor);
                assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
                let mut exiled = reload_mana_game(&loaded);
                let live = exiled.objects.get(card);
                assert_eq!(live.zone, Zone::Exile);
                assert_eq!(live.v4.time_counters_v1, counters);
                if counters == 0 {
                    assert_eq!(live.v4.face_down_v1.unwrap().lookers, 1 << actor.index());
                    pool(
                        &mut exiled,
                        actor,
                        &[ManaColor::U, ManaColor::R, ManaColor::R],
                        8,
                    );
                    assert!(!castable(&mut exiled, card), "not on the turn foretold");
                } else {
                    assert!(live.v4.face_down_v1.is_none());
                }
            }
        }
    }
}

#[test]
fn a_foretold_spell_still_pays_flutes_cast_tax_on_a_later_turn() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let card = put(&mut state, actor, "Behold the Multiverse", Zone::Hand);
        name_source(&mut state, actor, FLUTE, "Behold the Multiverse");
        pool(&mut state, actor, &[], 2);
        act(&mut state, Action::ActivateAbility(card, 0));
        next_own_upkeep(&mut state, actor);
        pass_until(&mut state, |s| s.step == Step::Main1);
        pool(&mut state, actor, &[ManaColor::U], 3);
        assert!(!castable(&mut state, card));
        pool(&mut state, actor, &[], 1);
        let mut loaded = reload_mana_game(&state);
        cast(&mut loaded, card, &[]);
        next(&mut loaded);
        assert_eq!(loaded.objects.get(card).zone, Zone::Stack);
        assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn suspend_needs_cast_permission_but_foretell_only_needs_the_owners_turn() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let will = put(&mut state, actor, "Gaea's Will", Zone::Hand);
        let sower = put(&mut state, actor, "Rift Sower", Zone::Hand);
        let behold = put(&mut state, actor, "Behold the Multiverse", Zone::Hand);
        abeyance(&mut state, actor);
        pool(&mut state, actor, &[ManaColor::G], 2);
        assert!(slots(&mut state, will).is_empty());
        reject_tap(&state, Action::ActivateAbility(will, 0));
        assert_eq!(slots(&mut state, sower), [0]);
        assert_eq!(slots(&mut state, behold), [0]);
        put(
            &mut state,
            actor.opponent(),
            "Archon of Emeria",
            Zone::Battlefield,
        );
        assert!(slots(&mut state, sower).is_empty());
        reject_tap(&state, Action::ActivateAbility(sower, 0));
        act(&mut state, Action::ActivateAbility(behold, 0));
        assert_eq!(state.objects.get(behold).zone, Zone::Exile);
        assert_eq!(mana(&state, actor, ManaColor::G), 1);

        let mut state = game(actor);
        let sower = put(&mut state, actor, "Rift Sower", Zone::Hand);
        let behold = put(&mut state, actor, "Behold the Multiverse", Zone::Hand);
        extirpate(&mut state, actor);
        pool(&mut state, actor, &[ManaColor::G], 2);
        assert!(slots(&mut state, sower).is_empty());
        act(&mut state, Action::ActivateAbility(behold, 0));
        assert_eq!(state.stack.len(), 1);
        assert_eq!(state.objects.get(behold).zone, Zone::Exile);
    }
}

#[test]
fn creature_only_mana_cannot_suspend_a_creature_card() {
    for actor in [P0, P1] {
        let (mut state, host, _) = gwenna_taps(actor, false);
        tap_gwenna(&mut state, actor, host, 14);
        let sower = put(&mut state, actor, "Rift Sower", Zone::Hand);
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, sower).is_empty());
        reject_tap(&loaded, Action::ActivateAbility(sower, 0));
        pool(&mut loaded, actor, &[ManaColor::G], 0);
        act(&mut loaded, Action::ActivateAbility(sower, 0));
        assert_eq!(loaded.objects.get(sower).zone, Zone::Exile);
        assert_eq!(mana(&loaded, actor, ManaColor::G), 0);
        assert_eq!(
            loaded.players[actor.index()].restricted_mana_pool.0.len(),
            2
        );
    }
}

#[test]
fn unlocking_a_room_under_abeyance_uses_the_full_door_cost_with_zirda() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let room = put(
            &mut state,
            actor,
            "Unholy Annex // Ritual Chamber",
            Zone::Hand,
        );
        // Both doors must be affordable for the cast to ask which one.
        pool(&mut state, actor, &[ManaColor::B; 5], 0);
        act(&mut state, Action::CastSpell(room));
        act(&mut state, Action::ChooseCastMode(engine::CastMode::Normal));
        settled(&mut state);
        assert_eq!(engine::effective_name(&state, room), "Unholy Annex");
        abeyance(&mut state, actor);
        put(&mut state, actor, ZIRDA, Zone::Battlefield);
        assert_eq!(mana(&state, actor, ManaColor::B), 2);
        pool(&mut state, actor, &[], 2);
        assert!(slots(&mut state, room).is_empty());
        reject_tap(&state, Action::ActivateAbility(room, 1));
        pool(&mut state, actor, &[], 1);
        assert_eq!(slots(&mut state, room), [1]);
        act(&mut state, Action::ActivateAbility(room, 1));
        let mut pending = reload_mana_game(&state);
        settled(&mut pending);
        assert_eq!(
            engine::effective_name(&pending, room),
            "Unholy Annex // Ritual Chamber"
        );
        assert!(slots(&mut pending, room).is_empty());
        assert_eq!(pending.players[actor.index()].mana_pool, [0; 6]);
    }
}

#[test]
fn stage_recovers_its_copy_ability_after_seas_and_a_later_lock_does_not_counter_it() {
    for actor in [P0, P1] {
        let (mut state, stage) = stage_copy_in_main(actor, "Island");
        let forest = put(&mut state, actor.opponent(), "Forest", Zone::Battlefield);
        let seas = cast_from_pool(
            &mut state,
            actor,
            "Spreading Seas",
            &[ManaColor::U],
            1,
            &[Target::Object(stage)],
        );
        pool(&mut state, actor, &[], 2);
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, stage).is_empty());
        reject_tap(&loaded, Action::ActivateAbility(stage, 0));
        assert_eq!(
            land_taps(&mut loaded, stage),
            [Action::ActivateManaAbility(stage)]
        );
        remove(&mut loaded, seas);
        assert_eq!(slots(&mut loaded, stage), [0]);
        copy_land_with_stage(&mut loaded, stage, 0, forest);
        next(&mut loaded);
        assert_eq!(loaded.stack.len(), 1);
        assert_eq!(loaded.stack[0].source, stage);
        let mut announced = reload_mana_game(&loaded);
        name_source(&mut announced, actor, FLUTE, "Island");
        assert_eq!(engine::effective_name(&announced, stage), "Forest");
        assert!(announced.stack.is_empty());
    }
}

#[test]
fn granted_loyalty_abilities_use_the_planeswalkers_name() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let name = "Karn, the Great Creator";
        let karn = cast_from_pool(&mut state, actor, name, &[], 4, &[]);
        mtg_kernel::planeswalker_v1::change_loyalty(&mut state, karn, 10);
        put(
            &mut state,
            actor,
            "Avatar of Burgeoning Echoes",
            Zone::Battlefield,
        );
        put(&mut state, actor, "Sanctum Lurker", Zone::Battlefield);
        let avatar = u8::try_from(
            CARD_DEFS[state.objects.get(karn).card_def as usize]
                .activated_abilities
                .len(),
        )
        .unwrap();
        let lurker = 254; // Sanctum Lurker's dedicated loyalty slot.
        let original = slots(&mut state, karn);
        assert!(original.contains(&avatar) && original.contains(&lurker));
        let lock = name_source(&mut state, actor, NEEDLE, name);
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, karn).is_empty());
        reject_tap(&loaded, Action::ActivateAbility(karn, avatar));
        reject_tap(&loaded, Action::ActivateAbility(karn, lurker));
        remove(&mut loaded, lock);
        assert_eq!(slots(&mut loaded, karn), original);
        act(&mut loaded, Action::ActivateAbility(karn, lurker));
        settled(&mut loaded);
        assert_eq!(loaded.players[actor.index()].life, 21);
        assert_eq!(loaded.players[actor.opponent().index()].life, 19);
    }
}

#[test]
fn full_text_checks_the_current_name_for_both_discard_and_the_donated_ability() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        state.engine.runtime_rules = engine::RuntimeRulesV1::OWNER_ORDERED_GRAVEYARD_V1;
        put(&mut state, actor, "Mogg Fanatic", Zone::Graveyard);
        let host = put(
            &mut state,
            actor,
            "Volrath's Shapeshifter",
            Zone::Battlefield,
        );
        put(&mut state, actor, "Island", Zone::Hand);
        name_source(&mut state, actor, FLUTE, "Volrath's Shapeshifter");
        assert_eq!(engine::effective_name(&state, host), "Mogg Fanatic");
        pool(&mut state, actor, &[], 2);
        let original = slots(&mut state, host);
        assert_eq!(original.len(), 2);
        assert_eq!(original[0], 0);
        name_source(&mut state, actor, NEEDLE, "Mogg Fanatic");
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, host).is_empty());
        for slot in original {
            reject_tap(&loaded, Action::ActivateAbility(host, slot));
        }
    }
}

#[test]
fn cauldron_checks_the_hosts_name_and_the_donors_once_only_condition() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let host = put(&mut state, actor, "Tolarian Terror", Zone::Battlefield);
        borrow_abilities(&mut state, actor, host, "Surge Engine");
        name_source(&mut state, actor, FLUTE, "Surge Engine");
        pool(&mut state, actor, &[], 6);
        // Terror is already blue and has no defender. The Cauldron
        // lets it pay {4}{U}{U} using just the six colorless mana.
        assert_eq!(slots(&mut state, host), [1, 2, 3]);
        let needle = name_source(&mut state, actor, NEEDLE, "Tolarian Terror");
        let mut loaded = reload_mana_game(&state);
        assert!(slots(&mut loaded, host).is_empty());
        reject_tap(&loaded, Action::ActivateAbility(host, 3));
        remove(&mut loaded, needle);
        assert_eq!(slots(&mut loaded, host), [1, 2, 3]);
        let before = loaded.players[actor.index()].library.len();
        act(&mut loaded, Action::ActivateAbility(host, 3));
        settled(&mut loaded);
        assert_eq!(loaded.players[actor.index()].library.len(), before - 3);
        assert_eq!(loaded.players[actor.index()].mana_pool, [0; 6]);
        pool(&mut loaded, actor, &[], 6);
        let mut used = reload_mana_game(&loaded);
        assert_eq!(slots(&mut used, host), [1, 2]);
        reject_tap(&used, Action::ActivateAbility(host, 3));
    }
}

#[test]
fn restore_refuses_a_longbow_announcement_while_needle_names_its_host() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let host = put(&mut state, actor, ARBOR, Zone::Battlefield);
        equip_longbow(&mut state, actor, host);
        let mut legal = state.clone();
        act(&mut legal, Action::ActivateAbility(host, 0));
        let mut pending = reload_mana_game(&legal);
        assert!(matches!(next(&mut pending), Decision::ChooseTargets { .. }));
        name_source(&mut state, actor, NEEDLE, ARBOR);
        state.engine.pending_activation = legal.engine.pending_activation;
        let mut forged = reload_mana_game(&state);
        assert!(matches!(
            engine::advance_until_decision(&mut forged),
            Decision::Halted { source, .. } if source == host
        ));
        assert!(!forged.objects.get(host).tapped);
        assert!(forged.stack.is_empty());
    }
}
