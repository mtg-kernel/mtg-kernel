//! "Whenever you tap a creature for mana" also counts a mana ability borrowed from
//! Agatha's Soul Cauldron (#1768, CR 106.12a, 605.4a).

use super::saga_slots as slots;
use super::*;
use mtg_kernel::card_def::ManaSpendRestrictionDef::CreatureSpellOrCreatureAbility;

const CUB: &str = "Badgermole Cub";

/// A Thraben Inspector that `actor` can tap for the {G} of an exiled Llanowar Elves, and
/// the slot of that ability.
fn borrower(actor: PlayerId) -> (GameState, ObjectId, u8) {
    let mut state = game(actor);
    let host = put(&mut state, actor, "Thraben Inspector", Zone::Battlefield);
    borrow_elf_tap(&mut state, actor, host);
    let offered = slots(&mut state, host);
    assert_eq!(offered.len(), 1);
    (state, host, offered[0])
}

fn set_green(state: &mut GameState, actor: PlayerId, amount: u8) {
    state.players[actor.index()].mana_pool[ManaColor::G.pool_index()] = amount;
}

/// Taps `host` in the position and after a load. `extra` is the green mana from others.
fn check_tap(state: &GameState, actor: PlayerId, host: ObjectId, slot: u8, extra: u8) {
    let before = mana(state, actor, ManaColor::G);
    for mut state in [state.clone(), reload_mana_game(state)] {
        assert_eq!(slots(&mut state, host), [slot]);
        act(&mut state, Action::ActivateAbility(host, slot));
        assert!(state.stack.is_empty());
        assert_eq!(state.priority_player, actor);
        assert!(state.objects.get(host).tapped);
        assert_eq!(mana(&state, actor, ManaColor::G), before + 1 + extra);
        assert_eq!(state.players[actor.opponent().index()].mana_pool, [0; 6]);
    }
}

#[test]
fn issue1768_each_cub_adds_green_to_a_borrowed_tap() {
    for actor in [P0, P1] {
        let (mut state, host, slot) = borrower(actor);
        for cubs in 0..=2 {
            check_tap(&state, actor, host, slot, cubs);
            put(&mut state, actor, CUB, Zone::Battlefield);
        }
    }
}

/// The trigger needs your own Cub, and one that has its ability.
#[test]
fn issue1768_an_opponents_cub_and_one_without_abilities_add_nothing() {
    for actor in [P0, P1] {
        let (mut state, host, slot) = borrower(actor);
        put(&mut state, actor.opponent(), CUB, Zone::Battlefield);
        check_tap(&state, actor, host, slot, 0);
        let cub = put(&mut state, actor, CUB, Zone::Battlefield);
        check_tap(&state, actor, host, slot, 1);
        cast_from_pool(
            &mut state,
            actor,
            "Witness Protection",
            &[ManaColor::U],
            0,
            &[Target::Object(cub)],
        );
        check_tap(&state, actor, host, slot, 0);
    }
}

/// The ordinary pool holds 255 of a color. Without room for all the green mana the tap
/// isn't offered, and an answer that names it changes nothing.
#[test]
fn issue1768_a_borrowed_tap_needs_room_for_the_cubs_green() {
    for actor in [P0, P1] {
        let (mut state, host, slot) = borrower(actor);
        for cubs in 0..=2 {
            set_green(&mut state, actor, 254 - cubs);
            check_tap(&state, actor, host, slot, cubs);
            set_green(&mut state, actor, 255 - cubs);
            for mut state in [state.clone(), reload_mana_game(&state)] {
                assert!(slots(&mut state, host).is_empty());
                reject_tap(&state, Action::ActivateAbility(host, slot));
            }
            put(&mut state, actor, CUB, Zone::Battlefield);
        }
    }
}

/// Control: Gwenna's own ability isn't part of this change. The Cub still adds nothing to
/// her tap, so a full green pool must not take the tap away. Whoever adds the Cub's {G}
/// to her tap changes this test.
#[test]
fn issue1768_gwennas_tap_beside_a_cub_stays_as_it_was() {
    /// Her fifteen pairs start with WW, WU, WB, WR, WG, UU.
    const TWO_BLUE: u8 = 5;
    for actor in [P0, P1] {
        let mut state = game(actor);
        let gwenna = put(&mut state, actor, "Gwenna, Eyes of Gaea", Zone::Battlefield);
        put(&mut state, actor, CUB, Zone::Battlefield);
        for green in [0, 253, 254, 255] {
            set_green(&mut state, actor, green);
            for mut state in [state.clone(), reload_mana_game(&state)] {
                assert_eq!(slots(&mut state, gwenna).len(), 15);
                act(&mut state, Action::ActivateAbility(gwenna, TWO_BLUE));
                assert!(state.objects.get(gwenna).tapped);
                assert_eq!(mana(&state, actor, ManaColor::G), green);
                assert_eq!(mana(&state, actor, ManaColor::U), 0);
                let units = &state.players[actor.index()].restricted_mana_pool.0;
                assert_eq!(units.len(), 2);
                assert!(units.iter().all(|unit| {
                    unit.color == ManaColor::U && unit.restriction == CreatureSpellOrCreatureAbility
                }));
            }
        }
    }
}

/// Gloom's {3} is paid before the tap. If the pool is nearly full, enough green mana
/// goes into that payment to make room for the Elves' and the Cub's.
#[test]
fn issue1768_glooms_tax_makes_room_for_the_cubs_green() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let host = put(&mut state, actor, "Enduring Innocence", Zone::Battlefield);
        borrow_elf_tap(&mut state, actor, host);
        put(&mut state, actor.opponent(), "Gloom", Zone::Battlefield);
        put(&mut state, actor, CUB, Zone::Battlefield);
        assert!(slots(&mut state, host).is_empty());
        pool(&mut state, actor, &[], 3);
        for (green, kept_colorless) in [(253, 0), (254, 1), (255, 2)] {
            set_green(&mut state, actor, green);
            for mut state in [state.clone(), reload_mana_game(&state)] {
                assert_eq!(slots(&mut state, host), [1]);
                act(&mut state, Action::ActivateAbility(host, 1));
                assert!(state.objects.get(host).tapped);
                assert_eq!(mana(&state, actor, ManaColor::G), 255);
                assert_eq!(mana(&state, actor, ManaColor::C), kept_colorless);
            }
        }
    }
}

/// Dryad Arbor is a creature and a Forest. Its borrowed {G} gets the same extra mana as
/// its printed {G}.
#[test]
fn issue1768_a_borrowed_tap_of_dryad_arbor_gets_every_extra_mana() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let arbor = put(&mut state, actor, "Dryad Arbor", Zone::Battlefield);
        borrow_elf_tap(&mut state, actor, arbor);
        enchant_with_growth(&mut state, actor, arbor);
        enchant_with_sprawl(&mut state, actor, arbor, ManaColor::U);
        cast_from_pool(
            &mut state,
            actor,
            "Nissa, Who Shakes the World",
            &[ManaColor::G; 2],
            3,
            &[],
        );
        put(&mut state, actor, CUB, Zone::Battlefield);
        for tap in [
            Action::ActivateManaAbility(arbor),
            Action::ActivateAbility(arbor, 1),
        ] {
            for mut state in [state.clone(), reload_mana_game(&state)] {
                act(&mut state, tap.clone());
                assert!(state.objects.get(arbor).tapped);
                assert_eq!(mana(&state, actor, ManaColor::G), 4);
                assert_eq!(mana(&state, actor, ManaColor::U), 1);
            }
        }
    }
}

/// The Cub made Forbidden Orchard a creature with a +1/+1 counter, so it borrows the
/// Elves' {G}. That taps the land for mana too, and the opponent gets a Spirit.
#[test]
fn issue1768_a_borrowed_tap_of_forbidden_orchard_makes_the_spirit() {
    for actor in [P0, P1] {
        let mut state = game(actor);
        let orchard = put(&mut state, actor, "Forbidden Orchard", Zone::Battlefield);
        let cub = put(&mut state, actor, CUB, Zone::Hand);
        pool(&mut state, actor, &[ManaColor::G], 1);
        cast(&mut state, cub, &[]);
        settled_choosing_first(&mut state);
        assert_eq!(state.objects.get(orchard).counters.plus1_plus1, 1);
        let cauldron = put(
            &mut state,
            actor,
            "Agatha's Soul Cauldron",
            Zone::Battlefield,
        );
        let elves = put(
            &mut state,
            actor.opponent(),
            "Llanowar Elves",
            Zone::Graveyard,
        );
        act(&mut state, Action::ActivateAbility(cauldron, 0));
        act(&mut state, Action::ChooseTarget(Target::Object(elves)));
        settled_choosing_first(&mut state);
        let offered = slots(&mut state, orchard);
        assert_eq!(offered.len(), 1);
        for mut state in [state.clone(), reload_mana_game(&state)] {
            act(&mut state, Action::ActivateAbility(orchard, offered[0]));
            assert_eq!(mana(&state, actor, ManaColor::G), 2);
            settled(&mut state);
            let spirits = &state.players[actor.opponent().index()].battlefield;
            assert_eq!(spirits.len(), 1);
            assert_eq!(engine::effective_power(&state, spirits[0]), 1);
        }
    }
}
